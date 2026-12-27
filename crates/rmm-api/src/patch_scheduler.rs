//! Installs approved updates inside maintenance windows.
//!
//! Once a minute the devices that are due are looked up and each is sent the
//! signed `patching.install` action. This is the only place that issues it,
//! so nothing installs without an approval and an open window. Every run is
//! recorded and audited before its command is published.

use std::time::Duration;

use rmm_db::drafts;
use rmm_db::patch_run::{self, ApprovedUpdate};
use rmm_db::repo::{self, Tx};
use rmm_db::scope::{Scope, begin_scoped};
use rmm_proto::patch::{COLLECT_UPDATES_WINGET, MAX_RUN_UPDATES, Source, valid_key};
use rmm_recipe::validate::MAX_STRING_LEN;
use sqlx::types::{JsonValue, Uuid};

use crate::ApiError;
use crate::actions::{
    ActorInfo, Invocation, check_any_invocation, command_key, issuable_agent, issue_in,
};
use crate::scan::{Scan, publish_scan};
use crate::state::AppState;

/// The signed action that installs updates.
pub const INSTALL_ACTION: &str = "patching.install";
const ACTOR: &str = "patch-scheduler";
const EVERY: Duration = Duration::from_secs(60);
/// Most devices started per minute; the others follow in the next minutes.
const MAX_PER_TICK: usize = 100;
/// Pause between devices.
const STAGGER: Duration = Duration::from_millis(100);

fn scope() -> Scope {
    Scope::Service("patch-scheduler")
}

/// Run [`tick`] every minute, forever.
pub async fn run(state: AppState) {
    let mut every = tokio::time::interval(EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        match tick(&state).await {
            Ok(0) => {}
            Ok(started) => tracing::info!(started, "installing approved updates"),
            Err(err) => tracing::warn!(?err, "patch scheduler failed; trying again in a minute"),
        }
        if let Err(err) = scan_apps(&state).await {
            tracing::warn!(?err, "app update scans not requested");
        }
    }
}

fn install_params(run_id: &str, windows: &str, winget: &str, end: i64, restart: bool) -> JsonValue {
    serde_json::json!({
        "run_id": run_id,
        "windows": windows,
        "winget": winget,
        "window_end": end,
        "restart": restart,
    })
}

/// The newest stored install action that agents would accept, checked with
/// `params`.
async fn installer(
    state: &AppState,
    tx: &mut Tx<'_>,
    params: &JsonValue,
) -> Result<Invocation, ApiError> {
    command_key(state)?;
    let mut why = ApiError::Unprocessable(format!("the signed action {INSTALL_ACTION} is missing"));
    for (_, content_id, _) in drafts::definitions_of(tx, INSTALL_ACTION).await? {
        match check_any_invocation(state, tx, &content_id, params).await {
            Ok(invocation) => return Ok(invocation),
            Err(err @ ApiError::Unprocessable(_)) => why = err,
            Err(err) => return Err(err),
        }
    }
    Err(why)
}

/// Why this server cannot install updates, if it cannot.
pub(crate) async fn blocked(state: &AppState, tx: &mut Tx<'_>) -> Result<Option<String>, ApiError> {
    let params = install_params(&Uuid::nil().to_string(), "", "", 0, false);
    match installer(state, tx, &params).await {
        Ok(_) => Ok(None),
        Err(ApiError::Unprocessable(why) | ApiError::Unavailable(why)) => Ok(Some(why)),
        Err(err) => Err(err),
    }
}

/// Bring open runs up to date, then start one on every device that is due.
/// Returns how many were started.
pub async fn tick(state: &AppState) -> Result<usize, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), ACTOR).await?;
    patch_run::settle(&mut tx, ACTOR).await?;
    tx.commit().await?;

    // One API instance dispatches at a time; the lock ends with this
    // transaction.
    let mut lock = begin_scoped(&state.pool, &scope(), ACTOR).await?;
    let mine: bool = sqlx::query_scalar("select pg_try_advisory_xact_lock(hashtext($1))")
        .bind(ACTOR)
        .fetch_one(&mut *lock)
        .await?;
    if !mine {
        return Ok(0);
    }
    let due = patch_run::due(&mut lock, None).await?;
    if due.is_empty() {
        return Ok(0);
    }
    if let Some(why) = blocked(state, &mut lock).await? {
        tracing::warn!(devices = due.len(), %why, "approved updates cannot be installed");
        return Ok(0);
    }
    let (mut started, mut failed) = (0, 0);
    for device in &due {
        match start(state, device.device_id).await {
            Ok(true) => started += 1,
            Ok(false) => {}
            // The device cannot run it (an old agent, or it changed since).
            Err(ApiError::Unprocessable(why) | ApiError::Conflict(why)) => {
                tracing::debug!(device = %device.device_id, %why, "updates not installed");
                continue;
            }
            Err(err) => {
                tracing::warn!(?err, device = %device.device_id, "installation not started");
                failed += 1;
            }
        }
        // Several failures in a row of this kind mean NATS or the database is
        // down; the next minute tries again.
        if started == MAX_PER_TICK || failed == 3 {
            break;
        }
        tokio::time::sleep(STAGGER).await;
    }
    Ok(started)
}

/// Ask devices that use winget for their app updates, once a day. Agents do
/// not look for them by themselves, so turning winget off ends the scans too.
/// Returns how many devices were asked.
pub async fn scan_apps(state: &AppState) -> Result<usize, ApiError> {
    for asked in 0..MAX_PER_TICK {
        let mut tx = begin_scoped(&state.pool, &scope(), ACTOR).await?;
        let Some((device_id, client_id, agent_id)) = patch_run::claim_winget_scan(&mut tx).await?
        else {
            return Ok(asked);
        };
        let info = ActorInfo {
            oid: ACTOR,
            ..Default::default()
        };
        // A failure gives the claim back and leaves the rest for the next
        // minute: NATS or the database is down then.
        publish_scan(
            state,
            &mut tx,
            ACTOR,
            client_id,
            agent_id,
            info,
            device_id,
            Scan::Updates.action(),
            COLLECT_UPDATES_WINGET,
        )
        .await?;
        tx.commit().await?;
    }
    Ok(MAX_PER_TICK)
}

/// The updates that fit into one command, and their keys per source as the
/// command carries them.
fn select(all: Vec<ApprovedUpdate>) -> (Vec<ApprovedUpdate>, String, String) {
    let max = usize::try_from(MAX_STRING_LEN).unwrap_or(usize::MAX);
    let (mut windows, mut winget) = (String::new(), String::new());
    let mut picked = Vec::new();
    for u in all {
        let Some(source) = Source::parse(&u.source).filter(|s| valid_key(*s, &u.update_key)) else {
            continue;
        };
        let list = match source {
            Source::Windows => &mut windows,
            Source::Winget => &mut winget,
        };
        let sep = usize::from(!list.is_empty());
        if picked.len() == MAX_RUN_UPDATES || list.len() + sep + u.update_key.len() > max {
            continue;
        }
        if sep == 1 {
            list.push(',');
        }
        list.push_str(&u.update_key);
        picked.push(u);
    }
    (picked, windows, winget)
}

/// Start installing on one device; false when it is not due (any more).
pub async fn start(state: &AppState, device_id: Uuid) -> Result<bool, ApiError> {
    let mut tx = begin_scoped(&state.pool, &scope(), ACTOR).await?;
    // Everything is read again: with many devices the lookup can be minutes
    // old, and the schedule may have been changed or switched off since.
    let Some(d) = patch_run::due(&mut tx, Some(device_id)).await?.pop() else {
        return Ok(false);
    };
    let agent = issuable_agent(&mut tx, d.agent_id).await?;
    let (updates, windows, winget) =
        select(patch_run::approved_updates(&mut tx, d.device_id).await?);
    if updates.is_empty() && !d.restart_allowed {
        return Ok(false);
    }
    let run_id = Uuid::new_v4();
    if !patch_run::insert(&mut tx, run_id, &d, &updates).await? {
        return Ok(false);
    }
    let params = install_params(
        &run_id.to_string(),
        &windows,
        &winget,
        d.window_ends_at.timestamp(),
        d.restart_allowed,
    );
    let invocation = installer(state, &mut tx, &params).await?;
    if let Some(why) = invocation.unsupported(&d.os_family, &d.agent_version) {
        return Err(ApiError::Unprocessable(why));
    }
    let keys: Vec<_> = updates
        .iter()
        .map(|u| format!("{}:{}", u.source, u.update_key))
        .collect();
    repo::insert_audit(
        &mut tx,
        ACTOR,
        "patch.run",
        Some(d.client_id),
        &format!("patch_run:{run_id}"),
        &serde_json::json!({
            "device_id": d.device_id,
            "updates": keys,
            "window_ends_at": d.window_ends_at.to_rfc3339(),
            "restart_allowed": d.restart_allowed,
        }),
    )
    .await?;
    let info = ActorInfo {
        oid: ACTOR,
        ..Default::default()
    };
    let issued = issue_in(state, &mut tx, ACTOR, info, &agent, invocation).await?;
    patch_run::set_command(&mut tx, run_id, issued.cmd_id).await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_keeps_lists_within_the_parameter_limit() {
        let update = |source: &str, key: String| ApprovedUpdate {
            source: source.into(),
            update_key: key,
            title: "t".into(),
        };
        let mut all: Vec<_> = (0..150)
            .map(|n| update("windows", Uuid::from_u128(n).to_string()))
            .collect();
        all.push(update("winget", "A.B@1".into()));
        all.push(update("winget", "--all@1".into()));
        all.push(update("winget", "C.D@2".into()));
        let (picked, windows, winget) = select(all);
        // 110 keys of 36 bytes and 109 commas are 4069 bytes.
        assert_eq!(windows.split(',').count(), 110);
        assert!(windows.len() <= 4096);
        assert_eq!(winget, "A.B@1,C.D@2");
        assert_eq!(picked.len(), 112);
    }
}
