use super::page_motion::PageCurve;
use super::tween::back_out;
use super::{Frame, SHELL_DURATION, exponential, mix, progress, spring_scale_ease};
use vnotch_core::platform::NotchView;

pub(super) struct Expansion<'a> {
    pub(super) from: &'a Frame,
    pub(super) curve: &'a PageCurve,
}

impl Expansion<'_> {
    pub(super) fn reopen_page(
        &self,
        (elapsed, usage_elapsed): (f64, f64),
        mode: (bool, bool),
        (target, bounds): (NotchView, impl FnOnce() -> (f64, f64)),
    ) -> Frame {
        let from = *self.from;
        let mut frame = self.reveal(elapsed, mode);
        let shell = self.curve.apple_out(progress(elapsed, SHELL_DURATION));
        let (width, height) = bounds();
        frame.width = mix(from.width, width, shell);
        frame.height = mix(from.height, height, shell);
        frame.page = target;
        frame.content_alpha = mix(from.content_alpha, 0.0, shell);
        frame.timer_restart = None;

        self.apply_reopen_page_pose(&mut frame, (elapsed, shell), usage_elapsed);
        frame
    }

    fn apply_reopen_page_pose(
        &self,
        frame: &mut Frame,
        (elapsed, shell): (f64, f64),
        usage_elapsed: f64,
    ) {
        let from = *self.from;
        match frame.page {
            NotchView::Secondary => {
                frame.tray_alpha = 1.0;
                frame.tray_x = 0.0;
                frame.tray_exit = 0.0;
            }
            NotchView::Camera => {
                let dt = elapsed - 35.0;
                let section = self.curve.apple_out(progress(dt, 280.0));
                frame.camera_alpha = mix(from.camera_alpha, 1.0, shell) * section;
                frame.camera_x = 0.0;
                let scale_t = exponential(progress(dt, 400.0), 6.0);
                frame.camera_scale_delta = mix(-0.06, 0.0, scale_t);
            }
            NotchView::Timer => {
                frame.timer_alpha = mix(from.timer_alpha, 1.0, shell);
                frame.timer_x = 0.0;
            }
            NotchView::Notes => {
                frame.notes_alpha = mix(from.notes_alpha, 1.0, shell);
                frame.notes_x = 0.0;
            }
            NotchView::AudioMixer => {
                frame.mixer_alpha = mix(from.mixer_alpha, 1.0, shell);
                frame.mixer_x = 0.0;
            }
            NotchView::AiUsage => {
                frame.usage_alpha = mix(from.usage_alpha, 1.0, shell);
                frame.usage_x = 0.0;
                frame.usage_scale_delta = 0.0;
                frame.usage_time = usage_elapsed;
            }
            _ => {}
        }
    }

    pub(super) fn restart(&self, elapsed: f64, mode: (bool, bool)) -> Frame {
        let mut frame = self.reveal(elapsed, mode);
        let shell = exponential(progress(elapsed, 430.0), 6.0);
        frame.width = mix(self.from.width, 600.0, shell);
        frame.height = mix(self.from.height, 376.0, shell);
        frame.page = NotchView::Timer;
        let t = progress(elapsed - 70.0, 430.0);
        frame.timer_alpha = exponential(t, 6.0);
        frame.timer_restart = None;
        if t < 1.0 {
            frame.timer_restart = Some((
                -22.0 * (1.0 - exponential(t, 7.0)),
                0.96 + 0.04 * spring_scale_ease(t),
            ));
        }
        frame.content_alpha = 0.0;
        frame.nav_alpha = 1.0 - (1.0 - progress(elapsed - 120.0, 260.0)).powi(2);
        frame
    }

    fn reveal_media_layers(&self, frame: &mut Frame, elapsed: f64, flying: bool) {
        let playback = progress(elapsed - 45.0, 340.0);
        let cover_fade = self.curve.apple_out(progress(elapsed - 25.0, 280.0));
        let cover_size = exponential(progress(elapsed - 25.0, 360.0), 6.0);
        let (from_alpha, from_scale) = if flying {
            (self.from.cover_alpha, self.from.cover_scale)
        } else {
            (0.0, 0.84)
        };
        frame.cover_alpha = mix(from_alpha, 1.0, cover_fade);
        frame.cover_scale = mix(from_scale, 1.0, cover_size);
        frame.playback_alpha = mix(
            self.from.playback_alpha,
            1.0,
            self.curve.apple_out(playback),
        );
        frame.playback_y = mix(self.from.playback_y, 0.0, exponential(playback, 6.0));
    }

    pub(super) fn reveal(&self, elapsed: f64, (island, flying): (bool, bool)) -> Frame {
        let from = *self.from;
        if elapsed <= 0.0 {
            return from;
        }
        let shell = self.curve.apple_out(progress(elapsed, SHELL_DURATION));
        let slide = exponential(progress(elapsed, 400.0), 6.0);
        let rad = exponential(progress(elapsed, SHELL_DURATION), 6.0);
        let mut frame = Frame {
            page: NotchView::Media,
            media_x: mix(from.media_x, 0.0, shell),
            collapse_waves: None,
            media_scale_delta: mix(from.media_scale_delta, 0.0, shell),
            width: mix(from.width, from.expanded_width(), shell),
            height: mix(from.height, if island { 154.0 } else { 147.0 }, shell),
            radius: mix(from.radius, 24.0, rad),
            content_alpha: mix(from.content_alpha, 1.0, shell),
            content_y: mix(from.content_y, if island { 8.5 } else { 4.0 }, slide),
            glow: mix(from.glow, 0.15, progress(elapsed, 200.0)),
            aux_collapse_delta: 0.0,
            aux_collapse_y: 0.0,
            ..from
        };
        self.reveal_media_layers(&mut frame, elapsed, flying);
        fade_non_media_pages(&mut frame, &from, shell);
        self.reveal_chrome(&mut frame, elapsed, island);
        frame
    }

    fn reveal_chrome(&self, frame: &mut Frame, elapsed: f64, island: bool) {
        let widget = progress(elapsed - 85.0, 380.0);
        let widget_motion = exponential(widget, 6.0);
        frame.widget_alpha = mix(self.from.widget_alpha, 1.0, self.curve.apple_out(widget));
        frame.widget_scale = mix(self.from.widget_scale, 1.0, widget_motion);
        frame.widget_y = mix(self.from.widget_y, 0.0, widget_motion);
        let chrome_y = if island { 5.0 } else { 0.0 };
        let nav = exponential(progress(elapsed, 340.0), 5.0);
        let network = exponential(progress(elapsed - 22.0, 340.0), 5.0);
        let update = exponential(progress(elapsed - 30.0, 340.0), 5.0);
        let settings = elapsed - 56.0;
        frame.network_alpha = network;
        frame.display_alpha = exponential(progress(elapsed - 34.0, 340.0), 5.0);
        frame.update_alpha = update;
        frame.status_y = mix(self.from.status_y, chrome_y, nav);
        frame.network_y = mix(self.from.network_y, chrome_y, network);
        frame.update_y = mix(self.from.update_y, chrome_y, update);
        frame.nav_alpha = nav;
        frame.nav_y = mix(self.from.nav_y, chrome_y, nav);
        frame.settings_alpha = exponential(progress(settings, 340.0), 5.0);
        frame.settings_y = self.from.settings_y
            + (chrome_y - self.from.settings_y) * back_out(progress(settings, 340.0));
        frame.settings_scale = 0.86 + 0.14 * back_out(progress(settings, 460.0));
        frame.settings_angle = mix(20.0, 45.0, exponential(progress(settings, 520.0), 5.0));
    }
}

pub(super) fn animate_idle(from: &Frame, frame: &mut Frame, elapsed: f64, opening: bool) {
    if opening {
        frame.idle_alpha = from.idle_alpha * (1.0 - progress(elapsed, 200.0)).powi(2);
    } else {
        let t = progress(elapsed, 400.0);
        frame.idle_alpha = mix(from.idle_alpha, 1.0, 1.0 - (1.0 - t).powi(3));
        frame.idle_scale = mix(0.8, 1.0, back_out(t));
    }
}

fn fade_non_media_pages(frame: &mut Frame, from: &Frame, t: f64) {
    frame.camera_alpha = mix(from.camera_alpha, 0.0, t);
    frame.usage_alpha = mix(from.usage_alpha, 0.0, t);
    frame.tray_alpha = mix(from.tray_alpha, 0.0, t);
    frame.notes_alpha = mix(from.notes_alpha, 0.0, t);
    frame.mixer_alpha = mix(from.mixer_alpha, 0.0, t);
    frame.timer_alpha = mix(from.timer_alpha, 0.0, t);
    (frame.media_y, frame.timer_y) = (0.0, 0.0);
}

fn aux_collapse(page: NotchView, elapsed: f64, shell: f64) -> (f64, f64, f64) {
    if matches!(page, NotchView::Media | NotchView::Compact) {
        return (shell, 0.0, 0.0);
    }
    let fade = 1.0 - (1.0 - progress(elapsed, 200.0)).powi(2);
    let move_t = 1.0 - (1.0 - progress(elapsed, 250.0)).powi(3);
    (fade, mix(0.0, -0.12, move_t), mix(0.0, -16.0, move_t))
}

fn media_collapse_waves(
    page: NotchView,
    elapsed: f64,
    widget_alpha: f64,
) -> (f64, Option<(f64, f64, f64)>) {
    if page != NotchView::Media {
        return (widget_alpha, None);
    }
    let wave = |delay: f64, dur: f64| 1.0 - progress(elapsed - delay, dur).powi(2);
    (
        widget_alpha * wave(40.0, 180.0),
        Some((wave(0.0, 180.0), wave(20.0, 180.0), wave(30.0, 150.0))),
    )
}

pub(super) fn collapse(
    from: &Frame,
    elapsed: f64,
    compact: &Frame,
    completion: Option<f64>,
) -> Frame {
    let duration = completion.map_or(SHELL_DURATION, |_| 420.0);
    let shell = exponential(progress(elapsed, duration), 6.0);
    let from = *from;
    let (aux_fade, aux_delta, aux_y) = aux_collapse(from.page, elapsed, shell);
    let (widget_alpha, collapse_waves) =
        media_collapse_waves(from.page, elapsed, from.widget_alpha);
    let radius = if from.radius >= 24.0 {
        compact.radius
    } else {
        mix(from.radius, compact.radius, shell)
    };
    let mut frame = Frame {
        width: mix(from.width, compact.width, shell),
        height: mix(from.height, compact.height, shell),
        radius,
        tray_exit: (from.tray_exit + elapsed).min(220.0),
        aux_collapse_delta: aux_delta,
        aux_collapse_y: aux_y,
        content_alpha: mix(from.content_alpha, 0.0, shell),
        content_y: mix(
            from.content_y,
            -10.0,
            exponential(progress(elapsed, 400.0), 6.0),
        ),
        widget_alpha,
        collapse_waves,
        glow: mix(from.glow, 0.0, progress(elapsed, 150.0)),
        ..from
    };
    fade_non_media_pages(&mut frame, &from, aux_fade);
    (frame.nav_alpha, frame.update_alpha, frame.settings_alpha) = (0.0, 0.0, 0.0);
    (frame.nav_y, frame.update_y, frame.settings_y) = (-6.0, -6.0, -6.0);
    frame
}
