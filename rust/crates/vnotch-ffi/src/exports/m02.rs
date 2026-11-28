//! M02 Security, I18n & Log FFI exports (ABI 2.2 coarse UTF-8 API + Phase 4-5 ABI 2.1 compat shims).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::ptr;
use std::slice;
use std::sync::atomic::AtomicI64;

use vnotch_core::i18n::{
    LocaleService, extract_embedded_resource_code, resolve_default_culture, resolve_flow_direction,
};
use vnotch_core::log::capture_policy::try_capture_packed;
use vnotch_core::log::crash_reporter::{
    DurationParts, format_duration_seconds, should_rotate_log, write_crash_report,
};
use vnotch_core::log::runtime_log::{
    LogLevel, RuntimeLogEngine, is_level_enabled, resolve_queue_capacity, should_forward_level,
    should_forward_to_crash_reporter, should_rotate_log as runtime_should_rotate,
};
use vnotch_core::seam::SecretProtector;
use vnotch_core::security::dpapi::{protect_utf8, unprotect_utf8};
use vnotch_core::security::integrity::{
    StreamingSha256, UriParts, check_download_origin, compute_file_sha256_hex, eval_url_policy,
    is_official_release_url, is_release_asset_host, is_trusted_download_uri,
    is_trusted_release_redirect, parse_zone_identifier, parse_zone_identifier_details,
};
use vnotch_core::security::launcher::{classify_url_prefix, is_allowed_scheme, validate_url};
use vnotch_core::security::paths::{
    SafeDeleteMode, inspect_delete_path_safety, is_blocked_reparse_tag, is_directory_attr,
    is_drive_root, is_reparse_point_attr, local_path_is_unc, local_path_is_unc_cpp_compat,
    migrate_legacy_local_data, paths_overlap, safe_delete_path,
};
use vnotch_core::security::scrubber::{scrub_chunks, scrub_into};
use vnotch_core::security::version::{
    AssemblyVersionInput, format_assembly_version, resolve_app_version, strip_informational,
};
use zeroize::Zeroizing;

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::{HandleRegistry, ImmortalRegistry};
use crate::sys::dpapi::Win32DpapiProtector;
use crate::sys::fs::Win32ReparseInspector;

static LOG_REGISTRY: ImmortalRegistry<RuntimeLogEngine> = ImmortalRegistry::new();
static LOCALE_REGISTRY: HandleRegistry<LocaleService> = HandleRegistry::new();
static SHA256_REGISTRY: HandleRegistry<StreamingSha256> = HandleRegistry::new();

/// Shared naturally aligned caller-allocates buffer transform request (24 bytes).
#[repr(C)]
pub struct VnBufferTransformRequest {
    /// Input UTF-8 or binary pointer.
    pub in_ptr: *const u8,
    /// Caller-allocated output buffer pointer (nullable when querying required length).
    pub out_buf: *mut u8,
    /// Input byte length.
    pub in_len: u32,
    /// Output buffer capacity in bytes.
    pub out_cap: u32,
}
const _: () = assert!(size_of::<VnBufferTransformRequest>() == 24);

/// Request struct for `vn_log_create` (24 bytes).
#[repr(C)]
pub struct VnRuntimeLogCreateRequest {
    /// UTF-8 log file path pointer.
    pub log_path_utf8: *const u8,
    /// Path byte length.
    pub path_len: u32,
    /// Minimum [`LogLevel`] integer (`0..=5`).
    pub min_level: i32,
    /// Bit 0 = force initial session rotation.
    pub flags: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}
const _: () = assert!(size_of::<VnRuntimeLogCreateRequest>() == 24);

/// Request struct for `vn_log_write` (40 bytes).
#[repr(C)]
pub struct VnRuntimeLogWriteRequest {
    /// Category UTF-8 pointer.
    pub cat_utf8: *const u8,
    /// Raw message UTF-8 pointer.
    pub msg_utf8: *const u8,
    /// Optional caller buffer receiving scrubbed UTF-8 message.
    pub out_scrubbed_buf: *mut u8,
    /// Entry [`LogLevel`] integer (`0..=5`).
    pub level: i32,
    /// Category byte length.
    pub cat_len: u32,
    /// Message byte length.
    pub msg_len: u32,
    /// Capacity of `out_scrubbed_buf` in bytes.
    pub scrubbed_cap: u32,
}
const _: () = assert!(size_of::<VnRuntimeLogWriteRequest>() == 40);

/// Request struct for `vn_crash_reporter_write_utf8` (32 bytes).
#[repr(C)]
pub struct VnCrashReportWriteRequest {
    /// Optional UTF-8 crash log destination path.
    pub crash_path_utf8: *const u8,
    /// Raw crash report UTF-8 pointer.
    pub raw_report_utf8: *const u8,
    /// Crash path byte length.
    pub path_len: u32,
    /// Report byte length.
    pub report_len: u32,
    /// Bit 0 = write scrubbed report to disk.
    pub flags: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}
const _: () = assert!(size_of::<VnCrashReportWriteRequest>() == 32);

/// Request struct for `vn_sec_safe_delete_path_utf8` (32 bytes).
#[repr(C)]
pub struct VnSafeDeleteRequest {
    /// Target path UTF-8 pointer.
    pub path_utf8: *const u8,
    /// Optional JSON array of allowed UNC `AppData` roots.
    pub allowed_roots_json: *const u8,
    /// Target path byte length.
    pub path_len: u32,
    /// JSON byte length.
    pub roots_len: u32,
    /// Deletion mode (`0 = File`, `1 = Directory`, `2 = ShortcutDirectory`).
    pub mode: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}
const _: () = assert!(size_of::<VnSafeDeleteRequest>() == 32);

/// Request struct for `vn_sec_app_version_resolve_utf8` (48 bytes).
#[repr(C)]
pub struct VnAppVersionResolveRequest {
    /// Optional informational version UTF-8 pointer.
    pub info_utf8: *const u8,
    /// Output UTF-8 buffer.
    pub out_buf: *mut u8,
    /// Informational version byte length.
    pub info_len: u32,
    /// Output buffer capacity in bytes.
    pub out_cap: u32,
    /// Assembly major version.
    pub major: i32,
    /// Assembly minor version.
    pub minor: i32,
    /// Assembly build number.
    pub build: i32,
    /// Assembly revision number.
    pub rev: i32,
    /// Non-zero when numeric assembly version is present.
    pub has_ver: u8,
    /// Explicit alignment padding (`[0; 7]`).
    pub reserved: [u8; 7],
}
const _: () = assert!(size_of::<VnAppVersionResolveRequest>() == 48);

/// Request struct for `vn_sec_integrity_eval_url_utf8` (16 bytes).
#[repr(C)]
pub struct VnUrlEvalRequest {
    /// Target URL or host UTF-8 pointer.
    pub url_utf8: *const u8,
    /// Byte length of `url_utf8`.
    pub url_len: u32,
    /// Evaluation mode (`0 = TrustedDownloadUri`, `1 = OfficialReleaseUrl`, `2 = ReleaseAssetHost`, `3 = TrustedRedirect`).
    pub mode: u32,
}
const _: () = assert!(size_of::<VnUrlEvalRequest>() == 16);

/// Request struct for `vn_sec_safe_delete_validate_utf8` (24 bytes).
#[repr(C)]
pub struct VnSafeDeleteValidateRequest {
    /// Target path UTF-8 pointer.
    pub path_utf8: *const u8,
    /// Optional JSON array of allowed UNC `AppData` roots.
    pub allowed_roots_json: *const u8,
    /// Target path byte length.
    pub path_len: u32,
    /// JSON byte length.
    pub roots_len: u32,
}
const _: () = assert!(size_of::<VnSafeDeleteValidateRequest>() == 24);

/// Request struct for `vn_sec_safe_delete_paths_overlap_utf8` (24 bytes).
#[repr(C)]
pub struct VnPathsOverlapRequest {
    /// First Windows path UTF-8 pointer.
    pub left_utf8: *const u8,
    /// Second Windows path UTF-8 pointer.
    pub right_utf8: *const u8,
    /// Byte length of `left_utf8`.
    pub left_len: u32,
    /// Byte length of `right_utf8`.
    pub right_len: u32,
}
const _: () = assert!(size_of::<VnPathsOverlapRequest>() == 24);

// ============================================================================
// Pointer & Buffer Marshaling Helpers
// ============================================================================

/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable initialized bytes.
unsafe fn read_bytes<'a>(ptr: *const u8, len: u32) -> Result<&'a [u8], VnStatus> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Non-null `ptr` verified and caller guarantees `len` readable bytes.
    Ok(unsafe { slice::from_raw_parts(ptr, len as usize) })
}

/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable bytes.
unsafe fn read_utf8<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    // SAFETY: Forwarded to `read_bytes` under the same validity preconditions.
    let bytes = unsafe { read_bytes(ptr, len)? };
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

#[inline]
fn is_valid_out_ptr<T>(ptr: *mut T) -> bool {
    !ptr.is_null() && ptr.is_aligned()
}

/// # Safety
/// Caller must ensure `out_len` is valid and writable, and `out_buf` is writable for `out_cap` bytes.
unsafe fn write_bytes_out(
    src: &[u8],
    out_buf: *mut u8,
    out_cap: u32,
    out_len: *mut u32,
) -> Result<(), VnStatus> {
    if !is_valid_out_ptr(out_len) {
        return Err(VnStatus::InvalidArg);
    }
    let req = u32::try_from(src.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` is verified non-null, aligned, and writable by caller.
    unsafe { *out_len = req };
    if src.is_empty() {
        return Ok(());
    }
    if out_buf.is_null() || out_cap < req {
        return Err(VnStatus::BufferTooSmall);
    }
    // SAFETY: `src` and `out_buf` are non-overlapping and `out_buf` has `out_cap >= req` bytes.
    unsafe { ptr::copy_nonoverlapping(src.as_ptr(), out_buf, src.len()) };
    Ok(())
}

/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable `u16` elements.
unsafe fn read_u16_strict<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
    if len < 0 || (!ptr.is_null() && !ptr.is_aligned()) || (len > 0 && ptr.is_null()) {
        return Err(VnStatus::InvalidArg);
    }
    if len == 0 {
        return Ok(&[]);
    }
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: `ptr` is non-null, aligned, and `count` > 0 is guaranteed readable by caller.
    Ok(unsafe { slice::from_raw_parts(ptr, count) })
}

/// # Safety
/// Caller must ensure `ptr` (when non-null and `len > 0`) points to `len` readable `u16` elements.
unsafe fn read_u16_permissive<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
    if !ptr.is_null() && !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    if ptr.is_null() || len <= 0 {
        return Ok(&[]);
    }
    let Ok(count) = usize::try_from(len) else {
        return Ok(&[]);
    };
    // SAFETY: `ptr` is non-null, aligned, and `count` > 0 is guaranteed readable by caller.
    Ok(unsafe { slice::from_raw_parts(ptr, count) })
}

/// # Safety
/// Caller must ensure `out_len` is valid and `out_buf` is writable for `out_cap` `u16` units.
unsafe fn write_u16_out(
    src: &str,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> Result<(), VnStatus> {
    if !is_valid_out_ptr(out_len) || (!out_buf.is_null() && !out_buf.is_aligned()) {
        return Err(VnStatus::InvalidArg);
    }
    let required = if src.is_ascii() {
        src.len()
    } else {
        src.encode_utf16().count()
    };
    let req_i32 = i32::try_from(required).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` is verified non-null and aligned.
    unsafe { *out_len = req_i32 };
    if required == 0 {
        return Ok(());
    }
    if out_buf.is_null() || out_cap < req_i32 {
        return Err(VnStatus::BufferTooSmall);
    }
    // SAFETY: `out_buf` is non-null and aligned with capacity `out_cap >= req_i32`.
    let dst = unsafe { slice::from_raw_parts_mut(out_buf, required) };
    if src.is_ascii() {
        let (d_chunks, d_rem) = dst.as_chunks_mut::<8>();
        let (s_chunks, s_rem) = src.as_bytes().as_chunks::<8>();
        for (dc, sc) in d_chunks.iter_mut().zip(s_chunks) {
            for i in 0..8 {
                dc[i] = u16::from(sc[i]);
            }
        }
        for (slot, &b) in d_rem.iter_mut().zip(s_rem) {
            *slot = u16::from(b);
        }
    } else {
        for (slot, unit) in dst.iter_mut().zip(src.encode_utf16()) {
            *slot = unit;
        }
    }
    Ok(())
}

/// # Safety
/// Caller must ensure `out_len` is valid and `out_buf` is writable for `out_cap` bytes.
unsafe fn write_bytes_i32(
    src: &[u8],
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> Result<(), VnStatus> {
    if !is_valid_out_ptr(out_len) {
        return Err(VnStatus::InvalidArg);
    }
    let req_i32 = i32::try_from(src.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` is verified non-null and aligned.
    unsafe { *out_len = req_i32 };
    if src.is_empty() {
        return Ok(());
    }
    if out_buf.is_null() || out_cap < req_i32 {
        return Err(VnStatus::BufferTooSmall);
    }
    // SAFETY: `out_buf` has `out_cap >= req_i32` writable bytes.
    unsafe { ptr::copy_nonoverlapping(src.as_ptr(), out_buf, src.len()) };
    Ok(())
}

/// # Safety
/// `req` must be a valid aligned pointer to `T` when non-null.
unsafe fn read_req<'a, T>(req: *const T) -> Result<&'a T, VnStatus> {
    if req.is_null() || !req.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Non-null, aligned `req` verified above; caller guarantees valid initialized `T`.
    Ok(unsafe { &*req })
}

fn owned_string_into(s: String, out: *mut VnOwnedBytes) -> Result<(), VnStatus> {
    if !is_valid_out_ptr(out) {
        return Err(VnStatus::InvalidArg);
    }
    let owned = VnOwnedBytes::from_string(s).map_err(|e| VnStatus::from(&e))?;
    // SAFETY: `out` is verified non-null, aligned, and writable.
    unsafe { *out = owned };
    Ok(())
}

// ============================================================================
// ABI 2.2 Coarse UTF-8 Public Exports (<= 4 params)
// ============================================================================

/// Scrubs UTF-8 input in caller-allocated output buffer (`out_changed = 0` when unchanged).
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_scrub_utf8(
    req: *const VnBufferTransformRequest,
    out_len: *mut u32,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) || out_changed.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` and `out_changed` are verified non-null and aligned.
        unsafe {
            *out_len = 0;
            *out_changed = 0;
        }
        // SAFETY: `req` pointer validity is validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: `req.in_ptr` and `req.in_len` are validated inside `read_utf8`.
        let input = unsafe { read_utf8(req.in_ptr, req.in_len)? };
        if input.is_empty() {
            return Ok(());
        }
        // SAFETY: `req.out_buf`, `out_len`, and `out_changed` validated inside `scrub_utf8_into_buf`.
        unsafe { scrub_utf8_into_buf(input, req, out_len, out_changed) }
    })
}

/// # Safety
/// `out_len` and `out_changed` must be non-null; `req.out_buf` must be writable for `req.out_cap` bytes if non-null.
unsafe fn scrub_utf8_into_buf(
    input: &str,
    req: &VnBufferTransformRequest,
    out_len: *mut u32,
    out_changed: *mut u8,
) -> Result<(), VnStatus> {
    let cap = usize::try_from(req.out_cap).unwrap_or(0);
    let mut required = 0usize;
    let mut cursor = 0usize;
    let mut out_opt = (!req.out_buf.is_null() && cap > 0).then(|| {
        // SAFETY: Caller provides `req.out_buf` writable for `cap` bytes.
        unsafe { slice::from_raw_parts_mut(req.out_buf, cap) }
    });
    let changed = scrub_chunks(input, |chunk| {
        let src = chunk.as_bytes();
        let end = required.saturating_add(src.len());
        if let Some(dst) = out_opt.as_deref_mut()
            && end <= dst.len()
        {
            dst[cursor..end].copy_from_slice(src);
            cursor = end;
        }
        required = end;
    });
    if !changed {
        return Ok(());
    }
    // SAFETY: `out_changed` is verified non-null.
    unsafe { *out_changed = 1 };
    let req_u32 = u32::try_from(required).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` is verified non-null.
    unsafe { *out_len = req_u32 };
    if req.out_buf.is_null() || req.out_cap < req_u32 {
        return Err(VnStatus::BufferTooSmall);
    }
    Ok(())
}

/// Protects a UTF-8 secret via Win32 DPAPI into `"enc:<base64>"` UTF-8 bytes.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_dpapi_protect_utf8(
    req: *const VnBufferTransformRequest,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Input slice validated inside `read_utf8`.
        let plaintext = unsafe { read_utf8(req.in_ptr, req.in_len)? };
        let protected =
            protect_utf8(&Win32DpapiProtector, plaintext).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: Output buffer validated inside `write_bytes_out`.
        unsafe { write_bytes_out(protected.as_bytes(), req.out_buf, req.out_cap, out_len) }
    })
}

/// Unprotects UTF-8 `"enc:<base64>"` via Win32 DPAPI into zeroized plaintext buffer.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_dpapi_unprotect_utf8(
    req: *const VnBufferTransformRequest,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Input slice validated inside `read_utf8`.
        let stored = unsafe { read_utf8(req.in_ptr, req.in_len)? };
        let plain: Zeroizing<String> =
            unprotect_utf8(&Win32DpapiProtector, stored).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: Output buffer validated inside `write_bytes_out`.
        unsafe { write_bytes_out(plain.as_bytes(), req.out_buf, req.out_cap, out_len) }
    })
}

/// Creates a [`RuntimeLogEngine`] session handle in the loader-lock-safe [`ImmortalRegistry`].
#[unsafe(no_mangle)]
pub extern "system" fn vn_log_create(
    req: *const VnRuntimeLogCreateRequest,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_handle) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_handle` is verified non-null and aligned.
        unsafe { *out_handle = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Path slice validated inside `read_utf8`.
        let path = unsafe { read_utf8(req.log_path_utf8, req.path_len)? };
        let level = LogLevel::try_from(req.min_level).map_err(|e| VnStatus::from(&e))?;
        let engine = RuntimeLogEngine::create(Path::new(path), level, (req.flags & 1) != 0)
            .map_err(|e| VnStatus::from(&e))?;
        let handle = LOG_REGISTRY
            .insert(engine)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` is verified non-null and aligned.
        unsafe { *out_handle = handle };
        Ok(())
    })
}

/// Flushes and shuts down a [`RuntimeLogEngine`] handle up to `timeout_ms`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_log_destroy(handle: i64, timeout_ms: u32) -> i32 {
    ffi_guard(|| {
        let Some(engine) = LOG_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let _ = LOG_REGISTRY.remove(handle);
        engine.shutdown(timeout_ms).map_err(|e| VnStatus::from(&e))
    })
}

/// Scrubs and enqueues a runtime log entry, optionally returning the scrubbed UTF-8 message.
#[unsafe(no_mangle)]
pub extern "system" fn vn_log_write(
    handle: i64,
    req: *const VnRuntimeLogWriteRequest,
    out_scrubbed_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !out_scrubbed_len.is_null() {
            if !out_scrubbed_len.is_aligned() {
                return Err(VnStatus::InvalidArg);
            }
            // SAFETY: `out_scrubbed_len` is verified non-null and aligned.
            unsafe { *out_scrubbed_len = 0 };
        }
        let Some(engine) = LOG_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Category and message slices validated inside `read_utf8`.
        let category = unsafe { read_utf8(req.cat_utf8, req.cat_len)? };
        // SAFETY: Message slice validated inside `read_utf8`.
        let message = unsafe { read_utf8(req.msg_utf8, req.msg_len)? };
        let level = LogLevel::try_from(req.level).map_err(|e| VnStatus::from(&e))?;
        let scrubbed = RuntimeLogEngine::scrub_only(message);
        if !out_scrubbed_len.is_null() {
            let req_len = u32::try_from(scrubbed.len()).map_err(|_| VnStatus::LimitExceeded)?;
            // SAFETY: `out_scrubbed_len` is verified non-null.
            unsafe { *out_scrubbed_len = req_len };
            if !req.out_scrubbed_buf.is_null() {
                if req.scrubbed_cap < req_len {
                    return Err(VnStatus::BufferTooSmall);
                }
                // SAFETY: `out_scrubbed_buf` has `scrubbed_cap >= req_len` writable bytes.
                unsafe {
                    ptr::copy_nonoverlapping(
                        scrubbed.as_ptr(),
                        req.out_scrubbed_buf,
                        scrubbed.len(),
                    );
                };
            }
        }
        let _ = engine.enqueue_scrubbed(level, category, &scrubbed);
        Ok(())
    })
}

/// Flushes pending runtime log entries up to `timeout_ms`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_log_flush(handle: i64, timeout_ms: u32) -> i32 {
    ffi_guard(|| {
        let Some(engine) = LOG_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        engine.flush(timeout_ms).map_err(|e| VnStatus::from(&e))
    })
}

/// Updates the runtime log minimum level and disk capture flag.
#[unsafe(no_mangle)]
pub extern "system" fn vn_log_set_level(handle: i64, min_level: i32, disk_enabled: u8) -> i32 {
    ffi_guard(|| {
        let Some(engine) = LOG_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let level = LogLevel::try_from(min_level).map_err(|e| VnStatus::from(&e))?;
        engine.set_level(level, disk_enabled != 0);
        Ok(())
    })
}

/// Clears runtime log files and optional crash log files safely on the writer thread.
#[unsafe(no_mangle)]
pub extern "system" fn vn_log_clear(
    handle: i64,
    crash_path_utf8: *const u8,
    crash_len: u32,
) -> i32 {
    ffi_guard(|| {
        let Some(engine) = LOG_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: Path slice validated inside `read_utf8`.
        let crash_str = unsafe { read_utf8(crash_path_utf8, crash_len)? };
        let crash = (!crash_str.is_empty()).then(|| Path::new(crash_str));
        engine.clear(crash).map_err(|e| VnStatus::from(&e))
    })
}

/// Lock-free diagnostic capture rate limiter (`<= 32` entries/sec).
#[unsafe(no_mangle)]
pub extern "system" fn vn_diagnostic_log_try_capture(
    state_window_and_count: *mut i64,
    tick_count_ms: i64,
    out_captured: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if state_window_and_count.is_null()
            || !state_window_and_count.is_aligned()
            || out_captured.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `state_window_and_count` is verified non-null and aligned; `AtomicI64` has
        // identical size and alignment as `i64`.
        let atomic = unsafe { AtomicI64::from_ptr(state_window_and_count) };
        let captured = try_capture_packed(atomic, tick_count_ms);
        // SAFETY: `out_captured` is verified non-null.
        unsafe { *out_captured = u8::from(captured) };
        Ok(())
    })
}

/// Redacts a crash report, optionally writes it to disk (rotating over `2 MiB`), and returns owned UTF-8.
#[unsafe(no_mangle)]
pub extern "system" fn vn_crash_reporter_write_utf8(
    req: *const VnCrashReportWriteRequest,
    out_scrubbed_report: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_scrubbed_report) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_scrubbed_report` is verified non-null and aligned.
        unsafe { *out_scrubbed_report = VnOwnedBytes::empty() };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Path and report slices validated inside `read_utf8`.
        let path_str = unsafe { read_utf8(req.crash_path_utf8, req.path_len)? };
        // SAFETY: Report slice validated inside `read_utf8`.
        let raw_report = unsafe { read_utf8(req.raw_report_utf8, req.report_len)? };
        let path = (!path_str.is_empty()).then(|| Path::new(path_str));
        let scrubbed = write_crash_report(path, raw_report, (req.flags & 1) != 0);
        owned_string_into(scrubbed, out_scrubbed_report)
    })
}

/// Checks `<file_path>:Zone.Identifier` ADS for untrusted origin URLs.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_integrity_check_origin_utf8(
    file_path_utf8: *const u8,
    path_len: u32,
    out_is_trusted: *mut u8,
    out_untrusted_url: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_is_trusted.is_null() || !is_valid_out_ptr(out_untrusted_url) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_is_trusted` and `out_untrusted_url` are verified non-null and aligned.
        unsafe {
            *out_is_trusted = 1;
            *out_untrusted_url = VnOwnedBytes::empty();
        }
        // SAFETY: Path slice validated inside `read_utf8`.
        let path_str = unsafe { read_utf8(file_path_utf8, path_len)? };
        let (trusted, untrusted_url) = check_download_origin(Path::new(path_str));
        // SAFETY: `out_is_trusted` is verified non-null.
        unsafe { *out_is_trusted = u8::from(trusted) };
        if let Some(url) = untrusted_url {
            owned_string_into(url, out_untrusted_url)?;
        }
        Ok(())
    })
}

/// Streams a file and writes its 64-char lowercase hex SHA-256 into `req.out_buf`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_integrity_sha256_file_utf8(
    req: *const VnBufferTransformRequest,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Path slice validated inside `read_utf8`.
        let path_str = unsafe { read_utf8(req.in_ptr, req.in_len)? };
        let hex = compute_file_sha256_hex(Path::new(path_str)).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: Output buffer validated inside `write_bytes_out`.
        unsafe { write_bytes_out(hex.as_bytes(), req.out_buf, req.out_cap, out_len) }
    })
}

/// Creates a [`LocaleService`] handle from optional JSON config (`{"externalDirs":[...]}`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_create(
    config_json: *const u8,
    json_len: u32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_handle) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_handle` is verified non-null and aligned.
        unsafe { *out_handle = 0 };
        // SAFETY: Config JSON slice validated inside `read_bytes`.
        let json = unsafe { read_bytes(config_json, json_len)? };
        let service = LocaleService::from_config_json(json).map_err(|e| VnStatus::from(&e))?;
        let handle = LOCALE_REGISTRY
            .insert(service)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` is verified non-null and aligned.
        unsafe { *out_handle = handle };
        Ok(())
    })
}

/// Destroys a [`LocaleService`] handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if LOCALE_REGISTRY.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Switches the active language (evicting inactive locales) and returns the resolved culture tag.
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_set_language(
    handle: i64,
    lang_utf8: *const u8,
    lang_len: u32,
    out_culture_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_culture_utf8) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_culture_utf8` is verified non-null and aligned.
        unsafe { *out_culture_utf8 = VnOwnedBytes::empty() };
        let Some(service) = LOCALE_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: Language slice validated inside `read_utf8`.
        let lang = unsafe { read_utf8(lang_utf8, lang_len)? };
        let culture = service.set_language(lang);
        owned_string_into(culture, out_culture_utf8)
    })
}

/// Looks up a localized string by UTF-8 key (`in_ptr`/`in_len`) into caller buffer (`out_buf`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_get(
    handle: i64,
    req: *const VnBufferTransformRequest,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = 0 };
        let Some(service) = LOCALE_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Key slice validated inside `read_utf8`.
        let key = unsafe { read_utf8(req.in_ptr, req.in_len)? };
        service.get_with(key, |value| {
            // SAFETY: Output buffer validated inside `write_bytes_out`.
            unsafe { write_bytes_out(value.as_bytes(), req.out_buf, req.out_cap, out_len) }
        })
    })
}

/// Returns available languages as a JSON array (`[{"code":"en","name":"English"},...]`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_available_languages(
    handle: i64,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_json) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_json` is verified non-null and aligned.
        unsafe { *out_json = VnOwnedBytes::empty() };
        let Some(service) = LOCALE_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let langs = service.available_languages();
        let json = serde_json::to_string(&langs).map_err(|_| VnStatus::Fail)?;
        owned_string_into(json, out_json)
    })
}

/// Finds all cross-language translations matching `text_utf8` as a JSON string array.
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_find_translations(
    handle: i64,
    text_utf8: *const u8,
    text_len: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_json) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_json` is verified non-null and aligned.
        unsafe { *out_json = VnOwnedBytes::empty() };
        let Some(service) = LOCALE_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        // SAFETY: Text slice validated inside `read_utf8`.
        let text = unsafe { read_utf8(text_utf8, text_len)? };
        let matches = service.find_translations(text);
        let json = serde_json::to_string(&matches).map_err(|_| VnStatus::Fail)?;
        owned_string_into(json, out_json)
    })
}

/// Coarse UNC detection (`file://localhost/...` returns `1` matching `path-unc-cases.json`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_local_path_is_unc_utf8(
    path_utf8: *const u8,
    path_len: u32,
    out_is_unc: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if !out_is_unc.is_null() {
            // SAFETY: `out_is_unc` is verified non-null.
            unsafe { *out_is_unc = 0 };
        }
        if out_is_unc.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Path slice validated inside `read_utf8`.
        let path = unsafe { read_utf8(path_utf8, path_len)? };
        // SAFETY: `out_is_unc` is verified non-null.
        unsafe { *out_is_unc = u8::from(local_path_is_unc(path)) };
        Ok(())
    })
}

/// Safely deletes a file, directory tree, or shortcut directory with Win32 reparse-point checks.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_safe_delete_path_utf8(req: *const VnSafeDeleteRequest) -> i32 {
    ffi_guard(|| {
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Target path validated inside `read_utf8`.
        let path = unsafe { read_utf8(req.path_utf8, req.path_len)? };
        // SAFETY: Allowed roots JSON validated inside `read_bytes`.
        let roots_bytes = unsafe { read_bytes(req.allowed_roots_json, req.roots_len)? };
        let roots: Vec<String> = if roots_bytes.is_empty() {
            Vec::new()
        } else {
            serde_json::from_slice(roots_bytes).map_err(|_| VnStatus::InvalidArg)?
        };
        let mode = SafeDeleteMode::try_from(req.mode).map_err(|e| VnStatus::from(&e))?;
        safe_delete_path(Path::new(path), mode, &roots, &Win32ReparseInspector)
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Validates an outbound URL against `SafeLauncher`'s allowlist.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_safe_launcher_validate_url_utf8(
    url_utf8: *const u8,
    url_len: u32,
    out_allowed: *mut u8,
    out_class: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_allowed.is_null() || !is_valid_out_ptr(out_class) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_allowed` and `out_class` are verified non-null and aligned.
        unsafe {
            *out_allowed = 0;
            *out_class = 0;
        }
        // SAFETY: URL slice validated inside `read_utf8`.
        let url = unsafe { read_utf8(url_utf8, url_len)? };
        let (allowed, cls) = validate_url(url);
        // SAFETY: Output pointers are verified non-null and aligned.
        unsafe {
            *out_allowed = u8::from(allowed);
            *out_class = cls as i32;
        }
        Ok(())
    })
}

/// Migrates legacy `VNotch` local data into `V-Notch` under `local_app_data_utf8` (or `%LOCALAPPDATA%` when empty).
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_app_paths_migrate_legacy_utf8(
    local_app_data_utf8: *const u8,
    len: u32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Path slice validated inside `read_utf8`.
        let raw = unsafe { read_utf8(local_app_data_utf8, len)? };
        let base = if raw.is_empty() {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .ok_or(VnStatus::Fail)?
        } else {
            PathBuf::from(raw)
        };
        migrate_legacy_local_data(&base, &Win32ReparseInspector).map_err(|e| VnStatus::from(&e))
    })
}

/// Resolves the canonical application version string into `req.out_buf`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_app_version_resolve_utf8(
    req: *const VnAppVersionResolveRequest,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Informational version slice validated inside `read_utf8`.
        let info = unsafe { read_utf8(req.info_utf8, req.info_len)? };
        let resolved = resolve_app_version(
            &AssemblyVersionInput {
                has_version: req.has_ver != 0,
                major: req.major,
                minor: req.minor,
                build: req.build,
                revision: req.rev,
            },
            (!info.is_empty()).then_some(info),
        );
        // SAFETY: Output buffer validated inside `write_bytes_out`.
        unsafe { write_bytes_out(resolved.as_bytes(), req.out_buf, req.out_cap, out_len) }
    })
}

/// Protects arbitrary binary bytes via Win32 DPAPI into [`VnOwnedBytes`].
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_dpapi_protect_bytes(
    req: *const VnBufferTransformRequest,
    out_bytes: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_bytes) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_bytes` verified non-null and aligned.
        unsafe { *out_bytes = VnOwnedBytes::empty() };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Input bytes validated inside `read_bytes`.
        let plain = unsafe { read_bytes(req.in_ptr, req.in_len)? };
        let enc = Win32DpapiProtector
            .protect(plain)
            .map_err(|e| VnStatus::from(&e))?;
        let owned = VnOwnedBytes::from_vec(enc).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_bytes` verified non-null and aligned.
        unsafe { *out_bytes = owned };
        Ok(())
    })
}

/// Unprotects arbitrary DPAPI ciphertext bytes into [`VnOwnedBytes`].
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_dpapi_unprotect_bytes(
    req: *const VnBufferTransformRequest,
    out_bytes: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_bytes) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_bytes` verified non-null and aligned.
        unsafe { *out_bytes = VnOwnedBytes::empty() };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Input bytes validated inside `read_bytes`.
        let enc = unsafe { read_bytes(req.in_ptr, req.in_len)? };
        let plain = Win32DpapiProtector
            .unprotect(enc)
            .map_err(|e| VnStatus::from(&e))?;
        let owned = VnOwnedBytes::from_vec(plain).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_bytes` verified non-null and aligned.
        unsafe { *out_bytes = owned };
        Ok(())
    })
}

/// Parses `Zone.Identifier` content into UTF-8 JSON (`{"zoneId": i32, "hostUrl": Option<String>, "referrerUrl": Option<String>}`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_integrity_parse_zone_utf8(
    content_utf8: *const u8,
    content_len: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_json) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_json` verified non-null and aligned.
        unsafe { *out_json = VnOwnedBytes::empty() };
        // SAFETY: Content slice validated inside `read_utf8`.
        let content = unsafe { read_utf8(content_utf8, content_len)? };
        let details = parse_zone_identifier_details(content);
        let json = serde_json::to_string(&details).map_err(|_| VnStatus::Fail)?;
        owned_string_into(json, out_json)
    })
}

/// Evaluates an integrity URL/host policy (`mode: 0..=3`) for UTF-8 input.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_integrity_eval_url_utf8(
    req: *const VnUrlEvalRequest,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_allowed.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_allowed` verified non-null.
        unsafe { *out_allowed = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: URL slice validated inside `read_utf8`.
        let url = unsafe { read_utf8(req.url_utf8, req.url_len)? };
        let allowed = eval_url_policy(url, req.mode).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_allowed` verified non-null.
        unsafe { *out_allowed = u8::from(allowed) };
        Ok(())
    })
}

/// Discovers and merges external locale JSON files from `dir_utf8` into an existing [`LocaleService`].
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_discover_dir_utf8(
    handle: i64,
    dir_utf8: *const u8,
    dir_len: u32,
) -> i32 {
    ffi_guard(|| {
        let service = LOCALE_REGISTRY
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Directory slice validated inside `read_utf8`.
        let dir = unsafe { read_utf8(dir_utf8, dir_len)? };
        service
            .discover_dir(Path::new(dir))
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Returns a JSON array of all registered localization keys for `lang_utf8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_keys_utf8(
    handle: i64,
    lang_utf8: *const u8,
    lang_len: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_json) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_json` verified non-null and aligned.
        unsafe { *out_json = VnOwnedBytes::empty() };
        let service = LOCALE_REGISTRY
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Language slice validated inside `read_utf8`.
        let lang = unsafe { read_utf8(lang_utf8, lang_len)? };
        let keys = service.keys_for_language(lang);
        let json = serde_json::to_string(&keys).map_err(|_| VnStatus::Fail)?;
        owned_string_into(json, out_json)
    })
}

/// Resolves a language tag case-insensitively to its canonical registered code (`"en"` fallback).
#[unsafe(no_mangle)]
pub extern "system" fn vn_locale_canonical_language_utf8(
    handle: i64,
    lang_utf8: *const u8,
    lang_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_utf8) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_utf8` verified non-null and aligned.
        unsafe { *out_utf8 = VnOwnedBytes::empty() };
        let service = LOCALE_REGISTRY
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Language slice validated inside `read_utf8`.
        let lang = unsafe { read_utf8(lang_utf8, lang_len)? };
        owned_string_into(service.canonical_language(lang), out_utf8)
    })
}

/// Validates safe-deletion eligibility and target metadata (`1=valid, 2=blocked_reparse, 4=exists, 8=is_dir`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_safe_delete_validate_utf8(
    req: *const VnSafeDeleteValidateRequest,
    out_flags: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_flags) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_flags` verified non-null and aligned.
        unsafe { *out_flags = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Path and roots JSON validated inside `read_utf8` / `read_bytes`.
        let path = unsafe { read_utf8(req.path_utf8, req.path_len)? };
        // SAFETY: Optional roots JSON validated inside `read_bytes`.
        let roots_bytes = unsafe { read_bytes(req.allowed_roots_json, req.roots_len)? };
        let roots: Vec<String> = if roots_bytes.is_empty() {
            Vec::new()
        } else {
            serde_json::from_slice(roots_bytes).map_err(|_| VnStatus::InvalidArg)?
        };
        let flags = inspect_delete_path_safety(Path::new(path), &roots, &Win32ReparseInspector)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_flags` verified non-null and aligned.
        unsafe { *out_flags = flags };
        Ok(())
    })
}

/// Checks whether two Windows paths overlap (case-insensitive normalized comparison).
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_safe_delete_paths_overlap_utf8(
    req: *const VnPathsOverlapRequest,
    out_overlaps: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_overlaps.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_overlaps` verified non-null.
        unsafe { *out_overlaps = 0 };
        // SAFETY: `req` validated inside `read_req`.
        let req = unsafe { read_req(req)? };
        // SAFETY: Left and right path slices validated inside `read_utf8`.
        let left = unsafe { read_utf8(req.left_utf8, req.left_len)? };
        // SAFETY: Right path slice validated inside `read_utf8`.
        let right = unsafe { read_utf8(req.right_utf8, req.right_len)? };
        // SAFETY: `out_overlaps` verified non-null.
        unsafe { *out_overlaps = u8::from(paths_overlap(left, right)) };
        Ok(())
    })
}

/// Checks whether a Windows `dwReserved0` reparse tag is blocked for deletion (`!= OneDrive/cloud placeholder`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_safe_delete_is_blocked_reparse_tag(
    tag: u32,
    out_blocked: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_blocked.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_blocked` verified non-null.
        unsafe { *out_blocked = u8::from(is_blocked_reparse_tag(tag)) };
        Ok(())
    })
}

/// Checks whether `path_utf8` denotes a Windows drive root or UNC share root.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_safe_delete_is_drive_root_utf8(
    path_utf8: *const u8,
    path_len: u32,
    out_is_root: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_is_root.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_is_root` verified non-null.
        unsafe { *out_is_root = 0 };
        // SAFETY: Path slice validated inside `read_utf8`.
        let path = unsafe { read_utf8(path_utf8, path_len)? };
        // SAFETY: `out_is_root` verified non-null.
        unsafe { *out_is_root = u8::from(is_drive_root(path)) };
        Ok(())
    })
}

/// Formats elapsed seconds into a canonical owned UTF-8 uptime string (`ABI 2.2` counterpart of `vn_crash_reporter_format_duration`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_crash_reporter_format_duration_utf8(
    seconds: f64,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_utf8) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_utf8` verified non-null and aligned.
        unsafe { *out_utf8 = VnOwnedBytes::empty() };
        owned_string_into(format_duration_seconds(seconds), out_utf8)
    })
}

/// Returns non-zero in `out_forward` when `level` (`Warn`/`Error`) should be forwarded to crash logs.
#[unsafe(no_mangle)]
pub extern "system" fn vn_runtime_log_should_forward(level: u32, out_forward: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_forward.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_forward` verified non-null.
        unsafe { *out_forward = 0 };
        let lvl_i32 = i32::try_from(level).map_err(|_| VnStatus::InvalidArg)?;
        let parsed = LogLevel::try_from(lvl_i32).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_forward` verified non-null.
        unsafe { *out_forward = u8::from(should_forward_level(parsed)) };
        Ok(())
    })
}

/// Creates a streaming [`StreamingSha256`] handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_sha256_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_handle) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_handle` verified non-null and aligned.
        unsafe { *out_handle = 0 };
        let handle = SHA256_REGISTRY
            .insert(StreamingSha256::new())
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` verified non-null and aligned.
        unsafe { *out_handle = handle };
        Ok(())
    })
}

/// Feeds `data_len` bytes into an open [`StreamingSha256`] handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_sha256_update(
    handle: i64,
    data_ptr: *const u8,
    data_len: u32,
) -> i32 {
    ffi_guard(|| {
        let hasher = SHA256_REGISTRY
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Chunk slice validated inside `read_bytes`.
        let bytes = unsafe { read_bytes(data_ptr, data_len)? };
        hasher.update(bytes).map_err(|e| VnStatus::from(&e))
    })
}

/// Finalizes an open [`StreamingSha256`] handle into a 64-char lowercase hex [`VnOwnedBytes`].
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_sha256_finish_hex(handle: i64, out_utf8: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_utf8) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_utf8` verified non-null and aligned.
        unsafe { *out_utf8 = VnOwnedBytes::empty() };
        let hasher = SHA256_REGISTRY
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let hex = hasher.finish_hex().map_err(|e| VnStatus::from(&e))?;
        owned_string_into(hex, out_utf8)
    })
}

/// Destroys a [`StreamingSha256`] handle.
#[unsafe(no_mangle)]
pub extern "system" fn vn_sec_sha256_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if SHA256_REGISTRY.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

// ============================================================================
// Phase 4-5 ABI 2.1 Compatibility Shims (UTF-16, Deleted at Gate C)
// ============================================================================

/// Frozen ABI 2.1 UTF-16 secret scrubber shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_sensitive_data_scrub(
    input_ptr: *const u16,
    input_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len)
            || out_changed.is_null()
            || (!out_buf.is_null() && !out_buf.is_aligned())
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` and `out_changed` are verified non-null and aligned.
        unsafe {
            *out_len = 0;
            *out_changed = 0;
        }
        // SAFETY: Permissive slice match for legacy `make_u16_view` plus alignment check.
        let u16_in = unsafe { read_u16_permissive(input_ptr, input_len)? };
        if u16_in.is_empty() {
            return Ok(());
        }
        let cap = usize::try_from(out_cap).unwrap_or(0);
        let dst = (!out_buf.is_null() && cap > 0).then(|| {
            // SAFETY: Caller provides aligned `out_buf` writable for `cap` `u16` elements.
            unsafe { slice::from_raw_parts_mut(out_buf, cap) }
        });
        let (changed, required) = scrub_u16_into_buf(u16_in, dst);
        if !changed {
            return Ok(());
        }
        // SAFETY: `out_changed` is verified non-null.
        unsafe { *out_changed = 1 };
        let req_i32 = i32::try_from(required).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = req_i32 };
        if out_buf.is_null() || out_cap < req_i32 {
            return Err(VnStatus::BufferTooSmall);
        }
        Ok(())
    })
}

struct U16ScrubSink<'a> {
    full_in: &'a [u16],
    dst: Option<&'a mut [u16]>,
    changed: bool,
    required: usize,
    scratch: Vec<u8>,
    utf8_scratch: String,
}

impl U16ScrubSink<'_> {
    fn copy_unmodified_span(&mut self, start: usize, end: usize) {
        if self.changed {
            copy_u16_raw(
                &self.full_in[start..end],
                self.dst.as_deref_mut(),
                self.required,
            );
        }
        self.required += end - start;
    }

    fn scrub_packed_window(
        &mut self,
        pos: usize,
        win_end: usize,
        expect_trailing_ws: bool,
    ) -> (bool, bool) {
        let len = win_end - pos;
        // `pack_u16_ascii_slice` verified every byte in `scratch[..len]` is `< 0x80` (valid UTF-8).
        let Ok(win_utf8) = std::str::from_utf8(&self.scratch[..len]) else {
            return (false, false);
        };
        self.utf8_scratch.clear();
        if !scrub_into(win_utf8, &mut self.utf8_scratch) {
            self.copy_unmodified_span(pos, win_end);
            return (true, false);
        }
        if !self.changed {
            self.changed = true;
            if pos > 0 {
                copy_u16_raw(&self.full_in[..pos], self.dst.as_deref_mut(), 0);
            }
        }
        let out_bytes = self.utf8_scratch.as_bytes();
        let last_ended_ws = out_bytes.last().is_some_and(u8::is_ascii_whitespace);
        let end = self.required.saturating_add(out_bytes.len());
        if let Some(buf) = self.dst.as_deref_mut()
            && end <= buf.len()
        {
            copy_ascii_to_utf16(out_bytes, &mut buf[self.required..end]);
        }
        self.required = end;
        (!expect_trailing_ws || last_ended_ws, true)
    }

    fn reserve_window_scratch(&mut self) {
        self.scratch = Vec::with_capacity(U16_WINDOW_LEN);
        self.utf8_scratch = String::with_capacity(U16_WINDOW_LEN + 1024);
    }
}

const U16_WINDOWED_THRESHOLD: usize = if cfg!(miri) { 4_096 } else { 262_144 };
const U16_WINDOW_LEN: usize = if cfg!(miri) { 2_048 } else { 65_536 };
const U16_SPARSE_PROBE: usize = if cfg!(miri) { 512 } else { 4_096 };

fn scrub_u16_into_buf(u16_in: &[u16], dst: Option<&mut [u16]>) -> (bool, usize) {
    let mut sink = U16ScrubSink {
        full_in: u16_in,
        dst,
        changed: false,
        required: 0,
        scratch: Vec::new(),
        utf8_scratch: String::new(),
    };
    if u16_in.len() < U16_WINDOWED_THRESHOLD || !try_scrub_u16_windowed(&mut sink) {
        sink.changed = false;
        sink.required = 0;
        let utf8 = decode_u16_fast(u16_in);
        sink.utf8_scratch.clear();
        if scrub_into(&utf8, &mut sink.utf8_scratch) {
            sink.changed = true;
            sink.required = write_utf16_chunk(&sink.utf8_scratch, sink.dst.as_deref_mut(), 0);
        }
    }
    (sink.changed, sink.required)
}

#[inline]
const fn is_u16_ascii_ws(c: u16) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

#[inline]
const fn is_u16_continuation_before_ws(c: u16) -> bool {
    matches!(
        c,
        0x41..=0x5A | 0x61..=0x7A | 0x30..=0x39 | 0x5F | 0x2D | 0x2E | 0x3A | 0x3D
    )
}

#[inline]
fn is_escaped_u16_quote(slice: &[u16], index: usize) -> bool {
    let mut backslashes = 0usize;
    let mut pos = index;
    while pos > 0 && slice[pos - 1] == 0x5C {
        pos -= 1;
        backslashes += 1;
    }
    (backslashes & 1) != 0
}

#[inline]
fn toggle_u16_quotes(slice: &[u16], idx: usize, in_double: &mut bool, in_single: &mut bool) {
    let c = slice[idx];
    if !matches!(c, 0x22 | 0x27) || is_escaped_u16_quote(slice, idx) {
        return;
    }
    if c == 0x22 {
        *in_double = !*in_double;
    } else {
        *in_single = !*in_single;
    }
}

#[inline]
fn next_non_ws_u16(u16_in: &[u16], split: usize) -> Option<u16> {
    u16_in[split..]
        .iter()
        .copied()
        .find(|&c| !is_u16_ascii_ws(c))
}

struct QuoteSplitState {
    rel: usize,
    prev_non_ws: Option<u16>,
    best_split: Option<usize>,
    fallback_split: Option<usize>,
}

fn find_safe_quoted_window_split(u16_in: &[u16], pos: usize, win_limit: usize) -> Option<usize> {
    let (mut in_double, mut in_single) = (false, false);
    let mut state = QuoteSplitState {
        rel: 0,
        prev_non_ws: None,
        best_split: None,
        fallback_split: None,
    };
    let window = &u16_in[pos..win_limit];
    while state.rel < window.len() {
        if in_double || in_single {
            let Some(off) = find_u16_quote(&window[state.rel..]) else {
                break;
            };
            state.rel += off;
            toggle_u16_quotes(window, state.rel, &mut in_double, &mut in_single);
            state.prev_non_ws = Some(window[state.rel]);
            state.rel += 1;
            continue;
        }
        if is_u16_ascii_ws(window[state.rel]) {
            advance_ws_run(u16_in, window, pos, &mut state);
            continue;
        }
        toggle_u16_quotes(window, state.rel, &mut in_double, &mut in_single);
        state.prev_non_ws = Some(window[state.rel]);
        state.rel += 1;
    }
    state.best_split.or(state.fallback_split)
}

fn advance_ws_run(u16_in: &[u16], window: &[u16], pos: usize, state: &mut QuoteSplitState) {
    let mut ws_end = state.rel + 1;
    while ws_end < window.len() && is_u16_ascii_ws(window[ws_end]) {
        ws_end += 1;
    }
    let split = pos + ws_end;
    let next_c = if ws_end < window.len() {
        Some(window[ws_end])
    } else {
        next_non_ws_u16(u16_in, pos + window.len())
    };
    if split < u16_in.len()
        && !state.prev_non_ws.is_some_and(is_u16_continuation_before_ws)
        && !matches!(next_c, Some(0x3D | 0x3A))
    {
        if split > pos + 64 {
            state.best_split = Some(split);
        } else {
            state.fallback_split = Some(split);
        }
    }
    state.rel = ws_end;
}

fn find_safe_packed_u8_split(ascii: &[u8], full_in: &[u16], pos: usize) -> Option<usize> {
    let mut fallback: Option<usize> = None;
    let mut idx = ascii.len();
    while idx > 0 {
        idx -= 1;
        if ascii[idx].is_ascii_whitespace() {
            let split_rel = idx + 1;
            let split = pos + split_rel;
            if split < full_in.len() && is_safe_u8_split(ascii, full_in, pos, split_rel) {
                if split_rel > 64 {
                    return Some(split);
                }
                if fallback.is_none() {
                    fallback = Some(split);
                }
            }
            while idx > 0 && ascii[idx - 1].is_ascii_whitespace() {
                idx -= 1;
            }
        }
    }
    fallback
}

fn is_safe_u8_split(ascii: &[u8], full_in: &[u16], pos: usize, split_rel: usize) -> bool {
    let next_c = ascii[split_rel..]
        .iter()
        .copied()
        .find(|&b| !b.is_ascii_whitespace())
        .map_or_else(
            || next_non_ws_u16(full_in, pos + ascii.len()),
            |b| Some(u16::from(b)),
        );
    if matches!(next_c, Some(0x3D | 0x3A)) {
        return false;
    }
    let prev_c = ascii[..split_rel]
        .iter()
        .rev()
        .copied()
        .find(|&b| !b.is_ascii_whitespace());
    !prev_c.is_some_and(|b| is_u16_continuation_before_ws(u16::from(b)))
}

#[inline]
fn select_window_split(
    scratch: &[u8],
    u16_in: &[u16],
    pos: usize,
    win_limit: usize,
) -> Option<usize> {
    if scratch.iter().any(|&b| matches!(b, b'"' | b'\'')) {
        find_safe_quoted_window_split(u16_in, pos, win_limit)
    } else {
        find_safe_packed_u8_split(scratch, u16_in, pos)
    }
}

#[inline]
fn should_probe_sparse_gap(u16_in: &[u16], pos: usize, consecutive_dense: u8) -> bool {
    consecutive_dense < 2
        && u16_in.len() - pos >= U16_SPARSE_PROBE
        && find_u16_trigger_or_nonascii(&u16_in[pos..pos + U16_SPARSE_PROBE]).is_none()
}

fn try_scrub_u16_windowed(sink: &mut U16ScrubSink<'_>) -> bool {
    let u16_in = sink.full_in;
    sink.reserve_window_scratch();
    let (mut pos, mut consecutive_dense) = (0usize, 0u8);
    while pos < u16_in.len() {
        if should_probe_sparse_gap(u16_in, pos, consecutive_dense)
            && let Some(next_pos) = try_skip_u16_sparse_gap(sink, pos)
        {
            pos = next_pos;
            consecutive_dense = 0;
            continue;
        }
        let win_limit = (pos + U16_WINDOW_LEN).min(u16_in.len());
        let win_u16 = &u16_in[pos..win_limit];
        sink.scratch.resize(win_u16.len(), 0);
        if !pack_u16_ascii_slice(win_u16, &mut sink.scratch) {
            return false;
        }
        if win_limit == u16_in.len() {
            return sink.scrub_packed_window(pos, win_limit, false).0;
        }
        let Some(split) = select_window_split(&sink.scratch, u16_in, pos, win_limit) else {
            return false;
        };
        let (ok, win_changed) = sink.scrub_packed_window(pos, split, true);
        if !ok {
            return false;
        }
        consecutive_dense = if win_changed {
            consecutive_dense.saturating_add(1)
        } else {
            0
        };
        pos = split;
    }
    true
}

fn try_skip_u16_sparse_gap(sink: &mut U16ScrubSink<'_>, pos: usize) -> Option<usize> {
    let u16_in = sink.full_in;
    let Some(rel_trig) = find_u16_trigger_or_nonascii(&u16_in[pos..]) else {
        sink.copy_unmodified_span(pos, u16_in.len());
        return Some(u16_in.len());
    };
    if rel_trig < U16_SPARSE_PROBE {
        return None;
    }
    let trig_pos = pos + rel_trig;
    let mut scan = trig_pos;
    while scan > pos {
        let rel_nl = u16_in[pos..scan]
            .iter()
            .rposition(|&c| c == u16::from(b'\n'))?;
        let candidate = pos + rel_nl + 1;
        if candidate < u16_in.len()
            && !matches!(next_non_ws_u16(u16_in, candidate), Some(0x3D | 0x3A))
        {
            sink.copy_unmodified_span(pos, candidate);
            return Some(candidate);
        }
        scan = pos + rel_nl;
    }
    None
}

fn find_u16_quote(slice: &[u16]) -> Option<usize> {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    if slice.len() >= 16 && std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability verified at runtime.
        return unsafe { find_u16_quote_avx2(slice) };
    }
    slice.iter().position(|&c| matches!(c, 0x22 | 0x27))
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256 is an unaligned SIMD load intrinsic"
)]
/// # Safety
/// Caller must ensure AVX2 is available.
unsafe fn find_u16_quote_avx2(slice: &[u16]) -> Option<usize> {
    use std::arch::x86_64::{
        __m256i, _mm256_cmpeq_epi16, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256,
        _mm256_set1_epi16,
    };
    let k_quote = _mm256_set1_epi16(i16::from(b'"'));
    let k_apos = _mm256_set1_epi16(i16::from(b'\''));
    let mut i = 0usize;
    while i + 16 <= slice.len() {
        // SAFETY: `i + 16 <= slice.len()` covers a 32-byte load.
        let v = unsafe { _mm256_loadu_si256(slice.as_ptr().add(i).cast::<__m256i>()) };
        let hit = _mm256_or_si256(
            _mm256_cmpeq_epi16(v, k_quote),
            _mm256_cmpeq_epi16(v, k_apos),
        );
        let mask = _mm256_movemask_epi8(hit);
        if mask != 0 {
            let lane = usize::try_from(mask.trailing_zeros() >> 1).unwrap_or(0);
            return Some(i + lane);
        }
        i += 16;
    }
    slice[i..]
        .iter()
        .position(|&c| matches!(c, 0x22 | 0x27))
        .map(|off| i + off)
}

fn copy_u16_raw(src: &[u16], dst: Option<&mut [u16]>, start: usize) {
    let end = start.saturating_add(src.len());
    if let Some(buf) = dst
        && end <= buf.len()
    {
        buf[start..end].copy_from_slice(src);
    }
}

#[inline]
const fn is_u16_trigger_or_nonascii(c: u16) -> bool {
    c >= 0x80
        || matches!(
            c,
            0x3D | 0x3A | 0x2E | 0x2D | 0x5F | 0x49 | 0x42 | 0x62 | 0x22 | 0x27
        )
}

fn find_u16_trigger_or_nonascii(slice: &[u16]) -> Option<usize> {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    if slice.len() >= 16 && std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 availability verified at runtime.
        return unsafe { find_u16_trigger_avx2(slice) };
    }
    slice.iter().copied().position(is_u16_trigger_or_nonascii)
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256 is an unaligned SIMD load intrinsic"
)]
#[allow(
    clippy::too_many_lines,
    reason = "Unrolled 16-lane AVX2 u16 trigger and non-ASCII scanner"
)]
/// # Safety
/// Caller must ensure AVX2 is available.
unsafe fn find_u16_trigger_avx2(slice: &[u16]) -> Option<usize> {
    use std::arch::x86_64::{
        __m256i, _mm256_cmpeq_epi16, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256,
        _mm256_set1_epi16, _mm256_testz_si256,
    };
    #[allow(
        clippy::cast_possible_wrap,
        reason = "Bitmask `0xFF80` checks high 9 bits of unsigned u16 lanes for non-ASCII"
    )]
    let non_ascii = _mm256_set1_epi16(0xFF80u16 as i16);
    let k_eq = _mm256_set1_epi16(i16::from(b'='));
    let k_col = _mm256_set1_epi16(i16::from(b':'));
    let k_dot = _mm256_set1_epi16(i16::from(b'.'));
    let k_dash = _mm256_set1_epi16(i16::from(b'-'));
    let k_under = _mm256_set1_epi16(i16::from(b'_'));
    let k_i = _mm256_set1_epi16(i16::from(b'I'));
    let k_b_lower = _mm256_set1_epi16(i16::from(b'b'));
    let k_quote = _mm256_set1_epi16(i16::from(b'"'));
    let k_apos = _mm256_set1_epi16(i16::from(b'\''));
    let k_case_bit = _mm256_set1_epi16(0x20);
    let mut i = 0usize;
    while i + 16 <= slice.len() {
        // SAFETY: `i + 16 <= slice.len()` covers a 32-byte load.
        let v = unsafe { _mm256_loadu_si256(slice.as_ptr().add(i).cast::<__m256i>()) };
        let non = _mm256_testz_si256(v, non_ascii) == 0;
        let hit = _mm256_or_si256(
            _mm256_or_si256(_mm256_cmpeq_epi16(v, k_eq), _mm256_cmpeq_epi16(v, k_col)),
            _mm256_or_si256(_mm256_cmpeq_epi16(v, k_dot), _mm256_cmpeq_epi16(v, k_dash)),
        );
        let hit2 = _mm256_or_si256(
            _mm256_or_si256(_mm256_cmpeq_epi16(v, k_under), _mm256_cmpeq_epi16(v, k_i)),
            _mm256_cmpeq_epi16(_mm256_or_si256(v, k_case_bit), k_b_lower),
        );
        let hit3 = _mm256_or_si256(
            _mm256_cmpeq_epi16(v, k_quote),
            _mm256_cmpeq_epi16(v, k_apos),
        );
        let any = _mm256_or_si256(_mm256_or_si256(hit, hit2), hit3);
        let mask = _mm256_movemask_epi8(any);
        if non || mask != 0 {
            return slice[i..]
                .iter()
                .take(16)
                .copied()
                .position(is_u16_trigger_or_nonascii)
                .map(|off| i + off);
        }
        i += 16;
    }
    slice[i..]
        .iter()
        .copied()
        .position(is_u16_trigger_or_nonascii)
        .map(|off| i + off)
}

fn write_utf16_chunk(chunk: &str, dst: Option<&mut [u16]>, start: usize) -> usize {
    if chunk.is_ascii() {
        let end = start.saturating_add(chunk.len());
        if let Some(buf) = dst
            && end <= buf.len()
        {
            copy_ascii_to_utf16(chunk.as_bytes(), &mut buf[start..end]);
        }
        return end;
    }
    let utf16_len: usize = chunk.chars().map(char::len_utf16).sum();
    let end = start.saturating_add(utf16_len);
    if let Some(buf) = dst
        && end <= buf.len()
    {
        for (slot, unit) in buf[start..end].iter_mut().zip(chunk.encode_utf16()) {
            *slot = unit;
        }
    }
    end
}

#[inline]
fn copy_ascii_to_utf16(src: &[u8], dst: &mut [u16]) {
    if src.len() < 16 {
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        if src.len() >= 8 {
            // SAFETY: `x86_64` baseline guarantees SSE2 and `src.len() >= 8`.
            unsafe { copy_ascii_to_utf16_sse2(src, dst) };
            return;
        }
        for (slot, &b) in dst.iter_mut().zip(src) {
            *slot = u16::from(b);
        }
        return;
    }
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    {
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 is verified at runtime and `dst.len() == src.len()`.
            unsafe { copy_ascii_to_utf16_avx2(src, dst) };
            return;
        }
        // SAFETY: `x86_64` baseline guarantees SSE2 and `src.len() >= 16`.
        unsafe { copy_ascii_to_utf16_sse2(src, dst) };
    }
    #[cfg(not(all(target_arch = "x86_64", not(miri))))]
    for (slot, &b) in dst.iter_mut().zip(src) {
        *slot = u16::from(b);
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "sse2")]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm_loadl_epi64 and _mm_storeu_si128 are unaligned SIMD intrinsics"
)]
/// # Safety
/// Caller must ensure SSE2 is available (guaranteed on `x86_64`) and `dst.len() >= src.len()`.
unsafe fn copy_ascii_to_utf16_sse2(src: &[u8], dst: &mut [u16]) {
    use std::arch::x86_64::{
        __m128i, _mm_loadl_epi64, _mm_setzero_si128, _mm_storeu_si128, _mm_unpacklo_epi8,
    };

    let mut i = 0usize;
    let limit = src.len().min(dst.len());
    let zero = _mm_setzero_si128();
    while i + 8 <= limit {
        // SAFETY: `i + 8 <= limit` guarantees valid 8-byte source read and 8-u16 (16-byte) dest write.
        unsafe {
            let v8 = _mm_loadl_epi64(src.as_ptr().add(i).cast::<__m128i>());
            let v16 = _mm_unpacklo_epi8(v8, zero);
            _mm_storeu_si128(dst.as_mut_ptr().add(i).cast(), v16);
        }
        i += 8;
    }
    while i < limit {
        dst[i] = u16::from(src[i]);
        i += 1;
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm_loadu_si128 and _mm256_storeu_si256 are unaligned SIMD intrinsics"
)]
/// # Safety
/// Caller must ensure AVX2 is available and `dst.len() >= src.len()`.
unsafe fn copy_ascii_to_utf16_avx2(src: &[u8], dst: &mut [u16]) {
    use std::arch::x86_64::{__m128i, _mm_loadu_si128, _mm256_cvtepu8_epi16, _mm256_storeu_si256};

    let mut i = 0usize;
    let limit = src.len().min(dst.len());
    while i + 32 <= limit {
        // SAFETY: `i + 32 <= limit` guarantees two valid 16-byte loads and two 32-byte stores.
        unsafe {
            let v8_0 = _mm_loadu_si128(src.as_ptr().add(i).cast::<__m128i>());
            let v8_1 = _mm_loadu_si128(src.as_ptr().add(i + 16).cast::<__m128i>());
            let v16_0 = _mm256_cvtepu8_epi16(v8_0);
            let v16_1 = _mm256_cvtepu8_epi16(v8_1);
            _mm256_storeu_si256(dst.as_mut_ptr().add(i).cast(), v16_0);
            _mm256_storeu_si256(dst.as_mut_ptr().add(i + 16).cast(), v16_1);
        }
        i += 32;
    }
    while i + 16 <= limit {
        // SAFETY: `i + 16 <= limit` guarantees valid 16-byte source read and 16-u16 (32-byte) dest write.
        unsafe {
            let v8 = _mm_loadu_si128(src.as_ptr().add(i).cast::<__m128i>());
            let v16 = _mm256_cvtepu8_epi16(v8);
            _mm256_storeu_si256(dst.as_mut_ptr().add(i).cast(), v16);
        }
        i += 16;
    }
    while i < limit {
        dst[i] = u16::from(src[i]);
        i += 1;
    }
}

fn pack_u16_ascii_slice(u16_in: &[u16], out: &mut [u8]) -> bool {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    if u16_in.len() >= 32 && std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is verified at runtime and `out.len() == u16_in.len()`.
        return unsafe { pack_u16_ascii_avx2(u16_in, out) };
    }
    pack_u16_ascii_scalar(u16_in, out)
}

fn pack_u16_ascii_scalar(u16_in: &[u16], out: &mut [u8]) -> bool {
    let mut non_ascii = 0u16;
    let (d_chunks, d_rem) = out.as_chunks_mut::<8>();
    let (s_chunks, s_rem) = u16_in.as_chunks::<8>();
    for (dc, sc) in d_chunks.iter_mut().zip(s_chunks) {
        let mut check = 0u16;
        for i in 0..8 {
            check |= sc[i];
            #[allow(
                clippy::cast_possible_truncation,
                reason = "When `non_ascii == 0`, every `sc[i]` is `< 0x80` and fits losslessly in `u8`"
            )]
            {
                dc[i] = sc[i] as u8;
            }
        }
        non_ascii |= check >> 7;
    }
    for (dst, &src) in d_rem.iter_mut().zip(s_rem) {
        non_ascii |= src >> 7;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "When `non_ascii == 0`, every `src` is `< 0x80` and fits losslessly in `u8`"
        )]
        {
            *dst = src as u8;
        }
    }
    non_ascii == 0
}

fn decode_u16_fast(u16_in: &[u16]) -> String {
    let mut ascii = vec![0u8; u16_in.len()];
    if pack_u16_ascii_slice(u16_in, &mut ascii) {
        // `pack_u16_ascii_slice` verified every byte is `< 0x80` (valid ASCII/UTF-8).
        String::from_utf8(ascii).unwrap_or_default()
    } else {
        drop(ascii);
        String::from_utf16_lossy(u16_in)
    }
}

#[cfg(all(target_arch = "x86_64", not(miri)))]
#[target_feature(enable = "avx2")]
#[allow(
    clippy::cast_ptr_alignment,
    reason = "_mm256_loadu_si256 and _mm256_storeu_si256 are unaligned SIMD intrinsics"
)]
/// # Safety
/// Caller must ensure AVX2 is available and `dst.len() == src.len()`.
unsafe fn pack_u16_ascii_avx2(src: &[u16], dst: &mut [u8]) -> bool {
    use std::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_or_si256, _mm256_packus_epi16,
        _mm256_permute4x64_epi64, _mm256_set1_epi16, _mm256_storeu_si256, _mm256_testz_si256,
    };

    #[allow(
        clippy::cast_possible_wrap,
        reason = "Bitmask `0xFF80` checks high 9 bits of unsigned u16 lanes for non-ASCII"
    )]
    let non_ascii_mask = _mm256_set1_epi16(0xFF80u16 as i16);
    let mut i = 0usize;
    let limit = src.len().min(dst.len());
    while i + 32 <= limit {
        // SAFETY: `i + 32 <= limit` covers two 16-u16 loads and one 32-byte store.
        unsafe {
            let v0 = _mm256_loadu_si256(src.as_ptr().add(i).cast::<__m256i>());
            let v1 = _mm256_loadu_si256(src.as_ptr().add(i + 16).cast::<__m256i>());
            if _mm256_testz_si256(_mm256_or_si256(v0, v1), non_ascii_mask) == 0 {
                return false;
            }
            let packed = _mm256_permute4x64_epi64::<0b11_01_10_00>(_mm256_packus_epi16(v0, v1));
            _mm256_storeu_si256(dst.as_mut_ptr().add(i).cast::<__m256i>(), packed);
        }
        i += 32;
    }
    while i < limit {
        let u = src[i];
        if u >= 0x80 {
            return false;
        }
        #[allow(clippy::cast_possible_truncation, reason = "Guarded by `u < 0x80`")]
        {
            dst[i] = u as u8;
        }
        i += 1;
    }
    true
}

/// Frozen ABI 2.1 DPAPI raw-bytes protect shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_dpapi_protect_bytes(
    plain_ptr: *const u8,
    plain_len: i32,
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = 0 };
        if plain_len < 0
            || (plain_len > 0 && plain_ptr.is_null())
            || out_cap < 0
            || (out_cap > 0 && out_buf.is_null())
        {
            return Err(VnStatus::InvalidArg);
        }
        let plain = if plain_len == 0 {
            &[]
        } else {
            let len = usize::try_from(plain_len).map_err(|_| VnStatus::InvalidArg)?;
            // SAFETY: `plain_ptr` is non-null with `len > 0` readable bytes.
            unsafe { slice::from_raw_parts(plain_ptr, len) }
        };
        let sealed = Win32DpapiProtector
            .protect(plain)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: Output buffer validated inside `write_bytes_i32`.
        unsafe { write_bytes_i32(&sealed, out_buf, out_cap, out_len) }
    })
}

/// Frozen ABI 2.1 DPAPI raw-bytes unprotect shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_dpapi_unprotect_bytes(
    enc_ptr: *const u8,
    enc_len: i32,
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_len) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_len` is verified non-null and aligned.
        unsafe { *out_len = 0 };
        if enc_len <= 0 || enc_ptr.is_null() || out_cap < 0 || (out_cap > 0 && out_buf.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let len = usize::try_from(enc_len).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `enc_ptr` is non-null with `len > 0` readable bytes.
        let enc = unsafe { slice::from_raw_parts(enc_ptr, len) };
        let plain = Zeroizing::new(
            Win32DpapiProtector
                .unprotect(enc)
                .map_err(|_| VnStatus::Fail)?,
        );
        // SAFETY: Output buffer validated inside `write_bytes_i32`.
        unsafe { write_bytes_i32(plain.as_slice(), out_buf, out_cap, out_len) }
    })
}

/// Frozen ABI 2.1 `RuntimeLog.IsLevelEnabled` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_runtime_log_is_level_enabled(
    initialized: u8,
    level: i32,
    minimum_level: i32,
    out_enabled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_enabled.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let enabled = is_level_enabled(initialized != 0, level, minimum_level);
        // SAFETY: `out_enabled` is verified non-null.
        unsafe { *out_enabled = u8::from(enabled) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `RuntimeLog.ResolveQueueCapacity` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_runtime_log_resolve_queue_capacity(
    level: i32,
    normal_cap: i32,
    critical_cap: i32,
    out_capacity: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_capacity) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_capacity` is verified non-null and aligned.
        unsafe { *out_capacity = resolve_queue_capacity(level, normal_cap, critical_cap) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `RuntimeLog.ShouldRotateLog` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_runtime_log_should_rotate(
    force_session_rotation: u8,
    current_length: i64,
    incoming_bytes: i32,
    max_log_size_bytes: i64,
    out_rotate: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_rotate.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let rotate = runtime_should_rotate(
            force_session_rotation != 0,
            current_length,
            incoming_bytes,
            max_log_size_bytes,
        );
        // SAFETY: `out_rotate` is verified non-null.
        unsafe { *out_rotate = u8::from(rotate) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `RuntimeLog.ShouldForwardToCrashReporter` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_runtime_log_should_forward_crash(
    initialized: u8,
    category: *const u16,
    category_len: i32,
    out_forward: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_forward.is_null() || category_len < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `category` slice checked for permissive null-at-zero legacy semantics + alignment.
        let u16_cat = unsafe { read_u16_permissive(category, category_len)? };
        let cat = String::from_utf16_lossy(u16_cat);
        let forward = should_forward_to_crash_reporter(initialized != 0, &cat);
        // SAFETY: `out_forward` is verified non-null.
        unsafe { *out_forward = u8::from(forward) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `CrashReporter.ShouldRotateLog` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_crash_reporter_should_rotate(
    current_size_bytes: i64,
    out_rotate: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_rotate.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_rotate` is verified non-null.
        unsafe { *out_rotate = u8::from(should_rotate_log(current_size_bytes)) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `CrashReporter.FormatDuration` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_crash_reporter_format_duration(
    total_days: f64,
    total_hours: f64,
    total_minutes: f64,
    total_seconds: f64,
    hours: i32,
    minutes: i32,
    seconds: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let formatted = vnotch_core::log::crash_reporter::format_duration(&DurationParts {
            total_days,
            total_hours,
            total_minutes,
            total_seconds,
            hours,
            minutes,
            seconds,
        });
        // SAFETY: Output buffer validated inside `write_u16_out`.
        unsafe { write_u16_out(&formatted, out_buf, out_cap, out_len) }
    })
}

/// Frozen ABI 2.1 `AppIntegrityService.ParseZoneIdentifier` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_app_integrity_parse_zone_identifier(
    content_ptr: *const u16,
    content_len: i32,
    out_host_start: *mut i32,
    out_host_len: *mut i32,
    out_ref_start: *mut i32,
    out_ref_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_host_start)
            || !is_valid_out_ptr(out_host_len)
            || !is_valid_out_ptr(out_ref_start)
            || !is_valid_out_ptr(out_ref_len)
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: All four output pointers verified non-null and aligned.
        unsafe {
            *out_host_start = -1;
            *out_host_len = 0;
            *out_ref_start = -1;
            *out_ref_len = 0;
        }
        // SAFETY: Strict UTF-16 slice validation matching `try_make_u16_view`.
        let u16_content = unsafe { read_u16_strict(content_ptr, content_len)? };
        let utf8 = String::from_utf16_lossy(u16_content);
        let (host, referrer) = parse_zone_identifier(&utf8);
        if let Some(h) = host {
            let (s, l) = utf16_slice_span(&utf8, h)?;
            // SAFETY: Output pointers verified non-null.
            unsafe {
                *out_host_start = s;
                *out_host_len = l;
            }
        }
        if let Some(r) = referrer {
            let (s, l) = utf16_slice_span(&utf8, r)?;
            // SAFETY: Output pointers verified non-null.
            unsafe {
                *out_ref_start = s;
                *out_ref_len = l;
            }
        }
        Ok(())
    })
}

fn utf16_slice_span(haystack: &str, sub: &str) -> Result<(i32, i32), VnStatus> {
    let base = haystack.as_ptr() as usize;
    let ptr = sub.as_ptr() as usize;
    let byte_start = ptr.saturating_sub(base);
    let u16_start = haystack[..byte_start].encode_utf16().count();
    let u16_len = sub.encode_utf16().count();
    Ok((
        i32::try_from(u16_start).map_err(|_| VnStatus::LimitExceeded)?,
        i32::try_from(u16_len).map_err(|_| VnStatus::LimitExceeded)?,
    ))
}

#[allow(
    clippy::too_many_arguments,
    reason = "Shared helper for frozen legacy C++ ABI 2.1 URI shims"
)]
unsafe fn eval_uri_shim<F>(
    is_absolute: u8,
    scheme_ptr: *const u16,
    scheme_len: i32,
    port: i32,
    user_info_ptr: *const u16,
    user_info_len: i32,
    host_ptr: *const u16,
    host_len: i32,
    abs_path_ptr: *const u16,
    abs_path_len: i32,
    out_flag: *mut u8,
    pred: F,
) -> Result<(), VnStatus>
where
    F: FnOnce(&UriParts<'_>) -> bool,
{
    if out_flag.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_flag` is verified non-null.
    unsafe { *out_flag = 0 };
    // SAFETY: Strict UTF-16 validation on all 4 URI components.
    let scheme = String::from_utf16_lossy(unsafe { read_u16_strict(scheme_ptr, scheme_len)? });
    // SAFETY: Strict UTF-16 validation on user_info.
    let user_info =
        String::from_utf16_lossy(unsafe { read_u16_strict(user_info_ptr, user_info_len)? });
    // SAFETY: Strict UTF-16 validation on host.
    let host = String::from_utf16_lossy(unsafe { read_u16_strict(host_ptr, host_len)? });
    // SAFETY: Strict UTF-16 validation on abs_path.
    let abs_path =
        String::from_utf16_lossy(unsafe { read_u16_strict(abs_path_ptr, abs_path_len)? });
    let matched = pred(&UriParts {
        is_absolute: is_absolute != 0,
        scheme: &scheme,
        port,
        user_info: &user_info,
        host: &host,
        abs_path: &abs_path,
    });
    // SAFETY: `out_flag` is verified non-null.
    unsafe { *out_flag = u8::from(matched) };
    Ok(())
}

/// Frozen ABI 2.1 `AppIntegrityService.IsTrustedDownloadUri` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_app_integrity_is_trusted_download_uri(
    is_absolute: u8,
    scheme_ptr: *const u16,
    scheme_len: i32,
    port: i32,
    user_info_ptr: *const u16,
    user_info_len: i32,
    host_ptr: *const u16,
    host_len: i32,
    abs_path_ptr: *const u16,
    abs_path_len: i32,
    out_trusted: *mut u8,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: All URI UTF-16 slice pointers/lengths and `out_trusted` are validated in `eval_uri_shim`.
        unsafe {
            eval_uri_shim(
                is_absolute,
                scheme_ptr,
                scheme_len,
                port,
                user_info_ptr,
                user_info_len,
                host_ptr,
                host_len,
                abs_path_ptr,
                abs_path_len,
                out_trusted,
                is_trusted_download_uri,
            )
        }
    })
}

/// Frozen ABI 2.1 `AppIntegrityService.IsOfficialReleaseUrl` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_app_integrity_is_official_release_url(
    is_absolute: u8,
    scheme_ptr: *const u16,
    scheme_len: i32,
    port: i32,
    user_info_ptr: *const u16,
    user_info_len: i32,
    host_ptr: *const u16,
    host_len: i32,
    abs_path_ptr: *const u16,
    abs_path_len: i32,
    out_official: *mut u8,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: All URI UTF-16 slice pointers/lengths and `out_official` are validated in `eval_uri_shim`.
        unsafe {
            eval_uri_shim(
                is_absolute,
                scheme_ptr,
                scheme_len,
                port,
                user_info_ptr,
                user_info_len,
                host_ptr,
                host_len,
                abs_path_ptr,
                abs_path_len,
                out_official,
                is_official_release_url,
            )
        }
    })
}

/// Frozen ABI 2.1 `AppIntegrityService.IsReleaseAssetHost` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_app_integrity_is_release_asset_host(
    host_ptr: *const u16,
    host_len: i32,
    out_asset_host: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_asset_host.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_asset_host` is verified non-null.
        unsafe { *out_asset_host = 0 };
        // SAFETY: Strict UTF-16 slice validation.
        let host = String::from_utf16_lossy(unsafe { read_u16_strict(host_ptr, host_len)? });
        // SAFETY: `out_asset_host` is verified non-null.
        unsafe { *out_asset_host = u8::from(is_release_asset_host(&host)) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `AppIntegrityService.IsTrustedReleaseRedirect` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_app_integrity_is_trusted_release_redirect(
    is_absolute: u8,
    scheme_ptr: *const u16,
    scheme_len: i32,
    port: i32,
    user_info_ptr: *const u16,
    user_info_len: i32,
    host_ptr: *const u16,
    host_len: i32,
    abs_path_ptr: *const u16,
    abs_path_len: i32,
    out_trusted: *mut u8,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: All URI UTF-16 slice pointers/lengths and `out_trusted` are validated in `eval_uri_shim`.
        unsafe {
            eval_uri_shim(
                is_absolute,
                scheme_ptr,
                scheme_len,
                port,
                user_info_ptr,
                user_info_len,
                host_ptr,
                host_len,
                abs_path_ptr,
                abs_path_len,
                out_trusted,
                is_trusted_release_redirect,
            )
        }
    })
}

/// Frozen ABI 2.1 `LocalizationService.ResolveDefaultCultureCode` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_localization_resolve_default_culture(
    lang: *const u16,
    lang_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_buf) || out_cap < 5 || !is_valid_out_ptr(out_len) || lang_len < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Permissive UTF-16 read matching legacy C++ shim + alignment check.
        let lang_u16 = unsafe { read_u16_permissive(lang, lang_len)? };
        let lang_str = String::from_utf16_lossy(lang_u16);
        let culture = resolve_default_culture(&lang_str);
        // SAFETY: Output buffer verified `>= 5` `u16` elements and aligned.
        unsafe { write_u16_out(culture, out_buf, out_cap, out_len) }
    })
}

/// Frozen ABI 2.1 `LocalizationService.TryExtractEmbeddedResourceLocaleCode` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_localization_extract_resource_code(
    resource_name: *const u16,
    resource_name_len: i32,
    out_start: *mut i32,
    out_len: *mut i32,
    out_matched: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_start)
            || !is_valid_out_ptr(out_len)
            || out_matched.is_null()
            || resource_name_len < 0
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Permissive UTF-16 read matching legacy C++ shim + alignment check.
        let res_u16 = unsafe { read_u16_permissive(resource_name, resource_name_len)? };
        let res = String::from_utf16_lossy(res_u16);
        if let Some((b_start, b_len)) = extract_embedded_resource_code(&res) {
            let (u16_start, u16_len) = utf16_slice_span(&res, &res[b_start..b_start + b_len])?;
            // SAFETY: Output pointers verified non-null and aligned.
            unsafe {
                *out_start = u16_start;
                *out_len = u16_len;
                *out_matched = 1;
            }
        } else {
            // SAFETY: Output pointers verified non-null and aligned.
            unsafe {
                *out_start = 0;
                *out_len = 0;
                *out_matched = 0;
            }
        }
        Ok(())
    })
}

/// Frozen ABI 2.1 `LocalizedPresentation.ResolveFlowDirectionValue` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_localized_presentation_resolve_flow_direction(
    is_right_to_left: u8,
    out_flow_direction: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_flow_direction) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_flow_direction` is verified non-null and aligned.
        unsafe { *out_flow_direction = resolve_flow_direction(is_right_to_left != 0) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `LocalPathPolicy` shim (`file://localhost/...` returns `0` for `dual` parity).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_path_is_unc(
    path_ptr: *const u16,
    path_len: i32,
    out_is_unc: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_is_unc.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Permissive UTF-16 read matching legacy C++ shim + alignment check.
        let path_u16 = unsafe { read_u16_permissive(path_ptr, path_len)? };
        let path = String::from_utf16_lossy(path_u16);
        // SAFETY: `out_is_unc` is verified non-null.
        unsafe { *out_is_unc = u8::from(local_path_is_unc_cpp_compat(&path)) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `SafeLauncher.ClassifyUrlPrefix` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_safe_launcher_classify_url_prefix(
    url_ptr: *const u16,
    url_len: i32,
    out_class: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !is_valid_out_ptr(out_class) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Permissive UTF-16 read matching legacy C++ shim + alignment check.
        let url = String::from_utf16_lossy(unsafe { read_u16_permissive(url_ptr, url_len)? });
        // SAFETY: `out_class` is verified non-null and aligned.
        unsafe { *out_class = classify_url_prefix(&url) as i32 };
        Ok(())
    })
}

/// Frozen ABI 2.1 `SafeLauncher.IsAllowedScheme` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_safe_launcher_is_allowed_scheme(
    scheme_ptr: *const u16,
    scheme_len: i32,
    orig_ptr: *const u16,
    orig_len: i32,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_allowed.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Permissive UTF-16 read matching legacy C++ shim + alignment check.
        let scheme =
            String::from_utf16_lossy(unsafe { read_u16_permissive(scheme_ptr, scheme_len)? });
        // SAFETY: Permissive UTF-16 read matching legacy C++ shim + alignment check.
        let orig = String::from_utf16_lossy(unsafe { read_u16_permissive(orig_ptr, orig_len)? });
        // SAFETY: `out_allowed` is verified non-null.
        unsafe { *out_allowed = u8::from(is_allowed_scheme(&scheme, &orig)) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `AppPaths.IsReparsePointAttribute` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_app_paths_is_reparse_point(
    attributes: i32,
    out_is_reparse: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_is_reparse.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_is_reparse` is verified non-null.
        unsafe { *out_is_reparse = u8::from(is_reparse_point_attr(attributes.cast_unsigned())) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `AppPaths.IsDirectoryAttribute` shim.
#[unsafe(no_mangle)]
pub extern "system" fn vn_app_paths_is_directory(attributes: i32, out_is_dir: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_is_dir.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_is_dir` is verified non-null.
        unsafe { *out_is_dir = u8::from(is_directory_attr(attributes.cast_unsigned())) };
        Ok(())
    })
}

/// Frozen ABI 2.1 `AppVersion.StripInformationalPrefixAndMetadata` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_app_version_strip_informational(
    info_ptr: *const u16,
    info_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Permissive UTF-16 read matching legacy C++ shim + alignment check.
        let info = String::from_utf16_lossy(unsafe { read_u16_permissive(info_ptr, info_len)? });
        let stripped = strip_informational(&info);
        // SAFETY: Output buffer validated inside `write_u16_out`.
        unsafe { write_u16_out(stripped, out_buf, out_cap, out_len) }
    })
}

/// Frozen ABI 2.1 `AppVersion.FormatAssemblyVersion` shim.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub extern "system" fn vn_app_version_format_assembly(
    has_version: u8,
    major: i32,
    minor: i32,
    build: i32,
    revision: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let formatted = format_assembly_version(&AssemblyVersionInput {
            has_version: has_version != 0,
            major,
            minor,
            build,
            revision,
        });
        // SAFETY: Output buffer validated inside `write_u16_out`.
        unsafe { write_u16_out(&formatted, out_buf, out_cap, out_len) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::vn_free_bytes;

    #[test]
    fn ffi_scrub_utf8_handles_null_capacity_and_secrets() {
        let mut out_len = 99u32;
        let mut changed = 99u8;
        assert_eq!(
            vn_sec_scrub_utf8(ptr::null(), &raw mut out_len, &raw mut changed),
            VnStatus::InvalidArg as i32
        );

        let input = b"api_key=sk-proj-TestSecret123456";
        let mut buf = [0u8; 4];
        let req_small = VnBufferTransformRequest {
            in_ptr: input.as_ptr(),
            out_buf: buf.as_mut_ptr(),
            in_len: u32::try_from(input.len()).unwrap(),
            out_cap: 4,
        };
        assert_eq!(
            vn_sec_scrub_utf8(&raw const req_small, &raw mut out_len, &raw mut changed),
            VnStatus::BufferTooSmall as i32
        );
        assert_eq!(changed, 1);
        assert_eq!(out_len as usize, "api_key=[REDACTED]".len());

        let mut full = [0u8; 64];
        let req_ok = VnBufferTransformRequest {
            in_ptr: input.as_ptr(),
            out_buf: full.as_mut_ptr(),
            in_len: u32::try_from(input.len()).unwrap(),
            out_cap: 64,
        };
        assert_eq!(
            vn_sec_scrub_utf8(&raw const req_ok, &raw mut out_len, &raw mut changed),
            VnStatus::Ok as i32
        );
        assert_eq!(&full[..out_len as usize], b"api_key=[REDACTED]");
    }

    #[test]
    fn ffi_scrub_utf16_shim_redacts_bearer_token() {
        let u16_in: Vec<u16> = "Authorization: Bearer tok_12345".encode_utf16().collect();
        let mut u16_out = [0u16; 64];
        let mut u16_len = 0i32;
        let mut changed = 0u8;
        assert_eq!(
            vn_sensitive_data_scrub(
                u16_in.as_ptr(),
                i32::try_from(u16_in.len()).unwrap(),
                u16_out.as_mut_ptr(),
                64,
                &raw mut u16_len,
                &raw mut changed
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(changed, 1);
        let decoded = String::from_utf16_lossy(&u16_out[..usize::try_from(u16_len).unwrap()]);
        assert_eq!(decoded, "Authorization: Bearer [REDACTED]");
    }

    #[test]
    fn ffi_locale_handle_and_owned_bytes_roundtrip() {
        let mut handle = 0i64;
        assert_eq!(
            vn_locale_create(ptr::null(), 0, &raw mut handle),
            VnStatus::Ok as i32
        );
        assert!(handle > 0);

        let mut culture = VnOwnedBytes::empty();
        assert_eq!(
            vn_locale_set_language(handle, b"vi".as_ptr(), 2, &raw mut culture),
            VnStatus::Ok as i32
        );
        // SAFETY: `culture` was allocated by `vn_locale_set_language`.
        let culture_str = unsafe {
            std::str::from_utf8(slice::from_raw_parts(culture.ptr, culture.len as usize)).unwrap()
        };
        assert_eq!(culture_str, "vi-VN");
        assert_eq!(vn_free_bytes(culture.ptr, culture.len), VnStatus::Ok as i32);

        let key = b"common.close";
        let mut out = [0u8; 32];
        let mut out_len = 0u32;
        let req = VnBufferTransformRequest {
            in_ptr: key.as_ptr(),
            out_buf: out.as_mut_ptr(),
            in_len: u32::try_from(key.len()).unwrap(),
            out_cap: 32,
        };
        assert_eq!(
            vn_locale_get(handle, &raw const req, &raw mut out_len),
            VnStatus::Ok as i32
        );
        assert_eq!(
            std::str::from_utf8(&out[..out_len as usize]).unwrap(),
            "Đóng"
        );

        assert_eq!(vn_locale_destroy(handle), VnStatus::Ok as i32);
        assert_eq!(vn_locale_destroy(handle), VnStatus::InvalidArg as i32);
    }

    #[test]
    fn ffi_version_path_and_rate_limiter_shims_work_under_miri() {
        let mut is_unc = 0u8;
        let localhost: Vec<u16> = "file://localhost/C$/share/doc.txt".encode_utf16().collect();
        assert_eq!(
            vn_local_path_is_unc(
                localhost.as_ptr(),
                i32::try_from(localhost.len()).unwrap(),
                &raw mut is_unc
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(is_unc, 0);

        let utf8_localhost = b"file://localhost/C$/share/doc.txt";
        assert_eq!(
            vn_sec_local_path_is_unc_utf8(
                utf8_localhost.as_ptr(),
                u32::try_from(utf8_localhost.len()).unwrap(),
                &raw mut is_unc
            ),
            VnStatus::Ok as i32
        );
        assert_eq!(is_unc, 1);

        let mut state = -1i64;
        let mut captured = 0u8;
        for _ in 0..32 {
            assert_eq!(
                vn_diagnostic_log_try_capture(&raw mut state, 10_000, &raw mut captured),
                0
            );
            assert_eq!(captured, 1);
        }
        assert_eq!(
            vn_diagnostic_log_try_capture(&raw mut state, 10_000, &raw mut captured),
            0
        );
        assert_eq!(captured, 0);
    }

    #[test]
    fn ffi_diagnostic_log_try_capture_rejects_misaligned_pointer() {
        #[repr(C, align(8))]
        struct AlignedBuf([u8; 16]);
        let mut buf = AlignedBuf([0u8; 16]);
        #[allow(
            clippy::cast_ptr_alignment,
            reason = "intentionally creating a misaligned pointer to test alignment guard"
        )]
        // SAFETY: offset +1 from an 8-byte aligned buffer stays within `buf` and is guaranteed misaligned for `i64`.
        let misaligned = unsafe { buf.0.as_mut_ptr().add(1).cast::<i64>() };
        let mut captured = 0u8;
        assert_eq!(
            vn_diagnostic_log_try_capture(misaligned, 10_000, &raw mut captured),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn ffi_scrub_utf16_sparse_gap_matches_core_scrub() {
        let gap = "x".repeat(16_384);
        for raw in [
            format!("INFO ok\n{gap}\nAuthorization: Bearer tok_123\n"),
            format!("password='line1\n{gap}\nline2'\n"),
            format!("password='secret with spaces'\n{gap}\nAuthorization: Basic YWRtaW46MTIz\n"),
        ] {
            let expected = vnotch_core::security::scrubber::scrub(&raw);
            let u16_in: Vec<u16> = raw.encode_utf16().collect();
            let mut u16_out = vec![0u16; u16_in.len() + 64];
            let mut sink = U16ScrubSink {
                full_in: &u16_in,
                dst: Some(&mut u16_out),
                changed: false,
                required: 0,
                scratch: Vec::new(),
                utf8_scratch: String::new(),
            };
            if try_scrub_u16_windowed(&mut sink) {
                assert!(sink.changed);
                let req = sink.required;
                assert_eq!(String::from_utf16_lossy(&u16_out[..req]), expected.as_ref());
            } else {
                assert_utf16_scrub_matches_core(&raw);
            }
        }
    }

    fn assert_utf16_scrub_matches_core(raw: &str) {
        let expected = vnotch_core::security::scrubber::scrub(raw);
        let u16_in: Vec<u16> = raw.encode_utf16().collect();
        let mut u16_out = vec![0u16; u16_in.len() + 64];
        let (mut out_len, mut changed) = (0i32, 0u8);
        let rc = vn_sensitive_data_scrub(
            u16_in.as_ptr(),
            i32::try_from(u16_in.len()).unwrap(),
            u16_out.as_mut_ptr(),
            i32::try_from(u16_out.len()).unwrap(),
            &raw mut out_len,
            &raw mut changed,
        );
        assert_eq!(
            (rc, changed),
            (VnStatus::Ok as i32, 1),
            "failed for {raw:.32}"
        );
        let got = String::from_utf16_lossy(&u16_out[..usize::try_from(out_len).unwrap()]);
        assert_eq!(got, expected.as_ref());
    }

    #[test]
    fn ffi_scrub_utf16_multiline_key_delimiter_at_large_input() {
        let pad = "x".repeat(if cfg!(miri) { 4_096 } else { 262_144 });
        let boundary_pad = "x".repeat(if cfg!(miri) { 2_040 } else { 65_528 });
        for raw in [
            format!("password\n=secret\n{pad}"),
            format!("\"password\"\n: \"secret\"\n{pad}"),
            format!("INFO ok\n{pad}\npassword\n=secret\n"),
            format!("{boundary_pad} password\n=secret\n{pad}"),
            format!("{boundary_pad} \"password\"\n: \"secret\"\n{pad}"),
        ] {
            assert_utf16_scrub_matches_core(&raw);
        }
    }

    #[test]
    fn ffi_scrub_utf16_auth_after_delim_and_quoted_punct_across_windows() {
        let large_pad = "x; ".repeat(U16_WINDOWED_THRESHOLD / 3 + 32);
        let auth_prefix_target = U16_WINDOW_LEN - 15;
        let auth_prefix = format!(
            "{}; Authorization: ",
            "x; ".repeat((auth_prefix_target - 18) / 3)
        );
        let proxy_prefix_target = U16_WINDOW_LEN - 21;
        let proxy_prefix = format!(
            "{}; Proxy-Authorization= ",
            "x; ".repeat((proxy_prefix_target - 24) / 3)
        );
        let quote_sparse = format!(
            "\"my! \n{}password\": \"secret\"\n{large_pad}",
            "x".repeat(U16_SPARSE_PROBE + 512)
        );
        let quote_window_pad = "x; ".repeat((U16_WINDOW_LEN - 48) / 3);
        let quote_dense = format!(
            "{quote_window_pad}; \"my! \n! \n{}password\": \"secret\"; {large_pad}",
            "x! ".repeat(24)
        );
        for raw in [
            format!("{auth_prefix}Basic YWRtaW4=; {large_pad}"),
            format!("{proxy_prefix}Basic YWRtaW4=; {large_pad}"),
            quote_sparse,
            quote_dense,
        ] {
            assert_utf16_scrub_matches_core(&raw);
        }
    }

    #[test]
    fn ffi_scrub_utf16_mixed_quotes_across_windows() {
        let span_repeats = if cfg!(miri) { 750 } else { 22_000 };
        let tail_repeats = if cfg!(miri) { 1_500 } else { 70_000 };
        for raw in [
            format!(
                "It's \"don't {}password\": \"secret\"; {}",
                "x; ".repeat(span_repeats),
                "x; ".repeat(tail_repeats),
            ),
            format!(
                "It's \"don't {}password\": \"secret\"; \"tail {}",
                "x; ".repeat(span_repeats),
                "x; ".repeat(tail_repeats),
            ),
        ] {
            assert_utf16_scrub_matches_core(&raw);
        }
    }

    #[test]
    fn ffi_read_req_rejects_misaligned_and_null_pointers() {
        #[repr(C, align(8))]
        struct AlignedReqBuf([u8; size_of::<VnSafeDeleteRequest>() + 8]);
        let mut buf = AlignedReqBuf([0u8; size_of::<VnSafeDeleteRequest>() + 8]);
        // SAFETY: `read_req` inspects pointer nullness and alignment before dereferencing.
        unsafe {
            assert_eq!(
                read_req::<VnSafeDeleteRequest>(ptr::null()).err(),
                Some(VnStatus::InvalidArg)
            );
            #[allow(
                clippy::cast_ptr_alignment,
                reason = "intentionally creating a misaligned pointer to test read_req alignment guard"
            )]
            let misaligned = buf.0.as_mut_ptr().add(1).cast::<VnSafeDeleteRequest>();
            assert_eq!(read_req(misaligned).err(), Some(VnStatus::InvalidArg));
        }
    }

    #[test]
    #[allow(
        clippy::cast_ptr_alignment,
        reason = "intentionally creating misaligned pointers to test alignment guards"
    )]
    fn ffi_rejects_misaligned_u16_helpers() {
        #[repr(C, align(8))]
        struct Scratch([u8; 32]);
        let mut scratch = Scratch([0u8; 32]);
        // SAFETY: Advancing by 1 byte inside `scratch.0` yields valid in-bounds misaligned pointers.
        let base = unsafe { scratch.0.as_mut_ptr().add(1) };
        let mut valid_len = 0i32;
        let mut valid_u16 = [0u16; 4];

        // SAFETY: Helpers reject misaligned pointers before any dereference or slice creation.
        unsafe {
            assert_eq!(
                read_u16_strict(base.cast::<u16>(), 1).err(),
                Some(VnStatus::InvalidArg)
            );
            assert_eq!(
                read_u16_permissive(base.cast::<u16>(), 1).err(),
                Some(VnStatus::InvalidArg)
            );
            assert_eq!(
                write_u16_out("ok", valid_u16.as_mut_ptr(), 4, base.cast::<i32>()).err(),
                Some(VnStatus::InvalidArg)
            );
            assert_eq!(
                write_u16_out("ok", base.cast::<u16>(), 4, &raw mut valid_len).err(),
                Some(VnStatus::InvalidArg)
            );
        }
    }

    #[test]
    #[allow(
        clippy::cast_ptr_alignment,
        reason = "intentionally creating misaligned pointers to test alignment guards"
    )]
    fn ffi_rejects_misaligned_u16_scrub_pointers() {
        #[repr(C, align(8))]
        struct Scratch([u8; 32]);
        let mut scratch = Scratch([0u8; 32]);
        // SAFETY: Advancing by 1 byte inside `scratch.0` yields valid in-bounds misaligned pointers.
        let base = unsafe { scratch.0.as_mut_ptr().add(1) };
        let input_u16: Vec<u16> = "api_key=secret".encode_utf16().collect();
        let mut out_u16 = [0u16; 32];
        let (mut len_i32, mut changed) = (0i32, 0u8);
        let in_len = i32::try_from(input_u16.len()).unwrap();
        let cases = [
            (
                base.cast::<u16>().cast_const(),
                1,
                out_u16.as_mut_ptr(),
                &raw mut len_i32,
            ),
            (input_u16.as_ptr(), in_len, base.cast(), &raw mut len_i32),
            (
                input_u16.as_ptr(),
                in_len,
                out_u16.as_mut_ptr(),
                base.cast(),
            ),
        ];
        for (in_p, len, out_p, out_l) in cases {
            let rc = vn_sensitive_data_scrub(in_p, len, out_p, 32, out_l, &raw mut changed);
            assert_eq!(rc, VnStatus::InvalidArg as i32);
        }
    }

    #[test]
    #[allow(
        clippy::cast_ptr_alignment,
        reason = "intentionally creating misaligned pointers to test alignment guards"
    )]
    fn ffi_rejects_misaligned_multibyte_out_pointers() {
        #[repr(C, align(8))]
        struct Scratch([u8; size_of::<VnOwnedBytes>() + 16]);
        let mut scratch = Scratch([0u8; size_of::<VnOwnedBytes>() + 16]);
        // SAFETY: Advancing by 1 byte inside `scratch.0` yields valid in-bounds misaligned pointers.
        let base = unsafe { scratch.0.as_mut_ptr().add(1) };
        let (mut out_changed, mut allowed) = (0u8, 0u8);
        let url = b"https://github.com/test";
        let bad = VnStatus::InvalidArg as i32;

        assert_eq!(
            vn_sec_safe_launcher_validate_url_utf8(
                url.as_ptr(),
                u32::try_from(url.len()).unwrap(),
                &raw mut allowed,
                base.cast()
            ),
            bad
        );
        assert_eq!(vn_locale_create(ptr::null(), 0, base.cast()), bad);
        assert_eq!(vn_crash_reporter_write_utf8(ptr::null(), base.cast()), bad);
        assert_eq!(
            vn_sec_scrub_utf8(ptr::null(), base.cast(), &raw mut out_changed),
            bad
        );
        assert_eq!(
            vn_sec_integrity_parse_zone_utf8(ptr::null(), 0, base.cast()),
            bad
        );
        assert_eq!(vn_sec_sha256_create(base.cast()), bad);
        assert_eq!(
            vn_crash_reporter_format_duration_utf8(1.0, base.cast()),
            bad
        );
    }

    fn take_owned_string(bytes: VnOwnedBytes) -> String {
        let len = bytes.len as usize;
        let out = if len == 0 {
            String::new()
        } else {
            // SAFETY: `bytes` originated from `owned_string_into` / `VnOwnedBytes::from_string`.
            let slice = unsafe { slice::from_raw_parts(bytes.ptr, len) };
            String::from_utf8(slice.to_vec()).unwrap()
        };
        assert_eq!(vn_free_bytes(bytes.ptr, bytes.len), VnStatus::Ok as i32);
        out
    }

    #[test]
    fn ffi_m02_abi22_sha256_and_log_helpers_work_under_miri() {
        let mut h = 0i64;
        assert_eq!(vn_sec_sha256_create(&raw mut h), 0);
        assert_eq!(vn_sec_sha256_update(h, b"abc".as_ptr(), 3), 0);
        let mut hex = VnOwnedBytes::empty();
        assert_eq!(vn_sec_sha256_finish_hex(h, &raw mut hex), 0);
        assert_eq!(
            take_owned_string(hex),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(vn_sec_sha256_destroy(h), 0);

        let mut fwd = 0u8;
        assert_eq!(vn_runtime_log_should_forward(3, &raw mut fwd), 0);
        assert_eq!(fwd, 1);
        assert_eq!(vn_runtime_log_should_forward(2, &raw mut fwd), 0);
        assert_eq!(fwd, 0);
        assert_eq!(
            vn_runtime_log_should_forward(99, &raw mut fwd),
            VnStatus::InvalidArg as i32
        );

        let mut dur = VnOwnedBytes::empty();
        assert_eq!(
            vn_crash_reporter_format_duration_utf8(125.0, &raw mut dur),
            0
        );
        assert_eq!(take_owned_string(dur), "2m 5s");
    }

    #[test]
    fn ffi_m02_abi22_integrity_parse_zone_and_eval_url_work_under_miri() {
        let zone = b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://github.com/w0otdev/V-Notch\r\n";
        let mut zone_json = VnOwnedBytes::empty();
        let zone_len = u32::try_from(zone.len()).unwrap();
        assert_eq!(
            vn_sec_integrity_parse_zone_utf8(zone.as_ptr(), zone_len, &raw mut zone_json),
            0
        );
        let parsed: serde_json::Value =
            serde_json::from_str(&take_owned_string(zone_json)).unwrap();
        assert_eq!(parsed["zoneId"], 3);
        assert_eq!(parsed["hostUrl"], "https://github.com/w0otdev/V-Notch");

        let url = b"https://objects.githubusercontent.com/a/b";
        let url_req = VnUrlEvalRequest {
            url_utf8: url.as_ptr(),
            url_len: u32::try_from(url.len()).unwrap(),
            mode: 3,
        };
        let mut allowed = 0u8;
        assert_eq!(
            vn_sec_integrity_eval_url_utf8(&raw const url_req, &raw mut allowed),
            0
        );
        assert_eq!(allowed, 1);
    }

    #[test]
    fn ffi_m02_safe_delete_pure_helpers_work_under_miri() {
        let mut blocked = 0u8;
        assert_eq!(
            vn_sec_safe_delete_is_blocked_reparse_tag(0xA000_0003, &raw mut blocked),
            0
        );
        assert_eq!(blocked, 1);
        assert_eq!(
            vn_sec_safe_delete_is_blocked_reparse_tag(0x9000_001A, &raw mut blocked),
            0
        );
        assert_eq!(blocked, 0);

        let root = br"C:\";
        let mut is_root = 0u8;
        assert_eq!(
            vn_sec_safe_delete_is_drive_root_utf8(
                root.as_ptr(),
                u32::try_from(root.len()).unwrap(),
                &raw mut is_root
            ),
            0
        );
        assert_eq!(is_root, 1);

        let (left, right) = (br"C:\Temp\App\", br"c:\temp\app\file.txt");
        let ov_req = VnPathsOverlapRequest {
            left_utf8: left.as_ptr(),
            right_utf8: right.as_ptr(),
            left_len: u32::try_from(left.len()).unwrap(),
            right_len: u32::try_from(right.len()).unwrap(),
        };
        let mut overlaps = 0u8;
        assert_eq!(
            vn_sec_safe_delete_paths_overlap_utf8(&raw const ov_req, &raw mut overlaps),
            0
        );
        assert_eq!(overlaps, 1);
    }

    #[cfg(not(miri))]
    #[test]
    fn ffi_m02_dpapi_bytes_and_locale_and_safe_delete_validate_roundtrip() {
        let raw = [0x00u8, 0xFF, 0xFE, 0x80, 0x13, 0x37];
        let enc_req = VnBufferTransformRequest {
            in_ptr: raw.as_ptr(),
            out_buf: ptr::null_mut(),
            in_len: u32::try_from(raw.len()).unwrap(),
            out_cap: 0,
        };
        let mut enc_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_sec_dpapi_protect_bytes(&raw const enc_req, &raw mut enc_out),
            0
        );
        assert!(enc_out.len > 0);
        let dec_req = VnBufferTransformRequest {
            in_ptr: enc_out.ptr,
            out_buf: ptr::null_mut(),
            in_len: enc_out.len,
            out_cap: 0,
        };
        let mut dec_out = VnOwnedBytes::empty();
        assert_eq!(
            vn_sec_dpapi_unprotect_bytes(&raw const dec_req, &raw mut dec_out),
            0
        );
        // SAFETY: `dec_out` returned by `vn_sec_dpapi_unprotect_bytes` is valid until `vn_free_bytes`.
        let plain = unsafe { slice::from_raw_parts(dec_out.ptr, dec_out.len as usize) };
        assert_eq!(plain, &raw);
        assert_eq!(vn_free_bytes(enc_out.ptr, enc_out.len), 0);
        assert_eq!(vn_free_bytes(dec_out.ptr, dec_out.len), 0);
    }

    #[cfg(not(miri))]
    #[test]
    fn ffi_locale_discover_keys_work() {
        let dir = std::env::temp_dir().join("vnotch-ffi-m02-locale-ext-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("es-ES.json"), r#"{"Extra.Key":"Hola"}"#).unwrap();

        let mut loc = 0i64;
        assert_eq!(vn_locale_create(ptr::null(), 0, &raw mut loc), 0);
        let dir_str = dir.to_string_lossy().into_owned();
        let dir_len = u32::try_from(dir_str.len()).unwrap();
        assert_eq!(
            vn_locale_discover_dir_utf8(loc, dir_str.as_ptr(), dir_len),
            0
        );
        let mut canon = VnOwnedBytes::empty();
        assert_eq!(
            vn_locale_canonical_language_utf8(loc, b"ES-es".as_ptr(), 5, &raw mut canon),
            0
        );
        assert_eq!(take_owned_string(canon), "es-ES");
        let mut keys_json = VnOwnedBytes::empty();
        assert_eq!(
            vn_locale_keys_utf8(loc, b"es-es".as_ptr(), 5, &raw mut keys_json),
            0
        );
        assert!(take_owned_string(keys_json).contains("Extra.Key"));
        assert_eq!(vn_locale_destroy(loc), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(miri))]
    #[test]
    fn ffi_safe_delete_validate_works() {
        let dir = std::env::temp_dir().join("vnotch-ffi-m02-safedel-ext-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let mut flags = 0u32;
        let val_req = VnSafeDeleteValidateRequest {
            path_utf8: dir_str.as_ptr(),
            allowed_roots_json: ptr::null(),
            path_len: u32::try_from(dir_str.len()).unwrap(),
            roots_len: 0,
        };
        assert_eq!(
            vn_sec_safe_delete_validate_utf8(&raw const val_req, &raw mut flags),
            0
        );
        assert_eq!(flags, 1 | 4 | 8);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
