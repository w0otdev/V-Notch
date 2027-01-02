#[path = "spotlight_chat_view.rs"]
mod chat_view;
#[cfg(test)]
#[path = "spotlight_frames.rs"]
mod frames;
#[path = "spotlight_motion.rs"]
mod motion;
pub(crate) use motion::{Glide, Scalar};
#[path = "spotlight_preferences.rs"]
mod preferences;
#[path = "spotlight_search.rs"]
mod search;
#[path = "spotlight_solid_icons.rs"]
mod solid_icons;
#[path = "spotlight_view.rs"]
mod view;
#[path = "spotlight_win32.rs"]
mod win32;
#[path = "spotlight_worker.rs"]
mod worker;

pub(crate) fn draw_solid_trash(
    surface: &mut crate::canvas::Canvas<'_>,
    center: (f64, f64),
    style: (f64, crate::canvas::Color),
) {
    solid_icons::draw(surface, solid_icons::SolidIcon::Trash, center, style);
}

#[path = "spotlight_ai.rs"]
mod ai;

#[path = "spotlight_chat.rs"]
mod chat;
#[path = "spotlight_frame.rs"]
mod frame;
#[path = "spotlight_glass.rs"]
mod glass;
#[path = "spotlight_input.rs"]
mod input;
#[path = "spotlight_keyboard.rs"]
mod keyboard;
#[path = "spotlight_launch.rs"]
mod launch;
#[path = "spotlight_pointer.rs"]
mod pointer;
#[path = "spotlight_render.rs"]
mod render;
#[path = "spotlight_session.rs"]
mod session;
#[cfg(test)]
#[path = "spotlight_tests.rs"]
mod tests;
#[path = "spotlight_transcript.rs"]
mod transcript;

use super::Surface;
use crate::Result;
use chat::{AI_MEMORY_TIMER, AiMemory};
use frame::SpotlightFrame;
use glass::GlassState;
use launch::LaunchState;
#[cfg(test)]
use motion::{Motion, Pose};
use pointer::PointerState;
use session::Session;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Instant;
use view::Model;
#[cfg(test)]
use view::View;
use vnotch_core::settings::NotchSettings;
#[cfg(test)]
use vnotch_core::spotlight::{SearchCompleteness, SpotlightResultKind as Kind};
use vnotch_core::spotlight::{SpotlightPreferencesState as Prefs, SpotlightSearchItem as Item};
use win32::{
    CAPTURE_LOST, COMPOSITION, DISMISS, GLASS_FRAME, HOTKEY, Host, INPUT, KEYS, LOST, SCALE, WAKE,
};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, MSG, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_TIMER,
};
use worker::Command;

pub enum Event {
    Opened,
    Closed,
    ReturnHandoff,
    Confirm {
        session: u64,
        title: String,
        message: String,
    },
}
#[derive(Clone, Copy)]
pub struct Notch {
    pub bounds: RECT,
    pub top: f64,
    pub bottom: f64,
}

pub struct Spotlight {
    settings: NotchSettings,
    committed_settings: NotchSettings,
    scene: SpotlightScene,
    epoch: Instant,
    launch: LaunchState,
    chat: ChatSession,
    shell: SpotlightWindow,
}

struct SpotlightScene {
    frame: SpotlightFrame,
    glass: GlassState,
    model: Model,
    pointer: PointerState,
}

struct SpotlightWindow {
    editor: Option<preferences::Dialog>,
    visibility: Session,
    events: VecDeque<Event>,
    host: Host,
}

struct ChatSession {
    ai_memory: AiMemory,
    ai: ai::Chat,
}

struct WindowSession<'a> {
    shell: &'a mut SpotlightWindow,
    launch: &'a mut LaunchState,
    settings: &'a NotchSettings,
    epoch: Instant,
    scene: &'a mut SpotlightScene,
    chat: &'a mut ChatSession,
}
struct FrameUpdate<'a> {
    shell: &'a SpotlightWindow,
    settings: &'a NotchSettings,
    scene: &'a mut SpotlightScene,
    chat: &'a mut ChatSession,
}
struct Conversation<'a> {
    shell: &'a mut SpotlightWindow,
    launch: &'a mut LaunchState,
    settings: &'a NotchSettings,
    epoch: Instant,
    model: &'a mut Model,
    frame: &'a mut SpotlightFrame,
    pointer: &'a mut PointerState,
    chat: &'a mut ChatSession,
}
struct SearchSession<'a> {
    shell: &'a mut SpotlightWindow,
    launch: &'a mut LaunchState,
    settings: &'a NotchSettings,
    epoch: Instant,
    model: &'a mut Model,
    frame: &'a mut SpotlightFrame,
    ai: &'a mut ai::Chat,
}
#[derive(Clone, Copy)]
enum InputCommand {
    Escape,
    Activate(search::Action),
}
struct SpotlightKeys<'a> {
    input: Conversation<'a>,
    command: Option<InputCommand>,
}
struct SpotlightMouse<'a> {
    input: Conversation<'a>,
    command: Option<InputCommand>,
}
struct SearchReplies<'a> {
    search: SearchSession<'a>,
    close: bool,
}
impl Spotlight {
    fn session(&mut self) -> WindowSession<'_> {
        WindowSession {
            shell: &mut self.shell,
            launch: &mut self.launch,
            settings: &self.settings,
            epoch: self.epoch,
            scene: &mut self.scene,
            chat: &mut self.chat,
        }
    }
}
impl WindowSession<'_> {
    fn frame_update(&mut self) -> FrameUpdate<'_> {
        FrameUpdate {
            shell: self.shell,
            settings: self.settings,
            scene: self.scene,
            chat: self.chat,
        }
    }
    fn conversation(&mut self) -> Conversation<'_> {
        Conversation {
            shell: self.shell,
            launch: self.launch,
            settings: self.settings,
            epoch: self.epoch,
            model: &mut self.scene.model,
            frame: &mut self.scene.frame,
            pointer: &mut self.scene.pointer,
            chat: self.chat,
        }
    }
    fn keyboard(&mut self) -> SpotlightKeys<'_> {
        SpotlightKeys {
            input: self.conversation(),
            command: None,
        }
    }
    fn mouse_input(&mut self) -> SpotlightMouse<'_> {
        SpotlightMouse {
            input: self.conversation(),
            command: None,
        }
    }
    fn responses(&mut self) -> SearchReplies<'_> {
        SearchReplies {
            search: self.search_session(),
            close: false,
        }
    }
    fn search_session(&mut self) -> SearchSession<'_> {
        SearchSession {
            shell: self.shell,
            launch: self.launch,
            settings: self.settings,
            epoch: self.epoch,
            model: &mut self.scene.model,
            frame: &mut self.scene.frame,
            ai: &mut self.chat.ai,
        }
    }
}
impl Conversation<'_> {
    fn search_session(&mut self) -> SearchSession<'_> {
        SearchSession {
            shell: self.shell,
            launch: self.launch,
            settings: self.settings,
            epoch: self.epoch,
            model: self.model,
            frame: self.frame,
            ai: &mut self.chat.ai,
        }
    }
}
fn elapsed_ms(epoch: Instant) -> f64 {
    epoch.elapsed().as_secs_f64() * 1000.
}

struct PanelRender<'a> {
    liquid_glass: bool,
    frame: &'a mut SpotlightFrame,
    model: &'a mut Model,
    host: &'a Host,
    glass: &'a mut GlassState,
    visibility: &'a Session,
    settings: &'a NotchSettings,
    ai: &'a ai::Chat,
}

struct LaunchActions<'a> {
    launch: &'a mut LaunchState,
    host: &'a Host,
    settings: &'a NotchSettings,
    visibility: &'a Session,
    frame: &'a SpotlightFrame,
    events: &'a mut VecDeque<Event>,
}

struct PointerInput<'a> {
    model: &'a mut Model,
    host: &'a mut Host,
    pointer: &'a mut PointerState,
    frame: &'a mut SpotlightFrame,
    visibility: &'a Session,
    epoch: Instant,
}

struct KeyboardFocus<'a> {
    model: &'a mut Model,
    frame: &'a mut SpotlightFrame,
    host: &'a mut Host,
    ai: &'a ai::Chat,
    epoch: Instant,
}

impl Spotlight {
    fn initial(host: Host, profile: PathBuf, settings: &NotchSettings, reduced: bool) -> Self {
        let ai = ai::Chat::new(host.hwnd as isize, WAKE, profile.clone(), settings);
        let mut s = Self {
            settings: settings.clone(),
            committed_settings: settings.clone(),
            scene: SpotlightScene {
                frame: SpotlightFrame::new(),
                glass: GlassState::default(),
                model: Model {
                    reduced,
                    ..Default::default()
                },
                pointer: PointerState::default(),
            },
            epoch: Instant::now(),
            launch: LaunchState::new(profile),
            chat: ChatSession {
                ai_memory: AiMemory::default(),
                ai,
            },
            shell: SpotlightWindow {
                editor: None,
                visibility: Session::default(),
                events: VecDeque::new(),
                host,
            },
        };
        s.session()
            .frame_update()
            .presentation()
            .sync_visual_settings();
        s
    }

    pub fn new(
        owner: HWND,
        profile: PathBuf,
        settings: &NotchSettings,
        reduced: bool,
    ) -> Result<Self> {
        let mut host = Host::new(owner)?;
        super::apply_visibility(host.hwnd, settings.invisible_mode);
        host.configure(settings.enable_spotlight.then_some(false))?;
        let mut popup = Self::initial(host, profile, settings, reduced);
        popup.shell.visibility.shared_clock = !owner.is_null();
        Ok(popup)
    }
    fn now(&self) -> f64 {
        elapsed_ms(self.epoch)
    }
    pub fn hotkey_registered(&self) -> bool {
        self.shell.host.hotkey_registered()
    }
    pub fn next_event(&mut self) -> Option<Event> {
        self.shell.events.pop_front()
    }

    pub(super) fn apply_invisible(&mut self, enabled: bool) -> Result<()> {
        super::apply_visibility(self.shell.host.hwnd, enabled);
        if self.settings.invisible_mode != enabled {
            self.settings.invisible_mode = enabled;
            if self.scene.glass.worker.is_some() && self.shell.visibility.needs_glass_redraw() {
                let now = self.now();
                self.session().frame_update().presentation().render(now)?;
            }
        }
        Ok(())
    }

    pub(super) fn sync_interaction_sounds(&mut self, data: &NotchSettings) {
        self.settings.enable_interaction_sounds = data.enable_interaction_sounds;
        self.settings.interaction_sound_volume = data.interaction_sound_volume;
    }

    pub fn apply_settings(&mut self, settings: &NotchSettings, reduced: bool) -> Result<()> {
        self.apply_settings_with_commit(settings, reduced, true)
    }

    pub(super) fn set_reduced_motion(&mut self, reduced: bool) {
        if reduced && !self.scene.model.reduced && self.scene.model.liquid_glass() {
            let motion = &mut self.scene.frame.motion;
            motion.duration = 0.;
            motion.delay = 0.;
            motion.ears = motion::EarAnim::default();
            self.scene.glass.open_snapshot = None;
            let shade = &mut self.scene.glass.readability;
            shade.snap(shade.target());
        }
        self.scene.model.reduced = reduced;
    }

    #[allow(
        clippy::fn_params_excessive_bools,
        reason = "Distinct reduced-motion and commit flags matching settings coordinator hook"
    )]
    pub(super) fn apply_settings_with_commit(
        &mut self,
        settings: &NotchSettings,
        reduced: bool,
        committed: bool,
    ) -> Result<()> {
        if committed {
            self.commit_chat_settings(settings)?;
        }
        self.scene.frame.animation_fps = super::frame_clock::dialog_fps(settings, None);
        self.settings = settings.clone();
        self.set_reduced_motion(reduced);
        super::apply_visibility(self.shell.host.hwnd, settings.invisible_mode);
        self.session()
            .frame_update()
            .presentation()
            .sync_visual_settings();
        if !settings.enable_spotlight {
            self.close()?;
        }
        let capture_escape =
            self.shell.visibility.open && !self.launch.dialog && !self.shell.host.composing();
        self.shell
            .host
            .configure(settings.enable_spotlight.then_some(capture_escape))?;
        if let Some(worker) = &self.launch.worker {
            worker.send(Command::History(settings.enable_spotlight_history))?;
        }
        if let Some(surface) = &mut self.scene.frame.surface {
            surface.renderer.set_accent(&settings.accent_color);
            surface.renderer.loc.set_language(&settings.language);
        }
        if self.shell.visibility.open && !self.shell.visibility.closing {
            self.session().conversation().chat_actions().restore_draft();
            self.session().search_session().query()?;
            self.session().draw()?;
        }
        Ok(())
    }

    fn commit_chat_settings(&mut self, settings: &NotchSettings) -> Result<()> {
        self.session()
            .conversation()
            .keyboard_focus()
            .close_providers();
        if self.chat.ai.configure(&self.committed_settings, settings)? {
            self.session().conversation().reset_ai_chat();
        }
        self.committed_settings = settings.clone();
        Ok(())
    }

    pub fn handle_message(&mut self, msg: &MSG) -> Result<bool> {
        self.session().handle_message(msg)
    }

    pub fn shutdown(mut self) -> Result<()> {
        self.chat.ai_memory.cancel(self.shell.host.hwnd);
        self.scene.glass.worker.take();
        self.launch.worker.take();
        self.chat.ai.shutdown()
    }
}

impl FrameUpdate<'_> {
    fn presentation(&mut self) -> PanelRender<'_> {
        PanelRender {
            liquid_glass: self.is_liquid_glass(),
            frame: &mut self.scene.frame,
            model: &mut self.scene.model,
            host: &self.shell.host,
            glass: &mut self.scene.glass,
            visibility: &self.shell.visibility,
            settings: self.settings,
            ai: &self.chat.ai,
        }
    }
}

impl SearchSession<'_> {
    fn launcher(&mut self) -> LaunchActions<'_> {
        LaunchActions {
            launch: self.launch,
            host: &self.shell.host,
            settings: self.settings,
            visibility: &self.shell.visibility,
            frame: self.frame,
            events: &mut self.shell.events,
        }
    }
}

impl SpotlightMouse<'_> {
    fn pointer_input(&mut self) -> PointerInput<'_> {
        PointerInput {
            model: self.input.model,
            host: &mut self.input.shell.host,
            pointer: self.input.pointer,
            frame: self.input.frame,
            visibility: &self.input.shell.visibility,
            epoch: self.input.epoch,
        }
    }
}

impl Conversation<'_> {
    fn keyboard_focus(&mut self) -> KeyboardFocus<'_> {
        KeyboardFocus {
            model: self.model,
            frame: self.frame,
            host: &mut self.shell.host,
            ai: &self.chat.ai,
            epoch: self.epoch,
        }
    }
}

impl WindowSession<'_> {
    fn apply_command(&mut self, command: Option<InputCommand>) -> Result<()> {
        match command {
            Some(InputCommand::Escape) => self.escape(),
            Some(InputCommand::Activate(action)) => {
                let mut replies = self.responses();
                replies.activate(action)?;
                if replies.close {
                    self.close()?;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }
    fn editor_input(&mut self, msg: &MSG) -> Result<Option<bool>> {
        match msg.message {
            CAPTURE_LOST => {
                self.mouse_input().pointer_input().capture_lost();
                return Ok(Some(true));
            }
            super::WM_MOUSELEAVE => self.scene.model.fade_hover(elapsed_ms(self.epoch)),
            COMPOSITION => self.search_session().composition()?,
            INPUT | WM_KEYUP | WM_KEYDOWN if self.shell.host.composing() => return Ok(Some(false)),
            WM_KEYDOWN => {
                let handled = self.editor_keydown(msg)?;
                if !handled {
                    return Ok(Some(false));
                }
            }
            INPUT | WM_KEYUP => {
                let (query, selection) = self.shell.host.read();
                if self.scene.model.search.query != query {
                    self.search_session().query()?;
                } else if self.scene.model.selection == selection {
                    return Ok(Some(msg.message == INPUT));
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_RBUTTONUP | WM_MOUSEMOVE
            | WM_MOUSEWHEEL => {
                let mut mouse = self.mouse_input();
                let redraw = mouse.mouse(msg)?;
                let command = mouse.command;
                self.apply_command(command)?;
                if !redraw {
                    return Ok(Some(true));
                }
            }
            _ => return Ok(Some(false)),
        }
        Ok(None)
    }

    fn editor_keydown(&mut self, msg: &MSG) -> Result<bool> {
        if self.shell.host.read().0 != self.scene.model.search.query {
            self.search_session().query()?;
        }
        let mut keys = self.keyboard();
        let handled = keys.key(u16::try_from(msg.wParam)?, msg.lParam & (1 << 30) != 0)?;
        let command = keys.command;
        self.apply_command(command)?;
        Ok(handled)
    }

    fn dispatch(&mut self, msg: &MSG) -> Result<Option<bool>> {
        match self.shell.route(msg, self.launch.dialog) {
            WindowMessage::Toggle => {
                self.toggle()?;
                return Ok(Some(true));
            }
            WindowMessage::Keys => self.keys()?,
            WindowMessage::Replies => self.replies()?,
            WindowMessage::Glass => {
                if self.shell.visibility.needs_glass_redraw()
                    && self.scene.glass.receive(self.scene.frame.surface.as_mut())
                {
                    let now = elapsed_ms(self.epoch);
                    self.frame_update().presentation().refresh_glass(now)?;
                }
                return Ok(Some(true));
            }
            WindowMessage::ReleaseMemory => {
                self.chat.ai_memory.release_hidden(
                    self.shell.host.hwnd,
                    self.shell.visibility.open,
                    (&mut self.chat.ai, &mut self.scene.model),
                );
                return Ok(Some(true));
            }
            WindowMessage::Ignore => return Ok(Some(false)),
            WindowMessage::Refresh => {}
            WindowMessage::Scale => self.sync_surface()?,
            WindowMessage::Close => {
                self.close()?;
                return Ok(Some(true));
            }
            WindowMessage::Input => return self.editor_input(msg),
        }
        Ok(None)
    }

    fn handle_message(&mut self, msg: &MSG) -> Result<bool> {
        let now = elapsed_ms(self.epoch);
        if let (Some(editor), Some(surface)) = (&mut self.shell.editor, &self.scene.frame.surface)
            && editor.owns(msg.hwnd)
        {
            match editor.handle(msg, &surface.renderer.loc, now)? {
                preferences::Outcome::Dispatch => return Ok(false),
                preferences::Outcome::Handled => return Ok(true),
                preferences::Outcome::Done(change) => self.search_session().preferences(change)?,
            }
            return Ok(true);
        }
        if msg.hwnd != self.shell.host.hwnd && msg.hwnd != self.shell.host.edit {
            return Ok(false);
        }
        if let Some(handled) = self.dispatch(msg)? {
            return Ok(handled);
        }
        if self.shell.visibility.open && !self.shell.visibility.closing && msg.message != WM_TIMER {
            let selection = self.shell.host.selection();
            if self.scene.model.selection != selection {
                self.scene.model.blink_at = now;
                self.scene.model.selection = selection;
            }
        }
        self.draw()?;
        Ok(true)
    }
}

enum WindowMessage {
    Toggle,
    Keys,
    Replies,
    Glass,
    ReleaseMemory,
    Ignore,
    Refresh,
    Scale,
    Close,
    Input,
}

impl SpotlightWindow {
    fn route(&self, msg: &MSG, dialog: bool) -> WindowMessage {
        match msg.message {
            WM_HOTKEY if msg.wParam == HOTKEY as usize => WindowMessage::Toggle,
            KEYS => WindowMessage::Keys,
            WAKE => WindowMessage::Replies,
            GLASS_FRAME => WindowMessage::Glass,
            WM_TIMER if msg.wParam == AI_MEMORY_TIMER => WindowMessage::ReleaseMemory,
            _ if !self.visibility.open => WindowMessage::Ignore,
            WM_TIMER if msg.wParam == 1 => WindowMessage::Refresh,
            SCALE => WindowMessage::Scale,
            DISMISS => WindowMessage::Close,
            // SAFETY: Deactivation is deferred. A new activation can supersede it.
            LOST if !dialog && unsafe { GetForegroundWindow() } != self.host.hwnd => {
                WindowMessage::Close
            }
            LOST => WindowMessage::Refresh,
            _ if self.visibility.closing || dialog => WindowMessage::Ignore,
            _ => WindowMessage::Input,
        }
    }
}
