//! Installed programs: what each device's agent last listed.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache.

use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

use crate::repo::{Result, Tx};
use crate::security::StatusFilter;

/// A list to store: `programs`, or the `error` that prevented it.
#[derive(Debug, Clone)]
pub struct NewList {
    /// Array of `rmm_proto::software::Program`.
    pub programs: Option<JsonValue>,
    /// Why there is none.
    pub error: Option<String>,
    /// Some programs are missing.
    pub incomplete: bool,
}

/// How recent and complete the list of one device is.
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
    /// When the list was read; `None` if never.
    pub checked_at: Option<DateTime<Utc>>,
    /// Programs listed; `None` when there is no list.
    pub programs: Option<i32>,
    /// Why the list could not be read.
    pub error: Option<String>,
    /// Some programs are missing; `None` if never read.
    pub incomplete: Option<bool>,
}

/// One program and the devices that have it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProgramRow {
    /// Position of the row, derived from the program.
    pub id: Uuid,
    /// Program name.
    pub name: String,
    /// Version.
    pub version: Option<String>,
    /// Publisher.
    pub publisher: Option<String>,
    /// Devices, ordered by id.
    pub device_ids: Vec<Uuid>,
}

/// Store a report. False when a newer one is already stored.
pub async fn store(
    tx: &mut Tx<'_>,
    client_id: Uuid,
    device_id: Uuid,
    checked_at: DateTime<Utc>,
    list: &NewList,
) -> Result<bool> {
    let stored = sqlx::query(
        "insert into tenant.device_software as t
           (device_id, client_id, checked_at, programs, error, incomplete)
         values ($1, $2, $3, $4, $5, $6)
         on conflict (device_id) do update set
           client_id = excluded.client_id, checked_at = excluded.checked_at,
           programs = excluded.programs, error = excluded.error,
           incomplete = excluded.incomplete
         where t.checked_at <= excluded.checked_at",
    )
    .bind(device_id)
    .bind(client_id)
    .bind(checked_at)
    .bind(&list.programs)
    .bind(&list.error)
    .bind(list.incomplete)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(stored > 0)
}

/// The state of the list of each active Windows device, ordered by device id.
/// Devices that never sent one are included.
pub async fn status(tx: &mut Tx<'_>, f: &StatusFilter) -> Result<Vec<StatusRow>> {
    Ok(sqlx::query_as(
        "select d.id as device_id, d.client_id, d.site_id, d.hostname, s.checked_at,
                jsonb_array_length(s.programs) as programs, s.error, s.incomplete
         from tenant.device d left join tenant.device_software s on s.device_id = d.id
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

/// Each different program on a client's active Windows devices, once, after
/// the position `after`. The order is stable but means nothing.
pub async fn programs(
    tx: &mut Tx<'_>,
    client_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<ProgramRow>> {
    Ok(sqlx::query_as(
        "select md5(p::text)::uuid as id, p->>'name' as name, p->>'version' as version,
                p->>'publisher' as publisher, array_agg(d.id order by d.id) as device_ids
         from tenant.device d
         join tenant.device_software s on s.device_id = d.id
         cross join lateral jsonb_array_elements(s.programs) as p
         where d.status = 'active' and d.os_family = 'windows' and d.client_id = $1
           and s.programs is not null
           and ($2::uuid is null or md5(p::text)::uuid > $2)
         group by p order by 1 limit $3",
    )
    .bind(client_id)
    .bind(after)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?)
}
