//! In-memory test platform (debug builds only).
//!
//! [`FakeServices`] stands in for the Windows SCM in CI: it starts with
//! `Spooler` running and changes state only when told to, so waits never
//! block. Service names are case-insensitive, as on Windows.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rmm_proto::tools::{
    KeyListing, ProcessInfo, RegData, RegPath, RegValue, ServiceInfo, ServiceStatus, StartType,
    ToolError,
};

use crate::PlatformError;
use crate::manage::{self, Manager};
use crate::pty::Pty;
use crate::services::{Result, ServiceState, Services};

/// Environment variable naming a service whose start leaves it stopped.
pub const FAIL_START_ENV: &str = "RMM_AGENT_FAKE_FAIL_START";

/// In-memory service table.
#[derive(Debug)]
pub struct FakeServices {
    states: Mutex<BTreeMap<String, ServiceState>>,
    fail_start: Option<String>,
    calls: Mutex<Vec<String>>,
}

fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

impl Default for FakeServices {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeServices {
    /// A table holding only `Spooler`, running.
    pub fn new() -> Self {
        Self::with_services(&[("Spooler", ServiceState::Running)])
    }

    /// A table holding exactly `services`.
    pub fn with_services(services: &[(&str, ServiceState)]) -> Self {
        Self {
            states: Mutex::new(services.iter().map(|(n, s)| (key(n), *s)).collect()),
            fail_start: None,
            calls: Mutex::new(Vec::new()),
        }
    }

    /// [`FakeServices::new`] honouring [`FAIL_START_ENV`].
    pub fn from_env() -> Self {
        let mut f = Self::new();
        f.fail_start = std::env::var(FAIL_START_ENV)
            .ok()
            .filter(|v| !v.is_empty())
            .map(|v| key(&v));
        f
    }

    /// Make `start` of `name` report success but leave the service stopped,
    /// like a service that exits right after starting.
    #[must_use]
    pub fn fail_start(mut self, name: &str) -> Self {
        self.fail_start = Some(key(name));
        self
    }

    /// Set a service's state (creating it).
    pub fn set(&self, name: &str, state: ServiceState) {
        lock(&self.states).insert(key(name), state);
    }

    /// Every mutating call so far, e.g. `stop spooler`.
    pub fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }

    fn record(&self, what: &str, name: &str) {
        lock(&self.calls).push(format!("{what} {}", key(name)));
    }

    fn existing(&self, name: &str) -> Result<()> {
        if lock(&self.states).contains_key(&key(name)) {
            Ok(())
        } else {
            Err(PlatformError::Os(format!("service {name} does not exist")))
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Services for FakeServices {
    fn query(&self, name: &str) -> Result<ServiceState> {
        Ok(lock(&self.states)
            .get(&key(name))
            .copied()
            .unwrap_or(ServiceState::Missing))
    }

    fn stop(&self, name: &str, _timeout: Duration) -> Result<()> {
        self.existing(name)?;
        self.record("stop", name);
        self.set(name, ServiceState::Stopped);
        Ok(())
    }

    fn start(&self, name: &str, _timeout: Duration) -> Result<()> {
        self.existing(name)?;
        self.record("start", name);
        if self.fail_start.as_deref() == Some(key(name).as_str()) {
            self.set(name, ServiceState::Stopped);
        } else {
            self.set(name, ServiceState::Running);
        }
        Ok(())
    }

    /// Nothing changes on its own, so a wrong state is a timeout at once.
    fn wait(&self, name: &str, want: ServiceState, timeout: Duration) -> Result<()> {
        let state = self.query(name)?;
        if state == want {
            Ok(())
        } else {
            Err(PlatformError::Timeout(format!(
                "service {name} is {state}, wanted {want} within {}s",
                timeout.as_secs()
            )))
        }
    }
}

/// In-memory [`Pty`]: replays scripted output and records written input.
#[derive(Debug, Clone)]
pub struct FakePty {
    output: Arc<Mutex<VecDeque<Vec<u8>>>>,
    input: Arc<Mutex<Vec<u8>>>,
    exit: Arc<Mutex<Option<i32>>>,
    size: Arc<Mutex<(u16, u16)>>,
    killed: Arc<Mutex<bool>>,
}

impl FakePty {
    /// A pty whose reader yields each item of `output` in turn, then EOF.
    pub fn new(output: impl Iterator<Item = Vec<u8>>) -> Self {
        Self {
            output: Arc::new(Mutex::new(output.collect())),
            input: Arc::new(Mutex::new(Vec::new())),
            exit: Arc::new(Mutex::new(None)),
            size: Arc::new(Mutex::new((80, 24))),
            killed: Arc::new(Mutex::new(false)),
        }
    }

    /// Make `try_wait` report this exit code.
    pub fn set_exit(&self, code: i32) {
        *lock(&self.exit) = Some(code);
    }

    /// Everything written to the pty so far.
    pub fn input(&self) -> Vec<u8> {
        lock(&self.input).clone()
    }

    /// The last size set by `resize` (`cols`, `rows`).
    pub fn size(&self) -> (u16, u16) {
        *lock(&self.size)
    }

    /// Whether `kill` was called.
    pub fn killed(&self) -> bool {
        *lock(&self.killed)
    }
}

struct FakeReader {
    output: Arc<Mutex<VecDeque<Vec<u8>>>>,
    pending: Vec<u8>,
}

impl Read for FakeReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pending.is_empty() {
            match lock(&self.output).pop_front() {
                Some(chunk) => self.pending = chunk,
                None => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len());
        buf[..n].copy_from_slice(&self.pending[..n]);
        self.pending.drain(..n);
        Ok(n)
    }
}

struct FakeWriter(Arc<Mutex<Vec<u8>>>);

impl Write for FakeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        lock(&self.0).extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Pty for FakePty {
    fn reader(&mut self) -> Box<dyn Read + Send> {
        Box::new(FakeReader {
            output: self.output.clone(),
            pending: Vec::new(),
        })
    }

    fn writer(&mut self) -> Box<dyn Write + Send> {
        Box::new(FakeWriter(self.input.clone()))
    }

    fn resize(&self, cols: u16, rows: u16) -> std::result::Result<(), PlatformError> {
        *lock(&self.size) = (cols, rows);
        Ok(())
    }

    fn kill(&mut self) -> std::result::Result<(), PlatformError> {
        *lock(&self.killed) = true;
        let mut exit = lock(&self.exit);
        if exit.is_none() {
            *exit = Some(137);
        }
        Ok(())
    }

    fn try_wait(&mut self) -> std::result::Result<Option<i32>, PlatformError> {
        Ok(*lock(&self.exit))
    }
}

/// A registry key of [`FakeManager`]: value name (lowercase) to name and data.
type FakeKey = BTreeMap<String, (String, RegData)>;

/// In-memory services, processes and registry. It starts with the service
/// `Spooler`, a small process tree and the key `HKLM\\SOFTWARE\\RmmTest`.
#[derive(Debug)]
pub struct FakeManager {
    services: FakeServices,
    start_types: Mutex<BTreeMap<String, StartType>>,
    processes: Mutex<Vec<ProcessInfo>>,
    critical: BTreeSet<u32>,
    /// Lowercase path to the path as created and its values.
    keys: Mutex<BTreeMap<String, (RegPath, FakeKey)>>,
    links: Mutex<BTreeSet<String>>,
}

impl Default for FakeManager {
    fn default() -> Self {
        Self::new()
    }
}

fn not_found(what: impl std::fmt::Display) -> ToolError {
    ToolError::new("not_found", format!("{what} does not exist"))
}

impl FakeManager {
    /// The initial state described above.
    pub fn new() -> Self {
        let process = |pid, parent_pid, name: &str| ProcessInfo {
            pid,
            parent_pid,
            name: name.to_owned(),
            path: Some(format!("C:\\Test\\{name}")),
            user: Some("TEST\\user".to_owned()),
            memory_bytes: Some(1024 * 1024),
            started_at_ms: Some(1_000_000 + u64::from(pid)),
            cpu_time_ms: Some(0),
            cpu_percent: None,
        };
        let m = Self {
            services: FakeServices::from_env(),
            start_types: Mutex::default(),
            processes: Mutex::new(vec![
                process(4, 0, "System"),
                process(100, 4, "app.exe"),
                process(110, 100, "worker.exe"),
                process(111, 110, "helper.exe"),
                process(200, 4, "other.exe"),
            ]),
            critical: BTreeSet::from([4]),
            keys: Mutex::default(),
            links: Mutex::default(),
        };
        if let Ok(p) = RegPath::parse("HKLM\\SOFTWARE\\RmmTest") {
            m.insert_key(&p);
        }
        m
    }

    /// Add a process.
    pub fn add_process(&self, p: ProcessInfo) {
        lock(&self.processes).push(p);
    }

    /// Set the processor time of a process.
    pub fn set_cpu_time(&self, pid: u32, ms: u64) {
        for p in lock(&self.processes).iter_mut().filter(|p| p.pid == pid) {
            p.cpu_time_ms = Some(ms);
        }
    }

    /// Turn an existing key into a symbolic link.
    pub fn make_link(&self, path: &RegPath) {
        lock(&self.links).insert(key(&path.to_string()));
    }

    /// Every service call so far, e.g. `stop spooler`.
    pub fn service_calls(&self) -> Vec<String> {
        self.services.calls()
    }

    fn insert_key(&self, path: &RegPath) {
        let mut keys = lock(&self.keys);
        let mut at = RegPath {
            hive: path.hive,
            sub: String::new(),
        };
        for part in path.sub.split('\\') {
            at = at.child(part);
            keys.entry(key(&at.to_string()))
                .or_insert_with(|| (at.clone(), FakeKey::new()));
        }
    }

    fn with_key<T>(
        &self,
        path: &RegPath,
        f: impl FnOnce(&mut FakeKey) -> manage::Result<T>,
    ) -> manage::Result<T> {
        match lock(&self.keys).get_mut(&key(&path.to_string())) {
            Some((_, values)) => f(values),
            None => Err(not_found(path)),
        }
    }
}

fn fake_value(name: &str, data: &RegData, max: usize) -> manage::Result<RegValue> {
    let (code, raw) = data.encode()?;
    let truncated = raw.len() > max;
    Ok(RegValue {
        name: name.to_owned(),
        size: raw.len() as u64,
        truncated,
        data: RegData::decode(code, &raw[..raw.len().min(max)]),
    })
}

impl Manager for FakeManager {
    fn services(&self) -> manage::Result<Vec<ServiceInfo>> {
        let states = lock(&self.services.states).clone();
        let types = lock(&self.start_types);
        Ok(states
            .into_iter()
            .map(|(name, state)| ServiceInfo {
                display_name: name.clone(),
                description: None,
                status: match state {
                    ServiceState::Running => ServiceStatus::Running,
                    ServiceState::StartPending => ServiceStatus::StartPending,
                    ServiceState::StopPending => ServiceStatus::StopPending,
                    ServiceState::Stopped | ServiceState::Missing => ServiceStatus::Stopped,
                },
                start_type: Some(types.get(&name).copied().unwrap_or(StartType::Automatic)),
                account: Some("LocalSystem".to_owned()),
                pid: (state == ServiceState::Running).then_some(200),
                name,
            })
            .collect())
    }

    fn service(&self, name: &str) -> manage::Result<ServiceInfo> {
        self.services()?
            .into_iter()
            .find(|s| s.name == key(name))
            .ok_or_else(|| not_found(format_args!("service {name}")))
    }

    fn start_service(&self, name: &str, timeout: Duration) -> manage::Result<()> {
        self.services.start(name, timeout)?;
        Ok(self.services.wait(name, ServiceState::Running, timeout)?)
    }

    fn stop_service(&self, name: &str, timeout: Duration) -> manage::Result<()> {
        Ok(self.services.stop(name, timeout)?)
    }

    fn set_start_type(&self, name: &str, start: StartType) -> manage::Result<()> {
        lock(&self.start_types).insert(key(name), start);
        Ok(())
    }

    fn processes(&self) -> manage::Result<Vec<ProcessInfo>> {
        Ok(lock(&self.processes).clone())
    }

    fn end_process(&self, pid: u32, started_at_ms: u64) -> manage::Result<()> {
        let mut all = lock(&self.processes);
        let before = all.len();
        all.retain(|p| p.pid != pid || p.started_at_ms != Some(started_at_ms));
        if all.len() == before {
            return Err(not_found(format_args!("process {pid}")));
        }
        Ok(())
    }

    fn is_critical(&self, pid: u32) -> bool {
        self.critical.contains(&pid)
    }

    fn list_key(&self, path: &RegPath, value_bytes: usize) -> manage::Result<KeyListing> {
        let values = if path.depth() == 0 {
            Vec::new()
        } else {
            self.with_key(path, |values| {
                values
                    .values()
                    .map(|(name, data)| fake_value(name, data, value_bytes))
                    .collect()
            })?
        };
        let prefix = format!("{}\\", key(&path.to_string()));
        let subkeys = lock(&self.keys)
            .iter()
            .filter(|(k, _)| k.strip_prefix(&prefix).is_some_and(|r| !r.contains('\\')))
            .filter_map(|(_, (p, _))| p.sub.rsplit('\\').next().map(str::to_owned))
            .collect();
        Ok(KeyListing {
            subkeys,
            values,
            incomplete: false,
        })
    }

    fn is_link(&self, path: &RegPath) -> manage::Result<bool> {
        Ok(lock(&self.links).contains(&key(&path.to_string())))
    }

    fn key_exists(&self, path: &RegPath) -> manage::Result<bool> {
        Ok(path.depth() == 0 || lock(&self.keys).contains_key(&key(&path.to_string())))
    }

    fn value(&self, path: &RegPath, name: &str, max: usize) -> manage::Result<Option<RegValue>> {
        self.with_key(path, |values| {
            values
                .get(&key(name))
                .map(|(name, data)| fake_value(name, data, max))
                .transpose()
        })
    }

    fn set_value(&self, path: &RegPath, name: &str, data: &RegData) -> manage::Result<()> {
        data.encode()?;
        self.with_key(path, |values| {
            values.insert(key(name), (name.to_owned(), data.clone()));
            Ok(())
        })
    }

    fn delete_value(&self, path: &RegPath, name: &str) -> manage::Result<()> {
        self.with_key(path, |values| {
            values
                .remove(&key(name))
                .map(drop)
                .ok_or_else(|| not_found("the value"))
        })
    }

    fn create_key(&self, path: &RegPath) -> manage::Result<()> {
        self.insert_key(path);
        Ok(())
    }

    fn delete_key(&self, path: &RegPath) -> manage::Result<()> {
        if !self.list_key(path, 0)?.subkeys.is_empty() {
            return Err(ToolError::new("failed", "the key has subkeys"));
        }
        lock(&self.keys).remove(&key(&path.to_string()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_secs(1);

    #[test]
    fn spooler_starts_running_and_stops() {
        let f = FakeServices::new();
        assert_eq!(f.query("spooler").expect("q"), ServiceState::Running);
        f.stop("Spooler", T).expect("stop");
        assert_eq!(f.query("Spooler").expect("q"), ServiceState::Stopped);
        f.stop("Spooler", T)
            .expect("stopping a stopped service is fine");
        f.start("Spooler", T).expect("start");
        assert_eq!(f.query("Spooler").expect("q"), ServiceState::Running);
        f.wait("Spooler", ServiceState::Running, T).expect("wait");
        assert_eq!(f.calls(), ["stop spooler", "stop spooler", "start spooler"]);
    }

    #[test]
    fn missing_service() {
        let f = FakeServices::new();
        assert_eq!(f.query("Nope").expect("q"), ServiceState::Missing);
        assert!(f.stop("Nope", T).is_err());
        assert!(f.start("Nope", T).is_err());
    }

    #[test]
    fn fail_start_leaves_it_stopped() {
        let f = FakeServices::new().fail_start("SPOOLER");
        f.stop("Spooler", T).expect("stop");
        f.start("Spooler", T).expect("start reports success");
        assert_eq!(f.query("Spooler").expect("q"), ServiceState::Stopped);
        assert!(matches!(
            f.wait("Spooler", ServiceState::Running, T),
            Err(PlatformError::Timeout(_))
        ));
    }
}
