use super::PopupRender;
use super::TranslationOutput;
use super::input::PopupTrack;
use super::{IDLE_TIMER, Translation};
use crate::Result;
use crate::translation_models::backend::{Answer, Backend, Unload, Update};
use crate::translation_models::view::Panel;
use std::time::Instant;
use vnotch_core::i18n::LocaleService;
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

const IDLE_CHECK_MS: u32 = 30_000;

#[derive(Default)]
pub(super) struct IdleRelease {
    pub(super) armed: bool,
    pub(super) used: bool,
}

impl IdleRelease {
    fn arm(&mut self, hwnd: HWND, data: &NotchSettings) {
        if !data.enable_live_translation
            || data.translation_model_idle_minutes <= 0
            || !self.used
            || self.armed
        {
            return;
        }
        // SAFETY: IDLE_TIMER is private to this owned popup HWND.
        if unsafe { SetTimer(hwnd, IDLE_TIMER, IDLE_CHECK_MS, None) } != 0 {
            self.armed = true;
        }
    }

    pub(super) fn stop(&mut self, hwnd: HWND) {
        if self.armed {
            // SAFETY: IDLE_TIMER belongs to this owned popup HWND.
            unsafe { KillTimer(hwnd, IDLE_TIMER) };
            self.armed = false;
        }
    }
}

pub(super) struct RequestState {
    pub(super) backend: Backend,
    pub(super) idle: IdleRelease,
    stage: &'static str,
    runtime_percent: Option<u8>,
    pub(super) loading_started: Option<Instant>,
    pub(super) active: Option<u64>,
    pub(super) started: Instant,
    pub(super) summary: Option<Answer>,
}

impl RequestState {
    pub(super) fn new(backend: Backend, now: Instant) -> Self {
        Self {
            backend,
            idle: IdleRelease::default(),
            stage: "translation.waitingElapsed",
            runtime_percent: None,
            loading_started: None,
            active: None,
            started: now,
            summary: None,
        }
    }

    pub(super) fn update_timeout(
        &mut self,
        timeout: i32,
        panel: &mut Panel,
        locale: &LocaleService,
    ) -> bool {
        let mut changed = false;
        if self.active.is_some() {
            let seconds = self.started.elapsed().as_secs();
            if seconds >= u64::from(timeout.max(1).unsigned_abs()) {
                self.active = None;
                self.backend.cancel();
                panel.status(locale, "translation.timedOut");
                changed = true;
            } else if seconds > 0 || self.runtime_percent.is_some() {
                let status = if let Some(percent) = self.runtime_percent {
                    let label = locale
                        .get("update.downloadingPercent")
                        .replace("{0}", &percent.to_string());
                    format!("LLamaSharp · {label}")
                } else {
                    locale.get(self.stage).replace("{0}", &seconds.to_string())
                };
                changed |= panel.status != status;
                panel.status = status;
                panel.status_key = None;
            }
        }
        changed
    }

    fn begin_loading(
        &mut self,
        (panel, track): (&mut Panel, &mut PopupTrack),
        locale: &LocaleService,
        summary: bool,
    ) {
        panel.scroll = 0.;
        track.scroll_grab = None;
        panel.activity.summarizing = summary;
        let key = if summary {
            "translation.summaryWorking"
        } else {
            "translation.working"
        };
        panel.status(locale, key);
        self.stage = "translation.waitingElapsed";
        self.runtime_percent = None;
        let now = Instant::now();
        self.started = now;
        self.loading_started = Some(now);
        panel.loading_time = 0.;
    }

    fn submit(
        &mut self,
        data: &NotchSettings,
        (panel, track): (&mut Panel, &mut PopupTrack),
        (locale, summary): (&LocaleService, bool),
    ) -> Result<bool> {
        let mut input = panel.input.clone();
        if summary {
            let source = self.summary_input(panel, data);
            if source.text.trim().is_empty() {
                panel.status(locale, "translation.summaryNoSelection");
                return Ok(false);
            }
            input.summary = Some(source);
        } else {
            self.summary = None;
        }
        self.begin_loading((panel, track), locale, summary);
        self.active = Some(self.backend.submit(data, input)?);
        Ok(true)
    }

    pub(super) fn cancel(&mut self) {
        self.backend.cancel();
        self.active = None;
    }

    fn next_event(&mut self) -> Option<Update> {
        while let Ok((id, event)) = self.backend.events.try_recv() {
            if self.active != Some(id) {
                continue;
            }
            if matches!(&event, Update::Done(_) | Update::Error(_)) {
                self.active = None;
            }
            return Some(event);
        }
        None
    }

    pub(super) fn summary_input(&mut self, panel: &Panel, data: &NotchSettings) -> Answer {
        let candidate = self.summary.clone().or_else(|| {
            panel
                .answer
                .clone()
                .filter(|answer| answer.conversion.is_none())
        });
        let mut source = match candidate {
            Some(answer) if !answer.truncated => answer,
            other => {
                let target = other
                    .as_ref()
                    .map_or(data.translation_target_language.as_str(), |answer| {
                        answer.target.as_str()
                    });
                Answer::new(
                    panel.input.text.clone(),
                    &data.translation_source_language,
                    target,
                )
            }
        };
        source.truncated |= panel.input.truncated;
        self.summary = Some(source.clone());
        source
    }
}

impl Translation {
    pub(in super::super) fn unload_model(&mut self) -> Unload {
        self.output.request_state.active = None;
        self.output.request_state.idle.used = false;
        self.output.request_state.idle.stop(self.popup.hwnd);
        self.output.request_state.backend.request_unload()
    }

    pub fn prepare_model(&mut self, ensure_vulkan: bool) -> Result<()> {
        if self.output.request_state.active.is_none() {
            self.output
                .request_state
                .backend
                .prepare(&self.output.data, ensure_vulkan)?;
            self.output.request_state.idle.used = true;
            self.output
                .request_state
                .idle
                .arm(self.popup.hwnd, &self.output.data);
        }
        Ok(())
    }
}

impl TranslationOutput {
    pub(super) fn request(
        &mut self,
        hwnd: HWND,
        track: &mut PopupTrack,
        summary: bool,
    ) -> Result<()> {
        if !self.request_state.submit(
            &self.data,
            (&mut self.panel, track),
            (&self.locale, summary),
        )? {
            return Ok(());
        }
        self.request_state.idle.used = true;
        self.request_state.idle.arm(hwnd, &self.data);
        Ok(())
    }

    pub(super) fn preview(&mut self, text: String, now: Instant) {
        self.request_state.stage = "translation.workingElapsed";
        self.request_state.runtime_percent = None;
        if self.panel.streaming_size.is_none() {
            let long = self.panel.activity.summarizing
                || text.encode_utf16().count() >= 400
                || text.matches('\n').count() >= 5
                || self.panel.input.text.encode_utf16().count() >= 320
                || self.panel.input.text.matches('\n').count() >= 4;
            self.panel.streaming_size = Some(if long { 15. } else { 19. });
        }
        let text = self.formatted(text, true);
        self.motion.reveal_text(&mut self.panel, text, now);
    }

    pub(super) fn updates(&mut self, now: Instant) -> bool {
        let mut changed = false;
        while let Some(event) = self.request_state.next_event() {
            match event {
                Update::Ready => {}
                Update::Stage(key) => {
                    self.request_state.stage = key;
                    self.request_state.runtime_percent = None;
                }
                Update::RuntimeProgress(percent) => {
                    self.request_state.runtime_percent = Some(percent)
                }
                Update::Currencies(a, b) => {
                    self.panel.input.currencies = Some((a, b));
                    changed = true;
                }
                Update::Preview(text) => {
                    self.preview(text, now);
                    changed = true;
                }
                Update::Error(key) => {
                    self.panel.status(&self.locale, &key);
                    changed = true;
                }
                Update::Done(answer) => {
                    self.finish(*answer, now);
                    changed = true;
                }
            }
        }
        changed
    }

    pub(super) fn update_timeout(&mut self) -> bool {
        self.request_state.update_timeout(
            self.data.translation_timeout_seconds,
            &mut self.panel,
            &self.locale,
        )
    }

    pub(super) fn cancel_request(&mut self) {
        self.request_state.cancel();
        self.panel.status(&self.locale, "translation.cancelled");
    }
}

impl PopupRender<'_> {
    pub(super) fn tick_idle(&mut self) {
        if self.output.request_state.backend.take_idle_released()
            || !self.output.data.enable_live_translation
            || self.output.data.translation_model_idle_minutes <= 0
        {
            self.output.request_state.idle.used = false;
            self.output.request_state.idle.stop(self.popup.hwnd);
            return;
        }
        let animating = self.output.motion.exit.is_some()
            || self.popup.view.is_some()
                && (!self.output.motion.pose(self.popup.reduced).is_resting()
                    || self.popup.frame.placement.is_some());
        if !animating && self.output.request_state.active.is_none() {
            self.output.request_state.backend.release_idle();
        }
    }
}
