//! Win32 process snapshot (`Toolhelp32`), image/AUMID resolution, and HKCU Run startup management.

use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};

use vnotch_core::VnCoreError;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

const STACK_PATH_CHARS: usize = 1024;
const MAX_PATH_CHARS: usize = 32_768;

const RUN_SUBKEY_W: &[u16] = &[
    b'S' as u16,
    b'O' as u16,
    b'F' as u16,
    b'T' as u16,
    b'W' as u16,
    b'A' as u16,
    b'R' as u16,
    b'E' as u16,
    b'\\' as u16,
    b'M' as u16,
    b'i' as u16,
    b'c' as u16,
    b'r' as u16,
    b'o' as u16,
    b's' as u16,
    b'o' as u16,
    b'f' as u16,
    b't' as u16,
    b'\\' as u16,
    b'W' as u16,
    b'i' as u16,
    b'n' as u16,
    b'd' as u16,
    b'o' as u16,
    b'w' as u16,
    b's' as u16,
    b'\\' as u16,
    b'C' as u16,
    b'u' as u16,
    b'r' as u16,
    b'r' as u16,
    b'e' as u16,
    b'n' as u16,
    b't' as u16,
    b'V' as u16,
    b'e' as u16,
    b'r' as u16,
    b's' as u16,
    b'i' as u16,
    b'o' as u16,
    b'n' as u16,
    b'\\' as u16,
    b'R' as u16,
    b'u' as u16,
    b'n' as u16,
    0,
];

const APP_VALUE_W: &[u16] = &[
    b'V' as u16,
    b'-' as u16,
    b'N' as u16,
    b'o' as u16,
    b't' as u16,
    b'c' as u16,
    b'h' as u16,
    0,
];

/// Naturally 4-byte aligned process snapshot entry matching `VnProcessEntry` (`sizeof == 528`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnProcessEntry {
    /// Win32 process ID.
    pub process_id: u32,
    /// Parent process ID.
    pub parent_process_id: u32,
    /// NUL-terminated UTF-16LE executable filename (`MAX_PATH = 260`).
    pub executable_file: [u16; 260],
}

const _: () = assert!(size_of::<VnProcessEntry>() == 528);

impl Default for VnProcessEntry {
    fn default() -> Self {
        Self {
            process_id: 0,
            parent_process_id: 0,
            executable_file: [0; 260],
        }
    }
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is a live kernel handle owned exclusively by `OwnedHandle`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an open registry key handle owned exclusively by `OwnedRegKey`.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

fn new_process_entry_32() -> PROCESSENTRY32W {
    PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(568),
        cntUsage: 0,
        th32ProcessID: 0,
        th32DefaultHeapID: 0,
        th32ModuleID: 0,
        cntThreads: 0,
        th32ParentProcessID: 0,
        pcPriClassBase: 0,
        dwFlags: 0,
        szExeFile: [0; 260],
    }
}

/// Captures active processes via `CreateToolhelp32Snapshot`, returning `(written, total)`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `CreateToolhelp32Snapshot` fails.
pub fn capture_process_snapshot(out: &mut [VnProcessEntry]) -> Result<(i32, i32), VnCoreError> {
    // SAFETY: `TH32CS_SNAPPROCESS` with PID 0 takes a system-wide process snapshot.
    let raw_snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw_snap == INVALID_HANDLE_VALUE || raw_snap.is_null() {
        return Err(VnCoreError::Failure(
            "CreateToolhelp32Snapshot failed".to_owned(),
        ));
    }
    let snap = OwnedHandle(raw_snap);
    let mut entry = new_process_entry_32();
    let (mut written, mut total) = (0usize, 0usize);
    // SAFETY: `snap.0` is a valid snapshot handle and `entry.dwSize` is initialized.
    if unsafe { Process32FirstW(snap.0, &raw mut entry) } != 0 {
        loop {
            if entry.th32ProcessID != 0 {
                if let Some(slot) = out.get_mut(written) {
                    *slot = VnProcessEntry {
                        process_id: entry.th32ProcessID,
                        parent_process_id: entry.th32ParentProcessID,
                        executable_file: entry.szExeFile,
                    };
                    written += 1;
                }
                total += 1;
            }
            // SAFETY: Continues iterating the active Toolhelp32 snapshot.
            if unsafe { Process32NextW(snap.0, &raw mut entry) } == 0 {
                break;
            }
        }
    }
    Ok((
        i32::try_from(written).unwrap_or(i32::MAX),
        i32::try_from(total).unwrap_or(i32::MAX),
    ))
}

fn query_process_image_path_raw(process: HANDLE) -> Option<Vec<u16>> {
    let mut stack_buf = [0u16; STACK_PATH_CHARS];
    let mut len = u32::try_from(stack_buf.len()).unwrap_or(1024);
    // SAFETY: `process` is a valid `PROCESS_QUERY_LIMITED_INFORMATION` handle and `stack_buf` has `len` units.
    if unsafe { QueryFullProcessImageNameW(process, 0, stack_buf.as_mut_ptr(), &raw mut len) } != 0
    {
        return Some(stack_buf[..len as usize].to_vec());
    }
    // SAFETY: `GetLastError` reads thread-local Win32 error state.
    if unsafe { windows_sys::Win32::Foundation::GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return None;
    }
    let mut heap_buf = vec![0u16; MAX_PATH_CHARS];
    let mut heap_len = u32::try_from(heap_buf.len()).unwrap_or(32_768);
    // SAFETY: `heap_buf` has `heap_len` writable `u16` elements.
    if unsafe { QueryFullProcessImageNameW(process, 0, heap_buf.as_mut_ptr(), &raw mut heap_len) }
        != 0
    {
        heap_buf.truncate(heap_len as usize);
        return Some(heap_buf);
    }
    None
}

fn ordinal_eq_icase_u16(a: &[u16], b: &[u16]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.is_empty() {
        return true;
    }
    let Ok(len_a) = i32::try_from(a.len()) else {
        return false;
    };
    let Ok(len_b) = i32::try_from(b.len()) else {
        return false;
    };
    // SAFETY: `a` and `b` are valid UTF-16 slices of lengths `len_a` and `len_b`.
    unsafe { CompareStringOrdinal(a.as_ptr(), len_a, b.as_ptr(), len_b, 1) == CSTR_EQUAL }
}

fn extract_stem_u16(path: &[u16]) -> &[u16] {
    let after_slash = path
        .iter()
        .rposition(|&c| c == u16::from(b'\\') || c == u16::from(b'/'))
        .map_or(0, |idx| idx + 1);
    let file_name = &path[after_slash..];
    file_name
        .iter()
        .rposition(|&c| c == u16::from(b'.'))
        .map_or(file_name, |dot| &file_name[..dot])
}

/// Resolves `(stem_u16, full_exec_path_u16)` for `pid`, returning `None` if inaccessible.
#[must_use]
pub fn resolve_process_name_and_exec_u16(pid: u32) -> Option<(Vec<u16>, Vec<u16>)> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` returns null on failure.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let handle = OwnedHandle(raw);
    let exec = query_process_image_path_raw(handle.0)?;
    let stem = extract_stem_u16(&exec).to_vec();
    Some((stem, exec))
}

/// Resolves `(stem_utf8, full_exec_path_utf8)` for `pid`, returning `None` if inaccessible.
#[must_use]
pub fn resolve_process_name_and_exec_utf8(pid: u32) -> Option<(String, String)> {
    let (stem, exec) = resolve_process_name_and_exec_u16(pid)?;
    Some((
        String::from_utf16_lossy(&stem),
        String::from_utf16_lossy(&exec),
    ))
}

/// Compares `pid`'s executable image path against `expected` (ordinal case-insensitive).
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `expected` is empty or contains NUL, or
/// [`VnCoreError::Failure`] if `OpenProcess` fails for `pid`.
pub fn process_image_path_equals_u16(pid: u32, expected: &[u16]) -> Result<bool, VnCoreError> {
    if expected.is_empty() || expected.contains(&0) {
        return Err(VnCoreError::InvalidArg(
            "expected image path empty or contains NUL",
        ));
    }
    // SAFETY: `OpenProcess` returns null if `pid` cannot be opened.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(VnCoreError::Failure("OpenProcess failed".to_owned()));
    }
    let handle = OwnedHandle(raw);
    Ok(query_process_image_path_raw(handle.0)
        .is_some_and(|actual| ordinal_eq_icase_u16(&actual, expected)))
}

/// Compares `process_handle`'s `AppUserModelID` against `expected` (ordinal case-insensitive).
#[must_use]
pub fn process_app_user_model_id_equals_u16(process_handle: isize, expected: &[u16]) -> bool {
    let proc_h = process_handle as HANDLE;
    let mut len: u32 = 0;
    // SAFETY: `GetApplicationUserModelId` queries required length when buffer is null.
    let probe = unsafe { GetApplicationUserModelId(proc_h, &raw mut len, null_mut()) };
    if probe != ERROR_INSUFFICIENT_BUFFER || len == 0 || (len as usize) > MAX_PATH_CHARS {
        return false;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` has `len` writable `u16` code units.
    if unsafe { GetApplicationUserModelId(proc_h, &raw mut len, buf.as_mut_ptr()) } != ERROR_SUCCESS
        || len == 0
    {
        return false;
    }
    ordinal_eq_icase_u16(&buf[..(len as usize - 1)], expected)
}

/// Queries whether the `V-Notch` HKCU Run startup registry value exists.
#[must_use]
pub fn startup_is_enabled() -> bool {
    let mut raw_key: HKEY = null_mut();
    // SAFETY: `RUN_SUBKEY_W` is NUL-terminated; `raw_key` receives the opened HKEY.
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY_W.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &raw mut raw_key,
        )
    };
    if open != ERROR_SUCCESS {
        return false;
    }
    let _key = OwnedRegKey(raw_key);
    let mut val_type: u32 = 0;
    let mut val_size: u32 = 0;
    // SAFETY: `APP_VALUE_W` is NUL-terminated; querying size only when data pointer is null.
    let status = unsafe {
        RegQueryValueExW(
            raw_key,
            APP_VALUE_W.as_ptr(),
            null_mut(),
            &raw mut val_type,
            null_mut(),
            &raw mut val_size,
        )
    };
    status == ERROR_SUCCESS
}

fn open_run_key(create_if_missing: bool) -> Result<Option<OwnedRegKey>, i32> {
    let mut raw_key: HKEY = null_mut();
    // SAFETY: `RUN_SUBKEY_W` is static NUL-terminated UTF-16.
    let status = unsafe {
        if create_if_missing {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY_W.as_ptr(),
                0,
                null(),
                0,
                KEY_SET_VALUE,
                null(),
                &raw mut raw_key,
                null_mut(),
            )
        } else {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY_W.as_ptr(),
                0,
                KEY_SET_VALUE,
                &raw mut raw_key,
            )
        }
    };
    if !create_if_missing && status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(status.cast_signed());
    }
    Ok(Some(OwnedRegKey(raw_key)))
}

/// Sets or clears the `V-Notch` HKCU Run startup registry entry (`Err(win32_err)` on OS error).
///
/// # Errors
/// Returns the Win32 `LSTATUS` error code if opening or updating the registry key fails.
pub fn startup_set_enabled_u16(enable: bool, exe_path: &[u16]) -> Result<(), i32> {
    let value = enable.then(|| quoted_path(exe_path));
    write_startup(false, value.as_deref())
}

fn quoted_path(exe_path: &[u16]) -> Vec<u16> {
    let mut quoted = Vec::with_capacity(exe_path.len() + 3);
    quoted.push(u16::from(b'"'));
    quoted.extend_from_slice(exe_path);
    quoted.push(u16::from(b'"'));
    quoted.push(0);
    quoted
}

const PREVIEW_VALUE: *const u16 = windows_sys::core::w!("V-Notch Native Preview");

fn read_run_value(name: *const u16) -> std::io::Result<Option<Vec<u16>>> {
    let mut value = vec![0_u16; MAX_PATH_CHARS + 3];
    let mut bytes = u32::try_from(size_of_val(value.as_slice())).map_err(std::io::Error::other)?;
    // SAFETY: Both names are static UTF-16 strings. RegGetValueW receives
    // the byte capacity of the buffer and ensures a terminated REG_SZ.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY_W.as_ptr(),
            name,
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &raw mut bytes,
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            value.truncate(bytes as usize / size_of::<u16>());
            Ok(Some(value))
        }
        error => Err(std::io::Error::from_raw_os_error(error.cast_signed())),
    }
}

/// A snapshot for rolling back the application's HKCU Run startup preference.
/// Manages the canonical `V-Notch` Run entry and retires any legacy `V-Notch Native Preview` entry.
pub struct PreviewStartup {
    canonical: Option<Vec<u16>>,
    has_legacy: bool,
}

impl PreviewStartup {
    /// # Errors
    /// Returns the registry error if Windows cannot read the startup entry.
    pub fn read() -> std::io::Result<Self> {
        let canonical = read_run_value(APP_VALUE_W.as_ptr())?;
        let has_legacy = read_run_value(PREVIEW_VALUE)?.is_some();
        Ok(Self {
            canonical,
            has_legacy,
        })
    }

    /// Whether V-Notch is registered to start at sign-in.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.canonical.is_some() || self.has_legacy
    }

    /// Whether a legacy `V-Notch Native Preview` Run value still exists and needs cleanup.
    #[must_use]
    pub const fn has_legacy(&self) -> bool {
        self.has_legacy
    }

    /// Set the canonical `V-Notch` Run entry to the running executable (or restore the previous
    /// canonical command on rollback) and remove any legacy `V-Notch Native Preview` value.
    ///
    /// # Errors
    /// Returns a path or registry error if updating HKCU Run fails.
    pub fn set_enabled(&self, enable: bool) -> std::io::Result<()> {
        let path;
        let command = if enable {
            if let Some(existing) = self.canonical.as_deref() {
                Some(existing)
            } else {
                let exe = std::env::current_exe()?;
                path = quoted_path(&exe.as_os_str().encode_wide().collect::<Vec<_>>());
                Some(path.as_slice())
            }
        } else {
            None
        };
        write_startup(false, command).map_err(std::io::Error::from_raw_os_error)?;
        write_startup(true, None).map_err(std::io::Error::from_raw_os_error)
    }
}

fn write_startup(preview: bool, command: Option<&[u16]>) -> Result<(), i32> {
    let Some(key) = open_run_key(command.is_some())? else {
        return Ok(());
    };
    let name = if preview {
        PREVIEW_VALUE
    } else {
        APP_VALUE_W.as_ptr()
    };
    let rc = if let Some(quoted) = command {
        let byte_len = u32::try_from(size_of_val(quoted)).map_err(|_| 87)?;
        // SAFETY: Both names and the private caller's UTF-16 command are NUL-terminated.
        unsafe {
            RegSetValueExW(
                key.0,
                name,
                0,
                REG_SZ,
                quoted.as_ptr().cast::<u8>(),
                byte_len,
            )
        }
    } else {
        // SAFETY: Both names are static NUL-terminated UTF-16.
        unsafe { RegDeleteValueW(key.0, name) }
    };
    if rc == ERROR_SUCCESS || (command.is_none() && rc == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(rc.cast_signed())
    }
}
