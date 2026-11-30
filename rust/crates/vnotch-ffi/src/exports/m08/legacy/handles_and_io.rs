//! Frozen ABI 2.1 shims for native index, hash, record log, directory scan, vault image, stream copy, and preview.
#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures"
)]

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::mem::ManuallyDrop;
use std::os::windows::io::FromRawHandle;
use std::path::PathBuf;
use std::ptr;
use std::slice;
use std::sync::Arc;

use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use vnotch_core::clipboard::blob::decrypt_vault_image_bytes;
use vnotch_core::clipboard::index::ClipboardIndex;
use vnotch_core::clipboard::model::{ClipboardEntry, EntryId};
use vnotch_core::clipboard::preview::{
    PreviewDecodeOptions, decode_preview_bgra, hash_encoded_image_sha256, hash_pixels_sha256,
};
use vnotch_core::clipboard::record_log::{RecordLog, RecordReadStatus};
use windows_sys::Win32::Foundation::{ERROR_INVALID_HANDLE, HANDLE};
use zeroize::Zeroizing;

use super::{borrow_u16_slice, borrow_utf16_as_string, write_val};
use crate::abi::{VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::dpapi::Win32DpapiProtector;
use crate::sys::m03::win32::Win32FileReplacer;
use crate::sys::m08::fs_win32::{DirectoryScanResult, DirectoryScanRow, scan_directory_u16};

#[derive(Default)]
struct LegacyIndexState {
    index: ClipboardIndex,
    slots: HashMap<EntryId, i32>,
}

/// Packed startup batch entry matching `NativeClipboardRecordStore.StartupItem`.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct LegacyStartupItem {
    /// Start offset of directory path in `directories` UTF-16 buffer.
    pub directory_offset: i32,
    /// Directory path length in UTF-16 code units.
    pub directory_length: i32,
    /// Per-item status code (`0` = `Ok`, `1` = `LegacyPlaintext`, `2` = `NotFound`).
    pub status: i32,
    /// Payload byte count written to `payloads`.
    pub payload_length: i32,
    /// Non-zero when inline migration was deferred.
    pub migration_status: i32,
}

/// Image preview metadata matching `ClipboardImagePreview.PreviewInfo`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct LegacyPreviewInfo {
    /// Output width in pixels.
    pub width: i32,
    /// Output height in pixels.
    pub height: i32,
    /// Horizontal DPI (`96.0` fallback).
    pub dpi_x: f64,
    /// Vertical DPI (`96.0` fallback).
    pub dpi_y: f64,
}

static INDEX_HANDLES: HandleRegistry<Mutex<LegacyIndexState>> = HandleRegistry::new();
static HASH_HANDLES: HandleRegistry<Mutex<Sha256>> = HandleRegistry::new();
static RECORD_HANDLES: HandleRegistry<Mutex<RecordLog>> = HandleRegistry::new();
static SCAN_HANDLES: HandleRegistry<DirectoryScanResult> = HandleRegistry::new();
static VAULT_IMG_HANDLES: HandleRegistry<Zeroizing<Vec<u8>>> = HandleRegistry::new();

// ---------------------------------------------------------------------------
// NativeClipboardEntryIndex
// ---------------------------------------------------------------------------

/// Creates an empty native clipboard index (`vn_clipboard_index_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_index_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        write_val(out_handle, 0)?;
        let handle = INDEX_HANDLES
            .insert(Mutex::new(LegacyIndexState::default()))
            .map_err(|e| VnStatus::from(&e))?;
        write_val(out_handle, handle)
    })
}

/// Closes a native clipboard index (`vn_clipboard_index_close`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_index_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if !INDEX_HANDLES.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Inserts/updates an entry slot and fingerprint (`vn_clipboard_index_put`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_index_put(
    handle: i64,
    a: u64,
    b: u64,
    slot: i32,
    fingerprint: *const u16,
    length: i32,
    ticks: i64,
    personal: u8,
) -> i32 {
    ffi_guard(|| {
        if slot < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let idx = INDEX_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let fp = borrow_utf16_as_string(fingerprint, length)?;
        let id = EntryId::from_u64_pair(a, b);
        let entry = ClipboardEntry {
            id,
            fingerprint: fp,
            is_personal: personal != 0,
            copied_utc: vnotch_core::clipboard::model::UtcTicks(ticks),
            ..ClipboardEntry::default()
        };
        let mut guard = idx.lock();
        guard.index.put(entry);
        guard.slots.insert(id, slot);
        Ok(())
    })
}

/// Looks up slot by 128-bit `EntryId` (`vn_clipboard_index_find`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_index_find(
    handle: i64,
    a: u64,
    b: u64,
    out_slot: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_slot, -1)?;
        let idx = INDEX_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let id = EntryId::from_u64_pair(a, b);
        if let Some(&slot) = idx.lock().slots.get(&id) {
            write_val(out_slot, slot)?;
        }
        Ok(())
    })
}

/// Removes an entry from the native index (`vn_clipboard_index_remove`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_index_remove(handle: i64, a: u64, b: u64) -> i32 {
    ffi_guard(|| {
        let idx = INDEX_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let id = EntryId::from_u64_pair(a, b);
        let mut guard = idx.lock();
        let _ = guard.index.remove(id);
        guard.slots.remove(&id);
        Ok(())
    })
}

/// Finds a duplicate slot by `(fingerprint, personal)` (`vn_clipboard_index_duplicate`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_index_duplicate(
    handle: i64,
    fingerprint: *const u16,
    length: i32,
    personal: u8,
    out_slot: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_slot, -1)?;
        let idx = INDEX_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let fp = borrow_utf16_as_string(fingerprint, length)?;
        let guard = idx.lock();
        if let Some(entry) = guard.index.find_duplicate(&fp, personal != 0)
            && let Some(&slot) = guard.slots.get(&entry.id)
        {
            write_val(out_slot, slot)?;
        }
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// NativeClipboardHash
// ---------------------------------------------------------------------------

/// Creates an incremental SHA-256 hasher (`vn_clipboard_hash_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        write_val(out_handle, 0)?;
        let handle = HASH_HANDLES
            .insert(Mutex::new(Sha256::new()))
            .map_err(|e| VnStatus::from(&e))?;
        write_val(out_handle, handle)
    })
}

/// Closes a SHA-256 hasher (`vn_clipboard_hash_close`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if !HASH_HANDLES.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Appends raw bytes to an incremental SHA-256 hasher (`vn_clipboard_hash_append`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_append(handle: i64, bytes: *const u8, length: i32) -> i32 {
    ffi_guard(|| {
        let hasher = HASH_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        if length < 0 || (length > 0 && bytes.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        if length > 0 {
            // SAFETY: Caller guarantees `bytes` is readable for `length` bytes.
            let data = unsafe { slice::from_raw_parts(bytes, length.cast_unsigned() as usize) };
            hasher.lock().update(data);
        }
        Ok(())
    })
}

/// Converts UTF-16LE text to UTF-8 and appends (optionally length-framed) to SHA-256 (`vn_clipboard_hash_append_utf16`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_append_utf16(
    handle: i64,
    text: *const u16,
    length: i32,
    framed: u8,
) -> i32 {
    ffi_guard(|| {
        let hasher = HASH_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let u16s = borrow_u16_slice(text, length)?;
        let utf8 = Zeroizing::new(String::from_utf16_lossy(u16s));
        let byte_len = i32::try_from(utf8.len()).map_err(|_| VnStatus::LimitExceeded)?;
        let mut guard = hasher.lock();
        if framed != 0 {
            guard.update(byte_len.to_le_bytes());
        }
        if !utf8.is_empty() {
            guard.update(utf8.as_bytes());
        }
        Ok(())
    })
}

/// Finalizes SHA-256 into caller 32-byte digest buffer (`vn_clipboard_hash_finish`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_finish(
    handle: i64,
    digest: *mut u8,
    capacity: i32,
) -> i32 {
    ffi_guard(|| {
        if capacity < 32 {
            return Err(VnStatus::BufferTooSmall);
        }
        if digest.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let hasher = HASH_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let out = Sha256::finalize_reset(&mut *hasher.lock());
        // SAFETY: `digest` has capacity `>= 32` bytes.
        unsafe { ptr::copy_nonoverlapping(out.as_ptr(), digest, 32) };
        Ok(())
    })
}

/// One-shot SHA-256 of bytes (`vn_clipboard_hash_bytes`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_bytes(
    input: *const u8,
    length: i32,
    output: *mut u8,
    capacity: i32,
) -> i32 {
    ffi_guard(|| {
        if length < 0 || (length > 0 && input.is_null()) || output.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        if capacity < 32 {
            return Err(VnStatus::BufferTooSmall);
        }
        let data = if length == 0 {
            &[][..]
        } else {
            // SAFETY: Caller passed `input` valid for `length` bytes.
            unsafe { slice::from_raw_parts(input, length.cast_unsigned() as usize) }
        };
        let digest = Sha256::digest(data);
        // SAFETY: `output` has capacity `>= 32` bytes.
        unsafe { ptr::copy_nonoverlapping(digest.as_ptr(), output, 32) };
        Ok(())
    })
}

/// Hashes normalized BGRA32 pixels (`vn_clipboard_hash_pixels`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_pixels(
    pixels: *const u8,
    width: i32,
    height: i32,
    stride: i32,
    digest: *mut u8,
    capacity: i32,
) -> i32 {
    ffi_guard(|| {
        if capacity < 32 {
            return Err(VnStatus::BufferTooSmall);
        }
        if pixels.is_null() || digest.is_null() || width <= 0 || height <= 0 || stride < width * 4 {
            return Err(VnStatus::InvalidArg);
        }
        let total = usize::try_from(stride)
            .ok()
            .and_then(|s| s.checked_mul(usize::try_from(height).ok()?))
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Caller passed `pixels` buffer covering `height * stride` bytes.
        let slice = unsafe { slice::from_raw_parts(pixels, total) };
        let hash = hash_pixels_sha256(slice, width, height, stride.cast_unsigned() as usize)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `digest` has capacity `>= 32` bytes.
        unsafe { ptr::copy_nonoverlapping(hash.as_ptr(), digest, 32) };
        Ok(())
    })
}

/// Decodes and hashes an encoded image (`vn_clipboard_hash_image`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_hash_image(
    bytes: *const u8,
    length: i32,
    path: *const u16,
    path_length: i32,
    digest: *mut u8,
    capacity: i32,
) -> i32 {
    ffi_guard(|| {
        if capacity < 32 {
            return Err(VnStatus::BufferTooSmall);
        }
        if digest.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let owned: Vec<u8>;
        let encoded = if length > 0 {
            if bytes.is_null() {
                return Err(VnStatus::InvalidArg);
            }
            // SAFETY: Caller passed `bytes` valid for `length` bytes.
            unsafe { slice::from_raw_parts(bytes, length.cast_unsigned() as usize) }
        } else {
            let p = borrow_utf16_as_string(path, path_length)?;
            if p.is_empty() {
                return Err(VnStatus::InvalidArg);
            }
            owned = std::fs::read(&p).map_err(|_| VnStatus::Fail)?;
            &owned
        };
        let hash = hash_encoded_image_sha256(encoded).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `digest` has capacity `>= 32` bytes.
        unsafe { ptr::copy_nonoverlapping(hash.as_ptr(), digest, 32) };
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// NativeClipboardRecordStore
// ---------------------------------------------------------------------------

/// Opens a `VNCLOG1` record store handle (`vn_clipboard_record_open`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_record_open(
    root: *const u16,
    length: i32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        write_val(out_handle, 0)?;
        let root_str = borrow_utf16_as_string(root, length)?;
        if root_str.is_empty() {
            return Err(VnStatus::InvalidArg);
        }
        let log = RecordLog::new(
            PathBuf::from(root_str),
            Arc::new(Win32DpapiProtector),
            Some(Arc::new(Win32FileReplacer)),
        );
        let handle = RECORD_HANDLES
            .insert(Mutex::new(log))
            .map_err(|e| VnStatus::from(&e))?;
        write_val(out_handle, handle)
    })
}

/// Closes a record store handle (`vn_clipboard_record_close`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_record_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if !RECORD_HANDLES.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Migrates a legacy plaintext JSON record into `VNCLOG1` (`vn_clipboard_record_migrate`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_record_migrate(
    handle: i64,
    path: *const u16,
    length: i32,
) -> i32 {
    ffi_guard(|| {
        let log = RECORD_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let p = borrow_utf16_as_string(path, length)?;
        log.lock()
            .migrate(PathBuf::from(p).as_path())
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Reads an authenticated `VNCLOG1` record (`vn_clipboard_record_read`).
///
/// Matches C# `NativeClipboardRecordStore`: `0` = `Ok`, `1` = `LegacyPlaintext`, `2` = `NotFound`, `-2` = `BufferTooSmall`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_record_read(
    handle: i64,
    path: *const u16,
    length: i32,
    buffer: *mut u8,
    capacity: i32,
    written: *mut i32,
) -> i32 {
    let rc = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> i32 {
        if write_val(written, 0).is_err() || capacity < 0 || (capacity > 0 && buffer.is_null()) {
            return VnStatus::InvalidArg as i32;
        }
        let Ok(p) = borrow_utf16_as_string(path, length) else {
            return VnStatus::InvalidArg as i32;
        };
        let Some(log) = RECORD_HANDLES.acquire(handle) else {
            return VnStatus::InvalidArg as i32;
        };
        match log.lock().read(PathBuf::from(p).as_path(), false) {
            Ok(RecordReadStatus::NotFound) => 2,
            Ok(RecordReadStatus::LegacyPlaintext) => 1,
            Ok(RecordReadStatus::Authenticated(plain)) => {
                let Ok(req) = i32::try_from(plain.len()) else {
                    return VnStatus::LimitExceeded as i32;
                };
                let _ = write_val(written, req);
                if capacity < req {
                    return VnStatus::BufferTooSmall as i32;
                }
                if !plain.is_empty() {
                    // SAFETY: `buffer` has capacity `>= plain.len()`.
                    unsafe { ptr::copy_nonoverlapping(plain.as_ptr(), buffer, plain.len()) };
                }
                0
            }
            Err(e) => VnStatus::from(&e) as i32,
        }
    }));
    rc.unwrap_or(VnStatus::Panic as i32)
}

/// Appends a record payload into `VNCLOG1` (`vn_clipboard_record_append`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_record_append(
    handle: i64,
    path: *const u16,
    path_length: i32,
    payload: *const u8,
    length: i32,
) -> i32 {
    ffi_guard(|| {
        let log = RECORD_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let p = borrow_utf16_as_string(path, path_length)?;
        if length < 0 || (length > 0 && payload.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let bytes = if length == 0 {
            &[][..]
        } else {
            // SAFETY: Caller passed `payload` valid for `length` bytes.
            unsafe { slice::from_raw_parts(payload, length.cast_unsigned() as usize) }
        };
        log.lock()
            .append(PathBuf::from(p).as_path(), bytes)
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Reads and optionally migrates up to 32 `entry.json` records in one batch (`vn_clipboard_record_startup_batch`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_record_startup_batch(
    handle: i64,
    directories: *const u16,
    directory_chars: i32,
    items: *mut LegacyStartupItem,
    count: i32,
    payloads: *mut u8,
    capacity: i32,
) -> i32 {
    const STRIDE: usize = 4096;
    ffi_guard(|| {
        let log = RECORD_HANDLES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        if count <= 0 || count > 32 || items.is_null() || payloads.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let n = count.cast_unsigned() as usize;
        if capacity < i32::try_from(n * STRIDE).unwrap_or(i32::MAX) {
            return Err(VnStatus::BufferTooSmall);
        }
        let dir_buf = borrow_u16_slice(directories, directory_chars)?;
        // SAFETY: Caller allocated `items` (`count`) and `payloads` (`>= count * 4096`).
        let (item_slice, pay_slice) = unsafe {
            (
                slice::from_raw_parts_mut(items, n),
                slice::from_raw_parts_mut(payloads, n * STRIDE),
            )
        };
        let mut guard = log.lock();
        for (idx, item) in item_slice.iter_mut().enumerate() {
            read_startup_slot(
                &mut guard,
                dir_buf,
                item,
                &mut pay_slice[idx * STRIDE..(idx + 1) * STRIDE],
            );
        }
        Ok(())
    })
}

fn read_startup_slot(
    guard: &mut RecordLog,
    dir_buf: &[u16],
    item: &mut LegacyStartupItem,
    dst_slot: &mut [u8],
) {
    let off = usize::try_from(item.directory_offset).unwrap_or(usize::MAX);
    let len = usize::try_from(item.directory_length).unwrap_or(usize::MAX);
    let Some(dir_u16) = off.checked_add(len).and_then(|e| dir_buf.get(off..e)) else {
        item.status = VnStatus::InvalidArg as i32;
        return;
    };
    let entry_path = PathBuf::from(String::from_utf16_lossy(dir_u16)).join("entry.json");
    match guard.read(&entry_path, true) {
        Ok(RecordReadStatus::Authenticated(plain)) if plain.len() <= dst_slot.len() => {
            dst_slot[..plain.len()].copy_from_slice(&plain);
            item.status = 0;
            item.payload_length = i32::try_from(plain.len()).unwrap_or(0);
            item.migration_status = 0;
        }
        Ok(RecordReadStatus::Authenticated(_)) => {
            item.status = VnStatus::BufferTooSmall as i32;
            item.payload_length = 0;
        }
        Ok(RecordReadStatus::LegacyPlaintext) => {
            item.status = 1;
            item.migration_status = 1;
        }
        Ok(RecordReadStatus::NotFound) => item.status = 2,
        Err(_) => item.status = VnStatus::Fail as i32,
    }
}

// ---------------------------------------------------------------------------
// NativeClipboardDirectoryScan & Vault.Image & StreamCopy & ImagePreview
// ---------------------------------------------------------------------------

/// Scans local directories via Win32 `FindFirstFileW` (`vn_clipboard_directory_scan`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_directory_scan(
    root: *const u16,
    length: i32,
    excluded: *const u16,
    excluded_length: i32,
    limit: i32,
    out_handle: *mut i64,
    out_rows: *mut *const DirectoryScanRow,
    out_count: *mut i32,
    out_text: *mut *const u16,
    out_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let outs = (out_handle, out_rows, out_count, out_text, out_error);
        init_dir_scan_outs(outs)?;
        let status = run_directory_scan_ffi((root, length, excluded, excluded_length, limit), outs);
        if status == 0 {
            Ok(())
        } else {
            Err(status_from_code(status))
        }
    })
}

fn init_dir_scan_outs(
    outs: (
        *mut i64,
        *mut *const DirectoryScanRow,
        *mut i32,
        *mut *const u16,
        *mut i32,
    ),
) -> Result<(), VnStatus> {
    let (out_handle, out_rows, out_count, out_text, out_error) = outs;
    write_val(out_handle, 0)?;
    write_val(out_rows, ptr::null())?;
    write_val(out_count, 0)?;
    write_val(out_text, ptr::null())?;
    write_val(out_error, 0)
}

fn status_from_code(code: i32) -> VnStatus {
    match code {
        x if x == VnStatus::InvalidArg as i32 => VnStatus::InvalidArg,
        x if x == VnStatus::LimitExceeded as i32 => VnStatus::LimitExceeded,
        _ => VnStatus::Fail,
    }
}

fn run_directory_scan_ffi(
    inputs: (*const u16, i32, *const u16, i32, i32),
    outs: (
        *mut i64,
        *mut *const DirectoryScanRow,
        *mut i32,
        *mut *const u16,
        *mut i32,
    ),
) -> i32 {
    let (root, length, excluded, excluded_length, limit) = inputs;
    let (out_handle, out_rows, out_count, out_text, out_error) = outs;
    let Ok(root_u16) = borrow_u16_slice(root, length) else {
        return VnStatus::InvalidArg as i32;
    };
    let Ok(excl_u16) = borrow_u16_slice(excluded, excluded_length) else {
        return VnStatus::InvalidArg as i32;
    };
    if !(1..=100_001).contains(&limit) {
        return VnStatus::InvalidArg as i32;
    }
    let lim = limit.cast_unsigned() as usize;
    match scan_directory_u16(root_u16, excl_u16, lim) {
        Ok(data) => {
            let count = i32::try_from(data.rows.len()).unwrap_or(i32::MAX);
            let rows_ptr = data.rows.as_ptr();
            let text_ptr = data.text_utf16.as_ptr();
            let Ok(handle) = SCAN_HANDLES.insert(data) else {
                return VnStatus::LimitExceeded as i32;
            };
            let _ = write_val(out_handle, handle);
            let _ = write_val(out_rows, rows_ptr);
            let _ = write_val(out_count, count);
            let _ = write_val(out_text, text_ptr);
            0
        }
        Err((status, win32_err)) => {
            let _ = write_val(out_error, win32_err);
            status as i32
        }
    }
}

/// Closes a directory scan handle (`vn_clipboard_directory_scan_close`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_directory_scan_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if !SCAN_HANDLES.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Loads and authenticates a `VNC1` encrypted image from an open handle (`vn_clipboard_vault_load_image`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_vault_load_image(
    file_handle: isize,
    key: *const u8,
    key_length: i32,
    out_handle: *mut i64,
    out_length: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_handle, 0)?;
        write_val(out_length, 0)?;
        if file_handle == 0 || file_handle == -1 || key_length != 32 || key.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `key` points to 32 valid bytes.
        let key_bytes: [u8; 32] = unsafe { slice::from_raw_parts(key, 32) }
            .try_into()
            .map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `file_handle` is a caller-owned `SafeFileHandle` valid for this call; `ManuallyDrop` ensures we do NOT close it.
        let mut file = ManuallyDrop::new(unsafe { File::from_raw_handle(file_handle as HANDLE) });
        let stream_len = file.metadata().map_err(|_| VnStatus::Fail)?.len();
        file.seek(SeekFrom::Start(0)).map_err(|_| VnStatus::Fail)?;
        let buf = decrypt_vault_image_bytes(&key_bytes, &mut *file, stream_len)
            .map_err(|e| VnStatus::from(&e))?;
        let out_len = i32::try_from(buf.len()).map_err(|_| VnStatus::LimitExceeded)?;
        let handle = VAULT_IMG_HANDLES
            .insert(buf)
            .map_err(|e| VnStatus::from(&e))?;
        write_val(out_handle, handle)?;
        write_val(out_length, out_len)
    })
}

/// Reads decrypted bytes from a vault image handle (`vn_clipboard_vault_read_image`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_vault_read_image(
    handle: i64,
    offset: i32,
    output: *mut u8,
    count: i32,
) -> i32 {
    ffi_guard(|| {
        if offset < 0 || count < 0 || (count > 0 && output.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let img = VAULT_IMG_HANDLES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let start = offset.cast_unsigned() as usize;
        let end = start
            .checked_add(count.cast_unsigned() as usize)
            .ok_or(VnStatus::InvalidArg)?;
        let slice = img.get(start..end).ok_or(VnStatus::InvalidArg)?;
        if !slice.is_empty() {
            // SAFETY: `output` has `count` writable bytes.
            unsafe { ptr::copy_nonoverlapping(slice.as_ptr(), output, slice.len()) };
        }
        Ok(())
    })
}

/// Frees a decrypted vault image handle (`vn_clipboard_vault_close_image`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_vault_close_image(handle: i64) -> i32 {
    ffi_guard(|| {
        if !VAULT_IMG_HANDLES.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

type StreamReadFn = unsafe extern "system" fn(isize, *mut u8, i32) -> i32;
type StreamWriteFn = unsafe extern "system" fn(isize, *const u8, i32) -> i32;

const STREAM_QUOTA_EXCEEDED: i32 = 1;

fn stream_read_chunk(
    source: isize,
    read_fn: Option<StreamReadFn>,
    context: isize,
    buf: &mut [u8],
    error: *mut i32,
) -> Result<usize, i32> {
    if source == -1 {
        let _ = write_val(error, ERROR_INVALID_HANDLE.cast_signed());
        return Err(VnStatus::Fail as i32);
    }
    if source != 0 {
        // SAFETY: Caller owns valid open Win32 file handle `source` (not `-1`) for this call; `ManuallyDrop` avoids closing it.
        let mut src = ManuallyDrop::new(unsafe { File::from_raw_handle(source as HANDLE) });
        return src.read(buf).map_err(|e| {
            let _ = write_val(error, e.raw_os_error().unwrap_or(-1));
            VnStatus::Fail as i32
        });
    }
    let Some(read) = read_fn else {
        return Err(VnStatus::InvalidArg as i32);
    };
    let cap_i32 = i32::try_from(buf.len()).unwrap_or(65_536);
    // SAFETY: Caller guarantees valid stdcall `read` callback and `context` pointer/handle.
    let count = unsafe { read(context, buf.as_mut_ptr(), cap_i32) };
    let Ok(n) = usize::try_from(count) else {
        return Err(VnStatus::Fail as i32);
    };
    if n > buf.len() {
        return Err(VnStatus::Fail as i32);
    }
    Ok(n)
}

fn stream_write_chunk(
    destination: isize,
    write_fn: Option<StreamWriteFn>,
    context: isize,
    data: &[u8],
    error: *mut i32,
) -> Result<(), i32> {
    if destination == -1 {
        let _ = write_val(error, ERROR_INVALID_HANDLE.cast_signed());
        return Err(VnStatus::Fail as i32);
    }
    if destination != 0 {
        // SAFETY: Caller owns valid open Win32 file handle `destination` (not `-1`) for this call; `ManuallyDrop` avoids closing it.
        let mut dst = ManuallyDrop::new(unsafe { File::from_raw_handle(destination as HANDLE) });
        return dst.write_all(data).map_err(|e| {
            let _ = write_val(error, e.raw_os_error().unwrap_or(-1));
            VnStatus::Fail as i32
        });
    }
    let Some(write) = write_fn else {
        return Err(VnStatus::InvalidArg as i32);
    };
    let len_i32 = i32::try_from(data.len()).unwrap_or(i32::MAX);
    // SAFETY: Caller guarantees valid stdcall `write` callback and `context` pointer/handle.
    let rc = unsafe { write(context, data.as_ptr(), len_i32) };
    if rc != 0 {
        return Err(VnStatus::Fail as i32);
    }
    Ok(())
}

fn stream_copy_loop(
    source: isize,
    destination: isize,
    read_fn: Option<StreamReadFn>,
    write_fn: Option<StreamWriteFn>,
    context: isize,
    maximum: i64,
    written: *mut i64,
    error: *mut i32,
) -> i32 {
    let mut buf = Zeroizing::new(vec![0u8; 65_536]);
    let mut total = 0i64;
    loop {
        let n = match stream_read_chunk(source, read_fn, context, &mut buf, error) {
            Ok(0) => return VnStatus::Ok as i32,
            Ok(n) => n,
            Err(code) => return code,
        };
        let n_i64 = i64::try_from(n).unwrap_or(i64::MAX);
        if n_i64 > maximum - total {
            return STREAM_QUOTA_EXCEEDED;
        }
        if let Err(code) = stream_write_chunk(destination, write_fn, context, &buf[..n], error) {
            return code;
        }
        total += n_i64;
        if write_val(written, total).is_err() {
            return VnStatus::InvalidArg as i32;
        }
    }
}

/// Copies up to `maximum` bytes using Win32 handles or stdcall callbacks (`vn_clipboard_stream_copy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_stream_copy(
    source: isize,
    destination: isize,
    read_fn: Option<StreamReadFn>,
    write_fn: Option<StreamWriteFn>,
    context: isize,
    maximum: i64,
    written: *mut i64,
    error: *mut i32,
) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if write_val(written, 0).is_err()
            || write_val(error, 0).is_err()
            || maximum < 0
            || (source == 0 && read_fn.is_none())
            || (destination == 0 && write_fn.is_none())
        {
            return VnStatus::InvalidArg as i32;
        }
        if source == -1 || destination == -1 {
            let _ = write_val(error, ERROR_INVALID_HANDLE.cast_signed());
            return VnStatus::Fail as i32;
        }
        stream_copy_loop(
            source,
            destination,
            read_fn,
            write_fn,
            context,
            maximum,
            written,
            error,
        )
    }))
    .unwrap_or(VnStatus::Panic as i32)
}

/// Decodes and scales a clipboard preview image into BGRA32 pixels (`vn_clipboard_image_preview_sized`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_image_preview_sized(
    path: *const u16,
    path_length: i32,
    encoded: *const u8,
    encoded_length: i32,
    pixels: *mut u8,
    capacity: i32,
    target_width: i32,
    target_height: i32,
    info: *mut LegacyPreviewInfo,
) -> i32 {
    ffi_guard(|| {
        write_val(info, LegacyPreviewInfo::default())?;
        if pixels.is_null() || capacity <= 0 || path_length < 0 || encoded_length < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let src_owned = load_preview_bytes(path, path_length, encoded, encoded_length)?;
        // SAFETY: Caller provided writable `pixels` buffer of length `capacity`.
        let out_slice =
            unsafe { slice::from_raw_parts_mut(pixels, capacity.cast_unsigned() as usize) };
        let dims = decode_preview_bgra(
            &src_owned,
            PreviewDecodeOptions {
                target_width,
                target_height,
                is_personal: false,
            },
            out_slice,
        )
        .map_err(|e| VnStatus::from(&e))?;
        write_val(
            info,
            LegacyPreviewInfo {
                width: dims.width,
                height: dims.height,
                dpi_x: dims.dpi_x,
                dpi_y: dims.dpi_y,
            },
        )
    })
}

fn load_preview_bytes(
    path: *const u16,
    path_length: i32,
    encoded: *const u8,
    encoded_length: i32,
) -> Result<std::borrow::Cow<'static, [u8]>, VnStatus> {
    if path_length > 32_767 {
        return Err(VnStatus::InvalidArg);
    }
    let has_path = !path.is_null() && path_length > 0;
    let has_encoded = !encoded.is_null() && encoded_length > 0;
    if (path_length > 0 && path.is_null())
        || (encoded_length > 0 && encoded.is_null())
        || has_path == has_encoded
    {
        return Err(VnStatus::InvalidArg);
    }
    if has_encoded {
        // SAFETY: Caller pinned `encoded` for `encoded_length` bytes; slice only used within call scope.
        let bytes =
            unsafe { slice::from_raw_parts(encoded, encoded_length.cast_unsigned() as usize) };
        return Ok(std::borrow::Cow::Owned(bytes.to_vec()));
    }
    let p = borrow_utf16_as_string(path, path_length)?;
    let owned = std::fs::read(p).map_err(|_| VnStatus::Fail)?;
    Ok(std::borrow::Cow::Owned(owned))
}
