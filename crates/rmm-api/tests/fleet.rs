//! Agent list and rollout progress for administrators, against a database.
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
use rmm_proto::canonical::to_canonical_vec;
use rmm_trust::docs::{
    ArtifactRevocations, ReleaseArtifact, ReleaseLatest, ReleaseManifest, decode_doc,
};
use rmm_trust::envelope::{
    ALG_ED25519, ENVELOPE_VERSION, Envelope, SigEntry, TYPE_RELEASE, TYPE_REVOCATIONS,
    signing_message,
};
use rmm_trust::keys::{Bytes, KeyId, PublicKey, Sig64};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;
use sqlx::types::chrono::Utc;
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const ROOT: u8 = 7;

fn now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap()
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public(k: &SigningKey) -> PublicKey {
    PublicKey::from_bytes(&k.verifying_key().to_bytes()).unwrap()
}

fn dev_auth() -> Authenticator {
    Authenticator::from_config(AuthConfig {
        tenant_id: None,
        audience: AUD.into(),
        allow_dev: true,
        dev_pubkey_pem: Some(DEV_PUB.as_bytes().to_vec()),
    })
    .unwrap()
}

fn bearer(roles: &[&str]) -> String {
    let c = json!({"iss": DEV_ISSUER, "aud": AUD, "exp": now() + 600, "sub": "dev-user",
        "oid": "oid-1", "name": "Dev", "roles": roles});
    let k = EncodingKey::from_rsa_der(&rsa_private_der_from_pem(DEV_KEY.as_bytes()).unwrap());
    format!(
        "Bearer {}",
        encode(&Header::new(Algorithm::RS256), &c, &k).unwrap()
    )
}

/// Connections as the API's own database user.
async fn api_pool(pool: &PgPool) -> PgPool {
    PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE rmm_api").execute(conn).await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap()
}

async fn app(pool: &PgPool) -> Router {
    let api_pool = api_pool(pool).await;
    let roots = TrustRoots {
        keys: vec![public(&key(ROOT)).to_bytes()],
        threshold: 1,
    };
    rmm_api::router(AppState::new(
        api_pool,
        dev_auth(),
        None,
        roots,
        "wss://nats.test".into(),
    ))
}

async fn get(app: &Router, path: &str, auth: &str) -> (StatusCode, Value) {
    let req = Request::get(path)
        .header("authorization", auth)
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn admin_get(app: &Router, path: &str) -> Value {
    let (status, body) = get(app, path, &bearer(&["RMM.Admin"])).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

/// An agent on its own device; returns `(client, agent)`.
async fn seed_agent(pool: &PgPool, client: Option<Uuid>, seed: u8, version: &str) -> (Uuid, Uuid) {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let client = match client {
        Some(c) => c,
        None => repo::create_client(&mut tx, &format!("client-{seed}"))
            .await
            .unwrap(),
    };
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
            version: version.into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (client, agent)
}

async fn store_release(pool: &PgPool, seq: u64, version: &str) {
    store_release_until(pool, seq, version, now() + 86_400).await;
}

/// Returns the content id. The file's hash is 32 times `seq`.
async fn store_release_until(pool: &PgPool, seq: u64, version: &str, expires_at: u64) -> [u8; 32] {
    let doc = ReleaseManifest {
        seq,
        version: version.into(),
        issued_at: now() - 100,
        expires_at,
        artifacts: vec![ReleaseArtifact {
            platform: "windows-x86_64".into(),
            sha256: Bytes(vec![u8::try_from(seq).unwrap(); 32]),
            size: 10,
            name: "rmm-agent.exe".into(),
        }],
    };
    store_signed(pool, "release", TYPE_RELEASE, seq, &doc).await
}

async fn store_signed<T: Serialize>(
    pool: &PgPool,
    kind: &str,
    doc_type: &str,
    seq: u64,
    doc: &T,
) -> [u8; 32] {
    let payload = to_canonical_vec(doc).unwrap();
    let msg = signing_message(doc_type, &payload);
    let signer = key(ROOT);
    let env = Envelope {
        v: ENVELOPE_VERSION,
        r#type: doc_type.to_owned(),
        payload: Bytes(payload),
        sigs: vec![SigEntry {
            key_id: public(&signer).key_id(),
            alg: ALG_ED25519.to_owned(),
            sig: Sig64(signer.sign(&msg).to_bytes()),
        }],
    };
    let content_id = env.content_id();
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let seq = i64::try_from(seq).unwrap();
    assert!(
        repo::put_trust_artifact(
            &mut tx,
            kind,
            seq,
            &content_id,
            &env.to_bytes().unwrap(),
            "test"
        )
        .await
        .unwrap()
    );
    tx.commit().await.unwrap();
    content_id
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn only_admin_may_read(pool: PgPool) {
    let app = app(&pool).await;
    for path in ["/api/v1/admin/agents", "/api/v1/admin/rollout"] {
        let (status, _) = get(&app, path, &bearer(&[])).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn agents_filter_and_page(pool: PgPool) {
    let (acme, _) = seed_agent(&pool, None, 1, "0.1.0").await;
    seed_agent(&pool, Some(acme), 2, "0.1.1").await;
    let (other, revoked) = seed_agent(&pool, None, 3, "0.1.1").await;
    sqlx::query("update tenant.agent set status = 'revoked' where id = $1")
        .bind(revoked)
        .execute(&pool)
        .await
        .unwrap();
    let app = app(&pool).await;

    let all = admin_get(&app, "/api/v1/admin/agents").await;
    assert_eq!(all["total"], 3);
    let first = &all["agents"][0];
    for field in [
        "agent_id",
        "client_id",
        "device_id",
        "hostname",
        "status",
        "version",
    ] {
        assert!(first[field].is_string(), "{field}: {first}");
    }
    assert!(first["version_reported_at"].is_null());

    let by_version = admin_get(&app, "/api/v1/admin/agents?version=0.1.1").await;
    assert_eq!(by_version["total"], 2);
    let by_client = admin_get(&app, &format!("/api/v1/admin/agents?client_id={acme}")).await;
    assert_eq!(by_client["total"], 2);
    let by_status = admin_get(&app, "/api/v1/admin/agents?status=revoked").await;
    assert_eq!(by_status["total"], 1);
    assert_eq!(by_status["agents"][0]["client_id"], other.to_string());
    let combined = admin_get(&app, "/api/v1/admin/agents?version=0.1.1&status=active").await;
    assert_eq!(combined["total"], 1);

    // Paging: total ignores the page; limit above 500 is clamped, not rejected.
    let page = admin_get(&app, "/api/v1/admin/agents?limit=2&offset=2").await;
    assert_eq!(page["total"], 3);
    assert_eq!(page["agents"].as_array().unwrap().len(), 1);
    let big = admin_get(&app, "/api/v1/admin/agents?limit=100000").await;
    assert_eq!(big["agents"].as_array().unwrap().len(), 3);

    let (status, _) = get(
        &app,
        "/api/v1/admin/agents?status=bogus",
        &bearer(&["RMM.Admin"]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn rollout_counts_against_latest_release(pool: PgPool) {
    let (acme, _) = seed_agent(&pool, None, 1, "0.1.0").await;
    seed_agent(&pool, Some(acme), 2, "0.1.0").await;
    seed_agent(&pool, Some(acme), 3, "0.1.1").await;
    seed_agent(&pool, Some(acme), 4, "0.2.0").await;
    seed_agent(&pool, Some(acme), 5, "not-a-version").await;
    let (_, revoked) = seed_agent(&pool, Some(acme), 6, "0.1.0").await;
    sqlx::query("update tenant.agent set status = 'revoked' where id = $1")
        .bind(revoked)
        .execute(&pool)
        .await
        .unwrap();
    store_release(&pool, 4, "0.1.0").await;
    store_release(&pool, 5, "0.1.1").await;
    let app = app(&pool).await;

    let r = admin_get(&app, "/api/v1/admin/rollout").await;
    assert_eq!(r["latest_release"], json!({"version": "0.1.1", "seq": 5}));
    assert_eq!(r["total_active"], 5);
    assert_eq!(r["on_latest"], 1);
    // Two on 0.1.0 plus the unparseable version; 0.2.0 is ahead of the release.
    assert_eq!(r["behind"], 3);
    let versions: BTreeMap<String, i64> = r["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["version"].as_str().unwrap().to_owned(),
                v["count"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        versions,
        BTreeMap::from([
            ("0.1.0".to_owned(), 2),
            ("0.1.1".to_owned(), 1),
            ("0.2.0".to_owned(), 1),
            ("not-a-version".to_owned(), 1),
        ])
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn rollout_without_a_release(pool: PgPool) {
    let (acme, _) = seed_agent(&pool, None, 1, "0.1.0").await;
    seed_agent(&pool, Some(acme), 2, "0.1.1").await;
    let app = app(&pool).await;

    let r = admin_get(&app, "/api/v1/admin/rollout").await;
    assert!(r["latest_release"].is_null());
    assert_eq!(r["total_active"], 2);
    assert_eq!(r["on_latest"], 0);
    assert_eq!(r["behind"], 2);
}

/// Store a release and start its stages, as an upload does.
async fn stage_release(pool: &PgPool, seq: u64, version: &str) {
    store_release(pool, seq, version).await;
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    rmm_db::rollout::start(&mut tx, i64::try_from(seq).unwrap())
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// Version that the agent is offered when it asks.
async fn gets(api: &PgPool, agent: Uuid) -> Option<String> {
    let raw = rmm_api::distribution::release_reply(api, &format!("_INBOX_{agent}.x"))
        .await
        .unwrap();
    let release = decode_doc::<ReleaseLatest>(&raw).unwrap().release?;
    let env = Envelope::from_bytes(&release.0).unwrap();
    Some(
        decode_doc::<ReleaseManifest>(&env.payload.0)
            .unwrap()
            .version,
    )
}

/// Whether the agent is offered a release when it asks.
async fn asks(api: &PgPool, agent: Uuid) -> bool {
    gets(api, agent).await.is_some()
}

async fn sql(pool: &PgPool, statement: &'static str) {
    sqlx::query(statement).execute(pool).await.unwrap();
}

async fn updates(pool: &PgPool, agents: &[Uuid]) {
    sqlx::query("update tenant.agent set version = '0.2.0' where id = any($1)")
        .bind(agents)
        .execute(pool)
        .await
        .unwrap();
}

async fn change(app: &Router, action: &str, role: &str) -> StatusCode {
    let req = Request::post("/api/v1/admin/rollout")
        .header("authorization", bearer(&[role]))
        .header("content-type", "application/json")
        .body(Body::from(json!({ "action": action }).to_string()))
        .unwrap();
    app.clone().oneshot(req).await.unwrap().status()
}

const NEXT_DAY: &str =
    "update msp.agent_rollout set stage_started_at = now() - interval '25 hours'";
const LATER: &str = "update tenant.agent_offer set offered_at = now() - interval '3 hours'";

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_release_reaches_a_few_agents_then_more_then_all(pool: PgPool) {
    let (client, first) = seed_agent(&pool, None, 1, "0.1.0").await;
    let mut a = vec![first];
    for seed in 2..=12 {
        a.push(seed_agent(&pool, Some(client), seed, "0.1.0").await.1);
    }
    stage_release(&pool, 5, "0.2.0").await;
    let (api, app) = (api_pool(&pool).await, app(&pool).await);

    // 5 percent of 12 is one agent: the first that asks, each time it asks.
    assert!(asks(&api, a[0]).await);
    assert!(asks(&api, a[0]).await);
    assert!(!asks(&api, a[1]).await);
    // An agent that has the release already takes no place.
    updates(&pool, &a[11..]).await;
    assert!(asks(&api, a[11]).await);

    // A day alone is not enough: that agent must have updated.
    sql(&pool, NEXT_DAY).await;
    assert!(!asks(&api, a[1]).await);
    updates(&pool, &a[..1]).await;
    // Second stage: 3 of 12, and its own day starts now.
    assert!(asks(&api, a[1]).await);
    assert!(asks(&api, a[2]).await);
    assert!(!asks(&api, a[3]).await);
    updates(&pool, &a[1..3]).await;
    assert!(!asks(&api, a[3]).await);
    let r = admin_get(&app, "/api/v1/admin/rollout").await;
    assert_eq!(r["stage"]["stage"], 2);
    assert_eq!(r["stage"]["offered"], 3);
    assert_eq!(r["stage"]["updated"], 3);

    sql(&pool, NEXT_DAY).await;
    for agent in &a[3..11] {
        assert!(asks(&api, *agent).await);
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_release_that_fails_stops_until_an_admin_goes_on(pool: PgPool) {
    let (client, one) = seed_agent(&pool, None, 1, "0.1.0").await;
    let (_, two) = seed_agent(&pool, Some(client), 2, "0.1.0").await;
    stage_release(&pool, 5, "0.2.0").await;
    let (api, app) = (api_pool(&pool).await, app(&pool).await);

    assert!(asks(&api, one).await);
    sql(&pool, LATER).await;
    assert!(!asks(&api, two).await);
    let r = admin_get(&app, "/api/v1/admin/rollout").await;
    assert_eq!(r["stage"]["paused_reason"], "1 of 1 PCs did not update");
    assert!(!asks(&api, one).await, "nobody is offered a paused release");

    assert_eq!(
        change(&app, "resume", "RMM.Technician").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        change(&app, "resume", "RMM.Admin").await,
        StatusCode::NO_CONTENT
    );
    assert!(asks(&api, two).await, "the failed agent gave up its place");

    assert_eq!(
        change(&app, "pause", "RMM.Admin").await,
        StatusCode::NO_CONTENT
    );
    assert!(!asks(&api, two).await);
    assert_eq!(
        change(&app, "everyone", "RMM.Admin").await,
        StatusCode::NO_CONTENT
    );
    assert!(asks(&api, one).await);

    // A newer release starts its own stages. Until an agent's turn comes, it
    // gets the release that went to everyone.
    stage_release(&pool, 6, "0.3.0").await;
    assert_eq!(gets(&api, one).await.as_deref(), Some("0.3.0"));
    assert_eq!(gets(&api, two).await.as_deref(), Some("0.2.0"));
    updates(&pool, &[two]).await;
    assert_eq!(gets(&api, two).await, None, "it has that one now");

    // Paused: an agent that failed the newest release gets nothing else.
    assert_eq!(
        change(&app, "pause", "RMM.Admin").await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(gets(&api, one).await, None);
    let (_, late) = seed_agent(&pool, Some(client), 3, "0.1.0").await;
    assert_eq!(gets(&api, late).await.as_deref(), Some("0.2.0"));
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn only_a_release_for_everyone_is_the_second_choice(pool: PgPool) {
    let (client, one) = seed_agent(&pool, None, 1, "0.1.0").await;
    let (_, two) = seed_agent(&pool, Some(client), 2, "0.1.0").await;
    let api = api_pool(&pool).await;
    // From before stages, then one that never got past its first stage.
    store_release(&pool, 4, "0.1.5").await;
    stage_release(&pool, 5, "0.2.0").await;
    stage_release(&pool, 6, "0.3.0").await;
    assert_eq!(gets(&api, one).await.as_deref(), Some("0.3.0"));
    assert_eq!(gets(&api, two).await.as_deref(), Some("0.1.5"));

    sqlx::query("update tenant.agent set status = 'revoked' where id = $1")
        .bind(two)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(gets(&api, two).await, None);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn an_agent_is_never_offered_an_older_version(pool: PgPool) {
    let (client, one) = seed_agent(&pool, None, 1, "0.1.0").await;
    let (_, two) = seed_agent(&pool, Some(client), 2, "0.2.0").await;
    let (api, app) = (api_pool(&pool).await, app(&pool).await);
    // The last release for everyone, first without stages and then with them.
    store_release(&pool, 4, "0.1.4").await;
    stage_release(&pool, 6, "0.3.0").await;
    assert!(asks(&api, one).await);
    assert_eq!(gets(&api, two).await, None);

    stage_release(&pool, 7, "0.1.5").await;
    change(&app, "everyone", "RMM.Admin").await;
    stage_release(&pool, 8, "0.3.1").await;
    assert!(asks(&api, one).await);
    assert_eq!(gets(&api, two).await, None);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_blocked_or_expired_release_is_not_offered(pool: PgPool) {
    let (client, one) = seed_agent(&pool, None, 1, "0.1.0").await;
    let (_, two) = seed_agent(&pool, Some(client), 2, "0.1.0").await;
    let api = api_pool(&pool).await;
    store_release(&pool, 1, "0.1.1").await;
    let by_id = store_release_until(&pool, 2, "0.1.2", now() + 86_400).await;
    store_release(&pool, 3, "0.1.3").await;
    store_release_until(&pool, 4, "0.1.4", now() - 1).await;
    stage_release(&pool, 5, "0.2.0").await;
    let block = |seq: u64, hashes: Vec<[u8; 32]>| {
        let doc = ArtifactRevocations {
            seq,
            issued_at: now() - 100,
            expires_at: now() + 86_400,
            revoked_hashes: hashes.into_iter().map(KeyId).collect(),
        };
        let pool = &pool;
        async move { store_signed(pool, "revocations", TYPE_REVOCATIONS, seq, &doc).await }
    };
    assert_eq!(gets(&api, one).await.as_deref(), Some("0.2.0"));
    assert_eq!(gets(&api, two).await.as_deref(), Some("0.1.3"), "4 expired");

    // One blocked by its file, the next by its own id.
    block(1, vec![[3; 32], by_id]).await;
    assert_eq!(gets(&api, two).await.as_deref(), Some("0.1.1"));

    // The newest is blocked too. An agent that was offered it is not stuck.
    block(2, vec![[3; 32], by_id, [5; 32]]).await;
    assert_eq!(gets(&api, one).await.as_deref(), Some("0.1.1"));
    block(3, vec![[1; 32], [3; 32], by_id, [5; 32]]).await;
    assert_eq!(gets(&api, one).await, None);
}

/// The alert for staff: what the server kit asks the database.
#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_rollout_that_paused_itself_is_reported(pool: PgPool) {
    let spec: Value = serde_json::from_str(include_str!("../../../deploy/app.json")).unwrap();
    let watch = spec["database"]["watch"].as_str().unwrap().to_owned();
    let report = || async {
        sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(watch.clone()))
            .fetch_all(&pool)
            .await
            .unwrap()
    };
    let (_, one) = seed_agent(&pool, None, 1, "0.1.0").await;
    stage_release(&pool, 5, "0.2.0").await;
    let (api, app) = (api_pool(&pool).await, app(&pool).await);
    assert!(asks(&api, one).await);
    assert!(report().await.is_empty());

    sql(&pool, LATER).await;
    assert!(!asks(&api, one).await);
    let said = report().await;
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("1 of 1 PCs did not update"), "{said:?}");

    // An admin who pauses it knows, and a newer release ends the matter.
    change(&app, "pause", "RMM.Admin").await;
    assert!(report().await.is_empty());
    sql(&pool, "update msp.agent_rollout set paused_reason = 'x'").await;
    assert_eq!(report().await.len(), 1);
    stage_release(&pool, 6, "0.3.0").await;
    assert!(report().await.is_empty());
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn agents_that_ask_together_do_not_overfill_a_stage(pool: PgPool) {
    let (client, first) = seed_agent(&pool, None, 1, "0.1.0").await;
    let mut agents = vec![first];
    for seed in 2..=4 {
        agents.push(seed_agent(&pool, Some(client), seed, "0.1.0").await.1);
    }
    stage_release(&pool, 5, "0.2.0").await;
    let api = api_pool(&pool).await;
    let (a, b, c, d) = tokio::join!(
        asks(&api, agents[0]),
        asks(&api, agents[1]),
        asks(&api, agents[2]),
        asks(&api, agents[3])
    );
    assert_eq!([a, b, c, d].iter().filter(|x| **x).count(), 1);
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
