//! `caller::scope_for` against a database: the scope it resolves is enforced
//! by row level security when queries run under it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_api::auth::{AuthConfig, Authenticator, CallerKind, Claims};
use rmm_api::caller::scope_for;
use rmm_api::{ApiError, AppState, TrustRoots};
use rmm_db::repo::{self, NewAgent, NewDevice};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Uuid;

const TECH: &str = "tech-1";

fn claims(sub: &str, roles: &[&str]) -> Claims {
    Claims {
        sub: sub.into(),
        oid: sub.into(),
        name: "Test".into(),
        roles: roles.iter().map(|r| (*r).to_owned()).collect(),
    }
}

async fn seed_agent(pool: &PgPool, name: &str, seed: u8) -> (Uuid, Uuid) {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let client = repo::create_client(&mut tx, name).await.unwrap();
    let site = repo::create_site(&mut tx, client, "HQ", "UTC")
        .await
        .unwrap();
    let device = repo::insert_device(
        &mut tx,
        NewDevice {
            client_id: client,
            site_id: site,
            hw_fingerprint: vec![seed; 32],
            fp_strength: "strong".into(),
            smbios_uuid: None,
            system_serial: None,
            board_serial: None,
            os_family: "linux".into(),
            hostname: "box".into(),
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
            credential_pubkey: [seed; 32],
            nkey: format!("nkey-{seed}"),
            version: "0.1.0".into(),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (client, agent)
}

struct Seed {
    state: AppState,
    a: Uuid,
    b: Uuid,
    c: Uuid,
    unlinked: Uuid,
    agent_a: Uuid,
    agent_b: Uuid,
}

async fn setup(pool: PgPool) -> Seed {
    let (a, agent_a) = seed_agent(&pool, "A", 1).await;
    let (b, agent_b) = seed_agent(&pool, "B", 2).await;
    let (c, _) = seed_agent(&pool, "C", 3).await;
    let (unlinked, _) = seed_agent(&pool, "D", 4).await;
    for (id, psa) in [(a, "psa-a"), (b, "psa-b"), (c, "psa-c")] {
        sqlx::query("update tenant.client set psa_company_id = $2 where id = $1")
            .bind(id)
            .bind(psa)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("update tenant.client set status = 'disabled' where id = $1")
        .bind(c)
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    shell::upsert_technician(&mut tx, TECH, "Tech One")
        .await
        .unwrap();
    assert!(
        shell::add_technician_client(&mut tx, TECH, a)
            .await
            .unwrap()
    );
    shell::upsert_technician(&mut tx, "tech-idle", "Idle")
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let api_pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE rmm_api").execute(conn).await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let auth = Authenticator::from_config(AuthConfig {
        tenant_id: None,
        audience: "api://rmm-test".into(),
        allow_dev: false,
        dev_pubkey_pem: None,
    })
    .unwrap();
    let roots = TrustRoots {
        keys: vec![],
        threshold: 1,
    };
    let state = AppState::new(api_pool, auth, None, roots, "wss://nats.test".into());
    Seed {
        state,
        a,
        b,
        c,
        unlinked,
        agent_a,
        agent_b,
    }
}

/// Agents visible under `scope`, and whether `other` is selectable by id.
async fn visible(s: &Seed, scope: &Scope, other: Uuid) -> (Vec<Uuid>, bool) {
    let mut tx = begin_scoped(&s.state.pool, scope, "test").await.unwrap();
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from tenant.agent order by id")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    let hit = sqlx::query_scalar::<_, Uuid>("select id from tenant.agent where id = $1")
        .bind(other)
        .fetch_optional(&mut *tx)
        .await
        .unwrap()
        .is_some();
    (ids, hit)
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn technician_sees_only_assigned_clients(pool: PgPool) {
    let s = setup(pool).await;
    let scope = scope_for(
        &s.state,
        &claims(TECH, &["RMM.Technician"]),
        CallerKind::User,
    )
    .await
    .unwrap();
    assert!(
        matches!(&scope, Scope::Clients(v) if *v == [s.a]),
        "{scope:?}"
    );
    let (ids, other) = visible(&s, &scope, s.agent_b).await;
    assert_eq!(ids, vec![s.agent_a]);
    assert!(!other, "unassigned client's agent must not be selectable");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn technician_without_assignments_sees_nothing(pool: PgPool) {
    let s = setup(pool).await;
    let scope = scope_for(
        &s.state,
        &claims("tech-idle", &["RMM.Technician"]),
        CallerKind::User,
    )
    .await
    .unwrap();
    assert!(
        matches!(&scope, Scope::Clients(v) if v.is_empty()),
        "{scope:?}"
    );
    let (ids, other) = visible(&s, &scope, s.agent_a).await;
    assert!(ids.is_empty());
    assert!(!other);
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn admin_gets_the_service_scope(pool: PgPool) {
    let s = setup(pool).await;
    let scope = scope_for(&s.state, &claims("admin", &["RMM.Admin"]), CallerKind::User)
        .await
        .unwrap();
    assert!(matches!(scope, Scope::Service(_)), "{scope:?}");
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn integration_gets_active_linked_clients_never_service(pool: PgPool) {
    let s = setup(pool).await;
    let scope = scope_for(
        &s.state,
        &claims("app", &["RMM.Integration"]),
        CallerKind::App,
    )
    .await
    .unwrap();
    match &scope {
        Scope::Clients(v) => {
            assert!(v.contains(&s.a) && v.contains(&s.b), "{v:?}");
            assert!(!v.contains(&s.c), "disabled client must be excluded");
            assert!(
                !v.contains(&s.unlinked),
                "active client without psa_company_id must be excluded"
            );
        }
        other => panic!("integration must not get {other:?}"),
    }
}

#[sqlx::test(migrations = "../rmm-db/migrations")]
async fn roleless_or_integration_only_user_is_forbidden(pool: PgPool) {
    let s = setup(pool).await;
    for roles in [&[][..], &["RMM.Integration"][..]] {
        let err = scope_for(&s.state, &claims(TECH, roles), CallerKind::User)
            .await
            .unwrap_err();
        assert!(matches!(err, ApiError::Forbidden), "{err:?}");
    }
}
