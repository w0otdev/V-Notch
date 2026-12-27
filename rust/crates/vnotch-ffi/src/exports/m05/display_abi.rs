//! Stateless display and radio controls behind the WPF presentation shell.

use super::pods::{map_core_err, read_utf8_slice, write_aligned_pod, write_owned_json};
use crate::{
    abi::{VnOwnedBytes, VnStatus, ffi_guard},
    sys::m05::{display_brightness, display_settings},
};

/// Gets brightness and its serializable target for the window's monitor.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "output pointer is validated before writing inside ffi_guard"
)]
pub extern "system" fn vn_display_query_brightness(
    window: isize,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Valid caller output is initialized before any OS work or failure.
        unsafe { write_aligned_pod(out_json, VnOwnedBytes::empty()) }?;
        if window == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let target = display_brightness::query(window);
        // SAFETY: Non-null, aligned caller output, owned payload follows the standard ABI free contract.
        unsafe { write_owned_json(out_json, &target) }
    })
}

/// Sets brightness (0..=100) using a bounded target JSON from the query.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "bounded UTF-8 input is validated inside ffi_guard"
)]
pub extern "system" fn vn_display_set_brightness(
    target: *const u8,
    length: u32,
    percent: u32,
) -> i32 {
    ffi_guard(|| {
        if length == 0 || length > 4096 || percent > 100 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Standard ABI readable UTF-8 slice with bounded length and validated nullness.
        let json = unsafe { read_utf8_slice(target, length) }?;
        let target = serde_json::from_str(json).map_err(|_| VnStatus::InvalidArg)?;
        display_brightness::set(&target, percent).map_err(|error| map_core_err(&error))
    })
}

/// Controls airplane (0), Night Light (1), or light theme (2); operation 0 queries.
/// Airplane/theme: 1 sets off/dark, 2 sets on/light. Night Light: 1 toggles.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "output pointer is validated before writing inside ffi_guard"
)]
pub extern "system" fn vn_display_control(kind: u32, operation: u32, out_enabled: *mut u8) -> i32 {
    ffi_guard(|| {
        if out_enabled.is_null() || !out_enabled.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated byte output is initialized even if the OS operation fails.
        unsafe { write_aligned_pod(out_enabled, 0) }?;
        let result = match kind {
            0 => display_settings::airplane_mode(operation),
            1 => display_settings::night_light(operation),
            2 => display_settings::theme(operation),
            _ => return Err(VnStatus::InvalidArg),
        }
        .map_err(|error| map_core_err(&error))?;
        // SAFETY: Caller output remains valid and contains a normalized boolean byte.
        unsafe { write_aligned_pod(out_enabled, u8::from(result)) }
    })
}

/// Reads options (empty input) or applies a bounded sparse Night Light edit.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI output and bounded UTF-8 input validated inside ffi_guard"
)]
pub extern "system" fn vn_display_night_light_options(
    patch: *const u8,
    length: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() || length > 2048 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated caller output receives an empty owned buffer before any failure.
        unsafe { write_aligned_pod(out_json, VnOwnedBytes::empty()) }?;
        let options = if length == 0 {
            display_settings::night_light_options()
        } else {
            // SAFETY: Standard ABI readable UTF-8 input with bounded length and checked nullness.
            let json = unsafe { read_utf8_slice(patch, length) }?;
            let patch = serde_json::from_str(json).map_err(|_| VnStatus::InvalidArg)?;
            display_settings::set_night_light_options(&patch)
        }
        .map_err(|error| map_core_err(&error))?;
        // SAFETY: Output remains valid and follows the standard vn_free_bytes ownership contract.
        unsafe { write_owned_json(out_json, &options) }
    })
}
