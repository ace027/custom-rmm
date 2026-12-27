//! Missing updates: what each device's last scan of a source found.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache.

use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

use crate::repo::{Result, Tx};

/// One scan of one source, ready to store.
#[derive(Debug, Clone)]
pub struct ScanUpdate {
    /// `windows` or `winget`.
    pub source: &'static str,
    /// When the scan finished.
    pub at: DateTime<Utc>,
    /// Why it failed; the stored updates are kept then.
    pub error: Option<String>,
    /// Windows is waiting for a restart.
    pub restart_required: bool,
    /// Not every update fitted into the scan.
    pub truncated: bool,
    /// Digest of what `device.updates_changed` reports.
    pub content_hash: [u8; 32],
    /// The updates as a JSON array of `rmm_proto::patch::MissingUpdate`.
    pub updates: JsonValue,
}

/// The state of one source on one device.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ScanRow {
    /// `windows` or `winget`.
    pub source: String,
    /// Last scan, whether or not it worked.
    pub attempted_at: DateTime<Utc>,
    /// Last scan that worked.
    pub scanned_at: Option<DateTime<Utc>>,
    /// Why the last scan failed.
    pub error: Option<String>,
    /// Windows is waiting for a restart.
    pub restart_required: bool,
    /// Not every update fitted into the scan.
    pub truncated: bool,
}

/// One update a device does not have.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UpdateRow {
    /// `windows` or `winget`.
    pub source: String,
    /// Key within the source.
    pub update_key: String,
    /// Name shown to people.
    pub title: String,
    /// Knowledge base numbers.
    pub kb: Vec<String>,
    /// Kind of update.
    pub classification: String,
    /// Vendor severity.
    pub severity: Option<String>,
    /// Version installed now.
    pub installed_version: Option<String>,
    /// Version the update installs.
    pub available_version: Option<String>,
    /// Largest download size in bytes.
    pub size_bytes: Option<i64>,
    /// Release time.
    pub released_at: Option<DateTime<Utc>>,
    /// When a scan of this device first listed it.
    pub first_seen_at: DateTime<Utc>,
}

/// One update missing somewhere at a client.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClientUpdateRow {
    /// `windows` or `winget`.
    pub source: String,
    /// Key within the source.
    pub update_key: String,
    /// Name shown to people.
    pub title: String,
    /// Knowledge base numbers.
    pub kb: Vec<String>,
    /// Kind of update.
    pub classification: String,
    /// Vendor severity.
    pub severity: Option<String>,
    /// Version the update installs.
    pub available_version: Option<String>,
    /// Release time.
    pub released_at: Option<DateTime<Utc>>,
    /// When a scan at this client first listed it.
    pub first_seen_at: DateTime<Utc>,
    /// Devices missing it.
    pub device_count: i64,
}

/// Filters and keyset position of [`patch_status`].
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

/// How up to date one device is.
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
    /// Last scan of Windows Update that worked.
    pub windows_scanned_at: Option<DateTime<Utc>>,
    /// Last scan of winget that worked.
    pub winget_scanned_at: Option<DateTime<Utc>>,
    /// Whether the last scan of any source failed.
    pub scan_failed: bool,
    /// Windows is waiting for a restart.
    pub restart_required: bool,
    /// All missing updates.
    pub missing: i64,
    /// Missing security and critical updates.
    pub missing_security: i64,
    /// Missing updates rated critical.
    pub missing_critical: i64,
    /// Missing app updates.
    pub missing_apps: i64,
    /// Release time of the oldest missing security or critical update.
    pub oldest_security_released_at: Option<DateTime<Utc>>,
}

/// Store a scan. False when a newer scan of the same source is already stored
/// (nothing is written then). A failed scan only records the attempt.
pub async fn apply_scan(
    tx: &mut Tx<'_>,
    client_id: Uuid,
    device_id: Uuid,
    s: &ScanUpdate,
) -> Result<bool> {
    let ok = s.error.is_none();
    let stored = sqlx::query(
        "insert into tenant.device_update_scan as t
           (device_id, source, client_id, attempted_at, scanned_at, error,
            restart_required, truncated, content_hash)
         values ($1, $2, $3, $4, case when $5 then $4 end, $6, $5 and $7, $5 and $8,
                 case when $5 then $9::bytea end)
         on conflict (device_id, source) do update set
           client_id = excluded.client_id,
           attempted_at = excluded.attempted_at,
           error = excluded.error,
           scanned_at = case when $5 then excluded.scanned_at else t.scanned_at end,
           restart_required = case when $5 then excluded.restart_required else t.restart_required end,
           truncated = case when $5 then excluded.truncated else t.truncated end,
           content_hash = case when $5 then excluded.content_hash else t.content_hash end
         where t.attempted_at <= excluded.attempted_at",
    )
    .bind(device_id)
    .bind(s.source)
    .bind(client_id)
    .bind(s.at)
    .bind(ok)
    .bind(s.error.as_deref())
    .bind(s.restart_required)
    .bind(s.truncated)
    .bind(&s.content_hash[..])
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if stored == 0 {
        return Ok(false);
    }
    if !ok {
        return Ok(true);
    }
    sqlx::query(
        "delete from tenant.device_update where device_id = $1 and source = $2
           and update_key not in (select key from jsonb_to_recordset($3) as u(key text))",
    )
    .bind(device_id)
    .bind(s.source)
    .bind(&s.updates)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "insert into tenant.device_update
           (device_id, source, update_key, client_id, title, kb, classification, severity,
            installed_version, available_version, size_bytes, released_at, first_seen_at)
         select $1, $2, u.key, $3, u.title, coalesce(u.kb, '{}'), u.classification, u.severity,
                u.installed_version, u.available_version, u.size_bytes,
                to_timestamp(u.released_at), $4
         from jsonb_to_recordset($5) as u(key text, title text, kb text[], classification text,
              severity text, installed_version text, available_version text, size_bytes bigint,
              released_at bigint)
         on conflict (device_id, source, update_key) do update set
           client_id = excluded.client_id, title = excluded.title, kb = excluded.kb,
           classification = excluded.classification, severity = excluded.severity,
           installed_version = excluded.installed_version,
           available_version = excluded.available_version,
           size_bytes = excluded.size_bytes, released_at = excluded.released_at",
    )
    .bind(device_id)
    .bind(s.source)
    .bind(client_id)
    .bind(s.at)
    .bind(&s.updates)
    .execute(&mut **tx)
    .await?;
    Ok(true)
}

/// The scan state of every source of a device.
pub async fn device_scans(tx: &mut Tx<'_>, device_id: Uuid) -> Result<Vec<ScanRow>> {
    Ok(sqlx::query_as(
        "select source, attempted_at, scanned_at, error, restart_required, truncated
         from tenant.device_update_scan where device_id = $1 order by source",
    )
    .bind(device_id)
    .fetch_all(&mut **tx)
    .await?)
}

/// The updates a device is missing, oldest release first.
pub async fn device_updates(tx: &mut Tx<'_>, device_id: Uuid) -> Result<Vec<UpdateRow>> {
    Ok(sqlx::query_as(
        "select source, update_key, title, kb, classification, severity, installed_version,
                available_version, size_bytes, released_at, first_seen_at
         from tenant.device_update where device_id = $1
         order by source, released_at nulls last, title, update_key",
    )
    .bind(device_id)
    .fetch_all(&mut **tx)
    .await?)
}

/// The updates missing on the active devices of a client (or of one site),
/// most widespread first, at most `limit`.
pub async fn client_updates(
    tx: &mut Tx<'_>,
    client_id: Uuid,
    site_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<ClientUpdateRow>> {
    Ok(sqlx::query_as(
        "select u.source, u.update_key,
                (array_agg(u.title order by u.device_id))[1] as title,
                (array_agg(u.classification order by u.device_id))[1] as classification,
                (array_agg(u.severity order by u.device_id))[1] as severity,
                (array_agg(u.available_version order by u.device_id))[1] as available_version,
                min(u.released_at) as released_at, min(u.first_seen_at) as first_seen_at,
                count(*) as device_count,
                array(select jsonb_array_elements_text(
                    (array_agg(to_jsonb(u.kb) order by u.device_id))[1])) as kb
         from tenant.device_update u join tenant.device d on d.id = u.device_id
         where u.client_id = $1 and d.status = 'active' and ($2::uuid is null or d.site_id = $2)
         group by u.source, u.update_key
         order by count(*) desc, u.source, u.update_key limit $3",
    )
    .bind(client_id)
    .bind(site_id)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?)
}

/// How up to date the active Windows devices are, ordered by device id.
/// Devices that never sent a scan are included, with no scan times.
pub async fn patch_status(tx: &mut Tx<'_>, f: &StatusFilter) -> Result<Vec<StatusRow>> {
    Ok(sqlx::query_as(
        "select d.id as device_id, d.client_id, d.site_id, d.hostname,
                s.windows_scanned_at, s.winget_scanned_at,
                coalesce(s.scan_failed, false) as scan_failed,
                coalesce(s.restart_required, false) as restart_required,
                u.missing, u.missing_security, u.missing_critical, u.missing_apps,
                u.oldest_security_released_at
         from tenant.device d
         cross join lateral (
             select max(scanned_at) filter (where source = 'windows') as windows_scanned_at,
                    max(scanned_at) filter (where source = 'winget') as winget_scanned_at,
                    bool_or(error is not null) as scan_failed,
                    bool_or(restart_required) as restart_required
             from tenant.device_update_scan where device_id = d.id
         ) s
         cross join lateral (
             select count(*) as missing,
                    count(*) filter (where classification in ('security', 'critical')) as missing_security,
                    count(*) filter (where severity = 'critical') as missing_critical,
                    count(*) filter (where source = 'winget') as missing_apps,
                    min(released_at) filter (where classification in ('security', 'critical'))
                        as oldest_security_released_at
             from tenant.device_update where device_id = d.id
         ) u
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
