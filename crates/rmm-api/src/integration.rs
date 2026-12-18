//! PSA-facing routes: idempotent client and site upsert keyed by the PSA's own
//! ids, and client offboarding. Integration app tokens only.
//!
//! Ids are resolved with a short service-scoped lookup; the writes then run
//! under `Scope::Clients([client_id])`.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::header::ETAG;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use rmm_db::psa::{self, ClientRow, SiteRow, Upsert};
use rmm_db::repo;
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::shell;
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use utoipa::ToSchema;

use crate::admin::{kick_response, publish_kicks};
use crate::auth::{Integration, RequireRole};
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

/// Body of a client upsert.
#[derive(Debug, Deserialize, ToSchema)]
pub struct ClientBody {
    /// Display name (1..=200 characters).
    pub name: String,
    /// `active` (default for a new client) or `disabled`; omitted keeps the stored value.
    pub status: Option<String>,
}

/// Body of a site upsert.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SiteBody {
    /// Display name (1..=200 characters).
    pub name: String,
    /// IANA timezone (at most 64 characters); defaults to `UTC` for a new site.
    pub timezone: Option<String>,
}

/// A client as stored.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClientResponse {
    /// Client id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// PSA company id.
    pub psa_company_id: Option<String>,
    /// Display name.
    pub name: String,
    /// `active` or `disabled`.
    pub status: String,
    /// Version, also the ETag.
    pub version: i64,
    /// Last change (RFC 3339).
    pub updated_at: String,
}

/// A site as stored.
#[derive(Debug, Serialize, ToSchema)]
pub struct SiteResponse {
    /// Site id.
    #[schema(value_type = String)]
    pub id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// PSA site id.
    pub psa_site_id: Option<String>,
    /// Display name.
    pub name: String,
    /// IANA timezone.
    pub timezone: String,
    /// Version, also the ETag.
    pub version: i64,
    /// Last change (RFC 3339).
    pub updated_at: String,
}

/// Result of an offboard.
#[derive(Debug, Serialize, ToSchema)]
pub struct OffboardResponse {
    /// Client id.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Agents revoked by this call (empty when repeated).
    #[schema(value_type = Vec<String>)]
    pub revoked_agents: Vec<Uuid>,
}

impl From<ClientRow> for ClientResponse {
    fn from(r: ClientRow) -> Self {
        Self {
            id: r.id,
            psa_company_id: r.psa_company_id,
            name: r.name,
            status: r.status,
            version: r.version,
            updated_at: r.updated_at.to_rfc3339(),
        }
    }
}

impl From<SiteRow> for SiteResponse {
    fn from(r: SiteRow) -> Self {
        Self {
            id: r.id,
            client_id: r.client_id,
            psa_site_id: r.psa_site_id,
            name: r.name,
            timezone: r.timezone,
            version: r.version,
            updated_at: r.updated_at.to_rfc3339(),
        }
    }
}

fn check_id(id: &str, what: &str) -> Result<(), ApiError> {
    let ok = (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(ApiError::BadRequest(format!(
            "{what} must be 1..128 characters of A-Z a-z 0-9 . _ : -"
        )))
    }
}

fn check_name(name: &str) -> Result<(), ApiError> {
    if (1..=200).contains(&name.chars().count()) {
        Ok(())
    } else {
        Err(ApiError::BadRequest(
            "name must be 1..200 characters".into(),
        ))
    }
}

/// Optional `If-Match: "<version>"`.
fn if_match(headers: &HeaderMap) -> Result<Option<i64>, ApiError> {
    let Some(v) = headers.get("if-match") else {
        return Ok(None);
    };
    v.to_str()
        .ok()
        .and_then(|s| s.strip_prefix('"')?.strip_suffix('"')?.parse().ok())
        .map(Some)
        .ok_or_else(|| ApiError::BadRequest("If-Match must be a quoted version".into()))
}

/// Response with an ETag carrying the row version.
fn versioned<T: Serialize>(status: StatusCode, version: i64, body: T) -> Response {
    let mut res = (status, Json(body)).into_response();
    if let Ok(v) = HeaderValue::from_str(&format!("\"{version}\"")) {
        res.headers_mut().insert(ETAG, v);
    }
    res
}

fn mismatch(current: i64) -> ApiError {
    ApiError::PreconditionFailed(format!("stored version is {current}"))
}

/// Create or update a client by its PSA company id.
#[utoipa::path(
    put,
    path = "/api/v1/integration/clients/{psa_company_id}",
    params(
        ("psa_company_id" = String, Path, description = "PSA company id"),
        ("If-Match" = Option<String>, Header, description = "Expected version, quoted")
    ),
    request_body = ClientBody,
    security(("bearer" = [])),
    responses(
        (status = 201, description = "Client created", body = ClientResponse),
        (status = 200, description = "Client updated or unchanged", body = ClientResponse),
        (status = 400, description = "Invalid request", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Integration app token", body = ErrorBody),
        (status = 412, description = "If-Match does not match the stored version", body = ErrorBody)
    )
)]
pub async fn put_client(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Integration>,
    Path(psa_company_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ClientBody>,
) -> Result<Response, ApiError> {
    check_id(&psa_company_id, "psa_company_id")?;
    check_name(&body.name)?;
    if body
        .status
        .as_deref()
        .is_some_and(|s| s != "active" && s != "disabled")
    {
        return Err(ApiError::BadRequest(
            "status must be active or disabled".into(),
        ));
    }
    let expected = if_match(&headers)?;
    let actor = claims.actor();

    let mut lookup =
        begin_scoped(&state.pool, &Scope::Service("integration-lookup"), &actor).await?;
    let existing = psa::client_id_by_psa(&mut lookup, &psa_company_id).await?;
    drop(lookup);
    // shortcut: a concurrent first PUT of the same id loses the race with a 500, retry succeeds.
    let id = existing.unwrap_or_else(Uuid::new_v4);

    let mut tx = begin_scoped(&state.pool, &Scope::Clients(vec![id]), &actor).await?;
    let out = psa::upsert_client(
        &mut tx,
        id,
        &psa_company_id,
        &body.name,
        body.status.as_deref(),
        expected,
    )
    .await?;
    let (code, row, changed) = match out {
        Upsert::VersionMismatch { current } => return Err(mismatch(current)),
        Upsert::Unchanged(r) => (StatusCode::OK, r, false),
        Upsert::Created(r) => (StatusCode::CREATED, r, true),
        Upsert::Updated(r) => (StatusCode::OK, r, true),
    };
    if changed {
        repo::insert_audit(
            &mut tx,
            &actor,
            "client.upsert",
            Some(row.id),
            &format!("client:{psa_company_id}"),
            &serde_json::json!({"name": row.name, "status": row.status, "version": row.version}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(versioned(code, row.version, ClientResponse::from(row)))
}

/// Create or update a site of a client, by the PSA site id.
#[utoipa::path(
    put,
    path = "/api/v1/integration/clients/{psa_company_id}/sites/{psa_site_id}",
    params(
        ("psa_company_id" = String, Path, description = "PSA company id"),
        ("psa_site_id" = String, Path, description = "PSA site id"),
        ("If-Match" = Option<String>, Header, description = "Expected version, quoted")
    ),
    request_body = SiteBody,
    security(("bearer" = [])),
    responses(
        (status = 201, description = "Site created", body = SiteResponse),
        (status = 200, description = "Site updated or unchanged", body = SiteResponse),
        (status = 400, description = "Invalid request", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Integration app token", body = ErrorBody),
        (status = 404, description = "Unknown client", body = ErrorBody),
        (status = 409, description = "Site id belongs to another client", body = ErrorBody),
        (status = 412, description = "If-Match does not match the stored version", body = ErrorBody)
    )
)]
pub async fn put_site(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Integration>,
    Path((psa_company_id, psa_site_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<SiteBody>,
) -> Result<Response, ApiError> {
    check_id(&psa_company_id, "psa_company_id")?;
    check_id(&psa_site_id, "psa_site_id")?;
    check_name(&body.name)?;
    if body
        .timezone
        .as_deref()
        .is_some_and(|t| t.is_empty() || t.len() > 64)
    {
        return Err(ApiError::BadRequest(
            "timezone must be 1..64 characters".into(),
        ));
    }
    let expected = if_match(&headers)?;
    let actor = claims.actor();

    let mut lookup =
        begin_scoped(&state.pool, &Scope::Service("integration-lookup"), &actor).await?;
    let client_id = psa::client_id_by_psa(&mut lookup, &psa_company_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("unknown client".into()))?;
    let owner = psa::site_owner_by_psa(&mut lookup, &psa_site_id).await?;
    drop(lookup);
    if owner.is_some_and(|(_, c)| c != client_id) {
        return Err(ApiError::Conflict(
            "site id belongs to another client".into(),
        ));
    }

    let mut tx = begin_scoped(&state.pool, &Scope::Clients(vec![client_id]), &actor).await?;
    let out = psa::upsert_site(
        &mut tx,
        client_id,
        Uuid::new_v4(),
        &psa_site_id,
        &body.name,
        body.timezone.as_deref(),
        expected,
    )
    .await?;
    let (code, row, changed) = match out {
        Upsert::VersionMismatch { current } => return Err(mismatch(current)),
        Upsert::Unchanged(r) => (StatusCode::OK, r, false),
        Upsert::Created(r) => (StatusCode::CREATED, r, true),
        Upsert::Updated(r) => (StatusCode::OK, r, true),
    };
    if changed {
        repo::insert_audit(
            &mut tx,
            &actor,
            "site.upsert",
            Some(client_id),
            &format!("site:{psa_site_id}"),
            &serde_json::json!({"name": row.name, "timezone": row.timezone, "version": row.version}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(versioned(code, row.version, SiteResponse::from(row)))
}

/// Disable a client and revoke its agents. Nothing is deleted; repeating is allowed.
#[utoipa::path(
    post,
    path = "/api/v1/integration/clients/{psa_company_id}/offboard",
    params(("psa_company_id" = String, Path, description = "PSA company id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Client disabled and agents revoked", body = OffboardResponse),
        (status = 400, description = "Invalid request", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Integration app token", body = ErrorBody),
        (status = 404, description = "Unknown client", body = ErrorBody),
        (status = 503, description = "Offboarded but the kick was not published; retry", body = ErrorBody)
    )
)]
pub async fn offboard_client(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Integration>,
    Path(psa_company_id): Path<String>,
) -> Result<Response, ApiError> {
    check_id(&psa_company_id, "psa_company_id")?;
    let actor = claims.actor();

    let mut lookup =
        begin_scoped(&state.pool, &Scope::Service("integration-lookup"), &actor).await?;
    let client_id = psa::client_id_by_psa(&mut lookup, &psa_company_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("unknown client".into()))?;
    drop(lookup);

    let mut tx = begin_scoped(&state.pool, &Scope::Clients(vec![client_id]), &actor).await?;
    let revoked = psa::offboard_client(&mut tx, client_id).await?;
    let ids: Vec<Uuid> = revoked.iter().map(|a| a.id).collect();
    repo::insert_audit(
        &mut tx,
        &actor,
        "client.offboard",
        Some(client_id),
        &format!("client:{psa_company_id}"),
        &serde_json::json!({"revoked_agents": ids}),
    )
    .await?;
    tx.commit().await?;

    if !publish_kicks(&state, &revoked).await {
        return Ok(kick_response(false));
    }
    Ok(Json(OffboardResponse {
        client_id,
        revoked_agents: ids,
    })
    .into_response())
}

/// Body of a technician scoping request.
#[derive(Debug, Deserialize, ToSchema)]
pub struct TechnicianClientsBody {
    /// Display name; omitted keeps the stored one (empty for a new technician).
    pub display_name: Option<String>,
    /// PSA company ids the technician may act on; replaces the stored list.
    pub psa_company_ids: Vec<String>,
}

/// A technician's client list after the change.
#[derive(Debug, Serialize, ToSchema)]
pub struct TechnicianClientsResponse {
    /// Technician id.
    pub tech_id: String,
    /// PSA company ids now in the list, sorted.
    pub psa_company_ids: Vec<String>,
    /// Clients added by this call.
    pub added: u64,
    /// Clients removed by this call.
    pub removed: u64,
}

/// Replace the clients a technician may act on, by PSA company id.
#[utoipa::path(
    put,
    path = "/api/v1/integration/technicians/{tech_id}/clients",
    params(("tech_id" = String, Path, description = "Technician id (Entra oid)")),
    request_body = TechnicianClientsBody,
    security(("bearer" = [])),
    responses(
        (status = 200, description = "List replaced (or unchanged)", body = TechnicianClientsResponse),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Integration app token", body = ErrorBody),
        (status = 422, description = "Invalid tech_id, or PSA company ids unknown, unlinked or offboarded; nothing changed", body = ErrorBody)
    )
)]
pub async fn put_technician_clients(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Integration>,
    Path(tech_id): Path<String>,
    Json(body): Json<TechnicianClientsBody>,
) -> Result<Json<TechnicianClientsResponse>, ApiError> {
    if tech_id.is_empty()
        || tech_id.len() > 128
        || !tech_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(ApiError::Unprocessable(
            "tech_id must be 1..128 characters of A-Z a-z 0-9 . _ -".into(),
        ));
    }
    if body
        .display_name
        .as_deref()
        .is_some_and(|n| n.chars().count() > 200 || n.chars().any(char::is_control))
    {
        return Err(ApiError::Unprocessable(
            "display_name must be at most 200 characters without control characters".into(),
        ));
    }
    let wanted: std::collections::BTreeSet<String> = body.psa_company_ids.into_iter().collect();
    let wanted: Vec<String> = wanted.into_iter().collect();
    let actor = claims.actor();

    let mut tx = begin_scoped(
        &state.pool,
        &Scope::Service("integration-technicians"),
        &actor,
    )
    .await?;
    shell::lock_technician(&mut tx, &tech_id).await?;
    let found = shell::active_clients_by_psa(&mut tx, &wanted).await?;
    let bad: Vec<&String> = wanted
        .iter()
        .filter(|w| !found.iter().any(|(p, _)| p == *w))
        .collect();
    if !bad.is_empty() {
        return Err(ApiError::Unprocessable(format!(
            "unknown, unlinked or offboarded psa_company_ids: {}",
            bad.iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    let old_name = shell::technician_display_name(&mut tx, &tech_id).await?;
    match body.display_name.as_deref() {
        Some(n) => shell::upsert_technician(&mut tx, &tech_id, n).await?,
        None => shell::ensure_technician(&mut tx, &tech_id).await?,
    }
    let ids: Vec<Uuid> = found.iter().map(|(_, id)| *id).collect();
    let Some((added_ids, removed_ids)) =
        shell::set_technician_clients(&mut tx, &tech_id, &ids).await?
    else {
        return Err(ApiError::Unprocessable(
            "a client was offboarded or unlinked during the request; nothing changed".into(),
        ));
    };
    let added_psa = shell::psa_company_ids(&mut tx, &added_ids).await?;
    let removed_psa = shell::psa_company_ids(&mut tx, &removed_ids).await?;
    let mut detail = serde_json::json!({
        "tech_id": tech_id,
        "psa_company_ids": wanted,
        "added": added_psa.len(),
        "removed": removed_psa.len(),
        "added_ids": added_psa,
        "removed_ids": removed_psa,
    });
    if let Some(new) = body
        .display_name
        .as_deref()
        .filter(|n| old_name.as_deref() != Some(n))
    {
        detail["display_name_changed"] = true.into();
        detail["display_name_old"] = old_name.into();
        detail["display_name_new"] = new.into();
    }
    repo::insert_audit(
        &mut tx,
        &actor,
        "integration.technician_clients.set",
        None,
        &format!("technician:{tech_id}"),
        &detail,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(TechnicianClientsResponse {
        tech_id,
        psa_company_ids: wanted,
        added: added_psa.len() as u64,
        removed: removed_psa.len() as u64,
    }))
}
