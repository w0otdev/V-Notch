//! ABI 2.2 network status & quick-configuration FFI exports (`vn_network_*`).

use super::pods::{
    VnNetworkHeaderPod, map_core_err, read_utf8_slice, write_aligned_pod, write_owned_json,
    write_owned_string,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m05::{execute_network_action, query_network_status};

/// Bitflag requesting full JSON menu snapshot (`adapters`, `wifi_networks`, `DNS`, proxy).
pub const VN_NETWORK_QUERY_FULL_JSON: u32 = 1;

/// Queries header network icon state and either primary title UTF-8 (`flags == 0`) or full JSON (`flags & 1 != 0`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_header` and `out_payload` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_network_query_status(
    flags: u32,
    out_header: *mut VnNetworkHeaderPod,
    out_payload: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_header.is_null()
            || !out_header.is_aligned()
            || out_payload.is_null()
            || !out_payload.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let full = (flags & VN_NETWORK_QUERY_FULL_JSON) != 0;
        let snap = query_network_status(full);
        // SAFETY: `out_header` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_header, VnNetworkHeaderPod::from(&snap)) }?;
        if full {
            // SAFETY: `out_payload` was checked non-null and aligned above.
            unsafe { write_owned_json(out_payload, &snap) }
        } else {
            // SAFETY: `out_payload` was checked non-null and aligned above.
            unsafe { write_owned_string(out_payload, snap.primary_title) }
        }
    })
}

/// Executes an allowlisted network configuration or diagnostic action (`vn_network_execute_action`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `arg_utf8` length and `out_result_utf8` alignment inside ffi_guard"
)]
pub extern "system" fn vn_network_execute_action(
    action: u32,
    arg_utf8: *const u8,
    arg_len: u32,
    out_result_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_result_utf8.is_null() || !out_result_utf8.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` validates `arg_len == 0` or non-null readable UTF-8 bytes.
        let arg = unsafe { read_utf8_slice(arg_utf8, arg_len) }?;
        let result = execute_network_action(action, arg).map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_result_utf8` was checked non-null and aligned above.
        unsafe { write_owned_string(out_result_utf8, result) }
    })
}
