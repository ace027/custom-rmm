//! History routes: device event timeline, action-run list, enrollment-token
//! list and revoke. Every query runs under the caller's scope, so row level
//! security keeps one client's rows from another caller.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use rmm_db::history::{
    self, EventFilter, EventRow, RunFilter, RunRow, TokenFilter, TokenRow, TokenState,
};
use rmm_db::repo;
use rmm_db::scope::begin_scoped;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use utoipa::{IntoParams, ToSchema};

use crate::auth::{CallerKind, ROLE_ADMIN};
use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody, cursor};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;
const RUN_STATUSES: [&str; 6] = [
    "queued",
    "succeeded",
    "failed",
    "rolled_back",
    "rejected",
    "expired",
];

pub(crate) fn check_limit(limit: Option<i64>) -> Result<i64, ApiError> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::BadRequest("limit must be 1..200".into()));
    }
    Ok(limit)
}

/// Digest of the canonical filter values a cursor is bound to.
pub(crate) fn filter_tag(parts: &[Option<String>]) -> [u8; 32] {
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

/// Event ids are bigints; the shared cursor carries a Uuid, so the id rides
/// in its low 64 bits.
fn event_id_to_uuid(id: i64) -> Uuid {
    Uuid::from_u64_pair(0, id as u64)
}

fn uuid_to_event_id(u: Uuid) -> i64 {
    u.as_u64_pair().1 as i64
}

// ---------------------------------------------------------------- events

/// Query of the device event timeline.
#[derive(Debug, Deserialize, IntoParams)]
pub struct EventQuery {
    /// Only events of this type.
    #[param(rename = "type")]
    #[serde(rename = "type")]
    pub event_type: Option<String>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

/// One device event.
#[derive(Debug, Serialize, ToSchema)]
pub struct EventItem {
    /// Event id.
    pub id: i64,
    /// Device.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// When it happened (RFC 3339).
    pub at: String,
    /// Event type.
    #[serde(rename = "type")]
    pub event_type: String,
    /// State before.
    #[schema(value_type = Option<Object>)]
    pub before: Option<Value>,
    /// State after.
    #[schema(value_type = Option<Object>)]
    pub after: Option<Value>,
}

/// A page of device events.
#[derive(Debug, Serialize, ToSchema)]
pub struct EventPage {
    /// Events, newest first.
    pub items: Vec<EventItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

fn event_item(r: EventRow) -> EventItem {
    EventItem {
        id: r.id,
        device_id: r.device_id,
        client_id: r.client_id,
        at: r.at.to_rfc3339(),
        event_type: r.event_type,
        before: r.before,
        after: r.after,
    }
}

/// Event timeline of a device, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/devices/{device_id}/events",
    params(("device_id" = String, Path, description = "Device id"), EventQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of events", body = EventPage),
        (status = 400, description = "Invalid limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody),
        (status = 404, description = "Unknown device or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn list_device_events(
    State(state): State<AppState>,
    caller: Caller,
    Path(device_id): Path<Uuid>,
    Query(q): Query<EventQuery>,
) -> Result<Json<EventPage>, ApiError> {
    let limit = check_limit(q.limit)?;
    let tag = filter_tag(&[Some(device_id.to_string()), q.event_type.clone()]);
    let before = q
        .cursor
        .as_deref()
        .map(|c| cursor::decode(c, &tag).map(|(t, id)| (t, uuid_to_event_id(id))))
        .transpose()?;
    let f = EventFilter {
        device_id,
        event_type: q.event_type,
        before,
        limit: limit + 1,
    };

    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let visible: bool =
        sqlx::query_scalar("select exists(select 1 from tenant.device where id = $1)")
            .bind(device_id)
            .fetch_one(&mut *tx)
            .await?;
    if !visible {
        return Err(ApiError::NotFound("unknown device".into()));
    }
    let mut rows = history::list_device_events(&mut tx, &f).await?;
    drop(tx);

    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode(last.at, event_id_to_uuid(last.id), &tag)),
        _ => None,
    };
    Ok(Json(EventPage {
        items: rows.into_iter().map(event_item).collect(),
        next_cursor,
    }))
}

// ------------------------------------------------------------ action runs

/// Query of the action-run list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct RunQuery {
    /// Client whose runs are listed (required).
    #[param(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Device the runs target (required).
    #[param(value_type = Option<String>)]
    pub device_id: Option<Uuid>,
    /// Only runs on this agent.
    #[param(value_type = Option<String>)]
    pub agent_id: Option<Uuid>,
    /// `queued`, `succeeded`, `failed`, `rolled_back`, `rejected` or `expired`.
    pub status: Option<String>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

/// One action run as listed.
#[derive(Debug, Serialize, ToSchema)]
pub struct RunItem {
    /// Command id.
    #[schema(value_type = String)]
    pub cmd_id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Agent.
    #[schema(value_type = String)]
    pub agent_id: Uuid,
    /// Device.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Hex content id of the definition run.
    pub definition_content_id: String,
    /// Who requested it.
    pub requested_by: String,
    /// Run status.
    pub status: String,
    /// Failure or rejection reason.
    pub reason: Option<String>,
    /// Issue time (RFC 3339).
    pub created_at: String,
    /// Completion time (RFC 3339).
    pub finished_at: Option<String>,
}

/// A page of action runs.
#[derive(Debug, Serialize, ToSchema)]
pub struct RunPage {
    /// Runs, newest first.
    pub items: Vec<RunItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

fn run_item(r: RunRow) -> RunItem {
    RunItem {
        cmd_id: r.cmd_id,
        client_id: r.client_id,
        agent_id: r.agent_id,
        device_id: r.device_id,
        definition_content_id: data_encoding::HEXLOWER.encode(&r.definition_content_id),
        requested_by: r.requested_by,
        status: r.status,
        reason: r.reason,
        created_at: r.created_at.to_rfc3339(),
        finished_at: r.finished_at.map(|t| t.to_rfc3339()),
    }
}

/// List the action runs of a device, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/action-runs",
    params(RunQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of runs", body = RunPage),
        (status = 400, description = "Missing or invalid filter, limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting access", body = ErrorBody)
    )
)]
pub async fn list_action_runs(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<RunQuery>,
) -> Result<Json<RunPage>, ApiError> {
    let limit = check_limit(q.limit)?;
    let (Some(client_id), Some(device_id)) = (q.client_id, q.device_id) else {
        return Err(ApiError::BadRequest(
            "client_id and device_id are required".into(),
        ));
    };
    if q.status
        .as_deref()
        .is_some_and(|s| !RUN_STATUSES.contains(&s))
    {
        return Err(ApiError::BadRequest(format!(
            "status must be one of {}",
            RUN_STATUSES.join(", ")
        )));
    }
    let tag = filter_tag(&[
        Some(client_id.to_string()),
        Some(device_id.to_string()),
        q.agent_id.map(|v| v.to_string()),
        q.status.clone(),
    ]);
    let before = q
        .cursor
        .as_deref()
        .map(|c| cursor::decode(c, &tag))
        .transpose()?;
    let f = RunFilter {
        client_id,
        device_id,
        agent_id: q.agent_id,
        status: q.status,
        before,
        limit: limit + 1,
    };

    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let mut rows = history::list_action_runs(&mut tx, &f).await?;
    drop(tx);

    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode(last.created_at, last.cmd_id, &tag)),
        _ => None,
    };
    Ok(Json(RunPage {
        items: rows.into_iter().map(run_item).collect(),
        next_cursor,
    }))
}

// ------------------------------------------------------------ tokens

/// Query of the enrollment-token list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct TokenQuery {
    /// Client whose tokens are listed (required).
    #[param(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Only tokens for this site.
    #[param(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// `active`, `revoked`, `expired` or `used_up`.
    pub state: Option<String>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

/// One enrollment token (never its secret or hash).
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenItem {
    /// Token id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Site devices enroll into.
    #[schema(value_type = String)]
    pub site_id: Uuid,
    /// Expiry (RFC 3339).
    pub expires_at: String,
    /// Allowed uses.
    pub max_uses: i32,
    /// Uses so far.
    pub uses: i32,
    /// Whether re-attaching an existing device is allowed.
    pub allow_reattach: bool,
    /// Revoked flag.
    pub revoked: bool,
    /// Creator.
    pub created_by: String,
    /// Creation time (RFC 3339).
    pub created_at: String,
    /// `revoked`, `expired`, `used_up` or `active` (first match wins).
    pub state: String,
}

/// A page of enrollment tokens.
#[derive(Debug, Serialize, ToSchema)]
pub struct TokenPage {
    /// Tokens, newest first.
    pub items: Vec<TokenItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

fn state_str(s: TokenState) -> &'static str {
    match s {
        TokenState::Active => "active",
        TokenState::Revoked => "revoked",
        TokenState::Expired => "expired",
        TokenState::UsedUp => "used_up",
    }
}

fn token_item(r: TokenRow) -> TokenItem {
    TokenItem {
        id: r.id,
        client_id: r.client_id,
        site_id: r.site_id,
        expires_at: r.expires_at.to_rfc3339(),
        max_uses: r.max_uses,
        uses: r.uses,
        allow_reattach: r.allow_reattach,
        revoked: r.revoked,
        created_by: r.created_by,
        created_at: r.created_at.to_rfc3339(),
        state: state_str(r.state).into(),
    }
}

/// List the enrollment tokens of a client, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/enrollment-tokens",
    params(TokenQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of tokens", body = TokenPage),
        (status = 400, description = "Missing or invalid filter, limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting access", body = ErrorBody)
    )
)]
pub async fn list_enrollment_tokens(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<TokenQuery>,
) -> Result<Json<TokenPage>, ApiError> {
    let limit = check_limit(q.limit)?;
    let Some(client_id) = q.client_id else {
        return Err(ApiError::BadRequest("client_id is required".into()));
    };
    let token_state = q
        .state
        .as_deref()
        .map(|s| {
            [
                TokenState::Active,
                TokenState::Revoked,
                TokenState::Expired,
                TokenState::UsedUp,
            ]
            .into_iter()
            .find(|t| state_str(*t) == s)
            .ok_or_else(|| {
                ApiError::BadRequest("state must be active, revoked, expired or used_up".into())
            })
        })
        .transpose()?;
    let tag = filter_tag(&[
        Some(client_id.to_string()),
        q.site_id.map(|v| v.to_string()),
        q.state.clone(),
    ]);
    let before = q
        .cursor
        .as_deref()
        .map(|c| cursor::decode(c, &tag))
        .transpose()?;
    let f = TokenFilter {
        client_id,
        site_id: q.site_id,
        state: token_state,
        before,
        limit: limit + 1,
    };

    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let mut rows = history::list_enrollment_tokens(&mut tx, &f).await?;
    drop(tx);

    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode(last.created_at, last.id, &tag)),
        _ => None,
    };
    Ok(Json(TokenPage {
        items: rows.into_iter().map(token_item).collect(),
        next_cursor,
    }))
}

/// Revoke an enrollment token (idempotent).
#[utoipa::path(
    post,
    path = "/api/v1/enrollment-tokens/{token_id}/revoke",
    params(("token_id" = String, Path, description = "Token id")),
    security(("bearer" = [])),
    responses(
        (status = 204, description = "Token is revoked"),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller is neither Admin nor Integration", body = ErrorBody),
        (status = 404, description = "Unknown token or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn revoke_enrollment_token(
    State(state): State<AppState>,
    caller: Caller,
    Path(token_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if caller.kind != CallerKind::App && !caller.claims.has_role(ROLE_ADMIN) {
        return Err(ApiError::Forbidden);
    }
    let actor = caller.claims.actor();
    let mut tx = begin_scoped(&state.pool, &caller.scope, &actor).await?;
    let (client, changed) = history::revoke_enrollment_token(&mut tx, token_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("unknown token".into()))?;
    if changed {
        repo::insert_audit(
            &mut tx,
            &actor,
            "enrollment_token.revoke",
            Some(client),
            &format!("enrollment_token:{token_id}"),
            &serde_json::json!({}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
