//! M04 C ABI 2.2 Win32/GDI/Process/DWM/Timer/Input OS wrapper exports.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and natural alignment inside ffi_guard"
)]

use vnotch_core::VnCoreError;

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m04::process_startup::{
    process_app_user_model_id_equals_u16, process_image_path_equals_u16,
};
use crate::sys::m04::win32_misc::{
    DibSurfaceHandles, SendMessageTimeoutArgs, WindowPosArgs, add_clipboard_format_listener,
    attach_thread_input, bring_window_to_top, cancel_waitable_timer, capture_screen_rect,
    create_delete_on_close_file, create_dib_surface, create_hard_link, create_high_res_timer,
    delete_gdi_object, destroy_dib_surface, destroy_icon, dwm_flush, dwm_set_window_attribute_int,
    enum_child_windows, enum_top_level_windows, find_window_by_class, get_ancestor,
    get_async_key_state, get_class_name_u16, get_clipboard_owner, get_clipboard_sequence_number,
    get_current_process, get_current_thread_id, get_current_thread_times, get_cursor_pos,
    get_display_frequency, get_dpi_for_monitor, get_dpi_for_window, get_foreground_window,
    get_gui_thread_focus, get_monitor_info, get_process_memory_info, get_process_times,
    get_screen_dc, get_system_metrics, get_system_times, get_window, get_window_long,
    get_window_rect, get_window_text_length, get_window_text_u16, get_window_thread_process_id,
    is_child, is_iconic, is_window_visible, keyboard_hook_install, keyboard_hook_uninstall,
    lock_workstation, monitor_from_point, register_hotkey, release_screen_dc,
    remove_clipboard_format_listener, send_extended_key_tap, send_message_timeout,
    set_foreground_window, set_rounded_window_region, set_waitable_timer,
    set_window_display_affinity, set_window_long, set_window_pos, show_window, time_begin_period,
    time_end_period, unregister_hotkey, wait_for_any_of_two, win_event_hook_install,
    win_event_hook_uninstall, window_from_point,
};

use super::pods::{
    VnCaptureScreenRectRequest, VnDibSurface, VnProcessMemoryCountersEx, VnRegisterHotKeyRequest,
    VnRoundedWindowRegionRequest, VnSendMessageTimeoutRequest, VnSetWindowPosRequest,
    VnTwoUtf8SlicesRequest, VnWin32FileTime, VnWin32MonitorInfo, VnWin32Point, VnWin32Rect,
    VnWinEventHookInstallRequest, ensure_out_ptr, ensure_out_u8, read_mut, read_req, read_utf8,
    to_status, write_out, write_out_bool,
};

fn utf8_to_wide_nul(s: &str, require_non_empty: bool) -> Result<Vec<u16>, VnStatus> {
    if (require_non_empty && s.is_empty()) || s.contains('\0') {
        return Err(VnStatus::InvalidArg);
    }
    let mut wide: Vec<u16> = s.encode_utf16().collect();
    if wide.len() >= 32_768 {
        return Err(VnStatus::InvalidArg);
    }
    wide.push(0);
    Ok(wide)
}

const fn ft_to_pod(ft: windows_sys::Win32::Foundation::FILETIME) -> VnWin32FileTime {
    VnWin32FileTime {
        low_date_time: ft.dwLowDateTime,
        high_date_time: ft.dwHighDateTime,
    }
}

fn write_opt_i32(ptr: *mut i32, value: i32) -> Result<(), VnStatus> {
    if !ptr.is_null() {
        ensure_out_ptr(ptr)?;
        write_out(ptr, value)?;
    }
    Ok(())
}

fn write_out_lazy<T: Copy>(out: *mut T, f: impl FnOnce() -> T) -> Result<(), VnStatus> {
    ensure_out_ptr(out)?;
    write_out(out, f())
}

fn write_out_bool_lazy(out: *mut u8, f: impl FnOnce() -> bool) -> Result<(), VnStatus> {
    ensure_out_u8(out)?;
    write_out_bool(out, f())
}

// ---------------------------------------------------------------------------
// Window, Cursor, Display, Monitor & Enumeration
// ---------------------------------------------------------------------------

/// Queries the foreground window handle (`vn_win32_get_foreground_window`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_foreground_window(out_hwnd: *mut i64) -> i32 {
    ffi_guard(|| write_out_lazy(out_hwnd, get_foreground_window))
}

/// Activates and brings `hwnd` to foreground (`vn_win32_set_foreground_window`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_foreground_window(hwnd: i64) -> i32 {
    ffi_guard(|| {
        if set_foreground_window(hwnd) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Queries a related window via `GetWindow` (`vn_win32_get_window`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window(hwnd: i64, command: u32, out_hwnd: *mut i64) -> i32 {
    ffi_guard(|| write_out_lazy(out_hwnd, || get_window(hwnd, command)))
}

/// Finds the window containing screen point `(x, y)` (`vn_win32_window_from_point`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_window_from_point(x: i32, y: i32, out_hwnd: *mut i64) -> i32 {
    ffi_guard(|| write_out_lazy(out_hwnd, || window_from_point(x, y)))
}

/// Queries `GetWindowLongW` (`vn_win32_get_window_long`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_long(hwnd: i64, index: i32, out_value: *mut i32) -> i32 {
    ffi_guard(|| write_out_lazy(out_value, || get_window_long(hwnd, index)))
}

/// Calls `SetWindowLongW` (`vn_win32_set_window_long`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_window_long(
    hwnd: i64,
    index: i32,
    value: i32,
    out_previous: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let prev = set_window_long(hwnd, index, value);
        write_opt_i32(out_previous, prev)
    })
}

/// Repositions a window via `SetWindowPos` (`vn_win32_set_window_pos_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_window_pos_v2(req: *const VnSetWindowPosRequest) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        if set_window_pos(WindowPosArgs {
            hwnd: r.hwnd,
            insert_after: r.insert_after,
            x: r.x,
            y: r.y,
            cx: r.cx,
            cy: r.cy,
            flags: r.flags,
        }) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Reads window bounding rectangle (`vn_win32_get_window_rect`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_rect(hwnd: i64, out_rect: *mut VnWin32Rect) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_rect)?;
        let rc = get_window_rect(hwnd).map_err(to_status)?;
        write_out(
            out_rect,
            VnWin32Rect {
                left: rc.left,
                top: rc.top,
                right: rc.right,
                bottom: rc.bottom,
            },
        )
    })
}

/// Queries window owning thread and process IDs (`vn_win32_get_window_thread_process_id`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_thread_process_id(
    hwnd: i64,
    out_process_id: *mut u32,
    out_thread_id: *mut u32,
) -> i32 {
    ffi_guard(|| {
        let (tid, pid) = get_window_thread_process_id(hwnd);
        if !out_process_id.is_null() {
            ensure_out_ptr(out_process_id)?;
            write_out(out_process_id, pid)?;
        }
        if !out_thread_id.is_null() {
            ensure_out_ptr(out_thread_id)?;
            write_out(out_thread_id, tid)?;
        }
        if tid != 0 {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Queries `GetDpiForWindow` (`vn_win32_get_dpi_for_window`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_dpi_for_window(hwnd: i64, out_dpi: *mut u32) -> i32 {
    ffi_guard(|| write_out_lazy(out_dpi, || get_dpi_for_window(hwnd)))
}

/// Queries per-monitor DPI via `GetDpiForMonitor` (`vn_win32_get_dpi_for_monitor`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_dpi_for_monitor(
    monitor: i64,
    dpi_type: i32,
    out_dpi_x: *mut u32,
    out_dpi_y: *mut u32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_dpi_x)?;
        ensure_out_ptr(out_dpi_y)?;
        if std::ptr::eq(out_dpi_x, out_dpi_y) {
            return Err(VnStatus::InvalidArg);
        }
        let (dx, dy) = get_dpi_for_monitor(monitor, dpi_type).map_err(to_status)?;
        write_out(out_dpi_x, dx)?;
        write_out(out_dpi_y, dy)
    })
}

/// Queries current cursor coordinates (`vn_win32_get_cursor_pos`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_cursor_pos(out_point: *mut VnWin32Point) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_point)?;
        let pt = get_cursor_pos().map_err(to_status)?;
        write_out(out_point, VnWin32Point { x: pt.x, y: pt.y })
    })
}

/// Queries `GetSystemMetrics` (`vn_win32_get_system_metrics`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_system_metrics(index: i32, out_value: *mut i32) -> i32 {
    ffi_guard(|| write_out_lazy(out_value, || get_system_metrics(index)))
}

/// Queries `GetAsyncKeyState` (`vn_win32_get_async_key_state`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_async_key_state(vk: i32, out_state: *mut i16) -> i32 {
    ffi_guard(|| write_out_lazy(out_state, || get_async_key_state(vk)))
}

/// Presses and releases an extended virtual key (`vn_win32_send_extended_key_tap`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_send_extended_key_tap(vk: u8) -> i32 {
    ffi_guard(|| {
        send_extended_key_tap(vk);
        Ok(())
    })
}

/// Registers a global hotkey (`vn_win32_register_hotkey_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_register_hotkey_v2(
    req: *const VnRegisterHotKeyRequest,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_opt_i32(out_last_error, 0)?;
        let r = read_req(req)?;
        match register_hotkey(r.hwnd, r.id, r.modifiers, r.vk) {
            Ok(()) => Ok(()),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}

/// Unregisters a global hotkey (`vn_win32_unregister_hotkey`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_unregister_hotkey(hwnd: i64, id: i32) -> i32 {
    ffi_guard(|| {
        if unregister_hotkey(hwnd, id) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Sets `SetWindowDisplayAffinity` (`vn_win32_set_window_display_affinity`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_window_display_affinity(
    hwnd: i64,
    affinity: u32,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_opt_i32(out_last_error, 0)?;
        match set_window_display_affinity(hwnd, affinity) {
            Ok(()) => Ok(()),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}

/// Calls `DwmSetWindowAttribute` for an `i32` attribute (`vn_win32_dwm_set_window_attribute_int`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_dwm_set_window_attribute_int(
    hwnd: i64,
    attribute: i32,
    value: i32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let hr = dwm_set_window_attribute_int(hwnd, attribute, value);
        write_opt_i32(out_hresult, hr)?;
        if hr >= 0 { Ok(()) } else { Err(VnStatus::Fail) }
    })
}

/// Calls `DwmFlush` (`vn_win32_dwm_flush`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_dwm_flush(out_hresult: *mut i32) -> i32 {
    ffi_guard(|| {
        let hr = dwm_flush();
        write_opt_i32(out_hresult, hr)?;
        if hr >= 0 { Ok(()) } else { Err(VnStatus::Fail) }
    })
}

/// Deletes a GDI object (`vn_win32_delete_gdi_object`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_delete_gdi_object(handle: i64) -> i32 {
    ffi_guard(|| {
        let h = isize::try_from(handle).map_err(|_| VnStatus::InvalidArg)?;
        if delete_gdi_object(h) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Destroys a Win32 `HICON` (`vn_win32_destroy_icon`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_destroy_icon(handle: i64) -> i32 {
    ffi_guard(|| {
        let h = isize::try_from(handle).map_err(|_| VnStatus::InvalidArg)?;
        if destroy_icon(h) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Queries display refresh frequency in Hz for optional UTF-8 device name (`vn_win32_get_display_frequency_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_display_frequency_utf8(
    device_utf8: *const u8,
    device_len: u32,
    out_hz: *mut u32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hz)?;
        let name = read_utf8(device_utf8, device_len)?;
        let wide;
        let opt = if name.is_empty() {
            None
        } else {
            wide = utf8_to_wide_nul(name, false)?;
            if wide.len() > 64 {
                return Err(VnStatus::InvalidArg);
            }
            Some(wide.as_slice())
        };
        let hz = get_display_frequency(opt).map_err(to_status)?;
        write_out(out_hz, hz)
    })
}

/// Queries `IsWindowVisible` (`vn_win32_is_window_visible`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_is_window_visible(hwnd: i64, out_visible: *mut u8) -> i32 {
    ffi_guard(|| write_out_bool_lazy(out_visible, || is_window_visible(hwnd)))
}

/// Queries `IsIconic` (`vn_win32_is_iconic`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_is_iconic(hwnd: i64, out_iconic: *mut u8) -> i32 {
    ffi_guard(|| write_out_bool_lazy(out_iconic, || is_iconic(hwnd)))
}

/// Queries `IsChild` (`vn_win32_is_child`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_is_child(parent: i64, child: i64, out_is_child: *mut u8) -> i32 {
    ffi_guard(|| write_out_bool_lazy(out_is_child, || is_child(parent, child)))
}

/// Queries `GetAncestor` (`vn_win32_get_ancestor`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_ancestor(hwnd: i64, flags: u32, out_ancestor: *mut i64) -> i32 {
    ffi_guard(|| write_out_lazy(out_ancestor, || get_ancestor(hwnd, flags)))
}

/// Queries `GetGUIThreadInfo` focus window (`vn_win32_get_gui_thread_focus`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_gui_thread_focus(thread_id: u32, out_focus: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_focus)?;
        write_out(out_focus, 0)?;
        let focus = get_gui_thread_focus(thread_id).map_err(to_status)?;
        write_out(out_focus, focus)
    })
}

/// Calls `ShowWindow` (`vn_win32_show_window`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_show_window(hwnd: i64, command: i32) -> i32 {
    ffi_guard(|| {
        if show_window(hwnd, command) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Calls `BringWindowToTop` (`vn_win32_bring_window_to_top`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_bring_window_to_top(hwnd: i64) -> i32 {
    ffi_guard(|| {
        if bring_window_to_top(hwnd) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Calls `AttachThreadInput` (`vn_win32_attach_thread_input`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_attach_thread_input(
    attach_id: u32,
    attach_to: u32,
    attach: u8,
) -> i32 {
    ffi_guard(|| {
        if attach_thread_input(attach_id, attach_to, attach != 0) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Registers `hwnd` for clipboard format change notifications (`vn_win32_add_clipboard_format_listener`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_add_clipboard_format_listener(
    hwnd: i64,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_opt_i32(out_last_error, 0)?;
        match add_clipboard_format_listener(hwnd) {
            Ok(()) => Ok(()),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}

/// Unregisters `hwnd` as a clipboard format listener (`vn_win32_remove_clipboard_format_listener`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_remove_clipboard_format_listener(hwnd: i64) -> i32 {
    ffi_guard(|| {
        if remove_clipboard_format_listener(hwnd) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Queries `GetClipboardSequenceNumber` (`vn_win32_get_clipboard_sequence_number`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_clipboard_sequence_number(out_sequence: *mut u32) -> i32 {
    ffi_guard(|| write_out_lazy(out_sequence, get_clipboard_sequence_number))
}

/// Queries `GetClipboardOwner` (`vn_win32_get_clipboard_owner`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_clipboard_owner(out_hwnd: *mut i64) -> i32 {
    ffi_guard(|| write_out_lazy(out_hwnd, get_clipboard_owner))
}

/// Locks the workstation (`vn_win32_lock_workstation`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_lock_workstation(out_last_error: *mut i32) -> i32 {
    ffi_guard(|| {
        write_opt_i32(out_last_error, 0)?;
        match lock_workstation() {
            Ok(()) => Ok(()),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}

/// Calls `timeBeginPeriod` (`vn_win32_time_begin_period`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_time_begin_period(period_ms: u32, out_result: *mut u32) -> i32 {
    ffi_guard(|| {
        let (res, ok) = time_begin_period(period_ms);
        if !out_result.is_null() {
            ensure_out_ptr(out_result)?;
            write_out(out_result, res)?;
        }
        if ok { Ok(()) } else { Err(VnStatus::Fail) }
    })
}

/// Calls `timeEndPeriod` (`vn_win32_time_end_period`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_time_end_period(period_ms: u32) -> i32 {
    ffi_guard(|| {
        if time_end_period(period_ms) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Resolves monitor handle from point (`vn_win32_monitor_from_point`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_monitor_from_point(
    x: i32,
    y: i32,
    flags: u32,
    out_monitor: *mut i64,
) -> i32 {
    ffi_guard(|| write_out_lazy(out_monitor, || monitor_from_point(x, y, flags)))
}

/// Queries `MONITORINFO` (`vn_win32_get_monitor_info`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_monitor_info(
    monitor: i64,
    out_info: *mut VnWin32MonitorInfo,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_info)?;
        let mi = get_monitor_info(monitor).map_err(to_status)?;
        write_out(
            out_info,
            VnWin32MonitorInfo {
                cb_size: mi.cbSize,
                monitor: VnWin32Rect {
                    left: mi.rcMonitor.left,
                    top: mi.rcMonitor.top,
                    right: mi.rcMonitor.right,
                    bottom: mi.rcMonitor.bottom,
                },
                work: VnWin32Rect {
                    left: mi.rcWork.left,
                    top: mi.rcWork.top,
                    right: mi.rcWork.right,
                    bottom: mi.rcWork.bottom,
                },
                flags: mi.dwFlags,
            },
        )
    })
}

/// Enumerates top-level windows (`vn_win32_enum_top_level_windows`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_enum_top_level_windows(
    buffer: *mut i64,
    capacity: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if buffer.is_null() || !buffer.is_aligned() || capacity <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        ensure_out_ptr(out_written)?;
        let list = enum_top_level_windows();
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        let n = list.len().min(cap);
        // SAFETY: `buffer` is non-null, 8-byte aligned, and writable for `cap` elements.
        let dest = unsafe { std::slice::from_raw_parts_mut(buffer, cap) };
        dest[..n].copy_from_slice(&list[..n]);
        write_out(out_written, i32::try_from(n).unwrap_or(i32::MAX))
    })
}

/// Enumerates child windows (`vn_win32_enum_child_windows`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_enum_child_windows(
    parent: i64,
    buffer: *mut i64,
    capacity: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if buffer.is_null() || !buffer.is_aligned() || capacity <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        ensure_out_ptr(out_written)?;
        let list = enum_child_windows(parent);
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        let n = list.len().min(cap);
        // SAFETY: `buffer` is non-null, 8-byte aligned, and writable for `cap` elements.
        let dest = unsafe { std::slice::from_raw_parts_mut(buffer, cap) };
        dest[..n].copy_from_slice(&list[..n]);
        write_out(out_written, i32::try_from(n).unwrap_or(i32::MAX))
    })
}

/// Queries `GetWindowTextLengthW` (`vn_win32_get_window_text_length`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_text_length(hwnd: i64, out_length: *mut i32) -> i32 {
    ffi_guard(|| write_out_lazy(out_length, || get_window_text_length(hwnd)))
}

/// Reads window text as UTF-8 `VnOwnedBytes` (`vn_win32_get_window_text_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_text_utf8(
    hwnd: i64,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let raw_len = get_window_text_length(hwnd);
        if raw_len <= 0 {
            return write_out(out_utf8, VnOwnedBytes::empty());
        }
        let cap = usize::try_from(raw_len)
            .unwrap_or(0)
            .saturating_add(1)
            .min(8192);
        let mut buf = vec![0_u16; cap];
        let written = get_window_text_u16(hwnd, &mut buf);
        let n = usize::try_from(written).unwrap_or(0).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..n]);
        let owned = VnOwnedBytes::from_string(text).map_err(to_status)?;
        write_out(out_utf8, owned)
    })
}

/// Reads window class name as UTF-8 `VnOwnedBytes` (`vn_win32_get_class_name_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_class_name_utf8(hwnd: i64, out_utf8: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let mut buf = [0_u16; 256];
        let written = get_class_name_u16(hwnd, &mut buf);
        let n = usize::try_from(written).unwrap_or(0).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..n]);
        let owned = VnOwnedBytes::from_string(text).map_err(to_status)?;
        write_out(out_utf8, owned)
    })
}

// ---------------------------------------------------------------------------
// Process, Thread, Timers, GDI Surfaces & Hooks
// ---------------------------------------------------------------------------

/// Queries `GetCurrentProcess` (`vn_win32_get_current_process`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_current_process(out_handle: *mut i64) -> i32 {
    ffi_guard(|| write_out_lazy(out_handle, get_current_process))
}

/// Queries `GetCurrentThreadId` (`vn_win32_get_current_thread_id`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_current_thread_id(out_thread_id: *mut u32) -> i32 {
    ffi_guard(|| write_out_lazy(out_thread_id, get_current_thread_id))
}

/// Queries `GetSystemTimes` (`vn_win32_get_system_times`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_system_times(
    idle: *mut VnWin32FileTime,
    kernel: *mut VnWin32FileTime,
    user: *mut VnWin32FileTime,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(idle)?;
        ensure_out_ptr(kernel)?;
        ensure_out_ptr(user)?;
        let (i, k, u) = get_system_times().map_err(to_status)?;
        write_out(idle, ft_to_pod(i))?;
        write_out(kernel, ft_to_pod(k))?;
        write_out(user, ft_to_pod(u))
    })
}

/// Queries `GetThreadTimes` for current thread (`vn_win32_get_current_thread_times`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_current_thread_times(
    kernel: *mut VnWin32FileTime,
    user: *mut VnWin32FileTime,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(kernel)?;
        ensure_out_ptr(user)?;
        let (k, u) = get_current_thread_times().map_err(to_status)?;
        write_out(kernel, ft_to_pod(k))?;
        write_out(user, ft_to_pod(u))
    })
}

/// Queries `GetProcessTimes` (`vn_win32_get_process_times`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_process_times(
    process: i64,
    kernel: *mut VnWin32FileTime,
    user: *mut VnWin32FileTime,
) -> i32 {
    ffi_guard(|| {
        if process == 0 {
            return Err(VnStatus::InvalidArg);
        }
        ensure_out_ptr(kernel)?;
        ensure_out_ptr(user)?;
        let (k, u) = get_process_times(process).map_err(to_status)?;
        write_out(kernel, ft_to_pod(k))?;
        write_out(user, ft_to_pod(u))
    })
}

/// Queries `GetProcessMemoryInfo` (`vn_win32_get_process_memory_info`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_process_memory_info(
    process: i64,
    out_counters: *mut VnProcessMemoryCountersEx,
) -> i32 {
    ffi_guard(|| {
        if process == 0 {
            return Err(VnStatus::InvalidArg);
        }
        ensure_out_ptr(out_counters)?;
        let c = get_process_memory_info(process).map_err(to_status)?;
        write_out(
            out_counters,
            VnProcessMemoryCountersEx {
                cb: c.cb,
                page_fault_count: c.PageFaultCount,
                peak_working_set_size: c.PeakWorkingSetSize,
                working_set_size: c.WorkingSetSize,
                quota_peak_paged_pool_usage: c.QuotaPeakPagedPoolUsage,
                quota_paged_pool_usage: c.QuotaPagedPoolUsage,
                quota_peak_non_paged_pool_usage: c.QuotaPeakNonPagedPoolUsage,
                quota_non_paged_pool_usage: c.QuotaNonPagedPoolUsage,
                pagefile_usage: c.PagefileUsage,
                peak_pagefile_usage: c.PeakPagefileUsage,
                private_usage: c.PrivateUsage,
            },
        )
    })
}

/// Creates a high-resolution waitable timer (`vn_win32_create_high_resolution_timer`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_create_high_resolution_timer(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        let h = create_high_res_timer().map_err(to_status)?;
        write_out(out_handle, i64::try_from(h).unwrap_or(0))
    })
}

/// Arms a waitable timer (`vn_win32_set_waitable_timer`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_waitable_timer(timer: i64, due_100ns: i64) -> i32 {
    ffi_guard(|| {
        if timer == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let t = isize::try_from(timer).map_err(|_| VnStatus::InvalidArg)?;
        if set_waitable_timer(t, due_100ns) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Cancels a waitable timer (`vn_win32_cancel_waitable_timer`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_cancel_waitable_timer(timer: i64) -> i32 {
    ffi_guard(|| {
        if timer == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let t = isize::try_from(timer).map_err(|_| VnStatus::InvalidArg)?;
        if cancel_waitable_timer(t) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Waits on two handles (`vn_win32_wait_for_any_of_two`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_wait_for_any_of_two(
    first: i64,
    second: i64,
    timeout_ms: u32,
    out_result: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_result)?;
        let f = isize::try_from(first).map_err(|_| VnStatus::InvalidArg)?;
        let s = isize::try_from(second).map_err(|_| VnStatus::InvalidArg)?;
        match wait_for_any_of_two(f, s, timeout_ms) {
            Ok(res) => write_out(out_result, res),
            Err(VnCoreError::Failure(_)) => {
                write_out(out_result, -1)?;
                Err(VnStatus::Fail)
            }
            Err(err) => Err(to_status(err)),
        }
    })
}

/// Acquires the desktop screen DC (`vn_win32_get_screen_dc`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_screen_dc(out_dc: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_dc)?;
        let dc = get_screen_dc().map_err(to_status)?;
        write_out(out_dc, i64::try_from(dc).unwrap_or(0))
    })
}

/// Releases a desktop screen DC (`vn_win32_release_screen_dc`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_release_screen_dc(dc: i64) -> i32 {
    ffi_guard(|| {
        if release_screen_dc(dc) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Captures a screen rectangle into a destination DC (`vn_win32_capture_screen_rect_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_capture_screen_rect_v2(
    req: *const VnCaptureScreenRectRequest,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        if capture_screen_rect(
            r.dest_dc,
            r.source_dc,
            [r.width, r.height],
            [r.src_x, r.src_y],
        ) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Clips `hwnd` to a rounded rectangle region (`vn_win32_set_rounded_window_region_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_rounded_window_region_v2(
    req: *const VnRoundedWindowRegionRequest,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        if set_rounded_window_region(
            r.hwnd,
            [r.left, r.top, r.right, r.bottom],
            [r.ellipse_width, r.ellipse_height],
        ) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Creates a top-down 32bpp GDI DIB surface (`vn_gdi_create_dib_surface`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_gdi_create_dib_surface(
    screen_dc: i64,
    width: i32,
    height: i32,
    out_surface: *mut VnDibSurface,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_surface)?;
        let dc = isize::try_from(screen_dc).map_err(|_| VnStatus::InvalidArg)?;
        let h = create_dib_surface(dc, width, height).map_err(to_status)?;
        write_out(
            out_surface,
            VnDibSurface {
                memory_dc: h.memory_dc as i64,
                bitmap: h.bitmap as i64,
                previous_object: h.previous_object as i64,
                bits: h.bits as i64,
                width,
                height,
            },
        )
    })
}

/// Destroys a GDI DIB surface (`vn_gdi_destroy_dib_surface`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_gdi_destroy_dib_surface(surface: *mut VnDibSurface) -> i32 {
    ffi_guard(|| {
        let pod = read_mut(surface)?;
        let mut h = DibSurfaceHandles {
            memory_dc: isize::try_from(pod.memory_dc).unwrap_or(0),
            bitmap: isize::try_from(pod.bitmap).unwrap_or(0),
            previous_object: isize::try_from(pod.previous_object).unwrap_or(0),
            bits: isize::try_from(pod.bits).unwrap_or(0),
        };
        destroy_dib_surface(&mut h);
        write_out(surface, VnDibSurface::default())
    })
}

fn install_kbd_common(
    callback: usize,
    context: i64,
    out_slot: *mut i32,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_slot)?;
        write_out(out_slot, -1)?;
        write_opt_i32(out_last_error, 0)?;
        match keyboard_hook_install(callback, context) {
            Ok(slot) => write_out(out_slot, slot),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}

/// Installs a `WH_KEYBOARD_LL` hook slot (`vn_win32_keyboard_hook_install`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_keyboard_hook_install(
    callback: usize,
    context: i64,
    out_slot: *mut i32,
    out_last_error: *mut i32,
) -> i32 {
    install_kbd_common(callback, context, out_slot, out_last_error)
}

/// Installs a `WH_KEYBOARD_LL` hook slot passing natural [`super::pods::VnKeyboardHookEventV2`] (`vn_win32_keyboard_hook_install_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_keyboard_hook_install_v2(
    callback: usize,
    context: i64,
    out_slot: *mut i32,
    out_last_error: *mut i32,
) -> i32 {
    install_kbd_common(callback, context, out_slot, out_last_error)
}

/// Uninstalls a `WH_KEYBOARD_LL` hook slot (`vn_win32_keyboard_hook_uninstall`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_keyboard_hook_uninstall(slot_index: i32) -> i32 {
    ffi_guard(|| keyboard_hook_uninstall(slot_index).map_err(to_status))
}

/// Installs an out-of-context `WinEvent` hook slot (`vn_win32_win_event_hook_install_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_win_event_hook_install_v2(
    req: *const VnWinEventHookInstallRequest,
    out_slot: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_slot)?;
        write_out(out_slot, -1)?;
        let r = read_req(req)?;
        let slot = win_event_hook_install((r.event_min, r.event_max), r.callback, r.context)
            .map_err(to_status)?;
        write_out(out_slot, slot)
    })
}

/// Uninstalls a `WinEvent` hook slot (`vn_win32_win_event_hook_uninstall`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_win_event_hook_uninstall(slot_index: i32) -> i32 {
    ffi_guard(|| win_event_hook_uninstall(slot_index).map_err(to_status))
}

/// Creates a hard link from UTF-8 `(destination, existing)` paths (`vn_win32_create_hard_link_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_create_hard_link_utf8(
    req: *const VnTwoUtf8SlicesRequest,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_opt_i32(out_last_error, 0)?;
        let r = read_req(req)?;
        let dest = read_utf8(r.first_utf8, r.first_len)?;
        let existing = read_utf8(r.second_utf8, r.second_len)?;
        let dest_nul = utf8_to_wide_nul(dest, true)?;
        let existing_nul = utf8_to_wide_nul(existing, true)?;
        match create_hard_link(&dest_nul, &existing_nul) {
            Ok(()) => Ok(()),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}

/// Compares process image path against UTF-8 `expected` (`vn_process_image_path_equals_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_image_path_equals_utf8(
    process_id: u32,
    expected_utf8: *const u8,
    expected_len: u32,
    out_equal: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_equal)?;
        let expected = read_utf8(expected_utf8, expected_len)?;
        if expected.is_empty() || expected.contains('\0') {
            return Err(VnStatus::InvalidArg);
        }
        let wide: Vec<u16> = expected.encode_utf16().collect();
        let eq = process_image_path_equals_u16(process_id, &wide).map_err(to_status)?;
        write_out_bool(out_equal, eq)
    })
}

/// Compares process AUMID against UTF-8 `expected` (`vn_process_app_user_model_id_equals_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_app_user_model_id_equals_utf8(
    process_handle: i64,
    expected_utf8: *const u8,
    expected_len: u32,
    out_equal: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_equal)?;
        if process_handle == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let expected = read_utf8(expected_utf8, expected_len)?;
        if expected.is_empty() || expected.contains('\0') {
            return Err(VnStatus::InvalidArg);
        }
        let wide: Vec<u16> = expected.encode_utf16().collect();
        let h = isize::try_from(process_handle).map_err(|_| VnStatus::InvalidArg)?;
        write_out_bool(out_equal, process_app_user_model_id_equals_u16(h, &wide))
    })
}

/// Creates a `FILE_FLAG_DELETE_ON_CLOSE` file handle from UTF-8 path (`vn_file_create_delete_on_close_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_create_delete_on_close_utf8(
    path_utf8: *const u8,
    path_len: u32,
    out_handle: *mut i64,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        write_opt_i32(out_last_error, 0)?;
        let path = read_utf8(path_utf8, path_len)?;
        let nul = utf8_to_wide_nul(path, true)?;
        match create_delete_on_close_file(&nul) {
            Ok(h) => write_out(out_handle, h as i64),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}

/// Finds a top-level window by UTF-8 class name (`vn_win32_find_window_utf8`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_find_window_utf8(
    class_utf8: *const u8,
    class_len: u32,
    out_hwnd: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_hwnd)?;
        let class_name = read_utf8(class_utf8, class_len)?;
        let nul = utf8_to_wide_nul(class_name, true)?;
        write_out(out_hwnd, find_window_by_class(&nul))
    })
}

/// Sends a message with timeout (`vn_win32_send_message_timeout_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_send_message_timeout_v2(
    req: *const VnSendMessageTimeoutRequest,
    out_result: *mut i64,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_result)?;
        write_opt_i32(out_last_error, 0)?;
        let r = read_req(req)?;
        if r.hwnd == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let args = SendMessageTimeoutArgs {
            hwnd: r.hwnd,
            message: r.message,
            wparam: usize::try_from(r.wparam.cast_unsigned()).unwrap_or(0),
            lparam: isize::try_from(r.lparam).unwrap_or(0),
            flags: r.flags,
            timeout_ms: r.timeout_ms,
        };
        match send_message_timeout(args) {
            Ok(res) => write_out(out_result, res as i64),
            Err((err, win32)) => {
                write_opt_i32(out_last_error, win32)?;
                Err(to_status(err))
            }
        }
    })
}
