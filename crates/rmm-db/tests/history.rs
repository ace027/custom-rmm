//! DB tests for event, action-run and token history plus revoke, under RLS as `rmm_api`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::history::{
    self, EventFilter, RunFilter, TokenFilter, TokenState, list_action_runs, list_device_events,
    list_enrollment_tokens,
};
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

async fn tx_as(pool: &PgPool, role: &str, scope: Scope) -> Tx {
    let mut tx = begin_scoped(pool, &scope, "test").await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("SET LOCAL ROLE {role}"))) // test-only: fixed role names
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

const CA: u128 = 0xA;
const CB: u128 = 0xB;
const DA: u128 = 0x101;
const DB: u128 = 0x102;

/// Per client: one site, one device (DA, DB), one agent (0x201, 0x202), 5 events on the
/// device (two share a timestamp; types alternate boot/net), 5 runs (statuses vary,
/// two share a timestamp) and 5 tokens (one per state plus one more active; two
/// share a timestamp). Token ids are 0x300 + 10*client_index + n.
async fn seed(pool: &PgPool) {
    let mut tx = tx_as(pool, "rmm_api", Scope::Service("test-seed")).await;
    sqlx::query(
        "insert into msp.action_definition (content_id, id, version, capability, envelope, uploaded_by)
         values ($1, 'act', 1, 'cap', $2, 'test')",
    )
    .bind(vec![7u8; 32])
    .bind(vec![1u8])
    .execute(&mut *tx)
    .await
    .unwrap();
    for (i, (c, dev)) in [(CA, DA), (CB, DB)].into_iter().enumerate() {
        let i = i as u128;
        sqlx::query("insert into tenant.client (id, name) values ($1, 'c')")
            .bind(uid(c))
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("insert into tenant.site (id, client_id, name) values ($1, $2, 's')")
            .bind(uid(0xA0 + i))
            .bind(uid(c))
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "insert into tenant.device (id, client_id, site_id, hw_fingerprint, fp_strength, os_family, hostname)
             values ($1, $2, $3, $4, 'strong', 'linux', 'h')",
        )
        .bind(uid(dev))
        .bind(uid(c))
        .bind(uid(0xA0 + i))
        .bind(vec![i as u8; 32])
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "insert into tenant.agent (id, client_id, device_id, credential_pubkey, nkey, version)
             values ($1, $2, $3, $4, $5, '1')",
        )
        .bind(uid(0x201 + i))
        .bind(uid(c))
        .bind(uid(dev))
        .bind(vec![i as u8; 32])
        .bind(format!("nk{i}"))
        .execute(&mut *tx)
        .await
        .unwrap();
        // (minutes, status): runs 1 and 2 share a timestamp.
        for (n, (mins, status)) in [
            (0, "queued"),
            (10, "succeeded"),
            (10, "failed"),
            (20, "succeeded"),
            (30, "queued"),
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query(
                "insert into tenant.action_run (cmd_id, client_id, agent_id, device_id,
                    definition_content_id, requested_by, status, created_at)
                 values ($1, $2, $3, $4, $5, 'tester', $6, $7)",
            )
            .bind(uid(0x400 + 10 * i + n as u128))
            .bind(uid(c))
            .bind(uid(0x201 + i))
            .bind(uid(dev))
            .bind(vec![7u8; 32])
            .bind(status)
            .bind(at(mins))
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        // (minutes created, expires offset hours from now, max_uses, uses, revoked)
        for (n, (mins, exp_h, max, uses, revoked)) in [
            (0, 24, 5, 0, false),   // active
            (10, 24, 5, 0, true),   // revoked
            (10, -24, 5, 0, false), // expired
            (20, 24, 2, 2, false),  // used up
            (30, -24, 5, 0, true),  // revoked and expired
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query(
                "insert into tenant.enrollment_token (id, client_id, site_id, token_hash, expires_at,
                    max_uses, uses, revoked, created_by, created_at)
                 values ($1, $2, $3, $4, now() + make_interval(hours => $5), $6, $7, $8, 'tester', $9)",
            )
            .bind(uid(0x300 + 10 * i + n as u128))
            .bind(uid(c))
            .bind(uid(0xA0 + i))
            .bind(vec![(10 * i as usize + n) as u8; 32])
            .bind(exp_h)
            .bind(max)
            .bind(uses)
            .bind(revoked)
            .bind(at(mins))
            .execute(&mut *tx)
            .await
            .unwrap();
        }
    }
    tx.commit().await.unwrap();

    // Events are written by the ingest path.
    let mut tx = tx_as(pool, "rmm_ingest", Scope::Service("test-seed")).await;
    for (c, dev) in [(CA, DA), (CB, DB)] {
        for (mins, ty) in [
            (0, "boot"),
            (10, "net"),
            (10, "boot"),
            (20, "net"),
            (30, "boot"),
        ] {
            sqlx::query(
                "insert into tenant.device_event (client_id, device_id, at, type, after)
                 values ($1, $2, $3, $4, '{}'::jsonb)",
            )
            .bind(uid(c))
            .bind(uid(dev))
            .bind(at(mins))
            .bind(ty)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
    }
    tx.commit().await.unwrap();
}

fn ef(device: u128) -> EventFilter {
    EventFilter {
        device_id: uid(device),
        event_type: None,
        before: None,
        limit: 2,
    }
}

fn rf(client: u128, device: u128) -> RunFilter {
    RunFilter {
        client_id: uid(client),
        device_id: uid(device),
        agent_id: None,
        status: None,
        before: None,
        limit: 2,
    }
}

fn tf(client: u128) -> TokenFilter {
    TokenFilter {
        client_id: uid(client),
        site_id: None,
        state: None,
        before: None,
        limit: 2,
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn events_page_newest_first_and_filter(pool: PgPool) {
    seed(&pool).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![uid(CA)])).await;
    let mut f = ef(DA);
    let mut seen = Vec::new();
    loop {
        let page = list_device_events(&mut tx, &f).await.unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 2);
        let last = page.last().unwrap();
        f.before = Some((last.at, last.id));
        seen.extend(page);
    }
    assert_eq!(seen.len(), 5);
    assert!(
        seen.iter()
            .all(|e| e.client_id == uid(CA) && e.device_id == uid(DA))
    );
    // (at, id) strictly descending: ties on `at` are broken by id.
    assert!(
        seen.windows(2)
            .all(|w| (w[0].at, w[0].id) > (w[1].at, w[1].id))
    );
    assert_eq!(seen[0].at, at(30));

    let mut f = ef(DA);
    f.limit = 100;
    f.event_type = Some("boot".into());
    let boots = list_device_events(&mut tx, &f).await.unwrap();
    assert_eq!(boots.len(), 3);
    assert!(boots.iter().all(|e| e.event_type == "boot"));
}

#[sqlx::test(migrations = "./migrations")]
async fn runs_page_and_filter(pool: PgPool) {
    seed(&pool).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![uid(CA)])).await;
    let mut f = rf(CA, DA);
    let mut seen = Vec::new();
    loop {
        let page = list_action_runs(&mut tx, &f).await.unwrap();
        if page.is_empty() {
            break;
        }
        let last = page.last().unwrap();
        f.before = Some((last.created_at, last.cmd_id));
        seen.extend(page);
    }
    assert_eq!(seen.len(), 5);
    assert!(
        seen.windows(2)
            .all(|w| (w[0].created_at, w[0].cmd_id) > (w[1].created_at, w[1].cmd_id))
    );

    let mut f = rf(CA, DA);
    f.limit = 100;
    f.status = Some("succeeded".into());
    assert_eq!(list_action_runs(&mut tx, &f).await.unwrap().len(), 2);
    f.status = None;
    f.agent_id = Some(uid(0x201));
    assert_eq!(list_action_runs(&mut tx, &f).await.unwrap().len(), 5);
    f.agent_id = Some(uid(0x202));
    assert!(list_action_runs(&mut tx, &f).await.unwrap().is_empty());
}

#[sqlx::test(migrations = "./migrations")]
async fn tokens_page_state_and_filters(pool: PgPool) {
    seed(&pool).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![uid(CA)])).await;
    let mut f = tf(CA);
    let mut seen = Vec::new();
    loop {
        let page = list_enrollment_tokens(&mut tx, &f).await.unwrap();
        if page.is_empty() {
            break;
        }
        let last = page.last().unwrap();
        f.before = Some((last.created_at, last.id));
        seen.extend(page);
    }
    assert_eq!(seen.len(), 5);
    assert!(
        seen.windows(2)
            .all(|w| (w[0].created_at, w[0].id) > (w[1].created_at, w[1].id))
    );
    let state = |n: u128| seen.iter().find(|t| t.id == uid(0x300 + n)).unwrap().state;
    assert_eq!(state(0), TokenState::Active);
    assert_eq!(state(1), TokenState::Revoked);
    assert_eq!(state(2), TokenState::Expired);
    assert_eq!(state(3), TokenState::UsedUp);
    assert_eq!(state(4), TokenState::Revoked); // revoked wins over expired

    let mut f = tf(CA);
    f.limit = 100;
    for (s, n) in [
        (TokenState::Active, 1),
        (TokenState::Revoked, 2),
        (TokenState::Expired, 1),
        (TokenState::UsedUp, 1),
    ] {
        f.state = Some(s);
        let got = list_enrollment_tokens(&mut tx, &f).await.unwrap();
        assert_eq!(got.len(), n, "{s:?}");
        assert!(got.iter().all(|t| t.state == s));
    }
    f.state = None;
    f.site_id = Some(uid(0xA0));
    assert_eq!(list_enrollment_tokens(&mut tx, &f).await.unwrap().len(), 5);
    f.site_id = Some(uid(0xA1));
    assert!(
        list_enrollment_tokens(&mut tx, &f)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn revoke_is_idempotent_and_scoped(pool: PgPool) {
    seed(&pool).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![uid(CA)])).await;
    let active = uid(0x300);
    assert_eq!(
        history::revoke_enrollment_token(&mut tx, active)
            .await
            .unwrap(),
        Some((uid(CA), true))
    );
    assert_eq!(
        history::revoke_enrollment_token(&mut tx, active)
            .await
            .unwrap(),
        Some((uid(CA), false))
    );
    // Already revoked in the seed.
    assert_eq!(
        history::revoke_enrollment_token(&mut tx, uid(0x301))
            .await
            .unwrap(),
        Some((uid(CA), false))
    );
    // Client B's token and an unknown id are invisible.
    assert_eq!(
        history::revoke_enrollment_token(&mut tx, uid(0x310))
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        history::revoke_enrollment_token(&mut tx, uid(0x999))
            .await
            .unwrap(),
        None
    );
    let mut f = tf(CA);
    f.limit = 100;
    f.state = Some(TokenState::Active);
    assert!(
        list_enrollment_tokens(&mut tx, &f)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn scope_never_returns_other_client_rows(pool: PgPool) {
    seed(&pool).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![uid(CA)])).await;
    let mut e = ef(DB);
    e.limit = 100;
    assert!(list_device_events(&mut tx, &e).await.unwrap().is_empty());
    let mut r = rf(CB, DB);
    r.limit = 100;
    assert!(list_action_runs(&mut tx, &r).await.unwrap().is_empty());
    let mut t = tf(CB);
    t.limit = 100;
    assert!(
        list_enrollment_tokens(&mut tx, &t)
            .await
            .unwrap()
            .is_empty()
    );
}
