//! Naturally aligned C ABI 2.2 POD structs, legacy packed PODs, and pointer/UTF-16 helpers for M11.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Pointer validation helpers enforce non-null, alignment, and length invariants before raw reads/writes"
)]

use std::mem::size_of;
use std::slice;

use serde::Serialize;
use vnotch_core::VnCoreError;

use crate::abi::{VnOwnedBytes, VnStatus};

#[allow(
    clippy::needless_pass_by_value,
    reason = "Adapter for Result::map_err(to_status) since VnStatus implements From<&VnCoreError>"
)]
pub(super) fn to_status(err: VnCoreError) -> VnStatus {
    VnStatus::from(&err)
}

pub(super) fn read_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null and aligned for `T`.
    Ok(unsafe { ptr.read() })
}

pub(super) fn ensure_out_ptr<T>(ptr: *mut T) -> Result<(), VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(())
}

pub(super) fn ensure_out_u8(ptr: *mut u8) -> Result<(), VnStatus> {
    ensure_out_ptr(ptr)
}

pub(super) fn write_out<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    ensure_out_ptr(ptr)?;
    // SAFETY: Checked non-null and aligned for `T`.
    unsafe {
        ptr.write(value);
    }
    Ok(())
}

pub(super) fn write_out_bool(ptr: *mut u8, value: bool) -> Result<(), VnStatus> {
    write_out(ptr, u8::from(value))
}

#[cfg(feature = "legacy-shims")]
pub(super) fn read_unaligned_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null; `read_unaligned` supports packed ABI 2.1 caller structs.
    Ok(unsafe { ptr.read_unaligned() })
}

#[cfg(feature = "legacy-shims")]
pub(super) fn write_unaligned_out<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null; `write_unaligned` supports packed ABI 2.1 caller structs.
    unsafe {
        ptr.write_unaligned(value);
    }
    Ok(())
}

#[cfg(feature = "legacy-shims")]
pub(super) fn write_u16_out(
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    units: &[u16],
) -> Result<(), VnStatus> {
    if out_len.is_null() || !out_len.is_aligned() || out_cap < 0 {
        return Err(VnStatus::InvalidArg);
    }
    let needed = i32::try_from(units.len()).map_err(|_| VnStatus::InvalidArg)?;
    write_out(out_len, needed)?;
    if out_buf.is_null() {
        return if out_cap != 0 {
            Err(VnStatus::InvalidArg)
        } else if units.is_empty() {
            Ok(())
        } else {
            Err(VnStatus::BufferTooSmall)
        };
    }
    if !out_buf.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
    if cap < units.len() {
        return Err(VnStatus::BufferTooSmall);
    }
    if !units.is_empty() {
        // SAFETY: `out_buf` is aligned, non-null, and has capacity `>= units.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr(), out_buf, units.len());
        }
    }
    Ok(())
}

/// Result POD returned by `vn_translation_translate` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnTranslationSubmitResult {
    /// Queued job identifier (`0` on synchronous LRU cache hit; `> 0` when queued async).
    pub job_id: u64,
    /// Populated on cache hit (caller frees via `vn_free_bytes`), `{null, 0, 0}` on async miss.
    pub cached_json: VnOwnedBytes,
}

const _: () = assert!(size_of::<VnTranslationSubmitResult>() == 24);

/// Request POD for `vn_translation_model_import_custom` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnCustomModelImportRequest {
    /// UTF-8 GGUF source file path pointer.
    pub path_utf8: *const u8,
    /// Byte length of `path_utf8`.
    pub path_len: u32,
    /// Prompt family (`0 = General`, `1 = TranslateGemma`, `2 = Hunyuan`).
    pub prompt_kind: u32,
}

const _: () = assert!(size_of::<VnCustomModelImportRequest>() == 16);

/// Configuration POD for `vn_selection_reader_create` and `vn_selection_reader_set_options` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSelectionReaderConfigPod {
    /// Optional UTF-8 JSON policy payload pointer (empty when `policy_len == 0`).
    pub policy_json_utf8: *const u8,
    /// Byte length of `policy_json_utf8`.
    pub policy_len: u32,
    /// Bit flags (`bit 0 = automatic_watching`, `bit 1 = enable_shift_shortcut`).
    pub flags: u32,
}

const _: () = assert!(size_of::<VnSelectionReaderConfigPod>() == 16);

/// Request POD for `vn_selection_reader_replace` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnSelectionReplaceRequest {
    /// Selection handle ID reported by `SelectionObserved`.
    pub selection_id: u64,
    /// Replacement UTF-8 string pointer.
    pub replacement_utf8: *const u8,
    /// Byte length of `replacement_utf8`.
    pub replacement_len: u32,
    /// Reserved alignment padding (`0`).
    pub reserved: u32,
}

const _: () = assert!(size_of::<VnSelectionReplaceRequest>() == 24);

// ---------------------------------------------------------------------------
// Packed ABI 2.1 Legacy Structs (preserved for M11_TranslationBaselineTests.cs)
// ---------------------------------------------------------------------------

/// Legacy packed `VnWeekdaySpan` (`12` bytes).
#[cfg(feature = "legacy-shims")]
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnWeekdaySpanLegacy {
    /// UTF-16 start code-unit index.
    pub index: i32,
    /// UTF-16 code-unit length.
    pub length: i32,
    /// Weekday number (`0 = Sunday .. 6 = Saturday`).
    pub day: i32,
}

#[cfg(feature = "legacy-shims")]
const _: () = assert!(size_of::<VnWeekdaySpanLegacy>() == 12);

/// Legacy packed `VnTextFactSpan` (`16` bytes).
#[cfg(feature = "legacy-shims")]
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTextFactSpanLegacy {
    /// UTF-16 code-unit start offset.
    pub offset: i32,
    /// UTF-16 code-unit full length.
    pub length: i32,
    /// UTF-16 code-unit trimmed length.
    pub trimmed_length: i32,
    /// Non-zero if numeric literal.
    pub is_numeric: u8,
    /// Non-zero if idiomatic `"one"` expression.
    pub is_idiomatic_one: u8,
    /// Non-zero if URL/email/code/entity.
    pub is_entity: u8,
    /// Reserved byte.
    pub reserved: u8,
}

#[cfg(feature = "legacy-shims")]
const _: () = assert!(size_of::<VnTextFactSpanLegacy>() == 16);

/// Legacy packed `VnSubTextSlice` (`8` bytes).
#[cfg(feature = "legacy-shims")]
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSubTextSliceLegacy {
    /// UTF-16 code-unit start offset.
    pub offset: i32,
    /// UTF-16 code-unit length.
    pub length: i32,
}

#[cfg(feature = "legacy-shims")]
const _: () = assert!(size_of::<VnSubTextSliceLegacy>() == 8);

/// Legacy packed `VnJsonBoundaryState` (`7` bytes).
#[cfg(feature = "legacy-shims")]
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnJsonBoundaryStateLegacy {
    /// Non-zero inside a JSON string literal.
    pub quoted: u8,
    /// Non-zero after `\`.
    pub escaped: u8,
    /// Non-zero once `{` has been observed.
    pub started: u8,
    /// Current brace nesting depth.
    pub depth: i32,
}

#[cfg(feature = "legacy-shims")]
const _: () = assert!(size_of::<VnJsonBoundaryStateLegacy>() == 7);

/// Legacy packed `VnShiftTapState` (`32` bytes).
#[cfg(feature = "legacy-shims")]
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnShiftTapStateLegacy {
    /// Virtual key code currently held (`0` if none).
    pub held_key: u32,
    /// Timestamp of key-down event.
    pub down_time: u32,
    /// Timestamp of first tap completion.
    pub last_tap: u32,
    /// Timestamp of last Shift event.
    pub last_shift_event: u32,
    /// Timestamp of last non-Shift key event.
    pub last_other_event: u32,
    /// Active foreground window HWND.
    pub window: isize,
    /// Non-zero when first Shift tap completed.
    pub has_tap: u8,
    /// Non-zero when second Shift key-down occurred.
    pub second_tap: u8,
    /// Non-zero when waiting for quiet period.
    pub waiting_for_quiet: u8,
    /// Non-zero if another key occurred.
    pub has_other_event: u8,
}

#[cfg(feature = "legacy-shims")]
const _: () = assert!(size_of::<VnShiftTapStateLegacy>() == 32);

/// Legacy packed `VnTranslationOptions` (`53` bytes).
#[cfg(feature = "legacy-shims")]
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTranslationOptionsLegacy {
    /// Idle minutes before unloading model.
    pub model_idle_minutes: i32,
    /// Result cache TTL in minutes.
    pub cache_minutes: i32,
    /// Maximum cached entry count.
    pub cache_entries: i32,
    /// GPU layers to offload.
    pub gpu_layers: i32,
    /// Inference CPU threads.
    pub threads: i32,
    /// Prompt batch CPU threads.
    pub batch_threads: i32,
    /// KV cache context size.
    pub context_size: i32,
    /// Batch size.
    pub batch_size: i32,
    /// Maximum output tokens.
    pub output_tokens: i32,
    /// Temperature * 100.
    pub temperature_percent: i32,
    /// Top-p * 100.
    pub top_p_percent: i32,
    /// Top-k.
    pub top_k: i32,
    /// Request timeout in seconds.
    pub timeout_seconds: i32,
    /// Non-zero if natural phrasing humanizer is enabled.
    pub enable_humanizer: u8,
}

#[cfg(feature = "legacy-shims")]
const _: () = assert!(size_of::<VnTranslationOptionsLegacy>() == 53);

// ---------------------------------------------------------------------------
// Helper utilities
// ---------------------------------------------------------------------------

pub(super) fn read_utf8_opt<'a>(
    ptr: *const u8,
    len: u32,
    allow_empty_null: bool,
) -> Result<&'a str, VnStatus> {
    if len == 0 && (allow_empty_null || !ptr.is_null()) {
        return Ok("");
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let byte_len = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Checked non-null and bounded `byte_len`.
    let bytes = unsafe { slice::from_raw_parts(ptr, byte_len) };
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

pub(super) fn write_owned_vec(
    out_bytes: *mut VnOwnedBytes,
    bytes: Vec<u8>,
) -> Result<(), VnStatus> {
    ensure_out_ptr(out_bytes)?;
    let owned = VnOwnedBytes::from_vec(bytes).map_err(to_status)?;
    write_out(out_bytes, owned)
}

pub(super) fn write_owned_json<T: Serialize>(
    out_bytes: *mut VnOwnedBytes,
    value: &T,
) -> Result<(), VnStatus> {
    let bytes = serde_json::to_vec(value).map_err(|_| VnStatus::Fail)?;
    write_owned_vec(out_bytes, bytes)
}

#[cfg(feature = "legacy-shims")]
pub(super) fn read_u16_opt<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
    if len < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Checked non-null, aligned, and positive code-unit count.
    Ok(unsafe { slice::from_raw_parts(ptr, count) })
}

/// Converts a validated legacy UTF-16 buffer into UTF-8 `String` (mapping lone surrogates to U+FFFD).
#[cfg(feature = "legacy-shims")]
pub fn decode_u16_opt(ptr: *const u16, len: i32) -> Result<String, VnStatus> {
    let slice = read_u16_opt(ptr, len)?;
    Ok(String::from_utf16_lossy(slice))
}

/// Writes UTF-8 string `s` encoded as UTF-16 into legacy caller output buffers.
///
/// # Errors
/// Propagates [`write_u16_out`] errors (`InvalidArg` / `BufferTooSmall`).
#[cfg(feature = "legacy-shims")]
pub fn write_str_as_u16_out(
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    text: &str,
) -> Result<(), VnStatus> {
    let units: Vec<u16> = text.encode_utf16().collect();
    write_u16_out(out_buf, out_cap, out_len, &units)
}

/// Maps a UTF-8 byte offset within `text` to the corresponding UTF-16 code-unit offset.
#[cfg(feature = "legacy-shims")]
#[must_use]
pub fn utf8_byte_to_u16_offset(text: &str, byte_offset: usize) -> i32 {
    let clamped = byte_offset.min(text.len());
    let u16_units: usize = text[..clamped].chars().map(char::len_utf16).sum();
    i32::try_from(u16_units).unwrap_or(i32::MAX)
}
