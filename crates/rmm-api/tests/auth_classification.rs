//! Route-level token classification tests against a local JWKS server.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{
    Admin, AuthConfig, Authenticator, Integration, RequireRole, rsa_private_der_from_pem,
};
use rmm_api::{AppState, TrustRoots};
use serde_json::{Value, json};
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const TENANT: &str = "test-tenant";
const ISS: &str = "https://login.test/tenant/v2.0";
const APP_ID: &str = "psa-app-1";

#[derive(Clone)]
struct Jwks {
    addr: Arc<Mutex<Option<SocketAddr>>>,
}

async fn discovery(State(j): State<Jwks>) -> Json<Value> {
    let addr = j.addr.lock().unwrap().unwrap();
    Json(json!({"issuer": ISS, "jwks_uri": format!("http://{addr}/keys")}))
}

async fn keys() -> Json<Value> {
    Json(
        json!({"keys": [{"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "k1",
        "n": KEY_A_N, "e": "AQAB"}]}),
    )
}

async fn jwks_server() -> String {
    let j = Jwks {
        addr: Arc::new(Mutex::new(None)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    *j.addr.lock().unwrap() = Some(addr);
    let app = Router::new()
        .route("/disco", get(discovery))
        .route("/keys", get(keys))
        .with_state(j);
    tokio::spawn(async move { axum::serve(listener, app).await.ok() });
    format!("http://{addr}/disco")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn sign(claims: &Value) -> String {
    let mut h = Header::new(Algorithm::RS256);
    h.kid = Some("k1".into());
    let key = EncodingKey::from_rsa_der(&rsa_private_der_from_pem(KEY_A_PEM.as_bytes()).unwrap());
    encode(&h, claims, &key).unwrap()
}

fn base() -> Value {
    json!({"iss": ISS, "aud": AUD, "exp": now() + 600, "ver": "2.0", "tid": TENANT})
}

fn user_claims() -> Value {
    let mut c = base();
    c["sub"] = json!("user-sub");
    c["oid"] = json!("user-oid");
    c["name"] = json!("Tech One");
    c["scp"] = json!("access_as_user");
    c["roles"] = json!(["RMM.Admin"]);
    c
}

fn app_claims() -> Value {
    let mut c = base();
    c["sub"] = json!("app-oid");
    c["oid"] = json!("app-oid");
    c["azp"] = json!(APP_ID);
    c["idtyp"] = json!("app");
    c["roles"] = json!(["RMM.Integration"]);
    c
}

fn with(mut c: Value, key: &str, v: Value) -> Value {
    c[key] = v;
    c
}

fn without(mut c: Value, key: &str) -> Value {
    c.as_object_mut().unwrap().remove(key);
    c
}

async fn admin_route(_: RequireRole<Admin>) -> StatusCode {
    StatusCode::OK
}

async fn tech_route(_: rmm_api::auth::Claims) -> StatusCode {
    StatusCode::OK
}

async fn integration_route(_: RequireRole<Integration>) -> StatusCode {
    StatusCode::OK
}

async fn app() -> Router {
    let url = jwks_server().await;
    let cfg = AuthConfig {
        tenant_id: Some(TENANT.into()),
        audience: AUD.into(),
        allow_dev: false,
        dev_pubkey_pem: None,
    };
    let auth = Authenticator::with_discovery_url(cfg, &url)
        .unwrap()
        .with_integration_app_ids([APP_ID]);
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://x:x@127.0.0.1:1/x")
        .unwrap();
    let state = AppState::new(pool, auth, None, TrustRoots::default(), "wss://x".into());
    Router::new()
        .route("/admin", get(admin_route))
        .route("/tech", get(tech_route))
        .route("/integration", get(integration_route))
        .with_state(state)
}

async fn status(app: &Router, path: &str, claims: &Value) -> StatusCode {
    let req = Request::get(path)
        .header("authorization", format!("Bearer {}", sign(claims)))
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn app_token_only_reaches_integration_route() {
    let app = app().await;
    let c = app_claims();
    assert_eq!(status(&app, "/integration", &c).await, StatusCode::OK);
    assert_eq!(status(&app, "/admin", &c).await, StatusCode::FORBIDDEN);
    assert_eq!(status(&app, "/tech", &c).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn user_token_never_reaches_integration_route() {
    let app = app().await;
    let c = user_claims();
    assert_eq!(status(&app, "/admin", &c).await, StatusCode::OK);
    assert_eq!(status(&app, "/tech", &c).await, StatusCode::OK);
    assert_eq!(
        status(&app, "/integration", &c).await,
        StatusCode::FORBIDDEN
    );
}

// User tokens are deliberately not azp-allowlisted (owner decision, phase 15
// context): the PSA's on-behalf-of token is a User; azp only feeds `via`.
#[tokio::test]
async fn obo_user_token_from_psa_app_is_user() {
    let app = app().await;
    let mut c = user_claims();
    c["azp"] = json!(APP_ID);
    c["roles"] = json!(["RMM.Technician"]);
    assert!(c.get("idtyp").is_none());
    assert_eq!(status(&app, "/tech", &c).await, StatusCode::OK);
    assert_eq!(
        status(&app, "/integration", &c).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(status(&app, "/admin", &c).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn psa_app_only_token_is_app() {
    let app = app().await;
    let c = app_claims();
    assert!(c.get("scp").is_none());
    assert_eq!(c["idtyp"], "app");
    assert_eq!(status(&app, "/integration", &c).await, StatusCode::OK);
    assert_eq!(status(&app, "/tech", &c).await, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn psa_app_only_token_without_integration_role_is_refused() {
    let app = app().await;
    let c = with(app_claims(), "roles", json!(["RMM.Technician"]));
    for path in ["/admin", "/tech", "/integration"] {
        assert_eq!(status(&app, path, &c).await, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn rejected_tokens_get_401_on_every_route() {
    let app = app().await;
    let cases = [
        (
            "unlisted app id",
            with(app_claims(), "azp", json!("psa-app-2")),
        ),
        ("missing azp", without(app_claims(), "azp")),
        (
            "app without integration role",
            with(app_claims(), "roles", json!(["RMM.Admin"])),
        ),
        (
            "scp and idtyp app",
            with(app_claims(), "scp", json!("access_as_user")),
        ),
        (
            "app token oid != sub",
            with(app_claims(), "oid", json!("someone-else")),
        ),
        (
            "wrong tid",
            with(user_claims(), "tid", json!("other-tenant")),
        ),
        ("ver 1.0", with(user_claims(), "ver", json!("1.0"))),
        ("missing tid", without(user_claims(), "tid")),
        ("missing ver", without(user_claims(), "ver")),
        ("missing sub", without(user_claims(), "sub")),
        (
            "wrong tid app",
            with(app_claims(), "tid", json!("other-tenant")),
        ),
        ("missing ver app", without(app_claims(), "ver")),
        ("missing sub app", without(app_claims(), "sub")),
    ];
    for (name, c) in &cases {
        for path in ["/admin", "/tech", "/integration"] {
            assert_eq!(
                status(&app, path, c).await,
                StatusCode::UNAUTHORIZED,
                "{name} on {path}"
            );
        }
    }
}

const KEY_A_PEM: &str = "-----BEGIN RSA PRIVATE KEY-----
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
const KEY_A_N: &str = "nwjZGao2uARmrdBW_iGXPrOmw0RZoMXO2hiNqo3Moq61ByvoOuFnBCcIM5NHrOB9qxvKuhPS2MuzsCpm1PXNC80T_sH28J4XX2-IRFpF8ohQyBN8N6zfoU-iUzRi-r0S63Gh81s2ySEJ2foLkLpPeHEgIQoMbDWH88oPIl76kZfW4rl4KWCd4U3g6ATgDpT1GPeD6btEfAqetPPY8ZMmbwAqtn4x3KrazWuBMAM5PUyVpG8ASe29uGszpsaifMVqICFmc-hjYZ8fQiwCxD1kVXKoEi3x-tP-S06CBQ7ab5OmWJi0HT0spk0KPoelLvsK0KwCiPHPxS7J_uqU2aJaXw";
