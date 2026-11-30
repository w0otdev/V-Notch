//! Frozen ABI 2.1 legacy compatibility shims (`>4`-arg and UTF-16 signatures) for `Win32Interop`, hooks, and shell icons.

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
    SendMessageTimeoutArgs, WindowPosArgs, capture_screen_rect, create_delete_on_close_file,
    create_hard_link, find_window_by_class, get_class_name_u16, get_display_frequency,
    get_window_text_u16, last_win32_error, register_hotkey, send_message_timeout,
    send_unicode_text_u16, set_rounded_window_region, set_window_pos, win_event_hook_install,
};

use super::super::pods::{read_u16_strict, to_status, write_out, write_out_bool};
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
// Legacy UTF-16 & >4-Param Win32 Shims
// ---------------------------------------------------------------------------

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
        write_out(out_slot, -1)?;
        let slot =
            win_event_hook_install((event_min, event_max), callback, context).map_err(to_status)?;
        write_out(out_slot, slot)?;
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
        if units.is_empty()
            || units.len() > 65_536
            || out_sent.is_null()
            || !out_sent.is_aligned()
            || out_expected.is_null()
            || !out_expected.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        write_out(out_sent, 0)?;
        write_out(out_expected, 0)?;
        match send_unicode_text_u16(units) {
            Ok((sent, expected)) => {
                write_out(out_sent, sent)?;
                write_out(out_expected, expected)
            }
            Err((err, sent, expected)) => {
                write_out(out_sent, sent)?;
                write_out(out_expected, expected)?;
                Err(to_status(err))
            }
        }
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
        let args = SendMessageTimeoutArgs {
            hwnd,
            message,
            wparam: usize::try_from(wparam.cast_unsigned()).unwrap_or(0),
            lparam: isize::try_from(lparam).unwrap_or(0),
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
        if set_window_pos(WindowPosArgs {
            hwnd,
            insert_after,
            x,
            y,
            cx,
            cy,
            flags,
        }) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_register_hotkey`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_register_hotkey(
    hwnd: i64,
    id: i32,
    modifiers: u32,
    vk: u32,
    out_last_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if !out_last_error.is_null() {
            write_out(out_last_error, 0)?;
        }
        match register_hotkey(hwnd, id, modifiers, vk) {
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

/// Legacy ABI 2.1 `vn_win32_capture_screen_rect`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_capture_screen_rect(
    dest_dc: i64,
    width: i32,
    height: i32,
    source_dc: i64,
    src_x: i32,
    src_y: i32,
) -> i32 {
    ffi_guard(|| {
        if capture_screen_rect(dest_dc, source_dc, [width, height], [src_x, src_y]) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Legacy ABI 2.1 `vn_win32_set_rounded_window_region`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_win32_set_rounded_window_region(
    hwnd: i64,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    ellipse_width: i32,
    ellipse_height: i32,
) -> i32 {
    ffi_guard(|| {
        if set_rounded_window_region(
            hwnd,
            [left, top, right, bottom],
            [ellipse_width, ellipse_height],
        ) {
            Ok(())
        } else {
            Err(VnStatus::Fail)
        }
    })
}

/// Helper using `last_win32_error` if needed by callers.
#[must_use]
pub fn current_last_error() -> i32 {
    last_win32_error()
}
