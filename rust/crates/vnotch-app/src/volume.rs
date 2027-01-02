//! Compact music volume, driven by the same wheel policy and HUD math as WPF.
use crate::motion::{Curve, Frame, SoftSpring, ValueTween, exponential, mix, progress};
use std::sync::Arc;
use vnotch_core::foundation::math::{
    VolumeHudOverscroll, VolumeHudPaletteInput, VolumeHudTransitionInput,
    VolumeHudTransitionParams, volume_hud_palette, volume_hud_transition, volume_overscroll_spring,
};
use vnotch_core::platform::input_policies::{VolumeWheelState, step_volume_wheel};
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_rust::events::{
    EventQueue, LatestReceiver, LatestSender, WM_VNOTCH_WAKE, latest_channel,
};
use vnotch_rust::sys::m10::MediaSessionVolumeHost;

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, SetCapture};
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};
    use windows_sys::core::w;

    struct HiddenWindow(HWND);

    impl HiddenWindow {
        fn new() -> Self {
            // SAFETY: STATIC is a predefined class. The hidden HWND is local to this test thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    w!("STATIC"),
                    w!("Volume test"),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            assert!(!hwnd.is_null());
            Self(hwnd)
        }
    }

    impl Drop for HiddenWindow {
        fn drop(&mut self) {
            // SAFETY: The test thread owns this window.
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn failed_write_and_dismissal_release_only_the_volume_capture() {
        let owner = HiddenWindow::new();
        let other = HiddenWindow::new();
        let mut hud = Volume::default();
        let write = hud.set(0.5, 0.0);
        assert!(hud.begin_drag(owner.0));
        assert!(hud.result(write, None, 2.0).is_none());
        assert!(!hud.dragging());
        // SAFETY: Both test windows are owned by this thread.
        unsafe {
            assert_ne!(GetCapture(), owner.0);
            hud.set(0.3, 3.0);
            assert!(hud.begin_drag(owner.0));
            SetCapture(other.0);
            hud.dismiss();
            assert_eq!(GetCapture(), other.0);
        }
    }

    #[test]
    fn baseline_cannot_write_after_a_click_or_a_session_change() {
        let mut hud = Volume::default();
        let first = hud.wheel(120, 100, 0.0).unwrap();
        assert_eq!(first.level, None);
        hud.suppress(200);
        assert!(hud.result(first, Some((0.5, false)), 40.0).is_none());
        assert!(hud.wheel(120, 6_000_199, 600.0).is_none());
        let second = hud.wheel(120, 6_000_201, 601.0).unwrap();
        hud.dismiss();
        assert!(hud.result(second, Some((0.2, false)), 620.0).is_none());
        assert!(hud.display.is_none());
    }

    #[test]
    fn wheel_and_drag_wait_for_the_right_baseline_and_restore_on_failure() {
        let mut hud = Volume::default();
        let read = hud.wheel(120, 10, 1.0).unwrap();
        let write = hud.result(read, Some((0.5, false)), 10.0).unwrap();
        assert_eq!(write.level, Some(0.55));
        let newer = hud.wheel(-120, 500, 20.0).unwrap();
        assert_eq!(newer.level, Some(0.5));
        assert!(hud.result(write, None, 30.0).is_none());
        assert!(hud.display.is_some());
        let owner = HiddenWindow::new();
        assert!(hud.begin_drag(owner.0));
        let last = hud.drag((14.0, 224.0), true, 40.0);
        assert_eq!(last.level, Some(1.0));
        assert!(hud.deadline().is_none());
        hud.release(80.0);
        // SAFETY: The test owns the hidden window and runs on the capturing thread.
        assert_ne!(unsafe { GetCapture() }, owner.0);
        assert_eq!(hud.deadline(), Some(1280.0));
        assert!(hud.result(last, None, 95.0).is_none());
        assert!(hud.display.is_none());
    }

    #[test]
    fn clipboard_yields_to_active_volume_until_the_exit_begins() -> crate::Result<()> {
        use vnotch_core::platform::CompactPillSlot;
        let mut view = crate::motion::MainView::new(crate::Layout {
            widget: false,
            island: false,
        })?;
        view.volume.set(0.25, 0.0);
        assert!(!view.clipboard_peek(1199.0));
        assert!(view.accepts_device(CompactPillSlot::Charging, 10.0));
        assert!(view.accepts_device(CompactPillSlot::Bluetooth, 10.0));
        assert!(view.clipboard_peek(1200.0));
        Ok(())
    }

    #[test]
    fn hud_uses_absolute_keyframe_times_and_decouples_shell_from_spring() -> crate::Result<()> {
        let spring = SoftSpring::new()?;
        let motion = HudMotion {
            island: true,
            enable_blur: false,
            spring: &spring,
        };
        let base = Frame {
            width: 196.0,
            height: 32.0,
            radius: 14.0,
            ..Default::default()
        };
        let mut hud = Volume::default();
        hud.set(0.5, 0.0);
        let mut frame = base;
        hud.apply(&mut frame, 175.0, motion);
        let amount = exponential(0.5, 6.0);
        let peak = frame.volume.unwrap();
        assert!(peak.scale.0 > 1.0 && peak.scale.1 > 1.0);
        assert!(frame.width > mix(196.0, 240.0, amount) && frame.width < 240.0);
        assert!(frame.height < mix(32.0, 52.0, amount));
        assert!(frame.radius > base.radius && frame.radius <= frame.height * 0.5);
        hud.set(1.1, 400.0);
        hud.apply(&mut frame, 620.0, motion);
        assert_eq!(frame.volume.unwrap().icon_scale, 1.0);
        hud.apply(&mut frame, 820.0, motion);
        assert_eq!(frame.volume.unwrap().shell_scale, (1.0, 1.0));
        Ok(())
    }

    #[test]
    fn visualizer_returns_independently_from_the_thumbnail_during_exit() -> crate::Result<()> {
        let mut hud = Volume::default();
        let spring = SoftSpring::new()?;
        let motion = HudMotion {
            island: true,
            enable_blur: false,
            spring: &spring,
        };
        let base = Frame {
            music: Some(crate::compact_music::Pose {
                alpha: 1.0,
                cover_alpha: 1.0,
                cover_scale: 1.0,
                axes: (1.0, 1.0),
                hide_cover: false,
            }),
            ..Default::default()
        };
        hud.set(0.3, 0.0);
        let mut frame = base;
        hud.apply(&mut frame, 1275.0, motion);
        assert_eq!(frame.volume.unwrap().visualizer_alpha, 0.75);
        assert!((frame.music.unwrap().alpha - exponential(0.3, 6.0)).abs() < 1e-6);
        frame = base;
        hud.apply(&mut frame, 1350.0, motion);
        assert_eq!(frame.volume.unwrap().visualizer_alpha, 1.0);
        assert!(frame.music.unwrap().alpha < 1.0);
        Ok(())
    }

    #[test]
    fn reduced_motion_finishes_in_flight_ticks_and_level_on_the_next_frame() -> crate::Result<()> {
        let spring = SoftSpring::new()?;
        let motion = HudMotion {
            island: false,
            enable_blur: false,
            spring: &spring,
        };
        let mut hud = Volume::default();
        hud.set(0.1, 0.0);
        hud.set(0.75, 100.0);
        hud.reduced = true;
        let mut frame = Frame::default();
        hud.apply(&mut frame, 110.0, motion);
        let pose = frame.volume.unwrap();
        assert_eq!(pose.level, 0.75);
        assert_eq!(pose.tick_scales, target_tick_scales(30));
        assert!(!hud.moving(110.0));
        assert_eq!(hud.deadline(), Some(1300.0));
        hud.reduced = false;
        hud.apply(&mut frame, 115.0, motion);
        assert_eq!(frame.volume.unwrap().tick_scales, pose.tick_scales);
        Ok(())
    }

    #[test]
    fn driver_reply_retargets_muted_ticks_without_extending_the_hold() {
        let mut hud = Volume::default();
        let write = hud.set(0.75, 100.0);
        hud.result(write, Some((0.5, true)), 120.0);
        assert_eq!(hud.deadline(), Some(1300.0));
        let display = hud.display.as_ref().unwrap();
        assert_eq!(display.level, 0.5);
        assert_eq!(display.last_percent, 0);
        assert_eq!(display.active_ticks, 0);
        assert_eq!(display.percent_changed, Some(120.0));
        assert!(hud.moving(570.0));
        assert_eq!(active_ticks_for(0.01, false), 1);
    }

    #[test]
    fn wheel_during_exit_survives_the_previous_hud_deadline() -> crate::Result<()> {
        let spring = SoftSpring::new()?;
        let mut hud = Volume::default();
        hud.set(0.25, 0.0);
        let baseline = hud.wheel(120, 12_500_000, 1250.0).unwrap();
        assert!(baseline.level.is_none());
        hud.apply(
            &mut Frame::default(),
            1550.0,
            HudMotion {
                island: false,
                enable_blur: false,
                spring: &spring,
            },
        );
        let job = hud.result(baseline, Some((0.5, false)), 1600.0).unwrap();
        assert_eq!(job.level, Some(0.55));
        Ok(())
    }

    #[test]
    fn the_indicator_releases_the_compact_slot_after_its_exit() -> crate::Result<()> {
        let mut hud = Volume::default();
        let spring = SoftSpring::new()?;
        let mut frame = Frame {
            width: 196.0,
            height: 32.0,
            radius: 14.0,
            ..Default::default()
        };
        hud.set(1.05, 0.0);
        hud.apply(
            &mut frame,
            350.0,
            HudMotion {
                island: true,
                enable_blur: false,
                spring: &spring,
            },
        );
        assert_eq!(frame.width, 240.0);
        assert_eq!(frame.height, 52.0);
        assert_eq!(frame.radius, 26.0);
        assert_eq!(frame.volume.unwrap().level, 1.0);
        hud.apply(
            &mut frame,
            1541.0,
            HudMotion {
                island: true,
                enable_blur: false,
                spring: &spring,
            },
        );
        assert!(frame.volume.is_none());
        assert!(hud.deadline().is_none());
        Ok(())
    }

    #[test]
    fn mute_state_speaker_pop_and_shell_overscroll_follow_wpf() -> crate::Result<()> {
        let mut hud = Volume::default();
        let spring = SoftSpring::new()?;
        let read = hud.wheel(120, 10, 0.0).unwrap();
        let _ = hud.result(read, Some((0.5, true)), 10.0).unwrap();
        let mut frame = Frame {
            width: 196.0,
            height: 32.0,
            radius: 14.0,
            ..Default::default()
        };
        let motion = HudMotion {
            island: true,
            enable_blur: false,
            spring: &spring,
        };
        hud.apply(&mut frame, 20.0, motion);
        let muted = frame.volume.unwrap();
        assert!(muted.muted);
        assert!(muted.tick_scales[0] < 0.99);
        let _ = hud.set(1.1, 100.0);
        hud.apply(&mut frame, 175.0, motion);
        let popped = frame.volume.unwrap();
        assert!((popped.icon_scale - 1.16).abs() < 0.01);
        assert!(popped.shell_scale.0 > 1.0 && popped.shell_scale.0 < popped.scale.0);
        assert!(hud.moving(200.0));
        Ok(())
    }

    #[test]
    fn media_blur_follows_enter_quad_out_and_exit_exp_out_and_respects_reduced() -> crate::Result<()>
    {
        let spring = SoftSpring::new()?;
        let motion = HudMotion {
            island: false,
            enable_blur: true,
            spring: &spring,
        };
        let mut hud = Volume::default();
        hud.set(0.4, 0.0);
        let mut frame = Frame {
            width: 230.0,
            height: 34.0,
            radius: 14.0,
            ..Default::default()
        };
        hud.apply(&mut frame, 100.0, motion);
        assert!((frame.volume.unwrap().media_blur - 5.25).abs() < 1e-6);
        hud.apply(&mut frame, 200.0, motion);
        assert!((frame.volume.unwrap().media_blur - 7.0).abs() < 1e-6);
        hud.apply(&mut frame, 1200.0, motion);
        assert!((frame.volume.unwrap().media_blur - 6.0).abs() < 1e-6);
        hud.apply(&mut frame, 1325.0, motion);
        let mid_exit = frame.volume.unwrap().media_blur;
        assert!(mid_exit > 0.0 && mid_exit < 6.0);
        hud.apply(&mut frame, 1450.0, motion);
        assert!(frame.volume.unwrap().media_blur.abs() < 1e-6);
        hud.reduced = true;
        hud.set(0.5, 2000.0);
        hud.apply(&mut frame, 2100.0, motion);
        assert!(frame.volume.unwrap().media_blur.abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn hover_origin_morphs_from_hovered_bounds_over_400ms_exp_out() -> crate::Result<()> {
        let spring = SoftSpring::new()?;
        let motion = HudMotion {
            island: false,
            enable_blur: false,
            spring: &spring,
        };
        let base = Frame {
            width: 230.0,
            height: 34.0,
            radius: 14.0,
            music: Some(crate::compact_music::Pose {
                alpha: 1.0,
                cover_alpha: 1.0,
                cover_scale: 1.0,
                axes: (1.0, 1.0),
                hide_cover: false,
            }),
            ..Default::default()
        };
        let hovered = (262.0, 70.0, 24.0, 1.5);
        let mut hud = Volume::default();
        hud.set(0.5, 100.0);
        assert!(hud.needs_origin());
        hud.set_hover_origin(Some(hovered));
        assert!(!hud.needs_origin());
        assert!(hud.moving(480.0));
        let mut start = base;
        hud.apply(&mut start, 100.0, motion);
        assert!((start.width - 262.0).abs() < 1e-6 && (start.height - 70.0).abs() < 1e-6);
        assert!((start.music.unwrap().cover_scale - 1.5).abs() < 1e-6);
        let mut mid = base;
        hud.apply(&mut mid, 200.0, motion);
        assert!((mid.music.unwrap().cover_scale - mix(1.5, 0.76, 0.75)).abs() < 1e-6);
        let mut mid_shell = base;
        hud.apply(&mut mid_shell, 300.0, motion);
        let t = exponential(0.5, 6.0);
        assert!(mid_shell.width > mix(262.0, 274.0, t) && mid_shell.width < 274.0);
        assert!(mid_shell.height > mix(70.0, 54.0, t) && mid_shell.height < 70.0);
        assert!((mid_shell.music.unwrap().cover_scale - 0.76).abs() < 1e-6);
        let mut done = base;
        hud.apply(&mut done, 500.0, motion);
        assert!((done.width - 274.0).abs() < 1e-6 && (done.height - 54.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn drag_updates_coalesce_lock_free_to_latest_volume_task() {
        let (tx, rx) = latest_channel::<Task>();
        for step in 1..=20_u16 {
            assert!(
                tx.publish(Task {
                    app: "spotify.exe".into(),
                    job: Job {
                        version: u64::from(step),
                        level: Some(f32::from(step) / 20.0),
                    },
                })
                .is_ok()
            );
        }
        let task = rx.try_take().unwrap();
        assert_eq!(task.job.version, 20);
        assert_eq!(task.job.level, Some(1.0));
        assert!(rx.try_take().is_err());
    }
}

#[derive(Clone, Copy)]
pub struct Job {
    version: u64,
    level: Option<f32>,
}

struct Task {
    app: String,
    job: Job,
}

// A drag only needs its most recent unprocessed position. Never put a backlog
// of hundreds of COM calls behind a device that has gone to sleep.
type Replies = EventQueue<(Job, Option<(f32, bool)>)>;

struct Worker {
    latest: LatestSender<Task>,
    replies: Arc<Replies>,
}

impl Worker {
    fn run(commands: &LatestReceiver<Task>, output: &Replies) {
        let host = MediaSessionVolumeHost::new();
        while let Ok(Task { app, job }) = commands.recv() {
            if output.target_hwnd() == 0 {
                break;
            }
            let result = match job.level {
                None => host.try_get_volume(&app, &[]),
                Some(level) => host.try_set_volume(&app, level, &[]),
            };
            if let Err(error) = output.push((job, result)) {
                crate::media::report(format_args!("Volume result: {error}"));
            }
        }
    }

    fn start(hwnd: isize) -> std::io::Result<Self> {
        let replies = Arc::new(Replies::new(8, hwnd, WM_VNOTCH_WAKE));
        let output = Arc::clone(&replies);
        let (latest, commands) = latest_channel();
        std::thread::Builder::new()
            .name("session-volume".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                Self::run(&commands, &output);
            })?;
        Ok(Self { latest, replies })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.replies.set_target_hwnd(0);
    }
}

#[derive(Default)]
pub struct Volume {
    worker: Option<Worker>,
    wheel: VolumeWheelState,
    version: u64,
    hud_id: u64,
    pending: Option<f32>,
    display: Option<Display>,
    capture: Option<crate::window::VolumeCapture>,
    pub reduced: bool,
}

struct Display {
    level: f32,
    muted: bool,
    origin_captured: bool,
    active_ticks: i32,
    last_percent: i32,
    shell_from: f64,
    shell_amount: f64,
    hover_origin: Option<(f64, f64, f64, f64)>,
    start: f64,
    hide: f64,
    icon_pop: Option<f64>,
    percent_changed: Option<f64>,
    tick_scales: [ValueTween; 40],
    pulse: Option<(f64, VolumeHudOverscroll)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub level: f64,
    pub muted: bool,
    pub alpha: f64,
    pub visualizer_alpha: f64,
    pub media_blur: f64,
    pub scale: (f64, f64),
    pub offset: (f64, f64),
    pub icon_scale: f64,
    pub shell_scale: (f64, f64),
    pub tick_scales: [f64; 40],
    pub hud_id: u64,
    pub now: f64,
    pub reduced: bool,
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            level: 0.0,
            muted: false,
            alpha: 0.0,
            visualizer_alpha: 0.0,
            media_blur: 0.0,
            scale: (1.0, 1.0),
            offset: (0.0, 0.0),
            icon_scale: 1.0,
            shell_scale: (1.0, 1.0),
            tick_scales: [1.0; 40],
            hud_id: 0,
            now: 0.0,
            reduced: false,
        }
    }
}

fn target_tick_scales(active_ticks: i32) -> [f64; 40] {
    let mut colors = [0; 40];
    let mut scales = [1.0; 40];
    let _ = volume_hud_palette(
        &VolumeHudPaletteInput {
            tick_count: 40,
            active_ticks,
            media_rgb: None,
        },
        &mut colors,
        &mut scales,
    );
    scales
}

fn init_tick_scales(active_ticks: i32, now: f64, reduced: bool) -> [ValueTween; 40] {
    let targets = target_tick_scales(active_ticks);
    let duration = if reduced { 0.0 } else { 150.0 };
    std::array::from_fn(|i| {
        let mut tween = ValueTween::snap(0.28, Curve::AppleOut);
        tween.set(targets[i], now, duration);
        tween
    })
}

fn update_tick_scales(
    tweens: &mut [ValueTween; 40],
    active_ticks: i32,
    (now, reduced): (f64, bool),
) {
    let targets = target_tick_scales(active_ticks);
    let duration = if reduced { 0.0 } else { 150.0 };
    for (tween, target) in tweens.iter_mut().zip(targets) {
        tween.set(target, now, duration);
    }
}

fn active_ticks_for(level: f32, muted: bool) -> i32 {
    if muted {
        0
    } else {
        // Use the same half-up rounding and first audible tick as volume_hud_state.
        round_to_i32_ties_even((f64::from(level) * 40.0).round())
            .clamp(i32::from(level > 0.005), 40)
    }
}

fn icon_pop_scale(start: Option<f64>, now: f64, spring: &SoftSpring, reduced: bool) -> f64 {
    let Some(at) = start.filter(|_| !reduced) else {
        return 1.0;
    };
    let dt = now - at;
    if !(0.0..220.0).contains(&dt) {
        return 1.0;
    }
    if dt < 75.0 {
        let t = progress(dt, 75.0);
        mix(1.0, 1.16, 1.0 - (1.0 - t).powi(2))
    } else {
        1.16 - 0.16 * spring.ease_out(progress(dt - 75.0, 220.0 - 75.0))
    }
}

impl Volume {
    pub fn dismiss(&mut self) {
        self.display = None;
        self.capture = None;
        self.pending = None;
        self.version = self.version.wrapping_add(1);
        self.wheel = VolumeWheelState {
            suppress_until_utc_ticks: self.wheel.suppress_until_utc_ticks,
            ..Default::default()
        };
        if let Some(worker) = &self.worker {
            worker.latest.clear();
        }
    }

    pub fn suppress(&mut self, ticks: i64) {
        self.dismiss();
        self.wheel.suppress_until_utc_ticks = ticks.saturating_add(6_000_000);
    }

    pub fn wheel(&mut self, delta: i16, ticks: i64, now: f64) -> Option<Job> {
        let active = self.active(now);
        let step = step_volume_wheel(&mut self.wheel, i32::from(delta), ticks, active);
        if !step.accepted {
            return None;
        }
        let change = f32::from(i16::try_from(step.volume_delta).ok()?) / 120.0 * 0.05;
        if let Some(display) = &self.display
            && active
        {
            return Some(self.set(display.level + change, now));
        }
        if let Some(pending) = &mut self.pending {
            *pending += change;
            return None;
        }
        self.pending = Some(change);
        self.version = self.version.wrapping_add(1);
        Some(Job {
            version: self.version,
            level: None,
        })
    }

    pub fn active(&self, now: f64) -> bool {
        self.display
            .as_ref()
            .is_some_and(|d| self.dragging() || now < d.hide)
    }

    pub fn begin_drag(&mut self, hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
        if self.capture.is_none() && self.display.is_some() {
            self.capture = crate::window::VolumeCapture::begin(hwnd);
        }
        self.dragging()
    }

    pub fn dragging(&self) -> bool {
        self.capture.is_some()
    }

    pub fn drag(&mut self, (x, width): (f64, f64), rtl: bool, now: f64) -> Job {
        let ratio = (x - 14.0) / (width - 28.0).max(1.0);
        let logical = if rtl { 1.0 - ratio } else { ratio };
        let units = round_to_i32_ties_even(logical.clamp(-1.0, 2.0) * 10_000.0);
        self.set(
            f32::from(i16::try_from(units).unwrap_or_default()) / 10_000.0,
            now,
        )
    }

    pub fn release(&mut self, now: f64) {
        self.capture = None;
        if let Some(display) = &mut self.display {
            display.hide = now + 1200.0;
        }
    }

    pub fn active_ticks(&self) -> Option<i32> {
        self.display.as_ref().map(|d| d.active_ticks)
    }

    pub fn needs_origin(&self) -> bool {
        self.display.as_ref().is_some_and(|d| !d.origin_captured)
    }

    pub fn set_hover_origin(&mut self, origin: Option<(f64, f64, f64, f64)>) {
        if let Some(display) = &mut self.display {
            display.hover_origin = origin;
            display.origin_captured = true;
        }
    }

    fn set(&mut self, requested: f32, now: f64) -> Job {
        let muted = requested <= 0.0001 && self.display.as_ref().is_some_and(|d| d.muted);
        self.set_with_mute((requested, muted), now)
    }

    fn set_with_mute(&mut self, (requested, muted): (f32, bool), now: f64) -> Job {
        self.version = self.version.wrapping_add(1);
        let level = requested.clamp(0.0, 1.0);
        let open = self.active(now);
        if !open {
            self.hud_id = self.hud_id.wrapping_add(1);
        }
        self.display = Some(self.build_display((requested, level), (muted, open), now));
        Job {
            version: self.version,
            level: Some(level),
        }
    }

    fn build_display(
        &mut self,
        (requested, level): (f32, f32),
        (muted, open): (bool, bool),
        now: f64,
    ) -> Display {
        let active_ticks = active_ticks_for(level, muted);
        let percent = if muted {
            0
        } else {
            round_to_i32_ties_even((f64::from(level) * 100.0).round()).clamp(0, 100)
        };
        let (start, shell_amount, shell_from, pulse) =
            self.carry_display_state((requested, level), open, now);
        let (icon_pop, percent_changed, tick_scales) =
            self.next_display_motion(open, (active_ticks, percent), now);
        let (hover_origin, origin_captured) = if open {
            self.display
                .as_ref()
                .map_or((None, false), |d| (d.hover_origin, d.origin_captured))
        } else {
            (None, false)
        };
        Display {
            level,
            muted,
            origin_captured,
            active_ticks,
            last_percent: percent,
            shell_from,
            shell_amount,
            hover_origin,
            start,
            hide: now + 1200.0,
            icon_pop,
            percent_changed,
            tick_scales,
            pulse,
        }
    }

    fn carry_display_state(
        &self,
        (requested, level): (f32, f32),
        open: bool,
        now: f64,
    ) -> (f64, f64, f64, Option<(f64, VolumeHudOverscroll)>) {
        let prev = self.display.as_ref();
        let prior = prev.map_or(level, |d| d.level);
        let open_prev = prev.filter(|_| open);
        let start = open_prev.map_or(now, |d| d.start);
        let shell_amount = prev.map_or(0.0, |d| d.shell_amount);
        let shell_from = open_prev.map_or(shell_amount, |d| d.shell_from);
        let pulse = self
            .overscroll_pulse((requested, level, prior), now)
            .or_else(|| open_prev?.pulse.filter(|(at, _)| now - at < 420.0));
        (start, shell_amount, shell_from, pulse)
    }

    fn overscroll_pulse(
        &self,
        (requested, level, prior): (f32, f32, f32),
        now: f64,
    ) -> Option<(f64, VolumeHudOverscroll)> {
        let limit = if self.dragging() { 0.02 } else { 0.0001 };
        ((requested - level).abs() > limit).then(|| {
            (
                now,
                volume_overscroll_spring(f64::from(prior), f64::from(requested - prior)),
            )
        })
    }

    fn next_display_motion(
        &mut self,
        open: bool,
        (active_ticks, percent): (i32, i32),
        now: f64,
    ) -> (Option<f64>, Option<f64>, [ValueTween; 40]) {
        if open && let Some(prev) = &mut self.display {
            let icon_pop = if prev.active_ticks == active_ticks {
                prev.icon_pop
            } else {
                Some(now)
            };
            let percent_changed = if prev.last_percent == percent {
                prev.percent_changed
            } else {
                Some(now)
            };
            let mut scales = prev.tick_scales;
            update_tick_scales(&mut scales, active_ticks, (now, self.reduced));
            (icon_pop, percent_changed, scales)
        } else {
            (
                None,
                None,
                init_tick_scales(active_ticks, now, self.reduced),
            )
        }
    }

    pub fn submit(&mut self, hwnd: isize, app: &str, job: Job) {
        if self.worker.is_none() {
            match Worker::start(hwnd) {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    crate::media::report(format_args!("Start volume worker: {error}"));
                    self.dismiss();
                    return;
                }
            }
        }
        if let Some(worker) = &self.worker
            && worker
                .latest
                .publish(Task {
                    app: app.into(),
                    job,
                })
                .is_err()
        {
            crate::media::report(format_args!("Volume worker disconnected"));
            self.worker = None;
            self.dismiss();
        }
    }

    fn result(&mut self, job: Job, value: Option<(f32, bool)>, now: f64) -> Option<Job> {
        if job.version != self.version {
            return None;
        }
        let Some((level, muted)) = value.filter(|(v, _)| v.is_finite()) else {
            crate::media::report(format_args!("Media session volume unavailable"));
            self.dismiss();
            return None;
        };
        if let Some(change) = self.pending.take() {
            return Some(self.set_with_mute((level + change, muted), now));
        }
        let level = level.clamp(0.0, 1.0);
        if let Some(display) = &self.display
            && (display.muted != muted || (display.level - level).abs() > f32::EPSILON)
        {
            let hide = display.hide;
            let mut corrected = self.build_display((level, level), (muted, true), now);
            corrected.hide = hide;
            self.display = Some(corrected);
        }
        None
    }

    pub fn receive(&mut self, hwnd: isize, app: &str, now: f64) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        if !worker.replies.is_wake_pending() {
            return false;
        }
        let mut replies = Vec::new();
        worker.replies.drain_into(&mut replies, 8);
        for (job, value) in replies {
            if let Some(write) = self.result(job, value, now) {
                self.submit(hwnd, app, write);
            }
        }
        true
    }

    pub fn deadline(&self) -> Option<f64> {
        self.display
            .as_ref()
            .filter(|_| !self.dragging())
            .map(|d| d.hide)
    }

    pub fn moving(&self, now: f64) -> bool {
        self.display.as_ref().is_some_and(|d| {
            let morph_ms = if d.hover_origin.is_some() {
                400.0
            } else {
                350.0
            };
            !self.reduced
                && (now - d.start < morph_ms
                    || d.icon_pop.is_some_and(|at| now - at < 220.0)
                    || d.percent_changed.is_some_and(|at| now - at < 500.0)
                    || d.tick_scales.iter().any(|t| t.animating(now))
                    || d.pulse.is_some_and(|(at, _)| now - at < 420.0)
                    || !self.dragging() && now >= d.hide)
        })
    }

    pub fn apply(&mut self, frame: &mut Frame, now: f64, motion: HudMotion<'_>) {
        frame.volume = None;
        let dragging = self.dragging();
        let Some(display) = &mut self.display else {
            return;
        };
        let entering = dragging || now < display.hide;
        let t = motion.timing(frame, entering);
        let morph_ms = if entering && display.hover_origin.is_some() {
            400
        } else {
            t.morph_duration_ms
        };
        if self.reduced && entering {
            Self::snap_reduced_display(display, now, f64::from(morph_ms));
        }
        let anchor = if entering {
            display.start
        } else {
            display.hide
        };
        let phase = Phase {
            entering,
            elapsed: now - anchor,
            reduced: self.reduced,
        };
        let morph = phase.progress(morph_ms);
        if !entering && morph >= 1.0 {
            // An in-flight baseline belongs to the next wheel gesture.
            if self.pending.is_some() {
                self.display = None;
            } else {
                self.dismiss();
            }
            return;
        }
        self.apply_pose(frame, (&phase, morph, now), (motion, &t));
    }

    fn snap_reduced_display(display: &mut Display, now: f64, morph_ms: f64) {
        display.start = display.start.min(now - morph_ms);
        display.icon_pop = None;
        display.percent_changed = None;
        display.pulse = None;
        display.tick_scales = target_tick_scales(display.active_ticks)
            .map(|value| ValueTween::snap(value, Curve::AppleOut));
    }

    fn populate_pose_meta(
        &self,
        pose: &mut Pose,
        (display, motion): (&Display, HudMotion<'_>),
        (now, media_blur, visualizer_alpha): (f64, f64, f64),
    ) {
        pose.muted = display.muted;
        pose.media_blur = media_blur;
        pose.icon_scale = icon_pop_scale(display.icon_pop, now, motion.spring, self.reduced);
        pose.tick_scales = std::array::from_fn(|i| display.tick_scales[i].value(now));
        pose.hud_id = self.hud_id;
        pose.now = now;
        pose.reduced = self.reduced;
        pose.visualizer_alpha = visualizer_alpha;
    }

    fn apply_pose(
        &mut self,
        frame: &mut Frame,
        (phase, morph, now): (&Phase, f64, f64),
        (motion, t): (HudMotion<'_>, &VolumeHudTransitionParams),
    ) {
        let Some(display) = &mut self.display else {
            return;
        };
        let shell = exponential(morph, 6.0);
        display.shell_amount = if phase.entering {
            mix(display.shell_from, 1.0, shell)
        } else {
            1.0 - shell
        };
        motion.resize_with_origin(
            frame,
            display.hover_origin.filter(|_| phase.entering),
            display.shell_amount,
        );
        let spring = motion.spring.ease_out(morph);
        let mut pose = phase.pose(f64::from(display.level), spring, t);
        if !self.reduced
            && let Some((at, over)) = display.pulse
        {
            motion.overscroll(&mut pose, (now - at, over), frame.width - 28.0);
        }
        let media_blur = phase.media_blur(motion.enable_blur, t.media_to_blur);
        let start_cover_scale = display.hover_origin.map_or(1.0, |(_, _, _, scale)| scale);
        let vis_alpha = phase.fade_music(frame, spring, start_cover_scale);
        let Some(display) = self.display.as_ref() else {
            return;
        };
        self.populate_pose_meta(&mut pose, (display, motion), (now, media_blur, vis_alpha));
        frame.idle_alpha = 0.0;
        frame.volume = Some(pose);
    }
}

#[derive(Clone, Copy)]
pub struct HudMotion<'a> {
    pub island: bool,
    pub enable_blur: bool,
    pub spring: &'a SoftSpring,
}

impl HudMotion<'_> {
    fn timing(self, frame: &Frame, entering: bool) -> VolumeHudTransitionParams {
        volume_hud_transition(&VolumeHudTransitionInput {
            entering,
            island_mode: self.island,
            enable_blur: self.enable_blur,
            collapsed_width: frame.width,
            collapsed_height: frame.height,
            collapsed_radius: frame.radius,
        })
    }

    fn resize_with_origin(
        &self,
        frame: &mut Frame,
        origin: Option<(f64, f64, f64, f64)>,
        shape: f64,
    ) {
        let target = self.timing(frame, true);
        let (ow, oh, or) = origin
            .map_or((frame.width, frame.height, frame.radius), |(w, h, r, _)| {
                (w, h, r)
            });
        (frame.width, frame.height, frame.radius) = crate::motion::liquid_bounds(
            (ow, oh, or),
            (
                target.target_width,
                target.target_height,
                target.target_corner_radius,
            ),
            shape,
        );
    }

    fn overscroll(&self, pose: &mut Pose, (dt, over): (f64, VolumeHudOverscroll), track: f64) {
        if dt >= 420.0 {
            return;
        }
        let p = if dt < 85.0 {
            1.0 - (1.0 - progress(dt, 85.0)).powi(2)
        } else {
            1.0 - self.spring.ease_out(progress(dt - 85.0, 420.0 - 85.0))
        };
        pose.scale.0 *= mix(1.0, over.scale_x, p);
        pose.scale.1 *= mix(1.0, over.scale_y, p);
        pose.shell_scale.0 = mix(1.0, 1.0 + (over.scale_x - 1.0) * 0.55, p);
        pose.shell_scale.1 = mix(1.0, 1.0 + (over.scale_y - 1.0) * 0.55, p);
        pose.offset.0 =
            p * (over.translate_x + (0.5 - over.origin_x) * track * (over.scale_x - 1.0));
    }
}

struct Phase {
    entering: bool,
    elapsed: f64,
    reduced: bool,
}

impl Phase {
    fn progress(&self, duration: i32) -> f64 {
        if self.reduced {
            1.0
        } else {
            progress(self.elapsed, f64::from(duration))
        }
    }

    fn pose(&self, level: f64, shape: f64, t: &VolumeHudTransitionParams) -> Pose {
        let entering = self.entering;
        let morph = self.progress(t.morph_duration_ms);
        let fade = self.progress(t.fade_duration_ms);
        let a = if entering {
            exponential(fade, 6.0)
        } else {
            (1.0 - fade).powi(2)
        };
        let ease = if entering { shape } else { 1.0 - a };
        Pose {
            level,
            alpha: a,
            scale: (
                t.hud_from_scale_x + (t.hud_to_scale_x - t.hud_from_scale_x) * ease,
                t.hud_from_scale_y + (t.hud_to_scale_y - t.hud_from_scale_y) * ease,
            ),
            offset: (
                0.0,
                mix(
                    t.hud_from_translate_y,
                    t.hud_to_translate_y,
                    if entering {
                        exponential(morph, 6.0)
                    } else {
                        ease
                    },
                ),
            ),
            ..Pose::default()
        }
    }

    fn media_blur(&self, enable_blur: bool, enter_target: f64) -> f64 {
        if !enable_blur || self.reduced {
            return 0.0;
        }
        if self.entering {
            let t = 1.0 - (1.0 - self.progress(200)).powi(2);
            mix(0.0, enter_target, t)
        } else {
            mix(6.0, 0.0, exponential(self.progress(250), 6.0))
        }
    }

    fn fade_music(&self, frame: &mut Frame, spring: f64, start_cover_scale: f64) -> f64 {
        let Some(music) = &mut frame.music else {
            return 0.0;
        };
        if self.entering {
            let ease = 1.0 - (1.0 - self.progress(200)).powi(2);
            let alpha = 1.0 - ease;
            music.alpha *= alpha;
            music.cover_alpha *= alpha;
            music.cover_scale *= mix(start_cover_scale, 0.76, ease);
            return music.alpha;
        }
        let visualizer = music.alpha * (1.0 - (1.0 - self.progress(150)).powi(2));
        let cover_in = exponential(self.progress(250), 6.0);
        music.alpha *= cover_in;
        music.cover_alpha *= cover_in;
        music.cover_scale *= 0.76 + 0.24 * spring;
        visualizer
    }
}
