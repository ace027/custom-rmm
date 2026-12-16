//! Agent version tracking: record_heartbeat and its device events.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::telemetry::{self, VersionChange};
use sqlx::PgPool;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};

fn shift(t: DateTime<Utc>, secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(t.timestamp() + secs, 0).unwrap()
}

type Tx = sqlx::Transaction<'static, sqlx::Postgres>;

async fn tx_as(pool: &PgPool, role: &str, scope: Scope) -> Tx {
    let mut tx = begin_scoped(pool, &scope, "test").await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("SET LOCAL ROLE {role}"))) // test-only: fixed role names
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

struct Seed {
    client: Uuid,
    device: Uuid,
    agent: Uuid,
}

async fn seed(pool: &PgPool, name: &str, key: u8) -> Seed {
    let mut tx = tx_as(pool, "rmm_api", Scope::Service("test-seed")).await;
    let client = repo::create_client(&mut tx, name).await.unwrap();
    let site = repo::create_site(&mut tx, client, "main", "UTC")
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![key; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: "host".into(),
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
            credential_pubkey: [key; 32],
            nkey: format!("U{key:02}"),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Seed {
        client,
        device,
        agent,
    }
}

async fn beat(
    pool: &PgPool,
    s: &Seed,
    at: DateTime<Utc>,
    v: Option<&str>,
) -> Option<VersionChange> {
    let mut tx = tx_as(pool, "rmm_ingest", Scope::Service("test-ingest")).await;
    let ch = telemetry::record_heartbeat(&mut tx, s.agent, at, v)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    ch
}

async fn row(pool: &PgPool, s: &Seed) -> (String, Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    sqlx::query_as("select version, version_reported_at, last_seen from tenant.agent where id = $1")
        .bind(s.agent)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn version_events(pool: &PgPool, s: &Seed) -> Vec<telemetry::DeviceEventRow> {
    let mut tx = tx_as(pool, "rmm_api", Scope::Clients(vec![s.client])).await;
    let ev = telemetry::device_events(&mut tx, s.device, 10)
        .await
        .unwrap();
    ev.into_iter()
        .filter(|e| e.r#type == "agent.version_changed")
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn same_version_stamps_the_report_and_writes_no_event(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    let at = Utc::now();
    assert_eq!(beat(&pool, &s, at, Some("0.1.0")).await, None);
    let (v, reported, seen) = row(&pool, &s).await;
    assert_eq!(v, "0.1.0");
    assert_eq!(reported.unwrap().timestamp(), at.timestamp());
    assert_eq!(seen.unwrap().timestamp(), at.timestamp());
    assert!(version_events(&pool, &s).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn new_version_updates_the_row_and_writes_one_event(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    let at = Utc::now();
    let ch = beat(&pool, &s, at, Some("1.2.3+abc")).await.unwrap();
    assert_eq!((ch.from.as_str(), ch.to.as_str()), ("0.1.0", "1.2.3+abc"));
    // A repeat of the same version adds nothing.
    assert_eq!(
        beat(&pool, &s, shift(at, 60), Some("1.2.3+abc")).await,
        None
    );
    assert_eq!(row(&pool, &s).await.0, "1.2.3+abc");
    let ev = version_events(&pool, &s).await;
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].before.as_ref().unwrap()["version"], "0.1.0");
    assert_eq!(ev[0].after.as_ref().unwrap()["version"], "1.2.3+abc");
}

#[sqlx::test(migrations = "./migrations")]
async fn no_version_only_moves_last_seen(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    let at = Utc::now();
    beat(&pool, &s, at, Some("0.1.0")).await;
    let later = shift(at, 60);
    assert_eq!(beat(&pool, &s, later, None).await, None);
    let (v, reported, seen) = row(&pool, &s).await;
    assert_eq!(v, "0.1.0");
    assert_eq!(reported.unwrap().timestamp(), at.timestamp());
    assert_eq!(seen.unwrap().timestamp(), later.timestamp());
}

#[sqlx::test(migrations = "./migrations")]
async fn an_older_report_does_not_overwrite_a_newer_version(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    let at = Utc::now();
    beat(&pool, &s, at, Some("2.0.0")).await.unwrap();
    assert_eq!(beat(&pool, &s, shift(at, -30), Some("1.0.0")).await, None);
    assert_eq!(row(&pool, &s).await.0, "2.0.0");
    assert_eq!(version_events(&pool, &s).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn version_events_are_scoped_to_their_client(pool: PgPool) {
    let a = seed(&pool, "A", 1).await;
    let b = seed(&pool, "B", 2).await;
    beat(&pool, &a, Utc::now(), Some("1.0.0")).await.unwrap();
    assert_eq!(version_events(&pool, &a).await.len(), 1);
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![b.client])).await;
    assert!(
        telemetry::device_events(&mut tx, a.device, 10)
            .await
            .unwrap()
            .is_empty()
    );
}
