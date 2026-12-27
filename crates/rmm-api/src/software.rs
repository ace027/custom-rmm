//! Read-only routes for the programs agents list. Every query runs under the
//! caller's scope.

use axum::Json;
use axum::extract::{Query, State};
use rmm_db::scope::begin_scoped;
use rmm_db::security::StatusFilter;
use rmm_db::software::{self, ProgramRow, StatusRow};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::Uuid;
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody, cursor};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

/// A program and the devices that have it.
#[derive(Debug, Serialize, ToSchema)]
pub struct SoftwareItem {
    /// Name as Windows shows it.
    pub name: String,
    /// Version as the program states it; null when it does not.
    pub version: Option<String>,
    /// Publisher as the program states it; null when it does not.
    pub publisher: Option<String>,
    /// Active devices of the client that have this name, version and publisher.
    #[schema(value_type = Vec<String>)]
    pub device_ids: Vec<Uuid>,
}

/// A page of programs.
#[derive(Debug, Serialize, ToSchema)]
pub struct SoftwarePage {
    /// Each different name, version and publisher once. The order is stable
    /// but not alphabetical.
    pub items: Vec<SoftwareItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

/// Query of the program list.
#[derive(Debug, Deserialize, IntoParams)]
pub struct SoftwareQuery {
    /// The client.
    #[param(value_type = String)]
    pub client_id: Uuid,
    /// Opaque cursor from a previous page; valid only with the same client.
    pub cursor: Option<String>,
    /// Page size, 1..=200 (default 50).
    pub limit: Option<i64>,
}

/// How recent and complete the program list of one device is.
#[derive(Debug, Serialize, ToSchema)]
pub struct SoftwareStatusItem {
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
    /// When the list was read (RFC 3339); null means never.
    pub checked_at: Option<String>,
    /// How many programs are listed; null when there is no list.
    pub programs: Option<i32>,
    /// Why the list could not be read.
    pub error: Option<String>,
    /// Some programs are missing from the list, so it cannot show that a
    /// program is absent. Null when it was never read.
    pub incomplete: Option<bool>,
}

/// A page of list states.
#[derive(Debug, Serialize, ToSchema)]
pub struct SoftwareStatusPage {
    /// Active Windows devices, ordered by id.
    pub items: Vec<SoftwareStatusItem>,
    /// Cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

/// Query of the list states.
#[derive(Debug, Deserialize, IntoParams)]
pub struct SoftwareStatusQuery {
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

fn page_size(limit: Option<i64>) -> Result<i64, ApiError> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if (1..=MAX_LIMIT).contains(&limit) {
        Ok(limit)
    } else {
        Err(ApiError::BadRequest("limit must be 1..200".into()))
    }
}

fn position(cursor: Option<&str>, tag: &[u8]) -> Result<Option<Uuid>, ApiError> {
    cursor
        .map(|c| cursor::decode_seq(c, tag).map(|(_, id)| id))
        .transpose()
}

/// Cut the extra row that shows that there is a next page.
fn next<T>(rows: &mut Vec<T>, limit: i64, tag: &[u8], id: impl Fn(&T) -> Uuid) -> Option<String> {
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    rows.last()
        .filter(|_| more)
        .map(|last| cursor::encode_seq(0, id(last), tag))
}

/// The programs installed on a client's active Windows devices. Devices
/// without a list are not in it: see `software-status`.
#[utoipa::path(
    get,
    path = "/api/v1/software",
    params(SoftwareQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of programs", body = SoftwarePage),
        (status = 400, description = "Invalid client, limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody)
    )
)]
pub async fn list_software(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<SoftwareQuery>,
) -> Result<Json<SoftwarePage>, ApiError> {
    let limit = page_size(q.limit)?;
    let tag: [u8; 32] = Sha256::digest(format!("software:{}", q.client_id)).into();
    let after = position(q.cursor.as_deref(), &tag)?;
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let mut rows = software::programs(&mut tx, q.client_id, after, limit + 1).await?;
    drop(tx);
    let next_cursor = next(&mut rows, limit, &tag, |r: &ProgramRow| r.id);
    Ok(Json(SoftwarePage {
        items: rows
            .into_iter()
            .map(|r| SoftwareItem {
                name: r.name,
                version: r.version,
                publisher: r.publisher,
                device_ids: r.device_ids,
            })
            .collect(),
        next_cursor,
    }))
}

/// Per active Windows device, whether its programs are known. Devices whose
/// agent never listed them have a null `checked_at`.
#[utoipa::path(
    get,
    path = "/api/v1/software-status",
    params(SoftwareStatusQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of devices", body = SoftwareStatusPage),
        (status = 400, description = "Invalid limit or cursor", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting device access", body = ErrorBody)
    )
)]
pub async fn software_status(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<SoftwareStatusQuery>,
) -> Result<Json<SoftwareStatusPage>, ApiError> {
    let limit = page_size(q.limit)?;
    let tag: [u8; 32] =
        Sha256::digest(format!("software-status:{:?}:{:?}", q.client_id, q.site_id)).into();
    let f = StatusFilter {
        client_id: q.client_id,
        site_id: q.site_id,
        after: position(q.cursor.as_deref(), &tag)?,
        limit: limit + 1,
    };
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let mut rows = software::status(&mut tx, &f).await?;
    drop(tx);
    let next_cursor = next(&mut rows, limit, &tag, |r: &StatusRow| r.device_id);
    Ok(Json(SoftwareStatusPage {
        items: rows
            .into_iter()
            .map(|r| SoftwareStatusItem {
                device_id: r.device_id,
                client_id: r.client_id,
                site_id: r.site_id,
                hostname: r.hostname,
                checked_at: r.checked_at.map(|t| t.to_rfc3339()),
                programs: r.programs,
                error: r.error,
                incomplete: r.incomplete,
            })
            .collect(),
        next_cursor,
    }))
}
