//! C ABI 2.2 coarse handle-based exports for Spotlight event sessions and search engine.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use std::sync::Arc;

use vnotch_core::VnCoreError;

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::ImmortalRegistry;
use crate::sys::m09::engine::SpotlightSearchEngine;
use crate::sys::m09::events::{
    acquire_spotlight_event_session, create_spotlight_event_session,
    destroy_spotlight_event_session, resolve_spotlight_event_queue,
};

use super::pods::{
    VnSpotlightExecuteReq, VnSpotlightPrefsCmdReq, VnSpotlightQueryReq, VnSpotlightUsageCmdReq,
    ensure_out_ptr, read_req, read_utf8_slice, to_status, write_out, write_out_bool,
};

static SPOTLIGHT_ENGINES: ImmortalRegistry<Arc<SpotlightSearchEngine>> = ImmortalRegistry::new();

/// Creates a bounded `4096`-slot Spotlight event queue bound to `target_hwnd` (`0` disables `PostMessageW`).
#[cfg(feature = "ffi-exports")]
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_engine_cancel_query(handle: i64) -> i32 {
    ffi_guard(|| {
        let engine = SPOTLIGHT_ENGINES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        engine.cancel_query();
        Ok(())
    })
}

/// Records an item launch event from UTF-8 JSON into the engine usage store.
#[cfg(feature = "ffi-exports")]
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
