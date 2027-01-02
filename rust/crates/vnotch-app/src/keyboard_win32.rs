use crate::text_field::Modifiers;
use std::ffi::c_void;
use std::ptr;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
};

const GCS_COMPSTR: u32 = 0x0008;

pub(super) fn alt_down() -> bool {
    // SAFETY: Read the Alt key state for the current input message.
    unsafe { GetKeyState(i32::from(VK_MENU)) < 0 }
}

pub(super) fn modifiers() -> Modifiers {
    // SAFETY: Reads only the modifier bits for the current UI message.
    unsafe {
        Modifiers {
            control: GetKeyState(i32::from(VK_CONTROL)) < 0,
            shift: GetKeyState(i32::from(VK_SHIFT)) < 0,
        }
    }
}

pub(super) fn hotkey_modifiers() -> u32 {
    let keys = modifiers();
    // SAFETY: The UI thread reads key state for the current keyboard message.
    let win = unsafe { GetKeyState(i32::from(VK_LWIN)) < 0 || GetKeyState(i32::from(VK_RWIN)) < 0 };
    (u32::from(keys.control) * MOD_CONTROL)
        | (u32::from(keys.shift) * MOD_SHIFT)
        | (u32::from(alt_down()) * MOD_ALT)
        | (u32::from(win) * MOD_WIN)
}

pub(super) fn decode_character(pending: &mut Option<u16>, value: usize) -> Option<char> {
    let unit = u16::try_from(value).ok()?;
    if (0xd800..=0xdbff).contains(&unit) {
        *pending = Some(unit);
        return None;
    }
    let high = pending.take();
    if (0xdc00..=0xdfff).contains(&unit) {
        return char::decode_utf16([high?, unit]).next()?.ok();
    }
    char::from_u32(u32::from(unit))
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetContext(hwnd: HWND) -> *mut c_void;
    fn ImmGetCompositionStringW(
        himc: *mut c_void,
        dwindex: u32,
        lpbuf: *mut c_void,
        dwbuflen: u32,
    ) -> i32;
    fn ImmReleaseContext(hwnd: HWND, himc: *mut c_void) -> i32;
}

pub(super) fn with_ime_context<T>(
    hwnd: HWND,
    use_context: impl FnOnce(*mut c_void) -> T,
) -> Option<T> {
    struct Context {
        hwnd: HWND,
        himc: *mut c_void,
    }

    impl Drop for Context {
        fn drop(&mut self) {
            // SAFETY: This guard pairs the acquired context with its original window on the same thread.
            unsafe {
                ImmReleaseContext(self.hwnd, self.himc);
            }
        }
    }

    if hwnd.is_null() {
        return None;
    }
    // SAFETY: The non-null window belongs to this thread. The guard releases any acquired context.
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_null() {
        return None;
    }
    let context = Context { hwnd, himc };
    Some(use_context(context.himc))
}

pub(super) fn read_ime_preedit(hwnd: HWND) -> String {
    // SAFETY: The borrowed input context stays live and the byte count is bounded by the UTF-16 buffer capacity.
    with_ime_context(hwnd, |himc| unsafe {
        let byte_len = ImmGetCompositionStringW(himc, GCS_COMPSTR, ptr::null_mut(), 0);
        if byte_len > 0 && byte_len <= 1024 {
            let units = usize::try_from(byte_len).unwrap_or(0) / 2;
            let mut buf = vec![0u16; units];
            let bytes = u32::try_from(units * 2).unwrap_or(0);
            let got = ImmGetCompositionStringW(himc, GCS_COMPSTR, buf.as_mut_ptr().cast(), bytes);
            let count = usize::try_from(got.max(0)).unwrap_or(0) / 2;
            String::from_utf16_lossy(&buf[..count.min(buf.len())])
        } else {
            String::new()
        }
    })
    .unwrap_or_default()
}
