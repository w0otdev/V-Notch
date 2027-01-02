use super::{NotchView, Result};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use vnotch_core::settings::{MAX_ANIMATION_FPS, MIN_ANIMATION_FPS, NotchSettings};
use vnotch_rust::sys::m04::win32_misc::{
    create_high_res_timer, get_display_frequency, set_waitable_timer,
};
use windows_sys::Win32::Foundation::{HWND, SYSTEMTIME, WAIT_OBJECT_0};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::INFINITE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
    QS_ALLINPUT, WM_QUIT, WM_TIMER,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_frame_advances_under_nonzero_interval_and_schedules_when_hidden() {
        let busy = plan_settings_tick(true, MainTickState::Busy);
        assert!(busy.advance_settings && !busy.skip_main_tick);
        let idle = plan_settings_tick(true, MainTickState::Idle);
        assert!(idle.advance_settings && idle.skip_main_tick);
        let off = plan_settings_tick(false, MainTickState::Idle);
        assert!(!off.advance_settings && !off.skip_main_tick);
        let anim = Duration::from_millis(16);
        assert_eq!(choose_base_interval(true, anim, Duration::ZERO), anim);
        assert_eq!(
            choose_base_interval(true, anim, Duration::from_millis(100)),
            anim
        );
        assert_eq!(
            choose_base_interval(false, anim, Duration::from_millis(50)),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn active_poll_still_ticks_media_player_on_media_view() {
        for active in [false, true] {
            for timer in [false, true] {
                for repaint in [false, true] {
                    let idle = !(active || timer || repaint);
                    assert_eq!(
                        FrameTick::decide(NotchView::Media, (active, timer, repaint)),
                        if idle {
                            FrameTick::Schedule
                        } else {
                            FrameTick::Media
                        }
                    );
                    assert_eq!(
                        FrameTick::decide(NotchView::Compact, (active, timer, repaint)),
                        if idle {
                            FrameTick::Schedule
                        } else {
                            FrameTick::Paint
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn confirmation_uses_the_same_clock_as_the_preview() {
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let settings = NotchSettings {
            animation_fps: 30,
            auto_animation_fps: false,
            ..Default::default()
        };
        let mut confirmation =
            crate::dialogs::Confirmation::new(&locale, "Sample", Default::default(), false)
                .with_fps(dialog_fps(&settings, Some(144)));
        confirmation.advance(0.032);
        assert_eq!(confirmation.pose().opacity, 0.0);
        confirmation.advance(0.002);
        assert!(confirmation.pose().opacity > 0.0);
        assert_eq!(dialog_fps(&NotchSettings::default(), Some(144)), 144);
    }

    #[test]
    fn manual_rate_preserves_fractional_periods_and_automatic_follows_display() {
        let mut data = NotchSettings::default();
        assert_eq!(period(&data, 144), Duration::from_nanos(6_944_444));
        assert_eq!(period(&data, 1), period(&data, 60));
        assert_eq!(animation_fps(&data, 24), 24);
        assert_eq!(animation_fps(&data, 23), 60);
        assert_eq!(animation_fps(&data, 1000), 550);
        assert_eq!(animation_fps(&data, 1001), 60);
        data.auto_animation_fps = false;
        data.animation_fps = 165;
        assert_eq!(period(&data, 60), Duration::from_nanos(6_060_606));
        data.animation_fps = 0;
        assert_eq!(period(&data, 60), Duration::from_nanos(33_333_333));
    }

    #[test]
    fn queued_input_and_overdue_frames_take_turns() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
        let mut msg = MSG::default();
        let mut clock = FrameClock::new()?;
        // SAFETY: Create this test thread's message queue and post two thread-local
        // messages. No window or other thread receives them.
        unsafe {
            PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE);
            assert_ne!(PostMessageW(null_mut(), WM_APP, 1, 0), 0);
            assert_ne!(PostMessageW(null_mut(), WM_APP, 2, 0), 0);
        }
        clock.schedule(
            Instant::now() - Duration::from_secs(1),
            Duration::from_millis(8),
        );
        let mut events = Vec::new();
        for _ in 0..4 {
            clock.due = Some(Instant::now());
            assert!(clock.next(null_mut(), &mut msg)?);
            events.push(msg.message);
        }
        assert_eq!(events, [WM_APP, WM_TIMER, WM_APP, WM_TIMER]);
        Ok(())
    }

    #[test]
    fn glass_and_canvas_wakes_leave_room_for_input_before_an_overdue_frame() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_MOUSEWHEEL};
        let mut msg = MSG::default();
        let mut clock = FrameClock::new()?;
        // SAFETY: These messages are posted only to this test thread's queue.
        unsafe {
            PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE);
            assert_ne!(PostMessageW(null_mut(), super::super::GLASS_FRAME, 0, 0), 0);
            assert_ne!(
                PostMessageW(null_mut(), super::super::CANVAS_FRAME, 0, 0),
                0
            );
            assert_ne!(
                PostMessageW(
                    null_mut(),
                    super::super::glass_win32::MENU_GLASS_FRAME,
                    0,
                    0
                ),
                0
            );
            assert_ne!(PostMessageW(null_mut(), WM_MOUSEWHEEL, 0, 0), 0);
        }
        clock.schedule(
            Instant::now() - Duration::from_secs(1),
            Duration::from_millis(8),
        );
        for expected in [
            super::super::GLASS_FRAME,
            super::super::CANVAS_FRAME,
            super::super::glass_win32::MENU_GLASS_FRAME,
            WM_MOUSEWHEEL,
            WM_TIMER,
        ] {
            assert!(clock.next(null_mut(), &mut msg)?);
            assert_eq!(msg.message, expected);
        }
        Ok(())
    }

    #[test]
    fn slower_panel_timers_do_not_hold_glass_past_the_next_capture() -> Result<()> {
        let mut clock = FrameClock::new()?;
        let mut data = NotchSettings::default();
        clock.refresh = 144;
        data.liquid_glass.target_fps = 144;
        let now = clock.begin_frame();
        assert!(!clock.coalesce_glass(&data));
        for millis in [16, 22] {
            let poll = Duration::from_millis(millis);
            clock.schedule(now, poll);
            assert!(!clock.coalesce_glass(&data));
            clock.frame_start = now + poll - Duration::from_millis(2);
            assert!(clock.coalesce_glass(&data));
            clock.frame_start = now;
        }
        data.liquid_glass.target_fps = 30;
        assert!(clock.coalesce_glass(&data));
        clock.schedule(now, Duration::from_millis(50));
        assert!(!clock.coalesce_glass(&data));
        Ok(())
    }

    #[test]
    fn input_does_not_postpone_deadline_and_missed_frames_do_not_accumulate() -> Result<()> {
        let mut clock = FrameClock::new()?;
        let start = Instant::now();
        let frame = Duration::from_millis(8);
        clock.schedule(start, frame);
        clock.schedule(start + Duration::from_millis(4), frame);
        assert_eq!(clock.due, Some(start + frame));
        clock.advance(start + Duration::from_millis(29));
        assert_eq!(clock.due, Some(start + Duration::from_millis(32)));
        clock.schedule(start, Duration::ZERO);
        assert!(clock.due.is_none());
        Ok(())
    }

    #[test]
    fn menu_deadline_survives_early_wakes_and_skips_missed_frames() -> Result<()> {
        let mut clock = FrameClock::new()?;
        let settings = NotchSettings {
            auto_animation_fps: true,
            ..Default::default()
        };
        clock.refresh = 144;
        let start = clock.begin_frame();
        let period = clock.animation_period(&settings);
        let first = clock.menu_deadline(None, &settings);
        assert_eq!(first, (start + period, period));
        clock.frame_start = start + period / 2;
        assert_eq!(clock.menu_deadline(Some(first), &settings), first);
        clock.frame_start = start + period * 3;
        assert_eq!(
            clock.menu_deadline(Some(first), &settings).0,
            start + period * 4
        );
        clock.refresh = 60;
        assert_eq!(
            clock.menu_deadline(Some(first), &settings).0,
            clock.frame_start + frame_period(60)
        );
        Ok(())
    }

    #[test]
    fn popup_frame_does_not_advance_the_main_deadline() -> Result<()> {
        let mut clock = FrameClock::new()?;
        let mut msg = MSG::default();
        let now = Instant::now();
        let popup = std::ptr::dangling_mut();
        clock.schedule(now, Duration::from_millis(250));
        let main = clock.due;
        clock.input_serviced = true;
        assert!(clock.next_with_popup(null_mut(), &mut msg, Some((popup, now)))?);
        assert_eq!((msg.hwnd, msg.message, msg.wParam), (popup, WM_TIMER, 1));
        assert_eq!(clock.due, main);
        assert_eq!(frame_period(120), Duration::from_nanos(8_333_333));
        Ok(())
    }

    #[test]
    fn oneshot_deadlines_refresh_even_when_duration_repeats() -> Result<()> {
        let mut clock = FrameClock::new()?;
        let start = Instant::now();
        let delay = Duration::from_millis(400);
        clock.schedule_deadline(start, delay, false);
        assert_eq!(clock.due, Some(start + delay));
        let later = start + Duration::from_millis(150);
        clock.schedule_deadline(later, delay, false);
        assert_eq!(clock.due, Some(later + delay));
        let frame = Duration::from_millis(8);
        clock.schedule_deadline(later, frame, true);
        clock.schedule_deadline(later + Duration::from_millis(4), frame, true);
        assert_eq!(clock.due, Some(later + frame));
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MainTickState {
    Idle,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SettingsTickPlan {
    pub(super) advance_settings: bool,
    pub(super) skip_main_tick: bool,
}

pub(super) fn plan_settings_tick(
    settings_navigating: bool,
    main: MainTickState,
) -> SettingsTickPlan {
    SettingsTickPlan {
        advance_settings: settings_navigating,
        skip_main_tick: settings_navigating && main == MainTickState::Idle,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum FrameTick {
    Schedule,
    Paint,
    Media,
}

impl FrameTick {
    pub(super) fn decide(
        target: NotchView,
        (active, needs_timer, repaint): (bool, bool, bool),
    ) -> Self {
        if !active && !needs_timer && !repaint {
            Self::Schedule
        } else if target == NotchView::Media {
            Self::Media
        } else {
            Self::Paint
        }
    }
}

pub(super) fn choose_base_interval(
    popup_animating: bool,
    animation_period: Duration,
    main_interval: Duration,
) -> Duration {
    if popup_animating {
        animation_period
    } else {
        main_interval
    }
}

fn animation_fps(settings: &NotchSettings, refresh: u32) -> u32 {
    if settings.auto_animation_fps {
        match refresh {
            24..=1000 => refresh.min(MAX_ANIMATION_FPS.unsigned_abs()),
            _ => 60,
        }
    } else {
        settings
            .animation_fps
            .clamp(MIN_ANIMATION_FPS, MAX_ANIMATION_FPS)
            .unsigned_abs()
    }
}

fn period(settings: &NotchSettings, refresh: u32) -> Duration {
    frame_period(animation_fps(settings, refresh))
}

pub(super) fn frame_period(fps: u32) -> Duration {
    Duration::from_secs_f64(1.0 / f64::from(fps.max(1)))
}

pub(super) fn next_deadline(deadline: Instant, period: Duration, now: Instant) -> Instant {
    let lag = now.saturating_duration_since(deadline);
    let missed = u32::try_from(lag.as_nanos() / period.as_nanos()).unwrap_or(u32::MAX);
    deadline + period * missed.saturating_add(1)
}

pub(super) fn dialog_fps(settings: &NotchSettings, refresh: Option<u32>) -> u32 {
    let rate = match refresh {
        Some(rate) => rate,
        None if settings.auto_animation_fps => {
            get_display_frequency(None).unwrap_or_else(|error| {
                crate::media::report(format_args!("Dialog display frequency: {error}"));
                60
            })
        }
        None => 60,
    };
    animation_fps(settings, rate)
}

pub(super) struct FrameClock {
    handle: OwnedHandle,
    pub(super) frame_start: Instant,
    pub(super) refresh: u32,
    period: Duration,
    due: Option<Instant>,
    widget_due: Option<Instant>,
    input_serviced: bool,
    periodic: bool,
}

fn delay_until(now: f64, end: f64) -> Duration {
    Duration::from_secs_f64(((end - now) / 1000.0).max(0.000_001))
}

pub(super) struct Feedback<'a> {
    pub(super) gestures: &'a super::gestures::Gestures,
    pub(super) spectrum: &'a crate::visualizer::Spectrum,
    pub(super) view: &'a super::MainView,
    pub(super) thumb_hover: &'a super::CompactThumbHover,
    pub(super) network: &'a super::network_win32::Session,
    pub(super) tooltip: &'a super::Tooltip,
    pub(super) session_unlock: &'a super::session_unlock::Feedback,
}

impl Feedback<'_> {
    fn content_deadlines(&self) -> [Option<f64>; 4] {
        let view = self.view;
        [
            view.notification
                .as_ref()
                .and_then(crate::notification::Banner::deadline),
            view.music.peek_deadline(),
            view.music.hover_deadline(),
            view.music.exit_deadline(),
        ]
    }

    pub(super) fn delays(
        &self,
        now: f64,
        (reduced, unobstructed, show_reminders): (bool, bool, bool),
    ) -> [Option<Duration>; 15] {
        let view = self.view;
        let until = |end| delay_until(now, end);
        let [banner, peek, hover, exit] = self.content_deadlines().map(|end| end.map(until));
        [
            view.volume.deadline().filter(|&e| e > now).map(until),
            view.device.as_ref().and_then(|n| n.delay(now)),
            banner,
            peek,
            hover,
            exit,
            view.timer.caret_deadline(now, reduced).map(until),
            super::update_win32::badge_delay(view, unobstructed),
            self.network.feedback_delay(now),
            self.thumb_hover.enter_deadline().map(until),
            self.gestures.tap_delay(now),
            self.session_unlock.deadline(now).map(until),
            self.tooltip.deadline().map(until),
            self.spectrum.idle_deadline().map(until),
            view.notes.delay(now, show_reminders),
        ]
    }

    pub(super) fn due(&self, now: f64) -> bool {
        self.view
            .device
            .as_ref()
            .is_some_and(|notice| notice.due(now))
            || self
                .content_deadlines()
                .into_iter()
                .flatten()
                .any(|end| now >= end)
            || self
                .thumb_hover
                .enter_deadline()
                .is_some_and(|end| now >= end)
            || self.network.repaint_due(now)
            || self.view.volume.deadline().is_some_and(|end| now >= end)
            || self.tooltip.due_now(now)
            || self.tooltip.animating(now)
            || self.session_unlock.needs_tick(now)
    }
}

impl FrameClock {
    pub(super) fn begin_frame(&mut self) -> Instant {
        self.frame_start = Instant::now();
        self.frame_start
    }

    pub(super) fn frame_elapsed(&self) -> Duration {
        self.frame_start.elapsed()
    }

    pub(super) fn widget_due(&self) -> bool {
        self.widget_due.is_some_and(|due| self.frame_start >= due)
    }

    pub(super) fn poll_interval(
        view: &super::MainView,
        clipboard: &super::tray_win32::Session,
        workers: &super::Workers,
    ) -> Duration {
        if view.camera.polling() {
            Duration::from_millis(16)
        } else if clipboard.active && view.tray.animating_masks() {
            Duration::from_millis(22)
        } else if workers.mixer.active() || clipboard.tray_waiting(&view.tray) {
            Duration::from_millis(50)
        } else if Self::timer_polling(view) {
            Duration::from_millis(100)
        } else if workers.monitoring_system() {
            Duration::from_millis(250)
        } else if super::UsageRefresh::visible(view)
            || clipboard.active && clipboard.history_settings.auto_delete_sensitive
        {
            Duration::from_secs(1)
        } else {
            Duration::ZERO
        }
    }

    pub(super) fn widget_time(
        &mut self,
        frame: &super::Frame,
        view: &super::MainView,
    ) -> SYSTEMTIME {
        let mut time = SYSTEMTIME::default();
        let data = &view.settings;
        let clock = frame.idle_alpha > 0.0
            && matches!(data.idle_widget.as_str(), "time" | "both")
            && (!data.idle_hover_only || view.hovered)
            && data.idle_opacity > 0.0;
        if clock || frame.timer_alpha > 0.0 || (frame.widget && frame.widget_alpha > 0.0) {
            // SAFETY: GetLocalTime fills this stack-local structure synchronously.
            unsafe { GetLocalTime(&raw mut time) };
        }
        let text_clock = view.target() == super::NotchView::Timer
            && data.clock_page_style != "analog"
            || view.target() == super::NotchView::Media
                && matches!(
                    data.expanded_widget.as_str(),
                    "calendar" | "digitalclock" | "wordclock"
                );
        self.widget_due = ((clock || text_clock) && !view.running()).then(|| {
            self.frame_start + crate::widgets::delay(&time, clock && data.idle_show_seconds)
        });

        time
    }

    pub(super) fn view_animating(
        view: &super::MainView,
        renderer: &super::Renderer,
        now: f64,
    ) -> bool {
        view.navigation.animating(now)
            || view.controls.animating(now)
            || view.playback.video.frame_pending()
            || view.playback.moving(now)
            || view.target() != super::NotchView::Compact && view.battery.animating(now)
            || view.needs_high_fps_timer()
            || Self::micro_animations_active(view, renderer, now)
    }

    fn micro_animations_active(
        view: &super::MainView,
        renderer: &super::Renderer,
        now: f64,
    ) -> bool {
        view.timer.animating(now)
            || (view.target() == super::NotchView::Notes && view.notes.animating(now))
            || view.camera.animating(now)
            || view.system.animating(now)
            || view.calendar.animating(now)
            || view.usage_motion.animating(now)
            || renderer.widgets_animating(now)
            || view.micro_extra_animating(now)
    }

    fn timer_polling(view: &super::MainView) -> bool {
        view.needs_timer() || view.timer.state().is_running || view.timer.noise.playing_kind >= 0
    }

    pub fn new() -> Result<Self> {
        let raw = create_high_res_timer()?;
        // SAFETY: M04 returns a newly created, valid timer with ownership transferred to us.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw as _) };
        let clock = Self {
            handle,
            frame_start: Instant::now(),
            refresh: 60,
            period: Duration::ZERO,
            due: None,
            widget_due: None,
            input_serviced: false,
            periodic: true,
        };
        Ok(clock)
    }

    pub fn display_changed(&mut self, device: Option<&[u16]>) {
        match get_display_frequency(device) {
            Ok(value) => self.refresh = value,
            Err(error) => crate::media::report(format_args!("Display frequency: {error}")),
        }
    }

    pub fn animation_period(&self, data: &NotchSettings) -> Duration {
        period(data, self.refresh)
    }

    pub(super) fn menu_deadline(
        &self,
        previous: Option<(Instant, Duration)>,
        settings: &NotchSettings,
    ) -> (Instant, Duration) {
        let step = self.animation_period(settings);
        let start = self.frame_start;
        let due = match previous {
            Some((due, period)) if period == step && start < due => due,
            Some((due, period)) if period == step => next_deadline(due, step, start),
            _ => start + step,
        };
        (due, step)
    }

    pub fn glass_interval_ms(&self, data: &NotchSettings) -> f64 {
        let config = &data.liquid_glass;
        let target = if config.target_fps > 0 {
            config.target_fps
        } else {
            animation_fps(data, self.refresh).cast_signed()
        };
        vnotch_core::glass::compute_capture_interval_ms(
            target.clamp(30, vnotch_core::glass::policy::MAX_TARGET_FPS),
            self.refresh.cast_signed(),
            config.use_gpu_refraction && config.use_ultimate_gpu,
        )
    }

    pub fn animating(&self) -> bool {
        self.due.is_some() && self.period <= Duration::from_millis(34)
    }

    pub(super) fn coalesce_glass(&self, data: &NotchSettings) -> bool {
        self.animating()
            && self.due.is_some_and(|due| {
                due.saturating_duration_since(self.frame_start)
                    <= Duration::from_secs_f64(self.glass_interval_ms(data) * 0.001)
            })
    }

    #[cfg(test)]
    pub(super) const fn scheduled_period(&self) -> Duration {
        self.period
    }

    pub fn schedule(&mut self, start: Instant, period: Duration) {
        self.schedule_deadline(start, period, true);
    }

    pub(super) fn schedule_next(
        &mut self,
        mut interval: Duration,
        delays: impl IntoIterator<Item = Option<Duration>>,
        (visible, trim_due): (bool, Option<Instant>),
    ) {
        let start = self.frame_start;
        let mut periodic = true;
        for until in delays.into_iter().flatten() {
            if interval.is_zero() || until < interval {
                interval = until;
                periodic = false;
            }
        }
        let widget_due = self.widget_due.filter(|_| visible);
        for due in [widget_due, trim_due].into_iter().flatten() {
            let until = due
                .saturating_duration_since(start)
                .max(Duration::from_millis(1));
            if interval.is_zero() || until < interval {
                interval = until;
                periodic = false;
            }
        }
        self.schedule_deadline(start, interval, periodic);
    }

    pub fn schedule_deadline(&mut self, start: Instant, period: Duration, periodic: bool) {
        if !periodic || !self.periodic || self.period != period {
            self.period = period;
            self.periodic = periodic;
            self.input_serviced = false;
            self.due = (!period.is_zero()).then(|| start + period);
        }
    }

    fn advance(&mut self, now: Instant) {
        if let Some(deadline) = self.due {
            self.due = Some(next_deadline(deadline, self.period, now));
        }
    }

    fn emit_timer(&mut self, hwnd: HWND, target: HWND, msg: &mut MSG) {
        self.input_serviced = false;
        if target == hwnd {
            self.advance(Instant::now());
        }
        *msg = MSG {
            hwnd: target,
            message: WM_TIMER,
            wParam: super::TIMER,
            ..Default::default()
        };
    }

    pub fn next(&mut self, hwnd: HWND, msg: &mut MSG) -> Result<bool> {
        self.next_with_popup(hwnd, msg, None)
    }

    pub(super) fn next_with_popup(
        &mut self,
        hwnd: HWND,
        msg: &mut MSG,
        popup: Option<(HWND, Instant)>,
    ) -> Result<bool> {
        let next = self.due.map(|due| (hwnd, due)).into_iter().chain(popup);
        let Some((target, deadline)) = next.min_by_key(|&(_, due)| due) else {
            // SAFETY: No timed work while idle, so block on the UI thread's queue.
            return match unsafe { GetMessageW(msg, null_mut(), 0, 0) } {
                -1 => Err(io::Error::last_os_error().into()),
                0 => Ok(false),
                _ => Ok(true),
            };
        };
        loop {
            let now = Instant::now();
            let should_peek = !self.input_serviced || now < deadline;
            // SAFETY: Peek processes synchronous sends before waiting on this thread's queue.
            if should_peek && unsafe { PeekMessageW(msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                let frame_wake = msg.message == super::glass_win32::MENU_GLASS_FRAME
                    || (msg.hwnd == hwnd
                        && matches!(msg.message, super::GLASS_FRAME | super::CANVAS_FRAME));
                self.input_serviced = !frame_wake || !self.animating();
                return Ok(msg.message != WM_QUIT);
            }
            let check = if should_peek { Instant::now() } else { now };
            if check >= deadline || self.wait(deadline, check)? {
                self.emit_timer(hwnd, target, msg);
                return Ok(true);
            }
        }
    }

    fn wait(&self, deadline: Instant, now: Instant) -> Result<bool> {
        let raw = self.handle.as_raw_handle();
        let ticks = i64::try_from(
            deadline
                .saturating_duration_since(now)
                .as_nanos()
                .div_ceil(100),
        )?;
        if !set_waitable_timer(raw as isize, -ticks.max(1)) {
            return Err(io::Error::last_os_error().into());
        }
        // SAFETY: This clock owns the one timer handle for the entire wait.
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(
                1,
                &raw const raw,
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        match result {
            WAIT_OBJECT_0 => Ok(true),
            1 => Ok(false),
            _ => Err(io::Error::last_os_error().into()),
        }
    }
}
