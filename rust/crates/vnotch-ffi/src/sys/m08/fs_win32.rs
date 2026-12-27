//! Win32 filesystem seams for M08 clipboard import validation, directory scan, disk space, and export leases.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use vnotch_core::VnCoreError;
use vnotch_core::clipboard::ssrf::is_cloud_placeholder_tag;
use vnotch_core::security::paths::{SafeDeleteMode, safe_delete_path};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, FILETIME, GetLastError, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_GENERIC_READ, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FindClose,
    FindFirstFileW, FindNextFileW, GetDiskFreeSpaceExW, GetFileAttributesW,
    INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
};

use crate::abi::VnStatus;
use crate::sys::fs::Win32ReparseInspector;

const DEHYDRATED_ATTR_MASK: u32 = 0x0044_1000;
const EXPORT_LEASE_PREFIX: &str = ".vn-export-lease-";
const EXPORT_LEASE_MAX_AGE: Duration = Duration::from_secs(3600);
static LEASE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Naturally aligned directory scan row (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryScanRow {
    /// Uncompressed file byte size (`0` for directories).
    pub size: i64,
    /// Last write timestamp as Windows `FILETIME` (`100ns` ticks since 1601-01-01 UTC).
    pub modified: i64,
    /// Start offset in UTF-16 code units into `DirectoryScanResult::text_utf16`.
    pub offset: i32,
    /// Path length in UTF-16 code units.
    pub length: i32,
    /// Win32 `FILE_ATTRIBUTE_*` bitmask.
    pub attributes: u32,
    /// Reserved alignment/ABI field (`0`).
    pub reserved: u32,
}

const _: () = assert!(size_of::<DirectoryScanRow>() == 32);

/// Owning result of a bounded recursive Win32 directory scan.
pub struct DirectoryScanResult {
    /// Packed row metadata slice returned to C# (`NativeClipboardDirectoryScan`).
    pub rows: Vec<DirectoryScanRow>,
    /// Flat UTF-16 code-unit buffer backing `rows[*].offset..+length`.
    pub text_utf16: Vec<u16>,
}

/// Validates a Win32 path's reparse-point metadata, returning `(err_kind, win32_err)`.
///
/// Error kinds match C++ `ClipboardImportPaths`: `0` = valid/hydrated, `1` = Win32 error,
/// `2` = symlink/junction disallowed, `3` = dehydrated cloud file unavailable locally.
///
/// # Errors
/// Returns `VnStatus::InvalidArg` if `path_u16` contains an interior NUL or is empty when `REPARSE_POINT` is set.
pub fn validate_reparse_point_u16(
    path_u16: &[u16],
    file_attributes: u32,
) -> Result<(i32, i32), VnStatus> {
    if (file_attributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
        return Ok((0, 0));
    }
    if path_u16.is_empty() || path_u16.contains(&0) {
        return Err(VnStatus::InvalidArg);
    }
    let trimmed = trim_trailing_seps_u16(path_u16);
    let mut wide = Vec::with_capacity(trimmed.len() + 1);
    wide.extend_from_slice(trimmed);
    wide.push(0);
    let (data, win32_err) = find_first_raw(&wide);
    let Some(find) = data else {
        return Ok((1, win32_err));
    };
    if !is_cloud_placeholder_tag(find.dwReserved0) {
        return Ok((2, 0));
    }
    if (find.dwFileAttributes & DEHYDRATED_ATTR_MASK) != 0
        || (file_attributes & DEHYDRATED_ATTR_MASK) != 0
    {
        return Ok((3, 0));
    }
    Ok((0, 0))
}

struct DirScanScope<'a> {
    excluded: &'a [u16],
    limit: usize,
}

struct DirScanState<'a> {
    stack: &'a mut Vec<Vec<u16>>,
    out: &'a mut DirectoryScanResult,
}

/// Recursively enumerates local non-reparse entries under `root`, excluding `excluded`.
///
/// # Errors
/// Returns `(VnStatus::InvalidArg, 0)` on NUL/empty root, `(VnStatus::LimitExceeded, 0)` when
/// more than `limit` entries exist, or `(VnStatus::Fail, win32_err)` on directory read error.
pub fn scan_directory_u16(
    root: &[u16],
    excluded: &[u16],
    limit: usize,
) -> Result<DirectoryScanResult, (VnStatus, i32)> {
    if root.is_empty()
        || root.contains(&0)
        || excluded.contains(&0)
        || limit == 0
        || limit > 100_001
    {
        return Err((VnStatus::InvalidArg, 0));
    }
    let clean_root = trim_trailing_seps_u16(root).to_vec();
    let scope = DirScanScope {
        excluded: trim_trailing_seps_u16(excluded),
        limit,
    };
    let mut stack = vec![clean_root];
    let mut result = DirectoryScanResult {
        rows: Vec::new(),
        text_utf16: Vec::new(),
    };
    while let Some(dir) = stack.pop() {
        let mut state = DirScanState {
            stack: &mut stack,
            out: &mut result,
        };
        scan_single_dir(&dir, &scope, &mut state)?;
    }
    Ok(result)
}

fn validate_dir_attrs(dir: &[u16]) -> Result<(), (VnStatus, i32)> {
    let mut dir_nul = Vec::with_capacity(dir.len() + 1);
    dir_nul.extend_from_slice(dir);
    dir_nul.push(0);
    // SAFETY: `dir_nul` is NUL-terminated UTF-16.
    let dir_attrs = unsafe { GetFileAttributesW(dir_nul.as_ptr()) };
    if dir_attrs == INVALID_FILE_ATTRIBUTES {
        return Err((VnStatus::Fail, last_win32_error()));
    }
    validate_reparse_gate(dir, dir_attrs)
}

fn validate_reparse_gate(path_u16: &[u16], attrs: u32) -> Result<(), (VnStatus, i32)> {
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
        return Ok(());
    }
    let (kind, err) = validate_reparse_point_u16(path_u16, attrs).map_err(|status| (status, 0))?;
    if kind == 0 {
        return Ok(());
    }
    let win32_err = if err != 0 {
        err
    } else {
        ERROR_ACCESS_DENIED.cast_signed()
    };
    Err((VnStatus::Fail, win32_err))
}

fn scan_single_dir(
    dir: &[u16],
    scope: &DirScanScope<'_>,
    state: &mut DirScanState<'_>,
) -> Result<(), (VnStatus, i32)> {
    validate_dir_attrs(dir)?;
    let mut pattern = Vec::with_capacity(dir.len() + 3);
    pattern.extend_from_slice(dir);
    pattern.extend_from_slice(&[u16::from(b'\\'), u16::from(b'*'), 0]);
    // SAFETY: `WIN32_FIND_DATAW` is POD and safe to zero-initialize.
    let mut data: WIN32_FIND_DATAW = unsafe { zeroed() };
    // SAFETY: `pattern` is NUL-terminated UTF-16 and `data` is writable storage.
    let handle = unsafe { FindFirstFileW(pattern.as_ptr(), &raw mut data) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        let err = last_win32_error();
        return if err == ERROR_FILE_NOT_FOUND.cast_signed() {
            Ok(())
        } else {
            Err((VnStatus::Fail, err))
        };
    }
    let res = collect_find_loop(handle, &mut data, (dir, scope), state);
    // SAFETY: `handle` is a valid search handle from `FindFirstFileW`.
    unsafe {
        let _ = FindClose(handle);
    }
    res
}

fn collect_find_loop(
    handle: HANDLE,
    data: &mut WIN32_FIND_DATAW,
    dir_scope: (&[u16], &DirScanScope<'_>),
    state: &mut DirScanState<'_>,
) -> Result<(), (VnStatus, i32)> {
    let (dir, scope) = dir_scope;
    loop {
        let name = c_wide_slice(&data.cFileName);
        if !is_dot_entry(name) {
            record_find_entry(data, (dir, name), scope, state)?;
        }
        // SAFETY: `handle` is open and `data` is valid writable storage.
        let next = unsafe { FindNextFileW(handle, data) };
        if next == 0 {
            let err = last_win32_error();
            return if err == ERROR_NO_MORE_FILES.cast_signed() {
                Ok(())
            } else {
                Err((VnStatus::Fail, err))
            };
        }
    }
}

fn record_find_entry(
    data: &WIN32_FIND_DATAW,
    dir_and_name: (&[u16], &[u16]),
    scope: &DirScanScope<'_>,
    state: &mut DirScanState<'_>,
) -> Result<(), (VnStatus, i32)> {
    let (dir, name) = dir_and_name;
    let mut full = Vec::with_capacity(dir.len() + 1 + name.len());
    full.extend_from_slice(dir);
    full.push(u16::from(b'\\'));
    full.extend_from_slice(name);
    if !scope.excluded.is_empty() && equals_u16_icase(&full, scope.excluded) {
        return Ok(());
    }
    if state.out.rows.len() >= scope.limit {
        return Err((VnStatus::LimitExceeded, 0));
    }
    let attrs = data.dwFileAttributes;
    let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
    validate_reparse_gate(&full, attrs)?;
    if is_dir {
        state.stack.push(full.clone());
    }
    push_dir_scan_row(state, &full, attrs, data)
}

fn push_dir_scan_row(
    state: &mut DirScanState<'_>,
    full: &[u16],
    attrs: u32,
    data: &WIN32_FIND_DATAW,
) -> Result<(), (VnStatus, i32)> {
    let offset =
        i32::try_from(state.out.text_utf16.len()).map_err(|_| (VnStatus::LimitExceeded, 0))?;
    let length = i32::try_from(full.len()).map_err(|_| (VnStatus::LimitExceeded, 0))?;
    state.out.text_utf16.extend_from_slice(full);
    let size = if (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 {
        0
    } else {
        pack_u64_i64(data.nFileSizeHigh, data.nFileSizeLow)
    };
    state.out.rows.push(DirectoryScanRow {
        size,
        modified: filetime_to_i64(data.ftLastWriteTime),
        offset,
        length,
        attributes: attrs,
        reserved: 0,
    });
    Ok(())
}

/// Queries free disk bytes available to the calling user via `GetDiskFreeSpaceExW`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on interior NUL or `VnCoreError::Failure` when Win32 fails.
pub fn available_disk_bytes(path: &Path) -> Result<u64, VnCoreError> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return Err(VnCoreError::InvalidArg("invalid path for disk space check"));
    }
    wide.push(0);
    let mut free_to_caller = 0u64;
    let mut total_bytes = 0u64;
    let mut total_free = 0u64;
    // SAFETY: `wide` is NUL-terminated UTF-16 and the three output pointers are valid `u64` stack locals.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &raw mut free_to_caller,
            &raw mut total_bytes,
            &raw mut total_free,
        )
    };
    if ok == 0 {
        return Err(VnCoreError::Failure(format!(
            "GetDiskFreeSpaceExW failed: {}",
            last_win32_error()
        )));
    }
    Ok(free_to_caller)
}

/// RAII export lease holding `FILE_FLAG_DELETE_ON_CLOSE` handle(s) for staging or private exports.
pub struct ExportLeaseGuard {
    _files: Vec<File>,
}

impl ExportLeaseGuard {
    /// Creates an exclusive auto-deleting lease file inside `dir`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the directory cannot be created or the lease file cannot be opened.
    pub fn acquire(dir: &Path) -> Result<Self, VnCoreError> {
        fs::create_dir_all(dir)
            .map_err(|e| VnCoreError::Failure(format!("create lease dir: {e}")))?;
        let seq = LEASE_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = dir.join(format!("{EXPORT_LEASE_PREFIX}{pid}-{seq}.lock"));
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(&path)
            .map_err(|e| VnCoreError::Failure(format!("create export lease: {e}")))?;
        Ok(Self { _files: vec![file] })
    }

    /// Protects all materialized files under `export_dir` with `FILE_FLAG_DELETE_ON_CLOSE`
    /// and `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if enumerating or opening an exported file fails.
    pub fn acquire_protected_files(export_dir: &Path) -> Result<Self, VnCoreError> {
        let mut paths = Vec::new();
        collect_export_files(export_dir, &mut paths)?;
        let mut files = Vec::with_capacity(paths.len());
        for p in paths {
            let f = OpenOptions::new()
                .read(true)
                .access_mode(FILE_GENERIC_READ | DELETE)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(&p)
                .map_err(|e| VnCoreError::Failure(format!("protect exported file: {e}")))?;
            files.push(f);
        }
        Ok(Self { _files: files })
    }
}

fn collect_export_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), VnCoreError> {
    let entries = fs::read_dir(dir)
        .map_err(|e| VnCoreError::Failure(format!("read export dir {}: {e}", dir.display())))?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_export_files(&p, out)?;
        } else if p.is_file() {
            out.push(p);
        }
    }
    Ok(())
}

/// Sweeps stale orphaned export staging directories or lease files older than 1 hour.
pub fn sweep_stale_export_leases(dir: &Path) {
    sweep_stale_export_leases_excluding(dir, &[]);
}

/// Sweeps stale orphaned export staging directories older than 1 hour, preserving `active_dirs`.
pub fn sweep_stale_export_leases_excluding(dir: &Path, active_dirs: &[PathBuf]) {
    let now = SystemTime::now();
    let active_norm: HashSet<String> = active_dirs.iter().map(|p| normalize_lease_key(p)).collect();
    sweep_prefixed_entries(dir, now);
    for scope in ["public", "personal"] {
        sweep_uuid_export_dirs(&dir.join(scope), now, &active_norm);
    }
}

fn normalize_lease_key(path: &Path) -> String {
    let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let lossy = canon.to_string_lossy();
    let trimmed = lossy.strip_prefix(r"\\?\").unwrap_or(&lossy);
    trimmed.replace('\\', "/").to_lowercase()
}

fn sweep_prefixed_entries(dir: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with(EXPORT_LEASE_PREFIX) && !name_str.starts_with("vnotch-export-") {
            continue;
        }
        remove_if_stale(&entry, now);
    }
}

fn sweep_uuid_export_dirs(scope_dir: &Path, now: SystemTime, active_norm: &HashSet<String>) {
    let Ok(entries) = fs::read_dir(scope_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let is_uuid = name_str.len() == 32 && name_str.bytes().all(|b| b.is_ascii_hexdigit());
        if is_uuid && !active_norm.contains(&normalize_lease_key(&entry.path())) {
            remove_if_stale(&entry, now);
        }
    }
}

fn remove_if_stale(entry: &fs::DirEntry, now: SystemTime) {
    let path = entry.path();
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return;
    };
    let Ok(modified) = meta.modified() else {
        return;
    };
    if !now
        .duration_since(modified)
        .is_ok_and(|age| age > EXPORT_LEASE_MAX_AGE)
    {
        return;
    }
    let mode = if meta.is_dir() {
        SafeDeleteMode::Directory
    } else {
        SafeDeleteMode::File
    };
    let _ = safe_delete_path(&path, mode, &[], &Win32ReparseInspector);
}

fn find_first_raw(wide_null: &[u16]) -> (Option<WIN32_FIND_DATAW>, i32) {
    // SAFETY: `WIN32_FIND_DATAW` is POD and safe to zero-initialize.
    let mut data: WIN32_FIND_DATAW = unsafe { zeroed() };
    // SAFETY: `wide_null` is NUL-terminated UTF-16 and `data` is valid writable storage.
    let handle = unsafe { FindFirstFileW(wide_null.as_ptr(), &raw mut data) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return (None, last_win32_error());
    }
    // SAFETY: `handle` is a valid search handle from `FindFirstFileW`.
    unsafe {
        let _ = FindClose(handle);
    }
    (Some(data), 0)
}

fn last_win32_error() -> i32 {
    // SAFETY: `GetLastError` reads the calling thread's error slot without pointer args.
    unsafe { GetLastError() }.cast_signed()
}

fn trim_trailing_seps_u16(s: &[u16]) -> &[u16] {
    let mut end = s.len();
    let slash = u16::from(b'\\');
    let fwd = u16::from(b'/');
    while end > 3 && (s[end - 1] == slash || s[end - 1] == fwd) {
        end -= 1;
    }
    &s[..end]
}

/// Compares two UTF-16 slices ordinally ignoring ASCII/Unicode ordinal case (`CompareStringOrdinal`).
#[must_use]
pub fn equals_u16_icase(a: &[u16], b: &[u16]) -> bool {
    let Ok(a_len) = i32::try_from(a.len()) else {
        return false;
    };
    let Ok(b_len) = i32::try_from(b.len()) else {
        return false;
    };
    // SAFETY: `a` and `b` are valid UTF-16 slices with lengths `a_len` and `b_len`.
    unsafe { CompareStringOrdinal(a.as_ptr(), a_len, b.as_ptr(), b_len, 1) == CSTR_EQUAL }
}

fn c_wide_slice(buf: &[u16]) -> &[u16] {
    let end = buf.iter().position(|&ch| ch == 0).unwrap_or(buf.len());
    &buf[..end]
}

fn is_dot_entry(name: &[u16]) -> bool {
    let dot = u16::from(b'.');
    name == [dot] || name == [dot, dot]
}

const fn pack_u64_i64(high: u32, low: u32) -> i64 {
    (((high as u64) << 32) | (low as u64)).cast_signed()
}

const fn filetime_to_i64(ft: FILETIME) -> i64 {
    pack_u64_i64(ft.dwHighDateTime, ft.dwLowDateTime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_if_stale_deletes_aged_and_keeps_fresh() {
        let dir = std::env::temp_dir().join(format!("vnotch-stale-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("lease.tmp");
        let sub = dir.join("subdir");
        fs::write(&file, b"ok").unwrap();
        fs::create_dir(&sub).unwrap();
        let past = SystemTime::now();
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            remove_if_stale(&entry, past + Duration::from_secs(10));
        }
        assert!(file.exists() && sub.exists());
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            remove_if_stale(
                &entry,
                past + EXPORT_LEASE_MAX_AGE + Duration::from_secs(60),
            );
        }
        assert!(!file.exists() && !sub.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
