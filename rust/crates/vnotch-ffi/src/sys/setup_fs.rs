//! Win32 setup filesystem primitives: atomic verify-then-delete, known folders, admin token check, retry copy.

use std::ffi::c_void;
use std::fs::File;
use std::mem::{ManuallyDrop, size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::Duration;

use vnotch_core::VnCoreError;
use vnotch_core::seam::FileReparseInspector;
use vnotch_core::security::paths::{is_blocked_reparse_tag, is_reparse_point_attr};
use vnotch_core::setup::cleanup::AtomicVerifyDeleter;
use vnotch_core::setup::manifest::hash_reader_sha256_upper;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
    ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, GENERIC_READ, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE, MAX_PATH,
};
use windows_sys::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, SECURITY_MAX_SID_SIZE, WinBuiltinAdministratorsSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    CopyFileW, CreateFileW, DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_WRITE_ATTRIBUTES, FileAttributeTagInfo,
    FileBasicInfo, FileDispositionInfo, GetDriveTypeW, GetFileInformationByHandleEx, OPEN_EXISTING,
    SetFileAttributesW, SetFileInformationByHandle,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData,
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Programs, FOLDERID_RoamingAppData,
    FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows_sys::core::GUID;

const DRIVE_REMOTE: u32 = 4;

/// Encodes `s` as NUL-terminated UTF-16LE, rejecting interior NUL bytes.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `s` contains `\0`.
pub fn to_wide_null(s: &str) -> Result<Vec<u16>, VnCoreError> {
    if s.contains('\0') {
        return Err(VnCoreError::InvalidArg("string contains interior NUL"));
    }
    Ok(s.encode_utf16().chain(std::iter::once(0)).collect())
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an open Win32 handle owned exclusively by this guard.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Win32 atomic open (`FILE_SHARE_READ`) -> SHA-256 verify -> `FileDispositionInfo` deleter.
pub struct Win32AtomicVerifyDeleter;

impl AtomicVerifyDeleter for Win32AtomicVerifyDeleter {
    fn verify_and_delete(&self, path: &Path, expected_sha256: &str) -> Result<bool, VnCoreError> {
        let raw = path
            .to_str()
            .ok_or(VnCoreError::InvalidArg("path must be valid UTF-8"))?;
        let wide = to_wide_null(raw)?;
        let Some(handle) = open_for_verify_delete(&wide)? else {
            return Ok(true);
        };
        check_handle_reparse(handle.0)?;
        let actual_hex = hash_open_handle_upper(handle.0)?;
        if !actual_hex.eq_ignore_ascii_case(expected_sha256) {
            return Ok(false);
        }
        mark_handle_for_deletion(handle.0)?;
        Ok(true)
    }
}

fn open_raw_handle(wide: &[u16], access: u32, flags: u32) -> HANDLE {
    // SAFETY: `wide` is NUL-terminated and the flags request an ordinary Win32 file handle.
    unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ,
            null(),
            OPEN_EXISTING,
            flags,
            null_mut(),
        )
    }
}

fn open_for_verify_delete(wide: &[u16]) -> Result<Option<OwnedHandle>, VnCoreError> {
    let mut raw = open_raw_handle(
        wide,
        DELETE | GENERIC_READ | FILE_WRITE_ATTRIBUTES,
        FILE_FLAG_OPEN_REPARSE_POINT,
    );
    if (raw == INVALID_HANDLE_VALUE || raw.is_null())
        // SAFETY: Reads thread-local Win32 error code immediately after `CreateFileW`.
        && unsafe { GetLastError() } == ERROR_ACCESS_DENIED
    {
        raw = open_raw_handle(wide, DELETE | GENERIC_READ, FILE_FLAG_OPEN_REPARSE_POINT);
    }
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        // SAFETY: Reads thread-local Win32 error code immediately after `CreateFileW`.
        let code = unsafe { GetLastError() };
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        return Err(VnCoreError::Failure(format!(
            "Cannot lock installed file for safe deletion (win32={code})."
        )));
    }
    Ok(Some(OwnedHandle(raw)))
}

/// Deletes one file or empty directory through an open handle.
///
/// Opening with `FILE_FLAG_OPEN_REPARSE_POINT` keeps a replacement final entry from being
/// followed between validation and deletion. The caller is responsible for validating the path
/// and its ancestors before calling this function.
pub fn delete_entry_by_handle(path: &Path, is_directory: bool) -> Result<bool, VnCoreError> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    if wide.len() <= 1 || wide[..wide.len() - 1].contains(&0) {
        return Err(VnCoreError::InvalidArg("path contains an invalid NUL"));
    }
    let flags = FILE_FLAG_OPEN_REPARSE_POINT
        | if is_directory {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            0
        };
    let access = DELETE | FILE_WRITE_ATTRIBUTES | if is_directory { 0 } else { GENERIC_READ };
    let mut handle = open_raw_handle(&wide, access, flags);
    if (handle == INVALID_HANDLE_VALUE || handle.is_null())
        // SAFETY: Reads thread-local Win32 error code immediately after `CreateFileW`.
        && unsafe { GetLastError() } == ERROR_ACCESS_DENIED
    {
        handle = open_raw_handle(&wide, DELETE, flags);
    }
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        // SAFETY: Reads thread-local Win32 error code immediately after failed `CreateFileW`.
        let code = unsafe { GetLastError() };
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            return Ok(false);
        }
        return Err(VnCoreError::Failure(format!(
            "Cannot open entry for safe deletion (win32={code})."
        )));
    }
    let handle = OwnedHandle(handle);
    check_handle_reparse(handle.0)?;
    mark_handle_for_deletion(handle.0)?;
    Ok(true)
}

fn check_handle_reparse(handle: HANDLE) -> Result<(), VnCoreError> {
    // SAFETY: `FILE_ATTRIBUTE_TAG_INFO` is a plain POD struct safe to zero-initialize.
    let mut info: FILE_ATTRIBUTE_TAG_INFO = unsafe { zeroed() };
    let size = u32::try_from(size_of::<FILE_ATTRIBUTE_TAG_INFO>()).unwrap_or(8);
    // SAFETY: `handle` is an open file handle and `info` has `size` writable bytes.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileAttributeTagInfo,
            (&raw mut info).cast::<c_void>(),
            size,
        )
    };
    if ok == 0 {
        return Err(VnCoreError::Failure(
            "GetFileInformationByHandleEx failed".to_owned(),
        ));
    }
    if is_reparse_point_attr(info.FileAttributes) && is_blocked_reparse_tag(info.ReparseTag) {
        return Err(VnCoreError::Failure(
            "Refusing to delete blocked reparse point.".to_owned(),
        ));
    }
    Ok(())
}

fn hash_open_handle_upper(handle: HANDLE) -> Result<String, VnCoreError> {
    // SAFETY: `handle` is an open `GENERIC_READ` file handle owned by `OwnedHandle`; `ManuallyDrop`
    // ensures `File::drop` does not close `handle` before `SetFileInformationByHandle`.
    let mut file = ManuallyDrop::new(unsafe { File::from_raw_handle(handle as RawHandle) });
    hash_reader_sha256_upper(&mut *file)
}

fn clear_readonly_on_handle(handle: HANDLE) -> bool {
    // SAFETY: `FILE_BASIC_INFO` is plain POD safe to zero-initialize.
    let mut basic: FILE_BASIC_INFO = unsafe { zeroed() };
    let size = u32::try_from(size_of::<FILE_BASIC_INFO>()).unwrap_or(40);
    // SAFETY: `handle` is open and `basic` has `size` writable bytes.
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut basic).cast::<c_void>(),
            size,
        )
    } == 0
        || (basic.FileAttributes & FILE_ATTRIBUTE_READONLY) == 0
    {
        return false;
    }
    let next_attrs = basic.FileAttributes & !FILE_ATTRIBUTE_READONLY;
    basic.FileAttributes = if next_attrs == 0 {
        FILE_ATTRIBUTE_NORMAL
    } else {
        next_attrs
    };
    // SAFETY: `handle` and `basic` are valid for `SetFileInformationByHandle(FileBasicInfo)`.
    unsafe {
        SetFileInformationByHandle(
            handle,
            FileBasicInfo,
            (&raw const basic).cast::<c_void>(),
            size,
        ) != 0
    }
}

fn mark_handle_for_deletion(handle: HANDLE) -> Result<(), VnCoreError> {
    let disp = FILE_DISPOSITION_INFO { DeleteFile: true };
    let size = u32::try_from(size_of::<FILE_DISPOSITION_INFO>()).unwrap_or(1);
    // SAFETY: `handle` was opened with `DELETE` access and `disp` is valid `FILE_DISPOSITION_INFO`.
    let mut ok = unsafe {
        SetFileInformationByHandle(handle, FileDispositionInfo, (&raw const disp).cast(), size)
    };
    if ok == 0
        // SAFETY: Reads thread-local Win32 error code immediately after `SetFileInformationByHandle`.
        && unsafe { GetLastError() } == ERROR_ACCESS_DENIED
        && clear_readonly_on_handle(handle)
    {
        // SAFETY: Read-only bit cleared on `handle`; retrying `FileDispositionInfo`.
        ok = unsafe {
            SetFileInformationByHandle(handle, FileDispositionInfo, (&raw const disp).cast(), size)
        };
    }
    if ok == 0 {
        // SAFETY: Reads thread-local Win32 error code immediately after failure.
        let code = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "Cannot delete verified installed file (win32={code})."
        )));
    }
    Ok(())
}

/// Returns `true` when `root` (`X:\`) is a mapped network drive (`DRIVE_REMOTE`).
#[must_use]
pub fn is_network_drive(root: &str) -> bool {
    let Ok(wide) = to_wide_null(root) else {
        return false;
    };
    // SAFETY: `wide` is a NUL-terminated UTF-16 root string.
    unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_REMOTE }
}

/// Returns `true` if the current process token is a member of `BUILTIN\Administrators`.
#[must_use]
pub fn is_running_as_administrator() -> bool {
    let mut sid_buf = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut sid_size = u32::try_from(sid_buf.len()).unwrap_or(68);
    // SAFETY: `sid_buf` has `SECURITY_MAX_SID_SIZE` writable bytes for `CreateWellKnownSid`.
    let ok_sid = unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            null_mut(),
            sid_buf.as_mut_ptr().cast::<c_void>(),
            &raw mut sid_size,
        )
    };
    if ok_sid == 0 {
        return false;
    }
    let mut is_member = 0i32;
    // SAFETY: `sid_buf` holds an initialized SID and `is_member` is valid writable storage.
    let ok_chk = unsafe {
        CheckTokenMembership(
            null_mut(),
            sid_buf.as_mut_ptr().cast::<c_void>(),
            &raw mut is_member,
        )
    };
    ok_chk != 0 && is_member != 0
}

/// Resolves a Windows Known Folder path via `SHGetKnownFolderPath`.
#[must_use]
pub fn get_known_folder_path(folder_id: &GUID) -> Option<String> {
    let mut ptr: *mut u16 = null_mut();
    // SAFETY: `folder_id` is a valid GUID and `ptr` receives a `CoTaskMemAlloc` UTF-16 string.
    let hr = unsafe {
        SHGetKnownFolderPath(
            folder_id,
            KF_FLAG_DEFAULT.cast_unsigned(),
            null_mut(),
            &raw mut ptr,
        )
    };
    if hr < 0 || ptr.is_null() {
        return None;
    }
    let result = unsafe {
        // SAFETY: `SHGetKnownFolderPath` returns a NUL-terminated UTF-16 string up to `MAX_PATH * 16`.
        let mut len = 0usize;
        while len < (MAX_PATH as usize) * 16 && *ptr.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        CoTaskMemFree(ptr.cast::<c_void>());
        s
    };
    Some(result)
}

/// Snapshot of standard Windows user and system directories used by setup & uninstall.
#[derive(Debug, Clone)]
pub struct KnownSetupFolders {
    /// `%WINDIR%`
    pub windows: String,
    /// `%ProgramFiles%`
    pub program_files: String,
    /// `%ProgramFiles(x86)%`
    pub program_files_x86: String,
    /// `%ProgramData%`
    pub program_data: String,
    /// `%LOCALAPPDATA%`
    pub local_app_data: String,
    /// `%APPDATA%`
    pub roaming_app_data: String,
    /// User Desktop folder.
    pub desktop: String,
    /// User Start Menu `Programs` folder.
    pub programs: String,
    /// `%USERPROFILE%`
    pub user_profile: String,
    /// `%TEMP%`
    pub temp_dir: String,
}

/// Queries standard Windows directories using `SHGetKnownFolderPath` and `std::env::temp_dir`.
#[must_use]
pub fn query_known_setup_folders() -> KnownSetupFolders {
    KnownSetupFolders {
        windows: get_known_folder_path(&FOLDERID_Windows).unwrap_or_default(),
        program_files: get_known_folder_path(&FOLDERID_ProgramFiles).unwrap_or_default(),
        program_files_x86: get_known_folder_path(&FOLDERID_ProgramFilesX86).unwrap_or_default(),
        program_data: get_known_folder_path(&FOLDERID_ProgramData).unwrap_or_default(),
        local_app_data: get_known_folder_path(&FOLDERID_LocalAppData).unwrap_or_default(),
        roaming_app_data: get_known_folder_path(&FOLDERID_RoamingAppData).unwrap_or_default(),
        desktop: get_known_folder_path(&FOLDERID_Desktop).unwrap_or_default(),
        programs: get_known_folder_path(&FOLDERID_Programs).unwrap_or_default(),
        user_profile: get_known_folder_path(&FOLDERID_Profile).unwrap_or_default(),
        temp_dir: std::env::temp_dir().to_string_lossy().into_owned(),
    }
}

/// Copies `src` to `dst` with backoff retries on Win32 sharing/lock violations (`32`/`33`).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if copying fails after `max_retries` or with a fatal error.
pub fn copy_file_with_retry(src: &Path, dst: &Path, max_retries: usize) -> Result<(), VnCoreError> {
    copy_file_with_delay(src, dst, max_retries, &mut |ms| {
        thread::sleep(Duration::from_millis(ms));
        true
    })
    .map_err(|code| VnCoreError::Failure(format!("CopyFileW failed (win32={code})")))
}

pub(crate) fn copy_file_with_delay(
    src: &Path,
    dst: &Path,
    max_retries: usize,
    delay: &mut dyn FnMut(u64) -> bool,
) -> Result<(), u32> {
    let src_w = to_wide_null(&src.to_string_lossy()).map_err(|_| 87u32)?;
    let dst_w = to_wide_null(&dst.to_string_lossy()).map_err(|_| 87u32)?;
    if max_retries > 100 {
        return Err(87);
    }
    for attempt in 0..=max_retries {
        // SAFETY: The path buffers are NUL-terminated and valid during the call.
        if unsafe { CopyFileW(src_w.as_ptr(), dst_w.as_ptr(), 0) } != 0 {
            return Ok(());
        }
        // SAFETY: Reads the error immediately after CopyFileW.
        let code = unsafe { GetLastError() };
        if !matches!(code, ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) || attempt >= max_retries
        {
            return Err(code);
        }
        if !delay(800 * u64::try_from(attempt + 1).unwrap_or(1)) {
            return Err(1223);
        }
    }
    Err(1)
}

/// Clears read-only attributes on `target` if present and restores `saved` over `target`.
///
/// # Errors
/// Returns [`VnCoreError`] on path encoding or Win32 copy failure.
pub fn restore_backup_clear_readonly(saved: &Path, target: &Path) -> Result<(), VnCoreError> {
    let saved_w = to_wide_null(&saved.to_string_lossy())?;
    let target_w = to_wide_null(&target.to_string_lossy())?;
    if let Some(meta) = crate::sys::fs::Win32ReparseInspector.inspect_entry(target)? {
        if is_reparse_point_attr(meta.attributes) {
            return Err(VnCoreError::Failure(
                "Refusing to restore backup over a reparse point.".to_owned(),
            ));
        }
        // SAFETY: `target_w` is NUL-terminated and verified non-reparse; resets read-only bit.
        unsafe {
            let _ = SetFileAttributesW(target_w.as_ptr(), FILE_ATTRIBUTE_NORMAL);
        }
    }
    // SAFETY: `saved_w` and `target_w` are NUL-terminated UTF-16 paths.
    if unsafe { CopyFileW(saved_w.as_ptr(), target_w.as_ptr(), 0) } == 0 {
        // SAFETY: Reads thread-local Win32 error immediately after `CopyFileW`.
        let code = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "Failed to restore backup file (win32={code})"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use vnotch_core::setup::manifest::hash_file_sha256_upper;

    use super::*;
    use crate::sys::fs::Win32ReparseInspector;

    #[test]
    fn atomic_verify_deleter_deletes_matching_and_preserves_modified() {
        let base = std::env::temp_dir().join(format!("vnotch-ffidel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let file_a = base.join("a.bin");
        let file_b = base.join("b.bin");
        fs::write(&file_a, b"alpha").unwrap();
        fs::write(&file_b, b"beta").unwrap();
        let sha_a = hash_file_sha256_upper(&file_a, &Win32ReparseInspector).unwrap();

        assert!(
            Win32AtomicVerifyDeleter
                .verify_and_delete(&file_a, &sha_a)
                .unwrap()
        );
        assert!(!file_a.exists());
        assert!(
            !Win32AtomicVerifyDeleter
                .verify_and_delete(&file_b, &sha_a)
                .unwrap()
        );
        assert!(file_b.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn handle_delete_removes_files_and_empty_directories() {
        let base = std::env::temp_dir().join(format!("vnotch-handle-del-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let file = base.join("file.bin");
        let empty = base.join("empty");
        fs::write(&file, b"payload").unwrap();
        fs::create_dir(&empty).unwrap();

        assert!(delete_entry_by_handle(&file, false).unwrap());
        assert!(!file.exists());
        assert!(delete_entry_by_handle(&empty, true).unwrap());
        assert!(!empty.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn known_folders_resolve_non_empty_paths() {
        let folders = query_known_setup_folders();
        assert_ne!(folders.windows, "");
        assert_ne!(folders.local_app_data, "");
        assert_ne!(folders.roaming_app_data, "");
        assert!(!is_network_drive(&folders.windows[..3]));
    }
}
