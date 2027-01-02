#[path = "translation_actions.rs"]
mod actions;
#[path = "translation_frame.rs"]
mod frame;
#[path = "translation_input.rs"]
mod input;
#[path = "translation_keyboard.rs"]
mod keyboard;
#[path = "translation_motion.rs"]
mod motion;
#[path = "translation_output.rs"]
mod output;
#[path = "translation_pointer.rs"]
mod pointer;
#[path = "translation_popup.rs"]
mod popup;
#[path = "translation_render.rs"]
mod render;
#[path = "translation_requests.rs"]
mod requests;
#[path = "translation_selection.rs"]
mod selection;
#[cfg(test)]
#[path = "translation_tests.rs"]
mod tests;
#[path = "translation_win32.rs"]
mod win32;

use crate::Result;
use crate::translation_models::backend::{Backend, options};
use crate::translation_models::view::{Panel, View};
use frame::PopupFrame;
use input::PopupTrack;
use motion::PopupMotion;
use render::PopupTimers;
use requests::RequestState;
use selection::SelectionState;
use std::time::Instant;
use vnotch_core::i18n::LocaleService;
use vnotch_core::settings::NotchSettings;
use vnotch_rust::events::WM_VNOTCH_WAKE;
use win32::create;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, MSG, WM_APP, WM_TIMER};

pub enum Effect {
    Handled,
    SaveLanguages(String, String),
    ManageModels,
}

const DISMISS: u32 = WM_APP + 1;
const DISPLAY_CHANGED: u32 = WM_APP + 2;
const CAPTURE_LOST: u32 = WM_APP + 3;
const FOCUS_LOST: u32 = WM_APP + 4;
const ANIM_TIMER: usize = 1;
const CARET_TIMER: usize = 2;
const IDLE_TIMER: usize = 3;

pub struct Translation {
    selection: SelectionState,
    output: TranslationOutput,
    popup: PopupWindow,
}

type Replacement = Option<crossbeam_channel::Receiver<bool>>;

struct PopupWindow {
    hwnd: HWND,
    view: Option<View>,
    frame: PopupFrame,
    timers: PopupTimers,
    track: PopupTrack,
    reduced: bool,
    replacing: Replacement,
}

struct PopupRender<'a> {
    popup: &'a mut PopupWindow,
    output: &'a mut TranslationOutput,
}

struct PopupSession<'a> {
    popup: &'a mut PopupWindow,
    output: &'a mut TranslationOutput,
    selection: &'a mut SelectionState,
}

struct PopupDispatch<'a> {
    popup: &'a mut PopupWindow,
    output: &'a mut TranslationOutput,
}

#[derive(Clone, Copy)]
enum InputAction {
    Handled,
    Activate(crate::translation_models::view::Hit),
    Dismiss,
}

impl PopupSession<'_> {
    fn renderer(&mut self) -> PopupRender<'_> {
        PopupRender {
            popup: self.popup,
            output: self.output,
        }
    }
}

impl Drop for Translation {
    fn drop(&mut self) {
        self.output.request_state.idle.stop(self.popup.hwnd);
        self.output.request_state.backend.cancel();
        self.selection.watch = None;
        // SAFETY: The owning UI thread tears down its popup while its window state is still live.
        unsafe {
            DestroyWindow(self.popup.hwnd);
        }
    }
}

struct TranslationOutput {
    data: NotchSettings,
    locale: LocaleService,
    panel: Panel,
    request_state: RequestState,
    motion: PopupMotion,
}

struct PopupInput<'a> {
    frame: &'a mut PopupFrame,
    view: &'a mut Option<View>,
    track: &'a mut PopupTrack,
    panel: &'a mut Panel,
    timers: &'a mut PopupTimers,
    hwnd: HWND,
    motion: &'a PopupMotion,
}

struct LanguageMenu<'a> {
    output: &'a mut TranslationOutput,
    frame: &'a PopupFrame,
    track: &'a mut PopupTrack,
    reduced: bool,
    hwnd: HWND,
}

impl Translation {
    fn renderer(&mut self) -> PopupRender<'_> {
        PopupRender {
            popup: &mut self.popup,
            output: &mut self.output,
        }
    }
    fn input(&mut self) -> PopupDispatch<'_> {
        PopupDispatch {
            popup: &mut self.popup,
            output: &mut self.output,
        }
    }
    fn session(&mut self) -> PopupSession<'_> {
        PopupSession {
            popup: &mut self.popup,
            output: &mut self.output,
            selection: &mut self.selection,
        }
    }

    pub fn new(owner: HWND, data: &NotchSettings, reduced: bool) -> Result<Self> {
        let backend = Backend::new(crate::settings::profile_path()?)?;
        let hwnd = create(owner)?;
        super::apply_visibility(hwnd, data.invisible_mode);
        let mut host = Self::empty(hwnd, backend, data, reduced);
        host.apply_settings(data, reduced)?;
        Ok(host)
    }

    pub(super) fn apply_invisible(&self, enabled: bool) {
        super::apply_visibility(self.popup.hwnd, enabled);
    }

    pub(super) fn sync_interaction_sounds(&mut self, data: &NotchSettings) {
        self.output.data.enable_interaction_sounds = data.enable_interaction_sounds;
        self.output.data.interaction_sound_volume = data.interaction_sound_volume;
    }

    pub(super) fn set_reduced_motion(&mut self, reduced: bool) {
        self.popup.reduced = reduced;
        self.output.motion.expand_morph = self.output.motion.expand_morph.filter(|_| !reduced);
    }

    fn empty(hwnd: HWND, backend: Backend, data: &NotchSettings, reduced: bool) -> Self {
        let now = Instant::now();
        Self {
            popup: PopupWindow {
                hwnd,
                view: None,
                frame: PopupFrame::new(),
                timers: PopupTimers::default(),
                track: PopupTrack::default(),
                reduced,
                replacing: None,
            },
            output: TranslationOutput {
                data: data.clone(),
                locale: LocaleService::new(&[]),
                panel: Panel::default(),
                request_state: RequestState::new(backend, now),
                motion: PopupMotion::new(now),
            },
            selection: SelectionState::default(),
        }
    }

    pub fn apply_settings(&mut self, data: &NotchSettings, reduced: bool) -> Result<()> {
        let language = self.output.data.translation_source_language
            != data.translation_source_language
            || self.output.data.translation_target_language != data.translation_target_language;
        let format_changed =
            self.output.data.format_translation_text != data.format_translation_text;
        let close = self.output.should_close(data);
        let ui_language_changed = self.output.data.language != data.language;
        let invisible_changed = self.output.data.invisible_mode != data.invisible_mode;
        self.output.data = data.clone();
        self.set_reduced_motion(reduced);
        self.output.locale.set_language(&data.language);
        if invisible_changed {
            self.apply_invisible(data.invisible_mode);
        }
        if ui_language_changed {
            self.output.relocalize();
        }
        if close {
            self.dismiss()?;
            self.unload_model();
        }
        self.selection.sync_watch(self.popup.hwnd, data)?;
        if !close && self.popup.view.is_some() {
            if language && !self.output.panel.is_compact() {
                self.output
                    .request(self.popup.hwnd, &mut self.popup.track, false)?;
            } else if format_changed {
                self.output.reformat_output();
            }
            self.renderer().paint(true)?;
        }
        Ok(())
    }
    pub fn model_changed(&mut self) -> Result<()> {
        self.unload_model();
        self.dismiss()
    }

    pub fn event(&mut self, msg: &MSG) -> Result<Option<Effect>> {
        match self.popup.route(msg, self.output.motion.exit.is_some()) {
            PopupMessage::Ignore => return Ok(None),
            PopupMessage::Watch => self.session().on_watch()?,
            PopupMessage::Animate => self.session().tick()?,
            PopupMessage::Caret => self.renderer().tick_caret()?,
            PopupMessage::Idle => self.renderer().tick_idle(),
            PopupMessage::Input => return self.input_event(msg),
        }
        Ok(Some(Effect::Handled))
    }
}

impl TranslationOutput {
    fn should_close(&self, data: &NotchSettings) -> bool {
        options(&self.data) != options(data)
            || self.data.translation_model_id != data.translation_model_id
            || self.data.enable_live_translation != data.enable_live_translation
            || self.data.auto_live_translation != data.auto_live_translation
            || self.data.translation_ignore_fullscreen != data.translation_ignore_fullscreen
            || self.data.translation_excluded_apps != data.translation_excluded_apps
            || self.data.enable_local_only_mode != data.enable_local_only_mode
            || self.data.enable_currency_conversion != data.enable_currency_conversion
            || self.data.translation_target_currency != data.translation_target_currency
    }
}

impl PopupRender<'_> {
    pub(super) fn controls(&mut self) -> PopupInput<'_> {
        PopupInput {
            frame: &mut self.popup.frame,
            view: &mut self.popup.view,
            track: &mut self.popup.track,
            panel: &mut self.output.panel,
            timers: &mut self.popup.timers,
            hwnd: self.popup.hwnd,
            motion: &self.output.motion,
        }
    }

    pub(super) fn languages(&mut self) -> LanguageMenu<'_> {
        LanguageMenu {
            output: self.output,
            frame: &self.popup.frame,
            track: &mut self.popup.track,
            reduced: self.popup.reduced,
            hwnd: self.popup.hwnd,
        }
    }
}

enum PopupMessage {
    Ignore,
    Watch,
    Animate,
    Caret,
    Idle,
    Input,
}

impl PopupWindow {
    fn route(&self, msg: &MSG, exiting: bool) -> PopupMessage {
        if msg.hwnd != self.hwnd {
            return PopupMessage::Ignore;
        }
        match (msg.message, msg.wParam) {
            (WM_VNOTCH_WAKE, _) => PopupMessage::Watch,
            (WM_TIMER, ANIM_TIMER) => PopupMessage::Animate,
            (WM_TIMER, CARET_TIMER) => PopupMessage::Caret,
            (WM_TIMER, IDLE_TIMER) => PopupMessage::Idle,
            _ if self.view.is_none() || exiting => PopupMessage::Ignore,
            _ => PopupMessage::Input,
        }
    }
}
impl PopupDispatch<'_> {
    fn renderer(&mut self) -> PopupRender<'_> {
        PopupRender {
            popup: self.popup,
            output: self.output,
        }
    }
}
