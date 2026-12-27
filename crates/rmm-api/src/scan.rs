//! On-demand scans: a signed `Collect` command (inventory, or missing updates)
//! published to the device's active agent. No definition is involved, so no action run
//! is recorded; the audit row carries the command id.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_nats::jetstream;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rmm_db::devices;
use rmm_db::patch_run;
use rmm_db::repo;
use rmm_db::scope::{Scope, begin_scoped};
use rmm_proto::patch::{COLLECT_UPDATES, COLLECT_UPDATES_WINGET};
use rmm_trust::docs::CommandBody;
use sqlx::types::Uuid;

use crate::actions::{
    ActorInfo, IssueResponse, Issued, command_key, ensure_agent_consumer, new_command,
    publish_command, sign_command,
};
use crate::auth::{CallerKind, ROLE_ADMIN, ROLE_TECHNICIAN};
use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

/// Minimum spacing of scans of one device.
const SCAN_INTERVAL: Duration = Duration::from_secs(60);

// shortcut: per-process limiter, so N replicas allow N times the rate; move to
// a shared store if the API is ever scaled out behind a balancer.
static LAST_SCAN: OnceLock<Mutex<HashMap<Slot, Instant>>> = OnceLock::new();

type Slot = (Uuid, Scan);

/// What a device is asked to collect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scan {
    /// Hardware and OS inventory.
    Inventory,
    /// Missing updates.
    Updates,
}

impl Scan {
    /// The `Collect` kind agents know it by.
    fn kind(self) -> &'static str {
        match self {
            Self::Inventory => "inventory",
            Self::Updates => COLLECT_UPDATES,
        }
    }

    /// The audit action.
    pub(crate) fn action(self) -> &'static str {
        match self {
            Self::Inventory => "inventory.scan",
            Self::Updates => "updates.scan",
        }
    }
}

/// Claim the device's slot for a scan, or return the seconds until it frees up.
fn claim_slot(slot: Slot, now: Instant) -> Result<(), u64> {
    let mut map = LAST_SCAN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    map.retain(|_, t| now.saturating_duration_since(*t) < SCAN_INTERVAL);
    if let Some(t) = map.get(&slot) {
        let wait = SCAN_INTERVAL.saturating_sub(now.saturating_duration_since(*t));
        return Err(wait.as_secs_f64().ceil() as u64);
    }
    map.insert(slot, now);
    Ok(())
}

fn release_slot(slot: Slot) {
    if let Some(m) = LAST_SCAN.get() {
        m.lock().unwrap_or_else(|e| e.into_inner()).remove(&slot);
    }
}

/// Sign and publish the `Collect` command of `scan` for the device's active agent and
/// audit it. `Ok(Err(secs))` means the device was scanned less than a minute
/// ago. Without a NATS client the publish step is skipped.
pub async fn issue_scan(
    state: &AppState,
    scope: &Scope,
    actor: &str,
    info: ActorInfo<'_>,
    device_id: Uuid,
    scan: Scan,
) -> Result<Result<Issued, u64>, ApiError> {
    command_key(state)?;
    let mut tx = begin_scoped(&state.pool, scope, actor).await?;
    let device = devices::device_detail(&mut tx, device_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("unknown device".into()))?
        .row;
    let client_status: Option<String> =
        sqlx::query_scalar("select status from tenant.client where id = $1")
            .bind(device.client_id)
            .fetch_optional(&mut *tx)
            .await?;
    if client_status.as_deref() == Some("disabled") {
        return Err(ApiError::Conflict("client is disabled".into()));
    }
    let agent_id = match device.agent {
        Some(a) if a.status == "active" => a.id,
        _ => return Err(ApiError::Conflict("device has no active agent".into())),
    };
    if let Err(retry) = claim_slot((device_id, scan), Instant::now()) {
        return Ok(Err(retry));
    }
    let kind = if scan == Scan::Updates && patch_run::winget_enabled(&mut tx, device_id).await? {
        COLLECT_UPDATES_WINGET
    } else {
        scan.kind()
    };
    let result = publish_scan(
        state,
        &mut tx,
        actor,
        device.client_id,
        agent_id,
        info,
        device_id,
        scan.action(),
        kind,
    )
    .await;
    match result {
        Ok(issued) => {
            if let Err(e) = tx.commit().await {
                release_slot((device_id, scan));
                return Err(e.into());
            }
            Ok(Ok(issued))
        }
        Err(e) => {
            release_slot((device_id, scan));
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn publish_scan(
    state: &AppState,
    tx: &mut repo::Tx<'_>,
    actor: &str,
    client_id: Uuid,
    agent_id: Uuid,
    info: ActorInfo<'_>,
    device_id: Uuid,
    action: &str,
    kind: &str,
) -> Result<Issued, ApiError> {
    let key = command_key(state)?;
    let (cmd_id, cmd) = new_command(
        agent_id,
        client_id,
        [0; 32],
        CommandBody::Collect { kind: kind.into() },
    )?;
    let command = sign_command(key, &cmd)?;
    repo::insert_audit(
        tx,
        actor,
        action,
        Some(client_id),
        &format!("device:{device_id}"),
        &serde_json::json!({
            "cmd_id": cmd_id,
            "agent_id": agent_id,
            "tech_oid": info.oid,
            "tech_name": info.name,
            "via": info.via,
        }),
    )
    .await?;
    // A superseded agent just never consumes the command, which expires.
    if let Some(client) = &state.nats {
        let js = jetstream::new(client.clone());
        ensure_agent_consumer(&js, agent_id).await.map_err(|err| {
            tracing::error!(%err, %agent_id, "cannot ensure the agent command consumer");
            ApiError::Unavailable("command stream is unavailable".into())
        })?;
        publish_command(&js, agent_id, cmd_id, &command).await?;
    } else {
        tracing::warn!("no NATS client configured; command signed but not published");
    }
    Ok(Issued { cmd_id, command })
}

/// Ask the device's agent for a fresh inventory.
#[utoipa::path(
    post,
    path = "/api/v1/devices/{device_id}/inventory-scan",
    params(("device_id" = String, Path, description = "Device id")),
    security(("bearer" = [])),
    responses(
        (status = 202, description = "Scan command signed and published; at most one per device per 60 s", body = IssueResponse),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin/RMM.Technician", body = ErrorBody),
        (status = 404, description = "Unknown device or outside the caller's client scope", body = ErrorBody),
        (status = 409, description = "No active agent, or the client is disabled", body = ErrorBody),
        (status = 429, description = "Device scanned less than 60 s ago; see Retry-After", body = ErrorBody),
        (status = 503, description = "Command key missing or command not published", body = ErrorBody)
    )
)]
pub async fn inventory_scan(
    State(state): State<AppState>,
    caller: Caller,
    Path(device_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    scan_response(&state, &caller, device_id, Scan::Inventory).await
}

/// Ask the device's agent for a fresh scan for missing updates.
#[utoipa::path(
    post,
    path = "/api/v1/devices/{device_id}/update-scan",
    params(("device_id" = String, Path, description = "Device id")),
    security(("bearer" = [])),
    responses(
        (status = 202, description = "Scan command signed and published; at most one per device per 60 s. The result arrives minutes later", body = IssueResponse),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin/RMM.Technician", body = ErrorBody),
        (status = 404, description = "Unknown device or outside the caller's client scope", body = ErrorBody),
        (status = 409, description = "No active agent, or the client is disabled", body = ErrorBody),
        (status = 429, description = "Device scanned less than 60 s ago; see Retry-After", body = ErrorBody),
        (status = 503, description = "Command key missing or command not published", body = ErrorBody)
    )
)]
pub async fn update_scan(
    State(state): State<AppState>,
    caller: Caller,
    Path(device_id): Path<Uuid>,
) -> Result<Response, ApiError> {
    scan_response(&state, &caller, device_id, Scan::Updates).await
}

async fn scan_response(
    state: &AppState,
    caller: &Caller,
    device_id: Uuid,
    scan: Scan,
) -> Result<Response, ApiError> {
    let claims = &caller.claims;
    if caller.kind != CallerKind::User
        || !(claims.has_role(ROLE_ADMIN) || claims.has_role(ROLE_TECHNICIAN))
    {
        return Err(ApiError::Forbidden);
    }
    let info = ActorInfo {
        oid: claims.identity(),
        name: &claims.name,
        via: caller.via.as_deref(),
        bulk_id: None,
    };
    match issue_scan(state, &caller.scope, &claims.actor(), info, device_id, scan).await? {
        Ok(issued) => Ok((
            StatusCode::ACCEPTED,
            Json(IssueResponse {
                cmd_id: issued.cmd_id,
            }),
        )
            .into_response()),
        Err(retry) => {
            let mut res = ApiError::TooManyRequests.into_response();
            res.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(retry));
            Ok(res)
        }
    }
}
