use super::{
    MSG, PageButton, Preview, RELEASE, Result, SetCapture, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, desktop_layer, release_pointer,
};
use crate::control_center::Release;

pub(super) fn press_tab(host: &mut Preview, msg: &MSG, now: f64) -> bool {
    let point = host.surface.page_point(&mut host.view, msg.lParam, now);
    let frame = host.view.frame(now);
    let nav = host
        .view
        .navigation
        .press((point.0, point.1 - frame.nav_y), now);
    if !nav
        && (host.view.running() || !host.view.controls.press(&host.view.settings, &frame, point))
    {
        host.page_input.pressed_button =
            PageButton::at(&host.view, &host.surface.renderer, &frame, point);
        match host.page_input.pressed_button {
            Some(PageButton::Notes(hit)) => host.page_keyboard().press_note(hit, point, now),
            Some(PageButton::Camera) => host.view.camera.hold(point, now, host.reduced_motion),
            Some(PageButton::Usage(slot, _)) => {
                let reduced =
                    crate::usage_view::motion_reduced(host.reduced_motion, &host.view.settings);
                host.view.usage_motion.hold(slot, point, now, reduced);
            }
            Some(PageButton::Settings) => host.view.controls.hold_button(point, now),
            None => return false,
        }
    } else if !nav {
        host.view.controls.hold_button(point, now);
    }
    host.hover.cancel();
    // SAFETY: The event runs on the UI thread that owns this live capture window.
    unsafe { SetCapture(host.hwnd) };
    true
}

fn release_page_button(host: &mut Preview, msg: &MSG, now: f64) -> Result<bool> {
    if !release_pointer(host.hwnd, msg.message != RELEASE) {
        return Ok(false);
    }
    let hit = if msg.message == WM_LBUTTONUP {
        let frame = host.view.frame(now);
        PageButton::at(
            &host.view,
            &host.surface.renderer,
            &frame,
            host.surface
                .notch_point(msg.lParam, frame.width, host.view.island),
        )
    } else {
        None
    };
    release_feedback(host, hit, now);
    if let Some(button) = host.page_input.release_button(hit) {
        host.activate_page_button(button, now)?;
    }
    Ok(true)
}

pub(super) fn release_feedback(host: &mut Preview, hit: Option<PageButton>, now: f64) {
    host.view.notes.field.dragging = false;
    let pressed = host.page_input.pressed_button;
    match pressed {
        Some(PageButton::Notes(button)) => host.view.notes.release_button(button, now),
        Some(PageButton::Settings) => host.view.controls.release_button(now),
        Some(PageButton::Camera) if pressed != hit => host.view.camera.release(now),
        Some(PageButton::Usage(slot, _)) if pressed != hit => {
            host.view.usage_motion.release(slot, now)
        }
        _ => {}
    }
}

pub(super) fn tab_event(host: &mut Preview, msg: &MSG, now: f64) -> Result<Option<bool>> {
    if msg.message == WM_MOUSEMOVE && host.view.notes.field.dragging {
        let point = host.surface.page_point(&mut host.view, msg.lParam, now);
        host.page_keyboard().move_note_selection(point, true, now);
        return Ok(Some(true));
    }
    if msg.message == WM_MOUSEMOVE
        && let Some(button) = host.page_input.pressed_button
    {
        let point = host.surface.page_point(&mut host.view, msg.lParam, now);
        let dragged = match button {
            PageButton::Notes(hit) => host.view.notes.drag_button(hit, point),
            PageButton::Camera => host.view.camera.drag(point),
            PageButton::Usage(slot, _) => host.view.usage_motion.drag(slot, point),
            PageButton::Settings => host.view.controls.drag_button(point),
        };
        if dragged {
            return Ok(Some(true));
        }
    }
    if host.page_input.should_release(msg.message) {
        return release_page_button(host, msg, now).map(Some);
    }
    if msg.message == WM_LBUTTONDOWN && host.view.can_click_nav() && press_tab(host, msg, now) {
        return Ok(Some(true));
    }
    if host.view.controls.pressed() {
        return controls_event(host, msg, now);
    }
    if !host.view.navigation.pressed() {
        return host.tray_event(msg, now);
    }
    match msg.message {
        WM_MOUSEMOVE => {
            let (x, _) = host.surface.page_point(&mut host.view, msg.lParam, now);
            host.view.navigation.move_to(x, now)?;
        }
        WM_LBUTTONUP | RELEASE => {
            return Ok(Some(tab_release(host, now, msg.message == WM_LBUTTONUP)));
        }
        _ => return Ok(None),
    }
    Ok(Some(true))
}

fn controls_event(host: &mut Preview, msg: &MSG, now: f64) -> Result<Option<bool>> {
    if msg.message == WM_MOUSEMOVE {
        let point = host.surface.page_point(&mut host.view, msg.lParam, now);
        let was_dragging = host.view.controls.dragging();
        host.view.controls.track_menu_motion(point);
        if !was_dragging {
            host.view.controls.drag_button(point);
        }
        host.view.controls.move_to(point.0, now);
        if !was_dragging && host.view.controls.dragging() {
            host.status_menus().dismiss_status_menus(now);
        }
        return Ok(Some(true));
    }
    if !matches!(msg.message, WM_LBUTTONUP | RELEASE) {
        return Ok(None);
    }
    let clicked = msg.message == WM_LBUTTONUP;
    if !release_pointer(host.hwnd, clicked) {
        return Ok(Some(false));
    }
    let pointer = clicked.then(|| {
        let point = host.surface.page_point(&mut host.view, msg.lParam, now);
        host.view.controls.track_menu_motion(point);
        point.0
    });
    let release = host
        .view
        .controls
        .release(&host.view.settings, now, pointer);
    apply_controls_release(host, release, msg, now)?;
    Ok(Some(true))
}

fn apply_controls_release(host: &mut Preview, release: Release, msg: &MSG, now: f64) -> Result<()> {
    match release {
        Release::Bluetooth if host.surface.status_hit(&mut host.view, msg, (now, 0)) => {
            host.activate_control(0, now)?;
        }
        Release::Battery if host.surface.status_hit(&mut host.view, msg, (now, 1)) => {
            host.activate_control(1, now)?;
        }
        Release::Network | Release::Display => {}
        Release::Settings if host.surface.status_hit(&mut host.view, msg, (now, 4)) => {
            host.activate_page_button(PageButton::Settings, now)?;
        }
        Release::Moved(order) => {
            host.status_menus().dismiss_status_menus(now);
            persist_order(host, crate::settings::ChromeOrder::Controls(order));
            host.surface.renderer.configure(&host.view.settings);
            host.view.mixer.configure(&host.view.settings);
        }
        _ => host.status_menus().dismiss_status_menus(now),
    }
    Ok(())
}

fn persist_order(host: &mut Preview, order: crate::settings::ChromeOrder) {
    order.apply(&mut host.view.settings);
    host.update_host().relayout_update();
    if let Some(dialog) = &mut host.panels.settings_window {
        dialog.editor.external_order(&order);
    }
    host.preferences.save_order(order);
}

fn tab_release(host: &mut Preview, now: f64, clicked: bool) -> bool {
    use crate::navigation::Release;
    if !release_pointer(host.hwnd, clicked) {
        return false;
    }
    match host.view.navigation.release(now, clicked) {
        Release::Reordered(order) => {
            persist_order(host, crate::settings::ChromeOrder::Tabs(order));
        }
        Release::Click(page) => {
            if page != host.view.target() {
                crate::sounds::play(
                    &host.view.settings,
                    vnotch_core::audio::InteractionCue::Navigate,
                );
                host.view.timer.cancel();
                host.view.navigate_tab(page, now);
            }
            host.z_order()
                .promote_for_interaction(desktop_layer::millis_i64(now));
        }
        Release::Cancel => {}
    }
    true
}
