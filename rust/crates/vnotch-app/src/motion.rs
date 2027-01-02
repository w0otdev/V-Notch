mod activation;
mod compact;
mod completion;
mod cover;
mod effects;
mod expansion;
mod frame;
mod input;
mod page;
mod page_motion;
mod shell;
mod tabs;
mod tween;
mod usage;

pub use frame::{FlyingCover, FocusRing, Frame, RestorePose};
pub(crate) use tween::SpringState;
pub use tween::{
    ButtonSpring, ButtonSprings, ButtonTransform, Curve, HoverFade, PressBounce, SoftSpring,
    ValueTween, back_out_amp, blend_rgb, button_ease, exponential, haptic_bounce, liquid_axes,
    liquid_bounds, liquid_progress, liquid_thumb, mix, progress, quad_in_out, rubber_band, spline,
    spring_scale_ease,
};

use crate::Layout;
use crate::media::Playback;
use crate::mixer::Mixer;
use crate::timer::Timer;
use crate::timer_view::CompletionActions;
use crate::tray::Tray;
use compact::CompactMotion;
use completion::CompletionMotion;
use cover::CoverMotion;
use effects::{MotionMode, PageEffects};
use input::PagePress;
use page::{PageTransition, Transition};
use shell::ShellMotion;
use tabs::TabState;
use usage::UsageMode;
use vnotch_core::VnCoreError;
use vnotch_core::platform::NotchView;
use vnotch_core::settings::NotchSettings;
use vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost;

const SHELL_DURATION: f64 = 500.0;
pub(crate) const MIXER_WIDTH: f64 = 720.0;

pub struct MainView {
    pub update: Option<crate::control_center::UpdateBadge>,
    pub battery: crate::battery::Indicator,
    pub network_icon: Option<u32>,
    pub controls: crate::control_center::Controls,
    pub music: crate::compact_music::Music,
    pub volume: crate::volume::Volume,
    pub preview_music: bool,
    pub device: Option<crate::device_notice::Notice>,
    pub privacy: crate::privacy::Indicator,
    pub notification: Option<crate::notification::Banner>,
    pub island: bool,
    pub settings: NotchSettings,
    pub system: crate::system_monitor::Reading,
    pub calendar: crate::widgets::Calendar,
    pub widget_motion: crate::widgets::WidgetMotion,
    pub hovered: bool,
    compact_motion: CompactMotion,
    shell: ShellMotion,
    last_now: Option<f64>,
    cover: CoverMotion,
    effects: PageEffects,
    motion_mode: MotionMode,
    pub forecast: Option<vnotch_core::power::WeatherForecast>,
    pub usage: Option<std::sync::Arc<AiUsageMonitorHost>>,
    usage_mode: UsageMode,
    pub usage_motion: crate::usage_view::UsageMotion,
    tabs: TabState,
    pub navigation: super::navigation::Navigation,
    pub timer: Timer,
    pub playback: Playback,
    pub notes: crate::notes::Notes,
    pub mixer: Mixer,
    pub tray: Tray,
    pub camera: super::camera::Camera,
    completion: CompletionMotion,
    pub completion_actions: CompletionActions,
    compact: Frame,
    pages: PageTransition,
}

impl MainView {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep initial state for all main window surfaces together"
    )]
    pub fn new(layout: Layout) -> Result<Self, VnCoreError> {
        let compact = Frame::compact(layout);
        let pages = PageTransition::new(&compact)?;
        Ok(Self {
            island: layout.island,
            settings: NotchSettings::default(),
            tabs: TabState {
                previous: NotchView::Media,
                fallback: None,
                wheel_until: 0.0,
            },
            notification: None,
            device: None,
            privacy: crate::privacy::Indicator::new()?,
            music: crate::compact_music::Music::new()?,
            volume: crate::volume::Volume::default(),
            preview_music: false,
            battery: crate::battery::Indicator::default(),
            network_icon: None,
            update: None,
            controls: crate::control_center::Controls::new()?,
            system: crate::system_monitor::Reading::default(),
            calendar: crate::widgets::Calendar::default(),
            widget_motion: crate::widgets::WidgetMotion::default(),
            hovered: false,
            compact_motion: CompactMotion::default(),
            shell: ShellMotion::new(&compact),
            last_now: None,
            cover: CoverMotion::default(),
            effects: PageEffects::default(),
            motion_mode: MotionMode::Full,
            forecast: None,
            usage: None,
            usage_mode: UsageMode::LocalOnly,
            usage_motion: crate::usage_view::UsageMotion::default(),
            navigation: super::navigation::Navigation::new(&NotchSettings::default()),
            timer: Timer::default(),
            playback: Playback::default(),
            notes: crate::notes::Notes::default(),
            mixer: Mixer::default(),
            tray: Tray::default(),
            camera: super::camera::Camera::default(),
            completion: CompletionMotion::default(),
            completion_actions: CompletionActions::default(),
            compact,
            pages,
        })
    }

    pub fn visible_widget(&self) -> &str {
        self.widget_motion.mode(&self.settings.expanded_widget)
    }

    pub fn has_widget(&self) -> bool {
        self.compact.widget
    }

    pub fn load_settings(&mut self, settings: &NotchSettings) {
        let old_settings = self.settings.clone_clean();
        let prev_island = self.island;
        let prev_widget = self.compact.effective_media_widget(&self.playback);
        let prev_bounds = self.shell.live_compact_bounds(&self.compact, self.last_now);
        let prev_media_w = self.shell.live_media_width(prev_widget, self.last_now);
        self.shell.prev_compact_bounds = prev_bounds;
        self.apply_widget_settings(settings);
        let timing = (self.last_now, self.reduced());
        let page = self.pages.state();
        effects::sync_live_settings(
            ((&old_settings, settings), page),
            (timing, &mut self.controls),
            (&self.battery, self.update.is_some()),
            &mut self.usage_motion,
        );
        let bounds = (self.island != prev_island, &self.compact);
        if let Some(now) = self.shell.sync_compact_resize(bounds, timing, page) {
            self.play_layout_pulse(now);
        }
        self.shell.sync_media_width_tween(
            (
                prev_widget,
                self.compact.effective_media_widget(&self.playback),
                prev_media_w,
            ),
            timing,
            page,
        );
        if !self.running() && self.target() == NotchView::Compact {
            self.pages.from = self.compact;
        } else {
            self.pages.from.widget = self.compact.effective_media_widget(&self.playback);
        }
    }

    fn apply_widget_settings(&mut self, settings: &NotchSettings) {
        if settings.expanded_widget != self.settings.expanded_widget {
            self.widget_motion = crate::widgets::WidgetMotion::default();
        }
        if settings.camera_device_id != self.settings.camera_device_id || settings.hide_camera {
            self.camera.reset();
        }
        self.island = settings.enable_dynamic_island_mode;
        self.settings = settings.clone_clean();
        self.mixer.configure(&self.settings);
        self.compact.widget = !settings.expanded_widget.eq_ignore_ascii_case("none");
        let active = (self.target(), self.reduced());
        self.tabs
            .sync_settings(&mut self.navigation, settings, active);
        (self.compact.width, self.compact.height, self.compact.radius) =
            Frame::initial_bounds(self.island, settings);
    }

    pub fn sync_usage(&mut self, probe: bool, hwnd: isize) {
        let online = !self.settings.enable_local_only_mode && self.settings.allow_online_ai;
        self.sync_usage_with_online((!probe).then_some(hwnd), online);
    }

    pub fn usage_online(&self) -> bool {
        self.usage_mode == UsageMode::Online
    }

    pub fn sync_usage_with_online(&mut self, hwnd: Option<isize>, online_ai: bool) {
        self.usage_mode
            .sync((&mut self.usage, hwnd), online_ai, &self.settings);
    }

    #[cfg(test)]
    pub fn settings_hit(
        &mut self,
        (x, y): (f64, f64),
        now: f64,
    ) -> Option<crate::settings_editor::Section> {
        let frame = self.frame(now);
        crate::control_center::Controls::status_hit(&self.settings, &frame, (x, y), 4)
            .then_some(crate::settings_editor::Section::Appearance)
    }

    pub fn can_click_nav(&self) -> bool {
        self.target() != NotchView::Compact
            && !(self.running() && self.pages.kind == Transition::Shell)
    }

    pub fn running(&self) -> bool {
        self.pages.running()
    }

    pub(super) fn settled_compact(&self) -> bool {
        self.target() == NotchView::Compact && !self.running() && !self.completing()
    }

    pub fn switching_page(&self) -> bool {
        self.pages.kind == Transition::Page && self.running()
    }

    pub fn completing(&self) -> bool {
        self.completion.started.is_some()
    }

    pub fn needs_timer(&self) -> bool {
        self.needs_high_fps_timer()
            || (self.target() == NotchView::Timer && self.timer.state().is_running)
    }

    pub fn blocks_idle_hide(&self) -> bool {
        self.running()
            || self.tabs.fallback.is_some()
            || self.shell.animating_bounds()
            || self.completion.restore.is_some()
            || self.cover.flying.is_some()
            || self.compact_motion.restore.is_some()
            || (self.target() == NotchView::Compact
                && self.notification.is_none()
                && self.device.is_none()
                && self.music.animating())
    }

    pub fn needs_high_fps_timer(&self) -> bool {
        self.running()
            || self.tabs.fallback.is_some()
            || self.effects.tweening()
            || self.privacy.animating()
            || self.shell.animating_bounds()
            || self.shell.media_width_tween.is_some()
            || self.completion.restore.is_some()
            || self.cover.flying.is_some()
            || self.shell.glass_shadow_start.is_some()
            || self
                .effects
                .shimmer_active(self.motion_mode, self.target(), &self.playback)
            || self.compact_motion.needs_high_fps(
                (self.device.as_ref(), self.notification.as_ref()),
                &self.pages,
                (&self.music, &self.playback.artwork),
            )
            || (self.completing() && !self.reduced())
            || effects::page_needs_high_fps(
                self.target(),
                (&self.timer, &self.playback),
                &self.settings,
                (self.compact.widget, self.last_now),
            )
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        let entering_reduced = self.motion_mode.set_reduced(reduced);
        self.privacy.set_reduced(reduced);
        self.music.set_reduced(reduced);
        self.playback.set_reduced(reduced);
        self.volume.reduced = reduced;
        if let Some(badge) = &mut self.update {
            badge.reduced = reduced;
            if reduced {
                badge.bounce = PressBounce::default();
            }
        }
        if let Some(device) = &mut self.device {
            device.set_reduced(reduced);
        }
        self.camera.set_reduced(reduced);
        self.timer.set_reduced(reduced);
        self.notes.set_reduced(reduced);
        self.mixer.set_reduced(reduced);
        self.battery.reduced = reduced;
        self.controls.reduced = reduced;
        self.navigation.reduced = reduced;
        self.calendar.reduced = reduced;
        if reduced {
            self.completion
                .reduce(&mut self.completion_actions, entering_reduced);
            self.cover
                .finish(&mut self.playback.artwork, self.last_now.unwrap_or(0.0));
            self.completion.restore = None;
            self.shell.reset();
            self.compact_motion.restore = None;
        }
        if let Some(banner) = &mut self.notification {
            banner.set_reduced(reduced);
        }
    }

    pub fn play_return_bounce(&mut self, now: f64) {
        self.shell.pulse(now, self.reduced(), (1.12, 120.0, 480.0));
    }

    pub fn play_layout_pulse(&mut self, now: f64) {
        self.shell.pulse(now, self.reduced(), (1.04, 80.0, 220.0));
    }

    pub fn reset_shell_effects(&mut self) -> bool {
        let now = self.last_now.unwrap_or(0.0);
        let had_hover = self.compact_motion.hover.has_effect(now, self.reduced());
        let had_bounce = self.shell.bounce.take().is_some();
        self.compact_motion.hover.reset();
        had_hover || had_bounce
    }

    pub(crate) fn reduced(&self) -> bool {
        self.motion_mode == MotionMode::Reduced
    }

    pub fn enable_live_shimmer(&mut self, enabled: bool) {
        self.effects.enable_shimmer(enabled);
    }

    pub fn set_compact_hover(&mut self, active: bool, now: f64) -> bool {
        if self.completing() {
            let over = active && !self.running() && !self.completion_actions.exiting();
            return self
                .completion_actions
                .hover_surface((over, self.reduced()), now);
        }
        let allowed = active
            && self.target() == NotchView::Compact
            && !self.running()
            && self.notification.is_none()
            && self.device.is_none()
            && !self.volume.active(now);
        self.compact_motion
            .hover
            .set(allowed, (now, self.reduced()))
    }

    pub fn micro_extra_animating(&self, now: f64) -> bool {
        self.compact_motion.hover.animating(now, self.reduced())
            || self.effects.pip_animating(now, self.reduced())
            || self.privacy.margin_animating(now)
    }

    pub fn begin_island_morph(&mut self, from_island: bool, now: f64) {
        if self.reduced() || self.island == from_island {
            self.shell.island_morph = None;
            return;
        }
        self.shell.begin_island_morph(
            (from_island, self.island),
            now,
            (&self.compact, &self.settings),
        );
    }

    pub fn advance(&mut self, now: f64, ticks: i64) -> Result<bool, VnCoreError> {
        if !self.timer.advance_countdown((now, ticks), self.reduced())? {
            return Ok(false);
        }
        self.navigate(NotchView::Compact, now);
        self.compact_motion.hover.reset();
        let reduced = self.reduced();
        self.completion
            .begin(&mut self.completion_actions, now, reduced);
        Ok(true)
    }

    #[cfg(test)]
    pub fn press(&mut self, (x, y): (f64, f64), now: f64, ticks: i64) -> Result<bool, VnCoreError> {
        self.press_with_lock((x, y), (now, ticks), (false, false))
    }

    pub fn press_with_lock(
        &mut self,
        (x, y): (f64, f64),
        (now, ticks): (f64, i64),
        (locked, double_click): (bool, bool),
    ) -> Result<bool, VnCoreError> {
        let frame = self.frame(now);
        if self.completing() {
            if let Some(slot) = self.completion_hit((x, y), now) {
                self.completion_actions.press(slot, now, self.reduced());
                self.completion_actions.drag((x, y));
            }
            return Ok(false);
        }
        if self.can_click_nav()
            && let Some(target) = tabs::pressed_tab(&self.navigation, (x, y - frame.nav_y))
        {
            if target != self.target() {
                self.timer.cancel();
                self.navigate_tab(target, now);
            }
            return Ok(false);
        }
        if self.running() {
            return Ok(false);
        }
        self.press_page(&frame, (x, y), (now, ticks, locked, double_click))
    }

    fn press_page(
        &mut self,
        frame: &Frame,
        (x, y): (f64, f64),
        (now, ticks, locked, double_click): (f64, i64, bool, bool),
    ) -> Result<bool, VnCoreError> {
        match input::page_press(
            self.target(),
            frame,
            (x, y),
            (
                || {
                    !self.playback.lyrics.active()
                        && matches!(
                            self.visible_widget(),
                            "clock" | "wordclock" | "digitalclock"
                        )
                },
                self.settings.allow_notch_dragging,
            ),
        ) {
            PagePress::OpenTimer => self.navigate(NotchView::Timer, now),
            PagePress::Timer(control) => {
                self.timer
                    .pointer_down(control, (now, ticks), self.reduced())?;
                self.timer.drag_button((x, y));
            }
            PagePress::Drag => return Ok(true),
            PagePress::Background => self.background_click(now, (locked, double_click)),
            PagePress::Consumed => return Ok(false),
        }
        Ok(false)
    }

    pub fn background_click(&mut self, now: f64, (locked, double_click): (bool, bool)) {
        if locked || (self.target() == NotchView::Secondary && !double_click) {
            return;
        }
        self.timer.cancel();
        self.toggle(now);
    }

    pub fn completion_ready(&self, now: f64) -> bool {
        self.completion
            .ready(&self.completion_actions, &self.pages, (now, self.reduced()))
    }

    pub fn completion_hit(&self, point: (f64, f64), now: f64) -> Option<u8> {
        if !self.completion_ready(now) {
            return None;
        }
        CompletionActions::hit((self.compact.width, self.compact.height), point)
    }

    pub fn release_completion(
        &mut self,
        point: Option<(f64, f64)>,
        (now, ticks): (f64, i64),
    ) -> Result<(), VnCoreError> {
        let hit = point.and_then(|pt| self.completion_hit(pt, now));
        if let Some(slot) = self.completion_actions.release(hit, now, self.reduced()) {
            self.activate_completion(slot, (now, ticks))?;
        }
        Ok(())
    }

    pub fn activate_completion(
        &mut self,
        slot: u8,
        (now, ticks): (f64, i64),
    ) -> Result<(), VnCoreError> {
        if !self.completion_ready(now) || slot > 1 {
            return Ok(());
        }
        let restart = slot == 0;
        self.timer
            .apply_completion(restart, (now, ticks, self.reduced()))?;
        self.completion_actions.start_exit(now, restart);
        if restart {
            activation::navigate(self, NotchView::Timer, now, "CountdownRestart");
        }
        if self.reduced() {
            self.completion.dismiss(&mut self.completion_actions);
        }
        Ok(())
    }

    pub fn toggle(&mut self, now: f64) {
        if self.completing() || self.notification.is_some() {
            return;
        }
        if self.pages.expanded() {
            self.navigate(NotchView::Compact, now);
        } else {
            self.expand(now);
        }
    }

    pub fn set_expanded(&mut self, expanded: bool, now: f64) -> bool {
        if self.pages.expanded() == expanded || self.completing() || self.notification.is_some() {
            return false;
        }
        self.timer.cancel();
        self.toggle(now);
        self.pages.expanded() == expanded
    }

    pub fn expand(&mut self, now: f64) {
        let target = self
            .tabs
            .expand_target(self.settings.reopen_last_view_on_expand, &self.navigation);
        self.navigate(target, now);
    }

    pub fn target(&self) -> NotchView {
        self.pages.target()
    }

    pub fn prepare_tray(&mut self) {
        let entrance = (self.pages.kind == Transition::Shell).then_some(self.pages.started);
        self.tray.prepare_open(entrance);
    }

    pub fn toggle_clipboard(&mut self, now: f64) -> bool {
        if self.running() || self.completing() {
            return false;
        }
        self.timer.cancel();
        let target = if self.target() == NotchView::Secondary {
            NotchView::Compact
        } else {
            NotchView::Secondary
        };
        self.navigate(target, now);
        self.target() == target
    }

    pub fn wheel(&mut self, delta: i16, now: f64) -> bool {
        let Some(page) = self
            .tabs
            .wheel_target(&self.navigation, self.pages.state(), (delta, now))
        else {
            return false;
        };
        self.timer.cancel();
        self.navigate(page, now);
        true
    }

    pub fn navigate(&mut self, target: NotchView, now: f64) {
        activation::navigate(self, target, now, "PreviewClick");
    }

    pub fn navigate_tab(&mut self, target: NotchView, now: f64) {
        activation::navigate(self, target, now, "NavTabClick");
    }

    pub fn frame(&mut self, now: f64) -> Frame {
        self.last_now = Some(now);
        let reduced = self.reduced();
        self.completion.finish_if_due(
            &mut self.completion_actions,
            &mut self.music,
            (now, reduced),
        );
        if let Some(target) = self.tabs.take_fallback(self.target(), &self.navigation) {
            self.navigate(target, now);
        }
        self.cover.finish_if_due(&mut self.playback.artwork, now);
        self.widget_motion.sample(now);
        let mut frame = page::transition(self, now);
        self.sample_content(&mut frame, now, reduced);
        if self.completing() {
            frame.apply_completion_hover(self.completion_actions.hover_amount(now));
        } else {
            let eligible =
                self.settled_compact() && self.notification.is_none() && self.device.is_none();
            self.compact_motion
                .apply_hover(&mut frame, (now, reduced), (eligible, &self.music));
        }
        self.shell
            .apply_bounce(&mut frame, (now, self.reduced()), &self.music.spring);
        frame.cover_elapsed = self.playback.advance_artwork(
            &self.settings,
            (now, self.reduced()),
            self.target() == NotchView::Media,
        );
        frame::finish_frame(self, frame, now)
    }

    fn sample_content(&mut self, frame: &mut Frame, now: f64, reduced: bool) {
        if self.notes.leaving && frame.notes_alpha <= 0.0 {
            self.notes.leave(now);
        }
        let page = self.pages.state();
        self.shell.apply_tweens(frame, now, page);
        let usage_height = (!page.1 && page.0 == NotchView::AiUsage)
            .then(|| crate::usage_view::expanded_height(self));
        self.effects.sample_tweens(
            (frame, (now, reduced)),
            page,
            (usage_height, &self.playback),
        );
        compact::sample_overlays(self, frame, now);
        frame::sample_chrome(
            (frame, now),
            (&self.navigation, &self.controls, &mut self.update),
            ((self.network_icon, &self.battery), &self.settings),
        );
        self.effects.sample_playback(
            frame,
            (now, reduced),
            (self.pages.running(), &mut self.playback),
        );
        frame::sample_widgets(
            (frame, now),
            (&self.timer, &self.usage_motion),
            (&self.system, &mut self.calendar),
        );
    }
}

#[cfg(test)]
mod tests;
