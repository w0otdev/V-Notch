//! Naturally aligned ABI 2.2 POD structs (`size_of`-verified) and pointer/UTF-8 helpers.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Pointer validation helpers enforce non-null, alignment, and length invariants before raw deref"
)]

use std::mem::{align_of, size_of};
use std::slice;

use serde::{Deserialize, Serialize};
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

/// Parsed lyric word timing POD using UTF-8 byte offsets (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VnLyricWordPod {
    /// Word start time in `.NET` ticks.
    pub start_ticks: i64,
    /// Word end time in `.NET` ticks.
    pub end_ticks: i64,
    /// UTF-8 byte offset within the parent line text.
    pub utf8_offset: i32,
    /// UTF-8 byte length of the word span.
    pub utf8_len: i32,
}
const _: () = assert!(size_of::<VnLyricWordPod>() == 24);

/// Parsed lyric line POD using UTF-8 byte offsets (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VnLyricLinePod {
    /// Line start time in `.NET` ticks.
    pub start_ticks: i64,
    /// UTF-8 byte offset within the concatenated text arena.
    pub utf8_offset: i32,
    /// UTF-8 byte length of the line text.
    pub utf8_len: i32,
    /// Starting index inside the flat word array.
    pub word_offset: i32,
    /// Word count for this line.
    pub word_count: i32,
}
const _: () = assert!(size_of::<VnLyricLinePod>() == 24);

/// Postcard-serialized parsed lyrics payload returned by `vn_lyrics_parse_blob`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VnParsedLyricsWire {
    /// Line descriptors.
    pub lines: Vec<VnLyricLinePod>,
    /// Flat word descriptors referenced by `lines`.
    pub words: Vec<VnLyricWordPod>,
    /// Concatenated UTF-8 line text buffer.
    pub text_utf8: String,
}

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

/// Request struct for `vn_lyrics_parse_blob` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnLyricsParseRequest {
    /// Input lyrics bytes pointer.
    pub bytes: *const u8,
    /// Input byte length.
    pub len: u32,
    /// Format discriminant (`0 = TTML .. 7 = NetEaseJson, 8 = KugouKrcRaw`).
    pub kind: i32,
    /// Text encoding (`0 = UTF-8 / BOM`, `1 = UTF-16LE`).
    pub encoding: i32,
    /// Reserved padding (`0`).
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnLyricsParseRequest>() == 24);

/// Request struct for `vn_spotify_totp_generate` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnTotpRequest {
    /// HMAC-SHA1 secret bytes pointer.
    pub secret: *const u8,
    /// Server UTC timestamp in milliseconds.
    pub timestamp_ms: i64,
    /// Secret byte length.
    pub secret_len: u32,
    /// Reserved padding (`0`).
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnTotpRequest>() == 24);

/// Reads an aligned `Copy` struct from `ptr`, rejecting null or misaligned pointers.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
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
pub fn read_bytes<'a>(ptr: *const u8, len: u32) -> Result<&'a [u8], VnStatus> {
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
pub fn read_utf8<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    let bytes = read_bytes(ptr, len)?;
    core::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

/// Converts an owned `Vec<u8>` into [`VnOwnedBytes`] and writes it to `out_ptr`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on bad output pointer or [`VnStatus::LimitExceeded`] if `> u32::MAX`.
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

/// Naturally aligned two-string UTF-8 request POD for M10 helpers (`24` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVolumeUtf8PairReq {
    /// First UTF-8 string pointer.
    pub first_utf8: *const u8,
    /// Second UTF-8 string pointer.
    pub second_utf8: *const u8,
    /// Byte length of `first_utf8`.
    pub first_len: u32,
    /// Byte length of `second_utf8`.
    pub second_len: u32,
}
const _: () = assert!(size_of::<VnVolumeUtf8PairReq>() == 24);
const _: () = assert!(align_of::<VnVolumeUtf8PairReq>() == 8);
