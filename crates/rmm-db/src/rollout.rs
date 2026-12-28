//! Staged rollout of an agent release: a few PCs, then more, then all.
//!
//! Agents ask for the newest release by themselves, so a stage is a limit on
//! how many of them are offered it. The first ones to ask get it, which means
//! they are online. A stage ends after [`SOAK_HOURS`] when most of its agents
//! updated; the rollout pauses when too many did not.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache.

use sqlx::Row;
use sqlx::types::Uuid;
use sqlx::types::chrono::{DateTime, Utc};

use crate::repo::{Result, Tx};

/// Percent of the active agents that each stage may reach.
pub const STAGES: [i64; 3] = [5, 25, 100];
/// Shortest time a stage lasts before the next one starts.
pub const SOAK_HOURS: i64 = 24;
/// An offered agent still on its old version after this long did not update.
pub const FAILED_AFTER_HOURS: i32 = 2;
/// The rollout pauses above this share of offered agents that did not update.
const MAX_FAILED_PERCENT: i64 = 10;

/// Where the rollout of one release stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// Index into [`STAGES`].
    pub stage: usize,
    /// When this stage began.
    pub stage_started_at: DateTime<Utc>,
    /// Why it is paused; `None` while it runs.
    pub paused_reason: Option<String>,
    /// Agents offered the release, without those an admin dismissed.
    pub offered: i64,
    /// Offered agents that now report another version than before.
    pub updated: i64,
    /// Offered agents that did not update in time.
    pub failed: i64,
}

/// What the answer to an agent is, and what changed on the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Offer the release.
    Offer,
    /// Not this agent's turn yet, or paused.
    Wait,
    /// This request found too many failures and paused the rollout.
    PausedNow,
}

/// What an admin does to a rollout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Offer the release to nobody.
    Pause,
    /// Go on, and stop counting the agents that failed so far.
    Resume,
    /// Skip the remaining stages.
    Everyone,
}

/// Start the rollout of a release that was just stored.
pub async fn start(tx: &mut Tx<'_>, release_seq: i64) -> Result<()> {
    sqlx::query("insert into msp.agent_rollout (release_seq) values ($1) on conflict do nothing")
        .bind(release_seq)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Progress of `release_seq`; `None` for a release without stages. With
/// `lock`, other callers wait until this transaction ends.
pub async fn progress(tx: &mut Tx<'_>, release_seq: i64, lock: bool) -> Result<Option<Progress>> {
    let sql = if lock {
        "select stage, stage_started_at, paused_reason from msp.agent_rollout
         where release_seq = $1 for update"
    } else {
        "select stage, stage_started_at, paused_reason from msp.agent_rollout
         where release_seq = $1"
    };
    let Some(r) = sqlx::query(sql)
        .bind(release_seq)
        .fetch_optional(&mut **tx)
        .await?
    else {
        return Ok(None);
    };
    // A separate statement, so that it sees what the previous lock holder wrote.
    let n = sqlx::query(
        "select count(*) as offered,
                count(*) filter (where a.version <> o.from_version) as updated,
                count(*) filter (where a.version = o.from_version
                    and o.offered_at < now() - make_interval(hours => $2)) as failed
         from tenant.agent_offer o join tenant.agent a on a.id = o.agent_id
         where o.release_seq = $1 and not o.dismissed and a.status = 'active'",
    )
    .bind(release_seq)
    .bind(FAILED_AFTER_HOURS)
    .fetch_one(&mut **tx)
    .await?;
    let stage: i16 = r.try_get("stage")?;
    Ok(Some(Progress {
        stage: usize::try_from(stage).unwrap_or(0).min(STAGES.len() - 1),
        stage_started_at: r.try_get("stage_started_at")?,
        paused_reason: r.try_get("paused_reason")?,
        offered: n.try_get("offered")?,
        updated: n.try_get("updated")?,
        failed: n.try_get("failed")?,
    }))
}

/// Reported version of an active agent.
pub async fn agent_version(tx: &mut Tx<'_>, agent_id: Uuid) -> Result<Option<String>> {
    sqlx::query_scalar("select version from tenant.agent where id = $1 and status = 'active'")
        .bind(agent_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(Into::into)
}

/// Whether `agent_id` was ever offered `release_seq`.
pub async fn was_offered(tx: &mut Tx<'_>, release_seq: i64, agent_id: Uuid) -> Result<bool> {
    sqlx::query_scalar(
        "select exists (select from tenant.agent_offer where release_seq = $1 and agent_id = $2)",
    )
    .bind(release_seq)
    .bind(agent_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(Into::into)
}

/// Newest release before `release_seq` that every agent may have, as
/// `(seq, envelope)`.
pub async fn for_everyone_before(
    tx: &mut Tx<'_>,
    release_seq: i64,
) -> Result<Option<(i64, Vec<u8>)>> {
    let row = sqlx::query(
        "select t.seq, t.envelope from msp.trust_artifact t
         left join msp.agent_rollout r on r.release_seq = t.seq
         where t.kind = 'release' and t.seq < $1
           and (r.release_seq is null or (r.stage = $2 and r.paused_reason is null))
         order by t.seq desc limit 1",
    )
    .bind(release_seq)
    .bind(i16::try_from(STAGES.len() - 1).unwrap_or(0))
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|r| Ok((r.try_get("seq")?, r.try_get("envelope")?)))
        .transpose()
}

/// Decide whether `agent_id`, which runs an older version, is offered
/// `release_seq` now.
pub async fn decide(tx: &mut Tx<'_>, release_seq: i64, agent_id: Uuid) -> Result<Decision> {
    let Some(p) = progress(tx, release_seq, true).await? else {
        return Ok(Decision::Offer);
    };
    if p.paused_reason.is_some() {
        return Ok(Decision::Wait);
    }
    if p.failed * 100 > p.offered * MAX_FAILED_PERCENT {
        let reason = format!("{} of {} PCs did not update", p.failed, p.offered);
        set(tx, release_seq, p.stage, Some(&reason)).await?;
        return Ok(Decision::PausedNow);
    }
    if was_offered(tx, release_seq, agent_id).await? {
        return Ok(Decision::Offer);
    }

    let active: i64 =
        sqlx::query_scalar("select count(*) from tenant.agent where status = 'active'")
            .fetch_one(&mut **tx)
            .await?;
    let has_room = |stage: usize| {
        let percent = STAGES[stage];
        // Rounded up, so the first stage has at least one PC.
        percent == 100 || p.offered < (active * percent + 99) / 100
    };
    if !has_room(p.stage) {
        let soaked = (Utc::now() - p.stage_started_at).num_hours() >= SOAK_HOURS;
        if !soaked || p.updated * 2 < p.offered {
            return Ok(Decision::Wait);
        }
        // Not past the last stage: that one always has room.
        set(tx, release_seq, p.stage + 1, None).await?;
        if !has_room(p.stage + 1) {
            return Ok(Decision::Wait);
        }
    }
    sqlx::query(
        "insert into tenant.agent_offer (release_seq, agent_id, client_id, from_version)
         select $1, id, client_id, version from tenant.agent where id = $2",
    )
    .bind(release_seq)
    .bind(agent_id)
    .execute(&mut **tx)
    .await?;
    Ok(Decision::Offer)
}

/// Set the stage, whose clock restarts only when it changes, and the pause.
async fn set(tx: &mut Tx<'_>, release_seq: i64, stage: usize, paused: Option<&str>) -> Result<()> {
    sqlx::query(
        "update msp.agent_rollout set stage = $2, paused_reason = $3,
                stage_started_at = case when stage = $2 then stage_started_at else now() end
         where release_seq = $1",
    )
    .bind(release_seq)
    .bind(i16::try_from(stage).unwrap_or(0))
    .bind(paused)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Apply an admin's change. `false` when the release has no stages.
pub async fn change(tx: &mut Tx<'_>, release_seq: i64, change: Change) -> Result<bool> {
    let Some(p) = progress(tx, release_seq, true).await? else {
        return Ok(false);
    };
    match change {
        Change::Pause => set(tx, release_seq, p.stage, Some("paused by an admin")).await?,
        Change::Resume | Change::Everyone => {
            let stage = if change == Change::Everyone {
                STAGES.len() - 1
            } else {
                p.stage
            };
            set(tx, release_seq, stage, None).await?;
            sqlx::query(
                "update tenant.agent_offer o set dismissed = true from tenant.agent a
                 where o.release_seq = $1 and a.id = o.agent_id and a.version = o.from_version
                   and o.offered_at < now() - make_interval(hours => $2)",
            )
            .bind(release_seq)
            .bind(FAILED_AFTER_HOURS)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(true)
}
