//! Naturally aligned `#[repr(C)]` ABI 2.2 POD structs and pointer/buffer validation helpers.

use std::ptr;

use serde::Serialize;
use vnotch_core::perf::{PerfPresetState, PerfSampleInput, PerfSnapshot};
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

/// Full telemetry snapshot written by `vn_perf_monitor_sample_snapshot` (`sizeof == 176`).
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

const _: () = assert!(size_of::<VnSettingsCommandRequest>() == 16);
const _: () = assert!(size_of::<VnPresetSessionRequest>() == 24);
const _: () = assert!(size_of::<VnSettingsSearchRowSpan>() == 24);
const _: () = assert!(size_of::<VnSettingsSearchMatchResult>() == 8);
const _: () = assert!(size_of::<VnSettingsSearchRequest>() == 40);
const _: () = assert!(size_of::<VnSettingsSearchOutput>() == 16);
const _: () = assert!(size_of::<VnPerfSampleInputPod>() == 72);
const _: () = assert!(size_of::<VnPerfSnapshotPod>() == 176);
const _: () = assert!(size_of::<VnPerfLogPushRequest>() == 32);
const _: () = assert!(size_of::<VnPerformancePresetState>() == 28);
const _: () = assert!(size_of::<VnPresetSelectionRequest>() == 16);
const _: () = assert!(size_of::<VnPresetSelectionOut>() == 8);
const _: () = assert!(size_of::<VnManifestVerifyRequest>() == 48);
const _: () = assert!(size_of::<VnAuthenticodeVerifyRequest>() == 24);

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
