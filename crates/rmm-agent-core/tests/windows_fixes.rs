//! The one-click fixes that run scripts, run for real: with Windows
//! PowerShell, against this computer. They reset Windows Update and renew IP
//! addresses, so they only run when `RMM_TEST_WINDOWS_FIXES=1` (CI sets it, on
//! a machine that is thrown away) and need an administrator.
#![cfg(windows)]

use std::collections::BTreeMap;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Program, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use ciborium::Value;
use rmm_agent_core::blocks::{BlockRunner, PlatformBlocks};
use rmm_agent_core::commands::Verified;
use rmm_agent_core::executor::run;
use rmm_recipe::definition::{Arg, Definition, Stage};
use rmm_recipe::result::{ActionResult, Outcome};
use rmm_trust::docs::{Command, CommandBody};
use rmm_trust::keys::Bytes;

/// One at a time: they change the whole computer.
static ALONE: Mutex<()> = Mutex::new(());

fn enabled() -> bool {
    let on = std::env::var_os("RMM_TEST_WINDOWS_FIXES").is_some_and(|v| v == "1");
    if !on {
        println!("skipping: RMM_TEST_WINDOWS_FIXES is not 1");
    }
    on
}

fn catalog(id: &str) -> Definition {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../catalog")
        .join(format!("{id}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("read")).expect("definition")
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn fix(definition: Definition, params: &[(&str, Value)]) -> ActionResult {
    let state = std::env::temp_dir().join(format!("rmm-fixes-{}", std::process::id()));
    let blocks = PlatformBlocks::native(&state);
    let params: BTreeMap<String, Value> = params
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    let cmd_id = vec![0xf1; 16];
    let v = Verified {
        command: Command {
            cmd_id: Bytes(cmd_id.clone()),
            agent_id: "agent_0000000000000001".into(),
            client_id: "client_0000000000000001".into(),
            issued_at: 0,
            expires_at: 1,
            policy_hash: Bytes(vec![0; 32]),
            body: CommandBody::Invoke {
                definition: Bytes(Vec::new()),
                params,
            },
        },
        definition,
        content_id: [0; 32],
    };
    let r = run(&v, &blocks);
    blocks.finished(&cmd_id);
    let _ = std::fs::remove_dir_all(&state);
    println!("{r:#?}");
    r
}

fn detail(r: &ActionResult, stage: Stage) -> &str {
    let s = r.stages.iter().find(|s| s.stage == stage);
    &s.unwrap_or_else(|| panic!("no {stage:?} stage")).detail
}

#[test]
fn network_refresh() {
    let _one = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !enabled() {
        return;
    }
    for renew in [false, true] {
        let r = fix(
            catalog("network.refresh"),
            &[("renew_ip", Value::Bool(renew))],
        );
        assert_eq!(r.outcome, Outcome::Succeeded);
        assert_eq!(detail(&r, Stage::Steps).contains(": renewed"), renew);
    }
}

#[test]
fn policy_sync() {
    let _one = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !enabled() {
        return;
    }
    let r = fix(catalog("device.policy-sync"), &[]);
    assert_eq!(r.outcome, Outcome::Succeeded);
    let d = detail(&r, Stage::Steps);
    assert!(d.contains("no enrollment sync task"), "{d}");
    assert!(d.contains("not joined to a domain"), "{d}");
}

/// A program that runs under another name until it is dropped.
struct Pretend(Child, PathBuf);

impl Pretend {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rmm-pretend-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("folder");
        let exe = dir.join(format!("{name}.exe"));
        let root = std::env::var_os("SystemRoot").expect("SystemRoot");
        std::fs::copy(Path::new(&root).join("System32/ping.exe"), &exe).expect("copy");
        let child = Program::new(&exe)
            .args(["-n", "3000", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .expect("start");
        Self(child, exe)
    }

    fn runs(&mut self) -> bool {
        self.0.try_wait().expect("wait").is_none()
    }
}

impl Drop for Pretend {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

#[test]
fn close_hung_app() {
    let _one = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !enabled() {
        return;
    }
    let (mut target, mut other) = (Pretend::new("OUTLOOK"), Pretend::new("EXCEL"));
    assert!(target.runs() && other.runs(), "the stand-ins must run");
    let id = format!("process {},", target.0.id());
    let mut params = vec![("mode", text("show only")), ("app", text("OUTLOOK"))];

    let r = fix(catalog("apps.close-hung"), &params);
    if detail(&r, Stage::Steps).contains("No matching") {
        // This test runs in the services' session, which the fix leaves alone
        // even when asked to close. Only a value that a caller cannot send
        // reaches it.
        params[0].1 = text("close");
        fix(catalog("apps.close-hung"), &params);
        assert!(target.runs(), "a service's process was closed");
        params[0].1 = text("show only");
        params.push(("session_id", Value::Integer(0.into())));
    }
    let r = fix(catalog("apps.close-hung"), &params);
    assert_eq!(r.outcome, Outcome::Succeeded);
    assert!(detail(&r, Stage::Steps).contains(&id));
    assert!(target.runs(), "'show only' closed it");

    params[0].1 = text("close");
    let r = fix(catalog("apps.close-hung"), &params);
    assert_eq!(r.outcome, Outcome::Succeeded);
    assert!(!target.runs(), "still running");
    assert!(other.runs(), "another app was closed");
}

fn startup_type(value: &str) {
    let ok = Program::new("sc.exe")
        .args(["config", "wuauserv", "start=", value])
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "sc config wuauserv start= {value}");
}

fn runs(service: &str) -> bool {
    let out = Program::new("sc.exe").args(["query", service]).output();
    String::from_utf8_lossy(&out.expect("sc query").stdout).contains("RUNNING")
}

fn start(service: &str) {
    let _ = Program::new("sc.exe").args(["start", service]).status();
    for _ in 0..30 {
        if runs(service) {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    panic!("{service} does not start");
}

#[test]
fn windows_update_reset() {
    let _one = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !enabled() {
        return;
    }
    let root = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"));
    let live = root.join("SoftwareDistribution");
    let old = root.join("SoftwareDistribution.rmm-old");
    let id = "windows-update.reset";

    startup_type("disabled");
    let r = fix(catalog(id), &[("mode", text("reset"))]);
    assert_eq!(r.outcome, Outcome::Failed);
    assert_eq!(r.stages.len(), 1, "stops at the precheck");
    assert!(detail(&r, Stage::Precheck).contains("is disabled"));
    startup_type("demand");

    std::fs::create_dir_all(&live).expect("folder");
    let mark = |text: &str| std::fs::write(live.join("rmm-test"), text).expect("mark");
    let read = |dir: &Path| std::fs::read_to_string(dir.join("rmm-test")).ok();
    mark("first");
    let r = fix(catalog(id), &[("mode", text("show only"))]);
    assert_eq!(r.outcome, Outcome::Succeeded);
    assert!(detail(&r, Stage::Precheck).contains("- renames"));
    assert_eq!(
        read(&live).as_deref(),
        Some("first"),
        "'show only' moved it"
    );

    let r = fix(catalog(id), &[("mode", text("reset"))]);
    assert_eq!(r.outcome, Outcome::Succeeded);
    assert!(live.is_dir() && read(&live).is_none(), "a new folder");
    assert_eq!(read(&old).as_deref(), Some("first"));

    // A failure after the rename puts the folder back.
    mark("second");
    let mut failing = catalog(id);
    let mut last = failing.steps[0].clone();
    let script = "$ErrorActionPreference = 'Stop'\nexit 1\n";
    last.args.insert("script".into(), Arg::Lit(text(script)));
    failing.steps.push(last);
    let r = fix(failing, &[("mode", text("reset"))]);
    assert_eq!(r.outcome, Outcome::RolledBack);
    assert_eq!(read(&live).as_deref(), Some("second"), "not put back");
    assert!(!old.exists());

    // A program that holds a file in the new folder keeps the old one from
    // being put back. What ran before must run again all the same.
    mark("third");
    for name in ["BITS", "wuauserv"] {
        start(name);
    }
    let mut held = catalog(id);
    let mut last = held.steps[0].clone();
    let script = "$ErrorActionPreference = 'Stop'\n\
        $held = Join-Path $env:SystemRoot 'SoftwareDistribution\\rmm-held'\n\
        for ($i = 0; $i -lt 60 -and -not (Test-Path $held); $i++) { Start-Sleep 1 }\n\
        exit 1\n";
    last.args.insert("script".into(), Arg::Lit(text(script)));
    held.steps.push(last);
    let (new, moved) = (live.join("rmm-held"), old.join("rmm-test"));
    let holder = std::thread::spawn(move || {
        for _ in 0..600 {
            let third = std::fs::read_to_string(&moved).is_ok_and(|t| t == "third");
            if third
                && let Ok(f) = std::fs::File::options()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .share_mode(0)
                    .open(&new)
            {
                return Some(f);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        None
    });
    let r = fix(held, &[("mode", text("reset"))]);
    let file = holder.join().expect("thread");
    assert!(file.is_some(), "no file was held");
    assert_eq!(r.outcome, Outcome::Failed, "the folder is not back");
    let d = detail(&r, Stage::Rollback);
    assert!(d.contains("Could not put"), "{d}");
    for name in ["BITS", "wuauserv"] {
        assert!(d.contains(&format!("{name} is running.")), "{d}");
        assert!(runs(name), "{name} was left stopped");
    }
    assert_eq!(
        read(&old).as_deref(),
        Some("third"),
        "the old folder is kept"
    );
}

/// Shows what cleaning this computer would do; deletes nothing.
#[test]
fn cleaning_shows_what_it_would_do() {
    let _one = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    if !enabled() {
        return;
    }
    for (id, days) in [
        ("maintenance.disk-cleanup", "older_than_days"),
        ("maintenance.recycle-bin", "deleted_days_ago"),
    ] {
        let days = (days, Value::Integer(30.into()));
        let r = fix(catalog(id), &[("mode", text("show only")), days]);
        assert_eq!(r.outcome, Outcome::Succeeded);
        assert!(detail(&r, Stage::Steps).contains("would delete"));
    }
}
