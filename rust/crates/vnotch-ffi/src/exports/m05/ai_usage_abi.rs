//! ABI 2.2 coarse-grained `AiUsageMonitorHandle` exports.

use super::pods::{map_core_err, read_utf8_slice, write_aligned_pod, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{AiUsageMonitorHost, AiUsageMonitorSettings, send_ai_quota_preview};

static AI_USAGE_HOSTS: HandleRegistry<AiUsageMonitorHost> = HandleRegistry::new();

/// Creates an `AiUsageMonitorHandle` (`vn_ai_usage_create`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = AI_USAGE_HOSTS
            .insert(AiUsageMonitorHost::for_session(session))
            .map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys an `AiUsageMonitorHandle` (`vn_ai_usage_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_ai_usage_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if AI_USAGE_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Applies JSON settings to an `AiUsageMonitorHandle` (`vn_ai_usage_apply_settings`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 JSON buffer pointer and length inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_apply_settings(
    handle: i64,
    settings_json: *const u8,
    json_len: u32,
) -> i32 {
    ffi_guard(|| {
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        if json_len == 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` checks nullness and UTF-8 validity.
        let raw = unsafe { read_utf8_slice(settings_json, json_len) }?;
        let settings: AiUsageMonitorSettings =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        host.apply_settings(settings);
        Ok(())
    })
}

/// Refreshes enabled AI usage monitors (`vn_ai_usage_refresh`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_ai_usage_refresh(handle: i64, force_codex: u8) -> i32 {
    ffi_guard(|| {
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.refresh(force_codex != 0)
            .map(|_| ())
            .map_err(|e| map_core_err(&e))
    })
}

/// Serializes combined AI usage snapshot + triggered quota alerts as UTF-8 JSON (`vn_ai_usage_snapshot`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_snapshot(handle: i64, out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let snap = host.snapshot();
        // SAFETY: `write_owned_json` validates non-null and natural alignment on `out_json`.
        unsafe { write_owned_json(out_json, &snap) }
    })
}

/// Executes a Claude bridge lifecycle operation (`0=inspect, 1=install, 2=remove, 3=sample`) (`vn_ai_usage_claude_bridge_op`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_claude_bridge_op(
    handle: i64,
    op: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let result = host.claude_bridge_op(op).map_err(|e| map_core_err(&e))?;
        // SAFETY: `write_owned_json` validates non-null and alignment on `out_json`.
        unsafe { write_owned_json(out_json, &result) }
    })
}

/// Dispatches an AI quota alert preview message (`vn_ai_usage_preview_send`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 provider slice pointer and length inside ffi_guard"
)]
pub extern "system" fn vn_ai_usage_preview_send(
    handle: i64,
    threshold_pct: u32,
    provider_utf8: *const u8,
    provider_len: u32,
) -> i32 {
    ffi_guard(|| {
        let _host = AI_USAGE_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_utf8_slice` validates pointer bounds and UTF-8.
        let provider = unsafe { read_utf8_slice(provider_utf8, provider_len) }?;
        let provider_id = if provider.eq_ignore_ascii_case("codex") {
            0
        } else if provider.eq_ignore_ascii_case("claude") {
            1
        } else {
            return Err(VnStatus::InvalidArg);
        };
        if !matches!(threshold_pct, 20 | 50 | 75 | 90 | 95) {
            return Err(VnStatus::InvalidArg);
        }
        let threshold_i32 = i32::try_from(threshold_pct).map_err(|_| VnStatus::InvalidArg)?;
        if send_ai_quota_preview(provider_id, threshold_i32) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}
