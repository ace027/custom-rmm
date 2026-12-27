//! On-behalf-of action runs over HTTP: technician scope, Integration refusal
//! and the technician audit trail.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use rmm_proto::canonical::to_canonical_vec;
use rmm_recipe::definition::{Definition, TYPE_DEFINITION};
use rmm_trust::docs::{Cert, Role, TrustManifest};
use rmm_trust::envelope::{
    ALG_ED25519, ENVELOPE_VERSION, Envelope, SigEntry, TYPE_MANIFEST, signing_message,
};
use rmm_trust::keys::{Bytes, PublicKey, Sig64};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::types::chrono::Utc;
use sqlx::{PgPool, Row};
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const PSA: &str = "psa-app-1";
const SPOOLER: &str = include_str!("../../../catalog/printing.spooler-restart.json");
const ROOT: u8 = 7;
const CATALOG: u8 = 8;
const COMMAND: u8 = 9;

fn now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap()
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public(k: &SigningKey) -> PublicKey {
    PublicKey::from_bytes(&k.verifying_key().to_bytes()).unwrap()
}

fn sign_env(type_: &str, payload: Vec<u8>, signer: &SigningKey) -> Vec<u8> {
    let msg = signing_message(type_, &payload);
    Envelope {
        v: ENVELOPE_VERSION,
        r#type: type_.to_owned(),
        payload: Bytes(payload),
        sigs: vec![SigEntry {
            key_id: public(signer).key_id(),
            alg: ALG_ED25519.to_owned(),
            sig: Sig64(signer.sign(&msg).to_bytes()),
        }],
    }
    .to_bytes()
    .unwrap()
}

fn manifest() -> Vec<u8> {
    let cert = |k: &SigningKey, roles: Vec<Role>, label: &str| Cert {
        key_id: public(k).key_id(),
        pubkey: Bytes(public(k).to_bytes().to_vec()),
        alg: ALG_ED25519.to_owned(),
        roles,
        not_before: now() - 1000,
        not_after: now() + 86_400,
        label: label.to_owned(),
    };
    let doc = TrustManifest {
        seq: 1,
        issued_at: now() - 100,
        expires_at: now() + 30 * 86_400,
        root_keys: vec![Bytes(public(&key(ROOT)).to_bytes().to_vec())],
        root_threshold: 1,
        certs: vec![
            cert(&key(CATALOG), vec![Role::Catalog], "catalog"),
            cert(&key(COMMAND), vec![Role::Command], "command"),
        ],
        thresholds: BTreeMap::from([(Role::Catalog, 1), (Role::Command, 1)]),
        revoked_keys: vec![],
        console_rp_id: "console.test".into(),
        console_origins: vec!["https://console.test".into()],
        capability_ceiling: vec!["service".into(), "files.write".into()],
        revocation_mirrors: vec![],
    };
    sign_env(TYPE_MANIFEST, to_canonical_vec(&doc).unwrap(), &key(ROOT))
}

fn definition() -> (Vec<u8>, String) {
    let def: Definition = serde_json::from_str(SPOOLER).unwrap();
    let env = sign_env(TYPE_DEFINITION, def.to_canonical().unwrap(), &key(CATALOG));
    let cid = Envelope::from_bytes(&env).unwrap().content_id();
    (env, data_encoding::HEXLOWER.encode(&cid))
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

async fn seed_agent(pool: &PgPool, name: &str, seed: u8) -> (Uuid, Uuid) {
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
    let agent = repo::insert_agent(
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
    .unwrap();
    tx.commit().await.unwrap();
    (client, agent)
}

struct Ctx {
    pool: PgPool,
    app: Router,
    agent_a: Uuid,
    agent_b: Uuid,
    cid: String,
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, body.to_vec())
}

async fn put(app: &Router, path: &str, body: Vec<u8>) -> StatusCode {
    let req = Request::put(path)
        .header("authorization", admin())
        .header("content-type", "application/octet-stream")
        .body(Body::from(body))
        .unwrap();
    call(app, req).await.0
}

/// Trust, catalog definition and two clients; technician `tech-oid` is
/// assigned to client A only.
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
        keys: vec![public(&key(ROOT)).to_bytes()],
        threshold: 1,
    };
    let state = AppState::new(api_pool, auth, None, roots, "wss://nats.test".into())
        .with_command_key(Some(key(COMMAND)));
    let (client_a, agent_a) = seed_agent(&pool, "A", 1).await;
    let (_, agent_b) = seed_agent(&pool, "B", 2).await;
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, "tech-oid", "Tess Tech")
        .await
        .unwrap();
    shell::add_technician_client(&mut tx, "tech-oid", client_a)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let app = rmm_api::router(state);
    assert_eq!(
        put(&app, "/api/v1/trust/manifest", manifest()).await,
        StatusCode::NO_CONTENT
    );
    let (env, cid) = definition();
    assert_eq!(put(&app, "/api/v1/catalog", env).await, StatusCode::CREATED);
    Ctx {
        pool,
        app,
        agent_a,
        agent_b,
        cid,
    }
}

async fn run(ctx: &Ctx, agent: Uuid, auth: String) -> StatusCode {
    let req = Request::post(format!("/api/v1/agents/{agent}/actions"))
        .header("authorization", auth)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"definition_content_id": ctx.cid}).to_string(),
        ))
        .unwrap();
    call(&ctx.app, req).await.0
}

async fn runs(pool: &PgPool) -> i64 {
    sqlx::query("select count(*) from tenant.action_run")
        .fetch_one(pool)
        .await
        .unwrap()
        .get(0)
}

async fn last_audit(pool: &PgPool) -> Value {
    sqlx::query(
        "select detail from msp.audit_event where action = 'action.issue' order by id desc limit 1",
    )
    .fetch_one(pool)
    .await
    .unwrap()
    .get(0)
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn obo_technician_runs_in_scope_with_audit(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(
        run(&ctx, ctx.agent_a, tech(PSA)).await,
        StatusCode::ACCEPTED
    );
    let d = last_audit(&ctx.pool).await;
    assert_eq!(d["tech_oid"], "tech-oid");
    assert_eq!(d["tech_name"], "Tess Tech");
    assert_eq!(d["via"], PSA);
    let by: String = sqlx::query("select requested_by from tenant.action_run")
        .fetch_one(&ctx.pool)
        .await
        .unwrap()
        .get(0);
    assert_eq!(by, "tech-oid");

    // direct technician token, azp not on the allowlist
    assert_eq!(
        run(&ctx, ctx.agent_a, tech("console")).await,
        StatusCode::ACCEPTED
    );
    assert!(last_audit(&ctx.pool).await["via"].is_null());
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn out_of_scope_and_forbidden(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(
        run(&ctx, ctx.agent_b, tech(PSA)).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(runs(&ctx.pool).await, 0);

    let integration = bearer(json!({"idtyp": "app", "azp": PSA, "roles": ["RMM.Integration"]}));
    assert_eq!(
        run(&ctx, ctx.agent_a, integration).await,
        StatusCode::FORBIDDEN
    );
    let roleless = bearer(json!({"roles": []}));
    assert_eq!(
        run(&ctx, ctx.agent_a, roleless).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(runs(&ctx.pool).await, 0);

    assert_eq!(run(&ctx, ctx.agent_b, admin()).await, StatusCode::ACCEPTED);
}

async fn poll(ctx: &Ctx, cmd_id: Uuid, auth: String) -> StatusCode {
    let req = Request::get(format!("/api/v1/action-runs/{cmd_id}"))
        .header("authorization", auth)
        .body(Body::empty())
        .unwrap();
    call(&ctx.app, req).await.0
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn technician_polls_own_scope_only(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(run(&ctx, ctx.agent_a, admin()).await, StatusCode::ACCEPTED);
    assert_eq!(run(&ctx, ctx.agent_b, admin()).await, StatusCode::ACCEPTED);
    let id_of = |agent: Uuid| {
        let pool = ctx.pool.clone();
        async move {
            let r = sqlx::query("select cmd_id from tenant.action_run where agent_id = $1")
                .bind(agent)
                .fetch_one(&pool)
                .await
                .unwrap();
            r.get::<Uuid, _>(0)
        }
    };
    let (in_scope, out_of_scope) = (id_of(ctx.agent_a).await, id_of(ctx.agent_b).await);

    assert_eq!(poll(&ctx, in_scope, tech(PSA)).await, StatusCode::OK);
    assert_eq!(
        poll(&ctx, out_of_scope, tech(PSA)).await,
        StatusCode::NOT_FOUND
    );
}

fn app_token(roles: Value) -> String {
    bearer(json!({"idtyp": "app", "azp": PSA, "roles": roles}))
}

async fn cmd_of(pool: &PgPool, agent: Uuid) -> Uuid {
    sqlx::query("select cmd_id from tenant.action_run where agent_id = $1")
        .bind(agent)
        .fetch_one(pool)
        .await
        .unwrap()
        .get(0)
}

/// Two runs (agents A and B on separate clients); only A's client is PSA-linked.
async fn linked_a_runs(pool: PgPool) -> (Ctx, Uuid, Uuid) {
    let ctx = setup(pool).await;
    assert_eq!(run(&ctx, ctx.agent_a, admin()).await, StatusCode::ACCEPTED);
    assert_eq!(run(&ctx, ctx.agent_b, admin()).await, StatusCode::ACCEPTED);
    sqlx::query(
        "update tenant.client set psa_company_id = 'psa-a'
         where id = (select client_id from tenant.agent where id = $1)",
    )
    .bind(ctx.agent_a)
    .execute(&ctx.pool)
    .await
    .unwrap();
    let (a, b) = (
        cmd_of(&ctx.pool, ctx.agent_a).await,
        cmd_of(&ctx.pool, ctx.agent_b).await,
    );
    (ctx, a, b)
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn app_reads_run_on_linked_client(pool: PgPool) {
    let (ctx, in_scope, _) = linked_a_runs(pool).await;
    let get = |auth: String| {
        let req = Request::get(format!("/api/v1/action-runs/{in_scope}"))
            .header("authorization", auth)
            .body(Body::empty())
            .unwrap();
        call(&ctx.app, req)
    };
    let (status, app_body) = get(app_token(json!(["RMM.Integration"]))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, tech_body) = get(tech(PSA)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(app_body, tech_body);
    let app_body: Value = serde_json::from_slice(&app_body).unwrap();
    // The PSA needs these to open a ticket for the device a failed run targeted.
    let row = sqlx::query(
        "select client_id, agent_id, device_id, encode(definition_content_id, 'hex') as def
         from tenant.action_run where cmd_id = $1",
    )
    .bind(in_scope)
    .fetch_one(&ctx.pool)
    .await
    .unwrap();
    for key in ["client_id", "agent_id", "device_id"] {
        assert_eq!(app_body[key], row.get::<Uuid, _>(key).to_string(), "{key}");
    }
    assert_eq!(
        app_body["definition_content_id"],
        row.get::<String, _>("def")
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn app_cannot_read_run_on_other_client(pool: PgPool) {
    let (ctx, _, other) = linked_a_runs(pool).await;
    // unlinked client: same 404 an out-of-scope technician gets
    assert_eq!(
        poll(&ctx, other, app_token(json!(["RMM.Integration"]))).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(poll(&ctx, other, tech(PSA)).await, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn app_without_integration_role_is_forbidden(pool: PgPool) {
    let (ctx, in_scope, _) = linked_a_runs(pool).await;
    // the authenticator refuses an app token lacking RMM.Integration before
    // the handler runs (401, never reaching the run), and a technician-role
    // app token is refused the same way
    for roles in [json!([]), json!(["RMM.Technician"])] {
        assert_eq!(
            poll(&ctx, in_scope, app_token(roles)).await,
            StatusCode::UNAUTHORIZED
        );
    }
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
