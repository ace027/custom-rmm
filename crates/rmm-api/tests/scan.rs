//! Inventory scan over HTTP: scope, roles, per-device rate limit, audit and
//! the signed `Collect{inventory}` command.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::SigningKey;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::actions::ActorInfo;
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::scan::{Scan, issue_scan};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use rmm_proto::canonical::from_canonical_slice;
use rmm_trust::docs::{Command, CommandBody};
use rmm_trust::envelope::{Envelope, TYPE_COMMAND};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::types::chrono::Utc;
use sqlx::{PgPool, Row};
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const PSA: &str = "psa-app-1";

fn now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap()
}

fn bearer(extra: Value) -> String {
    let mut c = json!({"iss": DEV_ISSUER, "aud": AUD, "exp": now() + 600, "sub": "s", "oid": "s"});
    c.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let k = EncodingKey::from_rsa_der(&rsa_private_der_from_pem(DEV_KEY.as_bytes()).unwrap());
    format!(
        "Bearer {}",
        encode(&Header::new(Algorithm::RS256), &c, &k).unwrap()
    )
}

fn admin() -> String {
    bearer(json!({"oid": "admin-oid", "name": "Admin", "roles": ["RMM.Admin"]}))
}

fn tech(azp: &str) -> String {
    bearer(json!({"oid": "tech-oid", "name": "Tess Tech", "azp": azp,
        "roles": ["RMM.Technician"]}))
}

struct Seeded {
    client: Uuid,
    device: Uuid,
    agent: Option<Uuid>,
}

async fn seed(pool: &PgPool, name: &str, seed: u8, with_agent: bool) -> Seeded {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let client = repo::create_client(&mut tx, name).await.unwrap();
    let site = repo::create_site(&mut tx, client, "HQ", "UTC")
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![seed; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "windows".into(),
            hostname: "pc".into(),
            status: "active".into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    let agent = if with_agent {
        Some(
            repo::insert_agent(
                &mut tx,
                NewAgent {
                    client_id: client,
                    device_id: device,
                    credential_pubkey: [seed; 32],
                    nkey: format!("nkey-{seed}"),
                    version: "0.1.0".into(),
                },
            )
            .await
            .unwrap(),
        )
    } else {
        None
    };
    tx.commit().await.unwrap();
    Seeded {
        client,
        device,
        agent,
    }
}

struct Ctx {
    pool: PgPool,
    state: AppState,
    app: Router,
    a: Seeded,
    b: Seeded,
    no_agent: Seeded,
    disabled: Seeded,
}

async fn setup(pool: PgPool) -> Ctx {
    let api_pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE rmm_api").execute(conn).await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let auth = Authenticator::from_config(AuthConfig {
        tenant_id: None,
        audience: AUD.into(),
        allow_dev: true,
        dev_pubkey_pem: Some(DEV_PUB.as_bytes().to_vec()),
    })
    .unwrap()
    .with_integration_app_ids([PSA]);
    let roots = TrustRoots {
        keys: vec![],
        threshold: 1,
    };
    let state = AppState::new(api_pool, auth, None, roots, "wss://nats.test".into())
        .with_command_key(Some(SigningKey::from_bytes(&[9; 32])));
    let a = seed(&pool, "A", 1, true).await;
    let b = seed(&pool, "B", 2, true).await;
    let no_agent = seed(&pool, "C", 3, false).await;
    let disabled = seed(&pool, "D", 4, true).await;
    sqlx::query("update tenant.client set status = 'disabled' where id = $1")
        .bind(disabled.client)
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, "tech-oid", "Tess Tech")
        .await
        .unwrap();
    for c in [a.client, no_agent.client, disabled.client] {
        shell::add_technician_client(&mut tx, "tech-oid", c)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    Ctx {
        pool,
        app: rmm_api::router(state.clone()),
        state,
        a,
        b,
        no_agent,
        disabled,
    }
}

async fn scan(ctx: &Ctx, device: Uuid, auth: String) -> (StatusCode, Option<String>, Value) {
    let req = Request::post(format!("/api/v1/devices/{device}/inventory-scan"))
        .header("authorization", auth)
        .body(Body::empty())
        .unwrap();
    let res = ctx.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let retry = res
        .headers()
        .get("retry-after")
        .map(|v| v.to_str().unwrap().to_owned());
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        retry,
        serde_json::from_slice(&body).unwrap_or_default(),
    )
}

async fn audits(pool: &PgPool) -> Vec<Value> {
    sqlx::query("select detail from msp.audit_event where action = 'inventory.scan' order by id")
        .fetch_all(pool)
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect()
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn obo_technician_scans_with_audit_then_is_rate_limited(pool: PgPool) {
    let ctx = setup(pool).await;
    let (status, _, body) = scan(&ctx, ctx.a.device, tech(PSA)).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let cmd_id = body["cmd_id"].as_str().unwrap();
    let rows = audits(&ctx.pool).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["cmd_id"], cmd_id);
    assert_eq!(rows[0]["tech_oid"], "tech-oid");
    assert_eq!(rows[0]["tech_name"], "Tess Tech");
    assert_eq!(rows[0]["via"], PSA);
    let runs: i64 = sqlx::query("select count(*) from tenant.action_run")
        .fetch_one(&ctx.pool)
        .await
        .unwrap()
        .get(0);
    assert_eq!(runs, 0);

    // Limiter is keyed by device, not caller.
    let (status, retry, _) = scan(&ctx, ctx.a.device, admin()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let retry: u64 = retry.unwrap().parse().unwrap();
    assert!((1..=60).contains(&retry));
    assert_eq!(audits(&ctx.pool).await.len(), 1);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn scope_roles_and_conflicts(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(
        scan(&ctx, ctx.b.device, tech(PSA)).await.0,
        StatusCode::NOT_FOUND
    );
    let integration = bearer(json!({"idtyp": "app", "azp": PSA, "roles": ["RMM.Integration"]}));
    assert_eq!(
        scan(&ctx, ctx.a.device, integration).await.0,
        StatusCode::FORBIDDEN
    );
    let roleless = bearer(json!({"roles": []}));
    assert_eq!(
        scan(&ctx, ctx.a.device, roleless).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        scan(&ctx, ctx.no_agent.device, tech(PSA)).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        scan(&ctx, ctx.disabled.device, tech(PSA)).await.0,
        StatusCode::CONFLICT
    );
    assert!(audits(&ctx.pool).await.is_empty());
    // Failed attempts do not consume the device's scan slot.
    assert_eq!(
        scan(&ctx, ctx.b.device, admin()).await.0,
        StatusCode::ACCEPTED
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn command_is_signed_collect_inventory_for_the_agent(pool: PgPool) {
    let ctx = setup(pool).await;
    let issued = issue_scan(
        &ctx.state,
        &Scope::Service("test"),
        "tester",
        ActorInfo::default(),
        ctx.a.device,
        Scan::Inventory,
    )
    .await
    .unwrap()
    .unwrap();
    let env = Envelope::from_bytes(&issued.command).unwrap();
    assert_eq!(env.r#type, TYPE_COMMAND);
    assert_eq!(env.sigs.len(), 1);
    let cmd: Command = from_canonical_slice(&env.payload.0).unwrap();
    assert_eq!(cmd.agent_id, ctx.a.agent.unwrap().to_string());
    assert_eq!(cmd.client_id, ctx.a.client.to_string());
    assert_eq!(cmd.cmd_id.0, issued.cmd_id.as_bytes().to_vec());
    assert_eq!(cmd.expires_at - cmd.issued_at, 600);
    assert_eq!(
        cmd.body,
        CommandBody::Collect {
            kind: "inventory".into()
        }
    );
    // Second call inside 60 s reports the wait.
    let again = issue_scan(
        &ctx.state,
        &Scope::Service("test"),
        "tester",
        ActorInfo::default(),
        ctx.a.device,
        Scan::Inventory,
    )
    .await
    .unwrap();
    assert!(again.is_err());
    // An update scan is another command with a slot of its own.
    let updates = issue_scan(
        &ctx.state,
        &Scope::Service("test"),
        "tester",
        ActorInfo::default(),
        ctx.a.device,
        Scan::Updates,
    )
    .await
    .unwrap()
    .unwrap();
    let env = Envelope::from_bytes(&updates.command).unwrap();
    let cmd: Command = from_canonical_slice(&env.payload.0).unwrap();
    assert_eq!(
        cmd.body,
        CommandBody::Collect {
            kind: "updates".into()
        }
    );
}

const DEV_KEY: &str = "-----BEGIN RSA PRIVATE KEY-----
MIIEowIBAAKCAQEAnwjZGao2uARmrdBW/iGXPrOmw0RZoMXO2hiNqo3Moq61Byvo
OuFnBCcIM5NHrOB9qxvKuhPS2MuzsCpm1PXNC80T/sH28J4XX2+IRFpF8ohQyBN8
N6zfoU+iUzRi+r0S63Gh81s2ySEJ2foLkLpPeHEgIQoMbDWH88oPIl76kZfW4rl4
KWCd4U3g6ATgDpT1GPeD6btEfAqetPPY8ZMmbwAqtn4x3KrazWuBMAM5PUyVpG8A
Se29uGszpsaifMVqICFmc+hjYZ8fQiwCxD1kVXKoEi3x+tP+S06CBQ7ab5OmWJi0
HT0spk0KPoelLvsK0KwCiPHPxS7J/uqU2aJaXwIDAQABAoIBABe5qTGz+//N4EeT
6jZ1amvXP0yoOLrMZ8SPnyrPhrTKXYVZXobSM50h+Y5ALZQz1WuedMr3xB/Fm+Pv
H3IrzVAyYwZBh4Zz/0aki+6ujPrWrT578a8YojAdgjjpes6vQFBRnniAphaxUBft
vqXztYFhVwq2xg2qmsKa5VEaXEU15nqi0EtYe5+VzZbOMI2NRJ2j5lW12S3yUo58
FbsTYbcoP5gXX1UKyq5qxRe8L8tt/OMyLyfujrOzN7UTVor1pNXDprhxPeOziZjP
kyXCYVb67rz+2KZMrYdD5a19j2MoxTzh+9y8X22kYUeOnhvCvjczEfs9jnulO0p/
kF6YCPECgYEA04Y1RV+RZxXDRJV+J6Yb/XpEMULmA9uM86XdsblRj29bk0AAgTNt
3oF7NdweSfJPpfY9RqaSQIFcRLURvb+zkycEfj5ippAeoLjNhMNY+gL4kSIhmQFU
nguv8ugeCP5OowdE0CfFSlXEa5mnKKMDh75WhY3Dw4RNUMhrThCSzscCgYEAwHlC
N39LvthIJr2fy44n5cPQ1TBLMAgdFrtwOF2yPQr0kFT5+VY0sUY3/6Scpz6v8oDk
6yYZ4cEngmd7CX4yfxbYWEzGUxbaFnj/6sM91Kv3Yw5hTCQC+xNOGO9ZKgeqcGH5
kAv69NOCtEYKoArOOHml66BOwkCgWxUQatYkX6kCgYEA0pQdnH7T5mhICZM6EIbR
/rsmAFS1YMnFvRo3ZqMzizQ1Wpaw6e8lRgppeuk0TjGpEXPe9OMHXqhqDwykKN8c
Czcgxf2dgGyh0Sepkq5Xei5S/0mXYRduAhlohM6IeDOUXcDyxLeTNbnE3coOG+qN
rSnUQQktBwxDXFTqXsEpJikCgYBFuuiJcJ3Be1vQZTyCI3NC44lB4ygqM5ZOSQPj
99X+FXz62T5i3Z9jZhwdisaSNLzLr3S/2GLiDfdBYDoL+2NR9bXVb6MeMRY7tASL
ScaZyN9sTKZlTlqiGaFemUAFYReXdXdTf3OgxQwCQanRx3hkr3W0ArTl3UH7HYuA
GSq+WQKBgDkV2DcRKvDK1RIlEPYSyXnP3V0xQ5j3s/xZbfqzqMq2SYYbPA3r23Ty
kj4UNoQqBmzJ5CVUWUx6MLTqX3IFCJErSXbfjiD6CSWl6rObT4VUOoeg9Qho2MBJ
SWf9oefLMwUqfemP0ZQM+bJ2VQMG5rll3zGtfkOS6T0JN70mQNIs
-----END RSA PRIVATE KEY-----
";
const DEV_PUB: &str = "-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAnwjZGao2uARmrdBW/iGX
PrOmw0RZoMXO2hiNqo3Moq61ByvoOuFnBCcIM5NHrOB9qxvKuhPS2MuzsCpm1PXN
C80T/sH28J4XX2+IRFpF8ohQyBN8N6zfoU+iUzRi+r0S63Gh81s2ySEJ2foLkLpP
eHEgIQoMbDWH88oPIl76kZfW4rl4KWCd4U3g6ATgDpT1GPeD6btEfAqetPPY8ZMm
bwAqtn4x3KrazWuBMAM5PUyVpG8ASe29uGszpsaifMVqICFmc+hjYZ8fQiwCxD1k
VXKoEi3x+tP+S06CBQ7ab5OmWJi0HT0spk0KPoelLvsK0KwCiPHPxS7J/uqU2aJa
XwIDAQAB
-----END PUBLIC KEY-----
";
