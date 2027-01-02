use super::chrome::ChromePainter;
use super::{Renderer, main_atlas_initialized, network_header_initialized};
use crate::canvas::Target;
use crate::clock::Clip;
use crate::motion::MainView;
use crate::text::Font;
use image::RgbaImage;
use windows_sys::Win32::Foundation::SYSTEMTIME;

use std::time::{Duration, Instant};

fn assert_all_secondary_atlases_uninitialized(stage: &str) {
    let atlases = [
        ("icons.png", main_atlas_initialized()),
        ("network-header.png", network_header_initialized()),
        (
            "battery-icons.png",
            crate::battery_view::atlas_initialized(),
        ),
        (
            "bluetooth-icons.png",
            crate::bluetooth_view::atlas_initialized(),
        ),
        ("camera-icons.png", crate::camera_view::atlas_initialized()),
        (
            "display-icons.png",
            crate::display_view::atlas_initialized(),
        ),
        ("mixer-icons.png", crate::mixer_view::atlas_initialized()),
        (
            "network-icons.png",
            crate::network_view::atlas_initialized(),
        ),
        (
            "notification-icon.png",
            crate::notification_view::atlas_initialized(),
        ),
        (
            "onboarding flags",
            crate::onboarding::any_flag_initialized(),
        ),
        ("power-icons.png", crate::power_view::atlas_initialized()),
        (
            "settings-icons.png",
            crate::settings_view::atlas_initialized(),
        ),
        ("QR.PNG", crate::settings_view::qr_initialized()),
        (
            "system-tray-icons.png",
            crate::system_tray::atlas_initialized(),
        ),
        ("tray PNGs", crate::tray_view::atlas_initialized()),
        ("usage-icons.png", crate::usage_view::atlas_initialized()),
    ];
    for (name, initialized) in atlases {
        assert!(!initialized, "{stage}: {name} decoded eagerly");
    }
}

fn test_target(image: &mut RgbaImage) -> Target<'_> {
    let clip = Clip {
        left: 0,
        top: 0,
        right: image.width(),
        bottom: image.height(),
    };
    Target {
        image,
        clip,
        origin: (0.0, 0.0),
        scale: 1.0,
        opacity: 1.0,
    }
}

fn verify_bluetooth_and_power_lazy_draw(
    renderer: &mut Renderer,
    locale: &vnotch_core::i18n::LocaleService,
) -> super::super::Result<()> {
    let mut bluetooth = crate::bluetooth_view::View::new(96)?;
    let mut power = crate::power_view::View::new(96)?;
    assert_all_secondary_atlases_uninitialized("after bluetooth/power constructors");
    bluetooth.draw(
        &crate::bluetooth::Menu::sample("Devices3"),
        locale,
        "default",
    )?;
    assert!(crate::bluetooth_view::atlas_initialized() && !crate::power_view::atlas_initialized());
    let device = crate::device_notice::Connection {
        name: "Studio Headphones".into(),
        icon: 1,
        connected: true,
    };
    renderer.prepare_device_panel(&device)?;
    let mut scratch = RgbaImage::new(720, 380);
    if let Some(panel) = renderer.notices.device() {
        let pose = crate::device_notice::Pose {
            alpha: 1.0,
            y: 0.0,
            icon_scale: 1.0,
            sx: 1.0,
            sy: 1.0,
            roll_ms: 0.0,
        };
        panel.draw(test_target(&mut scratch), (220.0, pose), &device)?;
    }
    power.draw(&crate::power_view::Menu::default(), None, locale, "default")?;
    assert!(crate::power_view::atlas_initialized());
    let rtl_locale = vnotch_core::i18n::LocaleService::new(&[]);
    rtl_locale.set_language("ar");
    bluetooth.draw(
        &crate::bluetooth::Menu::sample("Wireless7"),
        &rtl_locale,
        "default",
    )
}

fn verify_display_network_and_tray_menu_lazy_draw(
    locale: &vnotch_core::i18n::LocaleService,
) -> super::super::Result<()> {
    let mut network = crate::network_view::View::new(96)?;
    let mut display = crate::display_view::View::new(96)?;
    let mut system_tray = crate::system_tray::View::new(
        96,
        locale,
        &crate::system_tray::State {
            hidden: false,
            invisible: false,
        },
        i32::MAX,
    )?;
    assert!(!crate::display_view::atlas_initialized() && !crate::network_view::atlas_initialized());
    assert!(!crate::system_tray::atlas_initialized());
    display.draw(&crate::display::Menu::sample("Custom"), locale, "default")?;
    assert!(crate::display_view::atlas_initialized());
    let net_menu = crate::network_view::Menu::new(
        crate::network::Page::Network,
        &crate::network::Snapshot::default(),
        locale,
        false,
    );
    network.draw(&net_menu, locale, "default")?;
    assert!(crate::network_view::atlas_initialized());
    let _ = system_tray.opening(&crate::system_tray::Menu::default(), (0.0, 1.0))?;
    assert!(crate::system_tray::atlas_initialized());
    Ok(())
}

fn verify_settings_lazy_draw() -> super::super::Result<()> {
    let mut settings = crate::settings_view::SettingsView::new(96)?;
    assert!(!crate::settings_view::atlas_initialized() && !crate::settings_view::qr_initialized());
    let defaults = vnotch_core::settings::NotchSettings::default();
    let appearance =
        crate::settings_editor::Editor::new(&defaults, crate::settings_editor::Section::Appearance);
    settings.draw(&appearance)?;
    assert!(crate::settings_view::atlas_initialized() && main_atlas_initialized());
    assert!(!crate::settings_view::qr_initialized());
    let donating =
        crate::settings_editor::Editor::new(&defaults, crate::settings_editor::Section::Donating);
    settings.draw(&donating)?;
    assert!(crate::settings_view::qr_initialized());
    Ok(())
}

fn verify_notch_panels_lazy_draw(
    locale: &vnotch_core::i18n::LocaleService,
) -> super::super::Result<()> {
    let mut tray = crate::tray_view::TrayView::new(96, locale)?;
    let mut usage = crate::usage_view::UsageView::new(96, locale)?;
    let mut mixer = crate::mixer_view::MixerView::new(96, locale)?;
    let mut camera = crate::camera_view::CameraView::new(96, locale)?;
    assert!(!crate::tray_view::atlas_initialized() && !crate::usage_view::atlas_initialized());
    assert!(!crate::mixer_view::atlas_initialized() && !crate::camera_view::atlas_initialized());
    let mut scratch = RgbaImage::new(720, 380);
    mixer.draw(
        test_target(&mut scratch),
        &crate::mixer::Mixer::default(),
        0.0,
    )?;
    assert!(crate::mixer_view::atlas_initialized());
    let mut expanded = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    expanded.toggle(0.0);
    expanded.camera.failed = true;
    expanded.settings.ai_usage_show_codex = true;
    let frame = expanded.frame(1000.0);
    camera.draw(test_target(&mut scratch), &expanded, &frame)?;
    assert!(crate::camera_view::atlas_initialized());
    usage.draw(test_target(&mut scratch), &frame, &expanded, locale)?;
    assert!(crate::usage_view::atlas_initialized());
    tray.draw(test_target(&mut scratch), &expanded, &frame)?;
    assert!(crate::tray_view::atlas_initialized());
    Ok(())
}

fn verify_overlays_and_flags_lazy_draw(renderer: &mut Renderer) -> super::super::Result<()> {
    let battery = crate::battery_view::Glyphs::load()?;
    assert!(
        !crate::battery_view::atlas_initialized() && !crate::notification_view::atlas_initialized()
    );
    assert!(!crate::onboarding::any_flag_initialized() && !network_header_initialized());
    let mut scratch = RgbaImage::new(720, 380);
    let mut font = Font::new(96)?;
    let plug = crate::battery::Pose {
        mark: crate::battery::Mark::Plug,
        ..Default::default()
    };
    battery.draw(test_target(&mut scratch), &mut font, plug)?;
    assert!(crate::battery_view::atlas_initialized());
    let mut compact = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    compact.settings.show_system_notifications = true;
    let msg = vnotch_rust::sys::m05::AppNotificationEventPayload {
        normalized_app: "App".into(),
        normalized_title: "Hello".into(),
        ..Default::default()
    };
    assert!(renderer.notify(&mut compact, &msg, 0.0)?);
    renderer.draw(&compact.frame(120.0), &SYSTEMTIME::default(), &compact)?;
    assert!(crate::notification_view::atlas_initialized());
    let flag = crate::onboarding::flag_image(0)?;
    assert!(flag.width() > 0 && flag.height() > 0 && crate::onboarding::any_flag_initialized());
    ChromePainter::bind(renderer).network_glyph((1, 1.0), (100.0, 20.0), 1.0)?;
    assert!(network_header_initialized());
    Ok(())
}

#[test]
fn device_cache_keeps_only_the_active_panel_after_sync() -> crate::Result<()> {
    use crate::device_notice::{Connection, Content};

    let mut renderer = Renderer::new(96, false)?;
    let bluetooth = Content::Bluetooth(Connection {
        name: "Studio Headphones".into(),
        icon: 1,
        connected: true,
    });
    let charging = Content::Charging(crate::battery::Charge::new(
        &vnotch_core::power::BatterySnapshot {
            has_battery: true,
            is_plugged_in: true,
            percentage: 82,
            ..Default::default()
        },
    ));
    for (content, has_device, has_charge) in [
        (Some(&bluetooth), true, false),
        (Some(&charging), false, true),
        (Some(&bluetooth), true, false),
        (None, false, false),
    ] {
        renderer
            .notices
            .sync_device_panel(renderer.dpi, &renderer.locale, content)?;
        assert_eq!(renderer.notices.device().is_some(), has_device);
        assert_eq!(renderer.notices.charge().is_some(), has_charge);
    }
    Ok(())
}

#[test]
fn cold_start_compact_frame_completes_under_100ms() -> super::super::Result<()> {
    let start = Instant::now();
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    let mut renderer = Renderer::new(96, false)?;
    let frame = view.frame(0.0);
    let time = SYSTEMTIME::default();
    renderer.draw(&frame, &time, &view)?;
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(100),
        "Cold start compact frame took {elapsed:?}, exceeding 100ms budget"
    );
    assert!(renderer.tray.is_none());
    assert!(renderer.panels.camera.is_none());
    assert!(renderer.panels.usage.is_none());
    assert!(renderer.panels.mixer.is_none());
    assert!(renderer.panels.timer.is_none());
    assert!(renderer.battery.is_none());
    assert!(renderer.notices.device().is_none());
    assert!(renderer.notices.notice().is_none());
    assert!(!renderer.notices.has_quota());
    Ok(())
}

#[test]
#[ignore = "Isolated child process invoked by cold_start_defers_secondary_oncelock_atlases_until_first_draw"]
fn cold_start_isolated_process_probe() -> super::super::Result<()> {
    assert_all_secondary_atlases_uninitialized("before cold start");
    let start = Instant::now();
    let mut view = MainView::new(crate::Layout {
        island: false,
        widget: true,
    })?;
    let mut renderer = Renderer::new(96, false)?;
    let frame = view.frame(0.0);
    renderer.draw(&frame, &SYSTEMTIME::default(), &view)?;
    let elapsed = start.elapsed();
    assert!(
        elapsed < Duration::from_millis(100),
        "Isolated cold start compact frame took {elapsed:?}, exceeding 100ms budget"
    );
    assert_all_secondary_atlases_uninitialized("after first compact notch frame");

    let locale = vnotch_core::i18n::LocaleService::new(&[]);
    verify_bluetooth_and_power_lazy_draw(&mut renderer, &locale)?;
    verify_display_network_and_tray_menu_lazy_draw(&locale)?;
    verify_settings_lazy_draw()?;
    verify_notch_panels_lazy_draw(&locale)?;
    verify_overlays_and_flags_lazy_draw(&mut renderer)
}

#[test]
fn cold_start_defers_secondary_oncelock_atlases_until_first_draw() -> super::super::Result<()> {
    let exe = std::env::current_exe()?;
    let output = std::process::Command::new(exe)
        .args([
            "--exact",
            "render::cold_start_tests::cold_start_isolated_process_probe",
            "--ignored",
            "--nocapture",
        ])
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        return Err(format!("Isolated cold-start probe failed:\n{stdout}\n{stderr}").into());
    }
    Ok(())
}
