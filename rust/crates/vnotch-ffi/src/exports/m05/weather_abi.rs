//! ABI 2.2 coarse-grained `WeatherEngineHandle` exports.

use super::pods::{map_core_err, read_utf8_slice, write_aligned_pod, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{WeatherEngineHost, WeatherHostSettings};

static WEATHER_HOSTS: HandleRegistry<WeatherEngineHost> = HandleRegistry::new();

/// Creates a `WeatherEngineHandle` (`vn_weather_create`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_weather_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = WEATHER_HOSTS
            .insert(WeatherEngineHost::for_session(session))
            .map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys a `WeatherEngineHandle` (`vn_weather_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_weather_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if WEATHER_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Applies JSON settings to a `WeatherEngineHandle` (`vn_weather_apply_settings`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 JSON slice inside ffi_guard"
)]
pub extern "system" fn vn_weather_apply_settings(
    handle: i64,
    settings_json: *const u8,
    json_len: u32,
) -> i32 {
    ffi_guard(|| {
        let host = WEATHER_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        if json_len == 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` validates pointer bounds and UTF-8.
        let raw = unsafe { read_utf8_slice(settings_json, json_len) }?;
        let next: WeatherHostSettings =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let _ = host.apply_settings(next);
        Ok(())
    })
}

/// Triggers an immediate weather refresh for `manual_city_utf8` (when non-empty) (`vn_weather_refresh`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 city slice pointer and length inside ffi_guard"
)]
pub extern "system" fn vn_weather_refresh(
    handle: i64,
    manual_city_utf8: *const u8,
    city_len: u32,
) -> i32 {
    ffi_guard(|| {
        let host = WEATHER_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_utf8_slice` validates `city_len == 0` or readable UTF-8 slice.
        let city_override = unsafe { read_utf8_slice(manual_city_utf8, city_len) }?;
        if !city_override.is_empty() {
            host.update_manual_city(city_override);
        }
        host.refresh(false)
            .map(|_| ())
            .map_err(|e| map_core_err(&e))
    })
}

/// Serializes the latest cached weather snapshot as UTF-8 JSON (`vn_weather_snapshot`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_weather_snapshot(handle: i64, out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = WEATHER_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let snap = host.snapshot();
        // SAFETY: `write_owned_json` validates non-null and natural alignment on `out_json`.
        unsafe { write_owned_json(out_json, &snap) }
    })
}
