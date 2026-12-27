//! Running the scripts of signed actions: Windows PowerShell 5.1 as the
//! agent's own account, from a private folder, with a fixed environment.
//!
//! The environment decides what code can load, so it is built here from
//! Windows calls and never copied from the agent's own variables.

use std::path::Path;
use std::time::Duration;

use crate::PlatformError;

/// One script to run.
#[derive(Debug, Clone)]
pub struct ScriptRun<'a> {
    /// The run's private folder (see [`create_private_dir`]). It holds the
    /// script and the folders `tmp` and `work`, which later scripts of the
    /// same run see again.
    pub dir: &'a Path,
    /// Script text.
    pub script: &'a str,
    /// Extra variables, by full name.
    pub vars: &'a [(String, String)],
    /// Time limit.
    pub timeout: Duration,
}

/// How a script ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptEnd {
    /// Exit code; `None` after a timeout.
    pub code: Option<i32>,
    /// The time limit was reached.
    pub timed_out: bool,
    /// End of standard output.
    pub stdout: String,
    /// End of standard error.
    pub stderr: String,
    /// Bytes of both streams that were dropped before those.
    pub dropped: u64,
}

/// Runs scripts. Calls block the thread.
pub trait Scripts: std::fmt::Debug + Send + Sync {
    /// Run a script to its end; an error means that it did not start.
    fn run(&self, run: &ScriptRun<'_>) -> Result<ScriptEnd, String>;
}

/// The script runner of this platform.
pub fn scripts() -> Box<dyn Scripts> {
    #[cfg(windows)]
    return Box::new(native::PowerShell);
    #[cfg(not(windows))]
    Box::new(Unsupported)
}

/// Create `dir`, which must not exist yet, so that only SYSTEM and the
/// agent's own account can open it.
pub fn create_private_dir(dir: &Path) -> Result<(), PlatformError> {
    #[cfg(windows)]
    return crate::windows::create_new_protected_dir(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let os = |e: std::io::Error| PlatformError::Os(format!("create private folder: {e}"));
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(os)?;
        }
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(os)
    }
}

/// The Windows folder and the folder that holds the user profiles.
#[cfg(windows)]
pub(crate) fn windows_and_profiles() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    native::windows_and_profiles()
}

/// Scripts are not available here.
#[cfg(not(windows))]
#[derive(Debug)]
struct Unsupported;

#[cfg(not(windows))]
impl Scripts for Unsupported {
    fn run(&self, _run: &ScriptRun<'_>) -> Result<ScriptEnd, String> {
        Err("scripts run on Windows only".into())
    }
}

#[cfg(windows)]
mod native {
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    use ::windows::Win32::Globalization::{
        CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar,
    };
    use ::windows::Win32::System::Com::CoTaskMemFree;
    use ::windows::Win32::System::SystemInformation::{
        ComputerNameNetBIOS, GetComputerNameExW, GetSystemDirectoryW, GetSystemWindowsDirectoryW,
    };
    use ::windows::Win32::UI::Shell::{
        FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
        FOLDERID_ProgramFilesCommon, FOLDERID_ProgramFilesX86, FOLDERID_RoamingAppData,
        FOLDERID_UserProfiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    };
    use ::windows::core::{GUID, PWSTR};

    use super::{ScriptEnd, ScriptRun, Scripts};
    use crate::process::{self, Children, Output, Spec};

    /// Bytes kept of the end of each stream; a stage result holds 4,096.
    const KEEP: usize = 8 * 1024;
    /// PowerShell 5.1 reads a file without this mark in the local code page.
    const UTF8_MARK: &[u8] = b"\xEF\xBB\xBF";

    /// Windows PowerShell 5.1.
    #[derive(Debug)]
    pub(super) struct PowerShell;

    impl Scripts for PowerShell {
        fn run(&self, run: &ScriptRun<'_>) -> Result<ScriptEnd, String> {
            let file = run.dir.join("script.ps1");
            let work = run.dir.join("work");
            let write = || {
                std::fs::create_dir_all(&work)?;
                std::fs::create_dir_all(run.dir.join("tmp"))?;
                std::fs::write(&file, [UTF8_MARK, run.script.as_bytes()].concat())
            };
            write().map_err(|e| format!("write script: {e}"))?;
            let mut env = environment(run.dir)?;
            env.extend(run.vars.iter().map(|(k, v)| (k.into(), v.into())));
            let args = [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ];
            let mut args: Vec<&OsStr> = args.iter().map(|a| OsStr::new(*a)).collect();
            args.push(file.as_os_str());
            let end = process::run(&Spec {
                program: &powershell_dir()?.join("powershell.exe"),
                args: &args,
                env: &env,
                dir: &work,
                timeout: run.timeout,
                keep: KEEP,
                children: Children::End,
            })?;
            Ok(ScriptEnd {
                code: end.code,
                timed_out: end.timed_out,
                dropped: end.stdout.dropped + end.stderr.dropped,
                stdout: decode(&end.stdout),
                stderr: decode(&end.stderr),
            })
        }
    }

    /// Call a function that fills a buffer and returns the length used.
    fn filled(what: &str, call: impl Fn(&mut [u16]) -> usize) -> Result<OsString, String> {
        let mut buf = [0u16; 1024];
        match call(&mut buf) {
            n if n > 0 && n < buf.len() => Ok(OsString::from_wide(&buf[..n])),
            _ => Err(format!("cannot read the {what}")),
        }
    }

    fn system32() -> Result<PathBuf, String> {
        // SAFETY: the buffer is writable for its whole length.
        filled("system folder", |b| unsafe { GetSystemDirectoryW(Some(b)) }
            as usize)
        .map(PathBuf::from)
    }

    fn powershell_dir() -> Result<PathBuf, String> {
        Ok(system32()?.join(r"WindowsPowerShell\v1.0"))
    }

    fn known_folder(id: &GUID) -> Option<OsString> {
        // SAFETY: `id` is a valid GUID; the returned string is freed below.
        let p: PWSTR = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }.ok()?;
        // SAFETY: on success `p` is a NUL-terminated string.
        let s = OsString::from_wide(unsafe { p.as_wide() });
        // SAFETY: allocated by the call above, freed once.
        unsafe { CoTaskMemFree(Some(p.0.cast())) };
        Some(s)
    }

    pub(super) fn windows_and_profiles() -> Option<(PathBuf, PathBuf)> {
        let windows = filled("Windows folder", |b| {
            // SAFETY: the buffer is writable for its whole length.
            unsafe { GetSystemWindowsDirectoryW(Some(b)) as usize }
        });
        let profiles = known_folder(&FOLDERID_UserProfiles)?;
        Some((windows.ok()?.into(), profiles.into()))
    }

    /// Every variable a script gets besides its parameters. The list is part
    /// of the documented contract (`docs/runbooks/action-scripts.md`).
    pub(super) fn environment(dir: &Path) -> Result<Vec<(OsString, OsString)>, String> {
        // SAFETY: the buffer is writable for its whole length.
        let windows = PathBuf::from(filled("Windows folder", |b| unsafe {
            GetSystemWindowsDirectoryW(Some(b)) as usize
        })?);
        let system = system32()?;
        let powershell = powershell_dir()?;
        let computer = filled("computer name", |b| {
            let mut n = b.len() as u32;
            let name = PWSTR(b.as_mut_ptr());
            // SAFETY: `name` has room for `n` characters.
            match unsafe { GetComputerNameExW(ComputerNameNetBIOS, Some(name), &mut n) } {
                Ok(()) => n as usize,
                Err(_) => 0,
            }
        })?;
        let drive: OsString = windows
            .components()
            .next()
            .map(|c| c.as_os_str().to_owned())
            .ok_or("cannot read the system drive")?;
        let path = std::env::join_paths([
            system.clone(),
            windows.clone(),
            system.join("Wbem"),
            powershell.clone(),
            system.join("OpenSSH"),
        ])
        .map_err(|e| format!("search path: {e}"))?;
        let arch = if cfg!(target_arch = "aarch64") {
            "ARM64"
        } else {
            "AMD64"
        };
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        let tmp = dir.join("tmp");
        let mut env: Vec<(OsString, OsString)> = vec![
            ("SystemRoot".into(), windows.clone().into()),
            ("windir".into(), windows.into()),
            ("SystemDrive".into(), drive),
            ("ComSpec".into(), system.join("cmd.exe").into()),
            ("Path".into(), path),
            ("PATHEXT".into(), ".COM;.EXE;.BAT;.CMD".into()),
            ("PSModulePath".into(), powershell.join("Modules").into()),
            ("COMPUTERNAME".into(), computer),
            ("OS".into(), "Windows_NT".into()),
            ("PROCESSOR_ARCHITECTURE".into(), arch.into()),
            ("NUMBER_OF_PROCESSORS".into(), cpus.to_string().into()),
            ("TEMP".into(), tmp.clone().into()),
            ("TMP".into(), tmp.into()),
            ("RMM_WORK_DIR".into(), dir.join("work").into()),
        ];
        for (name, id) in [
            ("ProgramData", &FOLDERID_ProgramData),
            ("ProgramFiles", &FOLDERID_ProgramFiles),
            ("ProgramFiles(x86)", &FOLDERID_ProgramFilesX86),
            ("CommonProgramFiles", &FOLDERID_ProgramFilesCommon),
            ("USERPROFILE", &FOLDERID_Profile),
            ("APPDATA", &FOLDERID_RoamingAppData),
            ("LOCALAPPDATA", &FOLDERID_LocalAppData),
        ] {
            if let Some(v) = known_folder(id) {
                env.push((name.into(), v));
            }
        }
        Ok(env)
    }

    /// Output as text: UTF-8 when it is, otherwise the console code page,
    /// which PowerShell 5.1 and most Windows programs write.
    fn decode(o: &Output) -> String {
        let mut bytes = o.tail.as_slice();
        if o.dropped > 0 {
            // The cut may fall inside a UTF-8 character.
            let part = bytes.iter().take(3).take_while(|b| **b & 0xC0 == 0x80);
            let skip = part.count();
            if std::str::from_utf8(&bytes[skip..]).is_ok() {
                bytes = &bytes[skip..];
            }
        }
        if let Ok(s) = std::str::from_utf8(bytes) {
            return s.to_owned();
        }
        let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
        // One UTF-16 unit per byte is always enough for a code page.
        let mut wide = vec![0u16; bytes.len()];
        // SAFETY: both buffers are valid for their lengths during the call.
        let n = unsafe { MultiByteToWideChar(CP_OEMCP, flags, bytes, Some(&mut wide)) };
        let n = usize::try_from(n).unwrap_or(0).min(wide.len());
        String::from_utf16_lossy(&wide[..n])
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::*;

    /// The first cmdlet can take a minute while PowerShell examines every
    /// installed module.
    const SLOW: u64 = 300;
    const STOP: &str = "$ErrorActionPreference = 'Stop'\n";

    struct Private(PathBuf);

    impl Private {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("rmm-script-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            create_private_dir(&dir).expect("private folder");
            Self(dir)
        }

        fn run(&self, script: &str, vars: &[(&str, &str)], secs: u64) -> ScriptEnd {
            let vars: Vec<(String, String)> = vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            scripts()
                .run(&ScriptRun {
                    dir: &self.0,
                    script: &format!("{STOP}{script}"),
                    vars: &vars,
                    timeout: Duration::from_secs(secs),
                })
                .expect("run")
        }
    }

    impl Drop for Private {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn exit_codes_and_errors() {
        let d = Private::new("codes");
        assert_eq!(d.run("Write-Output ok", &[], SLOW).code, Some(0));
        assert_eq!(d.run("exit 5", &[], SLOW).code, Some(5));
        // The first line makes a failed command end the script.
        let r = d.run(
            "Write-Output before\nStop-Service rmm-no-such-service\nWrite-Output after",
            &[],
            SLOW,
        );
        assert_eq!(r.code, Some(1), "{r:?}");
        assert!(
            r.stdout.contains("before") && !r.stdout.contains("after"),
            "{r:?}"
        );
        assert!(r.stderr.contains("rmm-no-such-service"), "{r:?}");
        // So does a script that does not parse.
        let r = d.run("if (", &[], SLOW);
        assert!(r.code.is_some_and(|c| c != 0), "{r:?}");
    }

    #[test]
    fn parameters_are_data_and_text_survives() {
        let d = Private::new("text");
        let hard = r#""; Remove-Item x; $(exit 9) 'é"#;
        let r = d.run(
            "Write-Output \"[$env:RMM_PARAM_A][ü]\"",
            &[("RMM_PARAM_A", hard)],
            SLOW,
        );
        assert_eq!(r.code, Some(0), "{r:?}");
        assert_eq!(r.stdout.trim_end(), format!("[{hard}][ü]"));
    }

    #[test]
    fn work_folder_lasts_for_the_run() {
        let d = Private::new("work");
        d.run(
            "Set-Content (Join-Path $env:RMM_WORK_DIR s) kept",
            &[],
            SLOW,
        );
        let r = d.run("Get-Content (Join-Path $env:RMM_WORK_DIR s)", &[], SLOW);
        assert_eq!(r.stdout.trim(), "kept");
        assert!(create_private_dir(&d.0).is_err(), "must be new");
    }

    #[test]
    fn environment_is_exactly_the_documented_one() {
        let d = Private::new("env");
        let r = d.run(
            "Get-ChildItem env: | ForEach-Object { $_.Name }\nWrite-Output \"modules=$env:PSModulePath\"",
            &[("RMM_PARAM_A", "1")],
            SLOW,
        );
        let (names, modules) = r.stdout.split_once("modules=").expect("both parts");
        let got: BTreeSet<String> = names.lines().map(|l| l.trim().to_lowercase()).collect();
        let mut want: BTreeSet<String> = native::environment(&d.0)
            .expect("environment")
            .into_iter()
            .map(|(k, _)| k.to_string_lossy().to_lowercase())
            .collect();
        want.insert("rmm_param_a".into());
        // PowerShell sets this one itself.
        want.insert("psexecutionpolicypreference".into());
        assert_eq!(got, want);
        // PowerShell itself adds the machine's module folder and, where the
        // account has a Documents folder, the account's own. Nothing else.
        let modules = modules.trim().to_lowercase();
        let modules: Vec<&str> = modules.split(';').collect();
        let [own @ .., machine, system] = &modules[..] else {
            panic!("module folders: {modules:?}");
        };
        assert!(system.ends_with(r"\system32\windowspowershell\v1.0\modules"));
        assert!(machine.ends_with(r"\program files\windowspowershell\modules"));
        assert!(
            own.is_empty()
                || matches!(own, [o] if o.ends_with(r"\documents\windowspowershell\modules")),
            "{modules:?}"
        );
    }

    /// No folder an ordinary user can write to: neither the device's own
    /// `Path` nor the shared temp folder.
    #[test]
    fn search_path_and_temp_folder_are_private() {
        let d = Private::new("path");
        let r = d.run(
            "Write-Output $env:Path $env:TEMP $env:TMP $env:SystemRoot",
            &[],
            SLOW,
        );
        assert_eq!(r.code, Some(0), "{r:?}");
        let lines: Vec<&str> = r.stdout.lines().map(str::trim).collect();
        let [path, temp, tmp, windows] = lines[..] else {
            panic!("four lines: {r:?}");
        };
        let inside = format!("{}\\", windows.to_lowercase());
        for dir in path.split(';').map(str::to_lowercase) {
            assert!(format!("{dir}\\").starts_with(&inside), "{dir}");
            assert!(!dir.contains("temp"), "{dir}");
        }
        let own = d.0.join("tmp").to_string_lossy().to_lowercase();
        assert_eq!(temp.to_lowercase(), own);
        assert_eq!(tmp.to_lowercase(), own);
    }

    #[test]
    fn a_time_limit_ends_the_script() {
        let d = Private::new("late");
        let r = d.run(
            "[Console]::WriteLine('begun')\n[Threading.Thread]::Sleep(600000)",
            &[],
            30,
        );
        assert_eq!((r.code, r.timed_out), (None, true));
        assert!(r.stdout.contains("begun"), "{r:?}");
    }

    #[test]
    fn a_time_limit_ends_the_children_too() {
        let d = Private::new("children");
        let r = d.run(
            // No cmdlets: loading them could take longer than the limit.
            "$p = [Diagnostics.Process]::Start(\"$env:SystemRoot\\System32\\ping.exe\", '-n 900 127.0.0.1')\n\
             [IO.File]::WriteAllText(\"$env:RMM_WORK_DIR\\id\", $p.Id)\n\
             [Threading.Thread]::Sleep(600000)",
            &[],
            30,
        );
        assert!(r.timed_out, "{r:?}");
        let r = d.run(
            "$id = Get-Content (Join-Path $env:RMM_WORK_DIR id)\n\
             if (Get-Process -Id $id -ErrorAction SilentlyContinue) { exit 7 }",
            &[],
            SLOW,
        );
        assert_eq!(r.code, Some(0), "the child was still running: {r:?}");
    }

    #[test]
    fn only_system_and_the_agent_can_open_the_folder() {
        let d = Private::new("acl");
        let r = d.run(
            "$me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value\n\
             $acl = Get-Acl (Split-Path $env:RMM_WORK_DIR)\n\
             if (-not $acl.AreAccessRulesProtected) { exit 8 }\n\
             $all = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])\n\
             $all | Where-Object { $_.IdentityReference.Value -notin 'S-1-5-18', $me } | \
             ForEach-Object { Write-Output $_.IdentityReference.Value; exit 9 }",
            &[],
            SLOW,
        );
        assert_eq!(r.code, Some(0), "{r:?}");
    }

    /// Whether redirecting a program's error output ends a script under
    /// `Stop`; the signing runbook tells authors.
    #[test]
    fn redirected_error_output_ends_the_script() {
        let d = Private::new("redirect");
        let r = d.run(
            "cmd /c 'echo note 1>&2' 2>&1 | Out-Null\nWrite-Output after",
            &[],
            SLOW,
        );
        assert_eq!(r.code, Some(1), "{r:?}");
    }
}
