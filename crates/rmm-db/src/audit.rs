//! Scoped audit-log reads. `msp.audit_event` has no RLS, so scope is a WHERE clause.

use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};
use sqlx::{Row, query};

use crate::repo::{Result, Tx};

/// Which audit rows a caller may see.
#[derive(Debug, Clone)]
pub enum AuditScope {
    /// Every row, including those without a client.
    All,
    /// Only rows of these clients (rows without a client are excluded).
    Clients(Vec<Uuid>),
}

/// Exact-match filters and paging of [`list_audit`].
#[derive(Debug, Clone)]
pub struct AuditFilter {
    /// Only this client.
    pub client_id: Option<Uuid>,
    /// Only this action.
    pub action: Option<String>,
    /// Only this actor.
    pub actor: Option<String>,
    /// Only rows with `id <` this.
    pub before: Option<i64>,
    /// Maximum rows returned.
    pub limit: i64,
}

/// One audit event.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRow {
    /// Event id.
    pub id: i64,
    /// When it happened.
    pub at: DateTime<Utc>,
    /// Who did it.
    pub actor: String,
    /// What was done.
    pub action: String,
    /// Owning client, if any.
    pub client_id: Option<Uuid>,
    /// Target of the action.
    pub target: String,
    /// Extra detail.
    pub detail: JsonValue,
}

/// Audit rows newest first (`id DESC`) within `scope` and matching `f`.
pub async fn list_audit(
    tx: &mut Tx<'_>,
    scope: &AuditScope,
    f: &AuditFilter,
) -> Result<Vec<AuditRow>> {
    let clients: Option<&[Uuid]> = match scope {
        AuditScope::All => None,
        AuditScope::Clients(c) => Some(c),
    };
    let rows = query(
        "select id, at, actor, action, client_id, target, detail from msp.audit_event
         where ($1::uuid[] is null or client_id = any($1))
           and ($2::uuid is null or client_id = $2)
           and ($3::text is null or action = $3)
           and ($4::text is null or actor = $4)
           and ($5::bigint is null or id < $5)
         order by id desc limit $6",
    )
    .bind(clients)
    .bind(f.client_id)
    .bind(&f.action)
    .bind(&f.actor)
    .bind(f.before)
    .bind(f.limit)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(AuditRow {
                id: r.try_get("id")?,
                at: r.try_get("at")?,
                actor: r.try_get("actor")?,
                action: r.try_get("action")?,
                client_id: r.try_get("client_id")?,
                target: r.try_get("target")?,
                detail: r.try_get("detail")?,
            })
        })
        .collect()
}
