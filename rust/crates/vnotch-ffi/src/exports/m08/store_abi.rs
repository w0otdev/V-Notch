//! ABI 2.2 coarse-grained `extern "system"` FFI exports for M08 Clipboard.

use std::path::PathBuf;
use std::ptr;
use std::slice;

use serde::Deserialize;
use vnotch_core::clipboard::classifier::{
    DropPayloadEvalInput, eval_drop_category_entries, eval_drop_category_payload, try_parse_color,
};
use vnotch_core::clipboard::model::{
    ClipboardCapture, ClipboardKind, ClipboardPolicy, ClipboardUnlockStatus, EntryId,
};
use vnotch_core::clipboard::presentation::{
    CardPresentationInput, compute_age_bucket, compute_presentation_from_fields,
};
use vnotch_core::clipboard::selection::{
    LassoRangeInput, SelectActionInput, clamp_include_range, compute_lasso_range,
    compute_scroll_speed, filter_ordered_indices, merge_optimistic_order, resolve_select_action,
};
use vnotch_core::clipboard::store::SearchPageRequest;
use vnotch_core::clipboard::tray_ui::{
    CategoryGapInput, CategoryGhostInput, ColorSectorInput, ScrollStepInput, category_drop_speed,
    category_overscroll, compute_category_gap_x, compute_category_preview_shift,
    compute_color_sector, compute_reconcile_diff, eval_category_ghost, match_tray_icon_extension,
    match_tray_icon_source, resolve_category_move, step_cards_frame, step_category_frame,
    tray_icon_for_clipboard_kind,
};

use super::pods::{
    VnClipboardCategoryReorderReq, VnClipboardCategoryReorderResp, VnClipboardContentReq,
    VnClipboardDropEvalReq, VnClipboardDropResolveReq, VnClipboardExportReq, VnClipboardOpenReq,
    VnClipboardPolicyPod, VnClipboardScrollReq, VnClipboardScrollResp, VnClipboardSearchReq,
    VnClipboardSelectionReq, VnClipboardSelectionResp, VnClipboardTrayReq, VnClipboardTrayResp,
    VnClipboardUnlockReq, VnClipboardUnlockResp, VnClipboardUpdateReq, VnTrayColorSectorOut,
    VnTrayColorSectorReq, VnTraySourceMatchReq,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m08::store_host::{AbiUpdateRequest, ClipboardStoreHost, DropResolveInput};

static STORE_HANDLES: HandleRegistry<ClipboardStoreHost> = HandleRegistry::new();

fn read_aligned_pod<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller passed a non-null, properly aligned pointer to a `Copy` `#[repr(C)]` POD struct.
    Ok(unsafe { ptr::read(ptr) })
}

pub(super) fn write_aligned_pod<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller passed a non-null, properly aligned writable output pointer for `T`.
    unsafe { ptr::write(ptr, value) };
    Ok(())
}

fn borrow_bytes<'a>(ptr: *const u8, len: u32) -> Result<&'a [u8], VnStatus> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller passed non-null `ptr` valid for `len` readable bytes during this FFI call.
    Ok(unsafe { slice::from_raw_parts(ptr, len as usize) })
}

pub(super) fn borrow_utf8<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    let bytes = borrow_bytes(ptr, len)?;
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

fn borrow_opt_utf8<'a>(ptr: *const u8, len: u32) -> Result<Option<&'a str>, VnStatus> {
    if ptr.is_null() && len == 0 {
        return Ok(None);
    }
    borrow_utf8(ptr, len).map(Some)
}

fn borrow_ids(ptr: *const u8, count: u32) -> Result<Vec<EntryId>, VnStatus> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let byte_len = (count as usize)
        .checked_mul(16)
        .ok_or(VnStatus::LimitExceeded)?;
    // SAFETY: `ptr` points to `count` packed 16-byte UUID entries (`count * 16` bytes).
    let bytes = unsafe { slice::from_raw_parts(ptr, byte_len) };
    let (chunks, _) = bytes.as_chunks::<16>();
    Ok(chunks.iter().copied().map(EntryId).collect())
}

pub(super) fn write_owned(out: *mut VnOwnedBytes, bytes: Vec<u8>) -> Result<(), VnStatus> {
    if out.is_null() || !out.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let owned = VnOwnedBytes::from_vec(bytes).map_err(|e| VnStatus::from(&e))?;
    // SAFETY: `out` is non-null and aligned for `VnOwnedBytes`.
    unsafe { ptr::write(out, owned) };
    Ok(())
}

/// Opens a persistent clipboard store handle (`vn_clipboard_store_open`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness, alignment, and UTF-8 inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_open(
    session_handle: i64,
    req: *const VnClipboardOpenReq,
    out_store_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_store_handle, 0)?;
        let pod = read_aligned_pod(req)?;
        let root = borrow_utf8(pod.root_utf8, pod.root_len)?;
        if root.is_empty() || root.contains('\0') {
            return Err(VnStatus::InvalidArg);
        }
        let allow_network = pod.policy.allow_network_artwork != 0;
        let policy = ClipboardPolicy::from(pod.policy);
        let hwnd = isize::try_from(session_handle).unwrap_or(0);
        let host = ClipboardStoreHost::open(PathBuf::from(root), policy, allow_network, hwnd)
            .map_err(|e| VnStatus::from(&e))?;
        let handle = STORE_HANDLES.insert(host).map_err(|e| VnStatus::from(&e))?;
        write_aligned_pod(out_store_handle, handle)
    })
}

/// Closes and drains a clipboard store handle (`vn_clipboard_store_close`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_clipboard_store_close(store_handle: i64) -> i32 {
    ffi_guard(|| {
        if !STORE_HANDLES.remove(store_handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Updates runtime clipboard policy knobs (`vn_clipboard_store_set_policy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer and alignment inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_set_policy(
    store_handle: i64,
    policy: *const VnClipboardPolicyPod,
) -> i32 {
    ffi_guard(|| {
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let pod = read_aligned_pod(policy)?;
        host.set_policy(ClipboardPolicy::from(pod))
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Postcard request payload for `vn_clipboard_store_capture` carrying approval state.
#[derive(Deserialize)]
pub struct AbiCaptureRequest {
    /// Captured clipboard payload.
    pub capture: ClipboardCapture,
    /// Explicit caller approval for large imports exceeding `approval_threshold_bytes`.
    pub approved: bool,
}

/// Captures a clipboard item and returns postcard-encoded `ClipboardImportResult` (`vn_clipboard_store_capture`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointers, lengths, and output alignment inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_capture(
    store_handle: i64,
    req_postcard: *const u8,
    req_len: u32,
    out_resp_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_resp_postcard, VnOwnedBytes::empty())?;
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let raw = borrow_bytes(req_postcard, req_len)?;
        let (capture, approved) = if let Ok(req) = postcard::from_bytes::<AbiCaptureRequest>(raw) {
            (req.capture, req.approved)
        } else {
            let cap: ClipboardCapture =
                postcard::from_bytes(raw).map_err(|_| VnStatus::InvalidArg)?;
            (cap, false)
        };
        let res = host
            .capture(capture, approved)
            .map_err(|e| VnStatus::from(&e))?;
        let encoded = postcard::to_allocvec(&res).map_err(|_| VnStatus::Fail)?;
        write_owned(out_resp_postcard, encoded)
    })
}

/// Searches the clipboard store with generation preemption (`vn_clipboard_store_search`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointers, alignment, and UTF-8 inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_search(
    store_handle: i64,
    req: *const VnClipboardSearchReq,
    out_query_id: *mut u64,
    out_page_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_query_id, 0)?;
        write_aligned_pod(out_page_postcard, VnOwnedBytes::empty())?;
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let pod = read_aligned_pod(req)?;
        let query = borrow_utf8(pod.query_utf8, pod.query_len)?.to_owned();
        let category = borrow_utf8(pod.category_utf8, pod.category_len)?.to_owned();
        let VnClipboardSearchReq { _pad1: flags, .. } = pod;
        let page_req = SearchPageRequest {
            category,
            query,
            offset: pod.offset,
            limit: pod.count,
            now_ticks: pod.now_utc_ticks,
            include_archived: flags & 1 != 0,
        };
        let (qid, page) = host.search(&page_req).map_err(|e| VnStatus::from(&e))?;
        let encoded = postcard::to_allocvec(&page).map_err(|_| VnStatus::Fail)?;
        write_aligned_pod(out_query_id, qid)?;
        write_owned(out_page_postcard, encoded)
    })
}

/// Hydrates full content or preview pixels for an entry (`vn_clipboard_store_get_content`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointers and alignment inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_get_content(
    store_handle: i64,
    req: *const VnClipboardContentReq,
    out_content_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_content_postcard, VnOwnedBytes::empty())?;
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let pod = read_aligned_pod(req)?;
        let bytes = host
            .read_content_abi(
                EntryId(pod.id_uuid16),
                pod.flags,
                (pod.target_width, pod.target_height),
            )
            .map_err(|e| VnStatus::from(&e))?;
        write_owned(out_content_postcard, bytes)
    })
}

/// Unlocks or configures the personal clipboard vault (`vn_clipboard_store_unlock`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointers, alignment, and UTF-8 PIN inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_unlock(
    store_handle: i64,
    req: *const VnClipboardUnlockReq,
    out_resp: *mut VnClipboardUnlockResp,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_resp, VnClipboardUnlockResp::default())?;
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let pod = read_aligned_pod(req)?;
        let pin = borrow_utf8(pod.pin_utf8, pod.pin_len)?;
        let res = host
            .unlock(pin, pod.create_if_missing != 0)
            .map_err(|e| VnStatus::from(&e))?;
        let status_code = match res.status {
            ClipboardUnlockStatus::InvalidPin => 0,
            ClipboardUnlockStatus::Success => 1,
            ClipboardUnlockStatus::RateLimited => 2,
        };
        write_aligned_pod(
            out_resp,
            VnClipboardUnlockResp {
                unlock_status: status_code,
                _pad: 0,
                retry_after_utc_ticks: res.retry_after_utc.0,
            },
        )
    })
}

/// Locks or resets the personal clipboard vault (`vn_clipboard_store_lock`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_clipboard_store_lock(store_handle: i64, reset_vault: u8) -> i32 {
    ffi_guard(|| {
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        host.lock(reset_vault != 0).map_err(|e| VnStatus::from(&e))
    })
}

/// Materializes, releases, or retains export staging paths (`vn_clipboard_store_export`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointers, alignment, and postcard buffers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_export(
    store_handle: i64,
    req: *const VnClipboardExportReq,
    out_paths_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_paths_postcard, VnOwnedBytes::empty())?;
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let pod = read_aligned_pod(req)?;
        let ids = borrow_ids(pod.ids_uuid16_ptr, pod.id_count)?;
        let raw_paths = borrow_bytes(pod.paths_postcard, pod.paths_len)?;
        let paths: Vec<String> = if raw_paths.is_empty() {
            Vec::new()
        } else {
            postcard::from_bytes(raw_paths).map_err(|_| VnStatus::InvalidArg)?
        };
        let result_paths = host
            .export_batch(pod.op, &ids, &paths)
            .map_err(|e| VnStatus::from(&e))?;
        let encoded = postcard::to_allocvec(&result_paths).map_err(|_| VnStatus::Fail)?;
        write_owned(out_paths_postcard, encoded)
    })
}

/// Deletes entries or clears unpinned public history (`vn_clipboard_store_delete`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UUID slice pointer and count inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_delete(
    store_handle: i64,
    mode: u8,
    ids_uuid16_ptr: *const u8,
    id_count: u32,
) -> i32 {
    ffi_guard(|| {
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let ids = borrow_ids(ids_uuid16_ptr, id_count)?;
        host.delete_batch(mode, ids).map_err(|e| VnStatus::from(&e))
    })
}

/// Runs expired entry pruning and stale >1h export lease cleanup (`vn_clipboard_store_prune`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_clipboard_store_prune(
    store_handle: i64,
    now_utc_ticks: i64,
    prune_kind: u8,
) -> i32 {
    ffi_guard(|| {
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        host.prune_at(now_utc_ticks, prune_kind != 0)
            .map(|_| ())
            .map_err(|e| VnStatus::from(&e))
    })
}

/// Updates pin/archive/personal/label/category/policy state (`vn_clipboard_store_update`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointers, alignment, and postcard buffers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_update(
    store_handle: i64,
    req: *const VnClipboardUpdateReq,
    out_resp_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_resp_postcard, VnOwnedBytes::empty())?;
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let pod = read_aligned_pod(req)?;
        let payload = borrow_bytes(pod.payload_postcard, pod.payload_len)?.to_vec();
        let resp = host
            .update_abi(AbiUpdateRequest {
                op: pod.op,
                id: EntryId(pod.id_uuid16),
                flag: pod.flag != 0,
                payload,
            })
            .map_err(|e| VnStatus::from(&e))?;
        write_owned(out_resp_postcard, resp)
    })
}

/// Resolves drop/paste formats with SSRF, device-path, and size validation (`vn_clipboard_store_drop_resolve`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates all UTF-8 slices, raw buffers, and output alignment inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_store_drop_resolve(
    store_handle: i64,
    req: *const VnClipboardDropResolveReq,
    out_capture_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_capture_postcard, VnOwnedBytes::empty())?;
        let host = STORE_HANDLES
            .acquire(store_handle)
            .ok_or(VnStatus::InvalidArg)?;
        let pod = read_aligned_pod(req)?;
        let capture = resolve_drop_from_pod(&host, &pod)?;
        let encoded = postcard::to_allocvec(&capture).map_err(|_| VnStatus::Fail)?;
        write_owned(out_capture_postcard, encoded)
    })
}

fn resolve_drop_from_pod(
    host: &ClipboardStoreHost,
    pod: &VnClipboardDropResolveReq,
) -> Result<ClipboardCapture, VnStatus> {
    let raw_paths = borrow_bytes(pod.file_paths_postcard, pod.file_paths_len)?;
    let file_paths: Vec<String> = if raw_paths.is_empty() {
        Vec::new()
    } else {
        postcard::from_bytes(raw_paths).map_err(|_| VnStatus::InvalidArg)?
    };
    let input = DropResolveInput {
        text: borrow_opt_utf8(pod.text_utf8, pod.text_len)?,
        html: borrow_opt_utf8(pod.html_utf8, pod.html_len)?,
        download_url: borrow_opt_utf8(pod.download_url_utf8, pod.download_url_len)?,
        uri_list: borrow_opt_utf8(pod.uri_list_utf8, pod.uri_list_len)?,
        image_url: borrow_opt_utf8(pod.image_url_utf8, pod.image_url_len)?,
        raw_image_bytes: borrow_bytes(pod.raw_image_bytes, pod.raw_image_len)?,
        raw_width: pod.raw_width,
        raw_height: pod.raw_height,
        raw_stride: pod.raw_stride,
        file_paths,
        allow_network: pod.allow_network != 0,
    };
    host.drop_resolve_capture(&input)
        .map_err(|e| VnStatus::from(&e))
}

/// Evaluates stateless clipboard selection operations (`vn_clipboard_selection_eval`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request/response pointers and index buffers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_selection_eval(
    req: *const VnClipboardSelectionReq,
    out_resp: *mut VnClipboardSelectionResp,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_resp, VnClipboardSelectionResp::default())?;
        let pod = read_aligned_pod(req)?;
        let resp = eval_selection_op(&pod)?;
        write_aligned_pod(out_resp, resp)
    })
}

fn eval_selection_op(pod: &VnClipboardSelectionReq) -> Result<VnClipboardSelectionResp, VnStatus> {
    let mut resp = VnClipboardSelectionResp::default();
    match pod.op {
        0 => {
            (resp.start_or_first, resp.end_or_last) =
                clamp_include_range(pod.item_count, pod.first_or_anchor, pod.last_or_index);
        }
        1 => eval_select_action_pod(pod, &mut resp),
        2 => resp.scroll_speed = compute_scroll_speed(pod.x, pod.width),
        3 => {
            let r = compute_lasso_range(lasso_from_pod(pod));
            resp.start_or_first = r.first;
            resp.end_or_last = r.last;
            resp.hits_row = u8::from(r.hits_row);
            resp.expand_vertical = u8::from(r.expand_vertical);
        }
        4 | 5 => resp.written_count = eval_selection_index_op(pod)?,
        _ => return Err(VnStatus::InvalidArg),
    }
    Ok(resp)
}

fn eval_select_action_pod(pod: &VnClipboardSelectionReq, resp: &mut VnClipboardSelectionResp) {
    let act = resolve_select_action(SelectActionInput {
        shift: (pod.flags & 1) != 0,
        has_anchor: (pod.flags & 2) != 0,
        control: (pod.flags & 4) != 0,
        already_in_targets: (pod.flags & 8) != 0,
        anchor_index: pod.first_or_anchor,
        item_index: pod.last_or_index,
    });
    resp.action = act.action as i32;
    resp.start_or_first = act.start;
    resp.end_or_last = act.end;
}

const fn lasso_from_pod(pod: &VnClipboardSelectionReq) -> LassoRangeInput {
    LassoRangeInput {
        card_count: pod.item_count,
        ref_index: pod.ref_index,
        container_width: pod.width,
        margin_left: pod.margin_left,
        margin_right: pod.margin_right,
        origin_x: pod.origin_x,
        origin_y: pod.origin_y,
        container_height: pod.container_height,
        scroll_offset: pod.scroll_offset,
        rect_left: pod.rect_left,
        rect_top: pod.rect_top,
        rect_right: pod.rect_right,
        rect_bottom: pod.rect_bottom,
        row_top: pod.row_top,
        row_bottom: pod.row_bottom,
        swept: (pod.flags & 16) != 0,
    }
}

fn slices_disjoint(a: &[i32], b: &[i32]) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    let a_start = a.as_ptr() as usize;
    let a_end = a_start.saturating_add(std::mem::size_of_val(a));
    let b_start = b.as_ptr() as usize;
    let b_end = b_start.saturating_add(std::mem::size_of_val(b));
    a_end <= b_start || b_end <= a_start
}

fn eval_selection_index_op(pod: &VnClipboardSelectionReq) -> Result<i32, VnStatus> {
    const MAX_SELECTION_ITEMS: usize = 100_000;
    let count = usize::try_from(pod.item_count).map_err(|_| VnStatus::InvalidArg)?;
    if count > MAX_SELECTION_ITEMS || (pod.indices_len as usize) > MAX_SELECTION_ITEMS {
        return Err(VnStatus::LimitExceeded);
    }
    let in_slice = if pod.indices_len == 0 {
        &[][..]
    } else if pod.indices_ptr.is_null() || !pod.indices_ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    } else {
        // SAFETY: Caller passed non-null, 4-byte aligned `indices_ptr` valid for `indices_len` `i32` items.
        unsafe { slice::from_raw_parts(pod.indices_ptr, pod.indices_len as usize) }
    };
    let out_slice = if pod.out_indices_cap == 0 {
        &mut [][..]
    } else if pod.out_indices_ptr.is_null() || !pod.out_indices_ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    } else {
        // SAFETY: Caller passed non-null, 4-byte aligned `out_indices_ptr` valid for `out_indices_cap` mutable `i32` items.
        unsafe { slice::from_raw_parts_mut(pod.out_indices_ptr, pod.out_indices_cap as usize) }
    };
    if !slices_disjoint(in_slice, out_slice) {
        return Err(VnStatus::InvalidArg);
    }
    if out_slice.len() < count {
        return Err(VnStatus::BufferTooSmall);
    }
    let mut mask = vec![0u8; count];
    let written = if pod.op == 4 {
        filter_ordered_indices(in_slice, count, &mut mask, out_slice)
    } else {
        merge_optimistic_order(count, in_slice, &mut mask, out_slice)
    };
    i32::try_from(written).map_err(|_| VnStatus::LimitExceeded)
}

/// Evaluates stateless tray reconcile/age-bucket/card presentation (`vn_clipboard_tray_eval`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request/response pointers and slice bounds inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_tray_eval(
    req: *const VnClipboardTrayReq,
    out_resp: *mut VnClipboardTrayResp,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_resp, VnClipboardTrayResp::default())?;
        let pod = read_aligned_pod(req)?;
        let resp = eval_tray_op(&pod)?;
        write_aligned_pod(out_resp, resp)
    })
}

fn eval_tray_op(pod: &VnClipboardTrayReq) -> Result<VnClipboardTrayResp, VnStatus> {
    let mut resp = VnClipboardTrayResp::default();
    match pod.op {
        0 => resp.changes_or_bucket = eval_reconcile_pod(pod)?,
        1 => {
            let (bucket, value) = compute_age_bucket(pod.now_utc_ticks, pod.copied_utc_ticks);
            resp.changes_or_bucket = bucket;
            resp.age_value = value;
        }
        2 => return eval_card_presentation_pod(pod),
        _ => return Err(VnStatus::InvalidArg),
    }
    Ok(resp)
}

fn eval_reconcile_pod(pod: &VnClipboardTrayReq) -> Result<i32, VnStatus> {
    let desired_len = usize::try_from(pod.desired_count).map_err(|_| VnStatus::InvalidArg)?;
    let existing_len = usize::try_from(pod.existing_count).map_err(|_| VnStatus::InvalidArg)?;
    let desired_bytes = desired_len
        .checked_mul(std::mem::size_of::<i32>())
        .ok_or(VnStatus::InvalidArg)?;
    if desired_len > 0
        && (pod.desired_to_existing_ptr.is_null() || !pod.desired_to_existing_ptr.is_aligned())
    {
        return Err(VnStatus::InvalidArg);
    }
    if existing_len > 0 && pod.out_survivor_mask_ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    crate::exports::m07::ensure_disjoint_slices(
        pod.desired_to_existing_ptr.addr(),
        desired_bytes,
        pod.out_survivor_mask_ptr.addr(),
        existing_len,
    )?;
    let desired = if desired_len == 0 {
        &[][..]
    } else {
        // SAFETY: Caller passed non-null, 4-byte aligned `desired_to_existing_ptr` valid for `desired_count` elements.
        unsafe { slice::from_raw_parts(pod.desired_to_existing_ptr, desired_len) }
    };
    let mask = if existing_len == 0 {
        &mut [][..]
    } else {
        // SAFETY: Caller passed non-null `out_survivor_mask_ptr` valid for `existing_count` bytes.
        unsafe { slice::from_raw_parts_mut(pod.out_survivor_mask_ptr, existing_len) }
    };
    Ok(compute_reconcile_diff(desired, mask))
}

fn eval_card_presentation_pod(pod: &VnClipboardTrayReq) -> Result<VnClipboardTrayResp, VnStatus> {
    let kind = ClipboardKind::try_from(pod.kind).map_err(|_| VnStatus::InvalidArg)?;
    let ext = borrow_utf8(pod.primary_ext_utf8, pod.primary_ext_len)?;
    let pres = compute_presentation_from_fields(CardPresentationInput {
        kind,
        byte_size: pod.byte_size,
        file_count: pod.file_count,
        primary_extension: ext,
        now_utc_ticks: pod.now_utc_ticks,
        copied_utc_ticks: pod.copied_utc_ticks,
    });
    let mut resp = VnClipboardTrayResp {
        changes_or_bucket: pres.age_bucket,
        age_value: pres.age_value,
        size_unit: pres.size_unit as u8,
        file_visual_style: pres.file_visual_style as u8,
        icon_kind: pres.icon_kind as u8,
        _reserved: 0,
        accent_argb: pres.accent_argb,
        badge_argb: pres.badge_argb,
        glyph_utf16: pres.glyph_utf16,
        tag_len: 0,
        ext_len: 0,
        tag_utf8: [0; 8],
        ext_utf8: [0; 16],
    };
    copy_trunc_utf8(&pres.file_type_tag, &mut resp.tag_utf8, &mut resp.tag_len);
    copy_trunc_utf8(&pres.file_extension, &mut resp.ext_utf8, &mut resp.ext_len);
    Ok(resp)
}

fn copy_trunc_utf8<const N: usize>(src: &str, dst: &mut [u8; N], out_len: &mut u8) {
    let bytes = src.as_bytes();
    let take = bytes.len().min(N);
    dst[..take].copy_from_slice(&bytes[..take]);
    *out_len = u8::try_from(take).unwrap_or(0);
}

/// Evaluates stateless category drag-reorder math (`vn_clipboard_category_reorder_eval`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request/response pointers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_category_reorder_eval(
    req: *const VnClipboardCategoryReorderReq,
    out_resp: *mut VnClipboardCategoryReorderResp,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_resp, VnClipboardCategoryReorderResp::default())?;
        let pod = read_aligned_pod(req)?;
        let resp = eval_category_reorder_pod(&pod)?;
        write_aligned_pod(out_resp, resp)
    })
}

fn eval_category_reorder_pod(
    pod: &VnClipboardCategoryReorderReq,
) -> Result<VnClipboardCategoryReorderResp, VnStatus> {
    let mut resp = VnClipboardCategoryReorderResp::default();
    match pod.op {
        0 => eval_ghost_pod(pod, &mut resp),
        1 => {
            let (dest, changed) =
                resolve_category_move(pod.count, pod.source_index, pod.before_or_item_index);
            resp.destination_index = dest;
            resp.changed = u8::from(changed);
        }
        2 => {
            resp.shift_or_gap_x = compute_category_preview_shift(
                pod.before_or_item_index,
                pod.source_index,
                pod.destination_index,
                pod.span,
            );
        }
        3 => {
            resp.shift_or_gap_x = compute_category_gap_x(CategoryGapInput {
                before_index: pod.before_or_item_index,
                source_index: pod.source_index,
                before_origin_x: pod.before_origin_x,
                last_origin_x: pod.last_origin_x,
                last_width: pod.last_width,
                last_margin_right: pod.last_margin_right,
                span: pod.span,
            });
        }
        _ => return Err(VnStatus::InvalidArg),
    }
    Ok(resp)
}

fn eval_ghost_pod(pod: &VnClipboardCategoryReorderReq, resp: &mut VnClipboardCategoryReorderResp) {
    let eval = eval_category_ghost(CategoryGhostInput {
        state_valid: pod.state_valid != 0,
        point_x: pod.point_x,
        point_y: pod.point_y,
        grip_x: pod.grip_x,
        scroll_width: pod.scroll_width,
        scroll_height: pod.scroll_height,
        source_height: pod.source_height,
    });
    resp.ghost_left = eval.ghost_left;
    resp.ghost_top = eval.ghost_top;
    resp.ghost_opacity = eval.ghost_opacity;
    resp.reorder_valid = u8::from(eval.reorder_valid);
}

/// Evaluates stateless category/card scroll animation physics (`vn_clipboard_scroll_eval`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request/response pointers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_scroll_eval(
    req: *const VnClipboardScrollReq,
    out_resp: *mut VnClipboardScrollResp,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_resp, VnClipboardScrollResp::default())?;
        let pod = read_aligned_pod(req)?;
        let resp = eval_scroll_pod(&pod)?;
        write_aligned_pod(out_resp, resp)
    })
}

fn eval_scroll_pod(pod: &VnClipboardScrollReq) -> Result<VnClipboardScrollResp, VnStatus> {
    let mut resp = VnClipboardScrollResp::default();
    match pod.op {
        0 => {
            resp.next_offset_or_speed =
                category_drop_speed(pod.x_or_excess_or_target, pod.width_or_scrollable);
        }
        1 => {
            resp.next_offset_or_speed =
                category_overscroll(pod.x_or_excess_or_target, pod.reduce_motion != 0);
        }
        2 | 3 => {
            let input = ScrollStepInput {
                scroll_target: pod.x_or_excess_or_target,
                scrollable_width: pod.width_or_scrollable,
                current_offset: pod.current_offset,
                current_elastic_x: pod.current_elastic_x,
                seconds: pod.seconds,
                reduce_motion: pod.reduce_motion != 0,
            };
            let step = if pod.op == 2 {
                step_category_frame(input)
            } else {
                step_cards_frame(input)
            };
            resp.clamped_target = step.clamped_target;
            resp.next_offset_or_speed = step.next_offset;
            resp.next_elastic_x = step.next_elastic_x;
            resp.stop = u8::from(step.stop);
        }
        _ => return Err(VnStatus::InvalidArg),
    }
    Ok(resp)
}

/// Parses CSS color strings (`#hex`, `rgb(...)`, `rgba(...)`, `hsl(...)`, `hsla(...)`) into packed ARGB.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 pointer, byte length, and aligned output pointers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_try_parse_color_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_argb: *mut u32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_argb, 0)?;
        write_aligned_pod(out_ok, 0)?;
        let text = borrow_utf8(text_utf8, text_len)?;
        if let Some(argb) = try_parse_color(text) {
            write_aligned_pod(out_argb, argb)?;
            write_aligned_pod(out_ok, 1)?;
        }
        Ok(())
    })
}

fn borrow_entry_kinds(ptr: *const i32, count: u32) -> Result<Vec<ClipboardKind>, VnStatus> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller passed a non-null, aligned pointer valid for `count` `i32` discriminants.
    let raw = unsafe { slice::from_raw_parts(ptr, count as usize) };
    raw.iter()
        .map(|&v| ClipboardKind::try_from(v).map_err(|_| VnStatus::InvalidArg))
        .collect()
}

fn eval_drop_category_pod(pod: &VnClipboardDropEvalReq) -> Result<bool, VnStatus> {
    let category = borrow_utf8(pod.category_utf8, pod.category_len)?;
    let raw_paths = borrow_bytes(pod.file_paths_postcard, pod.file_paths_len)?;
    let file_paths: Vec<String> = if raw_paths.is_empty() {
        Vec::new()
    } else {
        postcard::from_bytes(raw_paths).map_err(|_| VnStatus::InvalidArg)?
    };
    match pod.mode {
        0 => {
            let kinds = borrow_entry_kinds(pod.entry_kinds_ptr, pod.entry_count)?;
            Ok(eval_drop_category_entries(category, &kinds, &file_paths))
        }
        1 => {
            let input = DropPayloadEvalInput {
                text: borrow_opt_utf8(pod.text_utf8, pod.text_len)?,
                html: borrow_opt_utf8(pod.html_utf8, pod.html_len)?,
                uri_list: borrow_opt_utf8(pod.uri_list_utf8, pod.uri_list_len)?,
                image_url: borrow_opt_utf8(pod.image_url_utf8, pod.image_url_len)?,
                download_url: borrow_opt_utf8(pod.download_url_utf8, pod.download_url_len)?,
                file_paths: &file_paths,
                has_raw_image: pod.has_raw_image != 0,
            };
            Ok(eval_drop_category_payload(category, &input))
        }
        _ => Err(VnStatus::InvalidArg),
    }
}

/// Evaluates drag-drop target category & local-path validity (`vn_clipboard_eval_drop_category_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request pointer, UTF-8/postcard buffers, and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_eval_drop_category_v2(
    req: *const VnClipboardDropEvalReq,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_matches, 0)?;
        let pod = read_aligned_pod(req)?;
        let matched = eval_drop_category_pod(&pod)?;
        write_aligned_pod(out_matches, u8::from(matched))
    })
}

/// Matches UTF-8 source app/executable to a tray icon kind (`vn_tray_icons_match_source_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request pointer, UTF-8 slices, and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_tray_icons_match_source_v2(
    req: *const VnTraySourceMatchReq,
    out_icon_kind: *mut i32,
    out_matched: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_icon_kind, 0)?;
        write_aligned_pod(out_matched, 0)?;
        let pod = read_aligned_pod(req)?;
        let app = borrow_utf8(pod.app_utf8, pod.app_len)?;
        let exe = borrow_utf8(pod.exe_utf8, pod.exe_len)?;
        if let Some(kind) = match_tray_icon_source(app, exe) {
            write_aligned_pod(out_icon_kind, kind)?;
            write_aligned_pod(out_matched, 1)?;
        }
        Ok(())
    })
}

/// Matches a UTF-8 file extension to a tray icon kind (`vn_tray_icons_match_extension_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 extension slice and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_tray_icons_match_extension_v2(
    ext_utf8: *const u8,
    ext_len: u32,
    out_icon_kind: *mut i32,
    out_matched: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out_icon_kind, 0)?;
        write_aligned_pod(out_matched, 0)?;
        let ext = borrow_utf8(ext_utf8, ext_len)?;
        if let Some(kind) = match_tray_icon_extension(ext) {
            write_aligned_pod(out_icon_kind, kind)?;
            write_aligned_pod(out_matched, 1)?;
        }
        Ok(())
    })
}

/// Maps a `ClipboardKind` discriminator to its tray app icon kind (`vn_tray_icons_for_clipboard_kind_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates output pointer nullness and alignment inside ffi_guard"
)]
pub extern "system" fn vn_tray_icons_for_clipboard_kind_v2(
    clipboard_kind: i32,
    out_icon_kind: *mut i32,
) -> i32 {
    ffi_guard(|| write_aligned_pod(out_icon_kind, tray_icon_for_clipboard_kind(clipboard_kind)))
}

/// Computes color sector endpoints (`vn_tray_icons_compute_color_sector_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_tray_icons_compute_color_sector_v2(
    req: *const VnTrayColorSectorReq,
    out_points: *mut VnTrayColorSectorOut,
) -> i32 {
    ffi_guard(|| {
        let pod = read_aligned_pod(req)?;
        let pts = compute_color_sector(ColorSectorInput {
            index: pod.index,
            count: pod.count,
            cx: pod.cx,
            cy: pod.cy,
            radius: pod.radius,
        })
        .map_err(|e| VnStatus::from(&e))?;
        write_aligned_pod(
            out_points,
            VnTrayColorSectorOut {
                x1: pts.x1,
                y1: pts.y1,
                x2: pts.x2,
                y2: pts.y2,
            },
        )
    })
}
