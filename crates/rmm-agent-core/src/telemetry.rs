//! Agent-side telemetry publisher: heartbeat, metrics and inventory.
//!
//! Heartbeats use core NATS publish and are never queued. Metrics and
//! inventory are written to the encrypted outbox first ([`crate::store`]); a
//! drain task publishes them through JetStream with `Nats-Msg-Id` set to the
//! message's UUIDv7, deletes a row only after its ack, backs off 1 s to 30 s on
//! failure and drains at once when the connection comes back. Ingest dedupes
//! by `msg_id`, so a re-publish after a lost ack is harmless.
//!
//! Security settings and installed programs go the same way, each from its own
//! task ([`watch_loop`]): reading them can take a minute, which must not delay
//! a heartbeat.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rand::TryRng;
use rmm_platform::Platform;
use rmm_platform::collect::{self, InventoryFacts};
use rmm_proto::security::{KIND_SECURITY, SecurityChecks, SecurityReport};
use rmm_proto::software::{self, KIND_SOFTWARE, SoftwareReport};
use rmm_proto::telemetry::{
    self, Heartbeat, Inventory, KIND_HEARTBEAT, KIND_INVENTORY, KIND_METRIC, MetricBatch,
    SCHEMA_VERSION, Sample, TelemetryError,
};
use tokio::sync::Notify;
use tokio::time::Instant;
pub use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::identity::Identity;
use crate::store::{OutboxItem, Store, StoreError};

/// Environment variable read by [`Intervals::from_env_debug`] (debug builds only).
pub const INTERVALS_ENV: &str = "RMM_AGENT_TELEMETRY_INTERVALS";

const DEFAULT_HB: Duration = Duration::from_secs(30);
const DEFAULT_METRIC: Duration = Duration::from_secs(60);
const DEFAULT_INV: Duration = Duration::from_secs(6 * 60 * 60);
/// How often the inventory is re-checked for changes.
const INV_CHECK: Duration = Duration::from_secs(5 * 60);
/// How often the security settings are re-checked for changes.
const SEC_CHECK: Duration = Duration::from_secs(60 * 60);
/// Wait before the first security check, so that services which start late
/// (Windows Security Center) can answer after a boot.
const SEC_FIRST: Duration = Duration::from_secs(2 * 60);
/// How often the installed programs are re-checked for changes.
const SOFT_CHECK: Duration = Duration::from_secs(6 * 60 * 60);
/// Wait before the first look at the installed programs, after the security
/// settings.
const SOFT_FIRST: Duration = Duration::from_secs(3 * 60);
/// An unchanged program list is sent again after this long: a list sent before
/// the device was approved, or to an older server, was not stored.
const SOFT_RESEND: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Smallest accepted interval from the environment.
const MIN_INTERVAL_S: f64 = 0.01;
/// Largest accepted interval from the environment (one day).
const MAX_INTERVAL_S: f64 = 86_400.0;
/// How long to wait for a JetStream ack.
const ACK_TIMEOUT: Duration = Duration::from_secs(10);
/// Outbox priority of inventory messages (drains first).
pub const PRIORITY_INVENTORY: u8 = 1;
/// Outbox priority of metric batches (dropped first when the outbox is full).
pub const PRIORITY_METRIC: u8 = 2;
/// Most outbox rows published concurrently by one drain step.
pub const MAX_IN_FLIGHT: usize = 200;
/// First retry delay of the drain task.
pub const BACKOFF_MIN: Duration = Duration::from_secs(1);
/// Longest retry delay of the drain task.
pub const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// Jitter fraction applied to every interval.
const JITTER: f64 = 0.10;
/// Smallest gap between two forced inventory collections.
pub const FORCED_MIN_INTERVAL: Duration = Duration::from_secs(60);

/// On-demand inventory requests. Requests coalesce (a [`Notify`] keeps one
/// permit) and only forced scans count toward the last-collected time, so no
/// more than one forced collection runs per [`FORCED_MIN_INTERVAL`]. The
/// scheduled check never blocks a forced scan.
#[derive(Debug, Clone, Default)]
pub struct InventoryTrigger {
    notify: Arc<Notify>,
    last: Arc<Mutex<Option<Instant>>>,
}

impl InventoryTrigger {
    /// Ask the telemetry task for a full inventory.
    pub fn request(&self) {
        self.notify.notify_one();
    }

    /// Resolves once a request is pending.
    pub async fn notified(&self) {
        self.notify.notified().await;
    }

    /// False when a forced inventory was collected less than 60 s before `now`.
    pub fn should_collect(&self, now: Instant) -> bool {
        let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        last.is_none_or(|t| now.saturating_duration_since(t) >= FORCED_MIN_INTERVAL)
    }

    /// Earliest instant a forced collection is allowed again (`now` if none yet).
    pub fn next_allowed(&self, now: Instant) -> Instant {
        let last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        last.map_or(now, |t| t + FORCED_MIN_INTERVAL)
    }

    /// Record a collection at `now`.
    pub fn mark_collected(&self, now: Instant) {
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
    }
}

/// Publishing cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Intervals {
    /// Heartbeat period.
    pub hb: Duration,
    /// Metric batch period.
    pub metric: Duration,
    /// Forced inventory re-send period; the change check runs every
    /// `min(inv, 5 min)`.
    pub inv: Duration,
}

impl Default for Intervals {
    fn default() -> Self {
        Self {
            hb: DEFAULT_HB,
            metric: DEFAULT_METRIC,
            inv: DEFAULT_INV,
        }
    }
}

impl Intervals {
    /// Parse `hb=2,metric=0.05,inv=5` (decimal seconds, clamped to at least
    /// 0.01 s). Unknown keys and malformed values keep the default.
    pub fn parse(s: &str) -> Self {
        let mut out = Self::default();
        for part in s.split(',') {
            let Some((key, val)) = part.split_once('=') else {
                continue;
            };
            let Ok(secs) = val.trim().parse::<f64>() else {
                continue;
            };
            if !secs.is_finite() {
                continue;
            }
            let d = Duration::from_secs_f64(secs.clamp(MIN_INTERVAL_S, MAX_INTERVAL_S));
            match key.trim() {
                "hb" => out.hb = d,
                "metric" => out.metric = d,
                "inv" => out.inv = d,
                _ => {}
            }
        }
        out
    }

    /// Intervals from `RMM_AGENT_TELEMETRY_INTERVALS` in debug builds; the
    /// defaults in release builds.
    pub fn from_env_debug() -> Self {
        if cfg!(debug_assertions) {
            std::env::var(INTERVALS_ENV)
                .map(|v| Self::parse(&v))
                .unwrap_or_default()
        } else {
            Self::default()
        }
    }

    /// Period of the inventory change check.
    pub fn inv_check(&self) -> Duration {
        self.inv.min(INV_CHECK)
    }

    /// Cadence of the security settings: first check, later checks and forced
    /// re-send, which follows the inventory's.
    pub fn security(&self) -> WatchCadence {
        WatchCadence {
            first: self.inv.min(SEC_FIRST),
            check: self.inv.min(SEC_CHECK),
            resend: self.inv,
        }
    }

    /// Cadence of the installed programs.
    pub fn software(&self) -> WatchCadence {
        WatchCadence {
            first: self.inv.min(SOFT_FIRST),
            check: self.inv.min(SOFT_CHECK),
            resend: SOFT_RESEND,
        }
    }
}

/// When [`watch_loop`] checks and sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchCadence {
    /// Wait before the first check.
    pub first: Duration,
    /// Period of the change check.
    pub check: Duration,
    /// An unchanged value is sent again after this long.
    pub resend: Duration,
}

/// Telemetry subject for this identity and kind (`hb`, `inv`, `metric`, `sec`,
/// `soft`).
pub fn subject(identity: &Identity, kind: &str) -> String {
    rmm_proto::subjects::telemetry(
        &identity.client_id.to_string(),
        &identity.agent_id.to_string(),
        kind,
    )
}

/// Scale `d` by a factor in `[0.9, 1.1]` chosen from `unit` in `[0, 1]`.
pub fn jitter_with(d: Duration, unit: f64) -> Duration {
    let unit = if unit.is_finite() {
        unit.clamp(0.0, 1.0)
    } else {
        0.5
    };
    d.mul_f64(1.0 - JITTER + 2.0 * JITTER * unit)
}

/// `d` with +-10% random jitter.
pub fn jitter(d: Duration) -> Duration {
    let mut r = [0u8; 4];
    let _ = rand::rngs::SysRng.try_fill_bytes(&mut r);
    jitter_with(d, f64::from(u32::from_le_bytes(r)) / f64::from(u32::MAX))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Build a heartbeat.
pub fn build_heartbeat(uptime_s: u64) -> Heartbeat {
    Heartbeat {
        v: SCHEMA_VERSION,
        msg_id: Uuid::now_v7(),
        sent_at: now_ms(),
        agent_version: crate::update::AGENT_VERSION.to_owned(),
        uptime_s,
    }
}

/// Build an inventory message from collected facts.
pub fn build_inventory(f: InventoryFacts) -> Inventory {
    Inventory {
        v: SCHEMA_VERSION,
        msg_id: Uuid::now_v7(),
        sent_at: now_ms(),
        os_family: f.os_family,
        os_version: f.os_version,
        hostname: f.hostname,
        cpu_model: f.cpu_model,
        cpu_cores: f.cpu_cores,
        ram_bytes: f.ram_bytes,
        volumes: f.volumes,
        last_boot: f.last_boot,
    }
}

/// Build a metric batch, dropping NaN and infinite values; `None` if nothing
/// is left to send.
pub fn build_batch(samples: Vec<(String, f64)>) -> Option<MetricBatch> {
    let t = now_ms();
    let samples: Vec<Sample> = samples
        .into_iter()
        .filter(|(_, v)| v.is_finite())
        .map(|(metric, value)| Sample { t, metric, value })
        .collect();
    (!samples.is_empty()).then(|| MetricBatch {
        v: SCHEMA_VERSION,
        msg_id: Uuid::now_v7(),
        sent_at: t,
        samples,
    })
}

/// Read `what` and send it when its hash changed, when `resend` has passed or
/// when `forced` is notified, until `shutdown`. Ends at once on a platform
/// without it (`collect` returns `None`). `send` returns whether the report is
/// queued; if not, the next check tries again.
pub async fn watch_loop<T, C, S, F>(
    what: &'static str,
    collect: C,
    hash: fn(&T) -> [u8; 32],
    send: S,
    cadence: WatchCadence,
    forced: Arc<Notify>,
    shutdown: CancellationToken,
) where
    T: Send + 'static,
    C: Fn() -> Option<T> + Clone + Send + 'static,
    S: Fn(T) -> F,
    F: Future<Output = bool>,
{
    let mut last: Option<([u8; 32], Instant)> = None;
    let mut next = Instant::now() + jitter(cadence.first);
    loop {
        let now = tokio::select! {
            () = shutdown.cancelled() => return,
            () = forced.notified() => true,
            () = tokio::time::sleep_until(next) => false,
        };
        // A thread of its own: the runtime would wait for a blocking task at
        // shutdown, and a system service that hangs would then hang the agent.
        let (tx, rx) = tokio::sync::oneshot::channel();
        let read = collect.clone();
        std::thread::spawn(move || {
            let _ = tx.send(read());
        });
        let value = tokio::select! {
            () = shutdown.cancelled() => return,
            value = rx => value,
        };
        match value {
            Ok(None) => return,
            Ok(Some(value)) => {
                let hash = hash(&value);
                let due =
                    now || last.is_none_or(|(h, at)| h != hash || at.elapsed() >= cadence.resend);
                if due && send(value).await {
                    last = Some((hash, Instant::now()));
                }
            }
            Err(_) => tracing::warn!("reading the {what} failed"),
        }
        next = Instant::now() + jitter(cadence.check);
    }
}

/// Where the drain task publishes queued messages (JetStream in production, a
/// scripted fake in tests).
pub trait Sink: Send + Sync + 'static {
    /// Publish `items` in order; entry `i` of the result is true only if item
    /// `i` was acknowledged by the server.
    fn publish_batch(&self, items: &[OutboxItem]) -> impl Future<Output = Vec<bool>> + Send;
}

/// What one [`drain_once`] step did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DrainOutcome {
    /// Rows acknowledged and deleted.
    pub sent: usize,
    /// Rows that were not acknowledged and stay queued.
    pub failed: usize,
    /// The outbox had nothing to send.
    pub empty: bool,
}

fn join_err(e: &tokio::task::JoinError) -> StoreError {
    StoreError::Io(format!("store task: {e}"))
}

/// Publish up to [`MAX_IN_FLIGHT`] queued rows (priority, then seq order) and
/// delete the acknowledged ones. Unacknowledged rows stay for the next step
/// with the same `msg_id`.
pub async fn drain_once<S: Sink>(store: &Arc<Store>, sink: &S) -> Result<DrainOutcome, StoreError> {
    let peek_store = Arc::clone(store);
    let items = tokio::task::spawn_blocking(move || peek_store.outbox_peek(MAX_IN_FLIGHT))
        .await
        .map_err(|e| join_err(&e))??;
    if items.is_empty() {
        return Ok(DrainOutcome {
            empty: true,
            ..DrainOutcome::default()
        });
    }
    let results = sink.publish_batch(&items).await;
    let acked: Vec<i64> = items
        .iter()
        .zip(results.iter().copied().chain(std::iter::repeat(false)))
        .filter_map(|(it, ok)| ok.then_some(it.seq))
        .collect();
    let sent = acked.len();
    let del_store = Arc::clone(store);
    tokio::task::spawn_blocking(move || {
        acked
            .into_iter()
            .try_for_each(|seq| del_store.outbox_delete(seq))
    })
    .await
    .map_err(|e| join_err(&e))??;
    Ok(DrainOutcome {
        sent,
        failed: items.len() - sent,
        empty: false,
    })
}

/// Drain the outbox until `shutdown`. Sleeps on `wake` (a row was queued) when
/// empty; after a failure waits `min..=max` (doubling) but `reconnect` cuts
/// the wait short and resets it.
pub async fn drain_loop<S: Sink>(
    store: Arc<Store>,
    sink: S,
    wake: Arc<Notify>,
    reconnect: Arc<Notify>,
    shutdown: CancellationToken,
    (min, max): (Duration, Duration),
) {
    let mut backoff = min;
    loop {
        if shutdown.is_cancelled() {
            return;
        }
        match drain_once(&store, &sink).await {
            Ok(o) if o.empty => {
                backoff = min;
                tokio::select! {
                    () = shutdown.cancelled() => return,
                    () = wake.notified() => {}
                    () = reconnect.notified() => {}
                }
            }
            Ok(o) if o.failed == 0 => backoff = min,
            outcome => {
                match outcome {
                    Ok(o) => {
                        if o.sent > 0 {
                            backoff = min;
                        }
                        tracing::warn!(sent = o.sent, failed = o.failed, "outbox drain incomplete");
                    }
                    Err(e) => tracing::error!("outbox drain failed: {e}"),
                }
                tokio::select! {
                    () = shutdown.cancelled() => return,
                    () = reconnect.notified() => backoff = min,
                    () = tokio::time::sleep(backoff) => backoff = (backoff * 2).min(max),
                }
            }
        }
    }
}

/// JetStream sink: publishes with `Nats-Msg-Id` and waits for every ack.
struct JetStreamSink {
    client: async_nats::Client,
    js: async_nats::jetstream::Context,
}

impl Sink for JetStreamSink {
    async fn publish_batch(&self, items: &[OutboxItem]) -> Vec<bool> {
        // Do not hand rows to the client's offline buffer: they would only
        // time out, and the drain task retries on reconnect anyway.
        if self.client.connection_state() != async_nats::connection::State::Connected {
            return vec![false; items.len()];
        }
        let mut pending = Vec::with_capacity(items.len());
        for it in items {
            let publish = async_nats::jetstream::message::PublishMessage::build()
                .message_id(Uuid::from_bytes(it.msg_id).to_string())
                .payload(it.payload.clone().into());
            match self.js.send_publish(it.subject.clone(), publish).await {
                Ok(fut) => pending.push(Some(fut)),
                Err(e) => {
                    tracing::warn!(subject = %it.subject, "jetstream publish failed: {e}");
                    pending.push(None);
                }
            }
        }
        let deadline = Instant::now() + ACK_TIMEOUT;
        let mut out = Vec::with_capacity(pending.len());
        for fut in pending {
            let ok = match fut {
                Some(f) => match tokio::time::timeout_at(deadline, f).await {
                    Ok(Ok(_)) => true,
                    Ok(Err(e)) => {
                        tracing::warn!("jetstream ack failed: {e}");
                        false
                    }
                    Err(_) => {
                        tracing::warn!("jetstream ack timed out");
                        false
                    }
                },
                None => false,
            };
            out.push(ok);
        }
        out
    }
}

struct Publisher {
    client: async_nats::Client,
    store: Arc<Store>,
    wake: Arc<Notify>,
    dropped_seen: AtomicU64,
}

impl Publisher {
    /// Publish a heartbeat; true when it went out on a live connection.
    async fn heartbeat(&self, subject: String, hb: &Heartbeat) -> bool {
        match telemetry::encode(hb) {
            Ok(bytes) => match self.client.publish(subject, bytes.into()).await {
                Ok(()) => {
                    self.client.connection_state() == async_nats::connection::State::Connected
                }
                Err(e) => {
                    tracing::warn!("heartbeat publish failed: {e}");
                    false
                }
            },
            Err(e) => {
                tracing::warn!("heartbeat encode failed: {e}");
                false
            }
        }
    }

    /// Encode and queue a report. Returns whether it is stored.
    async fn report(&self, subject: String, msg_id: Uuid, report: &impl serde::Serialize) -> bool {
        match telemetry::encode(report) {
            Ok(bytes) => {
                self.enqueue(subject, PRIORITY_INVENTORY, msg_id, bytes)
                    .await
            }
            Err(e) => {
                tracing::warn!("encoding a report for {subject} failed: {e}");
                false
            }
        }
    }

    /// Queue a message in the encrypted outbox and wake the drain task.
    /// Returns whether it is stored.
    async fn enqueue(&self, subject: String, priority: u8, msg_id: Uuid, payload: Vec<u8>) -> bool {
        let store = Arc::clone(&self.store);
        let pushed = tokio::task::spawn_blocking(move || {
            store.outbox_push(msg_id.into_bytes(), &subject, priority, &payload)
        })
        .await;
        let dropped = self.store.dropped_count();
        if self.dropped_seen.swap(dropped, Ordering::Relaxed) != dropped {
            tracing::warn!(
                dropped_total = dropped,
                "outbox full: oldest metrics dropped"
            );
        }
        match pushed {
            Ok(Ok(stored)) => {
                self.wake.notify_one();
                stored
            }
            Ok(Err(e)) => {
                tracing::error!("outbox write failed: {e}");
                false
            }
            Err(e) => {
                tracing::error!("outbox write task failed: {e}");
                false
            }
        }
    }
}

/// Publish heartbeat, metrics, inventory, security settings and installed
/// programs until `shutdown` is cancelled.
/// Metrics and inventory go through `store`'s outbox; `reconnect` must be
/// notified whenever the NATS connection (re)connects. Publish errors are
/// logged and never end the loop.
pub async fn run_telemetry(
    client: async_nats::Client,
    identity: &Identity,
    platform: impl Platform + Send,
    intervals: Intervals,
    store: Arc<Store>,
    reconnect: Arc<Notify>,
    shutdown: CancellationToken,
) -> Result<(), TelemetryError> {
    run_telemetry_with_health(
        client,
        identity,
        platform,
        intervals,
        store,
        reconnect,
        shutdown,
        None,
        InventoryTrigger::default(),
    )
    .await
}

/// [`run_telemetry`] that also rewrites `health.json` in `health_dir` (the
/// watchdog's health signal, see [`crate::health`]) after each heartbeat that
/// went out on a live connection. `trigger` carries on-demand inventory
/// requests (see [`InventoryTrigger`]).
#[allow(clippy::too_many_arguments)]
pub async fn run_telemetry_with_health(
    client: async_nats::Client,
    identity: &Identity,
    platform: impl Platform + Send,
    intervals: Intervals,
    store: Arc<Store>,
    reconnect: Arc<Notify>,
    shutdown: CancellationToken,
    health_dir: Option<std::path::PathBuf>,
    trigger: InventoryTrigger,
) -> Result<(), TelemetryError> {
    let wake = Arc::new(Notify::new());
    let drain = tokio::spawn(drain_loop(
        Arc::clone(&store),
        JetStreamSink {
            js: async_nats::jetstream::new(client.clone()),
            client: client.clone(),
        },
        Arc::clone(&wake),
        reconnect,
        shutdown.clone(),
        (BACKOFF_MIN, BACKOFF_MAX),
    ));
    let publisher = Arc::new(Publisher {
        client,
        store,
        wake,
        dropped_seen: AtomicU64::new(0),
    });
    let sec_now = Arc::new(Notify::new());
    tokio::spawn({
        let publisher = Arc::clone(&publisher);
        let subject = subject(identity, KIND_SECURITY);
        let send = move |checks: SecurityChecks| {
            let (publisher, subject) = (Arc::clone(&publisher), subject.clone());
            async move {
                let report = SecurityReport {
                    v: SCHEMA_VERSION,
                    msg_id: Uuid::now_v7(),
                    sent_at: now_ms(),
                    checks,
                };
                publisher.report(subject, report.msg_id, &report).await
            }
        };
        watch_loop(
            "security settings",
            rmm_platform::security::collect,
            SecurityChecks::hash,
            send,
            intervals.security(),
            Arc::clone(&sec_now),
            shutdown.clone(),
        )
    });
    let soft_now = Arc::new(Notify::new());
    tokio::spawn({
        let publisher = Arc::clone(&publisher);
        let subject = subject(identity, KIND_SOFTWARE);
        let send = move |list| {
            let (publisher, subject) = (Arc::clone(&publisher), subject.clone());
            async move {
                let report = SoftwareReport {
                    v: SCHEMA_VERSION,
                    msg_id: Uuid::now_v7(),
                    sent_at: now_ms(),
                    list,
                };
                publisher.report(subject, report.msg_id, &report).await
            }
        };
        watch_loop(
            "installed programs",
            rmm_platform::software::collect,
            software::hash,
            send,
            intervals.software(),
            Arc::clone(&soft_now),
            shutdown.clone(),
        )
    });
    let hb_subject = subject(identity, KIND_HEARTBEAT);
    let inv_subject = subject(identity, KIND_INVENTORY);
    let metric_subject = subject(identity, KIND_METRIC);

    let start = Instant::now();
    let mut next_hb = start;
    let mut next_inv = start;
    let mut next_metric = start + jitter(intervals.metric);
    let mut last_inv: Option<([u8; 32], Instant)> = None;
    let mut deferred: Option<Instant> = None;

    loop {
        tokio::select! {
            () = shutdown.cancelled() => {
                let _ = drain.await;
                return Ok(());
            }
            () = tokio::time::sleep_until(next_hb) => {
                let uptime = tokio::task::spawn_blocking(collect::uptime_s).await.unwrap_or(0);
                let sent = publisher.heartbeat(hb_subject.clone(), &build_heartbeat(uptime)).await;
                if let (true, Some(dir)) = (sent, health_dir.clone()) {
                    match tokio::task::spawn_blocking(move || {
                        crate::health::write(&dir, crate::update::AGENT_VERSION)
                    })
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => tracing::warn!("health signal write failed: {e}"),
                        Err(e) => tracing::warn!("health signal task failed: {e}"),
                    }
                }
                next_hb = Instant::now() + jitter(intervals.hb);
            }
            () = tokio::time::sleep_until(next_metric) => {
                let samples = tokio::task::spawn_blocking(collect::sample).await.unwrap_or_default();
                if let Some(batch) = build_batch(samples) {
                    match telemetry::encode(&batch) {
                        Ok(bytes) => {
                            publisher
                                .enqueue(metric_subject.clone(), PRIORITY_METRIC, batch.msg_id, bytes)
                                .await;
                        }
                        Err(e) => tracing::warn!("metric encode failed: {e}"),
                    }
                }
                next_metric = Instant::now() + jitter(intervals.metric);
            }
            () = trigger.notified() => {
                let now = Instant::now();
                if trigger.should_collect(now) {
                    deferred = None;
                    trigger.mark_collected(now);
                    sec_now.notify_one();
                    soft_now.notify_one();
                    send_inventory(&platform, &publisher, &inv_subject, &mut last_inv, None).await;
                } else {
                    // Too soon after a collection: run it once the window ends.
                    tracing::debug!("inventory scan deferred");
                    deferred = Some(trigger.next_allowed(now));
                }
            }
            () = async { tokio::time::sleep_until(deferred.unwrap_or(start)).await }, if deferred.is_some() => {
                let now = Instant::now();
                if trigger.should_collect(now) {
                    deferred = None;
                    trigger.mark_collected(now);
                    sec_now.notify_one();
                    soft_now.notify_one();
                    send_inventory(&platform, &publisher, &inv_subject, &mut last_inv, None).await;
                } else {
                    deferred = Some(trigger.next_allowed(now));
                }
            }
            () = tokio::time::sleep_until(next_inv) => {
                send_inventory(&platform, &publisher, &inv_subject, &mut last_inv, Some(intervals.inv)).await;
                next_inv = Instant::now() + jitter(intervals.inv_check());
            }
        }
    }
}

/// Collect the inventory and queue it. `resend_after` is `Some` for the
/// scheduled check (send on change or after that long) and `None` for a forced
/// scan (always send a full inventory).
async fn send_inventory(
    platform: &impl Platform,
    publisher: &Publisher,
    subject: &str,
    last_inv: &mut Option<([u8; 32], Instant)>,
    resend_after: Option<Duration>,
) {
    let Ok(mut facts) = tokio::task::spawn_blocking(collect::inventory).await else {
        return;
    };
    let (family, version) = platform.os_info();
    facts.os_family = family;
    facts.os_version = version;
    if let Ok(name) = platform.hostname() {
        facts.hostname = name;
    }
    let inv = build_inventory(facts);
    let hash = inv.hash();
    let due = match (resend_after, &*last_inv) {
        (Some(every), Some((h, at))) => *h != hash || at.elapsed() >= every,
        _ => true,
    };
    if !due {
        return;
    }
    match telemetry::encode(&inv) {
        Ok(bytes) => {
            if publisher
                .enqueue(subject.to_owned(), PRIORITY_INVENTORY, inv.msg_id, bytes)
                .await
            {
                *last_inv = Some((hash, Instant::now()));
            }
        }
        Err(e) => tracing::warn!("inventory encode failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_collect_does_not_block_forced() {
        // Scheduled checks never call mark_collected, so a forced request
        // 30 s after one still collects.
        let t = InventoryTrigger::default();
        assert!(t.should_collect(Instant::now() + Duration::from_secs(30)));
    }

    #[test]
    fn forced_collection_is_rate_limited() {
        let t = InventoryTrigger::default();
        let t0 = Instant::now();
        assert!(t.should_collect(t0));
        t.mark_collected(t0);
        assert!(!t.should_collect(t0 + Duration::from_secs(59)));
        assert!(t.should_collect(t0 + Duration::from_secs(60)));
    }

    fn checks(uac: bool) -> SecurityChecks {
        SecurityChecks {
            encryption: Err("x".into()).into(),
            tpm: Err("x".into()).into(),
            secure_boot: Err("x".into()).into(),
            antivirus: Err("x".into()).into(),
            firewall: Err("x".into()).into(),
            administrators: Err("x".into()).into(),
            remote_desktop: Err("x".into()).into(),
            smb1: Err("x".into()).into(),
            uac: Ok(uac).into(),
        }
    }

    const CADENCE: WatchCadence = WatchCadence {
        first: Duration::from_millis(10),
        check: Duration::from_millis(10),
        resend: Duration::from_secs(3600),
    };

    #[tokio::test]
    async fn security_settings_are_sent_on_change_and_on_demand() {
        let uac = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let reads = Arc::new(AtomicU64::new(0));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let forced = Arc::new(Notify::new());
        let stop = CancellationToken::new();
        let collect = {
            let (uac, reads) = (Arc::clone(&uac), Arc::clone(&reads));
            move || {
                reads.fetch_add(1, Ordering::SeqCst);
                Some(checks(uac.load(Ordering::SeqCst)))
            }
        };
        let send = move |c: SecurityChecks| {
            let ok = tx.send(c).is_ok();
            async move { ok }
        };
        let task = tokio::spawn(watch_loop(
            "settings",
            collect,
            SecurityChecks::hash,
            send,
            CADENCE,
            Arc::clone(&forced),
            stop.clone(),
        ));
        assert_eq!(rx.recv().await.expect("first"), checks(true));
        while reads.load(Ordering::SeqCst) < 5 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(rx.try_recv().is_err(), "unchanged settings are not sent");
        forced.notify_one();
        assert_eq!(rx.recv().await.expect("forced"), checks(true));
        uac.store(false, Ordering::SeqCst);
        assert_eq!(rx.recv().await.expect("changed"), checks(false));
        stop.cancel();
        task.await.expect("task");
    }

    #[tokio::test]
    async fn a_platform_without_settings_ends_the_loop() {
        let never = |_| async { panic!("nothing to send") };
        watch_loop(
            "nothing",
            || None::<SecurityChecks>,
            SecurityChecks::hash,
            never,
            CADENCE,
            Arc::new(Notify::new()),
            CancellationToken::new(),
        )
        .await;
    }

    #[test]
    fn early_request_is_deferred_to_window_end() {
        let t = InventoryTrigger::default();
        let t0 = Instant::now();
        t.mark_collected(t0);
        let at = t0 + Duration::from_secs(10);
        assert!(!t.should_collect(at));
        assert_eq!(t.next_allowed(at), t0 + FORCED_MIN_INTERVAL);
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_requests_coalesce() {
        let t = InventoryTrigger::default();
        t.request();
        t.request();
        t.request();
        t.notified().await;
        let second = tokio::time::timeout(Duration::from_secs(1), t.notified()).await;
        assert!(second.is_err(), "three requests must yield one wake-up");
    }
}
