//! Metrics route over HTTP: role scoping, window and metric validation,
//! server-chosen buckets, the 2000 point cap and the per-caller rate limit.
//! Each test uses its own caller ids because the limiter is process-wide.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const APP_ID: &str = "app-1";
const TECH: &str = "tech-1";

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

/// Admin with a caller identity of its own.
fn admin(id: &str) -> String {
    bearer(json!({"sub": id, "oid": id, "name": "Admin", "roles": ["RMM.Admin"]}))
}

fn tech(id: &str) -> String {
    bearer(json!({"sub": id, "oid": id, "name": "T", "roles": ["RMM.Technician"]}))
}

fn app(id: &str) -> String {
    bearer(
        json!({"idtyp": "app", "sub": id, "oid": id, "azp": APP_ID, "roles": ["RMM.Integration"]}),
    )
}

struct Ctx {
    app: Router,
    pool: PgPool,
    /// Device of client A (the technician's and the app's client).
    dev_a: Uuid,
    client_a: Uuid,
    /// Device of client B.
    dev_b: Uuid,
}

async fn seed_device(pool: &PgPool, client: Uuid, site: Uuid, n: u8) -> Uuid {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let device = repo::insert_device(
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
    repo::insert_agent(
        &mut tx,
        NewAgent {
            client_id: client,
            device_id: device,
            credential_pubkey: [n; 32],
            nkey: format!("nkey-{n}"),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    device
}

async fn setup(pool: PgPool) -> Ctx {
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let mut clients = vec![];
    for name in ["A", "B"] {
        let c = repo::create_client(&mut tx, name).await.unwrap();
        let s = repo::create_site(&mut tx, c, "HQ", "UTC").await.unwrap();
        clients.push((c, s));
    }
    shell::upsert_technician(&mut tx, TECH, "Tech One")
        .await
        .unwrap();
    assert!(
        shell::add_technician_client(&mut tx, TECH, clients[0].0)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    sqlx::query("update tenant.client set psa_company_id = 'psa-a' where id = $1")
        .bind(clients[0].0)
        .execute(&pool)
        .await
        .unwrap();
    let dev_a = seed_device(&pool, clients[0].0, clients[0].1, 1).await;
    let dev_b = seed_device(&pool, clients[1].0, clients[1].1, 2).await;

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
    );
    Ctx {
        app: rmm_api::router(state),
        pool,
        dev_a,
        client_a: clients[0].0,
        dev_b,
    }
}

/// `n` samples of `metric`, 60 s apart, ending `end_ago` seconds ago.
async fn samples(ctx: &Ctx, device: Uuid, client: Uuid, metric: &str, n: i64, end_ago: i64) {
    sqlx::query(
        "insert into ts_private.metrics (time, client_id, device_id, metric, value)
         select now() - make_interval(secs => $5::float8 + g * 60), $1, $2, $3, g::float8
         from generate_series(0, $4 - 1) g",
    )
    .bind(client)
    .bind(device)
    .bind(metric)
    .bind(n as i32)
    .bind(end_ago as f64)
    .execute(&ctx.pool)
    .await
    .unwrap();
}

async fn get(ctx: &Ctx, path: &str, auth: &str) -> (StatusCode, Option<String>, Value) {
    let req = Request::builder()
        .method("GET")
        .uri(path)
        .header("authorization", auth)
        .body(Body::empty())
        .unwrap();
    let res = ctx.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let retry = res
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_owned());
    let b = axum::body::to_bytes(res.into_body(), 1 << 22)
        .await
        .unwrap();
    (
        status,
        retry,
        serde_json::from_slice(&b).unwrap_or(Value::Null),
    )
}

fn url(dev: Uuid, query: &str) -> String {
    format!("/api/v1/devices/{dev}/metrics?{query}")
}

fn rfc(ago_secs: i64) -> String {
    let t = std::time::SystemTime::now() - std::time::Duration::from_secs(ago_secs as u64);
    let secs = t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    sqlx::types::chrono::DateTime::from_timestamp(secs, 0)
        .unwrap()
        .to_rfc3339()
        .replace('+', "%2B")
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn roles_get_points_with_a_server_chosen_bucket(pool: PgPool) {
    let ctx = setup(pool).await;
    samples(&ctx, ctx.dev_a, ctx.client_a, "cpu", 30, 60).await;
    samples(&ctx, ctx.dev_a, ctx.client_a, "mem", 5, 60).await;
    for (who, auth) in [
        ("roles-admin", admin("roles-admin")),
        ("roles-tech", tech(TECH)),
        ("roles-app", app("roles-app")),
    ] {
        let (s, _, v) = get(&ctx, &url(ctx.dev_a, "metric=cpu"), &auth).await;
        assert_eq!(s, StatusCode::OK, "{who}: {v}");
        assert_eq!(v["bucket_secs"], 60, "{who}");
        assert_eq!(v["metric"], "cpu");
        let total: i64 = v["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["count"].as_i64().unwrap())
            .sum();
        assert_eq!(total, 30, "{who}");
        assert!(v["points"][0]["avg"].is_number());
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn other_clients_device_is_404(pool: PgPool) {
    let ctx = setup(pool).await;
    for auth in [tech(TECH), app("other-app")] {
        let (s, _, _) = get(&ctx, &url(ctx.dev_b, "metric=cpu"), &auth).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    let (s, _, _) = get(
        &ctx,
        &url(Uuid::new_v4(), "metric=cpu"),
        &admin("other-admin"),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn rejects_bad_windows_and_metric_names(pool: PgPool) {
    let ctx = setup(pool).await;
    let a = admin("bad-admin");
    let day = 86_400;
    let cases = [
        format!("metric=cpu&from={}&to={}", rfc(31 * day), rfc(0)),
        format!("metric=cpu&from={}&to={}", rfc(100 * day), rfc(95 * day)),
        format!("metric=cpu&from={}&to={}", rfc(0), rfc(60)),
        "metric=CPU".to_string(),
        "metric=a%20b".to_string(),
        "metric=cpu&from=yesterday".to_string(),
    ];
    for q in cases {
        let (s, _, v) = get(&ctx, &url(ctx.dev_a, &q), &a).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{q}: {v}");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn long_window_is_capped_at_2000_points(pool: PgPool) {
    let ctx = setup(pool).await;
    // 3000 one-minute samples; a 29 day window needs the 3600 s bucket.
    samples(&ctx, ctx.dev_a, ctx.client_a, "cpu", 3000, 60).await;
    let q = format!("metric=cpu&from={}&to={}", rfc(29 * 86_400), rfc(0));
    let (s, _, v) = get(&ctx, &url(ctx.dev_a, &q), &admin("cap-admin")).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["bucket_secs"], 3600);
    let n = v["points"].as_array().unwrap().len();
    assert!((1..=2000).contains(&n), "{n}");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn eleventh_rapid_request_is_429_for_that_caller_only(pool: PgPool) {
    let ctx = setup(pool).await;
    let a = admin("rate-admin-1");
    for i in 0..10 {
        let (s, _, _) = get(&ctx, &url(ctx.dev_a, "metric=cpu"), &a).await;
        assert_eq!(s, StatusCode::OK, "request {i}");
    }
    let (s, retry, v) = get(&ctx, &url(ctx.dev_a, "metric=cpu"), &a).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
    assert!(retry.unwrap().parse::<u64>().unwrap() >= 1);
    let (s, _, _) = get(&ctx, &url(ctx.dev_a, "metric=cpu"), &admin("rate-admin-2")).await;
    assert_eq!(s, StatusCode::OK);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_blocked_metrics_query_is_503(pool: PgPool) {
    let ctx = setup(pool).await;
    let mut locker = ctx.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE ts_private.metrics IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *locker)
        .await
        .unwrap();
    let (s, _, v) = get(&ctx, &url(ctx.dev_a, "metric=cpu"), &admin("timeout-admin")).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{v}");
    assert!(v.to_string().contains("metrics query timed out"), "{v}");
    locker.rollback().await.unwrap();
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
