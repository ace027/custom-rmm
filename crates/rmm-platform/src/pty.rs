//! Pseudo-terminal shells (ConPTY on Windows, `openpty` on unix).
//!
//! Only allowlisted shells are spawned and never with caller-supplied
//! arguments.

use std::io::{Read, Write};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::PlatformError;

/// A running shell attached to a pseudo-terminal.
pub trait Pty: Send {
    /// A reader of the terminal output; each call returns a fresh clone.
    fn reader(&mut self) -> Box<dyn Read + Send>;
    /// The writer of terminal input. The same underlying writer is returned
    /// by every call.
    fn writer(&mut self) -> Box<dyn Write + Send>;
    /// Resize the terminal.
    fn resize(&self, cols: u16, rows: u16) -> Result<(), PlatformError>;
    /// Kill the shell.
    fn kill(&mut self) -> Result<(), PlatformError>;
    /// The exit code if the shell has exited.
    fn try_wait(&mut self) -> Result<Option<i32>, PlatformError>;
}

/// Shells that may be started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    /// `cmd.exe` (Windows).
    Cmd,
    /// Windows PowerShell (Windows).
    PowerShell,
    /// `/bin/sh` (unix).
    Sh,
    /// The live management tools: no terminal, see `rmm_agent_core::tools`.
    Tools,
}

/// The account a shell runs as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunAs {
    /// The account of the calling process (SYSTEM for the installed service).
    System,
    /// The user signed in at the console (Windows only).
    User,
}

impl ShellKind {
    /// Parse a shell name; only names valid on this platform are accepted.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "cmd" if cfg!(windows) => Some(Self::Cmd),
            "powershell" if cfg!(windows) => Some(Self::PowerShell),
            "sh" if cfg!(unix) => Some(Self::Sh),
            rmm_proto::tools::SHELL_NAME if crate::manage::available() => Some(Self::Tools),
            _ => None,
        }
    }
}

fn os(what: &str, e: impl std::fmt::Display) -> PlatformError {
    PlatformError::Os(format!("{what}: {e}"))
}

fn system_root() -> String {
    std::env::var("SystemRoot")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| r"C:\Windows".to_string())
}

fn command(kind: ShellKind) -> Result<CommandBuilder, PlatformError> {
    match kind {
        ShellKind::Cmd if cfg!(windows) => Ok(CommandBuilder::new(format!(
            r"{}\System32\cmd.exe",
            system_root()
        ))),
        ShellKind::PowerShell if cfg!(windows) => {
            let mut c = CommandBuilder::new(format!(
                r"{}\System32\WindowsPowerShell\v1.0\powershell.exe",
                system_root()
            ));
            c.arg("-NoLogo");
            Ok(c)
        }
        ShellKind::Sh if cfg!(unix) => Ok(CommandBuilder::new("/bin/sh")),
        _ => Err(PlatformError::Unsupported(format!(
            "shell {kind:?} is not available on this platform"
        ))),
    }
}

struct NativePty {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    writer: Option<std::sync::Arc<std::sync::Mutex<Box<dyn Write + Send>>>>,
}

impl std::fmt::Debug for NativePty {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NativePty")
    }
}

struct SharedWriter(std::sync::Arc<std::sync::Mutex<Box<dyn Write + Send>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .flush()
    }
}

impl Pty for NativePty {
    fn reader(&mut self) -> Box<dyn Read + Send> {
        match self.master.try_clone_reader() {
            Ok(r) => r,
            Err(_) => Box::new(std::io::empty()),
        }
    }

    fn writer(&mut self) -> Box<dyn Write + Send> {
        if self.writer.is_none() {
            let w: Box<dyn Write + Send> = match self.master.take_writer() {
                Ok(w) => w,
                Err(_) => Box::new(std::io::sink()),
            };
            self.writer = Some(std::sync::Arc::new(std::sync::Mutex::new(w)));
        }
        match &self.writer {
            Some(w) => Box::new(SharedWriter(w.clone())),
            None => Box::new(std::io::sink()),
        }
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), PlatformError> {
        self.master
            .resize(size(cols, rows))
            .map_err(|e| os("resize pty", e))
    }

    fn kill(&mut self) -> Result<(), PlatformError> {
        self.child.kill().map_err(|e| os("kill shell", e))
    }

    fn try_wait(&mut self) -> Result<Option<i32>, PlatformError> {
        let status = self.child.try_wait().map_err(|e| os("wait for shell", e))?;
        Ok(status.map(|s| i32::try_from(s.exit_code()).unwrap_or(i32::MAX)))
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Start an allowlisted shell in a new pseudo-terminal. [`RunAs::User`] fails
/// with [`PlatformError::NoUserSession`] when nobody is signed in at the
/// console, and with [`PlatformError::Unsupported`] outside Windows.
pub fn spawn_shell(
    kind: ShellKind,
    run_as: RunAs,
    cols: u16,
    rows: u16,
) -> Result<Box<dyn Pty>, PlatformError> {
    let cmd = command(kind)?;
    if run_as == RunAs::User {
        #[cfg(windows)]
        return user::spawn(cmd.get_argv(), cols, rows);
        #[cfg(not(windows))]
        return Err(PlatformError::Unsupported(
            "a shell as the signed-in user needs Windows".into(),
        ));
    }
    let pair = native_pty_system()
        .openpty(size(cols, rows))
        .map_err(|e| os("open pty", e))?;
    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| os("spawn shell", e))?;
    drop(pair.slave);
    Ok(Box::new(NativePty {
        master: pair.master,
        child,
        writer: None,
    }))
}

/// Shells as the user signed in at the console. portable-pty can only start a
/// process as the caller, so this creates the pseudo-console itself.
#[cfg(windows)]
mod user {
    use std::ffi::{OsStr, OsString, c_void};
    use std::io::{PipeReader, PipeWriter, Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use ::windows::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use ::windows::Win32::System::Console::{
        COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
    };
    use ::windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use ::windows::Win32::System::RemoteDesktop::{
        WTSGetActiveConsoleSessionId, WTSQueryUserToken,
    };
    use ::windows::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, TerminateProcess,
        UpdateProcThreadAttribute, WaitForSingleObject,
    };
    use ::windows::Win32::UI::Shell::GetUserProfileDirectoryW;
    use ::windows::core::{Error, PCWSTR, PWSTR};

    use super::{Pty, os};
    use crate::PlatformError;

    /// The flags portable-pty passes (inherit cursor, resize quirk, win32
    /// input mode), so both kinds of shell behave the same in the browser.
    const CONPTY_FLAGS: u32 = 0x1 | 0x2 | 0x4;

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    fn handle(h: &impl AsRawHandle) -> HANDLE {
        HANDLE(h.as_raw_handle())
    }

    fn coord(cols: u16, rows: u16) -> COORD {
        let clamp = |n| i16::try_from(n).unwrap_or(i16::MAX);
        COORD {
            X: clamp(cols),
            Y: clamp(rows),
        }
    }

    /// Primary token of the user signed in at the console.
    fn console_user_token() -> Result<OwnedHandle, PlatformError> {
        // SAFETY: takes no arguments and only reads the session id.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if session == u32::MAX {
            return Err(PlatformError::NoUserSession("no console session".into()));
        }
        let mut token = HANDLE::default();
        // SAFETY: `token` is a valid out pointer.
        unsafe { WTSQueryUserToken(session, &mut token) }.map_err(|e| {
            PlatformError::NoUserSession(format!("query user token of session {session}: {e}"))
        })?;
        // SAFETY: the call succeeded, so `token` is an open handle we own.
        Ok(unsafe { OwnedHandle::from_raw_handle(token.0) })
    }

    /// NUL-terminated profile directory of the token's user.
    fn profile_dir(token: &OwnedHandle) -> Result<Vec<u16>, PlatformError> {
        let mut len = 0u32;
        // SAFETY: a null buffer asks for the required size in `len`; the call
        // fails with ERROR_INSUFFICIENT_BUFFER, which is expected here.
        let _ = unsafe { GetUserProfileDirectoryW(handle(token), None, &mut len) };
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` provides `len` writable UTF-16 units.
        unsafe { GetUserProfileDirectoryW(handle(token), Some(PWSTR(buf.as_mut_ptr())), &mut len) }
            .map_err(|e| os("find user profile", e))?;
        Ok(buf)
    }

    /// The user's own environment; nothing of the agent's is inherited.
    struct EnvBlock(*mut c_void);

    impl EnvBlock {
        fn new(token: &OwnedHandle) -> Result<Self, PlatformError> {
            let mut block = std::ptr::null_mut();
            // SAFETY: `block` is a valid out pointer and the token is open.
            unsafe { CreateEnvironmentBlock(&mut block, Some(handle(token)), false) }
                .map_err(|e| os("create user environment", e))?;
            Ok(Self(block))
        }
    }

    impl Drop for EnvBlock {
        fn drop(&mut self) {
            // SAFETY: created by CreateEnvironmentBlock, destroyed once, here.
            let _ = unsafe { DestroyEnvironmentBlock(self.0) };
        }
    }

    /// A process attribute list holding one pseudo-console.
    struct AttrList(Vec<usize>);

    impl AttrList {
        fn new(con: &Console) -> Result<Self, PlatformError> {
            let mut bytes = 0usize;
            // SAFETY: a null list asks for the required size in `bytes`; the
            // call fails with ERROR_INSUFFICIENT_BUFFER, which is expected.
            let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut bytes) };
            // usize elements keep the list pointer-aligned.
            let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(buf.as_mut_ptr().cast());
            // SAFETY: `buf` provides at least `bytes` writable bytes.
            unsafe { InitializeProcThreadAttributeList(Some(list), 1, None, &mut bytes) }
                .map_err(|e| os("create process attributes", e))?;
            let mut attrs = Self(buf);
            // SAFETY: the list is initialized with room for one attribute; for
            // this attribute the value is the pseudo-console handle itself.
            unsafe {
                UpdateProcThreadAttribute(
                    attrs.as_list(),
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    Some(con.0.0 as *const c_void),
                    size_of::<HPCON>(),
                    None,
                    None,
                )
            }
            .map_err(|e| os("attach pseudo-console", e))?;
            Ok(attrs)
        }

        fn as_list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            LPPROC_THREAD_ATTRIBUTE_LIST(self.0.as_mut_ptr().cast())
        }
    }

    impl Drop for AttrList {
        fn drop(&mut self) {
            // SAFETY: the list was initialized in `new` and is deleted once.
            unsafe { DeleteProcThreadAttributeList(self.as_list()) };
        }
    }

    struct Console(HPCON);

    impl Drop for Console {
        fn drop(&mut self) {
            // SAFETY: created by CreatePseudoConsole, closed once, here.
            unsafe { ClosePseudoConsole(self.0) };
        }
    }

    /// Fields drop in order: the pipes go first, because closing the console
    /// can wait for its output to be read.
    struct Terminal {
        output: PipeReader,
        input: PipeWriter,
        con: Console,
    }

    impl Terminal {
        fn new(cols: u16, rows: u16) -> Result<Self, PlatformError> {
            let (con_in, input) = std::io::pipe().map_err(|e| os("open pty", e))?;
            let (output, con_out) = std::io::pipe().map_err(|e| os("open pty", e))?;
            // SAFETY: both pipe ends are open; the console duplicates them, so
            // ours may close when this function returns.
            let con = unsafe {
                CreatePseudoConsole(
                    coord(cols, rows),
                    handle(&con_in),
                    handle(&con_out),
                    CONPTY_FLAGS,
                )
            }
            .map_err(|e| os("open pty", e))?;
            Ok(Self {
                output,
                input,
                con: Console(con),
            })
        }
    }

    struct UserPty {
        term: Terminal,
        process: OwnedHandle,
    }

    /// Start `argv` (from the shell allowlist) as the console user, in their
    /// profile directory and with their environment.
    pub(super) fn spawn(
        argv: &[OsString],
        cols: u16,
        rows: u16,
    ) -> Result<Box<dyn Pty>, PlatformError> {
        let (exe, args) = argv
            .split_first()
            .ok_or_else(|| os("spawn shell", "empty command"))?;
        let token = console_user_token()?;
        let env = EnvBlock::new(&token)?;
        let cwd = profile_dir(&token)?;
        let term = Terminal::new(cols, rows)?;
        let mut attrs = AttrList::new(&term.con)?;

        // The allowlist's fixed arguments need no quoting.
        let mut line = OsString::from("\"");
        line.push(exe);
        line.push("\"");
        for a in args {
            line.push(" ");
            line.push(a);
        }
        let mut line = wide(&line);
        let exe = wide(exe);
        // The interactive desktop of the token's session, not the service's.
        let mut desktop = wide(OsStr::new(r"winsta0\default"));

        let si = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                // Invalid standard handles, as in portable-pty: the shell must
                // use the console, never handles redirected by the agent.
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: INVALID_HANDLE_VALUE,
                hStdOutput: INVALID_HANDLE_VALUE,
                hStdError: INVALID_HANDLE_VALUE,
                ..Default::default()
            },
            lpAttributeList: attrs.as_list(),
        };
        let mut pi = PROCESS_INFORMATION::default();
        // SAFETY: every string is NUL-terminated and, like the environment
        // block, attribute list and token, outlives the call; `line` is
        // writable; `si` is a STARTUPINFOEXW as the flag and `cb` say.
        unsafe {
            CreateProcessAsUserW(
                Some(handle(&token)),
                PCWSTR(exe.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                Some(env.0),
                PCWSTR(cwd.as_ptr()),
                (&raw const si).cast::<STARTUPINFOW>(),
                &mut pi,
            )
        }
        .map_err(|e| os("spawn shell as user", e))?;
        // SAFETY: the call succeeded, so both are open handles we own.
        let (process, _thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(pi.hProcess.0),
                OwnedHandle::from_raw_handle(pi.hThread.0),
            )
        };
        Ok(Box::new(UserPty { term, process }))
    }

    impl Pty for UserPty {
        fn reader(&mut self) -> Box<dyn Read + Send> {
            match self.term.output.try_clone() {
                Ok(r) => Box::new(r),
                Err(_) => Box::new(std::io::empty()),
            }
        }

        fn writer(&mut self) -> Box<dyn Write + Send> {
            match self.term.input.try_clone() {
                Ok(w) => Box::new(w),
                Err(_) => Box::new(std::io::sink()),
            }
        }

        fn resize(&self, cols: u16, rows: u16) -> Result<(), PlatformError> {
            // SAFETY: the console is open until `self` is dropped.
            unsafe { ResizePseudoConsole(self.term.con.0, coord(cols, rows)) }
                .map_err(|e| os("resize pty", e))
        }

        fn kill(&mut self) -> Result<(), PlatformError> {
            // SAFETY: the process handle is open until `self` is dropped.
            unsafe { TerminateProcess(handle(&self.process), 1) }.map_err(|e| os("kill shell", e))
        }

        fn try_wait(&mut self) -> Result<Option<i32>, PlatformError> {
            // SAFETY: the process handle is open; a zero timeout only polls.
            match unsafe { WaitForSingleObject(handle(&self.process), 0) } {
                WAIT_TIMEOUT => return Ok(None),
                WAIT_OBJECT_0 => {}
                _ => return Err(os("wait for shell", Error::from_thread())),
            }
            let mut code = 0u32;
            // SAFETY: the process handle is open and `code` a valid out pointer.
            unsafe { GetExitCodeProcess(handle(&self.process), &mut code) }
                .map_err(|e| os("wait for shell", e))?;
            Ok(Some(i32::try_from(code).unwrap_or(i32::MAX)))
        }
    }
}
