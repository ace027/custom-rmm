//! Catalog read over HTTP against a database: all three roles see the listing
//! and nothing signable leaks. Drafts are admin-only and publish only through a
//! catalog-signed upload.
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

async fn api(
    app: &Router,
    method: &str,
    path: &str,
    auth: String,
    body: Value,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(format!("/api/v1/catalog{path}"))
        .header("authorization", auth)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (s, b) = send(app, req).await;
    (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

/// An admin call.
async fn adm(app: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    api(app, method, path, admin(), body).await
}

const DESCRIPTION: &str = "Stops the print spooler.\nWaiting print jobs are removed.";

/// The spooler action as a new draft: it says where it runs and what it does.
fn spooler() -> Value {
    let mut v: Value = serde_json::from_str(SPOOLER).unwrap();
    v["platforms"] = json!(["windows"]);
    v["min_agent_version"] = json!("0.2.0");
    v["description"] = json!(DESCRIPTION);
    v
}

async fn new_draft(app: &Router, def: Value) -> String {
    let (s, d) = adm(app, "POST", "/drafts", json!({ "definition": def })).await;
    assert_eq!(s, StatusCode::CREATED, "{d}");
    assert_eq!((&d["state"], &d["revision"]), (&json!("draft"), &json!(1)));
    format!("/drafts/{}", d["id"].as_str().unwrap())
}

fn unhex(v: &Value) -> Vec<u8> {
    data_encoding::HEXLOWER
        .decode(v.as_str().unwrap().as_bytes())
        .unwrap()
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn draft_to_published(pool: PgPool) {
    let app = setup(pool.clone()).await;
    upload_two(&app).await;

    // An unfinished draft can be saved but not submitted.
    let d = new_draft(&app, json!({"title": "Half done"})).await;
    let (s, v) = adm(&app, "POST", &format!("{d}/validate"), json!({})).await;
    assert_eq!((s, &v["ok"]), (StatusCode::OK, &json!(false)));
    assert!(!v["errors"][0]["message"].as_str().unwrap().is_empty());
    let submit = format!("{d}/submit");
    let (s, _) = adm(&app, "POST", &submit, json!({"revision": 1})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    // Saving needs the current revision.
    let save = json!({"definition": spooler(), "revision": 1});
    let (s, b) = adm(&app, "PUT", &d, save.clone()).await;
    assert_eq!((s, &b["revision"]), (StatusCode::OK, &json!(2)));
    assert_eq!(b["action_id"], "printing.spooler-restart");
    let (s, _) = adm(&app, "PUT", &d, save).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (_, v) = adm(&app, "POST", &format!("{d}/validate"), json!({})).await;
    assert_eq!(v, json!({"ok": true, "errors": []}));

    // A new draft must say where it runs, and need an agent that checks it.
    for (field, value) in [
        ("platforms", json!([])),
        ("platforms", json!(["beos"])),
        ("min_agent_version", json!("0.1.0")),
        ("description", json!("x".repeat(1001))),
    ] {
        let mut def = spooler();
        def[field] = value;
        let bad = new_draft(&app, def).await;
        let (_, v) = adm(&app, "POST", &format!("{bad}/validate"), json!({})).await;
        assert_eq!(v["ok"], false, "{field}");
        let message = v["errors"][0]["message"].as_str().unwrap();
        assert!(
            ["platforms", "beos", "description"]
                .iter()
                .any(|w| message.contains(w)),
            "{message}"
        );
        let (s, _) = adm(
            &app,
            "POST",
            &format!("{bad}/submit"),
            json!({"revision": 1}),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
    }

    // Not signable before submit; stale submit refused.
    let request = format!("{d}/signing-request");
    let (s, _) = adm(&app, "GET", &request, json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = adm(&app, "POST", &submit, json!({"revision": 1})).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // Submit takes the next version, whatever the draft says.
    let (s, b) = adm(&app, "POST", &submit, json!({"revision": 2})).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        (&b["state"], &b["version"]),
        (&json!("submitted"), &json!(3))
    );
    let (s, _) = adm(
        &app,
        "PUT",
        &d,
        json!({"definition": spooler(), "revision": 3}),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = adm(&app, "DELETE", &d, json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // A second draft of the same action has to wait.
    let other = new_draft(&app, spooler()).await;
    let other_submit = format!("{other}/submit");
    let (s, _) = adm(&app, "POST", &other_submit, json!({"revision": 1})).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // The request holds exactly what rmm-sign reads.
    let (s, r) = adm(&app, "GET", &request, json!({})).await;
    assert_eq!(s, StatusCode::OK);
    let keys: Vec<&String> = r.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["format", "manifest", "payload", "previous"]);
    assert_eq!(r["format"], "rmm.signing-request/1");
    let payload = unhex(&r["payload"]);
    let def = Definition::from_envelope_payload(&payload).unwrap();
    assert_eq!(def.version, 3);
    let prev = Envelope::from_bytes(&unhex(&r["previous"])).unwrap();
    let prev = Definition::from_envelope_payload(&prev.payload.0).unwrap();
    assert_eq!(prev.version, 2);
    assert!(Envelope::from_bytes(&unhex(&r["manifest"])).is_ok());

    // Only a catalog signature publishes it.
    let forged = sign_env(TYPE_DEFINITION, payload.clone(), &key(ROOT));
    assert_eq!(
        put(&app, "/api/v1/catalog", forged).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let signed = sign_env(TYPE_DEFINITION, payload, &key(CATALOG));
    assert_eq!(
        put(&app, "/api/v1/catalog", signed.clone()).await,
        StatusCode::CREATED
    );
    assert_eq!(put(&app, "/api/v1/catalog", signed).await, StatusCode::OK);
    let (_, b) = adm(&app, "GET", &d, json!({})).await;
    assert_eq!(b["state"], "published");

    // The listing says where it runs and what it does; earlier versions
    // carry neither.
    let (_, l) = adm(&app, "GET", "", json!({})).await;
    assert_eq!(l[0]["description"], DESCRIPTION);
    assert_eq!(l[1]["description"], Value::Null);
    assert_eq!(l[0]["platforms"], json!(["windows"]));
    assert_eq!(l[1]["platforms"], json!([]));

    // The full definition is readable, and the waiting draft can go on.
    let path = format!("/{}", b["content_id"].as_str().unwrap());
    let (s, b) = adm(&app, "GET", &path, json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["definition"]["steps"][0]["block"], "service.stop");
    let (s, b) = adm(&app, "POST", &other_submit, json!({"revision": 1})).await;
    assert_eq!((s, &b["version"]), (StatusCode::OK, &json!(4)));

    let audited: Vec<String> =
        sqlx::query_scalar("select action from msp.audit_event where action like 'catalog.draft%'")
            .fetch_all(&pool)
            .await
            .unwrap();
    for a in ["create", "save", "submit"] {
        assert!(audited.contains(&format!("catalog.draft_{a}")), "{a}");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn withdraw_reject_and_delete(pool: PgPool) {
    let app = setup(pool).await;
    let d = new_draft(&app, spooler()).await;
    let submit = format!("{d}/submit");
    let withdraw = format!("{d}/withdraw");
    let reject = format!("{d}/reject");
    let (s, _) = adm(&app, "POST", &withdraw, json!({})).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // No manifest is installed and nothing came before: both are left out.
    let (_, b) = adm(&app, "POST", &submit, json!({"revision": 1})).await;
    assert_eq!(b["version"], 1);
    let (_, r) = adm(&app, "GET", &format!("{d}/signing-request"), json!({})).await;
    assert_eq!(
        (&r["previous"], &r["manifest"]),
        (&Value::Null, &Value::Null)
    );

    let (s, b) = adm(&app, "POST", &withdraw, json!({})).await;
    assert_eq!((s, &b["state"]), (StatusCode::OK, &json!("draft")));
    assert_eq!(
        (&b["version"], &b["content_id"]),
        (&Value::Null, &Value::Null)
    );

    let (_, _) = adm(&app, "POST", &submit, json!({"revision": 3})).await;
    let (s, _) = adm(&app, "POST", &reject, json!({"reason": "  "})).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, b) = adm(&app, "POST", &reject, json!({"reason": "wrong service"})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["reject_reason"], "wrong service");
    let (_, l) = adm(&app, "GET", "/drafts", json!({})).await;
    assert_eq!(l[0]["reject_reason"], "wrong service");
    assert!(l[0].get("definition").is_none());

    let (s, _) = adm(&app, "DELETE", &d, json!({})).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = adm(&app, "GET", &d, json!({})).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_version_has_one_content(pool: PgPool) {
    let app = setup(pool).await;
    upload_two(&app).await;
    let changed = definition(|v| v["title"] = json!("Something else"));
    assert_eq!(
        put(&app, "/api/v1/catalog", changed).await,
        StatusCode::CONFLICT
    );
    // The identical definition may be sent again.
    assert_eq!(
        put(&app, "/api/v1/catalog", definition(|_| {})).await,
        StatusCode::OK
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn block_list_describes_the_form(pool: PgPool) {
    let app = setup(pool).await;
    let (s, b) = adm(&app, "GET", "/blocks", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    let blocks = b["blocks"].as_array().unwrap();
    assert_eq!(blocks.len(), 7);
    let args = &blocks.iter().find(|b| b["name"] == "script.run").unwrap()["args"];
    assert_eq!(
        args[0],
        json!({"name": "script", "kind": "string", "required": true, "literal_only": true})
    );
    assert_eq!(args[1]["literal_only"], false);
    assert_eq!(b["platforms"], json!(["windows", "linux", "macos"]));
    assert_eq!(b["limits"]["max_description"], 1000);
    assert_eq!(b["limits"]["lowest_min_agent_version"], "0.2.0");
    let caps = |b: &Value| b["capabilities"].clone();
    assert_eq!(caps(&b)[1]["enabled"], false, "no manifest yet");
    assert_eq!(
        put(&app, "/api/v1/trust/manifest", manifest()).await,
        StatusCode::NO_CONTENT
    );
    let (_, b) = adm(&app, "GET", "/blocks", json!({})).await;
    assert_eq!(
        caps(&b),
        json!([
            {"name": "files.write", "block_capabilities": ["files.write"], "enabled": true},
            {"name": "script", "block_capabilities": ["files.write", "script", "service"], "enabled": false},
            {"name": "service", "block_capabilities": ["files.write", "service"], "enabled": true},
        ])
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn technicians_read_a_signed_definition(pool: PgPool) {
    let app = setup(pool).await;
    upload_two(&app).await;
    let (_, b) = get(&app, "/api/v1/catalog", Some(tech())).await;
    let items: Vec<Value> = serde_json::from_slice(&b).unwrap();
    let path = format!("/{}", items[0]["content_id"].as_str().unwrap());
    for who in [admin(), tech()] {
        let (s, b) = api(&app, "GET", &path, who, json!({})).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(b["definition"]["id"], "printing.spooler-restart");
        assert_eq!(b["definition"]["version"], 2);
        assert!(b.get("envelope").is_none() && b.get("sigs").is_none());
    }
    for who in [psa(), bearer(json!({"roles": []}))] {
        let (s, _) = api(&app, "GET", &path, who, json!({})).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn authoring_is_admin_only(pool: PgPool) {
    let app = setup(pool).await;
    let d = new_draft(&app, spooler()).await;
    let def = json!({"definition": {}, "revision": 1, "reason": "x"});
    let sub = |s: &str| format!("{d}/{s}");
    for (m, p) in [
        ("GET", "/blocks".to_owned()),
        ("GET", "/drafts".to_owned()),
        ("POST", "/drafts".to_owned()),
        ("GET", d.clone()),
        ("PUT", d.clone()),
        ("DELETE", d.clone()),
        ("POST", sub("validate")),
        ("POST", sub("submit")),
        ("POST", sub("withdraw")),
        ("POST", sub("reject")),
        ("GET", sub("signing-request")),
    ] {
        for who in [tech(), psa()] {
            let (s, _) = api(&app, m, &p, who, def.clone()).await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{m} {p}");
        }
    }
    let (_, b) = adm(&app, "GET", &d, json!({})).await;
    assert_eq!(b["revision"], 1);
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
