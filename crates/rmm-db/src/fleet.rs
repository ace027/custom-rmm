//! Fleet reads for administrators: agents with their reported version and the
//! number of active agents per version.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache.

use sqlx::Row;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};

use crate::repo::{Result, Tx};

/// Page size when the caller gives none.
pub const DEFAULT_LIMIT: i64 = 100;
/// Largest page size.
pub const MAX_LIMIT: i64 = 500;

/// Filters and paging of [`list_agents`]; `None` filters match everything.
#[derive(Debug, Clone, Default)]
pub struct AgentFilter {
    /// Only agents of this client.
    pub client_id: Option<Uuid>,
    /// Only agents reporting exactly this version.
    pub version: Option<String>,
    /// Only agents in this status.
    pub status: Option<String>,
    /// Page size, clamped to `1..=MAX_LIMIT`; default `DEFAULT_LIMIT`.
    pub limit: Option<i64>,
    /// Rows to skip; negative counts as 0.
    pub offset: Option<i64>,
}

/// One agent with its device's hostname.
#[derive(Debug, Clone)]
pub struct AgentRow {
    /// Agent id.
    pub agent_id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Device the agent runs on.
    pub device_id: Uuid,
    /// Hostname recorded for the device.
    pub hostname: Option<String>,
    /// Agent status.
    pub status: String,
    /// Last reported agent version.
    pub version: String,
    /// When the version was last reported.
    pub version_reported_at: Option<DateTime<Utc>>,
    /// Last time the agent was seen.
    pub last_seen: Option<DateTime<Utc>>,
}

/// A page of agents (newest enrollment first) and the total matching the
/// filters.
pub async fn list_agents(tx: &mut Tx<'_>, f: &AgentFilter) -> Result<(Vec<AgentRow>, i64)> {
    let limit = f.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let offset = f.offset.unwrap_or(0).max(0);
    let total: i64 = sqlx::query_scalar(
        "select count(*) from tenant.agent a
         where ($1::uuid is null or a.client_id = $1)
           and ($2::text is null or a.version = $2)
           and ($3::text is null or a.status = $3)",
    )
    .bind(f.client_id)
    .bind(&f.version)
    .bind(&f.status)
    .fetch_one(&mut **tx)
    .await?;
    let rows = sqlx::query(
        "select a.id, a.client_id, a.device_id, d.hostname, a.status, a.version,
                a.version_reported_at, a.last_seen
         from tenant.agent a left join tenant.device d on d.id = a.device_id
         where ($1::uuid is null or a.client_id = $1)
           and ($2::text is null or a.version = $2)
           and ($3::text is null or a.status = $3)
         order by a.enrolled_at desc, a.id
         limit $4 offset $5",
    )
    .bind(f.client_id)
    .bind(&f.version)
    .bind(&f.status)
    .bind(limit)
    .bind(offset)
    .fetch_all(&mut **tx)
    .await?;
    let agents = rows
        .iter()
        .map(|r| {
            Ok(AgentRow {
                agent_id: r.try_get("id")?,
                client_id: r.try_get("client_id")?,
                device_id: r.try_get("device_id")?,
                hostname: r.try_get("hostname")?,
                status: r.try_get("status")?,
                version: r.try_get("version")?,
                version_reported_at: r.try_get("version_reported_at")?,
                last_seen: r.try_get("last_seen")?,
            })
        })
        .collect::<Result<_>>()?;
    Ok((agents, total))
}

/// `(version, count)` over active agents, by version.
pub async fn version_counts(tx: &mut Tx<'_>) -> Result<Vec<(String, i64)>> {
    let rows = sqlx::query(
        "select version, count(*) as n from tenant.agent
         where status = 'active' group by version order by version",
    )
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| Ok((r.try_get("version")?, r.try_get("n")?)))
        .collect()
}
