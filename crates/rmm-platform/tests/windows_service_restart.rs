//! Every service that `catalog/service.restart.json` offers really stops and
//! starts again through the service blocks. A service that others depend on
//! would refuse to stop. Needs an elevated Windows session, like
//! `windows_spooler`.
#![cfg(windows)]

use std::time::Duration;

use rmm_platform::services::{ServiceState, services};

const DEFINITION: &str = include_str!("../../../catalog/service.restart.json");
const TIMEOUT: Duration = Duration::from_secs(60);

/// `net session` succeeds only in an elevated session.
fn elevated() -> bool {
    std::process::Command::new("net")
        .arg("session")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn offered_services_restart() {
    if !elevated() {
        println!("skipping: not elevated");
        return;
    }
    let def: serde_json::Value = serde_json::from_str(DEFINITION).expect("definition");
    let names = def["params"][0]["enum_values"].as_array().expect("choices");
    let scm = services();
    let mut restarted = 0;
    for name in names.iter().map(|n| n.as_str().expect("text")) {
        // A service that is missing or off here may be disabled; leave it.
        if scm.query(name).expect("query") != ServiceState::Running {
            println!("{name}: not running here");
            continue;
        }
        scm.stop(name, TIMEOUT)
            .unwrap_or_else(|e| panic!("stop {name}: {e}"));
        scm.start(name, TIMEOUT)
            .unwrap_or_else(|e| panic!("start {name}: {e}"));
        println!("{name}: restarted");
        restarted += 1;
    }
    assert!(restarted > 0, "no offered service was running");
}
