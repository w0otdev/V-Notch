//! M02 Security, I18n & Log FFI exports (ABI 2.2 coarse UTF-8 API).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::ptr;
use std::slice;
use std::sync::atomic::AtomicI64;

use vnotch_core::i18n::LocaleService;
use vnotch_core::log::capture_policy::try_capture_packed;
use vnotch_core::log::crash_reporter::{format_duration_seconds, write_crash_report};
use vnotch_core::log::runtime_log::{LogLevel, RuntimeLogEngine, should_forward_level};
use vnotch_core::seam::SecretProtector;
use vnotch_core::security::dpapi::{protect_utf8, unprotect_utf8};
use vnotch_core::security::integrity::{
    StreamingSha256, check_download_origin, compute_file_sha256_hex, eval_url_policy,
    parse_zone_identifier_details,
};
use vnotch_core::security::launcher::validate_url;
use vnotch_core::security::paths::{
    SafeDeleteMode, inspect_delete_path_safety, is_blocked_reparse_tag, is_drive_root,
    local_path_is_unc, migrate_legacy_local_data, paths_overlap, safe_delete_path,
};
use vnotch_core::security::scrubber::scrub_chunks;
use vnotch_core::security::version::{AssemblyVersionInput, resolve_app_version};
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
/// `req.out_buf` must be writable for `req.out_cap` bytes if non-null.
unsafe fn disjoint_out_slice_mut<'a>(
    input: &str,
    req: &VnBufferTransformRequest,
) -> Result<Option<&'a mut [u8]>, VnStatus> {
    let cap = usize::try_from(req.out_cap).unwrap_or(0);
    if req.out_buf.is_null() || cap == 0 {
        return Ok(None);
    }
    crate::exports::m07::ensure_disjoint_slices(
        input.as_ptr().addr(),
        input.len(),
        req.out_buf.addr(),
        cap,
    )?;
    // SAFETY: Caller provides `req.out_buf` writable for `cap` bytes and disjoint from `input`.
    Ok(Some(unsafe { slice::from_raw_parts_mut(req.out_buf, cap) }))
}

/// # Safety
/// `out_len` and `out_changed` must be non-null; `req.out_buf` must be writable for `req.out_cap` bytes if non-null.
unsafe fn scrub_utf8_into_buf(
    input: &str,
    req: &VnBufferTransformRequest,
    out_len: *mut u32,
    out_changed: *mut u8,
) -> Result<(), VnStatus> {
    // SAFETY: `disjoint_out_slice_mut` validates disjointness and caller guarantees writable `out_buf`.
    let mut out_opt = unsafe { disjoint_out_slice_mut(input, req)? };
    let mut required = 0usize;
    let mut cursor = 0usize;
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_log_flush(handle: i64, timeout_ms: u32) -> i32 {
    ffi_guard(|| {
        let Some(engine) = LOG_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        engine.flush(timeout_ms).map_err(|e| VnStatus::from(&e))
    })
}

/// Updates the runtime log minimum level and disk capture flag.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Drops the cached reverse translation index; the next lookup rebuilds it.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_locale_release_translation_index(handle: i64) -> i32 {
    ffi_guard(|| {
        let Some(service) = LOCALE_REGISTRY.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        service.release_translation_index();
        Ok(())
    })
}

/// Coarse UNC detection (`file://localhost/...` returns `1` matching `path-unc-cases.json`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_sec_sha256_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if SHA256_REGISTRY.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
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
    fn ffi_local_path_is_unc_and_rate_limiter_work_under_miri() {
        let utf8_localhost = b"file://localhost/C$/share/doc.txt";
        let mut is_unc = 0u8;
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
