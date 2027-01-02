use super::frame_clock::{
    self, FrameTick, MainTickState, choose_base_interval, plan_settings_tick,
};
use super::{
    Duration, FocusItem, GetCapture, NotchView, Preview, ReleaseCapture, Result, desktop_layer,
    play_completion_sound,
};

fn animation_active(host: &Preview, now: f64) -> bool {
    host.desktop_layer.animating()
        || host.visibility.animating(now)
        || host.workers.session_unlock.animating(now)
        || host.view.widget_motion.animating()
        || host.hover.pending()
        || host.view.volume.moving(now)
        || host.gestures.animating(now)
        || host.workers.glass.animating()
        || host.status_moving()
        || frame_clock::FrameClock::view_animating(&host.view, &host.surface.renderer, now)
        || host.updates.badge_animating(now, host.reduced_motion)
        || host.panels.overlay_animating(&host.view, now)
        || host.clipboard.active
            && (host.view.tray.scrolling()
                || host.view.tray.search_ready()
                || host.view.tray.animating_mask_transitions())
        || host.workers.mixer.active() && host.view.mixer.animating(now)
}

fn feedback(host: &Preview) -> frame_clock::Feedback<'_> {
    frame_clock::Feedback {
        gestures: &host.gestures,
        spectrum: &host.workers.spectrum,
        view: &host.view,
        thumb_hover: &host.thumb_hover,
        network: &host.status.network,
        tooltip: &host.panels.tooltip,
        session_unlock: &host.workers.session_unlock,
    }
}

pub(super) fn schedule(host: &mut Preview, now: f64) {
    host.status
        .network
        .schedule_frame(&host.clock, &host.view.settings);
    let interval = choose_base_interval(
        host.panels.settings_navigating() || host.status_moving(),
        host.clock.animation_period(&host.view.settings),
        next_interval(host, now),
    );
    let unobstructed =
        !host.visibility.hidden() && !host.panels.notch.in_spotlight() && !host.startup.active();
    let delays = feedback(host).delays(
        now,
        (
            host.reduced_motion,
            unobstructed,
            host.can_show_note_reminder(),
        ),
    );
    let trim_due = host.trim.deadline(&host.view, host.startup.active());
    host.clock
        .schedule_next(interval, delays, (!host.visibility.hidden(), trim_due));
}

pub(super) fn next_interval(host: &Preview, now: f64) -> Duration {
    if let Some(startup) = &host.startup.animation {
        if let Some(pause) = startup.pause(now) {
            return Duration::from_secs_f64((pause / 1000.0).max(0.000_001));
        }
        return host.clock.animation_period(&host.view.settings);
    }
    if host.visibility.hidden()
        && !host.visibility.animating(now)
        && host.panels.system_menu.is_none()
    {
        return if host.view.running() || host.view.timer.state().is_running {
            Duration::from_millis(100)
        } else {
            Duration::ZERO
        };
    }
    if animation_active(host, now) {
        host.clock.animation_period(&host.view.settings)
    } else {
        frame_clock::FrameClock::poll_interval(&host.view, &host.clipboard, &host.workers)
    }
}

fn main_tick_state(host: &Preview, now: f64) -> MainTickState {
    let idle = !host.status_moving()
        && !host.workers.glass.dirty()
        && next_interval(host, now).is_zero()
        && !host.clock.widget_due()
        && !feedback(host).due(now);
    if idle {
        MainTickState::Idle
    } else {
        MainTickState::Busy
    }
}

pub(super) fn settings_frame(host: &mut Preview, now: f64) -> Result<bool> {
    let plan = plan_settings_tick(
        host.panels.settings_navigating(),
        main_tick_state(host, now),
    );
    if !plan.advance_settings {
        return Ok(false);
    }
    let closed = host.panels.advance_settings_dialog(&mut host.view, now)?;
    if closed {
        host.check_visibility(desktop_layer::millis_i64(now))?;
    }
    if plan.skip_main_tick && !closed {
        schedule(host, now);
        return Ok(true);
    }
    Ok(false)
}

pub(super) fn repaint_due(host: &Preview) -> bool {
    host.desktop_layer.animating()
        || host.visibility.needs_present()
        || host.status_moving()
        || host.workers.glass.dirty()
        || host.clock.animating()
        || host.clock.widget_due()
}

fn handle_timer_completion(host: &mut Preview, now: f64) {
    host.hover.cancel();
    host.thumb_hover.cancel(&mut host.view, now);
    host.gesture_input().cancel_gesture();
    host.view.playback.cancel_press(now);
    host.view.navigation.cancel_drag(now);
    host.view.controls.cancel_drag(now);
    host.status_menus().dismiss_status_menus(now);
    host.panels.tooltip.hide();
    if host.page_input.keyboard_focus.is_some() {
        host.page_input.keyboard_focus = Some(FocusItem::Completion(0));
    }
    // SAFETY: Release any interrupted input on the main HWND only.
    unsafe {
        if GetCapture() == host.hwnd {
            ReleaseCapture();
        }
    }
    play_completion_sound();
}

fn poll_active_tick(host: &mut Preview, now: f64) -> bool {
    super::hover_timer::poll(host, now)
        || (host.view.camera.polling() && host.view.camera.poll(now))
        || (host.clipboard.active && host.tray_session().tick_tray(now))
        || host
            .workers
            .poll_widgets(&mut host.view, now, host.reduced_motion)
        || feedback(host).due(now)
}

pub(super) fn tick(host: &mut Preview, now: f64, ticks: i64) -> Result<bool> {
    if host.trim.poll(&host.view, host.startup.active()) && !host.probe {
        host.debug_trim_memory();
    }
    if host.startup.active() {
        return Ok(true);
    }
    host.workers.spectrum.poll_idle_stop(now);
    if host.view.advance(now, ticks)? {
        handle_timer_completion(host, now);
        return Ok(true);
    }
    let notes_changed = host.view.notes.poll(now);
    if let Some(changed) = host.workers.mixer.poll(host.hwnd, &mut host.view, now) {
        return Ok(mixer_tick(host, now, (changed, notes_changed)));
    }
    let active = poll_active_tick(host, now)
        || notes_changed
        || host.view.target() == NotchView::Notes
        || host.note_reminder_due();
    let needs_timer = host.view.needs_timer();
    let repaint = repaint_due(host) || host.view.timer.input().is_some();
    match FrameTick::decide(host.view.target(), (active, needs_timer, repaint)) {
        FrameTick::Schedule => {
            schedule(host, now);
            return Ok(false);
        }
        FrameTick::Media => host.workers.media.tick(&mut host.view, now),
        FrameTick::Paint => {}
    }
    Ok(true)
}

fn mixer_tick(host: &mut Preview, now: f64, (changed, notes_changed): (bool, bool)) -> bool {
    let active = host.view.running()
        || host.status_moving()
        || feedback(host).due(now)
        || host.clock.animating();
    let redraw = changed || notes_changed || active || host.view.mixer.animating(now);
    let redraw = redraw | poll_active_tick(host, now);
    if !redraw {
        schedule(host, now);
    }
    redraw
}
