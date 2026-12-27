//! App updates through the winget command line.
//!
//! winget prints a table meant for people, and there is no other output
//! format for updates. [`parse_table`] reads it by the positions of its
//! columns, because names and versions may contain spaces and the headings are
//! translated. A row it does not fully understand is left out rather than
//! guessed at.

use std::ffi::OsString;
use std::path::Path;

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

/// Whether a line ends a table of `rows` rows by saying how many updates there
/// are: "4 upgrades available.", in any language. The number also counts the
/// apps of a second table, if one follows. Rows are told apart by the padding
/// between their columns.
fn is_summary(line: &str, rows: usize, more_tables: bool) -> bool {
    !line.trim().contains("  ")
        && line
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter_map(|n| n.trim_matches('.').parse::<usize>().ok())
            .any(|n| n == rows || (more_tables && n > rows))
}

/// Read the table of `winget upgrade`: name, id, installed version, available
/// version and, on some versions, the source.
///
/// Only the first table counts. A second one lists apps that winget updates
/// only when they are named.
///
/// A row that does not fit the columns is left out and noted in `truncated`,
/// and so is a table without the line that sums it up: a list with gaps must
/// never pass for a complete one.
pub(crate) fn parse_table(output: &[u8]) -> Result<Found, String> {
    const UNREADABLE: &str = "winget printed a table this agent cannot read";
    let text = String::from_utf8_lossy(output);
    let lines: Vec<&str> = text.lines().map(shown).collect();
    let is_rule = |l: &&str| {
        let l = l.trim();
        l.len() >= 10 && l.bytes().all(|b| b == b'-')
    };
    let Some(rule) = lines.iter().position(is_rule) else {
        // Nothing to update, unless it looks like columns all the same.
        let columns = |l: &&str| l.split("  ").filter(|f| !f.trim().is_empty()).count();
        if lines.iter().any(|l| columns(l) >= 4) {
            return Err(UNREADABLE.into());
        }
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
        return Err(UNREADABLE.into());
    }

    let mut body = &lines[rule + 1..];
    let next = body.iter().position(is_rule);
    if let Some(next) = next {
        // Without the header of the next table.
        body = &body[..next.saturating_sub(1)];
    }
    let mut found = Found::default();
    let (mut rows, mut complete) = (0, false);
    for line in body {
        let Some(f) = split(line, &starts) else {
            if is_summary(line, rows, next.is_some()) {
                complete = true;
                break;
            }
            if line.trim().is_empty() {
                break;
            }
            // A row with a gap, or a remark such as that the list was cut.
            found.truncated = true;
            continue;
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
        return Err(UNREADABLE.into());
    }
    found.truncated |= !complete;
    Ok(found)
}

/// The environment of winget and the installers it starts, from the agent's
/// `base` variables. Both run as SYSTEM, so nothing in it may lead to a folder
/// that other users can write to:
///
/// - `Path` holds only Windows' own folders. The PC's own list is searched for
///   missing DLLs, and programs add folders of their own to it.
/// - `TEMP` and `TMP` are `temp`. The usual folder is shared, and installers
///   are unpacked there before they start.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn environment(
    mut base: Vec<(OsString, OsString)>,
    temp: &Path,
) -> Result<Vec<(OsString, OsString)>, String> {
    let root = base
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("SystemRoot"))
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
        .ok_or("the Windows folder is unknown")?;
    let mut path = OsString::new();
    for (i, sub) in [
        r"\System32",
        "",
        r"\System32\Wbem",
        r"\System32\WindowsPowerShell\v1.0",
    ]
    .iter()
    .enumerate()
    {
        if i > 0 {
            path.push(";");
        }
        path.push(&root);
        path.push(sub);
    }
    base.retain(|(k, _)| {
        !["Path", "TEMP", "TMP"]
            .iter()
            .any(|n| k.eq_ignore_ascii_case(n))
    });
    base.push(("Path".into(), path));
    base.push(("TEMP".into(), temp.into()));
    base.push(("TMP".into(), temp.into()));
    Ok(base)
}

#[cfg(target_os = "windows")]
pub(crate) use imp::Winget;

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    use rmm_proto::patch::{MAX_UPDATES, Source, split_winget_key, valid_key};

    use super::{Code, code, environment, failure, parse_table};
    use crate::process::{Children, Finished, Spec, base_env, run};
    use crate::updates::{Found, Installed, UpdateSource};
    use crate::windows::create_protected_dir;

    /// Time limit of a scan, which may first download the package index.
    const SCAN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
    /// Time limit of one installation; an installer that waits for an answer
    /// would otherwise block every later run.
    const INSTALL_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
    /// Age after which a temp folder is removed. An installer may go on after
    /// winget has ended, so its folder cannot go at once.
    const KEEP_TEMP: Duration = Duration::from_secs(24 * 60 * 60);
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

    /// A new folder in `root` that only SYSTEM can use (and the user running
    /// the agent, in development). Removes the old ones.
    pub(super) fn private_temp(root: &Path) -> Result<PathBuf, String> {
        let err = |e: &dyn std::fmt::Display| format!("winget's temp folder: {e}");
        create_protected_dir(root).map_err(|e| err(&e))?;
        let now = SystemTime::now();
        for old in std::fs::read_dir(root).map_err(|e| err(&e))?.flatten() {
            let age = old
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok());
            if age.is_some_and(|a| a > KEEP_TEMP) {
                // What is still in use stays until the next time.
                let _ = std::fs::remove_dir_all(old.path());
            }
        }
        let name = now
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|e| err(&e))?
            .as_nanos();
        let dir = root.join(format!("{name:x}"));
        // Fails if it exists; it inherits the access rules of `root`.
        std::fs::create_dir(&dir).map_err(|e| err(&e))?;
        Ok(dir)
    }

    fn winget(
        temp_root: &Path,
        args: &[&str],
        timeout: Duration,
        children: Children,
    ) -> Result<Finished, String> {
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
        let temp = private_temp(temp_root)?;
        let env = environment(base_env(), &temp)?;
        let result = run(&Spec {
            program: &program,
            args: &args,
            env: &env,
            dir,
            timeout,
            keep: KEEP,
            children,
        });
        if children == Children::End {
            let _ = std::fs::remove_dir_all(&temp);
        }
        result
    }

    /// The winget package manager.
    #[derive(Debug)]
    pub(crate) struct Winget {
        temp_root: PathBuf,
    }

    impl Winget {
        /// `state_dir` is the agent's own folder.
        pub(crate) fn new(state_dir: &Path) -> Self {
            Self {
                temp_root: state_dir.join("winget-temp"),
            }
        }
    }

    impl UpdateSource for Winget {
        fn source(&self) -> Source {
            Source::Winget
        }

        fn available(&self) -> bool {
            program().is_some()
        }

        fn scan(&self) -> Result<Found, String> {
            let r = winget(&self.temp_root, &["upgrade"], SCAN_TIMEOUT, Children::End)?;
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
                &self.temp_root,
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
5 upgrades available.\r\n\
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

    /// A table with these rows and what follows it.
    fn table(rows: &[(&str, &str)], after: &str) -> Found {
        let mut t = String::from("Name    Id        Version Available\n");
        t.push_str("------------------------------------\n");
        for (name, id) in rows {
            // As winget pads it: a wide sign takes two columns.
            let pad = 8 - name.chars().count() - usize::from(name.contains('⚡'));
            t.push_str(&format!("{name}{:pad$}{id:<10}1.0     2.0\n", ""));
        }
        parse_table((t + after).as_bytes()).expect("table")
    }

    #[test]
    fn a_row_it_cannot_read_never_hides_others() {
        let ids = |f: &Found| -> Vec<String> {
            f.updates
                .iter()
                .map(|u| u.key.trim_end_matches("@2.0").to_owned())
                .collect()
        };
        let (zip, bolt, fox) = (("7-Zip", "a.zip"), ("⚡ Bolt", "b.bolt"), ("Fox", "c.fox"));
        let f = table(&[zip, bolt, fox], "3 upgrades available.\n");
        assert_eq!(
            (ids(&f), f.truncated),
            (vec!["a.zip".into(), "c.fox".into()], true)
        );
        // The last row, where only the count is left to tell.
        let f = table(&[zip, fox, bolt], "3 upgrades available.\n");
        assert_eq!((f.updates.len(), f.truncated), (2, true));
        // Output that ends early.
        assert!(table(&[zip, fox], "").truncated);
        assert!(table(&[zip, fox], "3 upgrades available.\n").truncated);

        // Complete ones, with and without remarks.
        for after in [
            "2 upgrades available.\n",
            "Verfügbare Upgrades: 2.\n",
            "有2个升级可用。\n",
            "2 upgrades available.\n1 package(s) have version numbers that cannot be determined.\n",
            "3 upgrades available.\n\nThese must be named:\nName Id  Version Available\n\
             -------------------------\nD    d.d 1       2\n",
        ] {
            assert!(!table(&[zip, fox], after).truncated, "{after}");
        }
    }

    #[test]
    fn its_environment_leads_to_no_shared_folder() {
        let base = [
            ("SystemRoot", r"C:\Windows"),
            ("PATH", r"C:\Windows\System32;C:\Tools"),
            ("Temp", r"C:\Windows\Temp"),
            ("TMP", r"C:\Windows\Temp"),
            ("OS", "Windows_NT"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let env = environment(base.to_vec(), Path::new(r"D:\own")).expect("environment");
        let want = [
            ("SystemRoot", r"C:\Windows"),
            ("OS", "Windows_NT"),
            (
                "Path",
                r"C:\Windows\System32;C:\Windows;C:\Windows\System32\Wbem;C:\Windows\System32\WindowsPowerShell\v1.0",
            ),
            ("TEMP", r"D:\own"),
            ("TMP", r"D:\own"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        assert_eq!(env, want);
        assert!(environment(Vec::new(), Path::new("t")).is_err());
    }

    /// Asks real programs: what a child sees, and who may use the folder.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_child_gets_a_private_temp_folder_and_only_windows_folders() {
        use std::ffi::OsStr;
        use std::time::Duration;

        use crate::process::{Children, Spec, base_env, run};

        let state = std::env::temp_dir().join(format!("rmm-winget-{}", std::process::id()));
        let temp = imp::private_temp(&state.join("winget-temp")).expect("temp folder");
        let env = environment(base_env(), &temp).expect("environment");
        let system =
            Path::new(&std::env::var_os("SystemRoot").expect("SystemRoot")).join("System32");
        let ask = |program: &str, args: &[&OsStr]| {
            let r = run(&Spec {
                program: &system.join(program),
                args,
                env: &env,
                dir: &system,
                timeout: Duration::from_secs(60),
                keep: 8192,
                children: Children::End,
            })
            .expect("run");
            assert_eq!(r.code, Some(0));
            String::from_utf8_lossy(&r.stdout.tail).into_owned()
        };
        let script = "[Console]::Out.Write([IO.Path]::GetTempPath() + '|' + $env:Path)";
        let seen = ask(
            r"WindowsPowerShell\v1.0\powershell.exe",
            &["-NoProfile", "-Command", script].map(OsStr::new),
        );
        let (seen_temp, seen_path) = seen.split_once('|').expect("two values");
        // Resolved, because one of them may use short names.
        let real = |p: &Path| p.canonicalize().expect("folder");
        assert_eq!(real(Path::new(seen_temp)), real(&temp));
        let windows = system.parent().expect("parent").display().to_string();
        for folder in seen_path.split(';') {
            let folder = folder.to_ascii_lowercase();
            assert!(
                folder.starts_with(&windows.to_ascii_lowercase()),
                "{folder}"
            );
        }

        // One entry for SYSTEM and one for whoever runs the test, if that is
        // someone else; each names a full control right.
        let acl = ask("icacls.exe", &[temp.as_os_str(), OsStr::new("/q")]);
        let entries = acl.matches(":(").count();
        assert_eq!(acl.matches("(F)").count(), entries, "{acl}");
        assert!((1..=2).contains(&entries), "{acl}");
        for shared in [r"BUILTIN\Users", "Everyone", "Authenticated Users"] {
            assert!(!acl.contains(shared), "{acl}");
        }

        // A second folder is another one, and the first stays: it is new.
        let second = imp::private_temp(&state.join("winget-temp")).expect("second folder");
        assert!(second != temp && temp.exists());
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn refuses_tables_it_does_not_understand() {
        assert_eq!(parse_table(b"nothing to do\n"), Ok(Found::default()));
        for bad in [
            "----------\n",
            "A B C\n----------\nx y z\n",
            "A B C D\n----------\nno rows here\n",
            "Name  Id  Version  Available\n==========\nx  y  1  2\n",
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
