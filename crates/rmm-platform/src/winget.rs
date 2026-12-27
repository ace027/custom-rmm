//! App updates through the winget command line.
//!
//! winget prints a table meant for people, and there is no other output
//! format for updates. [`parse_table`] reads it by the positions of its
//! columns, because names and versions may contain spaces and the headings are
//! translated. A row it does not fully understand is left out rather than
//! guessed at.

use rmm_proto::patch::{Classification, MissingUpdate, Source, valid_key, winget_key};

use crate::updates::{Found, clip};

/// Nothing is installed that winget knows.
const NO_APPLICATIONS_FOUND: u32 = 0x8A15_0014;
/// Nothing newer applies to this device.
const UPDATE_NOT_APPLICABLE: u32 = 0x8A15_002B;
/// The installed version is not older.
const UPGRADE_VERSION_NOT_NEWER: u32 = 0x8A15_004F;
/// Installed, but only complete after a restart.
const REBOOT_REQUIRED_TO_FINISH: u32 = 0x8A15_0109;

/// What an exit code of `winget upgrade` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Code {
    Done,
    DoneAfterRestart,
    NothingToDo,
    Failed,
}

pub(crate) fn code(exit: i32) -> Code {
    match exit.cast_unsigned() {
        0 => Code::Done,
        REBOOT_REQUIRED_TO_FINISH => Code::DoneAfterRestart,
        NO_APPLICATIONS_FOUND | UPDATE_NOT_APPLICABLE | UPGRADE_VERSION_NOT_NEWER => {
            Code::NothingToDo
        }
        _ => Code::Failed,
    }
}

/// Why winget failed: its code and the last thing it printed.
pub(crate) fn failure(exit: i32, output: &[u8]) -> String {
    /// A DLL is missing.
    const DLL_NOT_FOUND: u32 = 0xC000_0135;
    let hex = format!("0x{:08X}", exit.cast_unsigned());
    if exit.cast_unsigned() == DLL_NOT_FOUND {
        return format!("winget cannot start, the Visual C++ runtime is probably missing ({hex})");
    }
    let text = String::from_utf8_lossy(output);
    let last = text.lines().map(shown).rfind(|l| !l.trim().is_empty());
    match last.and_then(clip) {
        Some(l) => clip(&format!("winget {hex}: {l}")).unwrap_or(hex),
        None => format!("winget failed with {hex}"),
    }
}

/// What stays visible of a line after its progress animation: the text after
/// the last carriage return.
fn shown(line: &str) -> &str {
    line.trim_end_matches('\r')
        .rsplit('\r')
        .next()
        .unwrap_or_default()
}

/// Columns a character takes on a console.
fn width(c: char) -> usize {
    match u32::from(c) {
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Split a row at console columns `starts`; `None` if a field runs across a
/// boundary or is empty.
fn split<'a>(row: &'a str, starts: &[usize]) -> Option<Vec<&'a str>> {
    let mut cuts = Vec::with_capacity(starts.len());
    let mut at = 0;
    let mut previous = ' ';
    for (i, c) in row.char_indices() {
        if starts.get(cuts.len()) == Some(&at) {
            if previous != ' ' {
                return None;
            }
            cuts.push(i);
        }
        at += width(c);
        previous = c;
    }
    if cuts.len() != starts.len() {
        return None;
    }
    cuts.push(row.len());
    let fields: Vec<&str> = cuts.windows(2).map(|w| row[w[0]..w[1]].trim()).collect();
    fields.iter().all(|f| !f.is_empty()).then_some(fields)
}

/// Read the table of `winget upgrade`: name, id, installed version, available
/// version and, on some versions, the source.
///
/// Only the first table counts. A second one lists apps that winget itself
/// refuses to update without being told to.
pub(crate) fn parse_table(output: &[u8]) -> Result<Found, String> {
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text.lines().map(shown).collect();
    let Some(rule) = lines.iter().position(|l| {
        let l = l.trim();
        l.len() >= 10 && l.bytes().all(|b| b == b'-')
    }) else {
        // Without a table there must be nothing that looks like one was cut.
        return Ok(Found::default());
    };
    let header = rule
        .checked_sub(1)
        .map(|i| lines[i])
        .ok_or("winget printed a table without a header")?;
    let mut starts = Vec::new();
    let (mut at, mut previous) = (0, ' ');
    for c in header.chars() {
        if c != ' ' && previous == ' ' {
            starts.push(at);
        }
        at += width(c);
        previous = c;
    }
    if !(4..=5).contains(&starts.len()) || starts[0] != 0 {
        return Err("winget printed a table this agent cannot read".into());
    }

    let mut found = Found::default();
    let mut rows = 0;
    for line in &lines[rule + 1..] {
        let Some(f) = split(line, &starts) else {
            break;
        };
        rows += 1;
        let key = winget_key(f[1], f[3]);
        // A cut id or version ends in an ellipsis and names nothing.
        if !valid_key(Source::Winget, &key) {
            found.truncated = true;
            continue;
        }
        if found.updates.iter().any(|u| u.key == key) {
            continue;
        }
        found.updates.push(MissingUpdate {
            key,
            title: clip(f[0]).unwrap_or_else(|| f[1].to_owned()),
            kb: Vec::new(),
            classification: Classification::App,
            severity: None,
            installed_version: clip(f[2]),
            available_version: clip(f[3]),
            size_bytes: None,
            released_at: None,
        });
    }
    if rows == 0 {
        return Err("winget printed a table this agent cannot read".into());
    }
    Ok(found)
}

#[cfg(target_os = "windows")]
pub(crate) use imp::Winget;

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::OsStr;
    use std::path::PathBuf;
    use std::time::Duration;

    use rmm_proto::patch::{MAX_UPDATES, Source, split_winget_key, valid_key};

    use super::{Code, code, failure, parse_table};
    use crate::process::{Children, Finished, Spec, base_env, run};
    use crate::updates::{Found, Installed, UpdateSource};

    /// Time limit of a scan, which may first download the package index.
    const SCAN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
    /// Time limit of one installation; an installer that waits for an answer
    /// would otherwise block every later run.
    const INSTALL_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
    /// Output kept.
    const KEEP: usize = 1024 * 1024;

    /// winget from the newest App Installer on the machine. The usual command
    /// is an alias that only exists for signed-in users, so the program is
    /// taken from the package folder, which only Windows can write to.
    fn program() -> Option<PathBuf> {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let apps = PathBuf::from(std::env::var_os("ProgramFiles")?).join("WindowsApps");
        std::fs::read_dir(apps)
            .ok()?
            .filter_map(|e| {
                let e = e.ok()?;
                let name = e.file_name().into_string().ok()?;
                let version = name
                    .strip_prefix("Microsoft.DesktopAppInstaller_")?
                    .strip_suffix("__8wekyb3d8bbwe")?
                    .strip_suffix(arch)?
                    .strip_suffix('_')?
                    .split('.')
                    .map(|n| n.parse::<u32>().ok())
                    .collect::<Option<Vec<_>>>()?;
                let exe = e.path().join("winget.exe");
                exe.is_file().then_some((version, exe))
            })
            .max()
            .map(|(_, exe)| exe)
    }

    fn winget(args: &[&str], timeout: Duration, children: Children) -> Result<Finished, String> {
        const COMMON: [&str; 7] = [
            "--scope",
            "machine",
            "--source",
            "winget",
            "--accept-source-agreements",
            "--disable-interactivity",
            "--exact",
        ];
        let program = program().ok_or("winget is not installed")?;
        // `--exact` needs an id to compare.
        let listing = args.len() == 1;
        let args: Vec<&OsStr> = args
            .iter()
            .chain(&COMMON[..if listing { 6 } else { 7 }])
            .map(OsStr::new)
            .collect();
        let dir = program.parent().ok_or("winget has no folder")?;
        run(&Spec {
            program: &program,
            args: &args,
            env: &base_env(),
            dir,
            timeout,
            keep: KEEP,
            children,
        })
    }

    /// The winget package manager.
    #[derive(Debug)]
    pub(crate) struct Winget;

    impl UpdateSource for Winget {
        fn source(&self) -> Source {
            Source::Winget
        }

        fn available(&self) -> bool {
            program().is_some()
        }

        fn scan(&self) -> Result<Found, String> {
            let r = winget(&["upgrade"], SCAN_TIMEOUT, Children::End)?;
            let Some(exit) = r.code else {
                return Err("winget did not finish in time".into());
            };
            match code(exit) {
                Code::Done if r.stdout.dropped > 0 => Err("winget printed too much".into()),
                Code::Done => {
                    let mut found = parse_table(&r.stdout.tail)?;
                    found.truncated |= found.updates.len() > MAX_UPDATES;
                    found.updates.truncate(MAX_UPDATES);
                    Ok(found)
                }
                Code::NothingToDo => Ok(Found::default()),
                Code::DoneAfterRestart | Code::Failed => Err(failure(exit, &r.stdout.tail)),
            }
        }

        fn install(&self, key: &str, may_start: &dyn Fn() -> bool) -> Result<Installed, String> {
            let (id, version) = split_winget_key(key)
                .filter(|_| valid_key(Source::Winget, key))
                .ok_or("not a winget package and version")?;
            if !may_start() {
                return Ok(Installed::OutOfTime);
            }
            let r = winget(
                &[
                    "upgrade",
                    "--id",
                    id,
                    "--version",
                    version,
                    "--silent",
                    "--accept-package-agreements",
                ],
                INSTALL_TIMEOUT,
                Children::Leave,
            )?;
            let Some(exit) = r.code else {
                return Err("the installer did not finish within two hours".into());
            };
            match code(exit) {
                Code::Done => Ok(Installed::Done {
                    restart_required: false,
                }),
                Code::DoneAfterRestart => Ok(Installed::Done {
                    restart_required: true,
                }),
                Code::NothingToDo => Ok(Installed::NotNeeded),
                Code::Failed => Err(failure(exit, &r.stdout.tail)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EN: &str = "\r   - \r   \\ \r                                        \r\
Name                       Id                    Version    Available\r\n\
-----------------------------------------------------------------------\r\n\
Notepad++ (64-bit x64)     Notepad++.Notepad++   8.6.9      8.7.1\r\n\
7-Zip 23.01 (x64)          7zip.7zip             < 23.01    24.08\r\n\
Some App with a very long… Vendor.VeryLongIdent… 1.0        2.0\r\n\
微信                       Tencent.WeChat        3.9.0      3.9.12\r\n\
4 upgrades available.\r\n\
\r\n\
The following packages have an upgrade available, but require explicit targeting for upgrade:\r\n\
Name    Id              Version Available\r\n\
------------------------------------------\r\n\
Discord Discord.Discord 1.0.1   1.0.9\r\n";

    #[test]
    fn reads_the_first_table_by_columns() {
        let f = parse_table(EN.as_bytes()).expect("table");
        let got: Vec<_> = f
            .updates
            .iter()
            .map(|u| {
                (
                    u.title.as_str(),
                    u.key.as_str(),
                    u.installed_version.as_deref().unwrap_or_default(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    "Notepad++ (64-bit x64)",
                    "Notepad++.Notepad++@8.7.1",
                    "8.6.9"
                ),
                ("7-Zip 23.01 (x64)", "7zip.7zip@24.08", "< 23.01"),
                ("微信", "Tencent.WeChat@3.9.12", "3.9.0"),
            ]
        );
        assert!(f.truncated, "the cut id must be noted");
    }

    #[test]
    fn reads_translated_headings_and_a_source_column() {
        let de = "Name  ID        Version Verfügbar Quelle\n\
                  -----------------------------------------\n\
                  7-Zip 7zip.7zip 23.01   24.08     winget\n\
                  1 Aktualisierungen verfügbar.\n";
        let f = parse_table(de.as_bytes()).expect("table");
        assert_eq!(f.updates[0].key, "7zip.7zip@24.08");
        assert_eq!((f.updates.len(), f.truncated), (1, false));
    }

    #[test]
    fn refuses_tables_it_does_not_understand() {
        assert_eq!(parse_table(b"nothing to do\n"), Ok(Found::default()));
        for bad in [
            "----------\n",
            "A B C\n----------\nx y z\n",
            "A B C D\n----------\nno rows here\n",
        ] {
            assert!(parse_table(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn explains_exit_codes() {
        let c = |n: u32| code(n.cast_signed());
        assert_eq!(c(0), Code::Done);
        assert_eq!(c(0x8A15_0109), Code::DoneAfterRestart);
        assert_eq!(c(0x8A15_002B), Code::NothingToDo);
        assert_eq!(c(0x8A15_0011), Code::Failed);
        let f = |n: u32, s: &str| failure(n.cast_signed(), s.as_bytes());
        assert_eq!(
            f(0x8A15_0011, "Downloading\r\n  - \rHash mismatch\r\n\r\n"),
            "winget 0x8A150011: Hash mismatch"
        );
        assert!(f(0xC000_0135, "").contains("Visual C++"));
    }
}
