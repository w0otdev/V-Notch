//! The edit HWND owns TSF/IME, undo, paste, word movement and UTF-16 selection.
//! Only the separate DirectWrite layer is presented to the compositor.
use crate::Result;
use std::{
    cell::Cell,
    io,
    ptr::null_mut,
    sync::{Arc, OnceLock},
};
use vnotch_core::platform::SpotlightKeyboardConfig;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_rust::{
    events::{EventQueue, ShellEvent},
    sys::m04::{hooks, win32_misc},
};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
        },
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::{
            Controls::{EM_GETSEL, EM_SETSEL},
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{
                GetCapture, ReleaseCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
            },
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                BringWindowToTop, CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow,
                EN_CHANGE, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN,
                GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW,
                GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, HTCLIENT,
                HTTRANSPARENT, HideCaret, IDC_ARROW, IDC_HAND, IDC_IBEAM, IsWindow, LoadCursorW,
                PostMessageW, RegisterClassW, SW_SHOW, SendMessageW, SetCursor,
                SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, WM_ACTIVATE,
                WM_APP, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_COPY,
                WM_DISPLAYCHANGE, WM_DPICHANGED, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
                WM_NCDESTROY, WM_NCHITTEST, WM_PASTE, WM_SETCURSOR, WM_SETTINGCHANGE,
                WM_SYSCOLORCHANGE, WM_THEMECHANGED, WNDCLASSW, WS_CHILD, WS_EX_LAYERED,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
            },
        },
    },
    core::w,
};
pub const WAKE: u32 = WM_APP + 201;
pub const INPUT: u32 = WAKE + 1;
pub const LOST: u32 = WAKE + 2;
pub const SCALE: u32 = WAKE + 3;
pub const HOTKEY: i32 = 0x564e;
pub const DISMISS: u32 = WAKE + 4;
pub const KEYS: u32 = WAKE + 5;
pub const COMPOSITION: u32 = WAKE + 6;
pub const CAPTURE_LOST: u32 = WAKE + 7;
pub const GLASS_FRAME: u32 = WAKE + 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorKind {
    #[default]
    Arrow = 0,
    IBeam = 1,
    Hand = 2,
}

fn cursor_resource(code: isize) -> windows_sys::core::PCWSTR {
    match code {
        1 => IDC_IBEAM,
        2 => IDC_HAND,
        _ => IDC_ARROW,
    }
}

struct SharedCursor(windows_sys::Win32::UI::WindowsAndMessaging::HCURSOR);

// SAFETY: Standard system cursors returned by `LoadCursorW(null_mut(), IDC_*)` are
// immutable process-global Win32 shared handles safe to read from any thread.
unsafe impl Send for SharedCursor {}
// SAFETY: Standard system cursors returned by `LoadCursorW(null_mut(), IDC_*)` are
// immutable process-global Win32 shared handles safe to read from any thread.
unsafe impl Sync for SharedCursor {}

fn cached_cursor(code: isize) -> windows_sys::Win32::UI::WindowsAndMessaging::HCURSOR {
    static CURSORS: [OnceLock<SharedCursor>; 3] = [const { OnceLock::new() }; 3];
    let index = match code {
        1 => 1,
        2 => 2,
        _ => 0,
    };
    CURSORS[index]
        .get_or_init(|| {
            // SAFETY: Standard system cursors (`LoadCursorW(null, IDC_*)`) are process-global
            // immutable shared handles that never require `DestroyCursor`.
            SharedCursor(unsafe { LoadCursorW(null_mut(), cursor_resource(code)) })
        })
        .0
}

static SPOTLIGHT_CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    owner: usize,
) -> LRESULT {
    // SAFETY: Subclass and parent HWND are on the same UI thread. IME sends
    // these synchronously, bypassing the preview's GetMessage loop.
    unsafe {
        match msg {
            WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
            WM_CHAR if w == 0x7F => return 0,
            WM_IME_STARTCOMPOSITION | WM_IME_ENDCOMPOSITION => {
                // Keys can already be queued ahead of the owner's notification.
                let active = isize::from(msg == WM_IME_STARTCOMPOSITION);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, active);
                PostMessageW(owner as HWND, COMPOSITION, 0, 0);
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(edit_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Post only owned integer messages. Never retain a pointer from lParam.
    unsafe {
        if msg == WM_SETCURSOR && u32::try_from(l & 0xffff) == Ok(HTCLIENT) {
            let kind = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            SetCursor(cached_cursor(kind));
            return 1;
        }
        let code = match msg {
            WM_CLOSE => DISMISS,
            WM_ACTIVATE if w.trailing_zeros() >= 16 => LOST,
            WM_CAPTURECHANGED => CAPTURE_LOST,
            WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_SYSCOLORCHANGE
            | WM_THEMECHANGED => SCALE,
            WM_COMMAND if w >> 16 == EN_CHANGE as usize => INPUT,
            _ => return DefWindowProcW(hwnd, msg, w, l),
        };
        PostMessageW(hwnd, code, 0, 0);
        0
    }
}
pub struct Host {
    pub hwnd: HWND,
    pub edit: HWND,
    registered: bool,
    hook: Option<i64>,
    previous_foreground: HWND,
    icon_applied: Cell<bool>,
    pub keys: Arc<EventQueue<ShellEvent>>,
}
impl Host {
    pub fn new(owner: HWND) -> Result<Self> {
        Self::editor(owner, false)
    }
    fn ensure_class_registered(
        instance: windows_sys::Win32::Foundation::HINSTANCE,
        name: windows_sys::core::PCWSTR,
    ) -> Result<()> {
        if SPOTLIGHT_CLASS_REGISTERED.get().is_some() {
            return Ok(());
        }
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: name,
            hCursor: cached_cursor(0),
            ..Default::default()
        };
        // SAFETY: Static class name and `proc` live for the process lifetime.
        unsafe {
            if RegisterClassW(&raw const class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS
            {
                return Err(io::Error::last_os_error().into());
            }
        }
        let _ = SPOTLIGHT_CLASS_REGISTERED.set(());
        Ok(())
    }

    fn popup(owner: HWND) -> Result<HWND> {
        let name = w!("VNotchNativeSpotlight");
        // SAFETY: Static strings and proc live for the process. Both HWNDs belong to this thread.
        unsafe {
            let instance = GetModuleHandleW(null_mut());
            Self::ensure_class_registered(instance, name)?;
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                name,
                w!("V-Notch Spotlight"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner,
                null_mut(),
                instance,
                null_mut(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            Ok(hwnd)
        }
    }

    fn new_host(hwnd: HWND) -> Self {
        Self {
            hwnd,
            edit: null_mut(),
            registered: false,
            hook: None,
            previous_foreground: null_mut(),
            icon_applied: Cell::new(false),
            keys: Arc::new(EventQueue::new(64, hwnd as isize, KEYS)),
        }
    }

    pub fn editor(owner: HWND, multiline: bool) -> Result<Self> {
        let hwnd = Self::popup(owner)?;
        // SAFETY: Both windows belong to this thread. Host releases its popup on any failure.
        unsafe {
            let instance = GetModuleHandleW(null_mut());
            let mut host = Self::new_host(hwnd);
            let edit_style = if multiline {
                ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN
            } else {
                0
            };
            host.edit = CreateWindowExW(
                0,
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | (ES_AUTOHSCROLL | edit_style).cast_unsigned(),
                150,
                32,
                600,
                30,
                hwnd,
                null_mut(),
                instance,
                null_mut(),
            );
            if host.edit.is_null() {
                return Err(io::Error::last_os_error().into());
            }
            if SetWindowSubclass(host.edit, Some(edit_proc), 1, hwnd as usize) == 0 {
                return Err("Spotlight edit subclass registration failed".into());
            }
            Ok(host)
        }
    }
    pub fn hotkey_registered(&self) -> bool {
        self.registered
    }

    pub fn composing(&self) -> bool {
        // SAFETY: This EDIT reserves its user data for the subclass's IME flag.
        unsafe { GetWindowLongPtrW(self.edit, GWLP_USERDATA) != 0 }
    }

    pub fn reset_composition(&self) {
        // SAFETY: The parked EDIT is still owned by this UI thread.
        unsafe { SetWindowLongPtrW(self.edit, GWLP_USERDATA, 0) };
    }

    fn register(&mut self, enabled: bool) -> Result<()> {
        if enabled && !self.registered && self.hook.is_none() {
            match win32_misc::register_hotkey(self.hwnd as i64, HOTKEY, 0x4001, 32) {
                Ok(()) => self.registered = true,
                Err((_, 1409)) => {}
                Err((e, _)) => return Err(e.into()),
            }
        }
        if !enabled && self.registered {
            if !win32_misc::unregister_hotkey(self.hwnd as i64, HOTKEY) {
                return Err(io::Error::last_os_error().into());
            }
            self.registered = false;
        }
        Ok(())
    }

    pub fn configure(&mut self, mode: Option<bool>) -> Result<()> {
        let enabled = mode.is_some();
        let open = mode.unwrap_or(false);
        self.register(enabled)?;
        if enabled && (!self.registered || open) {
            if let Some(h) = self.hook {
                hooks::set_keyboard_spotlight_config(
                    h,
                    1 | (u32::from(!self.registered) << 1) | (u32::from(open) << 2),
                )?;
            } else {
                self.hook = Some(hooks::install_keyboard_hook(
                    self.keys.clone(),
                    SpotlightKeyboardConfig {
                        enabled,
                        fallback: !self.registered,
                        open,
                        escape_session: 0,
                    },
                )?);
            }
        } else if let Some(h) = self.hook.take()
            && !hooks::destroy_input_hook(h)
        {
            return Err("Spotlight keyboard hook was already released".into());
        }
        Ok(())
    }
    pub fn set(&self, text: &str, select: bool) {
        let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
        // SAFETY: SetWindowTextW copies the string synchronously into our edit.
        unsafe {
            SetWindowTextW(self.edit, wide.as_ptr());
        }
        self.select(if select { 0 } else { wide.len() - 1 }, wide.len() - 1);
    }
    pub fn select(&self, a: usize, b: usize) {
        // SAFETY: EM_SETSEL arguments are indices, never pointers.
        unsafe {
            SendMessageW(
                self.edit,
                EM_SETSEL,
                a,
                isize::try_from(b).unwrap_or(isize::MAX),
            );
        }
    }
    pub fn read(&self) -> (String, (usize, usize)) {
        // SAFETY: The edit is UI-thread bound and the buffer includes the trailing NUL.
        let text = unsafe {
            let size = GetWindowTextLengthW(self.edit) + 1;
            let mut buf = vec![0; size.unsigned_abs() as usize];
            let n = GetWindowTextW(self.edit, buf.as_mut_ptr(), size);
            String::from_utf16_lossy(&buf[..n.unsigned_abs() as usize])
        };
        (text, self.selection())
    }
    pub fn selection(&self) -> (usize, usize) {
        let (mut start, mut end) = (0u32, 0u32);
        // SAFETY: Both indices stay writable until the synchronous edit message returns.
        unsafe {
            SendMessageW(
                self.edit,
                EM_GETSEL,
                &raw mut start as usize,
                &raw mut end as isize,
            );
        }
        (start as usize, end as usize)
    }
    pub fn copy_selection(&self) {
        // SAFETY: The editor remains live on the owner thread throughout dispatch.
        unsafe {
            SendMessageW(self.edit, WM_COPY, 0, 0);
        }
    }
    pub fn paste_clipboard(&self) {
        // SAFETY: The editor remains live on the owner thread throughout dispatch.
        unsafe {
            SendMessageW(self.edit, WM_PASTE, 0, 0);
        }
    }
    pub fn select_all(&self) {
        // SAFETY: EM_SETSEL with (0, -1) selects all editor contents on this thread.
        unsafe {
            SendMessageW(self.edit, EM_SETSEL, 0, -1);
        }
    }
    pub fn set_cursor(&self, kind: CursorKind) {
        let code = kind as isize;
        // SAFETY: Popup HWND reserves GWLP_USERDATA for its active cursor kind.
        unsafe {
            if GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) != code {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, code);
            }
            SetCursor(cached_cursor(code));
        }
    }
    pub fn delete_prev_word(&self) -> bool {
        let (text, (start, end)) = self.read();
        let (cut_from, cut_to) = if start == end {
            let from = prev_word_start_utf16(&text, end);
            if from == end {
                return false;
            }
            (from, end)
        } else {
            (start.min(end), start.max(end))
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        let clamped_from = cut_from.min(units.len());
        let clamped_to = cut_to.min(units.len());
        let mut next = Vec::with_capacity(units.len() - (clamped_to - clamped_from));
        next.extend_from_slice(&units[..clamped_from]);
        next.extend_from_slice(&units[clamped_to..]);
        let updated = String::from_utf16_lossy(&next);
        self.set(&updated, false);
        self.select(clamped_from, clamped_from);
        true
    }
    pub fn capture_previous_foreground(&mut self) {
        // SAFETY: GetForegroundWindow is a read-only Win32 query.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() && fg != self.hwnd && fg != self.edit {
            self.previous_foreground = fg;
        }
    }
    pub fn restore_previous_foreground(&mut self) {
        let previous = std::mem::replace(&mut self.previous_foreground, null_mut());
        if previous.is_null() || previous == self.hwnd {
            return;
        }
        // SAFETY: Restores activation only while our own popup owns foreground.
        unsafe {
            if GetForegroundWindow() == self.hwnd && IsWindow(previous) != 0 {
                SetForegroundWindow(previous);
            }
        }
    }
    pub fn track_leave(&self) -> Result<()> {
        let mut track = TRACKMOUSEEVENT {
            cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>())?,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: Win32 reads the stack descriptor synchronously on the UI thread.
        if unsafe { TrackMouseEvent(&raw mut track) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }
    pub fn captured(&self) -> bool {
        // SAFETY: GetCapture compares HWNDs on the calling thread.
        unsafe { GetCapture() == self.hwnd }
    }
    pub fn release_capture(&self) {
        if self.captured() {
            // SAFETY: Release only this popup's capture, never the owner's.
            unsafe {
                ReleaseCapture();
            }
        }
    }
    pub fn show(&self) {
        if !self.icon_applied.replace(true) {
            crate::shell_icon_cache::apply_window_icon(self.hwnd.cast());
        }
        // SAFETY: Both handles are owned by this host on the calling thread.
        // AttachThreadInput is balanced before returning.
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            let fg = GetForegroundWindow();
            let this_tid = GetCurrentThreadId();
            let fg_tid = if !fg.is_null() && fg != self.hwnd {
                GetWindowThreadProcessId(fg, null_mut())
            } else {
                0
            };
            let attached =
                fg_tid != 0 && fg_tid != this_tid && AttachThreadInput(this_tid, fg_tid, 1) != 0;
            BringWindowToTop(self.hwnd);
            SetForegroundWindow(self.hwnd);
            if attached {
                AttachThreadInput(this_tid, fg_tid, 0);
            }
            SetFocus(self.edit);
            HideCaret(self.edit);
        }
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.keys.set_target_hwnd(0);
        let _ = self.configure(None);
        // SAFETY: Destroying the parent also releases its edit.
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}
pub fn monitor() -> Result<(POINT, u32)> {
    // SAFETY: Both output structs and DPI scalars live for these synchronous calls.
    unsafe {
        let mut point = POINT::default();
        GetCursorPos(&raw mut point);
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>())?,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &raw mut info) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let (mut x, mut y) = (96u32, 96u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y) != 0 || x == 0 {
            x = 96;
        }
        Ok((position(info.rcWork, x), x))
    }
}
fn position(work: RECT, dpi: u32) -> POINT {
    let scale = f64::from(dpi) / 96.;
    POINT {
        x: work.left + (work.right - work.left - round_to_i32_ties_even(968. * scale)) / 2,
        y: work.top
            + round_to_i32_ties_even((72. * scale).max(0.18 * f64::from(work.bottom - work.top)))
            - round_to_i32_ties_even(16. * scale),
    }
}

fn char_class(ch: char) -> u8 {
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        2
    }
}

pub fn word_bounds_utf16(text: &str, pos: usize) -> (usize, usize) {
    let items: Vec<(usize, usize, u8)> = text
        .chars()
        .scan(0usize, |off, ch| {
            let start = *off;
            *off += ch.len_utf16();
            Some((start, *off, char_class(ch)))
        })
        .collect();
    if items.is_empty() {
        return (0, 0);
    }
    let idx = items
        .iter()
        .position(|&(_, end, _)| pos < end)
        .unwrap_or(items.len() - 1);
    let kind = items[idx].2;
    let mut lo = idx;
    while lo > 0 && items[lo - 1].2 == kind {
        lo -= 1;
    }
    let mut hi = idx;
    while hi + 1 < items.len() && items[hi + 1].2 == kind {
        hi += 1;
    }
    (items[lo].0, items[hi].1)
}

pub fn prev_word_start_utf16(text: &str, pos: usize) -> usize {
    let items: Vec<(usize, usize, u8)> = text
        .chars()
        .scan(0usize, |off, ch| {
            let start = *off;
            *off += ch.len_utf16();
            Some((start, *off, char_class(ch)))
        })
        .collect();
    let mut idx = items
        .iter()
        .take_while(|&&(start, _, _)| start < pos)
        .count();
    while idx > 0 && items[idx - 1].2 == 0 {
        idx -= 1;
    }
    if idx == 0 {
        return 0;
    }
    let kind = items[idx - 1].2;
    while idx > 0 && items[idx - 1].2 == kind {
        idx -= 1;
    }
    items.get(idx).map_or(0, |&(start, _, _)| start)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn word_bounds_and_ctrl_backspace_handle_unicode_and_punctuation() -> Result<()> {
        let sample = "hello  tiếng_việt! 🦀";
        assert_eq!(word_bounds_utf16(sample, 2), (0, 5));
        assert_eq!(word_bounds_utf16(sample, 10), (7, 17));
        assert_eq!(prev_word_start_utf16(sample, 7), 0);
        assert_eq!(prev_word_start_utf16(sample, 17), 7);
        let host = Host::new(null_mut())?;
        host.set("alpha beta  ", false);
        assert!(host.delete_prev_word());
        assert_eq!(host.read(), ("alpha ".into(), (6, 6)));
        assert!(host.delete_prev_word());
        assert_eq!(host.read(), (String::new(), (0, 0)));
        Ok(())
    }
    #[test]
    fn cursor_monitor_has_negative_origin() {
        for dpi in [96, 120, 144] {
            let p = position(
                RECT {
                    left: -1920,
                    top: -80,
                    right: 0,
                    bottom: 920,
                },
                dpi,
            );
            assert_eq!(p.x, -960 - 484 * dpi as i32 / 96);
            assert_eq!(p.y, 100 - 16 * dpi as i32 / 96);
        }
    }
    #[test]
    fn native_edit_preserves_unicode_selection() -> Result<()> {
        let host = Host::new(null_mut())?;
        host.set("Tiếng Việt 🦀", true);
        assert_eq!(host.read(), ("Tiếng Việt 🦀".into(), (0, 13)));
        host.select(6, 10);
        assert_eq!(host.selection(), (6, 10));
        assert_eq!(host.read().1, host.selection());
        Ok(())
    }

    #[test]
    fn host_defers_window_icon_and_caches_cursors() -> Result<()> {
        let host = Host::new(null_mut())?;
        assert!(!host.icon_applied.get());
        assert_eq!(cached_cursor(0), cached_cursor(0));
        assert_eq!(cached_cursor(1), cached_cursor(1));
        assert_eq!(cached_cursor(2), cached_cursor(2));
        assert!(SPOTLIGHT_CLASS_REGISTERED.get().is_some());
        Ok(())
    }
}
