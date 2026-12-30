use super::PopupInput;
use super::PopupRender;
use super::PopupSession;
use crate::Result;
use crate::translation_models::view::{Hit, Mode, Panel, Pose};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) struct ExpandMorph {
    pub(super) started: Instant,
    start_scale: f64,
    start_offset: f64,
    start_opacity: f64,
}

pub(super) struct PopupMotion {
    pub(super) last_targets: Option<(f64, f64)>,
    reveal: Instant,
    pub(super) resize: Instant,
    pub(super) expand: Instant,
    pub(super) interaction: Instant,

    pub(super) opened: Instant,
    pub(super) exit: Option<(Instant, Pose)>,
    pub(super) expand_morph: Option<ExpandMorph>,
}

impl PopupMotion {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            last_targets: None,
            opened: now,
            exit: None,
            expand_morph: None,
            reveal: now,
            resize: now,
            expand: now,
            interaction: now,
        }
    }

    pub(super) fn update_interaction(&mut self, panel: &mut Panel, reduced: bool) {
        let now = Instant::now();
        let dt = now.duration_since(self.interaction).as_secs_f64().min(0.05);
        self.interaction = now;
        if let Some(menu) = panel.menu {
            panel.last_menu = Some(menu);
        }
        let controls = [
            panel.hover,
            panel.focus,
            panel.pressed,
            panel.menu.map(|(hit, _)| hit),
        ];
        panel.interaction.sync(controls, dt, reduced);
        if let Some((_, index)) = &mut panel.menu {
            if let Some(Hit::Choice(i)) = panel.hover {
                *index = i;
            }
            let row = *index;
            panel.last_menu = panel.menu;
            panel.interaction.track_menu_row(row, reduced);
        }
        if panel.menu.is_none()
            && let Some((hit, _)) = panel.last_menu
            && panel.interaction.menu(hit) <= 1e-3
        {
            panel.last_menu = None;
        }
    }

    pub(super) fn update_times(
        &self,
        panel: &mut Panel,
        (loading_started, reduced): (Option<Instant>, bool),
        now: Instant,
    ) {
        let elapsed = |start: Instant| {
            if reduced {
                1.
            } else {
                now.duration_since(start).as_secs_f64()
            }
        };
        panel.loading_time = if reduced {
            0.
        } else {
            loading_started.map_or(0., |start| {
                now.saturating_duration_since(start).as_secs_f64()
            })
        };
        panel.expand_time = elapsed(self.expand);
        panel.reveal_time = if panel.reveals.is_empty() {
            1.
        } else {
            elapsed(self.reveal)
        };
    }

    pub(super) fn reveal_text(&mut self, panel: &mut Panel, text: String, now: Instant) {
        if panel.output == text {
            return;
        }
        let elapsed = now.duration_since(self.reveal).as_secs_f64();
        panel.reveal(text, elapsed, !panel.activity.busy);
        self.reveal = now;
    }

    pub(super) fn expand(
        &mut self,
        start_pose: Pose,
        ((start_w, start_h), (end_w, end_h)): ((f64, f64), (f64, f64)),
        reduced: bool,
    ) {
        let start_scale = (start_w / end_w).max(start_h / end_h).clamp(0.32, 0.85);
        if reduced {
            self.expand_morph = None;
            self.opened = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
        } else {
            self.expand_morph = Some(ExpandMorph {
                started: Instant::now(),
                start_scale,
                start_offset: start_pose.offset,
                start_opacity: start_pose.opacity,
            });
        }
    }

    pub(super) fn pose(&self, reduced: bool) -> Pose {
        if let Some((when, start)) = self.exit {
            return start.exit(if reduced {
                1.
            } else {
                when.elapsed().as_secs_f64() / 0.14
            });
        }
        if let Some(morph) = self.expand_morph {
            let elapsed = if reduced {
                0.36
            } else {
                morph.started.elapsed().as_secs_f64()
            };
            return Pose::expand(
                (morph.start_scale, morph.start_offset, morph.start_opacity),
                elapsed,
            );
        }
        Pose::enter(if reduced {
            1.
        } else {
            self.opened.elapsed().as_secs_f64() / 0.26
        })
    }
}

impl PopupInput<'_> {
    pub(super) fn chip_surface_size(&self) -> (f64, f64) {
        let scale = f64::from(self.frame.dpi) / 96.;
        self.view.as_ref().map_or((130., 64.), |view| {
            (
                (f64::from(view.image.width()) / scale - 52.).max(1.),
                (f64::from(view.image.height()) / scale - 52.).max(1.),
            )
        })
    }
}

impl PopupRender<'_> {
    pub(super) fn arm_expand_morph(
        &mut self,
        start_pose: Pose,
        (start_w, start_h): (f64, f64),
    ) -> Result<()> {
        let limits = self.popup.frame.layout_limits()?;
        let scale = f64::from(self.popup.frame.dpi) / 96.;
        let (end_w, end_h) = if let Some(view) = &mut self.popup.view {
            view.draw(
                &self.output.panel,
                (&self.output.data, &self.output.locale),
                limits,
            )?;
            (
                (f64::from(view.image.width()) / scale - 52.).max(1.),
                (f64::from(view.image.height()) / scale - 52.).max(1.),
            )
        } else {
            (484., 220.)
        };
        self.output.motion.expand(
            start_pose,
            ((start_w, start_h), (end_w, end_h)),
            self.popup.reduced,
        );
        Ok(())
    }

    pub(super) fn sync_height_morph(&mut self, now: Instant, initial: bool) -> Result<()> {
        let limits = self.popup.frame.layout_limits()?;
        let Some(view) = &mut self.popup.view else {
            return Ok(());
        };
        let next = view.measure_targets(&self.output.panel, &self.output.locale, limits)?;
        if initial || self.output.motion.last_targets.is_none() {
            self.output.motion.last_targets = Some(next);
            self.output.panel.height_from = None;
            self.output.panel.resize_time = 1.0;
            return Ok(());
        }
        if let Some(prev) = self.output.motion.last_targets
            && ((prev.0 - next.0).abs() > 0.1 || (prev.1 - next.1).abs() > 0.1)
        {
            if self.popup.reduced {
                self.output.panel.height_from = None;
                self.output.panel.resize_time = 1.0;
            } else {
                self.output.panel.height_from = Some(view.layout.heights);
                self.output.motion.resize = now;
                self.output.panel.resize_time = 0.0;
            }
            self.output.motion.last_targets = Some(next);
        }
        self.output.panel.resize_time = if self.popup.reduced {
            1.0
        } else {
            now.duration_since(self.output.motion.resize).as_secs_f64()
        };
        if self.output.panel.resize_time >= 0.22 {
            self.output.panel.height_from = None;
        }
        Ok(())
    }
}

impl PopupSession<'_> {
    pub(super) fn expand_from_chip(&mut self) -> Result<()> {
        if !self.output.panel.is_compact() {
            return Ok(());
        }
        let start_pose = self.output.motion.pose(self.popup.reduced);
        let start_size = self.renderer().controls().chip_surface_size();
        self.output.panel.mode = Mode::Expanded;
        self.output.panel.hover = None;
        self.output.panel.pressed = None;
        self.output.panel.focus = Some(Hit::Summary);
        self.output.panel.interaction.clear_overlays();
        self.popup.frame.placement = None;
        self.output.motion.last_targets = None;
        if self.output.panel.input.text.is_empty() {
            self.output
                .panel
                .status(&self.output.locale, "translation.noSelection");
        } else {
            self.output
                .request(self.popup.hwnd, &mut self.popup.track, false)?;
        }
        self.renderer().arm_expand_morph(start_pose, start_size)?;
        self.renderer().paint(true)
    }
}
