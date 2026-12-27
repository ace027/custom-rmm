//! The live management tools' view of a real Windows: services, processes and
//! the registry. Registry and service changes need an elevated session, which
//! the CI runner has.
#![cfg(windows)]

use std::process::{Command, Stdio};

use rmm_platform::manage::{Manager, manager};
use rmm_proto::tools::{RegData, RegPath, ServiceStatus, StartType};

fn m() -> Box<dyn Manager> {
    manager().expect("Windows has a manager")
}

fn elevated() -> bool {
    Command::new("net")
        .arg("session")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn services_are_listed_with_their_configuration() {
    let all = m().services().expect("services");
    assert!(all.len() > 50, "only {} services", all.len());
    let rpc = all
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case("RpcSs"))
        .expect("RpcSs");
    assert_eq!(rpc.status, ServiceStatus::Running);
    assert_eq!(rpc.start_type, Some(StartType::Automatic));
    assert!(rpc.pid.is_some() && rpc.account.is_some());
    assert!(rpc.description.as_ref().is_some_and(|d| d.len() > 10));
    assert_ne!(rpc.display_name, rpc.name);
    assert_eq!(&m().service("rpcss").expect("one"), rpc);
    let e = m().service("NoSuchService_rmm_test").expect_err("missing");
    assert_eq!(e.code, "not_found");
}

#[test]
fn start_type_changes_and_comes_back() {
    if !elevated() {
        println!("skipping: not elevated");
        return;
    }
    let get = || m().service("W32Time").expect("W32Time").start_type;
    let was = get().expect("start type");
    for t in [
        StartType::Manual,
        StartType::AutomaticDelayed,
        StartType::Automatic,
        StartType::Disabled,
        was,
    ] {
        m().set_start_type("W32Time", t).expect("change");
        assert_eq!(get(), Some(t));
    }
    // Spooler is in a load order group, where Windows allows no delay. The
    // refused change leaves nothing behind.
    let spooler = || m().service("Spooler").expect("Spooler").start_type;
    let was = spooler().expect("start type");
    m().set_start_type("Spooler", StartType::Manual)
        .expect("change");
    let e = m().set_start_type("Spooler", StartType::AutomaticDelayed);
    assert_eq!(e.expect_err("no delay").code, "refused");
    assert_eq!(spooler(), Some(StartType::Manual));
    m().set_start_type("Spooler", was).expect("restore");
}

#[test]
fn a_process_is_found_and_ended() {
    let mut child = Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(Stdio::null())
        .spawn()
        .expect("spawn");
    let all = m().processes().expect("processes");
    let p = all.iter().find(|p| p.pid == child.id()).expect("child");
    assert_eq!(p.parent_pid, std::process::id());
    assert!(p.name.eq_ignore_ascii_case("ping.exe"));
    let path = p.path.as_deref().expect("path").to_ascii_lowercase();
    assert!(path.ends_with("\\system32\\ping.exe"), "{path}");
    assert!(p.user.as_deref().is_some_and(|u| u.contains('\\')));
    assert!(p.memory_bytes.is_some_and(|b| b > 0));
    let started = p.started_at_ms.expect("start time");

    let e = m()
        .end_process(p.pid, started + 1)
        .expect_err("other start");
    assert_eq!(e.code, "not_found");
    assert_eq!(child.try_wait().expect("wait"), None, "still running");
    m().end_process(p.pid, started).expect("end");
    assert!(child.wait().expect("wait").code() == Some(1));
}

#[test]
fn processes_windows_needs_are_critical() {
    let all = m().processes().expect("processes");
    let csrss = all
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case("csrss.exe"))
        .expect("csrss");
    assert!(m().is_critical(4));
    assert!(!m().is_critical(std::process::id()));
    if elevated() {
        assert!(m().is_critical(csrss.pid));
    }
}

#[test]
fn registry_round_trip() {
    if !elevated() {
        println!("skipping: not elevated");
        return;
    }
    let m = m();
    let root =
        RegPath::parse(&format!("HKLM\\SOFTWARE\\RmmTest{}", std::process::id())).expect("path");
    let child = root.child("Child");
    assert!(!m.key_exists(&root).expect("exists"));
    m.create_key(&child).expect("create");
    assert!(m.key_exists(&root).expect("exists"));
    assert!(!m.is_link(&root).expect("link"));

    let values = [
        ("", RegData::Sz("default".into())),
        ("binary", RegData::Binary((0..=255).collect())),
        ("dword", RegData::Dword(u32::MAX)),
        ("empty", RegData::Sz(String::new())),
        ("expand", RegData::ExpandSz("%SystemRoot%".into())),
        ("multi", RegData::MultiSz(vec!["a".into(), "ü".into()])),
        ("none", RegData::Binary(Vec::new())),
        ("qword", RegData::Qword(u64::MAX)),
    ];
    for (name, data) in &values {
        m.set_value(&root, name, data).expect("set");
        let got = m.value(&root, name, 65_536).expect("get").expect("some");
        assert_eq!((&got.data, got.truncated), (data, false), "{name}");
    }
    let l = m.list_key(&root, 65_536).expect("list");
    assert_eq!(l.subkeys, ["Child"]);
    let mut listed: Vec<_> = l
        .values
        .iter()
        .map(|v| (v.name.as_str(), &v.data))
        .collect();
    listed.sort_by_key(|(n, _)| *n);
    let want: Vec<_> = values.iter().map(|(n, d)| (*n, d)).collect();
    assert_eq!(listed, want);

    m.set_value(&root, "long", &RegData::Sz("x".repeat(5000)))
        .expect("set");
    let long = m.value(&root, "long", 100).expect("get").expect("some");
    assert_eq!((long.truncated, long.size), (true, 10_002));
    assert_eq!(long.data, RegData::Sz("x".repeat(50)));

    assert_eq!(m.value(&root, "nope", 10).expect("get"), None);
    let e = m.value(&root.child("nope"), "", 10).expect_err("no key");
    assert_eq!(e.code, "not_found");
    m.delete_value(&root, "dword").expect("delete");
    let e = m.delete_value(&root, "dword").expect_err("gone");
    assert_eq!(e.code, "not_found");
    assert!(m.delete_key(&root).is_err(), "has a subkey");
    m.delete_key(&child).expect("delete child");
    m.delete_key(&root).expect("delete");
    assert!(!m.key_exists(&root).expect("exists"));
}

#[test]
fn large_keys_are_listed() {
    let path = RegPath::parse("HKCR").expect("path");
    let l = m().list_key(&path, 64).expect("list");
    assert!(l.subkeys.len() > 1000, "only {}", l.subkeys.len());
}
