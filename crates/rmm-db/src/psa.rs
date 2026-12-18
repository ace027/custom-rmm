//! PSA-keyed client and site upsert (versioned, idempotent) and offboarding.

use sqlx::postgres::PgRow;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::{Row, query};

use crate::repo::{AgentRow, Result, Tx};

/// Client as exposed to the PSA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientRow {
    /// Client id.
    pub id: Uuid,
    /// PSA company id.
    pub psa_company_id: Option<String>,
    /// Display name.
    pub name: String,
    /// `active` or `disabled`.
    pub status: String,
    /// Optimistic version.
    pub version: i64,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// Site as exposed to the PSA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteRow {
    /// Site id.
    pub id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// PSA site id.
    pub psa_site_id: Option<String>,
    /// Display name.
    pub name: String,
    /// IANA timezone.
    pub timezone: String,
    /// Optimistic version.
    pub version: i64,
    /// Last change.
    pub updated_at: DateTime<Utc>,
}

/// Outcome of an upsert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upsert<T> {
    /// A new row was inserted at version 1.
    Created(T),
    /// The row changed and its version was bumped.
    Updated(T),
    /// The body matched the stored row; nothing was written.
    Unchanged(T),
    /// `if_match` did not equal the stored version.
    VersionMismatch {
        /// Stored version.
        current: i64,
    },
}

const CLIENT_COLS: &str = "id, psa_company_id, name, status, version, updated_at";
const SITE_COLS: &str = "id, client_id, psa_site_id, name, timezone, version, updated_at";

fn client_row(r: &PgRow) -> Result<ClientRow> {
    Ok(ClientRow {
        id: r.try_get("id")?,
        psa_company_id: r.try_get("psa_company_id")?,
        name: r.try_get("name")?,
        status: r.try_get("status")?,
        version: r.try_get("version")?,
        updated_at: r.try_get("updated_at")?,
    })
}

fn site_row(r: &PgRow) -> Result<SiteRow> {
    Ok(SiteRow {
        id: r.try_get("id")?,
        client_id: r.try_get("client_id")?,
        psa_site_id: r.try_get("psa_site_id")?,
        name: r.try_get("name")?,
        timezone: r.try_get("timezone")?,
        version: r.try_get("version")?,
        updated_at: r.try_get("updated_at")?,
    })
}

/// Resolve a PSA company id to a client id (call under a service scope).
pub async fn client_id_by_psa(tx: &mut Tx<'_>, psa_company_id: &str) -> Result<Option<Uuid>> {
    Ok(
        query("select id from tenant.client where psa_company_id = $1")
            .bind(psa_company_id)
            .fetch_optional(&mut **tx)
            .await?
            .map(|r| r.get("id")),
    )
}

/// Resolve a PSA site id to `(site id, client id)` (call under a service scope).
pub async fn site_owner_by_psa(tx: &mut Tx<'_>, psa_site_id: &str) -> Result<Option<(Uuid, Uuid)>> {
    Ok(
        query("select id, client_id from tenant.site where psa_site_id = $1")
            .bind(psa_site_id)
            .fetch_optional(&mut **tx)
            .await?
            .map(|r| (r.get("id"), r.get("client_id"))),
    )
}

/// Insert or update the client with this PSA id; a new row gets `id`.
pub async fn upsert_client(
    tx: &mut Tx<'_>,
    id: Uuid,
    psa_company_id: &str,
    name: &str,
    status: Option<&str>,
    if_match: Option<i64>,
) -> Result<Upsert<ClientRow>> {
    let select =
        format!("select {CLIENT_COLS} from tenant.client where psa_company_id = $1 for update");
    // Audited: only compile-time column constants are interpolated.
    let mut existing = query(sqlx::AssertSqlSafe(select.clone()))
        .bind(psa_company_id)
        .fetch_optional(&mut **tx)
        .await?;
    if existing.is_none() {
        if if_match.is_some() {
            return Ok(Upsert::VersionMismatch { current: 0 });
        }
        let inserted = query(sqlx::AssertSqlSafe(format!(
            "insert into tenant.client(id, psa_company_id, name, status)
             values ($1, $2, $3, coalesce($4, 'active'))
             on conflict (psa_company_id) do nothing returning {CLIENT_COLS}"
        )))
        .bind(id)
        .bind(psa_company_id)
        .bind(name)
        .bind(status)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(row) = inserted {
            return Ok(Upsert::Created(client_row(&row)?));
        }
        // Lost a race with a concurrent insert: it is committed now, lock it.
        existing = query(sqlx::AssertSqlSafe(select))
            .bind(psa_company_id)
            .fetch_optional(&mut **tx)
            .await?;
    }
    let cur = client_row(&existing.ok_or(sqlx::Error::RowNotFound)?)?;
    if if_match.is_some_and(|v| v != cur.version) {
        return Ok(Upsert::VersionMismatch {
            current: cur.version,
        });
    }
    if cur.name == name && status.is_none_or(|s| s == cur.status) {
        return Ok(Upsert::Unchanged(cur));
    }
    let row = query(sqlx::AssertSqlSafe(format!(
        "update tenant.client set name = $2, status = coalesce($3, status),
         version = version + 1, updated_at = now() where id = $1 returning {CLIENT_COLS}"
    )))
    .bind(cur.id)
    .bind(name)
    .bind(status)
    .fetch_one(&mut **tx)
    .await?;
    Ok(Upsert::Updated(client_row(&row)?))
}

/// Insert or update the site with this PSA id under `client_id`; a new row gets `site_id`.
/// The caller checks `site_owner_by_psa` first: a site is never moved between clients.
pub async fn upsert_site(
    tx: &mut Tx<'_>,
    client_id: Uuid,
    site_id: Uuid,
    psa_site_id: &str,
    name: &str,
    timezone: Option<&str>,
    if_match: Option<i64>,
) -> Result<Upsert<SiteRow>> {
    let select = format!(
        "select {SITE_COLS} from tenant.site where psa_site_id = $1 and client_id = $2 for update"
    );
    // Audited: only compile-time column constants are interpolated.
    let mut existing = query(sqlx::AssertSqlSafe(select.clone()))
        .bind(psa_site_id)
        .bind(client_id)
        .fetch_optional(&mut **tx)
        .await?;
    if existing.is_none() {
        if if_match.is_some() {
            return Ok(Upsert::VersionMismatch { current: 0 });
        }
        let inserted = query(sqlx::AssertSqlSafe(format!(
            "insert into tenant.site(id, client_id, psa_site_id, name, timezone)
             values ($1, $2, $3, $4, coalesce($5, 'UTC'))
             on conflict (psa_site_id) do nothing returning {SITE_COLS}"
        )))
        .bind(site_id)
        .bind(client_id)
        .bind(psa_site_id)
        .bind(name)
        .bind(timezone)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(row) = inserted {
            return Ok(Upsert::Created(site_row(&row)?));
        }
        existing = query(sqlx::AssertSqlSafe(select))
            .bind(psa_site_id)
            .bind(client_id)
            .fetch_optional(&mut **tx)
            .await?;
    }
    let cur = site_row(&existing.ok_or(sqlx::Error::RowNotFound)?)?;
    if if_match.is_some_and(|v| v != cur.version) {
        return Ok(Upsert::VersionMismatch {
            current: cur.version,
        });
    }
    if cur.name == name && timezone.is_none_or(|t| t == cur.timezone) {
        return Ok(Upsert::Unchanged(cur));
    }
    let row = query(sqlx::AssertSqlSafe(format!(
        "update tenant.site set name = $2, timezone = coalesce($3, timezone),
         version = version + 1, updated_at = now() where id = $1 returning {SITE_COLS}"
    )))
    .bind(cur.id)
    .bind(name)
    .bind(timezone)
    .fetch_one(&mut **tx)
    .await?;
    Ok(Upsert::Updated(site_row(&row)?))
}

/// Disable the client (version bump only if it was not already disabled) and revoke its
/// `active`/`suspect_clone` agents, returning them plus already-`revoked` ones so a retry
/// after a failed kick publish republishes it. Deletes nothing.
pub async fn offboard_client(tx: &mut Tx<'_>, client_id: Uuid) -> Result<Vec<AgentRow>> {
    query(
        "update tenant.client set status = 'disabled', version = version + 1, updated_at = now()
         where id = $1 and status <> 'disabled'",
    )
    .bind(client_id)
    .execute(&mut **tx)
    .await?;
    // Tokens issued before the offboard must not enroll new agents.
    query("update tenant.enrollment_token set revoked = true where client_id = $1 and not revoked")
        .bind(client_id)
        .execute(&mut **tx)
        .await?;
    let rows = query(
        "update tenant.agent set status = 'revoked'
         where client_id = $1 and status in ('active', 'suspect_clone', 'revoked')
         returning id, client_id, device_id, status, nkey",
    )
    .bind(client_id)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(AgentRow {
                id: r.try_get("id")?,
                client_id: r.try_get("client_id")?,
                device_id: r.try_get("device_id")?,
                status: r.try_get("status")?,
                nkey: r.try_get("nkey")?,
            })
        })
        .collect()
}
