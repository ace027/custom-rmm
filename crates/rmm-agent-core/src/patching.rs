//! Update scans and installation runs.
//!
//! A scan asks every [`UpdateSource`] what is missing and queues one
//! [`PatchScan`] per source. Scans run shortly after the start, once a day,
//! on request (`Collect`) and after every installation run. winget is only
//! asked when the request says so: whether to use it is the client's choice,
//! which the server knows.
//!
//! An installation run is started by the signed `patch.install` block. The
//! block only checks and records the run; the work happens on a thread of its
//! own, one update at a time, because it takes far longer than a command may.
//! The agent decides for itself what the window allows: nothing starts in its
//! last [`LAST_START`], and it only restarts if the restart, warning
//! included, falls inside the window.
//!
//! The run is written to the store after every update. If the agent stops half
//! way, the next start reports what was done and does not carry on: whoever
//! stopped it may have had a reason, and the server plans the rest again.

use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rmm_platform::updates::{Installed, Restarter, UpdateSource, clip, restarter, sources};
use rmm_proto::patch::{
    InstallOutcome, InstallResult, KIND_PATCH, KIND_PATCH_RUN, MAX_RUN_UPDATES, PatchRunReport,
    PatchScan, RestartState, Source, valid_key,
};
use rmm_proto::telemetry::{SCHEMA_VERSION, encode};
use rmm_trust::store::Clock;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::commands::{PRIORITY_RESULT, SystemClock};
use crate::identity::Identity;
use crate::store::{Store, StoreError};
use crate::telemetry::{InventoryTrigger, PRIORITY_INVENTORY, jitter, subject};

/// No update starts this close to the end of the window.
pub const LAST_START: Duration = Duration::from_secs(10 * 60);
/// How long whoever is signed in is warned before a restart.
pub const RESTART_WARNING: Duration = Duration::from_secs(5 * 60);
/// Latest accepted end of a window, from now. Windows last at most twelve
/// hours.
const MAX_AHEAD_S: u64 = 13 * 60 * 60;
/// Delay of the first scan, so that a booting device is left alone.
const FIRST_SCAN: Duration = Duration::from_secs(3 * 60);
/// Time between scans.
const SCAN_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// Time to the next scan after one that failed.
const SCAN_RETRY: Duration = Duration::from_secs(2 * 60 * 60);
/// Largest encoded scan. NATS refuses messages over 1 MiB, and a refused
/// message would hold up the whole outbox.
const MAX_SCAN_BYTES: usize = 900 * 1024;
/// Store key of the current run.
const RUN_KEY: &str = "patch_run";

/// An installation run as commanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Id the server gave the run.
    pub run_id: Uuid,
    /// What to install, in this order. Empty for a run that only finishes
    /// earlier installations with a restart.
    pub updates: Vec<(Source, String)>,
    /// End of the maintenance window, unix seconds.
    pub window_end: u64,
    /// Whether the device may restart inside the window.
    pub restart: bool,
}

impl Run {
    /// A run from the parameters of the `patch.install` block; `windows` and
    /// `winget` are comma-separated keys.
    pub fn parse(
        run_id: &str,
        windows: &str,
        winget: &str,
        window_end: i64,
        restart: bool,
    ) -> Result<Self, String> {
        let run_id = Uuid::try_parse(run_id).map_err(|_| "run_id is not a UUID")?;
        let window_end = u64::try_from(window_end).map_err(|_| "window_end is negative")?;
        let mut updates = Vec::new();
        let mut seen = BTreeSet::new();
        for (source, list) in [(Source::Windows, windows), (Source::Winget, winget)] {
            for key in list.split(',').filter(|k| !k.is_empty()) {
                if !valid_key(source, key) {
                    return Err(format!("bad {} key", source.as_str()));
                }
                if seen.insert((source, key)) {
                    updates.push((source, key.to_owned()));
                }
            }
        }
        if updates.len() > MAX_RUN_UPDATES {
            return Err("too many updates".into());
        }
        Ok(Self {
            run_id,
            updates,
            window_end,
            restart,
        })
    }
}

/// What the store remembers about a run.
#[derive(Debug, Serialize, Deserialize)]
struct Saved {
    /// The report so far; final once `done`.
    report: PatchRunReport,
    /// The update being worked on.
    current: Option<(Source, String)>,
    /// Updates that were not started yet, next one first.
    todo: VecDeque<(Source, String)>,
    /// An installed update needs a restart.
    restart_required: bool,
    /// The report only has to be queued.
    done: bool,
}

/// Asks for a scan; clones share it.
#[derive(Debug, Clone, Default)]
pub struct ScanTrigger {
    when: InventoryTrigger,
    winget: Arc<AtomicBool>,
}

impl ScanTrigger {
    /// Scan soon, with app updates from winget if `winget`.
    pub fn request(&self, winget: bool) {
        if winget {
            self.winget.store(true, Ordering::Release);
        }
        self.when.request();
    }
}

struct Inner {
    store: Arc<Store>,
    outbox_wake: Arc<Notify>,
    scan_subject: String,
    run_subject: String,
    sources: Vec<Box<dyn UpdateSource>>,
    restarter: Box<dyn Restarter>,
    clock: Box<dyn Clock + Send + Sync>,
    trigger: ScanTrigger,
    /// A run is recorded or working.
    busy: AtomicBool,
    /// Held while a source is in use, so a scan and a run take turns.
    work: Mutex<()>,
}

/// Handle to the update machinery; clones share it.
#[derive(Clone)]
pub struct Patching(Arc<Inner>);

impl fmt::Debug for Patching {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Patching")
            .field("sources", &self.0.sources)
            .field("busy", &self.0.busy)
            .finish_non_exhaustive()
    }
}

impl Patching {
    /// Updates from this platform's sources, or `None` where there are none.
    /// `outbox_wake` is notified after a message is queued.
    pub fn native(
        identity: &Identity,
        state_dir: &Path,
        store: Arc<Store>,
        outbox_wake: Arc<Notify>,
    ) -> Option<Self> {
        let sources = sources(state_dir);
        (!sources.is_empty()).then(|| {
            Self::new(
                identity,
                store,
                outbox_wake,
                sources,
                restarter(),
                Box::new(SystemClock),
            )
        })
    }

    /// Updates from explicit parts.
    pub fn new(
        identity: &Identity,
        store: Arc<Store>,
        outbox_wake: Arc<Notify>,
        sources: Vec<Box<dyn UpdateSource>>,
        restarter: Box<dyn Restarter>,
        clock: Box<dyn Clock + Send + Sync>,
    ) -> Self {
        Self(Arc::new(Inner {
            store,
            outbox_wake,
            scan_subject: subject(identity, KIND_PATCH),
            run_subject: subject(identity, KIND_PATCH_RUN),
            sources,
            restarter,
            clock,
            trigger: ScanTrigger::default(),
            busy: AtomicBool::new(false),
            work: Mutex::new(()),
        }))
    }

    /// Asks for a scan when requested.
    pub fn trigger(&self) -> ScanTrigger {
        self.0.trigger.clone()
    }

    /// Accept a run and work on it in the background.
    pub fn start(&self, run: Run) -> Result<(), String> {
        let now = self.0.clock.now();
        if run.window_end <= now {
            return Err("the maintenance window is over".into());
        }
        if run.window_end > now + MAX_AHEAD_S {
            return Err("the maintenance window ends too far ahead".into());
        }
        if self.0.busy.swap(true, Ordering::AcqRel) {
            return Err("another installation is running".into());
        }
        let saved = Saved {
            report: PatchRunReport {
                v: SCHEMA_VERSION,
                msg_id: Uuid::now_v7(),
                sent_at: 0,
                run_id: run.run_id,
                error: None,
                restart: RestartState::None,
                results: Vec::new(),
            },
            current: None,
            todo: run.updates.into(),
            restart_required: false,
            done: false,
        };
        let inner = Arc::clone(&self.0);
        let (window_end, restart) = (run.window_end, run.restart);
        let started = self
            .0
            .save(&saved)
            .map_err(|e| format!("record the run: {e}"))
            .and_then(|()| {
                std::thread::Builder::new()
                    .name("patch-run".into())
                    .spawn(move || {
                        let _idle = Idle(&inner);
                        inner.work(saved, window_end, restart);
                    })
                    .map_err(|e| format!("start the run: {e}"))
            });
        if let Err(e) = started {
            self.0.forget();
            self.0.busy.store(false, Ordering::Release);
            return Err(e);
        }
        Ok(())
    }

    /// Report a run that the last stop of the agent cut short. Call once,
    /// before commands are accepted.
    pub fn resume(&self) {
        self.0.resume();
    }

    /// Scan now and then until `shutdown`. A scan that is under way then is
    /// abandoned, because it can take many minutes.
    pub async fn scan_loop(self, shutdown: CancellationToken) {
        let mut next = Instant::now() + jitter(FIRST_SCAN);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep_until(next) => {}
                () = self.0.trigger.when.notified() => {
                    let now = Instant::now();
                    if !self.0.trigger.when.should_collect(now) {
                        next = next.min(self.0.trigger.when.next_allowed(now));
                        continue;
                    }
                }
            }
            self.0.trigger.when.mark_collected(Instant::now());
            let (tx, rx) = oneshot::channel();
            let inner = Arc::clone(&self.0);
            // Not `spawn_blocking`: the runtime waits for those when it stops.
            let spawned = std::thread::Builder::new()
                .name("patch-scan".into())
                .spawn(move || {
                    let _ = tx.send(inner.scan());
                });
            let ok = match spawned {
                Ok(_) => tokio::select! {
                    () = shutdown.cancelled() => return,
                    r = rx => r.unwrap_or(false),
                },
                Err(e) => {
                    tracing::error!("update scan not started: {e}");
                    false
                }
            };
            next = Instant::now() + jitter(if ok { SCAN_EVERY } else { SCAN_RETRY });
        }
    }
}

/// Marks the machinery idle when dropped, and reports the run if its thread
/// panicked.
struct Idle<'a>(&'a Inner);

impl Drop for Idle<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.resume();
        }
        self.0.busy.store(false, Ordering::Release);
    }
}

impl Inner {
    fn now_ms(&self) -> i64 {
        i64::try_from(self.clock.now().saturating_mul(1000)).unwrap_or(i64::MAX)
    }

    fn save(&self, s: &Saved) -> Result<(), StoreError> {
        let bytes = serde_json::to_vec(s).map_err(|e| StoreError::Io(format!("encode: {e}")))?;
        self.store.policy_put(RUN_KEY, &bytes)
    }

    /// Save a run that goes on even if that fails: only the report after a
    /// crash depends on it.
    fn save_progress(&self, s: &Saved) {
        if let Err(e) = self.save(s) {
            tracing::error!("installation run not saved: {e}");
        }
    }

    fn forget(&self) {
        if let Err(e) = self.store.policy_put(RUN_KEY, b"") {
            tracing::error!("installation run not cleared: {e}");
        }
    }

    /// Whether an update may still start.
    fn may_start(&self, window_end: u64) -> bool {
        self.clock.now() + LAST_START.as_secs() <= window_end
    }

    fn install(&self, source: Source, key: &str, window_end: u64) -> Result<Installed, String> {
        if !self.may_start(window_end) {
            return Ok(Installed::OutOfTime);
        }
        let s = self
            .sources
            .iter()
            .find(|s| s.source() == source && s.available())
            .ok_or_else(|| {
                format!(
                    "this device cannot install {} updates",
                    match source {
                        Source::Windows => "Windows",
                        Source::Winget => "winget",
                    }
                )
            })?;
        s.install(key, &|| self.may_start(window_end))
    }

    fn work(&self, mut run: Saved, window_end: u64, restart: bool) {
        let guard = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        tracing::info!(run_id = %run.report.run_id, updates = run.todo.len(), "installing updates");
        while let Some((source, key)) = run.todo.pop_front() {
            run.current = Some((source, key.clone()));
            self.save_progress(&run);
            let (outcome, error) = match self.install(source, &key, window_end) {
                Ok(Installed::Done { restart_required }) => {
                    run.restart_required |= restart_required;
                    (InstallOutcome::Installed, None)
                }
                Ok(Installed::NotNeeded) => (InstallOutcome::NotNeeded, None),
                Ok(Installed::OutOfTime) => (InstallOutcome::Skipped, None),
                Err(e) => (
                    InstallOutcome::Failed,
                    Some(clip(&e).unwrap_or_else(|| "unknown error".into())),
                ),
            };
            tracing::info!(%key, ?outcome, error, "update handled");
            run.report.results.push(InstallResult {
                source,
                key,
                outcome,
                error,
            });
            run.current = None;
            self.save_progress(&run);
        }
        if run.restart_required || self.restarter.restart_required() {
            run.report.restart = self.restart(window_end, restart);
        }
        drop(guard);
        let apps = run
            .report
            .results
            .iter()
            .any(|r| r.source == Source::Winget);
        self.finish(run);
        self.trigger.request(apps);
    }

    /// Restart if that is allowed and fits.
    fn restart(&self, window_end: u64, allowed: bool) -> RestartState {
        if !allowed || self.clock.now() + RESTART_WARNING.as_secs() > window_end {
            return RestartState::Pending;
        }
        match self.restarter.restart(RESTART_WARNING) {
            Ok(()) => {
                tracing::warn!("restarting to finish installing updates");
                RestartState::Restarting
            }
            Err(e) => {
                tracing::error!("restart refused: {e}");
                RestartState::Pending
            }
        }
    }

    /// Queue the final report. It is saved first: queueing it twice is
    /// harmless, as both copies carry the same message id.
    fn finish(&self, mut run: Saved) {
        if !run.done {
            run.done = true;
            run.report.sent_at = self.now_ms();
            self.save_progress(&run);
        }
        let r = &run.report;
        let queued = encode(r).map_err(|e| e.to_string()).and_then(|bytes| {
            self.store
                .outbox_push(
                    r.msg_id.into_bytes(),
                    &self.run_subject,
                    PRIORITY_RESULT,
                    &bytes,
                )
                .map_err(|e| e.to_string())
        });
        match queued {
            Ok(_) => {
                self.outbox_wake.notify_one();
                self.forget();
            }
            Err(e) => tracing::error!("installation report not queued: {e}"),
        }
    }

    fn resume(&self) {
        let saved = match self.store.policy_get(RUN_KEY) {
            Ok(Some(b)) if !b.is_empty() => serde_json::from_slice::<Saved>(&b),
            Ok(_) => return,
            Err(e) => {
                tracing::error!("installation run unreadable: {e}");
                return;
            }
        };
        let mut run = match saved {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("installation run unreadable: {e}");
                self.forget();
                return;
            }
        };
        if !run.done {
            tracing::warn!(run_id = %run.report.run_id, "an installation run was cut short");
            run.report.error = Some("the agent stopped during the installation".into());
            if let Some((source, key)) = run.current.take() {
                run.report.results.push(InstallResult {
                    source,
                    key,
                    outcome: InstallOutcome::Failed,
                    error: Some("the agent stopped while this was being installed".into()),
                });
            }
            for (source, key) in std::mem::take(&mut run.todo) {
                run.report.results.push(InstallResult {
                    source,
                    key,
                    outcome: InstallOutcome::Skipped,
                    error: None,
                });
            }
            if self.restarter.restart_required() {
                run.report.restart = RestartState::Pending;
            }
        }
        self.finish(run);
    }

    /// Ask every source; true if all of them answered.
    fn scan(&self) -> bool {
        let _guard = self.work.lock().unwrap_or_else(PoisonError::into_inner);
        let mut ok = true;
        let apps = self.trigger.winget.swap(false, Ordering::AcqRel);
        for s in &self.sources {
            if !s.available() || (s.source() == Source::Winget && !apps) {
                continue;
            }
            let mut scan = PatchScan {
                v: SCHEMA_VERSION,
                msg_id: Uuid::now_v7(),
                sent_at: 0,
                source: s.source(),
                error: None,
                restart_required: false,
                truncated: false,
                updates: Vec::new(),
            };
            match s.scan() {
                Ok(f) => {
                    tracing::info!(
                        source = s.source().as_str(),
                        missing = f.updates.len(),
                        "update scan"
                    );
                    scan.restart_required = f.restart_required;
                    scan.truncated = f.truncated;
                    scan.updates = f.updates;
                }
                Err(e) => {
                    tracing::warn!(source = s.source().as_str(), "update scan failed: {e}");
                    scan.error = Some(clip(&e).unwrap_or_else(|| "unknown error".into()));
                    ok = false;
                }
            }
            scan.sent_at = self.now_ms();
            let queued = encode_scan(&mut scan).and_then(|bytes| {
                self.store
                    .outbox_push(
                        scan.msg_id.into_bytes(),
                        &self.scan_subject,
                        PRIORITY_INVENTORY,
                        &bytes,
                    )
                    .map_err(|e| e.to_string())
            });
            match queued {
                Ok(_) => self.outbox_wake.notify_one(),
                Err(e) => {
                    tracing::error!("update scan not queued: {e}");
                    ok = false;
                }
            }
        }
        ok
    }
}

/// Encode a scan, leaving out updates until it fits a message.
fn encode_scan(scan: &mut PatchScan) -> Result<Vec<u8>, String> {
    loop {
        let bytes = encode(scan).map_err(|e| e.to_string())?;
        if bytes.len() <= MAX_SCAN_BYTES {
            return Ok(bytes);
        }
        scan.truncated = true;
        scan.updates.truncate(scan.updates.len() * 3 / 4);
    }
}
