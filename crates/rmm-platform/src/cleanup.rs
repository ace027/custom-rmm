//! Deleting old temporary files for the `files.clean` building block.
//!
//! The agent runs as SYSTEM and most of these folders belong to users, who
//! can swap a folder for a link to a system folder at any moment. So a path
//! is only a hint for finding files: each file is opened without following a
//! link, checked through that handle (its real location, type and age), and
//! deleted through the same handle.
//!
//! What never goes: files in use, read-only files, links and what they point
//! to, and (outside the recycle bin) folders.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime};

use crate::PlatformError;

/// Deepest folder level that is looked at.
const MAX_DEPTH: usize = 64;

/// How long after its deadline a run may take to say what it did.
const GRACE: Duration = Duration::from_secs(5);

/// What can be cleaned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    /// The Windows folder's `Temp`.
    WindowsTemp,
    /// Every user's own temporary folder.
    UserTemp,
    /// Edge, Chrome and Firefox caches of every user. Not cookies, history,
    /// passwords or downloads.
    BrowserCache,
    /// Windows Update downloads, and what a reset of it left behind.
    UpdateDownloads,
    /// Items in the system drive's recycle bin, by when they were deleted.
    RecycleBin,
}

impl Area {
    /// Every area.
    pub const ALL: [Self; 5] = [
        Self::WindowsTemp,
        Self::UserTemp,
        Self::BrowserCache,
        Self::UpdateDownloads,
        Self::RecycleBin,
    ];

    /// The name used in definitions.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WindowsTemp => "windows_temp",
            Self::UserTemp => "user_temp",
            Self::BrowserCache => "browser_cache",
            Self::UpdateDownloads => "update_downloads",
            Self::RecycleBin => "recycle_bin",
        }
    }

    /// Inverse of [`Area::as_str`].
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == s)
    }

    /// Files younger than this stay, whatever is asked for. Windows may still
    /// want a downloaded update weeks later.
    pub fn min_days(self) -> u32 {
        match self {
            Self::UpdateDownloads | Self::RecycleBin => 30,
            _ => 7,
        }
    }
}

/// Where the areas are, as real paths without links.
#[derive(Debug, Clone)]
pub struct Roots {
    windows: PathBuf,
    profiles: PathBuf,
    recycle_bin: Option<PathBuf>,
}

impl Roots {
    /// Areas below these folders, which must exist (the recycle bin may not).
    pub fn new(windows: &Path, profiles: &Path, recycle_bin: &Path) -> std::io::Result<Self> {
        Ok(Self {
            windows: std::fs::canonicalize(windows)?,
            profiles: std::fs::canonicalize(profiles)?,
            recycle_bin: std::fs::canonicalize(recycle_bin).ok(),
        })
    }

    /// The folders of this computer; `None` where cleaning is not available.
    pub fn native() -> Option<Self> {
        #[cfg(windows)]
        {
            let (windows, profiles) = crate::scripts::windows_and_profiles()?;
            let bin = windows.ancestors().last()?.join("$Recycle.Bin");
            Self::new(&windows, &profiles, &bin).ok()
        }
        #[cfg(not(windows))]
        None
    }

    fn folders(&self, area: Area) -> Vec<PathBuf> {
        let local = |rest: &[&str]| {
            subfolders(&self.profiles)
                .into_iter()
                .filter_map(|p| descend(&p, &["AppData", "Local"]))
                .filter_map(|p| descend(&p, rest))
                .collect::<Vec<_>>()
        };
        match area {
            Area::WindowsTemp => descend(&self.windows, &["Temp"]).into_iter().collect(),
            Area::UserTemp => local(&["Temp"]),
            Area::BrowserCache => {
                let chromium = [["Google", "Chrome"], ["Microsoft", "Edge"]]
                    .into_iter()
                    .flat_map(|[maker, name]| local(&[maker, name, "User Data"]))
                    .flat_map(|p| subfolders(&p))
                    .flat_map(|p| {
                        [
                            descend(&p, &["Cache", "Cache_Data"]),
                            descend(&p, &["Code Cache"]),
                        ]
                    })
                    .flatten();
                let firefox = local(&["Mozilla", "Firefox", "Profiles"])
                    .iter()
                    .flat_map(|p| subfolders(p))
                    .filter_map(|p| descend(&p, &["cache2", "entries"]))
                    .collect::<Vec<_>>();
                chromium.chain(firefox).collect()
            }
            Area::UpdateDownloads => [
                descend(&self.windows, &["SoftwareDistribution", "Download"]),
                descend(&self.windows, &["SoftwareDistribution.rmm-old"]),
            ]
            .into_iter()
            .flatten()
            .collect(),
            Area::RecycleBin => self
                .recycle_bin
                .iter()
                .flat_map(|p| subfolders(p))
                .collect(),
        }
    }
}

/// A folder that is not a link.
fn is_folder(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// `base/names…`, if every step is a real folder.
fn descend(base: &Path, names: &[&str]) -> Option<PathBuf> {
    let mut p = base.to_owned();
    for n in names {
        p.push(n);
        if !is_folder(&p) {
            return None;
        }
    }
    Some(p)
}

fn entries(dir: &Path) -> impl Iterator<Item = std::fs::DirEntry> + use<> {
    std::fs::read_dir(dir).into_iter().flatten().flatten()
}

fn subfolders(dir: &Path) -> Vec<PathBuf> {
    entries(dir)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect()
}

/// What a run did, or with `preview` would do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// Files deleted.
    pub files: u64,
    /// Their size in bytes.
    pub bytes: u64,
    /// Old files that stayed: in use, read-only or protected.
    pub kept: u64,
    /// Time ran out before every file was looked at.
    pub cut_short: bool,
}

/// How to clean.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Only files older than this, and than [`Area::min_days`].
    pub days: u32,
    /// Count, but delete nothing.
    pub preview: bool,
    /// Stop looking for more files then.
    pub deadline: Instant,
}

/// Cleans on a thread of its own, one run at a time, so that a caller gets its
/// answer soon after the deadline.
#[derive(Debug, Clone)]
pub struct Cleaner {
    roots: Roots,
    busy: Arc<AtomicBool>,
}

/// Marks the cleaner free again when a run ends, however it ends.
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Cleaner {
    /// Cleans the areas below `roots`.
    pub fn new(roots: Roots) -> Self {
        Self {
            roots,
            busy: Arc::default(),
        }
    }

    /// Delete the old files of `area`. Files that cannot be deleted are
    /// counted, not an error. Nothing is deleted after the deadline.
    pub fn clean(&self, area: Area, opts: Options) -> Result<Cleaned, PlatformError> {
        let roots = self.roots.clone();
        self.run(opts.deadline + GRACE, move |so_far| {
            clean(&roots, area, opts, so_far)
        })
    }

    /// Wait for `job` until `end`, then answer with what it had done so far.
    fn run<F>(&self, end: Instant, job: F) -> Result<Cleaned, PlatformError>
    where
        F: FnOnce(&Mutex<Cleaned>) -> Result<Cleaned, PlatformError> + Send + 'static,
    {
        if self.busy.swap(true, Ordering::AcqRel) {
            return Err(PlatformError::Refused(
                "an earlier cleaning has not ended yet; try again later".into(),
            ));
        }
        let busy = Busy(self.busy.clone());
        let so_far = Arc::new(Mutex::new(Cleaned::default()));
        let (tx, rx) = mpsc::channel();
        let shared = so_far.clone();
        std::thread::Builder::new()
            .name("clean".into())
            .spawn(move || {
                let result = job(&shared);
                // Free before the answer, so that the next step can start.
                drop(busy);
                let _ = tx.send(result);
            })
            .map_err(|e| PlatformError::Os(e.to_string()))?;
        match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Ok(Cleaned {
                cut_short: true,
                ..*so_far.lock().unwrap_or_else(PoisonError::into_inner)
            }),
            Err(RecvTimeoutError::Disconnected) => {
                Err(PlatformError::Os("the cleaning stopped early".into()))
            }
        }
    }
}

struct Run<'a> {
    cutoff: SystemTime,
    opts: Options,
    done: Cleaned,
    so_far: &'a Mutex<Cleaned>,
}

fn clean(
    roots: &Roots,
    area: Area,
    opts: Options,
    so_far: &Mutex<Cleaned>,
) -> Result<Cleaned, PlatformError> {
    let days = opts.days.max(area.min_days());
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(u64::from(days) * 86_400))
        .ok_or_else(|| PlatformError::Refused("the age is out of range".into()))?;
    let mut run = Run {
        cutoff,
        opts,
        done: Cleaned::default(),
        so_far,
    };
    for root in roots.folders(area) {
        if area == Area::RecycleBin {
            run.recycled(&root);
        } else {
            run.tree(&root, &root, Some(cutoff), 0);
        }
    }
    Ok(run.done)
}

impl Run<'_> {
    fn late(&mut self) -> bool {
        self.done.cut_short |= Instant::now() >= self.opts.deadline;
        self.done.cut_short
    }

    /// Delete the files under `dir` that did not change since `cutoff`
    /// (`None`: whatever their age).
    fn tree(&mut self, root: &Path, dir: &Path, cutoff: Option<SystemTime>, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for e in entries(dir) {
            if self.late() {
                return;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                self.tree(root, &e.path(), cutoff, depth + 1);
            } else if t.is_file() {
                self.file(root, &e.path(), cutoff);
            }
        }
    }

    fn file(&mut self, root: &Path, path: &Path, cutoff: Option<SystemTime>) {
        // Leave new files alone without opening them.
        let looked = std::fs::symlink_metadata(path);
        if !looked.is_ok_and(|m| cutoff.is_none_or(|c| older(&m, c))) {
            return;
        }
        match remove(path, root, Kind::File, cutoff, self.opts) {
            Ok(size) => {
                self.done.files += 1;
                self.done.bytes += size;
            }
            // Time may have run out during this file.
            Err(_) if self.late() => {}
            Err(_) => self.done.kept += 1,
        }
        *self.so_far.lock().unwrap_or_else(PoisonError::into_inner) = self.done;
    }

    /// One user's bin. A deleted item is `$R<name>`, and `$I<name>` is a note
    /// that Windows writes at that moment, so the note's age is the time since
    /// the deletion.
    fn recycled(&mut self, bin: &Path) {
        for e in entries(bin) {
            if self.late() {
                return;
            }
            let name = e.file_name();
            let Some(rest) = name.to_str().and_then(|n| n.strip_prefix("$I")) else {
                continue;
            };
            let old = e.metadata().is_ok_and(|m| older(&m, self.cutoff));
            if !old || !e.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let item = bin.join(format!("$R{rest}"));
            if is_folder(&item) {
                self.tree(bin, &item, None, 0);
                if !self.opts.preview {
                    remove_folders(bin, &item, self.opts, 0);
                }
            } else if item.symlink_metadata().is_ok() {
                self.file(bin, &item, None);
            }
            // Without its note an item that stayed would be invisible, so the
            // item must be known to be gone.
            let gone = item
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            if !self.opts.preview && gone {
                let _ = remove(&e.path(), bin, Kind::File, Some(self.cutoff), self.opts);
            }
        }
    }
}

/// Delete the empty folders of a recycled folder, and then itself.
fn remove_folders(root: &Path, dir: &Path, opts: Options, depth: usize) {
    if depth > MAX_DEPTH || Instant::now() >= opts.deadline {
        return;
    }
    for p in subfolders(dir) {
        remove_folders(root, &p, opts, depth + 1);
    }
    let _ = remove(dir, root, Kind::Folder, None, opts);
}

/// Neither created nor written since `cutoff`. An unpacked file can carry an
/// old write time, so both count.
fn older(m: &std::fs::Metadata, cutoff: SystemTime) -> bool {
    let before = |t: std::io::Result<SystemTime>| t.is_ok_and(|t| t < cutoff);
    // Tests elsewhere cannot set a creation time.
    before(m.modified()) && (cfg!(not(windows)) || before(m.created()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Folder,
}

fn stays(why: &str) -> std::io::Error {
    std::io::Error::other(why.to_owned())
}

/// Whether `path` is below `root`. Both are real paths; Windows ignores case.
#[cfg_attr(not(windows), allow(dead_code))]
fn below(path: &OsStr, root: &OsStr) -> bool {
    let (path, root) = (path.as_encoded_bytes(), root.as_encoded_bytes());
    path.len() > root.len() + 1
        && path[..root.len()].eq_ignore_ascii_case(root)
        && path[root.len()] == b'\\'
}

/// Delete one file or empty folder, or with `preview` only check it. Returns
/// its size. After the deadline it deletes nothing.
#[cfg(windows)]
fn remove(
    path: &Path,
    root: &Path,
    kind: Kind,
    cutoff: Option<SystemTime>,
    opts: Options,
) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use ::windows::Win32::Foundation::HANDLE;
    use ::windows::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileDispositionInfo, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFinalPathNameByHandleW,
        SetFileInformationByHandle,
    };

    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
    if kind == Kind::Folder {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
    }
    // Sharing nothing makes the open fail when a program has the file open. A
    // preview must not get in a program's way, so it shares everything.
    let (access, share) = if opts.preview {
        let all = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        (FILE_READ_ATTRIBUTES, all.0)
    } else {
        (FILE_READ_ATTRIBUTES | DELETE, 0)
    };
    let f = std::fs::OpenOptions::new()
        .access_mode(access.0)
        .share_mode(share)
        .custom_flags(flags.0)
        .open(path)?;
    let m = f.metadata()?;
    let right_kind = match kind {
        Kind::File => m.is_file(),
        Kind::Folder => m.is_dir(),
    };
    if !right_kind || m.permissions().readonly() && kind == Kind::File {
        return Err(stays("not a plain file or folder"));
    }
    if cutoff.is_some_and(|c| !older(&m, c)) {
        return Err(stays("changed just now"));
    }
    let handle = HANDLE(f.as_raw_handle());
    let mut buf = vec![0u16; 32 * 1024];
    // SAFETY: `f` keeps the handle open, and the buffer is writable for its
    // whole length.
    let n = unsafe {
        GetFinalPathNameByHandleW(handle, &mut buf, GETFINALPATHNAMEBYHANDLE_FLAGS(0)) as usize
    };
    if n == 0 || n >= buf.len() {
        return Err(stays("its real path cannot be read"));
    }
    let real = std::ffi::OsString::from_wide(&buf[..n]);
    if !below(&real, root.as_os_str()) {
        return Err(stays("it is somewhere else"));
    }
    // Opening it can have taken a while.
    if Instant::now() >= opts.deadline {
        return Err(stays("time ran out"));
    }
    if !opts.preview {
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        let size = std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32;
        // SAFETY: `f` keeps the handle open, and `info` is the structure that
        // this class expects, with its size.
        unsafe {
            SetFileInformationByHandle(
                handle,
                FileDispositionInfo,
                std::ptr::from_ref(&info).cast(),
                size,
            )
        }?;
    }
    Ok(m.len())
}

/// Only reached by tests: [`Roots::native`] has no folders here. It checks the
/// path and not a handle, so it is not safe against someone swapping folders.
#[cfg(not(windows))]
fn remove(
    path: &Path,
    root: &Path,
    kind: Kind,
    cutoff: Option<SystemTime>,
    opts: Options,
) -> std::io::Result<u64> {
    let m = std::fs::symlink_metadata(path)?;
    if (kind == Kind::Folder) != m.is_dir() || m.is_symlink() || m.permissions().readonly() {
        return Err(stays("not a plain file or folder"));
    }
    if cutoff.is_some_and(|c| !older(&m, c)) || !std::fs::canonicalize(path)?.starts_with(root) {
        return Err(stays("new, or somewhere else"));
    }
    if Instant::now() >= opts.deadline {
        return Err(stays("time ran out"));
    }
    match kind {
        _ if opts.preview => {}
        Kind::File => std::fs::remove_file(path)?,
        Kind::Folder => std::fs::remove_dir(path)?,
    }
    Ok(m.len())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File, FileTimes};

    use super::*;

    struct Disk(PathBuf);

    impl Drop for Disk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    impl Disk {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("rmm-clean-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for d in ["Windows/Temp", "Users", "Bin"] {
                fs::create_dir_all(dir.join(d)).expect("folder");
            }
            Self(fs::canonicalize(dir).expect("real path"))
        }

        fn at(&self, path: &str) -> PathBuf {
            path.split('/').fold(self.0.clone(), |p, n| p.join(n))
        }

        /// A file of 10 bytes, last changed `days` ago.
        fn file(&self, path: &str, days: u64) -> PathBuf {
            let p = self.at(path);
            fs::create_dir_all(p.parent().expect("parent")).expect("folder");
            fs::write(&p, "0123456789").expect("file");
            age(&p, days);
            p
        }

        fn clean(&self, area: Area, days: u32, preview: bool) -> Cleaned {
            let opts = options(days, preview, 60);
            self.cleaner().clean(area, opts).expect("clean")
        }

        fn cleaner(&self) -> Cleaner {
            let roots = Roots::new(&self.at("Windows"), &self.at("Users"), &self.at("Bin"));
            Cleaner::new(roots.expect("roots"))
        }
    }

    fn options(days: u32, preview: bool, seconds: u64) -> Options {
        Options {
            days,
            preview,
            deadline: Instant::now() + Duration::from_secs(seconds),
        }
    }

    fn age(p: &Path, days: u64) {
        let t = SystemTime::now() - Duration::from_secs(days * 86_400);
        let times = FileTimes::new().set_modified(t);
        #[cfg(windows)]
        let times = std::os::windows::fs::FileTimesExt::set_created(times, t);
        let f = File::options().write(true).open(p).expect("open");
        f.set_times(times).expect("times");
    }

    #[test]
    fn names_round_trip() {
        for a in Area::ALL {
            assert_eq!(Area::parse(a.as_str()), Some(a));
            assert!(a.min_days() >= 7);
        }
        assert_eq!(Area::parse("downloads"), None);
    }

    #[test]
    fn a_path_below_a_folder() {
        let is = |p: &str, r: &str| below(OsStr::new(p), OsStr::new(r));
        let root = r"\\?\C:\Users\ann\AppData\Local\Temp";
        assert!(is(r"\\?\C:\Users\ann\AppData\Local\TEMP\a\b.txt", root));
        for p in [
            root,
            r"\\?\C:\Users\ann\AppData\Local\Temp\",
            r"\\?\C:\Users\ann\AppData\Local\Temporary\b.txt",
            r"\\?\C:\Windows\System32\config\SAM",
            r"\\?\UNC\server\share\b.txt",
        ] {
            assert!(!is(p, root), "{p}");
        }
    }

    #[test]
    fn only_old_files_of_the_area_go() {
        let d = Disk::new("old");
        let gone = [
            d.file("Users/ann/AppData/Local/Temp/a.tmp", 8),
            d.file("Users/ann/AppData/Local/Temp/deep/er/b.tmp", 100),
            d.file("Users/bob/AppData/Local/Temp/c.tmp", 8),
        ];
        let stay = [
            d.file("Users/ann/AppData/Local/Temp/new.tmp", 6),
            d.file("Users/ann/AppData/Local/Temp/deep/new.tmp", 0),
            d.file("Users/ann/Documents/old.docx", 900),
            d.file("Users/ann/Downloads/old.zip", 900),
            d.file("Users/ann/AppData/Local/Other/old.dat", 900),
            d.file("Users/loose.tmp", 900),
            d.file("Windows/Temp/other-area.tmp", 900),
        ];
        // A preview counts the same and deletes nothing; a request for fewer
        // days than allowed is raised to the minimum.
        for preview in [true, false] {
            let r = d.clean(Area::UserTemp, 1, preview);
            assert_eq!((r.files, r.bytes, r.kept), (3, 30, 0), "{r:?}");
            assert_eq!(gone.iter().all(|p| p.exists()), preview);
        }
        assert!(stay.iter().all(|p| p.exists()));
        assert!(d.at("Users/ann/AppData/Local/Temp/deep/er").exists());
        assert_eq!(d.clean(Area::UserTemp, 7, false), Cleaned::default());
    }

    #[test]
    fn browser_caches_go_and_browser_data_stays() {
        let d = Disk::new("browser");
        let local = "Users/ann/AppData/Local";
        let caches = [
            "Google/Chrome/User Data/Default/Cache/Cache_Data/f_01",
            "Google/Chrome/User Data/Profile 1/Code Cache/js/x",
            "Microsoft/Edge/User Data/Default/Cache/Cache_Data/f_02",
            "Mozilla/Firefox/Profiles/ab.default/cache2/entries/9F",
        ]
        .map(|p| d.file(&format!("{local}/{p}"), 9));
        let data = [
            "Google/Chrome/User Data/Default/Login Data",
            "Google/Chrome/User Data/Default/Network/Cookies",
            "Google/Chrome/User Data/Local State",
            "Microsoft/Edge/User Data/Default/History",
            "Mozilla/Firefox/Profiles/ab.default/storage/x",
        ]
        .map(|p| d.file(&format!("{local}/{p}"), 900));
        assert_eq!(d.clean(Area::BrowserCache, 7, false).files, 4);
        assert!(caches.iter().all(|p| !p.exists()));
        assert!(data.iter().all(|p| p.exists()));
    }

    #[test]
    fn downloaded_updates_stay_for_a_month() {
        let d = Disk::new("updates");
        let base = "Windows/SoftwareDistribution";
        d.file(&format!("{base}/Download/x/old.cab"), 31);
        d.file(&format!("{base}.rmm-old/DataStore/old.edb"), 31);
        let stay = [
            d.file(&format!("{base}/Download/x/new.cab"), 29),
            d.file(&format!("{base}/DataStore/DataStore.edb"), 900),
        ];
        assert_eq!(d.clean(Area::UpdateDownloads, 7, false).files, 2);
        assert!(stay.iter().all(|p| p.exists()));
    }

    #[test]
    fn recycled_items_go_by_when_they_were_deleted() {
        let d = Disk::new("bin");
        // The documents themselves are old; only the note tells the deletion.
        let recent = [
            d.file("Bin/S-1-5-21-1/$RAAAAAA.docx", 900),
            d.file("Bin/S-1-5-21-1/$IAAAAAA.docx", 29),
        ];
        let old = [
            d.file("Bin/S-1-5-21-1/$RBBBBBB.docx", 0),
            d.file("Bin/S-1-5-21-1/$IBBBBBB.docx", 31),
            d.file("Bin/S-1-5-21-2/$RCCCCCC/sub/new.txt", 0),
            d.file("Bin/S-1-5-21-2/$ICCCCCC", 31),
        ];
        let odd = d.file("Bin/S-1-5-21-2/desktop.ini", 900);
        assert_eq!(d.clean(Area::RecycleBin, 1, true).files, 2);
        assert!(
            old.iter().all(|p| p.exists()),
            "a preview deleted something"
        );
        assert_eq!(d.clean(Area::RecycleBin, 1, false).files, 2);
        assert!(old.iter().all(|p| !p.exists()));
        assert!(!d.at("Bin/S-1-5-21-2/$RCCCCCC").exists());
        assert!(recent.iter().all(|p| p.exists()) && odd.exists());
    }

    #[test]
    fn no_time_left_deletes_nothing_more() {
        let d = Disk::new("late");
        let f = d.file("Windows/Temp/a.tmp", 9);
        let r = d.cleaner().clean(Area::WindowsTemp, options(7, false, 0));
        let r = r.expect("clean");
        assert!(r.cut_short && r.files == 0 && f.exists());
        // Also for a file that was already being looked at.
        let root = d.at("Windows/Temp");
        assert!(remove(&f, &root, Kind::File, None, options(7, false, 0)).is_err());
        assert!(f.exists());
    }

    #[test]
    fn a_run_answers_on_time_and_runs_do_not_overlap() {
        let d = Disk::new("ontime");
        let c = d.cleaner();
        let (go, wait) = mpsc::channel::<()>();
        let end = Instant::now() + Duration::from_millis(200);
        let r = c.run(end, move |so_far| {
            so_far.lock().expect("lock").files = 3;
            let _ = wait.recv();
            Ok(Cleaned::default())
        });
        let r = r.expect("an answer");
        assert!(r.cut_short && r.files == 3);
        assert!(c.clean(Area::WindowsTemp, options(7, true, 60)).is_err());
        go.send(()).expect("send");
        wait_until_free(&c);
        c.clean(Area::WindowsTemp, options(7, true, 60))
            .expect("free again");
    }

    fn wait_until_free(c: &Cleaner) {
        for _ in 0..100 {
            if !c.busy.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the run did not end");
    }

    #[cfg(windows)]
    #[test]
    fn a_run_ends_on_time_on_windows() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;

        use ::windows::Win32::Foundation::{ERROR_IO_PENDING, HANDLE};
        use ::windows::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
        use ::windows::Win32::System::IO::{DeviceIoControl, OVERLAPPED};
        use ::windows::Win32::System::Ioctl::FSCTL_REQUEST_BATCH_OPLOCK;

        let d = Disk::new("windows-ontime");
        let f = d.file("Windows/Temp/a.tmp", 9);
        let c = d.cleaner();
        let program = File::options()
            .read(true)
            .share_mode(7)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            .open(&f)
            .expect("open");
        // Windows writes to it when the file is closed, so it must stay.
        let state: &'static mut OVERLAPPED = Box::leak(Box::default());
        // SAFETY: `program` keeps the handle open, no buffers are passed, and
        // `state` is never freed.
        let asked = unsafe {
            DeviceIoControl(
                HANDLE(program.as_raw_handle()),
                FSCTL_REQUEST_BATCH_OPLOCK,
                None,
                0,
                None,
                0,
                None,
                Some(state),
            )
        };
        let pending = asked.expect_err("stays open").code();
        assert_eq!(pending, ERROR_IO_PENDING.to_hresult());

        let start = Instant::now();
        let r = c.clean(Area::WindowsTemp, options(7, false, 2));
        let r = r.expect("an answer");
        assert!(start.elapsed() < Duration::from_secs(20), "on time");
        assert!(r.cut_short && r.files == 0, "{r:?}");
        assert!(c.busy.load(Ordering::Acquire), "still at the file");
        assert!(c.clean(Area::WindowsTemp, options(7, false, 2)).is_err());

        drop(program);
        wait_until_free(&c);
        assert!(f.exists(), "deleted after the deadline");
        let r = c.clean(Area::WindowsTemp, options(7, false, 60));
        assert_eq!(r.expect("clean").files, 1);
        assert!(!f.exists());
    }

    /// Make `link` lead to the folder `to`, the way a user without special
    /// rights can.
    fn link(link: &Path, to: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, link).expect("link");
        #[cfg(windows)]
        {
            let ok = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([link, to])
                .status()
                .is_ok_and(|s| s.success());
            assert!(ok, "mklink");
        }
    }

    #[test]
    fn links_are_not_followed() {
        let d = Disk::new("links");
        let precious = d.file("Windows/System32/precious.dll", 900);
        let system = d.at("Windows/System32");
        d.file("Users/ann/AppData/Local/Temp/a.tmp", 9);
        link(&d.at("Users/ann/AppData/Local/Temp/inside"), &system);
        // The whole Temp folder is a link.
        fs::create_dir_all(d.at("Users/eve/AppData/Local")).expect("folder");
        link(&d.at("Users/eve/AppData/Local/Temp"), &system);
        // So is a recycled folder, and one inside a recycled folder.
        d.file("Bin/S-1-5-21-1/$IAAAAAA", 31);
        link(&d.at("Bin/S-1-5-21-1/$RAAAAAA"), &system);
        d.file("Bin/S-1-5-21-1/$IBBBBBB", 31);
        d.file("Bin/S-1-5-21-1/$RBBBBBB/x.txt", 31);
        link(&d.at("Bin/S-1-5-21-1/$RBBBBBB/inside"), &system);
        assert_eq!(d.clean(Area::UserTemp, 7, false).files, 1);
        d.clean(Area::RecycleBin, 30, false);
        assert!(precious.exists());

        // Someone swapped a folder for a link after it was listed: the path
        // looks right, but the file is elsewhere.
        let root = d.at("Users/ann/AppData/Local/Temp");
        let trick = root.join("inside").join("precious.dll");
        assert!(trick.exists(), "the trick path must lead to the file");
        assert!(remove(&trick, &root, Kind::File, None, options(7, false, 60)).is_err());
        let empty = d.at("Windows/System32/empty");
        fs::create_dir(&empty).expect("folder");
        let trick = root.join("inside").join("empty");
        assert!(remove(&trick, &root, Kind::Folder, None, options(7, false, 60)).is_err());
        assert!(precious.exists() && empty.exists());
    }

    #[test]
    fn read_only_files_stay() {
        let d = Disk::new("readonly");
        let f = d.file("Windows/Temp/keep.tmp", 9);
        let mut p = fs::metadata(&f).expect("metadata").permissions();
        p.set_readonly(true);
        fs::set_permissions(&f, p.clone()).expect("read-only");
        let r = d.clean(Area::WindowsTemp, 7, false);
        assert_eq!((r.files, r.kept), (0, 1));
        assert!(f.exists());
        #[cfg(windows)]
        {
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            fs::set_permissions(&f, p).expect("writable");
        }
    }

    #[cfg(windows)]
    #[test]
    fn files_in_use_stay() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Disk::new("inuse");
        let f = d.file("Windows/Temp/log.tmp", 9);
        // Even when the program would allow others to delete it.
        let open = File::options()
            .read(true)
            .share_mode(7)
            .open(&f)
            .expect("open");
        let r = d.clean(Area::WindowsTemp, 7, false);
        assert_eq!((r.files, r.kept), (0, 1));
        assert!(f.exists());
        drop(open);
        assert_eq!(d.clean(Area::WindowsTemp, 7, false).files, 1);
    }

    #[cfg(windows)]
    #[test]
    fn this_computer_has_the_folders() {
        let r = Roots::native().expect("roots");
        assert!(is_folder(&r.profiles));
        assert_eq!(r.folders(Area::WindowsTemp).len(), 1);
        assert!(r.recycle_bin.is_some_and(|p| p.ends_with("$Recycle.Bin")));
    }
}
