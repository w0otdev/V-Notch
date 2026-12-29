//! Keep the message queue responsive while waiting for a frame. `WM_TIMER` coalesces
//! fast updates at the desktop timer resolution, including on high-refresh displays.
use super::Result;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use vnotch_core::settings::{MAX_ANIMATION_FPS, MIN_ANIMATION_FPS, NotchSettings};
use vnotch_rust::sys::m04::win32_misc::{
    create_high_res_timer, get_display_frequency, set_waitable_timer,
};
use windows_sys::Win32::Foundation::{HWND, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::INFINITE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
    QS_ALLINPUT, WM_QUIT, WM_TIMER,
};

#[cfg(test)]
mod tests {
    use super::*;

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
    fn glass_gpu_follows_manual_rates_above_display_refresh() -> Result<()> {
        let mut clock = FrameClock::new()?;
        clock.refresh = 144;
        let mut data = NotchSettings::default();
        data.liquid_glass.use_gpu_refraction = true;
        data.liquid_glass.use_ultimate_gpu = false;
        let interval =
            |settings| Duration::from_secs_f64(clock.glass_interval_ms(settings) / 1000.0);
        assert_eq!(interval(&data), Duration::from_nanos(6_944_444));
        data.auto_animation_fps = false;
        data.animation_fps = 550;
        assert_eq!(interval(&data), Duration::from_nanos(1_818_182));
        data.liquid_glass.target_fps = 240;
        assert_eq!(interval(&data), Duration::from_nanos(4_166_667));
        data.liquid_glass.use_gpu_refraction = false;
        assert_eq!(interval(&data), Duration::from_nanos(6_944_444));
        Ok(())
    }

    #[test]
    fn a_slow_view_timer_does_not_throttle_new_glass_frames() -> Result<()> {
        let mut clock = FrameClock::new()?;
        let now = Instant::now();
        let mut settings = NotchSettings::default();
        settings.liquid_glass.use_gpu_refraction = true;
        settings.liquid_glass.target_fps = 240;
        assert!(!clock.can_coalesce_glass(&settings));
        clock.schedule(now, Duration::from_millis(16));
        assert!(!clock.can_coalesce_glass(&settings));
        clock.schedule(now, Duration::from_nanos(4_166_667));
        assert!(clock.can_coalesce_glass(&settings));
        clock.schedule_deadline(now, Duration::from_millis(2), false);
        assert!(!clock.can_coalesce_glass(&settings));
        Ok(())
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
    Duration::from_secs_f64(1.0 / f64::from(animation_fps(settings, refresh)))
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
    pub(super) refresh: u32,
    period: Duration,
    due: Option<Instant>,
    input_serviced: bool,
    periodic: bool,
}

impl FrameClock {
    pub fn new() -> Result<Self> {
        let raw = create_high_res_timer()?;
        // SAFETY: M04 returns a newly created, valid timer with ownership transferred to us.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw as _) };
        let clock = Self {
            handle,
            refresh: 60,
            period: Duration::ZERO,
            due: None,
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

    pub fn glass_interval_ms(&self, data: &NotchSettings) -> f64 {
        let config = &data.liquid_glass;
        let target = if config.target_fps > 0 {
            config.target_fps
        } else {
            animation_fps(data, self.refresh).cast_signed()
        };
        let manual_rate = config.target_fps > 0 || !data.auto_animation_fps;
        vnotch_core::glass::compute_capture_interval_ms(
            target.clamp(30, vnotch_core::glass::policy::MAX_TARGET_FPS),
            self.refresh.cast_signed(),
            config.use_gpu_refraction && (config.use_ultimate_gpu || manual_rate),
        )
    }

    pub fn animating(&self) -> bool {
        self.due.is_some() && self.period <= Duration::from_millis(34)
    }

    pub fn can_coalesce_glass(&self, data: &NotchSettings) -> bool {
        self.periodic
            && self.animating()
            && self.period <= Duration::from_secs_f64(self.glass_interval_ms(data) / 1000.0)
    }

    #[cfg(test)]
    pub(super) const fn scheduled_period(&self) -> Duration {
        self.period
    }

    pub fn schedule(&mut self, start: Instant, period: Duration) {
        self.schedule_deadline(start, period, true);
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
            let lag = now.saturating_duration_since(deadline);
            let missed = u32::try_from(lag.as_nanos() / self.period.as_nanos()).unwrap_or(u32::MAX);
            self.due = Some(deadline + self.period * missed.saturating_add(1));
        }
    }

    fn emit_timer(&mut self, hwnd: HWND, msg: &mut MSG, now: Instant) {
        self.input_serviced = false;
        self.advance(now);
        *msg = MSG {
            hwnd,
            message: WM_TIMER,
            wParam: super::TIMER,
            ..Default::default()
        };
    }

    pub fn next(&mut self, hwnd: HWND, msg: &mut MSG) -> Result<bool> {
        let Some(deadline) = self.due else {
            // SAFETY: No timed work while idle, so block on the UI thread's queue.
            return match unsafe { GetMessageW(msg, null_mut(), 0, 0) } {
                -1 => Err(io::Error::last_os_error().into()),
                0 => Ok(false),
                _ => Ok(true),
            };
        };
        loop {
            let now = Instant::now();
            // Under a sustained input stream, serve one queued message between
            // overdue frames. A slow frame must also yield to the next input.
            let should_peek = !self.input_serviced || now < deadline;
            if should_peek
                // SAFETY: Peek processes synchronous sends before waiting on this thread's queue.
                && unsafe { PeekMessageW(msg, null_mut(), 0, 0, PM_REMOVE) } != 0
            {
                self.input_serviced = true;
                return Ok(msg.message != WM_QUIT);
            }
            // PeekMessageW may dispatch synchronous sent messages; refresh timestamp only if peeked.
            let check = if should_peek { Instant::now() } else { now };
            if check >= deadline {
                self.emit_timer(hwnd, msg, check);
                return Ok(true);
            }
            if self.wait(deadline, check)? {
                self.emit_timer(hwnd, msg, Instant::now());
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
