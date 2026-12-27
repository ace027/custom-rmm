//! `script.run`: the private folder of a run, the variables a script gets and
//! the text reported back.
//!
//! `<state_dir>/scripts/<cmd_id hex>/` exists from before the first stage
//! until the result is queued. A folder found for a pending command therefore
//! means that the agent stopped in the middle of that run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rmm_platform::scripts::{ScriptEnd, ScriptRun, Scripts, create_private_dir};

use crate::blocks::{StepCtx, hex};

/// Directory under the state dir holding the folders of running scripts.
pub const SCRIPTS_DIR: &str = "scripts";
/// What a parameter's variable name starts with; the name follows in upper
/// case.
pub const PARAM_PREFIX: &str = "RMM_PARAM_";

/// Runs scripts and keeps their folders.
#[derive(Debug)]
pub(crate) struct ScriptRuns {
    host: Box<dyn Scripts>,
    base: PathBuf,
}

impl ScriptRuns {
    pub(crate) fn new(host: Box<dyn Scripts>, state_dir: &Path) -> Self {
        Self {
            host,
            base: state_dir.join(SCRIPTS_DIR),
        }
    }

    pub(crate) fn set_host(&mut self, host: Box<dyn Scripts>) {
        self.host = host;
    }

    fn dir(&self, cmd_id: &[u8]) -> PathBuf {
        self.base.join(hex(cmd_id))
    }

    /// Create the folder of a run; it must be new.
    pub(crate) fn begin(&self, cmd_id: &[u8]) -> Result<(), String> {
        create_private_dir(&self.dir(cmd_id)).map_err(|e| e.to_string())
    }

    /// Whether a run began and did not end.
    pub(crate) fn unfinished(&self, cmd_id: &[u8]) -> bool {
        // If this cannot tell, the replay check still refuses a second run.
        self.dir(cmd_id).exists()
    }

    /// Delete the folder of a run.
    pub(crate) fn end(&self, cmd_id: &[u8]) {
        remove(&self.dir(cmd_id));
    }

    /// Delete every folder. Only for when no command is pending.
    pub(crate) fn clear(&self) {
        remove(&self.base);
    }

    pub(crate) fn run(
        &self,
        script: &str,
        timeout: Duration,
        ctx: &StepCtx<'_>,
    ) -> Result<String, String> {
        let left = ctx.deadline.saturating_duration_since(Instant::now());
        let end = self.host.run(&ScriptRun {
            dir: &self.dir(ctx.cmd_id),
            script,
            vars: &variables(ctx.params)?,
            timeout: timeout.min(left),
        })?;
        report(&end, ctx.max_detail)
    }
}

fn remove(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!("cannot delete {}: {e}", dir.display());
        }
        _ => {}
    }
}

/// One variable per supplied parameter.
fn variables(params: &BTreeMap<String, ciborium::Value>) -> Result<Vec<(String, String)>, String> {
    params
        .iter()
        .map(|(name, v)| {
            let v = match v {
                ciborium::Value::Text(s) => s.clone(),
                ciborium::Value::Bool(b) => b.to_string(),
                ciborium::Value::Integer(i) => i128::from(*i).to_string(),
                _ => return Err(format!("parameter {name}: unsupported value type")),
            };
            Ok((format!("{PARAM_PREFIX}{}", name.to_ascii_uppercase()), v))
        })
        .collect()
}

/// Line ends as `\n`, and no control characters besides tabs: the server
/// drops a result that holds a NUL.
fn clean(s: &str) -> String {
    s.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\r' => '\n',
            '\n' | '\t' => c,
            c if c.is_control() => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// The last `max` bytes of `s`, on a character boundary.
fn tail(s: &str, max: usize) -> &str {
    let mut at = s.len().saturating_sub(max);
    while !s.is_char_boundary(at) {
        at += 1;
    }
    &s[at..]
}

/// The outcome in words and the end of the output, in at most `max` bytes.
/// Only exit code 0 is a success.
fn report(end: &ScriptEnd, max: usize) -> Result<String, String> {
    let (ok, mut text) = match end.code {
        _ if end.timed_out => (false, "ran out of time and was ended".to_owned()),
        Some(0) => (true, "exit code 0".to_owned()),
        Some(n) => (false, format!("exit code {n}")),
        None => (false, "ended without an exit code".to_owned()),
    };
    let (out, err) = (clean(&end.stdout), clean(&end.stderr));
    // Room for the notes below.
    let room = max.saturating_sub(text.len() + 64);
    // Errors get half, and whatever the output leaves free.
    let err_tail = tail(&err, (room / 2).max(room.saturating_sub(out.len())));
    let out_tail = tail(&out, room - err_tail.len());
    let cut = end.dropped + (out.len() - out_tail.len() + err.len() - err_tail.len()) as u64;
    if cut > 0 {
        text.push_str(&format!(" ({cut} earlier bytes cut)"));
    }
    for (label, part) in [("\n", out_tail), ("\nerrors:\n", err_tail)] {
        if !part.is_empty() {
            text.push_str(label);
            text.push_str(part);
        }
    }
    if ok { Ok(text) } else { Err(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(code: i32, stdout: &str, stderr: &str) -> ScriptEnd {
        ScriptEnd {
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
            ..ScriptEnd::default()
        }
    }

    #[test]
    fn output_has_no_control_characters() {
        let r = report(&end(0, "a\r\nb\rc\0\x1b[1m\td\r\n", ""), 4000).expect("ok");
        assert_eq!(r, "exit code 0\na\nb\nc\u{fffd}\u{fffd}[1m\td");
    }

    #[test]
    fn long_output_keeps_its_end_within_the_limit() {
        let out = format!("{}last words", "é".repeat(5000));
        let err = format!("{}the reason", "ü".repeat(5000));
        for max in [80, 128, 500, 4000] {
            let r = report(&end(3, &out, &err), max).expect_err("failed");
            assert!(r.len() <= max, "{} > {max}", r.len());
            assert!(r.starts_with("exit code 3 ("), "{r}");
        }
        let r = report(&end(3, &out, &err), 500).expect_err("failed");
        assert!(r.contains("last words") && r.ends_with("the reason"), "{r}");
        // A short error leaves its share to the output, and the reverse.
        let r = report(&end(0, &out, "e"), 1000).expect("ok");
        assert!(r.len() > 900, "{}", r.len());
        let r = report(&end(1, "o", &err), 1000).expect_err("failed");
        assert!(r.len() > 900 && r.contains("\no\n"), "{r}");
        // The smallest share a step can get does not panic.
        assert!(report(&end(0, &out, &err), 0).is_ok());
    }

    #[test]
    fn timeouts_and_dropped_bytes_are_told() {
        let e = ScriptEnd {
            timed_out: true,
            stdout: "begun".into(),
            dropped: 7,
            ..ScriptEnd::default()
        };
        assert_eq!(
            report(&e, 4000),
            Err("ran out of time and was ended (7 earlier bytes cut)\nbegun".into())
        );
        assert!(report(&ScriptEnd::default(), 4000).is_err());
    }

    #[test]
    fn parameters_become_variables() {
        let params = BTreeMap::from([
            ("days_old".to_owned(), ciborium::Value::Integer((-3).into())),
            ("force".to_owned(), ciborium::Value::Bool(true)),
            ("name".to_owned(), ciborium::Value::Text("a b".into())),
        ]);
        let want = [
            ("RMM_PARAM_DAYS_OLD", "-3"),
            ("RMM_PARAM_FORCE", "true"),
            ("RMM_PARAM_NAME", "a b"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        assert_eq!(variables(&params).expect("variables"), want);
    }
}
