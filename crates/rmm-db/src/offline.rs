//! Offline detection with hysteresis via `tenant.device.offline_since`.

use sqlx::query;

use crate::repo::{Result, Tx};

/// A device is offline once its agent was last seen longer ago than this.
pub const OFFLINE_AFTER_SECS: i64 = 300;

/// Newest non-superseded agent's last sighting (enrolment time if never seen).
const NEWEST: &str = "select status, coalesce(last_seen, enrolled_at) as seen from tenant.agent
     where device_id = d.id and status <> 'superseded' order by enrolled_at desc limit 1";

/// Mark devices offline and clear devices that came back. Returns
/// `(went_offline, came_back)`. Devices with only superseded agents are untouched.
pub async fn sweep(tx: &mut Tx<'_>) -> Result<(u64, u64)> {
    let off = format!(
        "update tenant.device d set offline_since = now()
         where d.offline_since is null and exists (
             select 1 from ({NEWEST}) a
             where a.status = 'active' and a.seen < now() - make_interval(secs => $1::float8))"
    );
    let on = format!(
        "update tenant.device d set offline_since = null
         where d.offline_since is not null and exists (
             select 1 from ({NEWEST}) a
             where a.seen >= now() - make_interval(secs => $1::float8))"
    );
    // Audited: both statements are built from constants only; the threshold is bound.
    let went = query(sqlx::AssertSqlSafe(off))
        .bind(OFFLINE_AFTER_SECS as f64)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    let back = query(sqlx::AssertSqlSafe(on))
        .bind(OFFLINE_AFTER_SECS as f64)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    Ok((went, back))
}
