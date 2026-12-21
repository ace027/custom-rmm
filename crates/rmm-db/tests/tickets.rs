//! Offline sweep hysteresis, ticket.requested events and the no-PSA-credentials guard.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::actions::{self, NewActionRun};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::{offline, webhooks};
use sqlx::PgPool;
use sqlx::types::chrono::Utc;
use sqlx::types::{JsonValue, Uuid};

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
    client: Uuid,
    device: Uuid,
    agent: Uuid,
}

async fn seed(pool: &PgPool) -> Seed {
    let mut tx = tx_as(pool, "rmm_api").await;
    let client = repo::create_client(&mut tx, "A").await.unwrap();
    let site = repo::create_site(&mut tx, client, "main", "UTC")
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![1; 32],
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
            credential_pubkey: [1; 32],
            nkey: "nkey-1".into(),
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

async fn events(pool: &PgPool) -> Vec<(String, String, String)> {
    let mut tx = tx_as(pool, "rmm_api").await;
    webhooks::outbox_after(&mut tx, 0, 1000)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.event_type, r.resource_type, r.resource_id))
        .collect()
}

async fn set_last_seen(pool: &PgPool, agent: Uuid, secs_ago: i32) {
    let mut tx = tx_as(pool, "rmm_ingest").await;
    sqlx::query(
        "update tenant.agent set last_seen = now() - make_interval(secs => $2) where id = $1",
    )
    .bind(agent)
    .bind(f64::from(secs_ago))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn sweep(pool: &PgPool) -> (u64, u64) {
    let mut tx = tx_as(pool, "rmm_ingest").await;
    let r = offline::sweep(&mut tx).await.unwrap();
    tx.commit().await.unwrap();
    r
}

#[sqlx::test(migrations = "./migrations")]
async fn offline_sweep_hysteresis(pool: PgPool) {
    let s = seed(&pool).await;
    // Seen 10 minutes ago: goes offline exactly once.
    set_last_seen(&pool, s.agent, 600).await;
    assert_eq!(sweep(&pool).await, (1, 0));
    assert_eq!(sweep(&pool).await, (0, 0));
    let d = s.device.to_string();
    let got = events(&pool).await;
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(got.contains(&("device.offline".into(), "device".into(), d.clone())));
    assert!(got.contains(&("ticket.requested".into(), "device".into(), d.clone())));

    // Back within 5 minutes: cleared with device.online, and no device.updated.
    set_last_seen(&pool, s.agent, 0).await;
    assert_eq!(sweep(&pool).await, (0, 1));
    let got = events(&pool).await;
    assert_eq!(got.len(), 4, "{got:?}");
    assert!(got.contains(&("device.online".into(), "device".into(), d)));
    let mut tx = tx_as(&pool, "rmm_api").await;
    let n: i64 = sqlx::query_scalar(
        "select count(*) from tenant.device where id = $1 and offline_since is null",
    )
    .bind(s.device)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn never_seen_counts_from_enrolment_and_superseded_is_ignored(pool: PgPool) {
    let s = seed(&pool).await;
    // Freshly enrolled, never seen: not offline.
    assert_eq!(sweep(&pool).await, (0, 0));
    // Enrolled long ago, never seen: offline.
    let mut tx = tx_as(&pool, "rmm_api").await;
    sqlx::query("update tenant.agent set enrolled_at = now() - interval '1 hour' where id = $1")
        .bind(s.agent)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(sweep(&pool).await, (1, 0));
    // Superseded agents never mark a device offline.
    let mut tx = tx_as(&pool, "rmm_api").await;
    sqlx::query("update tenant.device set offline_since = null where id = $1")
        .bind(s.device)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("update tenant.agent set status = 'superseded' where id = $1")
        .bind(s.agent)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(sweep(&pool).await, (0, 0));
}

#[sqlx::test(migrations = "./migrations")]
async fn action_run_ticket_events(pool: PgPool) {
    let s = seed(&pool).await;
    let cid = [9u8; 32];
    let mut tx = tx_as(&pool, "rmm_api").await;
    actions::put_definition(&mut tx, &cid, "a.b", 1, "service", b"env", "tester")
        .await
        .unwrap();
    for n in [500u128, 501] {
        actions::insert_action_run(
            &mut tx,
            NewActionRun {
                cmd_id: Uuid::from_u128(n),
                client_id: s.client,
                agent_id: s.agent,
                device_id: s.device,
                definition_content_id: cid.to_vec(),
                params: JsonValue::Object(Default::default()),
                requested_by: "tester".into(),
            },
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    let mut tx = tx_as(&pool, "rmm_ingest").await;
    let stages = JsonValue::Array(vec![]);
    for (n, status) in [(500u128, "failed"), (501, "succeeded")] {
        actions::finish_action_run(
            &mut tx,
            Uuid::from_u128(n),
            status,
            None,
            &stages,
            b"r",
            Utc::now(),
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    let got: Vec<_> = events(&pool).await.into_iter().skip(3).collect();
    let failed = Uuid::from_u128(500).to_string();
    let ok = Uuid::from_u128(501).to_string();
    let t = |e: &str, id: &str| (e.to_owned(), "action_run".to_owned(), id.to_owned());
    assert_eq!(
        got,
        [
            t("action_run.updated", &failed),
            t("action_run.finished", &failed),
            t("ticket.requested", &failed),
            t("action_run.updated", &ok),
            t("action_run.finished", &ok)
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn no_psa_credential_columns(pool: PgPool) {
    let n: i64 = sqlx::query_scalar(
        "select count(*) from information_schema.columns
         where table_schema in ('tenant', 'msp') and column_name ~ 'psa_.*(token|secret|password|api_key)'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 0);
}
