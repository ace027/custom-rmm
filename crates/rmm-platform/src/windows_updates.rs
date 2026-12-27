//! [`UpdateSource`] over the Windows Update Agent, and the Windows restart.
//!
//! The agent asks whatever service Windows itself is set to use (Windows
//! Update, Microsoft Update or a WSUS server).

use std::time::Duration;

use rmm_proto::patch::{MAX_KBS, MAX_UPDATES, MissingUpdate, Source, valid_key};

use ::windows::Win32::Foundation::{
    ERROR_NOT_ALL_ASSIGNED, ERROR_SHUTDOWN_IN_PROGRESS, GetLastError, HANDLE, LUID, VARIANT_TRUE,
};
use ::windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use ::windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use ::windows::Win32::System::Shutdown::{
    InitiateSystemShutdownExW, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OPERATINGSYSTEM,
    SHTDN_REASON_MINOR_HOTFIX,
};
use ::windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use ::windows::Win32::System::UpdateAgent::{
    ISystemInformation, IUpdate, IUpdate2, IUpdateCollection, IUpdateInstaller2, IUpdateSession,
    OperationResultCode, SystemInformation, UpdateCollection, UpdateSession, orcSucceeded,
    orcSucceededWithErrors, utDriver,
};
use ::windows::core::{BSTR, HRESULT, Interface, PCWSTR, w};

use crate::updates::{
    Found, Installed, Restarter, UpdateSource, classify, clip, ole_to_unix, severity,
};
use crate::windows::OwnedHandle;

/// Name Windows records for our searches and installations.
const CLIENT_NAME: &str = "rmm-agent";

/// COM on the current thread, for as long as this lives.
struct Com;

impl Com {
    fn new() -> Result<Self, String> {
        // SAFETY: the reserved pointer is None. `Com` is not handed out of
        // this module and every COM object is dropped before it.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| failed("start COM", &e))?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: balances the successful CoInitializeEx in `new`, on the
        // same thread because `Com` never leaves the calling function.
        unsafe { CoUninitialize() }
    }
}

fn code(hr: i32) -> String {
    format!("0x{hr:08X}")
}

/// `what: message (0x8024402C)`, short enough for a report.
fn failed(what: &str, e: &::windows::core::Error) -> String {
    let text = e.message();
    let text = text.trim();
    let line = if text.is_empty() {
        format!("{what}: {}", code(e.code().0))
    } else {
        format!("{what}: {text} ({})", code(e.code().0))
    };
    clip(&line).unwrap_or_else(|| what.to_owned())
}

/// The message Windows has for a result code.
fn failed_code(what: &str, hr: i32) -> String {
    failed(what, &::windows::core::Error::from_hresult(HRESULT(hr)))
}

fn succeeded(c: OperationResultCode) -> bool {
    c == orcSucceeded || c == orcSucceededWithErrors
}

fn session() -> Result<IUpdateSession, String> {
    // SAFETY: COM is initialised by the caller's `Com`; the arguments are
    // valid for the calls and the interfaces are reference counted.
    unsafe {
        let s: IUpdateSession = CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| failed("open Windows Update", &e))?;
        s.SetClientApplicationID(&BSTR::from(CLIENT_NAME))
            .map_err(|e| failed("open Windows Update", &e))?;
        Ok(s)
    }
}

fn search(session: &IUpdateSession, criteria: &str) -> Result<IUpdateCollection, String> {
    // SAFETY: plain calls on live interfaces; the criteria string outlives
    // the call.
    unsafe {
        let searcher = session
            .CreateUpdateSearcher()
            .map_err(|e| failed("search", &e))?;
        let result = searcher
            .Search(&BSTR::from(criteria))
            .map_err(|e| failed("search", &e))?;
        let state = result.ResultCode().map_err(|e| failed("search", &e))?;
        // A search with errors is incomplete, and a missing update that is
        // not listed would look installed.
        if state != orcSucceeded {
            return Err(format!("search ended with result {}", state.0));
        }
        result.Updates().map_err(|e| failed("search", &e))
    }
}

/// Whether the update is installed except for a restart.
fn waits_for_restart(u: &IUpdate) -> bool {
    // SAFETY: a property read on a live interface.
    u.cast::<IUpdate2>()
        .and_then(|u| unsafe { u.RebootRequired() })
        .is_ok_and(|b| b.as_bool())
}

fn describe(u: &IUpdate) -> ::windows::core::Result<Option<MissingUpdate>> {
    // SAFETY: property reads on live interfaces, with indices below the
    // collections' counts.
    unsafe {
        let key = u.Identity()?.UpdateID()?.to_string().to_ascii_lowercase();
        if !valid_key(Source::Windows, &key) {
            return Ok(None);
        }
        let categories = u.Categories()?;
        let mut ids = Vec::new();
        for i in 0..categories.Count()? {
            ids.push(categories.get_Item(i)?.CategoryID()?.to_string());
        }
        let articles = u.KBArticleIDs()?;
        let mut kb = Vec::new();
        for i in 0..articles.Count()? {
            let n = articles.get_Item(i)?.to_string();
            if !n.is_empty() && n.len() <= 16 && n.bytes().all(|b| b.is_ascii_digit()) {
                kb.push(format!("KB{n}"));
            }
        }
        kb.truncate(MAX_KBS);
        let is_driver = u.Type()? == utDriver;
        let size = u.MaxDownloadSize().ok().and_then(|d| {
            let whole = d.Hi32 == 0 && d.Anonymous1.Anonymous.scale == 0;
            whole
                .then_some(d.Anonymous2.Lo64)
                .filter(|n| *n > 0 && i64::try_from(*n).is_ok())
        });
        Ok(Some(MissingUpdate {
            title: clip(&u.Title()?.to_string()).unwrap_or_else(|| key.clone()),
            kb,
            classification: classify(&ids, is_driver),
            severity: u.MsrcSeverity().ok().and_then(|s| severity(&s.to_string())),
            installed_version: None,
            available_version: None,
            size_bytes: size,
            released_at: u.LastDeploymentChangeTime().ok().and_then(ole_to_unix),
            key,
        }))
    }
}

/// Windows says it has to restart to finish an installation.
fn restart_required() -> bool {
    // SAFETY: COM is initialised by the caller's `Com`.
    unsafe {
        CoCreateInstance::<_, ISystemInformation>(&SystemInformation, None, CLSCTX_INPROC_SERVER)
            .and_then(|i| i.RebootRequired())
            .is_ok_and(|b| b.as_bool())
    }
}

/// The Windows Update Agent.
#[derive(Debug)]
pub(crate) struct WindowsUpdate;

impl UpdateSource for WindowsUpdate {
    fn source(&self) -> Source {
        Source::Windows
    }

    fn scan(&self) -> Result<Found, String> {
        let _com = Com::new()?;
        let list = search(&session()?, "IsInstalled=0 and IsHidden=0")?;
        let mut found = Found {
            restart_required: restart_required(),
            ..Found::default()
        };
        // SAFETY: `i` stays below the collection's count.
        let count = unsafe { list.Count() }.map_err(|e| failed("search", &e))?;
        for i in 0..count {
            // SAFETY: as above.
            let u = unsafe { list.get_Item(i) }.map_err(|e| failed("search", &e))?;
            if waits_for_restart(&u) {
                found.restart_required = true;
                continue;
            }
            let Some(update) = describe(&u).map_err(|e| failed("read update", &e))? else {
                continue;
            };
            if found.updates.iter().any(|x| x.key == update.key) {
                continue;
            }
            if found.updates.len() == MAX_UPDATES {
                found.truncated = true;
                break;
            }
            found.updates.push(update);
        }
        Ok(found)
    }

    fn install(&self, key: &str, may_start: &dyn Fn() -> bool) -> Result<Installed, String> {
        // The key becomes part of a search expression.
        if !valid_key(Source::Windows, key) {
            return Err("not a Windows update id".into());
        }
        let _com = Com::new()?;
        let session = session()?;
        let list = search(
            &session,
            &format!("UpdateID='{key}' and IsInstalled=0 and IsHidden=0"),
        )?;
        // SAFETY: plain calls on live interfaces; index 0 is only read when
        // the collection is not empty.
        unsafe {
            if list.Count().map_err(|e| failed("search", &e))? == 0 {
                return Ok(Installed::NotNeeded);
            }
            let update = list.get_Item(0).map_err(|e| failed("search", &e))?;
            if waits_for_restart(&update) {
                return Ok(Installed::Done {
                    restart_required: true,
                });
            }
            let asks = update
                .InstallationBehavior()
                .and_then(|b| b.CanRequestUserInput())
                .is_ok_and(|b| b.as_bool());
            if asks {
                return Err("the update asks questions while it installs".into());
            }
            if !update
                .EulaAccepted()
                .map_err(|e| failed("read licence", &e))?
                .as_bool()
            {
                update
                    .AcceptEula()
                    .map_err(|e| failed("accept licence", &e))?;
            }

            let one: IUpdateCollection =
                CoCreateInstance(&UpdateCollection, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| failed("download", &e))?;
            one.Add(&update).map_err(|e| failed("download", &e))?;
            let downloader = session
                .CreateUpdateDownloader()
                .map_err(|e| failed("download", &e))?;
            downloader
                .SetUpdates(&one)
                .map_err(|e| failed("download", &e))?;
            let got = downloader.Download().map_err(|e| failed("download", &e))?;
            if !succeeded(got.ResultCode().map_err(|e| failed("download", &e))?) {
                let hr = got
                    .GetUpdateResult(0)
                    .and_then(|r| r.HResult())
                    .or_else(|_| got.HResult())
                    .map_err(|e| failed("download", &e))?;
                return Err(failed_code("download", hr));
            }

            if !may_start() {
                return Ok(Installed::OutOfTime);
            }
            let installer = session
                .CreateUpdateInstaller()
                .map_err(|e| failed("install", &e))?;
            if installer
                .RebootRequiredBeforeInstallation()
                .is_ok_and(|b| b.as_bool())
            {
                return Err("Windows has to restart before it can install more".into());
            }
            installer
                .SetUpdates(&one)
                .map_err(|e| failed("install", &e))?;
            installer
                .cast::<IUpdateInstaller2>()
                .and_then(|i| i.SetForceQuiet(VARIANT_TRUE))
                .map_err(|e| failed("install", &e))?;
            let done = installer.Install().map_err(|e| failed("install", &e))?;
            let result = done.GetUpdateResult(0).map_err(|e| failed("install", &e))?;
            if !succeeded(result.ResultCode().map_err(|e| failed("install", &e))?) {
                let hr = result.HResult().map_err(|e| failed("install", &e))?;
                return Err(failed_code("install", hr));
            }
            Ok(Installed::Done {
                restart_required: result.RebootRequired().is_ok_and(|b| b.as_bool()),
            })
        }
    }
}

/// Let this process restart Windows.
fn enable_shutdown_privilege() -> Result<(), String> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle needs no closing and `token` is a live local.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    }
    .map_err(|e| failed("restart", &e))?;
    let token = OwnedHandle(token);
    let mut luid = LUID::default();
    // SAFETY: a static name and a live local.
    unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid) }
        .map_err(|e| failed("restart", &e))?;
    let wanted = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `token` is open and `wanted` holds the one entry it announces.
    // The call succeeds without granting anything, hence GetLastError.
    unsafe {
        AdjustTokenPrivileges(token.0, false, Some(&wanted), 0, None, None)
            .map_err(|e| failed("restart", &e))?;
        if GetLastError() == ERROR_NOT_ALL_ASSIGNED {
            return Err("the agent is not allowed to restart Windows".into());
        }
    }
    Ok(())
}

/// Restarts Windows.
#[derive(Debug)]
pub(crate) struct WindowsRestart;

impl Restarter for WindowsRestart {
    fn restart_required(&self) -> bool {
        Com::new().is_ok_and(|_com| restart_required())
    }

    fn restart(&self, delay: Duration) -> Result<(), String> {
        enable_shutdown_privilege()?;
        let secs = u32::try_from(delay.as_secs()).unwrap_or(u32::MAX);
        // SAFETY: static strings; a null machine name means this one.
        let r = unsafe {
            InitiateSystemShutdownExW(
                PCWSTR::null(),
                w!("Windows will restart to finish installing updates. Please save your work."),
                secs,
                true,
                true,
                SHTDN_REASON_FLAG_PLANNED
                    | SHTDN_REASON_MAJOR_OPERATINGSYSTEM
                    | SHTDN_REASON_MINOR_HOTFIX,
            )
        };
        match r {
            Err(e) if e.code() == ERROR_SHUTDOWN_IN_PROGRESS.to_hresult() => Ok(()),
            r => r.map_err(|e| failed("restart", &e)),
        }
    }
}
