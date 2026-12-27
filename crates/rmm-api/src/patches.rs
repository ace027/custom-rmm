//! Read-only routes for missing updates: per device, per client and as a
//! per-device status list. Every query runs under the caller's scope.

use axum::Json;
use axum::extract::{Path, Query, State};
use rmm_db::patch::{self, ClientUpdateRow, ScanRow, StatusFilter, StatusRow, UpdateRow};
use rmm_db::repo::Tx;
use rmm_db::scope::begin_scoped;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody, cursor};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;
/// Most updates listed for one client.
const MAX_CLIENT_UPDATES: i64 = 2000;

pub(crate) fn rfc(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

/// The last scan of one source on a device.
#[derive(Debug, Serialize, ToSchema)]
pub struct UpdateScanItem {
    /// `windows` or `winget`.
    pub source: String,
    /// Last scan, whether or not it worked (RFC 3339).
    pub attempted_at: String,
    /// Last scan that worked (RFC 3339); the listed updates are from this one.
    pub scanned_at: Option<String>,
    /// Why the last scan failed; null when it worked.
    pub error: Option<String>,
    /// Windows is waiting for a restart to finish installing.
    pub restart_required: bool,
    /// The device is missing more updates than are listed.
    pub truncated: bool,
}

/// One update a device does not have.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceUpdateItem {
    /// `windows` or `winget`.
    pub source: String,
    /// Names the update within its source.
    pub key: String,
    /// Name shown to people.
    pub title: String,
    /// Knowledge base numbers.
    pub kb: Vec<String>,
    /// `critical`, `security`, `definition`, `rollup`, `service_pack`,
    /// `feature`, `upgrade`, `driver`, `tool`, `app` or `other`.
    pub classification: String,
    /// `critical`, `important`, `moderate` or `low`, if rated.
    pub severity: Option<String>,
    /// Version installed now (apps).
    pub installed_version: Option<String>,
    /// Version the update installs (apps).
    pub available_version: Option<String>,
    /// Largest download size in bytes.
    pub size_bytes: Option<i64>,
    /// Release time (RFC 3339).
    pub released_at: Option<String>,
    /// When a scan of this device first listed it (RFC 3339).
    pub first_seen_at: String,
    /// `pending` (nobody decided), `approved`, `approved_by_rule`, `declined`
    /// or `deferred`. Only the approved ones are ever installed.
    pub state: String,
    /// End of the last deferral (RFC 3339); in the past it no longer counts.
    pub defer_until: Option<String>,
    /// Who decided last.
    pub decided_by: Option<String>,
    /// When they did (RFC 3339).
    pub decided_at: Option<String>,
}

/// What a device is missing.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceUpdatesBody {
    /// Scan state per source. A source without an entry was never scanned, so
    /// an empty `updates` does not mean the device is up to date.
    pub scans: Vec<UpdateScanItem>,
    /// Missing updates.
    pub updates: Vec<DeviceUpdateItem>,
}

/// One update missing somewhere at a client.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClientUpdateItem {
    /// `windows` or `winget`.
    pub source: String,
    /// Names the update within its source.
    pub key: String,
    /// Name shown to people.
    pub title: String,
    /// Knowledge base numbers.
    pub kb: Vec<String>,
    /// Kind of update, as on a device.
    pub classification: String,
    /// `critical`, `important`, `moderate` or `low`, if rated.
    pub severity: Option<String>,
    /// Version the update installs (apps).
    pub available_version: Option<String>,
    /// Release time (RFC 3339).
    pub released_at: Option<String>,
    /// When a scan at this client first listed it (RFC 3339).
    pub first_seen_at: String,
    /// Active devices missing it.
    pub device_count: i64,
    /// Those of them it may be installed on, by decision or by rule.
    pub approved_count: i64,
    /// What a person decided: `approved`, `declined` or `deferred`; null when
    /// nobody did.
    pub decision: Option<String>,
    /// End of the deferral (RFC 3339); in the past it no longer counts.
    pub defer_until: Option<String>,
    /// Note left with the decision.
    pub note: Option<String>,
    /// Who decided.
    pub decided_by: Option<String>,
    /// When they did (RFC 3339).
    pub decided_at: Option<String>,
}

/// How up to date one device is.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatchStatusItem {
    /// Device id.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Site.
    #[schema(value_type = String)]
    pub site_id: Uuid,
    /// Hostname.
    pub hostname: String,
    /// Last Windows Update scan that worked (RFC 3339); null means never, and
    /// the counts then say nothing about Windows updates.
    pub windows_scanned_at: Option<String>,
    /// Last winget scan that worked (RFC 3339); null means never.
    pub winget_scanned_at: Option<String>,
    /// Whether the last scan of any source failed.
    pub scan_failed: bool,
    /// Windows is waiting for a restart to finish installing.
    pub restart_required: bool,
    /// All missing updates.
    pub missing: i64,
    /// Missing updates classified `security` or `critical`.
    pub missing_security: i64,
    /// Missing updates with severity `critical`.
    pub missing_critical: i64,
    /// Missing app updates (winget).
    pub missing_apps: i64,
    /// Missing updates waiting for a decision.
    pub pending: i64,
    /// Release time of the oldest missing `security` or `critical` update.
    pub oldest_security_released_at: Option<String>,
}

/// A page of device patch status.
#[derive(Debug, Serialize, ToSchema)]
pub struct PatchStatusPage {
    /// Active Windows devices, ordered by id.
    pub items: Vec<PatchStatusItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

/// Query of the client update list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct ClientUpdatesQuery {
    /// Only devices at this site.
    #[param(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
}

/// Query of the patch status list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct PatchStatusQuery {
    /// Only devices of this client.
    #[param(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Only devices at this site.
    #[param(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

/// 404 unless the client is visible to the transaction's scope.
pub(crate) async fn require_client(tx: &mut Tx<'_>, client_id: Uuid) -> Result<(), ApiError> {
    let visible: bool =
        sqlx::query_scalar("select exists(select 1 from tenant.client where id = $1)")
            .bind(client_id)
            .fetch_one(&mut **tx)
            .await?;
    if visible {
        Ok(())
    } else {
        Err(ApiError::NotFound("unknown client".into()))
    }
}

fn scan_item(r: ScanRow) -> UpdateScanItem {
    UpdateScanItem {
        source: r.source,
        attempted_at: rfc(r.attempted_at),
        scanned_at: r.scanned_at.map(rfc),
        error: r.error,
        restart_required: r.restart_required,
        truncated: r.truncated,
    }
}

fn device_item(r: UpdateRow) -> DeviceUpdateItem {
    DeviceUpdateItem {
        source: r.source,
        key: r.update_key,
        title: r.title,
        kb: r.kb,
        classification: r.classification,
        severity: r.severity,
        installed_version: r.installed_version,
        available_version: r.available_version,
        size_bytes: r.size_bytes,
        released_at: r.released_at.map(rfc),
        first_seen_at: rfc(r.first_seen_at),
        state: r.state,
        defer_until: r.defer_until.map(rfc),
        decided_by: r.decided_by,
        decided_at: r.decided_at.map(rfc),
    }
}

fn client_item(r: ClientUpdateRow) -> ClientUpdateItem {
    ClientUpdateItem {
        source: r.source,
        key: r.update_key,
        title: r.title,
        kb: r.kb,
        classification: r.classification,
        severity: r.severity,
        available_version: r.available_version,
        released_at: r.released_at.map(rfc),
        first_seen_at: rfc(r.first_seen_at),
        device_count: r.device_count,
        approved_count: r.approved_count,
        decision: r.decision,
        defer_until: r.defer_until.map(rfc),
        note: r.note,
        decided_by: r.decided_by,
        decided_at: r.decided_at.map(rfc),
    }
}

fn status_item(r: StatusRow) -> PatchStatusItem {
    PatchStatusItem {
        device_id: r.device_id,
        client_id: r.client_id,
        site_id: r.site_id,
        hostname: r.hostname,
        windows_scanned_at: r.windows_scanned_at.map(rfc),
        winget_scanned_at: r.winget_scanned_at.map(rfc),
        scan_failed: r.scan_failed,
        restart_required: r.restart_required,
        missing: r.missing,
        missing_security: r.missing_security,
        missing_critical: r.missing_critical,
        missing_apps: r.missing_apps,
        pending: r.pending,
        oldest_security_released_at: r.oldest_security_released_at.map(rfc),
    }
}

/// The updates a device is missing.
#[utoipa::path(
    get,
    path = "/api/v1/devices/{device_id}/updates",
    params(("device_id" = String, Path, description = "Device id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Scan state and missing updates", body = DeviceUpdatesBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody),
        (status = 404, description = "Unknown device or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn device_updates(
    State(state): State<AppState>,
    caller: Caller,
    Path(device_id): Path<Uuid>,
) -> Result<Json<DeviceUpdatesBody>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let visible: bool =
        sqlx::query_scalar("select exists(select 1 from tenant.device where id = $1)")
            .bind(device_id)
            .fetch_one(&mut *tx)
            .await?;
    if !visible {
        return Err(ApiError::NotFound("unknown device".into()));
    }
    let scans = patch::device_scans(&mut tx, device_id).await?;
    let updates = patch::device_updates(&mut tx, device_id).await?;
    Ok(Json(DeviceUpdatesBody {
        scans: scans.into_iter().map(scan_item).collect(),
        updates: updates.into_iter().map(device_item).collect(),
    }))
}

/// The updates missing on a client's active devices, most widespread first
/// (at most 2000).
#[utoipa::path(
    get,
    path = "/api/v1/clients/{client_id}/updates",
    params(("client_id" = String, Path, description = "Client id"), ClientUpdatesQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Missing updates with device counts", body = Vec<ClientUpdateItem>),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting access", body = ErrorBody),
        (status = 404, description = "Unknown client or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn client_updates(
    State(state): State<AppState>,
    caller: Caller,
    Path(client_id): Path<Uuid>,
    Query(q): Query<ClientUpdatesQuery>,
) -> Result<Json<Vec<ClientUpdateItem>>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    require_client(&mut tx, client_id).await?;
    let rows = patch::client_updates(&mut tx, client_id, q.site_id, MAX_CLIENT_UPDATES).await?;
    Ok(Json(rows.into_iter().map(client_item).collect()))
}

/// How up to date each active Windows device is. Devices that never sent a
/// scan are listed with null scan times.
#[utoipa::path(
    get,
    path = "/api/v1/patch-status",
    params(PatchStatusQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of devices", body = PatchStatusPage),
        (status = 400, description = "Invalid limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody)
    )
)]
pub async fn patch_status(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<PatchStatusQuery>,
) -> Result<Json<PatchStatusPage>, ApiError> {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::BadRequest("limit must be 1..200".into()));
    }
    let tag: [u8; 32] =
        Sha256::digest(format!("patch-status:{:?}:{:?}", q.client_id, q.site_id)).into();
    let after = q
        .cursor
        .as_deref()
        .map(|c| cursor::decode_seq(c, &tag).map(|(_, id)| id))
        .transpose()?;
    let f = StatusFilter {
        client_id: q.client_id,
        site_id: q.site_id,
        after,
        limit: limit + 1,
    };
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let mut rows = patch::patch_status(&mut tx, &f).await?;
    drop(tx);
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode_seq(0, last.device_id, &tag)),
        _ => None,
    };
    Ok(Json(PatchStatusPage {
        items: rows.into_iter().map(status_item).collect(),
        next_cursor,
    }))
}
