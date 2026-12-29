//! Apply the same shell-state decisions as `IdleAutoHideController` and `FullscreenAutoHideController`.
use super::{HIT_AREA, Preview};
use crate::media::report;
use crate::motion::{MainView, mix, progress};
use std::io;
use std::sync::Arc;
use vnotch_core::platform::{
    FullscreenAutoHideState, FullscreenEvalParams, FullscreenHidePolicy, FullscreenType,
    IdleAutoHideState, IdleHideStepFlags, NotchView, TopEdgeZoneInput, is_in_top_edge_reveal_zone,
};
use vnotch_core::settings::NotchSettings;
use vnotch_rust::events::{EventQueue, ShellEvent};
use vnotch_rust::sys::m04::hooks::{destroy_input_hook, install_raw_mouse_hook};
use vnotch_rust::sys::m04::{
    desktop_probe::{fullscreen_classify_for_hwnd, fullscreen_get_window_monitor},
    win32_misc::get_foreground_window,
};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, KillTimer, SW_HIDE, SW_SHOWNOACTIVATE, SetTimer, ShowWindow,
};

pub(super) const POLL: usize = 2;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_timer_blocks_idle_auto_hide_under_reduced_motion() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.set_reduced(true);
        assert!(view_allows_idle_hide(&view));
        view.timer.press(crate::timer::Control::Edit, 0)?;
        view.timer.insert_input("5s", 0.0);
        view.timer.character('\r', 0);
        view.timer.press(crate::timer::Control::Play, 0)?;
        assert!(view.advance(6000.0, 60_000_000)?);
        assert!(view.completing());
        assert!(!view.needs_timer());
        assert!(!view.timer.state().is_running);
        assert!(!view_allows_idle_hide(&view));
        Ok(())
    }

    #[test]
    fn outside_click_uses_the_snapshot_not_the_current_pointer() -> crate::Result<()> {
        let area = RECT {
            left: -520,
            right: -40,
            top: 8,
            bottom: 162,
        };
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: true,
            widget: true,
        })?;
        let mut clicks = Clicks::default();
        clicks.opened_at = Some(0);
        clicks.submenu = Some(RECT {
            left: 25,
            top: 100,
            right: 325,
            bottom: 400,
        });
        clicks.popup = Some(RECT {
            left: -200,
            top: 40,
            right: 20,
            bottom: 260,
        });
        let down = |x, y| {
            clicks
                .events
                .push(ShellEvent::RawLeftClick { x, y, msg_time: 0 })
        };
        down(-39, 10)?;
        let mut forwarded = Vec::new();
        assert!(
            !clicks.route_clicks((&mut view, area), (0.0, false), |x, y| forwarded
                .push((x, y)))
        );
        assert_eq!(forwarded, [(-39, 10)]);
        view.toggle(0.0);
        down(-39, 10)?;
        assert!(!clicks.dismiss(&mut view, area, 100.0));
        view.frame(700.0);
        down(-520, 8)?;
        down(-41, 161)?;
        assert!(!clicks.dismiss(&mut view, area, 701.0));
        down(-100, 200)?;
        down(150, 150)?;
        assert!(!clicks.dismiss(&mut view, area, 705.0));
        down(-40, 10)?;
        assert!(
            !clicks.route_clicks((&mut view, area), (708.0, true), |x, y| forwarded
                .push((x, y)))
        );
        assert_eq!(forwarded.last(), Some(&(-40, 10)));
        assert_eq!(view.target(), NotchView::Media);
        down(-40, 10)?;
        down(-500, 7)?;
        assert!(clicks.dismiss(&mut view, area, 710.0));
        assert_eq!(view.target(), NotchView::Compact);
        view.frame(1300.0);
        view.toggle(1400.0);
        view.frame(2100.0);
        assert!(!clicks.dismiss(&mut view, area, 2101.0));
        assert_eq!(view.target(), NotchView::Media);
        Ok(())
    }

    #[test]
    fn outside_click_can_interrupt_opening_but_the_opening_press_cannot() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let mut clicks = Clicks::default();
        clicks.opened_at = Some(u32::MAX - 5);
        let area = RECT {
            left: 300,
            top: 0,
            right: 900,
            bottom: 80,
        };
        for (msg_time, dismissed) in [(u32::MAX - 6, false), (20, true)] {
            clicks.events.push(ShellEvent::RawLeftClick {
                x: 100,
                y: 300,
                msg_time,
            })?;
            assert_eq!(clicks.dismiss(&mut view, area, 50.0), dismissed);
        }
        assert_eq!(view.target(), NotchView::Compact);
        Ok(())
    }

    #[test]
    fn tray_context_menu_does_not_block_an_outside_click() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.navigate(NotchView::Secondary, 0.0);
        view.frame(800.0);
        let id = crate::compare::sample_cards().page.cards[0].entry.id;
        view.tray.overlay = crate::tray::Overlay::Menu(id, 40.0, 120.0);
        let clicks = Clicks::default();
        clicks.events.push(ShellEvent::RawLeftClick {
            x: 100,
            y: 500,
            msg_time: 900,
        })?;
        assert!(clicks.dismiss(&mut view, RECT::default(), 900.0));
        assert_eq!(view.target(), NotchView::Compact);
        Ok(())
    }

    #[test]
    fn outside_click_interrupts_a_wheel_page_transition() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        view.frame(700.0);
        assert!(view.wheel(-120, 700.0));
        assert!(view.running());
        let clicks = Clicks::default();
        let area = RECT {
            left: 300,
            top: 0,
            right: 900,
            bottom: 280,
        };
        for (y, dismissed) in [(50, false), (300, true)] {
            clicks.events.push(ShellEvent::RawLeftClick {
                x: 450,
                y,
                msg_time: 750,
            })?;
            // A nested message loop can consume the wake before the main pump sees it.
            assert!(clicks.pending());
            assert_eq!(clicks.dismiss(&mut view, area, 750.0), dismissed);
            assert!(!clicks.pending());
        }
        assert_eq!(view.target(), NotchView::Compact);
        assert_eq!(view.frame(1400.0).page, NotchView::Compact);
        Ok(())
    }

    #[test]
    fn outside_click_respects_the_control_center_gesture() -> crate::Result<()> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.toggle(0.0);
        let frame = view.frame(800.0);
        assert!(view.controls.press(&view.settings, &frame, (453.0, 14.0)));
        let clicks = Clicks::default();
        clicks.events.push(ShellEvent::RawLeftClick {
            x: 100,
            y: 300,
            msg_time: 15,
        })?;
        assert!(!clicks.dismiss(&mut view, RECT::default(), 830.0));
        assert!(view.controls.pressed());
        Ok(())
    }

    #[test]
    fn compact_timeout_wakes_immediately_and_restarts_after_activity() {
        let mut state = Visibility::default();
        let mut settings = NotchSettings::default();
        settings.enable_idle_auto_hide = true;
        settings.idle_auto_hide_delay = 300;
        let mut update = |ms, idle| {
            state.update(&settings, ms, idle, None);
            state.hidden()
        };
        assert!(!update(0, true));
        assert!(!update(299, true));
        assert!(!update(300, false));
        assert!(!update(400, true));
        assert!(update(700, true));
        assert!(!update(701, false));
        assert!(!update(702, true));
    }

    #[test]
    fn fullscreen_and_idle_reasons_do_not_override_one_another() {
        let mut state = Visibility::default();
        let mut settings = NotchSettings::default();
        settings.enable_idle_auto_hide = true;
        settings.idle_auto_hide_delay = 100;
        settings.hide_on_exclusive_fullscreen = true;
        state.update(&settings, 1000, true, Some(FullscreenType::Windowed));
        assert!(!state.hidden());
        state.update(&settings, 1400, true, Some(FullscreenType::Exclusive));
        assert!(state.hidden());
        state.update(&settings, 1800, false, Some(FullscreenType::Exclusive));
        assert!(state.hidden());
        // The tray and Settings suppress fullscreen hiding.
        state.update(&settings, 1801, false, None);
        assert!(!state.hidden());
        state.update(&settings, 2100, true, Some(FullscreenType::Exclusive));
        assert!(state.hidden());
        state.update(&NotchSettings::default(), 2101, true, None);
        assert!(!state.hidden());
        assert_eq!(state.interval_ms, 0);
    }

    #[test]
    fn manually_hidden_notch_stays_hidden_through_auto_reveal() {
        let mut state = Visibility::default();
        let data = NotchSettings {
            hide_on_exclusive_fullscreen: true,
            ..Default::default()
        };
        state.manual = true;
        state.update(&data, 0, false, None);
        assert!(state.hidden());
        state.update(&data, 400, false, Some(FullscreenType::Exclusive));
        state.manual = false;
        assert!(state.hidden());
        state.update(&data, 800, false, None);
        assert!(!state.hidden());
    }

    #[test]
    fn desktop_reveal_poll_is_scoped_to_the_setting() {
        let mut state = Visibility::default();
        let mut settings = NotchSettings {
            stay_behind_windows: true,
            enable_idle_auto_hide: false,
            hide_on_windowed_fullscreen: false,
            hide_on_exclusive_fullscreen: false,
            ..Default::default()
        };
        state.update(&settings, 0, false, None);
        assert_eq!(state.interval_ms, 50);
        settings.stay_behind_windows = false;
        state.update(&settings, 100, false, None);
        assert_eq!(state.interval_ms, 0);
    }

    #[test]
    fn top_edge_reveals_a_floating_island_on_a_secondary_monitor() {
        let rect = RECT {
            left: -900,
            right: -700,
            top: 128,
            bottom: 166,
        };
        let inside = |x, y| in_reveal_zone(rect, 120, 60, POINT { x, y });
        assert!(inside(-800, 132));
        assert!(inside(-936, 120));
        assert!(!inside(-962, 120));
        assert!(!inside(-800, 119));
        assert!(!inside(-800, 193));
    }

    #[test]
    fn wake_clears_idle_hide_without_overriding_manual_or_fullscreen() {
        let mut state = Visibility::default();
        let settings = NotchSettings {
            enable_idle_auto_hide: true,
            idle_auto_hide_delay: 200,
            hide_on_exclusive_fullscreen: true,
            ..Default::default()
        };
        state.update(&settings, 0, true, None);
        state.update(&settings, 300, true, None);
        assert!(state.hidden());
        state.wake(&settings, 310);
        assert!(!state.hidden());
        state.manual = true;
        state.wake(&settings, 320);
        assert!(state.hidden());
        state.manual = false;
        state.update(&settings, 400, true, Some(FullscreenType::Exclusive));
        state.wake(&settings, 410);
        assert!(state.hidden());
    }

    #[test]
    fn visibility_slide_and_fade_follow_wpf_timings_and_snap_when_instant() {
        let mut state = Visibility::default();
        assert_eq!(state.pose(0.0), (1.0, 0.0));
        state.begin_hide(100.0, true);
        assert!(state.animating(200.0));
        let (alpha, slide) = state.pose(210.0);
        assert!(alpha > 0.0 && alpha < 1.0 && slide > 0.0 && slide < 1.0);
        assert!(!state.finish_hide(349.0));
        assert!(state.finish_hide(350.0));
        assert!(!state.visible_on_screen());
        state.begin_show(400.0, true);
        assert!(state.visible_on_screen());
        let (show_a, show_s) = state.pose(550.0);
        assert!(show_a > 0.5 && show_s > 0.0 && show_s < 0.5);
        assert_eq!(state.pose(750.0), (1.0, 0.0));
        assert!(!state.animating(750.0));
        state.begin_hide(800.0, false);
        assert!(!state.animating(800.0) && !state.visible_on_screen());
    }

    #[test]
    fn blinking_privacy_indicator_and_shimmer_do_not_block_idle_auto_hide() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.enable_live_shimmer(true);
        let state = vnotch_rust::sys::m05::PrivacyStateSnapshot {
            is_enabled: true,
            screen_recording_active: true,
            screen_apps: vec!["OBS Studio".into()],
            ..Default::default()
        };
        view.privacy.set(crate::privacy::color(&state, false), 0.0);
        assert!(view.needs_timer());
        assert!(view_allows_idle_hide(&view));
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SlideKind {
    Hiding,
    Showing,
}

#[derive(Clone, Copy, Debug)]
struct SlideAnim {
    kind: SlideKind,
    started: f64,
    from_alpha: f64,
    from_slide: f64,
}

impl SlideAnim {
    fn pose(self, now: f64) -> (f64, f64) {
        let dt = now - self.started;
        match self.kind {
            SlideKind::Hiding => {
                let alpha = mix(self.from_alpha, 0.0, progress(dt, 220.0).powi(3));
                let slide = mix(self.from_slide, 1.0, progress(dt, 250.0).powi(3));
                (alpha, slide)
            }
            SlideKind::Showing => {
                let alpha = mix(
                    self.from_alpha,
                    1.0,
                    1.0 - (1.0 - progress(dt, 300.0)).powi(3),
                );
                let slide = mix(
                    self.from_slide,
                    0.0,
                    1.0 - (1.0 - progress(dt, 350.0)).powi(3),
                );
                (alpha, slide)
            }
        }
    }

    fn finished(self, now: f64) -> bool {
        let limit = match self.kind {
            SlideKind::Hiding => 250.0,
            SlideKind::Showing => 350.0,
        };
        now - self.started >= limit
    }
}

#[derive(Default)]
pub(super) struct Visibility {
    manual: bool,
    os_hidden: bool,
    idle: IdleAutoHideState,
    fullscreen: FullscreenAutoHideState,
    interval_ms: u32,
    slide: Option<SlideAnim>,
}

impl Visibility {
    pub(super) fn hidden(&self) -> bool {
        self.manual || self.idle.hidden || self.fullscreen.hidden
    }

    pub(super) fn visible_on_screen(&self) -> bool {
        !self.os_hidden
    }

    pub(super) fn animating(&self, now: f64) -> bool {
        self.slide.is_some_and(|anim| !anim.finished(now))
    }

    pub(super) fn needs_present(&self) -> bool {
        // The last frame commits SW_HIDE even if the slide deadline has passed.
        self.slide.is_some()
    }

    pub(super) fn pose(&self, now: f64) -> (f64, f64) {
        if let Some(anim) = self.slide {
            return anim.pose(now);
        }
        if self.os_hidden {
            (0.0, 1.0)
        } else {
            (1.0, 0.0)
        }
    }

    pub(super) fn begin_hide(&mut self, now: f64, animate: bool) -> bool {
        if !animate {
            self.slide = None;
            self.os_hidden = true;
            return true;
        }
        let (from_alpha, from_slide) = self.pose(now);
        self.os_hidden = false;
        self.slide = Some(SlideAnim {
            kind: SlideKind::Hiding,
            started: now,
            from_alpha,
            from_slide,
        });
        false
    }

    pub(super) fn begin_show(&mut self, now: f64, animate: bool) {
        let (from_alpha, from_slide) = if self.os_hidden {
            (0.0, 1.0)
        } else {
            self.pose(now)
        };
        self.os_hidden = false;
        self.slide = animate.then_some(SlideAnim {
            kind: SlideKind::Showing,
            started: now,
            from_alpha,
            from_slide,
        });
    }

    pub(super) fn finish_hide(&mut self, now: f64) -> bool {
        let Some(anim) = self.slide else {
            return false;
        };
        if !anim.finished(now) {
            return false;
        }
        self.slide = None;
        if anim.kind == SlideKind::Hiding {
            self.os_hidden = true;
            return true;
        }
        false
    }

    pub(super) fn manually_hidden(&self) -> bool {
        self.manual
    }

    pub(super) fn wake(&mut self, data: &NotchSettings, now_ms: i64) {
        let _ = self.idle.step(
            i64::from(data.idle_auto_hide_delay.clamp(100, 30000)),
            now_ms,
            IdleHideStepFlags {
                enabled: data.enable_idle_auto_hide,
                empty_and_idle: false,
                ..Default::default()
            },
        );
    }

    pub(super) fn stop(&mut self, hwnd: windows_sys::Win32::Foundation::HWND) {
        if self.interval_ms != 0 {
            self.interval_ms = 0;
            // SAFETY: This UI-thread HWND owns the POLL timer installed by check_visibility.
            unsafe {
                KillTimer(hwnd, POLL);
            }
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The two shell policies share one settings snapshot and timestamp"
    )]
    fn update(
        &mut self,
        data: &NotchSettings,
        now_ms: i64,
        idle: bool,
        fullscreen: Option<FullscreenType>,
    ) {
        let step = self.idle.step(
            i64::from(data.idle_auto_hide_delay.clamp(100, 30000)),
            now_ms,
            IdleHideStepFlags {
                enabled: data.enable_idle_auto_hide,
                empty_and_idle: idle,
                ..Default::default()
            },
        );
        let policy = FullscreenHidePolicy {
            hide_on_exclusive: data.hide_on_exclusive_fullscreen,
            hide_on_windowed: data.hide_on_windowed_fullscreen,
        };
        self.fullscreen.evaluate(FullscreenEvalParams {
            policy,
            now_ms,
            fullscreen_type: fullscreen.unwrap_or_default(),
            suppressed: fullscreen.is_none(),
            ..Default::default()
        });
        self.interval_ms = if step.hidden {
            // A hidden HWND no longer gets WM_MOUSEMOVE. Poll for edge reveal.
            50
        } else if data.enable_idle_auto_hide {
            step.next_poll_ms.unsigned_abs()
        } else if policy.hide_on_exclusive || policy.hide_on_windowed {
            300
        } else {
            0
        };
        if data.stay_behind_windows
            && !self.hidden()
            && (self.interval_ms == 0 || self.interval_ms > 50)
        {
            self.interval_ms = 50;
        }
    }
}

fn in_reveal_zone(rect: RECT, top: i32, margin: i32, point: POINT) -> bool {
    (point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom)
        || at_reveal_edge(rect, top, margin, point)
}

pub(super) fn at_reveal_edge(rect: RECT, top: i32, margin: i32, point: POINT) -> bool {
    is_in_top_edge_reveal_zone(TopEdgeZoneInput {
        notch_left: f64::from(rect.left),
        notch_top: f64::from(top),
        notch_width: f64::from(rect.right - rect.left),
        notch_height: f64::from(rect.bottom - rect.top),
        hover_zone_margin: margin,
        px: f64::from(point.x),
        py: f64::from(point.y),
    })
}

fn view_allows_idle_hide(view: &MainView) -> bool {
    view.target() == NotchView::Compact
        && view.notification.is_none()
        && view.device.is_none()
        && !view.completing()
        && !view.blocks_idle_hide()
        && !view.timer.state().is_running
        && !view.playback.snapshot.is_playing
}

impl Preview {
    fn idle_candidate(&self, now: f64) -> bool {
        if !self.view.settings.enable_idle_auto_hide
            || self.workers.session_unlock.active(now)
            || self.panels.spotlight_owns_notch
            || self.panels.system_menu.is_some()
            || self.notch_drag.is_some()
            || self.panels.settings_window.is_some()
            || !view_allows_idle_hide(&self.view)
        {
            return false;
        }
        let mut point = POINT::default();
        // SAFETY: GetCursorPos fills a stack-owned POINT on the current input desktop.
        (unsafe { GetCursorPos(&raw mut point) != 0 })
            && !in_reveal_zone(
                HIT_AREA.get(),
                self.monitor_center.y,
                self.view.settings.hover_zone_margin,
                point,
            )
            && !self.inspector_active_at(point)
    }

    pub(super) fn check_visibility(&mut self, now_ms: i64) -> io::Result<bool> {
        let data = &self.view.settings;
        let previous = self.visibility.interval_ms;
        let hidden = self.visibility.hidden();
        let fullscreen = (self.panels.settings_window.is_none()
            && self.panels.system_menu.is_none()
            && self.view.target() != NotchView::Secondary
            && (data.hide_on_exclusive_fullscreen || data.hide_on_windowed_fullscreen))
            .then(|| {
                let hwnd = self.hwnd as isize;
                let fg = isize::try_from(get_foreground_window()).unwrap_or_default();
                fullscreen_classify_for_hwnd(fg, hwnd, fullscreen_get_window_monitor(hwnd))
            });
        let now = std::time::Duration::from_millis(now_ms.unsigned_abs()).as_secs_f64() * 1000.0;
        self.panels.last_now = now;
        let idle = self.startup.is_none() && now >= self.hold_until && self.idle_candidate(now);
        self.visibility.update(data, now_ms, idle, fullscreen);
        let next = self.visibility.interval_ms;
        if next != previous {
            // SAFETY: This HWND owns POLL. SetTimer replaces a pending timeout of the same ID.
            unsafe {
                if next == 0 {
                    KillTimer(self.hwnd, POLL);
                } else if SetTimer(self.hwnd, POLL, next, None) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        let changed = self.sync_visibility(hidden);
        if changed && !self.visibility.hidden() {
            self.ensure_topmost(true, now_ms);
        }
        Ok(changed || self.check_desktop_layer(now))
    }

    pub(super) fn hide_notch(&mut self, manual: bool) {
        let hidden = self.visibility.hidden();
        self.visibility.manual = manual;
        self.sync_visibility(hidden);
    }

    pub(super) fn wake_from_idle(&mut self, now_ms: i64) -> bool {
        let was_hidden = self.visibility.hidden();
        self.panels.last_now =
            std::time::Duration::from_millis(now_ms.unsigned_abs()).as_secs_f64() * 1000.0;
        self.visibility.wake(&self.view.settings, now_ms);
        let changed = self.sync_visibility(was_hidden);
        if changed && !self.visibility.hidden() {
            self.ensure_topmost(true, now_ms);
        }
        changed
    }

    fn pause_lyrics_for_hide(&mut self) {
        if let Some(player) = &self.workers.player
            && !self.probe
        {
            player.sync_lyrics(
                &mut self.view.playback,
                crate::lyrics::Presentation {
                    expanded: false,
                    reduced: self.reduced_motion,
                },
            );
        }
    }

    fn sync_visibility(&mut self, hidden: bool) -> bool {
        let is_hidden = self.visibility.hidden();
        if is_hidden == hidden {
            return false;
        }
        self.hover_due = None;
        self.view.hovered = false;
        self.set_inspector_hidden(is_hidden);
        let animate = !self.probe && !self.reduced_motion;
        if is_hidden {
            self.cancel_gesture();
            self.pause_lyrics_for_hide();
            if self.visibility.begin_hide(self.panels.last_now, animate) {
                self.pause_glass();
                // SAFETY: UI-thread popup; instant hide when probe or reduced motion.
                unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            }
        } else {
            self.desktop_layer.cancel_demotion(self.hwnd);
            self.visibility.begin_show(self.panels.last_now, animate);
            // SAFETY: UI-thread popup revealed without taking foreground focus.
            unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
        }
        if !self.probe {
            self.desktop_layer.sync_shell_timer(self.hwnd, !is_hidden);
        }
        true
    }
}

pub(super) fn outside(area: RECT, x: i32, y: i32) -> bool {
    x < area.left || x >= area.right || y < area.top || y >= area.bottom
}

// Use the same raw left-button events as MainWindow.Progress.cs. The layered
// window includes transparent margins, so excluding the entire HWND would
// cause clicks on the desktop next to the notch to be lost.
pub(super) struct Clicks {
    pub(super) opened_at: Option<u32>,
    pub(super) popup: Option<RECT>,
    pub(super) submenu: Option<RECT>,
    events: Arc<EventQueue<ShellEvent>>,
    hook: Option<i64>,
}

impl Default for Clicks {
    fn default() -> Self {
        Self {
            events: Arc::new(EventQueue::new(16, 0, super::OUTSIDE_CLICK)),
            opened_at: None,
            hook: None,
            popup: None,
            submenu: None,
        }
    }
}

impl Drop for Clicks {
    fn drop(&mut self) {
        self.events.set_target_hwnd(0);
        if let Some(handle) = self.hook.take()
            && !destroy_input_hook(handle)
        {
            report(format_args!("Outside click listener already stopped"));
        }
    }
}

impl Clicks {
    pub(super) fn pending(&self) -> bool {
        self.events.wait_non_empty(std::time::Duration::ZERO)
    }

    pub(super) fn start(&mut self, hwnd: isize) {
        self.events.set_target_hwnd(hwnd);
        match install_raw_mouse_hook(Arc::clone(&self.events), 0) {
            Ok(handle) => self.hook = Some(handle),
            Err(error) => report(format_args!(
                "Could not start outside click listener: {error}"
            )),
        }
    }

    #[cfg(test)]
    fn dismiss(&self, view: &mut MainView, area: RECT, now: f64) -> bool {
        self.route_clicks((view, area), (now, false), |_, _| {})
    }

    fn dismissal_blocked(view: &MainView, locked: bool) -> bool {
        locked
            || view.target() == NotchView::Compact
            || view.completing()
            || view.controls.pressed()
            || view.navigation.pressed()
            || view.mixer.dragging()
            || view.playback.held.is_some()
            || view.timer.held != crate::timer::Control::None
    }

    pub(super) fn route_clicks(
        &self,
        (view, area): (&mut MainView, RECT),
        (now, locked): (f64, bool),
        mut forward: impl FnMut(i32, i32),
    ) -> bool {
        let mut clicks = Vec::new();
        self.events.drain_into(&mut clicks, 16);
        for event in &clicks {
            if let ShellEvent::RawLeftClick { x, y, .. } = *event {
                forward(x, y);
            }
        }
        if Self::dismissal_blocked(view, locked)
        {
            return false;
        }
        // Raw input can arrive after the press that opened the shell. Compare
        // Win32 message ticks across wraparound, without blocking later clicks.
        let opening = !view.can_click_nav();
        if !clicks.iter().any(|event| {
            let ShellEvent::RawLeftClick { x, y, msg_time } = *event else {
                return false;
            };
            if opening
                && self
                    .opened_at
                    .is_some_and(|start| msg_time.wrapping_sub(start).cast_signed() <= 0)
            {
                return false;
            }
            outside(area, x, y)
                && self.popup.is_none_or(|popup| outside(popup, x, y))
                && self.submenu.is_none_or(|popup| outside(popup, x, y))
        }) {
            return false;
        }
        view.timer.cancel();
        view.navigate(NotchView::Compact, now);
        true
    }
}
