//! Presence messages from authd applied by ingest: decoding, and the
//! device's `offline_since` after each event.
//!
//! The package has no library target, so the module is compiled in directly.
//! The database test runs against the database named by `DATABASE_URL`
//! (unique client per run; skipped when it is unset), like tests/ingest.rs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[allow(dead_code)]
#[path = "../src/ingest.rs"]
mod ingest;

use std::sync::Arc;

use rmm_db::offline::{DateTime, Utc};
use rmm_db::repo::{self, NewAgent, NewDevice, Tx};
use rmm_db::scope::{Scope, begin_scoped};
use serde_json::json;
use uuid::Uuid;

use ingest::{Db, Health, Presence, Processor, decode_presence};

fn message(agent: Uuid, online: bool, at: DateTime<Utc>) -> Vec<u8> {
    json!({"agent_id": agent, "online": online, "at": at.to_rfc3339()})
        .to_string()
        .into_bytes()
}

#[test]
fn presence_messages_decode() {
    let id = Uuid::from_u128(7);
    let at = DateTime::parse_from_rfc3339("2026-12-21T10:00:00.5Z")
        .unwrap()
        .with_timezone(&Utc);
    assert_eq!(
        decode_presence(&message(id, false, at)),
        Some(Presence {
            agent_id: id,
            online: false,
            at
        })
    );
    for bad in [
        &b"not json"[..],
        br#"{"agent_id":"x","online":true,"at":"2026-12-21T10:00:00Z"}"#,
        br#"{"agent_id":"00000000-0000-0000-0000-000000000007","online":"yes","at":"2026-12-21T10:00:00Z"}"#,
        br#"{"agent_id":"00000000-0000-0000-0000-000000000007","online":true,"at":"noon"}"#,
        br#"{"agent_id":"00000000-0000-0000-0000-000000000007","online":true}"#,
    ] {
        assert_eq!(decode_presence(bad), None, "{}", String::from_utf8_lossy(bad));
    }
}

async fn admin_tx(url: &str) -> Tx<'static> {
    let pool = rmm_db::connect(url).await.unwrap();
    rmm_db::migrate(&pool).await.unwrap();
    begin_scoped(&pool, &Scope::Service("presence-test"), "test")
        .await
        .unwrap()
}

/// An active agent and its device: `(agent, device)`.
async fn seed(url: &str) -> (Uuid, Uuid) {
    let mut tx = admin_tx(url).await;
    let client = repo::create_client(&mut tx, &format!("presence-{}", Uuid::new_v4()))
        .await
        .unwrap();
    let site = repo::create_site(&mut tx, client, "main", "UTC")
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
            status: "active".into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    let mut key = [0u8; 32];
    key[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    key[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    let agent = repo::insert_agent(
        &mut tx,
        NewAgent {
            client_id: client,
            device_id: device,
            credential_pubkey: key,
            nkey: format!("U{}", Uuid::new_v4().simple()),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    sqlx::query("update tenant.agent set last_seen = now() - interval '1 minute' where id = $1")
        .bind(agent)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (agent, device)
}

async fn offline_since(url: &str, device: Uuid) -> Option<DateTime<Utc>> {
    let mut tx = admin_tx(url).await;
    let v = sqlx::query_scalar("select offline_since from tenant.device where id = $1")
        .bind(device)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    v
}

#[tokio::test]
async fn presence_messages_update_the_device() {
    let Ok(url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL not set; skipping database test");
        return;
    };
    let (agent, device) = seed(&url).await;
    let proc = Processor::new(
        Db::connect(&url).await.unwrap(),
        Arc::new(Health::default()),
    );
    let apply = |online: bool| {
        let p = decode_presence(&message(agent, online, Utc::now())).unwrap();
        let proc = &proc;
        async move { proc.presence(&p).await.unwrap() }
    };

    assert!(apply(false).await, "disconnect marks offline");
    assert!(offline_since(&url, device).await.is_some());
    assert!(!apply(false).await, "repeat is a no-op");
    assert!(apply(true).await, "connect marks online");
    assert_eq!(offline_since(&url, device).await, None);

    // A disconnect older than the latest sighting (quick reconnect) is ignored.
    let stale = Utc::now() - std::time::Duration::from_secs(5);
    let p = decode_presence(&message(agent, false, stale)).unwrap();
    assert!(!proc.presence(&p).await.unwrap());
    assert_eq!(offline_since(&url, device).await, None);
}
