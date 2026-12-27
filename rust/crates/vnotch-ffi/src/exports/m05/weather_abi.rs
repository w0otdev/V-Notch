//! ABI 2.2 coarse-grained `WeatherEngineHandle` exports.

use vnotch_core::power::{
    WeatherActiveFlags, WeatherSettingsInput, clean_city, decide_weather_settings_change,
    describe_weather_code, weather_can_refresh, weather_icon, weather_localization_key,
};

use super::pods::{
    VnWeatherModuleDecisionPod, VnWeatherModuleRequest, map_core_err, read_aligned_pod,
    read_utf8_slice, write_aligned_pod, write_owned_json, write_owned_string,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{WeatherEngineHost, WeatherHostSettings};

static WEATHER_HOSTS: HandleRegistry<WeatherEngineHost> = HandleRegistry::new();

/// Creates a `WeatherEngineHandle` (`vn_weather_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Formats a WMO code as a description (0), localization key (1), or night/day symbol (2/3).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_utf8` nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_weather_format_code(
    code: i32,
    kind: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let text = match kind {
            0 => describe_weather_code(code),
            1 => weather_localization_key(code),
            2 | 3 => weather_icon(code, kind == 3),
            _ => return Err(VnStatus::InvalidArg),
        };
        // SAFETY: `write_owned_string` validates non-null and alignment.
        unsafe { write_owned_string(out_utf8, text.to_owned()) }
    })
}

/// Strips control chars and trims surrounding whitespace from a city name (`vn_weather_clean_city_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 input slice and output VnOwnedBytes alignment inside ffi_guard"
)]
pub extern "system" fn vn_weather_clean_city_v2(
    city_utf8: *const u8,
    city_len: u32,
    out_city_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_utf8_slice` validates `city_len == 0` or readable UTF-8 slice.
        let raw = unsafe { read_utf8_slice(city_utf8, city_len) }?;
        let cleaned = clean_city(raw).unwrap_or_default();
        // SAFETY: `write_owned_string` validates non-null and alignment.
        unsafe { write_owned_string(out_city_utf8, cleaned) }
    })
}

const WEATHER_FLAG_ENABLE: u8 = 1 << 0;
const WEATHER_FLAG_LOCAL_ONLY: u8 = 1 << 1;
const WEATHER_FLAG_ALLOW_ONLINE: u8 = 1 << 2;

const fn decode_weather_flags(bits: u8) -> WeatherActiveFlags {
    WeatherActiveFlags {
        enable_weather: (bits & WEATHER_FLAG_ENABLE) != 0,
        local_only: (bits & WEATHER_FLAG_LOCAL_ONLY) != 0,
        allow_online: (bits & WEATHER_FLAG_ALLOW_ONLINE) != 0,
    }
}

/// Evaluates weather module refresh permission and settings-change action (`vn_weather_evaluate_module_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned request/output POD pointers and UTF-8 city slices inside ffi_guard"
)]
pub extern "system" fn vn_weather_evaluate_module_v2(
    req: *const VnWeatherModuleRequest,
    out_decision: *mut VnWeatherModuleDecisionPod,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment on `req`.
        let r = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` checks length and UTF-8 validity.
        let prev_city = unsafe { read_utf8_slice(r.prev_city_utf8, r.prev_city_len) }?;
        // SAFETY: `read_utf8_slice` checks length and UTF-8 validity.
        let new_city = unsafe { read_utf8_slice(r.new_city_utf8, r.new_city_len) }?;

        let prev = decode_weather_flags(r.prev_flags);
        let cur = decode_weather_flags(r.cur_flags);
        let input = WeatherSettingsInput {
            previous: prev,
            current: cur,
            is_running: r.is_running != 0,
            is_fetching: r.is_fetching != 0,
        };
        let (action, should_clear) = decide_weather_settings_change(input, prev_city, new_city);
        let can_refresh = weather_can_refresh(cur, r.is_fetching != 0);
        let pod = VnWeatherModuleDecisionPod {
            action: action as i32,
            should_clear: u8::from(should_clear),
            can_refresh: u8::from(can_refresh),
            pad0: 0,
        };
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment on `out_decision`.
        unsafe { write_aligned_pod(out_decision, pod) }
    })
}
