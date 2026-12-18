//! The scoped caller: one server-side rule that maps a verified token to the
//! row level security scope its queries run under. Admin sees everything,
//! a Technician sees assigned clients, an Integration app sees an explicit
//! list of active clients linked to the PSA (`psa_company_id` set; never the
//! service bypass).

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use rmm_db::repo::Tx;
use rmm_db::scope::{Scope, begin_scoped};
use sqlx::Row;
use sqlx::types::Uuid;

use crate::ApiError;
use crate::auth::{CallerKind, Claims, ROLE_ADMIN, ROLE_TECHNICIAN, bearer};
use crate::state::AppState;

/// An authenticated caller with its resolved data scope.
#[derive(Debug, Clone)]
pub struct Caller {
    /// Verified token claims.
    pub claims: Claims,
    /// User or application token.
    pub kind: CallerKind,
    /// Row level security scope for this caller's queries.
    pub scope: Scope,
    /// Allowlisted PSA application id when a user token was minted on behalf
    /// of a technician by that application (OBO), else `None`.
    pub via: Option<String>,
}

/// Clients assigned to technician `tech` (same table as the signed techlist).
/// Disabled clients are included on purpose: assignment, not client status,
/// is the technician rule (the shell grant checks agent status instead).
pub async fn technician_clients(tx: &mut Tx<'_>, tech: &str) -> Result<Vec<Uuid>, ApiError> {
    let rows = sqlx::query("select client_id from msp.technician_client where tech_id = $1")
        .bind(tech)
        .fetch_all(&mut **tx)
        .await?;
    rows.iter()
        .map(|r| r.try_get("client_id").map_err(ApiError::from))
        .collect()
}

/// Resolve the scope of a verified caller (403 when no role grants one).
pub async fn scope_for(
    state: &AppState,
    claims: &Claims,
    kind: CallerKind,
) -> Result<Scope, ApiError> {
    match kind {
        CallerKind::User if claims.has_role(ROLE_ADMIN) => Ok(Scope::Service("admin")),
        CallerKind::User if claims.has_role(ROLE_TECHNICIAN) => {
            let tech = claims.tech_id()?;
            let mut tx = begin_scoped(
                &state.pool,
                &Scope::Service("caller-scope"),
                &claims.actor(),
            )
            .await?;
            Ok(Scope::Clients(technician_clients(&mut tx, tech).await?))
        }
        CallerKind::App => {
            let mut tx = begin_scoped(
                &state.pool,
                &Scope::Service("caller-scope"),
                &claims.actor(),
            )
            .await?;
            let ids = sqlx::query_scalar::<_, Uuid>(
                "select id from tenant.client
                 where status = 'active' and psa_company_id is not null order by id",
            )
            .fetch_all(&mut *tx)
            .await?;
            Ok(Scope::Clients(ids))
        }
        CallerKind::User => Err(ApiError::Forbidden),
    }
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts).ok_or(ApiError::Unauthorized)?;
        let v = state.authenticator.verify_full(token).await?;
        let scope = scope_for(state, &v.claims, v.kind).await?;
        let via = (v.kind == CallerKind::User && state.authenticator.is_integration_app(&v.azp))
            .then_some(v.azp);
        Ok(Self {
            claims: v.claims,
            kind: v.kind,
            scope,
            via,
        })
    }
}
