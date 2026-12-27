//! Installation runs and update scans, over scripted sources.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use rmm_agent_core::blocks::{ArgValue, Args, BlockRunner, PlatformBlocks, StepCtx};
use rmm_agent_core::identity::Identity;
use rmm_agent_core::patching::{Patching, Run};
use rmm_agent_core::store::{OutboxItem, STORE_KEY_FILE, Store};
use rmm_platform::updates::{Found, Installed, Restarter, UpdateSource};
use rmm_proto::patch::{
    Classification, InstallOutcome, MissingUpdate, PatchRunReport, PatchScan, RestartState, Source,
};
use rmm_proto::telemetry::decode;
use rmm_trust::store::Clock;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const NOW: u64 = 1_800_000_000;
const HOUR: u64 = 3600;
const A: &str = "00000000-0000-0000-0000-00000000000a";
const B: &str = "00000000-0000-0000-0000-00000000000b";
const C: &str = "00000000-0000-0000-0000-00000000000c";

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rmm-patching-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open(dir: &Path) -> Arc<Store> {
    let key = rmm_platform::keystore_named(dir, STORE_KEY_FILE);
    Arc::new(Store::open(dir, key.as_ref()).expect("open store"))
}

#[derive(Debug, Clone)]
struct TestClock(Arc<AtomicU64>);

impl Clock for TestClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

type Script = dyn Fn(&str, &dyn Fn() -> bool) -> Result<Installed, String> + Send + Sync;

/// An update source with scripted answers.
struct Fake {
    source: Source,
    install: Box<Script>,
    scan: Result<Found, String>,
}

impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Fake")
    }
}

impl UpdateSource for Fake {
    fn source(&self) -> Source {
        self.source
    }
    fn scan(&self) -> Result<Found, String> {
        self.scan.clone()
    }
    fn install(&self, key: &str, may_start: &dyn Fn() -> bool) -> Result<Installed, String> {
        (self.install)(key, may_start)
    }
}

#[derive(Debug, Clone, Default)]
struct FakeRestart {
    required: bool,
    delays: Arc<Mutex<Vec<Duration>>>,
}

impl Restarter for FakeRestart {
    fn restart_required(&self) -> bool {
        self.required
    }
    fn restart(&self, delay: Duration) -> Result<(), String> {
        self.delays.lock().expect("lock").push(delay);
        Ok(())
    }
}

struct Rig {
    _tmp: TempDir,
    store: Arc<Store>,
    clock: TestClock,
    restart: FakeRestart,
}

impl Rig {
    fn new() -> Self {
        let tmp = TempDir::new();
        Self {
            store: open(&tmp.0),
            _tmp: tmp,
            clock: TestClock(Arc::new(AtomicU64::new(NOW))),
            restart: FakeRestart::default(),
        }
    }

    fn with(&self, install: Box<Script>, scan: Result<Found, String>) -> Patching {
        self.with_sources(vec![Box::new(Fake {
            source: Source::Windows,
            install,
            scan,
        })])
    }

    fn with_sources(&self, sources: Vec<Box<dyn UpdateSource>>) -> Patching {
        let id = Uuid::from_u128(1);
        let identity = Identity {
            agent_id: id,
            device_id: id,
            client_id: id,
            nats_url: String::new(),
            server_url: String::new(),
        };
        Patching::new(
            &identity,
            Arc::clone(&self.store),
            Arc::new(Notify::new()),
            sources,
            Box::new(self.restart.clone()),
            Box::new(self.clock.clone()),
        )
    }

    fn installing(
        &self,
        f: impl Fn(&str, &dyn Fn() -> bool) -> Result<Installed, String> + Send + Sync + 'static,
    ) -> Patching {
        self.with(Box::new(f), Ok(Found::default()))
    }

    fn outbox(&self) -> Vec<OutboxItem> {
        self.store.outbox_peek(10).expect("peek")
    }

    /// Wait for the one queued message.
    fn queued(&self) -> OutboxItem {
        for _ in 0..500 {
            if let Some(m) = self.outbox().pop() {
                return m;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("nothing was queued");
    }

    fn report(&self) -> PatchRunReport {
        let m = self.queued();
        assert!(m.subject.ends_with(".patchrun"), "{}", m.subject);
        assert_eq!(m.priority, 0);
        let r: PatchRunReport = decode(&m.payload).expect("decode");
        assert_eq!(r.check(), Ok(()));
        assert_eq!(r.msg_id.into_bytes(), m.msg_id);
        r
    }
}

fn run(keys: &[&str], restart: bool) -> Run {
    Run::parse(
        &Uuid::from_u128(7).to_string(),
        &keys.join(","),
        "",
        i64::try_from(NOW + HOUR).expect("time"),
        restart,
    )
    .expect("run")
}

fn done(restart_required: bool) -> Result<Installed, String> {
    Ok(Installed::Done { restart_required })
}

fn outcomes(r: &PatchRunReport) -> Vec<(&str, InstallOutcome)> {
    r.results
        .iter()
        .map(|r| (r.key.as_str(), r.outcome))
        .collect()
}

#[test]
fn installs_in_order_and_restarts_inside_the_window() {
    let rig = Rig::new();
    let p = rig.installing(|key, _| match key {
        A => done(true),
        B => Err("0x80240022".into()),
        _ => Ok(Installed::NotNeeded),
    });
    p.start(run(&[A, B, C], true)).expect("start");
    let r = rig.report();
    assert_eq!(r.run_id, Uuid::from_u128(7));
    assert_eq!(
        outcomes(&r),
        [
            (A, InstallOutcome::Installed),
            (B, InstallOutcome::Failed),
            (C, InstallOutcome::NotNeeded)
        ]
    );
    assert_eq!(r.results[1].error.as_deref(), Some("0x80240022"));
    assert_eq!(r.restart, RestartState::Restarting);
    assert_eq!(
        *rig.restart.delays.lock().expect("lock"),
        [Duration::from_secs(300)]
    );
}

#[test]
fn restarts_only_when_allowed_and_when_it_fits() {
    let rig = Rig::new();
    rig.installing(|_, _| done(true))
        .start(run(&[A], false))
        .expect("start");
    assert_eq!(rig.report().restart, RestartState::Pending);

    // The update ends four minutes before the window does.
    let rig = Rig::new();
    let clock = rig.clock.clone();
    rig.installing(move |_, _| {
        clock.0.store(NOW + HOUR - 240, Ordering::SeqCst);
        done(true)
    })
    .start(run(&[A], true))
    .expect("start");
    assert_eq!(rig.report().restart, RestartState::Pending);
    assert!(rig.restart.delays.lock().expect("lock").is_empty());
}

#[test]
fn a_run_without_updates_restarts_only_if_one_is_pending() {
    for (required, expected) in [
        (true, RestartState::Restarting),
        (false, RestartState::None),
    ] {
        let mut rig = Rig::new();
        rig.restart.required = required;
        rig.installing(|_, _| panic!("must not install"))
            .start(run(&[], true))
            .expect("start");
        let r = rig.report();
        assert!(r.results.is_empty());
        assert_eq!(r.restart, expected);
    }
}

#[test]
fn nothing_starts_near_the_end_of_the_window() {
    let rig = Rig::new();
    let clock = rig.clock.clone();
    let p = rig.installing(move |key, may_start| {
        assert_eq!(key, A, "only the first update may be tried");
        assert!(may_start());
        // The download outlasts the window.
        clock.0.store(NOW + HOUR - 599, Ordering::SeqCst);
        assert!(!may_start());
        Ok(Installed::OutOfTime)
    });
    p.start(run(&[A, B], true)).expect("start");
    let r = rig.report();
    assert_eq!(
        outcomes(&r),
        [(A, InstallOutcome::Skipped), (B, InstallOutcome::Skipped)]
    );
    assert_eq!(r.restart, RestartState::None);
}

#[test]
fn a_run_cut_short_is_reported_and_not_continued() {
    let rig = Rig::new();
    let (at_b, wait_b) = mpsc::channel();
    let p = rig.installing(move |key, _| {
        if key == B {
            at_b.send(()).expect("send");
            loop {
                std::thread::park();
            }
        }
        done(false)
    });
    p.start(run(&[A, B, C], true)).expect("start");
    wait_b.recv_timeout(Duration::from_secs(5)).expect("at b");
    assert_eq!(
        p.start(run(&[C], true)),
        Err("another installation is running".into())
    );
    assert!(rig.outbox().is_empty());

    // What the next start of the agent does.
    let next = rig.installing(|_, _| panic!("must not install"));
    next.resume();
    let r = rig.report();
    assert_eq!(
        outcomes(&r),
        [
            (A, InstallOutcome::Installed),
            (B, InstallOutcome::Failed),
            (C, InstallOutcome::Skipped)
        ]
    );
    assert!(r.error.is_some());
    // Only once.
    rig.store.outbox_clear().expect("clear");
    next.resume();
    assert!(rig.outbox().is_empty());
}

#[test]
fn a_crashing_source_still_yields_a_report() {
    let rig = Rig::new();
    let p = rig.installing(|_, _| panic!("source bug (expected in this test)"));
    p.start(run(&[A], true)).expect("start");
    assert_eq!(outcomes(&rig.report()), [(A, InstallOutcome::Failed)]);
}

#[test]
fn refuses_bad_runs() {
    let rig = Rig::new();
    let p = rig.installing(|_, _| panic!("must not install"));
    let mut over = run(&[A], true);
    over.window_end = NOW;
    assert!(p.start(over).is_err());
    let mut far = run(&[A], true);
    far.window_end = NOW + 14 * HOUR;
    assert!(p.start(far).is_err());

    let id = Uuid::from_u128(7).to_string();
    for (run_id, windows, winget) in [
        ("x", A, ""),
        (&id, "KB1", ""),
        (&id, "", "A.B@--force"),
        (&id, "", "--all@1"),
    ] {
        assert!(
            Run::parse(run_id, windows, winget, 1, false).is_err(),
            "{windows} {winget}"
        );
    }
    assert!(Run::parse(&id, A, "", -1, false).is_err());
    let twice = Run::parse(&id, &format!("{A},{A}"), "", 1, false).expect("run");
    assert_eq!(twice.updates.len(), 1);
    // Refused runs leave nothing behind.
    p.resume();
    assert!(rig.outbox().is_empty());
}

#[test]
fn the_block_starts_a_run() {
    let rig = Rig::new();
    let s = |v: &str| ArgValue::Str(v.into());
    let args = Args::from([
        ("run_id".into(), s(&Uuid::from_u128(7).to_string())),
        ("windows".into(), s(A)),
        ("winget".into(), s("A.B@1.0")),
        (
            "window_end".into(),
            ArgValue::Int(i64::try_from(NOW + HOUR).expect("time")),
        ),
        ("restart".into(), ArgValue::Bool(false)),
    ]);
    let ctx = StepCtx {
        cmd_id: &[0; 16],
        params: &std::collections::BTreeMap::new(),
        deadline: std::time::Instant::now() + Duration::from_secs(60),
        max_detail: 4096,
    };
    let blocks = PlatformBlocks::for_agent(Path::new("."));
    assert!(blocks.run("patch.install", &args, &ctx).is_err());
    let blocks = blocks.with_patching(Some(rig.installing(|_, _| done(false))));
    blocks.run("patch.install", &args, &ctx).expect("started");
    // The source for the second one does not exist here.
    assert_eq!(
        outcomes(&rig.report()),
        [
            (A, InstallOutcome::Installed),
            ("A.B@1.0", InstallOutcome::Failed)
        ]
    );
}

fn missing(n: usize) -> MissingUpdate {
    MissingUpdate {
        key: Uuid::from_u128(n as u128).to_string(),
        title: "x".repeat(512),
        kb: vec!["K".repeat(32); 16],
        classification: Classification::Security,
        severity: None,
        installed_version: Some("1".repeat(512)),
        available_version: Some("2".repeat(512)),
        size_bytes: None,
        released_at: None,
    }
}

async fn scan(rig: &Rig, answer: Result<Found, String>) -> PatchScan {
    let p = rig.with(Box::new(|_, _| done(false)), answer);
    let stop = CancellationToken::new();
    p.trigger().request(false);
    let task = tokio::spawn(p.scan_loop(stop.clone()));
    let store = Arc::clone(&rig.store);
    let item = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(m) = store.outbox_peek(1).expect("peek").pop() {
                return m;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("scan queued");
    stop.cancel();
    task.await.expect("loop ends");
    assert!(item.subject.ends_with(".patch"), "{}", item.subject);
    assert!(item.payload.len() < 1024 * 1024);
    let s: PatchScan = decode(&item.payload).expect("decode");
    assert_eq!(s.check(), Ok(()));
    s
}

#[tokio::test]
async fn a_requested_scan_is_queued() {
    let s = scan(
        &Rig::new(),
        Ok(Found {
            updates: vec![missing(1)],
            restart_required: true,
            truncated: false,
        }),
    )
    .await;
    assert_eq!(s.updates, [missing(1)]);
    assert!(s.restart_required && !s.truncated);

    let s = scan(&Rig::new(), Err("search: 0x8024402C".into())).await;
    assert_eq!(s.error.as_deref(), Some("search: 0x8024402C"));
}

#[tokio::test]
async fn winget_is_only_asked_on_request() {
    for (winget, expected) in [(false, 1), (true, 2)] {
        let rig = Rig::new();
        let sources = [Source::Windows, Source::Winget].map(|source| {
            Box::new(Fake {
                source,
                install: Box::new(|_, _| done(false)),
                scan: Ok(Found::default()),
            }) as Box<dyn UpdateSource>
        });
        let p = rig.with_sources(sources.into());
        let stop = CancellationToken::new();
        p.trigger().request(winget);
        let task = tokio::spawn(p.scan_loop(stop.clone()));
        // Both sources answer at once, so a second scan would follow the
        // first within this time.
        tokio::time::sleep(Duration::from_millis(500)).await;
        stop.cancel();
        task.await.expect("loop ends");
        assert_eq!(rig.outbox().len(), expected, "winget: {winget}");
    }
}

#[tokio::test]
async fn an_oversized_scan_is_cut_to_fit_a_message() {
    let s = scan(
        &Rig::new(),
        Ok(Found {
            updates: (1..=500).map(missing).collect(),
            ..Found::default()
        }),
    )
    .await;
    assert!(s.truncated && !s.updates.is_empty() && s.updates.len() < 500);
}
