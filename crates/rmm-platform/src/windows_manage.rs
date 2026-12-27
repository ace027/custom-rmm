//! [`Manager`] for Windows: the Service Control Manager, the process list and
//! the 64-bit registry view.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rmm_proto::tools::{
    Hive, KeyListing, MAX_LISTED, ProcessInfo, RegData, RegPath, RegValue, ServiceInfo,
    ServiceStatus, StartType, ToolError,
};

use ::windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
    ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, FILETIME, HANDLE, WAIT_OBJECT_0, WIN32_ERROR,
};
use ::windows::Win32::Security::{
    GetLengthSid, GetTokenInformation, LookupAccountSidW, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use ::windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use ::windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use ::windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_CONFIG, HKEY_LOCAL_MACHINE, HKEY_USERS,
    KEY_CREATE_SUB_KEY, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_LINK,
    REG_OPTION_NON_VOLATILE, REG_OPTION_OPEN_LINK, REG_SAM_FLAGS, REG_VALUE_TYPE, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use ::windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, ENUM_SERVICE_STATUS_PROCESSW, ENUM_SERVICE_TYPE,
    EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfig2W, QueryServiceConfigW, SC_ENUM_PROCESS_INFO, SC_MANAGER_CONNECT,
    SC_MANAGER_ENUMERATE_SERVICE, SERVICE_AUTO_START, SERVICE_CHANGE_CONFIG, SERVICE_CONFIG,
    SERVICE_CONFIG_DELAYED_AUTO_START_INFO, SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTINUE_PENDING,
    SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DEMAND_START, SERVICE_DESCRIPTIONW, SERVICE_DISABLED,
    SERVICE_ERROR, SERVICE_NO_CHANGE, SERVICE_PAUSE_PENDING, SERVICE_PAUSED, SERVICE_QUERY_CONFIG,
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATE_ALL, SERVICE_STATUS_PROCESS,
    SERVICE_STOP_PENDING, SERVICE_WIN32,
};
use ::windows::Win32::System::Threading::{
    GetProcessTimes, IsProcessCritical, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use ::windows::core::{BOOL, PCWSTR, PWSTR};

use crate::manage::{Manager, Result};
use crate::services::Services;
use crate::windows::{OwnedHandle, ScHandle, ScmServices, is_win32, open_service};

/// Longest wait for a terminated process to disappear.
const END_WAIT_MS: u32 = 5000;
/// Values larger than this are listed without data.
const MAX_READ: u32 = 1024 * 1024;
/// Longest registry value name, in UTF-16 units, plus NUL.
const MAX_VALUE_NAME: usize = 16_384;
/// 1970-01-01 in FILETIME units (100 ns since 1601).
const UNIX_EPOCH: u64 = 116_444_736_000_000_000;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A name for display. NUL cannot occur in names Win32 calls can address, so
/// it is replaced: cut off there, it would name a different object.
fn name_of(units: &[u16]) -> String {
    String::from_utf16_lossy(units).replace('\0', "\u{fffd}")
}

/// # Safety
/// `p` is null or points to a NUL-terminated UTF-16 string.
unsafe fn string(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: not null, so NUL-terminated by this function's contract.
    let units = unsafe { p.as_wide() };
    Some(String::from_utf16_lossy(units)).filter(|s| !s.is_empty())
}

fn failed(what: &str, e: &::windows::core::Error) -> ToolError {
    ToolError::new("failed", format!("{what}: {}", e.message()))
}

/// The Windows implementation. Account names are remembered, because looking
/// one up can ask a domain controller.
#[derive(Debug, Default)]
pub(crate) struct WindowsManager {
    accounts: Mutex<HashMap<Vec<u8>, Option<String>>>,
}

// ---------------------------------------------------------------- services

fn status_of(s: &SERVICE_STATUS_PROCESS) -> ServiceStatus {
    match s.dwCurrentState {
        SERVICE_RUNNING => ServiceStatus::Running,
        SERVICE_PAUSED => ServiceStatus::Paused,
        SERVICE_START_PENDING => ServiceStatus::StartPending,
        SERVICE_STOP_PENDING => ServiceStatus::StopPending,
        SERVICE_PAUSE_PENDING => ServiceStatus::PausePending,
        SERVICE_CONTINUE_PENDING => ServiceStatus::ContinuePending,
        _ => ServiceStatus::Stopped,
    }
}

/// Start type and account of an open service.
fn service_config(h: &ScHandle) -> Option<(StartType, Option<String>)> {
    let mut need = 0u32;
    // SAFETY: no buffer asks for the size; failing with
    // ERROR_INSUFFICIENT_BUFFER is expected.
    let _ = unsafe { QueryServiceConfigW(h.0, None, 0, &mut need) };
    // u64 elements align the buffer for the struct at its start.
    let mut buf = vec![0u64; (need as usize).div_ceil(8)];
    let cfg = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
    // SAFETY: `buf` provides `need` writable, aligned bytes.
    unsafe { QueryServiceConfigW(h.0, Some(cfg), need, &mut need) }.ok()?;
    // SAFETY: the call succeeded, so `buf` starts with the struct and its
    // strings point into `buf`.
    let (start, account) = unsafe { ((*cfg).dwStartType, string((*cfg).lpServiceStartName)) };
    let start = match start {
        SERVICE_DEMAND_START => StartType::Manual,
        SERVICE_DISABLED => StartType::Disabled,
        _ if delayed(h) => StartType::AutomaticDelayed,
        _ => StartType::Automatic,
    };
    Some((start, account))
}

/// An optional configuration of an open service, aligned for its struct.
fn service_config2(h: &ScHandle, level: SERVICE_CONFIG) -> Option<Vec<u64>> {
    let mut need = 0u32;
    // SAFETY: no buffer asks for the size.
    let _ = unsafe { QueryServiceConfig2W(h.0, level, None, &mut need) };
    if need == 0 {
        return None;
    }
    let mut buf = vec![0u64; (need as usize).div_ceil(8)];
    // SAFETY: the slice covers exactly the bytes of `buf`.
    let bytes =
        unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8) };
    // SAFETY: `bytes` is writable for the whole call.
    unsafe { QueryServiceConfig2W(h.0, level, Some(bytes), &mut need) }.ok()?;
    Some(buf)
}

fn delayed(h: &ScHandle) -> bool {
    service_config2(h, SERVICE_CONFIG_DELAYED_AUTO_START_INFO).is_some_and(|b| {
        // SAFETY: a successful query of this level fills this struct, and
        // the buffer is at least one u64 and aligned.
        unsafe { &*b.as_ptr().cast::<SERVICE_DELAYED_AUTO_START_INFO>() }
            .fDelayedAutostart
            .as_bool()
    })
}

fn description(h: &ScHandle) -> Option<String> {
    let buf = service_config2(h, SERVICE_CONFIG_DESCRIPTION)?;
    // SAFETY: a successful query of this level fills this struct; its string
    // points into `buf` or is null.
    unsafe { string((*buf.as_ptr().cast::<SERVICE_DESCRIPTIONW>()).lpDescription) }
}

/// Change the start type of an open service, except for the delay.
fn change_start(h: &ScHandle, name: &str, start: StartType) -> Result<()> {
    let kind = match start {
        StartType::Automatic | StartType::AutomaticDelayed => SERVICE_AUTO_START,
        StartType::Manual => SERVICE_DEMAND_START,
        StartType::Disabled => SERVICE_DISABLED,
    };
    let same = PCWSTR::null();
    // SAFETY: the handle allows configuration changes; null strings and
    // SERVICE_NO_CHANGE keep everything but the start type.
    unsafe {
        ChangeServiceConfigW(
            h.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            kind,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            same,
            same,
            None,
            same,
            same,
            same,
            same,
        )
    }
    .map_err(|e| failed(&format!("change service {name}"), &e))
}

fn services(only: Option<&str>) -> Result<Vec<ServiceInfo>> {
    let access = SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE;
    // SAFETY: null names select the local active database; `ScHandle` closes.
    let scm = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }
        .map(ScHandle)
        .map_err(|e| failed("open service control manager", &e))?;
    let mut out = Vec::new();
    let mut resume = 0u32;
    // 256 KiB is the most this call uses; it is repeated for the rest.
    let mut buf = vec![0u64; 32 * 1024];
    loop {
        let (mut need, mut count) = (0u32, 0u32);
        // SAFETY: the slice covers exactly the bytes of `buf`.
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8) };
        // SAFETY: the buffer and all out pointers are valid for the call.
        let r = unsafe {
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut need,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            )
        };
        let more = match r {
            Ok(()) => false,
            Err(e) if is_win32(&e, ERROR_MORE_DATA) && count > 0 => true,
            Err(e) => return Err(failed("list services", &e)),
        };
        // SAFETY: the call wrote `count` entries at the start of the aligned
        // buffer; their strings point into it.
        let entries = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                count as usize,
            )
        };
        for e in entries {
            // SAFETY: names point into `buf`, which is not written to here.
            let (name, display) = unsafe { (string(e.lpServiceName), string(e.lpDisplayName)) };
            let Some(name) = name else { continue };
            if only.is_some_and(|o| !name.eq_ignore_ascii_case(o)) {
                continue;
            }
            // SAFETY: `scm` is open and the name NUL-terminated.
            let h = unsafe {
                OpenServiceW(
                    scm.0,
                    PCWSTR(e.lpServiceName.as_ptr()),
                    SERVICE_QUERY_CONFIG,
                )
            }
            .map(ScHandle)
            .ok();
            let (start_type, account) = match h.as_ref().and_then(service_config) {
                Some((s, a)) => (Some(s), a),
                None => (None, None),
            };
            out.push(ServiceInfo {
                display_name: display.unwrap_or_else(|| name.clone()),
                description: h.as_ref().and_then(description),
                status: status_of(&e.ServiceStatusProcess),
                start_type,
                account,
                pid: Some(e.ServiceStatusProcess.dwProcessId).filter(|p| *p != 0),
                name,
            });
        }
        if !more {
            return Ok(out);
        }
    }
}

// --------------------------------------------------------------- processes

fn ticks(t: FILETIME) -> u64 {
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}

/// Start time (Unix ms) and processor time (ms).
fn times(h: &OwnedHandle) -> Option<(u64, u64)> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the handle is open and all four out pointers are valid.
    unsafe { GetProcessTimes(h.0, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    Some((
        ticks(created).saturating_sub(UNIX_EPOCH) / 10_000,
        (ticks(kernel) + ticks(user)) / 10_000,
    ))
}

fn image_path(h: &OwnedHandle) -> Option<String> {
    let mut buf = vec![0u16; 32_768];
    let mut len = u32::try_from(buf.len()).ok()?;
    // SAFETY: `buf` provides `len` writable UTF-16 units.
    unsafe {
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

fn working_set(h: &OwnedHandle) -> Option<u64> {
    let mut m = PROCESS_MEMORY_COUNTERS::default();
    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
    // SAFETY: `m` is a valid out pointer of the size passed.
    unsafe { K32GetProcessMemoryInfo(h.0, &mut m, size) }
        .as_bool()
        .then_some(m.WorkingSetSize as u64)
}

fn critical(h: &OwnedHandle) -> bool {
    let mut c = BOOL::default();
    // SAFETY: the handle is open and `c` a valid out pointer. A process that
    // cannot be asked counts as critical.
    unsafe { IsProcessCritical(h.0, &mut c) }.is_err() || c.as_bool()
}

fn open_process(pid: u32, terminate: bool) -> ::windows::core::Result<OwnedHandle> {
    let mut access = PROCESS_QUERY_LIMITED_INFORMATION;
    if terminate {
        access |= PROCESS_TERMINATE | PROCESS_SYNCHRONIZE;
    }
    // SAFETY: takes no pointers; `OwnedHandle` closes the handle.
    unsafe { OpenProcess(access, false, pid) }.map(OwnedHandle)
}

impl WindowsManager {
    /// `DOMAIN\user` the process runs as.
    fn user(&self, process: &OwnedHandle) -> Option<String> {
        let mut token = HANDLE::default();
        // SAFETY: the handle is open and `token` a valid out pointer.
        unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.ok()?;
        let token = OwnedHandle(token);
        // More than TOKEN_USER and the longest SID (68 bytes) need; aligned.
        let mut buf = [0u64; 32];
        let mut len = 0u32;
        // SAFETY: `buf` provides the number of bytes passed.
        unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                Some(buf.as_mut_ptr().cast::<c_void>()),
                u32::try_from(size_of_val(&buf)).ok()?,
                &mut len,
            )
        }
        .ok()?;
        // SAFETY: the call succeeded, so `buf` starts with a TOKEN_USER whose
        // SID points into `buf`.
        let sid = unsafe { (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        // SAFETY: `sid` is a valid SID of the length it reports.
        let key = unsafe {
            std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize).to_vec()
        };
        let mut known = self.accounts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(name) = known.get(&key) {
            return name.clone();
        }
        let (mut name, mut domain) = ([0u16; 257], [0u16; 257]);
        let (mut nlen, mut dlen) = (257u32, 257u32);
        let mut kind = SID_NAME_USE::default();
        // SAFETY: both buffers provide the lengths passed and `sid` is valid.
        let found = unsafe {
            LookupAccountSidW(
                PCWSTR::null(),
                sid,
                Some(PWSTR(name.as_mut_ptr())),
                &mut nlen,
                Some(PWSTR(domain.as_mut_ptr())),
                &mut dlen,
                &mut kind,
            )
        }
        .is_ok()
        .then(|| {
            let (n, d) = (
                name_of(&name[..nlen as usize]),
                name_of(&domain[..dlen as usize]),
            );
            if d.is_empty() { n } else { format!("{d}\\{n}") }
        });
        known.insert(key, found.clone());
        found
    }
}

// ---------------------------------------------------------------- registry

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by this module and closed once, here.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn root(h: Hive) -> HKEY {
    match h {
        Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        Hive::Users => HKEY_USERS,
        Hive::ClassesRoot => HKEY_CLASSES_ROOT,
        Hive::CurrentConfig => HKEY_CURRENT_CONFIG,
    }
}

fn is_missing(e: WIN32_ERROR) -> bool {
    e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND
}

fn check(what: &str, path: &RegPath, e: WIN32_ERROR) -> Result<()> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else if is_missing(e) {
        Err(ToolError::new(
            "not_found",
            format!("{path} does not exist"),
        ))
    } else {
        Err(failed(&format!("{what} {path}"), &e.to_hresult().into()))
    }
}

fn open_key(path: &RegPath, access: REG_SAM_FLAGS, link: bool) -> Result<Key> {
    let sub = wide(&path.sub);
    let options = if link { REG_OPTION_OPEN_LINK.0 } else { 0 };
    let mut key = HKEY::default();
    // SAFETY: `sub` is NUL-terminated, `key` a valid out pointer.
    let r = unsafe {
        RegOpenKeyExW(
            root(path.hive),
            PCWSTR(sub.as_ptr()),
            Some(options),
            access | KEY_WOW64_64KEY,
            &mut key,
        )
    };
    check("open", path, r)?;
    Ok(Key(key))
}

fn value_of(name: String, code: u32, size: u32, mut raw: Vec<u8>, max: usize) -> RegValue {
    raw.truncate(max);
    let truncated = raw.len() < size as usize;
    if truncated {
        // Whole UTF-16 units, so the start of a long text stays readable.
        raw.truncate(raw.len() & !1);
    }
    RegValue {
        name,
        size: u64::from(size),
        truncated,
        data: decode(code, &raw, truncated),
    }
}

/// Decode `raw`; the start of a truncated list lacks its terminator, which is
/// added so it is still shown as text.
fn decode(code: u32, raw: &[u8], truncated: bool) -> RegData {
    const MULTI_SZ: u32 = 7;
    if truncated && code == MULTI_SZ {
        let mut whole = raw.to_vec();
        while whole.ends_with(&[0, 0]) {
            whole.truncate(whole.len() - 2);
        }
        whole.extend([0; 4]);
        return RegData::decode(code, &whole);
    }
    RegData::decode(code, raw)
}

/// The value at `index`, or `None` past the last one.
fn value_at(
    key: &Key,
    path: &RegPath,
    index: u32,
    name: &mut [u16],
    max: usize,
) -> Result<Option<RegValue>> {
    let units = u32::try_from(name.len()).unwrap_or(u32::MAX);
    let mut raw = Vec::new();
    let mut size = 0u32;
    // First without data for the size, then with a buffer of that size; a
    // value that grows in between is asked for again.
    let mut fetch = false;
    for _ in 0..4 {
        let (mut nlen, mut code) = (units, 0u32);
        let data = fetch.then_some(raw.as_mut_ptr());
        // SAFETY: `name` provides `nlen` units and `raw`, when passed,
        // `size` bytes.
        let r = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut nlen,
                None,
                Some(&mut code),
                data,
                Some(&mut size),
            )
        };
        if r == ERROR_NO_MORE_ITEMS {
            return Ok(None);
        }
        if r != ERROR_MORE_DATA {
            check("list values of", path, r)?;
            if fetch || size == 0 || size > MAX_READ {
                raw.truncate(if fetch { size as usize } else { 0 });
                let name = name_of(&name[..nlen as usize]);
                return Ok(Some(value_of(name, code, size, raw, max)));
            }
        }
        if size > MAX_READ {
            // Grew past the limit: the next round asks for the size only.
            fetch = false;
            raw = Vec::new();
        } else {
            fetch = true;
            raw = vec![0; size as usize];
        }
    }
    Err(ToolError::new(
        "failed",
        format!("a value of {path} keeps changing"),
    ))
}

impl Manager for WindowsManager {
    fn services(&self) -> Result<Vec<ServiceInfo>> {
        services(None)
    }

    fn service(&self, name: &str) -> Result<ServiceInfo> {
        services(Some(name))?
            .pop()
            .ok_or_else(|| ToolError::new("not_found", format!("service {name} does not exist")))
    }

    fn start_service(&self, name: &str, timeout: Duration) -> Result<()> {
        Ok(ScmServices.start(name, timeout)?)
    }

    fn stop_service(&self, name: &str, timeout: Duration) -> Result<()> {
        Ok(ScmServices.stop(name, timeout)?)
    }

    fn set_start_type(&self, name: &str, start: StartType) -> Result<()> {
        let h = open_service(name, SERVICE_CHANGE_CONFIG | SERVICE_QUERY_CONFIG)?
            .ok_or_else(|| ToolError::new("not_found", format!("service {name} does not exist")))?;
        let was_delayed = delayed(&h);
        let before = service_config(&h).map(|(s, _)| s);
        change_start(&h, name, start)?;
        let want = start == StartType::AutomaticDelayed;
        if !matches!(start, StartType::Automatic | StartType::AutomaticDelayed)
            || want == was_delayed
        {
            return Ok(());
        }
        let info = SERVICE_DELAYED_AUTO_START_INFO {
            fDelayedAutostart: want.into(),
        };
        // SAFETY: `info` is the struct this level takes.
        let r = unsafe {
            ChangeServiceConfig2W(
                h.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                Some((&raw const info).cast::<c_void>()),
            )
        };
        r.map_err(|e| {
            // Do not leave half of the change behind.
            if let Some(b) = before
                && let Err(e) = change_start(&h, name, b)
            {
                return e;
            }
            if is_win32(&e, ERROR_INVALID_PARAMETER) {
                // Services in a load order group start in that order.
                ToolError::refused(format!("Windows does not allow a delayed start for {name}"))
            } else {
                failed(&format!("change delayed start of {name}"), &e)
            }
        })
    }

    fn processes(&self) -> Result<Vec<ProcessInfo>> {
        // SAFETY: takes no pointers; `OwnedHandle` closes the snapshot.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
            .map(OwnedHandle)
            .map_err(|e| failed("list processes", &e))?;
        let mut entry = PROCESSENTRY32W {
            dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
            ..Default::default()
        };
        let mut out = Vec::new();
        // SAFETY: the snapshot is open and `entry` has its size set.
        let mut next = unsafe { Process32FirstW(snap.0, &mut entry) };
        while next.is_ok() {
            // Process 0 is the idle time, not a process.
            if entry.th32ProcessID != 0 {
                let len = entry.szExeFile.iter().position(|c| *c == 0);
                let exe = &entry.szExeFile[..len.unwrap_or(entry.szExeFile.len())];
                let h = open_process(entry.th32ProcessID, false).ok();
                let h = h.as_ref();
                let t = h.and_then(times);
                out.push(ProcessInfo {
                    pid: entry.th32ProcessID,
                    parent_pid: entry.th32ParentProcessID,
                    name: name_of(exe),
                    path: h.and_then(image_path),
                    user: h.and_then(|h| self.user(h)),
                    memory_bytes: h.and_then(working_set),
                    started_at_ms: t.map(|t| t.0),
                    cpu_time_ms: t.map(|t| t.1),
                    cpu_percent: None,
                });
            }
            // SAFETY: as above.
            next = unsafe { Process32NextW(snap.0, &mut entry) };
        }
        Ok(out)
    }

    fn end_process(&self, pid: u32, started_at_ms: u64) -> Result<()> {
        let gone = || ToolError::new("not_found", format!("process {pid} is no longer running"));
        let h = open_process(pid, true).map_err(|e| {
            if is_win32(&e, ERROR_INVALID_PARAMETER) {
                gone()
            } else {
                failed(&format!("open process {pid}"), &e)
            }
        })?;
        // The open handle pins the process, so its id cannot be reused
        // between these checks and the end.
        if times(&h).map(|t| t.0) != Some(started_at_ms) {
            return Err(gone());
        }
        if critical(&h) {
            return Err(ToolError::refused(format!(
                "Windows cannot run without process {pid}"
            )));
        }
        // SAFETY: the handle allows termination.
        unsafe { TerminateProcess(h.0, 1) }
            .map_err(|e| failed(&format!("end process {pid}"), &e))?;
        // SAFETY: the handle allows waiting.
        if unsafe { WaitForSingleObject(h.0, END_WAIT_MS) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err(ToolError::new(
                "timeout",
                format!("process {pid} is still ending"),
            ))
        }
    }

    fn is_critical(&self, pid: u32) -> bool {
        // 4 is the kernel. A process that cannot be opened cannot be ended
        // either; that is reported when it is tried.
        pid == 0 || pid == 4 || open_process(pid, false).is_ok_and(|h| critical(&h))
    }

    fn list_key(&self, path: &RegPath, value_bytes: usize) -> Result<KeyListing> {
        let key = open_key(path, KEY_READ, false)?;
        let mut out = KeyListing::default();
        let mut name = vec![0u16; MAX_VALUE_NAME];
        for index in 0u32.. {
            let mut len = 256u32;
            // SAFETY: `name` provides more than `len` writable units.
            let r = unsafe {
                RegEnumKeyExW(
                    key.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if r == ERROR_NO_MORE_ITEMS {
                break;
            }
            check("list keys of", path, r)?;
            if out.subkeys.len() == MAX_LISTED {
                out.incomplete = true;
                break;
            }
            out.subkeys.push(name_of(&name[..len as usize]));
        }
        for index in 0u32.. {
            let Some(v) = value_at(&key, path, index, &mut name, value_bytes)? else {
                break;
            };
            if out.values.len() == MAX_LISTED {
                out.incomplete = true;
                break;
            }
            out.values.push(v);
        }
        Ok(out)
    }

    fn is_link(&self, path: &RegPath) -> Result<bool> {
        let key = open_key(path, KEY_QUERY_VALUE, true)?;
        let name = wide("SymbolicLinkValue");
        let mut kind = REG_VALUE_TYPE::default();
        // SAFETY: the name is NUL-terminated and `kind` a valid out pointer.
        let r = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                None,
                None,
            )
        };
        Ok(r == ERROR_SUCCESS && kind == REG_LINK)
    }

    fn key_exists(&self, path: &RegPath) -> Result<bool> {
        match open_key(path, KEY_QUERY_VALUE, false) {
            Ok(_) => Ok(true),
            Err(e) if e.code == "not_found" => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn value(&self, path: &RegPath, name: &str, max: usize) -> Result<Option<RegValue>> {
        let key = open_key(path, KEY_QUERY_VALUE, false)?;
        let wname = wide(name);
        let mut raw: Vec<u8> = Vec::new();
        for _ in 0..4 {
            let mut kind = REG_VALUE_TYPE::default();
            let mut size = u32::try_from(raw.len()).unwrap_or(u32::MAX);
            let data = (!raw.is_empty()).then_some(raw.as_mut_ptr());
            // SAFETY: the name is NUL-terminated and `raw`, when passed,
            // provides `size` bytes.
            let r = unsafe {
                RegQueryValueExW(
                    key.0,
                    PCWSTR(wname.as_ptr()),
                    None,
                    Some(&mut kind),
                    data,
                    Some(&mut size),
                )
            };
            if is_missing(r) {
                return Ok(None);
            }
            if r != ERROR_MORE_DATA {
                check("read a value of", path, r)?;
                if data.is_some() || size == 0 || size > MAX_READ {
                    raw.truncate(size as usize);
                    return Ok(Some(value_of(name.to_owned(), kind.0, size, raw, max)));
                }
            }
            raw = vec![0; size.min(MAX_READ) as usize];
        }
        Err(ToolError::new(
            "failed",
            format!("the value keeps changing in {path}"),
        ))
    }

    fn set_value(&self, path: &RegPath, name: &str, data: &RegData) -> Result<()> {
        let (code, raw) = data.encode()?;
        let key = open_key(path, KEY_SET_VALUE, false)?;
        let name = wide(name);
        // SAFETY: the name is NUL-terminated and the slice carries its size.
        let r = unsafe {
            RegSetValueExW(
                key.0,
                PCWSTR(name.as_ptr()),
                None,
                REG_VALUE_TYPE(code),
                Some(&raw),
            )
        };
        check("write a value of", path, r)
    }

    fn delete_value(&self, path: &RegPath, name: &str) -> Result<()> {
        let key = open_key(path, KEY_SET_VALUE, false)?;
        let name = wide(name);
        // SAFETY: the name is NUL-terminated.
        let r = unsafe { RegDeleteValueW(key.0, PCWSTR(name.as_ptr())) };
        if is_missing(r) {
            return Err(ToolError::new("not_found", "the value does not exist"));
        }
        check("delete a value of", path, r)
    }

    fn create_key(&self, path: &RegPath) -> Result<()> {
        let sub = wide(&path.sub);
        let mut key = HKEY::default();
        // SAFETY: `sub` is NUL-terminated and `key` a valid out pointer.
        let r = unsafe {
            RegCreateKeyExW(
                root(path.hive),
                PCWSTR(sub.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_CREATE_SUB_KEY | KEY_WOW64_64KEY,
                None,
                &mut key,
                None,
            )
        };
        check("create", path, r)?;
        drop(Key(key));
        Ok(())
    }

    fn delete_key(&self, path: &RegPath) -> Result<()> {
        let sub = wide(&path.sub);
        // SAFETY: `sub` is NUL-terminated.
        let r = unsafe {
            RegDeleteKeyExW(
                root(path.hive),
                PCWSTR(sub.as_ptr()),
                KEY_WOW64_64KEY.0,
                None,
            )
        };
        check("delete", path, r)
    }
}
