//! Maintenance schedules and update decisions of a client.
//!
//! Nothing installs without both: a client starts with no schedule and no
//! decisions. Schedules are set by admins; admins and the client's technicians
//! decide about updates. Every change is audited.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use rmm_db::patch::{self, NewDecision, NewPolicy, PolicyRow};
use rmm_db::repo::{self, Tx};
use rmm_db::scope::begin_scoped;
use rmm_proto::patch::{Classification, Source, valid_key};
use serde::{Deserialize, Serialize};
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, NaiveTime, Utc};
use utoipa::{IntoParams, ToSchema};

use crate::auth::{CallerKind, ROLE_ADMIN, ROLE_TECHNICIAN};
use crate::caller::Caller;
use crate::patches::{require_client, rfc};
use crate::state::AppState;
use crate::{ApiError, ErrorBody, patch_scheduler};

/// Most updates one request decides about.
const MAX_DECISIONS: usize = 200;
/// Most apps approved by rule.
const MAX_AUTO_APPS: usize = 100;
/// Longest winget package id accepted.
const MAX_APP_ID: usize = 128;
/// Longest note in bytes.
const MAX_NOTE: usize = 500;
/// Longest deferral.
const MAX_DEFER: Duration = Duration::from_secs(366 * 24 * 3600);

/// What to do when an update needs a restart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RestartMode {
    /// Leave the device waiting for a restart.
    #[default]
    Never,
    /// Restart inside the window, after a warning to signed-in users.
    IfNeeded,
}

impl RestartMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::IfNeeded => "if_needed",
        }
    }
}

/// A maintenance schedule to store.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyBody {
    /// Site it is for. A site's schedule replaces the client's for its
    /// devices; leave it out for the client's own schedule.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// Install approved updates in the windows (default false).
    #[serde(default)]
    pub enabled: bool,
    /// Confirm that the schedule may install (default false). An enabled
    /// schedule installs nothing until then. Refused while `install_ready` is
    /// false and for a schedule that is not enabled. Later changes keep the
    /// confirmation; switching the schedule off or removing it ends it.
    #[serde(default)]
    pub confirm_install: bool,
    /// Weekdays a window starts on, 1 (Monday) to 7 (Sunday).
    pub days: Vec<i16>,
    /// Local start time, `HH:MM`.
    pub start_time: String,
    /// Length of a window, 30 to 720 minutes.
    pub duration_minutes: i32,
    /// IANA time zone, e.g. `America/New_York`.
    pub timezone: String,
    /// `never` (default) or `if_needed`.
    #[serde(default)]
    pub restart: RestartMode,
    /// Look for app updates with winget and install the approved ones
    /// (default false). Unproven: Microsoft does not support winget under the
    /// SYSTEM account the agent runs as. Without it, approved app updates are
    /// not installed.
    #[serde(default)]
    pub winget_enabled: bool,
    /// Windows updates of these classifications are approved by rule.
    #[serde(default)]
    pub auto_classifications: Vec<String>,
    /// Days after its release before the rule approves an update, 0 to 90
    /// (default 7).
    #[serde(default = "default_after_days")]
    pub auto_after_days: i32,
    /// Winget package ids whose new versions are all approved by rule, at once.
    #[serde(default)]
    pub auto_apps: Vec<String>,
}

fn default_after_days() -> i32 {
    7
}

/// A maintenance schedule.
#[derive(Debug, Serialize, ToSchema)]
pub struct PolicyItem {
    /// Site it is for; null for the client's own schedule.
    #[schema(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// Whether approved updates are installed in the windows, once confirmed.
    pub enabled: bool,
    /// The schedule is enabled but installs nothing until an admin saves it
    /// with `confirm_install`.
    pub needs_confirmation: bool,
    /// When an admin confirmed it (RFC 3339).
    pub install_confirmed_at: Option<String>,
    /// Who confirmed it.
    pub install_confirmed_by: Option<String>,
    /// Weekdays a window starts on, 1 (Monday) to 7 (Sunday).
    pub days: Vec<i16>,
    /// Local start time, `HH:MM`.
    pub start_time: String,
    /// Length of a window in minutes.
    pub duration_minutes: i32,
    /// IANA time zone.
    pub timezone: String,
    /// `never` or `if_needed`.
    pub restart: String,
    /// Whether app updates are looked for and installed with winget. Unproven:
    /// Microsoft does not support winget under the SYSTEM account the agent
    /// runs as.
    pub winget_enabled: bool,
    /// Windows classifications approved by rule.
    pub auto_classifications: Vec<String>,
    /// Days after its release before the rule approves an update.
    pub auto_after_days: i32,
    /// Winget package ids approved by rule.
    pub auto_apps: Vec<String>,
    /// Who changed it last.
    pub updated_by: String,
    /// When they did (RFC 3339).
    pub updated_at: String,
    /// Start of the open window, or of the next one (RFC 3339), even when the
    /// schedule is not enabled.
    pub window_starts_at: Option<String>,
    /// End of that window (RFC 3339).
    pub window_ends_at: Option<String>,
}

/// The schedules of a client.
#[derive(Debug, Serialize, ToSchema)]
pub struct PolicyList {
    /// The client's own schedule first, then those of its sites. Empty means
    /// nothing is ever installed.
    pub items: Vec<PolicyItem>,
    /// Whether this server can install updates at all.
    pub install_ready: bool,
    /// Why it cannot, e.g. the signed install action is missing.
    pub install_blocked: Option<String>,
}

async fn policy_list(
    state: &AppState,
    tx: &mut Tx<'_>,
    client_id: Uuid,
) -> Result<PolicyList, ApiError> {
    let rows = patch::policies(tx, client_id).await?;
    let install_blocked = patch_scheduler::blocked(state, tx).await?;
    Ok(PolicyList {
        items: rows.into_iter().map(policy_item).collect(),
        install_ready: install_blocked.is_none(),
        install_blocked,
    })
}

fn policy_item(r: PolicyRow) -> PolicyItem {
    PolicyItem {
        site_id: r.site_id,
        enabled: r.enabled,
        needs_confirmation: r.enabled && r.install_confirmed_at.is_none(),
        install_confirmed_at: r.install_confirmed_at.map(rfc),
        install_confirmed_by: r.install_confirmed_by,
        days: r.days,
        start_time: r.start_time,
        duration_minutes: r.duration_minutes,
        timezone: r.timezone,
        restart: r.restart,
        winget_enabled: r.winget_enabled,
        auto_classifications: r.auto_classifications,
        auto_after_days: r.auto_after_days,
        auto_apps: r.auto_apps,
        updated_by: r.updated_by,
        updated_at: rfc(r.updated_at),
        window_starts_at: r.window_starts_at.map(rfc),
        window_ends_at: r.window_ends_at.map(rfc),
    }
}

/// Which schedule of the client to remove.
#[derive(Debug, Deserialize, IntoParams)]
pub struct PolicyQuery {
    /// The site's schedule; leave it out for the client's own.
    #[param(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
}

/// One update.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateRef {
    /// `windows` or `winget`.
    pub source: String,
    /// Key within the source.
    pub key: String,
}

/// What to decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    /// Install it in the maintenance windows.
    Approved,
    /// Do not install it, whatever the rules say.
    Declined,
    /// Do not install it before `defer_until`; it is undecided after that.
    Deferred,
    /// Forget the decision.
    None,
}

/// Decide about updates of a client.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionRequest {
    /// 1 to 200 updates; all are decided or none.
    pub updates: Vec<UpdateRef>,
    /// The decision.
    pub decision: DecisionKind,
    /// End of the deferral (RFC 3339, at most a year ahead); required with
    /// `deferred` and refused otherwise.
    #[serde(default)]
    pub defer_until: Option<String>,
    /// Note shown with the decision, at most 500 bytes.
    #[serde(default)]
    pub note: Option<String>,
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, ApiError> {
    Err(ApiError::Unprocessable(msg.into()))
}

/// 403 unless the caller is a person holding one of `roles`.
fn require_user(caller: &Caller, roles: &[&str]) -> Result<(), ApiError> {
    if caller.kind == CallerKind::User && roles.iter().any(|r| caller.claims.has_role(r)) {
        Ok(())
    } else {
        Err(ApiError::Forbidden)
    }
}

/// Check and normalize a schedule; the time zone is checked by the database.
fn check_policy(b: &mut PolicyBody) -> Result<(), ApiError> {
    if b.confirm_install && !b.enabled {
        return invalid("confirm_install goes only with enabled");
    }
    b.days.sort_unstable();
    b.days.dedup();
    if b.days.is_empty() || b.days.iter().any(|d| !(1..=7).contains(d)) {
        return invalid("days must hold weekdays from 1 (Monday) to 7 (Sunday)");
    }
    if b.start_time.len() != 5 || NaiveTime::parse_from_str(&b.start_time, "%H:%M").is_err() {
        return invalid("start_time must be HH:MM");
    }
    if !(30..=720).contains(&b.duration_minutes) {
        return invalid("duration_minutes must be 30..720");
    }
    if !(0..=90).contains(&b.auto_after_days) {
        return invalid("auto_after_days must be 0..90");
    }
    b.auto_classifications.sort_unstable();
    b.auto_classifications.dedup();
    for c in &b.auto_classifications {
        if Classification::parse(c).is_none_or(|c| c == Classification::App) {
            return invalid("auto_classifications must name kinds of Windows updates");
        }
    }
    for a in &mut b.auto_apps {
        a.make_ascii_lowercase();
        if a.len() > MAX_APP_ID || !valid_key(Source::Winget, &format!("{a}@1")) {
            return invalid("auto_apps must hold winget package ids");
        }
    }
    b.auto_apps.sort_unstable();
    b.auto_apps.dedup();
    if b.auto_apps.len() > MAX_AUTO_APPS {
        return invalid(format!("auto_apps holds at most {MAX_AUTO_APPS} packages"));
    }
    Ok(())
}

/// The maintenance schedules of a client.
#[utoipa::path(
    get,
    path = "/api/v1/clients/{client_id}/patch-policies",
    params(("client_id" = String, Path, description = "Client id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The schedules", body = PolicyList),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Caller has no role granting access", body = ErrorBody),
        (status = 404, description = "Unknown client or outside the caller's clients", body = ErrorBody)
    )
)]
pub async fn list_policies(
    State(state): State<AppState>,
    caller: Caller,
    Path(client_id): Path<Uuid>,
) -> Result<Json<PolicyList>, ApiError> {
    let mut tx = begin_scoped(&state.pool, &caller.scope, &caller.claims.actor()).await?;
    require_client(&mut tx, client_id).await?;
    policy_list(&state, &mut tx, client_id).await.map(Json)
}

/// Create or replace the schedule of a client or of one site.
#[utoipa::path(
    put,
    path = "/api/v1/clients/{client_id}/patch-policies",
    params(("client_id" = String, Path, description = "Client id")),
    request_body = PolicyBody,
    security(("bearer" = [])),
    responses(
        (status = 200, description = "All schedules of the client", body = PolicyList),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown client", body = ErrorBody),
        (status = 422, description = "Invalid schedule, unknown site, or confirmed while nothing can be installed", body = ErrorBody)
    )
)]
pub async fn put_policy(
    State(state): State<AppState>,
    caller: Caller,
    Path(client_id): Path<Uuid>,
    Json(mut body): Json<PolicyBody>,
) -> Result<Json<PolicyList>, ApiError> {
    require_user(&caller, &[ROLE_ADMIN])?;
    check_policy(&mut body)?;
    let actor = caller.claims.actor();
    let mut tx = begin_scoped(&state.pool, &caller.scope, &actor).await?;
    require_client(&mut tx, client_id).await?;
    if let Some(site) = body.site_id {
        let ours: bool = sqlx::query_scalar(
            "select exists(select 1 from tenant.site where id = $1 and client_id = $2)",
        )
        .bind(site)
        .bind(client_id)
        .fetch_one(&mut *tx)
        .await?;
        if !ours {
            return invalid("unknown site");
        }
    }
    let plain = body.timezone.bytes().all(|b| b.is_ascii_graphic());
    if !plain || !patch::timezone_exists(&mut tx, &body.timezone).await? {
        return invalid("timezone must be an IANA time zone name");
    }
    if body.confirm_install
        && let Some(why) = patch_scheduler::blocked(&state, &mut tx).await?
    {
        return invalid(format!("nothing can be installed yet: {why}"));
    }
    let new = NewPolicy {
        site_id: body.site_id,
        enabled: body.enabled,
        confirm_install: body.confirm_install,
        days: &body.days,
        start_time: &body.start_time,
        duration_minutes: body.duration_minutes,
        timezone: &body.timezone,
        restart: body.restart.as_str(),
        winget_enabled: body.winget_enabled,
        auto_classifications: &body.auto_classifications,
        auto_after_days: body.auto_after_days,
        auto_apps: &body.auto_apps,
    };
    patch::put_policy(&mut tx, client_id, &new, &actor).await?;
    repo::insert_audit(
        &mut tx,
        &actor,
        "patch.policy",
        Some(client_id),
        &target(client_id, body.site_id),
        &serde_json::json!({
            "enabled": body.enabled,
            "confirm_install": body.confirm_install,
            "days": body.days,
            "start_time": body.start_time,
            "duration_minutes": body.duration_minutes,
            "timezone": body.timezone,
            "restart": body.restart,
            "winget_enabled": body.winget_enabled,
            "auto_classifications": body.auto_classifications,
            "auto_after_days": body.auto_after_days,
            "auto_apps": body.auto_apps,
            "via": caller.via,
        }),
    )
    .await?;
    let list = policy_list(&state, &mut tx, client_id).await?;
    tx.commit().await?;
    Ok(Json(list))
}

fn target(client_id: Uuid, site_id: Option<Uuid>) -> String {
    site_id.map_or_else(|| format!("client:{client_id}"), |s| format!("site:{s}"))
}

/// Remove the schedule of a client or of one site. A site without a schedule
/// follows the client's; use a schedule with `enabled` false to exclude it.
#[utoipa::path(
    delete,
    path = "/api/v1/clients/{client_id}/patch-policies",
    params(("client_id" = String, Path, description = "Client id"), PolicyQuery),
    security(("bearer" = [])),
    responses(
        (status = 204, description = "Removed"),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin", body = ErrorBody),
        (status = 404, description = "Unknown client or no such schedule", body = ErrorBody)
    )
)]
pub async fn delete_policy(
    State(state): State<AppState>,
    caller: Caller,
    Path(client_id): Path<Uuid>,
    Query(q): Query<PolicyQuery>,
) -> Result<StatusCode, ApiError> {
    require_user(&caller, &[ROLE_ADMIN])?;
    let actor = caller.claims.actor();
    let mut tx = begin_scoped(&state.pool, &caller.scope, &actor).await?;
    if !patch::delete_policy(&mut tx, client_id, q.site_id).await? {
        return Err(ApiError::NotFound("no such schedule".into()));
    }
    repo::insert_audit(
        &mut tx,
        &actor,
        "patch.policy_remove",
        Some(client_id),
        &target(client_id, q.site_id),
        &serde_json::json!({"via": caller.via}),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The end of a deferral, checked against the decision.
fn defer_until(req: &DecisionRequest) -> Result<Option<DateTime<Utc>>, ApiError> {
    match (req.decision, req.defer_until.as_deref()) {
        (DecisionKind::Deferred, Some(t)) => {
            let now = Utc::now();
            match DateTime::parse_from_rfc3339(t).map(|t| t.with_timezone(&Utc)) {
                Ok(t) if t > now && t <= now + MAX_DEFER => Ok(Some(t)),
                _ => invalid("defer_until must be an RFC 3339 time within the next year"),
            }
        }
        (DecisionKind::Deferred, None) => invalid("deferred needs defer_until"),
        (_, Some(_)) => invalid("defer_until goes only with deferred"),
        (_, None) => Ok(None),
    }
}

/// Approve, decline or defer updates at a client, or forget the decision. A
/// winget key names one version, so approving it approves that version only.
#[utoipa::path(
    put,
    path = "/api/v1/clients/{client_id}/update-decisions",
    params(("client_id" = String, Path, description = "Client id")),
    request_body = DecisionRequest,
    security(("bearer" = [])),
    responses(
        (status = 204, description = "Stored"),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin/RMM.Technician", body = ErrorBody),
        (status = 404, description = "Unknown client or outside the caller's clients", body = ErrorBody),
        (status = 422, description = "Invalid request, or an update no device of the client is missing", body = ErrorBody)
    )
)]
pub async fn put_decisions(
    State(state): State<AppState>,
    caller: Caller,
    Path(client_id): Path<Uuid>,
    Json(req): Json<DecisionRequest>,
) -> Result<StatusCode, ApiError> {
    require_user(&caller, &[ROLE_ADMIN, ROLE_TECHNICIAN])?;
    if req.updates.is_empty() || req.updates.len() > MAX_DECISIONS {
        return invalid(format!("updates must hold 1 to {MAX_DECISIONS} entries"));
    }
    let until = defer_until(&req)?;
    let note = req.note.as_deref().filter(|n| !n.is_empty());
    if note.is_some_and(|n| n.len() > MAX_NOTE || n.contains('\0')) {
        return invalid(format!("note must be at most {MAX_NOTE} bytes"));
    }
    // Sorted, so concurrent requests lock rows in the same order.
    let mut updates = BTreeSet::new();
    for u in &req.updates {
        match Source::parse(&u.source) {
            Some(s) if valid_key(s, &u.key) => updates.insert((s.as_str(), u.key.as_str())),
            _ => return invalid(format!("not an update: {} {}", u.source, u.key)),
        };
    }
    let decision = match req.decision {
        DecisionKind::Approved => Some("approved"),
        DecisionKind::Declined => Some("declined"),
        DecisionKind::Deferred => Some("deferred"),
        DecisionKind::None => None,
    };
    let actor = caller.claims.actor();
    let mut tx = begin_scoped(&state.pool, &caller.scope, &actor).await?;
    require_client(&mut tx, client_id).await?;
    for (source, key) in updates {
        let title = patch::update_title(&mut tx, client_id, source, key).await?;
        match (decision, &title) {
            (None, _) => {
                if !patch::clear_decision(&mut tx, client_id, source, key).await? {
                    continue;
                }
            }
            (Some(_), None) => {
                return invalid(format!(
                    "no device of this client is missing {source} {key}"
                ));
            }
            (Some(decision), Some(title)) => {
                let new = NewDecision {
                    source,
                    key,
                    decision,
                    defer_until: until,
                    title,
                    note,
                };
                patch::put_decision(&mut tx, client_id, &new, &actor).await?;
            }
        }
        repo::insert_audit(
            &mut tx,
            &actor,
            "patch.decision",
            Some(client_id),
            &format!("update:{source}:{key}"),
            &serde_json::json!({
                "decision": decision,
                "title": title,
                "defer_until": until.map(rfc),
                "note": note,
                "via": caller.via,
            }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
