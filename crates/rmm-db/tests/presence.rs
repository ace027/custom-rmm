//! Real-time presence: `mark_presence` from NATS connect and disconnect events.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::offline::{self, DateTime, Utc};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::webhooks;
use sqlx::PgPool;
use sqlx::types::Uuid;

type Tx = sqlx::Transaction<'static, sqlx::Postgres>;

async fn tx_as(pool: &PgPool, role: &str) -> Tx {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("SET LOCAL ROLE {role}"))) // test-only: fixed role names
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

struct Seed {
    device: Uuid,
    agent: Uuid,
}

async fn seed(pool: &PgPool, name: &str) -> Seed {
    let mut tx = tx_as(pool, "rmm_api").await;
    let client = repo::create_client(&mut tx, name).await.unwrap();
    let site = repo::create_site(&mut tx, client, "main", "UTC")
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![name.as_bytes()[0]; 32],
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
            credential_pubkey: [name.as_bytes()[0]; 32],
            nkey: format!("nkey-{name}"),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Seed { device, agent }
}

/// Run `sql` with `$1` bound to `id`, as the table owner.
async fn exec(pool: &PgPool, sql: &'static str, id: Uuid) {
    sqlx::query(sql).bind(id).execute(pool).await.unwrap();
}

async fn presence(pool: &PgPool, agent: Uuid, online: bool, at: DateTime<Utc>) -> bool {
    let mut tx = tx_as(pool, "rmm_ingest").await;
    let changed = offline::mark_presence(&mut tx, agent, online, at)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    changed
}

async fn offline_since(pool: &PgPool, device: Uuid) -> Option<DateTime<Utc>> {
    sqlx::query_scalar("select offline_since from tenant.device where id = $1")
        .bind(device)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn events(pool: &PgPool) -> Vec<String> {
    let mut tx = tx_as(pool, "rmm_api").await;
    webhooks::outbox_after(&mut tx, 0, 1000)
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.event_type.starts_with("device.o"))
        .map(|r| r.event_type)
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn disconnect_sets_and_connect_clears(pool: PgPool) {
    let s = seed(&pool, "A").await;
    exec(
        &pool,
        "update tenant.agent set last_seen = now() - interval '1 minute' where id = $1",
        s.agent,
    )
    .await;
    let at = Utc::now();
    assert!(presence(&pool, s.agent, false, at).await);
    let since = offline_since(&pool, s.device).await.unwrap();
    assert!(
        (since - at).num_milliseconds().abs() < 1000,
        "{since} vs {at}"
    );
    // A second disconnect changes nothing.
    assert!(!presence(&pool, s.agent, false, at).await);

    let back = Utc::now();
    assert!(presence(&pool, s.agent, true, back).await);
    assert_eq!(offline_since(&pool, s.device).await, None);
    assert!(!presence(&pool, s.agent, true, back).await);
    // The connect moved last_seen up, so the sweep leaves the device online.
    let mut tx = tx_as(&pool, "rmm_ingest").await;
    assert_eq!(offline::sweep(&mut tx).await.unwrap(), (0, 0));
    tx.commit().await.unwrap();

    assert_eq!(
        events(&pool).await,
        ["device.offline", "device.online"],
        "outbox rows"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_disconnect_requests_a_ticket_only_after_five_minutes(pool: PgPool) {
    let s = seed(&pool, "A").await;
    let tickets = async || -> i64 {
        sqlx::query_scalar(
            "select count(*) from tenant.webhook_outbox where event_type = 'ticket.requested'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let sweep = async || {
        let mut tx = tx_as(&pool, "rmm_ingest").await;
        offline::sweep(&mut tx).await.unwrap();
        tx.commit().await.unwrap();
    };
    for outage in 1..=2 {
        exec(
            &pool,
            "update tenant.agent set last_seen = now() where id = $1",
            s.agent,
        )
        .await;
        assert!(presence(&pool, s.agent, false, Utc::now()).await);
        sweep().await;
        assert_eq!(tickets().await, outage - 1, "no ticket right away");

        exec(
            &pool,
            "update tenant.agent set last_seen = now() - interval '6 minutes' where id = $1",
            s.agent,
        )
        .await;
        sweep().await;
        sweep().await;
        assert_eq!(tickets().await, outage, "one ticket per outage");
        assert!(presence(&pool, s.agent, true, Utc::now()).await);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn disconnect_after_a_newer_sighting_is_ignored(pool: PgPool) {
    let s = seed(&pool, "A").await;
    // Quick reconnect: the new connection was seen after the old one closed.
    exec(
        &pool,
        "update tenant.agent set last_seen = now() where id = $1",
        s.agent,
    )
    .await;
    let old_disconnect = Utc::now() - std::time::Duration::from_secs(5);
    assert!(!presence(&pool, s.agent, false, old_disconnect).await);
    assert_eq!(offline_since(&pool, s.device).await, None);
    assert!(events(&pool).await.is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn disconnect_with_a_future_last_seen_still_goes_offline(pool: PgPool) {
    let s = seed(&pool, "A").await;
    // Agent clock 2 minutes ahead: its heartbeat stored a future last_seen.
    exec(
        &pool,
        "update tenant.agent set last_seen = now() + interval '2 minutes' where id = $1",
        s.agent,
    )
    .await;
    assert!(presence(&pool, s.agent, false, Utc::now()).await);
    assert!(offline_since(&pool, s.device).await.is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn sweep_does_not_revive_a_disconnected_device(pool: PgPool) {
    let s = seed(&pool, "A").await;
    exec(
        &pool,
        "update tenant.agent set last_seen = now() - interval '10 seconds' where id = $1",
        s.agent,
    )
    .await;
    assert!(presence(&pool, s.agent, false, Utc::now()).await);
    // last_seen is within 5 minutes but before the disconnect: stays offline.
    let mut tx = tx_as(&pool, "rmm_ingest").await;
    assert_eq!(offline::sweep(&mut tx).await.unwrap(), (0, 0));
    tx.commit().await.unwrap();
    assert!(offline_since(&pool, s.device).await.is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn revoked_and_superseded_agents_are_ignored(pool: PgPool) {
    for status in ["revoked", "superseded"] {
        let s = seed(&pool, status).await;
        exec(
            &pool,
            "update tenant.agent set last_seen = now() - interval '1 minute' where id = $1",
            s.agent,
        )
        .await;
        let sql = if status == "revoked" {
            "update tenant.agent set status = 'revoked' where id = $1"
        } else {
            "update tenant.agent set status = 'superseded' where id = $1"
        };
        exec(&pool, sql, s.agent).await;
        assert!(
            !presence(&pool, s.agent, false, Utc::now()).await,
            "{status}"
        );
        assert_eq!(offline_since(&pool, s.device).await, None, "{status}");

        exec(
            &pool,
            "update tenant.device set offline_since = now() where id = $1",
            s.device,
        )
        .await;
        assert!(
            !presence(&pool, s.agent, true, Utc::now()).await,
            "{status}"
        );
        assert!(offline_since(&pool, s.device).await.is_some(), "{status}");
    }
    // Unknown agent: nothing happens.
    assert!(!presence(&pool, Uuid::from_u128(1), false, Utc::now()).await);
}
