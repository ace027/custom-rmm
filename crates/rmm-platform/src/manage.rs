//! What the live management tools need from the operating system: services,
//! processes and the registry. Implemented for Windows only.
//!
//! The functions here do one thing each. The rules around them (what is
//! refused, what is reported before and after a change) are in
//! `rmm_agent_core::tools`.

use std::time::Duration;

use rmm_proto::tools::{
    KeyListing, ProcessInfo, RegData, RegPath, RegValue, ServiceInfo, StartType, ToolError,
};

use crate::PlatformError;

/// Result alias of this module.
pub type Result<T> = std::result::Result<T, ToolError>;

impl From<PlatformError> for ToolError {
    fn from(e: PlatformError) -> Self {
        let code = match &e {
            PlatformError::Timeout(_) => "timeout",
            PlatformError::Unsupported(_) => "unsupported",
            PlatformError::Refused(_) => "refused",
            PlatformError::Os(_) | PlatformError::NoUserSession(_) => "failed",
        };
        Self::new(code, e.to_string())
    }
}

/// Services, processes and the registry. All calls block.
pub trait Manager: std::fmt::Debug + Send + Sync {
    /// Every service.
    fn services(&self) -> Result<Vec<ServiceInfo>>;
    /// One service; `not_found` when it does not exist.
    fn service(&self, name: &str) -> Result<ServiceInfo>;
    /// Start a service and wait until it runs.
    fn start_service(&self, name: &str, timeout: Duration) -> Result<()>;
    /// Stop a service and wait until it is stopped.
    fn stop_service(&self, name: &str, timeout: Duration) -> Result<()>;
    /// Change how a service starts.
    fn set_start_type(&self, name: &str, start: StartType) -> Result<()>;

    /// Every process, without `cpu_percent`.
    fn processes(&self) -> Result<Vec<ProcessInfo>>;
    /// End the process `pid` if it started at `started_at_ms`. Processes
    /// Windows cannot run without are refused.
    fn end_process(&self, pid: u32, started_at_ms: u64) -> Result<()>;
    /// Whether Windows stops when this process ends.
    fn is_critical(&self, pid: u32) -> bool;

    /// Subkeys and values of a key, with at most `value_bytes` per value.
    fn list_key(&self, path: &RegPath, value_bytes: usize) -> Result<KeyListing>;
    /// Whether the key is a symbolic link to another key.
    fn is_link(&self, path: &RegPath) -> Result<bool>;
    /// Whether the key exists.
    fn key_exists(&self, path: &RegPath) -> Result<bool>;
    /// A value with at most `max` bytes; `None` when the key has none of
    /// that name.
    fn value(&self, path: &RegPath, name: &str, max: usize) -> Result<Option<RegValue>>;
    /// Create or replace a value of an existing key.
    fn set_value(&self, path: &RegPath, name: &str, data: &RegData) -> Result<()>;
    /// Delete a value.
    fn delete_value(&self, path: &RegPath, name: &str) -> Result<()>;
    /// Create a key and its missing parents.
    fn create_key(&self, path: &RegPath) -> Result<()>;
    /// Delete a key without subkeys.
    fn delete_key(&self, path: &RegPath) -> Result<()>;
}

/// Debug builds only: `1` selects simulated services, processes and registry.
#[cfg(debug_assertions)]
const TEST_PLATFORM_ENV: &str = "RMM_AGENT_TEST_PLATFORM";

#[cfg(debug_assertions)]
fn simulated() -> bool {
    std::env::var_os(TEST_PLATFORM_ENV).is_some_and(|v| v == "1")
}

/// Whether [`manager`] returns one.
pub fn available() -> bool {
    #[cfg(debug_assertions)]
    if simulated() {
        return true;
    }
    cfg!(windows)
}

/// The manager of this machine, or `None` where the tools do not exist. Debug
/// builds with `RMM_AGENT_TEST_PLATFORM=1` get [`crate::fake::FakeManager`].
pub fn manager() -> Option<Box<dyn Manager>> {
    #[cfg(debug_assertions)]
    if simulated() {
        return Some(Box::new(crate::fake::FakeManager::new()));
    }
    #[cfg(windows)]
    {
        Some(Box::new(crate::windows_manage::WindowsManager::default()))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
