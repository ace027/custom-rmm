//! Installed programs from the uninstall keys of the machine.
//!
//! `Win32_Product` is never used: asking it can start a repair of every MSI
//! package. Programs installed for one user only are in that user's registry
//! and are not read.

use std::ffi::c_void;

use ::windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, WIN32_ERROR,
};
use ::windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_SAM_FLAGS,
    REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use ::windows::core::{PCWSTR, PWSTR, w};
use rmm_proto::software::{Program, ProgramList};

const UNINSTALL: PCWSTR = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall");
/// Longest registry key name, in UTF-16 units, plus NUL.
const KEY_NAME: usize = 256;
/// Longest text read, in UTF-16 units. A longer value counts as unreadable.
const TEXT: usize = 2048;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by `open` and is closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

type Read<T> = Result<T, WIN32_ERROR>;

fn missing(e: WIN32_ERROR) -> bool {
    e == ERROR_FILE_NOT_FOUND || e == ERROR_PATH_NOT_FOUND
}

/// `None` when there is no such key.
fn open(parent: HKEY, name: PCWSTR, view: REG_SAM_FLAGS) -> Read<Option<Key>> {
    let mut key = HKEY::default();
    // SAFETY: `name` is NUL-terminated and `key` a valid out pointer.
    let r = unsafe { RegOpenKeyExW(parent, name, None, KEY_READ | view, &mut key) };
    if missing(r) {
        return Ok(None);
    }
    r.ok().map_err(|_| r)?;
    Ok(Some(Key(key)))
}

/// A text value; `None` when it is missing.
fn text(key: &Key, name: PCWSTR) -> Read<Option<String>> {
    let mut buf = [0u16; TEXT];
    let mut size = (TEXT * 2) as u32;
    let mut kind = REG_VALUE_TYPE::default();
    // SAFETY: `buf` provides `size` writable bytes, and every pointer outlives
    // the call.
    let r = unsafe {
        RegGetValueW(
            key.0,
            PCWSTR::null(),
            name,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            Some(&mut kind),
            Some(buf.as_mut_ptr().cast::<c_void>()),
            Some(&mut size),
        )
    };
    if missing(r) {
        return Ok(None);
    }
    r.ok().map_err(|_| r)?;
    let units = buf.iter().position(|u| *u == 0).unwrap_or(TEXT);
    Ok(Some(String::from_utf16_lossy(&buf[..units])))
}

fn is_component(key: &Key) -> bool {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: `value` provides the 4 writable bytes `size` states.
    let r = unsafe {
        RegGetValueW(
            key.0,
            PCWSTR::null(),
            w!("SystemComponent"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast::<c_void>()),
            Some(&mut size),
        )
    };
    r.is_ok() && value == 1
}

/// The program of one uninstall key; `None` for what Windows hides as well:
/// entries without a name, parts of Windows, and updates of another entry.
fn program(key: &Key) -> Read<Option<Program>> {
    let Some(name) = text(key, w!("DisplayName"))? else {
        return Ok(None);
    };
    if is_component(key) || text(key, w!("ParentKeyName"))?.is_some_and(|p| !p.is_empty()) {
        return Ok(None);
    }
    Ok(Some(Program {
        name,
        // Some programs store a number here; that is as good as nothing.
        version: text(key, w!("DisplayVersion")).unwrap_or(None),
        publisher: text(key, w!("Publisher")).unwrap_or(None),
    }))
}

/// Every installed program, or why the list cannot be read.
pub(crate) fn collect() -> Result<ProgramList, String> {
    let failed = |e: WIN32_ERROR| format!("read the installed programs: {}", e.to_hresult());
    let mut found = Vec::new();
    let mut incomplete = false;
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let Some(root) = open(HKEY_LOCAL_MACHINE, UNINSTALL, view).map_err(failed)? else {
            continue;
        };
        for index in 0u32.. {
            let mut name = [0u16; KEY_NAME];
            let mut len = KEY_NAME as u32;
            // SAFETY: `name` provides `len` writable units.
            let r = unsafe {
                RegEnumKeyExW(
                    root.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if r == ERROR_NO_MORE_ITEMS {
                break;
            }
            r.ok().map_err(|_| failed(r))?;
            // `None`: removed since it was listed.
            match open(root.0, PCWSTR(name.as_ptr()), view)
                .and_then(|k| k.map_or(Ok(None), |k| program(&k)))
            {
                Ok(p) => found.extend(p),
                Err(_) => incomplete = true,
            }
        }
    }
    Ok(ProgramList::new(found, incomplete))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_read_on_this_machine() {
        let list = collect().expect("list");
        for p in &list.programs {
            println!("{p:?}");
        }
        assert!(!list.programs.is_empty());
        assert!(list.programs.iter().any(|p| p.version.is_some()));
        assert!(list.programs.iter().any(|p| p.publisher.is_some()));
        assert!(!list.incomplete, "an administrator may read every entry");
        let again = collect().expect("list");
        assert_eq!(list, again, "the same list twice");
    }
}
