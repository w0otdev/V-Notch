//! C ABI 2.2 coarse handle-based exports for Spotlight event sessions and search engine.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use std::sync::Arc;

use vnotch_core::VnCoreError;
use vnotch_core::spotlight::{
    LayoutMargins, calculate_entrance_size, extract_fallback_len, is_apps_folder_target,
    is_target_string_safe, resolve_measure_width, should_use_fallback,
};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::ImmortalRegistry;
use crate::sys::m09::engine::SpotlightSearchEngine;
use crate::sys::m09::events::{
    acquire_spotlight_event_session, create_spotlight_event_session,
    destroy_spotlight_event_session, resolve_spotlight_event_queue,
};

use super::pods::{
    VnSpotlightEntranceSizeOut, VnSpotlightEntranceSizeReq, VnSpotlightExecuteReq,
    VnSpotlightFallbackReq, VnSpotlightPrefsCmdReq, VnSpotlightQueryReq, VnSpotlightUsageCmdReq,
    ensure_out_ptr, read_req, read_utf8_slice, to_status, write_out, write_out_bool,
};

static SPOTLIGHT_ENGINES: ImmortalRegistry<Arc<SpotlightSearchEngine>> = ImmortalRegistry::new();

/// Creates a bounded `4096`-slot Spotlight event queue bound to `target_hwnd` (`0` disables `PostMessageW`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_event_session_create(
    target_hwnd: isize,
    out_session: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_session)?;
        let handle = create_spotlight_event_session(target_hwnd).map_err(to_status)?;
        write_out(out_session, handle)
    })
}

/// Drains up to `max_items` queued Spotlight events serialized as a UTF-8 JSON array.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_event_session_poll(
    session: i64,
    max_items: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json)?;
        let queue = acquire_spotlight_event_session(session).ok_or(VnStatus::InvalidArg)?;
        let limit = usize::try_from(max_items.clamp(1, 512)).unwrap_or(64);
        let mut drained = Vec::with_capacity(limit.min(32));
        let _ = queue.drain_into(&mut drained, limit);
        let json = serde_json::to_string(&drained)
            .map_err(|e| to_status(VnCoreError::Failure(format!("event serialize failed: {e}"))))?;
        let owned = VnOwnedBytes::from_string(json).map_err(to_status)?;
        write_out(out_json, owned)
    })
}

/// Destroys a Spotlight event session handle.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_event_session_destroy(session: i64) -> i32 {
    ffi_guard(|| {
        if destroy_spotlight_event_session(session) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Creates a persistent [`SpotlightSearchEngine`] handle registered in [`ImmortalRegistry`].
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_create(
    session: i64,
    prefs_json_utf8: *const u8,
    prefs_len: u32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        let prefs_json = read_utf8_slice(prefs_json_utf8, prefs_len, true)?;
        let queue = resolve_spotlight_event_queue(session);
        let engine = Arc::new(SpotlightSearchEngine::new(queue, prefs_json).map_err(to_status)?);
        let handle = SPOTLIGHT_ENGINES.insert(engine).map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Destroys a [`SpotlightSearchEngine`] handle (releasing and joining its IPC receiver thread cleanly).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if SPOTLIGHT_ENGINES.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Warms up the engine's Start Menu and `shell:AppsFolder` application index.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_warmup(handle: i64) -> i32 {
    ffi_guard(|| {
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        engine.warmup();
        Ok(())
    })
}

/// Updates locale number format, excluded roots, and preferences from UTF-8 JSON.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_update_prefs(
    handle: i64,
    prefs_json_utf8: *const u8,
    prefs_len: u32,
) -> i32 {
    ffi_guard(|| {
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let prefs_json = read_utf8_slice(prefs_json_utf8, prefs_len, false)?;
        engine.update_prefs(prefs_json).map_err(to_status)
    })
}

/// Executes a preferences command (`0..=5`) returning JSON snapshot in `out_resp_json`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_prefs_command(
    handle: i64,
    req: *const VnSpotlightPrefsCmdReq,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_resp_json)?;
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let cmd = read_req(req)?;
        let payload = read_utf8_slice(cmd.payload_json_utf8, cmd.payload_len, true)?;
        let resp = engine.prefs_command(cmd.op, payload).map_err(to_status)?;
        let owned = VnOwnedBytes::from_string(resp).map_err(to_status)?;
        write_out(out_resp_json, owned)
    })
}

/// Executes a usage command (`0..=3`) returning JSON stats in `out_resp_json`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_usage_command(
    handle: i64,
    req: *const VnSpotlightUsageCmdReq,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_resp_json)?;
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let cmd = read_req(req)?;
        let resp = engine
            .usage_command(cmd.op, cmd.enabled != 0)
            .map_err(to_status)?;
        let owned = VnOwnedBytes::from_string(resp).map_err(to_status)?;
        write_out(out_resp_json, owned)
    })
}

/// Submits a search query using `LatestQuery` single-flight generation cancellation.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_submit_query(
    handle: i64,
    req: *const VnSpotlightQueryReq,
    out_generation: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_generation)?;
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let cmd = read_req(req)?;
        let query = read_utf8_slice(cmd.query_utf8, cmd.query_len, true)?;
        let query_gen = engine.submit_query(query, cmd.limit).map_err(to_status)?;
        write_out(out_generation, query_gen)
    })
}

/// Cancels any active query on `handle`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_cancel_query(handle: i64) -> i32 {
    ffi_guard(|| {
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        engine.cancel_query();
        Ok(())
    })
}

/// Cancels the supplied generation without affecting a newer query.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_cancel_query_generation(
    handle: i64,
    generation: u64,
) -> i32 {
    ffi_guard(|| {
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        engine.cancel_query_generation(generation);
        Ok(())
    })
}

/// Records an item launch event from UTF-8 JSON into the engine usage store.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_record_launch(
    handle: i64,
    launch_json_utf8: *const u8,
    json_len: u32,
) -> i32 {
    ffi_guard(|| {
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let json = read_utf8_slice(launch_json_utf8, json_len, false)?;
        engine.record_launch(json).map_err(to_status)
    })
}

/// Executes or reveals a Spotlight target string and writes its `SystemActionKind` code.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_execute_target(
    handle: i64,
    req: *const VnSpotlightExecuteReq,
    out_action_code: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_action_code)?;
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let cmd = read_req(req)?;
        let target = read_utf8_slice(cmd.target_utf8, cmd.target_len, false)?;
        let code = engine
            .execute_target_path(target, cmd.reveal_in_explorer != 0)
            .map_err(to_status)?;
        write_out(out_action_code, code)
    })
}

/// Reports whether Windows Search and Everything backends are currently available.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_engine_status(
    handle: i64,
    out_wsearch_available: *mut u8,
    out_everything_available: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_wsearch_available)?;
        ensure_out_ptr(out_everything_available)?;
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let (ws, ev) = engine.availability_status();
        write_out_bool(out_wsearch_available, ws)?;
        write_out_bool(out_everything_available, ev)
    })
}

/// Resolves Spotlight panel measure width (`vn_spotlight_layout_resolve_measure_width_v2`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_layout_resolve_measure_width_v2(
    actual_width: f64,
    configured_width: f64,
    out_width: *mut f64,
) -> i32 {
    ffi_guard(|| {
        write_out(
            out_width,
            resolve_measure_width(actual_width, configured_width),
        )
    })
}

/// Calculates Spotlight entrance size (`vn_spotlight_layout_calculate_entrance_size_v2`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_layout_calculate_entrance_size_v2(
    req: *const VnSpotlightEntranceSizeReq,
    out_size: *mut VnSpotlightEntranceSizeOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_size)?;
        let r = read_req(req)?;
        let margins = LayoutMargins {
            left: r.margin_left,
            top: r.margin_top,
            right: r.margin_right,
            bottom: r.margin_bottom,
        };
        let (width, height) =
            calculate_entrance_size(r.measure_width, r.desired_height, r.actual_height, margins);
        write_out(out_size, VnSpotlightEntranceSizeOut { width, height })
    })
}

/// Extracts fallback label UTF-8 byte prefix length (`vn_spotlight_system_catalog_extract_fallback_len_v2`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_system_catalog_extract_fallback_len_v2(
    keywords_utf8: *const u8,
    keywords_len: u32,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_len)?;
        let kw = read_utf8_slice(keywords_utf8, keywords_len, true)?;
        let len = u32::try_from(extract_fallback_len(kw)).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_len, len)
    })
}

/// Determines whether localized string matches its fallback key (`vn_spotlight_system_catalog_should_use_fallback_v2`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_system_catalog_should_use_fallback_v2(
    req: *const VnSpotlightFallbackReq,
    out_use_fallback: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_use_fallback)?;
        let r = read_req(req)?;
        let text = read_utf8_slice(r.text_utf8, r.text_len, true)?;
        let key = read_utf8_slice(r.key_utf8, r.key_len, true)?;
        write_out_bool(out_use_fallback, should_use_fallback(text, key))
    })
}

/// Validates Spotlight target string safety (`vn_spotlight_launcher_is_target_string_safe_v2`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_launcher_is_target_string_safe_v2(
    target_utf8: *const u8,
    target_len: u32,
    out_safe: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_safe)?;
        let target = read_utf8_slice(target_utf8, target_len, true)?;
        write_out_bool(out_safe, is_target_string_safe(target))
    })
}

/// Checks for `shell:AppsFolder\` prefix (`vn_spotlight_launcher_is_apps_folder_target_v2`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_launcher_is_apps_folder_target_v2(
    target_utf8: *const u8,
    target_len: u32,
    out_is_apps_folder: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_apps_folder)?;
        let target = read_utf8_slice(target_utf8, target_len, true)?;
        write_out_bool(out_is_apps_folder, is_apps_folder_target(target))
    })
}
