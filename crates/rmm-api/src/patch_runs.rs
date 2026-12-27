//! Read-only routes for installation runs. Every query runs under the
//! caller's scope.

use axum::Json;
use axum::extract::{Path, Query, State};
use rmm_db::patch_run::{self, RunFilter, RunRow, RunUpdateRow};
use rmm_db::scope::begin_scoped;
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::history::{check_limit, filter_tag};
use crate::patches::{require_client, rfc};
use crate::state::AppState;
use crate::{ApiError, ErrorBody, cursor};

/// One installation run.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatchRunItem {
    /// Run id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Device.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Its hostname.
    pub hostname: String,
    /// The action run that started it.
    #[schema(value_type = Option<String>)]
    pub cmd_id: Option<Uuid>,
    /// `queued`, `running`, `succeeded`, `partial` (not everything was
    /// installed), `failed` or `expired` (the device never started it).
    pub status: String,
    /// Start of the maintenance window (RFC 3339).
    pub window_starts_at: String,
    /// End of the maintenance window (RFC 3339).
    pub window_ends_at: String,
    /// Whether the schedule allowed a restart.
    pub restart_allowed: bool,
    /// `none`, `pending` (still needed) or `restarting`, once reported.
    pub restart: Option<String>,
    /// Why it failed or stopped early.
    pub error: Option<String>,
    /// Issue time (RFC 3339).
    pub created_at: String,
    /// End time (RFC 3339).
    pub finished_at: Option<String>,
    /// Updates in the run.
    pub update_count: i64,
    /// Updates installed.
    pub installed_count: i64,
    /// Updates that failed.
    pub failed_count: i64,
}

/// A page of installation runs.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatchRunPage {
    /// Runs, newest first.
    pub items: Vec<PatchRunItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

/// One update of a run.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatchRunUpdate {
    /// `windows` or `winget`.
    pub source: String,
    /// Key within the source.
    pub key: String,
    /// Name shown to people.
    pub title: String,
    /// `installed`, `failed`, `skipped` (no time left) or `not_needed`; null
    /// until reported.
    pub outcome: Option<String>,
    /// Why it failed.
    pub error: Option<String>,
}

/// A run with its updates.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatchRunBody {
    /// The run.
    pub run: PatchRunItem,
    /// Its updates.
    pub updates: Vec<PatchRunUpdate>,
}

/// Query of the run list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct PatchRunQuery {
    /// Only runs of this device.
    #[param(value_type = Option<String>)]
    pub device_id: Option<Uuid>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

fn run_item(r: RunRow) -> PatchRunItem {
    PatchRunItem {
        id: r.id,
        client_id: r.client_id,
        device_id: r.device_id,
        hostname: r.hostname,
        cmd_id: r.cmd_id,
        status: r.status,
        window_starts_at: rfc(r.window_starts_at),
        window_ends_at: rfc(r.window_ends_at),
        restart_allowed: r.restart_allowed,
        restart: r.restart,
        error: r.error,
        created_at: rfc(r.created_at),
        finished_at: r.finished_at.map(rfc),
        update_count: r.total,
        installed_count: r.installed,
        failed_count: r.failed,
    }
}

fn update_item(u: RunUpdateRow) -> PatchRunUpdate {
    PatchRunUpdate {
        source: u.source,
        key: u.update_key,
        title: u.title,
        outcome: u.outcome,
        error: u.error,
    }
}

/// The installation runs of a client, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/clients/{client_id}/patch-runs",
    params(("client_id" = String, Path, description = "Client id"), PatchRunQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of runs", body = PatchRunPage),
        (status = 400, description = "Invalid limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting access", body = ErrorBody),
        (status = 404, description = "Unknown client or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn list_runs(
    State(state): State<AppState>,
    caller: Caller,
    Path(client_id): Path<Uuid>,
    Query(q): Query<PatchRunQuery>,
) -> Result<Json<PatchRunPage>, ApiError> {
    let limit = check_limit(q.limit)?;
    let tag = filter_tag(&[
        Some("patch-runs".into()),
        Some(client_id.to_string()),
        q.device_id.map(|d| d.to_string()),
    ]);
    let before = q
        .cursor
        .as_deref()
        .map(|c| cursor::decode(c, &tag))
        .transpose()?;
    let f = RunFilter {
        client_id: Some(client_id),
        device_id: q.device_id,
        run_id: None,
        before,
        limit: limit + 1,
    };
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    require_client(&mut tx, client_id).await?;
    let mut rows = patch_run::list(&mut tx, &f).await?;
    drop(tx);
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode(last.created_at, last.id, &tag)),
        _ => None,
    };
    Ok(Json(PatchRunPage {
        items: rows.into_iter().map(run_item).collect(),
        next_cursor,
    }))
}

/// An installation run with the outcome of each update.
#[utoipa::path(
    get,
    path = "/api/v1/patch-runs/{run_id}",
    params(("run_id" = String, Path, description = "Run id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The run", body = PatchRunBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting access", body = ErrorBody),
        (status = 404, description = "Unknown run or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn get_run(
    State(state): State<AppState>,
    caller: Caller,
    Path(run_id): Path<Uuid>,
) -> Result<Json<PatchRunBody>, ApiError> {
    let f = RunFilter {
        run_id: Some(run_id),
        limit: 1,
        ..Default::default()
    };
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let run = patch_run::list(&mut tx, &f)
        .await?
        .pop()
        .ok_or_else(|| ApiError::NotFound("unknown run".into()))?;
    let updates = patch_run::run_updates(&mut tx, run_id).await?;
    Ok(Json(PatchRunBody {
        run: run_item(run),
        updates: updates.into_iter().map(update_item).collect(),
    }))
}
