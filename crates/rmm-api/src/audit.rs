//! Audit log read route. `msp.audit_event` has no row level security, so the
//! caller's visibility is enforced in the query (`AuditScope`). Every read is
//! itself audited, in the same transaction, before the response is returned.

use axum::Json;
use axum::extract::{Query, State};
use rmm_db::audit::{self, AuditFilter, AuditRow, AuditScope};
use rmm_db::repo;
use rmm_db::scope::{Scope, begin_scoped};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody, cursor};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;
const MAX_TEXT: usize = 128;

/// Query of the audit log.
#[derive(Debug, Deserialize, IntoParams)]
pub struct AuditQuery {
    /// Only events of this client.
    #[param(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Only events with this action (exact match, at most 128 characters).
    pub action: Option<String>,
    /// Only events by this actor (exact match, at most 128 characters).
    pub actor: Option<String>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

/// One audit event.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuditItem {
    /// Event id.
    pub id: i64,
    /// When it happened (RFC 3339).
    pub at: String,
    /// Who did it.
    pub actor: String,
    /// What was done.
    pub action: String,
    /// Owning client, if any.
    #[schema(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Target of the action.
    pub target: String,
    /// Extra detail.
    #[schema(value_type = Object)]
    pub detail: Value,
}

/// A page of audit events.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuditPage {
    /// Events, newest first.
    pub items: Vec<AuditItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

/// Replace the data of every registry value in the detail of a `tools.` event
/// by `"hidden": true`. The path, value name, type and size stay.
fn hide_registry_data(v: &mut Value) {
    match v {
        Value::Object(o) => {
            if o.remove("data").is_some() {
                o.insert("hidden".into(), true.into());
            }
            o.values_mut().for_each(hide_registry_data);
        }
        Value::Array(a) => a.iter_mut().for_each(hide_registry_data),
        _ => {}
    }
}

/// The event as this caller may see it: registry data can hold secrets, so
/// only admins get it, as with shell recordings.
fn item(mut r: AuditRow, admin: bool) -> AuditItem {
    if !admin && r.action.starts_with("tools.") {
        hide_registry_data(&mut r.detail);
    }
    AuditItem {
        id: r.id,
        at: r.at.to_rfc3339(),
        actor: r.actor,
        action: r.action,
        client_id: r.client_id,
        target: r.target,
        detail: r.detail,
    }
}

fn check_text(name: &str, v: &Option<String>) -> Result<(), ApiError> {
    if v.as_deref().is_some_and(|s| s.chars().count() > MAX_TEXT) {
        return Err(ApiError::BadRequest(format!(
            "{name} must be at most {MAX_TEXT} characters"
        )));
    }
    Ok(())
}

/// Digest of the canonical filter values a cursor is bound to.
fn filter_tag(parts: &[Option<String>]) -> [u8; 32] {
    let mut h = Sha256::new();
    for part in parts {
        match part {
            Some(p) => {
                h.update([1]);
                h.update((p.len() as u64).to_be_bytes());
                h.update(p.as_bytes());
            }
            None => h.update([0]),
        }
    }
    h.finalize().into()
}

/// Read the audit log, newest first. Admin sees every event; Technician and
/// Integration callers see only events of their clients, and `"hidden": true` in
/// place of the registry data in `tools.` events. The read is audited.
#[utoipa::path(
    get,
    path = "/api/v1/audit",
    params(AuditQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of audit events", body = AuditPage),
        (status = 400, description = "Invalid filter, limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting audit access", body = ErrorBody)
    )
)]
pub async fn list_audit(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<AuditQuery>,
) -> Result<Json<AuditPage>, ApiError> {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::BadRequest("limit must be 1..200".into()));
    }
    check_text("action", &q.action)?;
    check_text("actor", &q.actor)?;
    // Only the admin scope is a service scope; everyone else is an explicit
    // client list (possibly empty, which sees nothing).
    let scope = match &caller.scope {
        Scope::Service(_) => AuditScope::All,
        Scope::Clients(list) => AuditScope::Clients(list.clone()),
    };
    let admin = matches!(scope, AuditScope::All);
    let tag = filter_tag(&[
        q.client_id.map(|v| v.to_string()),
        q.action.clone(),
        q.actor.clone(),
    ]);
    let before = q
        .cursor
        .as_deref()
        .map(|c| cursor::decode_seq(c, &tag).map(|(id, _)| id))
        .transpose()?;
    let f = AuditFilter {
        client_id: q.client_id,
        action: q.action,
        actor: q.actor,
        before,
        limit: limit + 1,
    };

    let actor = caller.claims.actor();
    let mut tx = begin_scoped(&state.pool, &caller.scope, &actor).await?;
    let mut rows = audit::list_audit(&mut tx, &scope, &f).await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);

    // A filter on a client outside the caller's scope is not recorded as that
    // client's event, so a caller cannot write into another client's trail.
    let audit_client = f.client_id.filter(|c| match &scope {
        AuditScope::All => true,
        AuditScope::Clients(list) => list.contains(c),
    });
    repo::insert_audit(
        &mut tx,
        &actor,
        "audit.read",
        audit_client,
        "audit",
        &serde_json::json!({
            "client_id": f.client_id,
            "action": f.action,
            "actor": f.actor,
            "cursor": q.cursor.is_some(),
            "count": rows.len(),
        }),
    )
    .await?;
    tx.commit().await?;

    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode_seq(last.id, Uuid::nil(), &tag)),
        _ => None,
    };
    Ok(Json(AuditPage {
        items: rows.into_iter().map(|r| item(r, admin)).collect(),
        next_cursor,
    }))
}
