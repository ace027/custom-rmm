//! Finding and installing software updates, and restarting to finish them.
//!
//! Calls block, some of them for a long time (a cumulative update can take an
//! hour), so run them on a thread of their own.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use rmm_proto::patch::{Classification, MAX_TEXT, MissingUpdate, Severity, Source};

/// What a source offers for this device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Everything that is missing, without updates that only wait for a
    /// restart.
    pub updates: Vec<MissingUpdate>,
    /// The device has to restart to finish an installation.
    pub restart_required: bool,
    /// More was found than `updates` holds.
    pub truncated: bool,
}

/// How an installation that did not fail ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Installed {
    /// Installed.
    Done {
        /// A restart finishes the installation.
        restart_required: bool,
    },
    /// The device does not need the update any more.
    NotNeeded,
    /// Downloaded, but `may_start` said no before the installation began.
    OutOfTime,
}

/// Something that offers updates, such as Windows Update.
pub trait UpdateSource: fmt::Debug + Send + Sync {
    /// Which source this is.
    fn source(&self) -> Source;

    /// Whether this device has the source at all.
    fn available(&self) -> bool {
        true
    }

    /// List what is missing. The error text is shown to people.
    fn scan(&self) -> Result<Found, String>;

    /// Download and install one update. `may_start` is asked once more
    /// between the two, because a download can outlast the window. A started
    /// installation is never interrupted.
    fn install(&self, key: &str, may_start: &dyn Fn() -> bool) -> Result<Installed, String>;
}

/// Restarts the device.
pub trait Restarter: fmt::Debug + Send + Sync {
    /// Whether an earlier installation still waits for a restart.
    fn restart_required(&self) -> bool;

    /// Warn whoever is signed in and restart after `delay`. Returns once the
    /// restart is scheduled.
    fn restart(&self, delay: Duration) -> Result<(), String>;
}

/// The update sources of this platform; empty where none is supported.
/// `state_dir` is the agent's own folder, which other users cannot write to.
pub fn sources(state_dir: &Path) -> Vec<Box<dyn UpdateSource>> {
    #[cfg(target_os = "windows")]
    return vec![
        Box::new(crate::windows_updates::WindowsUpdate),
        Box::new(crate::winget::Winget::new(state_dir)),
    ];
    #[cfg(not(target_os = "windows"))]
    {
        let _ = state_dir;
        Vec::new()
    }
}

/// The restarter of this platform.
pub fn restarter() -> Box<dyn Restarter> {
    #[cfg(target_os = "windows")]
    return Box::new(crate::windows_updates::WindowsRestart);
    #[cfg(not(target_os = "windows"))]
    Box::new(NoRestart)
}

/// Refuses every restart.
#[cfg(not(target_os = "windows"))]
#[derive(Debug)]
struct NoRestart;

#[cfg(not(target_os = "windows"))]
impl Restarter for NoRestart {
    fn restart_required(&self) -> bool {
        false
    }

    fn restart(&self, _delay: Duration) -> Result<(), String> {
        Err("restarting is not supported on this platform".into())
    }
}

/// Make vendor text fit a message: no control characters, at most
/// [`MAX_TEXT`] bytes. `None` if nothing is left.
pub fn clip(s: &str) -> Option<String> {
    let clean: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut s = clean.trim();
    if s.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s = s[..end].trim_end();
    }
    (!s.is_empty()).then(|| s.to_owned())
}

/// Classification from Windows Update category ids. An update that carries
/// several counts as the most disruptive one first, so that a new version of
/// Windows never passes as a security fix.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn classify<S: AsRef<str>>(category_ids: &[S], is_driver: bool) -> Classification {
    // https://learn.microsoft.com/previous-versions/windows/desktop/ff357803(v=vs.85)
    const IDS: [(&str, Classification); 9] = [
        (
            "3689bdc8-b205-4af4-8d4a-a63924c5e9d5",
            Classification::Upgrade,
        ),
        (
            "68c5b0a3-d1a6-4553-ae49-01d3a7827828",
            Classification::ServicePack,
        ),
        (
            "b54e7d24-7add-428f-8b75-90a396fa584f",
            Classification::Feature,
        ),
        (
            "ebfc1fc5-71a4-4f7b-9aca-3b9a503104a0",
            Classification::Driver,
        ),
        (
            "0fa1201d-4330-4fa8-8ae9-b877473b6441",
            Classification::Security,
        ),
        (
            "e6cf1350-c01b-414d-a61f-263d14d133b4",
            Classification::Critical,
        ),
        (
            "28bc880e-0592-4cbf-8f95-c79b17911d5f",
            Classification::Rollup,
        ),
        (
            "e0789628-ce08-4437-be74-2495b842f43b",
            Classification::Definition,
        ),
        ("b4832bd8-e735-4761-8daf-37f882276dab", Classification::Tool),
    ];
    let known = IDS
        .iter()
        .find(|(id, _)| {
            category_ids
                .iter()
                .any(|c| c.as_ref().eq_ignore_ascii_case(id))
        })
        .map(|(_, c)| *c);
    match known {
        Some(c) => c,
        None if is_driver => Classification::Driver,
        None => Classification::Other,
    }
}

/// Severity as Microsoft spells it.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn severity(s: &str) -> Option<Severity> {
    match s.to_ascii_lowercase().as_str() {
        "critical" => Some(Severity::Critical),
        "important" => Some(Severity::Important),
        "moderate" => Some(Severity::Moderate),
        "low" => Some(Severity::Low),
        _ => None,
    }
}

/// Unix seconds of an OLE date (days since 1899-12-30), `None` before 1970
/// or after 2100.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn ole_to_unix(days: f64) -> Option<i64> {
    /// 1970-01-01 as an OLE date.
    const UNIX_EPOCH: f64 = 25_569.0;
    const YEAR_2100: f64 = 73_051.0;
    (UNIX_EPOCH..YEAR_2100)
        .contains(&days)
        .then(|| ((days - UNIX_EPOCH) * 86_400.0).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_by_the_most_disruptive_category() {
        let security = "0FA1201D-4330-4FA8-8AE9-B877473B6441";
        let upgrade = "3689bdc8-b205-4af4-8d4a-a63924c5e9d5";
        let product = "a3c2375d-0c8a-42f9-bce0-28333e198407";
        assert_eq!(
            classify(&[product, security], false),
            Classification::Security
        );
        assert_eq!(
            classify(&[security, upgrade], false),
            Classification::Upgrade
        );
        assert_eq!(classify(&[product], true), Classification::Driver);
        assert_eq!(classify::<&str>(&[], false), Classification::Other);
    }

    #[test]
    fn converts_vendor_values() {
        assert_eq!(ole_to_unix(25_569.5), Some(43_200));
        for bad in [0.0, 1e9, -1.0, f64::NAN] {
            assert_eq!(ole_to_unix(bad), None);
        }
        assert_eq!(severity("Critical"), Some(Severity::Critical));
        assert_eq!(severity(""), None);
        assert_eq!(clip(" a\0b\n"), Some("a b".into()));
        assert_eq!(clip("\r\n"), None);
        assert!(clip(&"é".repeat(400)).is_some_and(|s| s.len() <= MAX_TEXT && s.ends_with('é')));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn asks_windows_update() {
        // Only the calls are under test: a build machine may be offline or
        // have the service disabled, which must come back as an error text.
        for s in sources(&std::env::temp_dir().join("rmm-sources")) {
            assert!(
                s.install("not-an-id' or IsInstalled=0", &|| false).is_err(),
                "the key must be checked before it reaches a search"
            );
        }
        let _ = restarter().restart_required();
    }
}
