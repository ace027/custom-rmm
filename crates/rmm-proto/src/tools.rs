//! Live management tools: services, processes and the registry.
//!
//! A tools session is a co-signed shell session whose grant names the shell
//! [`SHELL_NAME`]. Instead of terminal bytes, the `ShellIn::Data` and
//! `ShellOut::Data` streams carry JSON lines: one [`Request`] per line to the
//! agent, one [`Response`] per line back. A line may span several chunks.
//!
//! Requests that change something ([`Op::is_write`]) answer with the state
//! `before` and `after` the change, also when they fail, so the server can
//! audit both. The agent refuses a registry change whose previous content is
//! too large to report in full.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The `shell` of a grant that opens the tools instead of a terminal.
pub const SHELL_NAME: &str = "tools";
/// Longest request line, in bytes. Holds the largest value as hex.
pub const MAX_REQUEST: usize = 256 * 1024;
/// Longest response line, in bytes.
pub const MAX_RESPONSE: usize = 8 * 1024 * 1024;
/// Largest registry value that can be written, changed or deleted, in bytes.
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
/// Value bytes included per value when a key is listed.
pub const LIST_VALUE_BYTES: usize = 2048;
/// Most subkeys, and most values, returned when a key is listed.
pub const MAX_LISTED: usize = 20_000;
/// Most keys in a key tree that can be deleted at once.
pub const MAX_TREE_KEYS: usize = 500;
/// Most value bytes and name bytes in a key tree that can be deleted at once.
pub const MAX_TREE_BYTES: usize = 64 * 1024;

/// How a service starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartType {
    /// At boot.
    Automatic,
    /// Shortly after boot.
    AutomaticDelayed,
    /// On demand.
    Manual,
    /// Never.
    Disabled,
}

/// What a service is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceStatus {
    /// Running.
    Running,
    /// Stopped.
    Stopped,
    /// Paused.
    Paused,
    /// Starting.
    StartPending,
    /// Stopping.
    StopPending,
    /// Pausing.
    PausePending,
    /// Resuming.
    ContinuePending,
}

/// One Windows service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInfo {
    /// Short name, used to address the service.
    pub name: String,
    /// Name shown to people.
    pub display_name: String,
    /// Description, if it has one.
    pub description: Option<String>,
    /// Current state.
    pub status: ServiceStatus,
    /// Start type; `None` when its configuration cannot be read.
    pub start_type: Option<StartType>,
    /// Account it runs as.
    pub account: Option<String>,
    /// Process id while it runs.
    pub pid: Option<u32>,
}

/// One process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessInfo {
    /// Process id.
    pub pid: u32,
    /// Parent process id; the parent may be gone and its id reused.
    pub parent_pid: u32,
    /// Executable name.
    pub name: String,
    /// Full path of the executable, when readable.
    pub path: Option<String>,
    /// `DOMAIN\user`, when readable.
    pub user: Option<String>,
    /// Working set in bytes, when readable.
    pub memory_bytes: Option<u64>,
    /// Start time in Unix milliseconds. Together with `pid` it names one
    /// process for good, because ids are reused.
    pub started_at_ms: Option<u64>,
    /// Processor time used so far, in milliseconds.
    pub cpu_time_ms: Option<u64>,
    /// Share of the whole machine's processor time since the previous list
    /// in this session (0 to 100); `None` in the first list.
    pub cpu_percent: Option<f64>,
}

/// The data of a registry value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum RegData {
    /// A string.
    #[serde(rename = "REG_SZ")]
    Sz(String),
    /// A string with `%VARIABLES%`.
    #[serde(rename = "REG_EXPAND_SZ")]
    ExpandSz(String),
    /// A list of strings.
    #[serde(rename = "REG_MULTI_SZ")]
    MultiSz(Vec<String>),
    /// A 32-bit number.
    #[serde(rename = "REG_DWORD")]
    Dword(u32),
    /// A 64-bit number, as a decimal string (JavaScript numbers lose digits).
    #[serde(rename = "REG_QWORD", with = "decimal")]
    Qword(u64),
    /// Bytes as lowercase hex.
    #[serde(rename = "REG_BINARY", with = "hex")]
    Binary(Vec<u8>),
    /// Any other type, or data that does not fit its type. Read only.
    #[serde(rename = "OTHER")]
    Other {
        /// Registry type number.
        code: u32,
        /// The raw bytes as lowercase hex.
        #[serde(with = "hex")]
        hex: Vec<u8>,
    },
}

mod decimal {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        String::deserialize(d)?.parse().map_err(D::Error::custom)
    }
}

mod hex {
    use std::fmt::Write as _;

    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        let mut out = String::with_capacity(v.len() * 2);
        for b in v {
            let _ = write!(out, "{b:02x}");
        }
        s.serialize_str(&out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        let digits = text
            .chars()
            .map(|c| c.to_digit(16).and_then(|n| u8::try_from(n).ok()))
            .collect::<Option<Vec<u8>>>()
            .filter(|d| d.len().is_multiple_of(2))
            .ok_or_else(|| D::Error::custom("not an even number of hex digits"))?;
        Ok(digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect())
    }
}

const REG_SZ: u32 = 1;
const REG_EXPAND_SZ: u32 = 2;
const REG_BINARY: u32 = 3;
const REG_DWORD: u32 = 4;
const REG_MULTI_SZ: u32 = 7;
const REG_QWORD: u32 = 11;

/// Registry string bytes (UTF-16LE) as units, or `None` for an odd length.
fn units(raw: &[u8]) -> Option<Vec<u16>> {
    raw.len().is_multiple_of(2).then(|| {
        raw.chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect()
    })
}

fn text(raw: &[u8]) -> Option<String> {
    let mut u = units(raw)?;
    if u.last() == Some(&0) {
        u.pop();
    }
    // Anything that would not survive being written back stays raw.
    String::from_utf16(&u).ok().filter(|s| !s.contains('\0'))
}

fn text_list(raw: &[u8]) -> Option<Vec<String>> {
    let u = units(raw)?;
    if u.is_empty() {
        return Some(Vec::new());
    }
    let body = u.strip_suffix(&[0, 0]).or_else(|| u.strip_suffix(&[0]))?;
    if body.is_empty() {
        return Some(Vec::new());
    }
    body.split(|c| *c == 0)
        .map(|s| String::from_utf16(s).ok().filter(|s| !s.is_empty()))
        .collect()
}

fn push_text(out: &mut Vec<u8>, s: &str) {
    out.extend(s.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes));
}

impl RegData {
    /// Decode the raw bytes of a value of registry type `code`.
    pub fn decode(code: u32, raw: &[u8]) -> Self {
        let decoded = match code {
            REG_SZ => text(raw).map(Self::Sz),
            REG_EXPAND_SZ => text(raw).map(Self::ExpandSz),
            REG_MULTI_SZ => text_list(raw).map(Self::MultiSz),
            REG_DWORD => raw.try_into().ok().map(u32::from_le_bytes).map(Self::Dword),
            REG_QWORD => raw.try_into().ok().map(u64::from_le_bytes).map(Self::Qword),
            REG_BINARY => Some(Self::Binary(raw.to_vec())),
            _ => None,
        };
        decoded.unwrap_or_else(|| Self::Other {
            code,
            hex: raw.to_vec(),
        })
    }

    /// The registry type and raw bytes to store.
    pub fn encode(&self) -> Result<(u32, Vec<u8>), ToolError> {
        let bad = |why: &str| Err(ToolError::invalid(why));
        let mut out = Vec::new();
        let code = match self {
            Self::Sz(s) | Self::ExpandSz(s) => {
                if s.contains('\0') {
                    return bad("text must not contain NUL");
                }
                push_text(&mut out, s);
                if matches!(self, Self::Sz(_)) {
                    REG_SZ
                } else {
                    REG_EXPAND_SZ
                }
            }
            Self::MultiSz(list) => {
                for s in list {
                    if s.is_empty() || s.contains('\0') {
                        return bad("list entries must not be empty or contain NUL");
                    }
                    push_text(&mut out, s);
                }
                out.extend([0, 0]);
                REG_MULTI_SZ
            }
            Self::Dword(n) => {
                out.extend(n.to_le_bytes());
                REG_DWORD
            }
            Self::Qword(n) => {
                out.extend(n.to_le_bytes());
                REG_QWORD
            }
            Self::Binary(b) => {
                out.extend(b);
                REG_BINARY
            }
            Self::Other { .. } => return bad("values of this type cannot be written"),
        };
        if out.len() > MAX_VALUE_BYTES {
            return bad("the value is larger than 64 KiB");
        }
        Ok((code, out))
    }
}

/// One registry value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegValue {
    /// Name; empty for the key's default value.
    pub name: String,
    /// Size of the stored data in bytes.
    pub size: u64,
    /// Whether `data` holds only the start of a larger value.
    pub truncated: bool,
    /// Type and data.
    #[serde(flatten)]
    pub data: RegData,
}

/// The content of one registry key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyListing {
    /// Names of the subkeys.
    pub subkeys: Vec<String>,
    /// Values; large ones are truncated.
    pub values: Vec<RegValue>,
    /// Whether subkeys or values were left out ([`MAX_LISTED`]).
    pub incomplete: bool,
}

/// One key of a tree that is about to be deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeKey {
    /// Full path of the key.
    pub path: String,
    /// Its values, complete.
    pub values: Vec<RegValue>,
}

/// A registry root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Hive {
    /// `HKEY_LOCAL_MACHINE`.
    LocalMachine,
    /// `HKEY_USERS`.
    Users,
    /// `HKEY_CLASSES_ROOT`.
    ClassesRoot,
    /// `HKEY_CURRENT_CONFIG`.
    CurrentConfig,
}

impl Hive {
    /// Every root offered. `HKEY_CURRENT_USER` is left out on purpose: it
    /// would be the agent's own account, not the signed-in user.
    pub const ALL: [Self; 4] = [
        Self::LocalMachine,
        Self::Users,
        Self::ClassesRoot,
        Self::CurrentConfig,
    ];

    /// Short name, e.g. `HKLM`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LocalMachine => "HKLM",
            Self::Users => "HKU",
            Self::ClassesRoot => "HKCR",
            Self::CurrentConfig => "HKCC",
        }
    }

    fn long(self) -> &'static str {
        match self {
            Self::LocalMachine => "HKEY_LOCAL_MACHINE",
            Self::Users => "HKEY_USERS",
            Self::ClassesRoot => "HKEY_CLASSES_ROOT",
            Self::CurrentConfig => "HKEY_CURRENT_CONFIG",
        }
    }
}

/// A checked registry path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegPath {
    /// The root.
    pub hive: Hive,
    /// Path below the root, without leading or trailing backslash.
    pub sub: String,
}

impl fmt::Display for RegPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.hive.as_str())?;
        if !self.sub.is_empty() {
            write!(f, "\\{}", self.sub)?;
        }
        Ok(())
    }
}

impl RegPath {
    /// Parse `HKLM\...` or `HKEY_LOCAL_MACHINE\...`. The SAM and SECURITY
    /// hives are refused: they hold password hashes and secrets, not settings.
    pub fn parse(path: &str) -> Result<Self, ToolError> {
        let (root, sub) = path.split_once('\\').unwrap_or((path, ""));
        let hive = Hive::ALL
            .into_iter()
            .find(|h| root.eq_ignore_ascii_case(h.as_str()) || root.eq_ignore_ascii_case(h.long()))
            .ok_or_else(|| {
                ToolError::invalid("the path must start with HKLM, HKU, HKCR or HKCC")
            })?;
        let sub = sub.strip_suffix('\\').unwrap_or(sub);
        if !sub.is_empty() {
            for part in sub.split('\\') {
                if part.is_empty() || part.contains('\0') || part.encode_utf16().count() > 255 {
                    return Err(ToolError::invalid("invalid key name in the path"));
                }
            }
        }
        let first = sub.split('\\').next().unwrap_or("");
        if hive == Hive::LocalMachine
            && (first.eq_ignore_ascii_case("SAM") || first.eq_ignore_ascii_case("SECURITY"))
        {
            return Err(ToolError::refused(
                "HKLM\\SAM and HKLM\\SECURITY hold credentials and are not available",
            ));
        }
        Ok(Self {
            hive,
            sub: sub.to_owned(),
        })
    }

    /// Number of key names below the root.
    pub fn depth(&self) -> usize {
        if self.sub.is_empty() {
            0
        } else {
            self.sub.split('\\').count()
        }
    }

    /// The path of a direct subkey.
    #[must_use]
    pub fn child(&self, name: &str) -> Self {
        Self {
            hive: self.hive,
            sub: if self.sub.is_empty() {
                name.to_owned()
            } else {
                format!("{}\\{name}", self.sub)
            },
        }
    }
}

/// Names one service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceRef {
    /// Short name.
    pub name: String,
}

/// Changes a service's start type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetStartType {
    /// Short name.
    pub name: String,
    /// New start type.
    pub start_type: StartType,
}

/// Ends a process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndProcess {
    /// Process id.
    pub pid: u32,
    /// Start time from the list, so a reused id never ends another process.
    pub started_at_ms: u64,
    /// Also end every process it started, directly or not.
    #[serde(default)]
    pub tree: bool,
}

/// Names one registry key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyRef {
    /// Path, e.g. `HKLM\SOFTWARE\Contoso`.
    pub path: String,
}

/// Names one registry value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueRef {
    /// Path of the key.
    pub path: String,
    /// Name; empty for the default value.
    pub name: String,
}

/// Creates or replaces a registry value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetValue {
    /// Path of an existing key.
    pub path: String,
    /// Name; empty for the default value.
    pub name: String,
    /// New type and data.
    pub value: RegData,
}

/// Deletes a registry key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteKey {
    /// Path of the key.
    pub path: String,
    /// Also delete its subkeys; without it a key with subkeys is refused.
    #[serde(default)]
    pub recursive: bool,
}

/// What a request does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "params")]
pub enum Op {
    /// Answered at once. The relay asks until it hears back, because nothing
    /// sent before the agent listens is delivered.
    #[serde(rename = "session.hello")]
    Hello,
    /// All services.
    #[serde(rename = "services.list")]
    ServicesList,
    /// Start a service and wait until it runs.
    #[serde(rename = "services.start")]
    ServicesStart(ServiceRef),
    /// Stop a service and wait until it is stopped.
    #[serde(rename = "services.stop")]
    ServicesStop(ServiceRef),
    /// Stop, then start a service.
    #[serde(rename = "services.restart")]
    ServicesRestart(ServiceRef),
    /// Change how a service starts.
    #[serde(rename = "services.set_start_type")]
    ServicesSetStartType(SetStartType),
    /// All processes. Ask again for a live view.
    #[serde(rename = "processes.list")]
    ProcessesList,
    /// End a process or a process tree.
    #[serde(rename = "processes.end")]
    ProcessesEnd(EndProcess),
    /// Subkeys and values of a key; the roots when `path` is empty.
    #[serde(rename = "registry.list")]
    RegistryList(KeyRef),
    /// One value, up to [`MAX_VALUE_BYTES`].
    #[serde(rename = "registry.get_value")]
    RegistryGetValue(ValueRef),
    /// Create or replace a value.
    #[serde(rename = "registry.set_value")]
    RegistrySetValue(SetValue),
    /// Delete a value.
    #[serde(rename = "registry.delete_value")]
    RegistryDeleteValue(ValueRef),
    /// Create a key.
    #[serde(rename = "registry.create_key")]
    RegistryCreateKey(KeyRef),
    /// Delete a key.
    #[serde(rename = "registry.delete_key")]
    RegistryDeleteKey(DeleteKey),
}

impl Op {
    /// The wire name, e.g. `services.stop`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hello => "session.hello",
            Self::ServicesList => "services.list",
            Self::ServicesStart(_) => "services.start",
            Self::ServicesStop(_) => "services.stop",
            Self::ServicesRestart(_) => "services.restart",
            Self::ServicesSetStartType(_) => "services.set_start_type",
            Self::ProcessesList => "processes.list",
            Self::ProcessesEnd(_) => "processes.end",
            Self::RegistryList(_) => "registry.list",
            Self::RegistryGetValue(_) => "registry.get_value",
            Self::RegistrySetValue(_) => "registry.set_value",
            Self::RegistryDeleteValue(_) => "registry.delete_value",
            Self::RegistryCreateKey(_) => "registry.create_key",
            Self::RegistryDeleteKey(_) => "registry.delete_key",
        }
    }

    /// Whether the request changes the device. Such requests are audited.
    pub fn is_write(&self) -> bool {
        // No wildcard: a new operation has to be classified here.
        match self {
            Self::Hello
            | Self::ServicesList
            | Self::ProcessesList
            | Self::RegistryList(_)
            | Self::RegistryGetValue(_) => false,
            Self::ServicesStart(_)
            | Self::ServicesStop(_)
            | Self::ServicesRestart(_)
            | Self::ServicesSetStartType(_)
            | Self::ProcessesEnd(_)
            | Self::RegistrySetValue(_)
            | Self::RegistryDeleteValue(_)
            | Self::RegistryCreateKey(_)
            | Self::RegistryDeleteKey(_) => true,
        }
    }
}

/// One request line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Chosen by the caller and repeated in the response. The relay keeps 0
    /// for itself.
    pub id: u32,
    /// What to do.
    #[serde(flatten)]
    pub op: Op,
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolError {
    /// Stable code: `invalid`, `refused`, `not_found`, `too_large`,
    /// `timeout`, `partial`, `unsupported` or `failed`.
    pub code: String,
    /// Text for the technician.
    pub message: String,
}

impl ToolError {
    /// An error with `code`.
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }

    /// The request makes no sense.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid", message)
    }

    /// The agent will not do this.
    pub fn refused(message: impl Into<String>) -> Self {
        Self::new("refused", message)
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ToolError {}

/// One response line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// Id of the request; 0 when the request could not be read.
    pub id: u32,
    /// Whether it succeeded.
    pub ok: bool,
    /// What was asked for (reads only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ToolError>,
    /// State before a change; absent when there was none (a new value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<serde_json::Value>,
    /// State after a change; absent when there is none (a deleted value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_have_a_stable_shape() {
        let cases = [
            json!({"id": 1, "op": "services.list"}),
            json!({"id": 2, "op": "services.set_start_type",
                   "params": {"name": "Spooler", "start_type": "automatic_delayed"}}),
            json!({"id": 3, "op": "processes.end",
                   "params": {"pid": 7, "started_at_ms": 9, "tree": true}}),
            json!({"id": 4, "op": "registry.set_value", "params": {
                "path": "HKLM\\SOFTWARE\\X", "name": "q",
                "value": {"type": "REG_QWORD", "data": "18446744073709551615"}}}),
            json!({"id": 5, "op": "registry.set_value", "params": {
                "path": "HKLM\\SOFTWARE\\X", "name": "",
                "value": {"type": "REG_BINARY", "data": "00ff"}}}),
        ];
        for want in cases {
            let req: Request = serde_json::from_value(want.clone()).expect("request");
            assert_eq!(want["op"], req.op.name());
            assert_eq!(serde_json::to_value(&req).expect("json"), want);
        }
    }

    #[test]
    fn bad_requests_are_rejected() {
        for bad in [
            json!({"id": 1, "op": "services.explode"}),
            json!({"op": "services.list"}),
            json!({"id": 1, "op": "services.stop"}),
            json!({"id": 1, "op": "services.stop", "params": {"name": "a", "force": true}}),
            json!({"id": 1, "op": "processes.end", "params": {"pid": 7}}),
            json!({"id": 1, "op": "registry.set_value", "params": {
                "path": "HKLM\\X", "name": "", "value": {"type": "REG_BINARY", "data": "0"}}}),
        ] {
            assert!(
                serde_json::from_value::<Request>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn registry_data_round_trips() {
        for d in [
            RegData::Sz("héllo".into()),
            RegData::Sz(String::new()),
            RegData::ExpandSz("%PATH%".into()),
            RegData::MultiSz(vec!["a".into(), "b c".into()]),
            RegData::MultiSz(vec![]),
            RegData::Dword(0xdead_beef),
            RegData::Qword(u64::MAX),
            RegData::Binary(vec![0, 1, 255]),
        ] {
            let (code, raw) = d.encode().expect("encode");
            assert_eq!(RegData::decode(code, &raw), d);
        }
    }

    #[test]
    fn data_that_does_not_fit_its_type_stays_raw() {
        for (code, raw) in [
            (REG_DWORD, &[1u8, 2][..]),
            (REG_SZ, &[65]),
            (REG_SZ, &[0, 0xd8]),
            (REG_SZ, &[65, 0, 0, 0, 66, 0]),
            (REG_MULTI_SZ, &[65, 0]),
            (REG_MULTI_SZ, &[65, 0, 0, 0, 0, 0, 66, 0, 0, 0, 0, 0]),
            (6, &[1]),
        ] {
            let d = RegData::decode(code, raw);
            assert_eq!(
                d,
                RegData::Other {
                    code,
                    hex: raw.to_vec()
                }
            );
            assert!(d.encode().is_err());
        }
    }

    #[test]
    fn oversized_and_malformed_data_is_not_written() {
        assert!(RegData::Binary(vec![0; MAX_VALUE_BYTES]).encode().is_ok());
        assert!(
            RegData::Binary(vec![0; MAX_VALUE_BYTES + 1])
                .encode()
                .is_err()
        );
        assert!(RegData::Sz("a\0b".into()).encode().is_err());
        assert!(RegData::MultiSz(vec![String::new()]).encode().is_err());
    }

    #[test]
    fn paths() {
        let p = RegPath::parse("hkey_local_machine\\Software\\X\\").expect("path");
        assert_eq!(p.to_string(), "HKLM\\Software\\X");
        assert_eq!(p.depth(), 2);
        assert_eq!(p.child("Y").to_string(), "HKLM\\Software\\X\\Y");
        let root = RegPath::parse("HKU").expect("root");
        assert_eq!((root.depth(), root.child("a").sub), (0, "a".to_owned()));
        for bad in ["", "HKCU\\X", "HKLM\\\\X", "HKLM\\a\0b", "C:\\x"] {
            assert_eq!(RegPath::parse(bad).expect_err(bad).code, "invalid");
        }
        for secret in [
            "HKLM\\SAM",
            "hklm\\security\\Policy",
            "HKEY_LOCAL_MACHINE\\sam\\",
        ] {
            assert_eq!(RegPath::parse(secret).expect_err(secret).code, "refused");
        }
    }
}
