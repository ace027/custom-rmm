//! PSA client/site upsert and offboard routes, against a database with
//! dev-issuer tokens.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::SigningKey;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::actions::{IssueRequest, issue_command};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{ApiError, AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const APP_ID: &str = "app-1";
const C1: &str = "/api/v1/integration/clients/acme";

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
    state: AppState,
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
        app: rmm_api::router(state.clone()),
        state,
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

async fn put(
    ctx: &Ctx,
    path: &str,
    if_match: Option<&str>,
    body: Value,
) -> (StatusCode, Option<String>, Value) {
    send(ctx, "PUT", path, app_token(), if_match, body).await
}

async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
}

/// Device and active agent under the client's site.
async fn seed_agent(pool: &PgPool, client: Uuid, site: Uuid) -> Uuid {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![1; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: "box".into(),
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
            credential_pubkey: [1; 32],
            nkey: "nkey-1".into(),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    agent
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn client_put_is_idempotent_and_versioned(pool: PgPool) {
    let ctx = setup(pool).await;
    let body = json!({"name": "Acme"});
    let (s, etag1, v) = put(&ctx, C1, None, body.clone()).await;
    assert_eq!((s, etag1.as_deref()), (StatusCode::CREATED, Some("\"1\"")));
    assert_eq!(v["status"], "active");
    let (s, etag2, v2) = put(&ctx, C1, None, body).await;
    assert_eq!((s, etag2.as_deref()), (StatusCode::OK, Some("\"1\"")));
    assert_eq!(v["id"], v2["id"]);

    let (s, etag, v) = put(&ctx, C1, Some("\"1\""), json!({"name": "Acme 2"})).await;
    assert_eq!((s, etag.as_deref()), (StatusCode::OK, Some("\"2\"")));
    assert_eq!(v["name"], "Acme 2");

    let (s, _, _) = put(&ctx, C1, Some("\"1\""), json!({"name": "Acme 3"})).await;
    assert_eq!(s, StatusCode::PRECONDITION_FAILED);
    for bad in ["1", "\"x\"", "W/\"1\""] {
        let (s, _, _) = put(&ctx, C1, Some(bad), json!({"name": "Acme"})).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (s, _, _) = put(
        &ctx,
        "/api/v1/integration/clients/bad%20id",
        None,
        json!({"name": "A"}),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = put(&ctx, C1, None, json!({"name": ""})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = put(&ctx, C1, None, json!({"name": "A", "status": "gone"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Two changes (create, rename), none for the repeats and rejections.
    assert_eq!(
        count(
            &ctx.pool,
            "select count(*) from msp.audit_event where action = 'client.upsert'"
        )
        .await,
        2
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn site_put_create_update_and_ownership(pool: PgPool) {
    let ctx = setup(pool).await;
    let site = format!("{C1}/sites/hq");
    let (s, _, _) = put(&ctx, &site, None, json!({"name": "HQ"})).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "unknown client");

    put(&ctx, C1, None, json!({"name": "Acme"})).await;
    let (s, etag, v) = put(&ctx, &site, None, json!({"name": "HQ"})).await;
    assert_eq!((s, etag.as_deref()), (StatusCode::CREATED, Some("\"1\"")));
    assert_eq!(v["timezone"], "UTC");
    let (s, _, _) = put(&ctx, &site, None, json!({"name": "HQ"})).await;
    assert_eq!(s, StatusCode::OK);
    let (s, etag, v) = put(
        &ctx,
        &site,
        Some("\"1\""),
        json!({"name": "HQ", "timezone": "Europe/Berlin"}),
    )
    .await;
    assert_eq!((s, etag.as_deref()), (StatusCode::OK, Some("\"2\"")));
    assert_eq!(v["timezone"], "Europe/Berlin");
    let (s, _, _) = put(&ctx, &site, Some("\"1\""), json!({"name": "HQ2"})).await;
    assert_eq!(s, StatusCode::PRECONDITION_FAILED);

    put(
        &ctx,
        "/api/v1/integration/clients/other",
        None,
        json!({"name": "Other"}),
    )
    .await;
    let (s, _, _) = put(
        &ctx,
        "/api/v1/integration/clients/other/sites/hq",
        None,
        json!({"name": "HQ"}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn user_admin_token_is_forbidden(pool: PgPool) {
    let ctx = setup(pool).await;
    for (m, p) in [
        ("PUT", C1),
        ("PUT", "/api/v1/integration/clients/acme/sites/hq"),
        ("POST", "/api/v1/integration/clients/acme/offboard"),
    ] {
        let (s, _, _) = send(&ctx, m, p, admin_token(), None, json!({"name": "A"})).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{m} {p}");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn disabled_client_blocks_tokens_and_actions(pool: PgPool) {
    let ctx = setup(pool).await;
    let (_, _, c) = put(&ctx, C1, None, json!({"name": "Acme"})).await;
    let (_, _, s) = put(&ctx, &format!("{C1}/sites/hq"), None, json!({"name": "HQ"})).await;
    let client: Uuid = c["id"].as_str().unwrap().parse().unwrap();
    let site: Uuid = s["id"].as_str().unwrap().parse().unwrap();
    let agent = seed_agent(&ctx.pool, client, site).await;

    let token_req = json!({"client_id": client, "site_id": site, "expires_in_hours": 1,
        "max_uses": 1, "allow_reattach": false});
    let (st, _, _) = send(
        &ctx,
        "POST",
        "/api/v1/enrollment-tokens",
        admin_token(),
        None,
        token_req.clone(),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, _, v) = put(
        &ctx,
        C1,
        None,
        json!({"name": "Acme", "status": "disabled"}),
    )
    .await;
    assert_eq!((st, &v["status"]), (StatusCode::OK, &json!("disabled")));
    let (st, _, v) = send(
        &ctx,
        "POST",
        "/api/v1/enrollment-tokens",
        admin_token(),
        None,
        token_req,
    )
    .await;
    assert_eq!(
        (st, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("client is disabled"))
    );

    let req = IssueRequest {
        definition_content_id: "00".repeat(32),
        params: json!({}),
    };
    let err = issue_command(&ctx.state, &Scope::Service("test"), "t", agent, &req)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, ApiError::Conflict(m) if m == "client is disabled"),
        "{err:?}"
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn offboard_revokes_agents_and_deletes_nothing(pool: PgPool) {
    let ctx = setup(pool).await;
    let off = format!("{C1}/offboard");
    let (s, _, _) = send(&ctx, "POST", &off, app_token(), None, json!({})).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (_, _, c) = put(&ctx, C1, None, json!({"name": "Acme"})).await;
    let (_, _, st) = put(&ctx, &format!("{C1}/sites/hq"), None, json!({"name": "HQ"})).await;
    let client: Uuid = c["id"].as_str().unwrap().parse().unwrap();
    let site: Uuid = st["id"].as_str().unwrap().parse().unwrap();
    let agent = seed_agent(&ctx.pool, client, site).await;

    // No NATS client: the revocation cannot be published, so 503, but the
    // status change is already committed.
    let (s, _, _) = send(&ctx, "POST", &off, app_token(), None, json!({})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    let status: String = sqlx::query_scalar("select status from tenant.agent where id = $1")
        .bind(agent)
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
    assert_eq!(status, "revoked");
    let (cs, ver): (String, i64) =
        sqlx::query_as("select status, version from tenant.client where id = $1")
            .bind(client)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
    assert_eq!((cs.as_str(), ver), ("disabled", 2));

    // A retry republishes the kick for already-revoked agents, so with NATS
    // still down it is 503 again rather than a silent 200.
    let (s, _, _) = send(&ctx, "POST", &off, app_token(), None, json!({})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        count(&ctx.pool, "select count(*) from msp.audit_event where action = 'client.offboard' and detail->'revoked_agents' <> '[]'::jsonb").await,
        2
    );
    for sql in [
        "select count(*) from tenant.client",
        "select count(*) from tenant.site",
        "select count(*) from tenant.device",
    ] {
        assert_eq!(count(&ctx.pool, sql).await, 1, "{sql}");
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
