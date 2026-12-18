//! PSA technician scoping route, against a database with dev-issuer tokens.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::SigningKey;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const APP_ID: &str = "app-1";
const TECH: &str = "tech-1";
const PATH: &str = "/api/v1/integration/technicians/tech-1/clients";

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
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

fn app_token() -> String {
    bearer(json!({"idtyp": "app", "azp": APP_ID, "roles": ["RMM.Integration"]}))
}

fn admin_token() -> String {
    bearer(json!({"name": "Admin", "roles": ["RMM.Admin"]}))
}

struct Ctx {
    pool: PgPool,
    app: Router,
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
    .with_integration_app_ids([APP_ID]);
    let state = AppState::new(
        api_pool,
        auth,
        None,
        TrustRoots::default(),
        "wss://nats.test".into(),
    )
    .with_command_key(Some(SigningKey::from_bytes(&[9; 32])));
    Ctx {
        pool,
        app: rmm_api::router(state),
    }
}

async fn send(
    ctx: &Ctx,
    method: &str,
    path: &str,
    auth: String,
    if_match: Option<&str>,
    body: Value,
) -> (StatusCode, Option<String>, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", auth)
        .header("content-type", "application/json");
    if let Some(v) = if_match {
        req = req.header("if-match", v);
    }
    let res = ctx
        .app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let etag = res
        .headers()
        .get("etag")
        .map(|v| v.to_str().unwrap().to_owned());
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        etag,
        serde_json::from_slice(&b).unwrap_or(Value::Null),
    )
}

fn tech_token() -> String {
    bearer(json!({"sub": TECH, "oid": TECH, "name": "T", "roles": ["RMM.Technician"]}))
}

async fn put_to(ctx: &Ctx, path: &str, body: Value) -> (StatusCode, Value) {
    let (s, _, v) = send(ctx, "PUT", path, app_token(), None, body).await;
    (s, v)
}

async fn set(ctx: &Ctx, ids: &[&str]) -> (StatusCode, Value) {
    put_to(ctx, PATH, json!({"psa_company_ids": ids})).await
}

async fn client(ctx: &Ctx, psa: &str) -> Uuid {
    let (s, _, v) = send(
        ctx,
        "PUT",
        &format!("/api/v1/integration/clients/{psa}"),
        app_token(),
        None,
        json!({"name": psa}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    v["id"].as_str().unwrap().parse().unwrap()
}

async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

async fn seed_device(pool: &PgPool, client: Uuid, n: u8) {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let site = Uuid::new_v4();
    sqlx::query("insert into tenant.site (id, client_id, name) values ($1, $2, 's')")
        .bind(site)
        .bind(client)
        .execute(&mut *tx)
        .await
        .unwrap();
    repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![n; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: format!("box-{n}"),
            status: "active".into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn sets_list_for_new_technician(pool: PgPool) {
    let ctx = setup(pool).await;
    client(&ctx, "a").await;
    client(&ctx, "b").await;
    let (s, v) = put_to(
        &ctx,
        PATH,
        json!({"display_name": "Tess", "psa_company_ids": ["b", "a", "b"]}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!({"tech_id": TECH, "psa_company_ids": ["a", "b"], "added": 2, "removed": 0})
    );
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.technician_client").await,
        2
    );
    // Omitted display_name keeps the stored one.
    let (s, _) = set(&ctx, &["a", "b"]).await;
    assert_eq!(s, StatusCode::OK);
    let name: String = sqlx::query_scalar("select display_name from msp.technician")
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
    assert_eq!(name, "Tess");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn replace_adds_and_removes(pool: PgPool) {
    let ctx = setup(pool).await;
    for p in ["a", "b", "c"] {
        client(&ctx, p).await;
    }
    set(&ctx, &["a", "b"]).await;
    let (s, v) = set(&ctx, &["b", "c"]).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (v["added"].as_u64(), v["removed"].as_u64()),
        (Some(1), Some(1))
    );
    let rows: Vec<String> = sqlx::query_scalar(
        "select c.psa_company_id from msp.technician_client t
         join tenant.client c on c.id = t.client_id order by 1",
    )
    .fetch_all(&ctx.pool)
    .await
    .unwrap();
    assert_eq!(rows, ["b", "c"]);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn replace_keeps_grants_on_unlinked_clients(pool: PgPool) {
    let ctx = setup(pool).await;
    client(&ctx, "a").await;
    let unlinked = Uuid::new_v4();
    sqlx::query("insert into tenant.client (id, name) values ($1, 'manual')")
        .bind(unlinked)
        .execute(&ctx.pool)
        .await
        .unwrap();
    set(&ctx, &["a"]).await;
    sqlx::query("insert into msp.technician_client (tech_id, client_id) values ($1, $2)")
        .bind(TECH)
        .bind(unlinked)
        .execute(&ctx.pool)
        .await
        .unwrap();
    let (s, v) = set(&ctx, &[]).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["removed"].as_u64(), Some(1));
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.technician_client").await,
        1
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn empty_list_clears(pool: PgPool) {
    let ctx = setup(pool).await;
    client(&ctx, "a").await;
    client(&ctx, "b").await;
    set(&ctx, &["a", "b"]).await;
    let (s, v) = set(&ctx, &[]).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        v,
        json!({"tech_id": TECH, "psa_company_ids": [], "added": 0, "removed": 2})
    );
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.technician_client").await,
        0
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn unknown_or_offboarded_company_is_422_and_changes_nothing(pool: PgPool) {
    let ctx = setup(pool).await;
    client(&ctx, "a").await;
    client(&ctx, "gone").await;
    set(&ctx, &["a"]).await;
    let (s, _, _) = send(
        &ctx,
        "POST",
        "/api/v1/integration/clients/gone/offboard",
        app_token(),
        None,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = set(&ctx, &["gone", "nope"]).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let msg = v.to_string();
    assert!(msg.contains("gone") && msg.contains("nope"), "{msg}");
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.technician_client").await,
        1
    );
    // An unlinked client (no psa_company_id) cannot be named at all.
    let (s, _) = set(&ctx, &["a", ""]).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn repeated_request_is_idempotent_and_audited(pool: PgPool) {
    let ctx = setup(pool).await;
    client(&ctx, "a").await;
    set(&ctx, &["a"]).await;
    let (s, v) = set(&ctx, &["a"]).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (v["added"].as_u64(), v["removed"].as_u64()),
        (Some(0), Some(0))
    );
    assert_eq!(
        count(
            &ctx.pool,
            "select count(*) from msp.audit_event where action = 'integration.technician_clients.set'"
        )
        .await,
        2
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn non_integration_callers_are_forbidden(pool: PgPool) {
    let ctx = setup(pool).await;
    let no_role = bearer(json!({"idtyp": "app", "azp": APP_ID, "roles": []}));
    // User tokens are authenticated but lack the role (403); an app token
    // without RMM.Integration is rejected at authentication (401, auth.rs).
    for (tok, want) in [
        (admin_token(), StatusCode::FORBIDDEN),
        (tech_token(), StatusCode::FORBIDDEN),
        (no_role, StatusCode::UNAUTHORIZED),
    ] {
        let (s, _, _) = send(&ctx, "PUT", PATH, tok, None, json!({"psa_company_ids": []})).await;
        assert_eq!(s, want);
    }
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.technician").await,
        0
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn invalid_tech_id_is_422(pool: PgPool) {
    let ctx = setup(pool).await;
    let long = "x".repeat(129);
    for id in ["a%20b".to_string(), long] {
        let (s, _) = put_to(
            &ctx,
            &format!("/api/v1/integration/technicians/{id}/clients"),
            json!({"psa_company_ids": []}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{id}");
    }
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.technician").await,
        0
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn audit_records_added_and_removed_ids(pool: PgPool) {
    let ctx = setup(pool).await;
    for p in ["a", "b", "c"] {
        client(&ctx, p).await;
    }
    set(&ctx, &["a", "b"]).await;
    let (s, v) = set(&ctx, &["b", "c"]).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["added"], 1);
    let detail: Value = sqlx::query_scalar(
        "select detail from msp.audit_event
         where action = 'integration.technician_clients.set' order by id desc limit 1",
    )
    .fetch_one(&ctx.pool)
    .await
    .unwrap();
    assert_eq!(detail["psa_company_ids"], json!(["b", "c"]));
    assert_eq!(detail["added_ids"], json!(["c"]));
    assert_eq!(detail["removed_ids"], json!(["a"]));
    assert_eq!(
        (detail["added"].as_u64(), detail["removed"].as_u64()),
        (Some(1), Some(1))
    );
    assert!(detail.get("display_name_changed").is_none());
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn invalid_tech_id_characters_are_422(pool: PgPool) {
    let ctx = setup(pool).await;
    for id in ["a%2Fb", "tech%07", "%C3%BC-tech", &"x".repeat(129)] {
        let (s, _) = put_to(
            &ctx,
            &format!("/api/v1/integration/technicians/{id}/clients"),
            json!({"psa_company_ids": []}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{id}");
    }
    for id in [Uuid::new_v4().to_string(), "psa-tech-1".to_string()] {
        let (s, _) = put_to(
            &ctx,
            &format!("/api/v1/integration/technicians/{id}/clients"),
            json!({"psa_company_ids": []}),
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{id}");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn display_name_with_control_chars_is_422(pool: PgPool) {
    let ctx = setup(pool).await;
    let (s, _) = put_to(
        &ctx,
        PATH,
        json!({"psa_company_ids": [], "display_name": "Te\u{0007}ss"}),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.technician").await,
        0
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn concurrent_replaces_serialize(pool: PgPool) {
    let ctx = setup(pool).await;
    for p in ["a", "b", "c", "d"] {
        client(&ctx, p).await;
    }
    let ((s1, _), (s2, _)) = tokio::join!(set(&ctx, &["a", "b"]), set(&ctx, &["c", "d"]));
    assert_eq!((s1, s2), (StatusCode::OK, StatusCode::OK));
    let rows: Vec<String> = sqlx::query_scalar(
        "select c.psa_company_id from msp.technician_client tc
         join tenant.client c on c.id = tc.client_id
         where tc.tech_id = 'tech-1' order by 1",
    )
    .fetch_all(&ctx.pool)
    .await
    .unwrap();
    assert!(rows == ["a", "b"] || rows == ["c", "d"], "{rows:?}");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn scoped_technician_sees_only_assigned_clients(pool: PgPool) {
    let ctx = setup(pool).await;
    let a = client(&ctx, "a").await;
    let b = client(&ctx, "b").await;
    seed_device(&ctx.pool, a, 1).await;
    seed_device(&ctx.pool, b, 2).await;
    set(&ctx, &["a"]).await;
    let (s, _, v) = send(
        &ctx,
        "GET",
        "/api/v1/devices",
        tech_token(),
        None,
        json!({}),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let ids: Vec<&str> = v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["client_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [a.to_string()]);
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
