//! Include under window.rs to share its layered Surface and Win32 message loop.
#[path = "spotlight_chat_view.rs"]
mod chat_view;
#[cfg(test)]
#[path = "spotlight_frames.rs"]
mod frames;
#[path = "spotlight_motion.rs"]
mod motion;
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

use super::{Surface, tray_win32};
use crate::canvas::{layout_count, pixel_bound};
use crate::{Result, clock::Clip};
use motion::{Motion, Phase, Pose, Scalar};
use search::Action;
use std::{
    cell::Cell,
    collections::VecDeque,
    path::{Path, PathBuf},
    time::Instant,
};
use view::{ContextAction, ContextItem, ContextMenu, Model, View};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::{
    settings::NotchSettings,
    spotlight::{
        SearchCompleteness, SpotlightPreferencesState as Prefs, SpotlightResultKind as Kind,
        SpotlightSearchItem as Item,
    },
};
use vnotch_rust::events::ShellEvent;
use win32::{
    CAPTURE_LOST, COMPOSITION, CursorKind, DISMISS, GLASS_FRAME, HOTKEY, Host, INPUT, KEYS, LOST,
    SCALE, WAKE, monitor,
};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    UI::{
        Input::KeyboardAndMouse::{
            GetKeyState, SetCapture, SetFocus, VK_1, VK_9, VK_A, VK_APPS, VK_BACK, VK_C,
            VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT,
            VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
        },
        WindowsAndMessaging::{
            GetForegroundWindow, GetSystemMetrics, KillTimer, MSG, SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SetTimer,
            ShowWindow, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_TIMER,
        },
    },
};
use worker::{Command, Reply, Worker};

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
/// Physical screen coordinates of the host notch, with DIP corner radii.
#[derive(Clone, Copy)]
pub struct Notch {
    pub bounds: RECT,
    pub top: f64,
    pub bottom: f64,
}
#[derive(Default)]
struct Session {
    id: u64,
    open: bool,
    closing: bool,
    handoff: Option<f64>,
}
#[derive(Default)]
struct AiMemory {
    released: bool,
    timer: bool,
    scroll: Option<usize>,
}
const AI_MEMORY_TIMER: usize = 2;
const AI_MEMORY_MS: u32 = 30_000;
const UI_DIFF_MON: u8 = 1;
const UI_TRANSCRIPT_DRAG: u8 = 2;

#[derive(Default)]
struct PointerState {
    drag: Option<usize>,
    pressed_row: Option<usize>,
    pressed_menu_row: Option<usize>,
    scroll_drag: Option<(u8, f64)>,
    wheel_remainder: i32,
    click_streak: (f64, i32, i32, u8),
    flags: u8,
}

impl PointerState {
    fn clear_active(&mut self) {
        self.drag = None;
        self.pressed_row = None;
        self.pressed_menu_row = None;
        self.scroll_drag = None;
        self.wheel_remainder = 0;
        self.flags &= !UI_TRANSCRIPT_DRAG;
    }
}

#[derive(Default)]
struct GlassState {
    worker: Option<crate::glass::worker::Worker>,
    readability: Scalar,
    open_snapshot: Option<image::RgbaImage>,
}

#[derive(Default)]
struct LaunchState {
    launching: Option<String>,
    confirm: Option<(Item, String)>,
    dialog: bool,
    prefs_loaded: bool,
    restore: Option<(String, f64)>,
    history_clears: VecDeque<bool>,
    clearing_history: bool,
}

#[derive(PartialEq)]
struct HoverSnapshot {
    hover: Option<usize>,
    header_target: u64,
    menu_back_target: u64,
    result_hover: (u64, u64),
    menu_hover: (u64, u64),
    index: usize,
    context_focus: Option<usize>,
    provider_focus: Option<vnotch_core::spotlight::AiProvider>,
    chat_scroll: usize,
    search_scroll: u64,
    transcript_sel: Option<(usize, usize, usize, usize)>,
}

pub struct Spotlight {
    editor: Option<preferences::Dialog>,
    settings: NotchSettings,
    committed_settings: NotchSettings,
    profile: PathBuf,
    surface: Option<Surface<View>>,
    worker: Option<Worker>,
    glass: GlassState,
    model: Model,
    prefs: Prefs,
    epoch: Instant,
    origin: POINT,
    dpi: u32,
    animation_fps: u32,
    armed_timer_ms: Cell<Option<u32>>,
    notch: Option<Notch>,
    visibility: Session,
    launch: LaunchState,
    motion: Motion,
    events: VecDeque<Event>,
    pointer: PointerState,
    shake: f64,
    expires: f64,
    ai_memory: AiMemory,
    ai: ai::Chat,
    // Detach queues and release owned dialogs before destroying the wake target.
    host: Host,
}
impl Spotlight {
    fn initial(host: Host, profile: PathBuf, settings: &NotchSettings, reduced: bool) -> Self {
        let ai = ai::Chat::new(host.hwnd as isize, WAKE, profile.clone(), settings);
        let mut s = Self {
            editor: None,
            host,
            settings: settings.clone(),
            committed_settings: settings.clone(),
            profile,
            surface: None,
            worker: None,
            glass: GlassState::default(),
            model: Model {
                reduced,
                ..Default::default()
            },
            prefs: Prefs::default(),
            epoch: Instant::now(),
            origin: POINT::default(),
            dpi: 96,
            animation_fps: 60,
            armed_timer_ms: Cell::new(None),
            notch: None,
            visibility: Session::default(),
            launch: LaunchState::default(),
            motion: Motion::default(),
            events: VecDeque::new(),
            pointer: PointerState::default(),
            shake: -1000.,
            expires: 0.,
            ai_memory: AiMemory::default(),
            ai,
        };
        s.sync_visual_settings();
        s
    }

    fn sync_visual_settings(&mut self) {
        self.model.set_enable_shadow(self.settings.enable_shadow);
        self.model.set_liquid_glass(self.is_liquid_glass());
        self.model.glass_power = self.settings.liquid_glass.power_factor;
        if !self.is_liquid_glass() {
            if let Some(w) = &self.glass.worker {
                w.update(None);
            }
            if let Some(surface) = &mut self.surface {
                surface.renderer.set_glass(None);
            }
        }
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
        Ok(Self::initial(host, profile, settings, reduced))
    }
    fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1000.
    }
    pub fn hotkey_registered(&self) -> bool {
        self.host.hotkey_registered()
    }
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
    pub fn set_notch(&mut self, notch: Option<Notch>) {
        self.notch = notch;
    }
    fn can_attach_open_snapshot(&self, now: f64) -> bool {
        self.morphs_from_notch()
            && !self.visibility.closing
            && !self.is_liquid_glass()
            && self.motion.phase == Phase::Enter
            && self.model.morph_snapshot.is_none()
            && now - self.motion.start <= 50.
    }

    pub fn set_open_snapshot(&mut self, snapshot: Option<image::RgbaImage>) {
        let now = self.now();
        if let Some(img) = snapshot {
            if self.can_attach_open_snapshot(now) {
                self.glass.open_snapshot = None;
                self.model.morph_snapshot = Some((img, now));
                if !self.model.reduced {
                    self.motion.delay = 60.;
                }
                let _ = self.draw();
            } else if !self.is_liquid_glass() {
                self.glass.open_snapshot = Some(img);
            } else {
                self.glass.open_snapshot = None;
            }
        } else {
            self.glass.open_snapshot = None;
        }
    }
    pub fn morphs_from_notch(&self) -> bool {
        self.visibility.open && self.pointer.flags & UI_DIFF_MON == 0 && self.notch.is_some()
    }
    fn is_liquid_glass(&self) -> bool {
        self.settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass")
    }
    fn pose(&self) -> Option<Pose> {
        let n = self.notch?;
        let b = n.bounds;
        let scale = f64::from(self.dpi) / 96.;
        // SAFETY: MonitorFromRect only borrows the two live screen rectangles.
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::{
                MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromRect,
            };
            if MonitorFromRect(&raw const b, MONITOR_DEFAULTTONEAREST)
                != MonitorFromPoint(
                    POINT {
                        x: self.origin.x + round_to_i32_ties_even((484. * scale).trunc()),
                        y: self.origin.y + round_to_i32_ties_even((32. * scale).trunc()),
                    },
                    MONITOR_DEFAULTTONEAREST,
                )
            {
                return None;
            }
        }
        Some(Pose {
            width: f64::from(b.right - b.left) / scale,
            height: f64::from(b.bottom - b.top) / scale,
            x: f64::from(i32::midpoint(b.right, b.left) - self.origin.x) / scale - 484.,
            y: f64::from(b.top - self.origin.y) / scale - 16.,
            top_radius: n.top,
            radius: n.bottom,
            ..Default::default()
        })
    }
    fn sync_surface(&mut self) -> Result<()> {
        let (origin, dpi) = monitor()?;
        if self.surface.is_none() || self.dpi != dpi {
            let mut view = View::new(dpi, &self.settings.language)?;
            view.set_accent(&self.settings.accent_color);
            let size = SIZE {
                cx: i32::try_from(view.image.width())?,
                cy: i32::try_from(view.image.height())?,
            };
            self.surface = Some(Surface::allocate_surface(view, size, dpi)?);
            self.dpi = dpi;
        }
        self.animation_fps = super::frame_clock::dialog_fps(&self.settings, None);
        self.origin = origin;
        Ok(())
    }
    fn clear_transcript_interaction(&mut self) {
        self.model.transcript_sel = None;
        if self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 {
            self.pointer.flags &= !UI_TRANSCRIPT_DRAG;
            self.host.release_capture();
        }
    }

    fn reset_ai_chat(&mut self) {
        self.launch.restore = None;
        self.ai_memory.scroll = None;
        self.ai_memory.released = false;
        self.clear_transcript_interaction();
        self.model.chat_press = None;
        self.model.chat_copied = None;
        self.model.prompt_reveal_at = None;
        self.model.chat_motion.clear();
        self.model.panel.clear();
        if self.model.ai {
            self.host.set("", false);
            self.model.search.query.clear();
            self.model.index = usize::MAX;
            self.model.scroll = 0;
        }
    }
    pub(super) fn apply_invisible(&self, enabled: bool) {
        super::apply_visibility(self.host.hwnd, enabled);
    }

    pub fn apply_settings(&mut self, settings: &NotchSettings, reduced: bool) -> Result<()> {
        self.apply_settings_with_commit(settings, reduced, true)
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
            self.close_providers();
            if self.ai.configure(&self.committed_settings, settings)? {
                self.reset_ai_chat();
            }
            self.committed_settings = settings.clone();
        }
        self.animation_fps = super::frame_clock::dialog_fps(settings, None);
        self.settings = settings.clone();
        self.model.reduced = reduced;
        self.apply_invisible(settings.invisible_mode);
        self.sync_visual_settings();
        if !settings.enable_spotlight {
            self.close()?;
        }
        let capture_escape = self.visibility.open && !self.launch.dialog && !self.host.composing();
        self.host
            .configure(settings.enable_spotlight.then_some(capture_escape))?;
        if let Some(worker) = &self.worker {
            worker.send(Command::History(settings.enable_spotlight_history))?;
        }
        if let Some(surface) = &mut self.surface {
            surface.renderer.set_accent(&settings.accent_color);
            surface.renderer.loc.set_language(&settings.language);
        }
        if self.visibility.open && !self.visibility.closing {
            self.restore_draft();
            self.query()?;
            self.draw()?;
        }
        Ok(())
    }
    pub fn clear_history(&mut self) -> Result<()> {
        if self.launch.clearing_history {
            return Ok(());
        }
        self.ensure_worker()?.send(Command::ClearHistory)?;
        self.launch.clearing_history = true;
        self.launch.restore = None;
        self.cancel_search();
        let draft = self
            .model
            .ai
            .then(|| std::mem::take(&mut self.model.search.query));
        if !self.model.ai {
            self.host.set("", false);
            self.model.selection = (0, 0);
            self.model.failure.clear();
            self.model.hover = None;
            self.model.result_hover.clear();
        }
        self.model.menu.clear();
        self.model.icons.clear();
        self.model.search.reset(draft.unwrap_or_default());
        self.draw()
    }
    /// Drain after `handle_message`, before acknowledging the Settings action.
    pub fn next_history_clear(&mut self) -> Option<bool> {
        self.launch.history_clears.pop_front()
    }
    fn ensure_worker(&mut self) -> Result<&Worker> {
        if self.worker.is_none() {
            let worker = Worker::start(self.profile.clone(), self.host.hwnd as isize, WAKE)?;
            worker.send(Command::History(self.settings.enable_spotlight_history))?;
            self.worker = Some(worker);
        }
        self.worker
            .as_ref()
            .ok_or_else(|| "Spotlight unavailable".into())
    }
    pub fn toggle(&mut self) -> Result<()> {
        if self.launch.dialog {
            return Ok(());
        }
        if self.visibility.open && !self.visibility.closing {
            self.launch.restore = None;
            self.hide(false)
        } else {
            self.open()
        }
    }
    fn take_open_snapshot(&mut self, notch_pose: Option<Pose>) -> Option<image::RgbaImage> {
        let snap = (notch_pose.is_some() && !self.is_liquid_glass())
            .then(|| self.glass.open_snapshot.take())
            .flatten();
        if snap.is_none() {
            self.glass.open_snapshot = None;
        }
        snap
    }

    fn start_query(&mut self, now: f64) -> Result<()> {
        self.model.ai = self.settings.spotlight_default_ai || self.ai.running();
        self.model.index = usize::MAX;
        let value = self
            .launch
            .restore
            .take()
            .filter(|(_, t)| now - *t < 60000.)
            .map_or_default(|(q, _)| q);
        let text = if self.model.ai {
            self.ai.draft.as_str()
        } else {
            &value
        };
        self.host.set(text, !text.is_empty());
        self.model.selection = self.host.read().1;
        let notch_pose = self.pose();
        if self.notch.is_some() && notch_pose.is_none() {
            self.pointer.flags |= UI_DIFF_MON;
        } else {
            self.pointer.flags &= !UI_DIFF_MON;
        }
        let target_h = if self.model.ai {
            self.sync_ai_panel(now)?;
            self.model.height(now)
        } else {
            66.
        };
        let snap = self.take_open_snapshot(notch_pose);
        self.motion = Motion::open(now, target_h, notch_pose, snap.is_some());
        self.model.morph_snapshot = snap.map(|img| (img, now));
        self.model
            .ai_glow
            .set((self.model.ai, self.model.reduced), now);
        self.model.sync_esc_badge(now);
        Ok(())
    }

    fn begin_open_session(&mut self, now: f64) {
        self.visibility.id = self.visibility.id.wrapping_add(1);
        self.visibility.open = true;
        self.visibility.closing = false;
        self.visibility.handoff = None;
        self.model.focus = true;
        self.model.blink_at = now;
        self.sync_visual_settings();
        let dark_dur = if self.model.reduced { 0. } else { 360. };
        let dark_to = if self.is_liquid_glass() { 0.64 } else { 0. };
        self.glass
            .readability
            .set_cubic_in_out(dark_to, now, dark_dur);
    }

    pub fn open(&mut self) -> Result<()> {
        if !self.settings.enable_spotlight || self.visibility.open && !self.visibility.closing {
            return Ok(());
        }
        self.cancel_ai_transcript_release();
        self.sync_surface()?;
        self.host.capture_previous_foreground();
        self.host.configure(Some(!self.host.composing()))?;
        crate::sounds::spotlight(&self.settings);
        let now = self.now();
        let reversing = self.visibility.closing;
        self.begin_open_session(now);
        if reversing {
            self.motion.reverse(now, self.model.height(now));
            self.model
                .ai_glow
                .set((self.model.ai, self.model.reduced), now);
        } else {
            self.start_query(now)?;
        }
        if let Err(error) = self.query().and_then(|()| self.draw()) {
            self.cancel_search();
            self.park()?;
            return Err(error);
        }
        self.host.show();
        self.events.push_back(Event::Opened);
        Ok(())
    }
    pub fn close(&mut self) -> Result<()> {
        self.hide(true)
    }
    fn cancel_search(&mut self) {
        self.model.search.cancel();
        if let Some(worker) = &self.worker
            && worker.send(Command::Cancel).is_err()
        {
            self.worker = None;
        }
    }
    fn save_ai_before_hide(&mut self, now: f64) -> Result<()> {
        self.ai.invalidate_history_requests();
        self.ai.cancel_balance();
        // A hotkey can precede EN_CHANGE, and reversing the exit skips park().
        if !self.host.composing() {
            (self.model.search.query, self.model.selection) = self.host.read();
        }
        if !self.ai.messages.is_empty() {
            self.ai_memory.scroll = Some(self.model.scroll);
        }
        self.ai.draft.clone_from(&self.model.search.query);
        self.model.index = usize::MAX;
        self.ai
            .advance_reply(now, self.settings.spotlight_ai_words_per_second, true)?;
        self.ai.save()
    }

    fn clear_hide_overlays(&mut self) {
        self.model.pin_feedback = None;
        self.model.prompt_reveal_at = None;
        self.model.provider_menu = None;
        self.model.context_menu = None;
        self.model.transcript_sel = None;
        self.model.morph_snapshot = None;
        self.glass.open_snapshot = None;
        self.launch.launching = None;
        self.launch.confirm = None;
        self.editor = None;
        self.launch.dialog = false;
    }

    fn hide(&mut self, remember: bool) -> Result<()> {
        if !self.visibility.open || self.visibility.closing {
            return Ok(());
        }
        crate::sounds::spotlight(&self.settings);
        let now = self.now();
        if self.model.ai {
            self.save_ai_before_hide(now)?;
        }
        self.launch.restore =
            (remember && !self.model.ai).then(|| (self.model.search.query.clone(), now));
        self.host.release_capture();
        self.pointer.clear_active();
        self.clear_interactions();
        self.clear_hide_overlays();
        self.visibility.id = self.visibility.id.wrapping_add(1);
        self.cancel_search();
        self.model.focus = false;
        self.visibility.closing = true;
        self.model.ai_glow.set((false, self.model.reduced), now);
        let dark_dur = if self.model.reduced { 0. } else { 280. };
        self.glass.readability.set_cubic_in_out(0., now, dark_dur);
        let notch_pose = (self.pointer.flags & UI_DIFF_MON == 0)
            .then(|| self.pose())
            .flatten();
        self.motion
            .close_with_ears(now, notch_pose, self.is_liquid_glass());
        self.draw()
    }
    fn schedule_ai_transcript_release(&mut self) {
        if self.visibility.open || self.ai.messages.is_empty() || self.ai_memory.released {
            return;
        }
        // SAFETY: Timer 2 is a private one-shot timer scoped to this owned HWND.
        if unsafe { SetTimer(self.host.hwnd, AI_MEMORY_TIMER, AI_MEMORY_MS, None) } != 0 {
            self.ai_memory.timer = true;
        }
    }

    fn cancel_ai_transcript_release(&mut self) {
        if self.ai_memory.timer {
            // SAFETY: Timer 2 belongs to this owned HWND on the UI thread.
            unsafe { KillTimer(self.host.hwnd, AI_MEMORY_TIMER) };
            self.ai_memory.timer = false;
        }
    }

    fn release_hidden_ai_transcript(&mut self) {
        self.cancel_ai_transcript_release();
        if self.visibility.open
            || self.ai.running()
            || self.ai_memory.released
            || self.ai.messages.is_empty()
        {
            return;
        }
        self.ai_memory.released = true;
        self.model.panel.clear();
        self.model.panel.shrink_to_fit();
        self.ai.release_transcript_cache();
    }

    fn trim_parked_caches(&mut self) {
        self.surface = None;
        self.events.shrink_to_fit();
        self.launch.history_clears.shrink_to_fit();
        chat_view::clear_label_cache();
        solid_icons::trim_caches();
        self.ai.shrink_scratch();
        crate::shell_icon_cache::trim_idle(12);
        vnotch_rust::sys::memory::trim_working_set_debounced();
    }

    fn park(&mut self) -> Result<()> {
        // SAFETY: The host remains alive while parked.
        unsafe {
            KillTimer(self.host.hwnd, 1);
            ShowWindow(self.host.hwnd, SW_HIDE);
        }
        self.armed_timer_ms.set(None);
        self.host.set("", false);
        self.host.restore_previous_foreground();
        self.visibility.open = false;
        self.host.reset_composition();
        self.pointer = PointerState::default();
        self.glass.worker = None;
        self.glass.open_snapshot = None;
        self.glass.readability.snap(0.);
        self.visibility.closing = false;
        self.visibility.handoff = None;
        if !self.launch.clearing_history {
            self.worker = None;
        }
        let generation = self.model.search.generation;
        self.model = Model {
            reduced: self.model.reduced,
            ..Default::default()
        };
        self.sync_visual_settings();
        self.model.search.generation = generation;
        self.trim_parked_caches();
        self.schedule_ai_transcript_release();
        self.events.push_back(Event::Closed);
        self.host
            .configure(self.settings.enable_spotlight.then_some(false))
    }
    fn query(&mut self) -> Result<()> {
        let (text, selection) = self.host.read();
        self.model.selection = selection;
        self.model.menu.clear();
        self.model.failure.clear();
        self.model.pin_feedback = None;
        self.model.context_menu = None;
        let now = self.now();
        if text != self.model.search.query {
            self.model.typed = Some(now);
            self.model.blink_at = now;
            self.model.prompt_reveal_at = None;
        }
        if self.model.ai {
            self.ai.draft.clone_from(&text);
            self.ai.restore_latest()?;
            self.cancel_search();
            self.model.search.query = text;
            return Ok(());
        }
        if text.trim().is_empty() && !self.model.search.query.trim().is_empty() {
            self.model.collapse = self.model.search.snapshot(now, self.model.partial_hint());
        } else if !text.trim().is_empty() {
            self.model.collapse = None;
        }
        let generation = self.model.search.begin(text.clone(), now);
        self.model.sync_esc_badge(now);
        self.ensure_worker()?.send(Command::Query(generation, text))
    }

    fn finish_close(&mut self, now: f64) -> Result<()> {
        if self.motion.phase == Phase::Exit && !self.model.reduced {
            self.events.push_back(Event::ReturnHandoff);
            self.visibility.handoff = Some(now + 500.);
            // SAFETY: Hide our HWND before returning the notch to its owner.
            unsafe {
                ShowWindow(self.host.hwnd, SW_HIDE);
                if SetTimer(self.host.hwnd, 1, 500, None) == 0 {
                    return self.park();
                }
            }
            self.armed_timer_ms.set(Some(500));
            return Ok(());
        }
        self.park()
    }

    fn resize(&mut self, now: f64) {
        let height = self.model.height(now);
        let entering =
            matches!(self.motion.phase, Phase::Enter | Phase::Reverse) && self.motion.moving(now);
        if !self.visibility.closing
            && !entering
            && (height - self.motion.to.height).abs() > f64::EPSILON
        {
            if (self.motion.to.height - 66.).abs() <= f64::EPSILON {
                self.model.reveal_at = Some(now);
            }
            self.motion.resize_content(now, height, self.model.ai);
            if self.model.reduced {
                self.motion.duration = 0.;
            }
        }
    }

    fn clear_interactions(&mut self) {
        self.model.chat_press = None;
        self.model.hover = None;
        self.model.result_hover.clear();
        self.model.menu_hover.clear();
        self.model.menu_back_hover.snap(0.);
        self.model.menu_back_press.snap(0.);
        self.model.header_hover.snap(0.);
        self.model.header_press.snap(0.);
        self.model.mode_morph_at = None;
        self.model.chat_motion.clear();
    }

    fn fade_body_hover(&mut self, now: f64) {
        let reduced = self.model.reduced;
        let dur = if reduced { 0. } else { 160. };
        self.model.hover = None;
        self.model.result_hover.track(None, now, reduced);
        self.model.menu_hover.track(None, now, reduced);
        self.model.menu_back_hover.set(0., now, dur);
        if self.model.ai {
            self.model.sync_chat_motion(now);
        }
    }

    fn fade_hover(&mut self, now: f64) {
        self.fade_body_hover(now);
        let dur = if self.model.reduced { 0. } else { 160. };
        self.model.header_hover.set(0., now, dur);
    }

    fn overlay_moving(&self, now: f64) -> bool {
        let m = &self.model;
        m.esc_badge.0.moving(now)
            || m.ai_glow.moving(now)
            || self.glass.readability.moving(now)
            || m.mode_morph_at.is_some_and(|t| now - t < 380.)
            || m.mode_switch_at.is_some_and(|t| now - t < 280.)
            || m.context_menu.as_ref().is_some_and(|c| c.moving(now))
            || m.morph_snapshot
                .as_ref()
                .is_some_and(|(_, t)| now - *t < 260.)
            || m.collapsing(now)
            || m.search.glide_fade_out.is_some_and(|(_, t)| now - t < 100.)
    }

    fn interaction_moving(&self, now: f64) -> bool {
        let m = &self.model;
        m.result_hover.moving(now)
            || m.menu_hover.moving(now)
            || m.menu_back_hover.moving(now)
            || m.menu_back_press.moving(now)
            || m.header_hover.moving(now)
            || m.header_press.moving(now)
            || m.chat_motion.moving(now)
            || self.overlay_moving(now)
    }

    fn animating(&self, now: f64) -> bool {
        let m = &self.model;
        self.motion.moving(now)
            || m.provider_menu
                .as_ref()
                .is_some_and(ai::ProviderMenu::moving)
            || m.reveal_at
                .is_some_and(|start| now - start < if m.ai { 280. } else { 250. })
            || m.prompt_reveal_at.is_some_and(|start| now - start < 360.)
            || m.pin_feedback.is_some()
            || m.chat_copied.is_some_and(|(_, until)| until - now > 1620.)
            || now - self.shake < 320.
            || m.search.selected.is_some() && now - m.search.glide_at < 260.
            || m.hover.is_some() && now - m.hover_at < 100.
            || m.menu_moving(now)
            || m.typed.is_some_and(|t| now - t < 140.)
            || m.search.searching && m.search.rows.is_empty()
            || self.interaction_moving(now)
    }

    fn next_timer_period(&self, now: f64) -> Option<u32> {
        let m = &self.model;
        let blink = m.input_focused() && m.selection.0 == m.selection.1;
        [
            (self.animating(now) && !m.reduced).then(|| (1000 / self.animation_fps.max(1)).max(1)),
            (m.agent.is_some() && !m.reduced)
                .then(|| (1000 / self.animation_fps.clamp(1, 60)).max(1)),
            (blink && !m.reduced).then_some(65),
            (m.search.searching && now < m.search.grace)
                .then(|| pixel_bound((m.search.grace - now).ceil())),
            (!m.failure.is_empty()).then(|| pixel_bound((self.expires - now).ceil())),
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
        .min()
    }

    fn schedule(&self, now: f64) -> Result<()> {
        let period = self.next_timer_period(now);
        if self.armed_timer_ms.get() == period {
            return Ok(());
        }
        // SAFETY: The timer has no callback and is scoped to this HWND.
        unsafe {
            if let Some(period) = period {
                if SetTimer(self.host.hwnd, 1, period, None) == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
            } else {
                KillTimer(self.host.hwnd, 1);
            }
        }
        self.armed_timer_ms.set(period);
        Ok(())
    }

    fn push_glass_request(&mut self, pose: Pose, now: f64) -> Result<()> {
        if self.glass.worker.is_none() {
            self.glass.worker = Some(crate::glass::worker::Worker::start(
                self.host.hwnd as isize,
                GLASS_FRAME,
            )?);
        }
        let req = self.glass_request(pose, now)?;
        let (Some(surface), Some(worker)) = (&mut self.surface, &self.glass.worker) else {
            return Ok(());
        };
        if let Some((plate, _)) = worker.receive() {
            surface.renderer.set_glass(Some(plate));
        }
        if worker.update(Some(req.clone())) {
            surface.renderer.set_glass(None);
        } else {
            surface.renderer.align_glass(&req);
        }
        Ok(())
    }

    fn sync_glass(&mut self, pose: Pose, now: f64) -> Result<()> {
        let glass_on = self.is_liquid_glass();
        self.model.set_liquid_glass(glass_on);
        self.model.glass_dark = self.glass.readability.value_cubic_in_out(now);
        self.model
            .set_hide_glass_rims(glass_on && self.visibility.closing && pose.top_radius > 0.);
        if self.surface.is_none() {
            return Ok(());
        }
        if !glass_on || !self.visibility.open {
            if let Some(w) = &self.glass.worker {
                w.update(None);
            }
            if let Some(surface) = &mut self.surface {
                surface.renderer.set_glass(None);
            }
            return Ok(());
        }
        self.push_glass_request(pose, now)
    }

    fn virtual_desktop_rect() -> (i32, i32, i32, i32) {
        // SAFETY: Read-only virtual desktop metrics on the UI thread.
        unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        }
    }

    fn glass_request(&self, pose: Pose, now: f64) -> Result<crate::glass::worker::Request> {
        let scale = f64::from(self.dpi) / 96.;
        let sx = f64::from(self.origin.x) + ((view::WIDTH - pose.width) * 0.5 + pose.x) * scale;
        let sy = f64::from(self.origin.y) + (16. + pose.y) * scale;
        let frame = crate::motion::Frame {
            width: pose.width,
            height: pose.height,
            radius: pose.radius,
            morphing: self.motion.moving(now),
            ..Default::default()
        };
        let placement = crate::glass::Placement {
            scale,
            center: (0, 0),
            desktop: Self::virtual_desktop_rect(),
            island: pose.top_radius > 0.,
        };
        let plan = crate::glass::Plan::at_origin(
            &frame,
            &self.settings.liquid_glass,
            placement,
            (sx, sy),
        )?;
        Ok(crate::glass::worker::Request {
            plan,
            config: self.settings.liquid_glass.clone(),
            input: crate::glass::interaction::LensInput::SHADER_DEFAULTS,
            interval_ms: 1000. / f64::from(self.animation_fps.max(1)),
            expansion: ((pose.height - 66.) / 420.).clamp(0., 1.),
            invisible_mode: self.settings.invisible_mode,
        })
    }

    fn render(&mut self, now: f64) -> Result<()> {
        let pose = self.motion.sample(now);
        self.model.ear_opacity = self.motion.ears.value(now);
        self.sync_glass(pose, now)?;
        let Some(surface) = &mut self.surface else {
            return Ok(());
        };
        let mut position = self.origin;
        position.x += round_to_i32_ties_even(
            ((pose.x + motion::shake(now - self.shake)) * surface.scale).round(),
        );
        position.y += round_to_i32_ties_even((pose.y * surface.scale).round());
        surface.renderer.draw(&self.model, pose, now)?;
        surface.upload(|v| {
            (
                &v.image,
                Clip {
                    left: 0,
                    top: 0,
                    right: v.image.width(),
                    bottom: v.damage_bottom,
                },
            )
        })?;
        surface.show_at(self.host.hwnd, position, 255)?;
        Ok(())
    }

    fn draw(&mut self) -> Result<()> {
        let now = self.now();
        let was_running = self.ai.running();
        let instant = self.model.reduced || !self.visibility.open || self.visibility.closing;
        self.ai
            .advance_reply(now, self.settings.spotlight_ai_words_per_second, instant)?;
        if was_running && !self.ai.running() && !self.visibility.open {
            self.schedule_ai_transcript_release();
        }
        if !self.visibility.open {
            return Ok(());
        }
        if let Some(deadline) = self.visibility.handoff {
            if now >= deadline {
                return self.park();
            }
            return Ok(());
        }
        if self.model.reduced {
            self.motion.duration = 0.;
        }
        if self.visibility.closing && !self.motion.moving(now) {
            return self.finish_close(now);
        }
        self.draw_panel(now)?;
        self.resize(now);
        self.render(now)?;
        self.schedule(now)
    }

    fn stop_rect(&self) -> Option<[f64; 4]> {
        self.model
            .panel
            .iter()
            .find(|e| e.style == chat_view::Style::Stop)
            .map(|e| e.rect)
    }

    fn finish_pin_feedback(&mut self, now: f64) -> Result<()> {
        if self
            .model
            .pin_feedback
            .as_ref()
            .is_some_and(|fb| fb.finished(now))
            && let Some(fb) = self.model.pin_feedback.take()
            && fb.session == self.visibility.id
            && fb.generation == self.model.search.generation
            && !self.visibility.closing
        {
            self.query()?;
        }
        Ok(())
    }

    fn sync_ai_panel(&mut self, now: f64) -> Result<()> {
        let had_stop = self.stop_rect();
        let Some(surface) = &mut self.surface else {
            return Ok(());
        };
        let view = &mut surface.renderer;
        if let Some(menu) = &mut self.model.provider_menu {
            menu.advance(now, self.model.reduced);
        }
        self.model.update_agent(self.ai.active_request(), now);
        self.ai.sync_motion_events(&mut self.model, now);
        self.ai
            .panel(&mut self.model, &view.loc, (&mut view.font, view.scale))?;
        if let Some(saved) = self.ai_memory.scroll.take()
            && !self.ai.messages.is_empty()
        {
            self.model.scroll = saved.min(self.model.max_chat_scroll());
            self.ai_memory.released = false;
        }
        self.model.sync_chat_motion(now);
        let clock = (now, self.model.reduced);
        self.model
            .chat_motion
            .sync_flows(&self.model.panel, clock, (&mut view.font, view.scale));
        self.model.sync_chat_edges(now);
        self.model.sync_esc_badge(now);
        if self.ai.take_error_shake() {
            self.trigger_shake(now);
        }
        if let Some(rect) = had_stop
            && !self.model.reduced
            && self.stop_rect().is_none()
        {
            self.model.chat_motion.stop_exit = Some((now, rect));
        }
        Ok(())
    }

    fn prune_transient(&mut self, now: f64) {
        let morph_finished = self.motion.phase != Phase::Enter || !self.motion.moving(now);
        let drop_open = !self.visibility.open || self.is_liquid_glass() || morph_finished;
        let m = &mut self.model;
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

    fn draw_panel(&mut self, now: f64) -> Result<()> {
        if self.expires <= now {
            self.model.failure.clear();
        }
        self.prune_transient(now);
        if let Some(menu) = &mut self.model.context_menu {
            menu.advance(now, self.model.reduced);
        }
        self.model.chat_motion.prune(now);
        self.finish_pin_feedback(now)?;
        if self.model.ai {
            self.sync_ai_panel(now)?;
        }
        Ok(())
    }
    fn unavailable(&mut self) {
        if self.launch.clearing_history {
            self.launch.clearing_history = false;
            self.launch.history_clears.push_back(false);
        }
        self.worker = None;
        self.model.search.searching = false;
        self.model.search.completeness = Some(SearchCompleteness::Unavailable);
        self.launch.launching = None;
    }

    fn accept_rows(
        &mut self,
        (g, items): (u64, Vec<Item>),
        completion: Option<SearchCompleteness>,
        now: f64,
    ) -> Result<()> {
        let pending = self.model.search.pending;
        if !self.model.search.publish((g, items), completion, now) {
            return Ok(());
        }
        self.model.sync_esc_badge(now);
        let rows = &self.model.search.rows;
        self.model.icons.retain(|key, _| {
            rows.iter()
                .any(|row| solid_icons::icon_request_key(row).as_deref() == Some(key.as_str()))
        });
        if let Some(worker) = &self.worker {
            for key in rows.iter().filter_map(solid_icons::icon_request_key) {
                if !self.model.icons.contains_key(&key) {
                    worker.hydrate(g, key);
                }
            }
        }
        if pending && (!rows.is_empty() || completion.is_some()) {
            self.model.search.pending = false;
            self.activate(Action::Open)?;
        }
        Ok(())
    }

    fn handle_pin_reply(&mut self, (target, pinned): (String, bool), now: f64) -> Result<()> {
        for row in &mut self.model.search.rows {
            if row.target.eq_ignore_ascii_case(&target) {
                row.is_pinned = pinned;
            }
        }
        if self.model.reduced {
            self.model.pin_feedback = None;
            return self.query();
        }
        self.model.pin_feedback = Some(view::PinFeedback {
            target,
            pinned,
            started: now,
            duration: if pinned { 240. } else { 160. },
            generation: self.model.search.generation,
            session: self.visibility.id,
        });
        Ok(())
    }

    fn handle_launch_reply(
        &mut self,
        (success, cancelled, title): (bool, bool, String),
        now: f64,
    ) -> Result<()> {
        let target = self.launch.launching.take();
        if success {
            self.close()?;
        } else if !cancelled {
            if let Some(path) = target {
                self.model.search.remove_target(&path, now);
            }
            self.fail("spotlight.launchFailed", &title);
        }
        Ok(())
    }

    fn finish_history_clear(&mut self, ok: bool) {
        self.launch.clearing_history = false;
        self.launch.history_clears.push_back(ok);
        if !self.visibility.open {
            self.worker = None;
        }
    }

    fn reply(&mut self, response: Reply, now: f64) -> Result<()> {
        match response {
            Reply::Preferences(p) => {
                self.prefs = p;
                self.launch.prefs_loaded = true;
            }
            Reply::HistoryCleared(ok) => self.finish_history_clear(ok),
            Reply::Unavailable => self.unavailable(),
            _ if !self.visibility.open || self.visibility.closing => {}
            Reply::Refresh(g) if g == self.model.search.generation => self.query()?,
            Reply::Pinned(g, target, pinned) if g == self.model.search.generation => {
                self.handle_pin_reply((target, pinned), now)?;
            }
            Reply::Batch(g, items, done, status) => {
                self.accept_rows((g, items), done.then_some(status), now)?;
            }
            Reply::Icon(g, key, image)
                if g == self.model.search.generation
                    && self.model.search.rows.iter().any(|row| {
                        solid_icons::icon_request_key(row).as_deref() == Some(key.as_str())
                    }) =>
            {
                self.model.icons.insert(key, image);
            }
            Reply::Launch(id, success, cancelled, title) if id == self.visibility.id => {
                self.handle_launch_reply((success, cancelled, title), now)?;
            }
            Reply::Error(g, key) if g == self.model.search.generation => self.fail(key, ""),
            _ => {}
        }
        Ok(())
    }

    fn replies(&mut self) -> Result<()> {
        let pending = self.ai.running();
        self.ai.drain();
        let viewing_history = self.ai.viewing_history();
        let restored = self.ai.accept_restore();
        let selected_chat = viewing_history && !self.ai.viewing_history();
        if let Some(text) = self.ai.take_conversation()
            && self.visibility.open
            && !self.visibility.closing
            && self.model.ai
        {
            self.copy_chat_text(&text)?;
        }
        if restored {
            self.clear_transcript_interaction();
        }
        if (restored || pending && !self.ai.running() && !self.ai.draft.is_empty())
            && self.visibility.open
            && !self.visibility.closing
            && self.model.ai
            && (selected_chat || self.host.read().0.is_empty())
        {
            self.host.set(&self.ai.draft, false);
            self.query()?;
        }
        let mut buffer = Vec::new();
        if let Some(w) = &self.worker {
            w.replies.drain_into(&mut buffer, 256);
        }
        let now = self.now();
        for response in buffer {
            self.reply(response, now)?;
        }
        Ok(())
    }
    fn trigger_shake(&mut self, now: f64) {
        if !self.model.reduced && now - self.shake >= 350. {
            self.shake = now;
        }
    }

    fn resolve_item_title(loc: &vnotch_core::i18n::LocaleService, title: &str) -> String {
        if title.starts_with("spotlight.system.") {
            let localized = loc.get(title);
            if !vnotch_core::spotlight::should_use_fallback(&localized, title) {
                return localized;
            }
        }
        title.to_owned()
    }

    fn fail(&mut self, key: &str, title: &str) {
        let now = self.now();
        if let Some(v) = &self.surface {
            let display = Self::resolve_item_title(&v.renderer.loc, title);
            self.model.failure = v.renderer.loc.get(key).replace("{0}", &display);
            self.expires = now + 2800.;
        }
        self.trigger_shake(now);
    }
    fn pin(&mut self, item: Item, g: u64) -> Result<()> {
        self.hydrate_prefs();
        let alias = self
            .prefs
            .apps
            .iter()
            .find(|a| a.target.eq_ignore_ascii_case(&item.target))
            .map_or_default(|a| a.alias.clone());
        let pin = !item.is_pinned;
        self.ensure_worker()?
            .send(Command::Pin(g, item, pin, alias))?;
        Ok(())
    }

    fn exclude(&mut self, item: &Item, g: u64) -> Result<()> {
        let path = Path::new(&item.target);
        if let Some(folder) = if item.kind == Kind::Folder {
            Some(path)
        } else {
            path.parent()
        } {
            self.ensure_worker()?
                .send(Command::Exclude(g, folder.to_string_lossy().into_owned()))?;
        }
        Ok(())
    }

    fn confirm_item(&mut self, item: Item, query: String) {
        if let Some(v) = &self.surface {
            let display_title = Self::resolve_item_title(&v.renderer.loc, &item.title);
            self.launch.dialog = true;
            self.events.push_back(Event::Confirm {
                session: self.visibility.id,
                title: display_title.clone(),
                message: v
                    .renderer
                    .loc
                    .get("spotlight.system.confirmMessage")
                    .replace("{0}", &display_title),
            });
            self.launch.confirm = Some((item, query));
        }
    }

    fn no_result(&mut self, action: Action) {
        let s = &mut self.model.search;
        if s.searching && action == Action::Open {
            s.pending = true;
        } else if !s.query.trim().is_empty() {
            let now = self.now();
            self.trigger_shake(now);
        }
    }

    fn copy_result(&mut self, item: &Item) -> Result<()> {
        if tray_win32::copy_text(self.host.hwnd, &item.target).is_ok() {
            self.close()?;
        } else {
            self.fail("spotlight.launchFailed", &item.title);
        }
        Ok(())
    }

    fn launch_item(&mut self, item: Item, query: String, action: Action) -> Result<()> {
        let session = self.visibility.id;
        let target = item.target.clone();
        self.ensure_worker()?
            .send(Command::Launch(session, item, query, action, false))?;
        self.launch.launching = Some(target);
        Ok(())
    }

    fn activate(&mut self, action: Action) -> Result<()> {
        self.model.menu.clear();
        if self.launch.launching.is_some() || self.launch.dialog {
            return Ok(());
        }
        let s = &mut self.model.search;
        let Some(item) = s.current().cloned() else {
            self.no_result(action);
            return Ok(());
        };
        let flags = search::capabilities(&item);
        let action = action.for_target(flags);
        let g = s.generation;
        let query = s.query.clone();
        match action {
            Action::Alias | Action::Preferences => {
                self.edit_preferences((action == Action::Alias).then_some(item))?;
            }
            Action::Pin => self.pin(item, g)?,
            Action::Exclude => self.exclude(&item, g)?,
            Action::Reveal if flags & 2 == 0 => {}
            Action::Copy if flags & 8 == 0 => {}
            _ if action == Action::Copy || item.kind == Kind::Calculation => {
                self.copy_result(&item)?;
            }
            _ if flags & 16 != 0 => self.confirm_item(item, query),
            _ => self.launch_item(item, query, action)?,
        }
        Ok(())
    }
    pub fn confirm(&mut self, session: u64, yes: bool) -> Result<()> {
        if self.visibility.id != session {
            return Ok(());
        }
        if let Some((item, query)) = self.launch.confirm.take() {
            self.launch.dialog = false;
            if yes {
                let target = item.target.clone();
                self.ensure_worker()?.send(Command::Launch(
                    session,
                    item,
                    query,
                    Action::Open,
                    true,
                ))?;
                self.launch.launching = Some(target);
            } else {
                self.host.show();
            }
        }
        Ok(())
    }
    fn hydrate_prefs(&mut self) {
        if self.launch.prefs_loaded {
            return;
        }
        let path = self.profile.join("spotlight-usage.preferences.json");
        if let Ok(json) = std::fs::read_to_string(path)
            && let Ok(model) =
                vnotch_core::spotlight::SpotlightPreferencesModel::from_json_str(&json, |name| {
                    std::env::var(name).ok()
                })
        {
            self.prefs = model.state().clone();
            self.launch.prefs_loaded = true;
        }
    }

    fn edit_preferences(&mut self, item: Option<Item>) -> Result<()> {
        self.hydrate_prefs();
        let Some(view) = self.surface.as_ref().map(|s| &s.renderer) else {
            return Ok(());
        };
        let icon = item
            .as_ref()
            .and_then(solid_icons::icon_request_key)
            .and_then(|key| self.model.icons.get(&key))
            .cloned();
        self.editor = Some(preferences::Dialog::new(
            self.host.hwnd,
            (self.prefs.clone(), item, icon),
            (&view.loc, view.accent),
            (self.now(), self.model.reduced),
        )?);
        self.launch.dialog = true;
        self.host
            .configure(self.settings.enable_spotlight.then_some(false))
    }
    fn preferences(&mut self, change: Option<preferences::Change>) -> Result<()> {
        self.editor = None;
        self.host.configure(
            self.settings
                .enable_spotlight
                .then_some(!self.host.composing()),
        )?;
        if self.launch.dialog && self.launch.confirm.is_none() {
            self.launch.dialog = false;
            if let Some((app, folders)) = change {
                let g = self.model.search.generation;
                self.ensure_worker()?.send(Command::Save(g, app, folders))?;
            }
            self.host.show();
        }
        Ok(())
    }
    fn menu(&mut self) {
        self.model.show_menu(self.now());
    }
    fn escape(&mut self) -> Result<()> {
        if !self.visibility.open || self.launch.dialog {
            return Ok(());
        }
        if self.model.context_menu.take().is_some() {
            self.host.release_capture();
        } else if self.model.provider_menu.is_some() {
            self.close_providers();
        } else if self.model.menu_open() {
            self.model.close_menu(self.now());
        } else if !self.model.ai && !self.model.search.query.is_empty() && !self.visibility.closing
        {
            self.host.set("", false);
            self.query()?;
        } else if self.visibility.closing {
            return self.park();
        } else {
            return self.hide(false);
        }
        Ok(())
    }

    fn reset_mode_state(&mut self, prev_icon: solid_icons::MorphIcon, now: f64) {
        self.clear_transcript_interaction();
        self.pointer.wheel_remainder = 0;
        let m = &mut self.model;
        m.hover = None;
        m.chat_press = None;
        m.chat_copied = None;
        m.context_menu = None;
        m.collapse = None;
        m.result_hover.clear();
        m.chat_motion.clear();
        m.mode_from = Some(prev_icon);
        m.mode_morph_at = (!m.reduced).then_some(now);
        m.mode_switch_at = (!m.reduced).then_some(now);
        m.ai_glow.set((m.ai, m.reduced), now);
        m.index = usize::MAX;
        m.scroll = 0;
        m.reveal_at = None;
        m.sync_esc_badge(now);
    }

    fn toggle_ai(&mut self) -> Result<()> {
        let prev_icon = if self.model.ai {
            solid_icons::MorphIcon::from_brand(self.model.brand)
        } else {
            solid_icons::MorphIcon::Magnifier
        };
        if self.model.ai {
            self.ai.cancel_balance();
            self.ai.invalidate_history_requests();
            self.model.agent = None;
            self.ai.draft = self.model.search.query.clone();
            self.ai.cancel()?;
            self.restore_draft();
        } else if self.model.search.query.is_empty() {
            self.host.set(&self.ai.draft, false);
        }
        self.model.ai = !self.model.ai;
        let now = self.now();
        self.reset_mode_state(prev_icon, now);
        self.query()
    }
    fn menu_key(&mut self, key: u16, shift: bool) -> Result<bool> {
        let now = self.now();
        let count = self.model.menu.len();
        let index = self.model.index;
        match key {
            VK_UP | VK_TAB if shift || key == VK_UP => {
                self.model.select_action((index + count - 1) % count, now);
            }
            VK_DOWN | VK_TAB => self.model.select_action((index + 1) % count, now),
            VK_ESCAPE | VK_LEFT => self.model.close_menu(now),
            VK_SPACE | VK_RETURN => self.activate(self.model.menu[index])?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn close_providers(&mut self) {
        if self.model.provider_menu.take().is_some() {
            self.host.release_capture();
            self.model.hover = None;
            let dur = if self.model.reduced { 0. } else { 180. };
            self.model.chat_motion.chevron.set(0., self.now(), dur);
            self.model.index = self
                .ai
                .buttons
                .iter()
                .position(|action| *action == ai::Button::Providers)
                .unwrap_or(usize::MAX);
        }
    }

    fn choose_provider(&mut self, provider: vnotch_core::spotlight::AiProvider) -> Result<()> {
        self.close_providers();
        if self.ai.select_provider(&self.settings, provider)? {
            self.clear_transcript_interaction();
            self.ai_memory.scroll = None;
            self.ai_memory.released = false;
            self.model.scroll = 0;
            self.model.chat_copied = None;
            self.restore_draft();
            self.query()?;
        }
        self.model.index = usize::MAX;
        Ok(())
    }

    fn provider_key(&mut self, key: u16, (shift, repeat): (bool, bool)) -> Result<bool> {
        let now = self.now();
        let reduced = self.model.reduced;
        let Some(menu) = &mut self.model.provider_menu else {
            return Ok(false);
        };
        match key {
            VK_UP | VK_DOWN | VK_TAB => {
                let delta = if key == VK_UP || shift && key == VK_TAB {
                    -1
                } else {
                    1
                };
                menu.step_at(delta, now, reduced);
            }
            VK_RETURN | VK_SPACE if !repeat => {
                if let Some(provider) = menu.focus {
                    self.choose_provider(provider)?;
                }
            }
            VK_ESCAPE | VK_LEFT => self.close_providers(),
            _ => {}
        }
        Ok(true)
    }

    fn ai_focus(&mut self, key: u16, shift: bool) {
        let stops = self.model.chat_tab_stops();
        let count = stops.len();
        let old = stops
            .iter()
            .position(|i| *i == self.model.index)
            .unwrap_or(count - 1);
        let index = stops[(old + if key == VK_UP || shift { count - 1 } else { 1 }) % count];
        self.model.index = index;
        self.model.transcript_sel = None;
        self.model.reveal_chat_row(index);
        let now = self.now();
        if index == usize::MAX {
            self.model.blink_at = now;
        }
        self.model.sync_chat_motion(now);
        self.model.sync_chat_edges(now);
    }

    fn ai_transcript_key(&mut self, key: u16, (ctrl, shift): (bool, bool)) -> Result<()> {
        if matches!(
            key,
            VK_A | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
        ) && let Some(surface) = &mut self.surface
            && let Some(selection) = chat_view::transcript_step(
                &self.model,
                &mut surface.renderer.font,
                (key, ctrl, shift),
            )?
        {
            self.model.transcript_sel = Some(selection);
            if let Some(msg) = self
                .model
                .panel
                .get(selection.caret.entry)
                .and_then(|e| e.msg_index)
                && let Some(first) = self
                    .model
                    .panel
                    .iter()
                    .position(|e| e.msg_index == Some(msg) && e.selectable())
            {
                self.model.index = first;
            }
            self.model.reveal_chat_row(selection.caret.entry);
            self.model.sync_chat_edges(self.now());
        }
        Ok(())
    }

    fn ai_control_key(
        &mut self,
        key: u16,
        (ctrl, shift, repeat): (bool, bool, bool),
    ) -> Result<bool> {
        let index = self.model.index;
        let in_input = index == usize::MAX;
        match key {
            VK_UP | VK_DOWN if !in_input && !ctrl && !shift => self.ai_focus(key, false),
            VK_SPACE | VK_RETURN if !in_input && !ctrl && !shift => {
                if !repeat {
                    self.ai_action(index)?;
                }
            }
            VK_RETURN if !ctrl && !shift => {
                if !repeat && self.ai.send(&self.settings, &self.model.search.query)? {
                    self.ai_memory.scroll = None;
                    self.ai_memory.released = false;
                    self.model.scroll = usize::MAX;
                    self.host.set("", false);
                    self.query()?;
                }
            }
            VK_A if ctrl && !shift && in_input => {
                self.host.select_all();
                self.model.selection = self.host.read().1;
            }
            // The native edit remains the OS focus owner while buttons have logical focus.
            _ => return Ok(!in_input),
        }
        Ok(true)
    }

    fn ai_key(&mut self, key: u16, (ctrl, shift, repeat): (bool, bool, bool)) -> Result<bool> {
        let index = self.model.index;
        let in_input = index == usize::MAX;
        if key == VK_TAB {
            if !ctrl {
                self.ai_focus(key, shift);
            }
            return Ok(true);
        }
        if matches!(key, VK_C | VK_INSERT) && ctrl && !shift {
            if let Some(text) = chat_view::extract_selection(&self.model) {
                tray_win32::copy_text(self.host.hwnd, &text)?;
                return Ok(true);
            }
            return Ok(!in_input);
        }
        if self
            .model
            .panel
            .get(index)
            .is_some_and(chat_view::Entry::selectable)
        {
            self.ai_transcript_key(key, (ctrl, shift))?;
            return Ok(true);
        }
        self.ai_control_key(key, (ctrl, shift, repeat))
    }

    fn can_open_menu(&self) -> bool {
        let (selection_start, selection_end) = self.host.read().1;
        let search = &self.model.search;
        selection_start == selection_end
            && selection_end >= search.query.encode_utf16().count()
            && search.current().is_some()
    }
    fn enter_action((ctrl, shift): (bool, bool)) -> Action {
        if ctrl && shift {
            Action::Elevate
        } else if ctrl {
            Action::Reveal
        } else {
            Action::Open
        }
    }

    fn search_nav_step(key: u16, (ctrl, shift): (bool, bool)) -> Option<i32> {
        if key == VK_TAB && shift && !ctrl {
            return Some(-1);
        }
        match key {
            VK_UP => Some(-1),
            VK_DOWN => Some(1),
            VK_NEXT => Some(4),
            VK_PRIOR => Some(-4),
            _ => None,
        }
    }

    fn is_menu_trigger(&self, key: u16, (ctrl, shift): (bool, bool)) -> bool {
        key == VK_APPS
            || (key == VK_F10 && shift && !ctrl)
            || (key == VK_RIGHT && !ctrl && !shift && self.can_open_menu())
    }

    fn activate_quick_slot(&mut self, key: u16, now: f64) -> Result<()> {
        let i = usize::from(key - VK_1);
        if i < self.model.search.rows.len() && self.model.search.ready() {
            self.model.search.select(i, true, now);
            self.activate(Action::Open)?;
        }
        Ok(())
    }

    fn search_key(&mut self, key: u16, (ctrl, shift, repeat): (bool, bool, bool)) -> Result<bool> {
        let now = self.now();
        if let Some(delta) = Self::search_nav_step(key, (ctrl, shift)) {
            self.model.search.navigate(delta, now);
            return Ok(true);
        }
        match key {
            VK_TAB if !shift && !ctrl => {
                if !repeat {
                    self.toggle_ai()?;
                }
            }
            _ if self.is_menu_trigger(key, (ctrl, shift)) => {
                if !repeat && !self.model.menu_open() {
                    self.menu();
                }
            }
            VK_RETURN => {
                if !repeat || self.model.search.current().is_some() {
                    self.activate(Self::enter_action((ctrl, shift)))?;
                }
            }
            VK_C if ctrl && shift => self.activate(Action::Copy)?,
            VK_1..=VK_9 if ctrl && !shift => self.activate_quick_slot(key, now)?,
            VK_A if ctrl => self
                .host
                .select(0, self.model.search.query.encode_utf16().count()),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn context_key(&mut self, key: u16, shift: bool) -> Result<bool> {
        let (now, reduced) = (self.now(), self.model.reduced);
        let Some(menu) = &mut self.model.context_menu else {
            return Ok(false);
        };
        match key {
            VK_UP | VK_DOWN | VK_TAB => {
                let delta = if key == VK_UP || shift && key == VK_TAB {
                    -1
                } else {
                    1
                };
                menu.step(delta, now, reduced);
            }
            VK_RETURN | VK_SPACE => {
                if let Some(idx) = menu.focus {
                    let action = menu.items[idx].action;
                    self.run_context_action(action)?;
                }
            }
            VK_ESCAPE => self.model.context_menu = None,
            _ => {}
        }
        Ok(true)
    }

    fn modal_key(&mut self, key: u16, (shift, repeat): (bool, bool)) -> Result<Option<bool>> {
        if self.model.context_menu.is_some() {
            return Ok(Some(self.context_key(key, shift)?));
        }
        if self.model.provider_menu.is_some() {
            return Ok(Some(self.provider_key(key, (shift, repeat))?));
        }
        if self.model.menu_open() {
            return Ok(Some(self.menu_key(key, shift)?));
        }
        Ok(None)
    }

    fn key(&mut self, key: u16, repeat: bool) -> Result<bool> {
        // SAFETY: The key states are for the current UI message queue.
        let (ctrl, shift) = unsafe {
            (
                GetKeyState(VK_CONTROL.into()) < 0,
                GetKeyState(VK_SHIFT.into()) < 0,
            )
        };
        if ctrl && key == VK_TAB {
            return Ok(true);
        }
        if let Some(done) = self.modal_key(key, (shift, repeat))? {
            return Ok(done);
        }
        if key == VK_ESCAPE {
            self.escape()?;
            return Ok(true);
        }
        let in_input = !self.model.ai || self.model.index == usize::MAX;
        if key == VK_BACK && ctrl && !shift && in_input {
            self.host.delete_prev_word();
            self.query()?;
            return Ok(true);
        }
        if key == VK_TAB && !ctrl && !shift && self.model.index == usize::MAX {
            if !repeat {
                self.toggle_ai()?;
            }
            return Ok(true);
        }
        if self.model.ai {
            return self.ai_key(key, (ctrl, shift, repeat));
        }
        self.search_key(key, (ctrl, shift, repeat))
    }
    fn refresh_hover_after_wheel(&mut self, msg: &MSG, now: f64) -> Result<()> {
        let Some((x, y, limit)) = self.surface.as_ref().map(|view| {
            (
                f64::from(msg.pt.x - self.origin.x) / view.scale - 124.,
                f64::from(msg.pt.y - self.origin.y) / view.scale - 16.,
                view.renderer.limit,
            )
        }) else {
            return Ok(());
        };
        self.update_cursor(x, y);
        if y < 65. {
            self.fade_body_hover(now);
            return self.track_header_hover(x >= limit && self.pointer.drag.is_none(), now);
        }
        self.track_header_hover(false, now)?;
        if self.model.ai {
            let hit = chat_view::hit(&self.model, x, y);
            if hit.is_some() && self.model.hover.is_none() {
                self.host.track_leave()?;
            }
            self.model.hover = hit;
            self.model.sync_chat_motion(now);
        } else {
            self.update_result_hover((x, y), now)?;
        }
        Ok(())
    }

    fn scroll_chat_wheel(&mut self, delta: i32, now: f64) -> bool {
        let prev = self.model.scroll;
        let distance = delta
            .saturating_mul(72)
            .saturating_add(self.pointer.wheel_remainder);
        self.pointer.wheel_remainder = distance % 120;
        self.model.scroll = self
            .model
            .scroll
            .saturating_add_signed(-(distance / 120) as isize)
            .min(self.model.max_chat_scroll());
        if self.model.scroll == prev {
            return false;
        }
        self.model.sync_chat_edges(now);
        true
    }

    fn wheel(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let delta = crate::window::coalesce_wheel_delta(self.host.hwnd, msg);
        if delta == 0 || self.model.menu_open() {
            return Ok(false);
        }
        let scrolled = if self.model.ai {
            self.scroll_chat_wheel(delta, now)
        } else {
            let s = &mut self.model.search;
            let offset = (s.scroll - f64::from(delta) / 120. * 48.).clamp(0., s.max_scroll());
            let moved = (offset - s.scroll).abs() > f64::EPSILON;
            if moved {
                s.scroll = offset;
                s.snap_after_scroll(now);
            }
            moved
        };
        if scrolled {
            self.refresh_hover_after_wheel(msg, now)?;
        }
        Ok(scrolled)
    }

    fn track_header_hover(&mut self, on_toggle: bool, now: f64) -> Result<()> {
        let reduced = self.model.reduced;
        if on_toggle && self.model.header_hover.target() <= 0. {
            self.host.track_leave()?;
        }
        let dur = if reduced {
            0.
        } else if on_toggle {
            130.
        } else {
            160.
        };
        self.model
            .header_hover
            .set(if on_toggle { 1. } else { 0. }, now, dur);
        Ok(())
    }

    fn focus_input(&mut self) {
        if self.model.ai {
            self.model.index = usize::MAX;
            self.model.transcript_sel = None;
            self.model.blink_at = self.now();
        }
    }

    fn drag_input(&mut self, message: u32, x: f64) -> Result<()> {
        let Some(view) = &mut self.surface else {
            return Ok(());
        };
        let i = view.renderer.hit(&self.model.search.query, x)?;
        if message == WM_LBUTTONDOWN {
            self.focus_input();
            self.pointer.drag = Some(i);
            if self.visibility.open {
                // SAFETY: Both handles are live on this thread.
                unsafe {
                    SetFocus(self.host.edit);
                    SetCapture(self.host.hwnd);
                }
            }
        }
        self.host.select(self.pointer.drag.unwrap_or(i), i);
        self.model.selection = self.host.read().1;
        Ok(())
    }

    fn open_input_context(&mut self, (x, y): (f64, f64), now: f64) {
        let Some(view) = &self.surface else {
            return;
        };
        let loc = &view.renderer.loc;
        let (text, (s, e)) = self.host.read();
        let items = vec![
            ContextItem {
                action: ContextAction::Copy,
                label: loc.get("spotlight.copy"),
                enabled: s != e,
            },
            ContextItem {
                action: ContextAction::Paste,
                label: loc.get("spotlight.paste"),
                enabled: true,
            },
            ContextItem {
                action: ContextAction::SelectAll,
                label: loc.get("spotlight.selectAll"),
                enabled: !text.is_empty(),
            },
            ContextItem {
                action: ContextAction::ExcludedFolders,
                label: loc.get("spotlight.excludedFolders"),
                enabled: true,
            },
        ];
        let mx = x.clamp(8., 720. - 196.);
        let my = y.clamp(12., 480.);
        self.model.context_menu = Some(ContextMenu::open_at(
            (mx, my),
            items,
            188.,
            (now, self.model.reduced),
        ));
    }

    fn run_context_action(&mut self, action: ContextAction) -> Result<()> {
        self.model.context_menu = None;
        match action {
            ContextAction::Copy => self.host.copy_selection(),
            ContextAction::Paste => {
                self.host.paste_clipboard();
                self.query()?;
            }
            ContextAction::SelectAll => self.host.select_all(),
            ContextAction::ExcludedFolders => self.edit_preferences(None)?,
        }
        Ok(())
    }

    fn context_mouse(&mut self, message: u32, x: f64, y: f64) -> Result<()> {
        let (now, reduced) = (self.now(), self.model.reduced);
        let Some(menu) = &mut self.model.context_menu else {
            return Ok(());
        };
        let hit = menu.hit(x, y);
        self.host.set_cursor(if hit.is_some() {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        });
        match message {
            WM_LBUTTONDOWN if hit.is_some() => {
                menu.set_focus(hit, now, reduced);
                menu.set_pressed(hit, now, reduced);
                // SAFETY: Popup owns capture until release or capture loss.
                unsafe { SetCapture(self.host.hwnd) };
            }
            WM_LBUTTONDOWN | WM_RBUTTONUP if !menu.contains(x, y) => {
                self.model.context_menu = None;
            }
            WM_MOUSEMOVE => menu.set_focus(hit, now, reduced),
            WM_LBUTTONUP => {
                let act = hit
                    .filter(|&i| menu.pressed == Some(i))
                    .map(|i| menu.items[i].action);
                menu.set_pressed(None, now, reduced);
                self.host.release_capture();
                if let Some(action) = act {
                    self.run_context_action(action)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn input_click(&mut self, msg: &MSG, x: f64, now: f64) -> Result<()> {
        let (lt, lx, ly, cnt) = self.pointer.click_streak;
        let near = now - lt < 500. && (msg.pt.x - lx).abs() <= 4 && (msg.pt.y - ly).abs() <= 4;
        if msg.message == WM_LBUTTONDOWN && near && cnt == 2 {
            self.pointer.click_streak = (now, msg.pt.x, msg.pt.y, 0);
            self.focus_input();
            self.host.select_all();
            return Ok(());
        }
        if msg.message == WM_LBUTTONDOWN {
            self.pointer.click_streak = (now, msg.pt.x, msg.pt.y, 1);
        }
        self.drag_input(msg.message, x)
    }

    fn input_mouse(&mut self, msg: &MSG, (x, y): (f64, f64)) -> Result<()> {
        let now = self.now();
        let Some(limit) = self.surface.as_ref().map(|s| s.renderer.limit) else {
            return Ok(());
        };
        let on_toggle = x >= limit && self.pointer.drag.is_none();
        self.fade_body_hover(now);
        self.track_header_hover(on_toggle, now)?;
        if msg.message == WM_RBUTTONUP && x < limit {
            self.focus_input();
            self.open_input_context((x, y), now);
            return Ok(());
        }
        if msg.message == WM_LBUTTONDBLCLK && !on_toggle {
            self.focus_input();
            self.pointer.click_streak = (now, msg.pt.x, msg.pt.y, 2);
            if let Some(view) = &mut self.surface {
                let pos = view.renderer.hit(&self.model.search.query, x)?;
                let (s, e) = win32::word_bounds_utf16(&self.model.search.query, pos);
                self.host.select(s, e);
            }
            return Ok(());
        }
        if on_toggle && msg.message == WM_LBUTTONDOWN {
            self.toggle_ai()?;
            if !self.model.reduced {
                self.model.header_press.snap(1.);
                self.model.header_press.set(0., now, 120.);
            }
        } else if !on_toggle && (msg.message == WM_LBUTTONDOWN || self.pointer.drag.is_some()) {
            self.input_click(msg, x, now)?;
        }
        Ok(())
    }

    fn menu_back_mouse(&mut self, message: u32, (x, y): (f64, f64), now: f64) -> Result<bool> {
        let reduced = self.model.reduced;
        let back = (15.0..47.).contains(&x) && (78.0..110.).contains(&y);
        if back && self.model.menu_back_hover.target() <= 0. {
            self.host.track_leave()?;
        }
        let b_dur = match (reduced, back) {
            (true, _) => 0.,
            (false, true) => 130.,
            (false, false) => 160.,
        };
        self.model
            .menu_back_hover
            .set(if back { 1. } else { 0. }, now, b_dur);
        let p_dur = if reduced { 0. } else { 100. };
        if message == WM_LBUTTONDOWN && back {
            self.model.menu_back_press.set(1., now, p_dur);
            // SAFETY: Capture tracks release of the quick-actions back button.
            unsafe { SetCapture(self.host.hwnd) };
            return Ok(true);
        }
        if message == WM_LBUTTONUP && self.model.menu_back_press.target() > 0. {
            self.host.release_capture();
            self.model.menu_back_press.set(0., now, p_dur);
            if back {
                self.model.close_menu(now);
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn menu_mouse(&mut self, msg: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        let reduced = self.model.reduced;
        self.track_header_hover(false, now)?;
        if self.menu_back_mouse(msg.message, (x, y), now)? {
            return Ok(());
        }
        let row = (y >= view::ACTION_TOP && (10.0..710.).contains(&x))
            .then(|| pixel_bound((y - view::ACTION_TOP) / view::ACTION_ROW) as usize)
            .filter(|&i| i < self.model.menu.len());
        if row.is_some() && self.model.menu_hover.alpha.target() <= 0. {
            self.host.track_leave()?;
        }
        let target = row.map(|i| (layout_count(i) * view::ACTION_ROW, view::ACTION_ROW - 2.));
        self.model.menu_hover.track(target, now, reduced);
        if let Some(i) = row
            && let Some(action) = self.model.menu.get(i).copied()
        {
            self.model.select_action(i, now);
            if msg.message == WM_LBUTTONDOWN {
                self.pointer.pressed_menu_row = Some(i);
                // SAFETY: Popup owns capture until release or capture loss.
                unsafe { SetCapture(self.host.hwnd) };
            } else if msg.message == WM_LBUTTONUP {
                let matched = self.pointer.pressed_menu_row.take() == Some(i);
                self.host.release_capture();
                if matched {
                    self.activate(action)?;
                }
            }
        } else if msg.message == WM_LBUTTONUP && self.pointer.pressed_menu_row.take().is_some() {
            self.host.release_capture();
        }
        Ok(())
    }

    fn result_click(&mut self, message: u32, hit: Option<usize>, now: f64) -> Result<()> {
        if let Some(i) = hit
            && matches!(message, WM_LBUTTONDOWN | WM_RBUTTONUP)
        {
            self.model.search.select(i, true, now);
        }
        match message {
            WM_LBUTTONDOWN if hit.is_some() => {
                self.pointer.pressed_row = hit;
                // SAFETY: Popup owns capture until release or capture loss.
                unsafe { SetCapture(self.host.hwnd) };
            }
            WM_RBUTTONUP if hit.is_some() => self.menu(),
            WM_LBUTTONUP => {
                let pressed = self.pointer.pressed_row.take();
                self.host.release_capture();
                if let Some(i) = hit
                    && pressed == Some(i)
                    && self.model.search.selected == Some(i)
                {
                    self.activate(Action::Open)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn update_result_hover(&mut self, (x, y): (f64, f64), now: f64) -> Result<Option<usize>> {
        let reduced = self.model.reduced;
        let s = &self.model.search;
        let i = pixel_bound((y - 72. + s.scroll) / search::ROW) as usize;
        let right = if s.max_scroll() > 0. { 692. } else { 712. };
        let inside = (8.0..right).contains(&x) && (72.0..512.).contains(&y);
        let hover = (inside && i < s.rows.len() && s.ready()).then_some(i);
        if self.model.hover != hover {
            if hover.is_some() && self.model.hover.is_none() {
                self.host.track_leave()?;
            }
            self.model.hover = hover;
            self.model.hover_at = now;
        }
        let rect = hover.map(|idx| (layout_count(idx) * search::ROW, 54.));
        self.model.result_hover.track(rect, now, reduced);
        Ok(hover)
    }

    fn result_mouse(&mut self, msg: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        self.track_header_hover(false, now)?;
        let hover = self.update_result_hover((x, y), now)?;
        self.result_click(msg.message, hover, now)
    }

    fn finish_chat_press(&mut self, hit: Option<usize>, now: f64) -> Result<()> {
        let pressed = self.model.chat_press.take();
        self.host.release_capture();
        // A streaming response can move or replace controls while pressed.
        if let Some((index, action)) = pressed
            && hit == Some(index)
            && self.ai.buttons.get(index) == Some(&action)
        {
            self.ai_action(index)?;
            if !self.model.reduced
                && action == ai::Button::Providers
                && let Some(menu) = &mut self.model.provider_menu
            {
                menu.open_from_pointer(now);
            }
        }
        Ok(())
    }

    fn select_transcript_word(&mut self, pos: Option<chat_view::TranscriptPos>) {
        if let Some(p) = pos
            && let Some(entry) = self.model.panel.get(p.entry)
        {
            let (s, e) = win32::word_bounds_utf16(&entry.label, p.col);
            self.model.transcript_sel = Some(chat_view::TranscriptSel {
                anchor: chat_view::TranscriptPos {
                    entry: p.entry,
                    col: s,
                },
                caret: chat_view::TranscriptPos {
                    entry: p.entry,
                    col: e,
                },
            });
        }
    }

    fn focus_transcript_message(&mut self, entry: usize) {
        let msg = self.model.panel[entry].msg_index;
        self.model.index = self
            .model
            .panel
            .iter()
            .position(|item| item.msg_index == msg && item.selectable())
            .unwrap_or(entry);
    }

    fn begin_transcript_drag(&mut self, pos: Option<chat_view::TranscriptPos>) {
        // SAFETY: Read the modifier associated with this queued down event.
        let extend = unsafe { GetKeyState(VK_SHIFT.into()) < 0 };
        let old = self.model.transcript_sel;
        self.model.transcript_sel = pos.map(|p| chat_view::TranscriptSel {
            anchor: old.filter(|_| extend).map_or(p, |s| s.anchor),
            caret: p,
        });
        if pos.is_some() {
            self.pointer.flags |= UI_TRANSCRIPT_DRAG;
            if self.visibility.open {
                // SAFETY: Popup owns capture until release or capture loss.
                unsafe { SetCapture(self.host.hwnd) };
            }
        }
    }

    fn transcript_mouse(&mut self, message: u32, (x, y): (f64, f64)) {
        let Some(surface) = &mut self.surface else {
            return;
        };
        let pos = chat_view::hit_transcript(&self.model, &mut surface.renderer.font, (x, y));
        if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK)
            && let Some(p) = pos
        {
            self.focus_transcript_message(p.entry);
        }
        match message {
            WM_LBUTTONDBLCLK => self.select_transcript_word(pos),
            WM_LBUTTONDOWN => self.begin_transcript_drag(pos),
            WM_MOUSEMOVE if self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 => {
                if let Some(p) = pos
                    && let Some(sel) = &mut self.model.transcript_sel
                {
                    sel.caret = p;
                    self.focus_transcript_message(p.entry);
                }
            }
            WM_LBUTTONUP if self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 => {
                self.pointer.flags &= !UI_TRANSCRIPT_DRAG;
                self.host.release_capture();
            }
            _ => {}
        }
    }

    fn chat_mouse(&mut self, msg: &MSG, x: f64, y: f64) -> Result<()> {
        let now = self.now();
        self.track_header_hover(false, now)?;
        if self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 {
            self.transcript_mouse(msg.message, (x, y));
            return Ok(());
        }
        let hit = chat_view::hit(&self.model, x, y);
        if hit.is_some() && self.model.hover.is_none() {
            self.host.track_leave()?;
        }
        self.model.hover = hit;
        match msg.message {
            WM_LBUTTONDBLCLK if hit.is_none() => self.transcript_mouse(msg.message, (x, y)),
            WM_LBUTTONDOWN => {
                if hit.is_none() {
                    self.transcript_mouse(msg.message, (x, y));
                } else {
                    self.model.transcript_sel = None;
                    if let Some(index) = hit {
                        self.model.index = index;
                    }
                    self.model.chat_press =
                        hit.and_then(|index| Some((index, self.ai.buttons.get(index)?.clone())));
                    if self.model.chat_press.is_some() {
                        // SAFETY: This popup owns mouse input until release or capture loss.
                        unsafe { SetCapture(self.host.hwnd) };
                    }
                }
            }
            WM_LBUTTONUP => self.finish_chat_press(hit, now)?,
            _ => {}
        }
        self.model.sync_chat_motion(now);
        Ok(())
    }

    fn provider_mouse(&mut self, message: u32, x: f64, y: f64) -> Result<()> {
        let (now, reduced) = (self.now(), self.model.reduced);
        let Some(menu) = &mut self.model.provider_menu else {
            return Ok(());
        };
        let hit = menu.hit(x, y);
        match message {
            WM_LBUTTONDOWN if hit.is_some() => {
                menu.set_focus(hit, now, reduced);
                menu.set_pressed(hit, now, reduced);
                // SAFETY: Only this popup receives the matching release or capture loss.
                unsafe { SetCapture(self.host.hwnd) };
            }
            WM_LBUTTONDOWN | WM_RBUTTONUP if !menu.contains(x, y) => {
                self.close_providers();
            }
            WM_MOUSEMOVE if hit.is_some() => menu.set_focus(hit, now, reduced),
            WM_LBUTTONUP => {
                let pressed = menu.pressed;
                menu.set_pressed(None, now, reduced);
                self.host.release_capture();
                if let Some(provider) = hit
                    && pressed == Some(provider)
                {
                    self.choose_provider(provider)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn chat_scrollbar_down(&mut self, (x, y): (f64, f64), now: f64) -> bool {
        let Some(track) = chat_view::scrollbar_rect(&self.model) else {
            return false;
        };
        if !(697.0..=714.).contains(&x) || !(track[1]..=track[1] + track[3]).contains(&y) {
            return false;
        }
        let vp = (self.model.transcript_bottom() - self.model.transcript_top()).max(1.);
        let max_s = layout_count(self.model.max_chat_scroll());
        let thumb = view::scrollbar_thumb(track, layout_count(self.model.scroll), vp, vp + max_s);
        let grab = if (thumb[1]..=thumb[1] + thumb[3]).contains(&y) {
            y - thumb[1]
        } else {
            let frac =
                ((y - track[1] - thumb[3] * 0.5) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
            self.model.scroll = pixel_bound((frac * max_s).round()) as usize;
            self.model.sync_chat_edges(now);
            thumb[3] * 0.5
        };
        self.pointer.scroll_drag = Some((1, grab));
        true
    }

    fn search_scrollbar_down(&mut self, (x, y): (f64, f64), now: f64) -> bool {
        if self.model.menu_open() || self.model.search.max_scroll() <= 0. {
            return false;
        }
        let pose = self.motion.sample(now);
        let track = view::search_scrollbar_track(pose.height);
        if !(700.0..=715.).contains(&x) || !(track[1]..=track[1] + track[3]).contains(&y) {
            return false;
        }
        let vp = (pose.height - 80.).clamp(0., search::VIEWPORT);
        let extent = layout_count(self.model.search.rows.len()) * search::ROW;
        let thumb = view::scrollbar_thumb(track, self.model.search.scroll, vp, extent);
        let grab = if (thumb[1]..=thumb[1] + thumb[3]).contains(&y) {
            y - thumb[1]
        } else {
            let frac =
                ((y - track[1] - thumb[3] * 0.5) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
            let max_s = self.model.search.max_scroll();
            self.model.search.scroll = (frac * max_s).clamp(0., max_s);
            self.model.search.snap_after_scroll(now);
            thumb[3] * 0.5
        };
        self.pointer.scroll_drag = Some((0, grab));
        true
    }

    fn try_scrollbar_down(&mut self, pos: (f64, f64), now: f64) -> bool {
        let hit = if self.model.ai {
            self.chat_scrollbar_down(pos, now)
        } else {
            self.search_scrollbar_down(pos, now)
        };
        if hit {
            // SAFETY: Popup owns capture until release or capture loss.
            unsafe { SetCapture(self.host.hwnd) };
        }
        hit
    }

    fn drag_scrollbar(&mut self, y: f64, now: f64) {
        let Some((kind, grab)) = self.pointer.scroll_drag else {
            return;
        };
        if kind == 1 {
            if let Some(track) = chat_view::scrollbar_rect(&self.model) {
                let vp = (self.model.transcript_bottom() - self.model.transcript_top()).max(1.);
                let max_s = layout_count(self.model.max_chat_scroll());
                let thumb =
                    view::scrollbar_thumb(track, layout_count(self.model.scroll), vp, vp + max_s);
                let frac = ((y - grab - track[1]) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
                self.model.scroll = pixel_bound((frac * max_s).round()) as usize;
                self.model.sync_chat_edges(now);
            }
        } else {
            let pose = self.motion.sample(now);
            let track = view::search_scrollbar_track(pose.height);
            let vp = (pose.height - 80.).clamp(0., search::VIEWPORT);
            let extent = layout_count(self.model.search.rows.len()) * search::ROW;
            let thumb = view::scrollbar_thumb(track, self.model.search.scroll, vp, extent);
            let frac = ((y - grab - track[1]) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
            let max_s = self.model.search.max_scroll();
            self.model.search.scroll = (frac * max_s).clamp(0., max_s);
            self.model.search.snap_after_scroll(now);
        }
    }

    fn chat_cursor(&self, x: f64, y: f64) -> CursorKind {
        let on_bar = chat_view::scrollbar_rect(&self.model)
            .is_some_and(|t| (697.0..=714.).contains(&x) && (t[1]..=t[1] + t[3]).contains(&y));
        if chat_view::hit(&self.model, x, y).is_some() || on_bar {
            return CursorKind::Hand;
        }
        let in_clip = (self.model.transcript_top()..self.model.transcript_bottom()).contains(&y);
        let on_text = in_clip
            && self.model.panel.iter().any(|e| {
                let r = e.position(self.model.scroll);
                e.selectable()
                    && (r[0]..r[0] + r[2]).contains(&x)
                    && (r[1]..r[1] + r[3]).contains(&y)
            });
        if on_text {
            CursorKind::IBeam
        } else {
            CursorKind::Arrow
        }
    }

    fn update_cursor(&self, x: f64, y: f64) {
        let limit = self.surface.as_ref().map_or(620., |s| s.renderer.limit);
        let kind = if y < 65. {
            if x < limit {
                CursorKind::IBeam
            } else {
                CursorKind::Hand
            }
        } else if self.model.ai {
            self.chat_cursor(x, y)
        } else if self.model.menu_open() {
            let on_back = (15.0..47.).contains(&x) && (78.0..110.).contains(&y);
            let idx = pixel_bound((y - view::ACTION_TOP) / view::ACTION_ROW) as usize;
            let on_row =
                y >= view::ACTION_TOP && (10.0..710.).contains(&x) && idx < self.model.menu.len();
            if on_back || on_row {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            }
        } else if self.model.search.ready()
            && !self.model.search.rows.is_empty()
            && (72.0..512.).contains(&y)
            && (8.0..715.).contains(&x)
        {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        };
        self.host.set_cursor(kind);
    }

    fn route_body_mouse(&mut self, msg: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        if self.model.chat_press.is_some() || self.pointer.flags & UI_TRANSCRIPT_DRAG != 0 {
            return self.chat_mouse(msg, x, y);
        }
        if self.model.menu_back_press.target() > 0. || self.pointer.pressed_menu_row.is_some() {
            return self.menu_mouse(msg, (x, y), now);
        }
        if self.pointer.pressed_row.is_some() {
            return self.result_mouse(msg, (x, y), now);
        }
        if y < 65. || self.pointer.drag.is_some() {
            return self.input_mouse(msg, (x, y));
        }
        if self.model.ai {
            self.chat_mouse(msg, x, y)
        } else if self.model.menu_open() {
            self.menu_mouse(msg, (x, y), now)
        } else {
            self.result_mouse(msg, (x, y), now)
        }
    }

    fn normalize_mouse_event(&self, msg: &MSG, (x, y): (f64, f64), limit: f64) -> MSG {
        // CS_DBLCLKS replaces the second down. Only text selections need the distinct message.
        let mut pointer = *msg;
        if pointer.message == WM_LBUTTONDBLCLK {
            let input_text = y < 65. && x < limit;
            let transcript = self.model.ai
                && y >= 65.
                && chat_view::hit(&self.model, x, y).is_none()
                && chat_view::scrollbar_rect(&self.model).is_none_or(|[left, _, _, _]| x < left);
            if self.model.context_menu.is_some()
                || self.model.provider_menu.is_some()
                || !(input_text || transcript)
            {
                pointer.message = WM_LBUTTONDOWN;
            }
        }
        pointer
    }

    fn handle_drag_mouse(&mut self, message: u32, (x, y): (f64, f64), now: f64) -> Result<bool> {
        if self.pointer.scroll_drag.is_some() {
            self.drag_scrollbar(y, now);
            if message == WM_LBUTTONUP {
                self.pointer.scroll_drag = None;
                self.host.release_capture();
            }
            return Ok(true);
        }
        if message == WM_LBUTTONUP && self.pointer.drag.is_some() {
            self.drag_input(WM_LBUTTONUP, x)?;
            self.pointer.drag = None;
            self.host.release_capture();
            return Ok(true);
        }
        Ok(message == WM_LBUTTONDOWN && self.try_scrollbar_down((x, y), now))
    }

    fn hover_snapshot(&self) -> HoverSnapshot {
        let m = &self.model;
        HoverSnapshot {
            hover: m.hover,
            header_target: m.header_hover.target().to_bits(),
            menu_back_target: m.menu_back_hover.target().to_bits(),
            result_hover: (
                m.result_hover.alpha.target().to_bits(),
                m.result_hover.y.target().to_bits(),
            ),
            menu_hover: (
                m.menu_hover.alpha.target().to_bits(),
                m.menu_hover.y.target().to_bits(),
            ),
            index: m.index,
            context_focus: m.context_menu.as_ref().and_then(|c| c.focus),
            provider_focus: m.provider_menu.as_ref().and_then(|p| p.focus),
            chat_scroll: m.scroll,
            search_scroll: m.search.scroll.to_bits(),
            transcript_sel: m
                .transcript_sel
                .map(|s| (s.anchor.entry, s.anchor.col, s.caret.entry, s.caret.col)),
        }
    }

    fn dispatch_mouse(&mut self, pointer: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        if self.model.context_menu.is_some() {
            return self.context_mouse(pointer.message, x, y);
        }
        if self.model.provider_menu.is_some() {
            return self.provider_mouse(pointer.message, x, y);
        }
        if self.handle_drag_mouse(pointer.message, (x, y), now)? {
            return Ok(());
        }
        self.update_cursor(x, y);
        self.route_body_mouse(pointer, (x, y), now)
    }

    fn mouse(&mut self, msg: &MSG) -> Result<bool> {
        let now = self.now();
        let Some(view) = &self.surface else {
            return Ok(false);
        };
        let x = f64::from(msg.pt.x - self.origin.x) / view.scale - 124.;
        let y = f64::from(msg.pt.y - self.origin.y) / view.scale - 16.;
        let pointer = self.normalize_mouse_event(msg, (x, y), view.renderer.limit);
        if pointer.message == WM_MOUSEWHEEL
            && self.model.context_menu.is_none()
            && self.model.provider_menu.is_none()
        {
            return self.wheel(&pointer, now);
        }
        if pointer.message == WM_MOUSEMOVE {
            let before = self.hover_snapshot();
            self.dispatch_mouse(&pointer, (x, y), now)?;
            return Ok(self.pointer.drag.is_some() || self.hover_snapshot() != before);
        }
        self.dispatch_mouse(&pointer, (x, y), now)?;
        Ok(true)
    }
    fn keys(&mut self) -> Result<()> {
        let mut events = Vec::new();
        self.host.keys.drain_into(&mut events, 64);
        for event in events {
            match event {
                ShellEvent::SpotlightKeyAction { action: 2 } => self.toggle()?,
                ShellEvent::SpotlightKeyAction { action: 3 } if !self.host.composing() => {
                    self.escape()?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn composition(&mut self) -> Result<()> {
        let active = self.host.composing();
        self.host
            .configure(self.settings.enable_spotlight.then_some(!active))?;
        if !active && self.model.search.query != self.host.read().0 {
            self.query()?;
        }
        Ok(())
    }

    fn capture_lost(&mut self) {
        if !self.host.captured() {
            let (now, reduced) = (self.now(), self.model.reduced);
            let dur = if reduced { 0. } else { 100. };
            self.pointer.clear_active();
            self.model.chat_press = None;
            self.model.menu_back_press.set(0., now, dur);
            self.model.header_press.set(0., now, dur);
            if let Some(menu) = &mut self.model.provider_menu {
                menu.set_pressed(None, now, reduced);
            }
            if let Some(menu) = &mut self.model.context_menu {
                menu.set_pressed(None, now, reduced);
            }
            if self.model.ai {
                self.model.sync_chat_motion(now);
            }
        }
    }

    fn editor_input(&mut self, msg: &MSG) -> Result<Option<bool>> {
        match msg.message {
            CAPTURE_LOST => {
                self.capture_lost();
                return Ok(Some(true));
            }
            super::WM_MOUSELEAVE => self.fade_hover(self.now()),
            COMPOSITION => self.composition()?,
            INPUT | WM_KEYUP | WM_KEYDOWN if self.host.composing() => return Ok(Some(false)),
            WM_KEYDOWN => {
                // EN_CHANGE is posted by the native editor. A fast Enter can
                // already be queued ahead of that notification.
                if self.host.read().0 != self.model.search.query {
                    self.query()?;
                }
                if !self.key(u16::try_from(msg.wParam)?, msg.lParam & (1 << 30) != 0)? {
                    return Ok(Some(false));
                }
            }
            INPUT | WM_KEYUP => {
                let (query, selection) = self.host.read();
                if self.model.search.query != query {
                    self.query()?;
                } else if self.model.selection == selection {
                    return Ok(Some(msg.message == INPUT));
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_RBUTTONUP | WM_MOUSEMOVE
            | WM_MOUSEWHEEL => {
                if !self.mouse(msg)? {
                    return Ok(Some(true));
                }
            }
            _ => return Ok(Some(false)),
        }
        Ok(None)
    }

    fn dispatch(&mut self, msg: &MSG) -> Result<Option<bool>> {
        match msg.message {
            WM_HOTKEY if msg.wParam == HOTKEY as usize => self.toggle()?,
            KEYS => self.keys()?,
            WAKE => self.replies()?,
            GLASS_FRAME => {
                if let (Some(worker), Some(surface)) = (&self.glass.worker, &mut self.surface)
                    && let Some((plate, _)) = worker.receive()
                {
                    surface.renderer.set_glass(Some(plate));
                }
            }
            WM_TIMER if msg.wParam == AI_MEMORY_TIMER => {
                self.release_hidden_ai_transcript();
                return Ok(Some(true));
            }
            _ if !self.visibility.open => return Ok(Some(false)),
            WM_TIMER if msg.wParam == 1 => {}
            SCALE => self.sync_surface()?,
            DISMISS => self.close()?,
            LOST => {
                // SAFETY: Deactivation is deferred. A new activation can supersede it.
                if !self.launch.dialog && unsafe { GetForegroundWindow() } != self.host.hwnd {
                    self.close()?;
                }
            }
            _ if self.visibility.closing || self.launch.dialog => return Ok(Some(false)),
            _ => return self.editor_input(msg),
        }
        Ok(None)
    }

    /// Route before `TranslateMessage`. False means dispatch to the native control as usual.
    pub fn handle_message(&mut self, msg: &MSG) -> Result<bool> {
        let now = self.now();
        if let (Some(editor), Some(surface)) = (&mut self.editor, &self.surface)
            && editor.owns(msg.hwnd)
        {
            match editor.handle(msg, &surface.renderer.loc, now)? {
                preferences::Outcome::Dispatch => return Ok(false),
                preferences::Outcome::Handled => return Ok(true),
                preferences::Outcome::Done(change) => self.preferences(change)?,
            }
            return Ok(true);
        }
        if msg.hwnd != self.host.hwnd && msg.hwnd != self.host.edit {
            return Ok(false);
        }
        if let Some(handled) = self.dispatch(msg)? {
            return Ok(handled);
        }
        if self.visibility.open && !self.visibility.closing && msg.message != WM_TIMER {
            let selection = self.host.read().1;
            if self.model.selection != selection {
                self.model.blink_at = now;
                self.model.selection = selection;
            }
        }
        self.draw()?;
        Ok(true)
    }

    fn restore_draft(&self) {
        if self.model.ai && !self.ai.draft.is_empty() && self.host.read().0.is_empty() {
            self.host.set(&self.ai.draft, false);
        }
    }

    fn action_scroll(&self, button: &ai::Button) -> usize {
        use ai::Button;
        match button {
            Button::Load(_) | Button::Older(_) | Button::Latest | Button::CloseHistory => {
                usize::MAX
            }
            Button::Providers
            | Button::Copy
            | Button::CopyMessage(_)
            | Button::Stop(_)
            | Button::RefreshBalance => self.model.scroll,
            _ => 0,
        }
    }

    fn ai_action(&mut self, i: usize) -> Result<()> {
        let Some(button) = self.ai.buttons.get(i).cloned() else {
            return Ok(());
        };
        let scroll = self.action_scroll(&button);
        self.model.chat_copied = None;
        self.model.hover = None;
        self.ai.draft.clone_from(&self.model.search.query);
        if button == ai::Button::Back {
            return self.toggle_ai();
        }
        let is_providers = button == ai::Button::Providers;
        let is_copy = button == ai::Button::Copy;
        let is_prompt = matches!(button, ai::Button::Prompt(_));
        self.activate_chat(button)?;
        let now = self.now();
        if is_providers {
            let dur = if self.model.reduced { 0. } else { 180. };
            self.model.chat_motion.chevron.set(1., now, dur);
        } else if is_copy {
            self.model.chat_motion.toolbar_copied = Some(now + 1800.);
        }
        self.restore_draft();
        self.model.index = usize::MAX;
        self.model.scroll = scroll;
        self.query()?;
        if is_prompt && !self.model.reduced {
            self.model.prompt_reveal_at = Some(now);
        }
        Ok(())
    }

    fn stop_reply(&mut self, request: u64) -> Result<()> {
        if self.ai.active_request() == Some(request) {
            self.ai.cancel()?;
        }
        Ok(())
    }

    fn clear_ai_memory(&mut self) {
        self.ai_memory.scroll = None;
        self.ai_memory.released = false;
    }

    fn open_or_reset_chat(&mut self, id: Option<&str>) -> Result<()> {
        self.clear_transcript_interaction();
        self.clear_ai_memory();
        if let Some(chat_id) = id {
            self.ai.request_load(chat_id, 0)?;
        } else {
            self.ai.new_chat(&self.settings)?;
            self.host.set("", false);
        }
        Ok(())
    }

    fn copy_chat_conversation(&mut self) -> Result<()> {
        if let Some(text) = self.ai.request_conversation()? {
            self.copy_chat_text(&text)?;
        }
        Ok(())
    }

    fn copy_chat_text(&mut self, text: &str) -> Result<()> {
        tray_win32::copy_text(self.host.hwnd, text)?;
        self.ai.set_status("spotlight.ai.copied");
        Ok(())
    }

    fn copy_chat_message(&mut self, global: usize) -> Result<()> {
        if let Some(text) = self.ai.message_content(global) {
            tray_win32::copy_text(self.host.hwnd, text)?;
            self.model.chat_copied = Some((global, self.now() + 1800.));
        }
        Ok(())
    }

    fn delete_chat(&mut self, id: &str) -> Result<()> {
        self.ai_memory.scroll = None;
        let selected = self.ai.id == id;
        self.ai.request_delete(id)?;
        if selected {
            self.host.set("", false);
            self.model.search.query.clear();
        }
        Ok(())
    }

    fn activate_chat(&mut self, button: ai::Button) -> Result<()> {
        use ai::Button;
        if matches!(
            button,
            Button::CloseHistory | Button::History(_) | Button::Delete(_)
        ) {
            self.clear_transcript_interaction();
        }
        match button {
            Button::CloseHistory => self.ai.close_history(),
            Button::RefreshBalance => self.ai.refresh_balance(&self.settings)?,
            Button::Providers => {
                self.model.provider_menu =
                    Some(ai::ProviderMenu::new(&self.settings, self.model.brand));
            }
            Button::Stop(request) => self.stop_reply(request)?,
            Button::New => self.open_or_reset_chat(None)?,
            Button::Copy => self.copy_chat_conversation()?,
            Button::CopyMessage(global) => self.copy_chat_message(global)?,
            Button::History(start) => self.ai.request_history(start)?,
            Button::Load(id) => self.open_or_reset_chat(Some(&id))?,
            Button::Older(before) => self.ai.older(before)?,
            Button::Latest => {
                self.ai.invalidate_history_requests();
                self.ai.latest();
            }
            Button::Delete(id) => self.delete_chat(&id)?,
            Button::Prompt(value) => self.host.set(&value, false),
            Button::Back | Button::None => {}
        }
        Ok(())
    }
    pub fn shutdown(mut self) -> Result<()> {
        self.cancel_ai_transcript_release();
        self.glass.worker.take();
        self.worker.take();
        self.ai.shutdown()
    }
}
#[path = "spotlight_ai.rs"]
mod ai;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_clear_invalidates_replies_and_only_removes_usage() -> Result<()> {
        use std::{
            fs,
            time::{Duration, SystemTime, UNIX_EPOCH},
        };
        let profile = std::env::temp_dir().join(format!(
            "spotlight-clear-{}",
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&profile)?;
        let usage = profile.join("spotlight-usage.json");
        fs::write(&usage, "{}")?;
        let keep = profile.join("keep.txt");
        fs::write(&keep, "fixture")?;
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut popup = Spotlight::new(std::ptr::null_mut(), profile.clone(), &settings, true)?;
        popup.host.set("fixture", false);
        popup.launch.restore = Some(("fixture".into(), 0.));
        let g = popup.model.search.begin("fixture".into(), 0.);
        popup.model.search.pending = true;
        popup.clear_history()?;
        let start = Instant::now();
        let result = loop {
            assert!(start.elapsed() < Duration::from_secs(5));
            if !popup
                .worker
                .as_ref()
                .unwrap()
                .replies
                .wait_non_empty(Duration::from_millis(100))
            {
                continue;
            }
            popup.replies()?;
            if let Some(ok) = popup.next_history_clear() {
                break ok;
            }
        };
        assert!(result && keep.is_file() && !usage.exists());
        assert!(popup.launch.restore.is_none() && popup.host.read().0.is_empty());
        assert!(!popup.model.search.pending && popup.model.search.query.is_empty());
        assert!(
            !popup
                .model
                .search
                .publish((g, vec![]), Some(SearchCompleteness::Complete), 10.)
        );
        popup.shutdown()?;
        fs::remove_file(keep)?;
        fs::remove_dir(profile)?;
        Ok(())
    }
    #[test]
    fn ai_click_requires_the_same_action_on_press_and_release() -> Result<()> {
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut popup =
            Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
        popup.model.ai = true;
        popup.model.panel.push(chat_view::Entry::simple(
            chat_view::Style::Prompt,
            "Test".into(),
            [25., 151., 140., 32.],
        ));
        popup.ai.buttons.push(ai::Button::Prompt("first".into()));
        let down = MSG {
            message: WM_LBUTTONDOWN,
            ..Default::default()
        };
        let up = MSG {
            message: WM_LBUTTONUP,
            ..Default::default()
        };
        popup.chat_mouse(&down, 55., 165.)?;
        popup.ai.buttons[0] = ai::Button::Prompt("next".into());
        popup.chat_mouse(&up, 55., 165.)?;
        assert!(popup.host.read().0.is_empty());
        popup.chat_mouse(&down, 55., 165.)?;
        popup.chat_mouse(&up, 500., 165.)?;
        assert!(popup.host.read().0.is_empty());
        popup.chat_mouse(&down, 55., 165.)?;
        popup.chat_mouse(&up, 55., 165.)?;
        assert_eq!(popup.host.read().0, "next");
        popup.shutdown()
    }

    #[test]
    fn only_pointer_activation_with_motion_enabled_animates_providers() -> Result<()> {
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut popup =
            Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, false)?;
        popup.model.ai = true;
        popup.ai.buttons.push(ai::Button::Providers);
        popup.model.panel.push(chat_view::Entry::simple(
            chat_view::Style::Provider,
            "Provider".into(),
            [67., 85., 150., 32.],
        ));
        popup.ai_action(0)?;
        assert!(!popup.model.provider_menu.as_ref().unwrap().moving());
        popup.close_providers();
        for reduced in [false, true] {
            popup.model.reduced = reduced;
            for message in [WM_LBUTTONDOWN, WM_LBUTTONUP] {
                let msg = MSG {
                    message,
                    ..Default::default()
                };
                popup.chat_mouse(&msg, 100., 104.)?;
            }
            assert_eq!(
                popup.model.provider_menu.as_ref().unwrap().moving(),
                !reduced
            );
            popup.close_providers();
        }
        popup.shutdown()
    }

    #[test]
    fn provider_popup_owns_keyboard_and_requires_matching_clicks() -> Result<()> {
        use vnotch_core::spotlight::AiProvider;
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            spotlight_gemini_api_key: Some("fixture".into()),
            spotlight_gemini_model: "gemini-test".into(),
            ..Default::default()
        };
        let mut popup =
            Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
        popup.model.ai = true;
        popup.host.set("draft", false);
        popup.ai.buttons.push(ai::Button::Providers);
        popup.ai_action(0)?;
        popup.provider_mouse(WM_LBUTTONDOWN, 100., 186.)?;
        popup.provider_mouse(WM_LBUTTONUP, 100., 143.)?;
        assert!(popup.model.provider_menu.is_some());
        popup.provider_mouse(WM_LBUTTONDOWN, 510., 219.)?;
        assert!(popup.model.provider_menu.is_none());
        assert_eq!(popup.model.index, 0);
        popup.ai_action(0)?;
        assert!(popup.key(VK_TAB, false)?);
        assert!(popup.model.ai && popup.model.provider_menu.is_some());
        assert!(popup.key(VK_RETURN, false)?);
        assert!(popup.model.provider_menu.is_none());
        assert_eq!(popup.host.read().0, "draft");
        assert_eq!(
            popup.settings.spotlight_ai_provider,
            AiProvider::OpenAi.as_str()
        );
        let mut view = view::View::new(96, "en")?;
        popup
            .ai
            .panel(&mut popup.model, &view.loc, (&mut view.font, view.scale))?;
        assert_eq!(popup.model.brand, Some(AiProvider::Gemini));
        popup.shutdown()
    }

    #[test]
    fn ime_owns_keys_until_synchronous_end_even_with_queued_notifications() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SendMessageW, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION,
        };
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut popup =
            Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
        popup.visibility.open = true;
        popup.model.ai = true;
        let hwnd = popup.host.edit;
        let key = |code: u16| MSG {
            hwnd,
            message: WM_KEYDOWN,
            wParam: code.into(),
            ..Default::default()
        };
        // SAFETY: The test owns this live EDIT on the current thread.
        unsafe { SendMessageW(hwnd, WM_IME_STARTCOMPOSITION, 0, 0) };
        assert!(!popup.handle_message(&key(VK_RETURN))?);
        assert!(!popup.handle_message(&key(VK_ESCAPE))?);
        popup.composition()?;
        popup.host.set("Thử e\u{301} مرحبا 日 🌱", false);
        // SAFETY: Deliver commit before the queued owner notification.
        unsafe { SendMessageW(hwnd, WM_IME_ENDCOMPOSITION, 0, 0) };
        assert!(popup.handle_message(&key(VK_DOWN))?);
        assert_eq!(popup.ai.draft, "Thử e\u{301} مرحبا 日 🌱");
        assert!(!popup.visibility.closing);
        popup.shutdown()
    }

    #[test]
    fn closing_chat_resets_toolbar_focus_before_reverse_and_keeps_pending_input() -> Result<()> {
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut popup =
            Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
        popup.visibility.open = true;
        popup.model.ai = true;
        popup.model.reduced = false;
        popup.host.set("Thử e\u{301} مرحبا 日 🌱", false);
        let mut view = View::new(120, "ar")?;
        popup
            .ai
            .panel(&mut popup.model, &view.loc, (&mut view.font, view.scale))?;
        popup.ai_focus(VK_DOWN, false);
        popup.ai_focus(VK_DOWN, false);
        popup.close()?;
        assert!(popup.visibility.closing);
        assert_eq!(popup.ai.draft, "Thử e\u{301} مرحبا 日 🌱");
        popup.ai_focus(VK_DOWN, false);
        popup.ai_focus(VK_DOWN, false);
        assert!(popup.ai_key(VK_SPACE, (false, false, false))?);
        assert!(popup.model.provider_menu.is_some());
        assert_eq!(popup.host.read().0, popup.ai.draft);
        popup.close_providers();
        popup.model.index = usize::MAX;
        popup.model.search.query = popup.ai.draft.clone();
        assert!(popup.ai_key(VK_A, (true, false, false))?);
        assert_eq!(
            popup.host.read().1,
            (0, popup.ai.draft.encode_utf16().count())
        );
        popup.shutdown()
    }

    #[test]
    fn lost_capture_and_mouse_leave_clear_pointer_state() -> Result<()> {
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut popup =
            Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
        popup.visibility.open = true;
        popup.pointer.drag = Some(3);
        popup.model.hover = Some(1);
        for message in [CAPTURE_LOST, super::super::WM_MOUSELEAVE] {
            assert!(popup.handle_message(&MSG {
                hwnd: popup.host.hwnd,
                message,
                ..Default::default()
            })?);
        }
        assert!(popup.pointer.drag.is_none() && popup.model.hover.is_none());
        popup.shutdown()
    }

    #[test]
    fn result_hover_glide_and_leave_settle_cleanly_to_idle() -> Result<()> {
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut popup =
            Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, false)?;
        let g = popup.model.search.begin("a".into(), 0.);
        let rows = vec![
            Item::new("1", Kind::Application, "One", "one"),
            Item::new("2", Kind::Application, "Two", "two"),
        ];
        popup
            .model
            .search
            .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
        let mv = MSG {
            message: WM_MOUSEMOVE,
            ..Default::default()
        };
        popup.result_mouse(&mv, (100., 90.), 500.)?;
        assert!(popup.animating(540.));
        popup.result_mouse(&mv, (100., 150.), 650.)?;
        assert!(popup.animating(720.) && popup.model.result_hover.y.value(720.) > 0.);
        popup.fade_hover(850.);
        assert!(popup.animating(920.));
        assert!(!popup.animating(1100.));
        popup.shutdown()
    }
    #[test]
    fn park_releases_surface_and_rejects_late_callbacks() -> Result<()> {
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut host = Spotlight::new(std::ptr::null_mut(), std::env::temp_dir(), &settings, true)?;
        let mut previous = 0;
        let motion = Motion::open(0., 66., None, false);
        for (step, dpi) in [96, 120, 144, 96, 144, 120].into_iter().enumerate() {
            let mut view = View::new(dpi, "vi")?;
            let now = step as f64 * 75.;
            let p = motion.sample(now);
            view.draw(&host.model, p, now)?;
            let size = SIZE {
                cx: view.image.width() as i32,
                cy: view.image.height() as i32,
            };
            host.surface = Some(Surface::allocate_surface(view, size, dpi)?);
            host.visibility.open = true;
            let g = host.model.search.begin("fixture".into(), now);
            assert!(g > previous);
            previous = g;
            let session = host.visibility.id;
            host.close()?;
            host.confirm(session, true)?;
            assert!(host.surface.is_none() && !host.visibility.open);
            assert!(matches!(host.next_event(), Some(Event::Closed)));
            assert!(!host.model.search.publish(
                (g, vec![]),
                Some(SearchCompleteness::Complete),
                now + 10.
            ));
            assert!(host.worker.is_none());
        }
        host.shutdown()
    }

    fn test_popup(reduced: bool) -> Result<Spotlight> {
        let settings = NotchSettings {
            enable_spotlight: false,
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            spotlight_default_ai: true,
            ..Default::default()
        };
        Spotlight::new(
            std::ptr::null_mut(),
            std::env::temp_dir(),
            &settings,
            reduced,
        )
    }

    #[test]
    fn ai_memory_releases_when_hidden_skips_inflight_and_restores_scroll() -> Result<()> {
        use vnotch_core::spotlight::SpotlightAiMessage;
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        popup.visibility.open = true;
        popup.model.ai = true;
        for i in 0..24 {
            popup
                .ai
                .messages
                .push(SpotlightAiMessage::new("assistant", format!("Line {i}")));
        }
        popup.sync_ai_panel(10.)?;
        popup.model.scroll = 80;
        popup.hide(false)?;
        assert!(popup.ai_memory.timer && !popup.ai_memory.released);
        popup.release_hidden_ai_transcript();
        assert!(popup.ai_memory.released && !popup.ai_memory.timer);
        assert!(popup.ai.buttons.is_empty() && popup.model.panel.is_empty());
        popup.sync_surface()?;
        popup.visibility.open = true;
        popup.model.ai = true;
        popup.sync_ai_panel(20.)?;
        assert_eq!(popup.model.scroll, 80);
        assert!(!popup.ai_memory.released && !popup.ai.buttons.is_empty());
        popup.shutdown()
    }

    #[test]
    fn pin_feedback_delays_refresh_and_failed_launch_removes_row() -> Result<()> {
        let mut popup = test_popup(false)?;
        popup.sync_surface()?;
        popup.visibility.open = true;
        let g = popup.model.search.begin("calc".into(), 0.);
        let rows = vec![
            Item::new("1", Kind::Application, "Calc", r"C:\Calc.exe"),
            Item::new("2", Kind::Application, "Notes", r"C:\Notes.exe"),
        ];
        popup
            .model
            .search
            .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
        popup.handle_pin_reply((r"C:\Calc.exe".into(), true), 100.)?;
        assert!(popup.model.search.rows[0].is_pinned);
        assert!(popup.animating(200.));
        assert_eq!(popup.model.pin_feedback.as_ref().unwrap().duration, 240.);
        popup.launch.launching = Some(r"C:\Calc.exe".into());
        popup.handle_launch_reply((false, false, "Calc".into()), 500.)?;
        assert_eq!(popup.model.search.rows.len(), 1);
        assert_eq!(popup.model.search.rows[0].id, "2");
        assert!(popup.shake >= 0.);
        popup.shutdown()
    }

    #[test]
    fn ai_memory_skips_release_while_request_is_inflight() -> Result<()> {
        use vnotch_core::spotlight::SpotlightAiMessage;
        let mut popup = test_popup(true)?;
        popup
            .ai
            .messages
            .push(SpotlightAiMessage::new("user", "Hi"));
        popup.ai.buttons.push(ai::Button::Copy);
        popup.ai.mark_running_for_test(99);
        popup.schedule_ai_transcript_release();
        assert!(popup.ai_memory.timer);
        popup.release_hidden_ai_transcript();
        assert!(!popup.ai_memory.released && !popup.ai.buttons.is_empty());
        popup.ai.cancel()?;
        popup.release_hidden_ai_transcript();
        assert!(popup.ai_memory.released && popup.ai.buttons.is_empty());
        popup.shutdown()
    }

    #[test]
    fn reply_icon_hydrates_row_when_icon_path_is_none() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.visibility.open = true;
        let gen_id = popup.model.search.begin("exp".into(), 0.);
        let rows = vec![
            Item::new(
                "app",
                Kind::Application,
                "Explorer",
                r"C:\Windows\explorer.exe",
            ),
            Item::new("doc", Kind::File, "Notes.txt", r"C:\Notes.txt"),
        ];
        popup.accept_rows((gen_id, rows), Some(SearchCompleteness::Complete), 10.)?;
        let bmp = image::RgbaImage::from_pixel(4, 4, image::Rgba([40, 180, 90, 255]));
        popup.reply(
            Reply::Icon(gen_id, r"C:\Windows\explorer.exe".into(), bmp.clone()),
            20.,
        )?;
        popup.reply(Reply::Icon(gen_id, r"C:\Notes.txt".into(), bmp), 20.)?;
        assert!(popup.model.icons.contains_key(r"C:\Windows\explorer.exe"));
        assert!(!popup.model.icons.contains_key(r"C:\Notes.txt"));
        popup.shutdown()
    }

    #[test]
    fn sync_ai_panel_drives_chat_motion_and_open_snapshot_hooks() -> Result<()> {
        let mut popup = test_popup(false)?;
        popup.sync_surface()?;
        popup.visibility.open = true;
        popup.model.ai = true;
        popup.sync_ai_panel(10.)?;
        assert!(popup.model.chat_motion.nav[1].mark_w.value_quad(10.) > 0.);
        popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
        assert!(popup.glass.open_snapshot.is_some());
        assert!(!popup.morphs_from_notch());
        popup.set_notch(Some(Notch {
            bounds: RECT {
                left: 0,
                top: 0,
                right: 200,
                bottom: 32,
            },
            top: 0.,
            bottom: 14.,
        }));
        assert!(popup.morphs_from_notch());
        popup.shutdown()
    }

    #[test]
    fn quick_actions_require_a_fresh_open_and_matching_back_press() -> Result<()> {
        let mut popup = test_popup(true)?;
        let generation = popup.model.search.begin("one".into(), 0.);
        let item = Item::new("1", Kind::Application, "One", "one");
        popup.model.search.publish(
            (generation, vec![item]),
            Some(SearchCompleteness::Complete),
            10.,
        );
        popup.model.search.select(0, false, 12.);
        for (key, shift) in [(VK_APPS, false), (VK_F10, true)] {
            assert!(popup.search_key(key, (false, shift, true))?);
            assert!(!popup.model.menu_open());
        }
        popup.search_key(VK_APPS, (false, false, false))?;
        assert!(popup.model.menu_open());
        popup.menu_back_mouse(WM_LBUTTONUP, (30., 95.), 20.)?;
        assert!(popup.model.menu_open());
        popup.menu_back_mouse(WM_LBUTTONDOWN, (30., 95.), 30.)?;
        popup.menu_back_mouse(WM_LBUTTONUP, (90., 95.), 40.)?;
        assert!(popup.model.menu_open());
        popup.menu_back_mouse(WM_LBUTTONDOWN, (30., 95.), 50.)?;
        popup.menu_back_mouse(WM_LBUTTONUP, (30., 95.), 60.)?;
        assert!(!popup.model.menu_open());
        popup.shutdown()
    }

    #[test]
    fn ai_navigation_visits_each_response_once_and_returns_focus_to_input() -> Result<()> {
        use chat_view::{Entry, Style};
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        let model = &mut popup.model;
        model.ai = true;
        model.focus = true;
        model.index = usize::MAX;
        for (style, text, message) in [
            (Style::Copy(false), "", None),
            (Style::MessageCopy(4), "copy", Some(4)),
            (Style::Assistant, "a🌱b", Some(4)),
            (Style::CodeLine, "let x", Some(4)),
            (Style::Refresh(true), "refresh", None),
            (Style::Stop, "stop", None),
        ] {
            let mut entry = Entry::simple(style, text.into(), [26., 167., 300., 24.]);
            entry.msg_index = message;
            model.panel.push(entry);
        }
        assert!(model.input_focused());
        popup.ai_key(VK_UP, (false, false, false))?;
        popup.ai_key(VK_TAB, (true, true, false))?;
        assert_eq!(popup.model.index, usize::MAX);
        popup.ai_focus(VK_TAB, true);
        assert_eq!(popup.model.index, 5);
        popup.ai_focus(VK_TAB, true);
        assert_eq!(popup.model.index, 4);
        popup.ai_focus(VK_TAB, true);
        assert_eq!(popup.model.index, 2);
        assert!(!popup.model.input_focused());
        assert!(popup.ai_key(VK_A, (true, false, false))?);
        assert_eq!(
            chat_view::extract_selection(&popup.model).as_deref(),
            Some("a🌱b\nlet x")
        );
        popup.ai_key(VK_HOME, (true, false, false))?;
        popup.ai_key(VK_RIGHT, (false, true, false))?;
        popup.ai_key(VK_RIGHT, (false, true, false))?;
        assert_eq!(
            chat_view::extract_selection(&popup.model).as_deref(),
            Some("a🌱")
        );
        popup.ai_focus(VK_TAB, true);
        assert_eq!(popup.model.index, 1);
        popup.drag_input(WM_LBUTTONDOWN, 30.)?;
        assert!(popup.model.input_focused());
        assert!(popup.model.transcript_sel.is_none());
        popup.host.release_capture();
        popup.shutdown()
    }

    #[test]
    fn chat_wheel_preserves_partial_detents_and_multiple_notches() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.model.ai = true;
        popup.model.panel_height = 1100.;
        popup.model.scroll = 300;
        for (delta, expected) in [(0i16, 300), (60, 264), (-240, 408), (120, 336)] {
            let msg = MSG {
                message: WM_MOUSEWHEEL,
                wParam: usize::from(delta.cast_unsigned()) << 16,
                ..Default::default()
            };
            popup.wheel(&msg, 10.)?;
            assert_eq!(popup.model.scroll, expected);
        }
        popup.shutdown()
    }

    #[test]
    fn wheel_updates_hover_and_noop_mousemove_skips_redraw() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        popup.visibility.open = true;
        let g = popup.model.search.begin("app".into(), 0.);
        let rows: Vec<_> = (0..12)
            .map(|i| {
                Item::new(
                    format!("{i}"),
                    Kind::Application,
                    format!("App {i}"),
                    "path",
                )
            })
            .collect();
        popup
            .model
            .search
            .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
        let scale = popup.surface.as_ref().unwrap().scale;
        let pt = POINT {
            x: popup.origin.x + round_to_i32_ties_even(((124. + 100.) * scale).round()),
            y: popup.origin.y + round_to_i32_ties_even(((16. + 90.) * scale).round()),
        };
        let move_msg = MSG {
            message: WM_MOUSEMOVE,
            pt,
            ..Default::default()
        };
        assert!(popup.mouse(&move_msg)?);
        assert_eq!(popup.model.hover, Some(0));
        assert!(!popup.mouse(&move_msg)?);
        let wheel_down = MSG {
            message: WM_MOUSEWHEEL,
            wParam: usize::from((-240_i16).cast_unsigned()) << 16,
            pt,
            ..Default::default()
        };
        assert!(popup.mouse(&wheel_down)?);
        assert!(popup.model.search.scroll > 0. && popup.model.hover.is_some_and(|i| i > 0));
        popup.shutdown()
    }

    #[test]
    fn result_click_requires_matching_press_and_release_row() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        popup.visibility.open = true;
        let g = popup.model.search.begin("a".into(), 0.);
        let rows = vec![
            Item::new("1", Kind::Application, "One", "one"),
            Item::new("2", Kind::Application, "Two", "two"),
        ];
        popup
            .model
            .search
            .publish((g, rows), Some(SearchCompleteness::Complete), 10.);
        let down = MSG {
            message: WM_LBUTTONDOWN,
            ..Default::default()
        };
        let up = MSG {
            message: WM_LBUTTONUP,
            ..Default::default()
        };
        popup.result_mouse(&down, (100., 90.), 20.)?;
        assert_eq!(popup.pointer.pressed_row, Some(0));
        popup.result_mouse(&up, (100., 150.), 30.)?;
        assert!(popup.pointer.pressed_row.is_none() && popup.launch.launching.is_none());
        popup.shutdown()
    }

    #[test]
    fn hidden_editor_drag_and_surface_sync_avoid_capture_and_keep_input_limit() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        assert!(popup.surface.as_ref().unwrap().renderer.limit > 0.);
        popup.model.ai = true;
        popup.host.set("a🌱b", false);
        popup.model.search.query = "a🌱b".into();
        // While hidden, drag_input updates selection without capturing or toggling AI mode.
        popup.drag_input(WM_LBUTTONDOWN, 200.)?;
        assert!(!popup.host.captured());
        assert_eq!(popup.model.selection, (4, 4));
        let scale = popup.surface.as_ref().unwrap().scale;
        let up = MSG {
            message: WM_LBUTTONUP,
            pt: POINT {
                x: popup.origin.x + round_to_i32_ties_even((124. * scale).round()),
                y: popup.origin.y + round_to_i32_ties_even((46. * scale).round()),
            },
            ..Default::default()
        };
        popup.mouse(&up)?;
        assert!(popup.pointer.drag.is_none());
        assert_eq!(popup.model.selection, (0, 4));
        assert!(popup.model.ai);
        popup.shutdown()
    }

    #[test]
    fn switching_chat_while_dragging_or_selecting_clears_transcript_and_drag_flag() -> Result<()> {
        use chat_view::{Entry, Style, TranscriptPos, TranscriptSel};
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        popup.model.ai = true;
        let mut row0 = Entry::simple(Style::Assistant, "a🌱b".into(), [26., 167., 300., 24.]);
        row0.msg_index = Some(0);
        let mut row1 = Entry::simple(Style::Assistant, "c🌱d".into(), [26., 191., 300., 24.]);
        row1.msg_index = Some(1);
        popup.model.panel = vec![row0, row1];
        popup.model.index = 1;
        popup.model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos { entry: 0, col: 1 },
            caret: TranscriptPos { entry: 1, col: 3 },
        });
        // Collapsing a cross-message selection moves focus to the collapsed message boundary.
        assert!(popup.ai_key(VK_LEFT, (false, false, false))?);
        assert_eq!(popup.model.index, 0);
        assert_eq!(
            popup.model.transcript_sel,
            Some(TranscriptSel {
                anchor: TranscriptPos { entry: 0, col: 1 },
                caret: TranscriptPos { entry: 0, col: 1 },
            })
        );
        popup.pointer.flags |= UI_TRANSCRIPT_DRAG;
        popup.open_or_reset_chat(None)?;
        assert!(popup.model.transcript_sel.is_none());
        assert_eq!(popup.pointer.flags & UI_TRANSCRIPT_DRAG, 0);
        popup.shutdown()
    }

    #[test]
    fn open_snapshot_attaches_live_on_first_enter_and_clears_on_close() -> Result<()> {
        let mut popup = test_popup(false)?;
        popup.sync_surface()?;
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 200,
            bottom: 32,
        };
        popup.set_notch(Some(Notch {
            bounds,
            top: 0.,
            bottom: 14.,
        }));
        let now = popup.now();
        popup.visibility.open = true;
        popup.motion = Motion::open(now, 66., Some(Pose::default()), false);
        assert!(popup.motion.delay.abs() <= f64::EPSILON);
        popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
        assert!(popup.model.morph_snapshot.is_some());
        assert!(popup.glass.open_snapshot.is_none());
        assert!((popup.motion.delay - 60.).abs() <= f64::EPSILON);
        popup.glass.open_snapshot = Some(image::RgbaImage::new(4, 4));
        popup.close()?;
        assert!(popup.glass.open_snapshot.is_none());
        popup.glass.open_snapshot = Some(image::RgbaImage::new(4, 4));
        popup.park()?;
        assert!(popup.glass.open_snapshot.is_none());
        assert!(popup.surface.is_none());
        assert!(popup.glass.worker.is_none());
        assert!(popup.worker.is_none());
        popup.shutdown()
    }

    #[test]
    fn open_snapshot_drops_immediately_once_open_morph_finishes() -> Result<()> {
        let mut popup = test_popup(false)?;
        popup.sync_surface()?;
        popup.set_notch(Some(Notch {
            bounds: RECT {
                left: 0,
                top: 0,
                right: 200,
                bottom: 32,
            },
            top: 0.,
            bottom: 14.,
        }));
        let now = popup.now();
        popup.visibility.open = true;
        popup.motion = Motion::open(now, 66., Some(Pose::default()), false);
        popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
        assert!(popup.model.morph_snapshot.is_some());
        // Once the open morph settles, morph_snapshot and open_snapshot are dropped immediately.
        let after_morph = now + popup.motion.duration + 10.;
        popup.glass.open_snapshot = Some(image::RgbaImage::new(4, 4));
        popup.prune_transient(after_morph);
        assert!(popup.model.morph_snapshot.is_none());
        assert!(popup.glass.open_snapshot.is_none());
        popup.shutdown()
    }

    #[test]
    fn open_snapshot_skips_delay_under_reduced_motion() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        let bounds = RECT {
            left: 0,
            top: 0,
            right: 200,
            bottom: 32,
        };
        popup.set_notch(Some(Notch {
            bounds,
            top: 0.,
            bottom: 14.,
        }));
        let now = popup.now();
        popup.visibility.open = true;
        popup.motion = Motion::open(now, 66., Some(Pose::default()), false);
        popup.set_open_snapshot(Some(image::RgbaImage::new(4, 4)));
        assert!(popup.model.morph_snapshot.is_some());
        assert!(popup.motion.delay.abs() <= f64::EPSILON);
        popup.shutdown()
    }

    #[test]
    fn hydrate_prefs_loads_excluded_folders_from_disk_before_worker_reply() -> Result<()> {
        let mut popup = test_popup(true)?;
        std::fs::create_dir_all(&popup.profile)?;
        let prefs_path = popup.profile.join("spotlight-usage.preferences.json");
        std::fs::write(
            &prefs_path,
            r#"{"Apps":[],"ExcludedFolders":["C:\\Users\\Public"]}"#,
        )?;
        assert!(popup.prefs.excluded_folders.is_empty());
        popup.hydrate_prefs();
        assert_eq!(popup.prefs.excluded_folders, vec![r"C:\Users\Public"]);
        assert!(popup.launch.prefs_loaded);
        popup.shutdown()
    }

    #[test]
    fn system_item_confirm_and_launch_failure_localize_key() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        let item = Item::new(
            "sys:restart",
            Kind::SystemAction,
            "spotlight.system.restart",
            "",
        );
        popup.confirm_item(item, "restart".into());
        let Some(Event::Confirm { title, message, .. }) = popup.next_event() else {
            return Err("Expected confirm event".into());
        };
        assert!(!title.starts_with("spotlight.system."));
        assert!(!message.contains("spotlight.system."));
        popup.handle_launch_reply((false, false, "spotlight.system.restart".into()), 10.0)?;
        assert!(!popup.model.failure.contains("spotlight.system."));
        popup.shutdown()
    }

    #[test]
    fn preview_settings_preserve_ai_draft_and_glass_tracks_invisible_mode() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.sync_surface()?;
        popup.ai.draft = "keep this draft".into();
        let mut preview = popup.settings.clone();
        preview.spotlight_ai_provider = "Gemini".into();
        preview.invisible_mode = true;
        popup.apply_settings_with_commit(&preview, true, false)?;
        assert_eq!(popup.ai.draft, "keep this draft");
        assert!(popup.glass_request(Pose::default(), 0.0)?.invisible_mode);
        popup.apply_settings_with_commit(&preview, true, true)?;
        assert!(popup.ai.draft.is_empty());
        popup.shutdown()
    }

    #[test]
    fn deleting_active_chat_clears_edit_box() -> Result<()> {
        let mut popup = test_popup(true)?;
        popup.ai.id = "chat-active".into();
        popup.host.set("unsent prompt", false);
        popup.model.search.query = "unsent prompt".into();
        popup.delete_chat("chat-other")?;
        assert_eq!(popup.host.read().0, "unsent prompt");
        popup.delete_chat("chat-active")?;
        assert!(popup.host.read().0.is_empty());
        assert!(popup.model.search.query.is_empty());
        popup.shutdown()
    }
}
