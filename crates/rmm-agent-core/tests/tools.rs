//! The live management tools against the in-memory manager: what is changed,
//! what is refused, what is reported before and after, and a whole session
//! over the shell pump. `FakeManager` exists in debug builds only.
#![cfg(debug_assertions)]

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Duration;

use rmm_agent_core::shell::{
    MemoryLink, PtyFactory, REASON_CLOSED_BY_RELAY, SessionConfig, ShellManager,
};
use rmm_agent_core::shell_verify::VerifiedGrant;
use rmm_agent_core::tools::{Tools, ToolsPty};
use rmm_platform::fake::FakeManager;
use rmm_platform::manage::Manager;
use rmm_platform::pty::{Pty, ShellKind};
use rmm_proto::shell::{MAX_CHUNK, ShellCtl, ShellIn, ShellOut};
use rmm_proto::tools::{MAX_REQUEST, ProcessInfo, RegData, RegPath, Request, Response};
use rmm_trust::docs::ShellGrant;
use rmm_trust::keys::Bytes;
use serde_json::{Value, json};

const KEY: &str = "HKLM\\SOFTWARE\\RmmTest";

struct Fixture {
    fake: Arc<FakeManager>,
    tools: Tools,
}

/// The agent is process 210, started by 201, which the service Spooler (200)
/// started.
fn agent_under_spooler() -> Fixture {
    let fake = Arc::new(FakeManager::new());
    for (pid, parent_pid) in [(201, 200), (210, 201)] {
        fake.add_process(process(pid, parent_pid));
    }
    let tools = Tools::new(fake.clone(), 210);
    Fixture { fake, tools }
}

fn process(pid: u32, parent_pid: u32) -> ProcessInfo {
    ProcessInfo {
        pid,
        parent_pid,
        name: format!("p{pid}.exe"),
        path: None,
        user: None,
        memory_bytes: None,
        started_at_ms: Some(1_000_000 + u64::from(pid)),
        cpu_time_ms: Some(0),
        cpu_percent: None,
    }
}

fn fixture() -> Fixture {
    let fake = Arc::new(FakeManager::new());
    let tools = Tools::new(fake.clone(), 9999);
    Fixture { fake, tools }
}

impl Fixture {
    fn ask(&self, op: &str, params: Value) -> Response {
        let req: Request =
            serde_json::from_value(json!({"id": 7, "op": op, "params": params})).expect("request");
        let r = self.tools.handle(&req);
        assert_eq!(r.id, 7);
        assert_eq!(r.ok, r.error.is_none());
        r
    }

    fn ok(&self, op: &str, params: Value) -> Response {
        let r = self.ask(op, params);
        assert_eq!(r.error, None, "{op}");
        r
    }

    /// The error code of a request that must fail.
    fn err(&self, op: &str, params: Value) -> String {
        self.ask(op, params).error.expect("must fail").code
    }

    fn pids(&self) -> Vec<u32> {
        let all = self.fake.processes().expect("processes");
        all.iter().map(|p| p.pid).collect()
    }

    fn end(&self, pid: u32, tree: bool) -> Response {
        let started = 1_000_000 + u64::from(pid);
        self.ask(
            "processes.end",
            json!({"pid": pid, "started_at_ms": started, "tree": tree}),
        )
    }
}

#[test]
fn service_changes_report_both_states() {
    let f = fixture();
    let r = f.ok("services.stop", json!({"name": "Spooler"}));
    assert_eq!(r.before.expect("before")["status"], "running");
    assert_eq!(r.after.expect("after")["status"], "stopped");
    let r = f.ok("services.restart", json!({"name": "Spooler"}));
    assert_eq!(r.after.expect("after")["status"], "running");
    let r = f.ok(
        "services.set_start_type",
        json!({"name": "Spooler", "start_type": "disabled"}),
    );
    assert_eq!(r.before.expect("before")["start_type"], "automatic");
    assert_eq!(r.after.expect("after")["start_type"], "disabled");
    let calls = f.fake.service_calls();
    assert_eq!(
        f.err("services.restart", json!({"name": "Spooler"})),
        "refused"
    );
    assert_eq!(
        f.fake.service_calls(),
        calls,
        "a disabled service is not stopped"
    );
    assert_eq!(f.err("services.stop", json!({"name": "Nope"})), "not_found");
    let list = f.ok("services.list", Value::Null).result.expect("result");
    assert_eq!(list[0]["name"], "spooler");
}

#[test]
fn the_agents_own_service_and_processes_are_left_alone() {
    let f = agent_under_spooler();
    for (op, params) in [
        ("services.stop", json!({"name": "Spooler"})),
        ("services.restart", json!({"name": "Spooler"})),
        (
            "services.set_start_type",
            json!({"name": "Spooler", "start_type": "disabled"}),
        ),
    ] {
        assert_eq!(f.err(op, params), "refused", "{op}");
    }
    assert!(f.fake.service_calls().is_empty());
    let before = f.pids();
    for pid in [210, 201, 200] {
        assert_eq!(f.end(pid, false).error.expect("refused").code, "refused");
    }
    assert_eq!(f.end(200, true).error.expect("refused").code, "refused");
    assert_eq!(f.pids(), before);
}

/// The four registry changes, aimed at `path`.
fn registry_changes(path: &str) -> [(&'static str, Value); 4] {
    let start = json!({"type": "REG_DWORD", "data": 4});
    [
        (
            "registry.set_value",
            json!({"path": path, "name": "Start", "value": start}),
        ),
        (
            "registry.delete_value",
            json!({"path": path, "name": "Start"}),
        ),
        ("registry.create_key", json!({"path": path})),
        (
            "registry.delete_key",
            json!({"path": path, "recursive": true}),
        ),
    ]
}

/// Create the key `path` with a value `Start`.
fn service_key(f: &Fixture, path: &str) -> RegPath {
    let key = RegPath::parse(path).expect("path");
    f.fake.create_key(&key).expect("create");
    f.fake
        .set_value(&key, "Start", &RegData::Dword(2))
        .expect("set");
    key
}

#[test]
fn the_agents_own_service_key_is_left_alone() {
    let f = agent_under_spooler();
    for path in [
        "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Spooler",
        "HKEY_LOCAL_MACHINE\\system\\currentcontrolset\\SERVICES\\SPOOLER\\",
        "HKLM\\SYSTEM\\ControlSet001\\Services\\Spooler",
        "HKLM\\SYSTEM\\ControlSet002\\Services\\spooler\\Parameters\\Deep",
    ] {
        let key = service_key(&f, path);
        for (op, params) in registry_changes(path) {
            let e = f.ask(op, params).error.expect("must fail");
            assert_eq!(e.code, "refused", "{op} {path}");
            assert!(e.message.contains("runs the RMM agent"), "{op} {path}");
        }
        let start = f.fake.value(&key, "Start", 64).expect("value");
        assert_eq!(start.expect("still there").data, RegData::Dword(2));
    }
    // Neither with a key above it.
    for path in [
        "HKLM\\SYSTEM",
        "HKLM\\SYSTEM\\CurrentControlSet",
        "HKLM\\SYSTEM\\ControlSet001\\Services",
    ] {
        let all = json!({"path": path, "recursive": true});
        assert_eq!(f.err("registry.delete_key", all), "refused", "{path}");
    }
}

#[test]
fn other_service_keys_can_be_changed() {
    let f = agent_under_spooler();
    // A name that only starts like the agent's service is another service.
    let path = "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Spooler2";
    service_key(&f, path);
    let [set, delete, _, delete_key] = registry_changes(path);
    f.ok(set.0, set.1);
    f.ok(delete.0, delete.1);
    f.ok(delete_key.0, delete_key.1);
    f.ok("registry.create_key", json!({"path": path}));
}

#[test]
fn service_keys_are_closed_when_the_agents_service_is_unknown() {
    let f = fixture();
    let path = "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Other";
    service_key(&f, path);
    for (op, params) in registry_changes(path) {
        assert_eq!(f.err(op, params), "refused", "{op}");
    }
    f.ok("registry.list", json!({"path": path}));
}

#[test]
fn keys_windows_needs_to_start_are_not_deleted() {
    let f = agent_under_spooler();
    for path in ["HKLM\\SYSTEM\\Select", "HKLM\\system\\Setup"] {
        let key = service_key(&f, path);
        let all = json!({"path": path, "recursive": true});
        assert_eq!(f.err("registry.delete_key", all), "refused", "{path}");
        assert!(f.fake.key_exists(&key).expect("exists"));
    }
}

#[test]
fn ending_processes() {
    let f = fixture();
    // The id alone is not enough: it may have been reused.
    let stale = json!({"pid": 111, "started_at_ms": 5});
    assert_eq!(f.err("processes.end", stale), "not_found");
    // Critical, also as part of a tree.
    assert_eq!(f.end(4, true).error.expect("refused").code, "refused");
    assert_eq!(f.pids(), [4, 100, 110, 111, 200]);

    // An older process with the same parent id is not a child.
    let mut old = process(50, 100);
    old.started_at_ms = Some(1);
    f.fake.add_process(old);
    let r = f.end(100, true);
    assert_eq!(r.error, None);
    let before = r.before.expect("before");
    let named: Vec<_> = before.as_array().expect("list").iter().collect();
    assert_eq!(named.len(), 3);
    assert_eq!(named[0]["name"], "app.exe");
    assert_eq!(r.after.expect("after")["ended"], json!([100, 110, 111]));
    assert_eq!(f.pids(), [4, 200, 50]);
}

#[test]
fn cpu_share_needs_two_lists() {
    let f = fixture();
    let first = f.ok("processes.list", Value::Null).result.expect("result");
    assert_eq!(first[1]["cpu_percent"], Value::Null);
    f.fake.set_cpu_time(100, 1_000_000);
    std::thread::sleep(Duration::from_millis(120));
    let second = f.ok("processes.list", Value::Null).result.expect("result");
    assert_eq!(second[1]["cpu_percent"], 100.0);
    assert_eq!(second[2]["cpu_percent"], 0.0);
}

#[test]
fn registry_values_report_before_and_after() {
    let f = fixture();
    let set = |data: Value| json!({"path": KEY, "name": "Port", "value": data});
    let r = f.ok(
        "registry.set_value",
        set(json!({"type": "REG_DWORD", "data": 80})),
    );
    assert_eq!(r.before, None, "a new value");
    assert_eq!(r.after.expect("after")["data"], 80);
    let r = f.ok(
        "registry.set_value",
        set(json!({"type": "REG_SZ", "data": "http"})),
    );
    let before = r.before.expect("before");
    assert_eq!(
        (&before["type"], &before["data"]),
        (&json!("REG_DWORD"), &json!(80))
    );
    assert_eq!(r.after.expect("after")["data"], "http");
    let got = f.ok("registry.get_value", json!({"path": KEY, "name": "port"}));
    assert_eq!(got.result.expect("result")["data"], "http");
    let r = f.ok(
        "registry.delete_value",
        json!({"path": KEY, "name": "Port"}),
    );
    assert_eq!(r.before.expect("before")["data"], "http");
    assert_eq!(r.after, None);
    let gone = json!({"path": KEY, "name": "Port"});
    assert_eq!(f.err("registry.delete_value", gone), "not_found");
    let nowhere = json!({"path": "HKLM\\SOFTWARE\\Nope", "name": "",
                         "value": {"type": "REG_SZ", "data": ""}});
    assert_eq!(f.err("registry.set_value", nowhere), "not_found");
}

#[test]
fn credential_hives_are_closed() {
    let f = fixture();
    for path in ["HKLM\\SAM", "HKLM\\SECURITY\\Policy\\Secrets"] {
        assert_eq!(f.err("registry.list", json!({"path": path})), "refused");
        assert_eq!(
            f.err("registry.create_key", json!({"path": path})),
            "refused"
        );
    }
    let sam = RegPath {
        hive: rmm_proto::tools::Hive::LocalMachine,
        sub: "SAM".into(),
    };
    f.fake.create_key(&sam).expect("create");
    let hklm = f.ok("registry.list", json!({"path": "HKLM"})).result;
    assert_eq!(hklm.expect("result")["subkeys"], json!(["SOFTWARE"]));
    let roots = f.ok("registry.list", json!({"path": ""})).result;
    let roots = &roots.expect("result")["subkeys"];
    assert_eq!(roots, &json!(["HKLM", "HKU", "HKCR", "HKCC"]));
}

#[test]
fn keys_are_created_and_deleted_with_their_content() {
    let f = fixture();
    let deep = format!("{KEY}\\A\\B");
    let r = f.ok("registry.create_key", json!({"path": deep}));
    assert_eq!(
        r.after.expect("after")["created"],
        json!([format!("{KEY}\\A"), deep])
    );
    assert_eq!(
        f.err("registry.create_key", json!({"path": deep})),
        "invalid"
    );
    f.ok(
        "registry.set_value",
        json!({"path": deep, "name": "x", "value": {"type": "REG_BINARY", "data": "beef"}}),
    );
    let a = format!("{KEY}\\A");
    assert_eq!(f.err("registry.delete_key", json!({"path": a})), "refused");
    assert_eq!(
        f.err(
            "registry.delete_key",
            json!({"path": "HKLM\\SOFTWARE", "recursive": true})
        ),
        "refused"
    );
    let r = f.ok("registry.delete_key", json!({"path": a, "recursive": true}));
    let before = r.before.expect("before");
    assert_eq!(before["keys"][1]["path"], deep);
    assert_eq!(before["keys"][1]["values"][0]["data"], "beef");
    assert_eq!(r.after, None);
    let left = f.ok("registry.list", json!({"path": KEY})).result;
    assert_eq!(left.expect("result")["subkeys"], json!([]));
}

#[test]
fn trees_that_cannot_be_audited_are_not_deleted() {
    let f = fixture();
    let path = RegPath::parse(&format!("{KEY}\\Big")).expect("path");
    f.fake.create_key(&path).expect("create");
    let half = RegData::Binary(vec![1; 40 * 1024]);
    f.fake.set_value(&path, "a", &half).expect("set");
    f.fake.set_value(&path, "b", &half).expect("set");
    let big = json!({"path": path.to_string(), "recursive": true});
    assert_eq!(f.err("registry.delete_key", big), "too_large");

    let wide = RegPath::parse(&format!("{KEY}\\Wide")).expect("path");
    for i in 0..500 {
        f.fake
            .create_key(&wide.child(&i.to_string()))
            .expect("create");
    }
    let many = json!({"path": wide.to_string(), "recursive": true});
    assert_eq!(f.err("registry.delete_key", many), "too_large");

    let link = RegPath::parse(&format!("{KEY}\\L\\Link")).expect("path");
    f.fake.create_key(&link).expect("create");
    f.fake.make_link(&link);
    let linked = json!({"path": format!("{KEY}\\L"), "recursive": true});
    assert_eq!(f.err("registry.delete_key", linked), "refused");
    assert!(f.fake.key_exists(&link).expect("exists"));
}

fn pty() -> (Box<dyn Read + Send>, Box<dyn Write + Send>, ToolsPty) {
    let mut p = ToolsPty::spawn(Arc::new(FakeManager::new())).expect("spawn");
    (p.reader(), p.writer(), p)
}

fn read_response(r: &mut dyn Read) -> Value {
    let mut out = Vec::new();
    let mut b = [0u8; 1];
    while r.read(&mut b).expect("read") == 1 && b[0] != b'\n' {
        out.push(b[0]);
    }
    serde_json::from_slice(&out).expect("json")
}

#[test]
fn unknown_requests_are_answered_under_their_id() {
    let (mut r, mut w, _p) = pty();
    w.write_all(b"{\"id\":3,\"op\":\"disks.format\"}\n")
        .expect("write");
    let v = read_response(r.as_mut());
    assert_eq!(
        (&v["id"], &v["error"]["code"]),
        (&json!(3), &json!("invalid"))
    );
    w.write_all(b"{\"id\":0,\"op\":\"session.hello\"}\n")
        .expect("write");
    assert_eq!(read_response(r.as_mut())["result"]["version"], 1);
    w.write_all(b"nonsense\n").expect("write");
    assert_eq!(read_response(r.as_mut())["id"], 0);
    drop(w);
    assert_eq!(r.read(&mut [0; 8]).expect("eof"), 0, "threads end");
}

#[test]
fn an_endless_line_ends_the_session() {
    let (_r, mut w, mut p) = pty();
    assert_eq!(p.try_wait().expect("wait"), None);
    assert!(w.write_all(&vec![b'x'; MAX_REQUEST + 1]).is_err());
    assert_eq!(p.try_wait().expect("wait"), Some(1));
}

#[test]
fn nothing_starts_after_the_session_closed() {
    let fake = Arc::new(FakeManager::new());
    let mut p = ToolsPty::spawn(fake.clone()).expect("spawn");
    let (mut r, mut w) = (p.reader(), p.writer());
    p.kill().expect("kill");
    w.write_all(b"{\"id\":1,\"op\":\"services.stop\",\"params\":{\"name\":\"Spooler\"}}\n")
        .expect("write");
    drop(w);
    assert_eq!(r.read(&mut [0; 8]).expect("eof"), 0);
    assert!(fake.service_calls().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_runs_over_the_shell_pump() {
    let link = Arc::new(MemoryLink::new());
    let fake = Arc::new(FakeManager::new());
    let big = RegPath::parse(KEY).expect("path");
    for i in 0..3000 {
        fake.create_key(&big.child(&format!("a-rather-long-subkey-name-{i:06}")))
            .expect("create");
    }
    let shared = fake.clone();
    let factory: PtyFactory = Arc::new(move |kind, _, _, _| {
        assert_eq!(kind, ShellKind::Tools);
        Ok(Box::new(ToolsPty::spawn(shared.clone()).expect("spawn")))
    });
    let manager = ShellManager::with_pty_factory(
        "agent",
        link.clone(),
        None,
        SessionConfig::default(),
        factory,
    );
    let v = VerifiedGrant {
        grant: ShellGrant {
            grant_id: Bytes(vec![1; 16]),
            agent_id: "agent".into(),
            client_id: "client".into(),
            tech_id: "tech".into(),
            cred_id: Bytes(vec![2; 16]),
            issued_at: 1,
            open_by: 2,
            max_duration: 60,
            shell: "tools".into(),
            record: false,
            e2e_pubkey: None,
            run_as: None,
        },
        tech_id: "tech".into(),
        kind: ShellKind::Tools,
    };
    let sid = v.sid();
    let m = manager.clone();
    tokio::task::spawn_blocking(move || m.open(v))
        .await
        .expect("task")
        .expect("open");
    let mut relay = link.relay(&sid).expect("relay");

    // One request split over two messages, answered over several chunks.
    let req = json!({"id": 9, "op": "registry.list", "params": {"path": KEY}}).to_string() + "\n";
    let (a, b) = req.as_bytes().split_at(20);
    for part in [a, b] {
        let msg = ShellIn::Data {
            data: part.to_vec().into(),
        };
        relay
            .input
            .send(msg.to_cbor().expect("cbor"))
            .await
            .expect("send");
    }
    let mut got = Vec::new();
    let mut chunks = 0;
    while !got.ends_with(b"\n") {
        let msg = tokio::time::timeout(Duration::from_secs(10), relay.out.recv())
            .await
            .expect("in time")
            .expect("open");
        let ShellOut::Data { seq, data } = msg else {
            panic!("unexpected {msg:?}");
        };
        assert!(data.0.len() <= MAX_CHUNK);
        got.extend(data.0);
        chunks += 1;
        let ack = ShellCtl::Ack { seq }.to_cbor().expect("cbor");
        relay.ctl.send(ack).await.expect("ack");
    }
    assert!(chunks > 1);
    let r: Response = serde_json::from_slice(&got).expect("response");
    let subkeys = &r.result.expect("result")["subkeys"];
    assert_eq!(subkeys.as_array().expect("list").len(), 3000);

    let close = ShellCtl::Close.to_cbor().expect("cbor");
    relay.ctl.send(close).await.expect("close");
    let last = tokio::time::timeout(Duration::from_secs(5), relay.out.recv())
        .await
        .expect("in time");
    let want = ShellOut::Closed {
        reason: REASON_CLOSED_BY_RELAY.into(),
    };
    assert_eq!(last, Some(want));
}
