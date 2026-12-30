use super::super::{Surface, keyboard_win32::with_ime_context};
use super::keyboard::KeyboardState;
use crate::settings_editor::Editor;
use crate::settings_view::SettingsView;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};

pub(super) const CFS_POINT: u32 = 0x0002;
const NI_COMPOSITIONSTR: u32 = 0x0015;
const CPS_CANCEL: u32 = 0x0004;

#[repr(C)]
pub(super) struct CompositionForm {
    pub(super) style: u32,
    pub(super) current_pos: POINT,
    pub(super) area: RECT,
}

#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmSetCompositionWindow(
        himc: *mut std::ffi::c_void,
        lpcompform: *const CompositionForm,
    ) -> i32;
    fn ImmNotifyIME(himc: *mut std::ffi::c_void, dwaction: u32, dwindex: u32, dwvalue: u32) -> i32;
}

impl KeyboardState {
    pub(super) fn cancel_ime_composition(&mut self, hwnd: HWND) {
        let was_composing = std::mem::take(&mut self.composing);
        self.high_surrogate = None;
        if !was_composing || hwnd.is_null() {
            return;
        }
        // SAFETY: The current thread holds the input context until cancellation returns.
        let _ = with_ime_context(hwnd, |himc| unsafe {
            ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
        });
    }
}

impl Surface<SettingsView> {
    pub(super) fn sync_ime_position(&mut self, hwnd: HWND, editor: &Editor) {
        if hwnd.is_null() {
            return;
        }
        let Ok(Some((x, y))) = self.renderer.ime_caret_point(editor) else {
            return;
        };
        let px = |v: f64| vnotch_core::platform::round_to_i32_ties_even(v * self.scale);
        let form = CompositionForm {
            style: CFS_POINT,
            current_pos: POINT { x: px(x), y: px(y) },
            area: RECT::default(),
        };
        // SAFETY: The composition form remains initialized while the IME context is borrowed.
        let _ = with_ime_context(hwnd, |himc| unsafe {
            ImmSetCompositionWindow(himc, &raw const form);
        });
    }
}
