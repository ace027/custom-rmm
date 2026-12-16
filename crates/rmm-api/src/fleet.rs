//! Fleet visibility for administrators: agents with their reported version and
//! rollout progress against the newest stored release.

use std::cmp::Ordering;

use axum::Json;
use axum::extract::{Query, State};
use rmm_db::fleet::{self, AgentFilter};
use rmm_db::releases;
use rmm_db::scope::{Scope, begin_scoped};
use rmm_trust::docs::{ReleaseManifest, decode_doc, is_semver};
use rmm_trust::envelope::Envelope;
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
use utoipa::{IntoParams, ToSchema};

use crate::auth::{Admin, RequireRole};
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

const STATUSES: [&str; 4] = ["active", "superseded", "revoked", "suspect_clone"];

/// Filters and paging of the agent list.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AgentsQuery {
    /// Only agents of this client.
    #[param(value_type = Option<String>)]
    pub client_id: Option<Uuid>,
    /// Only agents reporting exactly this version.
    pub version: Option<String>,
    /// Only agents in this status (`active`, `superseded`, `revoked`, `suspect_clone`).
    pub status: Option<String>,
    /// Page size, 1..=500 (larger values are clamped); default 100.
    pub limit: Option<i64>,
    /// Rows to skip; default 0.
    pub offset: Option<i64>,
}

/// One agent and the version it last reported.
#[derive(Debug, Serialize, ToSchema)]
pub struct AgentRow {
    /// Agent id.
    #[schema(value_type = String)]
    pub agent_id: Uuid,
    /// Owning client.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Device the agent runs on.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Device hostname.
    pub hostname: Option<String>,
    /// Agent status.
    pub status: String,
    /// Last reported agent version.
    pub version: String,
    /// When the version was last reported (RFC 3339).
    pub version_reported_at: Option<String>,
    /// Last time the agent was seen (RFC 3339).
    pub last_seen: Option<String>,
}

/// A page of agents.
#[derive(Debug, Serialize, ToSchema)]
pub struct AgentList {
    /// The page.
    pub agents: Vec<AgentRow>,
    /// Agents matching the filters, ignoring paging.
    pub total: i64,
}

/// Newest stored release.
#[derive(Debug, Serialize, ToSchema)]
pub struct LatestRelease {
    /// Semantic version.
    pub version: String,
    /// Release sequence number.
    pub seq: i64,
}

/// Active agents on one version.
#[derive(Debug, Serialize, ToSchema)]
pub struct VersionCount {
    /// Reported version.
    pub version: String,
    /// Active agents reporting it.
    pub count: i64,
}

/// Rollout progress of the newest release over active agents.
#[derive(Debug, Serialize, ToSchema)]
pub struct Rollout {
    /// Newest stored release; null when none is stored.
    pub latest_release: Option<LatestRelease>,
    /// Active agents. Agents on a version ahead of the latest release are in
    /// neither `on_latest` nor `behind`.
    pub total_active: i64,
    /// Active agents on the latest release's version.
    pub on_latest: i64,
    /// Active agents on a lower version (or one that is not a semantic version).
    pub behind: i64,
    /// Active agents per reported version.
    pub versions: Vec<VersionCount>,
}

fn rfc3339(t: Option<DateTime<Utc>>) -> Option<String> {
    t.map(|t| t.to_rfc3339())
}

/// List agents with their reported versions.
#[utoipa::path(
    get,
    path = "/api/v1/admin/agents",
    params(AgentsQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "A page of agents", body = AgentList),
        (status = 400, description = "Unknown status", body = ErrorBody),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody)
    )
)]
pub async fn list_agents(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Query(q): Query<AgentsQuery>,
) -> Result<Json<AgentList>, ApiError> {
    if q.status.as_deref().is_some_and(|s| !STATUSES.contains(&s)) {
        return Err(ApiError::BadRequest("unknown status".into()));
    }
    let filter = AgentFilter {
        client_id: q.client_id,
        version: q.version,
        status: q.status,
        limit: q.limit,
        offset: q.offset,
    };
    let mut tx = begin_scoped(&state.pool, &Scope::Service("admin-fleet"), &claims.actor()).await?;
    let (rows, total) = fleet::list_agents(&mut tx, &filter).await?;
    tx.commit().await?;
    let agents = rows
        .into_iter()
        .map(|a| AgentRow {
            agent_id: a.agent_id,
            client_id: a.client_id,
            device_id: a.device_id,
            hostname: a.hostname,
            status: a.status,
            version: a.version,
            version_reported_at: rfc3339(a.version_reported_at),
            last_seen: rfc3339(a.last_seen),
        })
        .collect();
    Ok(Json(AgentList { agents, total }))
}

/// Rollout progress of the newest release.
#[utoipa::path(
    get,
    path = "/api/v1/admin/rollout",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Rollout progress", body = Rollout),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody)
    )
)]
pub async fn rollout(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
) -> Result<Json<Rollout>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &Scope::Service("admin-fleet"), &claims.actor()).await?;
    let release = releases::latest(&mut tx).await?.release;
    let counts = fleet::version_counts(&mut tx).await?;
    tx.commit().await?;

    // Stored releases were verified on upload; one that does not decode is a fault.
    let latest = release
        .map(|(seq, env)| {
            let env = Envelope::from_bytes(&env).map_err(ApiError::internal)?;
            let doc: ReleaseManifest = decode_doc(&env.payload.0).map_err(ApiError::internal)?;
            Ok::<_, ApiError>(LatestRelease {
                version: doc.version,
                seq,
            })
        })
        .transpose()?;

    let total_active = counts.iter().map(|(_, n)| n).sum();
    let (mut on_latest, mut behind) = (0, 0);
    if let Some(latest) = &latest {
        for (v, n) in &counts {
            match precedence(v, &latest.version) {
                Some(Ordering::Equal) => on_latest += n,
                Some(Ordering::Greater) => {}
                _ => behind += n,
            }
        }
    } else {
        behind = total_active;
    }
    Ok(Json(Rollout {
        latest_release: latest,
        total_active,
        on_latest,
        behind,
        versions: counts
            .into_iter()
            .map(|(version, count)| VersionCount { version, count })
            .collect(),
    }))
}

/// Semver 2.0.0 precedence of `a` against `b` (build metadata ignored);
/// `None` when either is not a semantic version.
fn precedence(a: &str, b: &str) -> Option<Ordering> {
    fn split(v: &str) -> Option<([u64; 3], Vec<&str>)> {
        if !is_semver(v) {
            return None;
        }
        let v = v.split('+').next()?;
        let (core, pre) = v.split_once('-').unwrap_or((v, ""));
        let mut nums = core.split('.').map(|p| p.parse::<u64>().ok());
        let core = [nums.next()??, nums.next()??, nums.next()??];
        Some((core, pre.split('.').filter(|p| !p.is_empty()).collect()))
    }
    fn ident(x: &str, y: &str) -> Ordering {
        let num = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        match (num(x), num(y)) {
            // No leading zeros, so longer is larger.
            (true, true) => (x.len(), x).cmp(&(y.len(), y)),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            _ => x.cmp(y),
        }
    }
    let ((ac, ap), (bc, bp)) = (split(a)?, split(b)?);
    Some(ac.cmp(&bc).then_with(|| {
        match (ap.is_empty(), bp.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => ap
                .iter()
                .zip(&bp)
                .map(|(x, y)| ident(x, y))
                .find(|o| o.is_ne())
                .unwrap_or_else(|| ap.len().cmp(&bp.len())),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_follows_semver() {
        use Ordering::*;
        for (a, b, want) in [
            ("0.1.0", "0.1.1", Some(Less)),
            ("0.10.0", "0.9.0", Some(Greater)),
            ("1.0.0", "1.0.0+build", Some(Equal)),
            ("1.0.0-rc.1", "1.0.0", Some(Less)),
            ("1.0.0-alpha", "1.0.0-alpha.1", Some(Less)),
            ("1.0.0-alpha.2", "1.0.0-alpha.10", Some(Less)),
            ("1.0.0-1", "1.0.0-a", Some(Less)),
            ("junk", "1.0.0", None),
            ("1.0.0", "1.0", None),
        ] {
            assert_eq!(precedence(a, b), want, "{a} vs {b}");
        }
    }
}
