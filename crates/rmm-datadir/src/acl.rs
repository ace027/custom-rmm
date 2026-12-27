//! Owner and DACL of single files and folders, always through a handle that
//! was opened without following links.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE, HLOCAL, LUID, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, IsWellKnownSid, LUID_AND_ATTRIBUTES,
    LookupPrivilegeValueW, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME,
    SE_TAKE_OWNERSHIP_NAME, SECURITY_ATTRIBUTES, SetKernelObjectSecurity, TOKEN_ADJUST_PRIVILEGES,
    TOKEN_PRIVILEGES, TOKEN_QUERY, WinBuiltinAdministratorsSid, WinLocalSystemSid,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_READ_ATTRIBUTES,
    GetFileInformationByHandle, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PCWSTR;

/// The data folder itself: owned by Administrators; full control for SYSTEM
/// and Administrators, inherited by what is created inside; nothing inherited
/// from `%ProgramData%`.
const ROOT_SDDL: &str = "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
/// A folder inside it: exactly what it would inherit from the root.
const DIR_SDDL: &str = "D:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)";
/// A file inside it: exactly what it would inherit from the root.
const FILE_SDDL: &str = "D:AI(A;ID;FA;;;SY)(A;ID;FA;;;BA)";

pub(crate) fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Security descriptor allocated by Windows, freed on drop.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: the pointer came from an API documented to allocate with
        // LocalAlloc and is freed exactly once, here.
        unsafe {
            LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

fn descriptor(sddl: &str) -> io::Result<Descriptor> {
    let sddl = wide(sddl.as_ref());
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `sddl` is NUL-terminated and outlives the call; `sd` is a valid
    // out pointer and what it receives is freed by `Descriptor`.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }?;
    Ok(Descriptor(sd))
}

/// Create `dir` already locked, so there is no moment at which another account
/// can reach it. Fails when anything has that name.
pub(crate) fn create_locked_dir(dir: &Path) -> io::Result<()> {
    let sd = descriptor(ROOT_SDDL)?;
    let attrs = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0.0,
        bInheritHandle: false.into(),
    };
    let path = wide(dir.as_os_str());
    // SAFETY: `path` is NUL-terminated; it, `attrs` and the descriptor held by
    // `sd` outlive the call.
    unsafe { CreateDirectoryW(PCWSTR(path.as_ptr()), Some(&attrs)) }?;
    Ok(())
}

/// One file or folder, opened without following links. Its owner and DACL are
/// read and set through the same handle, so it cannot be swapped in between.
#[derive(Debug)]
pub(crate) struct Entry {
    file: File,
    is_dir: bool,
    is_link: bool,
}

impl Entry {
    /// Open to inspect and to replace the DACL.
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        Self::open_with(path, READ_CONTROL.0 | WRITE_DAC.0)
    }

    /// Open to inspect and to read the contents.
    pub(crate) fn open_to_read(path: &Path) -> io::Result<Self> {
        Self::open_with(path, FILE_GENERIC_READ.0)
    }

    /// Copy the contents to a new file.
    pub(crate) fn copy_to(&self, to: &Path) -> io::Result<()> {
        let mut new = File::create_new(to)?;
        io::copy(&mut &self.file, &mut new)?;
        new.sync_all()
    }

    /// Open to replace the owner as well.
    pub(crate) fn open_root(path: &Path) -> io::Result<Self> {
        Self::open_with(path, READ_CONTROL.0 | WRITE_DAC.0 | WRITE_OWNER.0)
    }

    fn open_with(path: &Path, access: u32) -> io::Result<Self> {
        let file = OpenOptions::new()
            .access_mode(access | FILE_READ_ATTRIBUTES.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        let kind = file.metadata()?.file_type();
        Ok(Self {
            file,
            is_dir: kind.is_dir(),
            // Symbolic links and junctions, but not deduplicated or
            // compressed files, which are reparse points too.
            is_link: kind.is_symlink(),
        })
    }

    fn handle(&self) -> HANDLE {
        HANDLE(self.file.as_raw_handle())
    }

    pub(crate) fn is_dir(&self) -> bool {
        self.is_dir
    }

    pub(crate) fn is_link(&self) -> bool {
        self.is_link
    }

    /// Whether a file is reachable under another name too.
    pub(crate) fn is_hard_linked(&self) -> io::Result<bool> {
        if self.is_dir || self.is_link {
            return Ok(false);
        }
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is open for the life of `self` and `info` is a
        // valid out pointer.
        unsafe { GetFileInformationByHandle(self.handle(), &mut info) }?;
        Ok(info.nNumberOfLinks > 1)
    }

    /// Whether SYSTEM or Administrators owns it. Files made by a service or an
    /// elevated administrator qualify; nobody else can give files that owner.
    pub(crate) fn owner_is_trusted(&self) -> io::Result<bool> {
        let mut owner = PSID::default();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the handle has READ_CONTROL and both out pointers are valid;
        // `sd` is freed by `Descriptor`.
        unsafe {
            GetSecurityInfo(
                self.handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                None,
                None,
                Some(&mut sd),
            )
        }
        .ok()?;
        let _sd = Descriptor(sd);
        if owner.is_invalid() {
            return Ok(false);
        }
        // SAFETY: `owner` points into the descriptor kept alive by `_sd`.
        Ok(unsafe {
            IsWellKnownSid(owner, WinLocalSystemSid).as_bool()
                || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool()
        })
    }

    /// Apply the data folder's owner and DACL. Unlike `SetNamedSecurityInfoW`
    /// this does not reach into the contents, which the caller goes through
    /// one by one.
    pub(crate) fn lock_as_root(&self) -> io::Result<()> {
        self.set(
            ROOT_SDDL,
            OWNER_SECURITY_INFORMATION.0 | DACL_SECURITY_INFORMATION.0,
        )
    }

    /// Replace the DACL with what the entry inherits from the data folder.
    pub(crate) fn lock_as_content(&self) -> io::Result<()> {
        let sddl = if self.is_dir { DIR_SDDL } else { FILE_SDDL };
        self.set(sddl, DACL_SECURITY_INFORMATION.0)
    }

    fn set(&self, sddl: &str, what: u32) -> io::Result<()> {
        let sd = descriptor(sddl)?;
        // SAFETY: the handle has the access `what` needs and the descriptor
        // outlives the call.
        unsafe { SetKernelObjectSecurity(self.handle(), OBJECT_SECURITY_INFORMATION(what), sd.0) }?;
        Ok(())
    }
}

/// Privileges that let an administrator open and take over files whose DACL
/// shuts everyone out. Put back as they were on drop.
#[derive(Debug)]
pub(crate) struct Privileges {
    token: HANDLE,
    previous: Vec<TOKEN_PRIVILEGES>,
}

impl Privileges {
    pub(crate) fn enable() -> io::Result<Self> {
        let mut token = HANDLE::default();
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no
        // closing; `token` is a valid out pointer, closed on drop.
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
        }?;
        let mut held = Self {
            token,
            previous: Vec::new(),
        };
        for name in [SE_BACKUP_NAME, SE_RESTORE_NAME, SE_TAKE_OWNERSHIP_NAME] {
            let mut luid = LUID::default();
            // SAFETY: `name` is a NUL-terminated literal and `luid` a valid
            // out pointer; a null system name means this computer.
            unsafe { LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid) }?;
            let wanted = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            let mut before = TOKEN_PRIVILEGES::default();
            let mut len = 0u32;
            // SAFETY: the token allows adjusting and querying; `before` has
            // room for the one privilege asked for, and its size is passed.
            unsafe {
                AdjustTokenPrivileges(
                    held.token,
                    false,
                    Some(&wanted),
                    std::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
                    Some(&mut before),
                    Some(&mut len),
                )
            }?;
            // SAFETY: reads the calling thread's last error. The call above
            // succeeds even when the account does not hold the privilege.
            if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "must run as SYSTEM or an elevated administrator",
                ));
            }
            // Count 0 means that it was already enabled.
            if before.PrivilegeCount == 1 {
                held.previous.push(before);
            }
        }
        Ok(held)
    }
}

impl Drop for Privileges {
    fn drop(&mut self) {
        for before in &self.previous {
            // SAFETY: the token is still open and `before` is what the same
            // call returned earlier.
            let _ =
                unsafe { AdjustTokenPrivileges(self.token, false, Some(before), 0, None, None) };
        }
        // SAFETY: the token was opened by `enable` and is closed once, here.
        let _ = unsafe { CloseHandle(self.token) };
    }
}
