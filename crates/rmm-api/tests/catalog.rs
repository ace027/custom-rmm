//! Catalog read over HTTP against a database: all three roles see the listing
//! and nothing signable leaks.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_proto::canonical::to_canonical_vec;
use rmm_recipe::definition::{Definition, TYPE_DEFINITION};
use rmm_trust::docs::{Cert, Role, TrustManifest};
use rmm_trust::envelope::{
    ALG_ED25519, ENVELOPE_VERSION, Envelope, SigEntry, TYPE_MANIFEST, signing_message,
};
use rmm_trust::keys::{Bytes, PublicKey, Sig64};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::chrono::Utc;
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const APP_ID: &str = "app-1";
const SPOOLER: &str = include_str!("../../../catalog/printing.spooler-restart.json");
const ROOT: u8 = 7;
const CATALOG: u8 = 8;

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
    let k = key(CATALOG);
    let doc = TrustManifest {
        seq: 1,
        issued_at: now() - 100,
        expires_at: now() + 30 * 86_400,
        root_keys: vec![Bytes(public(&key(ROOT)).to_bytes().to_vec())],
        root_threshold: 1,
        certs: vec![Cert {
            key_id: public(&k).key_id(),
            pubkey: Bytes(public(&k).to_bytes().to_vec()),
            alg: ALG_ED25519.to_owned(),
            roles: vec![Role::Catalog],
            not_before: now() - 1000,
            not_after: now() + 86_400,
            label: "catalog".to_owned(),
        }],
        thresholds: BTreeMap::from([(Role::Catalog, 1)]),
        revoked_keys: vec![],
        console_rp_id: "console.test".into(),
        console_origins: vec!["https://console.test".into()],
        capability_ceiling: vec!["service".into(), "files.write".into()],
        revocation_mirrors: vec![],
    };
    sign_env(TYPE_MANIFEST, to_canonical_vec(&doc).unwrap(), &key(ROOT))
}

fn definition(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut v: Value = serde_json::from_str(SPOOLER).unwrap();
    edit(&mut v);
    let def: Definition = serde_json::from_value(v).unwrap();
    sign_env(TYPE_DEFINITION, def.to_canonical().unwrap(), &key(CATALOG))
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

fn tech() -> String {
    bearer(json!({"sub": "tech-1", "oid": "tech-1", "roles": ["RMM.Technician"]}))
}

fn psa() -> String {
    bearer(json!({"idtyp": "app", "azp": APP_ID, "roles": ["RMM.Integration"]}))
}

async fn setup(pool: PgPool) -> Router {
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
    let roots = TrustRoots {
        keys: vec![public(&key(ROOT)).to_bytes()],
        threshold: 1,
    };
    let state = AppState::new(api_pool, auth, None, roots, "wss://nats.test".into());
    rmm_api::router(state)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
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
    send(app, req).await.0
}

async fn get(app: &Router, path: &str, auth: Option<String>) -> (StatusCode, Vec<u8>) {
    let mut req = Request::get(path);
    if let Some(a) = auth {
        req = req.header("authorization", a);
    }
    send(app, req.body(Body::empty()).unwrap()).await
}

async fn upload_two(app: &Router) {
    assert_eq!(
        put(app, "/api/v1/trust/manifest", manifest()).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        put(app, "/api/v1/catalog", definition(|_| {})).await,
        StatusCode::CREATED
    );
    let v2 = definition(|v| {
        v["version"] = json!(2);
        v["params"] =
            json!([{"name": "wait", "kind": "int", "required": false, "min": 1, "max": 9}]);
    });
    assert_eq!(put(app, "/api/v1/catalog", v2).await, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn lists_for_all_roles_without_signable_material(pool: PgPool) {
    let app = setup(pool).await;
    // empty catalog
    let (s, b) = get(&app, "/api/v1/catalog", Some(admin())).await;
    assert_eq!((s, b.as_slice()), (StatusCode::OK, b"[]".as_slice()));

    upload_two(&app).await;
    for who in [admin(), tech(), psa()] {
        let (s, b) = get(&app, "/api/v1/catalog", Some(who)).await;
        assert_eq!(s, StatusCode::OK);
        let raw = String::from_utf8(b.clone()).unwrap();
        for k in ["envelope", "sigs", "payload", "uploaded_by"] {
            assert!(!raw.contains(k), "{k} leaked: {raw}");
        }
        let items: Vec<Value> = serde_json::from_slice(&b).unwrap();
        assert_eq!(items.len(), 2);
        // version desc within one id
        assert_eq!(items[0]["version"], 2);
        assert_eq!(items[1]["version"], 1);
        assert_eq!(items[0]["id"], "printing.spooler-restart");
        assert_eq!(items[0]["capability"], "service");
        assert_eq!(
            items[0]["title"],
            "Restart the print spooler and clear its queue"
        );
        assert_eq!(items[0]["params"][0]["name"], "wait");
        assert_eq!(items[1]["params"], json!([]));
        assert_eq!(items[0]["content_id"].as_str().unwrap().len(), 64);
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn filters_and_rejects(pool: PgPool) {
    let app = setup(pool).await;
    upload_two(&app).await;

    let (s, b) = get(
        &app,
        "/api/v1/catalog?id=printing.spooler-restart",
        Some(tech()),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(serde_json::from_slice::<Vec<Value>>(&b).unwrap().len(), 2);
    let (s, b) = get(&app, "/api/v1/catalog?id=nope", Some(admin())).await;
    assert_eq!((s, b.as_slice()), (StatusCode::OK, b"[]".as_slice()));

    for bad in ["Upper", "a%20b", "a%2Fb", &"a".repeat(129)] {
        let (s, _) = get(&app, &format!("/api/v1/catalog?id={bad}"), Some(admin())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (s, _) = get(&app, "/api/v1/catalog?id=", Some(admin())).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, _) = get(&app, "/api/v1/catalog", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = get(&app, "/api/v1/catalog", Some(bearer(json!({"roles": []})))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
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
