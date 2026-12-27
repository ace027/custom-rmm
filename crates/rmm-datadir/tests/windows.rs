//! Real owners and access lists on NTFS. Needs an elevated administrator, as
//! on the CI runner. The Guests group stands in for a standard user.
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rmm_datadir::{prepare, relock, secure, undo_prepare};

const OTHER: &str = "*S-1-5-32-546";

fn icacls(path: &Path, args: &[&str]) {
    // icacls takes a forward slash for the start of an option.
    let path = path.display().to_string().replace('/', "\\");
    let out = Command::new("icacls")
        .arg(path)
        .args(args)
        .output()
        .expect("run icacls");
    assert!(out.status.success(), "icacls {args:?}: {out:?}");
}

/// Owner and access list as SDDL.
fn sddl(path: &Path) -> String {
    let out = Command::new("powershell")
        // Set by a PowerShell 7 parent, whose modules Windows PowerShell cannot load.
        .env_remove("PSModulePath")
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "(Get-Acl -LiteralPath '{}').GetSecurityDescriptorSddlForm('Owner,Access')",
            path.display()
        ))
        .output()
        .expect("run powershell");
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout)
        .expect("utf-8")
        .trim()
        .to_owned()
}

/// Owner and the sorted access entries. Windows works out the "inherited" mark
/// of a file by comparing it with its parent when it is read, so the mark can
/// change without anyone touching the file.
fn owner_and_access(path: &Path) -> Vec<String> {
    let mut parts: Vec<String> = sddl(path)
        .replace(";ID;", ";;")
        .split('(')
        .map(str::to_owned)
        .collect();
    parts[1..].sort();
    parts
}

fn assert_root_locked(root: &Path) {
    let got = sddl(root);
    assert!(got.starts_with("O:BAD:P"), "{got}");
    assert!(
        got.ends_with("(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)") && got.matches("(A;").count() == 2,
        "{got}"
    );
}

fn assert_content_locked(path: &Path) {
    let got = sddl(path);
    assert_eq!(got.matches("(A;").count(), 2, "{got}");
    assert!(
        got.contains(";FA;;;SY)") && got.contains(";FA;;;BA)"),
        "{got}"
    );
}

/// A folder to work in, removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rmm-datadir-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        // Elevated administrators own what they create; make sure of it here.
        icacls(&dir, &["/setowner", "*S-1-5-32-544"]);
        Self(dir)
    }

    fn root(&self) -> PathBuf {
        self.0.join("RMM")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
    icacls(path, &["/setowner", "*S-1-5-32-544"]);
}

/// A data folder with an identity, a running slot and its state.
fn agent_files(root: &Path) {
    for dir in [
        "",
        "trust",
        "slots",
        "slots/a",
        "quarantine",
        "quarantine/01",
    ] {
        fs::create_dir_all(root.join(dir)).expect("mkdir");
        icacls(&root.join(dir), &["/setowner", "*S-1-5-32-544"]);
    }
    for file in [
        "identity.json",
        "agent.key",
        "agent-store.db",
        "trust/manifest.env",
        "state.json",
        "slots/a/rmm-agent.exe",
        "quarantine/01/manifest.json",
        "quarantine/01/000000",
    ] {
        write(&root.join(file), file);
    }
}

fn junction(link: &Path, target: &Path) {
    let out = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .expect("mklink");
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn a_new_folder_is_locked_and_undo_removes_it() {
    let s = Scratch::new("new");
    let report = prepare(&s.root(), false).expect("prepare");
    assert_eq!(report, rmm_datadir::Report::default());
    assert_root_locked(&s.root());
    undo_prepare(&s.root()).expect("undo");
    assert!(!s.root().exists());
    undo_prepare(&s.root()).expect("undo twice");

    prepare(&s.root(), false).expect("prepare again");
    fs::write(s.root().join("x"), "x").expect("write");
    assert_content_locked(&s.root().join("x"));
    undo_prepare(&s.root()).expect("undo keeps a used folder");
    assert!(s.root().join("x").exists());
}

#[test]
fn first_install_never_uses_a_folder_that_was_there() {
    let s = Scratch::new("fresh");
    // Even with a trusted owner: nothing on disk proves where it came from.
    agent_files(&s.root());
    let report = prepare(&s.root(), false).expect("prepare");
    assert_root_locked(&s.root());
    assert_eq!(fs::read_dir(s.root()).expect("list").count(), 0);
    let aside = report.set_aside.expect("set aside");
    assert_root_locked(&aside);
    assert!(aside.join("0-RMM").join("identity.json").exists());
}

#[test]
fn first_install_moves_a_link_and_not_its_target() {
    let s = Scratch::new("rootlink");
    let target = s.0.join("elsewhere");
    write(&target.join("theirs.txt"), "theirs");
    let before = sddl(&target);
    junction(&s.root(), &target);
    prepare(&s.root(), false).expect("prepare");
    assert_root_locked(&s.root());
    assert!(!s.root().join("theirs.txt").exists());
    assert!(target.join("theirs.txt").exists());
    assert_eq!(sddl(&target), before);
}

#[test]
fn an_installed_agent_keeps_everything() {
    let s = Scratch::new("installed");
    agent_files(&s.root());
    for _ in 0..2 {
        let report = prepare(&s.root(), true).expect("prepare");
        assert_eq!(report, rmm_datadir::Report::default());
        assert_eq!(secure(&s.root()).expect("secure"), report);
        assert_eq!(relock(&s.root()).expect("relock"), report);
    }
    assert_root_locked(&s.root());
    for file in ["identity.json", "state.json", "slots/a/rmm-agent.exe"] {
        assert_eq!(fs::read_to_string(s.root().join(file)).expect("read"), file);
        assert_content_locked(&s.root().join(file));
    }
}

#[test]
fn an_installed_agent_in_a_foreign_folder_keeps_its_identity_only() {
    let s = Scratch::new("foreign");
    agent_files(&s.root());
    // The owner shuts everyone else out, administrators included.
    icacls(&s.root(), &["/setowner", OTHER]);
    icacls(
        &s.root(),
        &["/inheritance:r", "/grant:r", &format!("{OTHER}:(OI)(CI)F")],
    );
    let report = prepare(&s.root(), true).expect("prepare");
    assert!(report.foreign_owner);
    assert_root_locked(&s.root());
    for file in [
        "identity.json",
        "agent.key",
        "agent-store.db",
        "trust/manifest.env",
    ] {
        assert_eq!(fs::read_to_string(s.root().join(file)).expect("read"), file);
    }
    assert_content_locked(&s.root().join("identity.json"));
    for left in ["slots", "state.json", "quarantine"] {
        assert!(!s.root().join(left).exists(), "{left}");
    }
    let aside = report.set_aside.expect("set aside").join("0-RMM");
    assert!(aside.join("quarantine/01/000000").exists());
    // Copies: whoever has the old file open does not have the new one.
    assert!(aside.join("identity.json").exists());
    // Settled: the next repair keeps everything.
    assert!(!prepare(&s.root(), true).expect("again").foreign_owner);
}

#[test]
fn a_failed_prepare_puts_the_folder_back() {
    use std::os::windows::fs::OpenOptionsExt;
    let s = Scratch::new("putback");
    agent_files(&s.root());
    icacls(&s.root(), &["/setowner", OTHER]);
    // FILE_SHARE_DELETE only: the folder can be moved but this file not read.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(4)
        .open(s.root().join("agent.key"))
        .expect("hold");
    let result = prepare(&s.root(), true);
    drop(held);
    assert!(result.is_err());
    for file in ["identity.json", "agent.key", "slots/a/rmm-agent.exe"] {
        assert!(s.root().join(file).exists(), "{file}");
    }
    assert!(prepare(&s.root(), true).expect("retry").foreign_owner);
    assert!(s.root().join("agent.key").exists());
}

#[test]
fn every_start_takes_the_folder_back() {
    for run in [secure, relock] {
        let s = Scratch::new("start");
        agent_files(&s.root());
        icacls(&s.root(), &["/setowner", OTHER]);
        icacls(
            &s.root(),
            &["/inheritance:r", "/grant:r", &format!("{OTHER}:(OI)(CI)F")],
        );
        icacls(
            &s.root().join("slots/a/rmm-agent.exe"),
            &["/grant", &format!("{OTHER}:F")],
        );
        let report = run(&s.root()).expect("lock");
        assert!(report.foreign_owner);
        assert!(report.untrusted.is_empty());
        assert_root_locked(&s.root());
        assert_content_locked(&s.root().join("slots"));
        assert_content_locked(&s.root().join("slots/a/rmm-agent.exe"));
        assert!(s.root().join("state.json").exists());

        // The next installer still knows, and only once.
        assert!(!run(&s.root()).expect("next start").foreign_owner);
        assert!(prepare(&s.root(), true).expect("prepare").foreign_owner);
        assert!(!s.root().join("slots").exists());
        assert!(s.root().join("identity.json").exists());
        assert!(!prepare(&s.root(), true).expect("again").foreign_owner);
    }
}

#[test]
fn other_contents_are_moved_out() {
    let s = Scratch::new("planted");
    agent_files(&s.root());
    let target = s.0.join("elsewhere");
    write(&target.join("theirs.txt"), "theirs");
    let before = sddl(&target);
    junction(&s.root().join("pending"), &target);
    fs::hard_link(target.join("theirs.txt"), s.root().join("health.json")).expect("hard link");
    write(&s.root().join("trust/extra.env"), "x");
    icacls(&s.root().join("trust/extra.env"), &["/setowner", OTHER]);

    // The agent only reports them.
    let mut found = relock(&s.root()).expect("relock").untrusted;
    found.sort();
    let mut expected: Vec<PathBuf> = ["health.json", "pending", "trust/extra.env"]
        .iter()
        .map(|p| p.split('/').collect())
        .collect();
    expected.sort();
    assert_eq!(found, expected);
    assert!(s.root().join("trust/extra.env").exists());

    let report = secure(&s.root()).expect("secure");
    assert!(!report.foreign_owner);
    for gone in ["health.json", "pending", "trust/extra.env"] {
        assert!(!s.root().join(gone).exists(), "{gone}");
    }
    // `pending` belongs to the updater, whose files are only used together.
    assert!(!s.root().join("slots").exists());
    assert!(!s.root().join("state.json").exists());
    assert!(s.root().join("identity.json").exists());
    assert_eq!(sddl(&target), before);
    assert!(target.join("theirs.txt").exists());
    assert_eq!(secure(&s.root()).expect("again").untrusted.len(), 0);
}

#[test]
fn quarantined_files_keep_their_owner_and_access() {
    let s = Scratch::new("quarantine");
    agent_files(&s.root());
    let dir = s.root().join("quarantine").join("01");
    icacls(&dir.join("000000"), &["/setowner", OTHER]);
    let before = owner_and_access(&dir.join("000000"));
    let report = secure(&s.root()).expect("secure");
    assert!(report.untrusted.is_empty());
    assert_eq!(owner_and_access(&dir.join("000000")), before);

    // The manifest decides where files are restored to, so it is not exempt.
    icacls(&dir.join("manifest.json"), &["/setowner", OTHER]);
    let report = secure(&s.root()).expect("secure");
    assert_eq!(
        report.untrusted,
        [PathBuf::from("quarantine").join("01").join("manifest.json")]
    );
}

#[test]
fn a_link_in_place_of_an_installed_folder_is_refused() {
    let s = Scratch::new("refuse");
    let target = s.0.join("elsewhere");
    write(&target.join("theirs.txt"), "theirs");
    let before = sddl(&target);
    junction(&s.root(), &target);
    assert!(secure(&s.root()).is_err());
    assert!(relock(&s.root()).is_err());
    assert!(prepare(&s.root(), true).is_err());
    assert_eq!(sddl(&target), before);
}
