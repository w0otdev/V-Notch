//! ABI 2.2 coarse-grained `NotificationMonitorHandle` exports.

use serde::Deserialize;
use vnotch_core::notify::{BannerMetricsInput, NotificationEvalInput, extract_initials};

use super::pods::{
    VnNotifyActivateRequest, map_core_err, read_aligned_pod, read_utf8_slice, write_aligned_pod,
    write_owned_json, write_owned_string, write_u8_flag,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{NotificationMonitorHost, read_aumid_logo_bytes, resolve_app_icon_source};

static NOTIFY_HOSTS: HandleRegistry<NotificationMonitorHost> = HandleRegistry::new();

/// Invokes the default action for the displayed Windows notification, identified by ID, source and time.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "ABI entry validates the counted UTF-8 input and output pointer before dispatch"
)]
pub extern "system" fn vn_notify_activate_notification(
    id: u32,
    creation_unix_ms: i64,
    req: *const VnNotifyActivateRequest,
    out_activated: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_activated.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: The caller keeps the request and its counted UTF-8 slice alive through dispatch.
        let request = unsafe { read_aligned_pod(req) }?;
        // SAFETY: The request contains the pinned application ID and its byte count.
        let source = unsafe { read_utf8_slice(request.app_id_utf8, request.id_len) }?;
        let activated =
            crate::sys::m05::toast_activation::activate_notification(id, creation_unix_ms, source);
        // SAFETY: The caller supplies writable storage and we checked it before invoking the action.
        unsafe { write_u8_flag(out_activated, activated) }
    })
}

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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_notify_set_enabled(handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = NOTIFY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.set_enabled(enabled != 0);
        Ok(())
    })
}

/// Attempts to focus a visible window matching the notification source app (`vn_notify_activate_app`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Extracts fallback avatar initials from `(title, app_name)` (`vn_notify_extract_initials`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request pointer alignment and output VnOwnedBytes alignment inside ffi_guard"
)]
pub extern "system" fn vn_notify_extract_initials(
    req: *const VnNotifyActivateRequest,
    out_initials_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let r = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` validates byte bounds and UTF-8.
        let title = unsafe { read_utf8_slice(r.app_id_utf8, r.id_len) }?;
        // SAFETY: `read_utf8_slice` validates byte bounds and UTF-8.
        let app_name = unsafe { read_utf8_slice(r.app_name_utf8, r.name_len) }?;
        let initials = extract_initials(title, app_name);
        // SAFETY: `write_owned_string` validates non-null and natural alignment.
        unsafe { write_owned_string(out_initials_utf8, initials) }
    })
}

/// Resolves an application icon file path if directly available (`vn_notify_resolve_app_icon_source`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request pointer alignment and output VnOwnedBytes alignment inside ffi_guard"
)]
pub extern "system" fn vn_notify_resolve_app_icon_source(
    req: *const VnNotifyActivateRequest,
    out_path_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let r = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` validates byte bounds and UTF-8.
        let app_id = unsafe { read_utf8_slice(r.app_id_utf8, r.id_len) }?;
        // SAFETY: `read_utf8_slice` validates byte bounds and UTF-8.
        let app_name = unsafe { read_utf8_slice(r.app_name_utf8, r.name_len) }?;
        let res = resolve_app_icon_source(app_id, app_name, "");
        let path = if res.mode == 1 {
            res.value
        } else {
            String::new()
        };
        // SAFETY: `write_owned_string` validates non-null and natural alignment.
        unsafe { write_owned_string(out_path_utf8, path) }
    })
}

/// Loads packaged application logo bytes (`64x64` PNG) for an AUMID (`vn_notify_load_aumid_logo`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 input slice and output VnOwnedBytes alignment inside ffi_guard"
)]
pub extern "system" fn vn_notify_load_aumid_logo(
    aumid_utf8: *const u8,
    aumid_len: u32,
    out_logo_bytes: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_logo_bytes.is_null() || !out_logo_bytes.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` validates `aumid_len == 0` or readable UTF-8 slice.
        let aumid = unsafe { read_utf8_slice(aumid_utf8, aumid_len) }?;
        let bytes = read_aumid_logo_bytes(aumid);
        let owned = VnOwnedBytes::from_vec(bytes).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_logo_bytes` was verified non-null and aligned above.
        unsafe { write_aligned_pod(out_logo_bytes, owned) }
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvalNotifyJsonRequest {
    notification_id: u32,
    creation_unix_ms: i64,
    now_unix_ms: i64,
    app_id: String,
    app_name: String,
    title: String,
    body: String,
}

/// Controls dedup ring state (`op == 0`: reset, `op == 1`: `seed_existing_id`) (`vn_notify_control`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_notify_control(
    handle: i64,
    op: u32,
    notification_id: u32,
    creation_unix_ms: i64,
) -> i32 {
    ffi_guard(|| {
        let host = NOTIFY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        match op {
            0 => host.reset_state(),
            1 => host.seed_existing_id(notification_id, creation_unix_ms),
            _ => return Err(VnStatus::InvalidArg),
        }
        Ok(())
    })
}

/// Evaluates and formats a notification payload via `NotificationMonitorHost` (`vn_notify_evaluate_and_format_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 JSON input and VnOwnedBytes output alignment inside ffi_guard"
)]
pub extern "system" fn vn_notify_evaluate_and_format_v2(
    handle: i64,
    req_json: *const u8,
    req_len: u32,
    out_res_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_res_json.is_null() || !out_res_json.is_aligned() || req_len == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let host = NOTIFY_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_utf8_slice` validates pointer and UTF-8.
        let raw = unsafe { read_utf8_slice(req_json, req_len) }?;
        let parsed: EvalNotifyJsonRequest =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let res = host.evaluate_and_format(NotificationEvalInput {
            notification_id: parsed.notification_id,
            creation_unix_ms: parsed.creation_unix_ms,
            now_unix_ms: parsed.now_unix_ms,
            app_id: &parsed.app_id,
            app_name: &parsed.app_name,
            title: &parsed.title,
            body: &parsed.body,
        });
        // SAFETY: `write_owned_json` validates non-null and alignment on `out_res_json`.
        unsafe { write_owned_json(out_res_json, &res) }
    })
}
