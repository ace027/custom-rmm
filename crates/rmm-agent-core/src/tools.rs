//! The live management tools: a shell session without a terminal.
//!
//! [`ToolsPty`] stands in for the PTY of a session, so grants, the hardware
//! key check, flow control, liveness, `max_duration`, technician lockout and
//! the session indicator are exactly those of a shell. What would be
//! keystrokes are request lines, what would be terminal output are response
//! lines (see [`rmm_proto::tools`]).
//!
//! Reads and changes run on one thread each: changes keep their order, and
//! lists stay live while a service takes its time to stop. Closing the session
//! drops changes that have not started; one that has started is finished.
//!
//! Limits enforced here, whatever the server asks for:
//! - the agent, the processes it runs under and their service are left alone,
//!   so a session cannot cut off the device it manages; that includes the
//!   service's registry key;
//! - processes Windows cannot run without are not ended;
//! - a registry change whose previous content is too large to report in full
//!   is refused, because it could not be audited or undone;
//! - keys near a root and key trees containing links are not deleted.
//!
//! Every change is logged on the device with its target, but without registry
//! data, which can hold secrets.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rmm_platform::PlatformError;
use rmm_platform::manage::Manager;
use rmm_platform::pty::Pty;
use rmm_proto::tools::{
    DeleteKey, EndProcess, Hive, KeyListing, LIST_VALUE_BYTES, MAX_REQUEST, MAX_RESPONSE,
    MAX_TREE_BYTES, MAX_TREE_KEYS, MAX_VALUE_BYTES, Op, ProcessInfo, RegPath, RegValue, Request,
    Response, ServiceInfo, ServiceStatus, SetValue, StartType, ToolError, TreeKey,
};
use serde::Serialize;
use serde_json::{Value, json};

/// How long a service may take to start or to stop.
const SERVICE_TIMEOUT: Duration = Duration::from_secs(60);
/// Requests waiting per thread; more are refused.
const QUEUE: usize = 32;
/// Shortest time between two process lists that gives a usable CPU share.
const MIN_CPU_INTERVAL: Duration = Duration::from_millis(100);

type Outcome<T> = Result<T, ToolError>;

/// Outcome of a change with the state around it.
#[derive(Debug, Default)]
struct Change {
    before: Option<Value>,
    after: Option<Value>,
    error: Option<ToolError>,
}

impl Change {
    fn refused(error: ToolError) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

/// What a change was aimed at, for the device's log. Registry data is left out:
/// it can hold secrets.
fn target(op: &Op, before: Option<&Value>) -> String {
    match op {
        Op::ServicesStart(s) | Op::ServicesStop(s) | Op::ServicesRestart(s) => s.name.clone(),
        Op::ServicesSetStartType(s) => format!("{} to {:?}", s.name, s.start_type),
        Op::ProcessesEnd(p) => {
            // Every process of the tree; unknown when the request was refused.
            let named: Vec<String> = before
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|b| format!("{} ({})", b["name"].as_str().unwrap_or("?"), b["pid"]))
                .collect();
            if named.is_empty() {
                p.pid.to_string()
            } else {
                named.join(", ")
            }
        }
        Op::RegistrySetValue(v) => format!("{} value {:?}", v.path, v.name),
        Op::RegistryDeleteValue(v) => format!("{} value {:?}", v.path, v.name),
        Op::RegistryCreateKey(k) => k.path.clone(),
        Op::RegistryDeleteKey(k) => k.path.clone(),
        Op::Hello
        | Op::ServicesList
        | Op::ProcessesList
        | Op::RegistryList(_)
        | Op::RegistryGetValue(_) => String::new(),
    }
}

/// The part of a path below a control set's `Services` key, in lower case:
/// empty for that key itself, `None` for a path elsewhere.
fn below_services(path: &RegPath) -> Option<Vec<String>> {
    let parts: Vec<String> = path.sub.split('\\').map(str::to_lowercase).collect();
    match parts.as_slice() {
        [system, set, services, rest @ ..]
            if path.hive == Hive::LocalMachine
                && system == "system"
                && (set == "currentcontrolset" || set.starts_with("controlset"))
                && services == "services" =>
        {
            Some(rest.to_vec())
        }
        _ => None,
    }
}

fn to_json(v: &impl Serialize) -> Option<Value> {
    serde_json::to_value(v).ok()
}

/// Processor time per process at the previous list.
#[derive(Debug)]
struct CpuSample {
    at: Instant,
    used: HashMap<(u32, Option<u64>), u64>,
}

/// Executes tool requests against a [`Manager`].
#[derive(Debug)]
pub struct Tools {
    manager: Arc<dyn Manager>,
    own_pid: u32,
    cpu: Mutex<Option<CpuSample>>,
}

impl Tools {
    /// Tools for the machine behind `manager`; `own_pid` is the agent.
    pub fn new(manager: Arc<dyn Manager>, own_pid: u32) -> Self {
        Self {
            manager,
            own_pid,
            cpu: Mutex::new(None),
        }
    }

    /// Execute one request.
    pub fn handle(&self, req: &Request) -> Response {
        if req.op.is_write() {
            let c = self.change(&req.op);
            tracing::info!(
                op = req.op.name(),
                target = ?target(&req.op, c.before.as_ref()),
                error = ?c.error,
                "management change"
            );
            return Response {
                id: req.id,
                ok: c.error.is_none(),
                result: None,
                error: c.error,
                before: c.before,
                after: c.after,
            };
        }
        let (result, error) = match self.read(&req.op) {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        Response {
            id: req.id,
            ok: error.is_none(),
            result,
            error,
            before: None,
            after: None,
        }
    }

    fn read(&self, op: &Op) -> Outcome<Value> {
        let value = match op {
            Op::Hello => Some(json!({ "version": 1 })),
            Op::ServicesList => to_json(&self.manager.services()?),
            Op::ProcessesList => to_json(&self.processes()?),
            Op::RegistryList(k) => to_json(&self.list_key(&k.path)?),
            Op::RegistryGetValue(v) => {
                let path = RegPath::parse(&v.path)?;
                let value = self
                    .manager
                    .value(&path, &v.name, MAX_VALUE_BYTES)?
                    .ok_or_else(|| ToolError::new("not_found", "the value does not exist"))?;
                to_json(&value)
            }
            _ => None,
        };
        value.ok_or_else(|| ToolError::new("failed", "no answer for this request"))
    }

    fn change(&self, op: &Op) -> Change {
        let r = match op {
            Op::ServicesStart(s) => self.service(&s.name, |m, _| {
                m.start_service(&s.name, SERVICE_TIMEOUT)?;
                Ok(Some(ServiceStatus::Running))
            }),
            Op::ServicesStop(s) => self.service(&s.name, |m, _| {
                m.stop_service(&s.name, SERVICE_TIMEOUT)?;
                Ok(Some(ServiceStatus::Stopped))
            }),
            Op::ServicesRestart(s) => self.service(&s.name, |m, before| {
                if before.start_type == Some(StartType::Disabled) {
                    // It would stop and then not start again.
                    return Err(ToolError::refused("the service is disabled"));
                }
                m.stop_service(&s.name, SERVICE_TIMEOUT)?;
                m.start_service(&s.name, SERVICE_TIMEOUT)?;
                Ok(Some(ServiceStatus::Running))
            }),
            Op::ServicesSetStartType(s) => self.service(&s.name, |m, _| {
                m.set_start_type(&s.name, s.start_type)?;
                Ok(None)
            }),
            Op::ProcessesEnd(p) => self.end_process(p),
            Op::RegistrySetValue(v) => self.set_value(v),
            Op::RegistryDeleteValue(v) => self.delete_value(&v.path, &v.name),
            Op::RegistryCreateKey(k) => self.create_key(&k.path),
            Op::RegistryDeleteKey(k) => self.delete_key(k),
            Op::Hello
            | Op::ServicesList
            | Op::ProcessesList
            | Op::RegistryList(_)
            | Op::RegistryGetValue(_) => Err(ToolError::invalid("not a change")),
        };
        r.unwrap_or_else(Change::refused)
    }

    /// The agent and every process it runs under.
    fn own_processes(&self, all: &[ProcessInfo]) -> HashSet<u32> {
        let mut own = HashSet::from([self.own_pid]);
        let mut at = all.iter().find(|p| p.pid == self.own_pid);
        while let Some(p) = at {
            at = all
                .iter()
                .find(|q| q.pid == p.parent_pid && q.started_at_ms <= p.started_at_ms)
                .filter(|q| own.insert(q.pid));
        }
        own
    }

    /// Run `f` on a service. `f` returns the state the service should be in
    /// afterwards, which is checked.
    fn service(
        &self,
        name: &str,
        f: impl FnOnce(&dyn Manager, &ServiceInfo) -> Outcome<Option<ServiceStatus>>,
    ) -> Outcome<Change> {
        let before = self.manager.service(name)?;
        if let Some(pid) = before.pid
            && self
                .own_processes(&self.manager.processes()?)
                .contains(&pid)
        {
            return Err(ToolError::refused(
                "this service runs the RMM agent; changing it here would cut off the device",
            ));
        }
        let done = f(self.manager.as_ref(), &before);
        let after = self.manager.service(name);
        let error = match (done, &after) {
            (Err(e), _) => Some(e),
            (Ok(Some(want)), Ok(now)) if now.status != want => Some(ToolError::new(
                "failed",
                "the service did not stay in the requested state",
            )),
            _ => None,
        };
        Ok(Change {
            before: to_json(&before),
            after: after.ok().as_ref().and_then(to_json),
            error,
        })
    }

    fn processes(&self) -> Outcome<Vec<ProcessInfo>> {
        let mut all = self.manager.processes()?;
        let at = Instant::now();
        let mut last = self.cpu.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(prev) = last.as_ref() {
            let wall = at.duration_since(prev.at);
            let cpus = std::thread::available_parallelism().map_or(1, usize::from);
            let total = wall.as_secs_f64() * 1000.0 * cpus as f64;
            if wall >= MIN_CPU_INTERVAL {
                for p in &mut all {
                    // A process that is new since then used all its time since.
                    let before = prev.used.get(&(p.pid, p.started_at_ms)).unwrap_or(&0);
                    p.cpu_percent = p.cpu_time_ms.map(|now| {
                        let share = now.saturating_sub(*before) as f64 / total * 100.0;
                        (share.min(100.0) * 10.0).round() / 10.0
                    });
                }
            }
        }
        *last = Some(CpuSample {
            at,
            used: all
                .iter()
                .filter_map(|p| Some(((p.pid, p.started_at_ms), p.cpu_time_ms?)))
                .collect(),
        });
        Ok(all)
    }

    fn end_process(&self, req: &EndProcess) -> Outcome<Change> {
        let all = self.manager.processes()?;
        let root = all
            .iter()
            .find(|p| p.pid == req.pid && p.started_at_ms == Some(req.started_at_ms))
            .ok_or_else(|| ToolError::new("not_found", "the process is no longer running"))?;
        let mut targets = vec![root];
        if req.tree {
            let mut next = 0;
            while let Some(&parent) = targets.get(next) {
                next += 1;
                for p in &all {
                    // An older "child" belongs to an earlier process whose id
                    // was reused.
                    if p.parent_pid == parent.pid
                        && p.started_at_ms >= parent.started_at_ms
                        && !targets.iter().any(|t| t.pid == p.pid)
                    {
                        targets.push(p);
                    }
                }
            }
        }
        let own = self.own_processes(&all);
        for p in &targets {
            let why = if own.contains(&p.pid) {
                "the RMM agent depends on it"
            } else if self.manager.is_critical(p.pid) {
                "Windows cannot run without it"
            } else {
                continue;
            };
            return Err(ToolError::refused(format!(
                "{} ({}) cannot be ended: {why}",
                p.name, p.pid
            )));
        }
        let mut ended = Vec::new();
        let mut errors = Vec::new();
        for p in &targets {
            let r = match p.started_at_ms {
                Some(t) => self.manager.end_process(p.pid, t),
                None => Err(ToolError::new("failed", "the process cannot be opened")),
            };
            match r {
                Ok(()) => ended.push(p.pid),
                // A child often ends together with its parent.
                Err(e) if e.code == "not_found" && p.pid != root.pid => ended.push(p.pid),
                Err(e) => errors.push((p.pid, e)),
            }
        }
        let failed: Vec<Value> = errors
            .iter()
            .map(|(pid, e)| json!({"pid": pid, "message": e.message}))
            .collect();
        let error = match errors.pop() {
            None => None,
            Some((_, e)) if targets.len() == 1 => Some(e),
            Some(_) => Some(ToolError::new(
                "partial",
                format!(
                    "{} of {} processes could not be ended",
                    failed.len(),
                    targets.len()
                ),
            )),
        };
        Ok(Change {
            before: to_json(&targets),
            after: Some(json!({"ended": ended, "failed": failed})),
            error,
        })
    }

    fn list_key(&self, path: &str) -> Outcome<KeyListing> {
        if path.is_empty() {
            return Ok(KeyListing {
                subkeys: Hive::ALL.iter().map(|h| h.as_str().to_owned()).collect(),
                ..KeyListing::default()
            });
        }
        let path = RegPath::parse(path)?;
        let mut listing = self.manager.list_key(&path, LIST_VALUE_BYTES)?;
        if path.depth() == 0 {
            // Do not offer what `RegPath::parse` refuses.
            listing
                .subkeys
                .retain(|k| RegPath::parse(&path.child(k).to_string()).is_ok());
        }
        Ok(listing)
    }

    /// The complete current value, for the audit.
    fn whole_value(&self, path: &RegPath, name: &str) -> Outcome<Option<RegValue>> {
        if name.contains('\0') {
            return Err(ToolError::invalid("invalid value name"));
        }
        let v = self.manager.value(path, name, MAX_VALUE_BYTES)?;
        if v.as_ref().is_some_and(|v| v.truncated) {
            return Err(ToolError::new(
                "too_large",
                "the current value is larger than 64 KiB, so the change could not be audited",
            ));
        }
        Ok(v)
    }

    /// Parse the path of a registry change, refusing the key of the service the
    /// agent runs under: changing it cuts off the device at the next restart.
    fn writable(&self, path: &str) -> Outcome<RegPath> {
        let path = RegPath::parse(path)?;
        let Some(below) = below_services(&path) else {
            return Ok(path);
        };
        let own = self.own_processes(&self.manager.processes()?);
        let services = self.manager.services()?;
        let mut names = services
            .iter()
            .filter(|s| s.pid.is_some_and(|pid| own.contains(&pid)))
            .map(|s| s.name.to_lowercase())
            .peekable();
        if names.peek().is_none() {
            return Err(ToolError::refused(
                "the RMM agent's own service is unknown, so the services in the registry are not \
                 changed",
            ));
        }
        if below.first().is_some_and(|key| names.any(|n| n == *key)) {
            return Err(ToolError::refused(
                "this key belongs to the service that runs the RMM agent; changing it here would \
                 cut off the device",
            ));
        }
        Ok(path)
    }

    fn set_value(&self, req: &SetValue) -> Outcome<Change> {
        let path = self.writable(&req.path)?;
        req.value.encode()?;
        let before = self.whole_value(&path, &req.name)?;
        let error = self.manager.set_value(&path, &req.name, &req.value).err();
        let after = self.manager.value(&path, &req.name, MAX_VALUE_BYTES);
        Ok(Change {
            before: before.as_ref().and_then(to_json),
            after: after.ok().flatten().as_ref().and_then(to_json),
            error,
        })
    }

    fn delete_value(&self, path: &str, name: &str) -> Outcome<Change> {
        let path = self.writable(path)?;
        let before = self
            .whole_value(&path, name)?
            .ok_or_else(|| ToolError::new("not_found", "the value does not exist"))?;
        let error = self.manager.delete_value(&path, name).err();
        let after = self.manager.value(&path, name, MAX_VALUE_BYTES);
        Ok(Change {
            before: to_json(&before),
            after: after.ok().flatten().as_ref().and_then(to_json),
            error,
        })
    }

    fn create_key(&self, path: &str) -> Outcome<Change> {
        let path = self.writable(path)?;
        if self.manager.key_exists(&path)? {
            return Err(ToolError::invalid(format!("{path} already exists")));
        }
        // Missing parents are created as well, so report them.
        let mut at = RegPath {
            hive: path.hive,
            sub: String::new(),
        };
        let mut missing = Vec::new();
        for part in path.sub.split('\\') {
            at = at.child(part);
            if !missing.is_empty() || !self.manager.key_exists(&at)? {
                missing.push(at.clone());
            }
        }
        let error = self.manager.create_key(&path).err();
        let created: Vec<String> = missing
            .iter()
            .filter(|p| self.manager.key_exists(p).unwrap_or(false))
            .map(RegPath::to_string)
            .collect();
        Ok(Change {
            before: None,
            after: Some(json!({ "created": created })),
            error,
        })
    }

    /// Every key of a tree with its complete values, parents first.
    fn tree(&self, root: &RegPath) -> Outcome<Vec<(RegPath, TreeKey)>> {
        let too_large = || {
            ToolError::new(
                "too_large",
                format!(
                    "the key holds more than {MAX_TREE_KEYS} keys or 64 KiB, too much to audit; \
                     delete parts of it first"
                ),
            )
        };
        let mut out = Vec::new();
        let mut bytes = 0u64;
        let mut todo = VecDeque::from([root.clone()]);
        while let Some(path) = todo.pop_front() {
            if self.manager.is_link(&path)? {
                return Err(ToolError::refused(format!("{path} is a link")));
            }
            let l = self.manager.list_key(&path, MAX_TREE_BYTES)?;
            for v in &l.values {
                bytes += v.size + v.name.len() as u64;
            }
            for k in &l.subkeys {
                bytes += k.len() as u64;
                todo.push_back(path.child(k));
            }
            if l.incomplete
                || bytes > MAX_TREE_BYTES as u64
                || out.len() + 1 + todo.len() > MAX_TREE_KEYS
            {
                return Err(too_large());
            }
            let key = TreeKey {
                path: path.to_string(),
                values: l.values,
            };
            out.push((path, key));
        }
        Ok(out)
    }

    fn delete_key(&self, req: &DeleteKey) -> Outcome<Change> {
        let path = self.writable(&req.path)?;
        let system = path
            .sub
            .split('\\')
            .next()
            .is_some_and(|k| k.eq_ignore_ascii_case("SYSTEM"));
        let min = match path.hive {
            // Windows does not start without `Select`, `Setup` or a control set.
            Hive::LocalMachine if system => 3,
            Hive::LocalMachine | Hive::Users => 2,
            Hive::ClassesRoot | Hive::CurrentConfig => 1,
        };
        // The `Services` key of a control set holds the agent's own service.
        if path.depth() < min || below_services(&path).is_some_and(|b| b.is_empty()) {
            return Err(ToolError::refused(format!("{path} is not deleted")));
        }
        let tree = self.tree(&path)?;
        if tree.len() > 1 && !req.recursive {
            return Err(ToolError::refused("the key has subkeys"));
        }
        // Deepest first and one by one: exactly the keys reported are deleted,
        // and a key that got a new subkey meanwhile stays.
        let error = tree
            .iter()
            .rev()
            .find_map(|(p, _)| self.manager.delete_key(p).err());
        let keys = |t: &[(RegPath, TreeKey)]| {
            let keys: Vec<&TreeKey> = t.iter().map(|(_, k)| k).collect();
            Some(json!({ "keys": keys }))
        };
        Ok(Change {
            before: keys(&tree),
            after: if error.is_some() {
                self.tree(&path).ok().and_then(|t| keys(&t))
            } else {
                None
            },
            error,
        })
    }
}

fn failure(id: u32, error: ToolError) -> Response {
    Response {
        id,
        ok: false,
        result: None,
        error: Some(error),
        before: None,
        after: None,
    }
}

/// A response as one line.
fn line(r: &Response) -> Vec<u8> {
    let encode = |r: &Response| serde_json::to_vec(r).unwrap_or_default();
    let mut out = encode(r);
    if out.len() >= MAX_RESPONSE {
        let e = ToolError::new("too_large", "the answer is too large");
        out = encode(&failure(r.id, e));
    }
    out.push(b'\n');
    out
}

/// State shared by the threads of one session.
#[derive(Debug, Default)]
struct Shared {
    /// The session is over: do not start queued requests.
    stop: AtomicBool,
    /// The request stream is unusable.
    broken: AtomicBool,
}

/// The tools of one session behind the [`Pty`] interface.
#[derive(Debug)]
pub struct ToolsPty {
    shared: Arc<Shared>,
    reader: Option<LineReader>,
    writer: Option<RequestWriter>,
}

impl ToolsPty {
    /// Start the session's threads. They end when the session drops the
    /// reader or the writer.
    pub fn spawn(manager: Arc<dyn Manager>) -> io::Result<Self> {
        Self::with_tools(Arc::new(Tools::new(manager, std::process::id())))
    }

    /// Like [`ToolsPty::spawn`] with prepared [`Tools`].
    pub fn with_tools(tools: Arc<Tools>) -> io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let (out, out_rx) = sync_channel(4);
        let lane = |name: &str| {
            let (tx, rx) = sync_channel(QUEUE);
            let (tools, shared, out) = (Arc::clone(&tools), Arc::clone(&shared), out.clone());
            std::thread::Builder::new()
                .name(name.to_owned())
                .spawn(move || run(&tools, &shared, &rx, &out))?;
            Ok::<_, io::Error>(tx)
        };
        let reads = lane("rmm-tools-read")?;
        let writes = lane("rmm-tools-write")?;
        Ok(Self {
            reader: Some(LineReader {
                lines: out_rx,
                rest: io::Cursor::new(Vec::new()),
            }),
            writer: Some(RequestWriter {
                shared: Arc::clone(&shared),
                buf: Vec::new(),
                reads,
                writes,
                out,
            }),
            shared,
        })
    }
}

fn run(tools: &Tools, shared: &Shared, rx: &Receiver<Request>, out: &SyncSender<Vec<u8>>) {
    for req in rx {
        if shared.stop.load(Ordering::SeqCst) || out.send(line(&tools.handle(&req))).is_err() {
            break;
        }
    }
}

#[derive(Debug)]
struct LineReader {
    lines: Receiver<Vec<u8>>,
    rest: io::Cursor<Vec<u8>>,
}

impl Read for LineReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let n = self.rest.read(buf)?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            match self.lines.recv() {
                Ok(l) => self.rest = io::Cursor::new(l),
                Err(_) => return Ok(0),
            }
        }
    }
}

#[derive(Debug)]
struct RequestWriter {
    shared: Arc<Shared>,
    buf: Vec<u8>,
    reads: SyncSender<Request>,
    writes: SyncSender<Request>,
    out: SyncSender<Vec<u8>>,
}

impl RequestWriter {
    fn dispatch(&self, raw: &[u8]) {
        let refused = match serde_json::from_slice::<Request>(raw) {
            Ok(req) => {
                let lane = if req.op.is_write() {
                    &self.writes
                } else {
                    &self.reads
                };
                let id = req.id;
                match lane.try_send(req) {
                    Ok(()) => return,
                    Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                        failure(id, ToolError::refused("too many requests are waiting"))
                    }
                }
            }
            Err(e) => {
                // Answer under its id, so a newer server learns that this
                // agent does not know the request.
                let id = serde_json::from_slice::<Value>(raw)
                    .ok()
                    .and_then(|v| u32::try_from(v.get("id")?.as_u64()?).ok())
                    .unwrap_or(0);
                failure(id, ToolError::invalid(format!("unreadable request: {e}")))
            }
        };
        let _ = self.out.send(line(&refused));
    }
}

impl Write for RequestWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        while let Some(end) = self.buf.iter().position(|b| *b == b'\n') {
            let rest = self.buf.split_off(end + 1);
            let raw = std::mem::replace(&mut self.buf, rest);
            if raw.len() > 1 {
                self.dispatch(&raw);
            }
        }
        if self.buf.len() > MAX_REQUEST {
            self.shared.broken.store(true, Ordering::SeqCst);
            return Err(io::Error::other("request line too long"));
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Pty for ToolsPty {
    fn reader(&mut self) -> Box<dyn Read + Send> {
        match self.reader.take() {
            Some(r) => Box::new(r),
            None => Box::new(io::empty()),
        }
    }

    fn writer(&mut self) -> Box<dyn Write + Send> {
        match self.writer.take() {
            Some(w) => Box::new(w),
            None => Box::new(io::sink()),
        }
    }

    fn resize(&self, _cols: u16, _rows: u16) -> Result<(), PlatformError> {
        Ok(())
    }

    fn kill(&mut self) -> Result<(), PlatformError> {
        self.shared.stop.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn try_wait(&mut self) -> Result<Option<i32>, PlatformError> {
        Ok(self.shared.broken.load(Ordering::SeqCst).then_some(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_names_the_target_without_registry_data() {
        let op = |v: Value| serde_json::from_value::<Request>(v).expect("request").op;
        let set = op(json!({"id": 1, "op": "registry.set_value", "params": {
            "path": "HKLM\\SOFTWARE\\X", "name": "Password",
            "value": {"type": "REG_SZ", "data": "hunter2"}}}));
        assert_eq!(target(&set, None), "HKLM\\SOFTWARE\\X value \"Password\"");
        let end = op(json!({"id": 1, "op": "processes.end",
            "params": {"pid": 5, "started_at_ms": 1, "tree": true}}));
        assert_eq!(target(&end, None), "5");
        let before = json!([{"name": "a.exe", "pid": 5}, {"name": "b.exe", "pid": 6}]);
        assert_eq!(target(&end, Some(&before)), "a.exe (5), b.exe (6)");
        let stop = op(json!({"id": 1, "op": "services.stop", "params": {"name": "Spooler"}}));
        assert_eq!(target(&stop, None), "Spooler");
    }
}
