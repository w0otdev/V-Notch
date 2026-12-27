//! C ABI 2.2 coarse handle-based exports for `SelectionReader`.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use super::pods::{
    VnSelectionReaderConfigPod, VnSelectionReplaceRequest, ensure_out_ptr, ensure_out_u8, read_req,
    read_utf8_opt, to_status, write_out, write_out_bool, write_owned_vec,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m11::selection::{SELECTION_READERS, SelectionReaderHandle};

fn acquire_reader(handle: i64) -> Result<std::sync::Arc<SelectionReaderHandle>, VnStatus> {
    SELECTION_READERS
        .acquire(handle)
        .ok_or(VnStatus::InvalidArg)
}

fn config_pod_to_json(pod: VnSelectionReaderConfigPod) -> Result<String, VnStatus> {
    let raw = read_utf8_opt(pod.policy_json_utf8, pod.policy_len, true)?;
    if !raw.trim().is_empty() {
        return Ok(raw.to_owned());
    }
    let auto_watch = (pod.flags & 0b01) != 0;
    let enable_shift = (pod.flags & 0b10) != 0;
    Ok(format!(
        "{{\"automaticWatching\":{auto_watch},\"enableShiftHook\":{enable_shift}}}"
    ))
}

/// Creates a UIAutomation/double-Shift selection reader (`vn_selection_reader_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_selection_reader_create(
    _session: i64,
    cfg: *const VnSelectionReaderConfigPod,
    out_reader: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_reader)?;
        let policy_json = if cfg.is_null() {
            String::new()
        } else {
            config_pod_to_json(read_req(cfg)?)?
        };
        let reader = SelectionReaderHandle::create(&policy_json).map_err(to_status)?;
        let handle = SELECTION_READERS.insert(reader).map_err(to_status)?;
        write_out(out_reader, handle)
    })
}

/// Destroys a selection reader handle (`vn_selection_reader_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_selection_reader_destroy(reader: i64) -> i32 {
    ffi_guard(|| {
        if SELECTION_READERS.remove(reader) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Updates selection reader policy dynamically (`vn_selection_reader_set_options`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_selection_reader_set_options(
    reader: i64,
    cfg: *const VnSelectionReaderConfigPod,
) -> i32 {
    ffi_guard(|| {
        let handle = acquire_reader(reader)?;
        let policy_json = config_pod_to_json(read_req(cfg)?)?;
        handle.set_options(&policy_json).map_err(to_status)
    })
}

/// Requests an asynchronous foreground selection scan (`vn_selection_reader_request_manual`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_selection_reader_request_manual(
    reader: i64,
    out_version: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_version)?;
        let handle = acquire_reader(reader)?;
        let ver = handle.request_manual(0, 0).map_err(to_status)?;
        write_out(out_version, ver)
    })
}

/// Requests replacement of a captured selection (`vn_selection_reader_replace`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_selection_reader_replace(
    reader: i64,
    req: *const VnSelectionReplaceRequest,
    out_replaced: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_replaced)?;
        let handle = acquire_reader(reader)?;
        let pod = read_req(req)?;
        let replacement = read_utf8_opt(pod.replacement_utf8, pod.replacement_len, false)?;
        let sel_id = i64::try_from(pod.selection_id).map_err(|_| VnStatus::InvalidArg)?;
        let replaced = handle
            .request_replace(sel_id, replacement.to_owned())
            .map_err(to_status)?;
        write_out_bool(out_replaced, replaced)
    })
}

/// Drains queued `SelectionEvent` items as a JSON array (`vn_selection_reader_events_drain`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_selection_reader_events_drain(
    reader: i64,
    max_events: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json_utf8)?;
        let handle = acquire_reader(reader)?;
        let cap = usize::try_from(max_events).unwrap_or(128);
        let bytes = handle.drain_events_json(cap).map_err(to_status)?;
        write_owned_vec(out_json_utf8, bytes)
    })
}
