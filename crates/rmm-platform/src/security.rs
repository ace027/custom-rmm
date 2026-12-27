//! Security settings of this device (read only, no shelling out).

use rmm_proto::security::SecurityChecks;

/// Read every security setting, or `None` on a platform without them. Asks
/// WMI and other system services, so it can take a minute: call it from a
/// blocking context and never from a loop that something waits for.
pub fn collect() -> Option<SecurityChecks> {
    #[cfg(target_os = "windows")]
    return Some(crate::windows_security::collect());
    #[cfg(not(target_os = "windows"))]
    None
}
