//! Win32 setup filesystem primitives: atomic verify-then-delete, known folders, admin token check, retry copy.

use std::ffi::c_void;
use std::fs::File;
use std::io::Seek;
use std::mem::{ManuallyDrop, size_of, zeroed};
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::{Component, Path, PathBuf};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::Duration;

use vnotch_core::VnCoreError;
use vnotch_core::security::paths::{is_blocked_reparse_tag, is_reparse_point_attr};
use vnotch_core::setup::cleanup::AtomicVerifyDeleter;
use vnotch_core::setup::manifest::hash_reader_sha256_upper;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND,
    ERROR_LOCK_VIOLATION, ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, GENERIC_READ,
    GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree, MAX_PATH,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE,
    WinBuiltinAdministratorsSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CopyFileW, CreateDirectoryW, CreateFileW, DELETE,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
    FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, FileAttributeTagInfo, FileBasicInfo, FileDispositionInfo, GetDriveTypeW,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    OPEN_ALWAYS, OPEN_EXISTING, SetFileInformationByHandle, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData,
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Programs, FOLDERID_RoamingAppData,
    FOLDERID_Windows, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows_sys::core::GUID;

const DRIVE_REMOTE: u32 = 4;

/// Restrictive SDDL (`SYSTEM` + `BUILTIN\Administrators`, protected DACL) for elevated staging dirs.
pub const ELEVATED_DIR_SDDL: &str = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// Restricts default DLL resolution for the current process to `%SystemRoot%\System32`.
#[must_use]
pub fn set_default_dll_directories_system32() -> bool {
    // SAFETY: `SetDefaultDllDirectories` accepts `LOAD_LIBRARY_SEARCH_SYSTEM32` without pointers.
    unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) != 0 }
}

struct OwnedSecurityDescriptor(*mut c_void);

impl Drop for OwnedSecurityDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

fn build_sddl_security_descriptor(sddl: &str) -> Result<OwnedSecurityDescriptor, VnCoreError> {
    let sddl_w = to_wide_null(sddl)?;
    let mut raw: *mut c_void = null_mut();
    // SAFETY: `sddl_w` is NUL-terminated; `raw` receives the `LocalAlloc` descriptor.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_w.as_ptr(),
            SDDL_REVISION_1,
            &raw mut raw,
            null_mut(),
        )
    };
    if ok == 0 || raw.is_null() {
        return Err(VnCoreError::Failure(
            "Failed to build staging directory security descriptor".to_owned(),
        ));
    }
    Ok(OwnedSecurityDescriptor(raw))
}

/// Creates `path` with optional SDDL security descriptor, failing closed if `allow_existing` is `false`.
///
/// # Errors
/// Returns [`VnCoreError`] if path/SDDL encoding fails or `CreateDirectoryW` returns an error.
pub fn create_dir_with_sddl(
    path: &Path,
    sddl: Option<&str>,
    allow_existing: bool,
) -> Result<(), VnCoreError> {
    let wide = to_wide_null(&path.to_string_lossy())?;
    let sd = sddl.map(build_sddl_security_descriptor).transpose()?;
    let sa = sd.as_ref().map(|d| SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(24),
        lpSecurityDescriptor: d.0,
        bInheritHandle: 0,
    });
    let sa_ptr = sa.as_ref().map_or(null(), std::ptr::from_ref);
    // SAFETY: `wide` is NUL-terminated UTF-16 and `sa_ptr` is valid when non-null.
    if unsafe { CreateDirectoryW(wide.as_ptr(), sa_ptr) } == 0 {
        // SAFETY: Reads thread-local Win32 error immediately after `CreateDirectoryW`.
        let code = unsafe { GetLastError() };
        if !(allow_existing && code == ERROR_ALREADY_EXISTS) {
            return Err(VnCoreError::Failure(format!(
                "CreateDirectoryW failed (win32={code})"
            )));
        }
    }
    Ok(())
}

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
        let Some(pinned) = pin_safe_ancestors(path, WalkScope::AncestorsBlockedReparse)? else {
            return Ok(true);
        };
        let raw = path
            .to_str()
            .ok_or(VnCoreError::InvalidArg("path must be valid UTF-8"))?;
        let wide = to_wide_null(raw)?;
        let Some(handle) = open_for_verify_delete(&wide)? else {
            return Ok(true);
        };
        check_handle_reparse(handle.0)?;
        verify_child_under_pinned(handle.0, &pinned)?;
        let actual_hex = hash_open_handle_upper(handle.0)?;
        if !actual_hex.eq_ignore_ascii_case(expected_sha256) {
            return Ok(false);
        }
        mark_handle_for_deletion(handle.0)?;
        Ok(true)
    }

    fn remove_empty_dir(&self, path: &Path) -> Result<bool, VnCoreError> {
        delete_entry_by_handle(path, true)
    }
}

fn open_raw_handle_with_share(wide: &[u16], access: u32, flags: u32, share: u32) -> HANDLE {
    // SAFETY: `wide` is NUL-terminated and the flags request an ordinary Win32 file handle.
    unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            share,
            null(),
            OPEN_EXISTING,
            flags,
            null_mut(),
        )
    }
}

fn open_raw_handle(wide: &[u16], access: u32, flags: u32) -> HANDLE {
    open_raw_handle_with_share(wide, access, flags, FILE_SHARE_READ)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WalkScope {
    AncestorsBlockedReparse,
    FullChainAnyReparse,
}

pub(crate) struct PinnedAncestors {
    _handles: Vec<OwnedHandle>,
    last_final: Option<String>,
}

fn final_path_dos(handle: HANDLE) -> Result<String, VnCoreError> {
    let mut stack = [0u16; MAX_PATH as usize];
    // SAFETY: `stack` has `MAX_PATH` writable UTF-16 code units.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            handle,
            stack.as_mut_ptr(),
            u32::try_from(stack.len()).unwrap_or(260),
            VOLUME_NAME_DOS,
        )
    };
    if len == 0 {
        return Err(VnCoreError::Failure(
            "GetFinalPathNameByHandleW failed".to_owned(),
        ));
    }
    if (len as usize) < stack.len() {
        return Ok(String::from_utf16_lossy(&stack[..len as usize]));
    }
    let mut heap = vec![0u16; (len as usize).saturating_add(1)];
    // SAFETY: `heap` has `len + 1` writable UTF-16 code units.
    let len2 = unsafe {
        GetFinalPathNameByHandleW(
            handle,
            heap.as_mut_ptr(),
            u32::try_from(heap.len()).unwrap_or(u32::MAX),
            VOLUME_NAME_DOS,
        )
    };
    if len2 == 0 || (len2 as usize) >= heap.len() {
        return Err(VnCoreError::Failure(
            "GetFinalPathNameByHandleW failed".to_owned(),
        ));
    }
    Ok(String::from_utf16_lossy(&heap[..len2 as usize]))
}

fn is_direct_child_final(parent_final: &str, child_final: &str) -> bool {
    let p = parent_final.trim_end_matches(['\\', '/']);
    child_final.len() > p.len() + 1
        && child_final
            .get(..p.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(p))
        && matches!(child_final.as_bytes().get(p.len()), Some(b'\\' | b'/'))
}

fn collect_walk_prefixes(path: &Path, include_leaf: bool) -> Result<Vec<PathBuf>, VnCoreError> {
    let mut prefixes = Vec::new();
    let mut cur = PathBuf::new();
    let mut has_root = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => cur.push(p.as_os_str()),
            Component::RootDir => {
                cur.push(Component::RootDir.as_os_str());
                has_root = true;
                prefixes.push(cur.clone());
            }
            Component::Normal(seg) => {
                if !has_root {
                    return Err(VnCoreError::InvalidArg("path must be rooted"));
                }
                cur.push(seg);
                prefixes.push(cur.clone());
            }
            Component::CurDir | Component::ParentDir => {
                return Err(VnCoreError::InvalidArg("relative path segment rejected"));
            }
        }
    }
    if !include_leaf && prefixes.len() > 1 {
        prefixes.pop();
    }
    Ok(prefixes)
}

fn open_pinned_component(
    comp: &Path,
    reject_any_reparse: bool,
) -> Result<Option<(OwnedHandle, String)>, VnCoreError> {
    let raw = comp
        .to_str()
        .ok_or(VnCoreError::InvalidArg("path must be valid UTF-8"))?;
    let wide = to_wide_null(raw)?;
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let handle = open_raw_handle_with_share(&wide, FILE_READ_ATTRIBUTES, flags, share);
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        // SAFETY: Reads thread-local Win32 error immediately after `CreateFileW`.
        let code = unsafe { GetLastError() };
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        return Err(VnCoreError::Failure(format!(
            "Cannot open ancestor handle (win32={code})."
        )));
    }
    let owned = OwnedHandle(handle);
    if reject_any_reparse {
        check_handle_no_reparse_any(owned.0)?;
    } else {
        check_handle_reparse(owned.0)?;
    }
    let resolved = final_path_dos(owned.0)?;
    Ok(Some((owned, resolved)))
}

pub(crate) fn pin_safe_ancestors(
    path: &Path,
    scope: WalkScope,
) -> Result<Option<PinnedAncestors>, VnCoreError> {
    let include_leaf = scope == WalkScope::FullChainAnyReparse;
    let reject_any = scope == WalkScope::FullChainAnyReparse;
    let prefixes = collect_walk_prefixes(path, include_leaf)?;
    let mut handles = Vec::with_capacity(prefixes.len());
    let mut prev_final: Option<String> = None;
    for (idx, comp) in prefixes.iter().enumerate() {
        let Some((owned, resolved)) = open_pinned_component(comp, reject_any)? else {
            return Ok(None);
        };
        if idx > 0
            && prev_final
                .as_deref()
                .is_some_and(|p| !is_direct_child_final(p, &resolved))
        {
            return Err(VnCoreError::Failure(
                "Ancestor directory changed during path validation.".to_owned(),
            ));
        }
        prev_final = Some(resolved);
        handles.push(owned);
    }
    Ok(Some(PinnedAncestors {
        _handles: handles,
        last_final: prev_final,
    }))
}

fn verify_child_under_pinned(handle: HANDLE, pinned: &PinnedAncestors) -> Result<(), VnCoreError> {
    let Some(parent_final) = pinned.last_final.as_deref() else {
        return Ok(());
    };
    let child_final = final_path_dos(handle)?;
    if !is_direct_child_final(parent_final, &child_final) {
        return Err(VnCoreError::Failure(
            "Target resolved outside pinned parent directory.".to_owned(),
        ));
    }
    Ok(())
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
///
/// # Errors
/// Returns [`VnCoreError`] if the path is invalid, traverses a blocked reparse point, or deletion fails.
pub fn delete_entry_by_handle(path: &Path, is_directory: bool) -> Result<bool, VnCoreError> {
    let Some(pinned) = pin_safe_ancestors(path, WalkScope::AncestorsBlockedReparse)? else {
        return Ok(false);
    };
    let wide = to_wide_null(
        path.to_str()
            .ok_or(VnCoreError::InvalidArg("path must be valid UTF-8"))?,
    )?;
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
    verify_child_under_pinned(handle.0, &pinned)?;
    mark_handle_for_deletion(handle.0)?;
    Ok(true)
}

fn read_handle_tag_info(handle: HANDLE) -> Result<FILE_ATTRIBUTE_TAG_INFO, VnCoreError> {
    // SAFETY: `FILE_ATTRIBUTE_TAG_INFO` is a plain POD struct safe to zero-initialize.
    let mut info: FILE_ATTRIBUTE_TAG_INFO = unsafe { zeroed() };
    let size = u32::try_from(size_of::<FILE_ATTRIBUTE_TAG_INFO>()).unwrap_or(8);
    // SAFETY: `handle` is an open file handle and `info` has `size` writable bytes.
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileAttributeTagInfo,
            (&raw mut info).cast::<c_void>(),
            size,
        )
    } == 0
    {
        return Err(VnCoreError::Failure(
            "GetFileInformationByHandleEx failed".to_owned(),
        ));
    }
    Ok(info)
}

fn check_handle_reparse(handle: HANDLE) -> Result<(), VnCoreError> {
    let info = read_handle_tag_info(handle)?;
    if is_reparse_point_attr(info.FileAttributes) && is_blocked_reparse_tag(info.ReparseTag) {
        return Err(VnCoreError::Failure(
            "Refusing to delete blocked reparse point.".to_owned(),
        ));
    }
    Ok(())
}

fn check_handle_no_reparse_any(handle: HANDLE) -> Result<(), VnCoreError> {
    let info = read_handle_tag_info(handle)?;
    if is_reparse_point_attr(info.FileAttributes) {
        return Err(VnCoreError::Failure(
            "Refusing to traverse reparse point.".to_owned(),
        ));
    }
    Ok(())
}

fn read_handle_link_count(handle: HANDLE) -> Result<u32, VnCoreError> {
    // SAFETY: `BY_HANDLE_FILE_INFORMATION` is a plain POD struct safe to zero-initialize.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    // SAFETY: `handle` is an open Win32 file handle and `info` is valid writable storage.
    if unsafe { GetFileInformationByHandle(handle, &raw mut info) } == 0 {
        // SAFETY: Reads thread-local Win32 error immediately after `GetFileInformationByHandle`.
        let code = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "GetFileInformationByHandle failed (win32={code})"
        )));
    }
    Ok(info.nNumberOfLinks)
}

fn check_handle_single_link(handle: HANDLE) -> Result<(), VnCoreError> {
    if read_handle_link_count(handle)? > 1 {
        return Err(VnCoreError::Failure(
            "Refusing to overwrite hardlinked target file.".to_owned(),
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

fn open_copy_dest_for_check(dst_w: &[u16]) -> Result<Option<(OwnedHandle, bool)>, u32> {
    let mut can_delete = true;
    let mut raw = open_raw_handle(
        dst_w,
        FILE_READ_ATTRIBUTES | DELETE | FILE_WRITE_ATTRIBUTES,
        FILE_FLAG_OPEN_REPARSE_POINT,
    );
    if (raw == INVALID_HANDLE_VALUE || raw.is_null())
        // SAFETY: Reads thread-local Win32 error immediately after `CreateFileW`.
        && unsafe { GetLastError() } == ERROR_ACCESS_DENIED
    {
        raw = open_raw_handle(
            dst_w,
            FILE_READ_ATTRIBUTES | DELETE,
            FILE_FLAG_OPEN_REPARSE_POINT,
        );
    }
    if (raw == INVALID_HANDLE_VALUE || raw.is_null())
        // SAFETY: Reads thread-local Win32 error immediately after `CreateFileW`.
        && unsafe { GetLastError() } == ERROR_ACCESS_DENIED
    {
        can_delete = false;
        raw = open_raw_handle(dst_w, FILE_READ_ATTRIBUTES, FILE_FLAG_OPEN_REPARSE_POINT);
    }
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        // SAFETY: Reads thread-local Win32 error immediately after `CreateFileW`.
        let code = unsafe { GetLastError() };
        return if code == ERROR_FILE_NOT_FOUND {
            Ok(None)
        } else {
            Err(code)
        };
    }
    Ok(Some((OwnedHandle(raw), can_delete)))
}

fn prepare_copy_destination(dst_w: &[u16], pin_dst: &PinnedAncestors) -> Result<(), u32> {
    let Some((handle, can_delete)) = open_copy_dest_for_check(dst_w)? else {
        return Ok(());
    };
    if check_handle_no_reparse_any(handle.0).is_err()
        || verify_child_under_pinned(handle.0, pin_dst).is_err()
    {
        return Err(ERROR_ACCESS_DENIED);
    }
    let Ok(links) = read_handle_link_count(handle.0) else {
        return Err(ERROR_ACCESS_DENIED);
    };
    if links > 1 && (!can_delete || mark_handle_for_deletion(handle.0).is_err()) {
        return Err(ERROR_ACCESS_DENIED);
    }
    Ok(())
}

fn pin_copy_endpoints(src: &Path, dst: &Path) -> Result<(PinnedAncestors, PinnedAncestors), u32> {
    let pin_src = match pin_safe_ancestors(src, WalkScope::FullChainAnyReparse) {
        Ok(Some(pinned)) => pinned,
        Ok(None) => return Err(ERROR_FILE_NOT_FOUND),
        Err(_) => return Err(ERROR_ACCESS_DENIED),
    };
    let pin_dst = match pin_safe_ancestors(dst, WalkScope::AncestorsBlockedReparse) {
        Ok(Some(pinned)) => pinned,
        Ok(None) => return Err(ERROR_PATH_NOT_FOUND),
        Err(_) => return Err(ERROR_ACCESS_DENIED),
    };
    Ok((pin_src, pin_dst))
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
    let (_pin_src, pin_dst) = pin_copy_endpoints(src, dst)?;
    for attempt in 0..=max_retries {
        let code = match prepare_copy_destination(&dst_w, &pin_dst) {
            Ok(()) => {
                // SAFETY: The path buffers are NUL-terminated and valid during the call.
                if unsafe { CopyFileW(src_w.as_ptr(), dst_w.as_ptr(), 0) } != 0 {
                    return Ok(());
                }
                // SAFETY: Reads the error immediately after CopyFileW.
                unsafe { GetLastError() }
            }
            Err(err_code) => err_code,
        };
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

fn open_restore_source(saved: &Path) -> Result<(PinnedAncestors, OwnedHandle), VnCoreError> {
    let pinned =
        pin_safe_ancestors(saved, WalkScope::AncestorsBlockedReparse)?.ok_or_else(|| {
            VnCoreError::Failure("Backup source directory does not exist.".to_owned())
        })?;
    let wide = to_wide_null(&saved.to_string_lossy())?;
    let raw = open_raw_handle(&wide, GENERIC_READ, FILE_FLAG_OPEN_REPARSE_POINT);
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        // SAFETY: Reads thread-local Win32 error immediately after `CreateFileW`.
        let code = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "Failed to open backup file (win32={code})"
        )));
    }
    let handle = OwnedHandle(raw);
    check_handle_no_reparse_any(handle.0)?;
    verify_child_under_pinned(handle.0, &pinned)?;
    Ok((pinned, handle))
}

fn clear_existing_target_readonly(
    target_w: &[u16],
    pinned: &PinnedAncestors,
) -> Result<(), VnCoreError> {
    let raw = open_raw_handle(
        target_w,
        FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
        FILE_FLAG_OPEN_REPARSE_POINT,
    );
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        // SAFETY: Reads thread-local Win32 error immediately after `CreateFileW`.
        let code = unsafe { GetLastError() };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        return Err(VnCoreError::Failure(format!(
            "Failed to inspect restore target (win32={code})"
        )));
    }
    let handle = OwnedHandle(raw);
    check_handle_no_reparse_any(handle.0)?;
    verify_child_under_pinned(handle.0, pinned)?;
    let _ = clear_readonly_on_handle(handle.0);
    Ok(())
}

fn copy_open_handles(src: &OwnedHandle, dst: &OwnedHandle) -> Result<(), VnCoreError> {
    // SAFETY: `src.0` and `dst.0` are valid open handles owned by `OwnedHandle`;
    // `ManuallyDrop` ensures `File::drop` does not double-close them.
    let mut src_file = ManuallyDrop::new(unsafe { File::from_raw_handle(src.0 as RawHandle) });
    // SAFETY: See safety comment above for `dst.0`.
    let mut dst_file = ManuallyDrop::new(unsafe { File::from_raw_handle(dst.0 as RawHandle) });
    dst_file
        .set_len(0)
        .and_then(|()| dst_file.rewind())
        .and_then(|()| std::io::copy(&mut *src_file, &mut *dst_file).map(|_| ()))
        .and_then(|()| dst_file.sync_all())
        .map_err(|e| VnCoreError::Failure(format!("Failed to restore backup file ({e})")))
}

fn write_restored_target(
    src_handle: &OwnedHandle,
    target_w: &[u16],
    pin_target: &PinnedAncestors,
) -> Result<(), VnCoreError> {
    // SAFETY: `target_w` is NUL-terminated; `OPEN_ALWAYS | FILE_FLAG_OPEN_REPARSE_POINT` avoids following reparse targets.
    let dst_raw = unsafe {
        CreateFileW(
            target_w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ,
            null(),
            OPEN_ALWAYS,
            FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if dst_raw == INVALID_HANDLE_VALUE || dst_raw.is_null() {
        // SAFETY: Reads thread-local Win32 error immediately after `CreateFileW`.
        let code = unsafe { GetLastError() };
        return Err(VnCoreError::Failure(format!(
            "Failed to restore backup file (win32={code})"
        )));
    }
    let dst_handle = OwnedHandle(dst_raw);
    check_handle_no_reparse_any(dst_handle.0)?;
    verify_child_under_pinned(dst_handle.0, pin_target)?;
    check_handle_single_link(dst_handle.0)?;
    copy_open_handles(src_handle, &dst_handle)
}

/// Clears read-only attributes on `target` if present and restores `saved` over `target`.
///
/// # Errors
/// Returns [`VnCoreError`] on path encoding or Win32 copy failure.
pub fn restore_backup_clear_readonly(saved: &Path, target: &Path) -> Result<(), VnCoreError> {
    let (_pin_saved, src_handle) = open_restore_source(saved)?;
    let pin_target = pin_safe_ancestors(target, WalkScope::AncestorsBlockedReparse)?
        .ok_or_else(|| VnCoreError::Failure("Restore target directory missing.".to_owned()))?;
    let target_w = to_wide_null(&target.to_string_lossy())?;
    clear_existing_target_readonly(&target_w, &pin_target)?;
    write_restored_target(&src_handle, &target_w, &pin_target)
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

    #[test]
    fn restore_backup_clears_readonly_and_rejects_traversal() {
        let base = std::env::temp_dir().join(format!("vnotch-restore-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let saved = base.join("saved.json");
        let target = base.join("target.json");
        fs::write(&saved, b"{\"ok\":true}").unwrap();
        fs::write(&target, b"old").unwrap();
        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&target, perms).unwrap();

        restore_backup_clear_readonly(&saved, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"ok\":true}");
        assert!(!fs::metadata(&target).unwrap().permissions().readonly());
        assert!(restore_backup_clear_readonly(&saved, &base.join("..").join("bad.json")).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn copy_file_unlinks_hardlink_and_restore_rejects_hardlink() {
        let base = std::env::temp_dir().join(format!("vnotch-hardlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let src = base.join("src.txt");
        let victim = base.join("victim.txt");
        let dst = base.join("dst.txt");
        fs::write(&src, b"new-payload").unwrap();
        fs::write(&victim, b"secret-original").unwrap();
        fs::hard_link(&victim, &dst).unwrap();

        copy_file_with_retry(&src, &dst, 1).unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"new-payload");
        assert_eq!(fs::read(&victim).unwrap(), b"secret-original");

        let restore_dst = base.join("restore_dst.txt");
        fs::hard_link(&victim, &restore_dst).unwrap();
        assert!(restore_backup_clear_readonly(&src, &restore_dst).is_err());
        assert_eq!(fs::read(&victim).unwrap(), b"secret-original");
        let _ = fs::remove_dir_all(&base);
    }
}
