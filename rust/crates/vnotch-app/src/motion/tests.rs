use super::{Curve, HoverFade, MainView, PressBounce, ValueTween};
use crate::Layout;
use crate::timer::Control;
use vnotch_core::VnCoreError;
use vnotch_core::platform::NotchView;
use vnotch_core::settings::NotchSettings;
use vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost;

#[test]
fn privacy_returns_as_the_volume_hud_begins_to_close() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.preview_music = true;
    view.privacy.set(Some([0x30, 0xd1, 0x58]), 0.0);
    view.volume.drag((64.0, 128.0), false, 0.0);
    assert!(view.frame(1199.0).privacy.is_none());
    let exit = view.frame(1200.0);
    assert!(exit.volume.is_some());
    assert_eq!(exit.privacy.unwrap().alpha, 0.0);
    assert!(view.frame(1300.0).privacy.unwrap().alpha > 0.0);
    Ok(())
}

#[test]
fn banner_exit_restores_idle_or_music_on_the_same_clock() -> crate::Result<()> {
    for music in [false, true] {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.preview_music = music;
        let mut banner =
            crate::notification::Banner::new(&view.frame(0.0), (404.0, 78.0, 24.0), None, 0.0);
        banner.dismiss(800.0, 0);
        view.notification = Some(banner);
        assert!(view.frame(1079.0).notification.is_some());
        let first = view.frame(1080.0);
        assert!(first.notification.is_none());
        assert!(view.needs_timer());
        let halfway = view.frame(1205.0);
        assert_eq!(halfway.music.is_some(), music);
        assert_eq!(
            halfway.music.map_or(halfway.idle_alpha, |pose| pose.alpha),
            0.875
        );
        let done = view.frame(1330.0);
        assert_eq!(done.music.map_or(done.idle_alpha, |pose| pose.alpha), 1.0);
        assert!(!view.needs_timer());
    }
    Ok(())
}

#[test]
fn a_new_banner_or_reduced_motion_cancels_the_previous_restore() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    for now in [0.0, 100.0] {
        let mut banner =
            crate::notification::Banner::new(&view.frame(now), (404.0, 78.0, 24.0), None, now);
        banner.dismiss_immediate(now);
        view.notification = Some(banner);
        assert_eq!(
            view.frame(now + 25.0).idle_alpha,
            Curve::CubicOut.sample(0.1)
        );
    }
    view.set_reduced(true);
    assert_eq!(view.frame(130.0).idle_alpha, 1.0);
    assert!(!view.needs_timer());
    Ok(())
}

#[test]
fn clipboard_header_requires_an_unlocked_double_click_to_close() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.settings.allow_notch_dragging = false;
    view.navigate(NotchView::Secondary, 0.0);
    view.frame(900.0);
    let point = (240.0, 10.0);
    view.press(point, 910.0, 0)?;
    assert_eq!(view.target(), NotchView::Secondary);
    view.press_with_lock(point, (940.0, 0), (true, true))?;
    assert_eq!(view.target(), NotchView::Secondary);
    view.press_with_lock(point, (970.0, 0), (false, true))?;
    assert_eq!(view.target(), NotchView::Compact);
    Ok(())
}

#[test]
fn camera_reentry_during_page_exit_releases_the_frozen_frame() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.navigate(NotchView::Camera, 0.);
    view.frame(900.);
    view.camera.sample(vec![7; 16], (2, 2), 900.)?;
    view.navigate(NotchView::Media, 1400.);
    assert!(view.frame(1460.).camera_alpha > 0.);
    assert!(view.camera.image().is_some());
    view.navigate(NotchView::Camera, 1460.);
    assert_eq!(view.target(), NotchView::Camera);
    assert!(view.camera.image().is_none());
    assert!(!view.camera.polling());
    view.camera.sample(vec![8; 16], (2, 2), 2100.)?;
    assert_eq!(view.camera.pose(2100.).alpha, 0.);
    assert_eq!(view.camera.pose(2500.).alpha, 1.);
    Ok(())
}

#[test]
fn clipboard_shortcut_toggles_from_compact_and_switches_from_another_page() -> crate::Result<()> {
    for island in [false, true] {
        let mut view = MainView::new(Layout {
            widget: true,
            island,
        })?;
        assert!(view.toggle_clipboard(0.0));
        assert_eq!(view.target(), NotchView::Secondary);
        assert!(!view.toggle_clipboard(40.0));
        view.frame(1200.0);
        assert!(view.toggle_clipboard(1250.0));
        assert_eq!(view.target(), NotchView::Compact);
        view.frame(2500.0);
        view.navigate(NotchView::Media, 2600.0);
        view.frame(3800.0);
        assert!(view.toggle_clipboard(3850.0));
        assert_eq!(view.target(), NotchView::Secondary);
    }
    Ok(())
}

#[test]
fn usage_monitor_stays_off_in_probes_and_respects_online_permission() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        widget: true,
        island: false,
    })?;
    view.settings.enable_ai_usage_monitoring = true;
    view.settings.track_codex_usage = true;
    view.settings.allow_online_ai = true;
    view.settings.enable_local_only_mode = false;
    view.settings.track_claude_usage = true;
    view.sync_usage(true, 0);
    assert!(view.usage.is_none());
    view.settings.track_claude_usage = false;
    view.settings.allow_online_ai = false;
    view.sync_usage(false, 0);
    assert!(view.usage.is_none());
    view.settings.allow_online_ai = true;
    view.settings.enable_local_only_mode = true;
    view.sync_usage(false, 0);
    assert!(view.usage.is_none());
    let old = std::sync::Arc::new(AiUsageMonitorHost::new());
    old.events().set_target_hwnd(123);
    view.usage = Some(std::sync::Arc::clone(&old));
    view.sync_usage(false, 0);
    assert_eq!(old.events().target_hwnd(), 0);
    assert!(view.usage.is_none());
    Ok(())
}

#[test]
fn sync_usage_with_online_respects_consent_override_for_codex_and_allows_local_claude()
-> crate::Result<()> {
    let mut view = MainView::new(Layout {
        widget: true,
        island: false,
    })?;
    view.settings.enable_ai_usage_monitoring = true;
    view.settings.track_codex_usage = true;
    view.settings.track_claude_usage = false;
    view.settings.allow_online_ai = true;
    view.settings.enable_local_only_mode = false;
    view.sync_usage_with_online(Some(0), false);
    assert!(view.usage.is_none());
    assert!(!view.usage_online());
    view.settings.track_claude_usage = true;
    view.sync_usage_with_online(Some(0), false);
    assert!(view.usage.is_some());
    assert!(!view.usage_online());
    if let Some(host) = view.usage.take() {
        host.shutdown();
    }
    view.sync_usage_with_online(None, true);
    assert!(view.usage.is_none());
    assert!(view.usage_online());
    Ok(())
}

#[test]
fn changing_camera_device_id_releases_previous_preview() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        widget: true,
        island: false,
    })?;
    view.camera.sample(vec![7; 16], (2, 2), 0.0)?;
    assert!(view.camera.image().is_some());
    let mut data = view.settings.clone_clean();
    data.camera_device_id = "camera-b".into();
    view.load_settings(&data);
    assert!(view.camera.image().is_none());
    assert!(!view.camera.polling());
    view.camera.sample(vec![7; 16], (2, 2), 10.0)?;
    assert!(view.camera.image().is_some());
    data.hide_camera = true;
    view.load_settings(&data);
    assert!(view.camera.image().is_none());
    assert!(!view.camera.polling());
    Ok(())
}

#[test]
fn inspector_lock_keeps_background_clicks_from_toggling_the_view() -> super::super::Result<()> {
    let mut view = MainView::new(Layout {
        widget: true,
        island: false,
    })?;
    view.settings.allow_notch_dragging = false;
    view.press_with_lock((50.0, 13.0), (0.0, 0), (true, false))?;
    assert_eq!(view.target(), NotchView::Compact);
    view.toggle(100.0);
    view.press_with_lock((8.0, 40.0), (1000.0, 10_000_000), (true, false))?;
    assert_eq!(view.target(), NotchView::Media);
    Ok(())
}

#[test]
fn settings_live_layout_keeps_timer_state_and_reopens_last_page() -> super::super::Result<()> {
    let mut view = MainView::new(Layout {
        widget: true,
        island: false,
    })?;
    let mut data = NotchSettings {
        reopen_last_view_on_expand: true,
        width: 310,
        ..Default::default()
    };
    view.load_settings(&data);
    view.toggle(0.0);
    assert_eq!(
        view.settings_hit((453.0, 14.0), 900.0),
        Some(crate::settings_editor::Section::Appearance)
    );
    view.navigate(NotchView::Timer, 950.0);
    view.toggle(1600.0);
    view.frame(2300.0);
    data.enable_dynamic_island_mode = true;
    data.dynamic_island_width = 280;
    view.load_settings(&data);
    assert_eq!(view.frame(2400.0).width, 280.0);
    view.toggle(2500.0);
    assert_eq!(view.frame(2560.0).timer.extra.unfold.header.0, 0.0);
    let partially_open = view.frame(2620.0).timer.extra.unfold;
    assert!(partially_open.header.0 > 0.0 && partially_open.controls.0 == 0.0);
    let open = view.frame(3200.0);
    assert_eq!(open.page, NotchView::Timer);
    assert_eq!(open.timer.extra.unfold.header, (1.0, 0.0));
    Ok(())
}

#[test]
fn opening_and_closing_reach_the_wpf_endpoints() -> Result<(), VnCoreError> {
    for island in [false, true] {
        let mut view = MainView::new(Layout {
            island,
            widget: false,
        })?;
        let compact = view.frame(0.0);
        view.toggle(0.0);
        assert_eq!(compact, view.frame(0.0));
        let start = view.frame(40.0);
        assert!(start.width > compact.width);
        assert!(start.cover_alpha > 0.0 && start.playback_alpha == 0.0);
        let open = view.frame(600.0);
        assert_eq!(open.width, 328.0);
        assert_eq!(open.height, if island { 154.0 } else { 147.0 });
        assert_eq!(open.radius, 24.0);
        assert_eq!(open.content_alpha, 1.0);
        view.toggle(600.0);
        let closing = view.frame(600.0);
        assert_eq!((closing.width, closing.radius), (open.width, open.radius));
        let mid = view.frame(655.0);
        assert!(mid.radius > compact.radius && mid.radius < open.radius);
        let closed = view.frame(1100.0);
        assert_eq!(closed.width, compact.width);
        assert_eq!(closed.height, compact.height);
        assert_eq!(closed.radius, compact.radius);
        assert_eq!(closed.content_alpha, 0.0);
        assert!(!view.running());
    }
    Ok(())
}

#[test]
fn default_widget_is_staggered_and_hides_on_collapse() -> Result<(), VnCoreError> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    let start = view.frame(20.0);
    assert!(start.nav_alpha > 0.0);
    assert_eq!(start.network_alpha, 0.0);
    assert_eq!(view.frame(80.0).widget_alpha, 0.0);
    assert!(view.frame(100.0).widget_alpha > 0.0);
    let open = view.frame(600.0);
    assert_eq!(open.width, 480.0);
    assert_eq!(open.widget_alpha, 1.0);
    assert_eq!(open.widget_scale, 1.0);
    assert!(view.needs_timer());
    view.toggle(600.0);
    let closed = view.frame(1100.0);
    assert_eq!(closed.widget_alpha, 0.0);
    assert!(!view.needs_timer());
    Ok(())
}

#[test]
fn direct_auxiliary_opens_have_no_slide_and_restore_media_and_chrome() -> crate::Result<()> {
    for target in [
        NotchView::Camera,
        NotchView::Timer,
        NotchView::AudioMixer,
        NotchView::Secondary,
        NotchView::AiUsage,
        NotchView::Notes,
    ] {
        for island in [false, true] {
            let mut view = MainView::new(Layout {
                island,
                widget: true,
            })?;
            view.navigate(target, 0.0);
            let start = view.frame(30.0);
            assert_eq!(
                [
                    start.camera_x,
                    start.timer_x,
                    start.mixer_x,
                    start.tray_x,
                    start.usage_x,
                    start.notes_x
                ],
                [0.0; 6]
            );
            assert_eq!(start.content_alpha, 0.0);
            match target {
                NotchView::Camera => {
                    assert_eq!(start.camera_alpha, 0.0);
                    let reveal = view.frame(100.0);
                    assert!(reveal.camera_alpha > 0.0 && reveal.camera_scale_delta < 0.0);
                }
                NotchView::Secondary => assert_eq!(start.tray_alpha, 1.0),
                NotchView::Notes => assert!(start.notes_alpha > 0.0),
                NotchView::Timer => {
                    assert!(start.timer_alpha > 0.0 && start.timer_restart.is_none())
                }
                _ => {}
            }
            let expanded = view.frame(900.0);
            assert_eq!(expanded.radius, 24.0);
            assert_eq!(expanded.network_alpha, 1.0);
            assert_eq!(expanded.display_alpha, 1.0);
            assert_eq!(expanded.status_y, if island { 5.0 } else { 0.0 });
            view.navigate(NotchView::Media, 950.0);
            let home = view.frame(1600.0);
            assert_eq!(home.content_y, if island { 8.5 } else { 4.0 });
            assert_eq!(
                [
                    home.content_alpha,
                    home.playback_alpha,
                    home.widget_alpha,
                    home.cover_alpha,
                    home.cover_scale,
                    home.widget_scale
                ],
                [1.0; 6]
            );
        }
    }
    Ok(())
}

#[test]
fn reversing_usage_transition_continues_from_rendered_position_and_scale() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.navigate(NotchView::Media, 0.0);
    view.navigate(NotchView::AiUsage, 800.0);
    let before = view.frame(870.0);
    assert!(before.usage_scale_delta < 0.0 && before.media_scale_delta < 0.0);
    view.navigate(NotchView::Media, 870.0);
    let after = view.frame(870.0);
    assert_eq!(
        (after.usage_x, after.usage_alpha, after.usage_scale_delta),
        (before.usage_x, before.usage_alpha, before.usage_scale_delta)
    );
    assert_eq!(
        (after.media_x, after.content_alpha, after.media_scale_delta),
        (
            before.media_x,
            before.content_alpha,
            before.media_scale_delta
        )
    );
    let home = view.frame(1270.0);
    assert_eq!(
        (home.media_x, home.media_scale_delta, home.content_alpha),
        (0.0, 0.0, 1.0)
    );
    Ok(())
}

#[test]
fn timer_and_home_crossfade_in_both_directions() -> Result<(), VnCoreError> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    view.navigate(NotchView::Timer, 600.0);
    assert_eq!(view.frame(600.0).width, 480.0);
    let midway = view.frame(700.0);
    assert!(midway.content_alpha > 0.0 && midway.timer_alpha > 0.0);
    assert!(midway.media_y < 0.0 && midway.timer_y < 0.0);
    assert_eq!(midway.timer.extra.unfold.controls.0, 0.0);
    let clock = view.frame(1265.0);
    assert_eq!((clock.width, clock.height), (600.0, 376.0));
    assert_eq!(clock.timer_alpha, 1.0);
    assert_eq!(clock.timer.extra.unfold.controls, (1.0, 0.0));
    view.navigate(NotchView::Media, 1300.0);
    let returning = view.frame(1400.0);
    assert!(returning.timer_y > 0.0 && returning.media_y < 0.0);
    let home = view.frame(1900.0);
    assert_eq!((home.width, home.height), (480.0, 147.0));
    assert_eq!(home.timer_alpha, 0.0);
    assert_eq!(home.content_alpha, 1.0);
    assert!(home.media_y.abs() < 1e-6);
    Ok(())
}

#[test]
fn speaker_switches_to_mixer_and_crossfades_directly_to_timer() -> Result<(), VnCoreError> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    view.press((103.0, 14.0), 600.0, 0)?;
    assert_eq!(view.target(), NotchView::AudioMixer);
    let mixer = view.frame(1200.0);
    assert_eq!((mixer.width, mixer.height), (720.0, 378.0));
    assert_eq!(mixer.mixer_alpha, 1.0);
    view.press((77.0, 14.0), 1300.0, 0)?;
    let mid = view.frame(1400.0);
    assert!(mid.mixer_alpha > 0.0 && mid.timer_alpha > 0.0);
    assert_eq!(mid.content_alpha, 0.0);
    assert_eq!(view.frame(2000.0).timer_alpha, 1.0);
    Ok(())
}

#[test]
fn click_targets_follow_the_open_panel_and_completion() -> super::super::Result<()> {
    for island in [false, true] {
        let mut view = MainView::new(Layout {
            island,
            widget: true,
        })?;
        view.press((55.0, 10.0), 0.0, 0)?;
        view.press((411.0, 90.0), 600.0, 6_000_000)?;
        assert_eq!(view.target(), NotchView::Timer);
        view.press((327.0, 265.0), 1200.0, 12_000_000)?;
        for ch in "5s\r".chars() {
            view.timer.character(ch, 12_000_000);
        }
        view.press((104.0, 265.0), 1300.0, 13_000_000)?;
        view.timer
            .pointer_up(Some(Control::Play), (1300.0, 13_000_000), false)?;
        view.press((25.0, 15.0), 1400.0, 14_000_000)?;
        assert_eq!(view.target(), NotchView::Media);
        assert!(view.advance(6300.0, 63_000_000)?);
        let pill = view.frame(7400.0);
        assert!(pill.completion_ms.is_some());
        assert_eq!(pill.idle_alpha, 0.0);
        let restart = (pill.width - 48.0, pill.height / 2.0);
        let dismiss = (pill.width - 22.0, pill.height / 2.0);
        view.press(restart, 7400.0, 74_000_000)?;
        assert!(!view.timer.state().is_running);
        view.release_completion(Some(dismiss), (7420.0, 74_200_000))?;
        assert!(view.completing());
        assert!(!view.timer.state().is_running);
        view.press(restart, 7440.0, 74_400_000)?;
        view.release_completion(Some(restart), (7460.0, 74_600_000))?;
        assert!(view.timer.state().is_running);
        let overlap = view.frame(7560.0);
        assert!(overlap.completion_ms.is_some() && overlap.timer_alpha > 0.0);
        assert_eq!(view.frame(8000.0).timer_alpha, 1.0);
        assert!(!view.completing());
        assert!(view.advance(12460.0, 124_600_000)?);
        view.press(dismiss, 13100.0, 131_000_000)?;
        view.release_completion(Some(dismiss), (13120.0, 131_200_000))?;
        assert!(view.frame(13200.0).completion_ms.is_some());
        let restoring = view.frame(13350.0);
        assert!(restoring.completion_ms.is_none());
        assert!(restoring.completion_restore.is_some());
        assert!(view.needs_timer());
        assert!(view.frame(13650.0).completion_restore.is_none());
        assert!(!view.needs_timer());
    }
    Ok(())
}

#[test]
fn reduced_completion_is_immediate_and_ignores_background_expansion() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.set_reduced(true);
    view.timer.press(Control::Play, 0)?;
    let end = view.timer.state().duration_ticks;
    assert!(view.advance(50_000.0, end)?);
    let pill = view.frame(50_000.0);
    assert!(pill.completion_ms.is_some());
    view.toggle(50_100.0);
    assert_eq!(view.target(), NotchView::Compact);
    assert!(!view.needs_timer());
    let dismiss = (pill.width - 22.0, pill.height / 2.0);
    view.press(dismiss, 50_200.0, end)?;
    view.release_completion(Some(dismiss), (50_250.0, end))?;
    assert!(!view.completing());
    assert_eq!(view.timer.state().remaining_ticks, end);
    Ok(())
}

#[test]
fn reducing_motion_while_waiting_for_completion_keeps_the_pill_clickable() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.timer.press(Control::Play, 0)?;
    let end = view.timer.state().duration_ticks;
    assert!(view.advance(1000.0, end)?);
    assert!(!view.completion_ready(1010.0));
    view.set_reduced(true);
    let frame = view.frame(1020.0);
    let point = (frame.width - 22.0, frame.height / 2.0);
    assert_eq!(view.completion_hit(point, 1020.0), Some(1));
    view.press(point, 1030.0, end)?;
    view.set_reduced(true);
    view.release_completion(Some(point), (1040.0, end))?;
    assert!(!view.completing());
    Ok(())
}

#[test]
fn explicit_keyboard_expansion_dismisses_the_completion_pill() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.timer.press(Control::Play, 0)?;
    let end = view.timer.state().duration_ticks;
    assert!(view.advance(1000.0, end)?);
    view.frame(1600.0);
    assert!(view.completion_ready(1600.0));
    view.expand(1650.0);
    assert!(!view.completing());
    assert_eq!(view.target(), NotchView::Media);
    assert!(view.frame(2000.0).completion_ms.is_none());
    Ok(())
}

#[test]
fn reversing_captures_the_in_flight_geometry() -> Result<(), VnCoreError> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: false,
    })?;
    for time in [0.0, 75.0, 137.0] {
        let before = view.frame(time);
        view.toggle(time);
        let after = view.frame(time);
        assert_eq!(before.width, after.width);
        assert_eq!(before.height, after.height);
        assert_eq!(before.radius, after.radius);
        assert_eq!(before.content_alpha, after.content_alpha);
    }
    assert_eq!(view.frame(800.0).width, 328.0);
    Ok(())
}

#[test]
fn glass_follows_the_shell_and_settles_before_the_gear_finishes() -> crate::Result<()> {
    let mut view = MainView::new(crate::Layout {
        island: true,
        widget: false,
    })?;
    "liquidglass".clone_into(&mut view.settings.notch_style);
    assert!(!view.frame(0.0).morphing);
    view.navigate(NotchView::Media, 100.0);
    assert!(view.frame(100.0).morphing);
    assert!(view.frame(599.0).morphing);
    assert!(!view.frame(600.0).morphing);
    assert!(view.running());
    view.navigate(NotchView::Compact, 1000.0);
    assert!(view.frame(1000.0).morphing);
    assert!(!view.frame(1500.0).morphing);
    Ok(())
}

#[test]
fn liquid_bounds_stagger_edges_and_round_equal_radius_page_switches() {
    let start = (480.0, 147.0, 24.0);
    let end = (600.0, 376.0, 24.0);
    assert_eq!(super::liquid_bounds(start, end, 0.0), start);
    assert_eq!(super::liquid_bounds(start, end, 1.0), end);
    let (w, h, r) = super::liquid_bounds(start, end, 0.5);
    assert!(w > 540.0 && w < end.0);
    assert!(h > start.1 && h < 261.5);
    assert!(r > start.2 && r <= 0.5 * w.min(h));
    assert_eq!(super::liquid_bounds(start, start, 0.5), start);
}

#[test]
fn child_bounds_follow_the_morph_of_their_parent() {
    let button = super::ButtonTransform {
        scale: 0.9,
        offset: (3.0, -2.0),
    };
    let parent = [10.0, 20.0, 80.0, 40.0];
    let [x, y, w, h] = button.rect(parent);
    let child = [50.0, 20.0, 40.0, 20.0];
    let projected = button.child_rect(parent, child);
    let expected = [x + w * 0.5, y, w * 0.5, h * 0.5];
    for (actual, wanted) in projected.into_iter().zip(expected) {
        assert!((actual - wanted).abs() < 1e-9);
    }
    assert_eq!(
        super::ButtonTransform::default().child_rect(parent, child),
        child
    );
}

#[test]
fn moving_switch_thumb_stretches_between_exact_endpoints() {
    let rect = [12.0, 2.0, 18.0, 18.0];
    assert_eq!(super::liquid_thumb(rect, 0.0), rect);
    assert_eq!(super::liquid_thumb(rect, 1.0), rect);
    let [x, y, w, h] = super::liquid_thumb(rect, 0.5);
    assert!(w > rect[2] && h < rect[3]);
    assert!((x + w * 0.5 - 21.0).abs() < 1e-9);
    assert!((y + h * 0.5 - 11.0).abs() < 1e-9);
}

#[test]
fn button_edges_squash_towards_the_drag_and_settle_at_the_original_bounds() {
    let rect = [10.0, 20.0, 80.0, 32.0];
    let mut button = super::ButtonSpring::default();
    button.set(true, true, (0.0, false));
    let down = button.transform(80.0, 0.9);
    let [x, y, w, h] = down.rect(rect);
    assert!(w / rect[2] > h / rect[3]);
    assert!((x + w * 0.5 - 50.0).abs() < 1e-9);
    assert!((y + h * 0.5 - 36.0).abs() < 1e-9);
    assert!(down.radius(8.0) > 8.0 * down.scale);
    button.drag((0.0, 0.0));
    button.drag((100.0, 0.0));
    let pulled = button.transform(90.0, 0.9);
    assert!(pulled.rect(rect)[2] > w);
    button.set(false, false, (90.0, false));
    assert_eq!(button.transform(90.0, 0.9).rect(rect), pulled.rect(rect));
    assert_eq!(button.transform(400.0, 0.9).rect(rect), rect);
    button.set(true, true, (410.0, true));
    assert_eq!(button.transform(410.0, 0.9).rect(rect), rect);
}

#[test]
fn press_matches_the_interactive_spring_at_a_quarter_cycle() {
    let mut press = PressBounce::default();
    press.hold(0.0, 0.85, false);
    let ratio = 0.86_f64;
    let damped = (1.0 - ratio * ratio).sqrt();
    let quarter_ms = 150.0 / (4.0 * damped);
    let expected = 1.0 - ratio / damped * (-std::f64::consts::FRAC_PI_2 * ratio / damped).exp();
    assert!((press.weight(quarter_ms) - expected).abs() < 1e-9);
    assert!(press.animating(quarter_ms));
    assert!(!press.animating(250.0));
    assert_eq!(press.weight(250.0), 1.0);
}

#[test]
fn button_reversals_preserve_position_and_velocity() {
    let mut hover = ValueTween::default();
    hover.set_button(1.0, 0.0, 170.0);
    let step = 0.001;
    let position = hover.value(35.0);
    let velocity = (position - hover.value(35.0 - step)) / step;
    hover.set_button(0.0, 35.0, 170.0);
    assert_eq!(hover.value(35.0), position);
    assert!(((hover.value(35.0 + step) - position) / step - velocity).abs() < 1e-5);
    assert_eq!(hover.value(205.0), 0.0);
    hover.set_button(1.0, 210.0, 170.0);
    assert!(hover.set_button(1.0, 230.0, 0.0));
    assert_eq!(hover.value(230.0), 1.0);
    assert!(!hover.animating(230.0));

    let mut press = PressBounce::default();
    press.hold(0.0, 0.9, false);
    let position = press.weight(80.0);
    let velocity = (position - press.weight(80.0 - step)) / step;
    press.release(80.0);
    assert_eq!(press.weight(80.0), position);
    assert!(((press.weight(80.0 + step) - position) / step - velocity).abs() < 1e-5);
    let position = press.weight(120.0);
    let velocity = (position - press.weight(120.0 - step)) / step;
    press.hold(120.0, 0.9, false);
    assert_eq!(press.weight(120.0), position);
    assert!(((press.weight(120.0 + step) - position) / step - velocity).abs() < 1e-5);
}

#[test]
fn press_bounce_squishes_rebounds_and_settles_to_idle() {
    let mut bounce = PressBounce::default();
    assert!(!bounce.animating(0.0));
    assert!((bounce.scale(0.0, 1.0) - 1.0).abs() < 1e-9);
    bounce.trigger(100.0, 0.82, false);
    assert!(bounce.animating(100.0));
    assert!((0.82..0.85).contains(&bounce.scale(180.0, 1.0)));
    assert!(bounce.scale(260.0, 1.0) > 1.0);
    assert!(!bounce.animating(430.0));
    assert!((bounce.scale(430.0, 1.0) - 1.0).abs() < 1e-9);
    bounce.trigger(500.0, 0.82, true);
    assert!(!bounce.animating(500.0));
    bounce.trigger(600.0, 0.85, false);
    assert!((0.85..0.89).contains(&bounce.scale(680.0, 1.12)));
    assert!((bounce.scale(930.0, 1.12) - 1.12).abs() < 1e-9);
}

#[test]
fn button_hover_and_fast_tap_retarget_without_jumps_or_idle_frames() {
    let mut button = super::ButtonSpring::default();
    button.set(true, false, (0.0, false));
    assert!(button.scale(55.0, 0.9) > 1.05);
    let mid = button.scale(75.0, 0.9);
    button.set(true, true, (75.0, false));
    assert_eq!(button.scale(75.0, 0.9), mid);
    button.set(true, false, (76.0, false));
    assert!(button.scale(140.0, 0.9) < 0.94);
    assert!(button.scale(245.0, 0.9) > 1.05);
    assert!(!button.animating(400.0));
    assert!((button.scale(400.0, 0.9) - 1.05).abs() < 1e-9);
    button.set(true, true, (401.0, false));
    button.set(true, true, (420.0, true));
    assert_eq!(button.scale(420.0, 0.9), 1.0);
    assert!(!button.animating(420.0));
}

#[test]
fn captured_buttons_settle_independently_and_clear_on_reduced_motion() {
    let mut buttons = super::ButtonSprings::default();
    buttons.sync(Some(&1), Some(&1), false);
    buttons.drag((0.0, 0.0));
    buttons.drag((9.0, 3.0));
    buttons.advance(0.1, false);
    buttons.sync(Some(&2), None, false);
    buttons.advance(0.10, false);
    assert!(buttons.transform(&1, 0.9).offset.0 < 0.0);
    assert_eq!(buttons.transform(&2, 0.9).offset, (0.0, 0.0));
    assert!(buttons.transform(&2, 0.9).scale > 1.0);
    buttons.advance(0.2, false);
    assert!(!buttons.moving());
    assert_eq!(buttons.transform(&1, 0.9), Default::default());
    buttons.sync(Some(&2), Some(&2), true);
    assert_eq!(buttons.transform(&2, 0.9), Default::default());
}

#[test]
fn held_button_resists_drag_and_springs_back_on_release() {
    let mut bounce = PressBounce::default();
    bounce.hold(10.0, 0.85, false);
    bounce.drag((20.0, 40.0));
    bounce.drag((30.0, 30.0));
    let near = bounce.offset(100.0);
    assert!(near.0 > 0.0 && near.1 < 0.0);
    bounce.drag((1020.0, -960.0));
    let far = bounce.offset(500.0);
    assert!(near.0 < far.0 && far.0.hypot(far.1) < 4.0);
    assert_eq!(bounce.scale(500.0, 1.0), 0.85);
    assert!(!bounce.animating(500.0));
    bounce.release(500.0);
    assert_eq!(bounce.offset(500.0), far);
    assert!(bounce.offset(600.0).0 < 0.0);
    assert_eq!(bounce.offset(800.0), (0.0, 0.0));
    assert!(!bounce.animating(800.0));
}

#[test]
fn hover_fade_and_value_tween_retarget_smoothly_and_settle() {
    let mut hover = HoverFade::default();
    assert!(hover.set(true, (0.0, false)));
    let mid = hover.value(75.0);
    assert!(mid > 0.5 && mid < 1.0);
    assert!(hover.set(false, (75.0, false)));
    assert!((hover.value(75.0) - mid).abs() < 1e-9);
    assert!(!hover.animating(275.0));
    assert!(hover.value(275.0).abs() < 1e-9);
    let mut tween = ValueTween::snap(10.0, Curve::Snappy);
    assert!(tween.set(90.0, 100.0, 300.0));
    assert!(tween.animating(200.0));
    let halfway = tween.value(200.0);
    assert!(halfway > 50.0 && halfway < 90.0);
    assert!(!tween.animating(400.0));
    assert!((tween.value(400.0) - 90.0).abs() < 1e-9);
}

#[test]
fn continuous_wheel_input_can_switch_again_when_the_page_settles() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.toggle(0.0);
    assert!(!view.switching_page());
    view.frame(700.0);
    assert!(view.wheel(-120, 700.0));
    assert!(view.switching_page());
    assert_eq!(view.target(), NotchView::Secondary);
    for now in [800.0, 900.0, 1000.0, 1100.0] {
        view.frame(now);
        assert!(!view.wheel(-120, now));
    }
    view.frame(1210.0);
    assert!(!view.switching_page());
    assert!(view.wheel(-120, 1210.0));
    assert_eq!(view.target(), NotchView::Timer);
    Ok(())
}

#[test]
fn nav_tab_clicks_handle_island_offset_and_switch_mid_page_transition() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    assert!(!view.can_click_nav());
    view.toggle(0.0);
    assert!(!view.can_click_nav());
    let open = view.frame(600.0);
    assert_eq!(open.nav_y, 5.0);
    assert!(view.can_click_nav());
    view.press((77.0, 31.0), 600.0, 0)?;
    assert_eq!(view.target(), NotchView::Timer);
    assert!(view.running());
    assert!(view.can_click_nav());
    view.press((103.0, 31.0), 720.0, 0)?;
    assert_eq!(view.target(), NotchView::AudioMixer);
    let settled = view.frame(1220.0);
    assert_eq!(settled.page, NotchView::AudioMixer);
    assert_eq!(settled.mixer_alpha, 1.0);
    assert_eq!(settled.timer_alpha, 0.0);
    view.toggle(1300.0);
    assert!(!view.can_click_nav());
    Ok(())
}

#[test]
fn hiding_active_tab_returns_gracefully_to_media() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.navigate(NotchView::Camera, 0.0);
    view.frame(600.0);
    assert_eq!(view.target(), NotchView::Camera);
    let mut data = view.settings.clone_clean();
    data.hide_camera = true;
    view.load_settings(&data);
    assert!(view.needs_timer());
    view.frame(650.0);
    assert_eq!(view.target(), NotchView::Media);
    assert_eq!(view.frame(1250.0).page, NotchView::Media);
    Ok(())
}

#[test]
fn ai_usage_height_animates_smoothly_when_settled_on_usage_view() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.navigate(NotchView::AiUsage, 0.0);
    assert_eq!(view.frame(700.0).height, 151.0);
    assert!(!view.needs_timer());
    view.island = true;
    assert_eq!(view.frame(760.0).height, 151.0);
    assert!(view.needs_timer());
    let mid = view.frame(820.0);
    assert!(mid.height > 151.0 && mid.height < 154.0);
    assert_eq!(view.frame(1000.0).height, 154.0);
    assert!(!view.needs_timer());
    Ok(())
}

#[test]
fn live_lyrics_crossfade_tweens_250ms_and_snaps_when_reduced() -> crate::Result<()> {
    let mut live = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    "calendar".clone_into(&mut live.settings.expanded_widget);
    live.toggle(0.0);
    assert_eq!(live.frame(800.0).lyrics_blend, 0.0);
    live.playback.lyrics.set_active_for_test(true);
    assert_eq!(live.frame(900.0).lyrics_blend, 0.0);
    assert!(live.needs_timer());
    let mid = live.frame(1000.0).lyrics_blend;
    assert!(mid > 0.1 && mid < 0.99);
    assert_eq!(live.frame(1150.0).lyrics_blend, 1.0);
    live.playback.lyrics.set_active_for_test(false);
    assert_eq!(live.frame(1200.0).lyrics_blend, 1.0);
    let back = live.frame(1300.0).lyrics_blend;
    assert!(back > 0.01 && back < 0.99);
    assert_eq!(live.frame(1450.0).lyrics_blend, 0.0);
    live.set_reduced(true);
    live.playback.lyrics.set_active_for_test(true);
    assert_eq!(live.frame(1500.0).lyrics_blend, 1.0);
    Ok(())
}

#[test]
fn compact_hover_stretches_and_glows_only_in_idle_compact() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    let base_w = view.frame(0.0).width;
    view.set_compact_hover(true, 100.0);
    let mid = view.frame(200.0);
    assert!(mid.compact_hover_dx > 0.0 && mid.compact_hover_dx < 0.09);
    assert!(mid.width > base_w && mid.width < base_w * 1.09);
    assert!(mid.glow > 0.1 && mid.glow <= 0.35);
    let peak = view.frame(600.0);
    assert!((peak.compact_hover_dx - 0.08).abs() < 1e-4);
    assert!((peak.width - base_w * 1.08).abs() < 1e-2);
    assert!((peak.glow - 0.35).abs() < 1e-4);
    view.set_compact_hover(false, 700.0);
    let settled = view.frame(1100.0);
    assert!(settled.compact_hover_dx.abs() < 1e-6);
    assert!((settled.width - base_w).abs() < 1e-6);
    assert!(settled.glow.abs() < 1e-6);
    view.set_reduced(true);
    view.set_compact_hover(true, 1200.0);
    let reduced = view.frame(1200.0);
    assert!(reduced.compact_hover_dx.abs() < 1e-6);
    assert!((reduced.width - base_w).abs() < 1e-6);
    assert!((reduced.glow - 0.35).abs() < 1e-6);
    Ok(())
}

#[test]
fn reduce_motion_snaps_transitions_and_nav_order_sets_slide_direction() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let mut data = view.settings.clone_clean();
    data.nav_tab_order = "AudioMixer,Media,Secondary,Timer,Camera,AiUsage".into();
    view.load_settings(&data);
    view.navigate(NotchView::Media, 0.0);
    let _ = view.frame(600.0);
    view.navigate(NotchView::AudioMixer, 700.0);
    let mid = view.frame(800.0);
    assert!(mid.mixer_x < 0.0 && mid.media_x > 0.0);
    view.set_reduced(true);
    view.navigate(NotchView::Compact, 900.0);
    let snapped = view.frame(900.0);
    assert_eq!(snapped.page, NotchView::Compact);
    assert!(!view.running());
    Ok(())
}

#[test]
fn flying_cover_island_morph_and_aux_collapse_follow_wpf_gates() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.begin_island_morph(true, 0.0);
    let morph = view.frame(100.0);
    assert!(morph.island_morph.is_some_and(|t| t > 0.0 && t < 1.0));
    assert!(view.frame(460.0).island_morph.is_none());
    let cover = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 40, 40, 255]));
    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
        track: "Track".into(),
        is_playing: true,
        ..Default::default()
    });
    view.music.update(&view.playback.snapshot, 500.0);
    view.playback.artwork.load_with_backdrop(cover, 500.0)?;
    let _ = view.frame(900.0);
    view.navigate(NotchView::Media, 1000.0);
    assert!(view.frame(1100.0).flying_cover.is_some());
    assert!(view.frame(1600.0).flying_cover.is_none());
    view.navigate(NotchView::Timer, 1700.0);
    let _ = view.frame(2300.0);
    view.navigate(NotchView::Compact, 2400.0);
    let aux = view.frame(2500.0);
    assert!(aux.aux_collapse_delta < 0.0 && aux.aux_collapse_y < 0.0);
    Ok(())
}

#[test]
fn usage_time_continues_past_620ms_shell_completion_and_settles_with_intensity() -> crate::Result<()>
{
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.settings.ai_usage_motion_intensity = 100;
    view.navigate(NotchView::AiUsage, 1000.0);
    assert!(view.running());
    assert!((view.frame(1500.0).usage_time - 500.0).abs() < 1e-9);
    let at_shell_end = view.frame(1620.0);
    assert!(!view.running() && (at_shell_end.usage_time - 620.0).abs() < 1e-9);
    assert!((view.frame(1750.0).usage_time - 750.0).abs() < 1e-9);
    assert!((view.frame(1910.0).usage_time - 910.0).abs() < 1e-9);
    assert!((view.frame(2500.0).usage_time - 1500.0).abs() < 1e-9);

    view.navigate(NotchView::Media, 3000.0);
    let _ = view.frame(3600.0);
    view.settings.ai_usage_motion_intensity = 50;
    view.navigate(NotchView::AiUsage, 4000.0);
    assert!((view.frame(4620.0).usage_time - 620.0).abs() < 1e-9);
    assert!(!view.running() && (view.frame(4751.0).usage_time - 751.0).abs() < 1e-9);

    view.settings.ai_usage_motion_intensity = 0;
    assert!(view.frame(4100.0).usage_time >= 10_000.0);

    view.settings.ai_usage_motion_intensity = 100;
    view.set_reduced(true);
    view.navigate(NotchView::Media, 4900.0);
    view.navigate(NotchView::AiUsage, 5000.0);
    let reduced = view.frame(5000.0);
    assert!(!view.running() && reduced.usage_time >= 10_000.0);
    Ok(())
}

#[test]
fn return_bounce_and_mid_bounce_expand_settle_smoothly() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let base = view.frame(0.0);
    view.play_return_bounce(100.0);
    assert!(view.needs_timer());
    let peak = view.frame(220.0);
    assert!((peak.shell_bounce_delta - 0.12).abs() < 1e-5);
    assert!((peak.width - base.width * 1.12).abs() < 1e-2);
    view.navigate(NotchView::Media, 220.0);
    let settling = view.frame(320.0);
    assert!(settling.shell_bounce_delta > 0.0 && settling.shell_bounce_delta < 0.12);
    assert!(view.frame(420.0).shell_bounce_delta.abs() < 1e-6);
    view.set_reduced(true);
    view.play_return_bounce(500.0);
    assert!(view.frame(560.0).shell_bounce_delta.abs() < 1e-6);
    Ok(())
}

#[test]
fn compact_resize_pulse_and_expanded_media_width_tween_on_live_settings() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let before = view.frame(100.0);
    let mut data = view.settings.clone_clean();
    data.width = 280;
    view.load_settings(&data);
    assert!(view.needs_timer());
    let mid = view.frame(180.0);
    assert!(mid.width > before.width && (mid.shell_bounce_delta - 0.04).abs() < 1e-5);
    assert!(view.frame(400.0).shell_bounce_delta.abs() < 1e-6);
    let done = view.frame(600.0);
    assert!((done.width - 280.0).abs() < 1e-4 && done.shell_bounce_delta.abs() < 1e-6);
    view.navigate(NotchView::Media, 700.0);
    let _ = view.frame(1400.0);
    data.expanded_widget = "none".into();
    view.load_settings(&data);
    assert!(view.needs_timer());
    let shrinking = view.frame(1550.0);
    assert!(shrinking.width > 328.0 && shrinking.width < 480.0);
    assert!((view.frame(1850.0).width - 328.0).abs() < 1e-4);
    Ok(())
}

#[test]
fn island_morph_interpolates_bounds_and_media_collapse_staggers_four_waves() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let notch = view.frame(0.0);
    let mut data = view.settings.clone_clean();
    data.enable_dynamic_island_mode = true;
    data.dynamic_island_width = 300;
    data.dynamic_island_height = 40;
    view.load_settings(&data);
    view.begin_island_morph(false, 100.0);
    let morph = view.frame(200.0);
    assert!(morph.width > notch.width && morph.width < 300.0);
    assert!(morph.height > notch.height && morph.height < 40.0);
    let _ = view.frame(600.0);
    view.navigate(NotchView::Media, 700.0);
    let _ = view.frame(1400.0);
    view.navigate(NotchView::Compact, 1500.0);
    let c100 = view.frame(1600.0);
    let (tr, pr, bg) = c100.collapse_waves.unwrap();
    assert!(tr < pr && pr < c100.widget_alpha);
    assert!(bg > 0.0 && bg < 1.0);
    let c180 = view.frame(1680.0);
    let (tr2, pr2, bg2) = c180.collapse_waves.unwrap();
    assert!(tr2.abs() < 1e-6 && bg2.abs() < 1e-6 && pr2 > 0.0 && c180.widget_alpha > 0.0);
    Ok(())
}

#[test]
fn update_chrome_delays_reveal_30ms_and_starts_deferred_badge_on_expand() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let mut badge = crate::control_center::UpdateBadge::new(&view.settings);
    badge.start_or_defer(100.0, false);
    view.update = Some(badge);
    let _ = view.frame(200.0);
    assert_eq!(view.update.as_ref().unwrap().started, None);
    view.navigate(NotchView::Media, 300.0);
    let early = view.frame(320.0);
    assert!(early.update_alpha.abs() < 1e-6);
    assert_eq!(view.update.as_ref().unwrap().started, Some(320.0));
    let revealed = view.frame(360.0);
    assert!(revealed.update_alpha > 0.0 && revealed.update.unwrap().alpha > 0.0);
    Ok(())
}

fn island_media_view(cover: image::RgbaImage) -> crate::Result<MainView> {
    let mut view = MainView::new(Layout {
        island: true,
        widget: true,
    })?;
    let song = vnotch_rust::sys::m10::MediaSnapshot {
        session_key: "s1".into(),
        source_app_id: "player".into(),
        track: "Track A".into(),
        has_thumbnail: true,
        is_playing: true,
        ..Default::default()
    };
    view.playback.update(song.clone());
    view.music.update(&song, 0.0);
    view.playback.artwork.load_with_backdrop(cover, 0.0)?;
    Ok(view)
}

#[test]
fn flying_cover_expand_tracks_live_width_and_fades_compact_music() -> crate::Result<()> {
    let cover_a = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 40, 40, 255]));
    let mut view = island_media_view(cover_a)?;
    let compact_h = view.frame(500.0).height;
    view.music.set_thumbnail_hovered(true, 500.0);
    let _ = view.frame(1100.0);
    view.navigate(NotchView::Media, 1200.0);
    let exp0 = view.frame(1200.0);
    let fly_e0 = exp0.flying_cover.unwrap();
    assert!((fly_e0.center.1 - compact_h * 0.5).abs() < 1e-6);
    assert!((fly_e0.shadow_opacity - 0.5).abs() < 1e-6 && (fly_e0.pin_size - 12.0).abs() < 1e-6);
    assert!(exp0.music.unwrap().hide_cover);
    let exp_mid = view.frame(1300.0);
    let cover_mid = exp_mid.flying_cover.unwrap();
    let left_gap = cover_mid.center.0 - cover_mid.size * 0.5 + exp_mid.width * 0.5;
    assert!((left_gap - 12.0).abs() < 1e-5);
    assert!(cover_mid.shadow_opacity > 0.0 && cover_mid.shadow_opacity < 0.5);
    assert!(cover_mid.pin_size > 12.0 && cover_mid.pin_size < 18.0);
    assert_eq!(fly_e0.radius, 6.0);
    assert!(cover_mid.radius > 6.0 && cover_mid.radius < 14.0);
    assert!(view.frame(1400.0).music.is_none());
    Ok(())
}

#[test]
fn flying_cover_collapse_tracks_live_width_fades_viz_and_defers_artwork() -> crate::Result<()> {
    let cover_a = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 40, 40, 255]));
    let cover_b = image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 120, 220, 255]));
    let mut view = island_media_view(cover_a.clone())?;
    let compact_h = view.frame(500.0).height;
    view.navigate(NotchView::Media, 1200.0);
    let _ = view.frame(1800.0);
    view.navigate(NotchView::Compact, 2000.0);
    let col0 = view.frame(2000.0);
    let fly_c0 = col0.flying_cover.unwrap();
    assert!((fly_c0.center.0 - (-col0.width * 0.5 + 63.0)).abs() < 1e-5);
    assert!((fly_c0.center.1 - 90.5).abs() < 1e-5 && fly_c0.shadow_opacity.abs() < 1e-6);
    assert!((fly_c0.pin_size - 18.0).abs() < 1e-6 && col0.music.unwrap().hide_cover);
    view.playback
        .artwork
        .receive(0, Some(cover_b.clone()), 2150.0);
    assert_eq!(view.playback.artwork.current.as_ref(), Some(&cover_a));
    let col_early = view.frame(2100.0);
    let cover_early = col_early.flying_cover.unwrap();
    let col_gap = cover_early.center.0 - cover_early.size * 0.5 + col_early.width * 0.5;
    assert!((col_gap - 12.0).abs() < 1e-5);
    assert!(cover_early.center.1 < 77.0 && cover_early.center.1 > compact_h * 0.5);
    let col_mid = view.frame(2290.0);
    assert!(
        (col_mid.music.unwrap().alpha - 0.875).abs() < 1e-6 && col_mid.music.unwrap().hide_cover
    );
    let landed = view.frame(2500.0);
    assert!(landed.flying_cover.is_none() && !landed.music.unwrap().hide_cover);
    assert_eq!(view.playback.artwork.current.as_ref(), Some(&cover_b));
    assert_eq!(view.playback.artwork.previous.as_ref(), Some(&cover_a));
    Ok(())
}

#[test]
fn non_media_collapse_delays_thumb_reveal_160ms_and_timer_to_media_staggers_reveal()
-> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    let cover = image::RgbaImage::from_pixel(16, 16, image::Rgba([90, 180, 90, 255]));
    let song = vnotch_rust::sys::m10::MediaSnapshot {
        track: "Track".into(),
        has_thumbnail: true,
        is_playing: true,
        ..Default::default()
    };
    view.playback.update(song.clone());
    view.music.update(&song, 0.0);
    view.playback.artwork.load_with_backdrop(cover, 0.0)?;
    let _ = view.frame(500.0);
    view.navigate(NotchView::Timer, 600.0);
    let _ = view.frame(1300.0);
    view.navigate(NotchView::Media, 1400.0);
    let early = view.frame(1420.0);
    assert!(early.cover_alpha.abs() < 1e-6 && (early.cover_scale - 0.84).abs() < 1e-6);
    assert!(early.playback_alpha.abs() < 1e-6 && early.widget_alpha.abs() < 1e-6);
    let staggered = view.frame(1470.0);
    assert!(staggered.cover_alpha > 0.0 && staggered.playback_alpha > 0.0);
    assert!(staggered.widget_alpha.abs() < 1e-6);
    let settled = view.frame(1950.0);
    assert!((settled.cover_alpha - 1.0).abs() < 1e-6 && (settled.widget_alpha - 1.0).abs() < 1e-6);
    view.navigate(NotchView::Timer, 2000.0);
    let _ = view.frame(2600.0);
    view.navigate(NotchView::Compact, 2700.0);
    let pre = view.frame(2850.0);
    assert!(pre.flying_cover.is_none());
    assert!(pre.music.unwrap().cover_scale.abs() < 1e-6);
    let mid = view.frame(3000.0);
    assert!(mid.music.unwrap().cover_scale > 0.0 && mid.music.unwrap().cover_scale < 1.0);
    assert!(mid.music.unwrap().cover_alpha > 0.0 && mid.music.unwrap().cover_alpha < 1.0);
    let done = view.frame(3320.0);
    assert!((done.music.unwrap().cover_scale - 1.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn lyrics_toggle_width_tween_reexpand_reset_and_seeking_timer() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: false,
    })?;
    view.navigate(NotchView::Media, 0.0);
    let open = view.frame(600.0);
    assert!((open.width - 328.0).abs() < 1e-6);
    view.playback.lyrics.set_active_for_test(true);
    let start = view.frame(700.0);
    assert!((start.width - 328.0).abs() < 1e-6);
    assert!(view.needs_timer());
    let mid = view.frame(900.0);
    assert!(mid.width > 328.0 && mid.width < 480.0);
    assert!((view.frame(1100.0).width - 480.0).abs() < 1e-6);
    view.playback.lyrics.set_active_for_test(false);
    let _ = view.frame(1100.0);
    let back = view.frame(1300.0);
    assert!(back.width > 328.0 && back.width < 480.0);
    assert!((view.frame(1500.0).width - 328.0).abs() < 1e-6);
    view.playback.snapshot.is_playing = false;
    view.playback.seeking = true;
    assert!(view.needs_timer());
    view.playback.seeking = false;
    view.navigate(NotchView::Compact, 1600.0);
    let _ = view.frame(1750.0);
    view.navigate(NotchView::Media, 1750.0);
    let re = view.frame(1760.0);
    assert!(re.cover_alpha.abs() < 1e-6 && (re.cover_scale - 0.84).abs() < 1e-6);
    Ok(())
}

fn load_settled_lyrics(view: &mut MainView) -> crate::Result<()> {
    view.playback.lyrics.set_active_for_test(true);
    let lines = vnotch_core::lyrics::parse_lyrics(
        b"[00:00.00]Hello",
        false,
        vnotch_core::lyrics::LyricFormatKind::Lrc,
    )?;
    assert!(
        view.playback
            .lyrics
            .receive(vnotch_rust::sys::m10::MediaEvent::LyricsCompleted {
                job_id: 1,
                provider: "lrclib".into(),
                lyrics: Some(lines),
            })
    );
    Ok(())
}

#[test]
fn high_fps_timer_gates_lyrics_covered_clock_and_steady_digital_timer() -> crate::Result<()> {
    let mut view = MainView::new(Layout {
        island: false,
        widget: true,
    })?;
    view.settings.expanded_widget = "clock".into();
    view.playback.snapshot.track = "Song".into();
    view.navigate(NotchView::Media, 0.0);
    let _ = view.frame(800.0);
    assert!(view.needs_timer() && view.needs_high_fps_timer());
    load_settled_lyrics(&mut view)?;
    let _ = view.frame(900.0);
    let _ = view.frame(1500.0);
    assert!(!view.needs_timer() && !view.needs_high_fps_timer());
    view.settings.clock_page_style = "digital".into();
    view.navigate(NotchView::Timer, 1600.0);
    let _ = view.frame(2300.0);
    view.timer.press(Control::Play, 0)?;
    assert!(view.needs_timer() && !view.needs_high_fps_timer());
    view.settings.clock_page_style = "analog".into();
    assert!(view.needs_timer() && view.needs_high_fps_timer());
    Ok(())
}
