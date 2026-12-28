//! Fleet visibility for administrators: agents with their reported version and
//! rollout progress against the newest stored release.

use std::cmp::Ordering;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use rmm_db::fleet::{self, AgentFilter};
use rmm_db::rollout::{self, Change, Progress, STAGES};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::{releases, repo};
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

/// The stage a release has reached. It goes to a few PCs first, then to more,
/// then to all.
#[derive(Debug, Serialize, ToSchema)]
pub struct RolloutStage {
    /// Stage number, from 1.
    pub stage: usize,
    /// Number of stages.
    pub stages: usize,
    /// Percent of the active agents that this stage may reach.
    pub percent: i64,
    /// When this stage began (RFC 3339).
    pub started_at: String,
    /// Why the rollout is paused; null while it runs.
    pub paused_reason: Option<String>,
    /// Agents offered the release so far.
    pub offered: i64,
    /// Of those, agents that updated.
    pub updated: i64,
    /// Of those, agents that did not update in time.
    pub failed: i64,
}

impl From<Progress> for RolloutStage {
    fn from(p: Progress) -> Self {
        Self {
            stage: p.stage + 1,
            stages: STAGES.len(),
            percent: STAGES[p.stage],
            started_at: p.stage_started_at.to_rfc3339(),
            paused_reason: p.paused_reason,
            offered: p.offered,
            updated: p.updated,
            failed: p.failed,
        }
    }
}

/// What to do with the rollout of the newest release.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RolloutAction {
    /// Offer the release to nobody. Agents that have it keep it.
    Pause,
    /// Go on, and stop counting the agents that did not update so far.
    Resume,
    /// Skip the remaining stages.
    Everyone,
}

/// A change to the rollout of the newest release.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RolloutChange {
    /// What to do.
    pub action: RolloutAction,
}

/// Rollout progress of the newest release over active agents.
#[derive(Debug, Serialize, ToSchema)]
pub struct Rollout {
    /// Newest stored release; null when none is stored.
    pub latest_release: Option<LatestRelease>,
    /// Its stage; null when it goes to every agent without stages.
    pub stage: Option<RolloutStage>,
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
pub async fn get_rollout(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
) -> Result<Json<Rollout>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &Scope::Service("admin-fleet"), &claims.actor()).await?;
    let release = releases::latest(&mut tx).await?.release;
    let stage = match &release {
        Some((seq, _)) => rollout::progress(&mut tx, *seq, false).await?,
        None => None,
    };
    let counts = fleet::version_counts(&mut tx).await?;
    tx.commit().await?;

    let latest = release
        .map(|(seq, env)| {
            Ok::<_, ApiError>(LatestRelease {
                version: release_version(&env)?,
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
        stage: stage.map(Into::into),
        total_active,
        on_latest,
        behind,
        versions: counts
            .into_iter()
            .map(|(version, count)| VersionCount { version, count })
            .collect(),
    }))
}

/// Pause, resume or finish the rollout of the newest release.
#[utoipa::path(
    post,
    path = "/api/v1/admin/rollout",
    request_body = RolloutChange,
    security(("bearer" = [])),
    responses(
        (status = 204, description = "Changed"),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "No release with stages", body = ErrorBody)
    )
)]
pub async fn change_rollout(
    State(state): State<AppState>,
    RequireRole(claims, _): RequireRole<Admin>,
    Json(body): Json<RolloutChange>,
) -> Result<StatusCode, ApiError> {
    let (change, audit) = match body.action {
        RolloutAction::Pause => (Change::Pause, "rollout.pause"),
        RolloutAction::Resume => (Change::Resume, "rollout.resume"),
        RolloutAction::Everyone => (Change::Everyone, "rollout.everyone"),
    };
    let none = || ApiError::NotFound("no release with stages".into());
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &Scope::Service("admin-fleet"), &actor).await?;
    let (seq, _) = releases::latest(&mut tx).await?.release.ok_or_else(none)?;
    if !rollout::change(&mut tx, seq, change).await? {
        return Err(none());
    }
    repo::insert_audit(
        &mut tx,
        &actor,
        audit,
        None,
        &format!("release:{seq}"),
        &serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Version named in a stored release envelope. It was verified on upload, so
/// one that does not decode is a fault.
pub(crate) fn release_version(envelope: &[u8]) -> Result<String, ApiError> {
    let env = Envelope::from_bytes(envelope).map_err(ApiError::internal)?;
    let doc: ReleaseManifest = decode_doc(&env.payload.0).map_err(ApiError::internal)?;
    Ok(doc.version)
}

/// Whether an agent reporting `version` still needs `latest`. One whose
/// version cannot be read counts as older.
pub(crate) fn is_older(version: &str, latest: &str) -> bool {
    !matches!(
        precedence(version, latest),
        Some(Ordering::Equal | Ordering::Greater)
    )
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
