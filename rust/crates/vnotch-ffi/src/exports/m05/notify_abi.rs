//! ABI 2.2 coarse-grained `NotificationMonitorHandle` exports.

use serde::Deserialize;
use vnotch_core::notify::BannerMetricsInput;

use super::pods::{
    VnNotifyActivateRequest, map_core_err, read_aligned_pod, read_utf8_slice, write_aligned_pod,
    write_owned_json, write_u8_flag,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::NotificationMonitorHost;

static NOTIFY_HOSTS: HandleRegistry<NotificationMonitorHost> = HandleRegistry::new();

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BannerMetricsJsonRequest {
    collapsed_width: f64,
    collapsed_height: f64,
    expanded_width: f64,
    corner_radius_collapsed: f64,
    corner_radius_expanded: f64,
    is_dynamic_island: bool,
    reduce_motion: bool,
    configured_duration_ms: i32,
    title_len: i32,
    body_len: i32,
    has_newline_in_body: bool,
}

/// Creates a `NotificationMonitorHandle` (`vn_notify_create`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_notify_create(session: i64, enabled: u8, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = NotificationMonitorHost::for_session(session);
        host.set_enabled(enabled != 0);
        let handle = NOTIFY_HOSTS.insert(host).map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys a `NotificationMonitorHandle` (`vn_notify_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_notify_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if NOTIFY_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Enables or pauses WinRT notification ingestion (`vn_notify_set_enabled`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_notify_set_enabled(handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = NOTIFY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.set_enabled(enabled != 0);
        Ok(())
    })
}

/// Attempts to focus a visible window matching the notification source app (`vn_notify_activate_app`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request pointer alignment and output byte pointer inside ffi_guard"
)]
pub extern "system" fn vn_notify_activate_app(
    handle: i64,
    req: *const VnNotifyActivateRequest,
    out_activated: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_activated.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = NOTIFY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let r = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` validates byte bounds and UTF-8.
        let app_id = unsafe { read_utf8_slice(r.app_id_utf8, r.id_len) }?;
        // SAFETY: `read_utf8_slice` validates byte bounds and UTF-8.
        let app_name = unsafe { read_utf8_slice(r.app_name_utf8, r.name_len) }?;
        let activated = host.try_activate_app(app_id, app_name);
        // SAFETY: `write_u8_flag` validates non-null `out_activated`.
        unsafe { write_u8_flag(out_activated, activated) }
    })
}

/// Computes notification banner metrics from UTF-8 JSON (`vn_notify_compute_banner_metrics`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 input slice and output VnOwnedBytes alignment inside ffi_guard"
)]
pub extern "system" fn vn_notify_compute_banner_metrics(
    req_json: *const u8,
    req_len: u32,
    out_metrics_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_metrics_json.is_null() || !out_metrics_json.is_aligned() || req_len == 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` validates non-null pointer and UTF-8.
        let raw = unsafe { read_utf8_slice(req_json, req_len) }?;
        let parsed: BannerMetricsJsonRequest =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let metrics = NotificationMonitorHost::compute_banner_metrics(BannerMetricsInput {
            collapsed_width: parsed.collapsed_width,
            collapsed_height: parsed.collapsed_height,
            expanded_width: parsed.expanded_width,
            corner_radius_collapsed: parsed.corner_radius_collapsed,
            corner_radius_expanded: parsed.corner_radius_expanded,
            is_dynamic_island: parsed.is_dynamic_island,
            reduce_motion: parsed.reduce_motion,
            configured_duration_ms: parsed.configured_duration_ms,
            title_len: parsed.title_len,
            body_len: parsed.body_len,
            has_newline_in_body: parsed.has_newline_in_body,
        });
        // SAFETY: `write_owned_json` validates non-null and natural alignment.
        unsafe { write_owned_json(out_metrics_json, &metrics) }
    })
}
