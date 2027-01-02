use super::{
    CLIPBOARD_CHANGED, Duration, HIT_AREA, MSG, NotchView, OUTSIDE_CLICK, Preview, Result,
    event_win32, inspector, visibility,
};

fn menu_frame_event(window: &mut Preview, msg: &MSG, now: f64) -> Result<Option<bool>> {
    let deadline = window.status.network.frame_deadline();
    if msg.message == super::WM_TIMER
        && msg.wParam == super::TIMER
        && deadline.is_some_and(|(hwnd, _)| hwnd == msg.hwnd)
    {
        let painted = window.status_menus().paint_network_frame(now)?;
        window
            .status
            .network
            .schedule_frame(&window.clock, &window.view.settings);
        return Ok(Some(!painted || window.status.network.moving()));
    }
    if msg.message == super::glass_win32::MENU_GLASS_FRAME {
        if window.status.network.owns(msg.hwnd)
            && (deadline.is_some() || window.status_menus().paint_network_frame(now)?)
        {
            return Ok(Some(false));
        }
        let scheduled =
            window.status_moving() && window.clock.coalesce_glass(&window.view.settings);
        return Ok(Some(!scheduled));
    }
    Ok(None)
}

fn status_event(window: &mut Preview, msg: &MSG, elapsed: Duration) -> Result<Option<bool>> {
    let now = elapsed.as_secs_f64() * 1000.0;
    if let Some(result) = menu_frame_event(window, msg, now)? {
        return Ok(Some(result));
    }
    if let Some(result) = window.system_event(msg, elapsed)? {
        return Ok(Some(result));
    }
    if window.status.bluetooth.owns(msg.hwnd) {
        return window
            .with_status_menu(now, |menus| menus.bluetooth_event(msg, now))
            .map(Some);
    }
    if window.status.display.owns(msg.hwnd) {
        return window
            .with_status_menu(now, |menus| menus.display_event(msg, now))
            .map(Some);
    }
    if window.status.network.owns(msg.hwnd) {
        return window
            .with_status_menu(now, |menus| menus.network_event(msg, now))
            .map(Some);
    }
    if window
        .panels
        .power_menu
        .as_ref()
        .is_some_and(|popup| popup.hwnd == msg.hwnd)
    {
        return window
            .with_status_menu(now, |menus| menus.power_event(msg, now))
            .map(Some);
    }
    Ok(None)
}
fn route_settings(window: &mut Preview, msg: &MSG, elapsed: Duration) -> Result<bool> {
    let now = elapsed.as_secs_f64() * 1000.0;
    let before_island = window.view.island;
    let redraw = window.settings_event(msg, now)?;
    if redraw {
        if crate::usage_view::motion_reduced(window.reduced_motion, &window.view.settings) {
            let _ = window
                .workers
                .usage
                .sync_busy(&mut window.view, now, window.reduced_motion);
        }
        if !window.probe
            && window.view.island != before_island
            && window.view.target() == NotchView::Compact
            && !window.view.running()
        {
            window.view.begin_island_morph(before_island, now);
        }
        if !window.probe {
            inspector::set_runtime_log_enabled(window.view.settings.enable_diagnostic_logging);
        }
        window.check_visibility(i64::try_from(elapsed.as_millis())?)?;
    } else if window.panels.settings_navigating() {
        super::scheduler::schedule(window, now);
    }
    Ok(redraw)
}

fn route_window(window: &mut Preview, msg: &MSG, elapsed: Duration) -> Result<bool> {
    if window
        .panels
        .settings_window
        .as_ref()
        .is_some_and(|dialog| dialog.hwnd == msg.hwnd)
    {
        route_settings(window, msg, elapsed)
    } else if msg.hwnd == window.hwnd && msg.message == OUTSIDE_CLICK {
        Ok(outside_click(window, elapsed.as_secs_f64() * 1000.0))
    } else if msg.hwnd == window.hwnd
        && matches!(
            msg.message,
            CLIPBOARD_CHANGED | windows_sys::Win32::UI::WindowsAndMessaging::WM_CLIPBOARDUPDATE
        )
    {
        let now = elapsed.as_secs_f64() * 1000.0;
        let peeked = window.clipboard.updated(window.hwnd)
            && !window.visibility.hidden()
            && !window.panels.notch.in_spotlight()
            && window.view.clipboard_peek(now);
        if peeked {
            window.thumb_hover.cancel_enter();
        }
        Ok(peeked)
    } else if msg.hwnd == window.hwnd {
        event_win32::event(window, msg, elapsed)
    } else {
        super::WindowInput::dispatch(window.hwnd, &mut window.clipboard, msg);
        Ok(false)
    }
}

pub(super) fn outside_click(window: &mut Preview, now: f64) -> bool {
    let locked = window.panels.inspector_locked();
    let area = HIT_AREA.get();
    let popup = window.clicks.popup;
    let submenu = window.clicks.submenu;
    let mut outside_popup = false;
    let dismissed = window
        .clicks
        .route_clicks((&mut window.view, area), (now, locked), |x, y| {
            outside_popup |= visibility::outside(area, x, y)
                && popup.is_none_or(|r| visibility::outside(r, x, y))
                && submenu.is_none_or(|r| visibility::outside(r, x, y));
            if let Some(host) = &mut window.panels.translation
                && let Err(error) = host.outside_click(x, y)
            {
                crate::media::report(format_args!("Dismiss translation: {error}"));
            }
        });
    if dismissed {
        window.gesture_input().cancel_gesture();
        window.hover.cancel();
        window.thumb_hover.cancel(&mut window.view, now);
    }
    let had_popup = window.panels.system_menu_open() || window.active_status_menu().is_some();
    if dismissed || outside_popup {
        if window.panels.system_menu_open() {
            window.dismiss_system_menu(now);
        }
        window.status_menus().dismiss_status_menus(now);
    }
    dismissed || (outside_popup && (had_popup || window.status_moving()))
}

fn recording_shortcut(window: &Preview, msg: &MSG) -> bool {
    let recording = window
        .panels
        .settings_window
        .as_ref()
        .is_some_and(|dialog| dialog.editor.input.recording.is_some());
    if !recording {
        return false;
    }
    if msg.hwnd == window.hwnd {
        return window.shortcuts.action(msg.wParam, msg.lParam).is_some()
            || window.invisible_shortcut.matches(msg.wParam, msg.lParam);
    }
    msg.lParam == ((0x20 << 16) | 1)
        && window
            .panels
            .spotlight
            .as_ref()
            .is_some_and(|host| host.hotkey_registered())
}

pub(super) fn route(window: &mut Preview, msg: &MSG, elapsed: Duration) -> Result<bool> {
    let now = elapsed.as_secs_f64() * 1000.0;
    match window.inspector_event(msg, now) {
        Ok(Some(redraw)) => return Ok(redraw),
        Ok(None) => {}
        Err(error) => {
            crate::media::report(format_args!("Inspector event: {error}"));
            return Ok(false);
        }
    }
    if let Some(redraw) = window.update_host().update_event(msg, now)? {
        return Ok(redraw);
    }
    if msg.message == windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY {
        if window.startup.blocked(now) {
            return Ok(false);
        }
        if recording_shortcut(window, msg) {
            return route_settings(window, msg, elapsed);
        }
    }
    if let Some(host) = &mut window.panels.spotlight
        && host.handle_message(msg)?
    {
        return super::notch_handoff::drain_events(window, now);
    }
    if let Some(host) = &mut window.panels.translation
        && let Some(effect) = host.event(msg)?
    {
        window.translation_event(effect, now)?;
        return Ok(false);
    }
    if let Some(result) = status_event(window, msg, elapsed)? {
        return Ok(result);
    }
    route_window(window, msg, elapsed)
}
