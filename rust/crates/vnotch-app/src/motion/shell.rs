use super::{Frame, SoftSpring, exponential, mix, progress};
use vnotch_core::platform::{COMPACT_NO_WIDGET_EXPANDED_WIDTH, DEFAULT_EXPANDED_WIDTH, NotchView};
use vnotch_core::settings::NotchSettings;

#[derive(Clone, Copy, Debug)]
pub(super) struct IslandMorph {
    started: f64,
    from: f64,
    to: f64,
    from_bounds: (f64, f64, f64),
    to_bounds: (f64, f64, f64),
}

impl IslandMorph {
    fn sample(self, now: f64) -> Option<(f64, (f64, f64, f64))> {
        let dt = now - self.started;
        if dt >= 450.0 {
            return None;
        }
        let ease = exponential(progress(dt, 450.0), 6.0);
        Some((
            mix(self.from, self.to, ease),
            (
                mix(self.from_bounds.0, self.to_bounds.0, ease),
                mix(self.from_bounds.1, self.to_bounds.1, ease),
                mix(self.from_bounds.2, self.to_bounds.2, ease),
            ),
        ))
    }
}

#[derive(Clone, Copy, Debug)]
enum BounceKind {
    Pulse { peak: f64, rise: f64, fall: f64 },
    Settle { from: f64 },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ShellBounce {
    started: f64,
    kind: BounceKind,
}

impl ShellBounce {
    fn scale(self, now: f64, spring: &SoftSpring) -> Option<f64> {
        let dt = now - self.started;
        match self.kind {
            BounceKind::Pulse { peak, rise, fall } => {
                if dt >= rise + fall {
                    return None;
                }
                let s = if dt < rise {
                    let t = progress(dt, rise);
                    mix(1.0, peak, 1.0 - (1.0 - t).powi(2))
                } else {
                    mix(peak, 1.0, spring.ease_out(progress(dt - rise, fall)))
                };
                Some(s)
            }
            BounceKind::Settle { from } => {
                if dt >= 200.0 {
                    return None;
                }
                let t = progress(dt, 200.0);
                Some(mix(from, 1.0, 1.0 - (1.0 - t).powi(2)))
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CompactResize {
    started: f64,
    from: (f64, f64, f64),
    to: (f64, f64, f64),
}

impl CompactResize {
    fn sample(self, now: f64) -> Option<(f64, f64, f64)> {
        let dt = now - self.started;
        if dt >= 200.0 {
            return None;
        }
        let t = exponential(progress(dt, 200.0), 6.0);
        Some((
            mix(self.from.0, self.to.0, t),
            mix(self.from.1, self.to.1, t),
            mix(self.from.2, self.to.2, t),
        ))
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct MediaWidthTween {
    started: f64,
    from: f64,
    to: f64,
}

impl MediaWidthTween {
    fn sample(self, now: f64) -> Option<f64> {
        let dt = now - self.started;
        if dt >= 400.0 {
            return None;
        }
        Some(mix(
            self.from,
            self.to,
            exponential(progress(dt, 400.0), 6.0),
        ))
    }
}

pub(super) struct ShellMotion {
    pub(super) bounce: Option<ShellBounce>,
    compact_resize: Option<CompactResize>,
    pub(super) media_width_tween: Option<MediaWidthTween>,
    pub(super) island_morph: Option<IslandMorph>,
    pub(super) prev_compact_bounds: (f64, f64, f64),
    pub(super) glass_shadow_start: Option<f64>,
}

impl ShellMotion {
    pub(super) fn uses_glass(settings: &NotchSettings) -> bool {
        settings.notch_style.eq_ignore_ascii_case("liquidglass")
    }

    pub(super) fn new(compact: &Frame) -> Self {
        Self {
            bounce: None,
            compact_resize: None,
            media_width_tween: None,
            island_morph: None,
            prev_compact_bounds: (compact.width, compact.height, compact.radius),
            glass_shadow_start: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.island_morph = None;
        self.bounce = None;
        self.cancel_resize();
        self.glass_shadow_start = None;
    }

    pub(super) fn cancel_resize(&mut self) {
        self.compact_resize = None;
        self.media_width_tween = None;
    }

    pub(super) fn animating_bounds(&self) -> bool {
        self.island_morph.is_some() || self.bounce.is_some() || self.compact_resize.is_some()
    }

    pub(super) fn pulse(&mut self, now: f64, reduced: bool, (peak, rise, fall): (f64, f64, f64)) {
        self.bounce = (!reduced).then_some(ShellBounce {
            started: now,
            kind: BounceKind::Pulse { peak, rise, fall },
        });
    }

    pub(super) fn begin_island_morph(
        &mut self,
        (from_island, island): (bool, bool),
        now: f64,
        (compact, settings): (&Frame, &NotchSettings),
    ) {
        let to_bounds = (compact.width, compact.height, compact.radius);
        let live = self.island_morph.and_then(|m| m.sample(now));
        let from_bounds = live.map_or_else(
            || {
                let prev = self.prev_compact_bounds;
                if (prev.0 - to_bounds.0).abs() > 0.01
                    || (prev.1 - to_bounds.1).abs() > 0.01
                    || (prev.2 - to_bounds.2).abs() > 0.01
                {
                    prev
                } else {
                    Frame::initial_bounds(from_island, settings)
                }
            },
            |(_, bounds)| bounds,
        );
        self.compact_resize = None;
        self.island_morph = Some(IslandMorph {
            started: now,
            from: live.map_or_else(|| f64::from(from_island), |(t, _)| t),
            to: f64::from(island),
            from_bounds,
            to_bounds,
        });
    }

    pub(super) fn sync_compact_resize(
        &mut self,
        (island_changed, compact): (bool, &Frame),
        (last_now, reduced): (Option<f64>, bool),
        (target, running): (NotchView, bool),
    ) -> Option<f64> {
        let next = (compact.width, compact.height, compact.radius);
        let prev_bounds = self.prev_compact_bounds;
        let changed = (next.0 - prev_bounds.0).abs() > 0.5
            || (next.1 - prev_bounds.1).abs() > 0.5
            || (next.2 - prev_bounds.2).abs() > 0.5;
        if let Some(now) = last_now
            && target == NotchView::Compact
            && !running
            && !island_changed
            && !reduced
            && changed
        {
            self.compact_resize = Some(CompactResize {
                started: now,
                from: prev_bounds,
                to: next,
            });
            return Some(now);
        } else if island_changed || reduced || target != NotchView::Compact {
            self.compact_resize = None;
        }
        None
    }

    pub(super) fn sync_media_width_tween(
        &mut self,
        (prev_widget, next_widget, prev_media_w): (bool, bool, f64),
        (last_now, reduced): (Option<f64>, bool),
        (target, running): (NotchView, bool),
    ) {
        let enabled = !reduced && target == NotchView::Media;
        if let Some(now) = last_now
            && next_widget != prev_widget
            && !running
        {
            self.start_media_width_tween(now, (prev_media_w, next_widget), enabled);
        } else if !enabled {
            self.media_width_tween = None;
        }
    }

    fn start_media_width_tween(&mut self, now: f64, (from, widget): (f64, bool), enabled: bool) {
        if !enabled {
            self.media_width_tween = None;
            return;
        }
        let to = if widget {
            DEFAULT_EXPANDED_WIDTH
        } else {
            COMPACT_NO_WIDGET_EXPANDED_WIDTH
        };
        self.media_width_tween = Some(MediaWidthTween {
            started: now,
            from,
            to,
        });
    }

    pub(super) fn live_compact_bounds(&self, compact: &Frame, now: Option<f64>) -> (f64, f64, f64) {
        let rest = (compact.width, compact.height, compact.radius);
        now.and_then(|t| self.compact_resize.and_then(|r| r.sample(t)))
            .unwrap_or(rest)
    }

    pub(super) fn live_media_width(&self, prev_widget: bool, now: Option<f64>) -> f64 {
        let rest = if prev_widget {
            DEFAULT_EXPANDED_WIDTH
        } else {
            COMPACT_NO_WIDGET_EXPANDED_WIDTH
        };
        now.and_then(|t| self.media_width_tween.and_then(|m| m.sample(t)))
            .unwrap_or(rest)
    }

    pub(super) fn apply_tweens(
        &mut self,
        frame: &mut Frame,
        now: f64,
        (target, running): (NotchView, bool),
    ) {
        if target == NotchView::Compact && !running {
            if let Some(island) = self.island_morph {
                if let Some((t, (w, h, r))) = island.sample(now) {
                    frame.island_morph = Some(t);
                    (frame.width, frame.height, frame.radius) = (w, h, r);
                } else {
                    self.island_morph = None;
                }
            } else if let Some(resize) = self.compact_resize {
                if let Some((w, h, r)) = resize.sample(now) {
                    (frame.width, frame.height, frame.radius) = (w, h, r);
                } else {
                    self.compact_resize = None;
                }
            }
        }
        if target == NotchView::Media
            && !running
            && let Some(tw) = self.media_width_tween
        {
            if let Some(w) = tw.sample(now) {
                frame.width = w;
            } else {
                self.media_width_tween = None;
            }
        }
    }

    pub(super) fn apply_bounce(
        &mut self,
        frame: &mut Frame,
        (now, reduced): (f64, bool),
        spring: &SoftSpring,
    ) {
        let Some(bounce) = self.bounce else {
            frame.shell_bounce_delta = 0.0;
            return;
        };
        if reduced {
            self.bounce = None;
            frame.shell_bounce_delta = 0.0;
            return;
        }
        if let Some(scale) = bounce.scale(now, spring) {
            frame.width *= scale;
            frame.height *= scale;
            frame.shell_bounce_delta = scale - 1.0;
        } else {
            self.bounce = None;
            frame.shell_bounce_delta = 0.0;
        }
    }

    pub(super) fn settle_bounce_on_navigate(
        &mut self,
        target: NotchView,
        (now, reduced): (f64, bool),
        spring: &SoftSpring,
    ) {
        let Some(bounce) = self.bounce else {
            return;
        };
        if target != NotchView::Compact
            && !reduced
            && let Some(live) = bounce.scale(now, spring)
            && (live - 1.0).abs() > 1e-4
        {
            self.bounce = Some(ShellBounce {
                started: now,
                kind: BounceKind::Settle { from: live },
            });
        } else {
            self.bounce = None;
        }
    }

    pub(super) fn glass_shadow_alpha(
        &mut self,
        (enabled, music_active): (bool, bool),
        now: f64,
    ) -> f64 {
        if !enabled {
            self.glass_shadow_start = None;
            return 1.0;
        }
        if music_active && let Some(start) = self.glass_shadow_start {
            let t = progress(now - start, 250.0);
            if t >= 1.0 {
                self.glass_shadow_start = None;
                return 1.0;
            }
            return 1.0 - (1.0 - t).powi(2);
        }
        1.0
    }

    pub(super) fn sample_island(&mut self, frame: &mut Frame, now: f64) {
        if frame.island_morph.is_none()
            && let Some(island) = self.island_morph
        {
            if let Some((t, _)) = island.sample(now) {
                frame.island_morph = Some(t);
            } else {
                self.island_morph = None;
            }
        }
    }

    pub(super) fn sync_lyrics_width(
        &mut self,
        (previous, next_widget): (&mut bool, bool),
        (now, last_now): (f64, Option<f64>),
        (running, reduced): (bool, bool),
    ) {
        if !running && *previous != next_widget {
            let from_w = self.live_media_width(*previous, last_now);
            *previous = next_widget;
            self.start_media_width_tween(now, (from_w, next_widget), !reduced);
        } else {
            *previous = next_widget;
        }
    }
}

pub(super) fn sample_glass(
    frame: &mut Frame,
    (shell, pages): (&mut ShellMotion, &super::page::PageTransition),
    (settings, music): (&NotchSettings, &crate::compact_music::Music),
    (now, reduced): (f64, bool),
) {
    let was_morphing = pages.running()
        && (pages.kind == super::page::Transition::Page
            || now - pages.started < super::SHELL_DURATION);
    let glass = ShellMotion::uses_glass(settings);
    frame.morphing = was_morphing && glass;
    let fade = glass && !reduced && !frame.morphing && pages.target() == NotchView::Compact;
    frame.glass_shadow_fade = 1.0 - shell.glass_shadow_alpha((fade, music.active()), now);
}
