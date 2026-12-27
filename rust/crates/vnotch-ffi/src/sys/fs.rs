//! Win32 filesystem attribute and reparse-point inspection via `FindFirstFileW`.

use std::mem::zeroed;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use vnotch_core::VnCoreError;
use vnotch_core::seam::{FileEntryMeta, FileReparseInspector};
use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GetLastError, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};

/// Win32 `FindFirstFileW` implementation of [`FileReparseInspector`].
pub struct Win32ReparseInspector;

impl FileReparseInspector for Win32ReparseInspector {
    fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
        let trimmed = trim_trailing_seps_os(path);
        let mut wide: Vec<u16> = trimmed.as_os_str().encode_wide().collect();
        if wide.is_empty() || wide.contains(&0) {
            return Err(VnCoreError::InvalidArg("invalid Windows path"));
        }
        wide.push(0);

        // SAFETY: `WIN32_FIND_DATAW` is a plain POD C struct safe to zero-initialize.
        let mut data: WIN32_FIND_DATAW = unsafe { zeroed() };
        // SAFETY: `wide` is a NUL-terminated UTF-16 path and `data` is valid writable storage.
        let handle = unsafe { FindFirstFileW(wide.as_ptr(), &raw mut data) };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            // SAFETY: `GetLastError` reads the calling thread's last Win32 error code.
            let err = unsafe { GetLastError() };
            if err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND {
                return Ok(None);
            }
            return Err(VnCoreError::Failure(format!(
                "FindFirstFileW failed: {err}"
            )));
        }
        // SAFETY: `handle` is a valid find handle returned by `FindFirstFileW`.
        unsafe {
            let _ = FindClose(handle);
        }
        Ok(Some(FileEntryMeta {
            attributes: data.dwFileAttributes,
            reparse_tag: data.dwReserved0,
        }))
    }

    fn remove_entry(&self, path: &Path, is_directory: bool) -> Result<(), VnCoreError> {
        super::setup_fs::delete_entry_by_handle(path, is_directory).map(|_| ())
    }
}

fn trim_trailing_seps_os(path: &Path) -> &Path {
    let Some(s) = path.to_str() else {
        return path;
    };
    let mut trimmed = s;
    while trimmed.len() > 3 && matches!(trimmed.as_bytes().last(), Some(b'\\' | b'/')) {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    Path::new(trimmed)
}
