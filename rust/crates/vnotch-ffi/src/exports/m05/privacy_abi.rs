//! ABI 2.2 coarse-grained `PrivacyMonitorHandle` exports.

use vnotch_core::settings::{NetworkPrivacyFlags, network_privacy_allows};

use super::pods::{
    VnNetPrivacyFlagsV2, map_core_err, read_aligned_pod, write_aligned_pod, write_owned_json,
    write_u8_flag,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::PrivacyMonitorHost;

static PRIVACY_HOSTS: HandleRegistry<PrivacyMonitorHost> = HandleRegistry::new();

/// Creates a `PrivacyMonitorHandle` (`vn_privacy_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_privacy_set_enabled(handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = PRIVACY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.set_enabled(enabled != 0);
        Ok(())
    })
}

/// Captures a privacy & screen-recorder state snapshot as UTF-8 JSON (`vn_privacy_snapshot_state`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Evaluates whether a `NetworkFeature` is permitted under privacy settings (`vn_netprivacy_allows_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request pointer and output byte pointer inside ffi_guard"
)]
pub extern "system" fn vn_netprivacy_allows_v2(
    feature: i32,
    flags: *const VnNetPrivacyFlagsV2,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null pointer.
        let raw = unsafe { read_aligned_pod(flags) }?;
        let allowed = network_privacy_allows(
            feature,
            NetworkPrivacyFlags {
                enable_local_only_mode: raw.enable_local_only_mode != 0,
                enable_online_artwork_lookup: raw.enable_online_artwork_lookup != 0,
                enable_online_lyrics: raw.enable_online_lyrics != 0,
                allow_online_subtitles: raw.allow_online_subtitles != 0,
                allow_online_canvas: raw.allow_online_canvas != 0,
                enable_spotify_canvas: raw.enable_spotify_canvas != 0,
                canvas_consent_accepted: raw.canvas_consent_accepted != 0,
                allow_online_weather: raw.allow_online_weather != 0,
                allow_online_ai: raw.allow_online_ai != 0,
                enable_currency_conversion: raw.enable_currency_conversion != 0,
            },
        );
        // SAFETY: `write_u8_flag` validates non-null `out_allowed`.
        unsafe { write_u8_flag(out_allowed, allowed) }
    })
}
