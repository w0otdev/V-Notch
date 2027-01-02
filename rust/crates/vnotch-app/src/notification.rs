//! Timing and gestures from `MainWindow.AppNotificationMotion.cs`.
use crate::motion::{Curve, Frame, SoftSpring, exponential, mix, progress, spline};
use std::sync::OnceLock;
use vnotch_core::platform::{
    DragReleaseInput, DragStepInput, NotificationDragState, eval_notification_drag_release,
    step_notification_drag,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn shell() -> Frame {
        Frame {
            width: 230.0,
            height: 34.0,
            radius: 8.0,
            ..Frame::default()
        }
    }

    fn banner() -> Banner {
        Banner::new(&shell(), (404.8, 78.0, 24.0), Some(1500), 0.0)
    }

    #[test]
    fn hold_pauses_remaining_time_and_dismissal_returns_to_compact() {
        let mut state = banner();
        let mut frame = shell();
        state.apply(&mut frame, 20.0);
        assert!(frame.width > 230.0);
        assert!((frame.height - 34.0).abs() < f64::EPSILON);
        state.hover(true, 800.0);
        assert!(state.apply(&mut frame, 4000.0));
        assert!(!state.animating());
        state.hover(false, 4000.0);
        assert!(state.apply(&mut frame, 4699.0));
        assert!(!state.closing());
        assert!(state.apply(&mut frame, 4700.0));
        assert!(state.closing());
        assert!(!state.apply(&mut frame, 4980.0));
    }

    #[test]
    fn keyboard_activation_is_immediate_only_on_success() {
        let mut state = banner();
        let mut frame = shell();
        assert!(state.begin_activation(800.0, true));
        assert!(!state.begin_activation(810.0, false));
        state.apply(&mut frame, 810.0);
        assert!(frame.notification.unwrap().badge_bounce < 0.0);
        state.finish_activation(false, 1100.0);
        assert_eq!(state.deadline(), Some(1800.0));
        assert!(state.begin_activation(1200.0, true));
        state.finish_activation(true, 1300.0);
        assert!(!state.apply(&mut frame, 1300.0));
    }

    #[test]
    fn reduced_motion_keeps_press_opacity_without_lift_rotation_or_rebound() {
        let mut state = banner();
        let mut frame = shell();
        state.hover(true, 100.0);
        state.press((40.0, 20.0), 200);
        state.set_reduced(true);
        state.apply(&mut frame, 290.0);
        let pose = frame.notification.unwrap();
        assert_eq!(
            (pose.icon_lift, pose.icon_scale_delta, pose.press_y),
            (0.0, 0.0, 0.0)
        );
        assert_eq!(pose.badge_bounce, 0.0);
        assert!((pose.hover_surface - 0.065).abs() < 1e-6);
        state.drag((65.0, 20.0), 300);
        state.apply(&mut frame, 310.0);
        assert_eq!(frame.notification.unwrap().tilt, 0.0);
        state.cancel(320.0);
        state.apply(&mut frame, 320.0);
        assert_eq!(frame.notification.unwrap().offset, (0.0, 0.0));
        state.dismiss(350.0, 0);
        assert!(!state.apply(&mut frame, 350.0));
    }

    #[test]
    fn hover_spring_can_pass_the_target_and_settles_at_the_wpf_keyframe() {
        let mut state = banner();
        let mut frame = shell();
        state.hover(true, 800.0);
        state.apply(&mut frame, 990.0);
        let peak = frame.notification.unwrap();
        assert!(peak.icon_lift > 1.0 && peak.icon_scale_delta > 0.12);
        state.apply(&mut frame, 1220.0);
        assert_eq!(frame.notification.unwrap().icon_lift, 1.0);
    }

    #[test]
    fn dragging_during_entrance_freezes_content_and_owns_its_opacity() {
        let mut state = banner();
        let mut frame = shell();
        state.apply(&mut frame, 50.0);
        let start = frame.notification.unwrap();
        state.press((100.0, 20.0), 50);
        state.drag((120.0, 20.0), 50);
        state.apply(&mut frame, 180.0);
        let dragged = frame.notification.unwrap();
        assert_eq!(dragged.y, start.y);
        assert_eq!(dragged.alpha, 1.0 - state.shift.fade);
        state.cancel(180.0);
        state.apply(&mut frame, 180.0);
        assert_eq!(frame.notification.unwrap().y, start.y);
        state.apply(&mut frame, 420.0);
        let returned = frame.notification.unwrap();
        assert_eq!((returned.y, returned.alpha), (0.0, 1.0));
    }

    #[test]
    fn early_release_rebounds_with_a_spring_and_does_not_restart_on_dismiss() {
        let mut state = banner();
        let mut frame = shell();
        state.press((100.0, 0.0), 800);
        state.drag((122.0, 2.0), 900);
        state.apply(&mut frame, 900.0);
        let dragged = frame.notification.unwrap();
        state.cancel(900.0);
        state.apply(&mut frame, 960.0);
        let returning = frame.notification.unwrap();
        assert!((returning.offset.0 - dragged.offset.0 * (1.0 - spring(0.25))).abs() < 1e-6);
        state.dismiss(960.0, 0);
        state.apply(&mut frame, 960.0);
        assert_eq!(frame.notification.unwrap().offset, returning.offset);
    }

    #[test]
    fn replacing_a_swiped_banner_returns_the_live_offsets_to_zero() {
        let mut state = banner();
        let mut frame = shell();
        state.press((100.0, 0.0), 800);
        state.drag((250.0, 0.0), 880);
        state.release(250.0, 890);
        state.apply(&mut frame, 940.0);
        let exiting = frame.notification.unwrap();
        assert!(exiting.x > 0.0 && exiting.offset.0 > 0.0);
        let mut next = Banner::new(&frame, (405.0, 80.0, 24.0), None, 940.0);
        next.apply(&mut frame, 940.0);
        assert_eq!(frame.notification.unwrap().offset, exiting.offset);
        assert_eq!(frame.notification.unwrap().tilt, 0.0);
        next.apply(&mut frame, 1180.0);
        let pose = frame.notification.unwrap();
        assert_eq!((pose.x, pose.offset), (0.0, (0.0, 0.0)));
    }

    #[test]
    fn quota_hover_only_animates_the_surface_and_holds_its_timeout() {
        let mut state = Banner::quota(&shell(), (380.0, 130.0, 22.0), 0.0);
        let mut frame = shell();
        state.hover(true, 800.0);
        state.apply(&mut frame, 980.0);
        let pose = frame.notification.unwrap();
        assert_eq!(pose.hover_surface, 0.035);
        assert_eq!(
            (pose.icon_lift, pose.icon_scale_delta, pose.light_opacity),
            (0.0, 0.0, 0.0)
        );
        assert!(!state.animating());
        assert_eq!(state.deadline(), None);
    }

    #[test]
    fn quota_opacity_uses_the_shorter_apple_exit() {
        let mut state = Banner::quota(&shell(), (380.0, 96.0, 22.0), 0.0);
        let mut frame = shell();
        state.apply(&mut frame, 800.0);
        state.dismiss(800.0, 0);
        state.apply(&mut frame, 880.0);
        assert!(
            (frame.notification.unwrap().alpha - (1.0 - Curve::AppleOut.sample(0.5))).abs() < 1e-6
        );
        state.apply(&mut frame, 960.0);
        assert_eq!(frame.notification.unwrap().alpha, 0.0);
    }

    #[test]
    fn activation_waits_for_the_result_and_resumes_after_failure() {
        let mut state = banner();
        let mut frame = shell();
        assert!(state.begin_activation(800.0, false));
        assert!(!state.begin_activation(801.0, false));
        assert!(state.apply(&mut frame, 5000.0));
        assert!(!state.closing());
        state.finish_activation(false, 5000.0);
        assert!(state.apply(&mut frame, 5699.0));
        assert!(!state.closing());
        assert!(state.begin_activation(5699.0, false));
        state.finish_activation(true, 5710.0);
        assert!(state.closing());
    }

    #[test]
    fn drag_below_threshold_returns_and_flick_dismisses_without_click() {
        let mut state = banner();
        state.press((100.0, 0.0), 800);
        state.drag((114.0, 1.0), 920);
        assert!(!state.release(114.0, 1100));
        assert!(!state.closing());
        state.press((100.0, 0.0), 1400);
        state.drag((260.0, 1.0), 1480);
        assert!(!state.release(260.0, 1490));
        assert!(state.closing());
    }

    #[test]
    fn replacement_starts_at_current_size_and_pinned_stops_redrawing() {
        let mut first = banner();
        let mut frame = shell();
        first.apply(&mut frame, 150.0);
        let mut replacement = Banner::new(&frame, (404.8, 67.0, 24.0), None, 150.0);
        let mut next = shell();
        assert!(replacement.apply(&mut next, 150.0));
        assert!((frame.width - next.width).abs() < f64::EPSILON);
        assert!(replacement.apply(&mut next, 50000.0));
        assert!(!replacement.animating());
        replacement.press((12.0, 12.0), 51000);
        assert!(replacement.release(12.0, 51010));
    }

    #[test]
    fn hover_and_press_surface_and_badge_bounce_settle_to_idle() {
        let mut state = Banner::new(&shell(), (404.8, 78.0, 24.0), None, 0.0);
        let mut frame = shell();
        state.apply(&mut frame, 800.0);
        assert!(!state.animating());
        assert_eq!(frame.notification.unwrap().hover_surface, 0.0);
        assert_eq!(frame.notification.unwrap().badge_bounce, 0.0);
        state.hover(true, 900.0);
        state.apply(&mut frame, 1080.0);
        let hovered = frame.notification.unwrap();
        assert!((hovered.hover_surface - 0.035).abs() < 1e-5);
        assert!(hovered.icon_lift > 0.5);
        state.apply(&mut frame, 1325.0);
        assert!(!state.animating());
        state.press((20.0, 20.0), 1400);
        state.apply(&mut frame, 1410.0);
        let mid = frame.notification.unwrap();
        assert!(mid.badge_bounce < 0.0 && mid.hover_surface > 0.035);
        state.apply(&mut frame, 1550.0);
        assert!((frame.notification.unwrap().badge_bounce - 0.035).abs() < 1e-5);
        state.apply(&mut frame, 1700.0);
        assert!(!state.animating());
        assert_eq!(frame.notification.unwrap().badge_bounce, 0.0);
    }

    #[test]
    fn hover_light_tracks_pointer_locks_on_press_and_clears_on_drag_or_quota() {
        let mut state = Banner::new(&shell(), (404.8, 78.0, 24.0), None, 0.0);
        let mut frame = shell();
        state.apply(&mut frame, 800.0);
        assert!(!state.set_light((0.2, 0.3)));
        state.hover(true, 900.0);
        assert!(state.set_light((0.25, 0.75)));
        assert!(!state.set_light((0.25, 0.75)));
        state.apply(&mut frame, 1080.0);
        let hovered = frame.notification.unwrap();
        assert!((hovered.light_opacity - 0.35).abs() < 1e-5);
        assert_eq!(hovered.light_offset, (-0.25, 0.25));
        state.press((100.0, 20.0), 1100);
        assert!(!state.set_light((0.9, 0.1)));
        state.apply(&mut frame, 1190.0);
        assert!((frame.notification.unwrap().light_opacity - 0.65).abs() < 1e-5);
        state.drag((125.0, 20.0), 1200);
        state.apply(&mut frame, 1380.0);
        let dragged = frame.notification.unwrap();
        assert!(dragged.dragging);
        assert!(dragged.light_opacity.abs() < 1e-5 && dragged.hover_surface.abs() < 1e-5);
        let mut quota = Banner::quota(&shell(), (380.0, 96.0, 22.0), 0.0);
        quota.hover(true, 900.0);
        assert!(!quota.set_light((0.2, 0.2)));
        quota.apply(&mut frame, 1080.0);
        assert_eq!(frame.notification.unwrap().light_opacity, 0.0);
    }

    #[test]
    fn reduced_motion_and_immediate_dismiss_skip_long_banner_animations() {
        let mut state = Banner::new(&shell(), (404.8, 78.0, 24.0), Some(1500), 0.0);
        state.set_reduced(true);
        let mut frame = shell();
        assert!(state.apply(&mut frame, 10.0));
        assert_eq!((frame.width, frame.height), (404.8, 78.0));
        assert_eq!(frame.notification.unwrap().blur, 0.0);
        assert!(state.apply(&mut frame, 95.0));
        assert!(!state.animating());
        state.hover(true, 100.0);
        assert!(!state.set_light((0.8, 0.5)));
        state.trigger_pulse(110.0);
        state.apply(&mut frame, 120.0);
        assert_eq!(frame.notification.unwrap().badge_bounce, 0.0);
        state.dismiss_immediate(130.0);
        assert!(!state.apply(&mut frame, 130.0));
    }
}

const ENTER: f64 = 700.0;
const EXIT: f64 = 280.0;
const LEAD: f64 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Pose {
    pub shell: (f64, f64, f64),
    pub age: f64,
    pub exit_age: Option<f64>,
    pub alpha: f64,
    pub scale: f64,
    pub y: f64,
    pub x: f64,
    pub offset: (f64, f64),
    pub blur: f64,
    pub press_y: f64,
    pub progress_dim: f64,
    pub tilt: f64,
    pub reduced: bool,
    pub hover_surface: f64,
    pub light_opacity: f64,
    pub light_offset: (f64, f64),
    pub dragging: bool,
    pub badge_bounce: f64,
    pub icon_lift: f64,
    pub icon_scale_delta: f64,
    pub progress: Option<f64>,
}

#[derive(Clone, Copy, Default)]
enum IconLiftKind {
    Lift,
    #[default]
    Settle,
    Press,
}

#[derive(Clone, Copy, Default)]
struct IconLift {
    from: f64,
    from_scale: f64,
    to: f64,
    started: f64,
    kind: IconLiftKind,
}

impl IconLift {
    fn duration(self) -> f64 {
        match self.kind {
            IconLiftKind::Lift => 420.0,
            IconLiftKind::Settle => 240.0,
            IconLiftKind::Press => 90.0,
        }
    }

    fn value(self, now: f64, reduced: bool) -> (f64, f64) {
        if reduced {
            return (0.0, 0.0);
        }
        let t = progress(now - self.started, self.duration());
        if t >= 1.0 {
            return (self.to.max(0.0), self.to * 0.12);
        }
        let eased = match self.kind {
            IconLiftKind::Lift => thumb_spring_ease(t),
            IconLiftKind::Settle => spring(t),
            IconLiftKind::Press => Curve::AppleOut.sample(t),
        };
        (
            self.from + (self.to.max(0.0) - self.from) * eased,
            self.from_scale + (self.to * 0.12 - self.from_scale) * eased,
        )
    }

    fn animating(self, now: f64, reduced: bool) -> bool {
        !reduced
            && now - self.started < self.duration()
            && ((self.from - self.to.max(0.0)).abs() > 1e-6
                || (self.from_scale - self.to * 0.12).abs() > 1e-6)
    }
}

fn thumb_spring_ease(t: f64) -> f64 {
    static SPRING: OnceLock<Option<SoftSpring>> = OnceLock::new();
    match SPRING.get_or_init(|| SoftSpring::new().ok()) {
        Some(ease) => ease.ease_out(t),
        None => spring(t),
    }
}

struct Pointer {
    origin: (f64, f64),
    motion: NotificationDragState,
}

#[derive(Clone, Copy, Default)]
struct Shift {
    x: f64,
    y: f64,
    fade: f64,
    content_y: Option<f64>,
}

#[derive(Clone, Copy, Default)]
struct Feedback {
    surface: f64,
    light: f64,
    press_y: f64,
    progress_dim: f64,
}

impl Feedback {
    fn from_pose(pose: Pose) -> Self {
        Self {
            surface: pose.hover_surface,
            light: pose.light_opacity,
            press_y: pose.press_y,
            progress_dim: pose.progress_dim,
        }
    }
}

#[derive(Default)]
struct Countdown {
    duration: Option<f64>,
    visible: bool,
    paused: f64,
    held: Option<f64>,
}

#[derive(Clone, Copy, Default)]
struct BannerFlags {
    quota: bool,
    reduced: bool,
    immediate_exit: bool,
}

pub struct Banner {
    start: f64,
    from: (f64, f64, f64),
    target: (f64, f64, f64),
    pose: Pose,
    initial: Pose,
    exit: Option<(f64, f64)>,
    timer: Countdown,
    hover: bool,
    activation: Option<bool>,
    pointer: Option<Pointer>,
    shift: Shift,
    rebound: Option<f64>,
    feedback: (Feedback, Feedback, f64),
    icon_lift: IconLift,
    light_offset: (f64, f64),
    pulse_start: Option<f64>,
    flags: BannerFlags,
    animate: bool,
}

// DampedSpringEase(1) is the critically damped step sampled by the WPF clock.
fn spring(t: f64) -> f64 {
    let response = |u: f64| 1.0 - (1.0 + u) * (-u).exp();
    response(12.0 * t) / response(12.0)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Process uptime remains within the exact integer range of an f64"
)]
fn elapsed_ms(ms: i64) -> f64 {
    ms as f64
}

fn ease(t: f64) -> f64 {
    spline(t, (0.4, 0.0), (0.2, 1.0))
}

fn dimensions(frame: &Frame) -> (f64, f64, f64) {
    (frame.width, frame.height, frame.radius)
}

impl Banner {
    pub fn new(frame: &Frame, target: (f64, f64, f64), duration: Option<i32>, now: f64) -> Self {
        let initial = frame.notification.unwrap_or(Pose {
            scale: 0.96,
            y: -4.0,
            ..Default::default()
        });
        Self {
            start: now,
            from: dimensions(frame),
            target,
            pose: initial,
            initial,
            exit: None,
            timer: Countdown {
                duration: duration.map(f64::from),
                visible: true,
                ..Countdown::default()
            },
            hover: false,
            activation: None,
            pointer: None,
            shift: Shift {
                x: initial.offset.0,
                y: initial.offset.1,
                ..Default::default()
            },
            rebound: (initial.offset != (0.0, 0.0)).then_some(now),
            feedback: (Feedback::default(), Feedback::default(), now),
            icon_lift: IconLift::default(),
            light_offset: (0.0, 0.0),
            pulse_start: None,
            flags: BannerFlags::default(),
            animate: true,
        }
    }

    pub fn quota(frame: &Frame, target: (f64, f64, f64), now: f64) -> Self {
        let mut banner = Self::new(frame, target, Some(5000), now);
        banner.timer.visible = false;
        banner.flags.quota = true;
        banner
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.flags.reduced = reduced;
        if reduced {
            self.pulse_start = None;
            self.icon_lift = IconLift::default();
            if self.rebound.take().is_some() {
                self.shift = Shift::default();
            }
        }
    }

    pub fn inherit_hover(&mut self, previous: &Self, now: f64) {
        if previous.hovered() && !previous.closing() {
            self.light_offset = previous.light_offset;
            self.hover(true, now);
        }
    }

    pub fn dragging(&self) -> bool {
        self.pointer
            .as_ref()
            .is_some_and(|pointer| pointer.motion.is_dragging)
    }

    pub fn set_light(&mut self, norm: (f64, f64)) -> bool {
        if self.flags.reduced || self.flags.quota || self.closing() || !self.hover || self.pressed()
        {
            return false;
        }
        let next = (norm.0.clamp(0.0, 1.0) - 0.5, norm.1.clamp(0.0, 1.0) - 0.5);
        let moved = (next.0 - self.light_offset.0).abs() > 1e-4
            || (next.1 - self.light_offset.1).abs() > 1e-4;
        if moved {
            self.light_offset = next;
        }
        moved
    }

    pub fn trigger_pulse(&mut self, now: f64) {
        if !self.closing() && !self.flags.quota && !self.flags.reduced {
            self.pulse_start = Some(now);
            self.animate = true;
        }
    }

    pub fn dismiss_immediate(&mut self, now: f64) {
        if self.closing() {
            return;
        }
        self.flags.immediate_exit = true;
        self.dismiss(now, 0);
    }

    pub fn deadline(&self) -> Option<f64> {
        if self.closing() || self.timer.held.is_some() {
            return None;
        }
        self.timer
            .duration
            .map(|ms| self.start + self.timer.paused + ms)
    }

    pub fn animating(&self) -> bool {
        self.animate
    }

    pub fn closing(&self) -> bool {
        self.exit.is_some()
    }

    pub fn pressed(&self) -> bool {
        self.pointer.is_some()
    }

    pub fn hovered(&self) -> bool {
        self.hover
    }

    pub fn hover(&mut self, hovered: bool, now: f64) {
        if !self.closing() && self.hover != hovered {
            self.hover = hovered;
            self.update_hold(now);
        }
    }

    pub fn begin_activation(&mut self, now: f64, keyboard: bool) -> bool {
        if self.activation.is_some() || self.closing() {
            return false;
        }
        self.activation = Some(keyboard);
        if keyboard {
            self.trigger_pulse(now);
        }
        self.update_timer(now);
        true
    }

    pub fn finish_activation(&mut self, opened: bool, now: f64) {
        let Some(keyboard) = self.activation.take() else {
            return;
        };
        if opened && keyboard {
            self.dismiss_immediate(now);
        } else if opened {
            self.dismiss(now, 0);
        } else {
            self.update_timer(now);
        }
    }

    fn update_hold(&mut self, now: f64) {
        self.animate = true;
        let (feedback, lift_to, lift_kind) = if self.dragging() {
            (0.0, 0.0, IconLiftKind::Press)
        } else if self.pressed() {
            (-1.0, -0.5, IconLiftKind::Press)
        } else if self.hover {
            (1.0, 1.0, IconLiftKind::Lift)
        } else {
            (0.0, 0.0, IconLiftKind::Settle)
        };
        let target = Feedback {
            surface: hover_surface(feedback),
            light: light_opacity(feedback, self.flags.quota || self.flags.reduced),
            press_y: f64::from(feedback < 0.0 && !self.flags.reduced),
            progress_dim: f64::from(self.hover || self.pressed()),
        };
        self.feedback = (Feedback::from_pose(self.pose), target, now);
        if !self.flags.quota && !self.flags.reduced {
            self.icon_lift = IconLift {
                from: self.pose.icon_lift,
                from_scale: self.pose.icon_scale_delta,
                to: lift_to,
                started: now,
                kind: lift_kind,
            };
        }
        self.update_timer(now);
    }

    fn update_timer(&mut self, now: f64) {
        if self.hover || self.pressed() || self.activation.is_some() {
            self.timer.held.get_or_insert(now);
        } else if let Some(start) = self.timer.held.take() {
            self.timer.paused += (now - start).max(0.0);
            if let Some(duration) = self.timer.duration {
                self.timer.paused = self.timer.paused.max(now + 1.0 - self.start - duration);
            }
        }
    }

    pub fn dismiss(&mut self, now: f64, direction: i32) {
        if self.closing() {
            return;
        }
        self.pointer = None;
        self.hover = false;
        self.activation = None;
        self.update_hold(now);
        self.initial = self.pose;
        self.from = self.current_bounds(now);
        if let Some(start) = self.rebound {
            let weight = 1.0 - spring(progress(now - start, 240.0));
            self.shift.x *= weight;
            self.shift.y *= weight;
        }
        self.exit = Some((now, f64::from(direction) * (self.shift.x.abs() + 80.0)));
        self.rebound = Some(now);
    }

    pub fn press(&mut self, origin: (f64, f64), ms: i64) {
        if self.closing() || self.pressed() {
            return;
        }
        self.pointer = Some(Pointer {
            origin,
            motion: NotificationDragState {
                last_x: origin.0,
                last_y: origin.1,
                last_timestamp: ms,
                ..Default::default()
            },
        });
        if !self.flags.quota && !self.flags.reduced {
            self.pulse_start = Some(elapsed_ms(ms));
        }
        self.update_hold(elapsed_ms(ms));
    }

    pub fn drag(&mut self, (point_x, point_y): (f64, f64), ms: i64) {
        let Some(pointer) = &mut self.pointer else {
            return;
        };
        let step = step_notification_drag(
            &mut pointer.motion,
            DragStepInput {
                point_x,
                point_y,
                origin_x: pointer.origin.0,
                origin_y: pointer.origin.1,
                timestamp: ms,
            },
        );
        if step.moved {
            self.shift.x = step.translate_x;
            self.shift.y = step.translate_y;
            self.shift.fade = 1.0 - step.opacity;
            self.rebound = None;
            if step.started_dragging {
                // A drag takes over Y and opacity from the entrance clock.
                self.shift.content_y = Some(self.pose.y);
                self.initial.y = 0.0;
                self.initial.alpha = 1.0;
                self.update_hold(elapsed_ms(ms));
            }
        }
    }

    pub fn cancel(&mut self, now: f64) {
        if self.pointer.take().is_some() {
            if self.flags.reduced {
                self.shift = Shift::default();
            } else if self.shift.content_y.is_some() {
                self.rebound.get_or_insert(now);
            }
            self.update_hold(now);
        }
    }

    pub fn release(&mut self, x: f64, ms: i64) -> bool {
        let Some(pointer) = &self.pointer else {
            return false;
        };
        let step = eval_notification_drag_release(DragReleaseInput {
            point_x: x,
            origin_x: pointer.origin.0,
            last_timestamp: pointer.motion.last_timestamp,
            timestamp: ms,
            velocity: pointer.motion.velocity,
            is_dragging: pointer.motion.is_dragging,
        });
        self.cancel(elapsed_ms(ms));
        if step.dismiss {
            self.dismiss(elapsed_ms(ms), step.dismiss_direction);
        }
        step.is_click
    }

    fn current_bounds(&self, now: f64) -> (f64, f64, f64) {
        if self.flags.reduced || self.flags.immediate_exit {
            return self.target;
        }
        let (age, duration, w, h) = if let Some((start, _)) = self.exit {
            let t = now - start;
            (
                t,
                EXIT,
                ease(progress(t - LEAD, EXIT - LEAD)),
                ease(progress(t, EXIT)),
            )
        } else {
            let t = now - self.start;
            (
                t,
                ENTER,
                spring(progress(t, ENTER)),
                spring(progress(t - LEAD, ENTER - LEAD)),
            )
        };
        (
            mix(self.from.0, self.target.0, w),
            mix(self.from.1, self.target.1, h),
            crate::motion::liquid_bounds(
                self.from,
                self.target,
                exponential(progress(age, duration), 6.0),
            )
            .2,
        )
    }

    fn countdown_progress(&self, now: f64, age: f64) -> Option<f64> {
        self.timer
            .duration
            .filter(|_| self.timer.visible)
            .map(|duration| {
                if self.flags.reduced {
                    return 1.0;
                }
                let left = 1.0
                    - progress(
                        self.timer.held.unwrap_or(now) - self.start - self.timer.paused,
                        duration,
                    );
                left * exponential(progress(age - 100.0, 350.0), 7.0)
            })
    }

    fn apply_feedback(&self, pose: &mut Pose, now: f64) {
        let (from, to, ts) = self.feedback;
        let duration = if self.flags.reduced || to.press_y > 0.0 {
            90.0
        } else {
            180.0
        };
        let t = progress(now - ts, duration);
        let fade = Curve::AppleOut.sample(t);
        pose.reduced = self.flags.reduced;
        pose.press_y = if pose.reduced {
            0.0
        } else {
            mix(from.press_y, to.press_y, fade)
        };
        pose.hover_surface = mix(from.surface, to.surface, fade);
        pose.progress_dim = mix(from.progress_dim, to.progress_dim, fade);
        pose.light_opacity = if self.flags.quota || pose.reduced {
            0.0
        } else {
            mix(from.light, to.light, spline(t, (0.23, 1.0), (0.32, 1.0)))
        };
        pose.light_offset = self.light_offset;
        pose.dragging = self.dragging();
        pose.badge_bounce = self
            .pulse_start
            .map_or(0.0, |start| badge_bounce(now - start));
        (pose.icon_lift, pose.icon_scale_delta) = self.icon_lift.value(now, self.flags.reduced);
    }

    fn apply_reduced_pose(pose: &mut Pose, age: f64) {
        pose.scale = 1.0;
        pose.y = 0.0;
        pose.x = 0.0;
        pose.blur = 0.0;
        pose.alpha = mix(pose.alpha, 1.0, spring(progress(age, 90.0)));
    }

    fn content_pose(&self, now: f64) -> Pose {
        let age = now - self.start;
        let mut pose = self.initial;
        pose.age = age;
        pose.exit_age = self.exit.map(|(start, _)| now - start);
        if self.flags.reduced {
            Self::apply_reduced_pose(&mut pose, age);
        } else if let Some((closing, travel)) = self.exit {
            let t = now - closing;
            let fade = progress(t, 180.0).powi(2);
            let slide = ease(progress(t, 180.0));
            let opacity = if self.flags.quota {
                Curve::AppleOut.sample(progress(t, 160.0))
            } else {
                fade
            };
            pose.alpha *= 1.0 - opacity;
            pose.scale = mix(pose.scale, 0.96, slide);
            pose.y = mix(pose.y, if travel == 0.0 { -8.0 } else { 0.0 }, slide);
            pose.x = mix(pose.x, travel, fade);
            pose.blur = mix(pose.blur, 1.0, 1.0 - (1.0 - progress(t, 120.0)).powi(3));
        } else {
            let reveal = spring(progress(age, ENTER));
            pose.alpha = mix(pose.alpha, 1.0, spring(progress(age, 500.0)));
            pose.scale = mix(pose.scale, 1.0, reveal);
            pose.y = mix(pose.y, 0.0, reveal);
            pose.x *= 1.0 - spring(progress(age, 240.0));
            pose.blur = (1.0 - progress(age, 240.0)).powi(3);
        }
        self.apply_feedback(&mut pose, now);
        if !self.closing() {
            pose.progress = self.countdown_progress(now, age);
        }
        pose
    }

    fn exit_duration(&self) -> f64 {
        if self.flags.immediate_exit || self.flags.reduced {
            0.0
        } else {
            EXIT
        }
    }

    pub fn exit_deadline(&self) -> Option<f64> {
        self.exit.map(|(start, _)| start + self.exit_duration())
    }

    fn apply_rebound(&mut self, now: f64) {
        let elapsed = self.rebound.map_or(0.0, |start| now - start);
        let t = progress(elapsed, 240.0);
        let remaining = if self.closing() {
            1.0 - Curve::AppleOut.sample(t)
        } else {
            1.0 - spring(t)
        };
        self.pose.offset = (self.shift.x * remaining, self.shift.y * remaining);
        self.pose.tilt = if self.flags.reduced || self.flags.quota || self.shift.content_y.is_none()
        {
            0.0
        } else {
            (self.shift.x / 8.0).clamp(-8.0, 8.0) * (1.0 - Curve::AppleOut.sample(t))
        };
        if !self.closing()
            && let Some(y) = self.shift.content_y
        {
            self.pose.y = if self.flags.reduced {
                0.0
            } else {
                y * remaining
            };
            self.pose.alpha =
                1.0 - self.shift.fade * (1.0 - Curve::AppleOut.sample(progress(elapsed, 180.0)));
        }
    }

    pub fn apply(&mut self, frame: &mut Frame, now: f64) -> bool {
        if self.deadline().is_some_and(|end| now >= end) {
            self.dismiss(now, 0);
        }
        if let Some(deadline) = self.exit_deadline() {
            if now >= deadline {
                return false;
            }
            self.target = dimensions(frame);
        }
        self.clear_settled(now);
        self.pose = self.content_pose(now);
        self.apply_rebound(now);
        self.pose.shell = self.current_bounds(now);
        (frame.width, frame.height, frame.radius) = self.pose.shell;
        frame.notification = Some(self.pose);
        frame.idle_alpha = 0.0;
        let enter_ms = if self.flags.reduced { 90.0 } else { ENTER };
        let feedback_ms = if self.flags.reduced { 90.0 } else { 180.0 };
        self.animate = self.closing()
            || self.rebound.is_some()
            || self.pulse_start.is_some()
            || self.icon_lift.animating(now, self.flags.reduced)
            || now - self.start < enter_ms
            || now - self.feedback.2 < feedback_ms
            || (!self.flags.reduced && self.timer.visible && self.deadline().is_some());
        true
    }

    fn clear_settled(&mut self, now: f64) {
        if self.pulse_start.is_some_and(|t| now - t >= 260.0) {
            self.pulse_start = None;
        }
        if self.rebound.is_some_and(|t| now - t >= 240.0) {
            self.rebound = None;
            self.shift = Shift::default();
        }
    }
}

fn hover_surface(feedback: f64) -> f64 {
    if feedback < 0.0 {
        -feedback * 0.065
    } else {
        feedback * 0.035
    }
}

fn light_opacity(feedback: f64, disabled: bool) -> f64 {
    if disabled {
        0.0
    } else if feedback < 0.0 {
        -feedback * 0.65
    } else {
        feedback * 0.35
    }
}

fn badge_bounce(age_ms: f64) -> f64 {
    if !(0.0..260.0).contains(&age_ms) {
        return 0.0;
    }
    let scale = if age_ms < 150.0 {
        let t = spline(progress(age_ms, 150.0), (0.2, 0.8), (0.25, 1.0));
        mix(0.85, 1.035, t)
    } else {
        let t = spline(progress(age_ms - 150.0, 110.0), (0.25, 1.0), (0.5, 1.0));
        mix(1.035, 1.0, t)
    };
    scale - 1.0
}
