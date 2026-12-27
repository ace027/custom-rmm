//! Bulk actions on one client: a dry-run preview that returns the matching
//! devices and a short-lived confirmation token, and an execute endpoint that
//! only runs when the token still matches the request and the device set.
//! Execution answers 202 and dispatches one audited command per device,
//! staggered, through [`issue_command_as`].

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use data_encoding::{BASE64URL_NOPAD, HEXLOWER};
use rmm_db::actions::{self as db_actions, BulkTarget};
use rmm_db::repo::{self, Tx};
use rmm_db::scope::begin_scoped;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};
use utoipa::ToSchema;

use crate::actions::{
    ActorInfo, IssueRequest, check_invocation, command_key, decode_content_id, issue_command_as,
};
use crate::auth::{CallerKind, ROLE_ADMIN, ROLE_TECHNICIAN};
use crate::caller::Caller;
use crate::cursor::{sign_token, verify_token};
use crate::state::AppState;
use crate::{ApiError, ErrorBody};

/// How long a confirmation token stays valid.
const TOKEN_TTL_SECS: i64 = 300;
/// Most `device_ids` in one request.
const MAX_DEVICE_IDS: usize = 200;
/// Pause between two devices of one bulk action.
const BULK_STAGGER: Duration = Duration::from_millis(250);
/// Domain separation for the confirmation token MAC.
const DOMAIN: &[u8] = b"bulk-v1";

/// A bulk action to preview.
#[derive(Debug, Deserialize, ToSchema)]
pub struct BulkRequest {
    /// The one client the action runs on.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Hex content id of an uploaded definition.
    pub definition_content_id: String,
    /// Parameters, validated against the definition.
    #[serde(default = "empty_params")]
    #[schema(value_type = Object)]
    pub params: JsonValue,
    /// Restrict to one site of the client.
    #[schema(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// Restrict to these devices of the client (1 to 200).
    #[schema(value_type = Option<Vec<String>>)]
    pub device_ids: Option<Vec<Uuid>>,
}

fn empty_params() -> JsonValue {
    JsonValue::Object(Default::default())
}

/// A bulk action to run: the previewed request plus its confirmation token.
#[derive(Debug, Deserialize, ToSchema)]
pub struct ExecuteRequest {
    /// The one client the action runs on.
    #[schema(value_type = String)]
    pub client_id: Uuid,
    /// Hex content id of an uploaded definition.
    pub definition_content_id: String,
    /// Parameters, validated against the definition.
    #[serde(default = "empty_params")]
    #[schema(value_type = Object)]
    pub params: JsonValue,
    /// Restrict to one site of the client.
    #[schema(value_type = Option<String>)]
    pub site_id: Option<Uuid>,
    /// Restrict to these devices of the client (1 to 200).
    #[schema(value_type = Option<Vec<String>>)]
    pub device_ids: Option<Vec<Uuid>>,
    /// Token returned by the preview of this exact request.
    pub confirmation_token: String,
}

/// A device a bulk action would run on.
#[derive(Debug, Serialize, ToSchema)]
pub struct PreviewDevice {
    /// Device id.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// The agent the command goes to.
    #[schema(value_type = String)]
    pub agent_id: Uuid,
    /// Device hostname.
    pub hostname: String,
}

/// A matching device left out because it cannot run the action.
#[derive(Debug, Serialize, ToSchema)]
pub struct SkippedDevice {
    /// Device id.
    #[schema(value_type = String)]
    pub device_id: Uuid,
    /// Device hostname.
    pub hostname: String,
    /// Why it cannot run the action (platform or agent version).
    pub reason: String,
}

/// The dry run result.
#[derive(Debug, Serialize, ToSchema)]
pub struct PreviewResponse {
    /// Devices the action would run on, ordered by device id.
    pub devices: Vec<PreviewDevice>,
    /// Matching devices left out, ordered by device id.
    pub skipped: Vec<SkippedDevice>,
    /// Number of devices.
    pub count: usize,
    /// Device cap in force.
    pub cap: usize,
    /// Confirmation token for the execute call.
    pub confirmation_token: String,
    /// Token expiry (RFC 3339).
    pub expires_at: String,
}

/// An accepted bulk action.
#[derive(Debug, Serialize, ToSchema)]
pub struct ExecuteResponse {
    /// Id carried by the audit rows of every command of this action.
    #[schema(value_type = String)]
    pub bulk_id: Uuid,
    /// Number of devices.
    pub count: usize,
    /// Agents the commands are dispatched to.
    #[schema(value_type = Vec<String>)]
    pub agent_ids: Vec<Uuid>,
}

/// Everything the confirmation token is bound to.
struct Binding<'a> {
    actor: &'a str,
    client_id: Uuid,
    content_id: &'a [u8],
    params: &'a JsonValue,
    agent_ids: &'a [Uuid],
}

impl Binding<'_> {
    /// The MAC input parts, bound to `expires_at`.
    fn parts(&self, expires_at: i64) -> [Vec<u8>; 7] {
        let params_hash = Sha256::digest(serde_json::to_vec(self.params).unwrap_or_default());
        let mut agents = self.agent_ids.to_vec();
        agents.sort();
        [
            DOMAIN.to_vec(),
            self.actor.as_bytes().to_vec(),
            self.client_id.as_bytes().to_vec(),
            self.content_id.to_vec(),
            params_hash.to_vec(),
            agents.iter().flat_map(|a| *a.as_bytes()).collect(),
            expires_at.to_be_bytes().to_vec(),
        ]
    }

    fn issue(&self, expires_at: i64) -> String {
        let parts = self.parts(expires_at);
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let mut raw = expires_at.to_be_bytes().to_vec();
        raw.extend_from_slice(&sign_token(&refs));
        BASE64URL_NOPAD.encode(&raw)
    }

    /// Malformed or expired -> 422; request or device set changed -> 409.
    fn check(&self, token: &str, now: i64) -> Result<(), ApiError> {
        let bad = || ApiError::Unprocessable("invalid confirmation token".into());
        let raw = BASE64URL_NOPAD
            .decode(token.as_bytes())
            .map_err(|_| bad())?;
        if raw.len() != 8 + 32 {
            return Err(bad());
        }
        let (exp, tag) = raw.split_at(8);
        let expires_at = i64::from_be_bytes(exp.try_into().map_err(|_| bad())?);
        if now > expires_at {
            return Err(ApiError::Unprocessable(
                "confirmation token expired; run the dry run again".into(),
            ));
        }
        let parts = self.parts(expires_at);
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        if !verify_token(&refs, tag) {
            return Err(ApiError::Conflict(
                "request or device set changed; run the dry run again".into(),
            ));
        }
        Ok(())
    }
}

/// Request fields shared by preview and execute.
struct Fields<'a> {
    /// Technician id of the caller.
    tech: &'a str,
    client_id: Uuid,
    definition_content_id: &'a str,
    params: &'a JsonValue,
    site_id: Option<Uuid>,
    device_ids: Option<&'a [Uuid]>,
}

fn require_user(caller: &Caller) -> Result<(), ApiError> {
    let claims = &caller.claims;
    if caller.kind != CallerKind::User
        || !(claims.has_role(ROLE_ADMIN) || claims.has_role(ROLE_TECHNICIAN))
    {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

/// A validated bulk request.
struct Resolved {
    content_id: Vec<u8>,
    targets: Vec<BulkTarget>,
    skipped: Vec<SkippedDevice>,
}

/// Validate the request inside `tx` and split the matching devices into those
/// that can run the action and those that cannot.
async fn resolve(state: &AppState, tx: &mut Tx<'_>, f: &Fields<'_>) -> Result<Resolved, ApiError> {
    let status: Option<String> =
        sqlx::query_scalar("select status from tenant.client where id = $1")
            .bind(f.client_id)
            .fetch_optional(&mut **tx)
            .await?;
    match status.as_deref() {
        None => return Err(ApiError::NotFound("unknown client".into())),
        Some("disabled") => return Err(ApiError::Conflict("client is disabled".into())),
        Some(_) => {}
    }
    if let Some(ids) = f.device_ids {
        if ids.is_empty() || ids.len() > MAX_DEVICE_IDS {
            return Err(ApiError::Unprocessable(format!(
                "device_ids must hold 1 to {MAX_DEVICE_IDS} entries"
            )));
        }
        let unknown = db_actions::unknown_devices(tx, f.client_id, ids).await?;
        if !unknown.is_empty() {
            let list: Vec<String> = unknown.iter().map(Uuid::to_string).collect();
            return Err(ApiError::Unprocessable(format!(
                "devices not in this client: {}",
                list.join(", ")
            )));
        }
    }
    let content_id = decode_content_id(f.definition_content_id)?;
    let invocation = check_invocation(state, tx, &content_id, f.params).await?;
    invocation.authorize(state, tx, f.tech, f.client_id).await?;
    let matching = db_actions::bulk_targets(tx, f.client_id, f.site_id, f.device_ids).await?;
    if matching.is_empty() {
        return Err(ApiError::Unprocessable("no active devices match".into()));
    }
    let (mut targets, mut skipped) = (Vec::new(), Vec::new());
    for t in matching {
        match invocation.unsupported(&t.os_family, &t.version) {
            None => targets.push(t),
            Some(reason) => skipped.push(SkippedDevice {
                device_id: t.device_id,
                hostname: t.hostname,
                reason,
            }),
        }
    }
    if targets.is_empty() {
        let why = skipped.first().map_or("", |s| s.reason.as_str());
        return Err(ApiError::Unprocessable(format!(
            "none of the {} matching devices can run this action: {why}",
            skipped.len()
        )));
    }
    if targets.len() > state.bulk_cap {
        return Err(ApiError::Unprocessable(format!(
            "{} devices match, the cap is {}",
            targets.len(),
            state.bulk_cap
        )));
    }
    Ok(Resolved {
        content_id,
        targets,
        skipped,
    })
}

/// Dry run of a bulk action.
#[utoipa::path(
    post,
    path = "/api/v1/bulk-actions/preview",
    request_body = BulkRequest,
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Matching devices and a confirmation token", body = PreviewResponse),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin/RMM.Technician", body = ErrorBody),
        (status = 404, description = "Unknown client or outside the caller's client scope", body = ErrorBody),
        (status = 409, description = "Client is disabled", body = ErrorBody),
        (status = 422, description = "Invalid request, no device that can run it, or over the cap", body = ErrorBody),
        (status = 503, description = "Service unavailable", body = ErrorBody)
    )
)]
pub async fn preview(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<BulkRequest>,
) -> Result<Json<PreviewResponse>, ApiError> {
    require_user(&caller)?;
    let actor = caller.claims.actor();
    let mut tx = begin_scoped(&state.pool, &caller.scope, &actor).await?;
    let Resolved {
        content_id,
        targets,
        skipped,
    } = resolve(
        &state,
        &mut tx,
        &Fields {
            tech: caller.claims.identity(),
            client_id: req.client_id,
            definition_content_id: &req.definition_content_id,
            params: &req.params,
            site_id: req.site_id,
            device_ids: req.device_ids.as_deref(),
        },
    )
    .await?;
    let agent_ids: Vec<Uuid> = targets.iter().map(|t| t.agent_id).collect();
    let expires_at = Utc::now().timestamp() + TOKEN_TTL_SECS;
    let token = Binding {
        actor: &actor,
        client_id: req.client_id,
        content_id: &content_id,
        params: &req.params,
        agent_ids: &agent_ids,
    }
    .issue(expires_at);
    Ok(Json(PreviewResponse {
        count: targets.len(),
        cap: state.bulk_cap,
        skipped,
        devices: targets
            .into_iter()
            .map(|t| PreviewDevice {
                device_id: t.device_id,
                agent_id: t.agent_id,
                hostname: t.hostname,
            })
            .collect(),
        confirmation_token: token,
        expires_at: DateTime::from_timestamp(expires_at, 0)
            .unwrap_or_default()
            .to_rfc3339(),
    }))
}

/// Run a previewed bulk action.
#[utoipa::path(
    post,
    path = "/api/v1/bulk-actions",
    request_body = ExecuteRequest,
    security(("bearer" = [])),
    responses(
        (status = 202, description = "Accepted; commands are dispatched one device at a time", body = ExecuteResponse),
        (status = 401, description = "Not authenticated", body = ErrorBody),
        (status = 403, description = "Integration identity or missing RMM.Admin/RMM.Technician", body = ErrorBody),
        (status = 404, description = "Unknown client or outside the caller's client scope", body = ErrorBody),
        (status = 409, description = "Client disabled, token already used, or request or device set changed since the dry run", body = ErrorBody),
        (status = 422, description = "Invalid request or malformed or expired token", body = ErrorBody),
        (status = 503, description = "Command key missing", body = ErrorBody)
    )
)]
pub async fn execute(
    State(state): State<AppState>,
    caller: Caller,
    Json(req): Json<ExecuteRequest>,
) -> Result<(StatusCode, Json<ExecuteResponse>), ApiError> {
    require_user(&caller)?;
    let claims = &caller.claims;
    let actor = claims.actor();
    let mut tx = begin_scoped(&state.pool, &caller.scope, &actor).await?;
    let Resolved {
        content_id,
        targets,
        ..
    } = resolve(
        &state,
        &mut tx,
        &Fields {
            tech: caller.claims.identity(),
            client_id: req.client_id,
            definition_content_id: &req.definition_content_id,
            params: &req.params,
            site_id: req.site_id,
            device_ids: req.device_ids.as_deref(),
        },
    )
    .await?;
    let agent_ids: Vec<Uuid> = targets.iter().map(|t| t.agent_id).collect();
    Binding {
        actor: &actor,
        client_id: req.client_id,
        content_id: &content_id,
        params: &req.params,
        agent_ids: &agent_ids,
    }
    .check(&req.confirmation_token, Utc::now().timestamp())?;
    command_key(&state)?;

    // Single use: the audit row of a run records the token id. The advisory
    // lock serializes concurrent replays, which then see the committed row.
    // shortcut: no spent-token table; audit_event is scanned by action, fine
    // while bulk runs are rare, add an indexed table if they are not.
    let token_id = HEXLOWER.encode(&Sha256::digest(req.confirmation_token.as_bytes()));
    sqlx::query("select pg_advisory_xact_lock(hashtext($1))")
        .bind(&token_id)
        .execute(&mut *tx)
        .await?;
    let spent: bool = sqlx::query_scalar(
        "select exists (select 1 from msp.audit_event \
         where action = 'action.bulk' and detail->>'token_id' = $1)",
    )
    .bind(&token_id)
    .fetch_one(&mut *tx)
    .await?;
    if spent {
        return Err(ApiError::Conflict(
            "confirmation token already used; run the dry run again".into(),
        ));
    }

    let bulk_id = Uuid::new_v4();
    repo::insert_audit(
        &mut tx,
        &actor,
        "action.bulk",
        Some(req.client_id),
        &format!("client:{}", req.client_id),
        &serde_json::json!({
            "bulk_id": bulk_id,
            "token_id": token_id,
            "client_id": req.client_id,
            "definition_content_id": req.definition_content_id,
            "agent_ids": agent_ids,
            "count": agent_ids.len(),
            "tech_oid": claims.identity(),
            "tech_name": claims.name,
            "via": caller.via,
        }),
    )
    .await?;
    tx.commit().await?;

    let job = Dispatch {
        state: state.clone(),
        scope: caller.scope.clone(),
        actor,
        oid: claims.identity().to_owned(),
        name: claims.name.clone(),
        via: caller.via.clone(),
        bulk_id,
        issue: IssueRequest {
            definition_content_id: req.definition_content_id,
            params: req.params,
        },
        agent_ids: agent_ids.clone(),
    };
    tokio::spawn(job.run());
    Ok((
        StatusCode::ACCEPTED,
        Json(ExecuteResponse {
            bulk_id,
            count: agent_ids.len(),
            agent_ids,
        }),
    ))
}

struct Dispatch {
    state: AppState,
    scope: rmm_db::scope::Scope,
    actor: String,
    oid: String,
    name: String,
    via: Option<String>,
    bulk_id: Uuid,
    issue: IssueRequest,
    agent_ids: Vec<Uuid>,
}

impl Dispatch {
    /// Issue one command per agent, pausing [`BULK_STAGGER`] between devices.
    /// A failing device is logged and does not stop the others.
    async fn run(self) {
        let info = ActorInfo {
            oid: &self.oid,
            name: &self.name,
            via: self.via.as_deref(),
            bulk_id: Some(self.bulk_id),
        };
        for (i, agent_id) in self.agent_ids.iter().enumerate() {
            if i > 0 {
                tokio::time::sleep(BULK_STAGGER).await;
            }
            if let Err(err) = issue_command_as(
                &self.state,
                &self.scope,
                &self.actor,
                info,
                *agent_id,
                &self.issue,
            )
            .await
            {
                tracing::warn!(?err, bulk_id = %self.bulk_id, %agent_id, "bulk command not issued");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding<'a>(agents: &'a [Uuid], params: &'a JsonValue) -> Binding<'a> {
        Binding {
            actor: "oid-1",
            client_id: Uuid::nil(),
            content_id: &[1; 32],
            params,
            agent_ids: agents,
        }
    }

    #[test]
    fn expired_token_is_unprocessable_and_changed_set_conflicts() {
        let params = empty_params();
        let agents = [Uuid::from_u128(1)];
        let b = binding(&agents, &params);
        let token = b.issue(1_000);
        assert!(b.check(&token, 1_000).is_ok());
        assert!(matches!(
            b.check(&token, 1_001),
            Err(ApiError::Unprocessable(_))
        ));
        let other = [Uuid::from_u128(1), Uuid::from_u128(2)];
        assert!(matches!(
            binding(&other, &params).check(&token, 1_000),
            Err(ApiError::Conflict(_))
        ));
    }
}
