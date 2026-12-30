use super::usage::UsageHeight;
use super::{Curve, Frame, ValueTween, mix, progress};
use crate::media::Playback;
use vnotch_core::platform::NotchView;
use vnotch_core::settings::NotchSettings;

#[derive(Clone, Copy, Debug)]
struct PipFade {
    active: bool,
    from: f64,
    started: Option<f64>,
}

impl Default for PipFade {
    fn default() -> Self {
        Self {
            active: false,
            from: 0.0,
            started: None,
        }
    }
}

impl PipFade {
    fn sync(&mut self, active: bool, (now, reduced): (f64, bool)) {
        if self.active == active {
            return;
        }
        self.from = self.value(now, reduced);
        self.active = active;
        self.started = (!reduced).then_some(now);
    }

    fn value(self, now: f64, reduced: bool) -> f64 {
        let to = f64::from(self.active);
        let Some(start) = self.started.filter(|_| !reduced) else {
            return to;
        };
        let dur = if self.active { 200.0 } else { 180.0 };
        let t = progress(now - start, dur);
        mix(self.from, to, 1.0 - (1.0 - t).powi(2))
    }

    fn animating(self, now: f64, reduced: bool) -> bool {
        let dur = if self.active { 200.0 } else { 180.0 };
        !reduced && self.started.is_some_and(|start| now - start < dur)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum MotionMode {
    #[default]
    Full,
    Reduced,
}

impl MotionMode {
    pub(super) fn set_reduced(&mut self, reduced: bool) -> bool {
        let entering = reduced && *self != Self::Reduced;
        *self = if reduced { Self::Reduced } else { Self::Full };
        entering
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ShimmerMode {
    #[default]
    Off,
    Live,
}

impl ShimmerMode {
    fn active(self, mode: MotionMode, target: NotchView, playback: &Playback) -> bool {
        self == Self::Live
            && mode != MotionMode::Reduced
            && target == NotchView::Media
            && !playback.active()
    }
}

#[derive(Default)]
struct LyricsBlend {
    tween: Option<ValueTween>,
    moving: bool,
}

impl LyricsBlend {
    fn sample(&mut self, (active, live): (bool, bool), now: f64) -> f64 {
        let target = f64::from(active);
        if !live {
            self.tween = Some(ValueTween::snap(target, Curve::ExpOut6));
            self.moving = false;
            return target;
        }
        let tween = self
            .tween
            .get_or_insert_with(|| ValueTween::snap(target, Curve::ExpOut6));
        tween.set(target, now, 250.0);
        let blend = tween.value(now);
        self.moving = tween.animating(now);
        blend
    }
}

pub(super) fn page_needs_high_fps(
    target: NotchView,
    (timer, playback): (&crate::timer::Timer, &Playback),
    settings: &NotchSettings,
    (widget, last_now): (bool, Option<f64>),
) -> bool {
    (target == NotchView::Timer && timer.needs_high_fps(&settings.clock_page_style))
        || (target == NotchView::Media && playback.needs_high_fps(last_now.unwrap_or(0.0)))
        || (widget
            && target == NotchView::Media
            && settings.expanded_widget == "clock"
            && !playback.lyrics.active())
}

#[derive(Default)]
pub(super) struct PageEffects {
    usage_height: UsageHeight,
    lyrics_blend: LyricsBlend,
    pip_fade: PipFade,
    shimmer: ShimmerMode,
}

impl PageEffects {
    pub(super) fn tweening(&self) -> bool {
        self.usage_height.moving || self.lyrics_blend.moving
    }

    pub(super) fn reset_usage(&mut self) {
        self.usage_height = UsageHeight::default();
    }

    pub(super) fn sample_tweens(
        &mut self,
        (frame, (now, reduced)): (&mut Frame, (f64, bool)),
        (target, running): (NotchView, bool),
        (usage_height, playback): (Option<f64>, &Playback),
    ) {
        if let Some(height) = usage_height {
            let duration = if reduced { 0.0 } else { 240.0 };
            frame.height = self.usage_height.sample(height, duration, now);
        } else {
            self.reset_usage();
        }
        let lyrics_active = playback.lyrics.active();
        let live = !running && target == NotchView::Media && !reduced;
        frame.lyrics_blend = self.lyrics_blend.sample((lyrics_active, live), now);
    }

    pub(super) fn sample_playback(
        &mut self,
        frame: &mut Frame,
        (now, reduced): (f64, bool),
        (transition, playback): (bool, &mut Playback),
    ) {
        playback.sample(frame, now, transition);
        self.pip_fade
            .sync(playback.snapshot.is_picture_in_picture, (now, reduced));
        frame.pip_alpha = self.pip_fade.value(now, reduced);
    }

    pub(super) fn pip_animating(&self, now: f64, reduced: bool) -> bool {
        self.pip_fade.animating(now, reduced)
    }

    pub(super) fn enable_shimmer(&mut self, enabled: bool) {
        self.shimmer = if enabled {
            ShimmerMode::Live
        } else {
            ShimmerMode::Off
        };
    }

    pub(super) fn shimmer_active(
        &self,
        mode: MotionMode,
        target: NotchView,
        playback: &Playback,
    ) -> bool {
        self.shimmer.active(mode, target, playback)
    }
}

pub(super) fn sync_live_settings(
    ((old, next), (target, running)): ((&NotchSettings, &NotchSettings), (NotchView, bool)),
    ((last_now, reduced), controls): ((Option<f64>, bool), &mut crate::control_center::Controls),
    (battery, has_update): (&crate::battery::Indicator, bool),
    usage: &mut crate::usage_view::UsageMotion,
) {
    let expanded = target != NotchView::Compact && !running;
    if let Some(now) = last_now
        && expanded
        && next.control_center_order != old.control_center_order
    {
        let battery = battery.pose(old.show_battery_percentage, now);
        controls.retarget_order((old, next), (battery, has_update), now);
    } else {
        controls.reset();
    }
    if let Some(now) = last_now
        && expanded
        && target == NotchView::Media
        && next.expanded_widget.eq_ignore_ascii_case("aiusage")
    {
        usage.sync_compact_settings((old, next), (now, reduced));
    }
}
