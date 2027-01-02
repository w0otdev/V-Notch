use super::super::frame_clock::frame_period;
use super::FrameUpdate;
use super::PanelRender;
use super::glass::GlassState;
use super::motion::{Phase, Pose};
use super::pointer::UI_DIFF_MON;
use super::view::Model;
use super::{Notch, Spotlight, ai};
use crate::Result;
use crate::canvas::pixel_bound;
use std::time::{Duration, Instant};

impl Model {
    fn interaction_moving(&self, now: f64, glass: &GlassState) -> bool {
        let m = self;
        m.result_hover.moving(now)
            || m.menu_hover.moving(now)
            || m.menu_back_hover.moving(now)
            || m.menu_back_press.moving(now)
            || m.header_hover.moving(now)
            || m.header_press.moving(now)
            || m.header_button.animating(now)
            || m.back_button.animating(now)
            || m.chat_motion.moving(now)
            || self.overlay_moving(now, glass)
    }

    fn overlay_moving(&self, now: f64, glass: &GlassState) -> bool {
        let m = self;
        m.esc_badge.0.moving(now)
            || m.ai_glow.moving(now)
            || glass.readability.moving(now)
            || m.mode_morph_at.is_some_and(|t| now - t < 380.)
            || m.mode_switch_at.is_some_and(|t| now - t < 280.)
            || m.context_menu.as_ref().is_some_and(|c| c.moving(now))
            || m.closing_context.is_some()
            || m.closing_provider.is_some()
            || m.morph_snapshot
                .as_ref()
                .is_some_and(|(_, t)| now - *t < 260.)
            || m.collapsing(now)
            || m.search.glide_fade_out.is_some_and(|(_, t)| now - t < 100.)
    }
}

impl Spotlight {
    pub fn set_notch(&mut self, notch: Option<Notch>) {
        self.scene.frame.notch = notch;
    }

    pub(in super::super) fn set_opening_glass(&mut self, plate: crate::glass::Plate) -> Result<()> {
        let now = self.now();
        if matches!(self.scene.frame.motion.phase, Phase::Enter | Phase::Reverse)
            && self.scene.frame.motion.moving(now)
            && let Some(surface) = &mut self.scene.frame.surface
            && surface.renderer.set_opening_glass(plate)
        {
            self.session().frame_update().presentation().render(now)?;
        }
        Ok(())
    }

    pub(in super::super) fn take_return_glass(&mut self, dpi: u32) -> Option<crate::glass::Plate> {
        self.shell.visibility.handoff?;
        if self.scene.frame.dpi != dpi {
            return None;
        }
        self.scene.frame.surface.as_mut()?.renderer.take_glass()
    }

    fn can_attach_open_snapshot(&self, now: f64) -> bool {
        self.morphs_from_notch()
            && !self.shell.visibility.closing
            && !self
                .settings
                .notch_style
                .eq_ignore_ascii_case("liquidglass")
            && self.scene.frame.motion.phase == Phase::Enter
            && self.scene.model.morph_snapshot.is_none()
            && now - self.scene.frame.motion.start <= 50.
    }

    pub fn set_open_snapshot(&mut self, snapshot: Option<image::RgbaImage>) {
        let now = self.now();
        if let Some(img) = snapshot {
            if self.can_attach_open_snapshot(now) {
                self.scene.glass.open_snapshot = None;
                self.scene.model.morph_snapshot = Some((img, now));
                if !self.scene.model.reduced {
                    self.scene.frame.motion.delay = 60.;
                }
                let _ = self.session().draw();
            } else {
                self.scene.glass.open_snapshot = Some(img);
            }
        } else {
            self.scene.glass.open_snapshot = None;
        }
    }
    pub fn morphs_from_notch(&self) -> bool {
        self.shell.visibility.open
            && self.scene.pointer.flags & UI_DIFF_MON == 0
            && self.scene.frame.notch.is_some()
    }
}

impl PanelRender<'_> {
    pub(super) fn refresh_glass(&mut self, now: f64) -> Result<()> {
        let pose = self.frame.motion.sample(now);
        let position = self.frame.position(pose, now);
        self.sync_glass(pose, position, now)?;
        let Some(surface) = self.frame.surface.as_mut() else { return Ok(()) };
        if surface.has_composition()
            && let Some(glass) = surface.renderer.composition(self.model, pose)
        {
            match surface.present_glass((self.host.hwnd, position, 255), &glass, |_| None) {
                Ok(()) => return Ok(()),
                Err(error) => crate::media::report(format_args!("Refresh Spotlight glass: {error}")),
            }
        }
        surface.present_spotlight((self.host.hwnd, position), (self.model, pose), now)
    }

    pub(super) fn render(&mut self, now: f64) -> Result<()> {
        let pose = self.frame.motion.sample(now);
        let position = self.frame.position(pose, now);
        self.model.ear_opacity = self.frame.motion.ears.value(now);
        self.sync_glass(pose, position, now)?;
        let Some(surface) = &mut self.frame.surface else {
            return Ok(());
        };
        surface.present_spotlight((self.host.hwnd, position), (self.model, pose), now)
    }

    pub(super) fn sync_visual_settings(&mut self) {
        self.model.set_enable_shadow(self.settings.enable_shadow);
        self.model.set_liquid_glass(self.liquid_glass);
        self.model.glass_power = self.settings.liquid_glass.power_factor;
        if !self.liquid_glass || !self.settings.enable_spotlight {
            self.glass.clear(self.frame.surface.as_mut());
            self.glass.worker = None;
        } else if self.settings.liquid_glass.use_gpu_refraction {
            if let Err(error) = self.glass.ensure_worker(self.host.hwnd, true) {
                crate::media::report(format_args!("Prepare Spotlight glass: {error}"));
            }
        } else if self.glass.worker_gpu {
            self.glass.worker = None;
        }
    }

    pub(super) fn take_open_snapshot(
        &mut self,
        notch_pose: Option<Pose>,
    ) -> Option<image::RgbaImage> {
        let snap = (notch_pose.is_some() && !self.liquid_glass)
            .then(|| self.glass.open_snapshot.take())
            .flatten();
        if snap.is_none() {
            self.glass.open_snapshot = None;
        }
        snap
    }

    pub(super) fn animating(&self, now: f64) -> bool {
        let m = &*self.model;
        self.frame.motion.moving(now)
            || m.provider_menu
                .as_ref()
                .is_some_and(ai::ProviderMenu::moving)
            || m.reveal_at
                .is_some_and(|start| now - start < if m.ai { 280. } else { 250. })
            || m.prompt_reveal_at.is_some_and(|start| now - start < 360.)
            || m.pin_feedback.is_some()
            || m.chat_copied.is_some_and(|(_, until)| until - now > 1620.)
            || now - self.frame.shake < 320.
            || m.search.selected.is_some() && now - m.search.glide_at < 260.
            || m.hover.is_some() && now - m.hover_at < 100.
            || m.menu_moving(now)
            || m.typed.is_some_and(|t| now - t < 140.)
            || m.search.searching && m.search.rows.is_empty()
            || m.interaction_moving(now, self.glass)
    }

    pub(super) fn next_timer_period(&self, now: f64) -> Option<Duration> {
        let m = &*self.model;
        let blink = m.input_focused() && m.selection.0 == m.selection.1;
        let animation =
            (self.animating(now) && !m.reduced).then(|| frame_period(self.frame.animation_fps));
        let agent = (m.agent.is_some() && !m.reduced)
            .then(|| frame_period(self.frame.animation_fps.min(60)));
        [
            (blink && !m.reduced).then_some(65),
            (m.search.searching && now < m.search.grace)
                .then(|| pixel_bound((m.search.grace - now).ceil())),
            (!m.failure.is_empty()).then(|| pixel_bound((self.frame.expires - now).ceil())),
            self.ai
                .reveal_delay(now)
                .map(|delay| pixel_bound(delay.ceil())),
            self.ai.waiting_tick_ms(),
            m.chat_copied
                .map(|(_, until)| pixel_bound((until - now).ceil())),
            m.chat_motion
                .toolbar_copied
                .map(|until| pixel_bound((until - now).ceil())),
        ]
        .into_iter()
        .flatten()
        .map(|ms| Duration::from_millis(u64::from(ms.max(1))))
        .chain(animation)
        .chain(agent)
        .min()
    }

    pub(super) fn prune_transient(&mut self, now: f64) {
        let morph_finished =
            self.frame.motion.phase != Phase::Enter || !self.frame.motion.moving(now);
        let drop_open = !self.visibility.open || morph_finished;
        let m = &mut *self.model;
        if m.mode_morph_at.is_some_and(|t| now - t >= 380.) {
            m.mode_morph_at = None;
            m.mode_from = None;
        }
        if m.mode_switch_at.is_some_and(|t| now - t >= 280.) {
            m.mode_switch_at = None;
        }
        if m.prompt_reveal_at.is_some_and(|t| now - t >= 360.) {
            m.prompt_reveal_at = None;
        }
        if m.collapse.as_ref().is_some_and(|c| now - c.started >= 240.) {
            m.collapse = None;
        }
        if m.morph_snapshot
            .as_ref()
            .is_some_and(|(_, t)| now - *t >= 260. || (!m.reduced && morph_finished))
        {
            m.morph_snapshot = None;
        }
        if drop_open {
            self.glass.open_snapshot = None;
        }
        if m.search
            .glide_fade_out
            .is_some_and(|(_, t)| now - t >= 100.)
        {
            m.search.glide_fade_out = None;
        }
        if m.chat_copied.is_some_and(|(_, until)| now >= until) {
            m.chat_copied = None;
        }
    }
}

impl FrameUpdate<'_> {
    pub(super) fn is_liquid_glass(&self) -> bool {
        self.settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass")
    }

    fn prepare_panel(&mut self, now: f64) {
        if self.scene.frame.expires <= now {
            self.scene.model.failure.clear();
        }
        self.presentation().prune_transient(now);
        self.scene.model.advance_closing_menus(now);
        if let Some(menu) = &mut self.scene.model.context_menu {
            menu.advance(now, self.scene.model.reduced);
        }
        self.scene.model.chat_motion.prune(now);
    }
    fn render_panel(&mut self, now: f64) -> Result<()> {
        let start = Instant::now();
        if self.scene.model.ai {
            self.sync_ai_panel(now)?;
        }
        self.scene.frame.motion.sync_height(
            &mut self.scene.model,
            self.shell.visibility.closing,
            now,
        );
        self.presentation().render(now)?;
        let period = self.presentation().next_timer_period(now);
        self.shell
            .visibility
            .schedule(self.shell.host.hwnd, start, period)
    }
}

impl super::WindowSession<'_> {
    pub(super) fn draw(&mut self) -> Result<()> {
        let now = super::elapsed_ms(self.epoch);
        let was_running = self.chat.ai.running();
        let instant = self.scene.model.reduced
            || !self.shell.visibility.open
            || self.shell.visibility.closing;
        self.chat
            .ai
            .advance_reply(now, self.settings.spotlight_ai_words_per_second, instant)?;
        if was_running && !self.chat.ai.running() && !self.shell.visibility.open {
            self.chat.ai_memory.schedule(
                self.shell.host.hwnd,
                self.shell.visibility.open,
                &self.chat.ai,
            );
        }
        if !self.shell.visibility.open {
            return Ok(());
        }
        if let Some(deadline) = self.shell.visibility.handoff {
            if now >= deadline {
                return self.park();
            }
            return Ok(());
        }
        if self.scene.model.reduced {
            self.scene.frame.motion.duration = 0.;
        }
        if self.shell.visibility.closing && !self.scene.frame.motion.moving(now) {
            return self.finish_close(now);
        }
        self.frame_update().prepare_panel(now);
        self.search_session().finish_pin_feedback(now)?;
        self.frame_update().render_panel(now)
    }
}
