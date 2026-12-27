//! Unsigned catalog action drafts and their state changes.

use sqlx::Row;
use sqlx::postgres::PgRow;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

use crate::repo::{Result, Tx};

/// A stored draft.
#[derive(Debug, Clone)]
pub struct DraftRow {
    /// Draft id.
    pub id: Uuid,
    /// Action id in the draft (empty until set).
    pub action_id: String,
    /// `draft`, `submitted` or `published`.
    pub state: String,
    /// Incremented by every change.
    pub revision: i32,
    /// The draft JSON.
    pub definition: JsonValue,
    /// Version assigned on submit.
    pub version: Option<i32>,
    /// Canonical bytes to sign, frozen on submit.
    pub payload: Option<Vec<u8>>,
    /// SHA-256 of `payload`.
    pub content_id: Option<Vec<u8>>,
    /// Who created it.
    pub author: String,
    /// Who changed it last.
    pub updated_by: String,
    /// Why it was last rejected.
    pub reject_reason: Option<String>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Time of the last change.
    pub updated_at: DateTime<Utc>,
}

fn row(r: &PgRow) -> std::result::Result<DraftRow, sqlx::Error> {
    Ok(DraftRow {
        id: r.try_get("id")?,
        action_id: r.try_get("action_id")?,
        state: r.try_get("state")?,
        revision: r.try_get("revision")?,
        definition: r.try_get("definition")?,
        version: r.try_get("version")?,
        payload: r.try_get("payload")?,
        content_id: r.try_get("content_id")?,
        author: r.try_get("author")?,
        updated_by: r.try_get("updated_by")?,
        reject_reason: r.try_get("reject_reason")?,
        created_at: r.try_get("created_at")?,
        updated_at: r.try_get("updated_at")?,
    })
}

/// Create a draft.
pub async fn insert(
    tx: &mut Tx<'_>,
    action_id: &str,
    definition: &JsonValue,
    actor: &str,
) -> Result<DraftRow> {
    let r = sqlx::query(
        "insert into msp.action_draft (action_id, definition, author, updated_by)
         values ($1, $2, $3, $3) returning *",
    )
    .bind(action_id)
    .bind(definition)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await?;
    Ok(row(&r)?)
}

/// One draft; `lock` holds the row until the transaction ends.
pub async fn get(tx: &mut Tx<'_>, id: Uuid, lock: bool) -> Result<Option<DraftRow>> {
    let q = if lock {
        sqlx::query("select * from msp.action_draft where id = $1 for update")
    } else {
        sqlx::query("select * from msp.action_draft where id = $1")
    };
    let r = q.bind(id).fetch_optional(&mut **tx).await?;
    Ok(r.as_ref().map(row).transpose()?)
}

/// The most recently changed drafts, newest first.
pub async fn list(tx: &mut Tx<'_>, limit: i64) -> Result<Vec<DraftRow>> {
    let rows = sqlx::query("select * from msp.action_draft order by updated_at desc, id limit $1")
        .bind(limit)
        .fetch_all(&mut **tx)
        .await?;
    Ok(rows
        .iter()
        .map(row)
        .collect::<std::result::Result<_, sqlx::Error>>()?)
}

/// Replace the content of an editable draft and clear its rejection.
pub async fn save(
    tx: &mut Tx<'_>,
    id: Uuid,
    action_id: &str,
    definition: &JsonValue,
    actor: &str,
) -> Result<DraftRow> {
    let r = sqlx::query(
        "update msp.action_draft set action_id = $2, definition = $3, updated_by = $4,
                reject_reason = null, revision = revision + 1, updated_at = now()
         where id = $1 and state = 'draft' returning *",
    )
    .bind(id)
    .bind(action_id)
    .bind(definition)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await?;
    Ok(row(&r)?)
}

/// Freeze a draft for signing. `None` when another draft of the same action
/// is already submitted.
pub async fn submit(
    tx: &mut Tx<'_>,
    id: Uuid,
    version: i32,
    payload: &[u8],
    content_id: &[u8],
    actor: &str,
) -> Result<Option<DraftRow>> {
    let res = sqlx::query(
        "update msp.action_draft set state = 'submitted', version = $2, payload = $3,
                content_id = $4, updated_by = $5, reject_reason = null,
                revision = revision + 1, updated_at = now()
         where id = $1 and state = 'draft' returning *",
    )
    .bind(id)
    .bind(version)
    .bind(payload)
    .bind(content_id)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await;
    match res {
        Ok(r) => Ok(Some(row(&r)?)),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Return a submitted draft to editing, with a reason when it was rejected.
pub async fn reopen(
    tx: &mut Tx<'_>,
    id: Uuid,
    reason: Option<&str>,
    actor: &str,
) -> Result<DraftRow> {
    let r = sqlx::query(
        "update msp.action_draft set state = 'draft', version = null, payload = null,
                content_id = null, updated_by = $3, reject_reason = $2,
                revision = revision + 1, updated_at = now()
         where id = $1 and state = 'submitted' returning *",
    )
    .bind(id)
    .bind(reason)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await?;
    Ok(row(&r)?)
}

/// Mark the submitted draft with this content id published, if there is one.
pub async fn mark_published(tx: &mut Tx<'_>, content_id: &[u8], actor: &str) -> Result<()> {
    sqlx::query(
        "update msp.action_draft set state = 'published', updated_by = $2,
                revision = revision + 1, updated_at = now()
         where content_id = $1 and state = 'submitted'",
    )
    .bind(content_id)
    .bind(actor)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Delete a draft that is still editable.
pub async fn delete(tx: &mut Tx<'_>, id: Uuid) -> Result<()> {
    sqlx::query("delete from msp.action_draft where id = $1 and state = 'draft'")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Serialize version assignment and uploads of one action until the
/// transaction ends.
pub async fn lock_action(tx: &mut Tx<'_>, action_id: &str) -> Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended('rmm.catalog:' || $1, 0))")
        .bind(action_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// `(version, content_id, envelope)` of every stored definition of an action,
/// newest version first.
pub async fn definitions_of(
    tx: &mut Tx<'_>,
    action_id: &str,
) -> Result<Vec<(i32, Vec<u8>, Vec<u8>)>> {
    let rows = sqlx::query(
        "select version, content_id, envelope from msp.action_definition
         where id = $1 order by version desc, uploaded_at desc",
    )
    .bind(action_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Ok((r.try_get(0)?, r.try_get(1)?, r.try_get(2)?)))
        .collect::<std::result::Result<_, sqlx::Error>>()?)
}
