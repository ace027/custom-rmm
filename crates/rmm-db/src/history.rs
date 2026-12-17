//! History reads and token revoke: device events, action runs and enrollment
//! tokens, each keyset-paged newest first by `(timestamp, id)`.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache. `token_hash` is never selected.

use sqlx::Row;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

use crate::DbError;
use crate::repo::{Result, Tx};

/// Filters and keyset position of [`list_device_events`].
#[derive(Debug, Clone)]
pub struct EventFilter {
    /// Device whose events are listed.
    pub device_id: Uuid,
    /// Only events of this type.
    pub event_type: Option<String>,
    /// Only events strictly older than this `(at, id)`.
    pub before: Option<(DateTime<Utc>, i64)>,
    /// Maximum rows returned.
    pub limit: i64,
}

/// One device event.
#[derive(Debug, Clone)]
pub struct EventRow {
    /// Event id.
    pub id: i64,
    /// Device.
    pub device_id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// When it happened.
    pub at: DateTime<Utc>,
    /// Event type.
    pub event_type: String,
    /// State before.
    pub before: Option<JsonValue>,
    /// State after.
    pub after: Option<JsonValue>,
}

/// Up to `f.limit` events of a device, newest first, strictly before `f.before`.
pub async fn list_device_events(tx: &mut Tx<'_>, f: &EventFilter) -> Result<Vec<EventRow>> {
    let (ts, id) = split(f.before);
    let rows = sqlx::query(
        "select id, device_id, client_id, at, type, before, after
         from tenant.device_event
         where device_id = $1
           and ($2::text is null or type = $2)
           and ($3::timestamptz is null or (at, id) < ($3, $4::bigint))
         order by at desc, id desc
         limit $5",
    )
    .bind(f.device_id)
    .bind(&f.event_type)
    .bind(ts)
    .bind(id)
    .bind(f.limit)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(EventRow {
                id: r.try_get("id")?,
                device_id: r.try_get("device_id")?,
                client_id: r.try_get("client_id")?,
                at: r.try_get("at")?,
                event_type: r.try_get("type")?,
                before: r.try_get("before")?,
                after: r.try_get("after")?,
            })
        })
        .collect()
}

/// Filters and keyset position of [`list_action_runs`].
#[derive(Debug, Clone)]
pub struct RunFilter {
    /// Client whose runs are listed.
    pub client_id: Uuid,
    /// Device the runs target.
    pub device_id: Uuid,
    /// Only runs on this agent.
    pub agent_id: Option<Uuid>,
    /// Only runs in this status.
    pub status: Option<String>,
    /// Only runs strictly older than this `(created_at, cmd_id)`.
    pub before: Option<(DateTime<Utc>, Uuid)>,
    /// Maximum rows returned.
    pub limit: i64,
}

/// One action run as listed (no params, stages or result envelope).
#[derive(Debug, Clone)]
pub struct RunRow {
    /// Command id.
    pub cmd_id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Agent.
    pub agent_id: Uuid,
    /// Device.
    pub device_id: Uuid,
    /// Content id of the definition run.
    pub definition_content_id: Vec<u8>,
    /// Who requested it.
    pub requested_by: String,
    /// Run status.
    pub status: String,
    /// Failure or rejection reason.
    pub reason: Option<String>,
    /// Issue time.
    pub created_at: DateTime<Utc>,
    /// Completion time.
    pub finished_at: Option<DateTime<Utc>>,
}

/// Up to `f.limit` runs, newest first, strictly before `f.before`.
pub async fn list_action_runs(tx: &mut Tx<'_>, f: &RunFilter) -> Result<Vec<RunRow>> {
    let (ts, id) = split(f.before);
    let rows = sqlx::query(
        "select cmd_id, client_id, agent_id, device_id, definition_content_id, requested_by,
                status, reason, created_at, finished_at
         from tenant.action_run
         where client_id = $1 and device_id = $2
           and ($3::uuid is null or agent_id = $3)
           and ($4::text is null or status = $4)
           and ($5::timestamptz is null or (created_at, cmd_id) < ($5, $6::uuid))
         order by created_at desc, cmd_id desc
         limit $7",
    )
    .bind(f.client_id)
    .bind(f.device_id)
    .bind(f.agent_id)
    .bind(&f.status)
    .bind(ts)
    .bind(id)
    .bind(f.limit)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(RunRow {
                cmd_id: r.try_get("cmd_id")?,
                client_id: r.try_get("client_id")?,
                agent_id: r.try_get("agent_id")?,
                device_id: r.try_get("device_id")?,
                definition_content_id: r.try_get("definition_content_id")?,
                requested_by: r.try_get("requested_by")?,
                status: r.try_get("status")?,
                reason: r.try_get("reason")?,
                created_at: r.try_get("created_at")?,
                finished_at: r.try_get("finished_at")?,
            })
        })
        .collect()
}

/// Derived lifecycle state of an enrollment token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenState {
    /// Usable.
    Active,
    /// Revoked (takes precedence over every other state).
    Revoked,
    /// Past `expires_at`.
    Expired,
    /// `uses` reached `max_uses`.
    UsedUp,
}

impl TokenState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Expired => "expired",
            Self::UsedUp => "used_up",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "active" => Self::Active,
            "revoked" => Self::Revoked,
            "expired" => Self::Expired,
            "used_up" => Self::UsedUp,
            _ => return None,
        })
    }
}

/// Filters and keyset position of [`list_enrollment_tokens`].
#[derive(Debug, Clone)]
pub struct TokenFilter {
    /// Client whose tokens are listed.
    pub client_id: Uuid,
    /// Only tokens for this site.
    pub site_id: Option<Uuid>,
    /// Only tokens in this derived state.
    pub state: Option<TokenState>,
    /// Only tokens strictly older than this `(created_at, id)`.
    pub before: Option<(DateTime<Utc>, Uuid)>,
    /// Maximum rows returned.
    pub limit: i64,
}

/// One enrollment token (never its hash).
#[derive(Debug, Clone)]
pub struct TokenRow {
    /// Token id.
    pub id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Site devices enroll into.
    pub site_id: Uuid,
    /// Expiry.
    pub expires_at: DateTime<Utc>,
    /// Allowed uses.
    pub max_uses: i32,
    /// Uses so far.
    pub uses: i32,
    /// Whether re-attaching an existing device is allowed.
    pub allow_reattach: bool,
    /// Revoked flag.
    pub revoked: bool,
    /// Creator.
    pub created_by: String,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Derived state.
    pub state: TokenState,
}

/// Up to `f.limit` tokens, newest first, strictly before `f.before`.
pub async fn list_enrollment_tokens(tx: &mut Tx<'_>, f: &TokenFilter) -> Result<Vec<TokenRow>> {
    let (ts, id) = split(f.before);
    let rows = sqlx::query(
        "select * from (
             select id, client_id, site_id, expires_at, max_uses, uses, allow_reattach, revoked,
                    created_by, created_at,
                    case when revoked then 'revoked'
                         when expires_at <= now() then 'expired'
                         when uses >= max_uses then 'used_up'
                         else 'active' end as state
             from tenant.enrollment_token
             where client_id = $1 and ($2::uuid is null or site_id = $2)
         ) t
         where ($3::text is null or state = $3)
           and ($4::timestamptz is null or (created_at, id) < ($4, $5::uuid))
         order by created_at desc, id desc
         limit $6",
    )
    .bind(f.client_id)
    .bind(f.site_id)
    .bind(f.state.map(TokenState::as_str))
    .bind(ts)
    .bind(id)
    .bind(f.limit)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            let state: String = r.try_get("state")?;
            Ok(TokenRow {
                id: r.try_get("id")?,
                client_id: r.try_get("client_id")?,
                site_id: r.try_get("site_id")?,
                expires_at: r.try_get("expires_at")?,
                max_uses: r.try_get("max_uses")?,
                uses: r.try_get("uses")?,
                allow_reattach: r.try_get("allow_reattach")?,
                revoked: r.try_get("revoked")?,
                created_by: r.try_get("created_by")?,
                created_at: r.try_get("created_at")?,
                state: TokenState::parse(&state)
                    .ok_or_else(|| DbError::Sqlx(sqlx::Error::Decode(state.into())))?,
            })
        })
        .collect()
}

/// Revoke a token. `Some((client, true))` if this call revoked it,
/// `Some((client, false))` if it already was, `None` if unknown or out of scope.
pub async fn revoke_enrollment_token(tx: &mut Tx<'_>, id: Uuid) -> Result<Option<(Uuid, bool)>> {
    let changed: Option<Uuid> = sqlx::query_scalar(
        "update tenant.enrollment_token set revoked = true
         where id = $1 and not revoked returning client_id",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(client) = changed {
        return Ok(Some((client, true)));
    }
    let existing: Option<Uuid> =
        sqlx::query_scalar("select client_id from tenant.enrollment_token where id = $1")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(existing.map(|c| (c, false)))
}

fn split<T: Copy>(before: Option<(DateTime<Utc>, T)>) -> (Option<DateTime<Utc>>, Option<T>) {
    match before {
        Some((t, i)) => (Some(t), Some(i)),
        None => (None, None),
    }
}
