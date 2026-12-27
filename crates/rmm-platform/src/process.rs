//! Running a program under control: no window, no input, a chosen
//! environment, bounded output, a time limit that also ends the program's
//! children.
//!
//! On Windows the program is created suspended and put in a job object before
//! it runs its first instruction, so no child can escape the job, and it gets
//! none of the agent's handles. On Unix it gets its own process group.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io::{PipeReader, Read};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(unix)]
use crate::process_unix::Tree;
#[cfg(target_os = "windows")]
use crate::windows_process::Tree;

/// How long an ended program may take to disappear.
const GONE: Duration = Duration::from_secs(10);
/// How long to wait for output after the program ended. Only a child that
/// outlives it can hold the pipes open longer.
const DRAIN: Duration = Duration::from_secs(2);

/// What becomes of the program's children when it ends by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Children {
    /// They end with it. On Windows all of them also end if the agent does.
    End,
    /// They keep running: an installer may hand over to a second process.
    Leave,
}

/// How to run a program.
#[derive(Debug, Clone)]
pub struct Spec<'a> {
    /// Full path of the program; on Windows an `.exe` file.
    pub program: &'a Path,
    /// Arguments; each arrives as one argument, whatever it contains.
    pub args: &'a [&'a OsStr],
    /// The whole environment. Nothing is inherited from the agent, whose own
    /// environment can hold settings; see [`base_env`]. If a name appears
    /// twice, the last value counts.
    pub env: &'a [(OsString, OsString)],
    /// Working directory.
    pub dir: &'a Path,
    /// Time limit; the program and its children are ended after it.
    pub timeout: Duration,
    /// Bytes kept of the end of each output stream.
    pub keep: usize,
    /// Children left when the program ends in time.
    pub children: Children,
}

/// The end of an output stream, as the program wrote it: Windows programs often
/// use the console code page, not UTF-8.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// The last bytes.
    pub tail: Vec<u8>,
    /// How many bytes before them were dropped.
    pub dropped: u64,
}

/// How a program ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// Exit code; `None` after a timeout or, on Unix, a signal. Windows codes
    /// have 32 bits: `code as u32` gives the usual unsigned form.
    pub code: Option<i32>,
    /// The time limit was reached.
    pub timed_out: bool,
    /// Standard output.
    pub stdout: Output,
    /// Standard error.
    pub stderr: Output,
}

/// The variables most programs need to work, copied from the agent.
pub fn base_env() -> Vec<(OsString, OsString)> {
    const NAMES: &[&str] = if cfg!(windows) {
        &[
            "ALLUSERSPROFILE",
            "APPDATA",
            "CommonProgramFiles",
            "CommonProgramFiles(x86)",
            "CommonProgramW6432",
            "COMPUTERNAME",
            "ComSpec",
            "LOCALAPPDATA",
            "NUMBER_OF_PROCESSORS",
            "OS",
            "Path",
            "PATHEXT",
            "PROCESSOR_ARCHITECTURE",
            "ProgramData",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "PUBLIC",
            "SystemDrive",
            "SystemRoot",
            "TEMP",
            "TMP",
            "USERDOMAIN",
            "USERNAME",
            "USERPROFILE",
            "windir",
        ]
    } else {
        &["HOME", "LANG", "PATH", "TMPDIR"]
    };
    NAMES
        .iter()
        .filter_map(|n| std::env::var_os(n).map(|v| (OsString::from(n), v)))
        .collect()
}

/// Reads a stream to its end and keeps the last bytes, so a chatty program
/// neither fills memory nor blocks on a full pipe.
struct Collector {
    seen: Arc<Mutex<(VecDeque<u8>, u64)>>,
    thread: JoinHandle<()>,
}

impl Collector {
    fn start(mut from: impl Read + Send + 'static, keep: usize) -> std::io::Result<Self> {
        let seen = Arc::new(Mutex::new((VecDeque::new(), 0)));
        let shared = Arc::clone(&seen);
        let thread = std::thread::Builder::new()
            .name("process-output".into())
            .spawn(move || {
                let mut buf = [0; 8192];
                loop {
                    let n = match from.read(&mut buf) {
                        Ok(0) => return,
                        Ok(n) => n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return,
                    };
                    let mut s = shared.lock().unwrap_or_else(PoisonError::into_inner);
                    s.0.extend(&buf[..n]);
                    let extra = s.0.len().saturating_sub(keep);
                    s.0.drain(..extra);
                    s.1 += extra as u64;
                }
            })?;
        Ok(Self { seen, thread })
    }

    /// What arrived by `deadline`, or all of it if the stream ends earlier.
    fn finish(self, deadline: Instant) -> Output {
        while !self.thread.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut s = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        Output {
            tail: std::mem::take(&mut s.0).into(),
            dropped: s.1,
        }
    }
}

/// A program that was started but, on Windows, does not run yet.
pub(crate) struct Started {
    pub(crate) tree: Tree,
    pub(crate) stdout: PipeReader,
    pub(crate) stderr: PipeReader,
}

/// Refuse what could smuggle in a second argument or variable: a NUL ends a
/// string early, and `=` in a name sets a different variable.
fn check(spec: &Spec<'_>) -> Result<(), String> {
    let nul = |s: &OsStr| s.as_encoded_bytes().contains(&0);
    if !spec.program.is_absolute() {
        return Err("the program must be given by its full path".into());
    }
    if nul(spec.program.as_os_str()) || nul(spec.dir.as_os_str()) {
        return Err("a path holds a NUL character".into());
    }
    if spec.args.iter().any(|a| nul(a)) {
        return Err("an argument holds a NUL character".into());
    }
    for (name, value) in spec.env {
        if name.is_empty() || name.as_encoded_bytes().contains(&b'=') {
            return Err("a variable name is empty or holds '='".into());
        }
        if nul(name) || nul(value) {
            return Err("a variable holds a NUL character".into());
        }
    }
    Ok(())
}

/// Run a program to its end. An error means that it could not be started; the
/// values given are not repeated in it.
pub fn run(spec: &Spec<'_>) -> Result<Finished, String> {
    check(spec)?;
    let mut started = Tree::spawn(spec)?;
    let out = Collector::start(started.stdout, spec.keep)
        .and_then(|o| Ok((o, Collector::start(started.stderr, spec.keep)?)))
        .map_err(|e| format!("read output: {e}"))
        .and_then(|o| started.tree.release().map(|()| o));
    let (stdout, stderr) = match out {
        Ok(o) => o,
        Err(e) => {
            started.tree.end();
            let _ = started.tree.wait(GONE);
            return Err(e);
        }
    };
    // If the system cannot say whether it still runs, treat it as overdue.
    let ended = started.tree.wait(spec.timeout).unwrap_or(None);
    if ended.is_none() || spec.children == Children::End {
        started.tree.end();
    }
    if ended.is_none() {
        let _ = started.tree.wait(GONE);
    }
    let drained = Instant::now() + DRAIN;
    Ok(Finished {
        code: ended.flatten(),
        timed_out: ended.is_none(),
        stdout: stdout.finish(drained),
        stderr: stderr.finish(drained),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `script` with the system shell. For PowerShell it should use .NET
    /// calls: the first cmdlet that is not built in makes it examine every
    /// installed module, which can take a minute on a CI machine.
    fn shell(
        script: &str,
        env: &[(OsString, OsString)],
        change: impl Fn(&mut Spec<'_>),
    ) -> Finished {
        #[cfg(windows)]
        let (program, flag) = (
            Path::new(&std::env::var_os("SystemRoot").expect("SystemRoot"))
                .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            ["-NoProfile", "-NonInteractive", "-Command"],
        );
        #[cfg(unix)]
        let (program, flag) = (Path::new("/bin/sh").to_owned(), ["-c"]);
        let args: Vec<&OsStr> = flag
            .iter()
            .chain([&script])
            .map(|s| OsStr::new(*s))
            .collect();
        let dir = std::env::temp_dir();
        let mut spec = Spec {
            program: &program,
            args: &args,
            env,
            dir: &dir,
            timeout: Duration::from_secs(60),
            keep: 1024,
            children: Children::End,
        };
        change(&mut spec);
        run(&spec).expect("run")
    }

    fn text(o: &Output) -> String {
        String::from_utf8_lossy(&o.tail).trim().to_owned()
    }

    #[test]
    fn returns_code_and_both_streams() {
        let script = if cfg!(windows) {
            "[Console]::Out.Write('out'); [Console]::Error.Write('err'); exit 7"
        } else {
            "printf out; printf err >&2; exit 7"
        };
        let r = shell(script, &base_env(), |_| {});
        assert_eq!((r.code, r.timed_out), (Some(7), false));
        assert_eq!(
            (text(&r.stdout), text(&r.stderr)),
            ("out".into(), "err".into())
        );
    }

    #[test]
    fn keeps_the_end_of_long_output() {
        let script = if cfg!(windows) {
            "[Console]::Out.Write('x' * 200000 + 'end')"
        } else {
            "head -c 200000 /dev/zero; printf end"
        };
        let r = shell(script, &base_env(), |_| {});
        assert_eq!(r.stdout.tail.len(), 1024);
        assert!(r.stdout.tail.ends_with(b"end"));
        assert_eq!(r.stdout.dropped, 200_003 - 1024);
    }

    #[test]
    fn hands_over_only_the_given_environment() {
        // Cargo sets this one for every test.
        assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
        let mut env = base_env();
        env.push(("RMM_PARAM_X".into(), "a b".into()));
        let script = if cfg!(windows) {
            "[Console]::Out.Write(\"[$env:RMM_PARAM_X][$env:CARGO_MANIFEST_DIR]\")"
        } else {
            "printf '[%s][%s]' \"$RMM_PARAM_X\" \"$CARGO_MANIFEST_DIR\""
        };
        assert_eq!(text(&shell(script, &env, |_| {}).stdout), "[a b][]");
    }

    /// Seconds before the child of [`with_child`] writes, and a shorter time
    /// in which the script has surely started it.
    const CHILD: (u64, u64) = if cfg!(windows) { (15, 10) } else { (3, 2) };

    /// A script that starts a child which writes `mark` after a while, and
    /// then either waits for it or ends.
    fn with_child(mark: &Path, wait: bool) -> String {
        let (mark, secs) = (mark.display(), CHILD.0);
        if cfg!(windows) {
            let wait = if wait { "$p.WaitForExit()" } else { "" };
            format!(
                "$i = [Diagnostics.ProcessStartInfo]::new('powershell.exe', \
                 '-NoProfile -Command \"[Threading.Thread]::Sleep({secs}000); \
                 [IO.File]::WriteAllText(''{mark}'', ''x'')\"'); \
                 $i.UseShellExecute = $false; $p = [Diagnostics.Process]::Start($i); {wait}"
            )
        } else {
            let wait = if wait { "wait" } else { "true" };
            format!("(sleep {secs}; echo x > '{mark}') >/dev/null 2>&1 & {wait}")
        }
    }

    #[test]
    fn a_time_limit_and_a_normal_end_reach_the_children() {
        let mark = |n: &str| {
            let p = std::env::temp_dir().join(format!("rmm-process-{}-{n}", std::process::id()));
            let _ = std::fs::remove_file(&p);
            p
        };
        let (late, ended, left) = (mark("late"), mark("ended"), mark("left"));
        std::thread::scope(|s| {
            s.spawn(|| {
                let r = shell(&with_child(&late, true), &base_env(), |s| {
                    s.timeout = Duration::from_secs(CHILD.1);
                });
                assert_eq!((r.code, r.timed_out), (None, true));
            });
            s.spawn(|| {
                assert_eq!(
                    shell(&with_child(&ended, false), &base_env(), |_| {}).code,
                    Some(0)
                );
            });
            s.spawn(|| {
                let r = shell(&with_child(&left, false), &base_env(), |s| {
                    s.children = Children::Leave;
                });
                assert_eq!(r.code, Some(0));
            });
        });
        let until = Instant::now() + Duration::from_secs(60);
        while !left.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(left.exists(), "a child left behind must finish");
        std::thread::sleep(Duration::from_secs(CHILD.0 / 3));
        assert!(!late.exists() && !ended.exists(), "ended children wrote");
        let _ = std::fs::remove_file(&left);
    }

    #[test]
    fn output_before_a_time_limit_is_kept() {
        let script = if cfg!(windows) {
            "[Console]::Out.Write('begun'); [Threading.Thread]::Sleep(60000)"
        } else {
            "printf begun; sleep 60"
        };
        let limit = Duration::from_secs(if cfg!(windows) { 15 } else { 1 });
        let r = shell(script, &base_env(), |s| s.timeout = limit);
        assert_eq!((r.code, r.timed_out), (None, true));
        assert_eq!(text(&r.stdout), "begun");
    }

    #[test]
    fn a_child_holding_the_output_does_not_hold_up_the_result() {
        let script = if cfg!(windows) {
            // Without a shell, so that it inherits the streams.
            "$i = [Diagnostics.ProcessStartInfo]::new('ping.exe', '-n 120 127.0.0.1'); \
             $i.UseShellExecute = $false; $null = [Diagnostics.Process]::Start($i)"
        } else {
            "sleep 120 & true"
        };
        for children in [Children::End, Children::Leave] {
            let began = Instant::now();
            let r = shell(script, &base_env(), |s| s.children = children);
            assert_eq!(r.code, Some(0));
            assert!(began.elapsed() < Duration::from_secs(90), "{children:?}");
        }
    }

    #[test]
    fn arguments_arrive_unchanged() {
        let hard = [
            "",
            "a b",
            "tab\there",
            r#"say "hi""#,
            r"C:\dir\",
            r"C:\my dir\",
            r#"\\"x\"#,
            "%PATH% & ^ | $x",
            "é✓",
        ];
        #[cfg(unix)]
        let (program, first) = (
            Path::new("/bin/sh").to_owned(),
            vec!["-c", r#"for a; do printf '%s\n' "$a"; done"#, "sh"],
        );
        // This test program prints its own arguments when asked to.
        #[cfg(windows)]
        let (program, first) = (
            std::env::current_exe().expect("test program"),
            vec![
                "--exact",
                "process::tests::print_arguments",
                "--nocapture",
                "--",
            ],
        );
        let args: Vec<&OsStr> = first.iter().chain(&hard).map(|s| OsStr::new(*s)).collect();
        let mut env = base_env();
        env.push(("RMM_PRINT_ARGS".into(), "1".into()));
        let r = run(&Spec {
            program: &program,
            args: &args,
            env: &env,
            dir: &std::env::temp_dir(),
            timeout: Duration::from_secs(60),
            keep: 4096,
            children: Children::End,
        })
        .expect("run");
        let out = String::from_utf8_lossy(&r.stdout.tail).replace("\r\n", "\n");
        let want: String = hard.iter().map(|a| format!("{a}\n")).collect();
        assert!(out.contains(&want), "{out}");
    }

    /// Not a test by itself: see `arguments_arrive_unchanged`.
    #[test]
    fn print_arguments() {
        if std::env::var_os("RMM_PRINT_ARGS").is_some() {
            for a in std::env::args().skip_while(|a| a != "--").skip(1) {
                println!("{a}");
            }
        }
    }

    #[test]
    fn refuses_values_that_would_change_the_command() {
        let program = std::env::temp_dir().join("no-such-program.exe");
        let try_run = |program: &Path, arg: &str, env: &[(&str, &str)]| {
            let env: Vec<(OsString, OsString)> = env
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect();
            run(&Spec {
                program,
                args: &[OsStr::new(arg)],
                env: &env,
                dir: &std::env::temp_dir(),
                timeout: Duration::from_secs(1),
                keep: 1,
                children: Children::End,
            })
            .expect_err("refused")
        };
        assert!(try_run(Path::new("sh"), "", &[]).contains("full path"));
        assert!(try_run(&program, "a\0b", &[]).contains("argument"));
        for (k, v) in [("A=B", "x"), ("", "x"), ("A\0", "x"), ("A", "x\0B=y")] {
            assert!(
                try_run(&program, "", &[(k, v)]).contains("variable"),
                "{k:?}"
            );
        }
        assert!(try_run(&program, "", &[("A", "x=y")]).contains("start"));
        #[cfg(windows)]
        assert!(try_run(&program.with_extension("cmd"), "", &[]).contains(".exe"));
    }

    #[cfg(windows)]
    #[test]
    fn only_its_own_handles_are_inherited() {
        use std::os::windows::io::AsRawHandle;

        use ::windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};

        // With the write end inherited, reading would not end before the
        // program does.
        let (mut reader, writer) = std::io::pipe().expect("pipe");
        // SAFETY: the handle is open.
        unsafe {
            SetHandleInformation(
                HANDLE(writer.as_raw_handle()),
                HANDLE_FLAG_INHERIT.0,
                HANDLE_FLAG_INHERIT,
            )
        }
        .expect("make inheritable");
        std::thread::scope(|s| {
            let program =
                s.spawn(|| shell("[Threading.Thread]::Sleep(20000)", &base_env(), |_| {}));
            std::thread::sleep(Duration::from_secs(5));
            drop(writer);
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest).expect("read");
            assert!(!program.is_finished(), "the program holds the handle");
        });
    }
}
