//! ABI 2.2 coarse-grained `PrivacyMonitorHandle` exports.

use super::pods::{map_core_err, write_aligned_pod, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::PrivacyMonitorHost;

static PRIVACY_HOSTS: HandleRegistry<PrivacyMonitorHost> = HandleRegistry::new();

/// Creates a `PrivacyMonitorHandle` (`vn_privacy_create`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and natural alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_privacy_create(
    session: i64,
    active_poll_ms: u32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = PRIVACY_HOSTS
            .insert(PrivacyMonitorHost::for_session(session, active_poll_ms))
            .map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys a `PrivacyMonitorHandle` (`vn_privacy_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_privacy_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if PRIVACY_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Enables or disables privacy capability/recorder monitoring (`vn_privacy_set_enabled`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_privacy_set_enabled(handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = PRIVACY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.set_enabled(enabled != 0);
        Ok(())
    })
}

/// Captures a privacy & screen-recorder state snapshot as UTF-8 JSON (`vn_privacy_snapshot_state`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_privacy_snapshot_state(handle: i64, out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PRIVACY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let snap = host.snapshot_state();
        // SAFETY: `write_owned_json` validates non-null and natural alignment on `out_json`.
        unsafe { write_owned_json(out_json, &snap) }
    })
}
