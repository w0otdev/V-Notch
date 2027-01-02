use super::{CAPTURE_LOST, DISMISS, DISPLAY_CHANGED, FOCUS_LOST};
use crate::Result;
use crate::translation_models::view::Hit;
use std::cell::Cell;
use std::{io, ptr};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_rust::sys::m04::win32_misc as win;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetWindowLongPtrW, GetWindowRect,
    HTCLIENT, HTTRANSPARENT, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, LoadCursorW,
    PostMessageW, RegisterClassW, SetCursor, WM_CAPTURECHANGED, WM_CLOSE, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_KILLFOCUS, WM_NCHITTEST, WM_SETCURSOR, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_sys::core::w;

pub(super) fn inside_surface(bounds: RECT, dpi: u32, offset: i32, POINT { x, y }: POINT) -> bool {
    let margin = round_to_i32_ties_even((26. * f64::from(dpi) / 96.).round());
    x >= bounds.left + margin + offset
        && x < bounds.right - margin + offset
        && y >= bounds.top + margin
        && y < bounds.bottom - margin
}

thread_local! {
    static TRANSLATION_CURSOR: Cell<u8> = const { Cell::new(0) };
}

pub(super) fn cursor_for_hit(hit: Option<Hit>) -> u8 {
    match hit {
        None => 0,
        Some(Hit::Output) => 2,
        Some(Hit::Drag) => 3,
        Some(_) => 1,
    }
}

fn cursor_resource(code: u8) -> *const u16 {
    match code {
        1 => IDC_HAND,
        2 => IDC_IBEAM,
        3 => IDC_SIZEALL,
        _ => IDC_ARROW,
    }
}

pub(super) fn apply_cursor(code: u8) {
    if TRANSLATION_CURSOR.replace(code) != code {
        // SAFETY: Standard system cursor resource on the UI thread.
        unsafe {
            SetCursor(LoadCursorW(ptr::null_mut(), cursor_resource(code)));
        }
    }
}

unsafe fn nchittest(hwnd: HWND, l: LPARAM) -> Option<LRESULT> {
    let mut bounds = RECT::default();
    let point = super::super::unpack(l.cast_unsigned());
    // SAFETY: Caller invokes this from the popup WndProc on its UI thread.
    unsafe {
        let offset = i32::try_from(GetWindowLongPtrW(hwnd, GWLP_USERDATA)).unwrap_or_default();
        if GetWindowRect(hwnd, &raw mut bounds) != 0
            && !inside_surface(bounds, super::super::GetDpiForWindow(hwnd), offset, point)
        {
            return Some(HTTRANSPARENT as LRESULT);
        }
    }
    None
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Forward the original parameters. Close must be animated from the host pump.
    unsafe {
        match msg {
            WM_SETCURSOR if u32::try_from(l & 0xffff) == Ok(HTCLIENT) => {
                let res = cursor_resource(TRANSLATION_CURSOR.get());
                SetCursor(LoadCursorW(ptr::null_mut(), res));
                return 1;
            }
            WM_NCHITTEST => {
                if let Some(hit) = nchittest(hwnd, l) {
                    return hit;
                }
            }
            WM_CLOSE => {
                PostMessageW(hwnd, DISMISS, 0, 0);
                return 0;
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                PostMessageW(hwnd, DISPLAY_CHANGED, 0, 0);
            }
            WM_CAPTURECHANGED => {
                PostMessageW(hwnd, CAPTURE_LOST, 0, 0);
            }
            WM_KILLFOCUS => {
                PostMessageW(hwnd, FOCUS_LOST, 0, 0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}
pub(super) fn work_area(monitor: i64) -> Result<RECT> {
    let work = win::get_monitor_info(monitor)?.rcWork;
    Ok(RECT {
        left: work.left,
        top: work.top,
        right: work.right,
        bottom: work.bottom,
    })
}
pub(super) fn create(owner: HWND) -> Result<HWND> {
    // SAFETY: Class strings are static, owner is a live UI-thread window.
    unsafe {
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            hInstance: GetModuleHandleW(ptr::null()),
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(ptr::null_mut(), IDC_ARROW),
            lpszClassName: w!("VNotchNativeTranslation"),
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(1410) {
                return Err(err.into());
            }
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.lpszClassName,
            w!("V-Notch"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            owner,
            ptr::null_mut(),
            class.hInstance,
            ptr::null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(hwnd)
    }
}
