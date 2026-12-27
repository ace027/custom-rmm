//! Read-only catalog listing for Admin, Technician and Integration callers.
//! Items carry display metadata and the parameter schema only: never the
//! envelope, signatures, payload bytes or uploader.

use axum::Json;
use axum::extract::{Query, State};
use rmm_db::scope::begin_scoped;
use rmm_recipe::definition::{Definition, ParamSpec, Platform};
use rmm_trust::envelope::Envelope;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use sqlx::types::chrono::{DateTime, Utc};
use utoipa::{IntoParams, ToSchema};

use crate::caller::Caller;
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

/// Most rows one listing returns (the catalog is small; no pagination).
const MAX_ROWS: i64 = 500;

/// Query of the catalog listing.
#[derive(Debug, Deserialize, IntoParams)]
pub struct CatalogQuery {
    /// Only definitions with exactly this action id (1..=128 of `[a-z0-9._-]`).
    pub id: Option<String>,
}

/// One catalog definition as listed.
#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogItem {
    /// Hex SHA-256 of the definition payload.
    pub content_id: String,
    /// Dotted action name.
    pub id: String,
    /// Definition version.
    pub version: u32,
    /// Human-readable title.
    pub title: String,
    /// What it does to a device, as signed: plain text that may hold line
    /// breaks. Null for an action signed without one.
    pub description: Option<String>,
    /// Capability group.
    pub capability: String,
    /// Whether rollback fully undoes the action.
    pub reversible: bool,
    /// Oldest agent version able to run it.
    pub min_agent_version: String,
    /// Platforms it runs on (`windows`, `linux`, `macos`), compared with a
    /// device's `os_family`. Empty means it was signed without a platform list
    /// and is not limited.
    #[schema(value_type = Vec<String>)]
    pub platforms: Vec<Platform>,
    /// Declared parameters.
    #[schema(value_type = Vec<Object>)]
    pub params: Vec<ParamSpec>,
    /// Upload time (RFC 3339).
    pub uploaded_at: String,
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// List catalog definitions, ordered by id then newest version first.
#[utoipa::path(
    get,
    path = "/api/v1/catalog",
    params(CatalogQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Catalog definitions", body = Vec<CatalogItem>),
        (status = 400, description = "Invalid id filter", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting catalog access", body = ErrorBody)
    )
)]
pub async fn list_catalog(
    State(state): State<AppState>,
    caller: Caller,
    Query(q): Query<CatalogQuery>,
) -> Result<Json<Vec<CatalogItem>>, ApiError> {
    if q.id.as_deref().is_some_and(|id| !valid_id(id)) {
        return Err(ApiError::BadRequest(
            "id must be 1..128 characters of a-z 0-9 . _ -".into(),
        ));
    }
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    let rows = sqlx::query(
        "select content_id, envelope, uploaded_at from msp.action_definition
         where ($1::text is null or id = $1) order by id asc, version desc limit $2",
    )
    .bind(q.id.as_deref())
    .bind(MAX_ROWS)
    .fetch_all(&mut *tx)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let content_id: Vec<u8> = row.try_get("content_id")?;
        let envelope: Vec<u8> = row.try_get("envelope")?;
        let uploaded_at: DateTime<Utc> = row.try_get("uploaded_at")?;
        // Trust was verified at upload; decode only, same as check_definition.
        let def = Envelope::from_bytes(&envelope)
            .map_err(|e| e.to_string())
            .and_then(|env| {
                Definition::from_envelope_payload(&env.payload.0).map_err(|e| e.to_string())
            });
        match def {
            Ok(d) => items.push(CatalogItem {
                content_id: data_encoding::HEXLOWER.encode(&content_id),
                id: d.id,
                version: d.version,
                title: d.title,
                description: Some(d.description).filter(|t| !t.is_empty()),
                capability: d.capability,
                reversible: d.reversible,
                min_agent_version: d.min_agent_version,
                platforms: d.platforms,
                params: d.params,
                uploaded_at: uploaded_at.to_rfc3339(),
            }),
            Err(err) => {
                tracing::warn!(%err, content_id = %data_encoding::HEXLOWER.encode(&content_id), "skipping undecodable catalog row")
            }
        }
    }
    Ok(Json(items))
}

#[cfg(test)]
mod tests {
    use super::valid_id;

    #[test]
    fn id_filter_validation() {
        assert!(valid_id("printing.spooler-restart"));
        assert!(valid_id(&"a".repeat(128)));
        assert!(!valid_id(""));
        assert!(!valid_id(&"a".repeat(129)));
        assert!(!valid_id("Upper"));
        assert!(!valid_id("a b"));
        assert!(!valid_id("a/b"));
    }
}
