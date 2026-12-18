//! DB tests for PSA client/site upsert and offboarding under RLS as `rmm_api`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::psa::{self, Upsert};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use sqlx::PgPool;
use sqlx::types::Uuid;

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

async fn count(tx: &mut Tx, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select count(*) from {table}"))) // test-only: fixed table names
        .fetch_one(&mut **tx)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn client_upsert_versions(pool: PgPool) {
    let id = uid(101);
    let mut tx = api_tx(&pool, Scope::Clients(vec![id])).await;
    let Upsert::Created(c) = psa::upsert_client(&mut tx, id, "C1", "Acme", None, None)
        .await
        .unwrap()
    else {
        panic!("expected Created")
    };
    assert_eq!((c.id, c.version, c.status.as_str()), (id, 1, "active"));
    let Upsert::Unchanged(u) = psa::upsert_client(&mut tx, uid(102), "C1", "Acme", None, Some(1))
        .await
        .unwrap()
    else {
        panic!("expected Unchanged")
    };
    assert_eq!((u.version, u.updated_at), (1, c.updated_at));
    let Upsert::Updated(u) = psa::upsert_client(&mut tx, id, "C1", "Acme 2", None, None)
        .await
        .unwrap()
    else {
        panic!("expected Updated")
    };
    assert_eq!((u.version, u.name.as_str()), (2, "Acme 2"));
    assert_eq!(
        psa::upsert_client(&mut tx, id, "C1", "Acme 3", None, Some(1))
            .await
            .unwrap(),
        Upsert::VersionMismatch { current: 2 }
    );
    assert_eq!(
        psa::upsert_client(&mut tx, uid(108), "NEW", "X", None, Some(3))
            .await
            .unwrap(),
        Upsert::VersionMismatch { current: 0 }
    );
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn site_upsert_and_owner_lookup(pool: PgPool) {
    let (a, b) = (uid(103), uid(104));
    for (id, psa_id) in [(a, "A"), (b, "B")] {
        let mut tx = api_tx(&pool, Scope::Clients(vec![id])).await;
        psa::upsert_client(&mut tx, id, psa_id, psa_id, None, None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let site = uid(105);
    let mut tx = api_tx(&pool, Scope::Clients(vec![a])).await;
    let Upsert::Created(s) = psa::upsert_site(&mut tx, a, site, "S1", "HQ", None, None)
        .await
        .unwrap()
    else {
        panic!("expected Created")
    };
    assert_eq!((s.client_id, s.timezone.as_str(), s.version), (a, "UTC", 1));
    assert!(matches!(
        psa::upsert_site(&mut tx, a, site, "S1", "HQ", Some("UTC"), None)
            .await
            .unwrap(),
        Upsert::Unchanged(_)
    ));
    let Upsert::Updated(s) =
        psa::upsert_site(&mut tx, a, site, "S1", "HQ", Some("Europe/Paris"), None)
            .await
            .unwrap()
    else {
        panic!("expected Updated")
    };
    assert_eq!(s.version, 2);
    assert_eq!(
        psa::upsert_site(&mut tx, a, site, "S1", "HQ", None, Some(1))
            .await
            .unwrap(),
        Upsert::VersionMismatch { current: 2 }
    );
    tx.commit().await.unwrap();

    let mut tx = api_tx(&pool, Scope::Service("test-lookup")).await;
    assert_eq!(
        psa::site_owner_by_psa(&mut tx, "S1").await.unwrap(),
        Some((site, a))
    );
    assert_ne!(
        psa::site_owner_by_psa(&mut tx, "S1")
            .await
            .unwrap()
            .unwrap()
            .1,
        b
    );
    assert_eq!(psa::client_id_by_psa(&mut tx, "B").await.unwrap(), Some(b));
    assert_eq!(psa::client_id_by_psa(&mut tx, "nope").await.unwrap(), None);
}

#[sqlx::test(migrations = "./migrations")]
async fn offboard_revokes_active_agents_and_deletes_nothing(pool: PgPool) {
    let id = uid(106);
    let mut tx = api_tx(&pool, Scope::Clients(vec![id])).await;
    psa::upsert_client(&mut tx, id, "C1", "Acme", None, None)
        .await
        .unwrap();
    let site = uid(107);
    psa::upsert_site(&mut tx, id, site, "S1", "HQ", None, None)
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: id,
            site_id: site,
            hw_fingerprint: vec![1; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: "h".into(),
            status: "active".into(),
            possible_clone_of: None,
        },
    )
    .await
    .unwrap();
    let mut agents = Vec::new();
    for key in [1u8, 2] {
        agents.push(
            repo::insert_agent(
                &mut tx,
                NewAgent {
                    client_id: id,
                    device_id: device,
                    credential_pubkey: [key; 32],
                    nkey: format!("U{key:02}"),
                    version: "0.1.0".into(),
                },
            )
            .await
            .unwrap(),
        );
    }
    repo::transition_agent_status(&mut tx, agents[1], &["active"], "superseded")
        .await
        .unwrap()
        .unwrap();
    let (clients, sites, agent_rows) = (
        count(&mut tx, "tenant.client").await,
        count(&mut tx, "tenant.site").await,
        count(&mut tx, "tenant.agent").await,
    );

    let token_hash = [7u8; 32];
    repo::create_enrollment_token(
        &mut tx,
        repo::NewToken {
            client_id: id,
            site_id: site,
            token_hash,
            expires_at: sqlx::types::chrono::DateTime::<sqlx::types::chrono::Utc>::MAX_UTC,
            max_uses: 5,
            allow_reattach: false,
            created_by: "test".into(),
        },
    )
    .await
    .unwrap();

    let revoked = psa::offboard_client(&mut tx, id).await.unwrap();
    assert!(
        repo::consume_enrollment_token(&mut tx, &token_hash)
            .await
            .unwrap()
            .is_none(),
        "pre-offboard token must be unusable"
    );
    assert_eq!(revoked.len(), 1);
    assert_eq!(
        (revoked[0].id, revoked[0].status.as_str()),
        (agents[0], "revoked")
    );
    let (status, version): (String, i64) =
        sqlx::query_as("select status, version from tenant.client where id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!((status.as_str(), version), ("disabled", 2));

    // A retry returns the already-revoked agent again so its kick can be republished.
    let again = psa::offboard_client(&mut tx, id).await.unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].id, agents[0]);
    let version: i64 = sqlx::query_scalar("select version from tenant.client where id = $1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(version, 2);
    assert_eq!(
        (
            count(&mut tx, "tenant.client").await,
            count(&mut tx, "tenant.site").await,
            count(&mut tx, "tenant.agent").await
        ),
        (clients, sites, agent_rows)
    );
}
