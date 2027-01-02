use super::cover::CoverMotion;
use super::effects::MotionMode;
use super::page::{PageTransition, Transition};
use super::{Curve, Frame, mix, progress, spring_scale_ease};
use vnotch_core::platform::NotchView;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct CompactHover {
    pub(super) active: bool,
    from_sx: f64,
    from_glow: f64,
    started: Option<f64>,
}

impl CompactHover {
    pub(super) fn has_effect(&self, now: f64, reduced: bool) -> bool {
        let (sx, glow) = self.sample(now, reduced);
        self.active || (sx - 1.0).abs() > 1e-6 || glow > 1e-6
    }

    fn apply(self, frame: &mut Frame, (now, reduced): (f64, bool), bouncing: bool) {
        let (sx, glow) = self.sample(now, reduced);
        if bouncing {
            frame.compact_hover_dx = 0.0;
        } else {
            frame.width *= sx;
            frame.radius *= sx;
            frame.compact_hover_dx = sx - 1.0;
        }
        frame.glow = glow;
    }

    pub(super) fn set(&mut self, active: bool, (now, reduced): (f64, bool)) -> bool {
        if self.active == active {
            return false;
        }
        let (sx, glow) = self.sample(now, reduced);
        self.active = active;
        self.from_sx = sx;
        self.from_glow = glow;
        self.started = (!reduced).then_some(now);
        true
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn sample(self, now: f64, reduced: bool) -> (f64, f64) {
        let target_sx = if !reduced && self.active { 1.08 } else { 1.0 };
        let target_glow = if self.active { 0.35 } else { 0.0 };
        let Some(start) = self.started.filter(|_| !reduced) else {
            return (target_sx, target_glow);
        };
        let dt = now - start;
        let sx_dur = if self.active { 500.0 } else { 350.0 };
        let sx_t = progress(dt, sx_dur);
        let sx_eased = if self.active {
            spring_scale_ease(sx_t)
        } else {
            1.0 - (1.0 - sx_t).powi(2)
        };
        let glow_t = progress(dt, 200.0);
        let glow_eased = 1.0 - (1.0 - glow_t).powi(2);
        (
            mix(self.from_sx, target_sx, sx_eased),
            mix(self.from_glow, target_glow, glow_eased),
        )
    }

    pub(super) fn animating(self, now: f64, reduced: bool) -> bool {
        let dur = if self.active { 500.0 } else { 350.0 };
        !reduced && self.started.is_some_and(|start| now - start < dur)
    }
}

#[derive(Default)]
pub(super) struct CompactMotion {
    pub(super) hover: CompactHover,
    pub(super) restore: Option<f64>,
}

impl CompactMotion {
    fn sample_notices(
        &mut self,
        frame: &mut Frame,
        (notification, device): (
            &mut Option<crate::notification::Banner>,
            &mut Option<crate::device_notice::Notice>,
        ),
        ((now, reduced), (settled, hovered)): ((f64, bool), (bool, bool)),
    ) -> bool {
        frame.device = None;
        let can_restore = device.is_none() && !reduced && settled;
        self.apply_banner(frame, notification, (now, can_restore));
        if let Some(notice) = device.as_mut()
            && !notice.apply(frame, now, hovered)
        {
            *device = None;
        }
        frame.device.is_none() && settled && notification.is_none()
    }

    pub(super) fn apply_banner(
        &mut self,
        frame: &mut Frame,
        notification: &mut Option<crate::notification::Banner>,
        (now, can_restore): (f64, bool),
    ) {
        if let Some(banner) = notification.as_mut() {
            self.restore = None;
            if !banner.apply(frame, now) {
                self.restore = banner.exit_deadline();
                *notification = None;
            }
        }
        if !can_restore {
            self.restore = None;
        }
        if let Some(start) = self.restore {
            let t = progress(now - start, 250.0);
            frame.idle_alpha *= Curve::CubicOut.sample(t);
            if t >= 1.0 {
                self.restore = None;
            }
        }
    }

    pub(super) fn apply_hover(
        &mut self,
        frame: &mut Frame,
        (now, reduced): (f64, bool),
        (eligible, music): (bool, &crate::compact_music::Music),
    ) {
        let can_hover = eligible && frame.volume.is_none() && frame.peek.is_none();
        if !can_hover && self.hover.active {
            self.hover.reset();
        }
        if can_hover {
            self.hover.apply(frame, (now, reduced), music.bouncing(now));
        } else {
            frame.compact_hover_dx = 0.0;
        }
    }

    pub(super) fn needs_high_fps(
        &self,
        (device, notification): (
            Option<&crate::device_notice::Notice>,
            Option<&crate::notification::Banner>,
        ),
        pages: &PageTransition,
        (music, artwork): (&crate::compact_music::Music, &crate::artwork::Artwork),
    ) -> bool {
        self.restore.is_some()
            || device.is_some_and(crate::device_notice::Notice::animating)
            || (pages.target() == NotchView::Compact
                && notification.is_none()
                && device.is_none()
                && (music.animating() || (music.active() && artwork.animating())))
            || notification.is_some_and(crate::notification::Banner::animating)
    }
}

pub(super) struct CompactPlayback<'a> {
    pub(super) pages: &'a PageTransition,
    pub(super) music: &'a mut crate::compact_music::Music,
    pub(super) cover: &'a mut CoverMotion,
    pub(super) artwork: &'a crate::artwork::Artwork,
    pub(super) mode: MotionMode,
    pub(super) can_collapse: bool,
    pub(super) preview_music: bool,
    pub(super) hovered: bool,
    pub(super) hover: &'a CompactHover,
}

impl CompactPlayback<'_> {
    pub(super) fn apply(mut self, frame: &mut Frame, now: f64, show_privacy: bool) {
        frame.music = None;
        if !show_privacy {
            self.apply_transition(frame, now);
            return;
        }
        let timing = (now, self.mode == MotionMode::Reduced, self.hover.active);
        self.cover.sync_bounce(self.music, self.artwork, timing);
        self.music
            .apply_compact(frame, now, (self.preview_music, self.hovered));
    }

    fn apply_transition(&mut self, frame: &mut Frame, now: f64) {
        let elapsed = (now - self.pages.started).max(0.0);
        let shell = self.pages.running() && self.pages.kind == Transition::Shell;
        let collapsing = shell && self.pages.target() == NotchView::Compact && self.can_collapse;
        if collapsing && (self.music.active() || self.preview_music) {
            self.music.apply_collapse(
                frame,
                (now, elapsed),
                (self.preview_music, self.cover.flying.is_some()),
            );
            return;
        }
        self.cover.delivered = self.artwork.delivered;
        self.music.apply(frame, now, false);
        if shell
            && self.pages.expanded()
            && self.mode != MotionMode::Reduced
            && elapsed < 200.0
            && let Some(from_pose) = self.pages.from.music
        {
            frame.music = Some(from_pose.expanding(elapsed, self.cover.flying.is_some()));
        }
    }
}

pub(super) fn apply_volume_hud(
    (volume, music): (&mut crate::volume::Volume, &mut crate::compact_music::Music),
    frame: &mut Frame,
    (now, eligible): (f64, bool),
    (island, enable_blur): (bool, bool),
) {
    if eligible {
        if volume.needs_origin() {
            let origin = music.handoff_hover_to_volume(now, island, frame);
            volume.set_hover_origin(origin);
        }
        let motion = crate::volume::HudMotion {
            island,
            enable_blur,
            spring: &music.spring,
        };
        volume.apply(frame, now, motion);
    } else if volume.deadline().is_some() || volume.dragging() {
        volume.dismiss();
    }
}

pub(super) fn sample_overlays(view: &mut super::MainView, frame: &mut Frame, now: f64) {
    let settled = view.settled_compact();
    let reduced = view.reduced();
    let show_privacy = view.compact_motion.sample_notices(
        frame,
        (&mut view.notification, &mut view.device),
        ((now, reduced), (settled, view.hovered)),
    );
    sample_compact_playback(view, frame, now, show_privacy);
    let copied = frame.peek.is_some_and(|pose| pose.holding);
    let has_music = frame.music.is_some();
    let enable_blur = view.settings.enable_blur_effects && !view.reduced();
    apply_volume_hud(
        (&mut view.volume, &mut view.music),
        frame,
        (now, show_privacy && has_music && !copied),
        (view.island, enable_blur),
    );
    view.apply_thumbnail_hover(frame, now);
    let restore = view.completion.restore.is_some()
        && settled
        && view.notification.is_none()
        && view.device.is_none()
        && !view.reduced();
    view.completion
        .apply_restore(frame, (now, restore), &view.music.spring);
    view.privacy.set_compact_music(frame.music.is_some(), now);
    frame.privacy = view
        .privacy
        .sample(show_privacy && !copied && !view.volume.active(now), now);
}

fn sample_compact_playback(
    view: &mut super::MainView,
    frame: &mut Frame,
    now: f64,
    show_privacy: bool,
) {
    CompactPlayback {
        mode: view.motion_mode,
        pages: &view.pages,
        music: &mut view.music,
        cover: &mut view.cover,
        artwork: &view.playback.artwork,
        can_collapse: view.completion.started.is_none()
            && view.notification.is_none()
            && view.device.is_none(),
        preview_music: view.preview_music,
        hovered: view.hovered,
        hover: &view.compact_motion.hover,
    }
    .apply(frame, now, show_privacy);
}
