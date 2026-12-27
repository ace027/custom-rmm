//! Bulk actions over HTTP: dry run, confirmation token, device cap, single
//! client enforcement and staggered per-device dispatch.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use data_encoding::BASE64URL_NOPAD;
use ed25519_dalek::{Signer, SigningKey};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::{AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell::{self, NewCredential};
use rmm_proto::canonical::to_canonical_vec;
use rmm_recipe::definition::{Definition, TYPE_DEFINITION};
use rmm_trust::docs::{Cert, Credential, Role, Technician, TechnicianList, TrustManifest};
use rmm_trust::envelope::{
    ALG_ED25519, ENVELOPE_VERSION, Envelope, SigEntry, TYPE_MANIFEST, TYPE_TECHLIST,
    signing_message,
};
use rmm_trust::keys::{Bytes, PublicKey, Sig64};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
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
            cert(
                &key(CATALOG),
                vec![Role::Catalog, Role::Techlist],
                "catalog",
            ),
            cert(&key(COMMAND), vec![Role::Command], "command"),
        ],
        thresholds: BTreeMap::from([(Role::Catalog, 1), (Role::Command, 1), (Role::Techlist, 1)]),
        revoked_keys: vec![],
        console_rp_id: "console.test".into(),
        console_origins: vec!["https://console.test".into()],
        capability_ceiling: vec!["service".into(), "files.write".into(), "script".into()],
        revocation_mirrors: vec![],
    };
    sign_env(TYPE_MANIFEST, to_canonical_vec(&doc).unwrap(), &key(ROOT))
}

fn definition() -> (Vec<u8>, String) {
    signed(serde_json::from_str(SPOOLER).unwrap())
}

fn signed(def: Definition) -> (Vec<u8>, String) {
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

async fn add_device(pool: &PgPool, client: Uuid, seed: u8) -> (Uuid, Uuid) {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let site =
        match sqlx::query_scalar::<_, Uuid>("select id from tenant.site where client_id = $1")
            .bind(client)
            .fetch_optional(&mut *tx)
            .await
            .unwrap()
        {
            Some(s) => s,
            None => repo::create_site(&mut tx, client, "HQ", "UTC")
                .await
                .unwrap(),
        };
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
            hostname: format!("pc-{seed}"),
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
    (device, agent)
}

struct Ctx {
    pool: PgPool,
    app: Router,
    client: Uuid,
    other_device: Uuid,
    cid: String,
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn put(app: &Router, path: &str, body: Vec<u8>) -> StatusCode {
    let req = Request::put(path)
        .header("authorization", admin())
        .header("content-type", "application/octet-stream")
        .body(Body::from(body))
        .unwrap();
    call(app, req).await.0
}

/// Trust, catalog definition, a client with three devices and another client
/// with one; technician `tech-oid` has no assigned client.
async fn setup(pool: PgPool, cap: Option<usize>) -> Ctx {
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
    let mut state = AppState::new(api_pool, auth, None, roots, "wss://nats.test".into())
        .with_command_key(Some(key(COMMAND)));
    if let Some(cap) = cap {
        state = state.with_bulk_cap(cap);
    }
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let client = repo::create_client(&mut tx, "Acme").await.unwrap();
    let other = repo::create_client(&mut tx, "Other").await.unwrap();
    shell::upsert_technician(&mut tx, "tech-oid", "Tess Tech")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for seed in 1..=3 {
        add_device(&pool, client, seed).await;
    }
    let (other_device, _) = add_device(&pool, other, 9).await;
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
        client,
        other_device,
        cid,
    }
}

async fn post(ctx: &Ctx, path: &str, auth: String, body: Value) -> (StatusCode, Value) {
    let req = Request::post(path)
        .header("authorization", auth)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    call(&ctx.app, req).await
}

fn request(ctx: &Ctx) -> Value {
    json!({"client_id": ctx.client, "definition_content_id": ctx.cid, "params": {}})
}

async fn preview(ctx: &Ctx, body: Value) -> (StatusCode, Value) {
    post(ctx, "/api/v1/bulk-actions/preview", admin(), body).await
}

async fn execute(ctx: &Ctx, mut body: Value, token: &str) -> (StatusCode, Value) {
    body["confirmation_token"] = json!(token);
    post(ctx, "/api/v1/bulk-actions", admin(), body).await
}

async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query(sql).fetch_one(pool).await.unwrap().get(0)
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn preview_lists_devices_and_writes_nothing(pool: PgPool) {
    let ctx = setup(pool, None).await;
    let (s, v) = preview(&ctx, request(&ctx)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["count"], 3);
    assert_eq!(v["cap"], 50);
    assert!(!v["confirmation_token"].as_str().unwrap().is_empty());
    assert_eq!(
        count(&ctx.pool, "select count(*) from tenant.action_run").await,
        0
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn execute_dispatches_staggered_audited_runs(pool: PgPool) {
    let ctx = setup(pool, None).await;
    let (_, v) = preview(&ctx, request(&ctx)).await;
    let token = v["confirmation_token"].as_str().unwrap();
    let (s, r) = execute(&ctx, request(&ctx), token).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{r}");
    assert_eq!(r["count"], 3);
    let bulk_id = r["bulk_id"].as_str().unwrap().to_owned();

    let audits = "select count(*) from msp.audit_event where action = 'action.issue'";
    for _ in 0..50 {
        if count(&ctx.pool, audits).await == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let runs = sqlx::query(
        "select agent_id, created_at from tenant.action_run where client_id = $1 order by created_at",
    )
    .bind(ctx.client)
    .fetch_all(&ctx.pool)
    .await
    .unwrap();
    assert_eq!(runs.len(), 3);
    let mut agents: Vec<Uuid> = runs.iter().map(|r| r.get("agent_id")).collect();
    agents.sort();
    agents.dedup();
    assert_eq!(agents.len(), 3);
    let times: Vec<DateTime<Utc>> = runs.iter().map(|r| r.get("created_at")).collect();
    for w in times.windows(2) {
        assert!(
            w[1].timestamp_millis() - w[0].timestamp_millis() >= 200,
            "not staggered: {w:?}"
        );
    }
    let tagged = sqlx::query(
        "select count(*) from msp.audit_event where action = 'action.issue' and detail->>'bulk_id' = $1",
    )
    .bind(&bulk_id)
    .fetch_one(&ctx.pool)
    .await
    .unwrap()
    .get::<i64, _>(0);
    assert_eq!(tagged, 3);
    assert_eq!(
        count(
            &ctx.pool,
            "select count(*) from msp.audit_event where action = 'action.bulk'"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn execute_needs_a_valid_current_token(pool: PgPool) {
    let ctx = setup(pool, None).await;
    let (_, v) = preview(&ctx, request(&ctx)).await;
    let token = v["confirmation_token"].as_str().unwrap();

    // Missing token.
    let (s, _) = post(&ctx, "/api/v1/bulk-actions", admin(), request(&ctx)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // Malformed token.
    let (s, _) = execute(&ctx, request(&ctx), "nope").await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // Altered tag.
    let mut raw = BASE64URL_NOPAD.decode(token.as_bytes()).unwrap();
    *raw.last_mut().unwrap() ^= 1;
    let (s, _) = execute(&ctx, request(&ctx), &BASE64URL_NOPAD.encode(&raw)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    // Device set changed after the preview.
    add_device(&ctx.pool, ctx.client, 4).await;
    let (s, _) = execute(&ctx, request(&ctx), token).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(
        count(&ctx.pool, "select count(*) from tenant.action_run").await,
        0
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn devices_that_cannot_run_it_are_skipped(pool: PgPool) {
    // The cap counts only devices the action runs on.
    let ctx = setup(pool, Some(1)).await;
    let mut def: Value = serde_json::from_str(SPOOLER).unwrap();
    def["version"] = json!(2);
    def["platforms"] = json!(["windows"]);
    def["min_agent_version"] = json!("0.2.0");
    let (env, cid) = signed(serde_json::from_value(def).unwrap());
    assert_eq!(
        put(&ctx.app, "/api/v1/catalog", env).await,
        StatusCode::CREATED
    );
    let mut req = request(&ctx);
    req["definition_content_id"] = json!(cid);

    // Every agent is still 0.1.0.
    let (s, v) = preview(&ctx, req.clone()).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v.to_string().contains("needs agent 0.2.0"), "{v}");

    for sql in [
        "update tenant.agent set version = '0.2.0' where nkey in ('nkey-1', 'nkey-2')",
        "update tenant.device set os_family = 'linux' where hostname = 'pc-2'",
    ] {
        sqlx::query(sql).execute(&ctx.pool).await.unwrap();
    }
    let (s, v) = preview(&ctx, req.clone()).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(
        (&v["count"], &v["devices"][0]["hostname"]),
        (&json!(1), &json!("pc-1"))
    );
    let mut skipped: Vec<(&str, &str)> = v["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["hostname"].as_str().unwrap(),
                d["reason"].as_str().unwrap(),
            )
        })
        .collect();
    skipped.sort();
    assert_eq!(skipped.len(), 2);
    assert!(
        skipped[0].0 == "pc-2" && skipped[0].1.contains("linux"),
        "{v}"
    );
    assert!(
        skipped[1].0 == "pc-3" && skipped[1].1.contains("0.2.0"),
        "{v}"
    );

    // Execute runs on the previewed device only.
    let token = v["confirmation_token"].as_str().unwrap();
    let (s, r) = execute(&ctx, req, token).await;
    assert_eq!((s, &r["count"]), (StatusCode::ACCEPTED, &json!(1)), "{r}");
    assert_eq!(r["agent_ids"][0], v["devices"][0]["agent_id"]);
}

/// A signed technician list naming one technician with one key.
fn techlist(seq: u64, tech_id: &str, client: Uuid, cred_id: &[u8]) -> Vec<u8> {
    let doc = TechnicianList {
        seq,
        issued_at: now() - 100,
        expires_at: now() + 86_400,
        techs: vec![Technician {
            tech_id: tech_id.into(),
            client_scope: vec![client.to_string()],
            perms: vec!["shell".into()],
            creds: vec![Credential {
                cred_id: Bytes(cred_id.to_vec()),
                alg: -7,
                cose_pubkey: Bytes(vec![1; 77]),
                aaguid: Bytes(vec![0x42; 16]),
            }],
        }],
    };
    sign_env(
        TYPE_TECHLIST,
        to_canonical_vec(&doc).unwrap(),
        &key(CATALOG),
    )
}

/// Script actions follow the SYSTEM shell rule on every route; others do not.
#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn scripts_need_the_right_to_a_system_shell(pool: PgPool) {
    const CRED: &[u8] = &[7; 32];
    let ctx = setup(pool, None).await;
    let mut def: Value = serde_json::from_str(SPOOLER).unwrap();
    def["id"] = json!("test.script");
    def["capability"] = json!("script");
    def["platforms"] = json!(["windows"]);
    def["min_agent_version"] = json!("0.3.0");
    def["steps"] = json!([{"block": "script.run", "args": {
        "script": {"lit": "$ErrorActionPreference = 'Stop'\nGet-Date"},
        "timeout_s": {"lit": 30},
    }}]);
    let (env, cid) = signed(serde_json::from_value(def).unwrap());
    let stored = put(&ctx.app, "/api/v1/catalog", env).await;
    assert_eq!(stored, StatusCode::CREATED);
    sqlx::query("update tenant.agent set version = '0.3.0'")
        .execute(&ctx.pool)
        .await
        .unwrap();
    let agent: Uuid =
        sqlx::query_scalar("select id from tenant.agent where client_id = $1 limit 1")
            .bind(ctx.client)
            .fetch_one(&ctx.pool)
            .await
            .unwrap();
    let mut script = request(&ctx);
    script["definition_content_id"] = json!(cid);

    // Preview, execute and single run, as `who`.
    let all = async |who: fn() -> String, body: &Value| {
        let single = format!("/api/v1/agents/{agent}/actions");
        let (p, v) = post(&ctx, "/api/v1/bulk-actions/preview", who(), body.clone()).await;
        let mut run = body.clone();
        run["confirmation_token"] = v["confirmation_token"].clone();
        if run["confirmation_token"].is_null() {
            run["confirmation_token"] = json!("none");
        }
        let (e, _) = post(&ctx, "/api/v1/bulk-actions", who(), run).await;
        let one = json!({"definition_content_id": body["definition_content_id"], "params": {}});
        let (s, _) = post(&ctx, &single, who(), one).await;
        [p, e, s]
    };
    let no = [StatusCode::FORBIDDEN; 3];
    let yes = [StatusCode::OK, StatusCode::ACCEPTED, StatusCode::ACCEPTED];
    let tess: fn() -> String = || tech(PSA);

    // An admin has no key and is not on the list; other actions still work.
    assert_eq!(all(admin, &script).await, no, "admin");
    assert_eq!(all(admin, &request(&ctx)).await, yes, "ordinary action");

    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::add_technician_client(&mut tx, "tech-oid", ctx.client)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(all(tess, &script).await, no, "no key");
    assert_eq!(all(tess, &request(&ctx)).await, yes, "ordinary action");

    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let key = NewCredential {
        cred_id: CRED.to_vec(),
        tech_id: "tech-oid".into(),
        alg: -7,
        cose_pubkey: vec![1; 77],
        aaguid: vec![0x42; 16],
        sign_count: 0,
        attestation_fmt: "packed".into(),
    };
    assert!(shell::insert_credential(&mut tx, key).await.unwrap());
    tx.commit().await.unwrap();
    assert_eq!(all(tess, &script).await, no, "no signed list");

    let other = Uuid::from_u128(5);
    for (seq, list, want, why) in [
        (
            1,
            techlist(1, "someone", ctx.client, CRED),
            no,
            "not listed",
        ),
        (2, techlist(2, "tech-oid", other, CRED), no, "other client"),
        (
            3,
            techlist(3, "tech-oid", ctx.client, &[8; 32]),
            no,
            "other key",
        ),
        (4, techlist(4, "tech-oid", ctx.client, CRED), yes, "listed"),
    ] {
        let s = put(&ctx.app, "/api/v1/trust/techlist", list).await;
        assert_eq!(s, StatusCode::NO_CONTENT, "list {seq}");
        assert_eq!(all(tess, &script).await, want, "{why}");
    }
    // The list does not help someone else.
    assert_eq!(all(admin, &script).await, no, "admin");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn token_is_single_use(pool: PgPool) {
    let ctx = setup(pool, None).await;
    let (_, v) = preview(&ctx, request(&ctx)).await;
    let token = v["confirmation_token"].as_str().unwrap();
    let (s, _) = execute(&ctx, request(&ctx), token).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let (s, _) = execute(&ctx, request(&ctx), token).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(
        count(
            &ctx.pool,
            "select count(*) from msp.audit_event where action = 'action.bulk'"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn cap_and_client_rules(pool: PgPool) {
    let ctx = setup(pool, Some(2)).await;
    let (s, _) = preview(&ctx, request(&ctx)).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "over the cap");

    let mut body = request(&ctx);
    body["device_ids"] = json!([ctx.other_device]);
    let (s, _) = preview(&ctx, body).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "other client's device");

    let mut body = request(&ctx);
    body["device_ids"] = json!([]);
    let (s, _) = preview(&ctx, body).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "empty device_ids");

    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    repo::set_client_status(&mut tx, ctx.client, "disabled")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (s, _) = preview(&ctx, request(&ctx)).await;
    assert_eq!(s, StatusCode::CONFLICT, "disabled client");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn caller_rules(pool: PgPool) {
    let ctx = setup(pool, None).await;
    let (s, _) = post(
        &ctx,
        "/api/v1/bulk-actions/preview",
        tech(PSA),
        request(&ctx),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "technician without the client");

    let app_token = bearer(json!({"idtyp": "app", "azp": PSA, "roles": ["RMM.Integration"]}));
    let (s, _) = post(
        &ctx,
        "/api/v1/bulk-actions/preview",
        app_token,
        request(&ctx),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "app token");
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
