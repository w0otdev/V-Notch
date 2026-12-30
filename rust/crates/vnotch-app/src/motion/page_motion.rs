use super::{Frame, exponential, mix, progress, quad_in_out, spline};
use vnotch_core::VnCoreError;
use vnotch_core::foundation::math::bezier_samples;
use vnotch_core::platform::NotchView;

pub(super) struct PageCurve {
    x: Vec<f64>,
    y: Vec<f64>,
}

impl PageCurve {
    pub(super) fn new() -> Result<Self, VnCoreError> {
        let mut x = vec![0.0; 2049];
        let mut y = vec![0.0; 2049];
        bezier_samples(1.0, 0.68, 2048, &mut x)?;
        bezier_samples(0.0, 0.28, 2048, &mut y)?;
        Ok(Self { x, y })
    }

    pub(super) fn apple_out(&self, t: f64) -> f64 {
        if t <= 0.0 || t >= 1.0 {
            return t;
        }
        let time = 1.0 - t;
        let hi = self.x.partition_point(|&x| x < time);
        let lo = hi - 1;
        let fraction = (time - self.x[lo]) / (self.x[hi] - self.x[lo]);
        1.0 - mix(self.y[lo], self.y[hi], fraction)
    }

    pub(super) fn apple_in(&self, t: f64) -> f64 {
        1.0 - self.apple_out(1.0 - t.clamp(0.0, 1.0))
    }
}

pub(super) struct PageMotion {
    target: NotchView,
    direction: f64,
    detail: bool,
    fade_in: f64,
    fade_out: f64,
    slide_in: f64,
    slide_out: f64,
}

impl PageMotion {
    pub(super) fn new(
        (from, target): (NotchView, NotchView),
        elapsed: f64,
        navigation: &crate::navigation::Navigation,
        curve: &PageCurve,
    ) -> Self {
        let (incoming, outgoing, slide_in, slide_out) =
            Self::timing((from, target), elapsed, curve);
        let target_slot = navigation.slot_index(target);
        let from_slot = navigation.slot_index(from);
        let direction = match (target_slot, from_slot) {
            (Some(t), Some(f)) if t != f => {
                if t > f {
                    1.0
                } else {
                    -1.0
                }
            }
            _ => {
                if (target as i32) > (from as i32) {
                    1.0
                } else {
                    -1.0
                }
            }
        };
        Self {
            target,
            direction,
            detail: from == NotchView::Media && target == NotchView::AiUsage,
            fade_in: incoming,
            fade_out: outgoing,
            slide_in,
            slide_out,
        }
    }

    fn timing(
        (from, target): (NotchView, NotchView),
        elapsed: f64,
        curve: &PageCurve,
    ) -> (f64, f64, f64, f64) {
        let enter = progress(elapsed, 320.0);
        let exit = progress(elapsed, 190.0);
        let fade = |t: f64, power: i32| {
            if t < 0.5 {
                (2.0 * t).powi(power) / 2.0
            } else {
                1.0 - (2.0 - 2.0 * t).powi(power) / 2.0
            }
        };
        let entering_usage = from == NotchView::Media && target == NotchView::AiUsage;
        let leaving_usage = from == NotchView::AiUsage && target == NotchView::Media;
        if entering_usage {
            let reveal = curve.apple_out(progress(elapsed, 280.0));
            let hide = curve.apple_out(progress(elapsed, 160.0));
            (reveal, hide, reveal, hide)
        } else if leaving_usage {
            let reveal = spline(progress(elapsed, 400.0), (0.4, 0.0), (0.2, 1.0));
            let hide = (1.0 - progress(elapsed, 150.0)).powi(2);
            (reveal, 1.0 - hide, reveal, 1.0 - hide)
        } else {
            (
                fade(enter, 3),
                fade(exit, 2),
                curve.apple_out(enter),
                curve.apple_out(exit),
            )
        }
    }

    pub(super) fn apply(&self, frame: &mut Frame, from: &Frame) {
        (frame.content_alpha, frame.media_x) =
            self.pose(NotchView::Media, from.content_alpha, from.media_x);
        (frame.timer_alpha, frame.timer_x) =
            self.pose(NotchView::Timer, from.timer_alpha, from.timer_x);
        (frame.tray_alpha, frame.tray_x) =
            self.pose(NotchView::Secondary, from.tray_alpha, from.tray_x);
        (frame.camera_alpha, frame.camera_x) =
            self.pose(NotchView::Camera, from.camera_alpha, from.camera_x);
        (frame.usage_alpha, frame.usage_x) =
            self.pose(NotchView::AiUsage, from.usage_alpha, from.usage_x);
        (frame.notes_alpha, frame.notes_x) =
            self.pose(NotchView::Notes, from.notes_alpha, from.notes_x);
        (frame.mixer_alpha, frame.mixer_x) =
            self.pose(NotchView::AudioMixer, from.mixer_alpha, from.mixer_x);
        frame.media_scale_delta =
            self.scale_delta(NotchView::Media, from.content_alpha, from.media_scale_delta);
        frame.usage_scale_delta =
            self.scale_delta(NotchView::AiUsage, from.usage_alpha, from.usage_scale_delta);
        frame.camera_scale_delta = 0.0;
    }

    fn pose(&self, page: NotchView, alpha: f64, x: f64) -> (f64, f64) {
        if page == self.target {
            let start = if alpha > 0.0 {
                x
            } else {
                self.direction * if self.detail { 28.0 } else { 22.0 }
            };
            (
                mix(alpha, 1.0, self.fade_in),
                mix(start, 0.0, self.slide_in),
            )
        } else if alpha > 0.0 && self.fade_out < 1.0 {
            let end = -self.direction * if self.detail { 18.0 } else { 14.0 };
            (mix(alpha, 0.0, self.fade_out), mix(x, end, self.slide_out))
        } else {
            (0.0, 0.0)
        }
    }

    fn scale_delta(&self, page: NotchView, alpha: f64, delta: f64) -> f64 {
        if page == self.target {
            let start = if self.detail && alpha == 0.0 {
                -0.03
            } else {
                delta
            };
            mix(start, 0.0, self.slide_in)
        } else if alpha > 0.0 && self.fade_out < 1.0 {
            mix(delta, if self.detail { -0.03 } else { 0.0 }, self.slide_out)
        } else {
            0.0
        }
    }
}

pub(super) struct PageSwitch<'a> {
    pub(super) from: &'a Frame,
    pub(super) curve: &'a PageCurve,
    pub(super) target: NotchView,
}

impl PageSwitch<'_> {
    pub(super) fn switch_page(
        &self,
        (elapsed, usage_elapsed): (f64, f64),
        (width, height): (f64, f64),
        (island, navigation): (bool, &crate::navigation::Navigation),
    ) -> Frame {
        let from = *self.from;
        let target = self.target;
        let mut frame = from;
        let resize = if from.page == NotchView::AiUsage && target == NotchView::Media {
            spline(progress(elapsed, 400.0), (0.4, 0.0), (0.2, 1.0))
        } else {
            self.curve.apple_out(progress(elapsed, 500.0))
        };
        frame.width = mix(from.width, width, resize);
        frame.height = mix(from.height, height, resize);
        frame.page = target;
        frame.timer_restart = None;
        frame.aux_collapse_delta = 0.0;
        frame.aux_collapse_y = 0.0;
        self.apply_page_switch_poses(&mut frame, elapsed, navigation);
        self.finish_page_switch(&mut frame, island, (elapsed, usage_elapsed));
        frame
    }

    fn apply_page_switch_poses(
        &self,
        frame: &mut Frame,
        elapsed: f64,
        navigation: &crate::navigation::Navigation,
    ) {
        let from = *self.from;
        let target = self.target;
        frame.collapse_waves = None;
        if matches!(
            (from.page, target),
            (NotchView::Media, NotchView::Timer) | (NotchView::Timer, NotchView::Media)
        ) {
            self.apply_media_timer_vertical(frame, target, elapsed);
            return;
        }
        frame.media_y = 0.0;
        frame.timer_y = 0.0;
        PageMotion::new((from.page, target), elapsed, navigation, self.curve).apply(frame, &from);
    }

    fn apply_media_timer_vertical(&self, frame: &mut Frame, target: NotchView, elapsed: f64) {
        frame.notes_alpha = 0.0;
        (frame.media_x, frame.timer_x) = (0.0, 0.0);
        (
            frame.media_scale_delta,
            frame.usage_scale_delta,
            frame.camera_scale_delta,
        ) = (0.0, 0.0, 0.0);
        (
            frame.tray_alpha,
            frame.camera_alpha,
            frame.usage_alpha,
            frame.mixer_alpha,
        ) = (0.0, 0.0, 0.0, 0.0);
        if target == NotchView::Timer {
            self.media_to_timer_vertical(frame, elapsed);
        } else {
            self.timer_to_media_vertical(frame, elapsed);
        }
    }

    fn media_to_timer_vertical(&self, frame: &mut Frame, elapsed: f64) {
        let from = *self.from;
        let out_t = progress(elapsed, 190.0);
        frame.content_alpha = mix(from.content_alpha, 0.0, quad_in_out(out_t));
        frame.media_y = mix(from.media_y, -10.0, self.curve.apple_in(out_t));
        let in_t = progress(elapsed - 40.0, 440.0);
        frame.timer_alpha = mix(from.timer_alpha, 1.0, self.curve.apple_out(in_t));
        let start_y = if from.timer_alpha > 0.0 {
            from.timer_y
        } else {
            -22.0
        };
        frame.timer_y = mix(start_y, 0.0, exponential(in_t, 6.0));
    }

    fn timer_to_media_vertical(&self, frame: &mut Frame, elapsed: f64) {
        let from = *self.from;
        let out_move = exponential(progress(elapsed, 420.0), 6.0);
        let out_fade = quad_in_out(progress(elapsed, 210.0));
        frame.timer_y = mix(from.timer_y, 40.0, out_move);
        frame.timer_alpha = mix(from.timer_alpha, 0.0, out_fade);
        let in_t = progress(elapsed - 30.0, 440.0);
        let in_ease = self.curve.apple_out(in_t);
        frame.content_alpha = mix(from.content_alpha, 1.0, in_ease);
        let start_y = if from.content_alpha > 0.0 {
            from.media_y
        } else {
            -16.0
        };
        frame.media_y = mix(start_y, 0.0, in_ease);
    }

    fn apply_media_reveal(&self, frame: &mut Frame, elapsed: f64, base_delay: f64) {
        let cover_dt = elapsed - base_delay;
        frame.cover_alpha = self.curve.apple_out(progress(cover_dt, 280.0));
        frame.cover_scale = mix(0.84, 1.0, exponential(progress(cover_dt, 360.0), 6.0));
        let playback = progress(elapsed - (base_delay + 20.0), 340.0);
        frame.playback_alpha = self.curve.apple_out(playback);
        frame.playback_y = mix(10.0, 0.0, exponential(playback, 6.0));
        let widget = progress(elapsed - (base_delay + 60.0), 380.0);
        let widget_motion = exponential(widget, 6.0);
        frame.widget_alpha = self.curve.apple_out(widget);
        frame.widget_scale = mix(0.96, 1.0, widget_motion);
        frame.widget_y = mix(12.0, 0.0, widget_motion);
    }

    fn finish_page_switch(
        &self,
        frame: &mut Frame,
        island: bool,
        (elapsed, usage_elapsed): (f64, f64),
    ) {
        let target = frame.page;
        if target == NotchView::Media {
            frame.content_y = if island { 8.5 } else { 4.0 };
            if self.from.page == NotchView::Timer {
                self.apply_media_reveal(frame, elapsed, 30.0);
            } else {
                frame.cover_alpha = 1.0;
                frame.cover_scale = 1.0;
                frame.playback_alpha = 1.0;
                frame.playback_y = 0.0;
                frame.widget_alpha = 1.0;
                frame.widget_scale = 1.0;
                frame.widget_y = 0.0;
            }
        }
        if target == NotchView::AiUsage {
            frame.usage_time = usage_elapsed;
        }
        frame.tray_exit = if self.from.tray_alpha == 0.0 || target == NotchView::Secondary {
            0.0
        } else {
            (self.from.tray_exit + elapsed).min(220.0)
        };
    }
}
