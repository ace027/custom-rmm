//! The `notify` subcommand: fan-out of the webhook outbox and signed,
//! egress-guarded delivery.
//!
//! One cycle fans out outbox rows to deliveries, leases up to [`CLAIM_LIMIT`]
//! due deliveries and sends them with at most [`CONCURRENCY`] requests in
//! flight. Each request goes only to an address the guard approved, is signed
//! per Standard Webhooks, follows no redirects and never has its body read.
//! The outcome is recorded after the request; a failure to record leaves the
//! lease to expire so the delivery is retried.
//!
//! The pool type is never named (sqlx is not a direct dependency), see [`Db`].

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use futures_util::FutureExt;
use rmm_api::recording_crypto::{Key, load_key};
use rmm_api::webhooks::open_secret;
use rmm_db::DbError;
use rmm_db::delivery::{self, Claimed};
use rmm_db::repo::Tx;
use rmm_db::scope::{Scope, begin_scoped};
use rmm_db::webhooks::event_payload;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::guard::{GuardConfig, check_url, pinned_client, resolve_checked};
use super::sign::signature_header;

/// Deliveries leased per cycle.
const CLAIM_LIMIT: i64 = 32;
/// Outbox rows fanned out per cycle.
const FANOUT_BATCH: i64 = 500;
/// How long a leased delivery is withheld from other workers.
const LEASE_SECS: i64 = 30;
/// Requests in flight at once.
const CONCURRENCY: usize = 8;
/// Pause after a cycle that did nothing or failed.
const IDLE_SLEEP: Duration = Duration::from_secs(1);
/// Role the notify pool switches to on every connection.
const DB_ROLE: &str = "rmm_notify";

type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
type BeginFn = Box<dyn Fn() -> BoxFut<Result<Tx<'static>, DbError>> + Send + Sync>;

/// Service-scoped transactions without naming the pool type.
pub struct Db {
    begin: BeginFn,
}

impl Db {
    /// Connect as the restricted `rmm_notify` role.
    pub async fn connect(url: &str) -> Result<Self, DbError> {
        let sep = if url.contains('?') { '&' } else { '?' };
        let url = format!("{url}{sep}options[statement_timeout]=10000");
        let pool = rmm_db::scope::connect_as(&url, DB_ROLE).await?;
        Ok(Self {
            begin: Box::new(move || {
                let pool = pool.clone();
                Box::pin(
                    async move { begin_scoped(&pool, &Scope::Service("notify"), "notify").await },
                )
            }),
        })
    }

    async fn begin(&self) -> Result<Tx<'static>, DbError> {
        (self.begin)().await
    }
}

/// Outcome of one request: delivered with a status, or failed with an
/// optional HTTP status and a short message that never holds a secret.
type Attempt = Result<i32, (Option<i32>, String)>;

/// Delivery worker; cheap to share, all state is behind `Arc`s.
pub struct Worker {
    db: Arc<Db>,
    key: Arc<Key>,
    guard: Arc<GuardConfig>,
    permits: Arc<Semaphore>,
    /// Clock used to decide whether a failed delivery is past its 24 h window.
    clock: fn() -> SystemTime,
}

impl Worker {
    /// A worker that signs with secrets sealed under `key` and sends only
    /// where `guard` allows.
    pub fn new(db: Db, key: Key, guard: GuardConfig) -> Self {
        Self {
            db: Arc::new(db),
            key: Arc::new(key),
            guard: Arc::new(guard),
            permits: Arc::new(Semaphore::new(CONCURRENCY)),
            clock: SystemTime::now,
        }
    }

    /// Replace the clock used for the 24 h dead check (tests).
    #[must_use]
    #[allow(dead_code)] // used by the integration tests
    pub fn with_clock(mut self, clock: fn() -> SystemTime) -> Self {
        self.clock = clock;
        self
    }

    /// One cycle: fan out, lease, deliver and record. Returns the number of
    /// outbox rows fanned out plus deliveries attempted.
    pub async fn run_once(&self) -> Result<usize> {
        let mut tx = self.db.begin().await?;
        let fanned = delivery::fan_out(&mut tx, FANOUT_BATCH).await?;
        let claimed = delivery::claim(&mut tx, CLAIM_LIMIT, LEASE_SECS).await?;
        tx.commit().await.map_err(DbError::from)?;

        let attempted = claimed.len();
        let mut tasks = JoinSet::new();
        for c in claimed {
            let permit = self.permits.clone().acquire_owned().await?;
            let (db, key, guard) = (self.db.clone(), self.key.clone(), self.guard.clone());
            let clock = self.clock;
            tasks.spawn(async move {
                let outcome = attempt(&key, &guard, &c).await;
                drop(permit);
                if let Err(err) = record(&db, &c, outcome, clock()).await {
                    // The lease expires and the delivery is retried.
                    tracing::warn!(delivery = c.delivery_id, %err, "recording delivery outcome failed");
                }
            });
        }
        while let Some(res) = tasks.join_next().await {
            if let Err(err) = res {
                tracing::warn!(%err, "delivery task failed");
            }
        }
        Ok(fanned + attempted)
    }
}

fn fail<T>(msg: impl Into<String>) -> Result<T, (Option<i32>, String)> {
    Err((None, msg.into()))
}

/// Sign and send one delivery.
async fn attempt(key: &Key, guard: &GuardConfig, c: &Claimed) -> Attempt {
    let open = |ct: &[u8], nonce: &[u8]| {
        open_secret(key, c.subscription_id, ct, nonce)
            .or_else(|_| fail("signing secret unavailable"))
    };
    let current = open(&c.secret_ct, &c.secret_nonce)?;
    let previous = c
        .prev_secret
        .as_ref()
        .map(|(ct, n)| open(ct, n))
        .transpose()?;
    let secrets: Vec<&[u8]> = std::iter::once(current.as_slice())
        .chain(previous.as_ref().map(|p| p.as_slice()))
        .collect();

    let Ok(mut url) = reqwest::Url::parse(&c.url) else {
        return fail("invalid url");
    };
    let (host, port) = check_url(guard, &url).or_else(|r| fail(format!("refused: {r:?}")))?;
    let addr = resolve_checked(guard, &host, port)
        .await
        .or_else(|r| fail(format!("refused: {r:?}")))?;
    // Connect by the host the guard approved, not the raw URL host.
    let host_for_url = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    if url.set_host(Some(&host_for_url)).is_err() {
        return fail("invalid url");
    }

    let body = event_payload(&c.outbox).to_string();
    let id = c.outbox.event_id.to_string();
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let signature = signature_header(&id, ts, body.as_bytes(), &secrets);

    // The response body is never read; dropping the response closes it.
    let resp = pinned_client(&host, addr)
        .post(url)
        .header("content-type", "application/json")
        .header("webhook-id", id)
        .header("webhook-timestamp", ts.to_string())
        .header("webhook-signature", signature)
        .body(body)
        .send()
        .await
        .or_else(|e| {
            fail(if e.is_timeout() {
                "request timed out"
            } else if e.is_connect() {
                "connection failed"
            } else {
                "request failed"
            })
        })?;
    let status = i32::from(resp.status().as_u16());
    if resp.status().is_success() {
        Ok(status)
    } else {
        Err((Some(status), format!("receiver answered {status}")))
    }
}

/// Jitter in -0.2..=0.2.
// shortcut: derived from a v4 UUID because rand is not a dependency of this
// crate; upgrade to rand if a second consumer of randomness appears.
fn jitter() -> f64 {
    let b = Uuid::new_v4().into_bytes();
    f64::from(u16::from_le_bytes([b[0], b[1]])) / f64::from(u16::MAX) * 0.4 - 0.2
}

async fn record(db: &Db, c: &Claimed, outcome: Attempt, now: SystemTime) -> Result<()> {
    let mut tx = db.begin().await?;
    match outcome {
        Ok(status) => delivery::mark_delivered(&mut tx, c.delivery_id, status).await?,
        Err((status, msg)) => {
            let dead =
                delivery::mark_failed(&mut tx, c.delivery_id, status, &msg, now.into(), jitter())
                    .await?;
            tracing::info!(delivery = c.delivery_id, dead, error = %msg, "delivery failed");
        }
    }
    tx.commit().await.map_err(DbError::from)?;
    Ok(())
}

/// Guard from the allowlist; `RMM_NOTIFY_DEV_RECEIVER_HOSTS` applies only when
/// `RMM_PROFILE=dev` (the tests include this file without the profile module).
fn guard_from_vars(vars: &std::collections::BTreeMap<String, String>) -> GuardConfig {
    let get = |k: &str| vars.get(k).map_or("", String::as_str);
    let guard = GuardConfig::from_allowlist(get("RMM_WEBHOOK_HOST_ALLOWLIST"));
    let dev_hosts = get("RMM_NOTIFY_DEV_RECEIVER_HOSTS");
    if dev_hosts.trim().is_empty() {
        return guard;
    }
    if get("RMM_PROFILE") == "dev" {
        tracing::warn!(
            hosts = dev_hosts,
            "dev receiver hosts bypass the egress address guard"
        );
        guard.with_dev_receiver_hosts(dev_hosts)
    } else {
        tracing::warn!("RMM_NOTIFY_DEV_RECEIVER_HOSTS ignored outside the dev profile");
        guard
    }
}

/// Run until `shutdown` completes; in-flight deliveries finish first.
pub async fn run(shutdown: impl Future<Output = ()>) -> Result<()> {
    let key_path =
        std::env::var("RMM_WEBHOOK_KEY_FILE").context("RMM_WEBHOOK_KEY_FILE is not set")?;
    let key = load_key(Path::new(&key_path)).map_err(|e| anyhow!("webhook key: {e}"))?;
    let allowlist = std::env::var("RMM_WEBHOOK_HOST_ALLOWLIST").unwrap_or_default();
    if allowlist.trim().is_empty() {
        tracing::warn!("RMM_WEBHOOK_HOST_ALLOWLIST is empty: every delivery will be refused");
    }
    let url = std::env::var("RMM_DATABASE_URL").context("RMM_DATABASE_URL is not set")?;
    let db = Db::connect(&url).await.context("connect database")?;
    let vars: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let guard = guard_from_vars(&vars);
    let worker = Worker::new(db, key, guard);
    tracing::info!("notify worker started");

    let mut shutdown = std::pin::pin!(shutdown);
    while (&mut shutdown).now_or_never().is_none() {
        let idle = match worker.run_once().await {
            Ok(n) => n == 0,
            Err(err) => {
                tracing::warn!(%err, "notify cycle failed");
                true
            }
        };
        if idle {
            tokio::select! {
                () = &mut shutdown => break,
                () = tokio::time::sleep(IDLE_SLEEP) => {},
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod guard_env_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn vars(profile: Option<&str>) -> BTreeMap<String, String> {
        let mut v = BTreeMap::from([
            (
                "RMM_WEBHOOK_HOST_ALLOWLIST".to_string(),
                "host.docker.internal".to_string(),
            ),
            (
                "RMM_NOTIFY_DEV_RECEIVER_HOSTS".to_string(),
                "host.docker.internal".to_string(),
            ),
        ]);
        if let Some(p) = profile {
            v.insert("RMM_PROFILE".into(), p.into());
        }
        v
    }

    fn http_ok(g: &GuardConfig) -> bool {
        let u = reqwest::Url::parse("http://host.docker.internal:9000/").expect("url");
        check_url(g, &u).is_ok()
    }

    #[test]
    fn dev_hosts_apply_only_in_dev_profile() {
        assert!(http_ok(&guard_from_vars(&vars(Some("dev")))));
        assert!(!http_ok(&guard_from_vars(&vars(None))));
        assert!(!http_ok(&guard_from_vars(&vars(Some("production")))));
    }
}
