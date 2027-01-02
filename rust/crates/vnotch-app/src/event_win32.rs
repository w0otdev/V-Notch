use super::{
    BLUR, DEFERRED_STARTUP, DeferredStartup, Duration, GLASS_FRAME, MSG, NotchView, POWER_CHANGED,
    Preview, QUOTA_PREVIEW, REPOSITION, RESTORE_ANCHOR, RESUME, Result, SESSION_CHANGE,
    SPI_SETWORKAREA, Surface, TIMER, WINDOW_INPUT, WM_CHAR, WM_SETTINGCHANGE, WM_TIMER,
    WM_VNOTCH_WAKE, WPARAM, desktop_layer, step_ime_state, visibility,
};

fn desktop_event(host: &mut Preview, msg: &MSG) -> Result<Option<bool>> {
    if msg.message == DEFERRED_STARTUP {
        return DeferredStartup::handle(host, msg.wParam).map(Some);
    }
    if matches!(msg.message, WM_SETTINGCHANGE | super::TEXT_SCALE_CHANGED) {
        host.refresh_motion();
        host.surface.renderer.refresh_glass_access();
        if msg.wParam == SPI_SETWORKAREA as usize
            || host.surface_dpi()? != host.surface.renderer.dpi
        {
            reposition(host, true)?;
        }
        return Ok(Some(true));
    }
    if msg.message == super::CANVAS_FRAME {
        return Ok(Some(
            !host.clock.animating() && host.view.playback.video.frame_pending(),
        ));
    }
    if msg.message == GLASS_FRAME {
        if host.clock.coalesce_glass(&host.view.settings) {
            host.workers.glass.mark_dirty();
            return Ok(Some(false));
        }
        return Ok(Some(host.receive_glass()));
    }
    if msg.message == QUOTA_PREVIEW && !host.probe {
        host.quotas
            .preview(msg.wParam, msg.lParam, crate::usage_view::now_seconds()?);
        return Ok(Some(true));
    }
    Ok(None)
}

fn handle_ime(host: &mut Preview, msg: &MSG) -> bool {
    let mut composing = WINDOW_INPUT.with(|input| input.composing.get());
    let gated = step_ime_state(&mut composing, msg.message, msg.wParam);
    WINDOW_INPUT.with(|input| input.composing.set(composing));
    if gated {
        super::WindowInput::dispatch(host.hwnd, &mut host.clipboard, msg);
    }
    gated
}

fn shell_timer(host: &mut Preview, wparam: WPARAM, ms: i64) -> Result<Option<bool>> {
    match wparam {
        visibility::POLL => Ok(Some(host.check_visibility(ms)?)),
        desktop_layer::SHELL_LAYER_TIMER => {
            host.z_order().check_shell_layer(ms);
            Ok(Some(false))
        }
        desktop_layer::ZORDER_BURST_TIMER => {
            host.z_order().tick_zorder_burst(ms);
            Ok(Some(false))
        }
        _ => Ok(None),
    }
}

fn shortcut(host: &mut Preview, msg: &MSG, now: f64, ms: i64) -> Result<bool> {
    use crate::tray_hotkey::Shortcut;
    if host.invisible_shortcut.matches(msg.wParam, msg.lParam) {
        if host.panels.system_menu_open() {
            host.dismiss_system_menu(now);
        }
        return host.toggle_invisible(now);
    }
    match host.shortcuts.action(msg.wParam, msg.lParam) {
        Some(Shortcut::Microphone) => {
            crate::mixer_worker::toggle_microphone();
            Ok(false)
        }
        Some(Shortcut::Clipboard) => host.clipboard_shortcut(now, ms),
        Some(kind @ (Shortcut::Collapse | Shortcut::Expand)) => {
            let expand = kind == Shortcut::Expand;
            if host.panels.notch.in_spotlight() || host.placement.dragging() {
                return Ok(false);
            }
            let changed = host.view.set_expanded(expand, now);
            if !(changed || expand && host.visibility.hidden()) {
                return Ok(false);
            }
            host.dismiss_system_menu(now);
            host.status_menus().dismiss_status_menus(now);
            host.hover.cancel();
            host.thumb_hover.cancel_enter();
            if expand {
                host.hide_notch(false);
                let _ = host.wake_from_idle(ms);
                host.z_order().promote_for_interaction(ms);
            }
            host.check_visibility(ms)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn system_or_banner(host: &mut Preview, msg: &MSG, now: f64, ms: i64) -> Result<Option<bool>> {
    if msg.message == WM_TIMER && host.tray_session().handle_drop_timer(msg.wParam, now) {
        return Ok(Some(true));
    }
    if msg.message == WM_TIMER
        && let Some(redraw) = shell_timer(host, msg.wParam, ms)?
    {
        return Ok(Some(redraw));
    }
    if msg.message == windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY {
        return shortcut(host, msg, now, ms).map(Some);
    }
    if let Some(redraw) = host.banner_session().banner_input(msg, now, ms)? {
        return Ok(Some(redraw));
    }
    if msg.message == WM_VNOTCH_WAKE {
        return super::backend_refresh::refresh(host, now, ms).map(Some);
    }
    Ok(None)
}

fn greeting_input(host: &mut Preview, msg: &MSG, now: f64) -> Result<bool> {
    use super::{
        CursorKind, RELEASE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSELEAVE, WM_MOUSEMOVE, WindowInput,
    };
    if !matches!(
        msg.message,
        WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | RELEASE
    ) {
        return Ok(false);
    }
    let Some(startup) = host.startup.animation.as_mut() else {
        return Ok(false);
    };
    startup.advance(now);
    let point = (!matches!(msg.message, WM_MOUSELEAVE | RELEASE)).then(|| {
        host.surface.notch_point(
            msg.lParam,
            crate::settings_view::SettingsView::PANEL_WIDTH,
            false,
        )
    });
    if msg.message == RELEASE && !super::release_pointer(host.hwnd, false) {
        return Ok(false);
    }
    let Some(survey) = startup.interactive(point) else {
        return Ok(false);
    };
    if msg.message == WM_MOUSEMOVE {
        WindowInput::track_window_leave(host.hwnd)?;
    }
    let hit = survey.hover(point);
    WindowInput::sync_cursor(
        if hit {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        },
        point.is_some(),
    );
    match msg.message {
        WM_LBUTTONDOWN if hit => {
            survey.press();
            // SAFETY: This UI thread owns the live notch window receiving the press.
            unsafe { super::SetCapture(host.hwnd) };
        }
        WM_LBUTTONUP | RELEASE => {
            if msg.message == WM_LBUTTONUP {
                super::release_pointer(host.hwnd, true);
            }
            WindowInput::sync_cursor(CursorKind::Arrow, point.is_some());
            if let Some((developer, extras)) = survey.release(now) {
                let mut settings = host.view.settings.clone_clean();
                crate::settings::personalize(&mut settings, developer, extras);
                host.preferences.save_personalization(developer, extras)?;
                host.view.load_settings(&settings);
            }
        }
        _ => {}
    }
    Ok(true)
}

pub(super) fn event(host: &mut Preview, msg: &MSG, elapsed: Duration) -> Result<bool> {
    if let Some(changed) = desktop_event(host, msg)? {
        return Ok(changed);
    }
    let now = elapsed.as_secs_f64() * 1000.0;
    host.panels.last_now = now;
    let ms = i64::try_from(elapsed.as_millis())?;
    if msg.message == SESSION_CHANGE {
        return Ok(super::session_win32::handle_change(
            host, msg.wParam, now, ms,
        ));
    }
    if host.startup.blocks_input(msg, now) {
        return greeting_input(host, msg, now);
    }
    if handle_ime(host, msg) {
        return Ok(false);
    }
    let ticks = i64::try_from(elapsed.as_nanos() / 100)?;
    let had_focus = host.page_input.keyboard_focus.is_some();
    if let Some(changed) = host.extended_keyboard_navigation(msg, (now, ticks))? {
        return Ok(changed);
    }
    if let Some(redraw) = system_or_banner(host, msg, now, ms)? {
        return Ok(redraw);
    }
    if host.view.target() == NotchView::Notes
        && let Some(changed) = host.page_keyboard().notes_key(msg, now)?
    {
        return Ok(changed);
    }
    if let Some(changed) = host.accessibility_key(msg, now, ticks) {
        return Ok(changed);
    }
    let changed = pointer_input(host, msg, now, ticks)?;
    Ok(changed || (had_focus && host.page_input.keyboard_focus.is_none()))
}

fn reposition(host: &mut Preview, cancel_drag: bool) -> Result<()> {
    if cancel_drag {
        host.placement.cancel_drag(host.hwnd);
    }
    host.select_display(&host.view.settings.clone_clean(), true)
}

impl Preview {
    pub(super) fn replace_surface(&mut self, dpi: u32) -> Result<()> {
        let mut surface = Surface::new(dpi, self.view.island)?;
        surface.renderer.configure(&self.view.settings);
        self.gesture_input().cancel_gesture();
        self.panels.tooltip.hide_now();
        self.workers.glass.stop();
        self.close_system_menu();
        self.status_menus().close_status_menus();
        self.banner_session().clear_banner();
        self.workers.session_unlock.discard_backup();
        self.surface = surface;
        self.view.mixer.configure(&self.view.settings);
        Ok(())
    }
}

fn handle_resume(host: &mut Preview) -> Result<()> {
    host.workers.battery.request_refresh();
    host.refresh_motion();
    host.desktop_layer.explorer_changed(host.hwnd);
    reposition(host, true)
}

pub(super) fn pointer_input(host: &mut Preview, msg: &MSG, now: f64, ticks: i64) -> Result<bool> {
    use super::pointer_win32::{PointerEvent, PointerResult};
    match (PointerEvent { msg, now, ticks }).dispatch(host)? {
        PointerResult::Handled(redraw) => Ok(redraw),
        PointerResult::Continue { hover } => Ok(remaining_input(host, msg, now, ticks)? || hover),
    }
}

fn remaining_input(host: &mut Preview, msg: &MSG, now: f64, ticks: i64) -> Result<bool> {
    match msg.message {
        WM_TIMER if msg.wParam == TIMER && super::scheduler::settings_frame(host, now)? => {
            return Ok(false);
        }
        WM_TIMER if msg.wParam == TIMER => return super::scheduler::tick(host, now, ticks),
        WM_CHAR if host.view.timer.input().is_some() => {
            host.timer_input().character(msg.wParam, (now, ticks));
        }
        BLUR if host.view.timer.input().is_some() => {
            host.view.timer.blur((now, ticks), host.reduced_motion);
        }
        windows_sys::Win32::UI::WindowsAndMessaging::WM_TIMECHANGE | RESTORE_ANCHOR => {
            return Ok(true);
        }
        POWER_CHANGED => {
            host.workers.battery.request_refresh();
            return Ok(false);
        }
        RESUME => handle_resume(host)?,
        REPOSITION => reposition(host, msg.wParam == 0)?,
        _ => {
            super::WindowInput::dispatch(host.hwnd, &mut host.clipboard, msg);
            return Ok(false);
        }
    }
    Ok(true)
}
