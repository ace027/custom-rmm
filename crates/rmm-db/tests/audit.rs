//! Scoped audit reads.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rmm_db::audit::{self, AuditFilter, AuditScope};
use rmm_db::repo;
use rmm_db::scope::{Scope, begin_scoped};
use sqlx::PgPool;
use sqlx::types::{JsonValue, Uuid};

fn filter() -> AuditFilter {
    AuditFilter {
        client_id: None,
        action: None,
        actor: None,
        before: None,
        limit: 50,
    }
}

async fn list(pool: &PgPool, scope: &AuditScope, f: &AuditFilter) -> Vec<audit::AuditRow> {
    let mut tx = begin_scoped(pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    sqlx::query("SET LOCAL ROLE rmm_api")
        .execute(&mut *tx)
        .await
        .unwrap();
    audit::list_audit(&mut tx, scope, f).await.unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn scoped_filtered_paged_reads(pool: PgPool) {
    let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let mut tx = begin_scoped(&pool, &Scope::Service("test"), "test")
        .await
        .unwrap();
    let d = JsonValue::Object(Default::default());
    for (actor, action, client) in [
        ("x", "one", Some(a)),
        ("y", "two", Some(b)),
        ("x", "one", None),
        ("y", "two", Some(a)),
    ] {
        repo::insert_audit(&mut tx, actor, action, client, "t", &d)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    let all = list(&pool, &AuditScope::All, &filter()).await;
    assert_eq!(all.len(), 4);
    assert!(all.windows(2).all(|w| w[0].id > w[1].id));

    let only_a = list(&pool, &AuditScope::Clients(vec![a]), &filter()).await;
    assert_eq!(only_a.len(), 2);
    assert!(only_a.iter().all(|r| r.client_id == Some(a)));
    assert!(
        list(&pool, &AuditScope::Clients(vec![]), &filter())
            .await
            .is_empty()
    );

    // A filter outside the scope yields nothing rather than widening it.
    let f = AuditFilter {
        client_id: Some(b),
        ..filter()
    };
    assert!(
        list(&pool, &AuditScope::Clients(vec![a]), &f)
            .await
            .is_empty()
    );
    assert_eq!(list(&pool, &AuditScope::All, &f).await.len(), 1);

    let f = AuditFilter {
        action: Some("one".into()),
        actor: Some("x".into()),
        ..filter()
    };
    assert_eq!(list(&pool, &AuditScope::All, &f).await.len(), 2);

    let f = AuditFilter {
        limit: 2,
        ..filter()
    };
    let page1 = list(&pool, &AuditScope::All, &f).await;
    let f = AuditFilter {
        before: page1.last().map(|r| r.id),
        limit: 2,
        ..filter()
    };
    let page2 = list(&pool, &AuditScope::All, &f).await;
    assert_eq!((page1.len(), page2.len()), (2, 2));
    assert!(page2[0].id < page1[1].id);
}
