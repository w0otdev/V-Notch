//! Naturally aligned ABI 2.2 POD structs (`size_of`-verified) and pointer/UTF-8 helpers.

use std::mem::{align_of, size_of};
use std::slice;

use vnotch_core::VnCoreError;

use crate::abi::{VnOwnedBytes, VnStatus};

/// Converts an owned [`VnCoreError`] into the matching [`VnStatus`] FFI error code.
#[must_use]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Adapter for Result::map_err(to_status)"
)]
pub fn to_status(err: VnCoreError) -> VnStatus {
    VnStatus::from(&err)
}

/// Compact 60 Hz UI progress frame POD (`24` bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnProgressTickPod {
    /// Current clamped position in `.NET` ticks.
    pub position_ticks: i64,
    /// Track duration in `.NET` ticks (`0` when indeterminate).
    pub duration_ticks: i64,
    /// Effective `ProgressState` (`0 = Idle .. 6 = Unknown`).
    pub state: i32,
    /// Non-zero when UI should show an indeterminate indicator.
    pub show_indeterminate: u8,
    /// Edge-triggered flag (`1` when duration changed since the previous frame).
    pub duration_just_changed: u8,
    /// Explicit alignment padding (`0`).
    pub reserved: u16,
}
const _: () = assert!(size_of::<VnProgressTickPod>() == 24);

/// Request struct for `vn_media_engine_toggle_pin` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnTogglePinRequest {
    /// UTF-8 session key pointer.
    pub session_key_utf8: *const u8,
    /// Session key byte length.
    pub key_len: u32,
    /// Non-zero to keep pin across track changes (`1`).
    pub keep_on_change: u8,
    /// Explicit alignment padding (`0`).
    pub reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnTogglePinRequest>() == 16);

/// Request struct for `vn_media_artwork_detect_bounds` (`48` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnArtworkBoundsRequest {
    /// Pointer to 32bpp BGRA pixel buffer.
    pub bgra_pixels: *const u8,
    /// Horizontal DPI scale factor.
    pub scale_x: f64,
    /// Vertical DPI scale factor.
    pub scale_y: f64,
    /// Total pixel byte buffer length.
    pub pixels_len: i32,
    /// Stride in bytes per row.
    pub stride: i32,
    /// Scaled width hint (`0` when unscaled).
    pub sw: i32,
    /// Scaled height hint (`0` when unscaled).
    pub sh: i32,
    /// Pixel width.
    pub width: i32,
    /// Pixel height.
    pub height: i32,
}
const _: () = assert!(size_of::<VnArtworkBoundsRequest>() == 48);

/// Result struct for `vn_media_artwork_detect_bounds` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnArtworkBoundsResult {
    /// Detected content left X coordinate.
    pub x: i32,
    /// Detected content top Y coordinate.
    pub y: i32,
    /// Detected content width.
    pub w: i32,
    /// Detected content height.
    pub h: i32,
}
const _: () = assert!(size_of::<VnArtworkBoundsResult>() == 16);

/// Request struct for `vn_lyrics_fetch_subtitles_async` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSubtitleFetchRequest {
    /// UTF-8 `YouTube` video ID pointer.
    pub video_id_utf8: *const u8,
    /// Video ID byte length.
    pub id_len: u32,
    /// Non-zero to bypass subtitle cache (`1`).
    pub force: u8,
    /// Explicit alignment padding (`0`).
    pub reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnSubtitleFetchRequest>() == 16);

/// Reads an aligned `Copy` struct from `ptr`, rejecting null or misaligned pointers.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Existing POD helper validates nullness and alignment at the ABI boundary"
)]
pub fn read_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Verified non-null and aligned for `T`; caller guarantees readable `T`.
    Ok(unsafe { ptr.read() })
}

/// Validates a caller-supplied aligned output pointer.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
pub fn ensure_out_ptr<T>(ptr: *mut T) -> Result<(), VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(())
}

/// Writes an aligned `T` value to `out_ptr`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out_ptr` is null or misaligned.
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Existing POD helper validates nullness and alignment at the ABI boundary"
)]
pub fn write_out<T>(out_ptr: *mut T, value: T) -> Result<(), VnStatus> {
    ensure_out_ptr(out_ptr)?;
    // SAFETY: Verified non-null and aligned writable `T` storage.
    unsafe {
        out_ptr.write(value);
    }
    Ok(())
}

/// Reads a caller byte slice `(ptr, len)`, allowing `len == 0` with null or non-null `ptr`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len > 0` and `ptr` is null.
///
/// # Safety
/// Non-empty input must be readable and immutable for the returned borrow lifetime.
pub(crate) unsafe fn read_bytes<'a>(ptr: *const u8, len: u32) -> Result<&'a [u8], VnStatus> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `len > 0` and `ptr` is non-null; caller guarantees valid readable slice for the call.
    Ok(unsafe { slice::from_raw_parts(ptr, len as usize) })
}

/// Reads and validates a UTF-8 slice `(ptr, len)`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null non-empty pointer or invalid UTF-8.
///
/// # Safety
/// Non-empty input must be readable and immutable for the returned borrow lifetime.
pub(crate) unsafe fn read_utf8<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    // SAFETY: The caller guarantees readable, immutable input for the returned borrow lifetime.
    let bytes = unsafe { read_bytes(ptr, len) }?;
    core::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

/// Converts an owned `Vec<u8>` into [`VnOwnedBytes`] and writes it to `out_ptr`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on bad output pointer or [`VnStatus::LimitExceeded`] if `> u32::MAX`.
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Existing POD helper validates nullness and alignment at the ABI boundary"
)]
pub fn write_owned_bytes(out_ptr: *mut VnOwnedBytes, bytes: Vec<u8>) -> Result<(), VnStatus> {
    ensure_out_ptr(out_ptr)?;
    let owned = VnOwnedBytes::from_vec(bytes).map_err(to_status)?;
    // SAFETY: `out_ptr` validated non-null and aligned above.
    unsafe {
        out_ptr.write(owned);
    }
    Ok(())
}

/// Naturally aligned volume session scoring input POD (`16` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVolumeSessionScoreReq {
    /// Candidate audio session PID.
    pub pid: u32,
    /// Previously matched audio session PID.
    pub last_pid: u32,
    /// WASAPI `AudioSessionState` (`1` = Active, `2` = Expired).
    pub state: i32,
    /// Non-zero when executable name matches the active media source.
    pub process_match: u8,
    /// Non-zero when session display metadata matches the active media source.
    pub metadata_match: u8,
    /// Non-zero when source app matches previous cycle.
    pub same_source: u8,
    /// Non-zero when WASAPI session ID matches previous session.
    pub same_session: u8,
}
const _: () = assert!(size_of::<VnVolumeSessionScoreReq>() == 16);
const _: () = assert!(align_of::<VnVolumeSessionScoreReq>() == 4);

/// Naturally aligned volume session source match request POD (`48` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVolumeSessionMatchReq {
    /// Session display name UTF-8 pointer.
    pub display_name_utf8: *const u8,
    /// WASAPI session identifier UTF-8 pointer.
    pub session_id_utf8: *const u8,
    /// WASAPI session instance identifier UTF-8 pointer.
    pub instance_id_utf8: *const u8,
    /// SMTC `source_app_id` UTF-8 pointer.
    pub source_app_id_utf8: *const u8,
    /// Byte length of `display_name_utf8`.
    pub display_len: u32,
    /// Byte length of `session_id_utf8`.
    pub session_len: u32,
    /// Byte length of `instance_id_utf8`.
    pub instance_len: u32,
    /// Byte length of `source_app_id_utf8`.
    pub source_len: u32,
}
const _: () = assert!(size_of::<VnVolumeSessionMatchReq>() == 48);
const _: () = assert!(align_of::<VnVolumeSessionMatchReq>() == 8);

/// Naturally aligned UI progress render-step evaluation input POD (`72` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnProgressRenderEvalReq {
    /// Current rendered bar ratio `[0.0, 1.0]`.
    pub display_ratio: f64,
    /// Raw engine target ratio `[0.0, 1.0]`.
    pub raw_target_ratio: f64,
    /// Track duration in `.NET` ticks.
    pub duration_ticks: i64,
    /// Current wall-clock UTC ticks.
    pub render_now_ticks: i64,
    /// External-seek suppression deadline in UTC ticks.
    pub suppress_seek_until_ticks: i64,
    /// User-seek backward-allowance deadline in UTC ticks.
    pub allow_backward_until_ticks: i64,
    /// Post-seek stabilization backward-block deadline in UTC ticks.
    pub block_backward_until_ticks: i64,
    /// Timestamp when an unconfirmed jump anomaly began (`0` when none).
    pub pending_anomaly_since_ticks: i64,
    /// Raw `ProgressState` (`0..=6`).
    pub state: i32,
    /// Packed `RENDER_FLAG_*` bitflags.
    pub flags: u32,
}
const _: () = assert!(size_of::<VnProgressRenderEvalReq>() == 72);
const _: () = assert!(align_of::<VnProgressRenderEvalReq>() == 8);

/// Naturally aligned UI progress render-step evaluation output POD (`32` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VnProgressRenderEvalOut {
    /// Next visual display ratio `[0.0, 1.0]`.
    pub next_display_ratio: f64,
    /// Updated `pending_anomaly_since_ticks` (`0` when cleared).
    pub next_pending_anomaly_ticks: i64,
    /// Updated `suppress_seek_until_ticks` deadline.
    pub next_suppress_seek_until_ticks: i64,
    /// Selected `RenderProgressAction` (`0 = ApplyDirect, 1 = HoldAnomaly, 2 = AnimateExternalSeek`).
    pub action: i32,
    /// Explicit zero padding (`0`).
    pub reserved: i32,
}
const _: () = assert!(size_of::<VnProgressRenderEvalOut>() == 32);
const _: () = assert!(align_of::<VnProgressRenderEvalOut>() == 8);

/// Reads a caller `i64` slice `(ptr, count)`, allowing `count == 0`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `count > 0` and `ptr` is null or misaligned.
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Existing POD helper validates nullness and alignment at the ABI boundary"
)]
pub fn read_i64_slice<'a>(ptr: *const i64, count: u32) -> Result<&'a [i64], VnStatus> {
    if count == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `count > 0` and `ptr` is non-null and aligned for `i64`.
    Ok(unsafe { slice::from_raw_parts(ptr, count as usize) })
}

/// Reads a caller `u32` slice `(ptr, count)`, allowing `count == 0`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `count > 0` and `ptr` is null or misaligned.
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Existing POD helper validates nullness and alignment at the ABI boundary"
)]
pub fn read_u32_slice<'a>(ptr: *const u32, count: u32) -> Result<&'a [u32], VnStatus> {
    if count == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `count > 0` and `ptr` is non-null and aligned for `u32`.
    Ok(unsafe { slice::from_raw_parts(ptr, count as usize) })
}

/// Naturally aligned lyric timeline evaluation request POD (`24` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnLyricTimelineReq {
    /// Sorted line timestamps in `.NET` ticks.
    pub timestamps_ptr: *const i64,
    /// Current playback position in `.NET` ticks.
    pub position_ticks: i64,
    /// Number of entries in `timestamps_ptr`.
    pub count: u32,
    /// Packed `LYRIC_TIMELINE_FLAG_*` bitflags.
    pub flags: u32,
}
const _: () = assert!(size_of::<VnLyricTimelineReq>() == 24);
const _: () = assert!(align_of::<VnLyricTimelineReq>() == 8);

/// Naturally aligned logical media session change check request POD (`48` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnLogicalSessionChangeReq {
    /// Previous `source_app_id` UTF-8 pointer.
    pub last_app_utf8: *const u8,
    /// Previous `session_instance_key` UTF-8 pointer.
    pub last_key_utf8: *const u8,
    /// Current `source_app_id` UTF-8 pointer.
    pub curr_app_utf8: *const u8,
    /// Current `session_instance_key` UTF-8 pointer.
    pub curr_key_utf8: *const u8,
    /// Byte length of `last_app_utf8`.
    pub last_app_len: u32,
    /// Byte length of `last_key_utf8`.
    pub last_key_len: u32,
    /// Byte length of `curr_app_utf8`.
    pub curr_app_len: u32,
    /// Byte length of `curr_key_utf8`.
    pub curr_key_len: u32,
}
const _: () = assert!(size_of::<VnLogicalSessionChangeReq>() == 48);
const _: () = assert!(align_of::<VnLogicalSessionChangeReq>() == 8);

/// Naturally aligned per-application WASAPI volume command request POD (`32` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMediaVolumeCommandReq {
    /// UTF-8 `source_app_id` pointer (`null` when `source_app_len == 0`).
    pub source_app_utf8: *const u8,
    /// Optional caller-supplied override PID array (`null` when `override_pid_count == 0`).
    pub override_pids_ptr: *const u32,
    /// Byte length of `source_app_utf8`.
    pub source_app_len: u32,
    /// Number of PIDs in `override_pids_ptr`.
    pub override_pid_count: u32,
    /// Operation code (`0 = Get`, `1 = SetVolume`, `2 = ToggleMute`, `3 = Invalidate`).
    pub op: u32,
    /// Target scalar volume `[0.0, 1.0]` (`op == 1`).
    pub target_volume: f32,
}
const _: () = assert!(size_of::<VnMediaVolumeCommandReq>() == 32);
const _: () = assert!(align_of::<VnMediaVolumeCommandReq>() == 8);

/// Naturally aligned per-application WASAPI volume command result POD (`8` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMediaVolumeResultPod {
    /// Clamped scalar volume `[0.0, 1.0]`.
    pub volume: f32,
    /// `1` when muted, `0` otherwise.
    pub is_muted: u8,
    /// `1` when matching session succeeded, `0` otherwise.
    pub succeeded: u8,
    /// Explicit zero padding.
    pub pad0: u16,
}
const _: () = assert!(size_of::<VnMediaVolumeResultPod>() == 8);
const _: () = assert!(align_of::<VnMediaVolumeResultPod>() == 4);

#[cfg(test)]
mod utf8_tests {
    use super::*;

    #[test]
    fn utf8_reader_checks_empty_null_and_encoding() {
        // SAFETY: Rejected null inputs are never dereferenced; byte literals have static storage.
        unsafe {
            assert_eq!(read_utf8(std::ptr::null(), 0), Ok(""));
            assert_eq!(read_utf8(std::ptr::null(), 1), Err(VnStatus::InvalidArg));
            assert_eq!(read_utf8(b"\xff".as_ptr(), 1), Err(VnStatus::InvalidArg));
            assert_eq!(read_utf8(b"text".as_ptr(), 4), Ok("text"));
        }
    }
}
