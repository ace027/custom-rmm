//! Admin webhook subscription routes, against a database with dev-issuer tokens.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::webhooks::open_secret;
use rmm_api::{AppState, TrustRoots};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use tower::ServiceExt;
use zeroize::Zeroizing;

const AUD: &str = "api://rmm-test";
const APP_ID: &str = "app-1";
const KEY: [u8; 32] = [5; 32];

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

fn admin() -> String {
    bearer(json!({"name": "Admin", "roles": ["RMM.Admin"]}))
}

async fn setup(pool: &PgPool, with_key: bool) -> Router {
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
    .with_webhook_key(with_key.then(|| Zeroizing::new(KEY)));
    rmm_api::router(state)
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    auth: String,
    body: Value,
) -> (StatusCode, Value) {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", auth)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn body() -> Value {
    json!({"url": "https://example.com/hook", "event_types": ["device.*", "client.offboarded"]})
}

async fn audits(pool: &PgPool, action: &str) -> Vec<String> {
    sqlx::query_scalar("select detail::text from msp.audit_event where action = $1")
        .bind(action)
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn subscribe_to_device_online(pool: PgPool) {
    let app = setup(&pool, true).await;
    let b = json!({"url": "https://example.com/hook", "event_types": ["device.online"]});
    let (st, _) = send(&app, "POST", "/api/v1/webhooks", admin(), b).await;
    assert_eq!(st, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn subscribe_to_action_run_updated(pool: PgPool) {
    let app = setup(&pool, true).await;
    for t in ["action_run.updated", "action_run.*"] {
        let b = json!({"url": "https://example.com/hook", "event_types": [t]});
        let (st, _) = send(&app, "POST", "/api/v1/webhooks", admin(), b).await;
        assert_eq!(st, StatusCode::CREATED);
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn lifecycle(pool: PgPool) {
    let app = setup(&pool, true).await;
    let (st, created) = send(&app, "POST", "/api/v1/webhooks", admin(), body()).await;
    assert_eq!(st, StatusCode::CREATED);
    let secret = created["secret"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("whsec_"));
    let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();

    // Stored encrypted; the key and id recover it.
    let (ct, nonce): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "select secret_ct, secret_nonce from msp.webhook_subscription where id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let raw = data_encoding::BASE64
        .decode(&secret.as_bytes()[6..])
        .unwrap();
    assert_ne!(ct, raw);
    let key = Zeroizing::new(KEY);
    let opened = open_secret(&key, id, &ct, &nonce).unwrap();
    assert_eq!(opened.as_slice(), raw.as_slice());

    // List carries no secret material.
    let (st, list) = send(&app, "GET", "/api/v1/webhooks", admin(), Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    let item = &list[0];
    assert_eq!(item["id"], created["id"]);
    assert_eq!(item["has_prev_secret"], false);
    let text = list.to_string();
    for banned in ["secret", "ct", "nonce"] {
        assert!(
            item.as_object()
                .unwrap()
                .keys()
                .all(|k| !k.contains(banned) || k == "has_prev_secret"),
            "{banned} leaked: {text}"
        );
    }
    assert!(!text.contains(&secret));

    // Rotate twice: new secret each time, only one previous kept.
    let path = format!("/api/v1/webhooks/{id}/rotate");
    let (st, r1) = send(&app, "POST", &path, admin(), Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    let s1 = r1["secret"].as_str().unwrap().to_owned();
    assert_ne!(s1, secret);
    let (_, ct1, n1): (i32, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "select 1, secret_ct, secret_nonce from msp.webhook_subscription where id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (st, r2) = send(&app, "POST", &path, admin(), Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    assert_ne!(r2["secret"], r1["secret"]);
    let (pct, pn): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "select prev_secret_ct, prev_secret_nonce from msp.webhook_subscription where id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((pct, pn), (ct1, n1));
    let (_, list) = send(&app, "GET", "/api/v1/webhooks", admin(), Value::Null).await;
    assert_eq!(list[0]["has_prev_secret"], true);
    assert!(list[0]["prev_expires_at"].is_string());

    // Delete, then it is gone and a second delete or rotate is 404.
    let del = format!("/api/v1/webhooks/{id}");
    assert_eq!(
        send(&app, "DELETE", &del, admin(), Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, list) = send(&app, "GET", "/api/v1/webhooks", admin(), Value::Null).await;
    assert_eq!(list.as_array().unwrap().len(), 0);
    assert_eq!(
        send(&app, "DELETE", &del, admin(), Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&app, "POST", &path, admin(), Value::Null).await.0,
        StatusCode::NOT_FOUND
    );

    // One audit row per change, never holding a secret.
    assert_eq!(audits(&pool, "webhook.create").await.len(), 1);
    assert_eq!(audits(&pool, "webhook.rotate").await.len(), 2);
    assert_eq!(audits(&pool, "webhook.delete").await.len(), 1);
    let all: Vec<String> = sqlx::query_scalar("select detail::text || target from msp.audit_event")
        .fetch_all(&pool)
        .await
        .unwrap();
    for a in all {
        for s in [secret.as_str(), s1.as_str(), r2["secret"].as_str().unwrap()] {
            assert!(!a.contains(s) && !a.contains(&s[6..]));
        }
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn admin_only_and_validation(pool: PgPool) {
    let app = setup(&pool, true).await;
    let tech = bearer(json!({"name": "T", "roles": ["RMM.Technician"]}));
    let integ = bearer(json!({"idtyp": "app", "azp": APP_ID, "roles": ["RMM.Integration"]}));
    for t in [tech, integ] {
        assert_eq!(
            send(&app, "POST", "/api/v1/webhooks", t.clone(), body())
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(&app, "GET", "/api/v1/webhooks", t, Value::Null)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    for bad in [
        json!({"url": "http://example.com", "event_types": ["device.created"]}),
        json!({"url": "https://u:p@example.com", "event_types": ["device.created"]}),
        json!({"url": "https://example.com", "event_types": ["device.bogus"]}),
        json!({"url": "https://example.com", "event_types": []}),
        json!({"url": "https://example.com", "event_types": ["device.created"], "client_ids": []}),
    ] {
        assert_eq!(
            send(&app, "POST", "/api/v1/webhooks", admin(), bad).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from msp.webhook_subscription")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn no_key_is_503(pool: PgPool) {
    let app = setup(&pool, false).await;
    assert_eq!(
        send(&app, "POST", "/api/v1/webhooks", admin(), body())
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let path = format!("/api/v1/webhooks/{}/rotate", Uuid::new_v4());
    assert_eq!(
        send(&app, "POST", &path, admin(), Value::Null).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn dead_letters_list_and_replay(pool: PgPool) {
    let app = setup(&pool, true).await;
    let (_, created) = send(&app, "POST", "/api/v1/webhooks", admin(), body()).await;
    let id: Uuid = created["id"].as_str().unwrap().parse().unwrap();
    let mut ids = Vec::new();
    for n in 1..=3_i64 {
        let d: i64 = sqlx::query_scalar(
            "insert into msp.webhook_delivery
               (subscription_id, outbox_id, event_id, client_id, event_type, resource_type,
                resource_id, status, attempts, last_status, last_error)
             values ($1, $2, gen_random_uuid(), gen_random_uuid(), 'device.created', 'device',
                     'd', 'dead', 12, 500, 'receiver answered 500')
             returning id",
        )
        .bind(id)
        .bind(n)
        .fetch_one(&pool)
        .await
        .unwrap();
        ids.push(d);
    }
    let list = format!("/api/v1/webhooks/{id}/dead-letters");

    let (st, page) = send(&app, "GET", &list, admin(), Value::Null).await;
    assert_eq!(st, StatusCode::OK);
    let items = page["items"].as_array().unwrap();
    let got: Vec<i64> = items
        .iter()
        .map(|i| i["delivery_id"].as_i64().unwrap())
        .collect();
    assert_eq!(got, [ids[2], ids[1], ids[0]]);
    assert_eq!(items[0]["attempts"], 12);
    assert_eq!(items[0]["last_status"], 500);
    assert_eq!(items[0]["last_error"], "receiver answered 500");
    assert_eq!(items[0]["event_type"], "device.created");
    assert!(page["next_before"].is_null());

    // Cursor paging.
    let (_, p1) = send(
        &app,
        "GET",
        &format!("{list}?limit=2"),
        admin(),
        Value::Null,
    )
    .await;
    assert_eq!(p1["items"].as_array().unwrap().len(), 2);
    let before = p1["next_before"].as_i64().unwrap();
    assert_eq!(before, ids[1]);
    let (_, p2) = send(
        &app,
        "GET",
        &format!("{list}?limit=2&before={before}"),
        admin(),
        Value::Null,
    )
    .await;
    assert_eq!(p2["items"][0]["delivery_id"], ids[0]);
    for bad in ["limit=0", "limit=201"] {
        let (st, _) = send(&app, "GET", &format!("{list}?{bad}"), admin(), Value::Null).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }

    // Replay.
    let replay = format!("/api/v1/webhooks/deliveries/{}/replay", ids[2]);
    let tech = bearer(json!({"name": "T", "roles": ["RMM.Technician"]}));
    assert_eq!(
        send(&app, "POST", &replay, tech.clone(), Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, "GET", &list, tech, Value::Null).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, "POST", &replay, admin(), Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    let (status, attempts): (String, i32) =
        sqlx::query_as("select status, attempts from msp.webhook_delivery where id = $1")
            .bind(ids[2])
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((status.as_str(), attempts), ("pending", 0));
    assert_eq!(
        send(&app, "POST", &replay, admin(), Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    let unknown = "/api/v1/webhooks/deliveries/999999999/replay";
    assert_eq!(
        send(&app, "POST", unknown, admin(), Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(audits(&pool, "webhook.replay").await.len(), 1);
    let (_, after) = send(&app, "GET", &list, admin(), Value::Null).await;
    assert_eq!(after["items"].as_array().unwrap().len(), 2);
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
