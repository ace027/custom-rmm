//! Read-only device routes for Admin, Technician and Integration callers.
//! Every query runs under the caller's scope, so row level security (not
//! handler code) keeps one client's devices from another caller.

use axum::Json;
use axum::extract::{Path, Query, State};
use rmm_db::devices::{self, AgentSummary, DeviceFilter, DeviceRow};
use rmm_db::scope::begin_scoped;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody, cursor};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

/// Query of the device list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct DeviceQuery {
    /// Only devices of this client.
    #[param(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Only devices at this site.
    #[param(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// `active`, `pending_review`, `flagged`, `rejected`, `merged` or
    /// `archived`. Without it, `rejected`, `merged` and `archived` devices are
    /// hidden, except with `since_seq`, which returns every status.
    pub status: Option<String>,
    /// Only devices changed at or after this instant (RFC 3339).
    pub updated_since: Option<String>,
    /// Only devices with `change_seq` greater than this. Persist the last
    /// `change_seq` you processed and pass it here: unlike `updated_since` it
    /// is a reliable sync high-water mark that never skips late commits.
    pub since_seq: Option<i64>,
    /// Opaque cursor from a previous page; valid only with the same filters.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

/// The newest non-superseded agent of a device.
#[derive(Debug, Serialize, ToSchema)]
pub struct AgentBody {
    /// Agent id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Reported agent version.
    pub version: String,
    /// Agent status.
    pub status: String,
    /// Last time the agent was seen (RFC 3339).
    pub last_seen: Option<String>,
}

/// One device as listed.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceItem {
    /// Device id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Site.
    #[schema(value_type = String)]
    pub site_id: Uuid,
    /// Hostname.
    pub hostname: String,
    /// OS family.
    pub os_family: String,
    /// OS version, once inventoried.
    pub os_version: Option<String>,
    /// `active`, `pending_review`, `flagged`, `rejected`, `merged` or `archived`.
    pub status: String,
    /// Last change (RFC 3339).
    pub updated_at: String,
    /// Commit-safe change sequence; increases with every change to the device.
    pub change_seq: i64,
    /// When the device was marked offline (RFC 3339); null while online.
    pub offline_since: Option<String>,
    /// Newest non-superseded agent, if any.
    pub agent: Option<AgentBody>,
    /// Device of the same client this one may be a clone of.
    #[schema(value_type = Option<String>)]
    pub possible_clone_of: Option<Uuid>,
    /// Device this one was merged into (status `merged`).
    #[schema(value_type = Option<String>)]
    pub merged_into: Option<Uuid>,
}

/// A page of devices.
#[derive(Debug, Serialize, ToSchema)]
pub struct DevicePage {
    /// Devices ordered by `id`. With `since_seq` they are ordered by
    /// `(change_seq, id)` instead, and a change appears only once every
    /// transaction older than it has finished, so a sync never skips one.
    pub items: Vec<DeviceItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

/// A device with its inventory.
#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceDetailBody {
    /// The listed fields.
    #[serde(flatten)]
    pub device: DeviceItem,
    /// CPU model.
    pub cpu_model: Option<String>,
    /// CPU core count.
    pub cpu_cores: Option<i32>,
    /// RAM in bytes.
    pub ram_bytes: Option<i64>,
    /// Total disk in bytes.
    pub disk_total_bytes: Option<i64>,
    /// Free disk in bytes.
    pub disk_free_bytes: Option<i64>,
    /// Last boot (RFC 3339).
    pub last_boot: Option<String>,
    /// Volumes from the inventory document; empty when none were reported.
    #[schema(value_type = Vec<Object>)]
    pub volumes: Vec<Value>,
    /// Raw inventory document.
    #[schema(value_type = Option<Object>)]
    pub inventory: Option<Value>,
    /// When the inventory was last stored (RFC 3339).
    pub inventory_at: Option<String>,
    /// Creation time (RFC 3339).
    pub created_at: String,
}

fn agent_body(a: AgentSummary) -> AgentBody {
    AgentBody {
        id: a.id,
        version: a.version,
        status: a.status,
        last_seen: a.last_seen.map(|t| t.to_rfc3339()),
    }
}

fn item(r: DeviceRow) -> DeviceItem {
    DeviceItem {
        id: r.id,
        client_id: r.client_id,
        site_id: r.site_id,
        hostname: r.hostname,
        os_family: r.os_family,
        os_version: r.os_version,
        status: r.status,
        updated_at: r.updated_at.to_rfc3339(),
        change_seq: r.change_seq,
        offline_since: r.offline_since.map(|t| t.to_rfc3339()),
        agent: r.agent.map(agent_body),
        possible_clone_of: r.possible_clone_of,
        merged_into: r.merged_into,
    }
}

/// Digest of the canonical filter values a cursor is bound to.
fn filter_tag(f: &DeviceFilter) -> [u8; 32] {
    let mut h = Sha256::new();
    for part in [
        f.client_id.map(|v| v.to_string()),
        f.site_id.map(|v| v.to_string()),
        f.status.clone(),
        f.updated_since.map(|t| t.timestamp_micros().to_string()),
        f.since_seq.map(|v| v.to_string()),
    ] {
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

/// List devices visible to the caller, by id; with `since_seq`, oldest change
/// first (by `change_seq`).
#[utoipa::path(
    get,
    path = "/api/v1/devices",
    params(DeviceQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of devices", body = DevicePage),
        (status = 400, description = "Invalid filter, limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody)
    )
)]
pub async fn list_devices(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<DeviceQuery>,
) -> Result<Json<DevicePage>, ApiError> {
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(ApiError::BadRequest("limit must be 1..200".into()));
    }
    if q.status.as_deref().is_some_and(|s| {
        ![
            "active",
            "pending_review",
            "flagged",
            "rejected",
            "merged",
            "archived",
        ]
        .contains(&s)
    }) {
        return Err(ApiError::BadRequest(
            "status must be active, pending_review, flagged, rejected, merged or archived".into(),
        ));
    }
    let updated_since = q
        .updated_since
        .as_deref()
        .map(|s| {
            DateTime::parse_from_rfc3339(s)
                .map(|t| t.with_timezone(&Utc))
                .map_err(|_| ApiError::BadRequest("updated_since must be RFC 3339".into()))
        })
        .transpose()?;
    let mut f = DeviceFilter {
        client_id: q.client_id,
        site_id: q.site_id,
        status: q.status,
        updated_since,
        since_seq: q.since_seq,
        after: None,
        limit: limit + 1,
    };
    let tag = filter_tag(&f);
    if let Some(c) = q.cursor.as_deref() {
        f.after = Some(cursor::decode_seq(c, &tag)?);
    }

    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let mut rows = devices::list_devices(&mut tx, &f).await?;
    drop(tx);

    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let next_cursor = match rows.last() {
        Some(last) if more => Some(cursor::encode_seq(last.change_seq, last.id, &tag)),
        _ => None,
    };
    Ok(Json(DevicePage {
        items: rows.into_iter().map(item).collect(),
        next_cursor,
    }))
}

/// One device with its inventory.
#[utoipa::path(
    get,
    path = "/api/v1/devices/{device_id}",
    params(("device_id" = String, Path, description = "Device id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The device", body = DeviceDetailBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody),
        (status = 404, description = "Unknown device or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn get_device(
    State(state): State<AppState>,
    caller: Caller,
    Path(device_id): Path<Uuid>,
) -> Result<Json<DeviceDetailBody>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let d = devices::device_detail(&mut tx, device_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("unknown device".into()))?;
    drop(tx);

    let volumes = d
        .inventory
        .as_ref()
        .and_then(|i| i.get("volumes"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(Json(DeviceDetailBody {
        device: item(d.row),
        cpu_model: d.cpu_model,
        cpu_cores: d.cpu_cores,
        ram_bytes: d.ram_bytes,
        disk_total_bytes: d.disk_total_bytes,
        disk_free_bytes: d.disk_free_bytes,
        last_boot: d.last_boot.map(|t| t.to_rfc3339()),
        volumes,
        inventory: d.inventory,
        inventory_at: d.inventory_at.map(|t| t.to_rfc3339()),
        created_at: d.created_at.to_rfc3339(),
    }))
}
