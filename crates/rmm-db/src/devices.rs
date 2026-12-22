//! Device reads: filtered keyset listing and detail with inventory.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache.

use sqlx::Row;
use sqlx::postgres::PgRow;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

use crate::repo::{Result, Tx};

/// Filters and keyset position of [`list_devices`]; `None` matches everything.
#[derive(Debug, Clone)]
pub struct DeviceFilter {
    /// Only devices of this client.
    pub client_id: Option<Uuid>,
    /// Only devices at this site.
    pub site_id: Option<Uuid>,
    /// Only devices in this status; `None` hides `rejected`, `merged` and
    /// `archived` devices, except in change sync (`since_seq` set), where it
    /// matches every status.
    pub status: Option<String>,
    /// Only devices with `updated_at >=` this.
    pub updated_since: Option<DateTime<Utc>>,
    /// Only devices with `change_seq >` this.
    pub since_seq: Option<i64>,
    /// Only devices strictly after this `(change_seq, id)`.
    pub after: Option<(i64, Uuid)>,
    /// Maximum rows returned.
    pub limit: i64,
}

/// A device's newest agent that is not superseded.
#[derive(Debug, Clone)]
pub struct AgentSummary {
    /// Agent id.
    pub id: Uuid,
    /// Reported agent version.
    pub version: String,
    /// Agent status.
    pub status: String,
    /// Last time the agent was seen.
    pub last_seen: Option<DateTime<Utc>>,
}

/// One device as listed.
#[derive(Debug, Clone)]
pub struct DeviceRow {
    /// Device id.
    pub id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Site.
    pub site_id: Uuid,
    /// Hostname.
    pub hostname: String,
    /// OS family.
    pub os_family: String,
    /// OS version, once inventoried.
    pub os_version: Option<String>,
    /// Device status.
    pub status: String,
    /// Last change.
    pub updated_at: DateTime<Utc>,
    /// Commit-safe change stamp (id of the last writing transaction).
    pub change_seq: i64,
    /// Since when the device is considered offline.
    pub offline_since: Option<DateTime<Utc>>,
    /// Newest non-superseded agent, if any.
    pub agent: Option<AgentSummary>,
    /// Device of the same client this one may be a clone of.
    pub possible_clone_of: Option<Uuid>,
    /// Device this one was merged into.
    pub merged_into: Option<Uuid>,
}

/// A device with its inventory.
#[derive(Debug, Clone)]
pub struct DeviceDetail {
    /// The listed fields.
    pub row: DeviceRow,
    /// CPU model.
    pub cpu_model: Option<String>,
    /// CPU core count.
    pub cpu_cores: Option<i32>,
    /// RAM in bytes.
    pub ram_bytes: Option<i64>,
    /// Total disk in bytes.
    pub disk_total_bytes: Option<i64>,
    /// Free disk in bytes.
    pub disk_free_bytes: Option<i64>,
    /// Last boot time.
    pub last_boot: Option<DateTime<Utc>>,
    /// Raw inventory document.
    pub inventory: Option<JsonValue>,
    /// When the inventory was last stored.
    pub inventory_at: Option<DateTime<Utc>>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
}

const SELECT: &str = "select d.id, d.client_id, d.site_id, d.hostname, d.os_family, d.os_version,
        d.status, d.updated_at, d.offline_since, d.change_xid::text::bigint as change_seq, d.cpu_model, d.cpu_cores, d.ram_bytes, d.disk_total_bytes,
        d.disk_free_bytes, d.last_boot, d.inventory, d.inventory_at, d.created_at,
        a.id as agent_id, a.version as agent_version, a.status as agent_status,
        a.last_seen as agent_last_seen, c.id as possible_clone_of, d.merged_into
     from tenant.device d
     left join tenant.device c on c.id = d.possible_clone_of and c.client_id = d.client_id
     left join lateral (
         select id, version, status, last_seen from tenant.agent
         where device_id = d.id and status <> 'superseded'
         order by enrolled_at desc limit 1
     ) a on true";

fn device_row(r: &PgRow) -> Result<DeviceRow> {
    let agent = match r.try_get::<Option<Uuid>, _>("agent_id")? {
        Some(id) => Some(AgentSummary {
            id,
            version: r.try_get("agent_version")?,
            status: r.try_get("agent_status")?,
            last_seen: r.try_get("agent_last_seen")?,
        }),
        None => None,
    };
    Ok(DeviceRow {
        id: r.try_get("id")?,
        client_id: r.try_get("client_id")?,
        site_id: r.try_get("site_id")?,
        hostname: r.try_get("hostname")?,
        os_family: r.try_get("os_family")?,
        os_version: r.try_get("os_version")?,
        status: r.try_get("status")?,
        updated_at: r.try_get("updated_at")?,
        change_seq: r.try_get("change_seq")?,
        offline_since: r.try_get("offline_since")?,
        agent,
        possible_clone_of: r.try_get("possible_clone_of")?,
        merged_into: r.try_get("merged_into")?,
    })
}

/// Up to `f.limit` devices strictly after `f.after`, in one of two modes:
///
/// - Change sync (`since_seq` set; its cursors carry it too): ordered by
///   `(change_seq, id)`, and only rows whose writing transaction precedes every
///   transaction still in flight are returned, so a later commit can never land
///   behind a cursor. Production tradeoff: the horizon is cluster-wide, so any
///   long-running transaction (in any database) delays newer rows for sync
///   until it finishes. Without a status filter it returns every status, so a
///   client learns that a device was rejected, merged or archived.
/// - Plain listing: ordered by `id`, which never changes, so paging needs no
///   horizon and every committed row is visible at once. Only the id half of
///   `f.after` is used. Without a status filter it hides `rejected`, `merged`
///   and `archived` devices.
pub async fn list_devices(tx: &mut Tx<'_>, f: &DeviceFilter) -> Result<Vec<DeviceRow>> {
    let (after_seq, after_id) = match f.after {
        Some((s, i)) => (Some(s), Some(i)),
        None => (None, None),
    };
    let (after, horizon, order) = if f.since_seq.is_some() {
        (
            "($6::bigint is null or (d.change_xid, d.id) > ($6::bigint::text::xid8, $7::uuid))",
            "and d.change_xid < pg_snapshot_xmin(pg_current_snapshot())",
            "d.change_xid, d.id",
        )
    } else {
        (
            "($7::uuid is null or d.id > $7::uuid or $6::bigint is null)",
            "",
            "d.id",
        )
    };
    let sql = format!(
        "{SELECT}
         where ($1::uuid is null or d.client_id = $1)
           and ($2::uuid is null or d.site_id = $2)
           and (d.status = $3 or ($3::text is null and ($5::bigint is not null
                or d.status not in ('rejected', 'merged', 'archived'))))
           and ($4::timestamptz is null or d.updated_at >= $4)
           and ($5::bigint is null or d.change_xid > $5::bigint::text::xid8)
           and {after}
           {horizon}
         order by {order}
         limit $8"
    );
    // Audited: `sql` is built from the constant SELECT and the constant mode
    // fragments above only; all values are bound.
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(f.client_id)
        .bind(f.site_id)
        .bind(&f.status)
        .bind(f.updated_since)
        .bind(f.since_seq)
        .bind(after_seq)
        .bind(after_id)
        .bind(f.limit)
        .fetch_all(&mut **tx)
        .await?;
    rows.iter().map(device_row).collect()
}

/// One device with its inventory; `None` if unknown or out of scope.
pub async fn device_detail(tx: &mut Tx<'_>, id: Uuid) -> Result<Option<DeviceDetail>> {
    let sql = format!("{SELECT} where d.id = $1");
    // Audited: `sql` is built from the constant SELECT only; the id is bound.
    let Some(r) = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
    else {
        return Ok(None);
    };
    Ok(Some(DeviceDetail {
        row: device_row(&r)?,
        cpu_model: r.try_get("cpu_model")?,
        cpu_cores: r.try_get("cpu_cores")?,
        ram_bytes: r.try_get("ram_bytes")?,
        disk_total_bytes: r.try_get("disk_total_bytes")?,
        disk_free_bytes: r.try_get("disk_free_bytes")?,
        last_boot: r.try_get("last_boot")?,
        inventory: r.try_get("inventory")?,
        inventory_at: r.try_get("inventory_at")?,
        created_at: r.try_get("created_at")?,
    }))
}
