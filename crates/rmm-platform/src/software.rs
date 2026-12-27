//! Programs installed on this device (read only).

use rmm_proto::security::Check;
use rmm_proto::software::ProgramList;

/// List the installed programs, or `None` on a platform without a list.
pub fn collect() -> Option<Check<ProgramList>> {
    #[cfg(target_os = "windows")]
    return Some(crate::windows_software::collect().into());
    #[cfg(not(target_os = "windows"))]
    None
}
