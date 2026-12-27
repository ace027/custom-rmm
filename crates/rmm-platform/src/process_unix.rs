//! A program in its own process group.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

use crate::process::{Spec, Started};

/// How often a running program is checked.
const POLL: Duration = Duration::from_millis(50);

/// The program and every child that stayed in its group.
pub(crate) struct Tree {
    child: Child,
    group: Pid,
}

impl Tree {
    pub(crate) fn spawn(spec: &Spec<'_>) -> Result<Started, String> {
        let pipe = || std::io::pipe().map_err(|e| format!("output: {e}"));
        let ((stdout, out), (stderr, err)) = (pipe()?, pipe()?);
        let child = Command::new(spec.program)
            .args(spec.args)
            .env_clear()
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .current_dir(spec.dir)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .process_group(0)
            .spawn()
            .map_err(|e| format!("start: {e}"))?;
        let group = Pid::from_child(&child);
        Ok(Started {
            tree: Self { child, group },
            stdout,
            stderr,
        })
    }

    /// Let the program run; it already does.
    pub(crate) fn release(&self) -> Result<(), String> {
        Ok(())
    }

    /// Wait up to `limit` for the program to end; its exit code if it did,
    /// and `None` for that after a signal.
    pub(crate) fn wait(&mut self, limit: Duration) -> Result<Option<Option<i32>>, String> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(s) = self.child.try_wait().map_err(|e| format!("wait: {e}"))? {
                return Ok(Some(s.code()));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(POLL.min(left));
        }
    }

    /// End everything in the group.
    pub(crate) fn end(&self) {
        let _ = kill_process_group(self.group, Signal::KILL);
    }
}
