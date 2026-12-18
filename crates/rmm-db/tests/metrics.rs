//! Bucketed metric series: aggregation, client scoping and the statement timeout.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::metrics::{MetricPoint, metric_series};
use rmm_db::repo::{self, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::telemetry::{self, MetricRow};
use sqlx::PgPool;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};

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
    tx.commit().await.unwrap();
    Seed { client, device }
}

fn at(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).unwrap()
}

/// Samples at `base + offset` seconds with the given values.
async fn insert(pool: &PgPool, s: &Seed, base: i64, samples: &[(i64, f64)]) {
    let rows: Vec<MetricRow> = samples
        .iter()
        .map(|(off, v)| MetricRow {
            time: at(base + off),
            client_id: s.client,
            device_id: s.device,
            metric: "cpu".into(),
            value: *v,
        })
        .collect();
    let mut tx = tx_as(pool, "rmm_ingest", Scope::Service("test-ingest")).await;
    telemetry::insert_metrics(&mut tx, &rows).await.unwrap();
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn aggregates_per_bucket_and_scopes_by_client(pool: PgPool) {
    let a = seed(&pool, "A", 1).await;
    let b = seed(&pool, "B", 2).await;
    // Bucket-aligned base; 5-minute buckets.
    let base = (Utc::now().timestamp() / 300) * 300 - 3600;
    insert(
        &pool,
        &a,
        base,
        &[(0, 1.0), (60, 3.0), (299, 5.0), (300, 10.0)],
    )
    .await;
    insert(&pool, &b, base, &[(0, 99.0)]).await;
    // Window end is not a bucket multiple: 700s covers 3 buckets, the last partial.
    let (from, to) = (at(base), at(base + 700));

    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![a.client])).await;
    let pts = metric_series(&mut tx, a.device, "cpu", from, to, 300)
        .await
        .unwrap();
    assert_eq!(
        pts,
        vec![
            MetricPoint {
                t: at(base),
                avg: 3.0,
                min: 1.0,
                max: 5.0,
                count: 3
            },
            MetricPoint {
                t: at(base + 300),
                avg: 10.0,
                min: 10.0,
                max: 10.0,
                count: 1
            },
        ]
    );
    // Other client's device is invisible; unknown metric and empty window are empty.
    assert!(
        metric_series(&mut tx, b.device, "cpu", from, to, 300)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        metric_series(&mut tx, a.device, "mem", from, to, 300)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        metric_series(
            &mut tx,
            a.device,
            "cpu",
            at(base - 7200),
            at(base - 3600),
            300
        )
        .await
        .unwrap()
        .is_empty()
    );
    // `to` is exclusive.
    let one = metric_series(&mut tx, a.device, "cpu", from, at(base + 300), 300)
        .await
        .unwrap();
    assert_eq!(one.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn service_scope_sees_nothing_through_the_view(pool: PgPool) {
    let a = seed(&pool, "A", 1).await;
    let base = Utc::now().timestamp() - 600;
    insert(&pool, &a, base, &[(0, 1.0)]).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    let pts = metric_series(&mut tx, a.device, "cpu", at(base - 60), at(base + 600), 60)
        .await
        .unwrap();
    assert!(pts.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn sets_statement_timeout(pool: PgPool) {
    let a = seed(&pool, "A", 1).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![a.client])).await;
    metric_series(&mut tx, a.device, "cpu", at(0), at(60), 60)
        .await
        .unwrap();
    let t: String = sqlx::query_scalar("show statement_timeout")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(t, "2s");
}

#[sqlx::test(migrations = "./migrations")]
async fn blocked_metric_series_hits_its_timeout_as_sqlstate_57014(pool: PgPool) {
    let a = seed(&pool, "A", 1).await;
    // A second connection holds the table lock, so the view query waits on it.
    let mut locker = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE ts_private.metrics IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *locker)
        .await
        .unwrap();
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![a.client])).await;
    let e = metric_series(&mut tx, a.device, "cpu", at(0), at(60), 60)
        .await
        .unwrap_err();
    // The shape the API's `is_timeout` matches.
    assert!(
        matches!(&e, rmm_db::DbError::Sqlx(sqlx::Error::Database(d)) if d.code().as_deref() == Some("57014")),
        "{e:?}"
    );
    locker.rollback().await.unwrap();
}
