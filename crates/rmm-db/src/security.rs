//! Security settings: what each device's agent last read.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache.

use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

use crate::repo::{Result, Tx};

/// Filters and keyset position of [`status`].
#[derive(Debug, Clone)]
pub struct StatusFilter {
    /// Only devices of this client.
    pub client_id: Option<Uuid>,
    /// Only devices at this site.
    pub site_id: Option<Uuid>,
    /// Only devices with an id after this.
    pub after: Option<Uuid>,
    /// Maximum rows returned.
    pub limit: i64,
}

/// The security settings of one device.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct StatusRow {
    /// Device id.
    pub device_id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Site.
    pub site_id: Uuid,
    /// Hostname.
    pub hostname: String,
    /// When the settings were read; `None` if never.
    pub checked_at: Option<DateTime<Utc>>,
    /// The settings, as `rmm_proto::security::SecurityChecks`.
    pub checks: Option<JsonValue>,
}

/// Store a report. False when a newer one is already stored.
pub async fn store(
    tx: &mut Tx<'_>,
    client_id: Uuid,
    device_id: Uuid,
    checked_at: DateTime<Utc>,
    checks: &JsonValue,
) -> Result<bool> {
    let stored = sqlx::query(
        "insert into tenant.device_security as t (device_id, client_id, checked_at, checks)
         values ($1, $2, $3, $4)
         on conflict (device_id) do update set
           client_id = excluded.client_id, checked_at = excluded.checked_at,
           checks = excluded.checks
         where t.checked_at <= excluded.checked_at",
    )
    .bind(device_id)
    .bind(client_id)
    .bind(checked_at)
    .bind(checks)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(stored > 0)
}

/// The settings of the active Windows devices, ordered by device id. Devices
/// that never sent a report are included, without settings.
pub async fn status(tx: &mut Tx<'_>, f: &StatusFilter) -> Result<Vec<StatusRow>> {
    Ok(sqlx::query_as(
        "select d.id as device_id, d.client_id, d.site_id, d.hostname, s.checked_at, s.checks
         from tenant.device d left join tenant.device_security s on s.device_id = d.id
         where d.status = 'active' and d.os_family = 'windows'
           and ($1::uuid is null or d.client_id = $1)
           and ($2::uuid is null or d.site_id = $2)
           and ($3::uuid is null or d.id > $3)
         order by d.id limit $4",
    )
    .bind(f.client_id)
    .bind(f.site_id)
    .bind(f.after)
    .bind(f.limit)
    .fetch_all(&mut **tx)
    .await?)
}
