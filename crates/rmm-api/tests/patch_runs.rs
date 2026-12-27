//! Installing approved updates: who is due, what the command carries, how runs
//! end, and that nothing gets around approvals and windows.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rmm_api::auth::{AuthConfig, Authenticator, DEV_ISSUER, rsa_private_der_from_pem};
use rmm_api::patch_scheduler::{scan_apps, start, tick};
use rmm_api::{AppState, TrustRoots};
use rmm_db::patch::{ScanUpdate, apply_scan};
use rmm_db::patch_run::{RunReport, finish};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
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
use sqlx::types::Uuid;
use sqlx::types::chrono::Utc;
use tower::ServiceExt;

const AUD: &str = "api://rmm-test";
const PSA: &str = "psa-app-1";
const INSTALL: &str = include_str!("../../../catalog/patching.install.json");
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

fn manifest(ceiling: &[&str]) -> Vec<u8> {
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
            cert(&key(CATALOG), vec![Role::Catalog], "catalog"),
            cert(&key(COMMAND), vec![Role::Command], "command"),
        ],
        thresholds: BTreeMap::from([(Role::Catalog, 1), (Role::Command, 1)]),
        revoked_keys: vec![],
        console_rp_id: "console.test".into(),
        console_origins: vec!["https://console.test".into()],
        capability_ceiling: ceiling.iter().map(|c| (*c).to_owned()).collect(),
        revocation_mirrors: vec![],
    };
    sign_env(TYPE_MANIFEST, to_canonical_vec(&doc).unwrap(), &key(ROOT))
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

async fn add_device(pool: &PgPool, client: Uuid, seed: u8, version: &str) -> (Uuid, Uuid) {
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
            version: version.into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (device, agent)
}

const W1: &str = "00000000-0000-0000-0000-000000000001";
const W2: &str = "00000000-0000-0000-0000-000000000002";
const APP: &str = "Google.Chrome@1.0";

struct Ctx {
    pool: PgPool,
    state: AppState,
    app: Router,
    client: Uuid,
    device: Uuid,
    agent: Uuid,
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

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    auth: &str,
    body: Value,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", auth)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    call(app, req).await
}

async fn put(app: &Router, path: &str, body: Vec<u8>) -> StatusCode {
    let req = Request::put(path)
        .header("authorization", admin())
        .header("content-type", "application/octet-stream")
        .body(Body::from(body))
        .unwrap();
    call(app, req).await.0
}

fn update(key: &str, class: &str) -> Value {
    json!({"key": key, "title": format!("Update {key}"), "kb": [], "classification": class,
        "severity": null, "installed_version": null, "available_version": null,
        "size_bytes": null, "released_at": 1_700_000_000})
}

async fn scan(
    pool: &PgPool,
    client: Uuid,
    device: Uuid,
    source: &'static str,
    restart: bool,
    updates: Vec<Value>,
) {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let s = ScanUpdate {
        source,
        at: Utc::now(),
        error: None,
        restart_required: restart,
        truncated: false,
        content_hash: [1; 32],
        updates: Value::Array(updates),
    };
    assert!(apply_scan(&mut tx, client, device, &s).await.unwrap());
    tx.commit().await.unwrap();
}

/// A client with one device that misses two Windows updates and an app.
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
    .with_integration_app_ids([PSA]);
    let roots = TrustRoots {
        keys: vec![public(&key(ROOT)).to_bytes()],
        threshold: 1,
    };
    let state = AppState::new(api_pool, auth, None, roots, "wss://nats.test".into())
        .with_command_key(Some(key(COMMAND)));
    let app = rmm_api::router(state.clone());
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let client = repo::create_client(&mut tx, "Acme").await.unwrap();
    shell::upsert_technician(&mut tx, "tech-oid", "Tess Tech")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (device, agent) = add_device(&pool, client, 1, "0.2.0").await;
    let win = vec![update(W1, "security"), update(W2, "driver")];
    scan(&pool, client, device, "windows", false, win).await;
    scan(
        &pool,
        client,
        device,
        "winget",
        false,
        vec![update(APP, "app")],
    )
    .await;
    let (env, cid) = signed(serde_json::from_str::<Definition>(INSTALL).unwrap());
    assert_eq!(
        put(
            &app,
            "/api/v1/trust/manifest",
            manifest(&["service", "patch"])
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(put(&app, "/api/v1/catalog", env).await, StatusCode::CREATED);
    Ctx {
        pool,
        state,
        app,
        client,
        device,
        agent,
        cid,
    }
}

impl Ctx {
    /// A window that opened `ago` minutes ago and lasts two hours.
    async fn schedule(&self, ago: i32, extra: Value) {
        let start: String = sqlx::query_scalar(
            "select to_char(now() at time zone 'UTC' - make_interval(mins => $1), 'HH24:MI')",
        )
        .bind(ago)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let mut body = json!({"enabled": true, "days": [1, 2, 3, 4, 5, 6, 7], "start_time": start,
            "duration_minutes": 120, "timezone": "UTC"});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        if body.get("confirm_install").is_none() {
            body["confirm_install"] = body["enabled"].clone();
        }
        let (st, v) = self.policies("PUT", body).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    async fn policies(&self, method: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/api/v1/clients/{}/patch-policies", self.client);
        send(&self.app, method, &path, &admin(), body).await
    }

    async fn decide(&self, decision: &str, updates: &[(&str, &str)]) {
        let updates: Vec<_> = updates
            .iter()
            .map(|(s, k)| json!({"source": s, "key": k}))
            .collect();
        let path = format!("/api/v1/clients/{}/update-decisions", self.client);
        let body = json!({"updates": updates, "decision": decision});
        let (st, v) = send(&self.app, "PUT", &path, &admin(), body).await;
        assert_eq!(st, StatusCode::NO_CONTENT, "{v}");
    }

    async fn sql(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.pool).await.unwrap();
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn runs(&self) -> Vec<Value> {
        let path = format!("/api/v1/clients/{}/patch-runs", self.client);
        let (st, v) = send(&self.app, "GET", &path, &admin(), Value::Null).await;
        assert_eq!(st, StatusCode::OK);
        v["items"].as_array().unwrap().clone()
    }

    async fn report(&self, agent: Uuid, error: Option<&str>, results: Value) -> bool {
        let run_id = self.runs().await[0]["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let mut tx = begin_scoped(&self.pool, &Scope::Service("test"), "test")
            .await
            .unwrap();
        sqlx::query("set local role rmm_ingest")
            .execute(&mut *tx)
            .await
            .unwrap();
        let r = RunReport {
            run_id,
            at: Utc::now(),
            error: error.map(str::to_owned),
            restart: "pending",
            results,
        };
        let stored = finish(&mut tx, agent, &r).await.unwrap();
        tx.commit().await.unwrap();
        stored
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn nothing_installs_without_an_approval_and_an_open_window(pool: PgPool) {
    let ctx = setup(pool).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "neither");
    ctx.schedule(5, json!({})).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "nothing approved");
    ctx.decide("declined", &[("windows", W2)]).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "declined");
    ctx.decide("approved", &[("windows", W1)]).await;

    ctx.schedule(5, json!({"enabled": false})).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "not enabled");
    ctx.schedule(-30, json!({})).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "window not open yet");
    ctx.schedule(105, json!({})).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "window almost over");
    ctx.schedule(5, json!({})).await;
    let site = sqlx::query_scalar::<_, Uuid>("select site_id from tenant.device limit 1")
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
    ctx.schedule(5, json!({"site_id": site, "enabled": false}))
        .await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "site excluded");
    ctx.schedule(5, json!({"site_id": site})).await;

    for (off, on, why) in [
        (
            "update tenant.device set offline_since = now()",
            "update tenant.device set offline_since = null",
            "offline",
        ),
        (
            "update tenant.client set status = 'disabled'",
            "update tenant.client set status = 'active'",
            "client disabled",
        ),
        (
            "update tenant.agent set version = '0.1.9'",
            "update tenant.agent set version = '0.2.0'",
            "old agent",
        ),
        (
            "update tenant.agent set status = 'revoked'",
            "update tenant.agent set status = 'active'",
            "agent revoked",
        ),
    ] {
        ctx.sql(off).await;
        assert_eq!(tick(&ctx.state).await.unwrap(), 0, "{why}");
        ctx.sql(on).await;
    }
    assert_eq!(ctx.count("select count(*) from tenant.patch_run").await, 0);
    assert_eq!(ctx.count("select count(*) from tenant.action_run").await, 0);
    assert_eq!(tick(&ctx.state).await.unwrap(), 1, "all conditions met");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_schedule_installs_nothing_until_an_admin_confirms_it(pool: PgPool) {
    let ctx = setup(pool).await;
    let get = || async { ctx.policies("GET", Value::Null).await.1["items"].clone() };
    ctx.decide("approved", &[("windows", W1)]).await;
    ctx.schedule(5, json!({"confirm_install": false})).await;
    let v = get().await;
    assert_eq!(v[0]["needs_confirmation"], true);
    assert!(v[0]["install_confirmed_at"].is_null());
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "not confirmed");

    // Switching it off ends a confirmation; other changes keep it.
    ctx.schedule(5, json!({})).await;
    assert!(get().await[0]["install_confirmed_by"].is_string());
    ctx.schedule(5, json!({"enabled": false})).await;
    assert_eq!(get().await[0]["needs_confirmation"], false);
    ctx.schedule(5, json!({"confirm_install": false})).await;
    assert_eq!(get().await[0]["needs_confirmation"], true);
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "switched on again");
    ctx.schedule(5, json!({})).await;
    ctx.schedule(6, json!({"confirm_install": false})).await;
    assert_eq!(get().await[0]["needs_confirmation"], false);

    // The client's confirmation does not cover a site's own schedule.
    let site: Uuid = sqlx::query_scalar("select site_id from tenant.device limit 1")
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
    ctx.schedule(5, json!({"site_id": site, "confirm_install": false}))
        .await;
    assert_eq!(get().await[1]["needs_confirmation"], true);
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "site not confirmed");
    ctx.schedule(5, json!({"site_id": site})).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 1);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_change_after_the_lookup_still_stops_the_start(pool: PgPool) {
    let ctx = setup(pool).await;
    let start = || async { start(&ctx.state, ctx.device).await.unwrap() };
    ctx.decide("approved", &[("windows", W1)]).await;
    ctx.schedule(5, json!({"confirm_install": false})).await;
    assert!(!start().await, "not confirmed");
    ctx.schedule(5, json!({"enabled": false})).await;
    assert!(!start().await, "switched off");
    ctx.schedule(-30, json!({})).await;
    assert!(!start().await, "window moved");
    ctx.schedule(5, json!({})).await;
    ctx.decide("declined", &[("windows", W1)]).await;
    assert!(!start().await, "declined");
    assert_eq!(ctx.count("select count(*) from tenant.patch_run").await, 0);
    ctx.decide("approved", &[("windows", W1)]).await;
    assert!(start().await);
    assert!(!start().await, "already under way");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn winget_is_off_until_turned_on(pool: PgPool) {
    let ctx = setup(pool).await;
    ctx.schedule(5, json!({"auto_apps": ["vendor.app"]})).await;
    ctx.decide("approved", &[("winget", APP)]).await;
    assert_eq!(
        tick(&ctx.state).await.unwrap(),
        0,
        "apps alone start no run"
    );
    assert_eq!(scan_apps(&ctx.state).await.unwrap(), 0);
    let path = format!("/api/v1/clients/{}/patch-policies", ctx.client);
    let (_, v) = send(&ctx.app, "GET", &path, &admin(), Value::Null).await;
    assert_eq!(v["items"][0]["winget_enabled"], false);

    // Nor does a run for Windows updates carry them.
    ctx.decide("approved", &[("windows", W1)]).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 1);
    let sent = "select count(*) from tenant.action_run where params->>'winget' = ''";
    assert_eq!(ctx.count(sent).await, 1);

    // Turned on, devices are asked for app updates once a day.
    ctx.schedule(5, json!({"winget_enabled": true})).await;
    assert_eq!(scan_apps(&ctx.state).await.unwrap(), 1);
    assert_eq!(scan_apps(&ctx.state).await.unwrap(), 0);
    ctx.sql("update tenant.winget_scan_request set requested_at = now() - interval '25 hours'")
        .await;
    assert_eq!(scan_apps(&ctx.state).await.unwrap(), 1);
    let audited = "select count(*) from msp.audit_event where action = 'updates.scan'";
    assert_eq!(ctx.count(audited).await, 2);

    // A site's own schedule decides for its devices.
    ctx.sql(
        "insert into tenant.patch_policy (client_id, site_id, enabled, days, start_time,
               duration_minutes, timezone, updated_by)
             select client_id, site_id, true, '{1}', '01:00', 60, 'UTC', 'test'
             from tenant.device",
    )
    .await;
    ctx.sql("delete from tenant.winget_scan_request").await;
    assert_eq!(scan_apps(&ctx.state).await.unwrap(), 0);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_run_carries_only_approved_updates_and_happens_once_per_window(pool: PgPool) {
    let ctx = setup(pool).await;
    ctx.schedule(5, json!({"winget_enabled": true})).await;
    ctx.decide("approved", &[("windows", W1), ("winget", APP)])
        .await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 1);
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "already queued");

    let params: Value = sqlx::query_scalar("select params from tenant.action_run")
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
    assert_eq!(params["windows"], W1);
    assert_eq!(params["winget"], APP);
    assert_eq!(params["restart"], false);
    let left = params["window_end"].as_i64().unwrap() - Utc::now().timestamp();
    assert!((113 * 60..=116 * 60).contains(&left), "{left}");
    let audited = "select count(*) from msp.audit_event where action = 'patch.run'
        and detail->'updates' ? 'windows:00000000-0000-0000-0000-000000000001'";
    assert_eq!(ctx.count(audited).await, 1);

    // The action only says that the job started.
    ctx.sql("update tenant.action_run set status = 'succeeded'")
        .await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0);
    assert_eq!(ctx.runs().await[0]["status"], "running");

    let results = json!([
        {"source": "windows", "key": W1, "outcome": "installed", "error": null},
        {"source": "winget", "key": APP, "outcome": "failed", "error": "exit 5"},
        {"source": "windows", "key": W2, "outcome": "installed", "error": null}
    ]);
    let (_, other_agent) = add_device(&ctx.pool, ctx.client, 2, "0.2.0").await;
    assert!(!ctx.report(other_agent, None, results.clone()).await);
    assert!(ctx.report(ctx.agent, None, results.clone()).await);
    assert!(!ctx.report(ctx.agent, Some("again"), results).await);
    let run = &ctx.runs().await[0];
    assert_eq!(run["status"], "partial");
    assert_eq!(run["restart"], "pending");
    assert_eq!(
        [
            &run["update_count"],
            &run["installed_count"],
            &run["failed_count"]
        ],
        [2, 1, 1]
    );
    let path = format!("/api/v1/patch-runs/{}", run["id"].as_str().unwrap());
    let (_, v) = send(&ctx.app, "GET", &path, &admin(), Value::Null).await;
    assert_eq!(v["updates"][0]["outcome"], "installed");
    assert_eq!(v["updates"][1]["error"], "exit 5");
    let hooks =
        "select count(*) from tenant.webhook_outbox where event_type = 'patch_run.finished'";
    assert_eq!(ctx.count(hooks).await, 1);

    // Still approved and still missing, but not again in this window.
    assert_eq!(tick(&ctx.state).await.unwrap(), 0);
    ctx.sql("update tenant.patch_run set window_starts_at = window_starts_at - interval '1 day'")
        .await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 1, "the next window");

    // Another client's technician sees none of it.
    let list = format!("/api/v1/clients/{}/patch-runs", ctx.client);
    for p in [&path, &list] {
        let (st, _) = send(&ctx.app, "GET", p, &tech(PSA), Value::Null).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn runs_the_device_never_started_are_retried_a_few_times(pool: PgPool) {
    let ctx = setup(pool).await;
    ctx.schedule(5, json!({})).await;
    ctx.decide("approved", &[("windows", W1)]).await;
    for attempt in 1..=3 {
        assert_eq!(tick(&ctx.state).await.unwrap(), 1, "attempt {attempt}");
        ctx.sql("update tenant.patch_run set created_at = now() - interval '16 minutes' where status = 'queued'").await;
    }
    assert_eq!(tick(&ctx.state).await.unwrap(), 0, "enough attempts");
    assert!(ctx.runs().await.iter().all(|r| r["status"] == "expired"));

    // A report that arrives after all still counts.
    let done = json!([{"source": "windows", "key": W1, "outcome": "installed", "error": null}]);
    assert!(ctx.report(ctx.agent, None, done).await);
    assert_eq!(
        ctx.count("select count(*) from tenant.patch_run where status = 'succeeded'")
            .await,
        1
    );
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn runs_that_fail_or_go_silent_end_as_failed(pool: PgPool) {
    let ctx = setup(pool).await;
    ctx.schedule(5, json!({})).await;
    ctx.decide("approved", &[("windows", W1)]).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 1);
    ctx.sql(
        r#"update tenant.action_run set status = 'failed',
             stages = '[{"stage": "steps", "ok": false, "detail": "busy"}]'"#,
    )
    .await;
    assert_eq!(
        tick(&ctx.state).await.unwrap(),
        0,
        "a failure is not retried"
    );
    let run = &ctx.runs().await[0];
    assert_eq!(
        (&run["status"], &run["error"]),
        (&json!("failed"), &json!("busy"))
    );

    ctx.sql("update tenant.patch_run set window_starts_at = window_starts_at - interval '1 day'")
        .await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 1);
    ctx.sql("update tenant.action_run set status = 'succeeded' where status = 'queued'")
        .await;
    tick(&ctx.state).await.unwrap();
    ctx.sql("update tenant.patch_run set window_ends_at = now() - interval '7 hours' where status = 'running'").await;
    tick(&ctx.state).await.unwrap();
    assert_eq!(ctx.runs().await[0]["status"], "failed");
    let audited = "select count(*) from msp.audit_event where action = 'patch.run_finished'";
    assert_eq!(ctx.count(audited).await, 2);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_waiting_restart_is_done_only_when_allowed(pool: PgPool) {
    let ctx = setup(pool).await;
    let waiting = vec![update(W1, "security")];
    scan(&ctx.pool, ctx.client, ctx.device, "windows", true, waiting).await;
    ctx.schedule(5, json!({})).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 0);
    ctx.schedule(5, json!({"restart": "if_needed"})).await;
    assert_eq!(tick(&ctx.state).await.unwrap(), 1);
    let params: Value = sqlx::query_scalar("select params from tenant.action_run")
        .fetch_one(&ctx.pool)
        .await
        .unwrap();
    assert_eq!(params["restart"], true);
    assert_eq!(
        (&params["windows"], &params["winget"]),
        (&json!(""), &json!(""))
    );
    assert!(ctx.report(ctx.agent, None, json!([])).await);
    assert_eq!(ctx.runs().await[0]["status"], "succeeded");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn people_cannot_run_the_install_action_directly(pool: PgPool) {
    let ctx = setup(pool).await;
    let params =
        json!({"run_id": "x", "windows": W2, "winget": "", "window_end": 0, "restart": true});
    let issue = json!({"definition_content_id": ctx.cid, "params": params});
    let path = format!("/api/v1/agents/{}/actions", ctx.agent);
    let (st, v) = send(&ctx.app, "POST", &path, &admin(), issue.clone()).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("approving"), "{v}");
    let mut bulk = issue;
    bulk["client_id"] = json!(ctx.client);
    let (st, _) = send(
        &ctx.app,
        "POST",
        "/api/v1/bulk-actions/preview",
        &admin(),
        bulk,
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(ctx.count("select count(*) from tenant.action_run").await, 0);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn a_server_that_cannot_install_says_so(pool: PgPool) {
    let ctx = setup(pool).await;
    ctx.schedule(5, json!({})).await;
    ctx.decide("approved", &[("windows", W1)]).await;
    let path = format!("/api/v1/clients/{}/patch-policies", ctx.client);
    let get = || async { send(&ctx.app, "GET", &path, &admin(), Value::Null).await.1 };
    assert_eq!(get().await["install_ready"], true);
    ctx.sql("delete from msp.trust_artifact").await;
    assert_eq!(
        put(&ctx.app, "/api/v1/trust/manifest", manifest(&["service"])).await,
        StatusCode::NO_CONTENT
    );
    let v = get().await;
    assert_eq!(v["install_ready"], false);
    assert!(
        v["install_blocked"].as_str().unwrap().contains("ceiling"),
        "{v}"
    );
    assert_eq!(tick(&ctx.state).await.unwrap(), 0);
    assert_eq!(ctx.count("select count(*) from tenant.patch_run").await, 0);
    let mut body = json!({"enabled": true, "confirm_install": true, "days": [1],
        "start_time": "01:00", "duration_minutes": 60, "timezone": "UTC"});
    let (st, v) = ctx.policies("PUT", body.clone()).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    body["enabled"] = json!(false);
    let (st, _) = ctx.policies("PUT", body).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    ctx.sql("delete from msp.action_definition").await;
    let v = get().await;
    assert!(
        v["install_blocked"].as_str().unwrap().contains("missing"),
        "{v}"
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
