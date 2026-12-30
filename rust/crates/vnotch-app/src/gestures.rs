use super::{MainView, NotchView, Preview, TransportAction};
use crate::motion::SoftSpring;
use vnotch_core::platform::{
    GestureEndInput, GestureKind, GestureMoveInput, evaluate_gesture_end, evaluate_gesture_move,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn gesture_test_host(tag: &str) -> crate::Result<Preview> {
        use std::ptr::null_mut;
        use windows_sys::core::w;
        let root = std::env::temp_dir().join(format!("VNotch-{tag}-{}", std::process::id()));
        let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
        let mut view = MainView::new(crate::Layout {
            island: true,
            widget: true,
        })?;
        view.settings.enable_gesture_controls = true;
        view.settings.allow_notch_dragging = false;
        view.playback.snapshot.is_playing = true;
        let hwnd = super::super::power_win32::create(
            null_mut(),
            Default::default(),
            w!("VNotchGestureTest"),
            w!("V-Notch"),
        )?;
        super::super::create_preview(hwnd, view, preferences, true)
    }

    fn pointer_msg(host: &Preview, message: u32, y: f64) -> MSG {
        let scaled = vnotch_core::platform::round_to_i32_ties_even(y * host.surface.scale);
        MSG {
            hwnd: host.hwnd,
            message,
            lParam: (scaled as isize) << 16,
            ..Default::default()
        }
    }

    #[test]
    fn first_tap_opens_immediately_and_second_tap_collapses_with_double_tap() -> crate::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, WM_LBUTTONDOWN};
        let mut host = gesture_test_host("GesturesDoubleTap")?;
        let hwnd = host.hwnd;
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 20.0, 0)?;
        assert!(host.gestures.tracking());
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONUP, 15.0), 40.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Media);
        assert!(!host.gestures.pending_tap());
        assert_eq!(host.gestures.tap_delay(40.0), None);
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 200.0, 0)?;
        assert!(host.gestures.tracking());
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONUP, 15.0), 220.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Compact);
        assert_eq!(host.gestures.pulse, Some((Action::DoubleTap, 220.0)));
        host.view.frame(800.0);
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 820.0, 0)?;
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONUP, 15.0), 840.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Media);
        assert!(host.gesture_input().can_capture_second_tap(1190.0));
        assert!(!host.gesture_input().can_capture_second_tap(1191.0));
        exercise_widget(&mut host)?;
        drop(host);
        // SAFETY: This hidden test window belongs to the calling thread.
        unsafe { DestroyWindow(hwnd) };
        Ok(())
    }

    #[test]
    fn hidden_window_routes_middle_click_swipes_and_cancellation() -> crate::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, WM_LBUTTONDOWN};
        let mut host = gesture_test_host("GesturesSwipes")?;
        let hwnd = host.hwnd;
        host.pointer_input(&pointer_msg(&host, WM_MBUTTONDOWN, 15.0), 600.0, 0)?;
        assert_eq!(host.gestures.pulse, Some((Action::Middle, 600.0)));
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 1100.0, 0)?;
        host.pointer_input(&pointer_msg(&host, WM_MOUSEMOVE, 55.0), 1150.0, 0)?;
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONUP, 55.0), 1160.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Secondary);
        host.view.frame(2200.0);
        host.view.toggle(2250.0);
        host.view.frame(3500.0);
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 3520.0, 0)?;
        host.gesture_input().cancel_gesture();
        assert!(!host.gestures.tracking());
        assert!(!host.gestures.animating(3521.0));
        // SAFETY: The synthetic pointer press captured only the current thread's hidden test HWND.
        assert_ne!(unsafe { GetCapture() }, hwnd);
        drop(host);
        // SAFETY: This hidden test window belongs to the calling thread.
        unsafe { DestroyWindow(hwnd) };
        Ok(())
    }

    #[test]
    fn click_opens_immediately_when_gestures_disabled_or_drag_enabled() -> crate::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, WM_LBUTTONDOWN};
        let mut host = gesture_test_host("GesturesModes")?;
        let hwnd = host.hwnd;
        host.view.settings.enable_gesture_controls = false;
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 20.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Media);
        host.view.frame(700.0);
        host.view.toggle(710.0);
        host.view.frame(1300.0);
        host.view.settings.allow_notch_dragging = true;
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 1320.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Compact);
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONUP, 15.0), 1340.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Media);
        drop(host);
        // SAFETY: This hidden test window belongs to the calling thread.
        unsafe { DestroyWindow(hwnd) };
        Ok(())
    }

    #[test]
    fn compact_swipe_down_opens_file_tray_directly_without_media() -> crate::Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, WM_LBUTTONDOWN};
        let mut host = gesture_test_host("GesturesIdleSwipeDown")?;
        let hwnd = host.hwnd;
        host.view.playback.snapshot.is_playing = false;
        host.view.playback.snapshot.track.clear();
        host.view.settings.enable_hover_expand = false;
        assert!(!can_track(&host.view));
        assert!(can_track_compact_swipe_down(&host.view));
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 15.0), 100.0, 0)?;
        assert!(host.gestures.tracking());
        host.pointer_input(&pointer_msg(&host, WM_MOUSEMOVE, 55.0), 140.0, 0)?;
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONUP, 55.0), 150.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Secondary);
        drop(host);
        // SAFETY: This hidden test window belongs to the calling thread.
        unsafe { DestroyWindow(hwnd) };
        Ok(())
    }

    fn exercise_widget(host: &mut Preview) -> crate::Result<()> {
        use vnotch_core::platform::round_to_i32_ties_even;
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN;
        let scale = host.surface.scale;
        let width = host.view.frame(5100.).width;
        let left = (f64::from(crate::render::WIDTH) - width) / 2.;
        let hwnd = host.hwnd;
        let pointer = |message, x| MSG {
            hwnd,
            message,
            lParam: (round_to_i32_ties_even(90. * scale) as isize) << 16
                | round_to_i32_ties_even((left + x) * scale) as isize,
            ..Default::default()
        };
        host.pointer_input(&pointer(WM_LBUTTONDOWN, 410.), 5101., 0)?;
        assert!(host.gestures.dragging_widget());
        host.pointer_input(&pointer(WM_MOUSEMOVE, 376.), 5110., 0)?;
        host.pointer_input(&pointer(WM_LBUTTONUP, 370.), 5120., 0)?;
        assert_eq!(host.view.settings.expanded_widget, "wordclock");
        assert!(!host.gestures.dragging_widget());
        host.pointer_input(&pointer(WM_LBUTTONDOWN, 399.), 5600., 0)?;
        host.pointer_input(&pointer(WM_CANCELMODE, 399.), 5610., 0)?;
        assert_eq!(host.view.target(), NotchView::Media);
        host.pointer_input(&pointer(WM_LBUTTONDOWN, 399.), 5620., 0)?;
        host.pointer_input(&pointer(WM_LBUTTONUP, 399.), 5630., 0)?;
        assert_eq!(host.view.target(), NotchView::Timer);
        Ok(())
    }

    #[test]
    fn ai_usage_widget_opens_details_offline_and_settings_when_disabled_or_empty() {
        let mut data = vnotch_core::settings::NotchSettings {
            enable_ai_usage_monitoring: true,
            enable_local_only_mode: true,
            ai_usage_show_codex: true,
            ai_usage_show_claude: false,
            ..Default::default()
        };
        assert!(ai_usage_widget_opens_details(&data));
        data.ai_usage_show_codex = false;
        assert!(!ai_usage_widget_opens_details(&data));
        data.ai_usage_show_claude = true;
        assert!(ai_usage_widget_opens_details(&data));
        data.enable_ai_usage_monitoring = false;
        assert!(!ai_usage_widget_opens_details(&data));
    }

    #[test]
    fn widget_drag_distinguishes_taps_intent_and_a_single_early_switch() {
        let mut drag = WidgetDrag::new((100., 40.));
        assert_eq!(drag.update((78., 40.), false), WidgetAction::Cycle(true));
        assert_eq!(drag.update((130., 40.), true), WidgetAction::None);
        for (point, expected) in [
            ((112., 42.), WidgetAction::Cycle(false)),
            ((88., 54.), WidgetAction::Snap),
            ((106., 40.), WidgetAction::Snap),
            ((105., 45.), WidgetAction::Tap),
        ] {
            assert_eq!(WidgetDrag::new((100., 40.)).update(point, true), expected);
        }
    }

    #[test]
    fn swipe_consumes_the_release_and_respects_direction_and_cooldown() -> crate::Result<()> {
        let mut gestures = Gestures::new()?;
        for (at, point, expected) in [
            (10.0, (-40.0, 0.0), Some(Action::Next)),
            (390.0, (40.0, 0.0), None),
            (415.0, (40.0, 0.0), Some(Action::Previous)),
            (820.0, (0.0, 35.0), Some(Action::Secondary)),
        ] {
            gestures.begin((0.0, 0.0));
            assert_eq!(gestures.motion(point, at), expected);
            assert_eq!(gestures.motion(point, at + 1.0), None);
            assert_eq!(
                gestures.finish(point, at + 2.0),
                expected.is_none().then_some(Action::Click)
            );
            assert!(!gestures.tracking());
        }
        Ok(())
    }

    #[test]
    fn cancellation_and_double_taps_do_not_toggle_the_notch() -> crate::Result<()> {
        let mut gestures = Gestures::new()?;
        let point = (5.0, 5.0);
        gestures.begin(point);
        gestures.motion((25.0, 5.0), 20.0);
        assert!((gestures.translation(20.0) - 6.0).abs() < 1e-6);
        gestures.cancel(20.0);
        assert_eq!(gestures.finish(point, 30.0), None);
        assert!(gestures.translation(370.0).abs() < 1e-6);
        for (now, expected) in [
            (400.0, Some(Action::Click)),
            (750.0, Some(Action::DoubleTap)),
            (780.0, Some(Action::Click)),
        ] {
            gestures.begin(point);
            assert_eq!(gestures.finish(point, now), expected);
            assert!(!gestures.pending_tap());
            assert_eq!(gestures.tap_delay(now), None);
        }
        Ok(())
    }

    #[test]
    fn paused_track_accepts_swipes_only_on_idle_compact_shell() -> crate::Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_gesture_controls = true;
        view.settings.allow_notch_dragging = false;
        assert!(!can_track(&view));
        view.playback.snapshot.track = "Paused".into();
        assert!(can_track(&view));
        view.settings.allow_notch_dragging = true;
        assert!(!can_track(&view));
        view.settings.allow_notch_dragging = false;
        view.settings.enable_gesture_controls = false;
        assert!(!can_track(&view));
        view.settings.enable_gesture_controls = true;
        view.toggle(100.0);
        assert!(!can_track(&view));
        view.frame(1500.0);
        assert!(!can_track(&view));
        Ok(())
    }

    #[test]
    fn feedback_uses_wpf_keyframes_and_returns_to_idle() -> crate::Result<()> {
        let mut gestures = Gestures::new()?;
        for (action, peak, axes, end) in [
            (Action::Next, 80.0, (0.96, 0.96), 400.0),
            (Action::Previous, 80.0, (0.96, 0.96), 400.0),
            (Action::Middle, 75.0, (1.022, 0.94), 380.0),
            (Action::DoubleTap, 200.0, (1.06, 1.06), 450.0),
            (Action::Secondary, 120.0, (1.0, 1.08), 400.0),
        ] {
            gestures.feedback(action, 0.0);
            assert_eq!(gestures.axes(peak), axes);
            assert!(gestures.animating(peak));
            assert!(!gestures.animating(end));
            assert_eq!(gestures.axes(end), (1.0, 1.0));
            assert!(gestures.translation(end).abs() < 1e-6);
        }
        Ok(())
    }

    #[test]
    fn middle_button_up_is_consumed_when_gestures_enabled() -> crate::Result<()> {
        use std::ptr::null_mut;
        use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
        use windows_sys::core::w;
        let root = std::env::temp_dir().join(format!("VNotch-GesturesUp-{}", std::process::id()));
        let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
        let mut view = MainView::new(crate::Layout {
            island: true,
            widget: true,
        })?;
        view.settings.enable_gesture_controls = true;
        let hwnd = super::super::power_win32::create(
            null_mut(),
            Default::default(),
            w!("VNotchGestureUpTest"),
            w!("V-Notch"),
        )?;
        let mut host = super::super::create_preview(hwnd, view, preferences, true)?;
        let up = MSG {
            hwnd,
            message: WM_MBUTTONUP,
            ..Default::default()
        };
        assert_eq!(host.gesture_event(&up, 100.0), Some(false));
        host.view.settings.enable_gesture_controls = false;
        assert_eq!(host.gesture_event(&up, 110.0), None);
        drop(host);
        // SAFETY: Hidden test HWND created and owned by the calling thread.
        unsafe { DestroyWindow(hwnd) };
        Ok(())
    }

    #[test]
    fn swipe_down_in_expanded_non_secondary_view_opens_secondary_with_feedback() -> crate::Result<()>
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, WM_LBUTTONDOWN};
        let mut host = gesture_test_host("GesturesExpandedSwipeDown")?;
        let hwnd = host.hwnd;
        host.view.navigate(NotchView::Media, 0.0);
        let _ = host.view.frame(700.0);
        assert!(can_track_expanded_swipe_down(&host.view));
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONDOWN, 120.0), 720.0, 0)?;
        assert!(host.gestures.tracking());
        host.pointer_input(&pointer_msg(&host, WM_MOUSEMOVE, 165.0), 750.0, 0)?;
        host.pointer_input(&pointer_msg(&host, WM_LBUTTONUP, 165.0), 760.0, 0)?;
        assert_eq!(host.view.target(), NotchView::Secondary);
        assert_eq!(host.gestures.pulse, Some((Action::Secondary, 750.0)));
        let _ = host.view.frame(1400.0);
        assert!(!can_track_expanded_swipe_down(&host.view));
        drop(host);
        // SAFETY: Hidden test HWND created and owned by the calling thread.
        unsafe { DestroyWindow(hwnd) };
        Ok(())
    }

    #[test]
    fn reduced_motion_suppresses_swipe_rubber_band_and_bounce_pulse_axes() -> crate::Result<()> {
        let mut gestures = Gestures::new()?;
        gestures.set_reduced(true);
        gestures.begin((0.0, 0.0));
        assert_eq!(gestures.motion((20.0, 0.0), 10.0), None);
        assert!(gestures.translation(10.0).abs() < 1e-9);
        assert_eq!(gestures.motion((-40.0, 0.0), 20.0), Some(Action::Next));
        gestures.feedback(Action::Next, 20.0);
        assert_eq!(gestures.axes(80.0), (1.0, 1.0));
        assert!(gestures.translation(80.0).abs() < 1e-9);
        assert!(!gestures.animating(80.0));
        gestures.feedback(Action::DoubleTap, 100.0);
        assert_eq!(gestures.axes(200.0), (1.0, 1.0));
        assert!(!gestures.animating(200.0));
        Ok(())
    }
}

use crate::motion::{Frame, progress};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_CANCELMODE, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Click,
    DoubleTap,
    Middle,
    Next,
    Previous,
    Secondary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrackMode {
    Compact,
    CompactSwipeDown,
    ExpandedSwipeDown,
}

fn can_track_compact_swipe_down(view: &MainView) -> bool {
    view.settings.enable_gesture_controls
        && !view.settings.allow_notch_dragging
        && !view.running()
        && view.target() == NotchView::Compact
        && !view.completing()
        && view.notification.is_none()
        && view.device.is_none()
}

fn can_track(view: &MainView) -> bool {
    can_track_compact_swipe_down(view)
        && (view.playback.snapshot.is_playing || !view.playback.snapshot.track.is_empty())
}

fn can_track_expanded_swipe_down(view: &MainView) -> bool {
    view.settings.enable_gesture_controls
        && !view.settings.allow_notch_dragging
        && !view.running()
        && !matches!(view.target(), NotchView::Compact | NotchView::Secondary)
        && !view.completing()
        && view.notification.is_none()
        && view.device.is_none()
}

struct Tracking {
    origin: (f64, f64),
    triggered: bool,
    mode: TrackMode,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum WidgetAction {
    None,
    Drag(f64),
    Cycle(bool),
    Snap,
    Tap,
}

struct WidgetDrag {
    start: (f64, f64),
    switched: bool,
}

impl WidgetDrag {
    fn new(start: (f64, f64)) -> Self {
        Self {
            start,
            switched: false,
        }
    }

    fn update(&mut self, (x, y): (f64, f64), released: bool) -> WidgetAction {
        if self.switched {
            return WidgetAction::None;
        }
        let dx = x - self.start.0;
        let dy = (y - self.start.1).abs();
        if !released && dx.abs() >= 22. || released && dx.abs() >= 12. && dx.abs() > dy {
            self.switched = true;
            WidgetAction::Cycle(dx < 0.)
        } else if !released {
            WidgetAction::Drag(dx)
        } else if dx.abs() < 6. && dy < 6. {
            WidgetAction::Tap
        } else {
            WidgetAction::Snap
        }
    }
}

pub(super) struct Gestures {
    widget: Option<WidgetDrag>,
    tracking: Option<Tracking>,
    last_swipe: Option<f64>,
    last_tap: Option<f64>,
    tap_opened_at: Option<f64>,
    offset: f64,
    returning: Option<f64>,
    pulse: Option<(Action, f64)>,
    reduced: bool,
    spring: SoftSpring,
}

impl Gestures {
    pub(super) fn new() -> crate::Result<Self> {
        Ok(Self {
            widget: None,
            tracking: None,
            last_swipe: None,
            last_tap: None,
            tap_opened_at: None,
            offset: 0.0,
            returning: None,
            pulse: None,
            reduced: false,
            spring: SoftSpring::new()?,
        })
    }

    pub(super) fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
        if reduced {
            self.offset = 0.0;
            self.returning = None;
            self.pulse = None;
        }
    }

    pub(super) fn dragging_widget(&self) -> bool {
        self.widget.is_some()
    }

    pub(super) fn tracking(&self) -> bool {
        self.tracking.is_some()
    }

    #[cfg(test)]
    fn begin(&mut self, origin: (f64, f64)) {
        self.begin_with_mode(origin, TrackMode::Compact);
    }

    fn begin_with_mode(&mut self, origin: (f64, f64), mode: TrackMode) {
        self.tracking = Some(Tracking {
            origin,
            triggered: false,
            mode,
        });
        self.returning = None;
        self.offset = 0.0;
        self.pulse = None;
    }

    fn motion(&mut self, point: (f64, f64), now: f64) -> Option<Action> {
        let tracking = self.tracking.as_mut()?;
        if tracking.triggered {
            return None;
        }
        let movement = evaluate_gesture_move(GestureMoveInput {
            start_x: tracking.origin.0,
            start_y: tracking.origin.1,
            current_x: point.0,
            current_y: point.1,
            elapsed_ms: self.last_swipe.map_or(f64::MAX, |time| now - time),
        });
        let action = match (tracking.mode, movement.kind) {
            (TrackMode::Compact, GestureKind::None) => {
                self.offset = if self.reduced {
                    0.0
                } else {
                    (movement.dx * 0.3).clamp(-20.0, 20.0)
                };
                return None;
            }
            (
                TrackMode::CompactSwipeDown | TrackMode::ExpandedSwipeDown,
                GestureKind::None | GestureKind::SwipeLeft | GestureKind::SwipeRight,
            ) => return None,
            (TrackMode::Compact, GestureKind::SwipeLeft) => Action::Next,
            (TrackMode::Compact, GestureKind::SwipeRight) => Action::Previous,
            (_, GestureKind::SwipeDown) => Action::Secondary,
        };
        tracking.triggered = true;
        self.last_swipe = Some(now);
        self.last_tap = None;
        self.tap_opened_at = None;
        Some(action)
    }

    fn cancel(&mut self, now: f64) {
        self.tracking = None;
        self.last_tap = None;
        self.tap_opened_at = None;
        self.offset = self.translation(now);
        self.returning = (self.offset.abs() > f64::EPSILON).then_some(now);
    }

    fn finish(&mut self, point: (f64, f64), now: f64) -> Option<Action> {
        let tracking = self.tracking.take()?;
        self.offset = self.translation(now);
        self.returning = (self.offset.abs() > f64::EPSILON).then_some(now);
        if tracking.triggered {
            return None;
        }
        let end = evaluate_gesture_end(GestureEndInput {
            start_x: tracking.origin.0,
            start_y: tracking.origin.1,
            end_x: point.0,
            end_y: point.1,
            elapsed_tap_ms: self.last_tap.map_or(f64::MAX, |time| now - time),
        });
        if matches!(
            tracking.mode,
            TrackMode::CompactSwipeDown | TrackMode::ExpandedSwipeDown
        ) {
            self.last_tap = None;
            return end.is_tap.then_some(Action::Click);
        }
        if end.is_tap && !end.is_double_tap {
            self.last_tap = Some(now);
            return Some(Action::Click);
        }
        self.last_tap = None;
        Some(if end.is_double_tap {
            Action::DoubleTap
        } else {
            Action::Click
        })
    }
}

fn quad_out(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(2)
}

impl Gestures {
    fn feedback(&mut self, action: Action, now: f64) {
        self.pulse = (!self.reduced).then_some((action, now));
    }

    pub(super) fn pending_tap(&self) -> bool {
        let _ = self;
        false
    }

    pub(super) fn tap_delay(&self, now: f64) -> Option<std::time::Duration> {
        let _ = (self, now);
        None
    }

    pub(super) fn animating(&self, now: f64) -> bool {
        if self.reduced {
            return false;
        }
        self.returning.is_some_and(|at| now - at < 350.0)
            || self.pulse.is_some_and(|(action, at)| {
                let end = match action {
                    Action::Middle => 380.0,
                    Action::DoubleTap => 450.0,
                    _ => 400.0,
                };
                now - at < end
            })
    }

    fn translation(&self, now: f64) -> f64 {
        if self.reduced {
            return 0.0;
        }
        if let Some(at) = self.returning {
            return self.offset * (1.0 - self.spring.ease_out(progress(now - at, 350.0)));
        }
        if let Some((action @ (Action::Next | Action::Previous), at)) = self.pulse {
            let target = if action == Action::Next { -12.0 } else { 12.0 };
            let t = now - at;
            if t < 100.0 {
                return self.offset + (target - self.offset) * quad_out(progress(t, 100.0));
            }
            return target * (1.0 - self.spring.ease_out(progress(t - 100.0, 300.0)));
        }
        self.offset
    }

    fn pulse_in(action: Action, t: f64, first: f64) -> f64 {
        let p = progress(t, first);
        if action == Action::DoubleTap {
            p * p
        } else {
            quad_out(p)
        }
    }

    fn axes(&self, now: f64) -> (f64, f64) {
        if self.reduced {
            return (1.0, 1.0);
        }
        let Some((action, at)) = self.pulse else {
            return (1.0, 1.0);
        };
        let t = now - at;
        let (first, second, end, a, b) = match action {
            Action::Middle => (75.0, 190.0, 380.0, (1.022, 0.94), (0.988, 1.028)),
            Action::DoubleTap => (80.0, 200.0, 450.0, (0.92, 0.92), (1.06, 1.06)),
            Action::Next | Action::Previous => (80.0, 80.0, 350.0, (0.96, 0.96), (0.96, 0.96)),
            Action::Secondary => (120.0, 120.0, 400.0, (1.0, 1.08), (1.0, 1.08)),
            Action::Click => return (1.0, 1.0),
        };
        if t >= end {
            return (1.0, 1.0);
        }
        let (from, to, fraction) = if t < first {
            ((1.0, 1.0), a, Self::pulse_in(action, t, first))
        } else if t < second {
            (a, b, quad_out(progress(t - first, second - first)))
        } else {
            (
                b,
                (1.0, 1.0),
                self.spring.ease_out(progress(t - second, end - second)),
            )
        };
        (
            from.0 + (to.0 - from.0) * fraction,
            from.1 + (to.1 - from.1) * fraction,
        )
    }

    pub(super) fn apply(&self, frame: &mut Frame, now: f64) -> f64 {
        if frame.notification.is_some() || frame.device.is_some() || frame.peek.is_some() {
            return 0.0;
        }
        let (sx, sy) = self.axes(now);
        if let Some(music) = &mut frame.music {
            music.axes.0 *= sx;
            music.axes.1 *= sy;
        }
        frame.width *= sx;
        frame.height *= sy;
        self.translation(now)
    }
}

fn ai_usage_widget_opens_details(data: &vnotch_core::settings::NotchSettings) -> bool {
    data.enable_ai_usage_monitoring && (data.ai_usage_show_codex || data.ai_usage_show_claude)
}

impl<R> super::Surface<R> {
    fn gesture_point(&self, msg: &MSG) -> (f64, f64) {
        let point = super::unpack(msg.lParam.cast_unsigned());
        (
            f64::from(point.x) / self.scale,
            f64::from(point.y) / self.scale,
        )
    }
}

impl Gestures {
    fn capture(hwnd: super::HWND) -> bool {
        // SAFETY: The event runs on the UI thread that owns this live capture window.
        unsafe {
            SetCapture(hwnd);
            GetCapture() == hwnd
        }
    }

    fn reset_tracking(&mut self, hwnd: super::HWND) {
        if self.tracking() {
            Self::release_capture(hwnd);
        }
        self.tracking = None;
        self.last_tap = None;
        self.tap_opened_at = None;
        self.pulse = None;
        self.returning = None;
        self.offset = 0.0;
    }

    fn release_capture(hwnd: super::HWND) {
        // SAFETY: The UI thread checks the capture owner before changing mouse capture.
        unsafe {
            if GetCapture() == hwnd {
                ReleaseCapture();
            }
        }
    }
}

impl Gestures {
    fn command(
        &mut self,
        view: &mut MainView,
        action: Action,
        now: f64,
    ) -> Option<crate::media::Command> {
        let transport = match action {
            Action::DoubleTap => {
                self.collapse_tap_expand(view, now);
                TransportAction::TogglePlayPause
            }
            Action::Next => TransportAction::Next,
            Action::Previous => TransportAction::Previous,
            Action::Middle => TransportAction::TogglePlayPause,
            Action::Click | Action::Secondary => return None,
        };
        let delay = if action == Action::Middle {
            250.0
        } else {
            500.0
        };
        let command = view.playback.command(transport, now, delay);
        if view.target() == NotchView::Compact
            && (action == Action::DoubleTap || command.is_some() && !view.running())
        {
            self.feedback(action, now);
        }
        command
    }

    fn collapse_tap_expand(&mut self, view: &mut MainView, now: f64) {
        let recent = self
            .tap_opened_at
            .take()
            .is_some_and(|at| (0.0..=350.0).contains(&(now - at)));
        if recent && view.target() == NotchView::Media {
            view.navigate(NotchView::Compact, now);
        }
    }
}

enum WidgetEvent {
    Captured,
    Action(WidgetAction),
}

enum GestureEffect {
    Promote,
    Media(crate::media::Command),
}

pub(super) struct GestureInput<'a> {
    hwnd: super::HWND,
    gestures: &'a mut Gestures,
    view: &'a mut MainView,
    surface: &'a super::Surface,
    panels: &'a mut super::Panels,
    hover: &'a mut super::HoverTimer,
    preferences: &'a crate::settings::Preferences,
    weather: &'a super::window_workers::WeatherSession,
    dragging: bool,
    double_click: bool,
    reduced_motion: bool,
}

impl Preview {
    pub(super) fn gesture_input(&mut self) -> GestureInput<'_> {
        GestureInput {
            hwnd: self.hwnd,
            gestures: &mut self.gestures,
            view: &mut self.view,
            surface: &self.surface,
            panels: &mut self.panels,
            hover: &mut self.hover,
            preferences: &self.preferences,
            weather: &self.workers.weather,
            dragging: self.placement.dragging(),
            double_click: self.page_input.double_click,
            reduced_motion: self.reduced_motion,
        }
    }

    pub(super) fn widget_event(&mut self, msg: &MSG, now: f64) -> crate::Result<Option<bool>> {
        let Some(action) = self.gesture_input().widget_action(msg) else {
            return Ok(None);
        };
        let WidgetEvent::Action(action) = action else {
            return Ok(Some(false));
        };
        if let Some(section) = self.gesture_input().apply_widget_action(action, now)? {
            self.open_settings(section, now)?;
        }
        Ok(Some(true))
    }

    pub(super) fn gesture_event(&mut self, msg: &MSG, now: f64) -> Option<bool> {
        let (handled, action) = self.gesture_input().gesture_action(msg, now)?;
        if let Some(effect) =
            action.and_then(|action| self.gesture_input().perform_gesture(action, now))
        {
            match effect {
                GestureEffect::Promote => self
                    .z_order()
                    .promote_for_interaction(super::desktop_layer::millis_i64(now)),
                GestureEffect::Media(command) => self.media_input().send(command),
            }
        }
        Some(handled)
    }
}

impl GestureInput<'_> {
    pub(super) fn cancel_gesture(&mut self) {
        if self.gestures.widget.take().is_some() {
            self.view.widget_motion = crate::widgets::WidgetMotion::default();
            Gestures::release_capture(self.hwnd);
        }
        self.gestures.reset_tracking(self.hwnd);
    }

    pub(super) fn begin_widget(&mut self, msg: &MSG) -> bool {
        if self.view.settings.expanded_widget == "none"
            || self.view.playback.lyrics.active()
            || self.panels.inspector_drag()
            || self.view.completing()
        {
            return false;
        }
        if Gestures::capture(self.hwnd) {
            self.gestures.widget = Some(WidgetDrag::new(self.surface.gesture_point(msg)));
            self.hover.cancel();
        }
        true
    }

    fn widget_action(&mut self, msg: &MSG) -> Option<WidgetEvent> {
        let point = self.surface.gesture_point(msg);
        let Some(drag) = &mut self.gestures.widget else {
            return None;
        };
        let action = match msg.message {
            // SAFETY: An earlier capture notification can arrive after a new press.
            super::RELEASE if unsafe { GetCapture() } == self.hwnd => {
                return Some(WidgetEvent::Captured);
            }
            WM_MOUSEMOVE | WM_LBUTTONUP
                if self.view.target() == NotchView::Media
                    && !self.view.running()
                    && !self.view.playback.lyrics.active() =>
            {
                drag.update(point, msg.message == WM_LBUTTONUP)
            }
            WM_MOUSEMOVE | WM_LBUTTONUP | super::RELEASE | WM_CANCELMODE => WidgetAction::Snap,
            _ => return None,
        };
        if msg.message != WM_MOUSEMOVE || action == WidgetAction::Snap {
            self.gestures.widget = None;
            Gestures::release_capture(self.hwnd);
        }
        Some(WidgetEvent::Action(action))
    }

    fn apply_widget_action(
        &mut self,
        action: WidgetAction,
        now: f64,
    ) -> crate::Result<Option<crate::settings_editor::Section>> {
        match action {
            WidgetAction::Cycle(forward) => self.cycle_widget(forward, now)?,
            WidgetAction::Drag(dx) if !self.reduced_motion => self.view.widget_motion.drag(dx),
            WidgetAction::Snap | WidgetAction::Tap => {
                self.view.widget_motion.snap(now);
                if action == WidgetAction::Tap {
                    return Ok(self.tap_widget(now));
                }
            }
            _ => {}
        }
        Ok(None)
    }

    fn cycle_widget(&mut self, forward: bool, now: f64) -> crate::Result<()> {
        if self.panels.settings_write_pending() {
            self.view.widget_motion.snap(now);
            return Ok(());
        }
        let current = &mut self.view.settings.expanded_widget;
        let next = crate::widgets::next_widget(current, forward);
        self.preferences.save_widget(next)?;
        if !self.reduced_motion {
            self.view.widget_motion.switch(current, forward, now);
        }
        next.clone_into(current);
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.external_widget(next);
            dialog.paint(false)?;
        }
        Ok(())
    }

    fn tap_widget(&mut self, now: f64) -> Option<crate::settings_editor::Section> {
        use crate::settings_editor::Section;
        let data = &self.view.settings;
        match data.expanded_widget.as_str() {
            "clock" | "wordclock" | "digitalclock" => self.view.navigate(NotchView::Timer, now),
            "calendar" => {
                self.view.calendar.reset(now, self.reduced_motion);
            }
            "aiusage" if ai_usage_widget_opens_details(data) => {
                self.view.navigate(NotchView::AiUsage, now);
            }
            "aiusage" => return Some(Section::AiUsage),
            "weather" if !data.enable_weather => return Some(Section::System),
            "weather" if !crate::widgets::weather_enabled(data, false) => {
                return Some(Section::Privacy);
            }
            "weather" if self.view.forecast.is_none() => {
                self.weather.request_refresh();
            }
            "weather" => self.view.navigate(NotchView::Compact, now),
            _ => {}
        }
        None
    }

    pub(super) fn can_capture_second_tap(&self, now: f64) -> bool {
        let data = &self.view.settings;
        let media = &self.view.playback.snapshot;
        data.enable_gesture_controls
            && !data.allow_notch_dragging
            && self
                .gestures
                .tap_opened_at
                .is_some_and(|at| (0.0..=350.0).contains(&(now - at)))
            && self.view.target() == NotchView::Media
            && (media.is_playing || !media.track.is_empty())
            && !self.panels.inspector_locked()
            && !self.panels.notch.in_spotlight()
    }

    fn hits_timer_control(&mut self, msg: &MSG, now: f64) -> bool {
        if self.view.target() != NotchView::Timer {
            return false;
        }
        let (x, y) = self.surface.page_point(self.view, msg.lParam, now);
        (34.0..362.0).contains(&y)
            && (20.0..580.0).contains(&x)
            && crate::timer::Control::at(x, y) != crate::timer::Control::None
    }

    pub(super) fn begin_gesture(&mut self, msg: &MSG, now: f64) -> bool {
        if self.panels.inspector_drag() || self.panels.notch.in_spotlight() {
            return false;
        }
        let mode = if can_track(self.view) || self.can_capture_second_tap(now) {
            TrackMode::Compact
        } else if can_track_compact_swipe_down(self.view) {
            TrackMode::CompactSwipeDown
        } else if can_track_expanded_swipe_down(self.view) && !self.hits_timer_control(msg, now) {
            TrackMode::ExpandedSwipeDown
        } else {
            return false;
        };
        if !Gestures::capture(self.hwnd) {
            return false;
        }
        self.hover.cancel();
        self.gestures.set_reduced(self.reduced_motion);
        self.gestures
            .begin_with_mode(self.surface.gesture_point(msg), mode);
        true
    }

    fn tap_event(&mut self, msg: &MSG) -> Option<(bool, Option<Action>)> {
        if msg.message == WM_MBUTTONUP && self.view.settings.enable_gesture_controls {
            return Some((false, None));
        }
        if msg.message == WM_MBUTTONDOWN {
            self.gestures.last_tap = None;
            self.gestures.tap_opened_at = None;
            if !self.view.settings.enable_gesture_controls
                || self.panels.notch.in_spotlight()
                || self.dragging
                || self.view.mixer.dragging()
                || self.view.volume.dragging()
            {
                return Some((false, None));
            }
            self.gestures.set_reduced(self.reduced_motion);
            return Some((true, Some(Action::Middle)));
        }
        None
    }

    fn release_gesture_capture(
        &mut self,
        msg: &MSG,
        point: (f64, f64),
        now: f64,
    ) -> (bool, Option<Action>) {
        // SAFETY: The UI thread checks the capture owner before changing mouse capture.
        unsafe {
            if GetCapture() == self.hwnd {
                if msg.message == super::RELEASE {
                    return (false, None);
                }
                ReleaseCapture();
            }
        }
        let action = if msg.message == WM_LBUTTONUP
            && self.view.settings.enable_gesture_controls
            && !self.panels.notch.in_spotlight()
        {
            self.gestures.finish(point, now)
        } else {
            self.gestures.cancel(now);
            None
        };
        (true, action)
    }

    fn gesture_action(&mut self, msg: &MSG, now: f64) -> Option<(bool, Option<Action>)> {
        if let Some(handled) = self.tap_event(msg) {
            return Some(handled);
        }
        if !self.gestures.tracking() {
            return None;
        }
        self.gestures.set_reduced(self.reduced_motion);
        let point = self.surface.gesture_point(msg);
        match msg.message {
            WM_MOUSEMOVE => Some((true, self.gestures.motion(point, now))),
            super::WM_MOUSELEAVE => Some((false, None)),
            WM_LBUTTONUP | super::RELEASE | WM_CANCELMODE => {
                Some(self.release_gesture_capture(msg, point, now))
            }
            _ => None,
        }
    }

    fn perform_click(&mut self, now: f64) -> Option<GestureEffect> {
        if !self.panels.inspector_locked() && can_track_compact_swipe_down(self.view) {
            self.gestures.tap_opened_at = can_track(self.view)
                .then_some(self.gestures.last_tap)
                .flatten();
            self.view.timer.cancel();
            self.view.toggle(now);
            return Some(GestureEffect::Promote);
        }
        if can_track_expanded_swipe_down(self.view) {
            self.view
                .background_click(now, (self.panels.inspector_locked(), self.double_click));
        }
        self.gestures.last_tap = None;
        self.gestures.tap_opened_at = None;
        None
    }

    fn perform_gesture(&mut self, action: Action, now: f64) -> Option<GestureEffect> {
        match action {
            Action::Click => return self.perform_click(now),
            Action::Secondary => {
                if !self.panels.inspector_locked()
                    && (can_track_compact_swipe_down(self.view)
                        || can_track_expanded_swipe_down(self.view))
                {
                    self.gestures.feedback(action, now);
                    self.view.timer.cancel();
                    self.view.navigate(NotchView::Secondary, now);
                    return Some(GestureEffect::Promote);
                }
                return None;
            }
            _ => {}
        }
        self.gestures
            .command(self.view, action, now)
            .map(GestureEffect::Media)
    }
}
