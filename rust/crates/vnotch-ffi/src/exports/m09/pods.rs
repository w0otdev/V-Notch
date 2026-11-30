//! Naturally aligned C ABI 2.2 POD structs and pointer/string validation helpers for M09 Spotlight.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Pointer validation helpers enforce non-null, alignment, and capacity invariants before raw reads/writes"
)]

use std::mem::{align_of, size_of};
use std::slice;

use vnotch_core::VnCoreError;

use crate::abi::VnStatus;

/// Request payload for `vn_spotlight_engine_submit_query` (`16` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnSpotlightQueryReq {
    /// UTF-8 query pointer.
    pub query_utf8: *const u8,
    /// Byte length of `query_utf8`.
    pub query_len: u32,
    /// Maximum ranked items to return.
    pub limit: i32,
}
const _: () = assert!(size_of::<VnSpotlightQueryReq>() == 16);

/// Request payload for `vn_spotlight_engine_execute_target` (`16` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnSpotlightExecuteReq {
    /// UTF-8 target string pointer.
    pub target_utf8: *const u8,
    /// Byte length of `target_utf8`.
    pub target_len: u32,
    /// Non-zero to reveal target in Explorer instead of launching.
    pub reveal_in_explorer: u8,
    /// Explicit tail-padding bytes.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI tail-padding specified in adr/m09-spotlight.md"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnSpotlightExecuteReq>() == 16);

/// Request payload for `vn_chat_repo_create` (`32` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnChatRepoCreateReq {
    /// Repository root directory UTF-8 pointer.
    pub store_dir_utf8: *const u8,
    /// Byte length of `store_dir_utf8`.
    pub dir_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI alignment padding specified in adr/m09-spotlight.md"
    )]
    pub _pad0: u32,
    /// Optional legacy JSON file UTF-8 pointer (or null).
    pub legacy_path_utf8: *const u8,
    /// Byte length of `legacy_path_utf8`.
    pub legacy_len: u32,
    /// Explicit tail-padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI tail-padding specified in adr/m09-spotlight.md"
    )]
    pub _pad1: u32,
}
const _: () = assert!(size_of::<VnChatRepoCreateReq>() == 32);

/// Request payload for `vn_chat_repo_load` (`24` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnChatRepoLoadReq {
    /// Conversation GUID (`N` format) UTF-8 pointer.
    pub chat_id_utf8: *const u8,
    /// Byte length of `chat_id_utf8`.
    pub id_len: u32,
    /// Exclusive upper message index.
    pub before: i32,
    /// Maximum messages to load (`1..=100`).
    pub count: i32,
    /// Explicit tail-padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI tail-padding specified in adr/m09-spotlight.md"
    )]
    pub _pad: u32,
}
const _: () = assert!(size_of::<VnChatRepoLoadReq>() == 24);

/// Request payload for `vn_chat_repo_latest` (`32` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnChatRepoLatestReq {
    /// AI provider name UTF-8 pointer.
    pub provider_utf8: *const u8,
    /// Byte length of `provider_utf8`.
    pub provider_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI alignment padding specified in adr/m09-spotlight.md"
    )]
    pub _pad0: u32,
    /// Model name UTF-8 pointer.
    pub model_utf8: *const u8,
    /// Byte length of `model_utf8`.
    pub model_len: u32,
    /// Explicit tail-padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI tail-padding specified in adr/m09-spotlight.md"
    )]
    pub _pad1: u32,
}
const _: () = assert!(size_of::<VnChatRepoLatestReq>() == 32);

/// Request payload for `vn_spotlight_engine_prefs_command` (`16` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnSpotlightPrefsCmdReq {
    /// Operation (`0=GetSnapshot, 1=SetApp, 2=SetExcluded, 3=AddExcluded, 4=RemoveExcluded, 5=Flush`).
    pub op: u32,
    /// Byte length of `payload_json_utf8`.
    pub payload_len: u32,
    /// Optional UTF-8 JSON command payload (null permitted for `GetSnapshot`/`Flush`).
    pub payload_json_utf8: *const u8,
}
const _: () = assert!(size_of::<VnSpotlightPrefsCmdReq>() == 16);

/// Request payload for `vn_spotlight_engine_usage_command` (`8` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnSpotlightUsageCmdReq {
    /// Operation (`0=GetStats, 1=SetEnabled, 2=ClearHistory, 3=Flush`).
    pub op: u32,
    /// Enabled flag used for `op = 1`.
    pub enabled: u8,
    /// Explicit tail-padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI tail-padding specified in adr/m09-spotlight.md"
    )]
    pub _reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnSpotlightUsageCmdReq>() == 8);

/// Request payload for `vn_spotlight_ai_format_model_name` (`32` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnSpotlightModelFormatReq {
    /// Model identifier UTF-8 pointer.
    pub model_utf8: *const u8,
    /// Byte length of `model_utf8`.
    pub model_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI alignment padding specified in adr/m09-spotlight.md"
    )]
    pub _pad0: u32,
    /// Provider name UTF-8 pointer.
    pub provider_utf8: *const u8,
    /// Byte length of `provider_utf8`.
    pub provider_len: u32,
    /// Explicit tail-padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI tail-padding specified in adr/m09-spotlight.md"
    )]
    pub _pad1: u32,
}
const _: () = assert!(size_of::<VnSpotlightModelFormatReq>() == 32);

/// Request payload for `vn_spotlight_layout_calculate_entrance_size_v2` (`56` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VnSpotlightEntranceSizeReq {
    /// Measured panel width.
    pub measure_width: f64,
    /// Desired content height.
    pub desired_height: f64,
    /// Current actual height.
    pub actual_height: f64,
    /// Left layout margin.
    pub margin_left: f64,
    /// Top layout margin.
    pub margin_top: f64,
    /// Right layout margin.
    pub margin_right: f64,
    /// Bottom layout margin.
    pub margin_bottom: f64,
}
const _: () = assert!(size_of::<VnSpotlightEntranceSizeReq>() == 56);
const _: () = assert!(align_of::<VnSpotlightEntranceSizeReq>() == 8);

/// Output size POD for `vn_spotlight_layout_calculate_entrance_size_v2` (`16` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VnSpotlightEntranceSizeOut {
    /// Computed entrance width.
    pub width: f64,
    /// Computed entrance height.
    pub height: f64,
}
const _: () = assert!(size_of::<VnSpotlightEntranceSizeOut>() == 16);
const _: () = assert!(align_of::<VnSpotlightEntranceSizeOut>() == 8);

/// Request payload for `vn_spotlight_system_catalog_should_use_fallback_v2` (`32` bytes, naturally aligned).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnSpotlightFallbackReq {
    /// Localized text UTF-8 pointer.
    pub text_utf8: *const u8,
    /// Byte length of `text_utf8`.
    pub text_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _pad0: u32,
    /// Fallback resource key UTF-8 pointer.
    pub key_utf8: *const u8,
    /// Byte length of `key_utf8`.
    pub key_len: u32,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _pad1: u32,
}
const _: () = assert!(size_of::<VnSpotlightFallbackReq>() == 32);
const _: () = assert!(align_of::<VnSpotlightFallbackReq>() == 8);

/// Converts [`VnCoreError`] into [`VnStatus`].
#[must_use]
#[allow(
    clippy::needless_pass_by_value,
    reason = "Ergonomic `.map_err(to_status)` adapter since VnStatus implements From<&VnCoreError>"
)]
pub(super) fn to_status(err: VnCoreError) -> VnStatus {
    VnStatus::from(&err)
}

/// Reads an aligned `Copy` struct from `ptr`, rejecting null or misaligned pointers.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
pub(super) fn read_req<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Checked non-null and aligned for `T`; caller supplies readable POD storage.
    Ok(unsafe { ptr.read() })
}

/// Validates that a caller-supplied `out_*` pointer is non-null and aligned for `T`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
pub(super) fn ensure_out_ptr<T>(ptr: *mut T) -> Result<(), VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(())
}

/// Validates and writes `value` into an aligned non-null `ptr`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned.
pub(super) fn write_out<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    ensure_out_ptr(ptr)?;
    // SAFETY: Checked non-null and aligned for `T`.
    unsafe { ptr.write(value) };
    Ok(())
}

/// Writes `0` or `1` to a non-null `u8` output pointer.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null.
pub(super) fn write_out_bool(ptr: *mut u8, value: bool) -> Result<(), VnStatus> {
    write_out(ptr, u8::from(value))
}

/// Validates and borrows a UTF-8 slice (`null` permitted only when `len == 0` if `allow_null_empty`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null/excess length/invalid UTF-8.
pub(super) fn read_utf8_slice<'a>(
    ptr: *const u8,
    len: u32,
    allow_null_empty: bool,
) -> Result<&'a str, VnStatus> {
    if len == 0 {
        return if !ptr.is_null() || allow_null_empty {
            Ok("")
        } else {
            Err(VnStatus::InvalidArg)
        };
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let byte_len = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Caller supplies readable slice `[ptr..ptr + byte_len]`.
    let bytes = unsafe { slice::from_raw_parts(ptr, byte_len) };
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

/// Validates and borrows a strictly non-null UTF-16 slice (empty requires non-null or `len == 0`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len < 0` or `ptr` is null/misaligned.
#[cfg(feature = "legacy-shims")]
pub(super) fn read_u16_view<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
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
    // SAFETY: Checked non-null, 2-byte aligned, and positive `count`.
    Ok(unsafe { slice::from_raw_parts(ptr, count) })
}

/// Decodes UTF-16 slice into UTF-8 `String` (accepting unpaired surrogates lossily like C++ `std::u16string_view`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null/misaligned/negative `len`.
#[cfg(feature = "legacy-shims")]
pub(super) fn read_u16_lossy_string(ptr: *const u16, len: i32) -> Result<String, VnStatus> {
    let units = read_u16_view(ptr, len)?;
    Ok(String::from_utf16_lossy(units))
}

/// Writes `text` as UTF-16 code units into `out_buf` (`out_cap`), setting `out_len` and returning `BufferTooSmall` if truncated.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on invalid output pointers or [`VnStatus::BufferTooSmall`] if capacity is insufficient.
#[cfg(feature = "legacy-shims")]
pub(super) fn write_u16_out(
    text: &str,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> Result<(), VnStatus> {
    ensure_out_ptr(out_len)?;
    if out_cap < 0 || (out_cap > 0 && (out_buf.is_null() || !out_buf.is_aligned())) {
        return Err(VnStatus::InvalidArg);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let len_i32 = i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)?;
    write_out(out_len, len_i32)?;
    let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
    if units.len() > cap || (!units.is_empty() && out_buf.is_null()) {
        return Err(VnStatus::BufferTooSmall);
    }
    if !units.is_empty() {
        // SAFETY: `out_buf` is non-null, 2-byte aligned, and has capacity `cap >= units.len()`.
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr(), out_buf, units.len());
        }
    }
    Ok(())
}
