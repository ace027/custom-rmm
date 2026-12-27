//! What to do with the data folder as a whole.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::acl::{Entry, Privileges, create_locked_dir};

/// What an installed agent takes along from a folder that another account
/// owned: its identity, keys, trust documents and queued data. Programs and
/// the state that selects them are left out, so the agent starts again from
/// the copy that the installer writes. A new file that must survive belongs
/// here.
const CARRIED: [&str; 8] = [
    "identity.json",
    "agent.key",
    "trust",
    "store.key",
    "agent-store.db",
    "agent-store.db-wal",
    "agent-store.db-shm",
    QUARANTINE,
];
/// The watchdog's programs and the state that selects them. They only make
/// sense together, so when one is not trusted none of them is used.
const UPDATER: [&str; 4] = ["state.json", "state.json.bak", "slots", "pending"];
/// `quarantine/<command>/` holds files moved from elsewhere. They keep their
/// own owner and access, because `files.restore` puts them back.
const QUARANTINE: &str = "quarantine";
const QUARANTINE_MANIFEST: &str = "manifest.json";

/// Attempts to move something that another program has open, one per second.
const MOVE_ATTEMPTS: u32 = 5;

/// What was done to the data folder.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    /// The folder belonged to another account.
    pub foreign_owner: bool,
    /// Where untrusted things were moved, if there were any.
    pub set_aside: Option<PathBuf>,
    /// The untrusted things, relative to the data folder (empty for the data
    /// folder itself).
    pub untrusted: Vec<PathBuf>,
}

/// Get `root` ready for the installer to write to.
///
/// `installed` says whether this PC already has the agent, and must come from
/// something that only an administrator can write. Without it, a folder that
/// is already there is not ours and is moved away whole. With it, the folder
/// is kept, unless another account owns it: then only the agent's identity and
/// data move to a new folder.
pub fn prepare(root: &Path, installed: bool) -> io::Result<Report> {
    let _privileges = Privileges::enable()?;
    let mut aside = Aside::new(root);
    let mut foreign_owner = false;
    let trusted = match Entry::open_root(root) {
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(context("open", root, &e)),
        Ok(entry) if installed => {
            if entry.is_link() || !entry.is_dir() {
                return Err(not_a_folder(root));
            }
            foreign_owner = !entry.owner_is_trusted()?;
            Some(!foreign_owner)
        }
        Ok(_) => Some(false),
    };
    if trusted == Some(false) {
        let old = aside.take(root, Path::new(""))?;
        create_new_root(root)?;
        if installed {
            for name in CARRIED {
                match fs::rename(old.join(name), root.join(name)) {
                    Err(e) if e.kind() != ErrorKind::NotFound => {
                        return Err(context("keep", &old.join(name), &e));
                    }
                    _ => {}
                }
            }
        }
    }
    lock(root, &mut aside)?;
    Ok(aside.report(foreign_owner))
}

/// Undo [`prepare`] after a failed install: remove `root` if it is empty.
pub fn undo_prepare(root: &Path) -> io::Result<()> {
    match fs::remove_dir(root) {
        Err(e) if !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::DirectoryNotEmpty) => Err(e),
        _ => Ok(()),
    }
}

/// Create `root` if needed, take ownership, lock it and move out whatever
/// another account put inside.
pub fn secure(root: &Path) -> io::Result<Report> {
    let _privileges = Privileges::enable()?;
    let mut aside = Aside::new(root);
    let foreign_owner = lock(root, &mut aside)?;
    Ok(aside.report(foreign_owner))
}

/// Like [`secure`], but leaves untrusted contents in place and only reports
/// them: the agent may be running from one of these folders.
pub fn relock(root: &Path) -> io::Result<Report> {
    let _privileges = Privileges::enable()?;
    let mut untrusted = Vec::new();
    let foreign_owner = lock_root(root)?;
    sweep(root, Path::new(""), &mut |_, rel| {
        untrusted.push(rel.to_path_buf());
        Ok(())
    })?;
    Ok(Report {
        foreign_owner,
        set_aside: None,
        untrusted,
    })
}

fn context(what: &str, path: &Path, e: &io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{what} {}: {e}", path.display()))
}

fn not_a_folder(path: &Path) -> io::Error {
    io::Error::other(format!(
        "{} is a link or a file, not a folder",
        path.display()
    ))
}

/// Create `root`, which was just moved away. Somebody may take the name first;
/// that is an error, because the folder would be theirs.
fn create_new_root(root: &Path) -> io::Result<()> {
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent)?;
    }
    create_locked_dir(root).map_err(|e| context("create", root, &e))
}

/// Create or take over `root` itself. Returns whether another account owned it.
fn lock_root(root: &Path) -> io::Result<bool> {
    let entry = match Entry::open_root(root) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            create_new_root(root)?;
            return Ok(false);
        }
        other => other.map_err(|e| context("open", root, &e))?,
    };
    if entry.is_link() || !entry.is_dir() {
        return Err(not_a_folder(root));
    }
    let foreign = !entry.owner_is_trusted()?;
    entry
        .lock_as_root()
        .map_err(|e| context("lock", root, &e))?;
    Ok(foreign)
}

/// Lock `root` and move what is not trusted in it to `aside`.
fn lock(root: &Path, aside: &mut Aside) -> io::Result<bool> {
    let foreign = lock_root(root)?;
    sweep(root, Path::new(""), &mut |path, rel| {
        aside.take(path, rel).map(|_| ())
    })?;
    if aside.took_any_of(&UPDATER) {
        for name in UPDATER {
            let path = root.join(name);
            if fs::symlink_metadata(&path).is_ok() {
                aside.take(&path, Path::new(name))?;
            }
        }
    }
    Ok(foreign)
}

/// Go through the contents of `dir` (already locked), top down. Trusted
/// entries get the inherited DACL before their own contents are listed;
/// `untrusted` is called for the others, which are not entered.
fn sweep(
    dir: &Path,
    rel: &Path,
    untrusted: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    for item in fs::read_dir(dir).map_err(|e| context("list", dir, &e))? {
        let item = item.map_err(|e| context("list", dir, &e))?;
        let (path, rel) = (item.path(), rel.join(item.file_name()));
        let entry = match Entry::open(&path) {
            Ok(entry) => entry,
            // Gone since it was listed.
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(context("open", &path, &e)),
        };
        let is_dir = entry.is_dir();
        if !entry.is_link() && !is_dir && is_quarantined_file(&rel) {
            continue;
        }
        if entry.is_link() || entry.is_hard_linked()? || !entry.owner_is_trusted()? {
            // Closed first: an open handle can get in the way of the move.
            drop(entry);
            untrusted(&path, &rel)?;
            continue;
        }
        entry
            .lock_as_content()
            .map_err(|e| context("lock", &path, &e))?;
        drop(entry);
        if is_dir {
            sweep(&path, &rel, untrusted)?;
        }
    }
    Ok(())
}

/// `quarantine/<command>/<file>`, except the manifest that the agent writes.
fn is_quarantined_file(rel: &Path) -> bool {
    let parts: Vec<&OsStr> = rel.iter().collect();
    matches!(parts[..], [top, _, name]
        if top.eq_ignore_ascii_case(QUARANTINE)
            && !name
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with(QUARANTINE_MANIFEST))
}

/// The locked folder that untrusted things are moved to, made on first use.
#[derive(Debug)]
struct Aside {
    root: PathBuf,
    dir: Option<PathBuf>,
    taken: Vec<PathBuf>,
}

impl Aside {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            dir: None,
            taken: Vec::new(),
        }
    }

    /// Next to the data folder, so that moving there is a rename.
    fn dir(&mut self) -> io::Result<PathBuf> {
        if let Some(dir) = &self.dir {
            return Ok(dir.clone());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let mut name: OsString = self.root.file_name().unwrap_or_default().to_owned();
        name.push(format!("-untrusted-{}", now.as_nanos()));
        let dir = self.root.with_file_name(name);
        create_locked_dir(&dir).map_err(|e| context("create", &dir, &e))?;
        self.dir = Some(dir.clone());
        Ok(dir)
    }

    /// Move `path` out; `rel` is its place in the data folder. A link is moved
    /// itself, not what it points at. Returns where it is now.
    fn take(&mut self, path: &Path, rel: &Path) -> io::Result<PathBuf> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let to = self.dir()?.join(format!("{}-{name}", self.taken.len()));
        let mut attempt = 1;
        while let Err(e) = fs::rename(path, &to) {
            if attempt == MOVE_ATTEMPTS {
                return Err(context("move away (is it in use?)", path, &e));
            }
            attempt += 1;
            std::thread::sleep(Duration::from_secs(1));
        }
        self.taken.push(rel.to_path_buf());
        Ok(to)
    }

    fn took_any_of(&self, names: &[&str]) -> bool {
        self.taken.iter().any(|rel| {
            rel.iter()
                .next()
                .is_some_and(|top| names.iter().any(|n| top.eq_ignore_ascii_case(n)))
        })
    }

    fn report(self, foreign_owner: bool) -> Report {
        Report {
            foreign_owner,
            set_aside: self.dir,
            untrusted: self.taken,
        }
    }
}
