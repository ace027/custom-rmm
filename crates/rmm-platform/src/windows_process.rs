//! A program in a job object, started without any handle of the agent's but
//! its own input and output.
//!
//! The standard library starts programs with every inheritable handle of the
//! process, so this calls `CreateProcessW` itself.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};

use ::windows::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use ::windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use ::windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, STARTUPINFOW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};
use ::windows::core::{Error, PCWSTR, PWSTR};

use crate::process::{Children, Spec, Started};
use crate::windows::OwnedHandle;

/// Exit code of a program whose process tree was ended.
pub(crate) const KILLED: u32 = 1;

/// The program and all its descendants.
pub(crate) struct Tree {
    job: OwnedHandle,
    process: OwnedHandle,
    thread: OwnedHandle,
}

impl Tree {
    /// Start suspended and assign to a job, so that nothing the program
    /// starts can be outside of it. The job does not allow breaking away.
    pub(crate) fn spawn(spec: &Spec<'_>) -> Result<Started, String> {
        // Only real programs: a batch file would go through cmd.exe, which
        // reads its arguments by other rules.
        if !spec
            .program
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err("the program must be an .exe file".into());
        }
        // SAFETY: no attributes and no name; the handle is owned.
        let job = OwnedHandle(
            unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(|e| format!("job: {e}"))?,
        );
        if spec.children == Children::End {
            // The job closes with the agent, even in a crash, and then ends
            // the program: nobody is left to supervise or report it.
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the job is open, and pointer and size describe `limits`.
            unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )
            }
            .map_err(|e| format!("job: {e}"))?;
        }
        let pipe = || std::io::pipe().map_err(|e| format!("output: {e}"));
        let stdin = std::fs::File::open("NUL").map_err(|e| format!("input: {e}"))?;
        let ((stdout, out), (stderr, err)) = (pipe()?, pipe()?);
        let std_handles = [
            HANDLE(stdin.as_raw_handle()),
            HANDLE(out.as_raw_handle()),
            HANDLE(err.as_raw_handle()),
        ];
        let (process, thread) = create(spec, &std_handles)?;
        // The program holds the only write ends now, so they close with it.
        drop((stdin, out, err));
        let tree = Self {
            job,
            process,
            thread,
        };
        // SAFETY: both handles are open.
        if let Err(e) = unsafe { AssignProcessToJobObject(tree.job.0, tree.process.0) } {
            // SAFETY: the handle is open; the program has not run yet.
            let _ = unsafe { TerminateProcess(tree.process.0, KILLED) };
            return Err(format!("job: {e}"));
        }
        Ok(Started {
            tree,
            stdout,
            stderr,
        })
    }

    /// Let the suspended program run.
    pub(crate) fn release(&self) -> Result<(), String> {
        // SAFETY: the handle of the program's first thread is open.
        if unsafe { ResumeThread(self.thread.0) } == u32::MAX {
            return Err(format!("resume: {}", Error::from_thread()));
        }
        Ok(())
    }

    /// Wait up to `limit` for the program to end; its exit code if it did.
    pub(crate) fn wait(&mut self, limit: Duration) -> Result<Option<Option<i32>>, String> {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            // Rounded up, so that this does not spin in the last millisecond.
            let ms = u32::try_from(left.as_micros().div_ceil(1000)).unwrap_or(u32::MAX - 1);
            // SAFETY: the handle is open.
            let waited = unsafe { WaitForSingleObject(self.process.0, ms.min(u32::MAX - 1)) };
            if waited == WAIT_OBJECT_0 {
                let mut code = 0;
                // SAFETY: the handle is open and `code` a valid out pointer.
                unsafe { GetExitCodeProcess(self.process.0, &mut code) }
                    .map_err(|e| format!("exit code: {e}"))?;
                return Ok(Some(Some(code as i32)));
            }
            if waited != WAIT_TIMEOUT {
                return Err(format!("wait: {}", Error::from_thread()));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
        }
    }

    /// End everything in the job.
    pub(crate) fn end(&self) {
        // SAFETY: the job handle is open.
        let _ = unsafe { TerminateJobObject(self.job.0, KILLED) };
    }
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Create the process, suspended; its process and first thread.
fn create(spec: &Spec<'_>, std: &[HANDLE; 3]) -> Result<(OwnedHandle, OwnedHandle), String> {
    for h in std {
        // SAFETY: the caller keeps the handles open during the call.
        unsafe { SetHandleInformation(*h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
            .map_err(|e| format!("start: {e}"))?;
    }
    let mut attrs = Attributes::handles(std).map_err(|e| format!("start: {e}"))?;
    let program = wide(spec.program.as_os_str());
    let mut line = command_line(spec.program.as_os_str(), spec.args);
    let env = environment(spec.env);
    let dir = wide(spec.dir.as_os_str());
    let si = STARTUPINFOEXW {
        StartupInfo: STARTUPINFOW {
            cb: size_of::<STARTUPINFOEXW>() as u32,
            dwFlags: STARTF_USESTDHANDLES,
            hStdInput: std[0],
            hStdOutput: std[1],
            hStdError: std[2],
            ..Default::default()
        },
        lpAttributeList: attrs.as_list(),
    };
    let mut pi = PROCESS_INFORMATION::default();
    // SAFETY: every string and the environment end as the call expects and,
    // like the attribute list and the handles in it, outlive the call; `line`
    // is writable; `si` is a STARTUPINFOEXW as the flag and `cb` say.
    unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            true,
            CREATE_NO_WINDOW
                | CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT,
            Some(env.as_ptr().cast()),
            PCWSTR(dir.as_ptr()),
            (&raw const si).cast::<STARTUPINFOW>(),
            &mut pi,
        )
    }
    .map_err(|e| format!("start: {e}"))?;
    Ok((OwnedHandle(pi.hProcess), OwnedHandle(pi.hThread)))
}

/// A process attribute list naming the only handles that are inherited.
struct Attributes<'a> {
    list: Vec<usize>,
    _handles: &'a [HANDLE; 3],
}

impl<'a> Attributes<'a> {
    fn handles(handles: &'a [HANDLE; 3]) -> ::windows::core::Result<Self> {
        let mut bytes = 0usize;
        // SAFETY: no list asks for the required size in `bytes`; the call
        // fails with ERROR_INSUFFICIENT_BUFFER, which is expected.
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut bytes) };
        // usize elements keep the list pointer-aligned.
        let mut list = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let raw = LPPROC_THREAD_ATTRIBUTE_LIST(list.as_mut_ptr().cast());
        // SAFETY: `list` provides at least `bytes` writable bytes.
        unsafe { InitializeProcThreadAttributeList(Some(raw), 1, None, &mut bytes) }?;
        let mut attrs = Self {
            list,
            _handles: handles,
        };
        // SAFETY: the list has room for one attribute, and the handles it
        // points to stay borrowed for as long as it exists.
        unsafe {
            UpdateProcThreadAttribute(
                attrs.as_list(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(handles.as_ptr().cast::<c_void>()),
                size_of_val(handles),
                None,
                None,
            )
        }?;
        Ok(attrs)
    }

    fn as_list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.list.as_mut_ptr().cast())
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // SAFETY: the list was initialized in `handles` and is deleted once.
        unsafe { DeleteProcThreadAttributeList(self.as_list()) };
    }
}

/// The command line that `CommandLineToArgvW` and the C runtime split back
/// into exactly these arguments.
fn command_line(program: &OsStr, args: &[&OsStr]) -> Vec<u16> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    // A path holds no quotes, and backslashes in the first part are literal.
    let mut line = vec![QUOTE];
    line.extend(program.encode_wide());
    line.push(QUOTE);
    for arg in args {
        line.extend([u16::from(b' '), QUOTE]);
        let mut slashes = 0;
        for c in arg.encode_wide() {
            if c == QUOTE {
                // Double the backslashes before a quote, and escape it.
                line.extend(std::iter::repeat_n(SLASH, slashes + 1));
            }
            slashes = if c == SLASH { slashes + 1 } else { 0 };
            line.push(c);
        }
        line.extend(std::iter::repeat_n(SLASH, slashes));
        line.push(QUOTE);
    }
    line.push(0);
    line
}

/// The environment block: `name=value` pairs sorted by name, each ending in
/// NUL, and one more NUL. Names differ without regard to case; the last wins.
fn environment(env: &[(OsString, OsString)]) -> Vec<u16> {
    let sorted: BTreeMap<OsString, _> = env
        .iter()
        .map(|(k, v)| (k.to_ascii_uppercase(), (k, v)))
        .collect();
    let mut block = Vec::new();
    for (k, v) in sorted.into_values() {
        block.extend(k.encode_wide());
        block.push(u16::from(b'='));
        block.extend(wide(v));
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn a_program_ends_with_its_job_unless_children_are_left() {
        let system = std::env::var_os("SystemRoot").expect("SystemRoot");
        let ping = Path::new(&system).join(r"System32\ping.exe");
        for (children, ends) in [(Children::End, true), (Children::Leave, false)] {
            let args = ["-n", "60", "127.0.0.1"].map(OsStr::new);
            let Tree {
                job,
                process,
                thread,
            } = {
                let started = Tree::spawn(&Spec {
                    program: &ping,
                    args: &args,
                    env: &crate::process::base_env(),
                    dir: &std::env::temp_dir(),
                    timeout: Duration::from_secs(60),
                    keep: 1,
                    children,
                })
                .expect("start");
                started.tree.release().expect("resume");
                // Reading until the program ends would hide what the job does.
                std::mem::forget((started.stdout, started.stderr));
                started.tree
            };
            // As when the agent crashes: the handle closes, nothing else.
            drop((job, thread));
            // SAFETY: the handle is open.
            let waited = unsafe { WaitForSingleObject(process.0, 3000) };
            assert_eq!(waited == WAIT_OBJECT_0, ends, "{children:?}");
            // SAFETY: as above; it may have ended already.
            let _ = unsafe { TerminateProcess(process.0, KILLED) };
        }
    }
}
