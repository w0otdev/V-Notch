use super::{HIT_AREA, Preview};
use crate::media::report;
use crate::motion::progress;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vnotch_core::platform::{
    FullscreenHidePolicy, HoverState, NotchView, compute_zorder_burst_delays,
    should_process_foreground_event, should_throttle_topmost_assert,
};
use vnotch_rust::events::{EventQueue, ShellEvent, WM_VNOTCH_WAKE};
use vnotch_rust::sys::m04::desktop_probe::{
    desktop_edge_probe_notch_rect_obscured, get_desktop_layer_insert_after_rect,
    invalidate_desktop_host_cache, is_window_directly_above_desktop_rect,
};
use vnotch_rust::sys::m04::hooks::{destroy_input_hook, install_foreground_hook};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, POINT, RECT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::GetCapture,
    WindowsAndMessaging::{
        EVENT_SYSTEM_FOREGROUND, GA_ROOTOWNER, GW_HWNDPREV, GWL_EXSTYLE, GetAncestor,
        GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect,
        GetWindowThreadProcessId, HWND_BOTTOM, HWND_TOPMOST, IsIconic, IsWindowVisible, KillTimer,
        PostMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos,
        WS_EX_TOPMOST, WindowFromPoint,
    },
};

pub(super) const SHELL_LAYER_TIMER: usize = 5;
pub(super) const ZORDER_BURST_TIMER: usize = 6;

const SHELL_LAYER_POLL_MS: u32 = 2000;
const TOPMOST_THROTTLE_MS: i64 = 80;
const NORMAL_BURST_MS: i64 = 1200;
const MYDOCKFINDER_BURST_MS: i64 = 4000;
const TOP_BAR_TOP_TOLERANCE: i32 = 8;
const TOP_BAR_MAX_HEIGHT: i32 = 96;
const SHELL_BAR_CLASSES: [&str; 3] = ["MyFinderApp", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismissing_a_flyout_defers_topmost_through_the_close_transition() {
        let mut layer = Layer::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!layer.status_closing(at(10)));
        layer.defer_topmost(at(50));
        assert!(layer.status_closing(at(229)));
        layer.defer_topmost(at(190));
        assert!(layer.status_closing(at(369)));
        assert!(!layer.status_closing(at(370)));
    }

    #[test]
    fn edge_promotes_but_hover_only_holds_an_armed_reveal() {
        let rect = RECT {
            left: -900,
            right: -700,
            top: -992,
            bottom: -954,
        };
        let input = |x, y| pointer(rect, -1000, 20, POINT { x, y });
        assert_eq!(input(-918, -999), Activity::Promote);
        assert_eq!(input(-800, -990), Activity::Hold);
        assert_eq!(input(-800, -1001), Activity::Away);
        assert_eq!(input(-930, -999), Activity::Away);
        let mut layer = Layer {
            order: Order::Desktop,
            ..Default::default()
        };
        assert_eq!(layer.target(Activity::Hold, 0.), None);
        assert_eq!(layer.target(Activity::Promote, 1.), Some(Order::Top));
        layer.phase = Phase::Checking(Order::Top);
        assert_eq!(layer.target(Activity::Hold, 20.), Some(Order::Top));
        assert_eq!(layer.target(Activity::Away, 30.), None);
    }

    #[test]
    fn leaving_the_edge_cancels_a_pending_reveal_above_the_shell_bar() {
        let mut layer = Layer {
            order: Order::Desktop,
            above_shell_bar: true,
            ..Default::default()
        };
        assert_eq!(layer.target(Activity::Promote, 0.), Some(Order::Top));
        layer.phase = Phase::Checking(Order::Top);
        assert_eq!(layer.target(Activity::Away, 50.), None);
        assert_eq!(layer.target(Activity::Away, 270.), Some(Order::Desktop));
    }

    #[test]
    fn recording_updates_do_not_raise_a_demoted_notch_during_idle_hide() -> crate::Result<()> {
        use crate::window::{create_preview, power_win32};
        use vnotch_rust::sys::m05::PrivacyStateSnapshot;
        use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
        use windows_sys::w;

        let root = std::env::temp_dir().join(format!("VNotch-IdlePrivacy-{}", std::process::id()));
        let (preferences, _) = crate::settings::Preferences::open_at(&root.join("settings.json"))?;
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.settings.stay_behind_windows = true;
        view.settings.enable_idle_auto_hide = true;
        view.settings.idle_auto_hide_delay = 5000;
        view.settings.hide_on_exclusive_fullscreen = false;
        view.settings.hide_on_windowed_fullscreen = false;
        let hwnd = power_win32::create(
            std::ptr::null_mut(),
            POINT::default(),
            w!("VNotchIdlePrivacyTest"),
            w!(""),
        )?;
        let result = (|| -> crate::Result<()> {
            let mut host = create_preview(hwnd, view, preferences, false)?;
            host.reduced_motion = false;
            host.placement.center.y = -100_000;
            host.desktop_layer.order = Order::Desktop;
            let recording = PrivacyStateSnapshot {
                is_enabled: true,
                screen_recording_active: true,
                ..Default::default()
            };
            host.view.privacy.queue_snapshot(recording.clone())?;
            assert!(crate::window::backend_refresh::refresh(&mut host, 0., 0)?);
            let layer = &mut host.desktop_layer;
            assert_eq!(layer.target(Activity::Promote, 0.), Some(Order::Top));
            layer.begin(Order::Top, true, 0.);
            assert!(layer.presented(hwnd, 0.));
            assert_eq!(layer.pose(350.), (1., 0.));
            assert!(host.view.frame(500.).privacy.is_some());
            assert!(!host.check_visibility(500)?);
            let layer = &mut host.desktop_layer;
            assert_eq!(layer.target(Activity::Away, 720.), Some(Order::Desktop));
            layer.begin(Order::Desktop, true, 720.);
            assert_eq!(layer.pose(970.), (0., 1.));
            layer.presented(hwnd, 970.);
            assert!(layer.is_demoted());
            assert!(!host.check_visibility(5000)?);
            assert!(!host.visibility.hidden());
            assert!(host.check_visibility(5500)?);
            for ms in [5550, 5600, 5750] {
                host.check_visibility(ms)?;
                assert!(host.visibility.hidden());
                assert!(host.desktop_layer.is_demoted());
                assert!(crate::window::scheduler::repaint_due(&host));
            }
            host.finish_visibility_hide(5750.);
            assert!(!host.visibility.visible_on_screen());
            for state in [
                recording.clone(),
                PrivacyStateSnapshot::default(),
                recording,
            ] {
                host.view.privacy.queue_snapshot(state)?;
                assert!(!crate::window::backend_refresh::refresh(
                    &mut host, 6000., 6000
                )?);
                assert!(host.visibility.hidden());
                assert!(host.desktop_layer.is_demoted());
                assert_eq!(
                    crate::window::scheduler::next_interval(&host, 6000.),
                    Duration::ZERO
                );
            }
            assert!(host.wake_from_idle(6100));
            assert!(!host.desktop_layer.is_demoted());
            assert!(!host.visibility.hidden());
            assert!(host.view.frame(6500.).privacy.is_some());
            Ok(())
        })();
        // SAFETY: The hidden window and its timers belong to this test thread.
        unsafe { DestroyWindow(hwnd) };
        std::fs::remove_dir_all(root)?;
        result
    }

    #[test]
    fn denied_desktop_anchor_falls_back_without_raising_the_notch() {
        let mut attempts = Vec::new();
        let mut anchor_id = 0_u8;
        let anchor = std::ptr::from_mut(&mut anchor_id).cast();
        let moved = place_at_anchor(anchor, |candidate| {
            attempts.push(candidate);
            if candidate == HWND_BOTTOM {
                Ok(())
            } else {
                Err(io::ErrorKind::PermissionDenied.into())
            }
        });
        assert!(moved.is_ok());
        assert_eq!(attempts, [anchor, HWND_BOTTOM]);

        for (target, error) in [
            (HWND_TOPMOST, io::ErrorKind::PermissionDenied),
            (anchor, io::ErrorKind::InvalidInput),
        ] {
            let result = place_at_anchor(target, |candidate| {
                assert_eq!(candidate, target);
                Err(error.into())
            });
            assert_eq!(result.unwrap_err().kind(), error);
        }
    }

    #[test]
    fn failed_placement_after_hover_retries_without_replaying_the_slide() {
        let mut layer = Layer {
            order: Order::Desktop,
            ..Default::default()
        };
        assert_eq!(layer.target(Activity::Promote, 0.), Some(Order::Top));
        layer.begin(Order::Top, true, 0.);
        assert_eq!(layer.switch_after_present(0.), Some(Order::Top));
        layer.order = Order::Top;
        assert_eq!(layer.pose(350.), (1., 0.));
        assert_eq!(layer.target(Activity::Away, 400.), None);
        assert_eq!(layer.target(Activity::Away, 620.), Some(Order::Desktop));
        layer.begin(Order::Desktop, true, 620.);
        assert_eq!(layer.pose(870.), (0., 1.));
        assert_eq!(layer.switch_after_present(870.), Some(Order::Desktop));
        layer.placement_failed(Order::Desktop);
        assert_eq!(layer.pose(880.), (1., 0.));
        assert_eq!(layer.target(Activity::Away, 900.), None);
        assert_eq!(layer.target(Activity::Away, 1120.), Some(Order::Desktop));
        assert_eq!(
            layer.begin(Order::Desktop, true, 1120.),
            Some(Order::Desktop)
        );
        assert!(!layer.animating());
    }

    #[test]
    fn desktop_demotion_waits_for_idle_and_reverses_at_current_pose() {
        let mut layer = Layer::default();
        assert_eq!(layer.target(Activity::Away, 100.), None);
        assert_eq!(layer.target(Activity::Hold, 319.), None);
        assert_eq!(layer.target(Activity::Away, 400.), None);
        assert_eq!(layer.target(Activity::Away, 619.), None);
        assert_eq!(layer.target(Activity::Away, 620.), Some(Order::Desktop));
        layer.begin(Order::Desktop, true, 620.);
        let pose = layer.pose(745.);
        assert!((pose.1 - 0.125).abs() < 1e-8);
        assert!(pose.0 > 0. && pose.0 < 1.);
        assert_eq!(layer.target(Activity::Hold, 745.), None);
        assert_eq!(layer.pose(745.), pose);
        assert_eq!(layer.pose(1095.), (1., 0.));
        assert!(!layer.animating());
        assert_eq!(layer.order, Order::Top);
    }

    #[test]
    fn obscured_moves_switch_at_zero_opacity_and_unobscured_moves_are_instant() {
        let mut layer = Layer::default();
        assert_eq!(layer.begin(Order::Desktop, false, 1.), Some(Order::Desktop));
        assert!(!layer.animating());
        layer.begin(Order::Desktop, true, 10.);
        assert_eq!(layer.pose(260.), (0., 1.));
        assert_eq!(layer.switch_after_present(260.), Some(Order::Desktop));
        assert_eq!(layer.pose(270.), (1., 0.));
        layer.order = Order::Desktop;
        layer.begin(Order::Top, true, 300.);
        assert_eq!(layer.pose(300.), (0., 1.));
        assert_eq!(layer.switch_after_present(300.), Some(Order::Top));
        let (alpha, slide) = layer.pose(450.);
        assert!((alpha - 0.875).abs() < 1e-8);
        assert!(slide < 0.2);
        assert_eq!(layer.pose(650.), (1., 0.));
        assert!(!layer.animating());
    }

    #[test]
    fn shell_bar_overlap_triggers_topmost_and_ignores_owned_and_desktop_layer() {
        use ShellLayerAction as Act;
        let hit = RECT {
            left: 720,
            top: 0,
            right: 1200,
            bottom: 147,
        };
        let strip = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 30,
        };
        let tall = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 200,
        };
        let eval = |stay, bar| classify_shell_layer(stay, || is_overlapping_shell_bar(bar, hit, 0));
        let mk = |rect, class_name, ex_style, own_or_owned| CandidateBar {
            rect,
            class_name,
            ex_style,
            own_or_owned,
        };
        let mut layer = Layer::default();
        assert!(!layer.is_demoted());
        assert_eq!(
            eval(false, mk(strip, "MyFinderApp", 0, false)),
            Act::AssertTopmost
        );
        assert_eq!(
            eval(false, mk(strip, "Shell_TrayWnd", 0, false)),
            Act::AssertTopmost
        );
        assert_eq!(
            eval(false, mk(strip, "YASB", WS_EX_TOPMOST, false)),
            Act::AssertTopmost
        );
        assert_eq!(
            eval(false, mk(strip, "Own", WS_EX_TOPMOST, true)),
            Act::None
        );
        assert_eq!(eval(false, mk(strip, "Notepad", 0, false)), Act::None);
        assert_eq!(
            eval(false, mk(tall, "Overlay", WS_EX_TOPMOST, false)),
            Act::None
        );
        layer.order = Order::Desktop;
        assert!(layer.is_demoted());
        assert_eq!(
            eval(true, mk(strip, "MyFinderApp", 0, false)),
            Act::EnsureDesktop
        );
        layer.phase = Phase::Reveal {
            start: 0.0,
            from: (0.0, 1.0),
        };
        assert!(!layer.is_demoted());
    }

    #[test]
    fn zorder_burst_schedules_aggressive_mydockfinder_and_normal_deadlines() {
        let finder = burst_spec_for_names("MyFinderApp", "");
        assert_eq!(
            finder,
            BurstSpec {
                duration_ms: 4000,
                aggressive: true
            }
        );
        assert_eq!(
            burst_spec_for_names("Frame", "C:\\MyDockFinder\\dock.exe"),
            finder
        );
        let normal = burst_spec_for_names("Chrome_WidgetWin_1", "C:\\chrome.exe");
        assert_eq!(
            normal,
            BurstSpec {
                duration_ms: 1200,
                aggressive: false
            }
        );
        let mut burst = BurstSchedule::default();
        assert_eq!(burst.arm(1000, finder), Some(250));
        assert_eq!(burst.poll(1249), (false, Some(1)));
        assert_eq!(burst.poll(1250), (true, Some(3750)));
        assert_eq!(burst.poll(4999), (false, Some(1)));
        assert_eq!(burst.poll(5000), (true, None));
        assert_eq!(burst.poll(5500), (false, None));
        assert_eq!(burst.arm(2000, normal), Some(1200));
        assert_eq!(burst.poll(3199), (false, Some(1)));
        assert_eq!(burst.poll(3200), (true, None));
        assert_eq!(burst.poll(3500), (false, None));
        assert!(should_process_foreground_event(
            EVENT_SYSTEM_FOREGROUND,
            200,
            100
        ));
        assert!(!should_process_foreground_event(
            EVENT_SYSTEM_FOREGROUND,
            100,
            100
        ));
        assert!(should_throttle_topmost_assert(
            false,
            1050,
            1000,
            TOPMOST_THROTTLE_MS
        ));
        assert!(!should_throttle_topmost_assert(
            true,
            1050,
            1000,
            TOPMOST_THROTTLE_MS
        ));
    }

    #[test]
    fn mydockfinder_variants_trigger_aggressive_burst() {
        let aggressive = [
            ("MyFinderApp", ""),
            ("MyFinderAppDesktopBg", ""),
            ("MyDockFinderCaptureHwnd", ""),
            ("mydock_overlay", ""),
            ("Frame", "C:\\Program Files\\Tools\\Dock_64.exe"),
            ("Frame", "D:/Tools/Dock.exe"),
            ("Frame", "mydock.exe"),
            ("Frame", "C:\\MyDockFinder\\helper.exe"),
        ];
        for (class_name, process_name) in aggressive {
            assert_eq!(
                burst_spec_for_names(class_name, process_name),
                MYDOCKFINDER_BURST
            );
        }
        assert_eq!(
            burst_spec_for_names("Frame", "C:\\Tools\\other_dock.exe"),
            NORMAL_BURST
        );
        assert_eq!(
            burst_spec_for_names("Chrome_WidgetWin_1", "C:\\chrome.exe"),
            NORMAL_BURST
        );
    }

    #[test]
    fn topmost_obscured_batch_tracks_external_events_and_ignores_self() {
        let batch = collect_shell_batch(
            &[
                ShellEvent::TopmostObscured { hwnd: 100 },
                ShellEvent::TopmostObscured { hwnd: 200 },
            ],
            100,
        );
        assert_eq!(
            batch,
            ShellEventBatch {
                foreground_hwnd: None,
                topmost_obscured: true,
            }
        );
        let ignored = collect_shell_batch(&[ShellEvent::TopmostObscured { hwnd: 100 }], 100);
        assert!(!ignored.topmost_obscured);
        let both = collect_shell_batch(
            &[
                ShellEvent::ForegroundChanged {
                    hwnd: 300,
                    fullscreen_type: 0,
                    should_hide: false,
                },
                ShellEvent::TopmostObscured { hwnd: 200 },
            ],
            100,
        );
        assert_eq!(both.foreground_hwnd, Some(300));
        assert!(both.topmost_obscured);
    }

    #[test]
    fn topmost_obscured_shell_bar_recovery_arms_aggressive_burst() {
        let hit = RECT {
            left: 800,
            top: 0,
            right: 1248,
            bottom: 120,
        };
        let bg_bar = CandidateBar {
            rect: RECT {
                left: 0,
                top: 0,
                right: 2048,
                bottom: 54,
            },
            class_name: "MyFinderAppDesktopBg",
            ex_style: WS_EX_TOPMOST,
            own_or_owned: false,
        };
        assert_eq!(
            classify_shell_layer(false, || is_overlapping_shell_bar(bg_bar, hit, 0)),
            ShellLayerAction::AssertTopmost
        );
        assert_eq!(
            classify_shell_layer(true, || is_overlapping_shell_bar(bg_bar, hit, 0)),
            ShellLayerAction::EnsureDesktop
        );
        let mut burst = BurstSchedule::default();
        assert_eq!(burst.arm(500, MYDOCKFINDER_BURST), Some(250));
        assert_eq!(burst.poll(750), (true, Some(3750)));
    }

    #[test]
    fn desktop_above_shell_bar_reprobes_on_away_and_stops_once_demoted() {
        let mut layer = Layer {
            order: Order::Desktop,
            above_shell_bar: true,
            ..Default::default()
        };
        assert_eq!(layer.target(Activity::Away, 100.), None);
        assert_eq!(layer.target(Activity::Away, 319.), None);
        assert_eq!(layer.target(Activity::Away, 320.), Some(Order::Desktop));

        assert_eq!(
            layer.begin(Order::Desktop, true, 320.),
            Some(Order::Desktop)
        );
        assert_eq!(layer.pose(445.), (1., 0.));
        assert_eq!(layer.target(Activity::Away, 450.), None);
        assert_eq!(layer.target(Activity::Away, 670.), Some(Order::Desktop));
        assert_eq!(
            layer.begin(Order::Desktop, true, 670.),
            Some(Order::Desktop)
        );
        assert_eq!(layer.pose(795.), (1., 0.));
        assert_eq!(layer.target(Activity::Promote, 800.), Some(Order::Top));

        layer.above_shell_bar = false;
        assert_eq!(layer.target(Activity::Away, 900.), None);
        assert_eq!(layer.target(Activity::Away, 1200.), None);
    }
}

pub(super) fn millis_i64(now: f64) -> i64 {
    let secs = if now.is_finite() && now > 0.0 {
        now / 1000.0
    } else {
        0.0
    };
    Duration::try_from_secs_f64(secs)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

#[derive(Clone, Copy)]
struct CandidateBar<'a> {
    rect: RECT,
    class_name: &'a str,
    ex_style: u32,
    own_or_owned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShellLayerAction {
    None,
    EnsureDesktop,
    AssertTopmost,
}

fn non_empty_rect(r: RECT) -> bool {
    r.right > r.left && r.bottom > r.top
}

fn rects_overlap(a: RECT, b: RECT) -> bool {
    non_empty_rect(a)
        && non_empty_rect(b)
        && a.right > b.left
        && a.left < b.right
        && a.bottom > b.top
        && a.top < b.bottom
}

fn is_named_shell_bar(class_name: &str) -> bool {
    SHELL_BAR_CLASSES
        .iter()
        .any(|name| class_name.eq_ignore_ascii_case(name))
}

fn is_top_docked_topmost_bar(bar: RECT, hit: RECT, monitor_top: i32, ex_style: u32) -> bool {
    let height = bar.bottom.saturating_sub(bar.top);
    (ex_style & WS_EX_TOPMOST) != 0
        && (1..=TOP_BAR_MAX_HEIGHT).contains(&height)
        && bar.top <= monitor_top.saturating_add(TOP_BAR_TOP_TOLERANCE)
        && bar.right > hit.left
        && bar.left < hit.right
}

fn is_overlapping_shell_bar(candidate: CandidateBar<'_>, hit: RECT, monitor_top: i32) -> bool {
    if candidate.own_or_owned || !rects_overlap(candidate.rect, hit) {
        return false;
    }
    is_named_shell_bar(candidate.class_name)
        || is_top_docked_topmost_bar(candidate.rect, hit, monitor_top, candidate.ex_style)
}

fn classify_shell_layer(
    stay_on_desktop: bool,
    has_shell_bar_above: impl FnOnce() -> bool,
) -> ShellLayerAction {
    if stay_on_desktop {
        ShellLayerAction::EnsureDesktop
    } else if has_shell_bar_above() {
        ShellLayerAction::AssertTopmost
    } else {
        ShellLayerAction::None
    }
}

fn contains_ascii_icase(haystack: &str, needle_lower: &[u8]) -> bool {
    !needle_lower.is_empty()
        && haystack
            .as_bytes()
            .windows(needle_lower.len())
            .any(|window| window.eq_ignore_ascii_case(needle_lower))
}

const MYDOCKFINDER_BURST: BurstSpec = BurstSpec {
    duration_ms: MYDOCKFINDER_BURST_MS,
    aggressive: true,
};
const TRAY_MENU_BURST: BurstSpec = BurstSpec {
    duration_ms: 900,
    aggressive: false,
};
const NORMAL_BURST: BurstSpec = BurstSpec {
    duration_ms: NORMAL_BURST_MS,
    aggressive: false,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BurstSpec {
    duration_ms: i64,
    aggressive: bool,
}

fn starts_with_ascii_icase(text: &str, prefix: &[u8]) -> bool {
    text.len() >= prefix.len() && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn path_basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn is_mydockfinder_name(class_name: &str, process_name: &str) -> bool {
    let base = path_basename(process_name);
    starts_with_ascii_icase(class_name, b"MyFinder")
        || starts_with_ascii_icase(class_name, b"MyDock")
        || contains_ascii_icase(process_name, b"mydockfinder")
        || base.eq_ignore_ascii_case("dock_64.exe")
        || base.eq_ignore_ascii_case("dock.exe")
        || base.eq_ignore_ascii_case("mydock.exe")
}

fn burst_spec_for_names(class_name: &str, process_name: &str) -> BurstSpec {
    if is_mydockfinder_name(class_name, process_name) {
        MYDOCKFINDER_BURST
    } else {
        NORMAL_BURST
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ShellEventBatch {
    foreground_hwnd: Option<i64>,
    topmost_obscured: bool,
}

fn collect_shell_batch(events: &[ShellEvent], self_hwnd: i64) -> ShellEventBatch {
    let mut batch = ShellEventBatch::default();
    for event in events {
        match event {
            ShellEvent::ForegroundChanged { hwnd, .. }
                if should_process_foreground_event(EVENT_SYSTEM_FOREGROUND, *hwnd, self_hwnd) =>
            {
                batch.foreground_hwnd = Some(*hwnd);
            }
            ShellEvent::TopmostObscured { hwnd } if *hwnd != self_hwnd => {
                batch.topmost_obscured = true;
            }
            _ => {}
        }
    }
    batch
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct BurstSchedule {
    first_due_ms: Option<i64>,
    second_due_ms: Option<i64>,
}

impl BurstSchedule {
    fn arm(&mut self, now_ms: i64, spec: BurstSpec) -> Option<u32> {
        if spec.duration_ms <= 0 {
            self.clear();
            return None;
        }
        let (first_ms, remaining_ms) =
            compute_zorder_burst_delays(spec.duration_ms, spec.aggressive);
        let first_due = now_ms.saturating_add(first_ms.max(1));
        self.first_due_ms = Some(first_due);
        self.second_due_ms = (remaining_ms > 0).then(|| first_due.saturating_add(remaining_ms));
        self.next_delay_ms(now_ms)
    }

    fn clear(&mut self) {
        self.first_due_ms = None;
        self.second_due_ms = None;
    }

    fn next_delay_ms(self, now_ms: i64) -> Option<u32> {
        let due = self.first_due_ms.or(self.second_due_ms)?;
        let rem = due.saturating_sub(now_ms).max(1);
        Some(u32::try_from(rem).unwrap_or(u32::MAX))
    }

    fn poll(&mut self, now_ms: i64) -> (bool, Option<u32>) {
        let mut fired = false;
        if self.first_due_ms.is_some_and(|due| now_ms >= due) {
            self.first_due_ms = None;
            fired = true;
        }
        if self.second_due_ms.is_some_and(|due| now_ms >= due) {
            self.second_due_ms = None;
            fired = true;
        }
        (fired, self.next_delay_ms(now_ms))
    }
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0_u16; 128];
    // SAFETY: `GetClassNameW` tolerates arbitrary HWNDs and writes at most `buf.len()` code units.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), 128) };
    let count = usize::try_from(len).unwrap_or(0).min(buf.len());
    String::from_utf16_lossy(&buf[..count])
}

fn process_image_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` returns a process handle or null on access denied/exit.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buf = [0_u16; 512];
    let mut len = u32::try_from(buf.len()).unwrap_or(512);
    // SAFETY: `handle` stays live until `CloseHandle` below; `buf` holds `len` writable `u16`s.
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) != 0 };
    // SAFETY: `handle` was obtained from `OpenProcess` above and is closed once.
    unsafe { CloseHandle(handle) };
    if !ok {
        return None;
    }
    let count = usize::try_from(len).unwrap_or(0).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..count]))
}

fn burst_spec_for_foreground(fg_hwnd: HWND) -> BurstSpec {
    let class_name = window_class_name(fg_hwnd);
    let mut pid = 0_u32;
    // SAFETY: `pid` is stack-owned and `GetWindowThreadProcessId` validates `fg_hwnd`.
    unsafe {
        GetWindowThreadProcessId(fg_hwnd, &raw mut pid);
    }
    let process_name = process_image_name(pid).unwrap_or_default();
    burst_spec_for_names(&class_name, &process_name)
}

fn is_own_or_owned_window(window: HWND, self_hwnd: HWND, self_pid: u32) -> bool {
    if window == self_hwnd {
        return true;
    }
    let mut pid = 0_u32;
    // SAFETY: `pid` is a valid stack `u32` and User32 tolerates enumerated HWNDs.
    unsafe {
        GetWindowThreadProcessId(window, &raw mut pid);
    }
    // SAFETY: `GetAncestor` safely queries the root owner of an enumerated HWND.
    pid == self_pid || unsafe { GetAncestor(window, GA_ROOTOWNER) == self_hwnd }
}

fn is_overlapping_window_above(
    window: HWND,
    self_hwnd: HWND,
    self_pid: u32,
    (hit, monitor_top): (RECT, i32),
) -> bool {
    // SAFETY: User32 visibility and iconic queries tolerate top-level HWNDs from `GetWindow`.
    let visible = unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 };
    if !visible || is_own_or_owned_window(window, self_hwnd, self_pid) {
        return false;
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` is stack-allocated and `GetWindowRect` validates `window`.
    if unsafe { GetWindowRect(window, &raw mut rect) } == 0 {
        return false;
    }
    let class_name = window_class_name(window);
    // SAFETY: `GetWindowLongW(GWL_EXSTYLE)` safely reads extended style bits.
    let ex_style = unsafe { GetWindowLongW(window, GWL_EXSTYLE) }.cast_unsigned();
    let candidate = CandidateBar {
        rect,
        class_name: &class_name,
        ex_style,
        own_or_owned: false,
    };
    is_overlapping_shell_bar(candidate, hit, monitor_top)
}

fn has_overlapping_shell_bar_above(self_hwnd: HWND, hit: RECT, monitor_top: i32) -> bool {
    if self_hwnd.is_null() || !non_empty_rect(hit) {
        return false;
    }
    let self_pid = std::process::id();
    // SAFETY: `GetWindow(GW_HWNDPREV)` walks top-level Z-order strictly above `self_hwnd`.
    let mut cur = unsafe { GetWindow(self_hwnd, GW_HWNDPREV) };
    for _ in 0..512 {
        if cur.is_null() || cur == self_hwnd {
            return false;
        }
        if is_overlapping_window_above(cur, self_hwnd, self_pid, (hit, monitor_top)) {
            return true;
        }
        // SAFETY: `cur` is a non-null HWND returned by the previous `GetWindow` step.
        cur = unsafe { GetWindow(cur, GW_HWNDPREV) };
    }
    false
}

struct ZOrderWatchdog {
    events: Arc<EventQueue<ShellEvent>>,
    hook: Option<i64>,
    last_assert_ms: i64,
    burst: BurstSchedule,
    shell_timer_active: bool,
    burst_timer_active: bool,
}

impl Default for ZOrderWatchdog {
    fn default() -> Self {
        Self {
            events: Arc::new(EventQueue::new(16, 0, WM_VNOTCH_WAKE)),
            hook: None,
            last_assert_ms: i64::MIN,
            burst: BurstSchedule::default(),
            shell_timer_active: false,
            burst_timer_active: false,
        }
    }
}

impl Drop for ZOrderWatchdog {
    fn drop(&mut self) {
        self.events.set_target_hwnd(0);
        if let Some(handle) = self.hook.take()
            && !destroy_input_hook(handle)
        {
            report(format_args!("Foreground listener already stopped"));
        }
    }
}

impl ZOrderWatchdog {
    fn drain_events(&self, hwnd: HWND) -> ShellEventBatch {
        let mut events = Vec::new();
        self.events.drain_into(&mut events, 16);
        collect_shell_batch(&events, hwnd as i64)
    }

    fn poll_burst(&mut self, hwnd: HWND, now_ms: i64) -> bool {
        let (fired, next_delay) = self.burst.poll(now_ms);
        self.schedule_burst_timer(hwnd, next_delay);
        fired
    }

    fn start(&mut self, hwnd: HWND) {
        if self.hook.is_some() {
            return;
        }
        let target = hwnd as isize;
        self.events.set_target_hwnd(target);
        match install_foreground_hook(
            Arc::clone(&self.events),
            target,
            FullscreenHidePolicy::default(),
        ) {
            Ok(handle) => self.hook = Some(handle),
            Err(error) => report(format_args!("Could not start foreground listener: {error}")),
        }
    }

    fn stop(&mut self, hwnd: HWND) {
        self.sync_shell_timer(hwnd, false);
        self.events.set_target_hwnd(0);
        if let Some(handle) = self.hook.take()
            && !destroy_input_hook(handle)
        {
            report(format_args!("Foreground listener already stopped"));
        }
    }

    fn sync_shell_timer(&mut self, hwnd: HWND, active: bool) {
        if active {
            if !self.shell_timer_active {
                let ok =
                    // SAFETY: The owning thread installs a window timer with a numeric ID and no callback.
                    unsafe { SetTimer(hwnd, SHELL_LAYER_TIMER, SHELL_LAYER_POLL_MS, None) != 0 };
                self.shell_timer_active = ok;
                if !ok {
                    report(format_args!(
                        "Shell layer timer: {}",
                        io::Error::last_os_error()
                    ));
                }
            }
        } else {
            if self.shell_timer_active {
                self.shell_timer_active = false;
                // SAFETY: This UI-thread HWND owns SHELL_LAYER_TIMER.
                unsafe {
                    KillTimer(hwnd, SHELL_LAYER_TIMER);
                }
            }
            self.cancel_burst(hwnd);
        }
    }

    fn cancel_burst(&mut self, hwnd: HWND) {
        self.burst.clear();
        if self.burst_timer_active {
            self.burst_timer_active = false;
            // SAFETY: This UI-thread HWND owns ZORDER_BURST_TIMER.
            unsafe {
                KillTimer(hwnd, ZORDER_BURST_TIMER);
            }
        }
    }

    fn schedule_burst_timer(&mut self, hwnd: HWND, delay_ms: Option<u32>) {
        if let Some(delay) = delay_ms {
            // SAFETY: This UI-thread HWND owns ZORDER_BURST_TIMER.
            let ok = unsafe { SetTimer(hwnd, ZORDER_BURST_TIMER, delay, None) != 0 };
            self.burst_timer_active = ok;
            if !ok {
                report(format_args!(
                    "Z-order burst timer: {}",
                    io::Error::last_os_error()
                ));
            }
        } else {
            self.cancel_burst(hwnd);
        }
    }

    fn trigger_burst(&mut self, hwnd: HWND, now_ms: i64, spec: BurstSpec) {
        let delay = self.burst.arm(now_ms, spec);
        self.schedule_burst_timer(hwnd, delay);
    }

    fn ensure_topmost(&mut self, hwnd: HWND, force: bool, now_ms: i64) {
        if hwnd.is_null()
            || should_throttle_topmost_assert(
                force,
                now_ms,
                self.last_assert_ms,
                TOPMOST_THROTTLE_MS,
            )
        {
            return;
        }
        // SAFETY: `GetWindow(GW_HWNDPREV)` checks whether any window sits above `hwnd`.
        if !force && unsafe { GetWindow(hwnd, GW_HWNDPREV) }.is_null() {
            return;
        }
        self.last_assert_ms = now_ms;
        // SAFETY: Only the UI thread adjusts its own HWND Z-order without moving or activating.
        let moved = unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            ) != 0
        };
        if !moved {
            report(format_args!(
                "Topmost assertion: {}",
                io::Error::last_os_error()
            ));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Order {
    Desktop,
    #[default]
    Top,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Activity {
    Promote,
    Hold,
    Away,
}

fn desktop_pointer(hwnd: HWND, settings: Option<HWND>, top: i32, margin: i32) -> Activity {
    let mut point = POINT::default();
    let has_cursor;
    // SAFETY: Query current input state on the HWND owner thread. No borrowed
    // window pointers leave this block, only the cursor coordinates do.
    unsafe {
        has_cursor = GetCursorPos(&raw mut point) != 0;
        let foreground = GetForegroundWindow();
        let owned = |window: HWND| {
            !window.is_null()
                && window != hwnd
                && (GetAncestor(window, GA_ROOTOWNER) == hwnd || settings == Some(window))
        };
        if owned(foreground) || owned(GetCapture()) || has_cursor && owned(WindowFromPoint(point)) {
            return Activity::Promote;
        }
        if GetCapture() == hwnd {
            return Activity::Hold;
        }
    }
    if has_cursor {
        pointer(HIT_AREA.get(), top, margin, point)
    } else {
        Activity::Away
    }
}

fn pointer(bounds: RECT, top: i32, margin: i32, point: POINT) -> Activity {
    if super::visibility::at_reveal_edge(bounds, top, margin, point) {
        return Activity::Promote;
    }
    let mut hover = HoverState::new(margin);
    hover.update_bounds((
        f64::from(bounds.left),
        f64::from(top),
        f64::from(bounds.right - bounds.left),
        f64::from(bounds.bottom - top),
    ));
    if hover.is_in_hover_zone(f64::from(point.x), f64::from(point.y)) {
        Activity::Hold
    } else {
        Activity::Away
    }
}

#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Rest,
    Delay(f64),
    Checking(Order),
    Hide(f64),
    Switch(Order),
    Reveal {
        start: f64,
        from: (f64, f64),
    },
    Restore,
}

struct Probe {
    rect: RECT,
    ready: Arc<AtomicBool>,
    worker: JoinHandle<bool>,
}

impl Probe {
    fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire) || self.worker.is_finished()
    }
}

#[derive(Default)]
pub(super) struct Layer {
    order: Order,
    above_shell_bar: bool,
    retry_order: Option<Order>,
    phase: Phase,
    probe: Option<Probe>,
    watchdog: ZOrderWatchdog,
    status_until: Option<Instant>,
}

pub(super) fn place_window(hwnd: HWND, anchor: HWND) -> io::Result<()> {
    // SAFETY: Only the UI thread changes its own HWND. Keep focus, bounds
    // and visibility, including an independently hidden fullscreen notch.
    let moved = unsafe {
        SetWindowPos(
            hwnd,
            anchor,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        ) != 0
    };
    if moved {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn place_at_anchor(anchor: HWND, mut place: impl FnMut(HWND) -> io::Result<()>) -> io::Result<()> {
    match place(anchor) {
        Err(error) if anchor != HWND_TOPMOST && error.kind() == io::ErrorKind::PermissionDenied => {
            place(HWND_BOTTOM)
        }
        result => result,
    }
}

fn apply_desktop_placement(hwnd: HWND, rect: RECT) -> io::Result<bool> {
    let attempt = || {
        let anchor = get_desktop_layer_insert_after_rect(hwnd as i64, rect) as HWND;
        place_at_anchor(anchor, |target| place_window(hwnd, target))?;
        Ok(anchor == HWND_TOPMOST)
    };
    let first = attempt();
    if first.is_ok() {
        return first;
    }
    invalidate_desktop_host_cache();
    attempt()
}

impl Layer {
    fn sync_activity(
        &mut self,
        hwnd: HWND,
        activity: Option<Activity>,
        (now, reduced): (f64, bool),
    ) -> (bool, bool) {
        let was_desktop = self.order == Order::Desktop;
        let redraw = if let Some(activity) = activity {
            if let Some(order) = self.target(activity, now) {
                self.check(hwnd, order, (now, reduced))
            } else {
                if self.has_ready_probe() {
                    self.probe = None;
                }
                false
            }
        } else {
            self.reset(hwnd)
        };
        (redraw, was_desktop && self.order == Order::Top)
    }

    pub(super) fn defer_topmost(&mut self, now: Instant) {
        self.status_until = Some(now + Duration::from_millis(180));
    }

    fn status_closing(&self, now: Instant) -> bool {
        self.status_until.is_some_and(|until| now < until)
    }

    pub(super) fn is_demoted(&self) -> bool {
        self.order == Order::Desktop
            && !matches!(
                self.phase,
                Phase::Checking(Order::Top) | Phase::Switch(Order::Top) | Phase::Reveal { .. }
            )
    }

    pub(super) fn start_watchdog(&mut self, hwnd: HWND) {
        self.watchdog.start(hwnd);
    }

    pub(super) fn stop_watchdog(&mut self, hwnd: HWND) {
        self.watchdog.stop(hwnd);
    }

    pub(super) fn sync_shell_timer(&mut self, hwnd: HWND, active: bool) {
        self.watchdog.sync_shell_timer(hwnd, active);
    }

    pub(super) fn ensure_desktop(&mut self, hwnd: HWND) {
        if self.order == Order::Desktop
            && !self.animating()
            && !is_window_directly_above_desktop_rect(hwnd as i64, HIT_AREA.get()).0
        {
            self.apply(hwnd, Order::Desktop);
        }
    }

    pub(super) fn cancel_demotion(&mut self, hwnd: HWND) {
        if self.order == Order::Desktop
            || matches!(
                self.phase,
                Phase::Delay(_)
                    | Phase::Checking(Order::Desktop)
                    | Phase::Hide(_)
                    | Phase::Switch(Order::Desktop)
            )
        {
            self.reset(hwnd);
        }
    }

    pub(super) fn animating(&self) -> bool {
        matches!(
            self.phase,
            Phase::Hide(_) | Phase::Switch(_) | Phase::Reveal { .. } | Phase::Restore
        )
    }

    fn target(&mut self, activity: Activity, now: f64) -> Option<Order> {
        if matches!(
            (activity, self.retry_order),
            (Activity::Promote, Some(Order::Desktop)) | (Activity::Away, Some(Order::Top))
        ) {
            self.retry_order = None;
        }
        if self.order == Order::Desktop {
            if activity == Activity::Promote
                || activity == Activity::Hold && matches!(self.phase, Phase::Checking(Order::Top))
            {
                return Some(Order::Top);
            }
            if !self.above_shell_bar {
                self.phase = Phase::Rest;
                return None;
            }
            if matches!(self.phase, Phase::Checking(Order::Top)) {
                self.phase = Phase::Rest;
            }
        }
        if matches!(self.phase, Phase::Reveal { .. }) {
            return None;
        }
        if activity != Activity::Away {
            self.interrupt_hide(now);
            return None;
        }
        match self.phase {
            Phase::Rest => self.phase = Phase::Delay(now + 220.),
            Phase::Delay(due) if now >= due => return Some(Order::Desktop),
            Phase::Checking(order) => return Some(order),
            _ => {}
        }
        None
    }

    fn interrupt_hide(&mut self, now: f64) {
        self.phase = if matches!(self.phase, Phase::Hide(_)) {
            Phase::Reveal {
                start: now,
                from: self.pose(now),
            }
        } else {
            Phase::Rest
        };
    }

    fn begin(&mut self, order: Order, animate: bool, now: f64) -> Option<Order> {
        if !animate || self.order == order || self.retry_order == Some(order) {
            self.phase = Phase::Rest;
            return Some(order);
        }
        self.phase = match order {
            Order::Desktop => Phase::Hide(now),
            Order::Top => Phase::Switch(Order::Top),
        };
        None
    }

    pub(super) fn pose(&mut self, now: f64) -> (f64, f64) {
        match self.phase {
            Phase::Hide(start) => {
                let elapsed = now - start;
                if elapsed >= 250. {
                    self.phase = Phase::Switch(Order::Desktop);
                }
                (
                    1. - progress(elapsed, 220.).powi(3),
                    progress(elapsed, 250.).powi(3),
                )
            }
            Phase::Switch(_) => (0., 1.),
            Phase::Reveal { start, from } => {
                let elapsed = now - start;
                if elapsed >= 350. {
                    self.phase = Phase::Rest;
                }
                let remaining = |duration| (1. - progress(elapsed, duration)).powi(3);
                (
                    1. - (1. - from.0) * remaining(300.),
                    from.1 * remaining(350.),
                )
            }
            Phase::Restore => {
                self.phase = Phase::Rest;
                (1., 0.)
            }
            _ => (1., 0.),
        }
    }

    fn switch_after_present(&mut self, now: f64) -> Option<Order> {
        let Phase::Switch(order) = self.phase else {
            return None;
        };
        self.phase = match order {
            Order::Top => Phase::Reveal {
                start: now,
                from: (0., 1.),
            },
            Order::Desktop => Phase::Restore,
        };
        Some(order)
    }

    fn placement_failed(&mut self, order: Order) {
        self.retry_order = Some(order);
        self.phase = Phase::Restore;
    }

    fn apply(&mut self, hwnd: HWND, order: Order) {
        let placement = match order {
            Order::Top => place_window(hwnd, HWND_TOPMOST).map(|()| false),
            Order::Desktop => apply_desktop_placement(hwnd, HIT_AREA.get()),
        };
        match placement {
            Ok(above_bar) => {
                self.retry_order = None;
                self.order = order;
                self.above_shell_bar = above_bar;
                if order == Order::Desktop
                    && !above_bar
                    && matches!(
                        self.phase,
                        Phase::Delay(_) | Phase::Checking(Order::Desktop)
                    )
                {
                    self.phase = Phase::Rest;
                    self.probe = None;
                }
            }
            Err(error) => {
                report(format_args!("Desktop placement {order:?}: {error}"));
                self.placement_failed(order);
            }
        }
    }

    fn apply_immediate(&mut self, hwnd: HWND, immediate: Order) {
        if self.order == immediate {
            self.ensure_desktop(hwnd);
        } else {
            self.apply(hwnd, immediate);
        }
    }

    pub(super) fn explorer_changed(&mut self, hwnd: HWND) {
        invalidate_desktop_host_cache();
        self.ensure_desktop(hwnd);
    }

    pub(super) fn presented(&mut self, hwnd: HWND, now: f64) -> bool {
        let Some(order) = self.switch_after_present(now) else {
            return false;
        };
        self.apply(hwnd, order);
        order == Order::Top && self.order == Order::Top
    }

    fn has_ready_probe(&self) -> bool {
        self.probe.as_ref().is_some_and(Probe::is_ready)
    }

    fn check(&mut self, hwnd: HWND, order: Order, (now, reduced): (f64, bool)) -> bool {
        let rect = HIT_AREA.get();
        if let Some(probe) = &self.probe {
            if !probe.is_ready() {
                return false;
            }
            let Some(probe) = self.probe.take() else {
                return false;
            };
            let obscured = probe.worker.join().unwrap_or_else(|_| {
                report(format_args!("Desktop overlap probe stopped unexpectedly"));
                false
            });
            if matches!(self.phase, Phase::Checking(pending) if pending == order)
                && (
                    probe.rect.left,
                    probe.rect.top,
                    probe.rect.right,
                    probe.rect.bottom,
                ) == (rect.left, rect.top, rect.right, rect.bottom)
            {
                if let Some(immediate) = self.begin(order, obscured && !reduced, now) {
                    self.apply_immediate(hwnd, immediate);
                }
                return self.animating();
            }
        }
        if reduced {
            self.phase = Phase::Rest;
            self.apply(hwnd, order);
            return false;
        }
        self.probe_overlap(hwnd, order, rect);
        false
    }

    fn probe_overlap(&mut self, hwnd: HWND, order: Order, rect: RECT) {
        let handle = hwnd as isize;
        let ready = Arc::new(AtomicBool::new(false));
        let worker_ready = Arc::clone(&ready);
        match std::thread::Builder::new()
            .name("Notch desktop overlap".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let obscured = desktop_edge_probe_notch_rect_obscured(handle, rect);
                worker_ready.store(true, Ordering::Release);
                if handle != 0 {
                    // SAFETY: `PostMessageW` is thread-safe and tolerates stale HWNDs;
                    // `WM_VNOTCH_WAKE` wakes the UI loop as soon as the overlap probe finishes.
                    unsafe {
                        let _ = PostMessageW(handle as HWND, WM_VNOTCH_WAKE, 0, 0);
                    }
                }
                obscured
            }) {
            Ok(worker) => {
                self.probe = Some(Probe {
                    rect,
                    ready,
                    worker,
                });
                self.phase = Phase::Checking(order);
            }
            Err(error) => {
                report(format_args!("Desktop overlap probe: {error}"));
                self.phase = Phase::Rest;
                self.apply(hwnd, order);
            }
        }
    }

    fn reset(&mut self, hwnd: HWND) -> bool {
        self.retry_order = None;
        let redraw = self.animating();
        self.phase = Phase::Rest;
        self.probe = None;
        if self.order == Order::Desktop {
            self.apply(hwnd, Order::Top);
        } else {
            self.above_shell_bar = false;
        }
        redraw
    }
}

impl Preview {
    fn desktop_activity(&self, now: f64) -> Activity {
        if self.view.notification.is_some() && !self.surface.renderer.notices.has_quota()
            || self.view.target() != NotchView::Compact
            || self.panels.system_menu.is_some()
            || self.placement.dragging()
            || self.panels.notch.in_spotlight()
        {
            return Activity::Promote;
        }
        let cursor = desktop_pointer(
            self.hwnd,
            self.panels
                .settings_window
                .as_ref()
                .map(|dialog| dialog.hwnd),
            self.placement.center.y,
            self.view.settings.hover_zone_margin,
        );
        if cursor == Activity::Away
            && (self.startup.active()
                || now < self.startup.hold_until
                || self.view.running()
                || self.gestures.tracking()
                || self.gestures.pending_tap()
                || self.view.volume.dragging())
        {
            Activity::Hold
        } else {
            cursor
        }
    }

    pub(super) fn z_order(&mut self) -> ZOrder<'_> {
        ZOrder {
            hwnd: self.hwnd,
            layer: &mut self.desktop_layer,
            view: &self.view,
            placement: &self.placement,
            hidden: self.visibility.hidden(),
            probe: self.probe,
            menu_blocked: self.panels.notch.in_spotlight()
                || self.panels.system_menu.is_some()
                || self.panels.power_menu.is_some()
                || self.status.bluetooth.open()
                || self.status.network.open()
                || self.status.display.open(),
        }
    }

    fn finish_pending_overlap_probe(&mut self, now_ms: i64) -> bool {
        if !self.desktop_layer.has_ready_probe() {
            return false;
        }
        let now = Duration::from_millis(now_ms.unsigned_abs()).as_secs_f64() * 1000.0;
        self.check_desktop_layer(now)
    }

    pub(super) fn refresh_foreground(&mut self, now_ms: i64) -> io::Result<bool> {
        let batch = self.desktop_layer.watchdog.drain_events(self.hwnd);
        let changed = if batch.foreground_hwnd.is_some() {
            self.check_visibility(now_ms)?
        } else {
            false
        };
        if batch.foreground_hwnd.is_some() || batch.topmost_obscured {
            self.workers.glass.refresh_backdrop();
            self.z_order().apply_shell_events(batch, now_ms);
        }
        let probe_redraw = self.finish_pending_overlap_probe(now_ms);
        Ok(changed || probe_redraw)
    }

    pub(super) fn check_desktop_layer(&mut self, now: f64) -> bool {
        if self.visibility.hidden() {
            self.desktop_layer.probe = None;
            return false;
        }
        let activity = self
            .view
            .settings
            .stay_behind_windows
            .then(|| self.desktop_activity(now));
        let (redraw, promoted) =
            self.desktop_layer
                .sync_activity(self.hwnd, activity, (now, self.reduced_motion));
        if promoted {
            self.z_order().ensure_topmost(true, millis_i64(now));
        }
        redraw
    }
}

pub(super) struct ZOrder<'a> {
    hwnd: HWND,
    layer: &'a mut Layer,
    view: &'a super::MainView,
    placement: &'a super::placement::State,
    hidden: bool,
    probe: bool,
    menu_blocked: bool,
}

impl ZOrder<'_> {
    fn should_stay_on_desktop_layer(&self) -> bool {
        self.view.settings.stay_behind_windows
            && self.view.target() == NotchView::Compact
            && self.layer.is_demoted()
    }

    fn zorder_suspended(&self) -> bool {
        self.menu_blocked
            || self.layer.status_closing(Instant::now())
            || matches!(self.view.tray.overlay, crate::tray::Overlay::Menu(..))
    }

    pub(super) fn ensure_topmost(&mut self, force: bool, now_ms: i64) {
        if self.hidden || self.zorder_suspended() {
            return;
        }
        if self.should_stay_on_desktop_layer() {
            if force {
                self.layer.ensure_desktop(self.hwnd);
            }
            return;
        }
        self.layer.watchdog.ensure_topmost(self.hwnd, force, now_ms);
    }

    pub(super) fn promote_for_interaction(&mut self, now_ms: i64) {
        self.layer.cancel_demotion(self.hwnd);
        self.ensure_topmost(true, now_ms);
    }

    pub(super) fn activate_zorder_watchdog(&mut self) {
        if self.probe {
            return;
        }
        self.layer.sync_shell_timer(self.hwnd, !self.hidden);
        self.ensure_topmost(true, 0);
    }

    pub(super) fn restore_after_tray_menu(&mut self, now_ms: i64) {
        self.layer
            .watchdog
            .trigger_burst(self.hwnd, now_ms, TRAY_MENU_BURST);
        self.ensure_topmost(true, now_ms);
        self.check_shell_layer(now_ms);
        self.layer.sync_shell_timer(self.hwnd, !self.hidden);
    }

    pub(super) fn check_shell_layer(&mut self, now_ms: i64) {
        let _ = self.enforce_shell_layer(now_ms);
    }

    fn enforce_shell_layer(&mut self, now_ms: i64) -> bool {
        if self.hidden || self.zorder_suspended() {
            return false;
        }
        let monitor_top = self.placement.monitor_top();
        let action = classify_shell_layer(self.should_stay_on_desktop_layer(), || {
            has_overlapping_shell_bar_above(self.hwnd, HIT_AREA.get(), monitor_top)
        });
        match action {
            ShellLayerAction::EnsureDesktop => {
                self.layer.ensure_desktop(self.hwnd);
                false
            }
            ShellLayerAction::AssertTopmost => {
                self.ensure_topmost(true, now_ms);
                true
            }
            ShellLayerAction::None => false,
        }
    }

    pub(super) fn tick_zorder_burst(&mut self, now_ms: i64) {
        if self.layer.watchdog.poll_burst(self.hwnd, now_ms) {
            self.ensure_topmost(true, now_ms);
        }
    }

    fn apply_shell_events(&mut self, batch: ShellEventBatch, now_ms: i64) {
        if let Some(fg_hwnd) = batch.foreground_hwnd {
            self.sync_foreground_zorder(fg_hwnd, now_ms);
        }
        if batch.topmost_obscured && self.enforce_shell_layer(now_ms) {
            self.layer
                .watchdog
                .trigger_burst(self.hwnd, now_ms, MYDOCKFINDER_BURST);
        }
    }

    fn sync_foreground_zorder(&mut self, fg_hwnd: i64, now_ms: i64) {
        if self.hidden || self.zorder_suspended() {
            return;
        }
        if self.should_stay_on_desktop_layer() {
            self.layer.ensure_desktop(self.hwnd);
            return;
        }
        self.ensure_topmost(true, now_ms);
        let spec = burst_spec_for_foreground(isize::try_from(fg_hwnd).unwrap_or(0) as HWND);
        self.layer.watchdog.trigger_burst(self.hwnd, now_ms, spec);
    }
}
