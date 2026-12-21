//! Outbox triggers (atomic, per source change), outbox RLS and subscriptions.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::actions::{self, NewActionRun};
use rmm_db::repo::{self, NewAgent, NewDevice, NewToken};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::webhooks::{self, NewSubscription};
use sqlx::PgPool;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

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
    site: Uuid,
    device: Uuid,
    agent: Uuid,
}

async fn new_device(tx: &mut Tx, client: Uuid, site: Uuid, key: u8) -> Uuid {
    repo::insert_device(
        tx,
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
    .unwrap()
}

async fn seed(pool: &PgPool, name: &str, key: u8) -> Seed {
    let mut tx = tx_as(pool, "rmm_api", Scope::Service("test-seed")).await;
    let client = repo::create_client(&mut tx, name).await.unwrap();
    let site = repo::create_site(&mut tx, client, "main", "UTC")
        .await
        .unwrap();
    let device = new_device(&mut tx, client, site, key).await;
    let agent = repo::insert_agent(
        &mut tx,
        NewAgent {
            client_id: client,
            device_id: device,
            credential_pubkey: [key; 32],
            nkey: format!("nkey-{key}"),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Seed {
        client,
        site,
        device,
        agent,
    }
}

/// (event_type, resource_id) of every outbox row, in id order.
async fn events(pool: &PgPool) -> Vec<(String, String)> {
    let mut tx = tx_as(pool, "rmm_api", Scope::Service("test")).await;
    webhooks::outbox_after(&mut tx, 0, 1000)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.event_type, r.resource_id))
        .collect()
}

fn ev(t: &str, id: Uuid) -> (String, String) {
    (t.to_owned(), id.to_string())
}

#[sqlx::test(migrations = "./migrations")]
async fn device_events(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    assert_eq!(events(&pool).await, [ev("device.created", s.device)]);

    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    // Unrelated column: updated_at moves via the touch trigger, no event.
    sqlx::query("update tenant.device set os_family = 'linux2' where id = $1")
        .bind(s.device)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("update tenant.device set updated_at = now() where id = $1")
        .bind(s.device)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(events(&pool).await.len(), 1);

    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    sqlx::query("update tenant.device set hostname = 'new' where id = $1")
        .bind(s.device)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("update tenant.device set status = 'flagged' where id = $1")
        .bind(s.device)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = tx_as(&pool, "rmm_ingest", Scope::Service("test")).await;
    sqlx::query("update tenant.device set inventory_hash = '\\x01' where id = $1")
        .bind(s.device)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let got = events(&pool).await;
    assert_eq!(got.len(), 4);
    assert!(
        got[1..]
            .iter()
            .all(|e| *e == ev("device.updated", s.device))
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn presence_events_and_payload(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    for sql in [
        "update tenant.device set offline_since = now() where id = $1",
        "update tenant.device set offline_since = null where id = $1",
        "update tenant.device set offline_since = null where id = $1",
        "update tenant.device set offline_since = now() where id = $1",
    ] {
        let mut tx = tx_as(&pool, "rmm_ingest", Scope::Service("test")).await;
        sqlx::query(sql)
            .bind(s.device)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(
        events(&pool).await[1..],
        [
            ev("device.offline", s.device),
            ev("ticket.requested", s.device),
            ev("device.online", s.device),
            ev("device.offline", s.device),
            ev("ticket.requested", s.device),
        ]
    );
    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    let rows = webhooks::outbox_after(&mut tx, 0, 1000).await.unwrap();
    let online = rows
        .iter()
        .find(|r| r.event_type == "device.online")
        .unwrap();
    let p = webhooks::event_payload(online);
    assert_eq!(p["seq"], online.id);
    assert_eq!(p["data"]["client_id"], s.client.to_string());
    assert!(p["occurred_at"].as_str().unwrap().ends_with('Z'));
}

#[sqlx::test(migrations = "./migrations")]
async fn action_run_events(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    let cid = [9u8; 32];
    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    actions::put_definition(&mut tx, &cid, "a.b", 1, "service", b"env", "tester")
        .await
        .unwrap();
    let cmd = Uuid::from_u128(500);
    actions::insert_action_run(
        &mut tx,
        NewActionRun {
            cmd_id: cmd,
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
    tx.commit().await.unwrap();
    let mut tx = tx_as(&pool, "rmm_ingest", Scope::Service("test")).await;
    let stages = JsonValue::Array(vec![]);
    assert!(
        actions::finish_action_run(&mut tx, cmd, "succeeded", None, &stages, b"r", Utc::now())
            .await
            .unwrap()
    );
    // Second finish is a no-op and writes nothing.
    assert!(
        !actions::finish_action_run(&mut tx, cmd, "failed", None, &stages, b"r", Utc::now())
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    assert_eq!(
        events(&pool).await[1..],
        [
            ev("action_run.queued", cmd),
            ev("action_run.updated", cmd),
            ev("action_run.finished", cmd)
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn token_and_offboard_events(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    let token = repo::create_enrollment_token(
        &mut tx,
        NewToken {
            client_id: s.client,
            site_id: s.site,
            token_hash: [3; 32],
            expires_at: DateTime::from_timestamp(Utc::now().timestamp() + 3600, 0).unwrap(),
            max_uses: 2,
            allow_reattach: false,
            created_by: "tester".into(),
        },
    )
    .await
    .unwrap();
    assert!(
        repo::consume_enrollment_token(&mut tx, &[3; 32])
            .await
            .unwrap()
            .is_some()
    );
    sqlx::query("update tenant.client set psa_company_id = 'C1' where id = $1")
        .bind(s.client)
        .execute(&mut *tx)
        .await
        .unwrap();
    rmm_db::psa::offboard_client(&mut tx, s.client)
        .await
        .unwrap();
    // Repeat offboard and re-disable: no second client.offboarded.
    rmm_db::psa::offboard_client(&mut tx, s.client)
        .await
        .unwrap();
    assert!(
        repo::set_client_status(&mut tx, s.client, "disabled")
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    assert_eq!(
        events(&pool).await[1..],
        [
            ev("enrollment_token.used", token),
            ("client.offboarded".to_owned(), "C1".to_owned())
        ]
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn rollback_discards_outbox_rows(pool: PgPool) {
    let s = seed(&pool, "A", 1).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    new_device(&mut tx, s.client, s.site, 2).await;
    tx.rollback().await.unwrap();
    assert_eq!(events(&pool).await.len(), 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn outbox_is_scoped_per_client(pool: PgPool) {
    let a = seed(&pool, "A", 1).await;
    let b = seed(&pool, "B", 2).await;
    let mut tx = tx_as(&pool, "rmm_api", Scope::Clients(vec![a.client])).await;
    let rows = webhooks::outbox_after(&mut tx, 0, 100).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].client_id, a.client);
    assert_eq!(rows[0].resource_id, a.device.to_string());
    assert_ne!(a.client, b.client);
    // API roles cannot write the outbox directly.
    let err = sqlx::query(
        "insert into tenant.webhook_outbox (client_id, event_type, resource_type, resource_id)
         values ($1, 'x', 'device', 'y')",
    )
    .bind(a.client)
    .execute(&mut *tx)
    .await;
    assert!(err.is_err());
}

#[sqlx::test(migrations = "./migrations")]
async fn subscription_lifecycle(pool: PgPool) {
    let id = Uuid::from_u128(77);
    let mut tx = tx_as(&pool, "rmm_api", Scope::Service("test")).await;
    webhooks::insert_subscription(
        &mut tx,
        NewSubscription {
            id,
            url: "https://example.com/hook".into(),
            event_types: vec!["device.*".into()],
            client_ids: None,
            secret_ct: vec![1, 2],
            secret_nonce: vec![3],
            created_by: "admin".into(),
        },
    )
    .await
    .unwrap();
    let rows = webhooks::list_subscriptions(&mut tx).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].has_prev_secret && rows[0].prev_expires_at.is_none());
    assert_eq!(rows[0].client_ids, None);

    assert!(
        webhooks::rotate_secret(&mut tx, id, vec![9], vec![8], 86_400)
            .await
            .unwrap()
    );
    let rows = webhooks::list_subscriptions(&mut tx).await.unwrap();
    assert!(rows[0].has_prev_secret);
    let left = rows[0].prev_expires_at.unwrap() - Utc::now();
    assert!((82_800..=86_400).contains(&left.num_seconds()));
    let (ct, prev): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "select secret_ct, prev_secret_ct from msp.webhook_subscription where id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!((ct, prev), (vec![9], vec![1, 2]));

    assert!(webhooks::delete_subscription(&mut tx, id).await.unwrap());
    assert!(!webhooks::delete_subscription(&mut tx, id).await.unwrap());
    assert!(
        !webhooks::rotate_secret(&mut tx, id, vec![1], vec![1], 1)
            .await
            .unwrap()
    );
    assert!(
        webhooks::list_subscriptions(&mut tx)
            .await
            .unwrap()
            .is_empty()
    );
}
