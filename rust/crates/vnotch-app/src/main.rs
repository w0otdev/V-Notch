//! Standalone Win32 V-Notch desktop. Run with --island for the floating shape.
//! --no-widget shows the narrow layout without clock or system indicators.
//! Click the pill to open Media, the clock for Timer, the speaker for Mixer, or Home to return.
//! Drag a tab or status icon horizontally to reorder it. The order is saved in the native preview profile.
//! Click Clipboard for the preview's own history. Ctrl+V imports rich text, images or files. Right click a card for actions.
//! Open the Camera tab and click its panel to start or stop a local preview.
//! Click the background to collapse. Right-click the preview or tray icon to open the app menu.
//! --benchmark <directory> times the same draws without image encoding or comparison.
//! --compare <directory> consumes the WPF test's frames in <directory>/wpf.

#![cfg_attr(not(test), windows_subsystem = "windows")]
#![cfg_attr(
    test,
    allow(
        clippy::assert_is_empty,
        clippy::borrow_as_ptr,
        clippy::box_default,
        clippy::cast_lossless,
        clippy::cast_possible_wrap,
        clippy::cast_precision_loss,
        clippy::chunks_exact_to_as_chunks,
        clippy::cloned_ref_to_slice_refs,
        clippy::default_trait_access,
        clippy::doc_markdown,
        clippy::expect_used,
        clippy::field_reassign_with_default,
        clippy::float_cmp,
        clippy::items_after_statements,
        clippy::items_after_test_module,
        clippy::manual_assert_eq,
        clippy::naive_bytecount,
        clippy::panic,
        clippy::print_stdout,
        clippy::semicolon_if_nothing_returned,
        clippy::too_many_arguments,
        clippy::too_many_lines,
        clippy::unchecked_time_subtraction,
        clippy::unicode_not_nfc,
        clippy::unnecessary_wraps,
        reason = "Migrated main_view unit tests were previously unlinted under [[example]] while non-test code stays strictly linted"
    )
)]

mod artwork;
mod battery;
mod battery_view;
mod bluetooth;
mod bluetooth_view;
mod bluetooth_worker;
mod camera;
mod camera_view;
mod canvas;
mod canvas_video;
mod changelog;
mod charging_view;
mod clock;
mod compact_music;
#[cfg(any(test, feature = "frame-compare"))]
#[cfg_attr(
    not(feature = "frame-compare"),
    allow(
        dead_code,
        reason = "Test builds use compare fixtures without enabling CLI compare runners"
    )
)]
mod compare;
mod control_center;
mod device_notice;
mod device_notice_view;
mod devices;
mod dialogs;
mod display;
mod display_view;
mod display_worker;
#[cfg(any(test, feature = "frame-compare"))]
mod frame_batch;
mod glass;
mod greeting;
mod lyrics;
mod lyrics_view;
mod media;
mod menu_motion;
mod mixer;
mod mixer_view;
mod mixer_worker;
mod motion;
mod navigation;
mod network;
mod network_view;
mod network_worker;
mod notification;
mod notification_view;
mod onboarding;
mod power;
mod power_view;
mod privacy;
mod render;
mod settings;
mod settings_editor;
mod settings_glass;
mod settings_view;
mod setup;
mod setup_backend;
mod shell_icon_cache;
mod sounds;
mod system_monitor;
mod system_tray;
mod text;
mod timer;
mod timer_view;
mod translation_models;
mod tray;
mod tray_capture;
mod tray_dust;
mod tray_hotkey;
mod tray_image;
mod tray_store;
mod tray_view;
mod update;
mod usage_view;
mod visualizer;
mod volume;
mod volume_view;
mod widgets;
mod window;

use std::path::Path;
use vnotch_rust::sys::m04::single_instance::{
    SingleInstanceMutex, current_user_single_instance_mutex_name,
};

#[derive(Clone, Copy)]
struct Layout {
    island: bool,
    widget: bool,
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn preview_layout(args: &[std::ffi::OsString]) -> Layout {
    Layout {
        island: args.iter().any(|a| a == "--island"),
        widget: !args.iter().any(|a| a == "--no-widget"),
    }
}

#[cfg(feature = "frame-compare")]
const USAGE: &str = "Usage: V-Notch [--island] [--no-widget] | --compare DIRECTORY | --compare-settings DIRECTORY | --compare-settings-locales DIRECTORY | --compare-settings-entrance DIRECTORY | --compare-settings-page-turn DIRECTORY | --compare-settings-search-turn DIRECTORY | --compare-settings-navigation DIRECTORY | --compare-settings-dropdown DIRECTORY | --compare-settings-search DIRECTORY | --compare-settings-search-settled DIRECTORY | --compare-notifications DIRECTORY | --compare-settings-glass DIRECTORY | --compare-liquid-glass DIRECTORY | --compare-liquid-glass-gpu DIRECTORY | --compare-liquid-glass-interaction DIRECTORY | --compare-liquid-glass-transition DIRECTORY | --compare-liquid-glass-delayed DIRECTORY | --compare-privacy DIRECTORY | --compare-music DIRECTORY | --compare-playback DIRECTORY | --compare-playback-copy DIRECTORY | --compare-controls DIRECTORY | --compare-power DIRECTORY | --compare-network DIRECTORY | --compare-display DIRECTORY | --compare-display-motion DIRECTORY | --compare-bluetooth DIRECTORY | --compare-tray-approval DIRECTORY | --compare-tray-media DIRECTORY | --compare-tray-dust DIRECTORY | --compare-clipboard-peek DIRECTORY | --compare-device-notice DIRECTORY | --compare-charging-notice DIRECTORY | --compare-system-tray DIRECTORY | --compare-system-tray-motion DIRECTORY | --benchmark DIRECTORY";

#[cfg(feature = "frame-compare")]
fn compare_glass(mode: &str, directory: &Path) -> Result<()> {
    use compare::GlassSeries;
    let series = match mode {
        "--compare-liquid-glass" => GlassSeries::Cpu,
        "--compare-liquid-glass-gpu" => GlassSeries::Gpu,
        "--compare-liquid-glass-interaction" => GlassSeries::Interaction,
        "--compare-liquid-glass-transition" => GlassSeries::Transition,
        "--compare-liquid-glass-delayed" => GlassSeries::Delayed,
        _ => return Err(USAGE.into()),
    };
    compare::liquid_glass(directory, series)
}

#[cfg(feature = "frame-compare")]
fn compare_frames(mode: &str, directory: &Path) -> Result<()> {
    match mode {
        "--compare-system-tray" => compare::system_tray(directory),
        "--compare-system-tray-motion" => compare::system_tray_motion(directory),
        "--compare-tray-approval" => compare::tray_approval(directory),
        "--compare-tray-media" => compare::tray_cards(directory, "tray-media"),
        "--compare-tray-dust" => compare::tray_cards(directory, "tray-dust"),
        "--compare-clipboard-peek" => compare::clipboard_peek(directory),
        "--compare-device-notice" => compare::device_notice(directory, false),
        "--compare-charging-notice" => compare::device_notice(directory, true),
        "--compare-bluetooth" => compare::bluetooth(directory),
        "--compare-display" => compare::display(directory),
        "--compare-display-motion" => compare::display_motion(directory),
        "--compare-network" => compare::network(directory),
        "--compare-power" => compare::power(directory),
        "--compare-controls" => compare::controls(directory),
        "--compare-music" => compare::music(directory),
        "--compare-playback" => compare::playback(directory, false),
        "--compare-playback-copy" => compare::playback(directory, true),
        value if value.starts_with("--compare-liquid-glass") => compare_glass(value, directory),
        "--compare-privacy" => compare::privacy(directory),
        "--compare-notifications" => compare::notifications(directory),
        "--compare-settings-glass" => compare::settings_glass(directory),
        "--compare-settings-search" => compare::settings_search(directory, false),
        "--compare-settings-search-settled" => compare::settings_search(directory, true),
        "--compare-settings-dropdown" => compare::settings_dropdown(directory),
        "--compare-settings-entrance" => compare::settings_entrance(directory),
        "--compare-settings-page-turn" => compare::settings_page_turn(directory, false),
        "--compare-settings-search-turn" => compare::settings_page_turn(directory, true),
        "--compare-settings-navigation" => compare::settings_navigation(directory),
        "--compare-settings" => compare::settings(directory, false),
        "--compare-settings-locales" => compare::settings(directory, true),
        "--compare" => compare::run(directory, false),
        "--benchmark" => compare::run(directory, true),
        _ => Err(USAGE.into()),
    }
}

fn harden_dll_search_order() {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };
    // SAFETY: Process-wide search-order flags; best-effort startup hardening before DLL loads.
    let _ = unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS | LOAD_LIBRARY_SEARCH_SYSTEM32)
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IntegrityTest {
    UntrustedSource,
    HashMismatch,
}

fn integrity_test_arg(args: &[std::ffi::OsString]) -> Option<IntegrityTest> {
    if args.iter().any(|arg| arg == "--test-hash") {
        Some(IntegrityTest::HashMismatch)
    } else if args.iter().any(|arg| arg == "--test-integrity") {
        Some(IntegrityTest::UntrustedSource)
    } else {
        None
    }
}

fn cleanup_worker_arg(args: &[std::ffi::OsString]) -> bool {
    args.first().is_some_and(|arg| arg == "--cleanup-worker")
}

fn uninstall_args(args: &[std::ffi::OsString], exe: &Path) -> Option<bool> {
    use vnotch_core::setup::cli::{CliMode, parse_cli_summary};
    let args = args
        .iter()
        .map(|arg| arg.to_str())
        .collect::<Option<Vec<_>>>()?;
    let summary = parse_cli_summary(&args, exe.to_str());
    (summary.mode == CliMode::Uninstall).then_some(summary.is_silent())
}

fn setup_args(
    args: &[std::ffi::OsString],
    exe: &Path,
) -> Option<vnotch_core::setup::cli::CliParsedArgs> {
    use vnotch_core::setup::cli::{CliMode, parse_cli_full};
    let args = args
        .iter()
        .map(|arg| arg.to_str())
        .collect::<Option<Vec<_>>>()?;
    let cli = parse_cli_full(&args, exe.to_str());
    matches!(cli.mode, CliMode::Setup | CliMode::AutoUpdate).then_some(cli)
}

#[test]
fn quota_cli_accepts_only_the_providers_and_thresholds_handled_by_main_window() {
    assert_eq!(quota_args("20", "Claude"), Some((1, 20)));
    assert_eq!(quota_args("50", "codex"), Some((0, 50)));
    assert_eq!(quota_args("95", "Codex"), None);
    assert_eq!(quota_args("20", "unknown"), None);
    assert_eq!(quota_args("-1", "Claude"), None);
}

#[test]
fn native_guard_rejects_a_second_owner_until_shutdown() -> Result<()> {
    let name = format!(r"Local\VNotchNativeTest_{}", std::process::id());
    let guard = instance(&name, false)?.ok_or("initial instance missing")?;
    assert!(instance(&name, false)?.is_none());
    drop(guard);
    assert!(instance(&name, true)?.is_some());
    Ok(())
}

#[test]
fn setup_routes_only_installer_invocations_and_preserves_unicode_sources() {
    use vnotch_core::setup::cli::CliMode;
    let exe = Path::new("main_view.exe");
    assert!(setup_args(&["--island".into()], exe).is_none());
    assert!(setup_args(&["--compare".into(), "setup".into()], exe).is_none());
    let args = [
        "--setup-source".into(),
        r"D:\Bản cài".into(),
        "--update".into(),
    ];
    let parsed = setup_args(&args, exe).unwrap();
    assert_eq!(parsed.mode, CliMode::AutoUpdate);
    assert_eq!(parsed.setup_source.as_deref(), Some(r"D:\Bản cài"));
    assert_eq!(
        setup_args(&[], Path::new("V-NotchSetup.exe")).unwrap().mode,
        CliMode::Setup
    );
    assert_eq!(
        setup_args(&["--setup".into(), "--silent".into()], exe)
            .unwrap()
            .mode,
        CliMode::Setup
    );
    assert!(setup_args(&["--uninstall".into()], exe).is_none());
    assert_eq!(uninstall_args(&["--island".into()], exe), None);
    let default_layout = preview_layout(&[]);
    assert!(!default_layout.island && default_layout.widget);
    let custom = preview_layout(&["--island".into(), "--no-widget".into()]);
    assert!(custom.island && !custom.widget);
}

#[test]
fn cli_routes_uninstall_silent_flags_and_integrity_test_modes() {
    let exe = Path::new("V-Notch.exe");
    assert_eq!(uninstall_args(&["--uninstall".into()], exe), Some(false));
    for flag in ["/S", "/s", "--silent", "/silent", "--quiet", "/quiet"] {
        assert_eq!(
            uninstall_args(&["--uninstall".into(), flag.into()], exe),
            Some(true)
        );
    }
    assert_eq!(
        integrity_test_arg(&["--test-integrity".into()]),
        Some(IntegrityTest::UntrustedSource)
    );
    assert_eq!(
        integrity_test_arg(&["--test-hash".into()]),
        Some(IntegrityTest::HashMismatch)
    );
    assert_eq!(
        integrity_test_arg(&["--test-integrity".into(), "--test-hash".into()]),
        Some(IntegrityTest::HashMismatch)
    );
    assert_eq!(integrity_test_arg(&["--island".into()]), None);
    assert!(cleanup_worker_arg(&["--cleanup-worker".into()]));
    assert!(!cleanup_worker_arg(&["--uninstall".into()]));
}

#[test]
fn benign_os_launch_flags_fall_through_to_desktop_startup() -> Result<()> {
    let exe = Path::new("V-Notch.exe");
    let args: Vec<std::ffi::OsString> = vec!["-Embedding".into(), "--autostart".into()];
    assert_eq!(run_special_mode(&args, exe)?, None);
    let layout = preview_layout(&args);
    assert!(!layout.island && layout.widget);
    Ok(())
}

#[test]
fn setup_and_update_previews_render_at_the_hosts_dpi_without_installing() -> Result<()> {
    use setup::{Action, Control, SetupView, Wizard};
    use vnotch_core::i18n::LocaleService;
    let locale = LocaleService::new(&[]);
    for (dpi, language) in [(96, "en"), (120, "vi"), (144, "ja")] {
        locale.set_language(language);
        let mut wizard = Wizard::preview(language, String::new(), 0);
        let mut view = SetupView::new(dpi, 800.0, 620.0)?;
        assert_eq!(wizard.advance(1.0), Action::None);
        view.draw(&mut wizard)?;
        assert_eq!(view.image.dimensions(), (800 * dpi / 96, 620 * dpi / 96));
        let close = view.hit((774.0, 29.0)).ok_or("Setup close hit missing")?;
        assert_eq!(close, Control::Close);
        assert_eq!(wizard.press(close), Action::None);
        assert_eq!(wizard.advance(1.0), Action::None);
        view.draw(&mut wizard)?;
        assert_eq!(wizard.page(), setup::CANCEL);
        assert_eq!(wizard.press(Control::Back), Action::None);
        assert_eq!(wizard.advance(1.0), Action::None);
        assert_eq!(wizard.page(), 0);
        let mut progress = update::ProgressView::new(dpi, &locale)?;
        let caption = locale.get("update.installingTitle");
        progress.draw(&caption, None, 0.0)?;
        let pending = progress.image.clone();
        progress.draw(&caption, Some(50.0), 0.5)?;
        assert!(pending != progress.image);
        assert_eq!(
            progress.image.dimensions(),
            (400 * dpi / 96, 140 * dpi / 96)
        );
    }
    Ok(())
}

fn quota_args(threshold: &str, provider: &str) -> Option<(i32, i32)> {
    let threshold = threshold.trim().parse::<i32>().ok()?;
    if !matches!(threshold, 20 | 50) {
        return None;
    }
    let provider = if provider.eq_ignore_ascii_case("claude") {
        1
    } else if provider.eq_ignore_ascii_case("codex") {
        0
    } else {
        return None;
    };
    Some((provider, threshold))
}

fn instance(name: &str, restart: bool) -> Result<Option<SingleInstanceMutex>> {
    let timeout = if restart { 10_000 } else { 0 };
    let (guard, owns) = SingleInstanceMutex::acquire(Some(name), timeout)?;
    Ok(owns.then_some(guard))
}

fn run_desktop(args: &[std::ffi::OsString]) -> Result<()> {
    let probe = std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_some();
    if !probe {
        window::install_crash_reporter();
    }
    let mut name = current_user_single_instance_mutex_name()?;
    if probe {
        name.push_str("_NativeProbe");
    }
    let restart = args.iter().any(|arg| arg == "--restart");
    let Some(_guard) = instance(&name, restart)? else {
        if !probe {
            window::already_running();
        }
        return Ok(());
    };
    window::run(preview_layout(args))
}

fn send_preview_quota(args: &[std::ffi::OsString]) -> bool {
    let provider = args.get(2).map_or(Some("Codex"), |arg| arg.to_str());
    let request = args
        .get(1)
        .and_then(|arg| quota_args(arg.to_str()?, provider?));
    if args.len() <= 3
        && std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_none()
        && let Some((provider, threshold)) = request
    {
        vnotch_rust::sys::m05::ai_usage::send_ai_quota_preview(provider, threshold)
    } else {
        false
    }
}

fn run_special_mode(args: &[std::ffi::OsString], exe: &Path) -> Result<Option<i32>> {
    let probe = std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_some();
    if cleanup_worker_arg(args) {
        return Ok(Some(window::run_cleanup_worker()));
    }
    if args.first().is_some_and(|arg| arg == "--preview-quota") {
        return Ok(Some(if send_preview_quota(args) { 0 } else { 2 }));
    }
    if let Some(kind) = integrity_test_arg(args) {
        if probe {
            return Err("Integrity alert preview is unavailable during frame capture".into());
        }
        window::run_integrity_alert(kind == IntegrityTest::HashMismatch)?;
        return Ok(Some(0));
    }
    if let Some(cli) = setup_args(args, exe) {
        if probe {
            return Err("Setup is unavailable during frame capture".into());
        }
        return Ok(Some(window::run_setup(cli, exe)?));
    }
    if let Some(silent) = uninstall_args(args, exe) {
        if probe {
            return Err("Uninstall is unavailable during frame capture".into());
        }
        return Ok(Some(window::run_uninstall(silent, exe)));
    }
    Ok(None)
}

fn main() -> Result<()> {
    harden_dll_search_order();
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let exe = std::env::current_exe()?;
    if let Some(code) = run_special_mode(&args, &exe)? {
        if code == 0 {
            return Ok(());
        }
        std::process::exit(code);
    }
    #[cfg(feature = "frame-compare")]
    if !args
        .iter()
        .all(|arg| arg == "--island" || arg == "--no-widget" || arg == "--restart")
    {
        let [mode, directory] = args.as_slice() else {
            return Err(USAGE.into());
        };
        return compare_frames(mode.to_str().ok_or(USAGE)?, Path::new(directory));
    }
    run_desktop(&args)
}
