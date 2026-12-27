//! `rmm-secure-root`: the installer runs it as SYSTEM before it writes to the
//! data folder. It is only inside the installer, not on the PC.
//!
//! ```text
//! rmm-secure-root --root DIR (--fresh | --installed | --undo)
//! ```

// Must stay a program without a console window. CI checks this in the MSI.
#![windows_subsystem = "windows"]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Which part of an install this runs for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// First install: a folder that is already there is not ours.
    Fresh,
    /// Upgrade or repair: keep the agent's identity and data.
    Installed,
    /// Rollback of a failed install.
    Undo,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<(PathBuf, Step), String> {
    let mut it = args.into_iter();
    let (mut root, mut step) = (None, None);
    while let Some(arg) = it.next() {
        let next = match arg.to_str() {
            Some("--root") => {
                root = Some(PathBuf::from(it.next().ok_or("--root needs a value")?));
                continue;
            }
            Some("--fresh") => Step::Fresh,
            Some("--installed") => Step::Installed,
            Some("--undo") => Step::Undo,
            _ => return Err(format!("unexpected argument {}", arg.to_string_lossy())),
        };
        if step.replace(next).is_some() {
            return Err("give one of --fresh, --installed and --undo".into());
        }
    }
    Ok((
        root.ok_or("--root DIR is missing")?,
        step.ok_or("--fresh, --installed or --undo is missing")?,
    ))
}

#[cfg(windows)]
fn run(root: &Path, step: Step) -> Result<(), String> {
    match step {
        Step::Undo => rmm_datadir::undo_prepare(root),
        Step::Fresh => rmm_datadir::prepare(root, false).map(|_| ()),
        Step::Installed => rmm_datadir::prepare(root, true).map(|_| ()),
    }
    .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn run(_root: &Path, _step: Step) -> Result<(), String> {
    Err("only available on Windows".into())
}

fn main() -> ExitCode {
    match parse(std::env::args_os().skip(1)).and_then(|(root, step)| run(&root, step)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("rmm-secure-root: {msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn needs_a_root_and_one_step() {
        assert_eq!(
            parse(os(&["--root", "/r", "--fresh"])),
            Ok((PathBuf::from("/r"), Step::Fresh))
        );
        assert_eq!(
            parse(os(&["--installed", "--root", "/r"])),
            Ok((PathBuf::from("/r"), Step::Installed))
        );
        for bad in [
            &["--fresh"][..],
            &["--root"],
            &["--root", "/r"],
            &["--root", "/r", "--fresh", "--installed"],
            &["--root", "/r", "--bogus"],
        ] {
            assert!(parse(os(bad)).is_err(), "{bad:?}");
        }
    }
}
