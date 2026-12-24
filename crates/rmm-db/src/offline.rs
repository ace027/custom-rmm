//! Offline detection with hysteresis via `tenant.device.offline_since`:
//! real-time presence from NATS connect and disconnect events
//! ([`mark_presence`]), and the periodic [`sweep`] as the fallback.

use sqlx::query;
use sqlx::types::Uuid;
/// Re-exported so callers without a direct chrono dependency can name and
/// parse presence times.
pub use sqlx::types::chrono::{DateTime, Utc};

use crate::repo::{Result, Tx};

/// A device is offline once its agent was last seen longer ago than this.
pub const OFFLINE_AFTER_SECS: i64 = 300;

/// Newest non-superseded agent's last sighting (enrolment time if never seen).
const NEWEST: &str = "select status, coalesce(last_seen, enrolled_at) as seen from tenant.agent
     where device_id = d.id and status <> 'superseded' order by enrolled_at desc limit 1";

/// Mark devices offline and clear devices that came back. Returns
/// `(went_offline, came_back)`. Devices with only superseded agents are untouched.
/// A device only comes back when its agent was seen after it went offline, so
/// a device [`mark_presence`] took offline at disconnect is not revived by a
/// sighting from before the disconnect. Also requests the offline ticket (once
/// per outage) for devices unseen for [`OFFLINE_AFTER_SECS`], however they
/// went offline.
pub async fn sweep(tx: &mut Tx<'_>) -> Result<(u64, u64)> {
    let off = format!(
        "update tenant.device d set offline_since = now()
         where d.offline_since is null and exists (
             select 1 from ({NEWEST}) a
             where a.status = 'active' and a.seen < now() - make_interval(secs => $1::float8))"
    );
    let ticket = format!(
        "update tenant.device d set offline_ticketed_at = now()
         where d.offline_since is not null and d.offline_ticketed_at is null and exists (
             select 1 from ({NEWEST}) a
             where a.status = 'active' and a.seen < now() - make_interval(secs => $1::float8))"
    );
    let on = format!(
        "update tenant.device d set offline_since = null, offline_ticketed_at = null
         where d.offline_since is not null and exists (
             select 1 from ({NEWEST}) a
             where a.seen >= now() - make_interval(secs => $1::float8)
               and a.seen > d.offline_since)"
    );
    // Audited: the statements are built from constants only; the threshold is bound.
    let went = query(sqlx::AssertSqlSafe(off))
        .bind(OFFLINE_AFTER_SECS as f64)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    query(sqlx::AssertSqlSafe(ticket))
        .bind(OFFLINE_AFTER_SECS as f64)
        .execute(&mut **tx)
        .await?;
    let back = query(sqlx::AssertSqlSafe(on))
        .bind(OFFLINE_AFTER_SECS as f64)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    Ok((went, back))
}

/// The agent `$1` if it is not superseded or revoked and is its device's
/// newest non-superseded agent; `seen` as in [`NEWEST`].
const PRESENCE_AGENT: &str =
    "select a.id, a.device_id, coalesce(a.last_seen, a.enrolled_at) as seen
     from tenant.agent a
     where a.id = $1 and a.status not in ('superseded', 'revoked')
       and a.id = (select n.id from tenant.agent n
                   where n.device_id = a.device_id and n.status <> 'superseded'
                   order by n.enrolled_at desc limit 1)";

/// Apply a connect (`online`) or disconnect event of `agent_id` seen at `at`
/// (capped at now). Online clears `offline_since` and moves `last_seen` up to
/// `at`; offline sets `offline_since = at` unless the agent was seen after
/// `at` (a quick reconnect). Unknown, revoked and superseded agents are
/// ignored. Returns whether `offline_since` changed.
pub async fn mark_presence(
    tx: &mut Tx<'_>,
    agent_id: Uuid,
    online: bool,
    at: DateTime<Utc>,
) -> Result<bool> {
    let sql = if online {
        format!(
            "with a as (
                 update tenant.agent t set last_seen = greatest(t.last_seen, least($2, now()))
                 from ({PRESENCE_AGENT}) p where t.id = p.id
                 returning t.device_id)
             update tenant.device d set offline_since = null, offline_ticketed_at = null
             from a where d.id = a.device_id and d.offline_since is not null"
        )
    } else {
        format!(
            "update tenant.device d set offline_since = least($2, now())
             from ({PRESENCE_AGENT}) p
             where d.id = p.device_id and d.offline_since is null
               and (p.seen <= least($2, now()) or p.seen > now())"
        )
    };
    // Audited: built from constants only; the agent and time are bound.
    let n = query(sqlx::AssertSqlSafe(sql))
        .bind(agent_id)
        .bind(at)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    Ok(n > 0)
}
