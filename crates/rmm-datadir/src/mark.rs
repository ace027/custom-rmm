//! Which data folders were taken over from another account since the installer
//! last ran. Kept in HKLM, which only administrators can write.

use std::ffi::c_void;
use std::io;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6464KEY, RegDeleteKeyValueW,
    RegGetValueW, RegSetKeyValueW,
};
use windows::core::{PCWSTR, w};

use crate::acl::wide;

/// One value for each folder, named by its path.
const KEY: PCWSTR = w!("SOFTWARE\\RMM\\TakenOver");

pub(crate) fn set(root: &Path) -> io::Result<()> {
    let name = wide(root.as_os_str());
    let one = 1u32;
    // SAFETY: the key and `name` are NUL-terminated, and `one` provides the
    // four bytes that are passed as its size. All outlive the call.
    unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            KEY,
            PCWSTR(name.as_ptr()),
            REG_DWORD.0,
            Some((&raw const one).cast::<c_void>()),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .ok()?;
    Ok(())
}

pub(crate) fn is_set(root: &Path) -> io::Result<bool> {
    let name = wide(root.as_os_str());
    // SAFETY: the key and `name` are NUL-terminated and outlive the call, which
    // writes nothing without out pointers.
    let found = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            KEY,
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
            None,
            None,
            None,
        )
    };
    if found == ERROR_FILE_NOT_FOUND || found == ERROR_PATH_NOT_FOUND {
        return Ok(false);
    }
    found.ok()?;
    Ok(true)
}

pub(crate) fn clear(root: &Path) -> io::Result<()> {
    let name = wide(root.as_os_str());
    // SAFETY: the key and `name` are NUL-terminated and outlive the call.
    let gone = unsafe { RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, KEY, PCWSTR(name.as_ptr())) };
    if gone == ERROR_FILE_NOT_FOUND || gone == ERROR_PATH_NOT_FOUND {
        return Ok(());
    }
    gone.ok()?;
    Ok(())
}
