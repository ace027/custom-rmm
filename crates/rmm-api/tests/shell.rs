//! Shell grant and open endpoints, against a database. The published
//! `ShellOpen` is verified with the same trust code the agent runs. NATS is not
//! needed: without a client the handlers skip the publish step and the tests
//! take the signed command from `open_session`'s return value.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use p256::ecdsa::{DerSignature, SigningKey as P256Key};
use rmm_api::auth::{AuthConfig, Authenticator, Claims, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::recording_crypto::RecordingKeys;
use rmm_api::shell::{OpenRequest, open_session, ticket_hash};
use rmm_api::{ApiError, AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell::{self, NewCredential, NewShellSession};
use rmm_proto::canonical::to_canonical_vec;
use rmm_proto::subjects::sid_from_grant_id;
use rmm_trust::docs::{
    ArtifactRevocations, Cert, CommandBody, Role, RunAs, ShellGrant, TrustManifest, decode_doc,
};
use rmm_trust::envelope::{
    ALG_ED25519, ENVELOPE_VERSION, Envelope, SigEntry, TYPE_MANIFEST, TYPE_REVOCATIONS,
    signing_message,
};
use rmm_trust::keys::{Bytes, PublicKey, Sig64};
use rmm_trust::store::{Clock, DocKind, ReplayCache, SeqStore, TrustStore};
use rmm_trust::webauthn::{Assertion, Expected, parse_cose_key, shell_challenge, verify_assertion};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::types::chrono::Utc;
use sqlx::{PgPool, Row};
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const RP_ID: &str = "console.test";
const ORIGIN: &str = "https://console.test";
const TECH: &str = "tech-1";
const APP_ID: &str = "app-1";

fn now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap()
}

fn b64(b: &[u8]) -> String {
    data_encoding::BASE64URL_NOPAD.encode(b)
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public(k: &SigningKey) -> PublicKey {
    PublicKey::from_bytes(&k.verifying_key().to_bytes()).unwrap()
}

const ROOT: u8 = 7;
const CATALOG: u8 = 8;
const COMMAND: u8 = 9;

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
                vec![Role::Catalog, Role::ArtifactRevoke],
                "catalog",
            ),
            cert(&key(COMMAND), vec![Role::Command], "command"),
        ],
        thresholds: BTreeMap::from([
            (Role::Catalog, 1),
            (Role::ArtifactRevoke, 1),
            (Role::Command, 1),
        ]),
        revoked_keys: vec![],
        console_rp_id: RP_ID.into(),
        console_origins: vec![ORIGIN.into()],
        capability_ceiling: vec!["service".into(), "files.write".into()],
        revocation_mirrors: vec![],
    };
    sign_env(TYPE_MANIFEST, to_canonical_vec(&doc).unwrap(), &key(ROOT))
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

fn revocations() -> Vec<u8> {
    let doc = ArtifactRevocations {
        seq: 1,
        issued_at: now() - 100,
        expires_at: now() + 86_400,
        revoked_hashes: vec![],
    };
    sign_env(
        TYPE_REVOCATIONS,
        to_canonical_vec(&doc).unwrap(),
        &key(CATALOG),
    )
}

// ------------------------------------------------------- the authenticator

fn cred_key() -> P256Key {
    P256Key::from_slice(&[21; 32]).unwrap()
}

const CRED_ID: [u8; 32] = [0xc1; 32];

fn cose_es256(k: &P256Key) -> Vec<u8> {
    use ciborium::Value as Cbor;
    let point = k.verifying_key().to_sec1_point(false);
    let bytes = point.as_bytes();
    let map = Cbor::Map(vec![
        (Cbor::Integer(1.into()), Cbor::Integer(2.into())),
        (Cbor::Integer(3.into()), Cbor::Integer((-7).into())),
        (Cbor::Integer((-1).into()), Cbor::Integer(1.into())),
        (
            Cbor::Integer((-2).into()),
            Cbor::Bytes(bytes[1..33].to_vec()),
        ),
        (
            Cbor::Integer((-3).into()),
            Cbor::Bytes(bytes[33..65].to_vec()),
        ),
    ]);
    let mut out = Vec::new();
    ciborium::ser::into_writer(&map, &mut out).unwrap();
    out
}

/// What `navigator.credentials.get` returns for `challenge`, signed by `signer`.
fn assertion_for(signer: &P256Key, challenge: &[u8], flags: u8) -> Assertion {
    let mut ad = Sha256::digest(RP_ID.as_bytes()).to_vec();
    ad.push(flags);
    ad.extend_from_slice(&7u32.to_be_bytes());
    let client_data = serde_json::to_vec(&json!({
        "type": "webauthn.get", "challenge": b64(challenge), "origin": ORIGIN, "crossOrigin": false
    }))
    .unwrap();
    let mut msg = ad.clone();
    msg.extend_from_slice(&Sha256::digest(&client_data));
    let sig: DerSignature = signer.sign(&msg);
    Assertion {
        authenticator_data: ad,
        client_data_json: client_data,
        signature: sig.as_bytes().to_vec(),
    }
}

fn open_body(a: &Assertion) -> OpenRequest {
    OpenRequest {
        credential_id_b64url: b64(&CRED_ID),
        authenticator_data_b64url: b64(&a.authenticator_data),
        client_data_json_b64url: b64(&a.client_data_json),
        signature_b64url: b64(&a.signature),
    }
}

fn open_json(a: &Assertion) -> Value {
    json!({
        "credential_id_b64url": b64(&CRED_ID),
        "authenticator_data_b64url": b64(&a.authenticator_data),
        "client_data_json_b64url": b64(&a.client_data_json),
        "signature_b64url": b64(&a.signature),
    })
}

// -------------------------------------------------------------- the harness

struct Ctx {
    pool: PgPool,
    app: Router,
    state: AppState,
    client: Uuid,
    agent: Uuid,
}

fn dev_auth() -> Authenticator {
    Authenticator::from_config(AuthConfig {
        tenant_id: None,
        audience: AUD.into(),
        allow_dev: true,
        dev_pubkey_pem: Some(DEV_PUB.as_bytes().to_vec()),
    })
    .unwrap()
    .with_integration_app_ids([APP_ID])
}

/// A dev app token (client credentials) for the Integration application.
fn app_token(sub: &str) -> String {
    let c = json!({"iss": DEV_ISSUER, "aud": AUD, "exp": now() + 600, "sub": sub,
        "oid": sub, "idtyp": "app", "azp": APP_ID, "roles": ["RMM.Integration"]});
    let k = EncodingKey::from_rsa_der(&rsa_private_der_from_pem(DEV_KEY.as_bytes()).unwrap());
    format!(
        "Bearer {}",
        encode(&Header::new(Algorithm::RS256), &c, &k).unwrap()
    )
}

fn token(sub: &str, roles: &[&str]) -> String {
    let c = json!({"iss": DEV_ISSUER, "aud": AUD, "exp": now() + 600, "sub": sub,
        "oid": sub, "name": "Tech One", "roles": roles});
    let k = EncodingKey::from_rsa_der(&rsa_private_der_from_pem(DEV_KEY.as_bytes()).unwrap());
    format!(
        "Bearer {}",
        encode(&Header::new(Algorithm::RS256), &c, &k).unwrap()
    )
}

fn claims(sub: &str) -> Claims {
    Claims {
        sub: sub.into(),
        oid: sub.into(),
        name: "Tech One".into(),
        roles: vec![],
    }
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

/// A database with a trusted manifest, one agent and technician `tech-1` with
/// one credential, not yet assigned to any client.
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
    let roots = TrustRoots {
        keys: vec![public(&key(ROOT)).to_bytes()],
        threshold: 1,
    };
    let state = AppState::new(api_pool, dev_auth(), None, roots, "wss://nats.test".into())
        .with_attestation(None)
        .with_command_key(Some(key(COMMAND)));
    let (client, agent) = seed_agent(&pool, "Acme", 1).await;

    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, TECH, "Tech One")
        .await
        .unwrap();
    assert!(
        shell::insert_credential(
            &mut tx,
            NewCredential {
                cred_id: CRED_ID.to_vec(),
                tech_id: TECH.into(),
                alg: -7,
                cose_pubkey: cose_es256(&cred_key()),
                aaguid: vec![0x42; 16],
                sign_count: 0,
                attestation_fmt: "packed".into(),
            },
        )
        .await
        .unwrap()
    );
    tx.commit().await.unwrap();

    let ctx = Ctx {
        pool,
        app: rmm_api::router(state.clone()),
        state,
        client,
        agent,
    };
    let req = Request::put("/api/v1/trust/manifest")
        .header("authorization", token("admin", &["RMM.Admin"]))
        .header("content-type", "application/octet-stream")
        .body(Body::from(manifest()))
        .unwrap();
    assert_eq!(call(&ctx.app, req).await.0, StatusCode::NO_CONTENT);
    ctx
}

async fn link_technician(ctx: &Ctx) {
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    assert!(
        shell::add_technician_client(&mut tx, TECH, ctx.client)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, Vec<u8>) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, body.to_vec())
}

async fn post(ctx: &Ctx, path: &str, auth: String, body: Value) -> (StatusCode, Value) {
    let req = Request::post(path)
        .header("authorization", auth)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (s, b) = call(&ctx.app, req).await;
    (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

async fn grant(ctx: &Ctx, body: Value) -> (StatusCode, Value) {
    post(
        ctx,
        &format!("/api/v1/agents/{}/shell", ctx.agent),
        token(TECH, &["RMM.Technician"]),
        body,
    )
    .await
}

/// A fresh grant: its id and challenge.
async fn fresh_grant(ctx: &Ctx) -> (Vec<u8>, Vec<u8>, Value) {
    let (s, g) = grant(ctx, json!({"shell": "sh"})).await;
    assert_eq!(s, StatusCode::CREATED, "{g}");
    let id = data_encoding::BASE64URL_NOPAD
        .decode(g["grant_id_b64url"].as_str().unwrap().as_bytes())
        .unwrap();
    let challenge = data_encoding::BASE64URL_NOPAD
        .decode(g["challenge_b64url"].as_str().unwrap().as_bytes())
        .unwrap();
    (id, challenge, g)
}

async fn status_of(ctx: &Ctx, grant_id: &[u8]) -> String {
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::shell_session(&mut tx, grant_id)
        .await
        .unwrap()
        .unwrap()
        .status
}

async fn count(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query(sql).fetch_one(pool).await.unwrap().get(0)
}

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> u64 {
        now()
    }
}

#[derive(Default)]
struct Seqs(HashMap<DocKind, (u64, [u8; 32])>);

impl SeqStore for Seqs {
    fn get(&self, kind: DocKind) -> Option<(u64, [u8; 32])> {
        self.0.get(&kind).copied()
    }
    fn put(&mut self, kind: DocKind, seq: u64, id: [u8; 32]) {
        self.0.insert(kind, (seq, id));
    }
}

#[derive(Default)]
struct Replay(HashSet<Vec<u8>>);

impl ReplayCache for Replay {
    fn seen(&mut self, cmd_id: &[u8], _expires_at: u64) -> bool {
        !self.0.insert(cmd_id.to_vec())
    }
}

// ------------------------------------------------------------------- tests

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn out_of_scope_technician_gets_403(pool: PgPool) {
    let ctx = setup(pool).await;
    for shell in ["sh", "tools"] {
        let (s, _) = grant(&ctx, json!({"shell": shell})).await;
        assert_eq!(
            s,
            StatusCode::FORBIDDEN,
            "technician has no client assigned"
        );
    }
    // An unknown agent answers the same: no existence oracle.
    let (s, _) = post(
        &ctx,
        &format!("/api/v1/agents/{}/shell", Uuid::new_v4()),
        token(TECH, &["RMM.Technician"]),
        json!({"shell": "sh"}),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // A technician with no credential, even in scope, gets nothing.
    link_technician(&ctx).await;
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, "nobody", "Nobody")
        .await
        .unwrap();
    assert!(
        shell::add_technician_client(&mut tx, "nobody", ctx.client)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let (s, _) = post(
        &ctx,
        &format!("/api/v1/agents/{}/shell", ctx.agent),
        token("nobody", &["RMM.Technician"]),
        json!({"shell": "sh"}),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(
        count(&ctx.pool, "select count(*) from tenant.shell_session").await,
        0
    );
    // In scope with a credential: granted.
    let (s, g) = grant(&ctx, json!({"shell": "sh"})).await;
    assert_eq!(s, StatusCode::CREATED, "{g}");
    assert_eq!(g["rp_id"], RP_ID);
    assert_eq!(g["allow_credentials"], json!([b64(&CRED_ID)]));
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn only_technicians_and_admins_may_grant_or_open(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (_, challenge, g) = fresh_grant(&ctx).await;
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let open_path = format!(
        "/api/v1/shell-sessions/{}/open",
        g["grant_id_b64url"].as_str().unwrap()
    );
    let grant_path = format!("/api/v1/agents/{}/shell", ctx.agent);
    // Same subject as the assigned technician, but no role / the app role.
    for auth in [
        token(TECH, &[]),
        token(TECH, &["RMM.Integration"]),
        app_token(TECH),
    ] {
        let (s, _) = post(&ctx, &grant_path, auth.clone(), json!({"shell": "sh"})).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "grant");
        let (s, _) = post(&ctx, &open_path, auth, open_json(&a)).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "open");
    }
    // Nothing was consumed: the real technician can still open.
    let (s, v) = post(
        &ctx,
        &open_path,
        token(TECH, &["RMM.Technician"]),
        open_json(&a),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn grant_limits_and_challenge(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    for body in [
        json!({"shell": "sh", "max_duration_secs": 14_401}),
        json!({"shell": "sh", "max_duration_secs": 0}),
        json!({"shell": "zsh"}),
        json!({"shell": "sh", "credential_id_b64url": b64(&[1, 2, 3])}),
        json!({"shell": "sh", "surprise": true}),
        json!({"shell": "sh", "run_as": "root"}),
    ] {
        let (s, v) = grant(&ctx, body.clone()).await;
        assert!(
            s == StatusCode::BAD_REQUEST || s == StatusCode::UNPROCESSABLE_ENTITY,
            "{body} -> {s} {v}"
        );
    }
    let (s, _) = grant(&ctx, json!({"shell": "sh", "max_duration_secs": 14_400})).await;
    assert_eq!(s, StatusCode::CREATED);
    let (id, challenge, g) = fresh_grant(&ctx).await;

    // The stored grant is the one the challenge commits to.
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let row = shell::shell_session(&mut tx, &id).await.unwrap().unwrap();
    assert_eq!(row.status, "pending");
    assert_eq!(row.max_duration, 3600);
    assert_eq!(challenge, shell_challenge(&row.grant_cbor));
    assert_eq!(g["grant_cbor_b64url"], b64(&row.grant_cbor));
    let parsed: ShellGrant = decode_doc(&row.grant_cbor).unwrap();
    assert_eq!(parsed.cred_id.0, CRED_ID.to_vec());
    assert_eq!(parsed.tech_id, TECH);
    assert_eq!(parsed.agent_id, ctx.agent.to_string());
    assert_eq!(parsed.client_id, ctx.client.to_string());
    assert_eq!(parsed.open_by - parsed.issued_at, 60);
    assert!(parsed.record);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn run_as_is_granted_stored_and_audited(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    for (body, want, in_grant) in [
        (json!({"shell": "cmd"}), "system", None),
        (json!({"shell": "cmd", "run_as": "system"}), "system", None),
        (
            json!({"shell": "cmd", "run_as": "user"}),
            "user",
            Some(RunAs::User),
        ),
    ] {
        let (s, g) = grant(&ctx, body).await;
        assert_eq!(s, StatusCode::CREATED, "{g}");
        let decode = |k: &str| {
            data_encoding::BASE64URL_NOPAD
                .decode(g[k].as_str().unwrap().as_bytes())
                .unwrap()
        };
        let id = decode("grant_id_b64url");
        let parsed: ShellGrant = decode_doc(&decode("grant_cbor_b64url")).unwrap();
        assert_eq!(parsed.run_as, in_grant);

        let a = assertion_for(&cred_key(), &decode("challenge_b64url"), 0x05);
        let grant_id: [u8; 16] = id.as_slice().try_into().unwrap();
        open_session(&ctx.state, &claims(TECH), &grant_id, &open_body(&a))
            .await
            .unwrap();
        let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
            .await
            .unwrap();
        let row = shell::shell_session(&mut tx, &id).await.unwrap().unwrap();
        assert_eq!(row.run_as, want);
        drop(tx);
        for action in ["shell.grant", "shell.open"] {
            let detail: Value = sqlx::query(
                "select detail from msp.audit_event where action = $1 and detail->>'session_id' = $2",
            )
            .bind(action)
            .bind(sid_from_grant_id(&id))
            .fetch_one(&ctx.pool)
            .await
            .unwrap()
            .get(0);
            assert_eq!(detail["run_as"], want, "{action}");
        }
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn several_credentials_need_an_explicit_choice(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    assert!(
        shell::insert_credential(
            &mut tx,
            NewCredential {
                cred_id: vec![0xc2; 32],
                tech_id: TECH.into(),
                alg: -7,
                cose_pubkey: cose_es256(&P256Key::from_slice(&[22; 32]).unwrap()),
                aaguid: vec![0x42; 16],
                sign_count: 0,
                attestation_fmt: "packed".into(),
            },
        )
        .await
        .unwrap()
    );
    tx.commit().await.unwrap();
    let (s, _) = grant(&ctx, json!({"shell": "sh"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, g) = grant(
        &ctx,
        json!({"shell": "sh", "credential_id_b64url": b64(&CRED_ID)}),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{g}");
    assert_eq!(g["allow_credentials"], json!([b64(&CRED_ID)]));
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn open_twice_is_409(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (id, challenge, g) = fresh_grant(&ctx).await;
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let path = format!(
        "/api/v1/shell-sessions/{}/open",
        g["grant_id_b64url"].as_str().unwrap()
    );

    let (s, v) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(&a)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["session_id"], sid_from_grant_id(&id));
    let ticket = v["ws_ticket"].as_str().unwrap();
    assert_eq!(
        v["ws_url"],
        format!(
            "/api/v1/shell-sessions/{}/ws?ticket={ticket}",
            sid_from_grant_id(&id)
        )
    );
    assert_eq!(status_of(&ctx, &id).await, "opening");

    let (s, _) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(&a)).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(
        count(&ctx.pool, "select count(*) from tenant.shell_ws_ticket").await,
        1
    );

    // The ticket works exactly once.
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let hash = ticket_hash(ticket);
    assert!(
        shell::consume_ws_ticket(&mut tx, &hash)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        shell::consume_ws_ticket(&mut tx, &hash)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn someone_elses_grant_is_404(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (_, challenge, g) = fresh_grant(&ctx).await;
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let path = format!(
        "/api/v1/shell-sessions/{}/open",
        g["grant_id_b64url"].as_str().unwrap()
    );
    let (s, _) = post(
        &ctx,
        &path,
        token("tech-2", &["RMM.Technician"]),
        open_json(&a),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn expired_grant_is_410(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let t = now();
    let grant_id = [0x77u8; 16];
    let grant = ShellGrant {
        grant_id: Bytes(grant_id.to_vec()),
        agent_id: ctx.agent.to_string(),
        client_id: ctx.client.to_string(),
        tech_id: TECH.into(),
        cred_id: Bytes(CRED_ID.to_vec()),
        issued_at: t - 100,
        open_by: t - 40,
        max_duration: 60,
        shell: "sh".into(),
        record: true,
        e2e_pubkey: None,
        run_as: None,
    };
    let grant_cbor = to_canonical_vec(&grant).unwrap();
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::insert_shell_session(
        &mut tx,
        NewShellSession {
            grant_id: grant_id.to_vec(),
            client_id: ctx.client,
            agent_id: ctx.agent,
            tech_id: TECH.into(),
            cred_id: CRED_ID.to_vec(),
            shell: "sh".into(),
            max_duration: 60,
            grant_cbor: grant_cbor.clone(),
            run_as: "system".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let a = assertion_for(&cred_key(), &shell_challenge(&grant_cbor), 0x05);
    let path = format!("/api/v1/shell-sessions/{}/open", b64(&grant_id));
    let (s, _) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(&a)).await;
    assert_eq!(s, StatusCode::GONE);
    assert_eq!(status_of(&ctx, &grant_id).await, "expired");
    // Even a perfect assertion cannot revive it.
    let (s, _) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(&a)).await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn invalid_assertion_is_400_and_publishes_nothing(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (id, challenge, g) = fresh_grant(&ctx).await;
    let path = format!(
        "/api/v1/shell-sessions/{}/open",
        g["grant_id_b64url"].as_str().unwrap()
    );
    let other = P256Key::from_slice(&[99; 32]).unwrap();
    let bad = [
        // Signed by a key that is not the credential.
        assertion_for(&other, &challenge, 0x05),
        // No user verification.
        assertion_for(&cred_key(), &challenge, 0x01),
        // Signed for another challenge.
        assertion_for(&cred_key(), &[5u8; 32], 0x05),
    ];
    for a in &bad {
        let (s, v) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(a)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
        // Nothing moved, so nothing was (or could be) published.
        assert_eq!(status_of(&ctx, &id).await, "pending");
        assert_eq!(
            count(&ctx.pool, "select count(*) from tenant.shell_ws_ticket").await,
            0
        );
        let err = open_session(
            &ctx.state,
            &claims(TECH),
            id.as_slice().try_into().unwrap(),
            &open_body(a),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ApiError::BadRequest(_)), "{err:?}");
    }
    // A wrong credential id is refused before any crypto.
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let mut body = open_json(&a);
    body["credential_id_b64url"] = json!(b64(&[0xc2; 32]));
    let (s, _) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), body).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        count(
            &ctx.pool,
            "select count(*) from msp.audit_event where action = 'shell.assertion_rejected'"
        )
        .await,
        6
    );
    // The right assertion still works afterwards.
    let (s, v) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(&a)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn valid_open_publishes_one_shell_open_with_the_stored_grant(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (id, challenge, _) = fresh_grant(&ctx).await;
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let grant_id: [u8; 16] = id.as_slice().try_into().unwrap();

    let opened = open_session(&ctx.state, &claims(TECH), &grant_id, &open_body(&a))
        .await
        .unwrap();
    assert_eq!(opened.session_id, sid_from_grant_id(&id));

    // The agent's view: a command signed by the command key, bound to it.
    let mut store = TrustStore::new(vec![public(&key(ROOT))], 1);
    let mut seqs = Seqs::default();
    store
        .apply_manifest(&manifest(), &Fixed, &mut seqs)
        .unwrap();
    store
        .apply_revocations(&revocations(), &Fixed, &mut seqs)
        .unwrap();
    let cmd = store
        .verify_command(
            &opened.command,
            &ctx.agent.to_string(),
            &ctx.client.to_string(),
            &Fixed,
            &mut Replay::default(),
        )
        .unwrap();
    assert!(cmd.expires_at > cmd.issued_at);
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let row = shell::shell_session(&mut tx, &id).await.unwrap().unwrap();
    assert_eq!(row.status, "opening");
    let cred = shell::credential(&mut tx, &row.cred_id)
        .await
        .unwrap()
        .unwrap();
    assert!(cred.last_used_at.is_some());
    match cmd.body {
        CommandBody::ShellOpen { grant, assertion } => {
            assert_eq!(grant.0, row.grant_cbor, "grant bytes are the stored ones");
            let got: Assertion = decode_doc(&assertion.0).unwrap();
            assert_eq!(got, a);
            // And the agent-side check of that assertion passes.
            let parsed: ShellGrant = decode_doc(&grant.0).unwrap();
            assert_eq!(cmd.expires_at, parsed.open_by);
            let origins = vec![ORIGIN.to_owned()];
            verify_assertion(
                &got,
                &Expected {
                    challenge: shell_challenge(&grant.0),
                    rp_id: RP_ID,
                    origins: &origins,
                    require_uv: true,
                },
                &parse_cose_key(&cose_es256(&cred_key())).unwrap(),
            )
            .unwrap();
        }
        other => panic!("unexpected body {other:?}"),
    }
    // Exactly one open: the grant cannot be used again.
    let err = open_session(&ctx.state, &claims(TECH), &grant_id, &open_body(&a))
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::Conflict(_)), "{err:?}");
    assert_eq!(
        count(
            &ctx.pool,
            "select count(*) from msp.audit_event where action = 'shell.open'"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn revoked_credential_cannot_open(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (id, challenge, g) = fresh_grant(&ctx).await;
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    assert!(shell::revoke_credential(&mut tx, &CRED_ID).await.unwrap());
    tx.commit().await.unwrap();
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let path = format!(
        "/api/v1/shell-sessions/{}/open",
        g["grant_id_b64url"].as_str().unwrap()
    );
    let (s, _) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(&a)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(status_of(&ctx, &id).await, "pending");
    // And no new grant can be requested.
    let (s, _) = grant(&ctx, json!({"shell": "sh"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn unassigned_technician_cannot_open(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (id, challenge, g) = fresh_grant(&ctx).await;
    sqlx::query("delete from msp.technician_client where tech_id = $1")
        .bind(TECH)
        .execute(&ctx.pool)
        .await
        .unwrap();
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let path = format!(
        "/api/v1/shell-sessions/{}/open",
        g["grant_id_b64url"].as_str().unwrap()
    );
    let (s, _) = post(&ctx, &path, token(TECH, &["RMM.Technician"]), open_json(&a)).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(status_of(&ctx, &id).await, "pending");
}

/// Bearer token -> `Caller` extractor -> scope, over HTTP.
#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn caller_extractor_resolves_scope_from_bearer(pool: PgPool) {
    use rmm_api::caller::Caller;
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    sqlx::query("update tenant.client set psa_company_id = 'psa-shell' where id = $1")
        .bind(ctx.client)
        .execute(&ctx.pool)
        .await
        .unwrap();
    async fn whoami(c: Caller) -> String {
        match c.scope {
            Scope::Clients(v) => format!("clients:{}", v.len()),
            Scope::Service(_) => "service".into(),
        }
    }
    let app = Router::new()
        .route("/whoami", axum::routing::get(whoami))
        .with_state(ctx.state.clone());
    let get = |auth: String| {
        let app = app.clone();
        async move {
            let req = Request::get("/whoami")
                .header("authorization", auth)
                .body(Body::empty())
                .unwrap();
            let (s, b) = call(&app, req).await;
            (s, String::from_utf8(b).unwrap())
        }
    };
    assert_eq!(
        get(token(TECH, &["RMM.Technician"])).await,
        (StatusCode::OK, "clients:1".into())
    );
    assert_eq!(
        get(token("admin", &["RMM.Admin"])).await,
        (StatusCode::OK, "service".into())
    );
    assert_eq!(
        get(app_token("svc")).await,
        (StatusCode::OK, "clients:1".into())
    );
    assert_eq!(get(token(TECH, &[])).await.0, StatusCode::FORBIDDEN);
    let req = Request::get("/whoami").body(Body::empty()).unwrap();
    assert_eq!(call(&app, req).await.0, StatusCode::UNAUTHORIZED);
}

fn rec_keys() -> RecordingKeys {
    RecordingKeys {
        current: Some(zeroize::Zeroizing::new([7u8; 32])),
        old: Vec::new(),
    }
}

async fn store_recording(ctx: &Ctx, id: &[u8], fin: &rmm_api::recording::Finished) {
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::set_recording(
        &mut tx,
        id,
        &fin.rel_path,
        &fin.sha256,
        i64::try_from(fin.bytes).unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

fn get_recording(sid: &str, auth: String) -> Request<Body> {
    Request::get(format!("/api/v1/shell-sessions/{sid}/recording"))
        .header("authorization", auth)
        .body(Body::empty())
        .unwrap()
}

fn cast_events(text: &str) -> (Value, Vec<Value>) {
    let mut lines = text.lines();
    let head: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    (
        head,
        lines.map(|l| serde_json::from_str(l).unwrap()).collect(),
    )
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn recording_download_is_admin_only_and_hash_checked(pool: PgPool) {
    use rmm_api::recording::Recorder;
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let dir = std::env::temp_dir().join(format!("rmm-rec-{}", Uuid::new_v4()));
    let state = ctx
        .state
        .clone()
        .with_recording_dir(&dir)
        .with_recording(rec_keys(), 1 << 20);
    let app = rmm_api::router(state.clone());
    let (id, _, _) = fresh_grant(&ctx).await;
    let sid = sid_from_grant_id(&id);

    let keys = rec_keys();
    let mut rec = Recorder::create(
        &dir,
        ctx.client,
        &sid,
        "agent tech",
        "user",
        80,
        24,
        &keys,
        1 << 20,
        0,
    )
    .unwrap();
    rec.output(b"hello secretmarker ").unwrap();
    rec.resize(100, 30).unwrap();
    rec.output("wor".as_bytes()).unwrap();
    rec.output(b"ld\r\n").unwrap();
    let fin = rec.finish().unwrap();
    assert!(fin.rel_path.ends_with(".cast.enc"));
    store_recording(&ctx, &id, &fin).await;

    // The file on disk holds neither the text nor the asciicast header in the clear.
    let path = dir.join(&fin.rel_path);
    let stored = std::fs::read(&path).unwrap();
    assert_eq!(stored.len() as u64, fin.bytes);
    assert!(!stored.windows(12).any(|w| w == b"secretmarker"));
    assert!(!stored.windows(7).any(|w| w == b"version"));

    let (s, _) = call(&app, get_recording(&sid, token(TECH, &["RMM.Technician"]))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let res = app
        .clone()
        .oneshot(get_recording(&sid, token("admin", &["RMM.Admin"])))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "application/x-asciicast");
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let (head, events) = cast_events(core::str::from_utf8(&body).unwrap());
    assert_eq!(head["version"], 2);
    assert_eq!(head["width"], 80);
    assert_eq!(head["title"], "agent tech");
    assert_eq!(head["run_as"], "user");
    let kinds: Vec<_> = events.iter().map(|e| e[1].as_str().unwrap()).collect();
    assert_eq!(kinds, ["o", "r", "o", "o"]);
    assert_eq!(events[0][2], "hello secretmarker ");
    assert_eq!(events[1][2], "100x30");

    // A file that no longer matches its hash is not served.
    let mut data = stored.clone();
    data.extend_from_slice(b"forged");
    std::fs::write(&path, data).unwrap();
    let (s, _) = call(&app, get_recording(&sid, token("admin", &["RMM.Admin"]))).await;
    assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);

    // With the right hash but a missing final record the download fails too.
    let cut = &stored[..stored.len() - (4 + 16)];
    std::fs::write(&path, cut).unwrap();
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::set_recording(
        &mut tx,
        &id,
        &fin.rel_path,
        &<[u8; 32]>::from(Sha256::digest(cut)),
        i64::try_from(cut.len()).unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let (s, _) = call(&app, get_recording(&sid, token("admin", &["RMM.Admin"]))).await;
    assert_eq!(s, StatusCode::INTERNAL_SERVER_ERROR);

    // Left behind by an API that stopped mid-session: no path on its row.
    let (cut_id, _, _) = fresh_grant(&ctx).await;
    let cut_path = rmm_api::recording::path_of(&dir, ctx.client, &sid_from_grant_id(&cut_id));
    std::fs::write(&cut_path, b"cut").unwrap();

    // Retention: nothing is old yet; backdate the session and it goes, file and all.
    assert_eq!(
        rmm_api::recording::purge_older_than(&state, 365)
            .await
            .unwrap(),
        0
    );
    sqlx::query("update tenant.shell_session set created_at = now() - interval '400 days'")
        .execute(&ctx.pool)
        .await
        .unwrap();
    assert_eq!(
        rmm_api::recording::purge_older_than(&state, 365)
            .await
            .unwrap(),
        2
    );
    assert!(!path.exists());
    assert!(!cut_path.exists());
    assert_eq!(
        count(&ctx.pool, "select count(*) from tenant.shell_session").await,
        0
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn legacy_plaintext_recording_still_downloads(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let dir = std::env::temp_dir().join(format!("rmm-rec-{}", Uuid::new_v4()));
    let app = rmm_api::router(ctx.state.clone().with_recording_dir(&dir));
    let (id, _, _) = fresh_grant(&ctx).await;
    let sid = sid_from_grant_id(&id);
    let rel = format!("{}/{sid}.cast", ctx.client);
    let text =
        "{\"version\":2,\"width\":80,\"height\":24}\n[0.1,\"o\",\"hi\"]\n[0.2,\"i\",\"ls\"]\n";
    std::fs::create_dir_all(dir.join(ctx.client.to_string())).unwrap();
    std::fs::write(dir.join(&rel), text).unwrap();
    store_recording(
        &ctx,
        &id,
        &rmm_api::recording::Finished {
            rel_path: rel,
            sha256: Sha256::digest(text).into(),
            bytes: text.len() as u64,
        },
    )
    .await;
    let (s, body) = call(&app, get_recording(&sid, token("admin", &["RMM.Admin"]))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, text.as_bytes());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recorder_limit_and_no_key() {
    use rmm_api::recording::{Recorder, is_limit};
    let dir = std::env::temp_dir().join(format!("rmm-rec-{}", Uuid::new_v4()));
    let client = Uuid::new_v4();
    // No current key: nothing is created.
    assert!(
        Recorder::create(
            &dir,
            client,
            "aa",
            "t",
            "system",
            80,
            24,
            &RecordingKeys::default(),
            1 << 20,
            0
        )
        .is_err()
    );
    assert!(!dir.exists());
    // The limit counts plaintext; reaching it errors without recording the event.
    let mut rec = Recorder::create(
        &dir,
        client,
        "bb",
        "t",
        "system",
        80,
        24,
        &rec_keys(),
        200,
        0,
    )
    .unwrap();
    rec.output(b"fits").unwrap();
    let err = rec.output(&[b'x'; 300]).unwrap_err();
    assert!(is_limit(&err));
    assert_eq!(err.to_string(), "recording_limit");
    assert!(is_limit(
        &rec.resize(1, 1).and(rec.output(&[b'y'; 300])).unwrap_err()
    ));
    rec.finish().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn recorder_keeps_free_space() {
    use rmm_api::recording::{Recorder, is_limit, is_storage_low, path_of};
    let dir = std::env::temp_dir().join(format!("rmm-rec-{}", Uuid::new_v4()));
    let client = Uuid::new_v4();
    let create = |sid: &str, min_free| {
        let keys = rec_keys();
        Recorder::create(
            &dir,
            client,
            sid,
            "t",
            "system",
            80,
            24,
            &keys,
            1 << 24,
            min_free,
        )
    };
    // No volume has this much free: refused, and no file stays behind.
    let err = create("aa", u64::MAX).unwrap_err();
    assert!(is_storage_low(&err) && !is_limit(&err));
    assert!(!path_of(&dir, client, "aa").exists());
    // A small reserve lets a recording run past the periodic check.
    let mut rec = create("bb", 1).unwrap();
    for _ in 0..40 {
        rec.output(&[b'x'; 64 * 1024]).unwrap();
    }
    rec.finish().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Runs the real relay: the test is the browser (a raw WebSocket on a loopback
/// listener) and the agent (a second NATS user), streams output until the
/// recorder cannot take it and checks the three effects of the end: the
/// browser's closed note, `ShellCtl::Close` to the agent and the stored reason.
/// Needs the dev NATS (`RMM_TEST_NATS_URL`).
async fn relay_closes_with(
    pool: PgPool,
    keys: RecordingKeys,
    max_bytes: u64,
    min_free: u64,
    reason: &str,
) {
    use futures_util::StreamExt;
    use rmm_proto::shell::{Bytes as WireBytes, ShellCtl, ShellOut};
    use rmm_proto::subjects::{shell_ctl, shell_out};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;

    let Ok(url) = std::env::var("RMM_TEST_NATS_URL") else {
        println!("skipping relay test ({reason}): RMM_TEST_NATS_URL is unset");
        return;
    };
    let pass = |var: &str, default: &str| std::env::var(var).unwrap_or_else(|_| default.into());
    let server = async_nats::ConnectOptions::with_user_and_password(
        "api".into(),
        pass("RMM_NATS_API_PASSWORD", "dev-only-nats-api"),
    )
    .connect(url.as_str())
    .await
    .expect("connect api");
    // The api user may not publish output or read control: the agent side is `ingest`.
    let agent_nats = async_nats::ConnectOptions::with_user_and_password(
        "ingest".into(),
        pass("RMM_NATS_INGEST_PASSWORD", "dev-only-nats-ingest"),
    )
    .connect(url.as_str())
    .await
    .expect("connect ingest");

    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (id, challenge, _) = fresh_grant(&ctx).await;
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let grant_id: [u8; 16] = id.as_slice().try_into().unwrap();
    let opened = open_session(&ctx.state, &claims(TECH), &grant_id, &open_body(&a))
        .await
        .unwrap();

    let dir = std::env::temp_dir().join(format!("rmm-rec-{}", Uuid::new_v4()));
    let mut state = ctx
        .state
        .clone()
        .with_recording_dir(&dir)
        .with_recording(keys, max_bytes)
        .with_recording_min_free(min_free);
    state.nats = Some(server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = rmm_api::router(state);
    tokio::spawn(async move { axum::serve(listener, app).await });

    let (out_subj, ctl_subj) = (
        shell_out(&ctx.agent.to_string(), &opened.session_id),
        shell_ctl(&ctx.agent.to_string(), &opened.session_id),
    );
    let mut ctl = agent_nats.subscribe(ctl_subj).await.unwrap();
    agent_nats.flush().await.unwrap();

    let mut sock = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET /api/v1/shell-sessions/{}/ws?ticket={} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        opened.session_id, opened.ticket
    );
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(sock.read_u8().await.unwrap());
    }
    assert!(head.starts_with(b"HTTP/1.1 101"), "{head:?}");

    // The relay subscribes after the upgrade: keep sending until it has.
    let chunk = ShellOut::Data {
        seq: 1,
        data: WireBytes(vec![b'x'; 300]),
    }
    .to_cbor()
    .unwrap();
    let feeder = tokio::spawn(async move {
        loop {
            let _ = agent_nats
                .publish(out_subj.clone(), chunk.clone().into())
                .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
    // Server frames are unmasked: 2 header bytes, an optional extended length.
    let note: Value = timeout(Duration::from_secs(15), async {
        loop {
            let (b0, b1) = (sock.read_u8().await.unwrap(), sock.read_u8().await.unwrap());
            let len = match b1 & 0x7f {
                126 => u64::from(sock.read_u16().await.unwrap()),
                127 => sock.read_u64().await.unwrap(),
                n => u64::from(n),
            };
            let mut payload = vec![0; usize::try_from(len).unwrap()];
            sock.read_exact(&mut payload).await.unwrap();
            assert_ne!(b0 & 0x0f, 8, "closed without a note");
            if b0 & 0x0f == 1 {
                break serde_json::from_slice(&payload).unwrap();
            }
        }
    })
    .await
    .expect("no closed note from the relay");
    assert_eq!(note["type"], "closed");
    assert_eq!(note["reason"], reason);
    // Only a reason the technician can act on carries a text.
    assert_eq!(
        note.get("message").is_some(),
        reason == "recording_storage_low"
    );

    timeout(Duration::from_secs(5), async {
        while let Some(m) = ctl.next().await {
            if matches!(ShellCtl::from_cbor(&m.payload), Ok(ShellCtl::Close)) {
                return;
            }
        }
        panic!("control subscription ended");
    })
    .await
    .expect("the agent was not sent Close");
    feeder.abort();

    let mut stored = None;
    for _ in 0..50 {
        stored = sqlx::query_scalar::<_, Option<String>>(
            "select close_reason from tenant.shell_session where grant_id = $1",
        )
        .bind(&id)
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
        if stored.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(stored.as_deref(), Some(reason));
    assert_eq!(status_of(&ctx, &id).await, "closed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn relay_closes_at_the_recording_limit(pool: PgPool) {
    relay_closes_with(pool, rec_keys(), 200, 0, "recording_limit").await;
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn relay_closes_without_a_recording_key(pool: PgPool) {
    relay_closes_with(
        pool,
        RecordingKeys::default(),
        1 << 20,
        0,
        "recording_unavailable",
    )
    .await;
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn relay_closes_when_the_recording_volume_is_low(pool: PgPool) {
    relay_closes_with(pool, rec_keys(), 1 << 20, u64::MAX, "recording_storage_low").await;
}

/// How the agent answers in [`answer_note`].
#[derive(Clone, Copy, PartialEq)]
enum Agent {
    RefusesBeforeConnect,
    RefusesAfterConnect,
    /// Says nothing and the grant's `open_by` is long past.
    Silent,
    /// Reported the start, but its first output went nowhere; `open_by` is past.
    StartedQuietly,
}

/// The browser's first text frame from a relay, `None` if none came within
/// 8 s, and the session's status then. `None` without the dev NATS
/// (`RMM_TEST_NATS_URL`).
async fn answer_note(pool: PgPool, agent: Agent) -> Option<(Option<Value>, String)> {
    let code = "unknown_tech";
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;

    let Ok(url) = std::env::var("RMM_TEST_NATS_URL") else {
        println!("skipping refusal test: RMM_TEST_NATS_URL is unset");
        return None;
    };
    let server = async_nats::ConnectOptions::with_user_and_password(
        "api".into(),
        std::env::var("RMM_NATS_API_PASSWORD").unwrap_or_else(|_| "dev-only-nats-api".into()),
    )
    .connect(url.as_str())
    .await
    .expect("connect api");

    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (id, challenge, _) = fresh_grant(&ctx).await;
    let a = assertion_for(&cred_key(), &challenge, 0x05);
    let grant_id: [u8; 16] = id.as_slice().try_into().unwrap();
    let opened = open_session(&ctx.state, &claims(TECH), &grant_id, &open_body(&a))
        .await
        .unwrap();
    let refuse = |pool: PgPool, id: Vec<u8>, code: String| async move {
        sqlx::query(
            "update tenant.shell_session set status = 'rejected', closed_at = now(),
             close_reason = $2 where grant_id = $1",
        )
        .bind(id)
        .bind(code)
        .execute(&pool)
        .await
        .unwrap();
    };
    if matches!(agent, Agent::Silent | Agent::StartedQuietly) {
        let cbor: Vec<u8> =
            sqlx::query_scalar("select grant_cbor from tenant.shell_session where grant_id = $1")
                .bind(&id)
                .fetch_one(&ctx.pool)
                .await
                .unwrap();
        let mut grant: ShellGrant = decode_doc(&cbor).unwrap();
        grant.open_by -= 600;
        sqlx::query(
            "update tenant.shell_session set grant_cbor = $2, status = $3 where grant_id = $1",
        )
        .bind(&id)
        .bind(to_canonical_vec(&grant).unwrap())
        .bind(if agent == Agent::Silent {
            "opening"
        } else {
            "open"
        })
        .execute(&ctx.pool)
        .await
        .unwrap();
    }
    if agent == Agent::RefusesBeforeConnect {
        refuse(ctx.pool.clone(), id.clone(), code.to_owned()).await;
    }

    let dir = std::env::temp_dir().join(format!("rmm-rec-{}", Uuid::new_v4()));
    let mut state = ctx
        .state
        .clone()
        .with_recording_dir(&dir)
        .with_recording(rec_keys(), 1 << 20)
        .with_recording_min_free(0);
    state.nats = Some(server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = rmm_api::router(state);
    tokio::spawn(async move { axum::serve(listener, app).await });

    let mut sock = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET /api/v1/shell-sessions/{}/ws?ticket={} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        opened.session_id, opened.ticket
    );
    sock.write_all(req.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(sock.read_u8().await.unwrap());
    }
    assert!(head.starts_with(b"HTTP/1.1 101"), "{head:?}");
    if agent == Agent::RefusesAfterConnect {
        tokio::time::sleep(Duration::from_millis(300)).await;
        refuse(ctx.pool.clone(), id.clone(), code.to_owned()).await;
    }
    let note: Option<Value> = timeout(Duration::from_secs(8), async {
        loop {
            let (b0, b1) = (sock.read_u8().await.unwrap(), sock.read_u8().await.unwrap());
            let len = match b1 & 0x7f {
                126 => u64::from(sock.read_u16().await.unwrap()),
                127 => sock.read_u64().await.unwrap(),
                n => u64::from(n),
            };
            let mut payload = vec![0; usize::try_from(len).unwrap()];
            sock.read_exact(&mut payload).await.unwrap();
            assert_ne!(b0 & 0x0f, 8, "closed without a note");
            if b0 & 0x0f == 1 {
                break serde_json::from_slice(&payload).unwrap();
            }
        }
    })
    .await
    .ok();
    // The status is stored after the note is sent.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let status = status_of(&ctx, &id).await;
    // Neither a refused nor an unanswered shell leaves a recording behind.
    let kept = rmm_api::recording::path_of(&dir, ctx.client, &opened.session_id).exists();
    assert_eq!(kept, agent == Agent::StartedQuietly);
    let _ = std::fs::remove_dir_all(&dir);
    Some((note, status))
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn refusal_before_connect_reaches_the_browser(pool: PgPool) {
    if let Some((note, status)) = answer_note(pool, Agent::RefusesBeforeConnect).await {
        let n = note.expect("no closed note from the relay");
        assert_eq!(n["type"], "closed");
        assert_eq!(n["reason"], "unknown_tech");
        assert!(n["message"].as_str().unwrap().contains("technician list"));
        assert_eq!(status, "rejected");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn refusal_while_waiting_reaches_the_browser(pool: PgPool) {
    if let Some((note, status)) = answer_note(pool, Agent::RefusesAfterConnect).await {
        let n = note.expect("no closed note from the relay");
        assert_eq!(n["reason"], "unknown_tech");
        assert_eq!(status, "rejected");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_silent_device_is_given_up_with_a_reason(pool: PgPool) {
    if let Some((note, status)) = answer_note(pool, Agent::Silent).await {
        let n = note.expect("no closed note from the relay");
        assert_eq!(n["reason"], "no_answer");
        assert!(n["message"].as_str().unwrap().contains("did not answer"));
        assert_eq!(status, "closed");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_started_shell_without_output_is_kept(pool: PgPool) {
    if let Some((note, status)) = answer_note(pool, Agent::StartedQuietly).await {
        assert_eq!(note, None);
        assert_eq!(status, "open");
    }
}

#[test]
fn refusals_before_the_shell_checks_have_a_text() {
    for code in ["expired", "stale_trust", "bad_signature", "wrong_agent"] {
        let f = rmm_api::shell::rejection_frame(code);
        assert_eq!(f["reason"], code);
        assert!(f["message"].as_str().unwrap().len() > 20);
    }
}

#[test]
fn unknown_refusal_codes_map_to_other() {
    let f = rmm_api::shell::rejection_frame("brand_new");
    assert_eq!(f["reason"], "other");
    assert!(f["message"].as_str().unwrap().contains("brand_new"));
    assert_eq!(
        rmm_api::shell::rejection_frame("no_user_session")["reason"],
        "no_user_session"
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

// ------------------------------------------------------ live management tools

/// Grants, co-signs and opens a tools session; returns its row and ticket.
async fn open_tools(ctx: &Ctx) -> (shell::ShellSessionRow, rmm_api::shell::Opened) {
    let (s, g) = grant(ctx, json!({"shell": "tools"})).await;
    assert_eq!(s, StatusCode::CREATED, "{g}");
    let decode = |k: &str| {
        data_encoding::BASE64URL_NOPAD
            .decode(g[k].as_str().unwrap().as_bytes())
            .unwrap()
    };
    let parsed: ShellGrant = decode_doc(&decode("grant_cbor_b64url")).unwrap();
    assert_eq!((parsed.shell.as_str(), parsed.record), ("tools", false));
    let grant_id: [u8; 16] = decode("grant_id_b64url").try_into().unwrap();
    let a = assertion_for(&cred_key(), &decode("challenge_b64url"), 0x05);
    let opened = open_session(&ctx.state, &claims(TECH), &grant_id, &open_body(&a))
        .await
        .unwrap();
    let mut tx = begin_scoped(&ctx.pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let row = shell::shell_session(&mut tx, &grant_id).await.unwrap();
    (row.unwrap(), opened)
}

/// Audit details of `action`, oldest first; actor and target are checked.
async fn audited(ctx: &Ctx, action: &str) -> Vec<Value> {
    sqlx::query("select actor, target, client_id, detail from msp.audit_event where action = $1 order by id")
        .bind(action)
        .fetch_all(&ctx.pool)
        .await
        .unwrap()
        .iter()
        .map(|r| {
            assert_eq!(r.get::<String, _>("actor"), TECH);
            assert_eq!(r.get::<String, _>("target"), format!("agent:{}", ctx.agent));
            assert!(r.get::<Option<Uuid>, _>("client_id").is_some());
            r.get("detail")
        })
        .collect()
}

const HELLO: &[u8] = b"{\"id\":0,\"ok\":true}\n";

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn tools_never_run_as_the_user(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (s, _) = grant(&ctx, json!({"shell": "tools", "run_as": "user"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn tools_changes_are_audited_and_reads_are_not(pool: PgPool) {
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (row, opened) = open_tools(&ctx).await;
    let mut t = rmm_api::tools::ToolsRelay::new(&ctx.state, &row);

    let stop = json!({"id": 5, "op": "services.stop", "params": {"name": "Spooler"}}).to_string();
    let early = t.request(&stop).await.unwrap_err();
    assert_eq!(early["error"]["code"], "not_ready");
    let ready = t.output(HELLO).await.unwrap();
    assert_eq!(ready, [json!({"type": "ready"})]);
    assert!(t.output(HELLO).await.unwrap().is_empty(), "ready only once");

    // A read passes through without an audit row.
    let sent = t
        .request("{\"id\":4,\"op\":\"services.list\",\"x\":1}")
        .await;
    assert_eq!(sent.unwrap(), b"{\"id\":4,\"op\":\"services.list\"}\n");
    assert!(!t.is_changing());
    let busy = t.request("{\"id\":4,\"op\":\"services.list\"}").await;
    assert_eq!(busy.unwrap_err()["error"]["code"], "invalid");
    for bad in [
        "{\"id\":0,\"op\":\"services.list\"}",
        "{\"id\":9,\"op\":\"x\"}",
        "x",
    ] {
        assert_eq!(t.request(bad).await.unwrap_err()["ok"], false, "{bad}");
    }
    assert!(audited(&ctx, "tools.request").await.is_empty());

    // A change is on record before it is sent, its result before it is shown.
    t.request(&stop).await.unwrap();
    assert!(t.is_changing());
    let want = json!({
        "session_id": opened.session_id, "tech_id": TECH, "request_id": 5,
        "op": "services.stop", "params": {"name": "Spooler"},
    });
    assert_eq!(audited(&ctx, "tools.request").await, [want]);
    let answer = json!({"id": 5, "ok": true, "before": {"status": "running"},
                        "after": {"status": "stopped"}});
    let bytes = format!("{answer}\n{}\n", json!({"id": 4, "ok": true, "result": []}));
    let (a, b) = bytes.as_bytes().split_at(30);
    assert!(t.output(a).await.unwrap().is_empty());
    let frames = t.output(b).await.unwrap();
    assert_eq!(
        frames,
        [answer.clone(), json!({"id": 4, "ok": true, "result": []})]
    );
    let results = audited(&ctx, "tools.result").await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["outcome"], "succeeded");
    assert_eq!(results[0]["before"], answer["before"]);
    assert_eq!(results[0]["after"], answer["after"]);

    // An answer nobody asked for is dropped.
    let stray = format!("{answer}\n");
    assert!(t.output(stray.as_bytes()).await.unwrap().is_empty());
    assert_eq!(audited(&ctx, "tools.result").await.len(), 1);

    // A change without an answer is on record as unknown.
    t.request(&stop).await.unwrap();
    t.finish("browser_disconnect").await;
    let results = audited(&ctx, "tools.result").await;
    assert_eq!(results[1]["outcome"], "unknown");
    assert_eq!(results[1]["reason"], "browser_disconnect");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn tools_do_nothing_that_cannot_be_audited(pool: PgPool) {
    use rmm_api::tools::{Fatal, ToolsRelay};
    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (row, _) = open_tools(&ctx).await;
    let mut t = ToolsRelay::new(&ctx.state, &row);
    t.output(HELLO).await.unwrap();
    assert_eq!(t.output(b"garbage\n").await, Err(Fatal::Protocol));
    let end = |id: u32| {
        json!({"id": id, "op": "processes.end", "params": {"pid": 9, "started_at_ms": 1}})
            .to_string()
    };
    t.request(&end(1)).await.unwrap();
    ctx.state.pool.close().await;
    let e = t.request(&end(2)).await.unwrap_err();
    assert_eq!(e["error"]["code"], "refused");
    let r = t.output(b"{\"id\":1,\"ok\":true}\n").await;
    assert_eq!(r, Err(Fatal::Audit));
}

/// The browser asks for a change and leaves before the agent answers: the
/// relay keeps the session until the result is on record.
/// Needs the dev NATS (`RMM_TEST_NATS_URL`).
#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn tools_result_is_audited_after_the_browser_left(pool: PgPool) {
    use futures_util::StreamExt;
    use rmm_proto::shell::{Bytes as WireBytes, ShellCtl, ShellIn, ShellOut};
    use rmm_proto::subjects::{shell_ctl, shell_in, shell_out};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;

    let Ok(url) = std::env::var("RMM_TEST_NATS_URL") else {
        println!("skipping tools relay test: RMM_TEST_NATS_URL is unset");
        return;
    };
    let connect = |user: &str, var: &str| {
        let pass = std::env::var(var).unwrap_or_else(|_| format!("dev-only-nats-{user}"));
        async_nats::ConnectOptions::with_user_and_password(user.into(), pass).connect(url.clone())
    };
    let server = connect("api", "RMM_NATS_API_PASSWORD").await.unwrap();
    let agent = connect("ingest", "RMM_NATS_INGEST_PASSWORD").await.unwrap();

    let ctx = setup(pool).await;
    link_technician(&ctx).await;
    let (row, opened) = open_tools(&ctx).await;
    sqlx::query("update tenant.shell_session set status = 'open' where grant_id = $1")
        .bind(&row.grant_id)
        .execute(&ctx.pool)
        .await
        .unwrap();
    let mut state = ctx.state.clone();
    state.nats = Some(server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = rmm_api::router(state);
    tokio::spawn(async move { axum::serve(listener, app).await });

    let id = ctx.agent.to_string();
    let out = shell_out(&id, &opened.session_id);
    let mut input = agent
        .subscribe(shell_in(&id, &opened.session_id))
        .await
        .unwrap();
    let mut ctl = agent
        .subscribe(shell_ctl(&id, &opened.session_id))
        .await
        .unwrap();
    agent.flush().await.unwrap();
    let answer = |seq: u64, text: String| {
        let data = WireBytes((text + "\n").into_bytes());
        agent.publish(
            out.clone(),
            ShellOut::Data { seq, data }.to_cbor().unwrap().into(),
        )
    };
    let request = |m: async_nats::Message| {
        let Ok(ShellIn::Data { data }) = ShellIn::from_cbor(&m.payload) else {
            panic!("not input");
        };
        serde_json::from_slice::<Value>(&data.0).unwrap()
    };

    let mut sock = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET /api/v1/shell-sessions/{}/ws?ticket={} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        opened.session_id, opened.ticket
    );
    sock.write_all(req.as_bytes()).await.unwrap();

    timeout(Duration::from_secs(20), async {
        // The agent reported the start before it listens to the session: the
        // hello is repeated until it is answered.
        for _ in 0..3 {
            let hello = request(input.next().await.unwrap());
            assert_eq!(hello["op"], "session.hello");
        }
        answer(1, json!({"id": 0, "ok": true}).to_string())
            .await
            .unwrap();
        // Read up to the ready frame, then send a masked text frame.
        let mut seen = Vec::new();
        while !seen.ends_with(b"{\"type\":\"ready\"}") {
            seen.push(sock.read_u8().await.unwrap());
        }
        let body = json!({"id": 1, "op": "services.stop", "params": {"name": "Spooler"}});
        let body = body.to_string();
        let mut frame = vec![0x81, 0x80 | u8::try_from(body.len()).unwrap(), 0, 0, 0, 0];
        frame.extend(body.as_bytes());
        sock.write_all(&frame).await.unwrap();
        loop {
            // Further hellos may have been under way.
            if request(input.next().await.unwrap())["id"] == 1 {
                break;
            }
        }
        // The browser leaves; the agent answers later.
        sock.write_all(&[0x88, 0x80, 0, 0, 0, 0]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(audited(&ctx, "tools.result").await.is_empty());
        assert_eq!(status_of(&ctx, &row.grant_id).await, "open");
        let done = json!({"id": 1, "ok": true, "after": {"status": "stopped"}});
        answer(2, done.to_string()).await.unwrap();
        // Only then is the agent told to close.
        loop {
            let m = ctl.next().await.unwrap();
            if matches!(ShellCtl::from_cbor(&m.payload), Ok(ShellCtl::Close)) {
                break;
            }
        }
    })
    .await
    .expect("in time");
    let results = audited(&ctx, "tools.result").await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["outcome"], "succeeded");
    assert_eq!(results[0]["after"]["status"], "stopped");
    for _ in 0..50 {
        if status_of(&ctx, &row.grant_id).await == "closed" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the session was not closed");
}
