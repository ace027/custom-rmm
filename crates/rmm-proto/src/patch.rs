//! Missing-update scans published by the agent and consumed by ingest.
//!
//! Like all telemetry, a scan carries no client or agent id: identity comes
//! only from the NATS subject `telemetry.<client>.<agent>.patch`. A scan
//! lists everything one [`Source`] offers for the device, so it replaces the
//! previous scan of that source.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Subject kind for update scans (JetStream).
pub const KIND_PATCH: &str = "patch";
/// Subject kind for the outcome of an installation run (JetStream).
pub const KIND_PATCH_RUN: &str = "patchrun";
/// `Collect` kind that asks an agent for a fresh update scan.
pub const COLLECT_UPDATES: &str = "updates";
/// The same, with app updates from winget. Agents ask winget only then.
pub const COLLECT_UPDATES_WINGET: &str = "updates_winget";

/// Most updates in one scan.
pub const MAX_UPDATES: usize = 500;
/// Most updates one installation run covers.
pub const MAX_RUN_UPDATES: usize = 200;
/// Longest update key in bytes.
pub const MAX_KEY: usize = 200;
/// Longest title, version or error text in bytes.
pub const MAX_TEXT: usize = 512;
/// Most KB numbers of one update.
pub const MAX_KBS: usize = 16;
/// Latest accepted release time (2100-01-01), unix seconds.
const MAX_RELEASED_AT: i64 = 4_102_444_800;

/// Who offers an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Windows Update.
    Windows,
    /// The winget package manager.
    Winget,
}

impl Source {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Winget => "winget",
        }
    }

    /// Parse a wire name.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "windows" => Some(Self::Windows),
            "winget" => Some(Self::Winget),
            _ => None,
        }
    }
}

/// What kind of update it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    /// A critical, non-security fix.
    Critical,
    /// A security fix.
    Security,
    /// Antivirus definitions.
    Definition,
    /// A cumulative set of fixes.
    Rollup,
    /// A service pack.
    ServicePack,
    /// New functionality.
    Feature,
    /// A new version of Windows.
    Upgrade,
    /// A device driver.
    Driver,
    /// A tool.
    Tool,
    /// A new version of an installed app.
    App,
    /// Anything else.
    Other,
}

impl Classification {
    /// Every classification.
    pub const ALL: [Self; 11] = [
        Self::Critical,
        Self::Security,
        Self::Definition,
        Self::Rollup,
        Self::ServicePack,
        Self::Feature,
        Self::Upgrade,
        Self::Driver,
        Self::Tool,
        Self::App,
        Self::Other,
    ];

    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::Security => "security",
            Self::Definition => "definition",
            Self::Rollup => "rollup",
            Self::ServicePack => "service_pack",
            Self::Feature => "feature",
            Self::Upgrade => "upgrade",
            Self::Driver => "driver",
            Self::Tool => "tool",
            Self::App => "app",
            Self::Other => "other",
        }
    }

    /// Parse a wire name.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// How severe the problem an update fixes is, as rated by its vendor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Critical.
    Critical,
    /// Important.
    Important,
    /// Moderate.
    Moderate,
    /// Low.
    Low,
}

/// One update the device does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissingUpdate {
    /// Names the update within its source: the update id for Windows,
    /// `<package id>@<version>` for winget (see [`winget_key`]).
    pub key: String,
    /// Name shown to people.
    pub title: String,
    /// Knowledge base numbers, e.g. `KB5052105`.
    pub kb: Vec<String>,
    /// Kind of update.
    pub classification: Classification,
    /// Vendor severity, if rated.
    pub severity: Option<Severity>,
    /// Version installed now (apps).
    pub installed_version: Option<String>,
    /// Version the update installs (apps).
    pub available_version: Option<String>,
    /// Largest download size in bytes.
    pub size_bytes: Option<u64>,
    /// Release time, unix seconds.
    pub released_at: Option<i64>,
}

/// The result of asking one source what is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchScan {
    /// Schema version.
    pub v: u8,
    /// UUIDv7 message id.
    pub msg_id: Uuid,
    /// When the scan finished, unix milliseconds.
    pub sent_at: i64,
    /// Which source was asked.
    pub source: Source,
    /// Why the scan failed; `updates` is empty then and says nothing about
    /// the device.
    pub error: Option<String>,
    /// Windows is waiting for a restart to finish installing.
    pub restart_required: bool,
    /// More updates were found than fit; `updates` holds the first ones.
    pub truncated: bool,
    /// Everything the source offers.
    pub updates: Vec<MissingUpdate>,
}

/// The key of a winget update.
pub fn winget_key(package_id: &str, version: &str) -> String {
    format!("{package_id}@{version}")
}

/// Split a winget key into package id and version.
pub fn split_winget_key(key: &str) -> Option<(&str, &str)> {
    let (id, version) = key.split_once('@')?;
    (!id.is_empty() && !version.is_empty()).then_some((id, version))
}

/// Whether `key` can name an update of `source`. Keys travel in a
/// comma-separated command parameter and end up on a command line, so they are
/// limited to printable ASCII without commas, quotes or a leading dash.
pub fn valid_key(source: Source, key: &str) -> bool {
    let word = |s: &str, extra: &[u8]| {
        !s.is_empty()
            && !s.starts_with(['-', '/', ' '])
            && !s.ends_with(' ')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
    };
    if key.len() > MAX_KEY {
        return false;
    }
    match source {
        Source::Windows => key.len() == 36 && Uuid::try_parse(key).is_ok(),
        Source::Winget => {
            split_winget_key(key).is_some_and(|(id, v)| word(id, b"._+-") && word(v, b"._+-:~() "))
        }
    }
}

impl PatchScan {
    /// Why this scan cannot be stored, if it cannot. Agents are not trusted
    /// to send sane values.
    pub fn check(&self) -> Result<(), &'static str> {
        let text = |s: &str| !s.is_empty() && s.len() <= MAX_TEXT && !s.contains('\0');
        let opt = |s: &Option<String>| s.as_deref().is_none_or(text);
        if self.updates.len() > MAX_UPDATES {
            return Err("too many updates");
        }
        if !opt(&self.error) || (self.error.is_some() && !self.updates.is_empty()) {
            return Err("bad error");
        }
        let mut keys = BTreeSet::new();
        for u in &self.updates {
            if !valid_key(self.source, &u.key) {
                return Err("bad key");
            }
            if !keys.insert(u.key.as_str()) {
                return Err("duplicate key");
            }
            if !text(&u.title) || !opt(&u.installed_version) || !opt(&u.available_version) {
                return Err("bad text");
            }
            if u.kb.len() > MAX_KBS
                || u.kb.iter().any(|k| {
                    k.is_empty() || k.len() > 32 || !k.bytes().all(|b| b.is_ascii_alphanumeric())
                })
            {
                return Err("bad kb");
            }
            if u.size_bytes.is_some_and(|n| i64::try_from(n).is_err())
                || u.released_at
                    .is_some_and(|t| !(0..=MAX_RELEASED_AT).contains(&t))
            {
                return Err("number out of range");
            }
        }
        Ok(())
    }
}

/// What became of one update of an installation run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallOutcome {
    /// Installed; it may still need a restart.
    Installed,
    /// The installation failed.
    Failed,
    /// Not started, because the window was about to end.
    Skipped,
    /// The device does not need it any more.
    NotNeeded,
}

/// The outcome of one update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallResult {
    /// Who offers the update.
    pub source: Source,
    /// Key within the source.
    pub key: String,
    /// What became of it.
    pub outcome: InstallOutcome,
    /// Why it failed.
    pub error: Option<String>,
}

/// Whether the device restarts after an installation run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartState {
    /// No restart is needed.
    None,
    /// A restart is needed but not allowed, or the window is over.
    Pending,
    /// The device is about to restart.
    Restarting,
}

impl RestartState {
    /// The wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pending => "pending",
            Self::Restarting => "restarting",
        }
    }
}

/// The one report about an installation run, sent when it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchRunReport {
    /// Schema version.
    pub v: u8,
    /// UUIDv7 message id.
    pub msg_id: Uuid,
    /// When the run ended, unix milliseconds.
    pub sent_at: i64,
    /// The run, as named by the command.
    pub run_id: Uuid,
    /// Why the run as a whole stopped early.
    pub error: Option<String>,
    /// Whether the device restarts.
    pub restart: RestartState,
    /// Outcome per update.
    pub results: Vec<InstallResult>,
}

impl PatchRunReport {
    /// Why this report cannot be stored, if it cannot.
    pub fn check(&self) -> Result<(), &'static str> {
        let opt = |s: &Option<String>| {
            s.as_deref()
                .is_none_or(|s| !s.is_empty() && s.len() <= MAX_TEXT && !s.contains('\0'))
        };
        if self.results.len() > MAX_RUN_UPDATES {
            return Err("too many results");
        }
        let mut keys = BTreeSet::new();
        for r in &self.results {
            if !valid_key(r.source, &r.key) {
                return Err("bad key");
            }
            if !keys.insert((r.source, r.key.as_str())) {
                return Err("duplicate key");
            }
        }
        if !opt(&self.error) || self.results.iter().any(|r| !opt(&r.error)) {
            return Err("bad error");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::{SCHEMA_VERSION, decode, encode};

    const ID: &str = "12345678-1234-1234-1234-1234567890ab";

    fn update(key: &str) -> MissingUpdate {
        MissingUpdate {
            key: key.into(),
            title: "2026-12 Cumulative Update".into(),
            kb: vec!["KB5052105".into()],
            classification: Classification::Security,
            severity: Some(Severity::Critical),
            installed_version: None,
            available_version: None,
            size_bytes: Some(1 << 30),
            released_at: Some(1_765_000_000),
        }
    }

    fn scan(updates: Vec<MissingUpdate>) -> PatchScan {
        PatchScan {
            v: SCHEMA_VERSION,
            msg_id: Uuid::now_v7(),
            sent_at: 1_765_000_000_000,
            source: Source::Windows,
            error: None,
            restart_required: false,
            truncated: false,
            updates,
        }
    }

    #[test]
    fn round_trips_and_checks() {
        let s = scan(vec![update(ID)]);
        assert_eq!(
            decode::<PatchScan>(&encode(&s).expect("enc")),
            Ok(s.clone())
        );
        assert_eq!(s.check(), Ok(()));
        assert_eq!(
            scan(vec![update(ID), update(ID)]).check(),
            Err("duplicate key")
        );
        let mut big = s.clone();
        big.updates[0].size_bytes = Some(u64::MAX);
        assert_eq!(big.check(), Err("number out of range"));
        let mut nul = s.clone();
        nul.updates[0].title = "a\0b".into();
        assert_eq!(nul.check(), Err("bad text"));
        let mut both = s;
        both.error = Some("0x8024402C".into());
        assert_eq!(both.check(), Err("bad error"));
    }

    #[test]
    fn run_reports_are_checked() {
        let result = InstallResult {
            source: Source::Windows,
            key: ID.into(),
            outcome: InstallOutcome::Failed,
            error: Some("0x80240022".into()),
        };
        let report = PatchRunReport {
            v: SCHEMA_VERSION,
            msg_id: Uuid::now_v7(),
            sent_at: 1_765_000_000_000,
            run_id: Uuid::now_v7(),
            error: None,
            restart: RestartState::Pending,
            results: vec![result.clone()],
        };
        assert_eq!(
            decode::<PatchRunReport>(&encode(&report).expect("enc")),
            Ok(report.clone())
        );
        assert_eq!(report.check(), Ok(()));
        let with = |results| PatchRunReport {
            results,
            ..report.clone()
        };
        assert_eq!(with(vec![result.clone(); 2]).check(), Err("duplicate key"));
        let mut long = result.clone();
        long.error = Some("x".repeat(MAX_TEXT + 1));
        assert_eq!(with(vec![long]).check(), Err("bad error"));
        let mut key = result;
        key.key = "KB1".into();
        assert_eq!(with(vec![key]).check(), Err("bad key"));
    }

    #[test]
    fn wire_names_match() {
        for c in Classification::ALL {
            assert_eq!(serde_json::to_value(c).expect("json"), c.as_str());
            assert_eq!(Classification::parse(c.as_str()), Some(c));
        }
        for s in [Source::Windows, Source::Winget] {
            assert_eq!(serde_json::to_value(s).expect("json"), s.as_str());
            assert_eq!(Source::parse(s.as_str()), Some(s));
        }
    }

    #[test]
    fn keys_cannot_carry_options_or_separators() {
        let ok = |k| valid_key(Source::Winget, k);
        assert!(ok("Notepad++.Notepad++@8.7.1"));
        assert!(ok("Vendor.App@1.2 (build 3)"));
        for bad in [
            "NoVersion",
            "@1.0",
            "A.B@",
            "A.B@1,C.D@2",
            "--all@1",
            "A.B@--force",
            "A.B@/x",
            "A.B@1\" --x",
            "A.B@1@2",
            "A.B@ 1",
        ] {
            assert!(!ok(bad), "{bad}");
        }
        assert!(valid_key(Source::Windows, ID));
        assert!(!valid_key(Source::Windows, "KB5052105"));
        assert_eq!(
            split_winget_key(&winget_key("A.B", "1.0")),
            Some(("A.B", "1.0"))
        );
    }
}
