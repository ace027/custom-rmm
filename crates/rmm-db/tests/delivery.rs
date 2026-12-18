//! Delivery fan-out, claiming, retry, dead-letter and replay against Postgres.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::delivery;
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::webhooks::{self, NewSubscription};
use sqlx::PgPool;
use sqlx::types::Uuid;
use sqlx::types::chrono::Utc;

type Tx = sqlx::Transaction<'static, sqlx::Postgres>;

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

const CA: u128 = 0xA;
const CB: u128 = 0xB;

async fn notify_tx(pool: &PgPool) -> Tx {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE rmm_notify")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

async fn api_tx(pool: &PgPool) -> Tx {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE rmm_api")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

async fn subscribe(pool: &PgPool, n: u128, types: &[&str], clients: Option<Vec<Uuid>>) -> Uuid {
    let mut tx = api_tx(pool).await;
    webhooks::insert_subscription(
        &mut tx,
        NewSubscription {
            id: uid(n),
            url: format!("https://hooks.example/{n}"),
            event_types: types.iter().map(|t| (*t).to_owned()).collect(),
            client_ids: clients,
            secret_ct: vec![1, 2, 3],
            secret_nonce: vec![4, 5, 6],
            created_by: "test".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    uid(n)
}

/// Outbox rows are inserted directly; the triggers that normally write them
/// are covered by tests/webhooks.rs and fan-out only reads the table.
async fn emit(conn: &mut sqlx::PgConnection, client: u128, event: &str, resource: &str) {
    sqlx::query(
        "insert into tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
         values ($1, $2, 'device', $3)",
    )
    .bind(uid(client))
    .bind(event)
    .bind(resource)
    .execute(conn)
    .await
    .unwrap();
}

/// Wait until every outbox row is below the xmin horizon; transactions of
/// tests running in parallel on the same cluster can briefly hold it back.
async fn settle(pool: &PgPool) {
    for _ in 0..200 {
        let (all, visible): (i64, i64) = sqlx::query_as(
            "select count(*), count(*) filter (where xid < pg_snapshot_xmin(pg_current_snapshot()))
             from tenant.webhook_outbox",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if all == visible {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("outbox never settled");
}

async fn fan(pool: &PgPool) -> usize {
    settle(pool).await;
    fan_now(pool).await
}

async fn fan_now(pool: &PgPool) -> usize {
    let mut tx = notify_tx(pool).await;
    let n = delivery::fan_out(&mut tx, 100).await.unwrap();
    tx.commit().await.unwrap();
    n
}

async fn claim(pool: &PgPool, limit: i64) -> Vec<delivery::Claimed> {
    let mut tx = notify_tx(pool).await;
    let c = delivery::claim(&mut tx, limit, 300).await.unwrap();
    tx.commit().await.unwrap();
    c
}

async fn count(pool: &PgPool, sub: Uuid) -> i64 {
    sqlx::query_scalar("select count(*) from msp.webhook_delivery where subscription_id = $1")
        .bind(sub)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn fan_out_matches_exactly_once(pool: PgPool) {
    let exact = subscribe(&pool, 1, &["device.created"], None).await;
    let wild = subscribe(&pool, 2, &["device.*"], None).await;
    let only_b = subscribe(&pool, 3, &["device.*"], Some(vec![uid(CB)])).await;
    let gone = subscribe(&pool, 4, &["device.*"], None).await;
    let mut tx = api_tx(&pool).await;
    assert!(webhooks::delete_subscription(&mut tx, gone).await.unwrap());
    tx.commit().await.unwrap();

    let mut c = pool.acquire().await.unwrap();
    emit(&mut c, CA, "device.created", "d1").await;
    emit(&mut c, CA, "device.updated", "d1").await;
    emit(&mut c, CB, "device.created", "d2").await;
    emit(&mut c, CA, "action_run.queued", "r1").await;
    drop(c);

    assert_eq!(fan(&pool).await, 4);
    assert_eq!(count(&pool, exact).await, 2);
    assert_eq!(count(&pool, wild).await, 3);
    assert_eq!(count(&pool, only_b).await, 1);
    assert_eq!(count(&pool, gone).await, 0);
    // Cursor advanced: nothing is consumed or created twice.
    assert_eq!(fan(&pool).await, 0);
    assert_eq!(count(&pool, wild).await, 3);
}

#[sqlx::test(migrations = "./migrations")]
async fn fan_out_without_subscriptions_advances_cursor(pool: PgPool) {
    let mut c = pool.acquire().await.unwrap();
    emit(&mut c, CA, "device.created", "d1").await;
    drop(c);
    assert_eq!(fan(&pool).await, 1);
    let sub = subscribe(&pool, 1, &["device.*"], None).await;
    assert_eq!(fan(&pool).await, 0);
    assert_eq!(count(&pool, sub).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn late_commit_is_not_skipped(pool: PgPool) {
    let sub = subscribe(&pool, 1, &["device.*"], None).await;
    let mut t1 = pool.begin().await.unwrap();
    emit(&mut t1, CA, "device.created", "x").await;
    let mut t2 = pool.begin().await.unwrap();
    emit(&mut t2, CA, "device.created", "y").await;
    t2.commit().await.unwrap();

    // Y committed first but X is still open: both are withheld.
    assert_eq!(fan_now(&pool).await, 0);
    t1.commit().await.unwrap();
    assert_eq!(fan(&pool).await, 2);
    assert_eq!(count(&pool, sub).await, 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn claim_orders_per_resource(pool: PgPool) {
    let sub = subscribe(&pool, 1, &["device.*"], None).await;
    let mut c = pool.acquire().await.unwrap();
    emit(&mut c, CA, "device.created", "d1").await;
    emit(&mut c, CA, "device.updated", "d1").await;
    emit(&mut c, CA, "device.created", "d2").await;
    drop(c);
    fan(&pool).await;

    let first = claim(&pool, 10).await;
    let res: Vec<_> = first
        .iter()
        .map(|c| (c.outbox.resource_id.as_str(), c.outbox.event_type.as_str()))
        .collect();
    assert_eq!(res, [("d1", "device.created"), ("d2", "device.created")]);
    assert_eq!(first[0].subscription_id, sub);
    assert_eq!(first[0].url, "https://hooks.example/1");
    assert!(first[0].prev_secret.is_none());
    // Leased and blocked: nothing else is claimable.
    assert!(claim(&pool, 10).await.is_empty());

    let mut tx = notify_tx(&pool).await;
    delivery::mark_delivered(&mut tx, first[0].delivery_id, 204)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let next = claim(&pool, 10).await;
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].outbox.event_type, "device.updated");
}

#[sqlx::test(migrations = "./migrations")]
async fn concurrent_claims_are_disjoint(pool: PgPool) {
    subscribe(&pool, 1, &["device.*"], None).await;
    let mut c = pool.acquire().await.unwrap();
    for i in 0..10 {
        emit(&mut c, CA, "device.created", &format!("d{i}")).await;
    }
    drop(c);
    fan(&pool).await;

    let mut t1 = notify_tx(&pool).await;
    let mut t2 = notify_tx(&pool).await;
    let a = delivery::claim(&mut t1, 5, 300).await.unwrap();
    let b = delivery::claim(&mut t2, 5, 300).await.unwrap();
    let mut ids: Vec<_> = a.iter().chain(&b).map(|c| c.delivery_id).collect();
    assert_eq!((a.len(), b.len()), (5, 5));
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 10);
    t1.commit().await.unwrap();
    t2.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_lease_is_reclaimable_and_deleted_subscription_skipped(pool: PgPool) {
    let sub = subscribe(&pool, 1, &["device.*"], None).await;
    let mut c = pool.acquire().await.unwrap();
    emit(&mut c, CA, "device.created", "d1").await;
    drop(c);
    fan(&pool).await;

    assert_eq!(claim(&pool, 10).await.len(), 1);
    assert!(claim(&pool, 10).await.is_empty());
    sqlx::query("update msp.webhook_delivery set lease_until = now() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(claim(&pool, 10).await.len(), 1);

    sqlx::query("update msp.webhook_delivery set lease_until = null")
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = api_tx(&pool).await;
    webhooks::delete_subscription(&mut tx, sub).await.unwrap();
    tx.commit().await.unwrap();
    assert!(claim(&pool, 10).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn failure_backoff_dead_letter_and_replay(pool: PgPool) {
    let sub = subscribe(&pool, 1, &["device.*"], None).await;
    let mut c = pool.acquire().await.unwrap();
    emit(&mut c, CA, "device.created", "d1").await;
    emit(&mut c, CA, "device.updated", "d1").await;
    drop(c);
    fan(&pool).await;
    let id = claim(&pool, 10).await[0].delivery_id;

    let now = Utc::now();
    let mut tx = notify_tx(&pool).await;
    let long = "x".repeat(900);
    assert!(
        !delivery::mark_failed(&mut tx, id, Some(500), &long, now, 0.0)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let (attempts, status, err_len, delay): (i32, String, i32, f64) = sqlx::query_as(
        "select attempts, status, char_length(last_error),
                extract(epoch from next_attempt_at - $2)::float8
         from msp.webhook_delivery where id = $1",
    )
    .bind(id)
    .bind(now)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((attempts, status.as_str(), err_len), (1, "pending", 500));
    assert!((delay - 30.0).abs() < 0.01);
    // Not due yet and the lease is cleared.
    assert!(claim(&pool, 10).await.is_empty());

    // Older than 24 h at the next failure: dead.
    sqlx::query(
        "update msp.webhook_delivery set created_at = now() - interval '25 hours' where id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let mut tx = notify_tx(&pool).await;
    assert!(
        delivery::mark_failed(&mut tx, id, None, "timeout", Utc::now(), 0.1)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();

    let mut tx = api_tx(&pool).await;
    let dead = delivery::dead_letters(&mut tx, sub, None, 10)
        .await
        .unwrap();
    assert_eq!(dead.len(), 1);
    assert_eq!((dead[0].id, dead[0].attempts), (id, 2));
    assert_eq!(dead[0].last_error.as_deref(), Some("timeout"));
    assert!(
        delivery::dead_letters(&mut tx, sub, Some(id), 10)
            .await
            .unwrap()
            .is_empty()
    );
    drop(tx);

    // A dead delivery no longer blocks the next event of the resource.
    let next = claim(&pool, 10).await;
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].outbox.event_type, "device.updated");

    let mut tx = api_tx(&pool).await;
    assert_eq!(delivery::replay(&mut tx, id).await.unwrap(), Some(sub));
    assert_eq!(delivery::replay(&mut tx, id).await.unwrap(), None);
    assert_eq!(
        delivery::replay(&mut tx, next[0].delivery_id)
            .await
            .unwrap(),
        None
    );
    tx.commit().await.unwrap();
    let (attempts, status): (i32, String) =
        sqlx::query_as("select attempts, status from msp.webhook_delivery where id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((attempts, status.as_str()), (0, "pending"));
}

#[sqlx::test(migrations = "./migrations")]
async fn prev_secret_only_before_expiry(pool: PgPool) {
    let sub = subscribe(&pool, 1, &["device.*"], None).await;
    let mut tx = api_tx(&pool).await;
    assert!(
        webhooks::rotate_secret(&mut tx, sub, vec![9], vec![8], 3600)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let mut c = pool.acquire().await.unwrap();
    emit(&mut c, CA, "device.created", "d1").await;
    drop(c);
    fan(&pool).await;

    let c = claim(&pool, 10).await;
    assert_eq!(c[0].secret_ct, vec![9]);
    assert_eq!(c[0].prev_secret, Some((vec![1, 2, 3], vec![4, 5, 6])));

    sqlx::query(
        "update msp.webhook_subscription set prev_expires_at = now() - interval '1 second'",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("update msp.webhook_delivery set lease_until = null")
        .execute(&pool)
        .await
        .unwrap();
    assert!(claim(&pool, 10).await[0].prev_secret.is_none());
}
