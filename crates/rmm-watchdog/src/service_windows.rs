//! Windows service host: SCM dispatcher, status reporting and stop control.
//! The only module of the crate allowed to use `unsafe` (FFI calls only).

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rmm_watchdog::log;
use rmm_watchdog::supervisor::Supervisor;
use serde_json::json;
use windows::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_SERVICE_SPECIFIC_ERROR, NO_ERROR,
};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::RunOpts;

/// Service name (ignored by the SCM for own-process services).
const SERVICE_NAME: &str = "rmm-watchdog";

static STOP: AtomicBool = AtomicBool::new(false);
static OPTS: OnceLock<RunOpts> = OnceLock::new();
/// Raw `SERVICE_STATUS_HANDLE` (0 until registered).
static STATUS_HANDLE: AtomicUsize = AtomicUsize::new(0);

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Run under the service control manager; returns when the service stops.
pub(crate) fn run(opts: RunOpts) -> Result<(), String> {
    OPTS.set(opts)
        .map_err(|_| "service started twice".to_owned())?;
    let mut name = wide(SERVICE_NAME.as_ref());
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR::null(),
            lpServiceProc: None,
        },
    ];
    // SAFETY: `table` is terminated by a null entry and, like `name`, lives
    // until the dispatcher returns (after the service has stopped).
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
        .map_err(|e| format!("StartServiceCtrlDispatcherW: {e} (start it through the SCM)"))
}

fn set_status(state: SERVICE_STATUS_CURRENT_STATE, exit_code: u32, wait_hint_ms: u32) {
    let raw = STATUS_HANDLE.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    let accepted = if state == SERVICE_RUNNING {
        SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
    } else {
        0
    };
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: if exit_code == 0 {
            NO_ERROR.0
        } else {
            ERROR_SERVICE_SPECIFIC_ERROR.0
        },
        dwServiceSpecificExitCode: exit_code,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint_ms,
    };
    // SAFETY: the handle was returned by RegisterServiceCtrlHandlerExW and
    // stays valid for the life of the process; `status` outlives the call.
    if let Err(e) = unsafe { SetServiceStatus(SERVICE_STATUS_HANDLE(raw as *mut c_void), &status) }
    {
        log("service_status_failed", json!({ "error": e.to_string() }));
    }
}

unsafe extern "system" fn handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP.store(true, Ordering::SeqCst);
            set_status(SERVICE_STOP_PENDING, 0, 15_000);
            NO_ERROR.0
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR.0,
        _ => ERROR_CALL_NOT_IMPLEMENTED.0,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let name = wide(SERVICE_NAME.as_ref());
    // SAFETY: `name` is NUL-terminated and outlives the call; `handler` has
    // the required signature and is valid for the life of the process.
    match unsafe { RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(handler), None) } {
        Ok(h) => STATUS_HANDLE.store(h.0 as usize, Ordering::SeqCst),
        Err(e) => {
            log("service_register_failed", json!({ "error": e.to_string() }));
            return;
        }
    }
    set_status(SERVICE_START_PENDING, 0, 10_000);
    let code = match serve() {
        Ok(()) => 0,
        Err(msg) => {
            log("service_failed", json!({ "error": msg }));
            1
        }
    };
    set_status(SERVICE_STOPPED, code, 0);
}

fn default_base() -> PathBuf {
    std::env::var_os("ProgramData")
        .map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from)
        .join("RMM")
}

fn serve() -> Result<(), String> {
    let opts = OPTS.get().ok_or("service options missing")?;
    let base = default_base();
    let root = opts.root.clone().unwrap_or_else(|| base.clone());
    let state_dir = opts.state_dir.clone().unwrap_or(base);
    // Before anything in it is read or run, on every start.
    let report = rmm_datadir::secure(&root).map_err(|e| format!("secure the data folder: {e}"))?;
    crate::log_secured(&root, &report);
    let cfg = crate::build_config(opts, root, state_dir)?;
    let mut sup = Supervisor::new(cfg).map_err(|e| format!("start: {e}"))?;
    set_status(SERVICE_RUNNING, 0, 0);
    sup.run(&STOP);
    Ok(())
}
