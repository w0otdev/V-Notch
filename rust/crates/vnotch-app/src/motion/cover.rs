use super::effects::MotionMode;
use super::{FlyingCover, Frame, SoftSpring, exponential, mix, progress};
use vnotch_core::platform::NotchView;

#[derive(Default)]
pub(super) struct CoverMotion {
    pub(super) flying: Option<FlyingMorph>,
    pub(super) delivered: u64,
}

impl CoverMotion {
    pub(super) fn navigate(
        &mut self,
        (previous, target, now): (NotchView, NotchView, f64),
        (music, artwork): (
            &mut crate::compact_music::Music,
            &mut crate::artwork::Artwork,
        ),
        (mode, completing, island, height): (MotionMode, bool, bool, f64),
    ) {
        let valid_pair = matches!(
            (previous, target),
            (NotchView::Compact, NotchView::Media) | (NotchView::Media, NotchView::Compact)
        );
        let reduced = mode == MotionMode::Reduced;
        self.flying =
            (valid_pair && !reduced && !completing && music.active() && artwork.current.is_some())
                .then(|| FlyingMorph::new(target, now, (island, height)));
        if self.flying.is_some() {
            artwork.set_defer_switch(true);
        } else {
            artwork.apply_deferred(now);
        }
        if target == NotchView::Compact
            && previous != NotchView::Compact
            && self.flying.is_none()
            && !completing
            && music.active()
            && artwork.current.is_some()
        {
            music.trigger_thumbnail_reveal_delayed(now, 160.0, reduced);
        }
    }

    pub(super) fn finish(&mut self, artwork: &mut crate::artwork::Artwork, now: f64) {
        self.flying = None;
        artwork.apply_deferred(now);
    }

    pub(super) fn finish_if_due(&mut self, artwork: &mut crate::artwork::Artwork, now: f64) {
        if self.flying.is_some_and(|m| !m.active_at(now)) {
            self.finish(artwork, now);
        }
    }

    pub(super) fn sample(
        &mut self,
        frame: &mut Frame,
        now: f64,
        (spring, artwork): (&SoftSpring, &mut crate::artwork::Artwork),
    ) {
        if let Some(morph) = self.flying {
            frame.flying_cover = morph.sample((now, frame.width), spring);
            if frame.flying_cover.is_none() {
                self.finish(artwork, now);
            }
        }
    }

    pub(super) fn sync_bounce(
        &mut self,
        music: &mut crate::compact_music::Music,
        artwork: &crate::artwork::Artwork,
        (now, reduced, hover_active): (f64, bool, bool),
    ) {
        if artwork.delivered == self.delivered {
            return;
        }
        self.delivered = artwork.delivered;
        if artwork.current.is_some() && music.take_bounce_needed() {
            let rest_x = if hover_active { 1.08 } else { 1.0 };
            music.trigger_track_change_bounce_with_rest(now, reduced, rest_x);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FlyingMorph {
    opening: bool,
    started: f64,
    from_y: f64,
    to_y: f64,
    island: bool,
}

impl FlyingMorph {
    fn new(target: NotchView, now: f64, (island, compact_height): (bool, f64)) -> Self {
        let opening = target == NotchView::Media;
        let compact_y = if island { compact_height * 0.5 } else { 15.0 };
        let expanded_y = if island { 90.5 } else { 82.5 };
        let (from_y, to_y) = if opening {
            (compact_y, expanded_y)
        } else {
            (expanded_y, compact_y)
        };
        Self {
            opening,
            started: now,
            from_y,
            to_y,
            island,
        }
    }

    fn active_at(self, now: f64) -> bool {
        (0.0..500.0).contains(&(now - self.started))
    }

    fn endpoints(self) -> ((f64, f64), (f64, f64), (f64, f64)) {
        let inset = if self.island { 12.0 } else { 8.0 };
        let expanded_local = 12.0 - inset;
        if self.opening {
            ((0.0, expanded_local), (22.0, 102.0), (6.0, 14.0))
        } else {
            ((expanded_local, 0.0), (102.0, 22.0), (14.0, 6.0))
        }
    }

    fn sample(self, (now, frame_width): (f64, f64), spring: &SoftSpring) -> Option<FlyingCover> {
        let dt = now - self.started;
        if !(0.0..500.0).contains(&dt) {
            return None;
        }
        let t = progress(dt, 500.0);
        let eased = spring.ease_out(t);
        let r_eased = exponential(t, 6.0);
        let inset = if self.island { 12.0 } else { 8.0 };
        let ((lx0, lx1), (s0, s1), (r0, r1)) = self.endpoints();
        let size = (s0 + (s1 - s0) * eased).max(1.0);
        let local_x = lx0 + (lx1 - lx0) * eased;
        let cx = -frame_width * 0.5 + inset + local_x + size * 0.5;
        let cy = self.from_y + (self.to_y - self.from_y) * eased;
        let shadow_opacity = if self.opening {
            0.5 * (1.0 - r_eased)
        } else {
            0.5 * (1.0 - (1.0 - t).powi(2))
        };
        let pin_size = mix(12.0, 18.0, ((size - 22.0) / 80.0).clamp(0.0, 1.0));
        Some(FlyingCover {
            center: (cx, cy),
            size,
            radius: super::liquid_bounds((s0, s0, r0), (s1, s1, r1), r_eased).2,
            alpha: 1.0,
            shadow_opacity,
            pin_size,
        })
    }
}
