//! Frozen ABI 2.1 legacy compatibility shims for `Win32Interop`, DIB, timers, hooks, and shell icons.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m04::desktop_probe::is_window_directly_above_desktop;
use crate::sys::m04::hooks::{RegistryWatchParams, create_registry_watch, destroy_registry_watch};
use crate::sys::m04::process_startup::{
    process_app_user_model_id_equals_u16, process_image_path_equals_u16,
};
use crate::sys::m04::shell_icons::get_file_info_icon_raw;
use crate::sys::m04::win32_misc::{
    DibSurfaceHandles, SendMessageTimeoutArgs, WindowPosArgs, cancel_waitable_timer, close_handle,
    create_delete_on_close_file, create_dib_surface, create_hard_link, create_high_res_timer,
    delete_gdi_object, destroy_dib_surface, destroy_icon, enum_child_windows,
    enum_top_level_windows, find_window_by_class, get_class_name_u16, get_current_process,
    get_current_thread_id, get_current_thread_times, get_cursor_pos, get_display_frequency,
    get_foreground_window, get_monitor_info, get_process_memory_info, get_process_times,
    get_screen_dc, get_system_metrics, get_system_times, get_window_long, get_window_rect,
    get_window_text_u16, get_window_thread_process_id, is_window_visible, last_win32_error,
    legacy_keyboard_hook_install, legacy_keyboard_hook_uninstall, legacy_win_event_hook_install,
    legacy_win_event_hook_uninstall, monitor_from_point, send_message_timeout,
    send_unicode_text_u16, set_waitable_timer, set_window_display_affinity, set_window_long,
    set_window_pos, wait_for_any_of_two,
};

use super::super::pods::{
    VnDibSurface, VnProcessMemoryCountersEx, VnWin32FileTime, VnWin32MonitorInfo, VnWin32Point,
    VnWin32Rect, read_mut, read_u16_strict, to_status, write_out, write_out_bool,
};
use super::policies::read_u16_view;

fn to_wide_nul_checked(units: &[u16]) -> Result<Vec<u16>, VnStatus> {
    if units.is_empty() || units.contains(&0) {
        return Err(VnStatus::InvalidArg);
    }
    let mut nul = Vec::with_capacity(units.len() + 1);
    nul.extend_from_slice(units);
    nul.push(0);
    Ok(nul)
}

// ---------------------------------------------------------------------------
// Registry Watch (ABI 2.1)
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_registry_watch_create`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_registry_watch_create(
    hive: isize,
    path: *const u16,
    length: i32,
    signal: isize,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_strict(path, length)?;
        let wide_nul = to_wide_nul_checked(units)?;
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = create_registry_watch(
            &wide_nul,
            RegistryWatchParams {
                root_hkey: hive,
                caller_signal_handle: signal,
                queue: None,
                watch_tag: 0,
            },
        )
        .map_err(to_status)?;
        write_out(out_handle, handle)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_registry_watch_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_registry_watch_close(handle: i64) -> i32 {
    ffi_guard(|| {
        let _ = destroy_registry_watch(handle);
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Window, Cursor, Display & Enumeration
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_win32_get_foreground_window`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_foreground_window(out_hwnd: *mut i64) -> i32 {
    ffi_guard(|| {
        write_out(out_hwnd, get_foreground_window())?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_window_rect`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_rect(hwnd: i64, out_rect: *mut VnWin32Rect) -> i32 {
    ffi_guard(|| {
        if out_rect.is_null() || !out_rect.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let rc = get_window_rect(hwnd).map_err(to_status)?;
        write_out(
            out_rect,
            VnWin32Rect {
                left: rc.left,
                top: rc.top,
                right: rc.right,
                bottom: rc.bottom,
            },
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_cursor_pos`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_cursor_pos(out_point: *mut VnWin32Point) -> i32 {
    ffi_guard(|| {
        if out_point.is_null() || !out_point.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let pt = get_cursor_pos().map_err(to_status)?;
        write_out(out_point, VnWin32Point { x: pt.x, y: pt.y })?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_system_metrics`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_system_metrics(index: i32, out_value: *mut i32) -> i32 {
    ffi_guard(|| {
        write_out(out_value, get_system_metrics(index))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_display_frequency`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_display_frequency(
    device_name: *const u16,
    len: i32,
    out_hz: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if out_hz.is_null() || !out_hz.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let units = read_u16_view(device_name, len)?;
        let nul;
        let opt = if units.is_empty() {
            None
        } else {
            nul = to_wide_nul_checked(units)?;
            Some(nul.as_slice())
        };
        let hz = get_display_frequency(opt).map_err(to_status)?;
        write_out(out_hz, hz)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_enum_top_level_windows`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_enum_top_level_windows(
    buffer: *mut i64,
    capacity: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if buffer.is_null() || !buffer.is_aligned() || capacity < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if out_written.is_null() || !out_written.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let list = enum_top_level_windows();
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        let n = list.len().min(cap);
        // SAFETY: `buffer` is non-null, 8-byte aligned, and writable for `cap` elements.
        let dest = unsafe { std::slice::from_raw_parts_mut(buffer, cap) };
        dest[..n].copy_from_slice(&list[..n]);
        write_out(out_written, i32::try_from(n).unwrap_or(i32::MAX))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_enum_child_windows`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_enum_child_windows(
    parent: i64,
    buffer: *mut i64,
    capacity: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if parent == 0 || buffer.is_null() || !buffer.is_aligned() || capacity < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if out_written.is_null() || !out_written.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let list = enum_child_windows(parent);
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        let n = list.len().min(cap);
        // SAFETY: `buffer` is non-null, 8-byte aligned, and writable for `cap` elements.
        let dest = unsafe { std::slice::from_raw_parts_mut(buffer, cap) };
        dest[..n].copy_from_slice(&list[..n]);
        write_out(out_written, i32::try_from(n).unwrap_or(i32::MAX))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_window_text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_text(
    hwnd: i64,
    buffer: *mut u16,
    capacity: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if buffer.is_null() || !buffer.is_aligned() || capacity <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `buffer` is non-null, 2-byte aligned, and writable for `cap` elements.
        let slice = unsafe { std::slice::from_raw_parts_mut(buffer, cap) };
        let written = get_window_text_u16(hwnd, slice);
        write_out(out_written, written)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_class_name`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_class_name(
    hwnd: i64,
    buffer: *mut u16,
    capacity: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if buffer.is_null() || !buffer.is_aligned() || capacity <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let cap = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `buffer` is non-null, 2-byte aligned, and writable for `cap` elements.
        let slice = unsafe { std::slice::from_raw_parts_mut(buffer, cap) };
        let written = get_class_name_u16(hwnd, slice);
        write_out(out_written, written)?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Process, Thread, Timers & DIB Surfaces
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_win32_get_current_process`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_current_process(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        write_out(out_handle, get_current_process())?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_current_thread_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_current_thread_id(out_thread_id: *mut u32) -> i32 {
    ffi_guard(|| {
        write_out(out_thread_id, get_current_thread_id())?;
        Ok(())
    })
}

const fn ft_to_pod(ft: windows_sys::Win32::Foundation::FILETIME) -> VnWin32FileTime {
    VnWin32FileTime {
        low_date_time: ft.dwLowDateTime,
        high_date_time: ft.dwHighDateTime,
    }
}

/// Legacy ABI 2.1 `vn_win32_get_system_times`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_system_times(
    idle: *mut VnWin32FileTime,
    kernel: *mut VnWin32FileTime,
    user: *mut VnWin32FileTime,
) -> i32 {
    ffi_guard(|| {
        if idle.is_null()
            || !idle.is_aligned()
            || kernel.is_null()
            || !kernel.is_aligned()
            || user.is_null()
            || !user.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let (i, k, u) = get_system_times().map_err(to_status)?;
        write_out(idle, ft_to_pod(i))?;
        write_out(kernel, ft_to_pod(k))?;
        write_out(user, ft_to_pod(u))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_current_thread_times`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_current_thread_times(
    kernel: *mut VnWin32FileTime,
    user: *mut VnWin32FileTime,
) -> i32 {
    ffi_guard(|| {
        if kernel.is_null() || !kernel.is_aligned() || user.is_null() || !user.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let (k, u) = get_current_thread_times().map_err(to_status)?;
        write_out(kernel, ft_to_pod(k))?;
        write_out(user, ft_to_pod(u))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_process_times`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_process_times(
    process: i64,
    kernel: *mut VnWin32FileTime,
    user: *mut VnWin32FileTime,
) -> i32 {
    ffi_guard(|| {
        if process == 0
            || kernel.is_null()
            || !kernel.is_aligned()
            || user.is_null()
            || !user.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let (k, u) = get_process_times(process).map_err(to_status)?;
        write_out(kernel, ft_to_pod(k))?;
        write_out(user, ft_to_pod(u))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_process_memory_info`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_process_memory_info(
    process: i64,
    out_counters: *mut VnProcessMemoryCountersEx,
) -> i32 {
    ffi_guard(|| {
        if process == 0 || out_counters.is_null() || !out_counters.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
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
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_create_high_resolution_timer`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_create_high_resolution_timer(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let h = create_high_res_timer().map_err(to_status)?;
        write_out(out_handle, i64::try_from(h).unwrap_or(0))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_set_waitable_timer`.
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

/// Legacy ABI 2.1 `vn_win32_cancel_waitable_timer`.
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

/// Legacy ABI 2.1 `vn_win32_wait_for_any_of_two`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_wait_for_any_of_two(
    first: i64,
    second: i64,
    timeout_ms: u32,
    out_result: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_result.is_null() || !out_result.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let f = isize::try_from(first).map_err(|_| VnStatus::InvalidArg)?;
        let s = isize::try_from(second).map_err(|_| VnStatus::InvalidArg)?;
        let res = wait_for_any_of_two(f, s, timeout_ms).map_err(to_status)?;
        write_out(out_result, res)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_close_handle`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_close_handle(handle: i64) -> i32 {
    ffi_guard(|| {
        let h = isize::try_from(handle).map_err(|_| VnStatus::InvalidArg)?;
        if close_handle(h) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_get_screen_dc`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_screen_dc(out_dc: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_dc.is_null() || !out_dc.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let dc = get_screen_dc().map_err(to_status)?;
        write_out(out_dc, i64::try_from(dc).unwrap_or(0))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_gdi_create_dib_surface`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gdi_create_dib_surface(
    screen_dc: i64,
    width: i32,
    height: i32,
    out_surface: *mut VnDibSurface,
) -> i32 {
    ffi_guard(|| {
        if out_surface.is_null() || !out_surface.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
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
        )?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_gdi_destroy_dib_surface`.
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
        write_out(surface, VnDibSurface::default())?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Desktop Layer, Legacy Hook Slots, Files & Process Matching
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_win32_is_window_directly_above_desktop`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_is_window_directly_above_desktop(
    window: i64,
    out_is_above: *mut u8,
    out_required_anchor: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if out_is_above.is_null()
            || out_required_anchor.is_null()
            || !out_required_anchor.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let (above, anchor) = is_window_directly_above_desktop(window);
        write_out_bool(out_is_above, above)?;
        write_out(out_required_anchor, anchor)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_keyboard_hook_install`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_keyboard_hook_install(
    callback: usize,
    context: i64,
    out_slot: *mut i32,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_slot.is_null() || !out_slot.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        if !out_last_error.is_null() {
            write_out(out_last_error, 0)?;
        }
        match legacy_keyboard_hook_install(callback, context) {
            Ok(slot) => {
                write_out(out_slot, slot)?;
                Ok(())
            }
            Err((err, win32)) => {
                if !out_last_error.is_null() {
                    write_out(out_last_error, win32)?;
                }
                Err(to_status(err))
            }
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_keyboard_hook_uninstall`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_keyboard_hook_uninstall(slot_index: i32) -> i32 {
    ffi_guard(|| {
        legacy_keyboard_hook_uninstall(slot_index).map_err(to_status)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_win_event_hook_install`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_win_event_hook_install(
    event_min: u32,
    event_max: u32,
    callback: usize,
    context: i64,
    out_slot: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_slot.is_null() || !out_slot.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let slot = legacy_win_event_hook_install(event_min, event_max, callback, context)
            .map_err(to_status)?;
        write_out(out_slot, slot)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_win_event_hook_uninstall`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_win_event_hook_uninstall(slot_index: i32) -> i32 {
    ffi_guard(|| {
        legacy_win_event_hook_uninstall(slot_index).map_err(to_status)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_create_hard_link`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_create_hard_link(
    dest: *const u16,
    dest_len: i32,
    existing: *const u16,
    existing_len: i32,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let dest_u = read_u16_strict(dest, dest_len)?;
        let existing_u = read_u16_strict(existing, existing_len)?;
        let dest_nul = to_wide_nul_checked(dest_u)?;
        let existing_nul = to_wide_nul_checked(existing_u)?;
        if !out_last_error.is_null() {
            write_out(out_last_error, 0)?;
        }
        match create_hard_link(&dest_nul, &existing_nul) {
            Ok(()) => Ok(()),
            Err((err, win32)) => {
                if !out_last_error.is_null() {
                    write_out(out_last_error, win32)?;
                }
                Err(to_status(err))
            }
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_send_unicode_text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_send_unicode_text(
    text: *const u16,
    length: i32,
    out_sent: *mut i32,
    out_expected: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_strict(text, length)?;
        if out_sent.is_null()
            || !out_sent.is_aligned()
            || out_expected.is_null()
            || !out_expected.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let (sent, expected) = send_unicode_text_u16(units).map_err(to_status)?;
        write_out(out_sent, sent)?;
        write_out(out_expected, expected)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_process_image_path_equals`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_image_path_equals(
    process_id: u32,
    expected: *const u16,
    expected_length: i32,
    out_equal: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_strict(expected, expected_length)?;
        if out_equal.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let equal = process_image_path_equals_u16(process_id, units).map_err(to_status)?;
        write_out_bool(out_equal, equal)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_process_app_user_model_id_equals`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_process_app_user_model_id_equals(
    process_handle: i64,
    expected: *const u16,
    expected_length: i32,
    out_equal: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_strict(expected, expected_length)?;
        if process_handle == 0 || out_equal.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let h = isize::try_from(process_handle).map_err(|_| VnStatus::InvalidArg)?;
        let equal = process_app_user_model_id_equals_u16(h, units);
        write_out_bool(out_equal, equal)?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_file_create_delete_on_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_file_create_delete_on_close(
    path: *const u16,
    path_length: i32,
    out_handle: *mut i64,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_strict(path, path_length)?;
        let nul = to_wide_nul_checked(units)?;
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        if !out_last_error.is_null() {
            write_out(out_last_error, 0)?;
        }
        match create_delete_on_close_file(&nul) {
            Ok(h) => {
                write_out(out_handle, h as i64)?;
                Ok(())
            }
            Err((err, win32)) => {
                if !out_last_error.is_null() {
                    write_out(out_last_error, win32)?;
                }
                Err(to_status(err))
            }
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_find_window`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_find_window(
    class_name: *const u16,
    class_length: i32,
    out_hwnd: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_strict(class_name, class_length)?;
        let nul = to_wide_nul_checked(units)?;
        write_out(out_hwnd, find_window_by_class(&nul))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_send_message_timeout`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_send_message_timeout(
    hwnd: i64,
    message: u32,
    wparam: i64,
    lparam: i64,
    flags: u32,
    timeout_ms: u32,
    out_result: *mut i64,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if hwnd == 0 || out_result.is_null() || !out_result.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        if !out_last_error.is_null() {
            write_out(out_last_error, 0)?;
        }
        let wp = usize::try_from(wparam.cast_unsigned()).unwrap_or(0);
        let lp = isize::try_from(lparam).unwrap_or(0);
        let args = SendMessageTimeoutArgs {
            hwnd,
            message,
            wparam: wp,
            lparam: lp,
            flags,
            timeout_ms,
        };
        match send_message_timeout(args) {
            Ok(res) => {
                write_out(out_result, res as i64)?;
                Ok(())
            }
            Err((err, win32)) => {
                if !out_last_error.is_null() {
                    write_out(out_last_error, win32)?;
                }
                Err(to_status(err))
            }
        }
    })
}

/// Legacy ABI 2.1 `vn_shell_get_file_info_icon`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_shell_get_file_info_icon(
    path: *const u16,
    path_length: i32,
    file_attributes: u32,
    flags: u32,
    out_icon: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let units = read_u16_strict(path, path_length)?;
        let nul = to_wide_nul_checked(units)?;
        if out_icon.is_null() || !out_icon.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let hicon = get_file_info_icon_raw(&nul, file_attributes, flags).map_err(to_status)?;
        write_out(out_icon, hicon as i64)?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Additional Win32Interop Helpers Called by WindowAnimationPolicy / Win32Interop
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 `vn_win32_get_window_long`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_long(hwnd: i64, index: i32, out_value: *mut i32) -> i32 {
    ffi_guard(|| {
        write_out(out_value, get_window_long(hwnd, index))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_set_window_long`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_window_long(
    hwnd: i64,
    index: i32,
    value: i32,
    out_previous: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let prev = set_window_long(hwnd, index, value);
        if !out_previous.is_null() {
            write_out(out_previous, prev)?;
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_set_window_pos`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_window_pos(
    hwnd: i64,
    insert_after: i64,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> i32 {
    ffi_guard(|| {
        let pos_args = WindowPosArgs {
            hwnd,
            insert_after,
            x,
            y,
            cx,
            cy,
            flags,
        };
        if set_window_pos(pos_args) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_get_window_thread_process_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_window_thread_process_id(
    hwnd: i64,
    out_process_id: *mut u32,
    out_thread_id: *mut u32,
) -> i32 {
    ffi_guard(|| {
        let (tid, pid) = get_window_thread_process_id(hwnd);
        if !out_process_id.is_null() {
            write_out(out_process_id, pid)?;
        }
        if !out_thread_id.is_null() {
            write_out(out_thread_id, tid)?;
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_set_window_display_affinity`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_window_display_affinity(
    hwnd: i64,
    affinity: u32,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !out_last_error.is_null() {
            write_out(out_last_error, 0)?;
        }
        match set_window_display_affinity(hwnd, affinity) {
            Ok(()) => Ok(()),
            Err((err, win32)) => {
                if !out_last_error.is_null() {
                    write_out(out_last_error, win32)?;
                }
                Err(to_status(err))
            }
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_is_window_visible`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_is_window_visible(hwnd: i64, out_visible: *mut u8) -> i32 {
    ffi_guard(|| {
        write_out_bool(out_visible, is_window_visible(hwnd))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_delete_gdi_object`.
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

/// Legacy ABI 2.1 `vn_win32_destroy_icon`.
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

/// Legacy ABI 2.1 `vn_win32_monitor_from_point`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_monitor_from_point(
    x: i32,
    y: i32,
    flags: u32,
    out_monitor: *mut i64,
) -> i32 {
    ffi_guard(|| {
        write_out(out_monitor, monitor_from_point(x, y, flags))?;
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_win32_get_monitor_info`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_get_monitor_info(
    monitor: i64,
    out_info: *mut VnWin32MonitorInfo,
) -> i32 {
    ffi_guard(|| {
        if out_info.is_null() || !out_info.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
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
        )?;
        Ok(())
    })
}

/// Helper using `last_win32_error` if needed by callers.
#[must_use]
pub fn current_last_error() -> i32 {
    last_win32_error()
}
