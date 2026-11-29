//! Frozen ABI 2.1 legacy UTF-16 shims for native selection detection, UIA automation, and double-Shift tap.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use std::sync::atomic::{AtomicI32, Ordering};

use vnotch_core::translation::{
    SelectionBounds, ShiftKeyEvent, ShiftTapPhase, ShiftTapState, can_send_unicode_input,
    is_combobox_class_name, is_edit_class_name, is_listbox_class_name, is_scintilla_class_name,
    resolve_selection_range, sanitize_input, selection_needs_sanitization, selection_valid_bounds,
};

use super::super::pods::{
    VnShiftTapStateLegacy, decode_u16_opt, ensure_out_ptr, ensure_out_u8, read_u16_opt,
    read_unaligned_req, to_status, write_out, write_out_bool, write_str_as_u16_out, write_u16_out,
    write_unaligned_out,
};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m11::selection::{
    LEGACY_SELECTIONS, SelectionCaptureReq, capture_selection_handle, prepare_replace_selection,
    selections_are_same,
};

fn validate_event_id_arg(event_id: *const i32, event_id_len: i32) -> Result<(), VnStatus> {
    if !(0..=64).contains(&event_id_len) {
        return Err(VnStatus::InvalidArg);
    }
    if event_id_len > 0 && event_id.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(())
}

/// Legacy ABI 2.1 `vn_native_selection_is_edit`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_native_selection_is_edit(
    name: *const u16,
    name_len: i32,
    out_res: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_res)?;
        let val = decode_u16_opt(name, name_len)?;
        write_out_bool(out_res, is_edit_class_name(&val))
    })
}

/// Legacy ABI 2.1 `vn_native_selection_is_scintilla`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_native_selection_is_scintilla(
    name: *const u16,
    name_len: i32,
    out_res: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_res)?;
        let val = decode_u16_opt(name, name_len)?;
        write_out_bool(out_res, is_scintilla_class_name(&val))
    })
}

/// Legacy ABI 2.1 `vn_native_selection_is_combobox`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_native_selection_is_combobox(
    name: *const u16,
    name_len: i32,
    out_res: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_res)?;
        let val = decode_u16_opt(name, name_len)?;
        write_out_bool(out_res, is_combobox_class_name(&val))
    })
}

/// Legacy ABI 2.1 `vn_native_selection_is_listbox`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_native_selection_is_listbox(
    name: *const u16,
    name_len: i32,
    out_res: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_res)?;
        let val = decode_u16_opt(name, name_len)?;
        write_out_bool(out_res, is_listbox_class_name(&val))
    })
}

/// Legacy ABI 2.1 `vn_native_selection_resolve_range`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_native_selection_resolve_range(
    raw_start: i32,
    raw_end: i32,
    packed_selection: i64,
    out_start: *mut i32,
    out_end: *mut i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_start)?;
        ensure_out_ptr(out_end)?;
        ensure_out_u8(out_valid)?;
        if let Some((start, end)) = resolve_selection_range(raw_start, raw_end, packed_selection) {
            write_out(out_start, start)?;
            write_out(out_end, end)?;
            write_out_bool(out_valid, true)
        } else {
            write_out(out_start, 0)?;
            write_out(out_end, 0)?;
            write_out_bool(out_valid, false)
        }
    })
}

/// Legacy ABI 2.1 `vn_selection_text_reader_needs_sanitization`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selection_text_reader_needs_sanitization(
    part: *const u16,
    part_len: i32,
    out_needs: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_needs)?;
        let units = read_u16_opt(part, part_len)?;
        let s = String::from_utf16_lossy(units);
        write_out_bool(out_needs, selection_needs_sanitization(&s))
    })
}

/// Legacy ABI 2.1 `vn_selection_text_reader_sanitize`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selection_text_reader_sanitize(
    part: *const u16,
    part_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = decode_u16_opt(part, part_len)?;
        let clean = sanitize_input(&s);
        write_str_as_u16_out(out_buf, out_cap, out_len, &clean)
    })
}

/// Legacy ABI 2.1 `vn_selection_text_reader_valid_bounds`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selection_text_reader_valid_bounds(
    is_empty: u8,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let ok = selection_valid_bounds(SelectionBounds {
            is_empty: is_empty != 0,
            x,
            y,
            width,
            height,
        });
        write_out_bool(out_valid, ok)
    })
}

/// Legacy ABI 2.1 `vn_translation_selection_can_send_unicode_input`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_selection_can_send_unicode_input(
    text: *const u16,
    text_len: i32,
    out_can_send: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_can_send)?;
        let s = decode_u16_opt(text, text_len)?;
        write_out_bool(out_can_send, can_send_unicode_input(&s))
    })
}

fn zero_selection_outputs(
    length: *mut i32,
    protected_input: *mut u8,
    editable: *mut u8,
    truncated: *mut u8,
    handle: *mut i64,
) -> Result<(), VnStatus> {
    ensure_out_ptr(length)?;
    ensure_out_u8(protected_input)?;
    ensure_out_u8(editable)?;
    ensure_out_u8(truncated)?;
    ensure_out_ptr(handle)?;
    write_out(length, 0)?;
    write_out_bool(protected_input, false)?;
    write_out_bool(editable, false)?;
    write_out_bool(truncated, false)?;
    write_out(handle, 0)
}

struct SelectionOutPtrs {
    text: *mut u16,
    capacity: i32,
    length: *mut i32,
    rectangle: *mut f64,
    editable: *mut u8,
    truncated: *mut u8,
    handle: *mut i64,
}

fn commit_legacy_selection(new_id: i64, out: &SelectionOutPtrs) -> Result<(), VnStatus> {
    let Some(data) = LEGACY_SELECTIONS.acquire(new_id) else {
        return Err(VnStatus::InvalidArg);
    };
    let units: Vec<u16> = data.text.encode_utf16().collect();
    let res = (|| {
        write_u16_out(out.text, out.capacity, out.length, &units)?;
        // SAFETY: `rectangle` points to caller's `Span<double>` of 4 elements.
        unsafe {
            std::ptr::copy_nonoverlapping(data.bounds.as_ptr(), out.rectangle, 4);
        }
        write_out_bool(out.editable, data.editable)?;
        write_out_bool(out.truncated, data.truncated)?;
        write_out(out.handle, new_id)
    })();
    drop(data);
    if res.is_err() {
        let _ = LEGACY_SELECTIONS.remove(new_id);
    }
    res
}

fn read_selection_inner(
    req: SelectionCaptureReq,
    out: &SelectionOutPtrs,
    protected_input: *mut u8,
) -> Result<(), VnStatus> {
    let (maybe_id, prot) = capture_selection_handle(req).map_err(to_status)?;
    write_out_bool(protected_input, prot)?;
    match maybe_id {
        Some(new_id) => commit_legacy_selection(new_id, out),
        None => Ok(()),
    }
}

/// Legacy ABI 2.1 `vn_selection_read`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selection_read(
    hwnd: isize,
    event_id: *const i32,
    event_id_length: i32,
    focus_hwnd: isize,
    previous_handle: i64,
    manual: u8,
    allow_self: u8,
    limit: i32,
    text: *mut u16,
    capacity: i32,
    length: *mut i32,
    rectangle: *mut f64,
    protected_input: *mut u8,
    editable: *mut u8,
    truncated: *mut u8,
    handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        validate_event_id_arg(event_id, event_id_length)?;
        if text.is_null()
            || limit <= 0
            || limit > 65_536
            || capacity < limit + 1
            || rectangle.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        zero_selection_outputs(length, protected_input, editable, truncated, handle)?;
        let req = SelectionCaptureReq {
            window_hwnd: hwnd,
            focus_hwnd,
            previous_handle,
            allow_self: allow_self != 0,
            manual: manual != 0,
            limit: usize::try_from(limit).map_err(|_| VnStatus::InvalidArg)?,
        };
        let out = SelectionOutPtrs {
            text,
            capacity,
            length,
            rectangle,
            editable,
            truncated,
            handle,
        };
        read_selection_inner(req, &out, protected_input)
    })
}

/// Legacy ABI 2.1 `vn_selection_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selection_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if LEGACY_SELECTIONS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Legacy ABI 2.1 `vn_selection_same`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selection_same(first: i64, second: i64, equal: *mut u8) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(equal)?;
        write_out_bool(equal, selections_are_same(first, second))
    })
}

/// Legacy ABI 2.1 `vn_selection_prepare_replace`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selection_prepare_replace(
    handle: i64,
    expected: *const u16,
    expected_length: i32,
    replacement: *const u16,
    replacement_length: i32,
    cancellation: isize,
    outcome: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(outcome)?;
        write_out(outcome, 0)?;
        if expected.is_null()
            || expected_length < 0
            || replacement.is_null()
            || replacement_length < 0
        {
            return Err(VnStatus::InvalidArg);
        }
        let exp = decode_u16_opt(expected, expected_length)?;
        let rep = decode_u16_opt(replacement, replacement_length)?;
        let result = prepare_replace_selection(handle, &exp, &rep, || {
            if cancellation == 0 {
                return false;
            }
            // SAFETY: Caller provides a pointer to a volatile 32-bit cancellation flag while synchronous call executes.
            let atomic = unsafe { &*(cancellation as *const AtomicI32) };
            atomic.load(Ordering::Acquire) != 0
        });
        write_out(outcome, result)
    })
}

fn legacy_to_core_shift(legacy: VnShiftTapStateLegacy) -> ShiftTapState {
    let phase = if legacy.second_tap != 0 {
        ShiftTapPhase::SecondCandidate
    } else if legacy.has_tap != 0 {
        ShiftTapPhase::Armed
    } else if legacy.held_key != 0 {
        ShiftTapPhase::FirstHold
    } else {
        ShiftTapPhase::Idle
    };
    ShiftTapState {
        held_key: legacy.held_key,
        down_time: legacy.down_time,
        last_tap: legacy.last_tap,
        last_shift_event: legacy.last_shift_event,
        last_other_event: legacy.last_other_event,
        window: legacy.window,
        phase,
        waiting_for_quiet: legacy.waiting_for_quiet != 0,
        has_other_event: legacy.has_other_event != 0,
    }
}

fn core_to_legacy_shift(state: ShiftTapState) -> VnShiftTapStateLegacy {
    VnShiftTapStateLegacy {
        held_key: state.held_key,
        down_time: state.down_time,
        last_tap: state.last_tap,
        last_shift_event: state.last_shift_event,
        last_other_event: state.last_other_event,
        window: state.window,
        has_tap: u8::from(state.has_tap()),
        second_tap: u8::from(state.is_second_tap()),
        waiting_for_quiet: u8::from(state.waiting_for_quiet),
        has_other_event: u8::from(state.has_other_event),
    }
}

/// Legacy ABI 2.1 `vn_transshift_reset`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transshift_reset(state: *mut VnShiftTapStateLegacy) -> i32 {
    ffi_guard(|| write_unaligned_out(state, VnShiftTapStateLegacy::default()))
}

/// Legacy ABI 2.1 `vn_transshift_process`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transshift_process(
    state_ptr: *mut VnShiftTapStateLegacy,
    key: u32,
    down: u8,
    time: u32,
    window: isize,
    blocked: u8,
    out_triggered: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_triggered)?;
        let mut core_state = legacy_to_core_shift(read_unaligned_req(state_ptr)?);
        let triggered = core_state.process(ShiftKeyEvent {
            key,
            down: down != 0,
            time,
            window,
            blocked: blocked != 0,
        });
        write_unaligned_out(state_ptr, core_to_legacy_shift(core_state))?;
        write_out_bool(out_triggered, triggered)
    })
}
