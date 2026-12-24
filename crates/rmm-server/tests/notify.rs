//! Notify worker end to end: signed thin payloads, rotation, retry, ordering
//! and refusal against a local receiver.
//!
//! The package has no library target, so the module is compiled in directly.
//! The tests run against a fresh database created once per run on the server
//! named by `DATABASE_URL` (skipped when unset), so subscriptions and outbox
//! rows left in the shared dev database by other tests, end-to-end scripts or
//! a running notify container never reach this worker. Tests share that fresh
//! database and its single fan-out cursor, so they run one at a time.
//! State beyond what `rmm_db` exposes (attempts, `next_attempt_at`) is not
//! readable from here; dead letters and the receiver's view are.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[allow(dead_code)]
#[path = "../src/notify/mod.rs"]
mod notify;

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use rmm_api::recording_crypto::Key;
use rmm_api::webhooks::seal_secret;
use rmm_db::delivery::{self, DeadLetterRow};
use rmm_db::repo::{self, NewDevice, Tx};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::webhooks::{self, NewSubscription};
use serde_json::Value;
use uuid::Uuid;

use notify::guard::GuardConfig;
use notify::sign::signature_header;
use notify::worker::{Db, Worker};

static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const KEY: [u8; 32] = [9; 32];

static TEST_DB: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
const TEST_DB_PREFIX: &str = "notify_test_";

/// URL of this run's own database, created (and migrated) on first use on the
/// server named by `DATABASE_URL`; `None` when that is unset. Databases left by
/// earlier runs are dropped first (one still in use by a concurrent run is
/// left alone).
async fn database_url() -> Option<String> {
    let Ok(base) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping database test");
        return None;
    };
    let url = TEST_DB
        .get_or_init(|| async move {
            let admin = rmm_db::connect(&base).await.unwrap();
            let stale: Vec<String> = sqlx::query_scalar(
                "select datname from pg_database where starts_with(datname, $1)",
            )
            .bind(TEST_DB_PREFIX)
            .fetch_all(&admin)
            .await
            .unwrap();
            for name in stale {
                let drop = format!("drop database if exists \"{name}\"");
                // Audited: `name` comes from pg_database and is quoted.
                let _ = sqlx::query(sqlx::AssertSqlSafe(drop)).execute(&admin).await;
            }
            let name = format!("{TEST_DB_PREFIX}{}", Uuid::new_v4().simple());
            let create = format!("create database \"{name}\"");
            // Audited: `name` is the constant prefix and a hex uuid.
            sqlx::query(sqlx::AssertSqlSafe(create))
                .execute(&admin)
                .await
                .unwrap();
            admin.close().await;
            let (server, _) = base.rsplit_once('/').unwrap();
            let url = format!("{server}/{name}");
            rmm_db::migrate(&rmm_db::connect(&url).await.unwrap())
                .await
                .unwrap();
            url
        })
        .await;
    Some(url.clone())
}

async fn admin_tx(url: &str) -> Tx<'static> {
    let pool = rmm_db::connect(url).await.unwrap();
    rmm_db::migrate(&pool).await.unwrap();
    begin_scoped(&pool, &Scope::Service("notify-test"), "test")
        .await
        .unwrap()
}

// --- receiver ---------------------------------------------------------------

#[derive(Clone)]
struct Hit {
    headers: HeaderMap,
    body: Vec<u8>,
}

#[derive(Default)]
struct Recv {
    hits: Mutex<Vec<Hit>>,
    status: AtomicU16,
    delay_ms: AtomicU64,
    redirect: AtomicBool,
    other_hits: AtomicUsize,
}

impl Recv {
    fn count(&self) -> usize {
        self.hits.lock().unwrap().len()
    }
    fn first(&self) -> Hit {
        self.hits.lock().unwrap()[0].clone()
    }
    fn types(&self) -> Vec<String> {
        self.hits
            .lock()
            .unwrap()
            .iter()
            .map(|h| payload(&h.body)["type"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn payload(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap()
}

async fn hook(State(r): State<Arc<Recv>>, headers: HeaderMap, body: Bytes) -> Response {
    r.hits.lock().unwrap().push(Hit {
        headers,
        body: body.to_vec(),
    });
    let delay = r.delay_ms.load(Ordering::Relaxed);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    if r.redirect.load(Ordering::Relaxed) {
        return (StatusCode::FOUND, [("location", "/other")]).into_response();
    }
    StatusCode::from_u16(r.status.load(Ordering::Relaxed))
        .unwrap()
        .into_response()
}

async fn other(State(r): State<Arc<Recv>>) -> StatusCode {
    r.other_hits.fetch_add(1, Ordering::Relaxed);
    StatusCode::OK
}

/// A receiver on 127.0.0.1 answering `status`; returns it and its hook URL.
async fn receiver(status: u16) -> (Arc<Recv>, String) {
    let recv = Arc::new(Recv::default());
    recv.status.store(status, Ordering::Relaxed);
    let app = Router::new()
        .route("/hook", post(hook))
        .route("/other", post(other).get(other))
        .with_state(recv.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.ok() });
    (recv, url)
}

// --- database seeding -------------------------------------------------------

fn key() -> Key {
    Key::new(KEY)
}

fn subscription(
    id: Uuid,
    client: Uuid,
    url: &str,
    key: &Key,
    secret: &[u8; 32],
) -> NewSubscription {
    let (secret_ct, secret_nonce) = seal_secret(key, id, secret).unwrap();
    NewSubscription {
        id,
        url: url.to_owned(),
        event_types: vec!["device.*".into()],
        client_ids: Some(vec![client]),
        secret_ct,
        secret_nonce,
        created_by: "test".into(),
    }
}

struct Seeded {
    device: Uuid,
    sub: Uuid,
}

/// A client with one `pending_review` device (event `device.created`) and a
/// subscription to that client's device events.
async fn seed(db_url: &str, endpoint: &str, sealing_key: &Key, secret: &[u8; 32]) -> Seeded {
    let mut tx = admin_tx(db_url).await;
    let client = repo::create_client(&mut tx, &format!("notify-{}", Uuid::new_v4()))
        .await
        .unwrap();
    let site = repo::create_site(&mut tx, client, "main", "UTC")
        .await
        .unwrap();
    let sub = Uuid::new_v4();
    webhooks::insert_subscription(
        &mut tx,
        subscription(sub, client, endpoint, sealing_key, secret),
    )
    .await
    .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: Uuid::new_v4().as_bytes().to_vec(),
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: "host".into(),
            status: "pending_review".into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Seeded { device, sub }
}

/// A second event (`device.updated`) for the seeded device.
async fn approve(db_url: &str, device: Uuid) {
    let mut tx = admin_tx(db_url).await;
    repo::approve_device(&mut tx, device)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
}

async fn finish(db_url: &str, sub: Uuid) {
    let mut tx = admin_tx(db_url).await;
    webhooks::delete_subscription(&mut tx, sub).await.unwrap();
    tx.commit().await.unwrap();
}

async fn dead(db_url: &str, sub: Uuid) -> Vec<DeadLetterRow> {
    let mut tx = admin_tx(db_url).await;
    delivery::dead_letters(&mut tx, sub, None, 50)
        .await
        .unwrap()
}

// --- worker driving ---------------------------------------------------------

async fn worker(db_url: &str, guard: GuardConfig) -> Worker {
    Worker::new(Db::connect(db_url).await.unwrap(), key(), guard)
}

fn loopback() -> GuardConfig {
    GuardConfig::for_tests_allow_loopback("127.0.0.1")
}

/// Run cycles until `done` holds (the outbox fan-out waits for old
/// transactions, so a few cycles may be needed).
async fn drive(w: &Worker, done: impl Fn() -> bool) {
    for _ in 0..100 {
        w.run_once().await.unwrap();
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("condition not reached");
}

/// Run cycles until the subscription has a dead letter, and return them.
async fn drive_dead(w: &Worker, db: &str, sub: Uuid) -> Vec<DeadLetterRow> {
    for _ in 0..100 {
        w.run_once().await.unwrap();
        let letters = dead(db, sub).await;
        if !letters.is_empty() {
            return letters;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no dead letter recorded");
}

/// Run a few more cycles.
async fn cycles(w: &Worker, n: usize) {
    for _ in 0..n {
        w.run_once().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Clock 25 hours ahead: a failure then exceeds the 24 h window and is dead.
fn in_25h() -> SystemTime {
    SystemTime::now() + Duration::from_secs(25 * 3600)
}

fn header(h: &HeaderMap, name: &str) -> String {
    h.get(name).unwrap().to_str().unwrap().to_owned()
}

// --- tests ------------------------------------------------------------------

#[tokio::test]
async fn delivers_thin_signed_payload() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(200).await;
    let secret = [3u8; 32];
    let s = seed(&db, &url, &key(), &secret).await;
    let w = worker(&db, loopback()).await;
    drive(&w, || recv.count() == 1).await;

    let hit = recv.first();
    let body = payload(&hit.body);
    let mut top: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    top.sort_unstable();
    assert_eq!(top, ["data", "id", "occurred_at", "seq", "type"]);
    assert_eq!(body["type"], "device.created");
    let mut data: Vec<&str> = body["data"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    data.sort_unstable();
    assert_eq!(data, ["client_id", "id", "url"]);
    assert_eq!(body["data"]["id"], s.device.to_string());
    assert_eq!(body["data"]["url"], format!("/api/v1/devices/{}", s.device));

    assert_eq!(header(&hit.headers, "content-type"), "application/json");
    let id = header(&hit.headers, "webhook-id");
    assert_eq!(id, body["id"].as_str().unwrap());
    let ts: i64 = header(&hit.headers, "webhook-timestamp").parse().unwrap();
    assert_eq!(
        header(&hit.headers, "webhook-signature"),
        signature_header(&id, ts, &hit.body, &[&secret])
    );
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn rotation_signs_with_both_secrets() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(200).await;
    let (old, new) = ([3u8; 32], [4u8; 32]);
    let s = seed(&db, &url, &key(), &old).await;
    let (ct, nonce) = seal_secret(&key(), s.sub, &new).unwrap();
    let mut tx = admin_tx(&db).await;
    assert!(
        webhooks::rotate_secret(&mut tx, s.sub, ct, nonce, 3600)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();

    let w = worker(&db, loopback()).await;
    drive(&w, || recv.count() == 1).await;
    let hit = recv.first();
    let id = header(&hit.headers, "webhook-id");
    let ts: i64 = header(&hit.headers, "webhook-timestamp").parse().unwrap();
    let sig = header(&hit.headers, "webhook-signature");
    let entries: Vec<&str> = sig.split(' ').collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0], signature_header(&id, ts, &hit.body, &[&new]));
    assert_eq!(entries[1], signature_header(&id, ts, &hit.body, &[&old]));
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn failure_is_retried_later_not_at_once() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(500).await;
    let s = seed(&db, &url, &key(), &[3; 32]).await;
    let w = worker(&db, loopback()).await;
    drive(&w, || recv.count() == 1).await;
    cycles(&w, 3).await;
    // Backed off by at least 24 s, and not dead yet.
    assert_eq!(recv.count(), 1);
    assert!(dead(&db, s.sub).await.is_empty());
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn old_delivery_dies_on_failure() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(500).await;
    let s = seed(&db, &url, &key(), &[3; 32]).await;
    let w = worker(&db, loopback()).await.with_clock(in_25h);
    let letters = drive_dead(&w, &db, s.sub).await;
    assert_eq!(recv.count(), 1);
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0].attempts, 1);
    assert_eq!(letters[0].last_status, Some(500));
    assert_eq!(letters[0].event_type, "device.created");
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn same_resource_events_are_ordered() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(500).await;
    let s = seed(&db, &url, &key(), &[3; 32]).await;
    approve(&db, s.device).await;
    let w = worker(&db, loopback()).await;
    drive(&w, || recv.count() == 1).await;
    cycles(&w, 3).await;
    // The first event failed and is backing off, so the second is held back.
    assert_eq!(recv.types(), ["device.created"]);
    finish(&db, s.sub).await;

    let (recv, url) = receiver(200).await;
    let s = seed(&db, &url, &key(), &[3; 32]).await;
    approve(&db, s.device).await;
    drive(&worker(&db, loopback()).await, || recv.count() == 2).await;
    assert_eq!(recv.types(), ["device.created", "device.updated"]);
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn production_guard_refuses_loopback_http() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(200).await;
    let s = seed(&db, &url, &key(), &[3; 32]).await;
    let w = worker(&db, GuardConfig::from_allowlist("127.0.0.1"))
        .await
        .with_clock(in_25h);
    let letters = drive_dead(&w, &db, s.sub).await;
    assert_eq!(letters[0].last_status, None);
    assert!(
        letters[0]
            .last_error
            .as_deref()
            .unwrap()
            .starts_with("refused")
    );
    assert_eq!(recv.count(), 0);
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(200).await;
    recv.redirect.store(true, Ordering::Relaxed);
    let s = seed(&db, &url, &key(), &[3; 32]).await;
    let w = worker(&db, loopback()).await.with_clock(in_25h);
    let letters = drive_dead(&w, &db, s.sub).await;
    assert_eq!(recv.count(), 1);
    assert_eq!(recv.other_hits.load(Ordering::Relaxed), 0);
    assert_eq!(letters[0].last_status, Some(302));
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn undecryptable_secret_fails_generically() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(200).await;
    // Sealed under another key than the worker's.
    let s = seed(&db, &url, &Key::new([1; 32]), &[3; 32]).await;
    let w = worker(&db, loopback()).await.with_clock(in_25h);
    let letters = drive_dead(&w, &db, s.sub).await;
    assert_eq!(
        letters[0].last_error.as_deref(),
        Some("signing secret unavailable")
    );
    assert_eq!(recv.count(), 0);
    finish(&db, s.sub).await;
}

#[tokio::test]
async fn slow_receiver_times_out_after_five_seconds() {
    let Some(db) = database_url().await else {
        return;
    };
    let _g = LOCK.lock().await;
    let (recv, url) = receiver(200).await;
    recv.delay_ms.store(8000, Ordering::Relaxed);
    let s = seed(&db, &url, &key(), &[3; 32]).await;
    let w = worker(&db, loopback()).await.with_clock(in_25h);
    let started = std::time::Instant::now();
    let letters = drive_dead(&w, &db, s.sub).await;
    assert!(started.elapsed() < Duration::from_secs(8));
    assert_eq!(letters[0].last_error.as_deref(), Some("request timed out"));
    finish(&db, s.sub).await;
}
