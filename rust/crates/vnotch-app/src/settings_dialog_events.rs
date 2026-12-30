use super::super::{RELEASE, REPOSITION, Result};
use super::DialogEvents;
use super::Interaction;
use super::pointer::ClickStreak;
use super::{
    CANCEL, DEVICES_CHANGED, Dialog, Effect, FOCUS_GAINED, IME_END, IME_RESET, IME_START,
    SIZE_MOVE_END, bounds, monitor_work, surface,
};
use crate::settings_editor::{Action, List, Section};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, TranslateMessage, WM_CHAR, WM_CLOSE, WM_CONTEXTMENU, WM_DEVICECHANGE,
    WM_DISPLAYCHANGE, WM_EXITSIZEMOVE, WM_IME_CHAR, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SETTINGCHANGE, WM_TIMER,
};

fn is_blocked_while_closing(message: u32) -> bool {
    matches!(
        message,
        CANCEL
            | RELEASE
            | DEVICES_CHANGED
            | REPOSITION
            | IME_START
            | IME_END
            | IME_RESET
            | FOCUS_GAINED
            | WM_CLOSE
            | WM_TIMER
            | WM_LBUTTONDOWN
            | windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK
            | WM_LBUTTONUP
            | WM_RBUTTONUP
            | WM_CONTEXTMENU
            | WM_MOUSEMOVE
            | WM_MOUSEWHEEL
            | super::super::WM_MOUSELEAVE
            | WM_KEYDOWN
            | windows_sys::Win32::UI::WindowsAndMessaging::WM_SYSKEYDOWN
            | WM_CHAR
            | WM_IME_CHAR
            | WM_IME_STARTCOMPOSITION
            | WM_IME_ENDCOMPOSITION
    )
}

impl Dialog {
    pub(super) fn forward_message(msg: &MSG) -> Effect {
        // SAFETY: The UI thread dispatches a valid MSG whose storage lives through both calls.
        unsafe {
            TranslateMessage(msg);
            DispatchMessageW(msg);
        }
        Effect::None
    }
}

impl DialogEvents<'_> {
    pub(super) fn process_input(
        &mut self,
        (msg, now): (&MSG, f64),
        (store, view): (&crate::settings::Preferences, &super::super::MainView),
        (tooltip, inspector_reduced): (Option<&mut super::super::Tooltip>, bool),
    ) -> Result<Effect> {
        let before = self.input.motion_state();
        let was_usage = self.input.editor.section == Section::AiUsage;
        let effect = self.event(msg, store, view)?;
        if !was_usage && self.input.editor.section == Section::AiUsage && tooltip.is_some() {
            self.input.seed_usage(view);
        }
        self.input.prime_nav_clock(before, now);
        if matches!(msg.message, WM_SETTINGCHANGE | REPOSITION | WM_LBUTTONDOWN) {
            self.input.ui.surface.renderer.reduced_motion =
                super::super::reduce_motion(view) || inspector_reduced;
        }
        self.input.pointer_input().nav_input(msg, view)?;
        let controls_changed = self.input.pointer_input().control_input(msg)?;
        let badge_changed = self.input.hover_feedback((msg, now), store, tooltip);
        if (self.input.pointer_input().update_icon_input(msg)? || controls_changed || badge_changed)
            && matches!(effect, Effect::None)
        {
            self.painter().paint(false)?;
        }
        Ok(effect)
    }

    pub(super) fn event(
        &mut self,
        msg: &MSG,
        store: &crate::settings::Preferences,
        view: &super::super::MainView,
    ) -> Result<Effect> {
        if self.input.ui.motion.closing {
            if !is_blocked_while_closing(msg.message) {
                // SAFETY: Non-input system messages still route to the dialog window procedure.
                unsafe { DispatchMessageW(msg) };
            }
            return Ok(Effect::None);
        }
let point=self.prepare_input(msg);
        match msg.message {
            WM_TIMER => return self.timer_event(msg, store, view),
            DEVICES_CHANGED => self.device_panel().devices_changed(WM_DEVICECHANGE)?,
            REPOSITION => {
                if msg.wParam != 0 {
                    self.device_panel().devices_changed(WM_DISPLAYCHANGE)?;
                }
                let mut next = surface(self.input.hwnd, monitor_work(bounds(self.input.hwnd)?)?)?;
                next.renderer
                    .resume_motion(&mut self.input.ui.surface.renderer);
                self.input.ui.surface = next;
            }

            _ => {if let Some(effect)=self.focus_event(msg){return Ok(effect);}return self.input_event(msg, point, store);},
        }
        Ok(Effect::Paint)
    }

    fn focus_event(&mut self,msg:&MSG)->Option<Effect> {
    match msg.message{            IME_START => {
                    self.input.ui.keyboard.composing = true;
                    self.input
                        .ui
                        .surface
                        .sync_ime_position(self.input.hwnd, self.input.editor);
                    Some(Effect::None)
                }
                WM_IME_STARTCOMPOSITION => {
                    self.input.ui.keyboard.composing = true;
                    self.input
                        .ui
                        .surface
                        .sync_ime_position(self.input.hwnd, self.input.editor);
                    // SAFETY: Forward to DefWindowProcW so Windows manages the IME UI.
                    unsafe {
                        DispatchMessageW(msg);
                    }
                    Some(Effect::None)
                }
                WM_IME_ENDCOMPOSITION => {
                    self.input.ui.keyboard.composing = false;
                    self.input.ui.keyboard.high_surrogate = None;
                    // SAFETY: Forward to DefWindowProcW so Windows closes the IME UI.
                    unsafe {
                        DispatchMessageW(msg);
                    }
                    Some(Effect::None)
                }
                FOCUS_GAINED | WM_SETFOCUS => {
                    self.input.ui.timers.window_focused = true;
                    self.input.text().sync_caret_timer(true);
                    Some(Effect::Paint)
                }
                IME_END | IME_RESET | WM_KILLFOCUS => {
                    self.input.ui.keyboard.composing = false;
                    self.input.ui.keyboard.high_surrogate = None;
                    if msg.message != IME_END {
                        return Some(self.input.handle_focus_loss());
                    }
                    Some(Effect::None)
                }
    _=>None,}
    }

    fn prepare_input(&mut self,msg:&MSG)->(f64,f64) {
            use windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK;
            let [x0, x1, y0, y1, ..] = msg.lParam.to_le_bytes();
            let scale = self.input.ui.surface.scale;
            let point = (
                f64::from(i16::from_le_bytes([x0, x1])) / scale,
                f64::from(i16::from_le_bytes([y0, y1])) / scale,
            );
            let point = self
                .input
                .ui
                .surface
                .renderer
                .entrance_point(point)
                .unwrap_or((-1.0, -1.0));
            if matches!(
                msg.message,
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_KEYDOWN | WM_CHAR
            ) {
                self.input.ui.timers.window_focused = true;
            }
            if matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
                self.input.ui.surface.renderer.set_shadow_hold(true);
            }
            if matches!(msg.message, WM_KEYDOWN | WM_CHAR) && !self.input.ui.keyboard.composing {
                self.input.ui.pointer.click_streak = ClickStreak::default();
            }
    point
    }

    pub(super) fn input_event(
        &mut self,
        msg: &MSG,
        point: (f64, f64),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDBLCLK, WM_SYSKEYDOWN};
        match msg.message {
_ if self.blocks_input(msg)=>Ok(Effect::None),
            CANCEL | WM_CLOSE => {
                self.input
                    .ui
                    .keyboard
                    .cancel_ime_composition(self.input.hwnd);
                Ok(Effect::Close)
            }
            WM_LBUTTONDBLCLK
                if let Some((_, Action::Priority(List::Lyrics, source))) =
                    self.input.ui.surface.renderer.hit(point) =>
            {
Ok(self.move_lyrics_provider(source))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.keys().key_event(msg, store),
            WM_CHAR => self.keys().character_event(msg),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                self.mouse()
                    .button_down(point, msg.message == WM_LBUTTONDBLCLK, store)
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => self.input.context_event(msg, point),
            WM_MOUSEMOVE | super::super::WM_MOUSELEAVE => self.input.move_event(msg, point),

            _ => self.mouse_release_or_wheel(msg,point,store),
        }
    }

    fn mouse_release_or_wheel(&mut self,msg:&MSG,point:(f64,f64),store:&crate::settings::Preferences)->Result<Effect> {
    match msg.message{            WM_EXITSIZEMOVE | SIZE_MOVE_END => {
                    self.input.ui.surface.renderer.set_shadow_hold(false);
                    Ok(Effect::None)
                }
                WM_LBUTTONUP | RELEASE => {
                    if msg.message == WM_LBUTTONUP {
                        self.input.ui.surface.renderer.set_shadow_hold(false);
                    }
                    self.mouse().release(msg, point, store)
                }
                WM_MOUSEWHEEL => {
                    let scale = self.input.ui.surface.scale;
                    self.input.pointer_input().handle_wheel(msg, scale)
                }
    _=>Ok(Dialog::forward_message(msg)),}
    }

    fn move_lyrics_provider(&mut self,source:usize)->Effect {
                    let target = if source == 0 { 1 } else { source - 1 };
                    self.input.editor.edit(
                        Action::Move {
                            list: List::Lyrics,
                            source,
                            target,
                        },
                        0.0,
                    );
                    self.input.editor.input.keyboard_focus =
                        self.input.ui.surface.renderer.lyrics_row(target);
                    Effect::Preview
    
    }

    fn blocks_input(&self,msg:&MSG)->bool {
            use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDBLCLK, WM_SYSKEYDOWN};
    (self.work.jobs.transfer.is_some() || self.input.editor.saving())
                    && matches!(
                        msg.message,
                        CANCEL
                            | WM_CLOSE
                            | WM_LBUTTONDOWN
                            | WM_LBUTTONDBLCLK
                            | WM_RBUTTONUP
                            | WM_CONTEXTMENU
                            | WM_KEYDOWN
                            | WM_SYSKEYDOWN
                            | WM_CHAR
                            | WM_MOUSEWHEEL
                    )
    
    }
}

impl Interaction<'_> {
    pub(super) fn hover_feedback(
        &mut self,
        (msg, now): (&MSG, f64),
        store: &crate::settings::Preferences,
        tooltip: Option<&mut super::super::Tooltip>,
    ) -> bool {
        let mut badge_changed = false;
        if msg.message == WM_MOUSEMOVE {
            let raw = super::super::unpack(msg.lParam.cast_unsigned());
            let pt = (
                f64::from(raw.x) / self.ui.surface.scale,
                f64::from(raw.y) / self.ui.surface.scale,
            );
            let mapped = self.ui.surface.renderer.entrance_point(pt);
            self.pointer_input().update_cursor(mapped);
            if let Some(tooltip) = tooltip {
                let tip = mapped.and_then(|p| self.pointer_input().discord_tooltip(p));
                tooltip.hover(tip, now);
            }
            if let Some(p) = mapped
                && let Some(key) = self.ui.surface.renderer.setting_badge_at(self.editor, p)
            {
                badge_changed = self.dismiss_setting_badge(store, key);
            }
        } else if msg.message == super::super::WM_MOUSELEAVE {
            self.pointer_input().update_cursor(None);
            if let Some(tooltip) = tooltip {
                tooltip.hide();
            }
        } else if matches!(
            msg.message,
            WM_LBUTTONDOWN | WM_CLOSE | CANCEL | WM_KILLFOCUS | IME_RESET
        ) && let Some(tooltip) = tooltip
        {
            tooltip.hide();
        }
        badge_changed
    }
}
