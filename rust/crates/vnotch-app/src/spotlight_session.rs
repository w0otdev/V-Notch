use super::super::frame_clock::next_deadline;
use super::WindowSession;
use super::motion::{Motion, Phase};
use super::pointer::{PointerState, UI_DIFF_MON};
use super::view::Model;
use super::win32::Host;
use super::{Event, Spotlight, chat_view, solid_icons};
use crate::Result;
use std::cell::Cell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SW_HIDE, SetTimer, ShowWindow};

#[derive(Default)]
pub(super) struct Session {
    armed_timer_ms: Cell<Option<u32>>,
    frame: Cell<Option<(Instant, Duration)>>,
    pub(super) shared_clock: bool,
    pub(super) id: u64,
    pub(super) open: bool,
    pub(super) closing: bool,
    pub(super) handoff: Option<f64>,
}

impl Session {
    pub(super) fn needs_glass_redraw(&self) -> bool {
        self.open && self.handoff.is_none() && self.frame.get().is_none()
    }

    fn begin_open(&mut self) {
        self.id = self.id.wrapping_add(1);
        self.open = true;
        self.closing = false;
        self.handoff = None;
    }

    fn park_host(&mut self, host: &mut Host) {
        // SAFETY: The host remains alive while parked.
        unsafe {
            KillTimer(host.hwnd, 1);
            ShowWindow(host.hwnd, SW_HIDE);
        }
        self.armed_timer_ms.set(None);
        self.frame.set(None);
        host.set("", false);
        host.restore_previous_foreground();
        self.open = false;
        host.reset_composition();
    }

    fn begin_handoff(&mut self, hwnd: HWND, events: &mut VecDeque<Event>, now: f64) -> bool {
        events.push_back(Event::ReturnHandoff);
        self.handoff = Some(now + 500.);
        self.frame.set(None);
        // SAFETY: Hide our HWND before returning the notch to its owner.
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
            if SetTimer(hwnd, 1, 500, None) == 0 {
                return false;
            }
        }
        self.armed_timer_ms.set(Some(500));
        true
    }

    pub(super) fn schedule(
        &self,
        hwnd: HWND,
        start: Instant,
        period: Option<Duration>,
    ) -> Result<()> {
        if let Some(step) = period
            && self.shared_clock
            && step <= Duration::from_millis(34)
        {
            let due = match self.frame.get() {
                Some((due, previous)) if previous == step && start < due => due,
                Some((due, previous)) if previous == step => next_deadline(due, step, start),
                _ => start + step,
            };
            self.frame.set(Some((due, step)));
            return self.set_timer(hwnd, None);
        }
        self.frame.set(None);
        let millis = period.map(|step| u32::try_from(step.as_millis()).unwrap_or(u32::MAX));
        self.set_timer(hwnd, millis)
    }

    fn set_timer(&self, hwnd: HWND, period: Option<u32>) -> Result<()> {
        if self.armed_timer_ms.get() == period {
            return Ok(());
        }
        // SAFETY: The timer has no callback and is scoped to this HWND.
        unsafe {
            if let Some(period) = period {
                if SetTimer(hwnd, 1, period, None) == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
            } else {
                KillTimer(hwnd, 1);
            }
        }
        self.armed_timer_ms.set(period);
        Ok(())
    }
}

impl Spotlight {
    pub(in super::super) fn frame_deadline(&self) -> Option<(HWND, Instant)> {
        let (due, _) = self.shell.visibility.frame.get()?;
        Some((self.shell.host.hwnd, due))
    }

    pub fn close(&mut self) -> Result<()> {
        self.session().close()
    }
}

impl WindowSession<'_> {
    pub(super) fn finish_close(&mut self, now: f64) -> Result<()> {
        if self.scene.frame.motion.phase == Phase::Exit
            && !self.scene.model.reduced
            && self.shell.visibility.begin_handoff(
                self.shell.host.hwnd,
                &mut self.shell.events,
                now,
            )
        {
            self.scene.glass.receive(self.scene.frame.surface.as_mut());
            self.scene.glass.clear(None);
            return Ok(());
        }
        self.park()
    }

    pub(super) fn trim_parked_caches(&mut self) {
        self.scene.frame.surface = None;
        self.shell.events.shrink_to_fit();
        self.launch.history_clears.shrink_to_fit();
        chat_view::clear_label_cache();
        solid_icons::trim_caches();
        self.chat.ai.shrink_scratch();
        crate::shell_icon_cache::trim_idle(12);
        vnotch_rust::sys::memory::trim_working_set_debounced();
    }

    pub(super) fn park(&mut self) -> Result<()> {
        self.shell.visibility.park_host(&mut self.shell.host);
        self.scene.pointer = PointerState::default();
        self.scene.glass.park();
        self.shell.visibility.closing = false;
        self.shell.visibility.handoff = None;
        if !self.launch.clearing_history {
            self.launch.worker = None;
        }
        let generation = self.scene.model.search.generation;
        self.scene.model = Model {
            reduced: self.scene.model.reduced,
            ..Default::default()
        };
        self.frame_update().presentation().sync_visual_settings();
        self.scene.model.search.generation = generation;
        self.trim_parked_caches();
        self.chat.ai_memory.schedule(
            self.shell.host.hwnd,
            self.shell.visibility.open,
            &self.chat.ai,
        );
        self.shell.events.push_back(Event::Closed);
        self.shell
            .host
            .configure(self.settings.enable_spotlight.then_some(false))
    }
}

impl WindowSession<'_> {
    pub(super) fn toggle(&mut self) -> Result<()> {
        if self.launch.dialog {
            return Ok(());
        }
        if self.shell.visibility.open && !self.shell.visibility.closing {
            self.launch.restore = None;
            self.hide(false)
        } else {
            self.open()
        }
    }

    pub(super) fn start_query(&mut self, now: f64) -> Result<()> {
        self.scene.model.ai = self.settings.spotlight_default_ai || self.chat.ai.running();
        self.scene.model.index = usize::MAX;
        let value = self.launch.take_query(now);
        let text = if self.scene.model.ai {
            self.chat.ai.draft.as_str()
        } else {
            &value
        };
        self.shell.host.set(text, !text.is_empty());
        self.scene.model.selection = self.shell.host.selection();
        let notch_pose = self.scene.frame.pose();
        if self.scene.frame.notch.is_some() && notch_pose.is_none() {
            self.scene.pointer.flags |= UI_DIFF_MON;
        } else {
            self.scene.pointer.flags &= !UI_DIFF_MON;
        }
        let target_h = if self.scene.model.ai {
            self.frame_update().sync_ai_panel(now)?;
            self.scene.model.height(now)
        } else {
            66.
        };
        let snap = self
            .frame_update()
            .presentation()
            .take_open_snapshot(notch_pose);
        self.scene.frame.motion = Motion::open(now, target_h, notch_pose, snap.is_some());
        self.scene.model.morph_snapshot = snap.map(|img| (img, now));
        self.scene
            .model
            .ai_glow
            .set((self.scene.model.ai, self.scene.model.reduced), now);
        self.scene.model.sync_esc_badge(now);
        Ok(())
    }

    pub(super) fn begin_open_session(&mut self, now: f64) {
        self.shell.visibility.begin_open();
        self.scene.model.focus = true;
        self.scene.model.blink_at = now;
        self.frame_update().presentation().sync_visual_settings();
        let dark_dur = if self.scene.model.reduced { 0. } else { 360. };
        let dark_to = if self.frame_update().is_liquid_glass() {
            1.
        } else {
            0.
        };
        self.scene
            .glass
            .readability
            .set_cubic_in_out(dark_to, now, dark_dur);
    }

    pub(super) fn open(&mut self) -> Result<()> {
        if !self.settings.enable_spotlight
            || self.shell.visibility.open && !self.shell.visibility.closing
        {
            return Ok(());
        }
        self.chat.ai_memory.cancel(self.shell.host.hwnd);
        self.sync_surface()?;
        self.shell.host.capture_previous_foreground();
        self.shell
            .host
            .configure(Some(!self.shell.host.composing()))?;
        crate::sounds::spotlight(self.settings);
        let now = super::elapsed_ms(self.epoch);
        let reversing = self.shell.visibility.closing;
        self.begin_open_session(now);
        if reversing {
            self.scene
                .frame
                .motion
                .reverse(now, self.scene.model.height(now));
            self.scene
                .model
                .ai_glow
                .set((self.scene.model.ai, self.scene.model.reduced), now);
        } else {
            self.start_query(now)?;
        }
        if let Err(error) = self.search_session().query().and_then(|()| self.draw()) {
            self.launch.cancel_search(&mut self.scene.model);
            self.park()?;
            return Err(error);
        }
        self.shell.host.show();
        self.shell.events.push_back(Event::Opened);
        Ok(())
    }

    pub(super) fn close(&mut self) -> Result<()> {
        self.hide(true)
    }

    pub(super) fn clear_hide_overlays(&mut self) {
        self.scene.model.pin_feedback = None;
        self.scene.model.prompt_reveal_at = None;
        self.scene.model.provider_menu = None;
        self.scene.model.context_menu = None;
        self.scene.model.closing_context = None;
        self.scene.model.closing_provider = None;
        self.scene.model.transcript_sel = None;
        self.scene.model.morph_snapshot = None;
        self.scene.glass.open_snapshot = None;
        self.launch.launching = None;
        self.launch.confirm = None;
        self.shell.editor = None;
        self.launch.dialog = false;
    }

    pub(super) fn hide(&mut self, remember: bool) -> Result<()> {
        if !self.shell.visibility.open || self.shell.visibility.closing {
            return Ok(());
        }
        crate::sounds::spotlight(self.settings);
        let now = super::elapsed_ms(self.epoch);
        if self.scene.model.ai {
            self.conversation().save_ai_before_hide(now)?;
        }
        self.launch.restore = (remember && !self.scene.model.ai)
            .then(|| (self.scene.model.search.query.clone(), now));
        self.shell.host.release_capture();
        self.scene.pointer.clear_active();
        self.scene.model.clear_interactions();
        self.clear_hide_overlays();
        self.shell.visibility.id = self.shell.visibility.id.wrapping_add(1);
        self.launch.cancel_search(&mut self.scene.model);
        self.scene.model.focus = false;
        self.shell.visibility.closing = true;
        self.animate_hide(now);
        self.draw()
    }

    fn animate_hide(&mut self, now: f64) {
        self.scene
            .model
            .ai_glow
            .set((false, self.scene.model.reduced), now);
        let dark_dur = if self.scene.model.reduced { 0. } else { 280. };
        self.scene
            .glass
            .readability
            .set_cubic_in_out(0., now, dark_dur);
        let notch_pose = (self.scene.pointer.flags & UI_DIFF_MON == 0)
            .then(|| self.scene.frame.pose())
            .flatten();
        let liquid = self.frame_update().is_liquid_glass();
        self.scene
            .frame
            .motion
            .close_with_ears(now, notch_pose, liquid);
    }
}
