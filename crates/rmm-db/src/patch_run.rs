//! Installation runs: which devices are due, what is installed and how it
//! ended.
//!
//! Queries are runtime-checked (`sqlx::query`) so they need no entry in the
//! offline `.sqlx` cache.

use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::{JsonValue, Uuid};

use crate::repo::{Result, Tx, insert_audit};

/// Most attempts to reach a device in one window.
const MAX_ATTEMPTS: i64 = 3;
/// A device is left alone when less than this is left of its window.
const MIN_LEFT_MINUTES: i32 = 20;
/// A run not started this long after it was issued never will be: the command
/// has expired (after 10 minutes).
const START_MINUTES: i32 = 15;
/// How long after the window a running installation may still report.
const REPORT_HOURS: i32 = 6;

/// A device whose window is open and that has something to do.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DueDevice {
    /// Device.
    pub device_id: Uuid,
    /// Its newest agent.
    pub agent_id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Operating system family.
    pub os_family: String,
    /// Version of the agent.
    pub agent_version: String,
    /// Start of the window.
    pub window_starts_at: DateTime<Utc>,
    /// End of the window.
    pub window_ends_at: DateTime<Utc>,
    /// Whether the schedule allows a restart.
    pub restart_allowed: bool,
}

/// Online devices of active clients inside an open window of an enabled and
/// confirmed schedule, with an approved update (or an allowed restart that is waiting),
/// and without a run in this window. A run the agent never started does not
/// count, up to a few times. Those with the least time left come first. With
/// `only`, looks at that device alone.
pub async fn due(tx: &mut Tx<'_>, only: Option<Uuid>) -> Result<Vec<DueDevice>> {
    Ok(sqlx::query_as(
        "select d.id as device_id, a.id as agent_id, d.client_id, d.os_family,
                a.version as agent_version, w.starts_at as window_starts_at,
                w.ends_at as window_ends_at, p.restart = 'if_needed' as restart_allowed
         from tenant.device d
         join tenant.client c on c.id = d.client_id and c.status = 'active'
         join lateral (
             select id, version, status from tenant.agent
             where device_id = d.id and status <> 'superseded'
             order by enrolled_at desc limit 1
         ) a on a.status = 'active'
         join lateral (
             select * from tenant.patch_policy p
             where p.client_id = d.client_id and (p.site_id = d.site_id or p.site_id is null)
             order by p.site_id nulls last limit 1
         ) p on p.enabled and p.install_confirmed_at is not null
         join lateral tenant.patch_window(
             p.days, p.start_time, p.duration_minutes, p.timezone, now()) w
             on w.starts_at <= now() and w.ends_at >= now() + make_interval(mins => $1)
         where d.status = 'active' and d.os_family = 'windows' and d.offline_since is null
           and ($3::uuid is null or d.id = $3)
           and (exists (select 1 from tenant.device_update_state s
                        where s.device_id = d.id and s.state in ('approved', 'approved_by_rule')
                          and (s.source <> 'winget' or p.winget_enabled))
                or (p.restart = 'if_needed'
                    and exists (select 1 from tenant.device_update_scan s
                                where s.device_id = d.id and s.restart_required)))
           and not exists (select 1 from tenant.patch_run r
                           where r.device_id = d.id
                             and (r.status in ('queued', 'running')
                                  or (r.window_starts_at = w.starts_at and r.status <> 'expired')))
           and (select count(*) from tenant.patch_run r
                where r.device_id = d.id and r.window_starts_at = w.starts_at) < $2
         order by w.ends_at, d.id",
    )
    .bind(MIN_LEFT_MINUTES)
    .bind(MAX_ATTEMPTS)
    .bind(only)
    .fetch_all(&mut **tx)
    .await?)
}

/// An update that may be installed.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ApprovedUpdate {
    /// `windows` or `winget`.
    pub source: String,
    /// Key within the source.
    pub update_key: String,
    /// Name shown to people.
    pub title: String,
}

/// The approved updates a device is missing, the most urgent first. App
/// updates count only where winget is turned on.
pub async fn approved_updates(tx: &mut Tx<'_>, device_id: Uuid) -> Result<Vec<ApprovedUpdate>> {
    Ok(sqlx::query_as(
        "select u.source, u.update_key, u.title
         from tenant.device_update u
         join tenant.device_update_state s using (device_id, source, update_key)
         where u.device_id = $1 and s.state in ('approved', 'approved_by_rule')
           and (u.source <> 'winget' or coalesce(
               (select p.winget_enabled from tenant.patch_policy p
                where p.client_id = s.client_id and (p.site_id = s.site_id or p.site_id is null)
                order by p.site_id nulls last limit 1), false))
         order by (u.classification in ('security', 'critical')) desc,
                  u.released_at nulls last, u.source, u.update_key",
    )
    .bind(device_id)
    .fetch_all(&mut **tx)
    .await?)
}

/// Whether app updates through winget are turned on for the device.
pub async fn winget_enabled(tx: &mut Tx<'_>, device_id: Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "select p.winget_enabled from tenant.device d
         join tenant.patch_policy p
           on p.client_id = d.client_id and (p.site_id = d.site_id or p.site_id is null)
         where d.id = $1 order by p.site_id nulls last limit 1",
    )
    .bind(device_id)
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(false))
}

/// Claim an online device that uses winget and was not asked for its app
/// updates in the last day: `(device, client, agent)`.
pub async fn claim_winget_scan(tx: &mut Tx<'_>) -> Result<Option<(Uuid, Uuid, Uuid)>> {
    Ok(sqlx::query_as(
        "with due as (
             select d.id, d.client_id, a.id as agent_id
             from tenant.device d
             join tenant.client c on c.id = d.client_id and c.status = 'active'
             join lateral (
                 select id, status from tenant.agent
                 where device_id = d.id and status <> 'superseded'
                 order by enrolled_at desc limit 1
             ) a on a.status = 'active'
             join lateral (
                 select winget_enabled from tenant.patch_policy p
                 where p.client_id = d.client_id and (p.site_id = d.site_id or p.site_id is null)
                 order by p.site_id nulls last limit 1
             ) p on p.winget_enabled
             left join tenant.winget_scan_request r on r.device_id = d.id
             where d.status = 'active' and d.os_family = 'windows' and d.offline_since is null
               and (r.requested_at is null or r.requested_at < now() - interval '1 day')
             order by r.requested_at nulls first, d.id limit 1
         ), claimed as (
             insert into tenant.winget_scan_request as r (device_id, client_id)
             select id, client_id from due
             on conflict (device_id) do update
                 set client_id = excluded.client_id, requested_at = now()
                 where r.requested_at < now() - interval '1 day'
             returning device_id
         )
         select due.id, due.client_id, due.agent_id
         from due join claimed on claimed.device_id = due.id",
    )
    .fetch_optional(&mut **tx)
    .await?)
}

/// Record a queued run. False when the device already has one under way.
pub async fn insert(
    tx: &mut Tx<'_>,
    id: Uuid,
    d: &DueDevice,
    updates: &[ApprovedUpdate],
) -> Result<bool> {
    let n = sqlx::query(
        "insert into tenant.patch_run
           (id, client_id, device_id, agent_id, window_starts_at, window_ends_at, restart_allowed)
         values ($1, $2, $3, $4, $5, $6, $7)
         on conflict (device_id) where status in ('queued', 'running') do nothing",
    )
    .bind(id)
    .bind(d.client_id)
    .bind(d.device_id)
    .bind(d.agent_id)
    .bind(d.window_starts_at)
    .bind(d.window_ends_at)
    .bind(d.restart_allowed)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Ok(false);
    }
    let col = |f: fn(&ApprovedUpdate) -> &String| updates.iter().map(f).collect::<Vec<_>>();
    sqlx::query(
        "insert into tenant.patch_run_update (run_id, source, update_key, client_id, title)
         select $1, u.source, u.key, $2, u.title
         from unnest($3::text[], $4::text[], $5::text[]) as u(source, key, title)",
    )
    .bind(id)
    .bind(d.client_id)
    .bind(col(|u| &u.source))
    .bind(col(|u| &u.update_key))
    .bind(col(|u| &u.title))
    .execute(&mut **tx)
    .await?;
    Ok(true)
}

/// Record the command that starts the run.
pub async fn set_command(tx: &mut Tx<'_>, id: Uuid, cmd_id: Uuid) -> Result<()> {
    sqlx::query("update tenant.patch_run set cmd_id = $2 where id = $1")
        .bind(id)
        .bind(cmd_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Bring runs up to date with the actions that start them, and give up on
/// those that will not be heard of again. Returns how many ended.
pub async fn settle(tx: &mut Tx<'_>, actor: &str) -> Result<usize> {
    sqlx::query(
        "update tenant.patch_run r set status = 'running'
         from tenant.action_run a
         where a.cmd_id = r.cmd_id and r.status = 'queued' and a.status = 'succeeded'",
    )
    .execute(&mut **tx)
    .await?;
    let ended: Vec<(Uuid, Uuid, JsonValue)> = sqlx::query_as(
        "update tenant.patch_run r
         set status = e.status, error = e.error, finished_at = now()
         from (
             select r.id, 'failed' as status,
                    left(coalesce(
                        (select s->>'detail' from jsonb_array_elements(
                             case jsonb_typeof(a.stages) when 'array' then a.stages else '[]' end) s
                         where s->>'ok' = 'false' limit 1),
                        a.reason, 'the agent could not start installing'), 512) as error
             from tenant.patch_run r join tenant.action_run a on a.cmd_id = r.cmd_id
             where r.status = 'queued' and a.status in ('failed', 'rolled_back', 'rejected')
               and a.reason is distinct from 'expired'
             union all
             select r.id, 'expired', 'the device did not start installing in time'
             from tenant.patch_run r left join tenant.action_run a on a.cmd_id = r.cmd_id
             where r.status = 'queued'
               and (a.reason = 'expired'
                    or (r.created_at < now() - make_interval(mins => $1)
                        and coalesce(a.status, 'queued') in ('queued', 'expired')))
             union all
             select r.id, 'failed', 'the device did not report how it ended'
             from tenant.patch_run r
             where r.status = 'running'
               and r.window_ends_at < now() - make_interval(hours => $2)
         ) e
         where r.id = e.id and r.status in ('queued', 'running')
         returning r.id, r.client_id,
             jsonb_build_object('status', r.status, 'error', r.error)",
    )
    .bind(START_MINUTES)
    .bind(REPORT_HOURS)
    .fetch_all(&mut **tx)
    .await?;
    for (id, client_id, detail) in &ended {
        insert_audit(
            tx,
            actor,
            "patch.run_finished",
            Some(*client_id),
            &format!("patch_run:{id}"),
            detail,
        )
        .await?;
    }
    Ok(ended.len())
}

/// The agent's report about a run, ready to store.
#[derive(Debug, Clone)]
pub struct RunReport {
    /// The run.
    pub run_id: Uuid,
    /// When it ended.
    pub at: DateTime<Utc>,
    /// Why it stopped early.
    pub error: Option<String>,
    /// `none`, `pending` or `restarting`.
    pub restart: &'static str,
    /// Outcomes as a JSON array of `rmm_proto::patch::InstallResult`.
    pub results: JsonValue,
}

/// Store the report of `agent_id` about its run. The first report wins, also
/// over a run that was given up on. False when there is no such run of this
/// agent or it was reported before.
pub async fn finish(tx: &mut Tx<'_>, agent_id: Uuid, r: &RunReport) -> Result<bool> {
    let client_id: Option<Uuid> = sqlx::query_scalar(
        "update tenant.patch_run set reported_at = now()
         where id = $1 and agent_id = $2 and reported_at is null returning client_id",
    )
    .bind(r.run_id)
    .bind(agent_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(client_id) = client_id else {
        return Ok(false);
    };
    // Outcomes of updates that were not part of the run are ignored.
    sqlx::query(
        "update tenant.patch_run_update u set outcome = x.outcome, error = x.error
         from jsonb_to_recordset($2) as x(source text, key text, outcome text, error text)
         where u.run_id = $1 and u.source = x.source and u.update_key = x.key",
    )
    .bind(r.run_id)
    .bind(&r.results)
    .execute(&mut **tx)
    .await?;
    let detail: JsonValue = sqlx::query_scalar(
        "with n as (
             select count(*) filter (where outcome in ('installed', 'not_needed')) as done,
                    count(*) filter (where outcome = 'installed') as installed,
                    count(*) filter (where outcome = 'failed') as failed,
                    count(*) as total
             from tenant.patch_run_update where run_id = $1)
         update tenant.patch_run r
         set status = case
                 when n.done = n.total and $2::text is null then 'succeeded'
                 when n.installed = 0 and (n.failed > 0 or $2 is not null) then 'failed'
                 else 'partial' end,
             error = $2, restart = $3, finished_at = $4
         from n where r.id = $1
         returning jsonb_build_object('status', r.status, 'installed', n.installed,
             'failed', n.failed, 'updates', n.total, 'restart', r.restart, 'error', r.error)",
    )
    .bind(r.run_id)
    .bind(r.error.as_deref())
    .bind(r.restart)
    .bind(r.at)
    .fetch_one(&mut **tx)
    .await?;
    insert_audit(
        tx,
        &format!("agent:{agent_id}"),
        "patch.run_finished",
        Some(client_id),
        &format!("patch_run:{}", r.run_id),
        &detail,
    )
    .await?;
    Ok(true)
}

/// One run with its counts.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunRow {
    /// Run id.
    pub id: Uuid,
    /// Owning client.
    pub client_id: Uuid,
    /// Device.
    pub device_id: Uuid,
    /// Its hostname.
    pub hostname: String,
    /// The action run that started it.
    pub cmd_id: Option<Uuid>,
    /// `queued`, `running`, `succeeded`, `partial`, `failed` or `expired`.
    pub status: String,
    /// Start of the window.
    pub window_starts_at: DateTime<Utc>,
    /// End of the window.
    pub window_ends_at: DateTime<Utc>,
    /// Whether the schedule allowed a restart.
    pub restart_allowed: bool,
    /// `none`, `pending` or `restarting`, once reported.
    pub restart: Option<String>,
    /// Why it failed or stopped early.
    pub error: Option<String>,
    /// When it was issued.
    pub created_at: DateTime<Utc>,
    /// When it ended.
    pub finished_at: Option<DateTime<Utc>>,
    /// Updates in the run.
    pub total: i64,
    /// Updates installed.
    pub installed: i64,
    /// Updates that failed.
    pub failed: i64,
}

/// Filters and keyset position of [`list`].
#[derive(Debug, Clone, Default)]
pub struct RunFilter {
    /// Only runs of this client.
    pub client_id: Option<Uuid>,
    /// Only runs of this device.
    pub device_id: Option<Uuid>,
    /// Only this run.
    pub run_id: Option<Uuid>,
    /// Only runs strictly older than this `(created_at, id)`.
    pub before: Option<(DateTime<Utc>, Uuid)>,
    /// Maximum rows returned.
    pub limit: i64,
}

/// Runs visible to the transaction's scope, newest first.
pub async fn list(tx: &mut Tx<'_>, f: &RunFilter) -> Result<Vec<RunRow>> {
    Ok(sqlx::query_as(
        "select r.id, r.client_id, r.device_id, d.hostname, r.cmd_id, r.status,
                r.window_starts_at, r.window_ends_at, r.restart_allowed, r.restart, r.error,
                r.created_at, r.finished_at, u.total, u.installed, u.failed
         from tenant.patch_run r join tenant.device d on d.id = r.device_id
         cross join lateral (
             select count(*) as total,
                    count(*) filter (where outcome = 'installed') as installed,
                    count(*) filter (where outcome = 'failed') as failed
             from tenant.patch_run_update where run_id = r.id) u
         where ($1::uuid is null or r.client_id = $1)
           and ($2::uuid is null or r.device_id = $2)
           and ($3::uuid is null or r.id = $3)
           and ($4::timestamptz is null or (r.created_at, r.id) < ($4, $5::uuid))
         order by r.created_at desc, r.id desc limit $6",
    )
    .bind(f.client_id)
    .bind(f.device_id)
    .bind(f.run_id)
    .bind(f.before.map(|b| b.0))
    .bind(f.before.map(|b| b.1))
    .bind(f.limit)
    .fetch_all(&mut **tx)
    .await?)
}

/// One update of a run.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunUpdateRow {
    /// `windows` or `winget`.
    pub source: String,
    /// Key within the source.
    pub update_key: String,
    /// Name shown to people.
    pub title: String,
    /// `installed`, `failed`, `skipped` or `not_needed`, once reported.
    pub outcome: Option<String>,
    /// Why it failed.
    pub error: Option<String>,
}

/// The updates of a run.
pub async fn run_updates(tx: &mut Tx<'_>, run_id: Uuid) -> Result<Vec<RunUpdateRow>> {
    Ok(sqlx::query_as(
        "select source, update_key, title, outcome, error from tenant.patch_run_update
         where run_id = $1 order by source, title, update_key",
    )
    .bind(run_id)
    .fetch_all(&mut **tx)
    .await?)
}
