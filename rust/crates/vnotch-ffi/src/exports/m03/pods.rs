//! Naturally aligned `#[repr(C)]` ABI 2.2 POD structs and pointer/buffer validation helpers.

use std::ffi::c_void;
use std::ptr;

use serde::Serialize;
use vnotch_core::perf::{PerfPresetState, PerfSampleInput, PerfSnapshot, PerfTimestamp};
use vnotch_core::settings::SearchRowSpan;

use crate::abi::{VnOwnedBytes, VnStatus};

/// Request struct for `vn_settings_store_command` (`sizeof == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSettingsCommandRequest {
    /// UTF-8 JSON request/payload pointer (optional for parameterless ops).
    pub req_json: *const u8,
    /// Operation selector (`0..=8`).
    pub op: u32,
    /// Byte length of `req_json`.
    pub req_len: u32,
}

/// Request struct for `vn_settings_preset_session_command` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnPresetSessionRequest {
    /// UTF-8 JSON snapshot or backup path override pointer.
    pub payload_utf8: *const u8,
    /// Operation selector (`0..=6`).
    pub op: u32,
    /// Target preset ID (`0..=3`, used by `op == 1`).
    pub preset_id: i32,
    /// Byte length of `payload_utf8`.
    pub payload_len: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}

/// Contiguous arena span for one normalized settings row (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSettingsSearchRowSpan {
    /// Byte/code-unit offset of normalized title.
    pub title_offset: i32,
    /// Length of normalized title.
    pub title_len: i32,
    /// Byte/code-unit offset of normalized content.
    pub content_offset: i32,
    /// Length of normalized content.
    pub content_len: i32,
    /// Byte/code-unit offset of normalized `"section content"`.
    pub combined_offset: i32,
    /// Length of normalized `"section content"`.
    pub combined_len: i32,
}

/// Search hit index and score (`sizeof == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSettingsSearchMatchResult {
    /// Zero-based row index.
    pub row_index: i32,
    /// Computed relevance score (`> 0`).
    pub score: i32,
}

/// Batch search request for `vn_settings_store_search` (`sizeof == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSettingsSearchRequest {
    /// Normalized UTF-8 arena buffer.
    pub arena_utf8: *const u8,
    /// Array of row spans (`row_count` elements).
    pub rows: *const VnSettingsSearchRowSpan,
    /// Raw UTF-8 query string.
    pub query_utf8: *const u8,
    /// Byte length of `arena_utf8`.
    pub arena_len: u32,
    /// Number of rows in `rows`.
    pub row_count: u32,
    /// Byte length of `query_utf8`.
    pub query_len: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}

/// Batch search output descriptor for `vn_settings_store_search` (`sizeof == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSettingsSearchOutput {
    /// Caller-allocated array of match results (`cap` elements).
    pub results: *mut VnSettingsSearchMatchResult,
    /// Capacity of `results` in elements.
    pub cap: u32,
    /// Number of matches written by native code.
    pub written: u32,
}

/// Caller-supplied WPF/CLR metrics passed to `vn_perf_monitor_sample_snapshot` (`sizeof == 72`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnPerfSampleInputPod {
    /// Current WPF FPS.
    pub fps: f64,
    /// Current frame duration in ms.
    pub frame_time_ms: f64,
    /// Dispatcher ping latency in ms.
    pub dispatcher_latency_ms: f64,
    /// Network download rate (bytes/sec).
    pub net_down_bytes_per_sec: f64,
    /// Network upload rate (bytes/sec).
    pub net_up_bytes_per_sec: f64,
    /// Managed CLR heap bytes.
    pub managed_heap_bytes: i64,
    /// Monotonic total CLR allocated bytes.
    pub total_allocated_bytes: i64,
    /// Display refresh rate in Hz.
    pub hz: i32,
    /// GC Gen0 count.
    pub gc_gen0: i32,
    /// GC Gen1 count.
    pub gc_gen1: i32,
    /// GC Gen2 count.
    pub gc_gen2: i32,
}

/// Deterministic sample input pod for `vn_perf_monitor_sample_snapshot_with_inputs` (`sizeof == 168`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnPerfSampleInputsPod {
    /// Current WPF render FPS (`0..8`).
    pub fps: f64,
    /// Frame render duration in ms (`8..16`).
    pub frame_time_ms: f64,
    /// Dispatcher ping latency in ms (`16..24`).
    pub dispatcher_latency_ms: f64,
    /// Process CPU utilization percent `[0.0, 100.0]` (`24..32`).
    pub process_cpu_percent: f64,
    /// Global CPU utilization percent `[0.0, 100.0]` (`32..40`).
    pub global_cpu_percent: f64,
    /// Global physical RAM utilization percent `[0.0, 100.0]` (`40..48`).
    pub global_ram_percent: f64,
    /// Smoothed managed allocation rate in bytes/sec (`48..56`).
    pub alloc_bytes_per_sec: f64,
    /// Network download rate in bytes/sec (`56..64`).
    pub net_down_bytes_per_sec: f64,
    /// Network upload rate in bytes/sec (`64..72`).
    pub net_up_bytes_per_sec: f64,
    /// Process working set bytes (`72..80`).
    pub process_working_set_bytes: u64,
    /// Process private commit bytes (`80..88`).
    pub process_private_bytes: u64,
    /// Managed CLR heap bytes (`88..96`).
    pub managed_heap_bytes: i64,
    /// Monotonic total CLR allocated bytes (`96..104`).
    pub total_allocated_bytes: i64,
    /// Global physical RAM used bytes (`104..112`).
    pub global_ram_used_bytes: u64,
    /// Global physical RAM total bytes (`112..120`).
    pub global_ram_total_bytes: u64,
    /// Global physical RAM available bytes (`120..128`).
    pub global_ram_avail_bytes: u64,
    /// Deterministic monotonic elapsed milliseconds (`128..136`).
    pub mono_ms: u64,
    /// Deterministic UTC timestamp in 100-ns .NET ticks (`0` = current UTC clock) (`136..144`).
    pub utc_ticks: i64,
    /// Display refresh rate in Hz (`144..148`).
    pub hz: i32,
    /// Process OS thread count (`148..152`).
    pub process_thread_count: i32,
    /// Process OS handle count (`152..156`).
    pub process_handle_count: i32,
    /// GC Gen0 collection count (`156..160`).
    pub gc_gen0: i32,
    /// GC Gen1 collection count (`160..164`).
    pub gc_gen1: i32,
    /// GC Gen2 collection count (`164..168`).
    pub gc_gen2: i32,
}

/// Full telemetry snapshot written by `vn_perf_monitor_sample_snapshot` (`sizeof == 184`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnPerfSnapshotPod {
    /// Current FPS.
    pub fps: f64,
    /// Frame render time in ms.
    pub frame_time_ms: f64,
    /// Dispatcher ping latency in ms.
    pub dispatcher_latency_ms: f64,
    /// Process CPU utilization percent.
    pub process_cpu_percent: f64,
    /// Global CPU utilization percent.
    pub global_cpu_percent: f64,
    /// Process GPU utilization percent.
    pub process_gpu_percent: f64,
    /// Global GPU utilization percent.
    pub global_gpu_percent: f64,
    /// Global RAM utilization percent.
    pub global_ram_percent: f64,
    /// Smoothed managed allocation rate (bytes/sec).
    pub alloc_bytes_per_sec: f64,
    /// Network download bytes/sec.
    pub net_down_bytes_per_sec: f64,
    /// Network upload bytes/sec.
    pub net_up_bytes_per_sec: f64,
    /// Private commit memory surge rate in MiB/sec (`BOTTLENECK-RAM`).
    pub memory_surge_mb_per_sec: f64,
    /// Dedicated GPU VRAM in bytes.
    pub dedicated_vram_bytes: u64,
    /// Process working set bytes.
    pub process_working_set_bytes: u64,
    /// Process private bytes.
    pub process_private_bytes: u64,
    /// Managed CLR heap bytes.
    pub managed_heap_bytes: i64,
    /// Global physical RAM used bytes.
    pub global_ram_used_bytes: u64,
    /// Global physical RAM total bytes.
    pub global_ram_total_bytes: u64,
    /// Global physical RAM available bytes.
    pub global_ram_avail_bytes: u64,
    /// Display refresh rate in Hz.
    pub refresh_rate_hz: i32,
    /// Process OS thread count.
    pub process_thread_count: i32,
    /// Process OS handle count.
    pub process_handle_count: i32,
    /// GC Gen0 count.
    pub gc_gen0_count: i32,
    /// GC Gen1 count.
    pub gc_gen1_count: i32,
    /// GC Gen2 count.
    pub gc_gen2_count: i32,
    /// Health level (`0` = Nominal, `1` = Warning, `2` = Critical).
    pub health_level: i32,
    /// Explicit alignment padding (`0`).
    pub pad0: i32,
}

/// Request struct for `vn_perf_monitor_push_runtime_log` (`sizeof == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnPerfLogPushRequest {
    /// Category string UTF-8 bytes.
    pub cat_utf8: *const u8,
    /// Log message UTF-8 bytes.
    pub msg_utf8: *const u8,
    /// Severity level (`0..=2`).
    pub severity: u32,
    /// Byte length of `cat_utf8`.
    pub cat_len: u32,
    /// Byte length of `msg_utf8`.
    pub msg_len: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}

/// Naturally aligned ABI 2.2 preset state (`sizeof == 28`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnPerformancePresetState {
    /// Auto-match animation FPS to monitor Hz (`0`/`1`).
    pub auto_animation_fps: u8,
    /// Alignment padding (`0`).
    pub pad0: [u8; 3],
    /// Target animation FPS.
    pub animation_fps: i32,
    /// Enable blur effects (`0`/`1`).
    pub enable_blur_effects: u8,
    /// Enable subject blur (`0`/`1`).
    pub enable_subject_blur: u8,
    /// Enable Smart Crop (`0`/`1`).
    pub enable_smart_crop: u8,
    /// Show media art background (`0`/`1`).
    pub show_media_art_background: u8,
    /// Enable drop shadow (`0`/`1`).
    pub enable_shadow: u8,
    /// Whether notch style is liquid-glass (`0`/`1`).
    pub is_liquid_glass: u8,
    /// Use GPU refraction (`0`/`1`).
    pub use_gpu_refraction: u8,
    /// Use ultimate GPU pacing (`0`/`1`).
    pub use_ultimate_gpu: u8,
    /// Liquid Glass target FPS.
    pub glass_target_fps: i32,
    /// GPU preference (`0..=2`).
    pub gpu_preference: i32,
    /// Process priority (`0` = Normal, `1` = High).
    pub process_priority: i32,
}

/// Request struct for `vn_perf_preset_decide_selection_v2` (`sizeof == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnPresetSelectionRequest {
    /// Current preset state pointer.
    pub current: *const VnPerformancePresetState,
    /// Preferred selection ID (`-2`, `-1`, or `0..=3`).
    pub preferred_selection: i32,
    /// Bitflags (`bit0=has_backup`, `bit1=matches_backup`, `bit2=matches_last_preset`).
    pub flags: u32,
}

/// Output struct for `vn_perf_preset_decide_selection_v2` (`sizeof == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnPresetSelectionOut {
    /// Active selection ID (`-2`, `-1`, or `0..=3`).
    pub active_item: i32,
    /// Non-zero if a user backup should be captured prior to applying preset.
    pub should_backup: u8,
    /// Reserved alignment bytes.
    pub reserved: [u8; 3],
}

/// Request struct for `vn_updater_verify_manifest` (`sizeof == 48`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnManifestVerifyRequest {
    /// UTF-8 manifest JSON bytes.
    pub payload: *const u8,
    /// Raw 64-byte IEEE-P1363 ECDSA P-256 signature.
    pub sig: *const u8,
    /// UTF-8 `SubjectPublicKeyInfo` PEM public key.
    pub pubkey_pem: *const u8,
    /// UTF-8 JSON context (`{"expectedVersion":...,"expectedInstaller":...,"currentVersion":...}`).
    pub ctx_json: *const u8,
    /// Byte length of `payload`.
    pub payload_len: u32,
    /// Byte length of `sig`.
    pub sig_len: u32,
    /// Byte length of `pubkey_pem`.
    pub pem_len: u32,
    /// Byte length of `ctx_json`.
    pub ctx_len: u32,
}

/// Request struct for `vn_updater_verify_authenticode` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnAuthenticodeVerifyRequest {
    /// UTF-8 installer path pointer.
    pub path_utf8: *const u8,
    /// Optional UTF-8 `UpdateSecurityPolicy` JSON pointer.
    pub policy_json: *const u8,
    /// Byte length of `path_utf8`.
    pub path_len: u32,
    /// Byte length of `policy_json`.
    pub policy_len: u32,
}

/// Request struct for `vn_settings_search_match_utf8` (`sizeof == 56`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSettingsSearchMatchRequest {
    /// Pre-normalized title (mode 0) or raw source text (mode 1).
    pub title_or_source_utf8: *const u8,
    /// Pre-normalized content (mode 0, optional for mode 1).
    pub content_utf8: *const u8,
    /// Pre-normalized combined `"section content"` (mode 0, optional for mode 1).
    pub combined_utf8: *const u8,
    /// Pre-normalized query (mode 0) or raw query (mode 1).
    pub query_utf8: *const u8,
    /// Byte length of `title_or_source_utf8`.
    pub title_or_source_len: u32,
    /// Byte length of `content_utf8`.
    pub content_len: u32,
    /// Byte length of `combined_utf8`.
    pub combined_len: u32,
    /// Byte length of `query_utf8`.
    pub query_len: u32,
    /// `0` = `score_row` (pre-normalized inputs), `1` = `is_match` (raw inputs).
    pub mode: u32,
    /// Bitflags (`bit0 = allow_fuzzy` for `mode == 0`).
    pub flags: u32,
}

/// Request struct for `vn_updater_compare_versions_utf8` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVersionCompareRequest {
    /// Left UTF-8 version string pointer.
    pub left_utf8: *const u8,
    /// Right UTF-8 version string pointer.
    pub right_utf8: *const u8,
    /// Byte length of `left_utf8`.
    pub left_len: u32,
    /// Byte length of `right_utf8`.
    pub right_len: u32,
}

/// Callback type invoked by `UpdaterHost` when a test HTTP transport hook is active.
///
/// # Safety
/// - `req_json` points to `req_len` valid UTF-8 JSON bytes for the duration of the call.
/// - Callback writes a response buffer owned by the caller into `out_resp_json`.
/// - `free_fn` will be invoked once by Rust to release `out_resp_json.ptr`.
pub type VnUpdaterHttpFetchFn = unsafe extern "system" fn(
    ctx: *mut c_void,
    req_json: *const u8,
    req_len: u32,
    out_resp_json: *mut VnOwnedBytes,
) -> i32;

/// Callback type releasing the buffer returned by [`VnUpdaterHttpFetchFn`].
pub type VnUpdaterHttpFreeFn =
    unsafe extern "system" fn(ctx: *mut c_void, ptr: *mut u8, len: u32) -> i32;

/// FFI HTTP transport hook struct for `vn_updater_set_http_hook` (`sizeof == 24`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnUpdaterHttpHook {
    /// HTTP fetch callback (`None` clears any registered hook).
    pub fetch_fn: Option<VnUpdaterHttpFetchFn>,
    /// Buffer free callback matching `fetch_fn`.
    pub free_fn: Option<VnUpdaterHttpFreeFn>,
    /// Opaque caller context pointer forwarded to `fetch_fn` and `free_fn`.
    pub ctx: *mut c_void,
}

/// Request struct for `vn_settings_migrator_append_csv_token_utf8` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnCsvAppendRequest {
    /// Existing comma-separated list UTF-8 bytes.
    pub csv_utf8: *const u8,
    /// Token UTF-8 bytes to append if missing.
    pub token_utf8: *const u8,
    /// Byte length of `csv_utf8`.
    pub csv_len: u32,
    /// Byte length of `token_utf8`.
    pub token_len: u32,
}

/// Request struct for `vn_settings_service_check_requires_restart_utf8` (`sizeof == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnRestartCheckRequest {
    /// Imported process priority UTF-8 string (`"Normal"` / `"High"`).
    pub imported_priority_utf8: *const u8,
    /// Current process priority UTF-8 string (`"Normal"` / `"High"`).
    pub current_priority_utf8: *const u8,
    /// Imported GPU preference (`0..=2`).
    pub imported_gpu_preference: i32,
    /// Current GPU preference (`0..=2`).
    pub current_gpu_preference: i32,
    /// Byte length of `imported_priority_utf8`.
    pub imported_priority_len: u32,
    /// Byte length of `current_priority_utf8`.
    pub current_priority_len: u32,
}

/// Request struct for `vn_updater_hashes_match_utf8` (`sizeof == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnHashCompareRequest {
    /// Expected SHA-256 hex UTF-8 pointer.
    pub left_utf8: *const u8,
    /// Actual SHA-256 hex UTF-8 pointer.
    pub right_utf8: *const u8,
    /// Byte length of `left_utf8`.
    pub left_len: u32,
    /// Byte length of `right_utf8`.
    pub right_len: u32,
}

/// Callback validating an installer file on disk while its `FILE_SHARE_READ` lock is held (`!= 0` = trusted).
///
/// # Safety
/// `path_utf8` points to `path_len` valid UTF-8 bytes for the duration of the synchronous callback.
pub type VnUpdaterSignatureVerifyFn =
    unsafe extern "system" fn(ctx: *mut c_void, path_utf8: *const u8, path_len: u32) -> i32;

/// FFI test signature validator hook for `vn_updater_set_signature_hook` (`sizeof == 16`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnUpdaterSignatureHook {
    /// Signature validator callback (`None` reverts to Win32 Authenticode verification).
    pub verify_fn: Option<VnUpdaterSignatureVerifyFn>,
    /// Opaque caller context pointer forwarded to `verify_fn`.
    pub ctx: *mut c_void,
}

/// Callback protecting or unprotecting settings secret bytes (`op: 0 = protect, 1 = unprotect`).
///
/// # Safety
/// `in_ptr` points to `in_len` valid readable bytes for the duration of the synchronous call;
/// `out_ptr` and `out_len` are valid writable pointers.
pub type VnSettingsProtectFn = unsafe extern "system" fn(
    ctx: *mut c_void,
    op: u32,
    in_ptr: *const u8,
    in_len: u32,
    out_ptr: *mut *mut u8,
    out_len: *mut u32,
) -> i32;

/// Callback releasing an output buffer returned by [`VnSettingsProtectFn`].
///
/// # Safety
/// `(ptr, len)` must correspond to the buffer returned by `VnSettingsProtectFn` for `ctx`.
pub type VnSettingsFreeFn = unsafe extern "system" fn(ctx: *mut c_void, ptr: *mut u8, len: u32);

/// FFI test secret-protector hook for `vn_settings_store_set_protect_hook` (`sizeof == 24`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnSettingsProtectHook {
    /// Secret transform callback (`None` reverts to Win32 DPAPI).
    pub transform_fn: Option<VnSettingsProtectFn>,
    /// Optional buffer release callback invoked after copying `(out_ptr, out_len)`.
    pub free_fn: Option<VnSettingsFreeFn>,
    /// Opaque caller context pointer forwarded to callbacks.
    pub ctx: *mut c_void,
}

const _: () = assert!(size_of::<VnSettingsCommandRequest>() == 16);
const _: () = assert!(size_of::<VnPresetSessionRequest>() == 24);
const _: () = assert!(size_of::<VnSettingsSearchRowSpan>() == 24);
const _: () = assert!(size_of::<VnSettingsSearchMatchResult>() == 8);
const _: () = assert!(size_of::<VnSettingsSearchRequest>() == 40);
const _: () = assert!(size_of::<VnSettingsSearchOutput>() == 16);
const _: () = assert!(size_of::<VnSettingsSearchMatchRequest>() == 56);
const _: () = assert!(size_of::<VnPerfSampleInputPod>() == 72);
const _: () = assert!(size_of::<VnPerfSampleInputsPod>() == 168);
const _: () = assert!(size_of::<VnPerfSnapshotPod>() == 184);
const _: () = assert!(size_of::<VnPerfLogPushRequest>() == 32);
const _: () = assert!(size_of::<VnPerformancePresetState>() == 28);
const _: () = assert!(size_of::<VnPresetSelectionRequest>() == 16);
const _: () = assert!(size_of::<VnPresetSelectionOut>() == 8);
const _: () = assert!(size_of::<VnManifestVerifyRequest>() == 48);
const _: () = assert!(size_of::<VnAuthenticodeVerifyRequest>() == 24);
const _: () = assert!(size_of::<VnVersionCompareRequest>() == 24);
const _: () = assert!(size_of::<VnUpdaterHttpHook>() == 24);
const _: () = assert!(size_of::<VnUpdaterSignatureHook>() == 16);
const _: () = assert!(size_of::<VnSettingsProtectHook>() == 24);
const _: () = assert!(size_of::<VnHashCompareRequest>() == 24);
const _: () = assert!(size_of::<VnCsvAppendRequest>() == 24);
const _: () = assert!(size_of::<VnRestartCheckRequest>() == 32);

/// Converts a raw `(ptr, len)` pair into a validated byte slice (`len == 0` -> `&[]`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len > 0` and `ptr` is null.
///
/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable bytes for `'a`.
pub unsafe fn read_byte_slice<'a>(ptr: *const u8, len: u32) -> Result<&'a [u8], VnStatus> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `ptr` points to `len` valid readable bytes for lifetime `'a`.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len as usize) })
}

/// Converts a raw `(ptr, len)` pair into a validated UTF-8 `&str` (`len == 0` -> `""`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is invalid or the bytes are not valid UTF-8.
///
/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable bytes for `'a`.
pub unsafe fn read_utf8_slice<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    // SAFETY: Propagated caller precondition on `(ptr, len)`.
    let bytes = unsafe { read_byte_slice(ptr, len)? };
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

/// Reads a caller-provided UTF-16 slice `(ptr, len)` when `len >= 0`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len < 0` or `len > 0` with a null pointer.
///
/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable `u16` elements for `'a`.
pub unsafe fn read_utf16_slice<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
    if len < 0 || (len > 0 && ptr.is_null()) {
        return Err(VnStatus::InvalidArg);
    }
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    if count == 0 {
        return Ok(&[]);
    }
    // SAFETY: Caller guarantees `ptr` is valid for `count` UTF-16 code units.
    Ok(unsafe { std::slice::from_raw_parts(ptr, count) })
}

/// Writes `VnOwnedBytes` into non-null `out`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out` is null or [`VnStatus::LimitExceeded`] if too large.
///
/// # Safety
/// `out` must be non-null and writable for `VnOwnedBytes`.
pub unsafe fn write_owned_bytes(out: *mut VnOwnedBytes, bytes: Vec<u8>) -> Result<(), VnStatus> {
    if out.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let owned = VnOwnedBytes::from_vec(bytes).map_err(|e| VnStatus::from(&e))?;
    // SAFETY: `out` was verified non-null and caller guarantees writeability.
    unsafe {
        ptr::write(out, owned);
    }
    Ok(())
}

/// Serializes `value` as JSON and writes it as `VnOwnedBytes` into `out`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`], [`VnStatus::Fail`], or [`VnStatus::LimitExceeded`].
///
/// # Safety
/// `out` must be non-null and writable for `VnOwnedBytes`.
pub unsafe fn write_owned_json<T: Serialize>(
    out: *mut VnOwnedBytes,
    value: &T,
) -> Result<(), VnStatus> {
    let vec = serde_json::to_vec(value).map_err(|_| VnStatus::Fail)?;
    // SAFETY: Propagated writeability invariant for `out`.
    unsafe { write_owned_bytes(out, vec) }
}

/// Converts [`VnSettingsSearchRowSpan`] to [`SearchRowSpan`], validating non-negative bounds.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if any offset or length is negative.
pub fn to_core_row_span(span: &VnSettingsSearchRowSpan) -> Result<SearchRowSpan, VnStatus> {
    Ok(SearchRowSpan {
        title_offset: usize::try_from(span.title_offset).map_err(|_| VnStatus::InvalidArg)?,
        title_len: usize::try_from(span.title_len).map_err(|_| VnStatus::InvalidArg)?,
        content_offset: usize::try_from(span.content_offset).map_err(|_| VnStatus::InvalidArg)?,
        content_len: usize::try_from(span.content_len).map_err(|_| VnStatus::InvalidArg)?,
        combined_offset: usize::try_from(span.combined_offset).map_err(|_| VnStatus::InvalidArg)?,
        combined_len: usize::try_from(span.combined_len).map_err(|_| VnStatus::InvalidArg)?,
    })
}

/// Converts [`VnPerformancePresetState`] into [`PerfPresetState`].
#[must_use]
pub const fn to_core_preset_state(s: &VnPerformancePresetState) -> PerfPresetState {
    PerfPresetState {
        auto_animation_fps: s.auto_animation_fps != 0,
        animation_fps: s.animation_fps,
        enable_blur_effects: s.enable_blur_effects != 0,
        enable_subject_blur: s.enable_subject_blur != 0,
        enable_smart_crop: s.enable_smart_crop != 0,
        show_media_art_background: s.show_media_art_background != 0,
        enable_shadow: s.enable_shadow != 0,
        is_liquid_glass: s.is_liquid_glass != 0,
        use_gpu_refraction: s.use_gpu_refraction != 0,
        use_ultimate_gpu: s.use_ultimate_gpu != 0,
        glass_target_fps: s.glass_target_fps,
        gpu_preference: s.gpu_preference,
        process_priority: s.process_priority,
    }
}

/// Converts [`PerfPresetState`] into [`VnPerformancePresetState`].
#[must_use]
pub const fn from_core_preset_state(s: PerfPresetState) -> VnPerformancePresetState {
    VnPerformancePresetState {
        auto_animation_fps: s.auto_animation_fps as u8,
        pad0: [0; 3],
        animation_fps: s.animation_fps,
        enable_blur_effects: s.enable_blur_effects as u8,
        enable_subject_blur: s.enable_subject_blur as u8,
        enable_smart_crop: s.enable_smart_crop as u8,
        show_media_art_background: s.show_media_art_background as u8,
        enable_shadow: s.enable_shadow as u8,
        is_liquid_glass: s.is_liquid_glass as u8,
        use_gpu_refraction: s.use_gpu_refraction as u8,
        use_ultimate_gpu: s.use_ultimate_gpu as u8,
        glass_target_fps: s.glass_target_fps,
        gpu_preference: s.gpu_preference,
        process_priority: s.process_priority,
    }
}

/// Converts [`VnPerfSampleInputPod`] into [`PerfSampleInput`].
#[must_use]
pub const fn to_core_sample_input(p: &VnPerfSampleInputPod) -> PerfSampleInput {
    PerfSampleInput {
        fps: p.fps,
        frame_time_ms: p.frame_time_ms,
        dispatcher_latency_ms: p.dispatcher_latency_ms,
        net_down_bytes_per_sec: p.net_down_bytes_per_sec,
        net_up_bytes_per_sec: p.net_up_bytes_per_sec,
        managed_heap_bytes: p.managed_heap_bytes,
        total_allocated_bytes: p.total_allocated_bytes,
        hz: p.hz,
        gc_gen0: p.gc_gen0,
        gc_gen1: p.gc_gen1,
        gc_gen2: p.gc_gen2,
    }
}

/// Converts [`PerfSnapshot`] into [`VnPerfSnapshotPod`].
#[must_use]
pub const fn from_core_snapshot(s: &PerfSnapshot) -> VnPerfSnapshotPod {
    VnPerfSnapshotPod {
        fps: s.fps,
        frame_time_ms: s.frame_time_ms,
        dispatcher_latency_ms: s.dispatcher_latency_ms,
        process_cpu_percent: s.process_cpu_percent,
        global_cpu_percent: s.global_cpu_percent,
        process_gpu_percent: s.process_gpu_percent,
        global_gpu_percent: s.global_gpu_percent,
        global_ram_percent: s.global_ram_percent,
        alloc_bytes_per_sec: s.alloc_bytes_per_sec,
        net_down_bytes_per_sec: s.net_down_bytes_per_sec,
        net_up_bytes_per_sec: s.net_up_bytes_per_sec,
        memory_surge_mb_per_sec: s.memory_surge_mb_per_sec,
        dedicated_vram_bytes: s.dedicated_vram_bytes,
        process_working_set_bytes: s.process_working_set_bytes,
        process_private_bytes: s.process_private_bytes,
        managed_heap_bytes: s.managed_heap_bytes,
        global_ram_used_bytes: s.global_ram_used_bytes,
        global_ram_total_bytes: s.global_ram_total_bytes,
        global_ram_avail_bytes: s.global_ram_avail_bytes,
        refresh_rate_hz: s.refresh_rate_hz,
        process_thread_count: s.process_thread_count,
        process_handle_count: s.process_handle_count,
        gc_gen0_count: s.gc_gen0_count,
        gc_gen1_count: s.gc_gen1_count,
        gc_gen2_count: s.gc_gen2_count,
        health_level: s.health_level as i32,
        pad0: 0,
    }
}

const fn to_core_deterministic_snap_base(p: &VnPerfSampleInputsPod) -> PerfSnapshot {
    PerfSnapshot {
        fps: p.fps,
        refresh_rate_hz: p.hz,
        frame_time_ms: p.frame_time_ms,
        dispatcher_latency_ms: p.dispatcher_latency_ms,
        dedicated_vram_bytes: 0,
        process_cpu_percent: p.process_cpu_percent,
        process_thread_count: p.process_thread_count,
        process_handle_count: p.process_handle_count,
        process_working_set_bytes: p.process_working_set_bytes,
        process_private_bytes: p.process_private_bytes,
        managed_heap_bytes: p.managed_heap_bytes,
        alloc_bytes_per_sec: p.alloc_bytes_per_sec,
        gc_gen0_count: p.gc_gen0,
        gc_gen1_count: p.gc_gen1,
        gc_gen2_count: p.gc_gen2,
        process_gpu_percent: 0.0,
        global_cpu_percent: p.global_cpu_percent,
        global_ram_used_bytes: p.global_ram_used_bytes,
        global_ram_total_bytes: p.global_ram_total_bytes,
        global_ram_avail_bytes: p.global_ram_avail_bytes,
        global_ram_percent: p.global_ram_percent,
        global_gpu_percent: 0.0,
        net_down_bytes_per_sec: p.net_down_bytes_per_sec,
        net_up_bytes_per_sec: p.net_up_bytes_per_sec,
        memory_surge_mb_per_sec: 0.0,
        health_level: vnotch_core::perf::PerfHealthLevel::Nominal,
    }
}

/// Converts [`VnPerfSampleInputsPod`] into `(PerfSampleInput, PerfSnapshot, PerfTimestamp)`.
#[must_use]
pub const fn to_core_deterministic_sample(
    p: &VnPerfSampleInputsPod,
) -> (PerfSampleInput, PerfSnapshot, PerfTimestamp) {
    let input = PerfSampleInput {
        fps: p.fps,
        frame_time_ms: p.frame_time_ms,
        dispatcher_latency_ms: p.dispatcher_latency_ms,
        net_down_bytes_per_sec: p.net_down_bytes_per_sec,
        net_up_bytes_per_sec: p.net_up_bytes_per_sec,
        managed_heap_bytes: p.managed_heap_bytes,
        total_allocated_bytes: p.total_allocated_bytes,
        hz: p.hz,
        gc_gen0: p.gc_gen0,
        gc_gen1: p.gc_gen1,
        gc_gen2: p.gc_gen2,
    };
    let ts = PerfTimestamp {
        mono_ms: p.mono_ms,
        utc_ticks: p.utc_ticks,
    };
    (input, to_core_deterministic_snap_base(p), ts)
}

/// Naturally aligned ABI 2.2 Liquid Glass scalar config (`sizeof == 224`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnLiquidGlassScalarsV2 {
    /// Blur amount `[0.0, 1.0]`.
    pub blur_amount: f64,
    /// Refraction index `[0.0, 1.5]`.
    pub refraction: f64,
    /// Edge bend `[0.0, 10.0]`.
    pub edge_bend: f64,
    /// Chromatic aberration `[0.0, 1.0]`.
    pub chromatic_aberration: f64,
    /// Edge highlight `[0.0, 1.0]`.
    pub edge_highlight: f64,
    /// Touch light intensity `[0.0, 3.0]`.
    pub touch_light: f64,
    /// Specular intensity `[0.0, 1.0]`.
    pub specular: f64,
    /// Fresnel intensity `[0.0, 1.0]`.
    pub fresnel: f64,
    /// Distortion amount `[0.0, 1.0]`.
    pub distortion: f64,
    /// Virtual Z radius `[0.05, 0.60]`.
    pub z_radius: f64,
    /// Glass opacity `[0.0, 1.0]`.
    pub opacity: f64,
    /// Saturation `[-1.0, 1.0]`.
    pub saturation: f64,
    /// Brightness `[-0.5, 0.5]`.
    pub brightness: f64,
    /// Shadow opacity `[0.0, 1.0]`.
    pub shadow_opacity: f64,
    /// Squircle power factor `[0.5, 10.0]`.
    pub power_factor: f64,
    /// Refraction zone A `[0.0, 20.0]`.
    pub refraction_a: f64,
    /// Refraction zone B `[0.0, 20.0]`.
    pub refraction_b: f64,
    /// Refraction zone C `[0.0, 20.0]`.
    pub refraction_c: f64,
    /// Refraction zone D `[0.0, 20.0]`.
    pub refraction_d: f64,
    /// Falloff power `[0.1, 10.0]`.
    pub f_power: f64,
    /// Grain noise `[0.0, 1.0]`.
    pub noise: f64,
    /// Edge glow weight `[-2.0, 2.0]`.
    pub glow_weight: f64,
    /// Edge glow bias `[-2.0, 2.0]`.
    pub glow_bias: f64,
    /// Edge glow inner threshold `[-2.0, 2.0]`.
    pub glow_edge0: f64,
    /// Edge glow outer threshold `[-2.0, 2.0]`.
    pub glow_edge1: f64,
    /// Corner radius `[0, 50]`.
    pub corner_radius: i32,
    /// Shadow spread `[0, 40]`.
    pub shadow_spread: i32,
    /// Bevel mode (`0..=1`).
    pub bevel_mode: i32,
    /// Target FPS `[0, 240]`.
    pub target_fps: i32,
    /// Variant selector (`0..=1`).
    pub variant: i32,
    /// Hide notch from screen capture (`0`/`1`).
    pub hide_from_screen_capture: u8,
    /// Enable GPU refraction (`0`/`1`).
    pub use_gpu_refraction: u8,
    /// Enable ultimate GPU pacing (`0`/`1`).
    pub use_ultimate_gpu: u8,
    /// Explicit trailing padding (`0`).
    pub reserved: u8,
}

/// Naturally aligned ABI 2.2 system monitor state (`sizeof == 88`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSystemMonitorStateV2 {
    /// Last sampled idle 100ns ticks.
    pub last_idle: u64,
    /// Last sampled kernel 100ns ticks.
    pub last_kernel: u64,
    /// Last sampled user 100ns ticks.
    pub last_user: u64,
    /// Last CPU QPC timestamp.
    pub last_cpu_qpc: i64,
    /// Smoothed CPU percent `[0.0, 100.0]`.
    pub smoothed_cpu: f64,
    /// Last received network octets.
    pub last_recv_bytes: u64,
    /// Last sent network octets.
    pub last_sent_bytes: u64,
    /// Last network QPC timestamp.
    pub last_net_qpc: i64,
    /// Download rate in bytes/sec.
    pub down_bytes_per_sec: f64,
    /// Upload rate in bytes/sec.
    pub up_bytes_per_sec: f64,
    /// Non-zero once CPU baseline delta has been measured.
    pub has_cpu_measurement: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 7],
}

/// Naturally aligned ABI 2.2 system memory snapshot (`sizeof == 32`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSystemMemoryV2 {
    /// OS-visible total physical RAM in bytes.
    pub total_physical: u64,
    /// Available physical RAM in bytes.
    pub available_physical: u64,
    /// Physically installed RAM in bytes (`0` when not queried).
    pub installed_physical: u64,
    /// Memory load percentage `[0, 100]`.
    pub memory_load_percent: u32,
    /// Explicit tail alignment padding (`0`).
    pub pad0: u32,
}

const _: () = assert!(std::mem::size_of::<VnLiquidGlassScalarsV2>() == 224);
const _: () = assert!(std::mem::align_of::<VnLiquidGlassScalarsV2>() == 8);
const _: () =
    assert!(size_of::<VnSystemMonitorStateV2>() == 88 && align_of::<VnSystemMonitorStateV2>() == 8);
const _: () = assert!(size_of::<VnSystemMemoryV2>() == 32 && align_of::<VnSystemMemoryV2>() == 8);
