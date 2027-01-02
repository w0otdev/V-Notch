use crate::Layout;
use crate::timer_view::CompletionActions;
use vnotch_core::platform::{COMPACT_NO_WIDGET_EXPANDED_WIDTH, DEFAULT_EXPANDED_WIDTH, NotchView};
use vnotch_core::settings::NotchSettings;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlyingCover {
    pub center: (f64, f64),
    pub size: f64,
    pub radius: f64,
    pub alpha: f64,
    pub shadow_opacity: f64,
    pub pin_size: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FocusRing {
    pub rect: [f64; 4],
    pub radius: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RestorePose {
    pub scale: f64,
    pub y: f64,
    pub alpha: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub volume: Option<crate::volume::Pose>,
    pub pin: f64,
    pub button_hover: [f64; 3],
    pub transport: crate::media::TransportPose,
    pub timer: crate::timer::TimerPose,
    pub usage: crate::usage_view::UsagePose,
    pub system_bars: (f64, f64),
    pub calendar_slide: f64,
    #[allow(
        dead_code,
        reason = "Legacy field kept for render.rs regression test verifying no double widget hover scale"
    )]
    pub widget_hover: f64,
    pub update: Option<crate::control_center::UpdatePose>,
    pub morphing: bool,
    pub network_icon: Option<u32>,
    pub battery: crate::battery::Pose,
    pub controls: crate::control_center::Positions,
    pub music: Option<crate::compact_music::Pose>,
    pub peek: Option<crate::compact_music::PeekPose>,
    pub device: Option<crate::device_notice::Pose>,
    pub notification: Option<crate::notification::Pose>,
    pub privacy: Option<crate::privacy::Dot>,
    pub idle_alpha: f64,
    pub idle_scale: f64,
    pub completion_ms: Option<f64>,
    pub completion_restore: Option<RestorePose>,
    pub page: NotchView,
    pub camera_alpha: f64,
    pub camera_x: f64,
    pub camera_scale_delta: f64,
    pub camera_time: f64,
    pub usage_alpha: f64,
    pub usage_x: f64,
    pub usage_scale_delta: f64,
    pub usage_time: f64,
    pub tray_alpha: f64,
    pub tray_x: f64,
    pub tray_exit: f64,
    pub notes_alpha: f64,
    pub notes_x: f64,
    pub mixer_alpha: f64,
    pub mixer_x: f64,
    pub mixer_time: f64,
    pub timer_alpha: f64,
    pub timer_x: f64,
    pub timer_y: f64,
    pub timer_restart: Option<(f64, f64)>,
    pub media_x: f64,
    pub media_y: f64,
    pub media_scale_delta: f64,
    pub widget: bool,
    pub widget_alpha: f64,
    pub widget_scale: f64,
    pub widget_y: f64,
    pub collapse_waves: Option<(f64, f64, f64)>,
    pub lyrics_blend: f64,
    pub network_alpha: f64,
    pub display_alpha: f64,
    pub update_alpha: f64,
    pub status_y: f64,
    pub network_y: f64,
    pub update_y: f64,
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub content_alpha: f64,
    pub content_y: f64,
    pub cover_alpha: f64,
    pub cover_scale: f64,
    pub cover_elapsed: f64,
    pub playback_alpha: f64,
    pub playback_y: f64,
    pub icons: [crate::navigation::Icon; crate::navigation::TAB_COUNT],
    pub nav_alpha: f64,
    pub nav_y: f64,
    pub settings_alpha: f64,
    pub settings_y: f64,
    pub settings_scale: f64,
    pub settings_angle: f64,
    pub glow: f64,
    pub compact_hover_dx: f64,
    pub shell_bounce_delta: f64,
    pub compact_hover: crate::compact_music::CompactHoverPose,
    pub flying_cover: Option<FlyingCover>,
    pub island_morph: Option<f64>,
    pub aux_collapse_delta: f64,
    pub aux_collapse_y: f64,
    pub handoff: Option<(f64, f64)>,
    pub focus_ring: Option<FocusRing>,
    pub glass_shadow_fade: f64,
    pub idle_shimmer: Option<f64>,
    pub pip_alpha: f64,
    pub now: f64,
}

impl Frame {
    pub fn media_pivot(&self, width: f64, island: bool) -> (f64, f64) {
        (width * 0.5 + self.media_x, if island { 74.0 } else { 70.5 })
    }

    pub(super) fn effective_media_widget(&self, playback: &crate::media::Playback) -> bool {
        self.widget || playback.lyrics.display().active()
    }

    pub(super) fn reset_chrome(&mut self) {
        self.nav_y = -6.0;
        self.status_y = -6.0;
        self.network_y = -6.0;
        self.update_y = -6.0;
        self.settings_y = -6.0;
    }

    pub(super) fn apply_completion(&mut self, completion: Option<f64>, now: f64, reduced: bool) {
        self.completion_ms = completion
            .map(|start| {
                if reduced {
                    CompletionActions::STILL_MS
                } else {
                    now - start
                }
            })
            .filter(|ms| *ms >= 0.0);
        if completion.is_some() {
            self.idle_alpha = 0.0;
            self.music = None;
            self.peek = None;
        }
    }

    pub(super) fn morph_from(&mut self, from: &Self, target: (f64, f64, f64), t: f64) {
        (self.width, self.height, self.radius) =
            super::liquid_bounds((from.width, from.height, from.radius), target, t);
    }

    pub(super) fn apply_completion_hover(&mut self, hover: f64) {
        let (sx, sy) = super::liquid_axes(1.0 + 0.004 * hover);
        self.width *= sx;
        self.height *= sy;
        self.radius *= sx;
        self.compact_hover_dx = 0.0;
        self.glow = 0.0;
    }

    pub(super) fn remove_shell_bounce(&mut self) {
        if self.shell_bounce_delta.abs() > 1e-6 {
            let scale = 1.0 + self.shell_bounce_delta;
            let vertical = super::liquid_axes(scale).0;
            self.width /= scale;
            self.height /= vertical;
            self.radius /= vertical;
            self.shell_bounce_delta = 0.0;
        }
    }

    pub fn right_column(&self, (x, y): (f64, f64)) -> bool {
        self.widget && (320.0..472.0).contains(&x) && (30.0..140.0).contains(&y)
    }

    pub fn expanded_width(&self) -> f64 {
        if self.widget {
            DEFAULT_EXPANDED_WIDTH
        } else {
            COMPACT_NO_WIDGET_EXPANDED_WIDTH
        }
    }

    pub fn initial_bounds(island: bool, settings: &NotchSettings) -> (f64, f64, f64) {
        if island {
            let height = f64::from(settings.dynamic_island_height);
            (
                f64::from(settings.dynamic_island_width),
                height,
                height / 2.0,
            )
        } else {
            (
                f64::from(settings.width),
                f64::from(settings.height),
                f64::from(settings.corner_radius),
            )
        }
    }

    pub(super) fn compact(layout: Layout) -> Self {
        let (width, height, radius) =
            Self::initial_bounds(layout.island, &NotchSettings::default());
        Self {
            idle_alpha: 1.0,
            idle_scale: 1.0,
            widget: layout.widget,
            widget_scale: 0.96,
            widget_y: 12.0,
            status_y: -4.0,
            network_y: -4.0,
            update_y: -4.0,
            width,
            height,
            radius,
            content_y: 10.0,
            cover_scale: 0.84,
            playback_y: 10.0,
            settings_y: -4.0,
            settings_scale: 0.86,
            settings_angle: 20.0,
            ..Default::default()
        }
    }
}

pub(super) fn sample_chrome(
    (frame, now): (&mut Frame, f64),
    (navigation, controls, update): (
        &crate::navigation::Navigation,
        &crate::control_center::Controls,
        &mut Option<crate::control_center::UpdateBadge>,
    ),
    ((network_icon, battery), settings): (
        (Option<u32>, &crate::battery::Indicator),
        &NotchSettings,
    ),
) {
    frame.icons = navigation.icons(now);
    frame.controls = controls.pose(now);
    frame.update = None;
    frame.network_icon = network_icon;
    frame.battery = if frame.widget && frame.nav_alpha > 0.0 && settings.show_battery_indicator {
        controls.battery_pose(battery.pose(settings.show_battery_percentage, now))
    } else {
        crate::battery::Pose::default()
    };
    if let Some(badge) = update
        && frame.widget
        && frame.nav_alpha > 0.0
        && frame.page != NotchView::Secondary
    {
        badge.ensure_started(now);
        frame.update = Some(badge.sample(frame, now));
    }
}

pub(super) fn sample_widgets(
    (frame, now): (&mut Frame, f64),
    (timer, usage): (&crate::timer::Timer, &crate::usage_view::UsageMotion),
    (system, calendar): (
        &crate::system_monitor::Reading,
        &mut crate::widgets::Calendar,
    ),
) {
    frame.timer = timer.pose(now);
    frame.usage = usage.pose(now);
    frame.system_bars = system.bar_values(now);
    calendar.step(now);
    frame.calendar_slide = calendar.slide_offset(now);
}

pub(super) fn finish_frame(view: &mut super::MainView, mut frame: Frame, now: f64) -> Frame {
    let reduced = view.reduced();
    super::shell::sample_glass(
        &mut frame,
        (&mut view.shell, &view.pages),
        (&view.settings, &view.music),
        (now, reduced),
    );
    view.cover.sample(
        &mut frame,
        now,
        (&view.music.spring, &mut view.playback.artwork),
    );
    view.shell.sample_island(&mut frame, now);
    frame.idle_shimmer = view
        .effects
        .shimmer_active(view.motion_mode, view.target(), &view.playback)
        .then(|| (now % 2500.0) / 2500.0);
    let target = view.target();
    super::activation::advance_content(
        (&mut frame, &mut view.pages.from),
        (&mut view.camera, &mut view.mixer),
        (target, now),
    );
    frame.apply_completion(view.completion.started, now, view.reduced());
    frame.now = now;
    frame
}
