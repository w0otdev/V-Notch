use super::{NotchSettings, NotchView, Preview, Result, Surface, settings_win32};
use crate::canvas::{Canvas, Rect, Target};
use crate::clock::Clip;
use crate::text::{Font, Weight};
use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use image::RgbaImage;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use vnotch_core::i18n::LocaleService;
use vnotch_core::log::runtime_log::{DEFAULT_SHUTDOWN_TIMEOUT_MS, LogLevel, RuntimeLogEngine};
use vnotch_core::perf::{
    DiagnosticLogEntry, PerfHealthLevel, PerfSampleInput, PerfSnapshot, RuntimeLogInput,
};
use vnotch_core::platform::round_to_i32_ties_even as pixel;
use vnotch_rust::sys::m03::perf::PerfMonitorHost;
use windows_sys::Win32::Foundation::{HWND, POINT, SIZE, WPARAM};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, HTCAPTION, KillTimer, MSG, PostMessageW, SW_HIDE,
    SW_SHOWNOACTIVATE, SendMessageW, SetTimer, ShowWindow, WM_APP, WM_CLOSE, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_TIMER,
};

const BUTTON_TIMER: usize = 2;
const INSPECTOR_PING: u32 = WM_APP + 25;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_ram_meter_uses_the_512_mib_scale() {
        let mut snapshot = PerfSnapshot {
            global_ram_percent: 71.0,
            ..Default::default()
        };
        for (mib, percent) in [(0, 0.0), (128, 25.0), (512, 100.0), (960, 100.0)] {
            snapshot.process_working_set_bytes = mib * 1_048_576;
            assert_eq!(process_ram_percent(&snapshot), percent);
        }
    }

    #[test]
    fn compact_music_preview_does_not_modify_the_real_player() -> Result<()> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            widget: true,
            island: false,
        })?;
        select_view(&mut view, 5, 0.0);
        assert!(view.frame(800.0).music.is_some());
        assert!(!view.music.active());
        assert!(view.playback.snapshot.track.is_empty());
        select_view(&mut view, 6, 900.0);
        assert!(view.frame(1800.0).music.is_none());
        Ok(())
    }

    #[test]
    fn glass_samples_report_completed_frames_and_settle_back_to_idle() {
        let mut meter = GlassMeter::default();
        assert_eq!(meter.sample(0.5), None);
        meter.add(8.0);
        meter.add(4.0);
        assert_eq!(meter.sample(0.5), Some((4.0, 6.0)));
        assert_eq!(meter.sample(0.5), None);
    }

    #[test]
    fn filtered_copy_only_contains_matching_service_events() {
        let mut state = State::default();
        for category in ["MEDIA", "SUBTITLE", "LYRICS", "BATTERY"] {
            state.service.push(DiagnosticLogEntry {
                category: category.into(),
                severity: PerfHealthLevel::Nominal,
                timestamp_utc_ticks: 0,
                message: "sample".into(),
            });
        }
        state.filter = 8;
        let text = state.log_text(true);
        assert!(text.contains("SUBTITLE") && text.contains("LYRICS"));
        assert!(!text.contains("MEDIA") && !text.contains("BATTERY"));
        assert!(state.log_text(false).is_empty());
    }

    #[test]
    fn hidden_inspector_uploads_both_panel_sizes_and_samples_the_process() -> Result<()> {
        let hwnd = settings_win32::create_popup(std::ptr::null_mut(), POINT::default(), true)?;
        let result = (|| -> Result<()> {
            let worker = Worker::start()?;
            worker.input.send(PerfSampleInput {
                fps: 60.0,
                hz: 60,
                frame_time_ms: 16.67,
                ..Default::default()
            })?;
            let sample = worker
                .output
                .recv_timeout(std::time::Duration::from_secs(10))?;
            assert!(sample.snapshot.process_working_set_bytes > 0);
            assert_eq!(sample.snapshot.refresh_rate_hz, 60);
            let state = State {
                sample: sample.snapshot,
                ..Default::default()
            };
            for logs in [false, true] {
                let mut surface = Inspector::allocate(hwnd, logs, [false; 4], "en")?;
                let mut flags = Flags::default();
                flags.set(Flags::LOGS, logs);
                surface.renderer.draw(&State {
                    flags,
                    sample: state.sample,
                    ..Default::default()
                })?;
                surface.upload(|panel| (&panel.image, panel.clip()))?;
                surface.show_at(hwnd, POINT::default(), 255)?;
                assert_eq!(settings_win32::bounds(hwnd)?.right, surface.size.cx);
            }
            Ok(())
        })();
        // SAFETY: This test owns the popup and never makes it visible.
        unsafe { DestroyWindow(hwnd) };
        result
    }

    #[test]
    fn inspector_hides_and_restores_with_app_visibility() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
        let owner = settings_win32::create_popup(std::ptr::null_mut(), POINT::default(), true)?;
        let result = (|| -> Result<()> {
            let mut inspector = Inspector::new(owner, &NotchSettings::default(), true)?;
            // SAFETY: `inspector.hwnd` is owned by this test on the current thread.
            let initially_visible = unsafe { IsWindowVisible(inspector.hwnd) };
            assert!(inspector.hidden && inspector.worker.is_none() && initially_visible == 0);
            inspector.set_hidden(false);
            // SAFETY: `inspector.hwnd` is owned by this test on the current thread.
            let shown_visible = unsafe { IsWindowVisible(inspector.hwnd) };
            assert!(!inspector.hidden && inspector.worker.is_some() && shown_visible != 0);
            inspector.pressed = Some(Action::Logs);
            inspector.state.menu = Some(Menu::Filter);
            inspector.set_hidden(true);
            assert!(inspector.hidden && inspector.worker.is_none() && inspector.pressed.is_none());
            assert!(inspector.state.menu.is_none() && !inspector.active_at(POINT { x: 20, y: 20 }));
            // SAFETY: `inspector.hwnd` is owned by this test on the current thread.
            assert_eq!(unsafe { IsWindowVisible(inspector.hwnd) }, 0);
            Ok(())
        })();
        // SAFETY: This test owns the temporary owner popup.
        unsafe { DestroyWindow(owner) };
        result
    }

    #[test]
    fn inspector_surface_is_opaque_and_valid_premultiplied() -> Result<()> {
        for dpi in [96, 120, 144] {
            for logs in [false, true] {
                let mut flags = Flags::default();
                flags.set(Flags::LOGS, logs);
                let state = State {
                    flags,
                    ..Default::default()
                };
                let mut panel = Panel::new(dpi, logs, state.collapsed, "en")?;
                panel.draw(&state)?;
                assert!(
                    panel
                        .image
                        .pixels()
                        .all(|p| p.0[..3].iter().all(|&c| c <= p[3])),
                    "invalid premultiplied pixel at dpi={dpi} logs={logs}"
                );
                let main_px = panel
                    .image
                    .get_pixel(panel.image.width().min(100), panel.image.height() / 2);
                assert_eq!(main_px[3], 255, "main inspector panel must be opaque");
                if logs {
                    let gap_x = pixel(354.0 * panel.scale).unsigned_abs();
                    let logs_x = pixel(500.0 * panel.scale).unsigned_abs();
                    let mid_y = panel.image.height() / 2;
                    assert_eq!(panel.image.get_pixel(gap_x, mid_y)[3], 0);
                    assert_eq!(panel.image.get_pixel(logs_x, mid_y)[3], 255);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn dev_tools_views_and_buttons_expose_all_pages_and_actions() -> Result<()> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            widget: true,
            island: false,
        })?;
        select_view(&mut view, 7, 0.0);
        assert_eq!(view.target(), NotchView::Camera);
        select_view(&mut view, 8, 100.0);
        assert_eq!(view.target(), NotchView::AiUsage);

        let state = State::default();
        let mut panel = Panel::new(96, false, state.collapsed, "en")?;
        panel.draw(&state)?;
        for expected in [
            Action::TestToast,
            Action::TestCopy,
            Action::TestCharge,
            Action::TestBluetooth,
            Action::TrimMemory,
            Action::OpenData,
            Action::ToggleIsland,
            Action::ToggleReducedMotion,
        ] {
            assert!(panel.hits.iter().any(|(_, a)| *a == expected));
        }
        Ok(())
    }

    #[test]
    fn collapsed_sections_release_their_height_at_every_dpi() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut state = State::default();
            let mut previous = HEIGHT;
            for section in 0..4 {
                state.collapsed[section] = true;
                let mut panel = Panel::new(dpi, false, state.collapsed, "en")?;
                panel.draw(&state)?;
                assert!(panel.height < previous);
                assert_eq!(
                    panel.image.height(),
                    pixel(panel.height * panel.scale).unsigned_abs()
                );
                assert!(
                    panel
                        .hits
                        .iter()
                        .all(|([_, top, _, h], _)| *top + *h <= panel.height)
                );
                previous = panel.height;
            }
        }
        Ok(())
    }

    #[test]
    fn inspector_sections_and_filters_follow_the_visible_layout() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut state = State::default();
            let mut panel = Panel::new(dpi, false, state.collapsed, "vi")?;
            panel.draw(&state)?;
            assert_eq!(
                panel.image.width(),
                pixel(350.0 * f64::from(dpi) / 96.0).unsigned_abs()
            );
            assert!(panel.hits.iter().any(|(_, a)| *a == Action::Copy(false)));
            state.collapsed[2] = true;
            state.flags.set(Flags::LOGS, true);
            state.menu = Some(Menu::Filter);
            let mut panel = Panel::new(dpi, true, state.collapsed, "en")?;
            panel.draw(&state)?;
            assert!(!panel.hits.iter().any(|(_, a)| *a == Action::Copy(false)));
            assert!(
                panel
                    .hits
                    .iter()
                    .any(|(_, a)| *a == Action::Select(Menu::Filter, 8))
            );
            assert!(panel.hits.iter().any(|(_, a)| *a == Action::Clear(true)));
        }
        Ok(())
    }

    #[test]
    fn service_log_hub_scrubs_buffers_and_replays_into_perf_monitor() {
        let mut hub = ServiceLogHub::default();
        hub.record(
            PerfHealthLevel::Nominal,
            "SESSION",
            "token=sk-proj-TestKey1234567890",
        );
        hub.record(PerfHealthLevel::Warning, "FILE-CLEANUP", "Removed 2 files");
        assert_eq!(hub.entries.len(), 2);
        assert!(!hub.entries[0].message.contains("sk-proj-TestKey1234567890"));
        let monitor = Arc::new(PerfMonitorHost::new(false));
        let replayed = hub.bind_monitor(&monitor);
        replay_entries(&monitor, &replayed);
        let after_replay = monitor.get_logs(true);
        assert!(after_replay.iter().any(|e| e.category == "SESSION"));
        assert!(after_replay.iter().any(|e| e.category == "FILE-CLEANUP"));
        let live = hub.record(PerfHealthLevel::Nominal, "SYSTEM", "Application startup");
        if let Some((host, entry)) = live {
            let _ = host.push_log(entry.severity, &entry.category, &entry.message);
        }
        let logs = monitor.get_logs(true);
        assert_eq!(logs.len(), after_replay.len() + 1);
        let last = logs.last().unwrap();
        assert_eq!(last.category, "SYSTEM");
        assert!(format_entry(last).contains("[SYSTEM] Application startup"));
    }

    #[test]
    fn closed_service_log_hub_caps_buffer_at_64_entries() {
        let mut hub = ServiceLogHub::default();
        for i in 0..120 {
            hub.record(PerfHealthLevel::Nominal, "SYSTEM", &format!("event {i}"));
        }
        assert_eq!(hub.entries.len(), MAX_BUFFERED_SERVICE_LOGS_CLOSED);
        assert!(hub.entries.front().unwrap().message.contains("event 56"));
        assert!(hub.entries.back().unwrap().message.contains("event 119"));
    }

    #[test]
    fn format_entry_includes_utc_hms_and_select_view_auto_locks() {
        let entry = DiagnosticLogEntry {
            timestamp_utc_ticks: DOTNET_UNIX_EPOCH_TICKS + (3661 * 10_000_000),
            severity: PerfHealthLevel::Nominal,
            category: "SYSTEM".into(),
            message: "Ready".into(),
        };
        assert_eq!(format_entry(&entry), "01:01:01 [SYSTEM] Ready");
        let zero = DiagnosticLogEntry {
            timestamp_utc_ticks: 0,
            ..entry
        };
        assert_eq!(format_entry(&zero), "[SYSTEM] Ready");
        let mut state = State::default();
        state.select_menu(Menu::View, 2);
        assert_eq!(state.view, 2);
        assert!(state.flags.has(Flags::LOCKED));
        state.flags.set(Flags::LOCKED, false);
        state.select_menu(Menu::View, 0);
        assert!(!state.flags.has(Flags::LOCKED));
    }

    #[test]
    fn select_view_index_zero_clears_preview_music() -> Result<()> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        select_view(&mut view, 5, 0.0);
        assert!(view.preview_music);
        select_view(&mut view, 0, 10.0);
        assert!(!view.preview_music);
        Ok(())
    }

    #[test]
    fn frame_meter_reports_true_render_duration_instead_of_inverse_fps() {
        let mut meter = FrameMeter::default();
        assert_eq!(meter.metrics(0.5), (0.0, 0.0, 0.0));
        meter.add(Duration::from_micros(800));
        let (fps, frame_time_ms, max_ms) = meter.metrics(0.5);
        assert!((fps - 2.0).abs() < 1e-6);
        assert!((frame_time_ms - 0.8).abs() < 1e-6);
        assert!((max_ms - 0.8).abs() < 1e-6);
        let monitor = PerfMonitorHost::new(false);
        let _ = monitor.tick(&PerfSampleInput {
            fps,
            hz: 144,
            frame_time_ms,
            ..Default::default()
        });
        assert!(
            monitor
                .get_logs(false)
                .iter()
                .all(|e| e.category != "BOTTLENECK-FPS")
        );
        meter.add(Duration::from_micros(1_200));
        let (fps2, avg2, max2) = meter.metrics(0.5);
        assert!((fps2 - 4.0).abs() < 1e-6);
        assert!((avg2 - 1.0).abs() < 1e-6);
        assert!((max2 - 1.2).abs() < 1e-6);
        meter.reset();
        assert_eq!(meter.metrics(0.5), (0.0, 0.0, 0.0));
    }

    #[test]
    fn ui_latency_meter_tracks_ping_turn_max_and_window_resets() {
        let t0 = Instant::now();
        let mut meter = UiLatencyMeter::default();
        let seq = meter.begin_ping(t0).unwrap();
        assert!(meter.begin_ping(t0).is_none());
        assert!(meter.complete_ping(seq.wrapping_add(1), t0).is_none());
        let ping_ms = meter
            .complete_ping(seq, t0 + Duration::from_micros(400))
            .unwrap();
        assert!((ping_ms - 0.4).abs() < 1e-6);
        assert!((meter.latency_ms(t0 + Duration::from_millis(5)) - 0.4).abs() < 1e-6);
        meter.record_turn(Duration::from_micros(1_250));
        assert!((meter.latency_ms(t0 + Duration::from_millis(5)) - 1.25).abs() < 1e-6);
        meter.reset_window();
        assert!((meter.latency_ms(t0 + Duration::from_millis(5)) - 0.4).abs() < 1e-6);
        meter.reset_all();
        assert_eq!(meter.latency_ms(t0 + Duration::from_millis(5)), 0.0);
        assert_ne!(meter.begin_ping(t0), Some(seq));
    }

    #[test]
    fn inspector_ping_roundtrips_through_win32_message_queue() -> Result<()> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
        assert_ne!(INSPECTOR_PING, super::super::REPOSITION);
        assert_ne!(INSPECTOR_PING, settings_win32::CANCEL);
        let owner = settings_win32::create_popup(std::ptr::null_mut(), POINT::default(), true)?;
        let res = (|| -> Result<()> {
            let mut inspector = Inspector::new(owner, &NotchSettings::default(), true)?;
            inspector.hidden = false;
            inspector.post_ping();
            inspector.post_ping();
            let mut msg = MSG::default();
            // SAFETY: Drains the synthetic INSPECTOR_PING posted to this thread-owned HWND.
            let got = unsafe {
                PeekMessageW(
                    &raw mut msg,
                    inspector.hwnd,
                    INSPECTOR_PING,
                    INSPECTOR_PING,
                    PM_REMOVE,
                )
            };
            assert_ne!(got, 0);
            let mut extra = MSG::default();
            // SAFETY: Confirms duplicate post_ping while in flight did not queue a second message.
            let duplicate = unsafe {
                PeekMessageW(
                    &raw mut extra,
                    inspector.hwnd,
                    INSPECTOR_PING,
                    INSPECTOR_PING,
                    PM_REMOVE,
                )
            };
            assert_eq!(duplicate, 0);
            inspector.complete_ping(msg.wParam);
            assert!(inspector.ui_latency.ping_sent.is_none());
            let measured = inspector.ui_latency.latency_ms(Instant::now());
            assert!(measured.is_finite() && (0.0..20.0).contains(&measured));
            inspector.hidden = true;
            Ok(())
        })();
        // SAFETY: This test owns the temporary owner popup.
        unsafe { DestroyWindow(owner) };
        res
    }

    #[test]
    fn paint_card_fast_path_matches_scalar_bit_for_bit() {
        for dpi in [96_u32, 120, 144, 192] {
            let scale = f64::from(dpi) / 96.0;
            let style = CardStyle {
                radius: 6.0,
                scale,
                border: [51, 51, 60],
                fill: [30, 30, 34],
            };
            for (rect, w_dip, h_dip) in [
                ([0.0, 0.0, 350.0, 220.0], 350.0, 220.0),
                ([358.0, 0.0, 460.0, 220.0], 818.0, 220.0),
            ] {
                let w = pixel(w_dip * scale).unsigned_abs();
                let h = pixel(h_dip * scale).unsigned_abs();
                let mut fast = RgbaImage::from_pixel(w, h, image::Rgba([9, 8, 7, 6]));
                let mut scalar = RgbaImage::from_pixel(w, h, image::Rgba([9, 8, 7, 6]));
                paint_card(&mut fast, rect, style);
                paint_card_scalar_reference(&mut scalar, rect, style);
                assert_eq!(fast.as_raw(), scalar.as_raw(), "dpi={dpi} w_dip={w_dip}");
            }
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Reference scalar SDF test mirrors production pixel clamping"
    )]
    fn paint_card_scalar_reference(image: &mut RgbaImage, [x, y, w, h]: Rect, style: CardStyle) {
        let scale = style.scale;
        let left = (x * scale).floor().max(0.0) as u32;
        let top = (y * scale).floor().max(0.0) as u32;
        let right = ((x + w) * scale)
            .ceil()
            .max(0.0)
            .min(f64::from(image.width())) as u32;
        let bottom = ((y + h) * scale)
            .ceil()
            .max(0.0)
            .min(f64::from(image.height())) as u32;
        let (cx, cy) = ((x + w * 0.5) * scale, (y + h * 0.5) * scale);
        let (half_w, half_h) = (w * 0.5 * scale, h * 0.5 * scale);
        let rad = style.radius.min(w * 0.5).min(h * 0.5) * scale;
        let stride = image.width() as usize;
        let (pixels, _) = image.as_mut().as_chunks_mut::<4>();
        for py in top..bottom {
            let dy = (f64::from(py) + 0.5 - cy).abs() - (half_h - rad);
            let row = &mut pixels[py as usize * stride..][..stride];
            paint_card_row_scalar(row, (left, right), (cx, half_w, rad, dy), style);
        }
    }
}

const MAX_BUFFERED_SERVICE_LOGS_CLOSED: usize = 64;
const MAX_BUFFERED_SERVICE_LOGS_OPEN: usize = 256;
const DOTNET_UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;

static SERVICE_LOGS: OnceLock<Mutex<ServiceLogHub>> = OnceLock::new();

#[derive(Default)]
struct ServiceLogHub {
    entries: VecDeque<DiagnosticLogEntry>,
    monitor: Weak<PerfMonitorHost>,
    runtime_log: Option<RuntimeLogEngine>,
}

fn service_logs() -> &'static Mutex<ServiceLogHub> {
    SERVICE_LOGS.get_or_init(|| Mutex::new(ServiceLogHub::default()))
}

fn utc_ticks_now() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = i64::try_from(elapsed.as_secs()).unwrap_or(0);
    let sub = i64::from(elapsed.subsec_nanos() / 100);
    DOTNET_UNIX_EPOCH_TICKS
        .saturating_add(secs.saturating_mul(10_000_000))
        .saturating_add(sub)
}

fn format_utc_hms(utc_ticks: i64) -> String {
    let day = (utc_ticks / 10_000_000).rem_euclid(86_400);
    let hours = day / 3600;
    let minutes = (day % 3600) / 60;
    let seconds = day % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn format_entry(entry: &DiagnosticLogEntry) -> String {
    if entry.timestamp_utc_ticks > 0 {
        format!(
            "{} [{}] {}",
            format_utc_hms(entry.timestamp_utc_ticks),
            entry.category,
            entry.message
        )
    } else {
        format!("[{}] {}", entry.category, entry.message)
    }
}

const fn runtime_log_level(severity: PerfHealthLevel) -> LogLevel {
    match severity {
        PerfHealthLevel::Nominal => LogLevel::Info,
        PerfHealthLevel::Warning => LogLevel::Warn,
        PerfHealthLevel::Critical => LogLevel::Error,
    }
}

impl ServiceLogHub {
    fn record(
        &mut self,
        severity: PerfHealthLevel,
        category: &str,
        message: &str,
    ) -> Option<(Arc<PerfMonitorHost>, DiagnosticLogEntry)> {
        let scrubbed = RuntimeLogEngine::scrub_only(message);
        if let Some(log) = &self.runtime_log {
            let level = runtime_log_level(severity);
            let _ = log.enqueue_scrubbed(level, category, &scrubbed);
        }
        let entry = DiagnosticLogEntry {
            timestamp_utc_ticks: utc_ticks_now(),
            severity,
            category: category.to_owned(),
            message: scrubbed,
        };
        let monitor = self.monitor.upgrade();
        let cap = if monitor.is_some() {
            MAX_BUFFERED_SERVICE_LOGS_OPEN
        } else {
            MAX_BUFFERED_SERVICE_LOGS_CLOSED
        };
        while self.entries.len() >= cap {
            let _ = self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());
        monitor.map(|host| (host, entry))
    }

    fn trim_closed(&mut self) {
        if self.monitor.strong_count() > 0 {
            return;
        }
        while self.entries.len() > MAX_BUFFERED_SERVICE_LOGS_CLOSED {
            let _ = self.entries.pop_front();
        }
        self.entries.shrink_to_fit();
    }

    fn bind_monitor(&mut self, monitor: &Arc<PerfMonitorHost>) -> Vec<DiagnosticLogEntry> {
        self.monitor = Arc::downgrade(monitor);
        self.entries.iter().cloned().collect()
    }
}

fn replay_entries(monitor: &PerfMonitorHost, entries: &[DiagnosticLogEntry]) {
    let _ = monitor.set_verbose(true);
    for entry in entries {
        monitor.push_direct_log(
            true,
            RuntimeLogInput {
                severity: entry.severity,
                category: &entry.category,
                message: &entry.message,
            },
        );
    }
}

fn attach_monitor(monitor: &Arc<PerfMonitorHost>) {
    let buffered = service_logs()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .bind_monitor(monitor);
    replay_entries(monitor, &buffered);
    crate::media::observe_logs(monitor);
}

pub(super) fn log_service(severity: PerfHealthLevel, category: &str, message: &str) {
    let forward = service_logs()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .record(severity, category, message);
    if let Some((host, entry)) = forward {
        let _ = host.push_log(entry.severity, &entry.category, &entry.message);
    }
}

pub(super) fn trim_service_logs() {
    service_logs()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .trim_closed();
}

pub(super) fn start_runtime_log(path: &Path, enabled: bool) {
    crate::settings::register_log_clearer(clear_runtime_log);
    let level = if enabled {
        LogLevel::Debug
    } else {
        LogLevel::None
    };
    match RuntimeLogEngine::create(path, level, true) {
        Ok(engine) => {
            let previous = service_logs()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .runtime_log
                .replace(engine);
            if let Some(old) = previous {
                let _ = old.shutdown(DEFAULT_SHUTDOWN_TIMEOUT_MS);
            }
        }
        Err(error) => crate::media::report(format_args!("Starting runtime log: {error}")),
    }
}

pub(super) fn clear_runtime_log() -> Result<()> {
    let roaming = vnotch_rust::sys::setup_fs::query_known_setup_folders().roaming_app_data;
    let logs_dir = (!roaming.trim().is_empty()).then(|| {
        Path::new(&roaming)
            .join(vnotch_core::security::paths::DIRECTORY_NAME)
            .join("logs")
    });
    let had_active = {
        let guard = service_logs()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(log) = &guard.runtime_log {
            log.clear(None)?;
            true
        } else {
            false
        }
    };
    if let Some(dir) = logs_dir {
        if !had_active {
            let path = dir.join("vnotch-debug.log");
            if path.exists() {
                let offline = RuntimeLogEngine::create(&path, LogLevel::None, false)?;
                offline.clear(None)?;
            }
        }
        crate::settings::clear_crash_logs_in(&dir)?;
    }
    Ok(())
}

pub(super) fn set_runtime_log_enabled(enabled: bool) {
    let level = if enabled {
        LogLevel::Debug
    } else {
        LogLevel::None
    };
    if let Some(log) = &service_logs()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .runtime_log
    {
        log.set_level(level, enabled);
    }
}

pub(super) fn shutdown_runtime_log() {
    let existing = service_logs()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .runtime_log
        .take();
    if let Some(log) = existing {
        let _ = log.shutdown(DEFAULT_SHUTDOWN_TIMEOUT_MS);
    }
}

const VIEWS: [&str; 10] = [
    "debug.currentView",
    "debug.mediaPlayer",
    "nav.clipboard",
    "debug.timerClock",
    "debug.audioRouter",
    "debug.compactPill",
    "debug.collapsed",
    "nav.camera",
    "nav.aiUsage",
    "nav.notes",
];
const FILTERS: [&str; 11] = [
    "debug.allCategories",
    "debug.mediaFilter",
    "nav.audio",
    "debug.batteryPower",
    "spotlight.system.bluetooth",
    "Spotify",
    "settings.widget.weather",
    "settings.spotlight",
    "debug.subtitlesLyrics",
    "settings.skin.liquidglass",
    "debug.memoryGc",
];
const TAGS: [&[&str]; 11] = [
    &[],
    &["MEDIA"],
    &["AUDIO"],
    &["BATTERY"],
    &["BLUETOOTH"],
    &["SPOTIFY"],
    &["WEATHER"],
    &["SPOTLIGHT"],
    &["SUBTITLE", "LYRICS"],
    &["LIQUIDGLASS", "GLASS"],
    &["MEMORY", "GC", "CROP"],
];
const HEIGHT: f64 = 709.0;
const METRICS_HEIGHT: f64 = 96.0;
const ALERTS_HEIGHT: f64 = 146.0;
const DEV_TOOLS_HEIGHT: f64 = 82.0;

fn panel_height(collapsed: [bool; 4]) -> f64 {
    let [process, system, alerts, dev_tools] = collapsed;
    HEIGHT
        - f64::from(process) * METRICS_HEIGHT
        - f64::from(system) * METRICS_HEIGHT
        - f64::from(alerts) * ALERTS_HEIGHT
        - f64::from(dev_tools) * DEV_TOOLS_HEIGHT
}
const TEXT: [u8; 3] = [224, 224, 230];
const BLUE: [u8; 3] = [100, 210, 255];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    View,
    Filter,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Close,
    Reset,
    Drag,
    Lock,
    Logs,
    Toggle(usize),
    Menu(Menu),
    Select(Menu, usize),
    Copy(bool),
    Clear(bool),
    TestToast,
    TestCopy,
    TestCharge,
    TestBluetooth,
    TrimMemory,
    OpenData,
    ToggleIsland,
    ToggleReducedMotion,
}

#[derive(Clone, Copy, Default)]
struct Flags(u8);

impl Flags {
    const LOGS: u8 = 1 << 0;
    const LOCKED: u8 = 1 << 1;
    const DRAGGABLE: u8 = 1 << 2;
    const ISLAND_MODE: u8 = 1 << 4;
    const REDUCED_MOTION: u8 = 1 << 5;
    const TEST_BT_CONNECTED: u8 = 1 << 6;
    const TEST_CHARGE_HIGH: u8 = 1 << 7;

    fn has(self, mask: u8) -> bool {
        (self.0 & mask) != 0
    }

    fn set(&mut self, mask: u8, on: bool) {
        if on {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }

    fn toggle(&mut self, mask: u8) -> bool {
        self.0 ^= mask;
        self.has(mask)
    }
}

#[derive(Default)]
struct State {
    sample: PerfSnapshot,
    glass: Option<(f64, f64)>,
    alerts: Vec<DiagnosticLogEntry>,
    service: Vec<DiagnosticLogEntry>,
    view: usize,
    filter: usize,
    menu: Option<Menu>,
    liquid: bool,
    menu_progress: f64,
    menu_start: Option<f64>,
    closing_menu: Option<(Menu, f64, f64)>,
    collapsed: [bool; 4],
    flags: Flags,
    test_toast_seq: u32,
    offsets: [usize; 2],
    copied: Option<(bool, Instant)>,
}

impl State {
    fn from_settings(data: &NotchSettings) -> Self {
        let mut state = Self {
            liquid: data.notch_style.eq_ignore_ascii_case("liquidglass"),
            menu_progress: 1.,
            ..Self::default()
        };
        state
            .flags
            .set(Flags::ISLAND_MODE, data.enable_dynamic_island_mode);
        state
    }

    fn advance_menu(&mut self, now: f64, reduced: bool) -> bool {
        if !self.liquid || reduced {
            self.menu_progress = 1.;
            self.menu_start = None;
            self.closing_menu = None;
            return false;
        }
        if let Some((_, start, from)) = self.closing_menu {
            self.menu_progress =
                from * crate::menu_motion::menu_progress((now - start) / 1000., true);
            if self.menu_progress <= 0. {
                self.closing_menu = None;
            }
        } else if let Some(start) = self.menu_start {
            self.menu_progress = crate::menu_motion::menu_progress((now - start) / 1000., false);
            if self.menu_progress >= 1. {
                self.menu_start = None;
            }
        }
        self.menu_start.is_some() || self.closing_menu.is_some()
    }

    fn dismiss_menu(&mut self, now: f64) -> bool {
        let Some(menu) = self.menu.take() else {
            return false;
        };
        self.menu_start = None;
        self.closing_menu = self.liquid.then_some((menu, now, self.menu_progress));
        true
    }

    fn entries(&self, service: bool) -> impl DoubleEndedIterator<Item = &DiagnosticLogEntry> {
        let items = if service { &self.service } else { &self.alerts };
        items.iter().filter(move |item| {
            !service
                || self.filter == 0
                || TAGS[self.filter].iter().any(|key| {
                    item.category
                        .get(..key.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(key))
                })
        })
    }

    fn log_text(&self, service: bool) -> String {
        self.entries(service)
            .map(format_entry)
            .collect::<Vec<_>>()
            .join("\r\n")
    }

    fn select_menu(&mut self, menu: Menu, index: usize) {
        match menu {
            Menu::View => {
                self.view = index;
                if index != 0 {
                    self.flags.set(Flags::LOCKED, true);
                }
            }
            Menu::Filter => {
                self.filter = index;
                self.offsets[1] = 0;
            }
        }
    }
}

fn process_ram_percent(snapshot: &PerfSnapshot) -> f64 {
    let bytes = snapshot.process_working_set_bytes.min(512 * 1_048_576);
    f64::from(u32::try_from(bytes).unwrap_or_default()) * 100.0 / (512.0 * 1_048_576.0)
}

fn select_view(view: &mut crate::motion::MainView, index: usize, now: f64) {
    if index == 0 {
        view.preview_music = false;
        return;
    }
    let page = match index {
        1 => NotchView::Media,
        2 => NotchView::Secondary,
        3 => NotchView::Timer,
        4 => NotchView::AudioMixer,
        5 | 6 => NotchView::Compact,
        7 => NotchView::Camera,
        8 => NotchView::AiUsage,
        9 => NotchView::Notes,
        _ => return,
    };
    view.navigate(page, now);
    view.preview_music = index == 5;
}

#[derive(Clone, Copy)]
struct CardStyle {
    radius: f64,
    scale: f64,
    border: [u8; 3],
    fill: [u8; 3],
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Premultiplied channel bytes are clamped to valid u8 range"
)]
fn card_pixel(edge: f64, style: CardStyle) -> Option<[u8; 4]> {
    let outer = edge.clamp(0.0, 1.0);
    if outer <= 0.0 {
        return None;
    }
    let inner = (edge - style.scale).clamp(0.0, 1.0);
    let alpha = (outer * 255.0).round().clamp(0.0, 255.0) as u8;
    let mix = |b: u8, f: u8| {
        let straight = f64::from(b) * (1.0 - inner) + f64::from(f) * inner;
        ((straight * outer).round().clamp(0.0, 255.0) as u8).min(alpha)
    };
    Some([
        mix(style.border[0], style.fill[0]),
        mix(style.border[1], style.fill[1]),
        mix(style.border[2], style.fill[2]),
        alpha,
    ])
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Pixel bounds are clamped to image dimensions"
)]
fn paint_card_row_scalar(
    row: &mut [[u8; 4]],
    (left, right): (u32, u32),
    (cx, half_w, rad, dy): (f64, f64, f64, f64),
    style: CardStyle,
) {
    for px in left..right {
        let dx = (f64::from(px) + 0.5 - cx).abs() - (half_w - rad);
        let dist = if dx > 0.0 && dy > 0.0 {
            (dx * dx + dy * dy).sqrt()
        } else {
            dx.max(dy)
        };
        row[px as usize] = card_pixel(rad + 0.5 - dist, style).unwrap_or([0; 4]);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Pixel bounds are clamped to image dimensions"
)]
fn card_x_span((left, right): (u32, u32), cx: f64, inner_half_w: f64) -> (u32, u32) {
    if inner_half_w <= 0.0 {
        return (right, right);
    }
    let il = ((cx - inner_half_w - 0.5).ceil().max(f64::from(left)) as u32).min(right);
    let ir = (((cx + inner_half_w - 0.5).floor() + 1.0)
        .max(f64::from(il))
        .min(f64::from(right))) as u32;
    (il, ir)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Pixel bounds are clamped to image dimensions"
)]
fn card_bounds([x, y, width, height]: Rect, scale: f64, (img_w, img_h): (u32, u32)) -> [u32; 4] {
    [
        (x * scale).floor().max(0.0) as u32,
        (y * scale).floor().max(0.0) as u32,
        ((x + width) * scale).ceil().max(0.0).min(f64::from(img_w)) as u32,
        ((y + height) * scale).ceil().max(0.0).min(f64::from(img_h)) as u32,
    ]
}

fn paint_card(image: &mut RgbaImage, rect: Rect, style: CardStyle) {
    let [x, y, width, height] = rect;
    let scale = style.scale;
    let [left, top, right, bottom] = card_bounds(rect, scale, (image.width(), image.height()));
    let (cx, cy) = ((x + width * 0.5) * scale, (y + height * 0.5) * scale);
    let (half_w, half_h) = (width * 0.5 * scale, height * 0.5 * scale);
    let rad = style.radius.min(width * 0.5).min(height * 0.5) * scale;
    let edge_limit = rad - 0.5 - scale - 1e-6;
    let flat_limit = edge_limit.min(0.0);
    let flat_span = card_x_span((left, right), cx, half_w - rad + edge_limit);
    let corner_span = card_x_span((left, right), cx, half_w - rad - 1e-6);
    let fill_px = [style.fill[0], style.fill[1], style.fill[2], 255];
    let stride = image.width() as usize;
    let (pixels, _) = image.as_mut().as_chunks_mut::<4>();
    for py in top..bottom {
        let dy = (f64::from(py) + 0.5 - cy).abs() - (half_h - rad);
        let row = &mut pixels[py as usize * stride..][..stride];
        let (il, ir) = if dy <= flat_limit {
            flat_span
        } else if dy <= edge_limit {
            corner_span
        } else {
            (right, right)
        };
        if il < ir {
            paint_card_row_scalar(row, (left, il), (cx, half_w, rad, dy), style);
            row[il as usize..ir as usize].fill(fill_px);
            paint_card_row_scalar(row, (ir, right), (cx, half_w, rad, dy), style);
        } else {
            paint_card_row_scalar(row, (left, right), (cx, half_w, rad, dy), style);
        }
    }
}

struct Panel {
    height: f64,
    image: RgbaImage,
    font: Font,
    locale: LocaleService,
    hits: Vec<(Rect, Action)>,
    buttons: crate::motion::ButtonSprings<Action>,
    scale: f64,
}

impl Panel {
    fn new(dpi: u32, logs: bool, collapsed: [bool; 4], language: &str) -> Result<Self> {
        let locale = LocaleService::new(&[]);
        locale.set_language(language);
        let scale = f64::from(dpi) / 96.0;
        let width = if logs { 818.0 } else { 350.0 };
        let height = panel_height(collapsed);
        Ok(Self {
            height,
            image: RgbaImage::new(
                pixel(width * scale).unsigned_abs(),
                pixel(if logs { HEIGHT } else { height } * scale).unsigned_abs(),
            ),
            font: Font::display(dpi, Weight::Bold)?,
            scale,
            locale,
            hits: Vec::new(),
            buttons: Default::default(),
        })
    }

    fn clip(&self) -> Clip {
        Clip {
            left: 0,
            top: 0,
            right: self.image.width(),
            bottom: self.image.height(),
        }
    }

    fn canvas(&mut self) -> Canvas<'_> {
        let clip = self.clip();
        Canvas {
            font: &mut self.font,
            target: Target {
                clip,
                image: &mut self.image,
                scale: self.scale,
                origin: (0.0, 0.0),
                opacity: 1.0,
            },
        }
    }

    fn button(&mut self, rect: Rect, key: &str, action: Action) -> Result<()> {
        self.hits.push((rect, action));
        let label = match key {
            "×" | "Spotify" => key.to_owned(),
            _ => self.locale.get(key),
        };
        let [x, y, w, h] = rect;
        let transform = self.buttons.transform(&action, 0.955);
        self.canvas()
            .fill(transform.rect(rect), transform.radius(3.0), [49, 49, 56]);
        crate::menu_motion::with_button(
            &mut self.canvas(),
            (x + w * 0.5, y + h * 0.5),
            transform,
            |surface| surface.left(&label, (x + 4.0, y + h / 2.0, w - 6.0), (10.5, TEXT)),
        )
    }

    fn metric(&mut self, y: f64, title: &str, (value, percent): (&str, f64)) -> Result<()> {
        let mut c = self.canvas();
        c.left(title, (11.0, y, 158.0), (10.5, TEXT))?;
        let fraction = percent.clamp(0.0, 100.0) / 100.0;
        c.fill([171.0, y - 2.0, 87.0, 4.0], 2.0, [53, 53, 62]);
        c.fill([171.0, y - 2.0, 87.0 * fraction, 4.0], 2.0, BLUE);
        c.left(value, (264.0, y, 76.0), (10.5, TEXT))
    }

    fn process_metrics(&mut self, s: &PerfSnapshot, y: f64) -> Result<()> {
        let mb = |n: u64| format!("{} MB", n / 1_048_576);
        let percent = |n: f64| format!("{n:.1}%");
        let cpu = self
            .locale
            .get("debug.cpuThreads")
            .replace("{0}", &s.process_thread_count.to_string())
            .replace("{1}", &s.process_handle_count.to_string());
        self.metric(
            y,
            &cpu,
            (&percent(s.process_cpu_percent), s.process_cpu_percent),
        )?;
        let ram = self
            .locale
            .get("debug.privateRam")
            .replace("{0}", &(s.process_private_bytes / 1_048_576).to_string());
        self.metric(
            y + 23.0,
            &ram,
            (&mb(s.process_working_set_bytes), process_ram_percent(s)),
        )?;
        self.metric(
            y + 46.0,
            "GPU",
            (&percent(s.process_gpu_percent), s.process_gpu_percent),
        )?;
        self.metric(
            y + 69.0,
            "UI",
            (
                &format!("{:.1} ms", s.dispatcher_latency_ms),
                s.dispatcher_latency_ms,
            ),
        )?;
        Ok(())
    }

    fn global_metrics(&mut self, s: &PerfSnapshot, y: f64) -> Result<()> {
        let percent = |n: f64| format!("{n:.1}%");
        self.metric(
            y,
            &self.locale.get("debug.globalCpu"),
            (&percent(s.global_cpu_percent), s.global_cpu_percent),
        )?;
        let ram = self.locale.get("debug.availableRam").replace(
            "{0}",
            &(s.global_ram_avail_bytes / 1_073_741_824).to_string(),
        );
        self.metric(
            y + 23.0,
            &ram,
            (&percent(s.global_ram_percent), s.global_ram_percent),
        )?;
        self.metric(
            y + 46.0,
            "GPU",
            (&percent(s.global_gpu_percent), s.global_gpu_percent),
        )?;
        let label = self.locale.get("debug.network");
        let value = format!(
            "↓ {:.1} KB/s   ↑ {:.1} KB/s",
            s.net_down_bytes_per_sec / 1024.0,
            s.net_up_bytes_per_sec / 1024.0
        );
        self.canvas()
            .left(&label, (11.0, y + 69.0, 155.0), (10.5, TEXT))?;
        self.canvas()
            .left(&value, (170.0, y + 69.0, 168.0), (10.5, TEXT))?;
        Ok(())
    }

    fn metrics(&mut self, s: &PerfSnapshot, section: usize, mut y: f64) -> Result<f64> {
        if section == 0 {
            self.process_metrics(s, y)?;
        } else {
            self.global_metrics(s, y)?;
        }
        y += METRICS_HEIGHT - 10.0;
        Ok(y)
    }

    fn log_controls(
        &mut self,
        state: &State,
        service: bool,
        (x, y, w): (f64, f64, f64),
    ) -> Result<()> {
        let copied = state
            .copied
            .is_some_and(|(kind, at)| service == kind && at.elapsed().as_secs_f64() < 1.5);
        let copy = if copied {
            "debug.copied"
        } else if service {
            "debug.copyAll"
        } else {
            "clipboard.copy"
        };
        self.button([x + w - 152.0, y, 74.0, 20.0], copy, Action::Copy(service))?;
        self.button(
            [x + w - 74.0, y, 74.0, 20.0],
            "spotlight.clear",
            Action::Clear(service),
        )?;
        Ok(())
    }

    fn log_list(&mut self, state: &State, service: bool, y: f64) -> Result<()> {
        let x = if service { 368.0 } else { 10.0 };
        let w = if service { 440.0 } else { 330.0 };
        self.log_controls(state, service, (x, y, w))?;
        let bottom = if service {
            HEIGHT - 36.0
        } else {
            self.height - 66.0
        };
        self.canvas()
            .fill([x, y + 25.0, w, bottom - y - 25.0], 4.0, [20, 20, 24]);
        let mut top = bottom - 12.0;
        for entry in state
            .entries(service)
            .rev()
            .skip(state.offsets[usize::from(service)])
        {
            if top < y + 32.0 {
                break;
            }
            let line = format_entry(entry);
            let ink = match entry.severity {
                PerfHealthLevel::Nominal => TEXT,
                PerfHealthLevel::Warning => [255, 193, 7],
                PerfHealthLevel::Critical => [255, 92, 92],
            };
            self.canvas()
                .left(&line, (x + 6.0, top, w - 12.0), (10.0, ink))?;
            top -= 17.0;
        }
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Card gap pixel bounds are clamped to image dimensions"
    )]
    fn clear_card_gaps(&mut self) {
        let w = self.image.width() as usize;
        let h = self.image.height() as usize;
        let gap_left = ((350.0 * self.scale).ceil().max(0.0) as usize).min(w);
        let gap_right = ((358.0 * self.scale).floor().max(0.0) as usize).min(w);
        let left_bottom = ((self.height * self.scale).ceil().max(0.0) as usize).min(h);
        let (pixels, _) = self.image.as_mut().as_chunks_mut::<4>();
        for py in 0..h {
            let row = &mut pixels[py * w..][..w];
            let start = if py < left_bottom { gap_left } else { 0 };
            if start < gap_right {
                row[start..gap_right].fill([0; 4]);
            }
        }
    }

    fn background(&mut self, state: &State) -> Result<()> {
        self.hits.clear();
        let logs = state.flags.has(Flags::LOGS);
        if logs {
            self.clear_card_gaps();
        }
        for x in [0.0, 358.0] {
            if x > 0.0 && !logs {
                break;
            }
            let w = if x == 0.0 { 350.0 } else { 460.0 };
            let height = if x == 0.0 { self.height } else { HEIGHT };
            paint_card(
                &mut self.image,
                [x, 0.0, w, height],
                CardStyle {
                    radius: 6.0,
                    scale: self.scale,
                    border: [51, 51, 60],
                    fill: [30, 30, 34],
                },
            );
        }
        let title = self.locale.get("debug.title");
        self.canvas()
            .left(&title, (10.0, 17.0, 300.0), (12.0, TEXT))?;
        self.button([321.0, 8.0, 18.0, 18.0], "×", Action::Close)?;
        Ok(())
    }

    fn health(&mut self, state: &State) -> Result<()> {
        let s = &state.sample;
        let (key, bg) = match s.health_level {
            PerfHealthLevel::Nominal => ("debug.nominal", [27, 51, 32]),
            PerfHealthLevel::Warning => ("debug.warning", [76, 54, 18]),
            PerfHealthLevel::Critical => ("debug.critical", [82, 26, 31]),
        };
        let summary = if s.health_level == PerfHealthLevel::Nominal {
            self.locale.get("debug.performanceNominal")
        } else {
            state.alerts.last().map_or_default(|e| e.message.clone())
        };
        let badge = self.locale.get(key);
        self.canvas().fill([10.0, 32.0, 330.0, 27.0], 4.0, bg);
        self.canvas()
            .left(&badge, (15.0, 45.5, 92.0), (9.5, TEXT))?;
        self.canvas()
            .left(&summary, (110.0, 45.5, 225.0), (11.0, TEXT))?;
        Ok(())
    }

    fn checkbox(
        &mut self,
        (x, y, w): (f64, f64, f64),
        (key, checked): (&str, bool),
        action: Action,
    ) -> Result<()> {
        let label = self.locale.get(key);
        let button = self.buttons.transform(&action, 0.88);
        self.canvas().fill(
            button.rect([x, y + 4.0, 14.0, 14.0]),
            2.0,
            if checked { BLUE } else { [70; 3] },
        );
        if checked {
            self.canvas()
                .label("✓", button.point((x + 7.0, y + 11.0)), (10.0, [12; 3]))?;
        }
        self.canvas()
            .left(&label, (x + 18.0, y + 11.0, w - 18.0), (10.5, TEXT))?;
        self.hits.push(([x, y, w, 22.0], action));
        Ok(())
    }

    fn view_settings(&mut self, state: &State) -> Result<()> {
        self.button(
            [10.0, 65.0, 160.0, 24.0],
            VIEWS[state.view],
            Action::Menu(Menu::View),
        )?;
        let title = self.locale.get("debug.viewState");
        self.canvas()
            .left(&title, (180.0, 77.0, 155.0), (11.0, TEXT))?;
        for (x, w, key, flag, action) in [
            (
                10.0,
                133.0,
                "debug.moveWithMouse",
                Flags::DRAGGABLE,
                Action::Drag,
            ),
            (147.0, 106.0, "debug.lockView", Flags::LOCKED, Action::Lock),
        ] {
            self.checkbox((x, 94.0, w), (key, state.flags.has(flag)), action)?;
        }
        self.button([257.0, 94.0, 83.0, 22.0], "tray.reset", Action::Reset)?;
        Ok(())
    }

    fn dev_button_row(&mut self, y: f64, items: [(&str, Action); 3]) -> Result<()> {
        for (col, (key, action)) in items.into_iter().enumerate() {
            let x = 10.0 + f64::from(u32::try_from(col).unwrap_or_default()) * 112.0;
            self.button([x, y, 106.0, 22.0], key, action)?;
        }
        Ok(())
    }

    fn dev_checkbox_row(&mut self, state: &State, y: f64) -> Result<()> {
        const ITEMS: [(f64, f64, &str, u8, Action); 2] = [
            (
                10.0,
                108.0,
                "debug.toggleIsland",
                Flags::ISLAND_MODE,
                Action::ToggleIsland,
            ),
            (
                122.0,
                106.0,
                "debug.toggleMotion",
                Flags::REDUCED_MOTION,
                Action::ToggleReducedMotion,
            ),
        ];
        for (x, w, key, flag, action) in ITEMS {
            self.checkbox((x, y, w), (key, state.flags.has(flag)), action)?;
        }
        Ok(())
    }

    fn dev_tools(&mut self, state: &State, y: f64) -> Result<f64> {
        self.dev_button_row(
            y,
            [
                ("debug.testToast", Action::TestToast),
                ("debug.testCopy", Action::TestCopy),
                ("debug.testCharge", Action::TestCharge),
            ],
        )?;
        self.dev_button_row(
            y + 26.0,
            [
                ("debug.testBluetooth", Action::TestBluetooth),
                ("debug.trimMemory", Action::TrimMemory),
                ("debug.openData", Action::OpenData),
            ],
        )?;
        self.dev_checkbox_row(state, y + 52.0)?;
        Ok(y + DEV_TOOLS_HEIGHT)
    }

    fn sections(&mut self, state: &State) -> Result<()> {
        let s = &state.sample;
        let mut y = 122.0;
        for (i, key) in [
            (0, "debug.processUsage"),
            (1, "debug.globalUsage"),
            (3, "debug.devTools"),
            (2, "debug.alerts"),
        ] {
            let label = self.locale.get(key);
            let arrow = if state.collapsed[i] { "▸" } else { "▾" };
            let rect = [10.0, y, 330.0, 20.0];
            let button = self.buttons.transform(&Action::Toggle(i), 0.98);
            self.canvas()
                .fill(button.rect(rect), button.radius(3.0), [28, 43, 58]);
            self.canvas().left(
                &format!("{arrow}  {label}"),
                (16.0 + button.offset.0, y + 10.0 + button.offset.1, 315.0),
                (10.5, BLUE),
            )?;
            self.hits.push((rect, Action::Toggle(i)));
            y += 25.0;
            if state.collapsed[i] {
                continue;
            }
            match i {
                0 | 1 => y = self.metrics(s, i, y + 10.0)?,
                3 => y = self.dev_tools(state, y)?,
                _ => {
                    self.button([10.0, y, 145.0, 20.0], "debug.serviceLogs", Action::Logs)?;
                    self.log_list(state, false, y)?;
                }
            }
        }
        Ok(())
    }

    fn performance(&mut self, state: &State) -> Result<()> {
        let s = &state.sample;
        let height = self.height;
        let performance = format!(
            "{:.1} FPS     {} Hz     {:.2} ms",
            s.fps, s.refresh_rate_hz, s.frame_time_ms
        );
        self.canvas()
            .left(&performance, (10.0, height - 40.0, 330.0), (11.0, TEXT))?;
        let glass = if let Some((fps, ms)) = state.glass {
            self.locale
                .get("debug.glassMetrics")
                .replace("{0}", &format!("{fps:.1}"))
                .replace("{1}", &format!("{ms:.2}"))
        } else {
            self.locale.get("debug.glassIdle")
        };
        self.canvas()
            .left(&glass, (10.0, height - 19.0, 330.0), (10.5, BLUE))?;
        Ok(())
    }

    fn service_logs(&mut self, state: &State) -> Result<()> {
        if state.flags.has(Flags::LOGS) {
            let title = self.locale.get("debug.runtimeLogs");
            self.canvas()
                .left(&title, (368.0, 17.0, 400.0), (12.0, TEXT))?;
            self.button([790.0, 8.0, 18.0, 18.0], "×", Action::Logs)?;
            self.button(
                [368.0, 34.0, 260.0, 21.0],
                FILTERS[state.filter],
                Action::Menu(Menu::Filter),
            )?;
            self.log_list(state, true, 34.0)?;
            let count = self
                .locale
                .get("debug.serviceCount")
                .replace("{0}", &state.entries(true).count().to_string());
            self.canvas()
                .left(&count, (368.0, HEIGHT - 18.0, 420.0), (10.5, TEXT))?;
        }
        Ok(())
    }

    fn draw_menu(&mut self, state: &State, menu: Menu) -> Result<()> {
        let (x, mut top, w, items, selected) = match menu {
            Menu::View => (10.0, 90.0, 160.0, &VIEWS[..], state.view),
            Menu::Filter => (368.0, 56.0, 260.0, &FILTERS[..], state.filter),
        };
        let total_h = f64::from(u32::try_from(items.len()).unwrap_or_default()) * 22.0;
        let t = if state.liquid {
            state.menu_progress
        } else {
            1.
        };
        top -= 22. * (1. - t);
        let bounds = [
            x - 1.,
            top - 1.,
            w + 2.,
            crate::motion::mix(22., total_h, t) + 2.,
        ];
        if state.liquid {
            crate::glass::inline_menu(&mut self.canvas().target, bounds, 4.)?;
        } else {
            self.canvas().fill(bounds, 4., [74, 74, 86]);
        }
        for (i, item) in items.iter().enumerate() {
            let rect = [x, top, w, 22.0];
            if top + 22. > bounds[1] + bounds[3] {
                break;
            }
            if state.menu.is_some() {
                self.hits.push((rect, Action::Select(menu, i)));
            }
            let label = match *item {
                "×" | "Spotify" => (*item).to_owned(),
                _ => self.locale.get(item),
            };
            let bg = if i == selected {
                [44, 66, 86]
            } else {
                [38, 38, 44]
            };
            let button = self.buttons.transform(&Action::Select(menu, i), 0.98);
            let mut surface = self.canvas();
            surface.target.opacity *= t;
            surface.control_fill(button.rect(rect), button.radius(2.0), (bg, state.liquid));
            surface.left(
                &label,
                (
                    x + 6.0 + button.offset.0,
                    top + 11.0 + button.offset.1,
                    w - 10.0,
                ),
                (10.5, TEXT),
            )?;
            top += 22.0;
        }
        Ok(())
    }

    fn draw(&mut self, state: &State) -> Result<()> {
        self.background(state)?;
        self.health(state)?;
        self.view_settings(state)?;
        self.sections(state)?;
        self.performance(state)?;
        self.service_logs(state)?;
        if let Some(menu) = state
            .menu
            .or_else(|| state.closing_menu.map(|(menu, _, _)| menu))
        {
            self.draw_menu(state, menu)?;
        }
        Ok(())
    }
}

struct Sample {
    monitor: Arc<PerfMonitorHost>,
    snapshot: PerfSnapshot,
}

struct Worker {
    input: Sender<PerfSampleInput>,
    output: Receiver<Sample>,
}

impl Worker {
    fn start() -> Result<Self> {
        let (input, requests) = bounded::<PerfSampleInput>(1);
        let (reply, output) = bounded(1);
        std::thread::Builder::new()
            .name("performance-inspector".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let monitor = Arc::new(PerfMonitorHost::new(false));
                attach_monitor(&monitor);
                let mut network = vnotch_core::perf::sysmon::SystemMonitorState::default();
                for mut request in requests {
                    match vnotch_rust::sys::m03::perf::sysmon_sample_network(&mut network) {
                        Ok((down, up)) => {
                            request.net_down_bytes_per_sec = down;
                            request.net_up_bytes_per_sec = up;
                        }
                        Err(error) => {
                            crate::media::report(format_args!("Inspector network: {error}"));
                        }
                    }
                    let sample = Sample {
                        snapshot: monitor.tick(&request),
                        monitor: Arc::clone(&monitor),
                    };
                    if reply.send(sample).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { input, output })
    }
}

#[derive(Default)]
struct GlassMeter {
    frames: u32,
    total_ms: f64,
}

impl GlassMeter {
    fn add(&mut self, ms: f64) {
        self.frames = self.frames.saturating_add(1);
        self.total_ms += ms;
    }

    fn sample(&mut self, seconds: f64) -> Option<(f64, f64)> {
        let sample = std::mem::take(self);
        let frames = f64::from(sample.frames);
        (sample.frames > 0).then(|| (frames / seconds, sample.total_ms / frames))
    }
}

#[derive(Default)]
struct FrameMeter {
    frames: u32,
    total_ms: f64,
    max_ms: f64,
}

impl FrameMeter {
    fn add(&mut self, duration: Duration) {
        let ms = duration.as_secs_f64() * 1000.0;
        self.frames = self.frames.saturating_add(1);
        self.total_ms += ms;
        self.max_ms = self.max_ms.max(ms);
    }

    fn metrics(&self, seconds: f64) -> (f64, f64, f64) {
        if self.frames == 0 {
            return (0.0, 0.0, 0.0);
        }
        let frames = f64::from(self.frames);
        (frames / seconds, self.total_ms / frames, self.max_ms)
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Default)]
struct UiLatencyMeter {
    ping_seq: usize,
    ping_sent: Option<(usize, Instant)>,
    ping_max_ms: f64,
    last_ping_ms: f64,
    has_ping: bool,
    turn_max_ms: f64,
}

impl UiLatencyMeter {
    fn begin_ping(&mut self, now: Instant) -> Option<usize> {
        if self.ping_sent.is_some() {
            return None;
        }
        self.ping_seq = self.ping_seq.wrapping_add(1);
        self.ping_sent = Some((self.ping_seq, now));
        Some(self.ping_seq)
    }

    fn cancel_ping(&mut self) {
        self.ping_sent = None;
    }

    fn complete_ping(&mut self, seq: usize, now: Instant) -> Option<f64> {
        let (expected, sent) = self.ping_sent?;
        if expected != seq {
            return None;
        }
        self.ping_sent = None;
        let ms = now.saturating_duration_since(sent).as_secs_f64() * 1000.0;
        self.last_ping_ms = ms;
        self.ping_max_ms = self.ping_max_ms.max(ms);
        self.has_ping = true;
        Some(ms)
    }

    fn record_turn(&mut self, duration: Duration) {
        let ms = duration.as_secs_f64() * 1000.0;
        self.turn_max_ms = self.turn_max_ms.max(ms);
    }

    fn latency_ms(&self, now: Instant) -> f64 {
        let inflight_ms = self.ping_sent.map_or(0.0, |(_, sent)| {
            now.saturating_duration_since(sent).as_secs_f64() * 1000.0
        });
        let ping_ms = if self.has_ping {
            self.ping_max_ms
        } else {
            self.last_ping_ms
        };
        ping_ms.max(inflight_ms).max(self.turn_max_ms)
    }

    fn reset_window(&mut self) {
        self.ping_max_ms = 0.0;
        self.has_ping = false;
        self.turn_max_ms = 0.0;
    }

    fn reset_all(&mut self) {
        self.ping_sent = None;
        self.ping_max_ms = 0.0;
        self.last_ping_ms = 0.0;
        self.has_ping = false;
        self.turn_max_ms = 0.0;
    }
}

pub(super) struct Inspector {
    glass: GlassMeter,
    pub(super) hwnd: HWND,
    hidden: bool,
    surface: Surface<Panel>,
    state: State,
    monitor: Option<Arc<PerfMonitorHost>>,
    worker: Option<Worker>,
    frames: FrameMeter,
    ui_latency: UiLatencyMeter,
    sampled: Instant,
    pressed: Option<Action>,
    button_timer: bool,
    wheel_remainder: [i32; 2],
}

impl Drop for Inspector {
    fn drop(&mut self) {
        self.worker = None;
        self.monitor = None;
        trim_service_logs();
        // SAFETY: The window and its timer belong to this UI thread.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

impl Inspector {
    pub(super) fn glass_frame(&mut self, started: Instant) {
        self.glass.add(started.elapsed().as_secs_f64() * 1000.0);
    }

    fn resources(
        hwnd: HWND,
        data: &NotchSettings,
        hidden: bool,
    ) -> Result<(Surface<Panel>, Option<Worker>)> {
        let surface = Self::allocate(hwnd, false, [false; 4], &data.language)?;
        let worker = if hidden {
            None
        } else {
            let worker = Worker::start()?;
            // SAFETY: This freshly created popup owns the timer.
            if unsafe { SetTimer(hwnd, 1, 500, None) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            Some(worker)
        };
        Ok((surface, worker))
    }

    fn default_origin(owner: HWND) -> Result<POINT> {
        let work = settings_win32::monitor_work(settings_win32::bounds(owner)?)?;
        Ok(POINT {
            x: work.left + 12,
            y: work.top + 12,
        })
    }

    fn initial_position(data: &NotchSettings, scale: f64, origin: POINT) -> POINT {
        match (data.debug_window_x, data.debug_window_y) {
            (Some(x), Some(y)) => POINT {
                x: pixel(x * scale),
                y: pixel(y * scale),
            },
            _ => origin,
        }
    }

    fn new(owner: HWND, data: &NotchSettings, hidden: bool) -> Result<Self> {
        let origin = Self::default_origin(owner)?;
        let hwnd = settings_win32::create_popup(owner, origin, true)?;
        let (surface, worker) = Self::resources(hwnd, data, hidden).inspect_err(|_| {
            // SAFETY: Ownership has not yet been transferred to Inspector.
            unsafe { DestroyWindow(hwnd) };
        })?;
        let mut inspector = Self {
            glass: GlassMeter::default(),
            hwnd,
            hidden,
            surface,
            worker,
            monitor: None,
            state: State::from_settings(data),
            frames: FrameMeter::default(),
            ui_latency: UiLatencyMeter::default(),
            sampled: Instant::now(),
            pressed: None,
            button_timer: false,
            wheel_remainder: [0; 2],
        };
        let position = Self::initial_position(data, inspector.surface.scale, origin);
        inspector.paint(position)?;
        super::apply_visibility(hwnd, data.invisible_mode);
        if !hidden {
            // SAFETY: A visible, non-activating tool window is owned by the main popup.
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            inspector.post_ping();
        }
        Ok(inspector)
    }

    fn post_ping(&mut self) {
        if self.hidden {
            return;
        }
        let Some(seq) = self.ui_latency.begin_ping(Instant::now()) else {
            return;
        };
        // SAFETY: `self.hwnd` is an inspector popup owned by this UI thread.
        if unsafe { PostMessageW(self.hwnd, INSPECTOR_PING, seq, 0) } == 0 {
            self.ui_latency.cancel_ping();
        }
    }

    fn complete_ping(&mut self, seq: WPARAM) {
        let _ = self.ui_latency.complete_ping(seq, Instant::now());
    }

    fn reset_meters(&mut self) {
        self.glass = GlassMeter::default();
        self.frames.reset();
        self.ui_latency.reset_all();
        self.sampled = Instant::now();
    }

    fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        self.pressed = None;
        self.surface.renderer.buttons = Default::default();
        self.button_timer = false;
        self.state.menu = None;
        self.state.menu_start = None;
        self.state.closing_menu = None;
        self.reset_meters();
        if hidden {
            self.worker = None;
            self.monitor = None;
            trim_service_logs();
            // SAFETY: The inspector window and both timers belong to this UI thread.
            unsafe {
                KillTimer(self.hwnd, 1);
                KillTimer(self.hwnd, BUTTON_TIMER);
                ShowWindow(self.hwnd, SW_HIDE);
            }
            return;
        }
        if self.worker.is_none() {
            match Worker::start() {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => crate::media::report(format_args!("Inspector worker: {error}")),
            }
        }
        let _ = self.repaint();
        // SAFETY: `self.hwnd` belongs to this UI thread; reveal without stealing focus.
        unsafe {
            let _ = SetTimer(self.hwnd, 1, 500, None);
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.post_ping();
    }

    fn sync_settings(&mut self, data: &NotchSettings, hidden: bool) {
        self.surface.renderer.locale.set_language(&data.language);
        self.state.liquid = data.notch_style.eq_ignore_ascii_case("liquidglass");
        self.state
            .flags
            .set(Flags::ISLAND_MODE, data.enable_dynamic_island_mode);
        super::apply_visibility(self.hwnd, data.invisible_mode);
        self.set_hidden(hidden);
        if !self.hidden {
            let _ = self.repaint();
        }
    }

    fn active_at(&self, point: POINT) -> bool {
        !self.hidden
            && (self.pressed.is_some()
                || self.state.menu.is_some()
                || settings_win32::bounds(self.hwnd).is_ok_and(|r| {
                    point.x >= r.left && point.x < r.right && point.y >= r.top && point.y < r.bottom
                }))
    }

    fn reposition(&mut self, language: &str) -> Result<()> {
        self.surface = Self::allocate(
            self.hwnd,
            self.state.flags.has(Flags::LOGS),
            self.state.collapsed,
            language,
        )?;
        if !self.hidden {
            self.repaint()?;
        }
        Ok(())
    }

    fn allocate(
        hwnd: HWND,
        logs: bool,
        collapsed: [bool; 4],
        language: &str,
    ) -> Result<Surface<Panel>> {
        let work = settings_win32::monitor_work(settings_win32::bounds(hwnd)?)?;
        let width = if logs { 818.0 } else { 350.0 };
        let height = if logs {
            HEIGHT
        } else {
            panel_height(collapsed)
        };
        let fit = (f64::from(work.bottom - work.top) / height)
            .min(f64::from(work.right - work.left) / width);
        // SAFETY: hwnd belongs to this thread.
        let dpi = unsafe { GetDpiForWindow(hwnd) }
            .max(1)
            .min(pixel((fit * 96.0).floor()).max(1).unsigned_abs());
        let panel = Panel::new(dpi, logs, collapsed, language)?;
        let size = SIZE {
            cx: i32::try_from(panel.image.width())?,
            cy: i32::try_from(panel.image.height())?,
        };
        Surface::allocate_surface(panel, size, dpi)
    }

    fn repaint(&mut self) -> Result<()> {
        let rect = settings_win32::bounds(self.hwnd)?;
        self.paint(POINT {
            x: rect.left,
            y: rect.top,
        })
    }

    fn paint(&mut self, position: POINT) -> Result<()> {
        let work = super::power_win32::work_area(position)?;
        let origin = settings_win32::placement(work, self.surface.size, Some(position));
        self.surface.renderer.draw(&self.state)?;
        self.surface.upload(|panel| (&panel.image, panel.clip()))?;
        self.surface.show_at(self.hwnd, origin, 255)
    }

    fn sample_input(&self, now: Instant, hz: i32) -> (f64, PerfSampleInput) {
        let seconds = now
            .saturating_duration_since(self.sampled)
            .as_secs_f64()
            .max(0.001);
        let (fps, frame_time_ms, _max_frame_ms) = self.frames.metrics(seconds);
        let input = PerfSampleInput {
            fps,
            hz,
            frame_time_ms,
            dispatcher_latency_ms: self.ui_latency.latency_ms(now),
            ..Default::default()
        };
        (seconds, input)
    }

    fn refresh(&mut self, hz: i32) -> Result<()> {
        if self.hidden {
            return Ok(());
        }
        let now = Instant::now();
        let (seconds, input) = self.sample_input(now, hz);
        let worker = match &self.worker {
            Some(worker) => worker,
            None => self.worker.insert(Worker::start()?),
        };
        if let Ok(sample) = worker.output.try_recv() {
            self.state.sample = sample.snapshot;
            self.state.alerts = sample.monitor.get_logs(false);
            self.state.service = sample.monitor.get_logs(true);
            self.monitor = Some(sample.monitor);
        }
        match worker.input.try_send(input) {
            Ok(()) => {
                self.state.glass = self.glass.sample(seconds);
                self.frames.reset();
                self.ui_latency.reset_window();
                self.sampled = now;
            }
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => {
                self.worker = None;
                return Err("Inspector worker stopped".into());
            }
        }
        Ok(())
    }

    fn clear_logs(&mut self, service: bool) {
        if let Some(host) = &self.monitor {
            host.clear_logs(service);
        }
        if service {
            self.state.service.clear();
            service_logs()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entries
                .clear();
        } else {
            self.state.alerts.clear();
        }
        self.state.offsets[usize::from(service)] = 0;
    }

    fn wheel(&mut self, msg: &MSG) -> Result<()> {
        let raw = crate::window::coalesce_wheel_delta(self.hwnd, msg);
        if raw == 0 {
            return Ok(());
        }
        let hwnd = self.hwnd;
        let scale = self.surface.scale;
        let rect = settings_win32::bounds(hwnd)?;
        let service = f64::from(msg.pt.x - rect.left) > 350.0 * scale;
        let slot = usize::from(service);
        let total = self.state.entries(service).count();
        let combined = self.wheel_remainder[slot].saturating_add(raw.saturating_mul(3));
        let lines = combined / 120;
        self.wheel_remainder[slot] = combined % 120;
        if lines == 0 {
            return Ok(());
        }
        let offset = &mut self.state.offsets[slot];
        *offset = offset
            .saturating_add_signed(lines as isize)
            .min(total.saturating_sub(1));
        Ok(())
    }

    fn button_tick(&mut self, now: f64, reduced: bool) -> Result<()> {
        self.surface.renderer.buttons.step(now, reduced);
        let menu_moving = self.state.advance_menu(now, reduced);
        let moving = self.surface.renderer.buttons.moving() || menu_moving;
        if moving == self.button_timer {
            return Ok(());
        }
        if moving {
            // SAFETY: The timer belongs to the live inspector on its UI thread.
            if unsafe { SetTimer(self.hwnd, BUTTON_TIMER, 16, None) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        } else {
            // SAFETY: Only the inspector's button animation timer is stopped here.
            unsafe { KillTimer(self.hwnd, BUTTON_TIMER) };
        }
        self.button_timer = moving;
        Ok(())
    }

    fn hit(&self, p: (f64, f64)) -> Option<Action> {
        self.surface
            .renderer
            .hits
            .iter()
            .rev()
            .find(|(rect, _)| crate::settings_view::contains(*rect, p))
            .map(|(_, a)| *a)
    }

    fn activate(&mut self, action: Action, language: &str) -> Result<()> {
        self.state.menu = None;
        match action {
            Action::Toggle(i) => {
                let mut collapsed = self.state.collapsed;
                collapsed[i] = !collapsed[i];
                let logs = self.state.flags.has(Flags::LOGS);
                self.surface = Self::allocate(self.hwnd, logs, collapsed, language)?;
                self.state.collapsed = collapsed;
            }
            Action::Drag => {
                let _ = self.state.flags.toggle(Flags::DRAGGABLE);
            }
            Action::Lock => {
                let _ = self.state.flags.toggle(Flags::LOCKED);
            }
            Action::ToggleReducedMotion => {
                let _ = self.state.flags.toggle(Flags::REDUCED_MOTION);
            }
            Action::Logs => {
                let logs = !self.state.flags.has(Flags::LOGS);
                self.surface = Self::allocate(self.hwnd, logs, self.state.collapsed, language)?;
                self.state.flags.set(Flags::LOGS, logs);
            }
            Action::Menu(menu) => self.state.menu = Some(menu),
            Action::Select(menu, index) => self.state.select_menu(menu, index),
            Action::Copy(service) => self.copy_logs(service)?,
            Action::Clear(service) => self.clear_logs(service),
            _ => {}
        }
        Ok(())
    }

    fn copy_logs(&mut self, service: bool) -> Result<()> {
        let text = self.state.log_text(service);
        if !text.is_empty() {
            super::clipboard_win32::copy_text(self.hwnd, &text)?;
            self.state.copied = Some((service, Instant::now()));
        }
        Ok(())
    }
}

fn open_data_dir(owner: HWND) {
    let Ok(path) = crate::settings::profile_path() else {
        return;
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: `wide` is NUL-terminated and live for the synchronous ShellExecuteW call.
    let status = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            owner,
            windows_sys::core::w!("open"),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    if status as usize <= 32 {
        crate::media::report(format_args!("Open data dir failed: {}", status as usize));
    }
}

impl super::Panels {
    fn test_toast(&mut self) -> vnotch_rust::sys::m05::AppNotificationEventPayload {
        let seq = self.inspector.as_mut().map_or(1, |i| {
            i.state.test_toast_seq = i.state.test_toast_seq.wrapping_add(1);
            i.state.test_toast_seq
        });
        vnotch_rust::sys::m05::AppNotificationEventPayload {
            notification_id: seq,
            creation_unix_ms: 0,
            app_id: "VNotch.Debug".into(),
            normalized_app: "V-Notch Debug".into(),
            normalized_title: format!("Debug Notification #{seq}"),
            normalized_body: "Live preview triggered from Performance Inspector.".into(),
        }
    }

    fn test_charge(&mut self) -> crate::battery::Charge {
        let high = self
            .inspector
            .as_mut()
            .is_some_and(|i| i.state.flags.toggle(Flags::TEST_CHARGE_HIGH));
        crate::battery::Charge::new(&vnotch_core::power::BatterySnapshot {
            has_battery: true,
            is_charging: true,
            percentage: if high { 92 } else { 85 },
            has_power_rate: true,
            power_watts: if high { 18.5 } else { 45.0 },
            ..Default::default()
        })
    }

    fn test_bluetooth(&mut self) -> crate::device_notice::Connection {
        let connected = self
            .inspector
            .as_mut()
            .is_none_or(|i| i.state.flags.toggle(Flags::TEST_BT_CONNECTED));
        crate::device_notice::Connection {
            name: "AirPods Pro".into(),
            icon: 0,
            connected,
        }
    }

    pub(super) fn set_inspector_hidden(&mut self, hidden: bool) {
        if let Some(inspector) = &mut self.inspector {
            inspector.set_hidden(hidden);
        }
    }

    pub(super) fn inspector_active_at(&self, point: POINT) -> bool {
        self.inspector.as_ref().is_some_and(|i| i.active_at(point))
    }

    pub(super) fn inspector_locked(&self) -> bool {
        self.inspector
            .as_ref()
            .is_some_and(|i| !i.hidden && i.state.flags.has(Flags::LOCKED))
    }

    pub(super) fn inspector_drag(&self) -> bool {
        self.inspector
            .as_ref()
            .is_some_and(|i| !i.hidden && i.state.flags.has(Flags::DRAGGABLE))
    }

    pub(super) fn inspector_reduced_motion(&self) -> bool {
        self.inspector
            .as_ref()
            .is_some_and(|i| i.state.flags.has(Flags::REDUCED_MOTION))
    }

    pub(super) fn inspector_visible(&self) -> bool {
        self.inspector.as_ref().is_some_and(|i| !i.hidden)
    }

    pub(super) fn inspector_frame(&mut self, duration: Duration) {
        if let Some(inspector) = &mut self.inspector
            && !inspector.hidden
        {
            inspector.frames.add(duration);
        }
    }

    pub(super) fn inspector_turn(&mut self, duration: Duration) {
        if let Some(inspector) = &mut self.inspector
            && !inspector.hidden
        {
            inspector.ui_latency.record_turn(duration);
        }
    }
}

impl Preview {
    pub(super) fn sync_inspector(&mut self) {
        let data = &self.view.settings;
        let hidden = self.visibility.hidden();
        if !self.probe {
            set_runtime_log_enabled(data.enable_diagnostic_logging);
        }
        if self.probe || !data.enable_debug_mode {
            self.panels.inspector = None;
            self.view.preview_music = false;
            let _ = self.refresh_motion();
        } else if let Some(inspector) = &mut self.panels.inspector {
            inspector.sync_settings(data, hidden);
        } else {
            match Inspector::new(self.hwnd, data, hidden) {
                Ok(inspector) => self.panels.inspector = Some(inspector),
                Err(error) => crate::media::report(format_args!("Opening inspector: {error}")),
            }
        }
    }

    pub(super) fn reset_inspector_turn_after_modal(&mut self) {
        self.clock.begin_frame();
        if let Some(inspector) = &mut self.panels.inspector {
            inspector.ui_latency.cancel_ping();
            inspector.post_ping();
        }
    }

    fn inspector_change(&mut self, position: Option<(f64, f64)>, close: bool) -> Result<()> {
        self.preferences.save_inspector(position, close)?;
        if let Some(dialog) = &mut self.panels.settings_window {
            dialog.editor.update_inspector(position, close);
            dialog.paint(false)?;
        }
        crate::settings::apply_inspector(&mut self.view.settings, position, close);
        if close {
            self.panels.inspector = None;
            self.view.preview_music = false;
            let _ = self.refresh_motion();
        }
        Ok(())
    }

    fn move_inspector(&mut self, hwnd: HWND, fallback_scale: f64) -> Result<Option<bool>> {
        // SAFETY: The system moves this owned popup in a synchronous move loop.
        unsafe { SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0) };
        self.reset_inspector_turn_after_modal();
        // SAFETY: The owned inspector HWND remains valid during its move handler.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let scale = if dpi > 0 {
            f64::from(dpi) / 96.0
        } else {
            fallback_scale
        };
        let rect = settings_win32::bounds(hwnd)?;
        self.inspector_change(
            Some((f64::from(rect.left) / scale, f64::from(rect.top) / scale)),
            false,
        )?;
        Ok(Some(false))
    }

    fn preview_inspector_overlay(&mut self, action: Action, now: f64) -> Result<bool> {
        let ms = super::desktop_layer::millis_i64(now);
        let (shown, category, message) = match action {
            Action::TestToast => {
                let item = self.panels.test_toast();
                let prev = self.view.settings.show_system_notifications;
                self.view.settings.show_system_notifications = true;
                let shown = self.present_notification(&item, now, ms)?;
                self.view.settings.show_system_notifications = prev;
                (
                    shown,
                    "SYSTEM",
                    "Switch view to Collapsed/Compact to preview toast banner",
                )
            }
            Action::TestCopy => (
                self.view.clipboard_peek(now),
                "SYSTEM",
                "Switch view to Collapsed/Compact to preview Copied animation",
            ),
            Action::TestCharge => self.charge_preview(now)?,
            Action::TestBluetooth => self.bluetooth_preview(now)?,
            _ => return Ok(false),
        };
        if !shown {
            log_service(PerfHealthLevel::Nominal, category, message);
        }
        Ok(shown)
    }

    fn charge_preview(&mut self, now: f64) -> Result<(bool, &'static str, &'static str)> {
        let charge = self.panels.test_charge();
        Ok((
            self.surface
                .renderer
                .show_charge(&mut self.view, charge, now)?,
            "BATTERY",
            "Switch view to Collapsed/Compact to preview charging pill",
        ))
    }

    fn bluetooth_preview(&mut self, now: f64) -> Result<(bool, &'static str, &'static str)> {
        let device = self.panels.test_bluetooth();
        Ok((
            self.surface
                .renderer
                .show_device(&mut self.view, device, now)?,
            "BLUETOOTH",
            "Switch view to Collapsed/Compact to preview Bluetooth pill",
        ))
    }

    fn toggle_inspector_island(&mut self, now: f64) {
        let next_island = !self.view.settings.enable_dynamic_island_mode;
        self.view.settings.enable_dynamic_island_mode = next_island;
        if let Some(inspector) = &mut self.panels.inspector {
            inspector.state.flags.set(Flags::ISLAND_MODE, next_island);
        }
        self.debug_apply_view_settings(now);
    }

    fn apply_inspector_dev_action(&mut self, action: Action, now: f64) -> Result<bool> {
        match action {
            Action::TestToast | Action::TestCopy | Action::TestCharge | Action::TestBluetooth => {
                self.preview_inspector_overlay(action, now)
            }
            Action::TrimMemory => {
                self.debug_trim_memory();
                log_service(
                    PerfHealthLevel::Nominal,
                    "MEMORY",
                    "Manual working-set & cache trim triggered",
                );
                Ok(false)
            }
            Action::OpenData => {
                open_data_dir(self.hwnd);
                log_service(
                    PerfHealthLevel::Nominal,
                    "SYSTEM",
                    "Opened V-Notch data folder",
                );
                Ok(false)
            }
            Action::ToggleIsland => {
                self.toggle_inspector_island(now);
                Ok(true)
            }
            Action::ToggleReducedMotion => {
                let _ = self.refresh_motion();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn release_inspector(&mut self, hit: Option<Action>, now: f64) -> Result<Option<bool>> {
        let Some(inspector) = &mut self.panels.inspector else {
            return Ok(None);
        };
        let hwnd = inspector.hwnd;
        let language = &self.view.settings.language;
        let mut redraw = false;
        let Some(action) = inspector.pressed.take().filter(|a| Some(*a) == hit) else {
            return Ok(Some(false));
        };
        if action == Action::Close {
            self.inspector_change(None, true)?;
            return Ok(Some(true));
        }
        if action == Action::Reset {
            self.apply_placement(None)?;
            return Ok(Some(true));
        }
        inspector.state.dismiss_menu(now);
        inspector.activate(action, language)?;
        if inspector.state.liquid {
            if inspector.state.menu.is_some() {
                inspector.state.menu_start = Some(now);
                inspector.state.closing_menu = None;
            }
            inspector.button_tick(
                now,
                self.reduced_motion || inspector.state.flags.has(Flags::REDUCED_MOTION),
            )?;
        }
        if let Action::Select(Menu::View, index) = action {
            select_view(&mut self.view, index, now);
            self.hover.cancel();
            redraw = true;
        } else {
            redraw |= self.apply_inspector_dev_action(action, now)?;
        }
        if let Some(inspector) = &mut self.panels.inspector {
            let rect = settings_win32::bounds(hwnd)?;
            inspector.paint(POINT {
                x: rect.left,
                y: rect.top,
            })?;
        }
        Ok(Some(redraw))
    }

    fn route_inspector(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        let Some(inspector) = &mut self.panels.inspector else {
            return Ok(None);
        };
        if msg.message == INSPECTOR_PING {
            inspector.complete_ping(msg.wParam);
            return Ok(Some(false));
        }
        let hwnd = inspector.hwnd;
        let scale = inspector.surface.scale;
        let point = super::unpack(msg.lParam.cast_unsigned());
        let point = (f64::from(point.x) / scale, f64::from(point.y) / scale);
        let hit = inspector.hit(point);
        let reduced = self.reduced_motion || inspector.state.flags.has(Flags::REDUCED_MOTION);
        match msg.message {
            WM_LBUTTONDOWN if hit.is_none() && inspector.state.menu.is_none() => {
                return self.move_inspector(hwnd, scale);
            }
            WM_MOUSEMOVE
            | super::WM_MOUSELEAVE
            | WM_LBUTTONDOWN
            | WM_LBUTTONUP
            | super::RELEASE => {
                if msg.message == WM_MOUSEMOVE {
                    super::WindowInput::track_window_leave(hwnd)?;
                }
                if msg.message == WM_LBUTTONDOWN {
                    inspector.pressed = hit;
                    if hit.is_some() {
                        // SAFETY: This inspector owns the pointer until release or cancellation.
                        unsafe { super::SetCapture(hwnd) };
                    } else {
                        inspector.state.dismiss_menu(now);
                    }
                }
                let released = matches!(msg.message, WM_LBUTTONUP | super::RELEASE);
                if released && !super::release_pointer(hwnd, msg.message == WM_LBUTTONUP) {
                    return Ok(Some(false));
                }
                let hover = if matches!(msg.message, super::WM_MOUSELEAVE | super::RELEASE) {
                    None
                } else {
                    hit
                };
                let buttons = &mut inspector.surface.renderer.buttons;
                buttons.step(now, reduced);
                buttons.sync(
                    hover.as_ref(),
                    inspector.pressed.as_ref().filter(|_| !released),
                    reduced,
                );
                let dragged =
                    matches!(msg.message, WM_LBUTTONDOWN | WM_MOUSEMOVE) && buttons.drag(point);
                inspector.button_tick(now, reduced)?;
                if released {
                    return self.release_inspector(hover, now);
                }
                if msg.message != WM_LBUTTONDOWN && !dragged {
                    return Ok(Some(false));
                }
            }
            WM_MOUSEWHEEL => inspector.wheel(msg)?,
            _ => {
                // SAFETY: Only messages targeting the owned window reach this point.
                unsafe { DispatchMessageW(msg) };
                return Ok(Some(false));
            }
        }
        let rect = settings_win32::bounds(hwnd)?;
        inspector.paint(POINT {
            x: rect.left,
            y: rect.top,
        })?;
        Ok(Some(false))
    }

    pub(super) fn inspector_event(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        let Some(inspector) = &mut self.panels.inspector else {
            return Ok(None);
        };
        if inspector.hwnd != msg.hwnd {
            return Ok(None);
        }
        if msg.message == super::REPOSITION {
            inspector.reposition(&self.view.settings.language)?;
            return Ok(Some(false));
        }
        if inspector.hidden {
            // SAFETY: Only non-interactive messages targeting the hidden owned HWND reach here.
            unsafe { DispatchMessageW(msg) };
            return Ok(Some(false));
        }
        match msg.message {
            WM_CLOSE | settings_win32::CANCEL => {
                self.inspector_change(None, true)?;
                return Ok(Some(true));
            }
            WM_KEYDOWN if msg.wParam == 27 => {
                if !inspector.state.dismiss_menu(now) {
                    self.inspector_change(None, true)?;
                    return Ok(Some(true));
                }
                inspector.button_tick(
                    now,
                    self.reduced_motion || inspector.state.flags.has(Flags::REDUCED_MOTION),
                )?;
            }
            WM_TIMER if msg.wParam == BUTTON_TIMER => {
                let reduced =
                    self.reduced_motion || inspector.state.flags.has(Flags::REDUCED_MOTION);
                inspector.button_tick(now, reduced)?;
            }
            WM_TIMER if msg.wParam == 1 => {
                inspector.refresh(self.clock.refresh.cast_signed())?;
                inspector.repaint()?;
                inspector.post_ping();
                return Ok(Some(false));
            }
            _ => return self.route_inspector(msg, now),
        }
        inspector.repaint()?;
        Ok(Some(false))
    }
}
