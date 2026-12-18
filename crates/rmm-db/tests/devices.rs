//! DB tests for device listing and detail under RLS as `rmm_api`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::devices::{self, DeviceFilter};
use rmm_db::scope::{Scope, begin_scoped};
use sqlx::PgPool;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};

/// 2026-01-01T00:00:00Z plus `mins` minutes.
fn at(mins: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_767_225_600 + mins * 60, 0).unwrap()
}

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

type Tx = sqlx::Transaction<'static, sqlx::Postgres>;

async fn api_tx(pool: &PgPool, scope: Scope) -> Tx {
    let mut tx = begin_scoped(pool, &scope, "test").await.unwrap();
    sqlx::query("SET LOCAL ROLE rmm_api")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

fn filter() -> DeviceFilter {
    DeviceFilter {
        client_id: None,
        site_id: None,
        status: None,
        updated_since: None,
        since_seq: None,
        after: None,
        limit: 100,
    }
}

const CA: u128 = 0xA;
const CB: u128 = 0xB;
const SA1: u128 = 0xA1;
const SA2: u128 = 0xA2;
const SB: u128 = 0xB1;

/// Devices 1..=5 (ids 0x101..): 1, 2 and 3 share client A (3 at site 2, status
/// flagged), 4 and 5 are B's. Devices 2 and 3 share `updated_at`.
async fn seed(pool: &PgPool) {
    let mut tx = api_tx(pool, Scope::Service("test-seed")).await;
    for (c, name) in [(CA, "A"), (CB, "B")] {
        sqlx::query("insert into tenant.client (id, name) values ($1, $2)")
            .bind(uid(c))
            .bind(name)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    for (s, c) in [(SA1, CA), (SA2, CA), (SB, CB)] {
        sqlx::query("insert into tenant.site (id, client_id, name) values ($1, $2, 's')")
            .bind(uid(s))
            .bind(uid(c))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    // (n, client, site, status, minutes after base)
    let devs = [
        (1u128, CA, SA1, "active", 0i64),
        (2, CA, SA1, "active", 10),
        (3, CA, SA2, "flagged", 10),
        (4, CB, SB, "active", 20),
        (5, CB, SB, "active", 30),
    ];
    for (n, c, s, status, mins) in devs {
        sqlx::query(
            r#"insert into tenant.device (id, client_id, site_id, hw_fingerprint, fp_strength,
                os_family, hostname, status, updated_at, inventory, inventory_at)
             values ($1, $2, $3, $4, 'strong', 'linux', $5, $6, $7,
                case when $8 then '{"volumes":[{"mount":"/"}]}'::jsonb end,
                case when $8 then $7 end)"#,
        )
        .bind(uid(0x100 + n))
        .bind(uid(c))
        .bind(uid(s))
        .bind(vec![n as u8; 32])
        .bind(format!("host{n}"))
        .bind(status)
        .bind(at(mins))
        .bind(n == 2)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    // Device 1: a superseded agent (newest) and two live ones; the newer live
    // one must be picked. Pubkeys/nkeys are arbitrary unique values.
    for (n, status, ver, age) in [
        (1u8, "active", "1.0", 3),
        (2, "active", "1.1", 2),
        (3, "superseded", "0.9", 1),
    ] {
        sqlx::query(
            "insert into tenant.agent (id, client_id, device_id, credential_pubkey, nkey,
                version, status, enrolled_at)
             values ($1, $2, $3, $4, $5, $6, $7, now() - make_interval(hours => $8))",
        )
        .bind(uid(0x200 + u128::from(n)))
        .bind(uid(CA))
        .bind(uid(0x101))
        .bind(vec![n; 32])
        .bind(format!("nkey{n}"))
        .bind(ver)
        .bind(status)
        .bind(age)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    settle(pool).await;
}

/// Wait until every device is below the visibility horizon. The horizon is
/// cluster-wide, so an open transaction in a concurrent test database can
/// briefly hide freshly committed rows.
async fn settle(pool: &PgPool) {
    for _ in 0..200 {
        let (all, visible): (i64, i64) = sqlx::query_as(
            "select count(*), count(*) filter (where change_xid < pg_snapshot_xmin(pg_current_snapshot()))
             from tenant.device",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if all == visible {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("devices never became visible");
}

fn ids(rows: &[devices::DeviceRow]) -> Vec<Uuid> {
    rows.iter().map(|r| r.id).collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn keyset_paging_visits_each_once_in_order(pool: PgPool) {
    seed(&pool).await;
    let mut tx = api_tx(&pool, Scope::Service("test")).await;
    let mut seen = Vec::new();
    let mut f = DeviceFilter {
        limit: 2,
        ..filter()
    };
    loop {
        let page = devices::list_devices(&mut tx, &f).await.unwrap();
        assert!(page.len() <= 2);
        let Some(last) = page.last() else { break };
        f.after = Some((last.change_seq, last.id));
        seen.extend(ids(&page));
    }
    // Seeded in one transaction, so all share change_seq and are ordered by id.
    let want: Vec<Uuid> = [1, 2, 3, 4, 5].iter().map(|n| uid(0x100 + n)).collect();
    assert_eq!(seen, want);
}

#[sqlx::test(migrations = "./migrations")]
async fn filters_narrow(pool: PgPool) {
    seed(&pool).await;
    let mut tx = api_tx(&pool, Scope::Service("test")).await;
    let f = DeviceFilter {
        client_id: Some(uid(CB)),
        ..filter()
    };
    let rows = devices::list_devices(&mut tx, &f).await.unwrap();
    assert_eq!(ids(&rows), vec![uid(0x104), uid(0x105)]);
    let f = DeviceFilter {
        site_id: Some(uid(SA2)),
        ..filter()
    };
    let rows = devices::list_devices(&mut tx, &f).await.unwrap();
    assert_eq!(ids(&rows), vec![uid(0x103)]);
    let f = DeviceFilter {
        status: Some("flagged".into()),
        ..filter()
    };
    let rows = devices::list_devices(&mut tx, &f).await.unwrap();
    assert_eq!(ids(&rows), vec![uid(0x103)]);
    // Inclusive bound: excludes device 1 only.
    let f = DeviceFilter {
        updated_since: Some(at(10)),
        ..filter()
    };
    let rows = devices::list_devices(&mut tx, &f).await.unwrap();
    assert_eq!(rows.len(), 4);
    assert!(!ids(&rows).contains(&uid(0x101)));
}

#[sqlx::test(migrations = "./migrations")]
async fn update_bumps_updated_at(pool: PgPool) {
    seed(&pool).await;
    let mut tx = api_tx(&pool, Scope::Service("test")).await;
    let before = devices::device_detail(&mut tx, uid(0x105))
        .await
        .unwrap()
        .unwrap()
        .row
        .updated_at;
    sqlx::query("update tenant.device set hostname = 'renamed' where id = $1")
        .bind(uid(0x105))
        .execute(&mut *tx)
        .await
        .unwrap();
    let after = devices::device_detail(&mut tx, uid(0x105))
        .await
        .unwrap()
        .unwrap()
        .row
        .updated_at;
    assert!(after > before);
}

#[sqlx::test(migrations = "./migrations")]
async fn detail_agent_and_inventory(pool: PgPool) {
    seed(&pool).await;
    let mut tx = api_tx(&pool, Scope::Service("test")).await;
    // Newest non-superseded agent: version 1.1 (age 2h), not 1.0 or the superseded one.
    let d = devices::device_detail(&mut tx, uid(0x101))
        .await
        .unwrap()
        .unwrap();
    let agent = d.row.agent.unwrap();
    assert_eq!(
        (agent.version.as_str(), agent.status.as_str()),
        ("1.1", "active")
    );
    assert!(d.inventory.is_none());
    // No agent -> None; inventory present.
    let d = devices::device_detail(&mut tx, uid(0x102))
        .await
        .unwrap()
        .unwrap();
    assert!(d.row.agent.is_none());
    let inv = d.inventory.unwrap();
    assert_eq!(inv["volumes"][0]["mount"], "/");
    assert!(d.inventory_at.is_some());
    assert!(
        devices::device_detail(&mut tx, uid(0x999))
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn client_scope_isolates(pool: PgPool) {
    seed(&pool).await;
    let mut tx = api_tx(&pool, Scope::Clients(vec![uid(CA)])).await;
    let rows = devices::list_devices(&mut tx, &filter()).await.unwrap();
    assert_eq!(ids(&rows), vec![uid(0x101), uid(0x102), uid(0x103)]);
    let f = DeviceFilter {
        client_id: Some(uid(CB)),
        ..filter()
    };
    assert!(devices::list_devices(&mut tx, &f).await.unwrap().is_empty());
    assert!(
        devices::device_detail(&mut tx, uid(0x104))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        devices::device_detail(&mut tx, uid(0x101))
            .await
            .unwrap()
            .is_some()
    );
}

async fn rename(pool: &PgPool, id: u128) -> Tx {
    let mut tx = api_tx(pool, Scope::Service("test")).await;
    sqlx::query("update tenant.device set hostname = 'renamed' where id = $1")
        .bind(uid(id))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

#[sqlx::test(migrations = "./migrations")]
async fn late_commit_never_lands_behind_the_cursor(pool: PgPool) {
    seed(&pool).await;
    let mut tx = api_tx(&pool, Scope::Service("test")).await;
    let all = devices::list_devices(&mut tx, &filter()).await.unwrap();
    assert_eq!(all.len(), 5);
    let last = all.last().unwrap();
    let cursor = (last.change_seq, last.id);
    drop(tx);

    // T1 (device X) stays open; T2 (device Y) starts later and commits first.
    let t1 = rename(&pool, 0x101).await;
    rename(&pool, 0x105).await.commit().await.unwrap();

    // Change sync: the cursor carries since_seq.
    let after = DeviceFilter {
        after: Some(cursor),
        since_seq: Some(0),
        ..filter()
    };
    let mut tx = api_tx(&pool, Scope::Service("test")).await;
    // Y's xid is not below the oldest open transaction, so it is withheld.
    assert!(
        devices::list_devices(&mut tx, &after)
            .await
            .unwrap()
            .is_empty()
    );
    // Plain listing has no horizon: Y's committed change is visible at once.
    let plain = devices::list_devices(&mut tx, &filter()).await.unwrap();
    assert_eq!(plain.len(), 5);
    assert!(
        plain
            .iter()
            .any(|d| d.id == uid(0x105) && d.hostname == "renamed")
    );
    drop(tx);

    t1.commit().await.unwrap();
    settle(&pool).await;
    let mut tx = api_tx(&pool, Scope::Service("test")).await;
    let rows = devices::list_devices(&mut tx, &after).await.unwrap();
    assert_eq!(ids(&rows), vec![uid(0x101), uid(0x105)]);
    // since_seq is the same bound without an id tiebreak.
    let f = DeviceFilter {
        since_seq: Some(cursor.0),
        ..filter()
    };
    let rows = devices::list_devices(&mut tx, &f).await.unwrap();
    assert_eq!(ids(&rows), vec![uid(0x101), uid(0x105)]);
}
