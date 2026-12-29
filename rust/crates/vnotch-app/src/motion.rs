//! Compact and empty-media transitions, sampled in DIPs on the presentation clock.

use vnotch_core::VnCoreError;
use vnotch_core::foundation::math::bezier_samples;
use vnotch_core::platform::{
    COMPACT_NO_WIDGET_EXPANDED_WIDTH, DEFAULT_EXPANDED_WIDTH, NotchTransitionCoordinator, NotchView,
};
use vnotch_core::settings::NotchSettings;

use super::Layout;
use super::media::Playback;
use super::mixer::Mixer;
use super::timer::{Control, Timer};
use super::timer_view::CompletionActions;
use super::tray::Tray;
use vnotch_rust::sys::m05::ai_usage::{AiUsageMonitorHost, AiUsageMonitorSettings};

const SHELL_DURATION: f64 = 500.0;

#[cfg(test)]
mod tests {
    use super::*;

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
    fn clipboard_shortcut_toggles_from_compact_and_switches_from_another_page() -> crate::Result<()>
    {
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
            assert_eq!(view.frame(600.0).width, open.width);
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
                        start.usage_x
                    ],
                    [0.0; 5]
                );
                assert_eq!(start.content_alpha, 0.0);
                match target {
                    NotchView::Camera => {
                        assert_eq!(start.camera_alpha, 0.0);
                        let reveal = view.frame(100.0);
                        assert!(reveal.camera_alpha > 0.0 && reveal.camera_scale_delta < 0.0);
                    }
                    NotchView::Secondary => assert_eq!(start.tray_alpha, 1.0),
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
    fn reversing_usage_transition_continues_from_rendered_position_and_scale() -> crate::Result<()>
    {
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
    fn reducing_motion_while_waiting_for_completion_keeps_the_pill_clickable() -> crate::Result<()>
    {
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
    fn press_bounce_squishes_rebounds_and_settles_to_idle() {
        let mut bounce = PressBounce::default();
        assert!(!bounce.animating(0.0));
        assert!((bounce.scale(0.0, 1.0) - 1.0).abs() < 1e-9);
        bounce.trigger(100.0, 0.82, false);
        assert!(bounce.animating(100.0));
        assert!((bounce.scale(180.0, 1.0) - 0.82).abs() < 1e-6);
        assert!(bounce.scale(345.0, 1.0) > 1.0);
        assert!(!bounce.animating(430.0));
        assert!((bounce.scale(430.0, 1.0) - 1.0).abs() < 1e-9);
        bounce.trigger(500.0, 0.82, true);
        assert!(!bounce.animating(500.0));
        bounce.trigger(600.0, 0.85, false);
        assert!((bounce.scale(680.0, 1.12) - 0.85).abs() < 1e-6);
        assert!((bounce.scale(930.0, 1.12) - 1.12).abs() < 1e-9);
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
    fn usage_time_continues_past_620ms_shell_completion_and_settles_with_intensity()
    -> crate::Result<()> {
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
    fn island_morph_interpolates_bounds_and_media_collapse_staggers_four_waves() -> crate::Result<()>
    {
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
        assert!(
            (fly_e0.shadow_opacity - 0.5).abs() < 1e-6 && (fly_e0.pin_size - 12.0).abs() < 1e-6
        );
        assert!(exp0.music.unwrap().hide_cover);
        let exp_mid = view.frame(1300.0);
        let cover_mid = exp_mid.flying_cover.unwrap();
        let left_gap = cover_mid.center.0 - cover_mid.size * 0.5 + exp_mid.width * 0.5;
        assert!((left_gap - 12.0).abs() < 1e-5);
        assert!(cover_mid.shadow_opacity > 0.0 && cover_mid.shadow_opacity < 0.5);
        assert!(cover_mid.pin_size > 12.0 && cover_mid.pin_size < 18.0);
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
            (col_mid.music.unwrap().alpha - 0.875).abs() < 1e-6
                && col_mid.music.unwrap().hide_cover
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
        // Timer -> Media runs PlayMediaContentReveal(30ms) instead of snapping 1.0.
        view.navigate(NotchView::Media, 1400.0);
        let early = view.frame(1420.0);
        assert!(early.cover_alpha.abs() < 1e-6 && (early.cover_scale - 0.84).abs() < 1e-6);
        assert!(early.playback_alpha.abs() < 1e-6 && early.widget_alpha.abs() < 1e-6);
        let staggered = view.frame(1470.0);
        assert!(staggered.cover_alpha > 0.0 && staggered.playback_alpha > 0.0);
        assert!(staggered.widget_alpha.abs() < 1e-6);
        let settled = view.frame(1950.0);
        assert!(
            (settled.cover_alpha - 1.0).abs() < 1e-6 && (settled.widget_alpha - 1.0).abs() < 1e-6
        );
        // Timer -> Compact runs 160ms-delayed PlayThumbnailRevealAnimation.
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
        // Lyrics toggle in no-widget mode triggers 400ms ExpOut6 width tween.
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
        // Seeking keeps Media timer alive even when paused.
        view.playback.snapshot.is_playing = false;
        view.playback.seeking = true;
        assert!(view.needs_timer());
        view.playback.seeking = false;
        // Mid-collapse re-expand without flying_cover resets thumbnail reveal from (0.0, 0.84).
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
}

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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CompactHover {
    active: bool,
    from_sx: f64,
    from_glow: f64,
    started: Option<f64>,
}

impl CompactHover {
    fn set(&mut self, active: bool, (now, reduced): (f64, bool)) -> bool {
        if self.active == active {
            return false;
        }
        let (sx, glow) = self.sample(now, reduced);
        self.active = active;
        self.from_sx = sx;
        self.from_glow = glow;
        self.started = (!reduced).then_some(now);
        true
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn sample(self, now: f64, reduced: bool) -> (f64, f64) {
        let target_sx = if !reduced && self.active { 1.08 } else { 1.0 };
        let target_glow = if self.active { 0.35 } else { 0.0 };
        let Some(start) = self.started.filter(|_| !reduced) else {
            return (target_sx, target_glow);
        };
        let dt = now - start;
        let sx_dur = if self.active { 500.0 } else { 350.0 };
        let sx_t = progress(dt, sx_dur);
        let sx_eased = if self.active {
            spring_scale_ease(sx_t)
        } else {
            1.0 - (1.0 - sx_t).powi(2)
        };
        let glow_t = progress(dt, 200.0);
        let glow_eased = 1.0 - (1.0 - glow_t).powi(2);
        (
            mix(self.from_sx, target_sx, sx_eased),
            mix(self.from_glow, target_glow, glow_eased),
        )
    }

    fn animating(self, now: f64, reduced: bool) -> bool {
        let dur = if self.active { 500.0 } else { 350.0 };
        !reduced && self.started.is_some_and(|start| now - start < dur)
    }
}

pub fn spring_scale_ease(t: f64) -> f64 {
    static SPRING: std::sync::OnceLock<Option<SoftSpring>> = std::sync::OnceLock::new();
    match SPRING.get_or_init(|| SoftSpring::new().ok()) {
        Some(spring) => spring.ease_out(t),
        None => exponential(t, 6.0),
    }
}

#[derive(Clone, Copy, Debug)]
struct FlyingMorph {
    opening: bool,
    started: f64,
    from_y: f64,
    to_y: f64,
    island: bool,
}

impl FlyingMorph {
    fn active_at(self, now: f64) -> bool {
        (0.0..500.0).contains(&(now - self.started))
    }

    fn endpoints(self) -> ((f64, f64), (f64, f64), (f64, f64)) {
        let inset = if self.island { 12.0 } else { 8.0 };
        let expanded_local = 12.0 - inset;
        if self.opening {
            ((0.0, expanded_local), (22.0, 102.0), (6.0, 14.0))
        } else {
            ((expanded_local, 0.0), (102.0, 22.0), (14.0, 6.0))
        }
    }

    fn sample(self, (now, frame_width): (f64, f64), spring: &SoftSpring) -> Option<FlyingCover> {
        let dt = now - self.started;
        if !(0.0..500.0).contains(&dt) {
            return None;
        }
        let t = progress(dt, 500.0);
        let eased = spring.ease_out(t);
        let r_eased = exponential(t, 6.0);
        let inset = if self.island { 12.0 } else { 8.0 };
        let ((lx0, lx1), (s0, s1), (r0, r1)) = self.endpoints();
        let size = (s0 + (s1 - s0) * eased).max(1.0);
        let local_x = lx0 + (lx1 - lx0) * eased;
        let cx = -frame_width * 0.5 + inset + local_x + size * 0.5;
        let cy = self.from_y + (self.to_y - self.from_y) * eased;
        let shadow_opacity = if self.opening {
            0.5 * (1.0 - r_eased)
        } else {
            0.5 * (1.0 - (1.0 - t).powi(2))
        };
        let pin_size = mix(12.0, 18.0, ((size - 22.0) / 80.0).clamp(0.0, 1.0));
        Some(FlyingCover {
            center: (cx, cy),
            size,
            radius: mix(r0, r1, r_eased),
            alpha: 1.0,
            shadow_opacity,
            pin_size,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct IslandMorph {
    started: f64,
    from: f64,
    to: f64,
    from_bounds: (f64, f64, f64),
    to_bounds: (f64, f64, f64),
}

impl IslandMorph {
    fn sample(self, now: f64) -> Option<(f64, (f64, f64, f64))> {
        let dt = now - self.started;
        if dt >= 450.0 {
            return None;
        }
        let ease = exponential(progress(dt, 450.0), 6.0);
        Some((
            mix(self.from, self.to, ease),
            (
                mix(self.from_bounds.0, self.to_bounds.0, ease),
                mix(self.from_bounds.1, self.to_bounds.1, ease),
                mix(self.from_bounds.2, self.to_bounds.2, ease),
            ),
        ))
    }
}

#[derive(Clone, Copy, Debug)]
enum BounceKind {
    Pulse { peak: f64, rise: f64, fall: f64 },
    Settle { from: f64 },
}

#[derive(Clone, Copy, Debug)]
struct ShellBounce {
    started: f64,
    kind: BounceKind,
}

impl ShellBounce {
    fn scale(self, now: f64, spring: &SoftSpring) -> Option<f64> {
        let dt = now - self.started;
        match self.kind {
            BounceKind::Pulse { peak, rise, fall } => {
                if dt >= rise + fall {
                    return None;
                }
                let s = if dt < rise {
                    let t = progress(dt, rise);
                    mix(1.0, peak, 1.0 - (1.0 - t).powi(2))
                } else {
                    mix(peak, 1.0, spring.ease_out(progress(dt - rise, fall)))
                };
                Some(s)
            }
            BounceKind::Settle { from } => {
                if dt >= 200.0 {
                    return None;
                }
                let t = progress(dt, 200.0);
                Some(mix(from, 1.0, 1.0 - (1.0 - t).powi(2)))
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct CompactResize {
    started: f64,
    from: (f64, f64, f64),
    to: (f64, f64, f64),
}

impl CompactResize {
    fn sample(self, now: f64) -> Option<(f64, f64, f64)> {
        let dt = now - self.started;
        if dt >= 200.0 {
            return None;
        }
        let t = exponential(progress(dt, 200.0), 6.0);
        Some((
            mix(self.from.0, self.to.0, t),
            mix(self.from.1, self.to.1, t),
            mix(self.from.2, self.to.2, t),
        ))
    }
}

#[derive(Clone, Copy, Debug)]
struct MediaWidthTween {
    started: f64,
    from: f64,
    to: f64,
}

impl MediaWidthTween {
    fn sample(self, now: f64) -> Option<f64> {
        let dt = now - self.started;
        if dt >= 400.0 {
            return None;
        }
        Some(mix(
            self.from,
            self.to,
            exponential(progress(dt, 400.0), 6.0),
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RestorePose {
    pub scale: f64,
    pub y: f64,
    pub alpha: f64,
}

#[derive(Clone, Copy, Debug)]
struct PipFade {
    active: bool,
    from: f64,
    started: Option<f64>,
}

impl Default for PipFade {
    fn default() -> Self {
        Self {
            active: false,
            from: 0.0,
            started: None,
        }
    }
}

impl PipFade {
    fn sync(&mut self, active: bool, (now, reduced): (f64, bool)) {
        if self.active == active {
            return;
        }
        self.from = self.value(now, reduced);
        self.active = active;
        self.started = (!reduced).then_some(now);
    }

    fn value(self, now: f64, reduced: bool) -> f64 {
        let to = f64::from(self.active);
        let Some(start) = self.started.filter(|_| !reduced) else {
            return to;
        };
        let dur = if self.active { 200.0 } else { 180.0 };
        let t = progress(now - start, dur);
        mix(self.from, to, 1.0 - (1.0 - t).powi(2))
    }

    fn animating(self, now: f64, reduced: bool) -> bool {
        let dur = if self.active { 200.0 } else { 180.0 };
        !reduced && self.started.is_some_and(|start| now - start < dur)
    }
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
    pub icons: [super::navigation::Icon; 6],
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

    fn compact(layout: Layout) -> Self {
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

struct PageMotion {
    target: NotchView,
    direction: f64,
    detail: bool,
    fade_in: f64,
    fade_out: f64,
    slide_in: f64,
    slide_out: f64,
}

impl PageMotion {
    fn pose(&self, page: NotchView, alpha: f64, x: f64) -> (f64, f64) {
        if page == self.target {
            // A reversing slide starts at the position currently on screen.
            let start = if alpha > 0.0 {
                x
            } else {
                self.direction * if self.detail { 28.0 } else { 22.0 }
            };
            (
                mix(alpha, 1.0, self.fade_in),
                mix(start, 0.0, self.slide_in),
            )
        } else if alpha > 0.0 && self.fade_out < 1.0 {
            let end = -self.direction * if self.detail { 18.0 } else { 14.0 };
            (mix(alpha, 0.0, self.fade_out), mix(x, end, self.slide_out))
        } else {
            (0.0, 0.0)
        }
    }

    fn scale_delta(&self, page: NotchView, alpha: f64, delta: f64) -> f64 {
        if page == self.target {
            let start = if self.detail && alpha == 0.0 {
                -0.03
            } else {
                delta
            };
            mix(start, 0.0, self.slide_in)
        } else if alpha > 0.0 && self.fade_out < 1.0 {
            mix(delta, if self.detail { -0.03 } else { 0.0 }, self.slide_out)
        } else {
            0.0
        }
    }
}

pub struct SoftSpring(Vec<f64>);

impl SoftSpring {
    pub fn new() -> Result<Self, VnCoreError> {
        Self::with_damping(0.82)
    }

    pub fn with_damping(damping: f64) -> Result<Self, VnCoreError> {
        let mut coefficients = vec![0.0; 256 * 4];
        vnotch_core::foundation::math::damped_spring_build_segments(damping, &mut coefficients)?;
        Ok(Self(coefficients))
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Clamped to the 256 core spring segments"
    )]
    pub fn ease_out(&self, fraction: f64) -> f64 {
        // DampedSpringEase applies EaseOut to the native EaseIn curve.
        let position = (1.0 - fraction.clamp(0.0, 1.0)) * 256.0;
        let index = (position as usize).min(255);
        let t = position - f64::from(index as u8);
        let c = &self.0[index * 4..];
        1.0 - (((c[3] * t + c[2]) * t + c[1]) * t + c[0])
    }
}

#[inline]
pub fn mix(from: f64, to: f64, progress: f64) -> f64 {
    if progress >= 1.0 {
        to
    } else {
        from + (to - from) * progress
    }
}

pub fn progress(elapsed: f64, duration: f64) -> f64 {
    (elapsed / duration).clamp(0.0, 1.0)
}

pub fn exponential(t: f64, exponent: f64) -> f64 {
    (-exponent * t).exp_m1() / (-exponent).exp_m1()
}

// Monotone cubic key splines used by AiUsageMotion and the return-to-media animation.
pub fn spline(t: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let cubic = |x: f64, p: f64, q: f64| {
        let r = 1.0 - x;
        3.0 * x * r * (p * r + q * x) + x * x * x
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..18 {
        let mid = f64::midpoint(hi, lo);
        if cubic(mid, a.0, b.0) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cubic(f64::midpoint(hi, lo), a.1, b.1)
}

pub fn back_out_amp(t: f64, amplitude: f64) -> f64 {
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let remaining = 1.0 - t;
    1.0 - remaining.powi(3) + amplitude * remaining * (std::f64::consts::PI * remaining).sin()
}

fn back_out(t: f64) -> f64 {
    back_out_amp(t, 0.22)
}

pub fn haptic_bounce(t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    1.0 - (-4.2 * t).exp() * (std::f64::consts::PI * 1.5 * t).cos()
}

pub fn quad_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - 2.0 * (1.0 - t).powi(2)
    }
}

pub fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| super::render::byte(mix(f64::from(a[i]), f64::from(b[i]), t)))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PressBounce {
    start: Option<f64>,
    min_scale: f64,
}

impl PressBounce {
    pub fn trigger(&mut self, now: f64, min_scale: f64, reduced: bool) {
        self.start = (!reduced).then_some(now);
        self.min_scale = min_scale.clamp(0.5, 1.0);
    }

    pub fn scale(self, now: f64, rest: f64) -> f64 {
        let Some(start) = self.start else {
            return rest;
        };
        let elapsed = now - start;
        if elapsed <= 0.0 || elapsed >= 330.0 {
            return rest;
        }
        let low = self.min_scale;
        if elapsed < 80.0 {
            let t = progress(elapsed, 80.0);
            mix(rest, low, t * t)
        } else {
            low + (rest - low) * haptic_bounce(progress(elapsed - 80.0, 250.0))
        }
    }

    pub fn animating(self, now: f64) -> bool {
        self.start.is_some_and(|start| now < start + 330.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HoverFade {
    start: f64,
    from: f64,
    duration: f64,
    active: bool,
}

impl HoverFade {
    pub fn set(&mut self, active: bool, (now, reduced): (f64, bool)) -> bool {
        let duration = if reduced {
            0.0
        } else if active {
            150.0
        } else {
            200.0
        };
        self.set_timed(active, now, duration)
    }

    pub fn set_timed(&mut self, active: bool, now: f64, duration: f64) -> bool {
        if self.active == active {
            return false;
        }
        self.from = self.value(now);
        self.active = active;
        self.start = now;
        self.duration = duration.max(0.0);
        true
    }

    pub fn value(self, now: f64) -> f64 {
        let to = f64::from(self.active);
        if self.duration <= 0.0 || now >= self.start + self.duration {
            return to;
        }
        let t = progress(now - self.start, self.duration);
        mix(self.from, to, 1.0 - (1.0 - t).powi(2))
    }

    pub fn animating(self, now: f64) -> bool {
        self.duration > 0.0 && now < self.start + self.duration
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Curve {
    #[default]
    CubicOut,
    ExpOut6,
    AppleOut,
    Snappy,
    QuadInOut,
}

impl Curve {
    pub fn sample(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::CubicOut => 1.0 - (1.0 - t).powi(3),
            Self::ExpOut6 => exponential(t, 6.0),
            Self::AppleOut => spline(t, (0.32, 0.72), (0.0, 1.0)),
            Self::Snappy => spline(t, (0.16, 1.0), (0.30, 1.0)),
            Self::QuadInOut => quad_in_out(t),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ValueTween {
    from: f64,
    to: f64,
    start: f64,
    duration: f64,
    curve: Curve,
}

impl ValueTween {
    pub fn snap(value: f64, curve: Curve) -> Self {
        Self {
            from: value,
            to: value,
            start: 0.0,
            duration: 0.0,
            curve,
        }
    }

    pub fn set(&mut self, target: f64, now: f64, duration: f64) -> bool {
        if (self.to - target).abs() <= f64::EPSILON {
            return false;
        }
        self.from = self.value(now);
        self.to = target;
        self.start = now;
        self.duration = duration.max(0.0);
        true
    }

    pub fn value(self, now: f64) -> f64 {
        if self.duration <= 0.0 || now >= self.start + self.duration {
            return self.to;
        }
        let t = progress(now - self.start, self.duration);
        mix(self.from, self.to, self.curve.sample(t))
    }

    pub fn animating(self, now: f64) -> bool {
        self.duration > 0.0 && now < self.start + self.duration
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Transition {
    Shell,
    Page,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum MotionMode {
    #[default]
    Full,
    Reduced,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ShimmerMode {
    #[default]
    Off,
    Live,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum UsageMode {
    #[default]
    LocalOnly,
    Online,
}

#[derive(Default)]
struct UsageHeight {
    tween: Option<ValueTween>,
    moving: bool,
}

#[derive(Default)]
struct LyricsBlend {
    tween: Option<ValueTween>,
    moving: bool,
}

pub struct MainView {
    pub update: Option<crate::control_center::UpdateBadge>,
    pub battery: crate::battery::Indicator,
    pub network_icon: Option<u32>,
    pub controls: crate::control_center::Controls,
    pub music: crate::compact_music::Music,
    pub volume: crate::volume::Volume,
    wheel_until: f64,
    pub preview_music: bool,
    pub device: Option<crate::device_notice::Notice>,
    pub privacy: crate::privacy::Indicator,
    pub notification: Option<crate::notification::Banner>,
    compact_restore: Option<f64>,
    pub island: bool,
    pub settings: NotchSettings,
    pub system: crate::system_monitor::Reading,
    pub calendar: crate::widgets::Calendar,
    pub widget_motion: crate::widgets::WidgetMotion,
    pub hovered: bool,
    compact_hover: CompactHover,
    shell_bounce: Option<ShellBounce>,
    compact_resize: Option<CompactResize>,
    media_width_tween: Option<MediaWidthTween>,
    prev_compact_bounds: (f64, f64, f64),
    last_now: Option<f64>,
    last_artwork_delivered: u64,
    flying_morph: Option<FlyingMorph>,
    island_morph: Option<IslandMorph>,
    completion_restore: Option<f64>,
    glass_shadow_start: Option<f64>,
    pip_fade: PipFade,
    shimmer: ShimmerMode,
    motion_mode: MotionMode,
    pub forecast: Option<vnotch_core::power::WeatherForecast>,
    pub usage: Option<std::sync::Arc<AiUsageMonitorHost>>,
    usage_mode: UsageMode,
    pub usage_motion: crate::usage_view::UsageMotion,
    usage_height: UsageHeight,
    lyrics_blend: LyricsBlend,
    tab_fallback: Option<NotchView>,
    previous_page: NotchView,
    pub navigation: super::navigation::Navigation,
    pub timer: Timer,
    pub playback: Playback,
    pub mixer: Mixer,
    pub tray: Tray,
    pub camera: super::camera::Camera,
    completion: Option<f64>,
    pub completion_actions: CompletionActions,
    coordinator: NotchTransitionCoordinator,
    transition_kind: Transition,
    compact: Frame,
    from: Frame,
    started: f64,
    x: Vec<f64>,
    y: Vec<f64>,
}

impl MainView {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep initial state for all main window surfaces together"
    )]
    pub fn new(layout: Layout) -> Result<Self, VnCoreError> {
        // Mirror the input points as in CubicBezierEase.FromEaseOutCurve.
        let mut x = vec![0.0; 2049];
        let mut y = vec![0.0; 2049];
        bezier_samples(1.0, 0.68, 2048, &mut x)?;
        bezier_samples(0.0, 0.28, 2048, &mut y)?;
        let compact = Frame::compact(layout);
        Ok(Self {
            island: layout.island,
            settings: NotchSettings::default(),
            previous_page: NotchView::Media,
            notification: None,
            compact_restore: None,
            device: None,
            privacy: crate::privacy::Indicator::new()?,
            music: crate::compact_music::Music::new()?,
            volume: crate::volume::Volume::default(),
            wheel_until: 0.0,
            preview_music: false,
            battery: crate::battery::Indicator::default(),
            network_icon: None,
            update: None,
            controls: crate::control_center::Controls::new()?,
            system: crate::system_monitor::Reading::default(),
            calendar: crate::widgets::Calendar::default(),
            widget_motion: crate::widgets::WidgetMotion::default(),
            hovered: false,
            compact_hover: CompactHover::default(),
            shell_bounce: None,
            compact_resize: None,
            media_width_tween: None,
            prev_compact_bounds: (compact.width, compact.height, compact.radius),
            last_now: None,
            last_artwork_delivered: 0,
            flying_morph: None,
            island_morph: None,
            completion_restore: None,
            glass_shadow_start: None,
            pip_fade: PipFade::default(),
            shimmer: ShimmerMode::Off,
            motion_mode: MotionMode::Full,
            forecast: None,
            usage: None,
            usage_mode: UsageMode::LocalOnly,
            usage_motion: crate::usage_view::UsageMotion::default(),
            usage_height: UsageHeight::default(),
            lyrics_blend: LyricsBlend::default(),
            tab_fallback: None,
            navigation: super::navigation::Navigation::new(&NotchSettings::default()),
            timer: Timer::default(),
            playback: Playback::default(),
            mixer: Mixer::default(),
            tray: Tray::default(),
            camera: super::camera::Camera::default(),
            completion: None,
            completion_actions: CompletionActions::default(),
            coordinator: NotchTransitionCoordinator::new(),
            transition_kind: Transition::Shell,
            compact,
            from: compact,
            started: 0.0,
            x,
            y,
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
        let prev_widget = self.effective_media_widget();
        let prev_bounds = self.live_compact_bounds();
        let prev_media_w = self.live_media_width(prev_widget);
        self.prev_compact_bounds = prev_bounds;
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
        self.sync_navigation_after_settings(settings);
        (self.compact.width, self.compact.height, self.compact.radius) =
            Frame::initial_bounds(self.island, settings);
        self.apply_live_settings_motion(
            (&old_settings, settings),
            (prev_island, prev_widget),
            (prev_bounds, prev_media_w),
        );
        if !self.running() && self.target() == NotchView::Compact {
            self.from = self.compact;
        } else {
            self.from.widget = self.effective_media_widget();
        }
    }

    fn effective_media_widget(&self) -> bool {
        self.compact.widget || self.playback.lyrics.display().active()
    }

    fn live_compact_bounds(&self) -> (f64, f64, f64) {
        let rest = (self.compact.width, self.compact.height, self.compact.radius);
        self.last_now
            .and_then(|t| self.compact_resize.and_then(|r| r.sample(t)))
            .unwrap_or(rest)
    }

    fn live_media_width(&self, prev_widget: bool) -> f64 {
        let rest = if prev_widget {
            DEFAULT_EXPANDED_WIDTH
        } else {
            COMPACT_NO_WIDGET_EXPANDED_WIDTH
        };
        self.last_now
            .and_then(|t| self.media_width_tween.and_then(|m| m.sample(t)))
            .unwrap_or(rest)
    }

    fn sync_navigation_after_settings(&mut self, settings: &NotchSettings) {
        self.navigation = super::navigation::Navigation::new(settings);
        self.navigation.reduced = self.reduced();
        let active = self.target();
        self.navigation
            .snap_active(if active == NotchView::Compact {
                NotchView::Media
            } else {
                active
            });
        self.tab_fallback = (active != NotchView::Compact
            && active != NotchView::Media
            && !self.navigation.contains(active))
        .then_some(NotchView::Media);
    }

    fn apply_live_settings_motion(
        &mut self,
        (old, next): (&NotchSettings, &NotchSettings),
        (prev_island, prev_widget): (bool, bool),
        (prev_bounds, prev_media_w): ((f64, f64, f64), f64),
    ) {
        let expanded = self.target() != NotchView::Compact && !self.running();
        if let Some(now) = self.last_now
            && expanded
            && next.control_center_order != old.control_center_order
        {
            let battery = self.battery.pose(old.show_battery_percentage, now);
            self.controls
                .retarget_order((old, next), (battery, self.update.is_some()), now);
        } else {
            self.controls.reset();
        }
        if let Some(now) = self.last_now
            && expanded
            && self.target() == NotchView::Media
            && next.expanded_widget.eq_ignore_ascii_case("aiusage")
        {
            self.usage_motion
                .sync_compact_settings((old, next), (now, self.reduced()));
        }
        self.sync_live_bounds_motion((prev_island, prev_widget), (prev_bounds, prev_media_w));
    }

    fn sync_live_bounds_motion(
        &mut self,
        (prev_island, prev_widget): (bool, bool),
        (prev_bounds, prev_media_w): ((f64, f64, f64), f64),
    ) {
        self.sync_compact_resize(prev_island, prev_bounds);
        self.sync_media_width_tween(prev_widget, prev_media_w);
    }

    fn sync_compact_resize(&mut self, prev_island: bool, prev_bounds: (f64, f64, f64)) {
        let next = (self.compact.width, self.compact.height, self.compact.radius);
        let island_changed = self.island != prev_island;
        let changed = (next.0 - prev_bounds.0).abs() > 0.5
            || (next.1 - prev_bounds.1).abs() > 0.5
            || (next.2 - prev_bounds.2).abs() > 0.5;
        if let Some(now) = self.last_now
            && self.target() == NotchView::Compact
            && !self.running()
            && !island_changed
            && !self.reduced()
            && changed
        {
            self.compact_resize = Some(CompactResize {
                started: now,
                from: prev_bounds,
                to: next,
            });
            self.play_layout_pulse(now);
        } else if island_changed || self.reduced() || self.target() != NotchView::Compact {
            self.compact_resize = None;
        }
    }

    fn sync_media_width_tween(&mut self, prev_widget: bool, prev_media_w: f64) {
        let next_widget = self.effective_media_widget();
        if let Some(now) = self.last_now
            && next_widget != prev_widget
            && !self.running()
        {
            self.start_media_width_tween(now, prev_media_w, next_widget);
        } else if self.reduced() || self.target() != NotchView::Media {
            self.media_width_tween = None;
        }
    }

    fn start_media_width_tween(&mut self, now: f64, from: f64, widget: bool) {
        if self.reduced() || self.target() != NotchView::Media {
            self.media_width_tween = None;
            return;
        }
        let to = if widget {
            DEFAULT_EXPANDED_WIDTH
        } else {
            COMPACT_NO_WIDGET_EXPANDED_WIDTH
        };
        self.media_width_tween = Some(MediaWidthTween {
            started: now,
            from,
            to,
        });
    }

    pub fn sync_usage(&mut self, probe: bool, hwnd: isize) {
        let online = !self.settings.enable_local_only_mode && self.settings.allow_online_ai;
        self.sync_usage_with_online((!probe).then_some(hwnd), online);
    }

    pub fn usage_online(&self) -> bool {
        self.usage_mode == UsageMode::Online
    }

    pub fn sync_usage_with_online(&mut self, hwnd: Option<isize>, online_ai: bool) {
        if let Some(old) = self.usage.take() {
            old.events().set_target_hwnd(0);
            old.shutdown();
        }
        self.usage_mode = if online_ai {
            UsageMode::Online
        } else {
            UsageMode::LocalOnly
        };
        let d = &self.settings;
        let enable_codex = d.enable_ai_usage_monitoring && d.track_codex_usage && online_ai;
        let enable_claude = d.enable_ai_usage_monitoring && d.track_claude_usage;
        self.usage = if let Some(target_hwnd) = hwnd
            && (enable_codex || enable_claude)
        {
            let host = AiUsageMonitorHost::new();
            host.events().set_target_hwnd(target_hwnd);
            host.apply_settings(AiUsageMonitorSettings {
                enable_codex,
                enable_claude,
                codex_exe_override: (!d.codex_usage_executable.is_empty())
                    .then(|| d.codex_usage_executable.clone()),
            });
            Some(std::sync::Arc::new(host))
        } else {
            None
        };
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

    fn apple_out(&self, t: f64) -> f64 {
        if t <= 0.0 || t >= 1.0 {
            return t;
        }
        let time = 1.0 - t;
        let hi = self.x.partition_point(|&x| x < time);
        let lo = hi - 1;
        let fraction = (time - self.x[lo]) / (self.x[hi] - self.x[lo]);
        1.0 - mix(self.y[lo], self.y[hi], fraction)
    }

    fn apple_in(&self, t: f64) -> f64 {
        1.0 - self.apple_out(1.0 - t.clamp(0.0, 1.0))
    }

    pub fn can_click_nav(&self) -> bool {
        self.target() != NotchView::Compact
            && !(self.running() && self.transition_kind == Transition::Shell)
    }

    pub fn running(&self) -> bool {
        self.coordinator.snapshot().is_transition_active
    }

    pub fn switching_page(&self) -> bool {
        self.transition_kind == Transition::Page && self.running()
    }

    pub fn completing(&self) -> bool {
        self.completion.is_some()
    }

    fn active_shimmer(&self) -> bool {
        self.shimmer == ShimmerMode::Live
            && !self.reduced()
            && self.target() == NotchView::Media
            && !self.playback.active()
    }

    fn timer_page_high_fps(&self) -> bool {
        self.target() == NotchView::Timer
            && (self.settings.clock_page_style == "analog"
                || matches!(self.timer.held, Control::Step(_)))
    }

    fn timer_page_steady_countdown(&self) -> bool {
        self.target() == NotchView::Timer && self.timer.state().is_running
    }

    pub fn needs_timer(&self) -> bool {
        self.needs_high_fps_timer() || self.timer_page_steady_countdown()
    }

    pub fn blocks_idle_hide(&self) -> bool {
        self.running()
            || self.tab_fallback.is_some()
            || self.island_morph.is_some()
            || self.shell_bounce.is_some()
            || self.compact_resize.is_some()
            || self.completion_restore.is_some()
            || self.flying_morph.is_some()
            || self.compact_restore.is_some()
            || (self.target() == NotchView::Compact
                && self.notification.is_none()
                && self.device.is_none()
                && self.music.animating())
    }

    pub fn needs_high_fps_timer(&self) -> bool {
        self.running()
            || self.tab_fallback.is_some()
            || self.usage_height.moving
            || self.lyrics_blend.moving
            || self.privacy.animating()
            || self.island_morph.is_some()
            || self.shell_bounce.is_some()
            || self.compact_resize.is_some()
            || self.media_width_tween.is_some()
            || self.completion_restore.is_some()
            || self.flying_morph.is_some()
            || self.glass_shadow_start.is_some()
            || self.active_shimmer()
            || self.notice_or_page_high_fps()
    }

    fn notice_or_page_high_fps(&self) -> bool {
        self.compact_restore.is_some()
            || self
                .device
                .as_ref()
                .is_some_and(crate::device_notice::Notice::animating)
            || (self.target() == NotchView::Compact
                && self.notification.is_none()
                && self.device.is_none()
                && (self.music.animating()
                    || (self.music.active() && self.playback.artwork.animating())))
            || self
                .notification
                .as_ref()
                .is_some_and(crate::notification::Banner::animating)
            || (self.completing() && !self.reduced())
            || self.timer_page_high_fps()
            || (self.target() == NotchView::Media
                && (self.playback.snapshot.is_playing
                    || self.playback.seeking
                    || self.playback.artwork.animating()
                    || self.playback.lyrics.moving()
                    || self.playback.moving(self.last_now.unwrap_or(0.0))))
            || (self.compact.widget
                && self.target() == NotchView::Media
                && self.settings.expanded_widget == "clock"
                && !self.playback.lyrics.active())
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        let entering_reduced = reduced && !self.reduced();
        self.motion_mode = if reduced {
            MotionMode::Reduced
        } else {
            MotionMode::Full
        };
        self.privacy.set_reduced(reduced);
        self.music.set_reduced(reduced);
        self.playback.set_reduced(reduced);
        self.volume.reduced = reduced;
        if let Some(badge) = &mut self.update {
            badge.reduced = reduced;
        }
        if let Some(device) = &mut self.device {
            device.set_reduced(reduced);
        }
        self.camera.set_reduced(reduced);
        self.timer.set_reduced(reduced);
        self.mixer.set_reduced(reduced);
        self.battery.reduced = reduced;
        self.controls.reduced = reduced;
        self.navigation.reduced = reduced;
        self.calendar.reduced = reduced;
        if reduced {
            self.reset_reduced_transitions(entering_reduced);
        }
        if let Some(banner) = &mut self.notification {
            banner.set_reduced(reduced);
        }
    }

    fn reset_reduced_transitions(&mut self, entering_reduced: bool) {
        if self.completion_actions.exiting() {
            self.completion = None;
            self.completion_actions = CompletionActions::default();
        } else if entering_reduced {
            let pressed = self.completion_actions.pressed;
            self.completion_actions = CompletionActions::default();
            self.completion_actions.pressed = pressed;
        }
        self.finish_morph(self.last_now.unwrap_or(0.0));
        self.island_morph = None;
        self.shell_bounce = None;
        self.compact_resize = None;
        self.media_width_tween = None;
        self.completion_restore = None;
        self.compact_restore = None;
        self.glass_shadow_start = None;
    }

    pub fn play_return_bounce(&mut self, now: f64) {
        if self.reduced() {
            self.shell_bounce = None;
            return;
        }
        self.shell_bounce = Some(ShellBounce {
            started: now,
            kind: BounceKind::Pulse {
                peak: 1.12,
                rise: 120.0,
                fall: 480.0,
            },
        });
    }

    pub fn play_layout_pulse(&mut self, now: f64) {
        if self.reduced() {
            self.shell_bounce = None;
            return;
        }
        self.shell_bounce = Some(ShellBounce {
            started: now,
            kind: BounceKind::Pulse {
                peak: 1.04,
                rise: 80.0,
                fall: 220.0,
            },
        });
    }

    pub fn reset_shell_effects(&mut self) -> bool {
        let now = self.last_now.unwrap_or(0.0);
        let (sx, glow) = self.compact_hover.sample(now, self.reduced());
        let had_hover = self.compact_hover.active || (sx - 1.0).abs() > 1e-6 || glow > 1e-6;
        let had_bounce = self.shell_bounce.take().is_some();
        self.compact_hover.reset();
        had_hover || had_bounce
    }

    pub(crate) fn reduced(&self) -> bool {
        self.motion_mode == MotionMode::Reduced
    }

    pub fn enable_live_shimmer(&mut self, enabled: bool) {
        self.shimmer = if enabled {
            ShimmerMode::Live
        } else {
            ShimmerMode::Off
        };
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
        self.compact_hover.set(allowed, (now, self.reduced()))
    }

    pub fn micro_extra_animating(&self, now: f64) -> bool {
        self.compact_hover.animating(now, self.reduced())
            || self.pip_fade.animating(now, self.reduced())
            || self.privacy.margin_animating(now)
    }

    pub fn begin_island_morph(&mut self, from_island: bool, now: f64) {
        if self.reduced() || self.island == from_island {
            self.island_morph = None;
            return;
        }
        let to_bounds = (self.compact.width, self.compact.height, self.compact.radius);
        let live = self.island_morph.and_then(|m| m.sample(now));
        let from_bounds = live.map_or_else(
            || {
                let prev = self.prev_compact_bounds;
                if (prev.0 - to_bounds.0).abs() > 0.01
                    || (prev.1 - to_bounds.1).abs() > 0.01
                    || (prev.2 - to_bounds.2).abs() > 0.01
                {
                    prev
                } else {
                    Frame::initial_bounds(from_island, &self.settings)
                }
            },
            |(_, bounds)| bounds,
        );
        self.compact_resize = None;
        self.island_morph = Some(IslandMorph {
            started: now,
            from: live.map_or_else(|| f64::from(from_island), |(t, _)| t),
            to: f64::from(self.island),
            from_bounds,
            to_bounds,
        });
    }

    pub fn advance(&mut self, now: f64, ticks: i64) -> Result<bool, VnCoreError> {
        let completed = self.timer.update(ticks)?;
        self.timer.sync_at(now, self.reduced());
        if !completed {
            return Ok(false);
        }
        self.timer.cancel();
        self.navigate(NotchView::Compact, now);
        self.compact_hover.reset();
        self.completion_actions = CompletionActions::default();
        self.completion = Some(if self.reduced() { now } else { now + 420.0 });
        Ok(true)
    }

    #[cfg(test)]
    pub fn press(&mut self, (x, y): (f64, f64), now: f64, ticks: i64) -> Result<bool, VnCoreError> {
        self.press_with_lock((x, y), (now, ticks), (false, false))
    }

    /// Return true when the background press should capture a notch drag.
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
            }
            return Ok(false);
        }
        if (self.can_click_nav() && self.press_tab(x, y - frame.nav_y, now)) || self.running() {
            return Ok(false);
        }
        match self.target() {
            NotchView::Media if frame.right_column((x, y)) => {
                if !self.playback.lyrics.active()
                    && matches!(
                        self.visible_widget(),
                        "clock" | "wordclock" | "digitalclock"
                    )
                {
                    self.navigate(NotchView::Timer, now);
                }
            }
            NotchView::Timer if (34.0..362.0).contains(&y) && (20.0..580.0).contains(&x) => {
                self.timer
                    .pointer_down(Control::at(x, y), (now, ticks), self.reduced())?;
            }
            _ if self.settings.allow_notch_dragging => return Ok(true),
            _ => self.background_click(now, (locked, double_click)),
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

    fn press_tab(&mut self, x: f64, y: f64, now: f64) -> bool {
        if !self.can_click_nav() || !(1.0..27.0).contains(&y) {
            return false;
        }
        let Some(target) = self.navigation.hit((x, y)) else {
            return false;
        };
        if target != self.target() {
            self.timer.cancel();
            self.navigate_tab(target, now);
        }
        true
    }

    pub fn completion_ready(&self, now: f64) -> bool {
        self.completion
            .is_some_and(|start| self.reduced() || now >= start)
            && !self.running()
            && !self.completion_actions.exiting()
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
        self.timer.press(Control::Reset, ticks)?;
        if restart {
            self.timer.press(Control::Play, ticks)?;
        }
        self.timer.release();
        self.timer.sync_at(now, self.reduced());
        self.completion_actions.start_exit(now, restart);
        if restart {
            self.navigate_with_reason(NotchView::Timer, now, "CountdownRestart");
        }
        if self.reduced() {
            self.completion = None;
            self.completion_actions = CompletionActions::default();
        }
        Ok(())
    }

    pub fn toggle(&mut self, now: f64) {
        if self.completing() || self.notification.is_some() {
            return;
        }
        if self.coordinator.is_expanded() {
            self.navigate(NotchView::Compact, now);
        } else {
            self.expand(now);
        }
    }

    pub fn expand(&mut self, now: f64) {
        let target = if self.settings.reopen_last_view_on_expand
            && self.navigation.contains(self.previous_page)
        {
            self.previous_page
        } else {
            NotchView::Media
        };
        self.navigate(target, now);
    }

    pub fn target(&self) -> NotchView {
        self.coordinator.snapshot().target_view
    }

    pub fn prepare_tray(&mut self) {
        let entrance = (self.transition_kind == Transition::Shell).then_some(self.started);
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
        let current = self.target();
        // Touchpad momentum must not extend the cooldown with every ignored tick.
        if current == NotchView::Compact || self.running() || delta == 0 || now < self.wheel_until {
            return false;
        }
        let Some(page) = self.navigation.wheel_tab(current, i32::from(delta)) else {
            return false;
        };
        self.wheel_until = now + 400.0;
        self.timer.cancel();
        self.navigate(page, now);
        true
    }

    pub fn navigate(&mut self, target: NotchView, now: f64) {
        self.navigate_with_reason(target, now, "PreviewClick");
    }

    pub fn navigate_tab(&mut self, target: NotchView, now: f64) {
        self.navigate_with_reason(target, now, "NavTabClick");
    }

    fn navigate_with_reason(&mut self, target: NotchView, now: f64, reason: &str) {
        if self.completing() && reason != "CountdownRestart" {
            if target == NotchView::Compact {
                return;
            }
            self.completion = None;
            self.completion_actions = CompletionActions::default();
        }
        self.music.cancel_peek();
        self.music.snap_thumbnail_hover_off();
        let mut from = self.frame(now);
        if from.shell_bounce_delta.abs() > 1e-6 {
            let s = 1.0 + from.shell_bounce_delta;
            from.width /= s;
            from.height /= s;
            from.shell_bounce_delta = 0.0;
        }
        self.settle_bounce_on_navigate(target, now);
        self.volume.dismiss();
        from.volume = None;
        self.preview_music = false;
        self.notification = None;
        self.compact_restore = None;
        self.completion_restore = None;
        self.compact_resize = None;
        self.media_width_tween = None;
        self.device = None;
        let previous = self.target();
        if !self.coordinator.request_view(target, reason, false).won {
            return;
        }
        self.reset_navigation_state((previous, target), now);
        self.from = from;
        self.enter_navigation_target((previous, target), now, reason);
        self.started = now;
    }

    fn settle_bounce_on_navigate(&mut self, target: NotchView, now: f64) {
        let Some(bounce) = self.shell_bounce else {
            return;
        };
        if target != NotchView::Compact
            && !self.reduced()
            && let Some(live) = bounce.scale(now, &self.music.spring)
            && (live - 1.0).abs() > 1e-4
        {
            self.shell_bounce = Some(ShellBounce {
                started: now,
                kind: BounceKind::Settle { from: live },
            });
        } else {
            self.shell_bounce = None;
        }
    }

    fn enter_navigation_target(
        &mut self,
        (previous, target): (NotchView, NotchView),
        now: f64,
        reason: &str,
    ) {
        if target == NotchView::AudioMixer {
            self.mixer.enter(previous == NotchView::Compact, now);
        }
        if target == NotchView::Timer {
            let start = if reason == "CountdownRestart" || self.reduced() {
                None
            } else if previous == NotchView::Compact {
                Some(now + 35.0)
            } else {
                Some(now + 40.0)
            };
            self.timer.set_unfold(start);
        }
        self.transition_kind = if previous != NotchView::Compact && target != NotchView::Compact {
            Transition::Page
        } else {
            Transition::Shell
        };
        if self.transition_kind == Transition::Shell
            && self
                .settings
                .notch_style
                .eq_ignore_ascii_case("liquidglass")
        {
            self.glass_shadow_start = None;
        }
    }

    fn reset_navigation_state(&mut self, (previous, target): (NotchView, NotchView), now: f64) {
        if previous != NotchView::Compact && target == NotchView::Compact {
            self.previous_page = previous;
        }
        if target == NotchView::Compact {
            self.navigation.snap_active(NotchView::Media);
        } else {
            self.navigation.set_active(target, now, self.reduced());
        }
        self.compact_hover.reset();
        self.sync_cover_on_navigate((previous, target), now);
        if previous == NotchView::Timer && target != previous {
            self.timer.cancel();
        }
        if previous == NotchView::AudioMixer {
            self.mixer.reset(now);
        }
        if previous == NotchView::Media && target != NotchView::Media {
            self.playback.cancel_press(now);
            self.playback.lyrics.hide_at(now);
            self.playback.video.hide_at(now, self.reduced());
        }
        if target == NotchView::Camera && previous != target {
            self.camera = super::camera::Camera::default();
            self.camera.set_reduced(self.reduced());
        } else if previous == NotchView::Camera && previous != target {
            self.camera.detach(now);
        }
        self.controls.reset();
        self.usage_height = UsageHeight::default();
    }

    fn sync_cover_on_navigate(&mut self, (previous, target): (NotchView, NotchView), now: f64) {
        self.flying_morph = self.start_flying_cover((previous, target), now);
        if self.flying_morph.is_some() {
            self.playback.artwork.set_defer_switch(true);
        } else {
            self.apply_deferred_artwork(now);
        }
        if target == NotchView::Compact
            && previous != NotchView::Compact
            && self.flying_morph.is_none()
            && self.completion.is_none()
            && self.music.active()
            && self.playback.artwork.current.is_some()
        {
            self.music
                .trigger_thumbnail_reveal_delayed(now, 160.0, self.reduced());
        }
    }

    fn apply_deferred_artwork(&mut self, now: f64) {
        self.playback.artwork.apply_deferred(now);
    }

    fn finish_morph(&mut self, now: f64) {
        self.flying_morph = None;
        self.apply_deferred_artwork(now);
    }

    fn start_flying_cover(
        &self,
        (previous, target): (NotchView, NotchView),
        now: f64,
    ) -> Option<FlyingMorph> {
        let valid_pair = matches!(
            (previous, target),
            (NotchView::Compact, NotchView::Media) | (NotchView::Media, NotchView::Compact)
        );
        if !valid_pair
            || self.reduced()
            || self.completion.is_some()
            || !self.music.active()
            || self.playback.artwork.current.is_none()
        {
            return None;
        }
        let opening = target == NotchView::Media;
        let compact_y = if self.island {
            self.compact.height * 0.5
        } else {
            15.0
        };
        let expanded_y = if self.island { 90.5 } else { 82.5 };
        let (from_y, to_y) = if opening {
            (compact_y, expanded_y)
        } else {
            (expanded_y, compact_y)
        };
        Some(FlyingMorph {
            opening,
            started: now,
            from_y,
            to_y,
            island: self.island,
        })
    }

    fn apply_notices(&mut self, frame: &mut Frame, now: f64) -> bool {
        frame.device = None;
        if let Some(banner) = &mut self.notification {
            self.compact_restore = None;
            if !banner.apply(frame, now) {
                self.compact_restore = banner.exit_deadline();
                self.notification = None;
            }
        }
        if self.device.is_some()
            || self.reduced()
            || self.running()
            || self.target() != NotchView::Compact
            || self.completing()
        {
            self.compact_restore = None;
        }
        if let Some(start) = self.compact_restore {
            let t = progress(now - start, 250.0);
            frame.idle_alpha *= Curve::CubicOut.sample(t);
            if t >= 1.0 {
                self.compact_restore = None;
            }
        }
        if let Some(device) = &mut self.device
            && !device.apply(frame, now, self.hovered)
        {
            self.device = None;
        }
        frame.device.is_none()
            && self.target() == NotchView::Compact
            && !self.running()
            && self.notification.is_none()
            && self.completion.is_none()
    }

    fn apply_tab_fallback(&mut self, now: f64) {
        let Some(target) = self.tab_fallback.take() else {
            return;
        };
        if self.target() != NotchView::Compact && !self.navigation.contains(self.target()) {
            self.navigate(target, now);
        }
    }

    fn sync_usage_height(&mut self, frame: &mut Frame, now: f64) {
        if self.running() || self.target() != NotchView::AiUsage {
            self.usage_height = UsageHeight::default();
            return;
        }
        let target = crate::usage_view::expanded_height(self);
        let duration = if self.reduced() { 0.0 } else { 240.0 };
        let tween = self
            .usage_height
            .tween
            .get_or_insert_with(|| ValueTween::snap(target, Curve::ExpOut6));
        tween.set(target, now, duration);
        frame.height = tween.value(now);
        self.usage_height.moving = tween.animating(now);
    }

    fn sync_lyrics_blend(&mut self, frame: &mut Frame, now: f64) {
        let target = f64::from(self.playback.lyrics.active());
        let live = !self.running() && self.target() == NotchView::Media && !self.reduced();
        if !live {
            self.lyrics_blend.tween = Some(ValueTween::snap(target, Curve::ExpOut6));
            self.lyrics_blend.moving = false;
            frame.lyrics_blend = target;
            return;
        }
        let tween = self
            .lyrics_blend
            .tween
            .get_or_insert_with(|| ValueTween::snap(target, Curve::ExpOut6));
        tween.set(target, now, 250.0);
        frame.lyrics_blend = tween.value(now);
        self.lyrics_blend.moving = tween.animating(now);
    }

    fn sync_artwork_bounce(&mut self, now: f64) {
        if self.playback.artwork.delivered == self.last_artwork_delivered {
            return;
        }
        self.last_artwork_delivered = self.playback.artwork.delivered;
        if self.playback.artwork.current.is_some() && self.music.take_bounce_needed() {
            let rest_x = if self.compact_hover.active { 1.08 } else { 1.0 };
            self.music
                .trigger_track_change_bounce_with_rest(now, self.reduced(), rest_x);
        }
    }

    fn apply_collapse_compact_music(&mut self, frame: &mut Frame, now: f64, elapsed: f64) {
        let collapse_alpha = 1.0 - (1.0 - progress(elapsed - 180.0, 220.0)).powi(3);
        frame.idle_alpha = collapse_alpha;
        self.music.apply(frame, now, true);
        if self.preview_music && frame.music.is_none() {
            frame.music = Some(crate::compact_music::Pose {
                alpha: collapse_alpha,
                cover_alpha: collapse_alpha,
                cover_scale: 1.0,
                axes: (1.0, 1.0),
                hide_cover: false,
            });
        }
        frame.idle_alpha = 0.0;
        if let Some(pose) = &mut frame.music {
            pose.hide_cover = self.flying_morph.is_some();
        }
    }

    fn apply_transition_compact_music(&mut self, frame: &mut Frame, now: f64) {
        let elapsed = (now - self.started).max(0.0);
        let shell = self.running() && self.transition_kind == Transition::Shell;
        let collapsing = shell
            && self.target() == NotchView::Compact
            && self.completion.is_none()
            && self.notification.is_none()
            && self.device.is_none();
        if collapsing && (self.music.active() || self.preview_music) {
            self.apply_collapse_compact_music(frame, now, elapsed);
            return;
        }
        self.last_artwork_delivered = self.playback.artwork.delivered;
        self.music.apply(frame, now, false);
        if shell
            && self.coordinator.is_expanded()
            && !self.reduced()
            && elapsed < 200.0
            && let Some(from_pose) = self.from.music
        {
            let fade = (1.0 - progress(elapsed, 200.0)).powi(2);
            frame.music = Some(crate::compact_music::Pose {
                alpha: from_pose.alpha * fade,
                cover_alpha: from_pose.cover_alpha * fade,
                cover_scale: from_pose.cover_scale,
                axes: (1.0, 1.0),
                hide_cover: self.flying_morph.is_some(),
            });
        }
    }

    fn apply_compact_music(&mut self, frame: &mut Frame, now: f64, show_privacy: bool) {
        frame.music = None;
        if !show_privacy {
            self.apply_transition_compact_music(frame, now);
            return;
        }
        self.sync_artwork_bounce(now);
        self.music.apply(frame, now, true);
        if self.preview_music && frame.music.is_none() {
            frame.music = Some(crate::compact_music::Pose {
                alpha: frame.idle_alpha,
                cover_alpha: frame.idle_alpha,
                cover_scale: 1.0,
                axes: (1.0, 1.0),
                hide_cover: false,
            });
            frame.idle_alpha = 0.0;
        }
        self.music.apply_peek(frame, now, self.hovered);
    }

    pub fn frame(&mut self, now: f64) -> Frame {
        self.last_now = Some(now);
        self.finish_completion_if_due(now);
        self.apply_tab_fallback(now);
        if self.flying_morph.is_some_and(|m| !m.active_at(now)) {
            self.finish_morph(now);
        }
        self.widget_motion.sample(now);
        let mut frame = self.transition(now);
        self.apply_shell_tweens(&mut frame, now);
        self.sync_usage_height(&mut frame, now);
        self.sync_lyrics_blend(&mut frame, now);
        let show_privacy = self.apply_notices(&mut frame, now);
        self.apply_compact_music(&mut frame, now, show_privacy);
        let copied = frame.peek.is_some_and(|pose| pose.holding);
        let has_music = frame.music.is_some();
        self.apply_volume_hud(&mut frame, now, show_privacy && has_music && !copied);
        self.apply_thumbnail_hover(&mut frame, now);
        self.apply_completion_restore(&mut frame, now);
        self.privacy.set_compact_music(frame.music.is_some(), now);
        frame.privacy = self
            .privacy
            .sample(show_privacy && !copied && !self.volume.active(now), now);
        self.chrome(&mut frame, now);
        self.sample_micro_poses(&mut frame, now);
        self.apply_shell_bounce(&mut frame, now);
        self.sample_artwork(&mut frame, now);
        self.finish_frame(frame, now)
    }

    fn finish_completion_if_due(&mut self, now: f64) {
        if !self.completion_actions.finished(now) {
            return;
        }
        let restart = self.completion_actions.is_restart_exit();
        self.completion = None;
        self.completion_actions = CompletionActions::default();
        if !restart {
            let reduced = self.reduced();
            if !reduced {
                self.completion_restore = Some(now);
            }
            self.music.trigger_thumbnail_reveal(now, reduced);
        }
    }

    fn apply_shell_tweens(&mut self, frame: &mut Frame, now: f64) {
        if self.target() == NotchView::Compact && !self.running() {
            if let Some(island) = self.island_morph {
                if let Some((t, (w, h, r))) = island.sample(now) {
                    frame.island_morph = Some(t);
                    (frame.width, frame.height, frame.radius) = (w, h, r);
                } else {
                    self.island_morph = None;
                }
            } else if let Some(resize) = self.compact_resize {
                if let Some((w, h, r)) = resize.sample(now) {
                    (frame.width, frame.height, frame.radius) = (w, h, r);
                } else {
                    self.compact_resize = None;
                }
            }
        }
        if self.target() == NotchView::Media
            && !self.running()
            && let Some(tw) = self.media_width_tween
        {
            if let Some(w) = tw.sample(now) {
                frame.width = w;
            } else {
                self.media_width_tween = None;
            }
        }
    }

    fn apply_volume_hud(&mut self, frame: &mut Frame, now: f64, eligible: bool) {
        if eligible {
            if self.volume.needs_origin() {
                let origin = self.music.handoff_hover_to_volume(now, self.island, frame);
                self.volume.set_hover_origin(origin);
            }
            let motion = crate::volume::HudMotion {
                island: self.island,
                enable_blur: self.settings.enable_blur_effects && !self.reduced(),
                spring: &self.music.spring,
            };
            self.volume.apply(frame, now, motion);
        } else if self.volume.deadline().is_some() || self.volume.dragging() {
            self.volume.dismiss();
        }
    }

    fn apply_completion_restore(&mut self, frame: &mut Frame, now: f64) {
        frame.completion_restore = None;
        let Some(start) = self.completion_restore else {
            return;
        };
        let valid = self.target() == NotchView::Compact
            && !self.running()
            && self.notification.is_none()
            && self.device.is_none()
            && self.completion.is_none();
        let dt = now - start;
        if !valid || self.reduced() || dt >= 300.0 {
            self.completion_restore = None;
            return;
        }
        let t = progress(dt, 300.0);
        let pose = RestorePose {
            scale: mix(0.88, 1.0, self.music.spring.ease_out(t)),
            y: mix(-6.0, 0.0, exponential(t, 6.0)),
            alpha: Curve::CubicOut.sample(t),
        };
        frame.completion_restore = Some(pose);
        frame.idle_alpha *= pose.alpha;
        frame.idle_scale *= pose.scale;
    }

    fn apply_shell_bounce(&mut self, frame: &mut Frame, now: f64) {
        let Some(bounce) = self.shell_bounce else {
            frame.shell_bounce_delta = 0.0;
            return;
        };
        if self.reduced() {
            self.shell_bounce = None;
            frame.shell_bounce_delta = 0.0;
            return;
        }
        if let Some(scale) = bounce.scale(now, &self.music.spring) {
            frame.width *= scale;
            frame.height *= scale;
            frame.shell_bounce_delta = scale - 1.0;
        } else {
            self.shell_bounce = None;
            frame.shell_bounce_delta = 0.0;
        }
    }

    fn apply_compact_hover(&mut self, frame: &mut Frame, now: f64) {
        if self.completing() {
            let hover = self.completion_actions.hover_amount(now);
            frame.width *= 1.0 + 0.004 * hover;
            frame.height *= 1.0 + 0.004 * hover;
            frame.compact_hover_dx = 0.0;
            frame.glow = 0.0;
            return;
        }
        let can_hover = self.target() == NotchView::Compact
            && !self.running()
            && self.notification.is_none()
            && self.device.is_none()
            && frame.volume.is_none()
            && frame.peek.is_none();
        if !can_hover && self.compact_hover.active {
            self.compact_hover.reset();
        }
        if can_hover && !self.running() {
            let (sx, glow) = self.compact_hover.sample(now, self.reduced());
            if self.music.bouncing(now) {
                frame.compact_hover_dx = 0.0;
            } else {
                frame.width *= sx;
                frame.compact_hover_dx = sx - 1.0;
            }
            frame.glow = glow;
        } else {
            frame.compact_hover_dx = 0.0;
        }
    }

    fn sample_micro_poses(&mut self, frame: &mut Frame, now: f64) {
        let transition = self.running();
        self.playback.sample(frame, now, transition);
        self.pip_fade.sync(
            self.playback.snapshot.is_picture_in_picture,
            (now, self.reduced()),
        );
        frame.pip_alpha = self.pip_fade.value(now, self.reduced());
        frame.timer = self.timer.pose(now);
        frame.usage = self.usage_motion.pose(now);
        frame.system_bars = self.system.bar_values(now);
        self.calendar.step(now);
        frame.calendar_slide = self.calendar.slide_offset(now);
        self.apply_compact_hover(frame, now);
    }

    fn sample_artwork(&mut self, frame: &mut Frame, now: f64) {
        self.playback.video.advance(now, self.reduced());
        self.playback.lyrics.advance_hide(now);
        let expanded = self.target() == NotchView::Media
            && self.playback.lyrics.active()
            && self.playback.video.frame.is_none();
        self.playback.artwork.sync_lyrics(
            &self.settings,
            crate::lyrics::Presentation {
                expanded,
                reduced: self.playback.lyrics.reduced,
            },
            now,
        );
        frame.cover_elapsed = self.playback.artwork.advance(now);
    }

    fn chrome(&mut self, frame: &mut Frame, now: f64) {
        frame.icons = self.navigation.icons(now);
        frame.controls = self.controls.pose(now);
        frame.update = None;
        frame.network_icon = self.network_icon;
        frame.battery =
            if frame.widget && frame.nav_alpha > 0.0 && self.settings.show_battery_indicator {
                self.controls.battery_pose(
                    self.battery
                        .pose(self.settings.show_battery_percentage, now),
                )
            } else {
                crate::battery::Pose::default()
            };
        if let Some(badge) = &mut self.update
            && frame.widget
            && frame.nav_alpha > 0.0
            && frame.page != NotchView::Secondary
        {
            badge.ensure_started(now);
            frame.update = Some(badge.sample(frame, now));
        }
    }

    fn sample_live_effects(&mut self, frame: &mut Frame, now: f64) {
        if let Some(morph) = self.flying_morph {
            frame.flying_cover = morph.sample((now, frame.width), &self.music.spring);
            if frame.flying_cover.is_none() {
                self.finish_morph(now);
            }
        }
        if frame.island_morph.is_none()
            && let Some(island) = self.island_morph
        {
            if let Some((t, _)) = island.sample(now) {
                frame.island_morph = Some(t);
            } else {
                self.island_morph = None;
            }
        }
        frame.idle_shimmer = self.active_shimmer().then(|| (now % 2500.0) / 2500.0);
    }

    fn finish_frame(&mut self, mut frame: Frame, now: f64) -> Frame {
        // The gear keeps rotating for 76 ms after the shell and its glass stop moving.
        let was_morphing = self.running()
            && (self.transition_kind == Transition::Page || now - self.started < SHELL_DURATION);
        let glass = self
            .settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass");
        frame.morphing = was_morphing && glass;
        frame.glass_shadow_fade = 1.0 - self.glass_shadow_alpha(glass, &frame, now);
        self.sample_live_effects(&mut frame, now);
        if self.target() == NotchView::Camera {
            frame.camera_time = now;
        } else if frame.camera_alpha == 0.0 && self.from.camera_alpha > 0.0 {
            self.camera = super::camera::Camera::default();
            self.from.camera_alpha = 0.0;
            self.from.camera_time = 0.0;
        }
        if frame.mixer_alpha > 0.0 {
            frame.mixer_time = now;
            self.mixer.advance(now);
        }
        self.finish_completion_frame(&mut frame, now);
        frame.now = now;
        frame
    }

    fn finish_completion_frame(&self, frame: &mut Frame, now: f64) {
        frame.completion_ms = self
            .completion
            .map(|start| {
                if self.reduced() {
                    CompletionActions::STILL_MS
                } else {
                    now - start
                }
            })
            .filter(|ms| *ms >= 0.0);
        if self.completing() {
            frame.idle_alpha = 0.0;
            frame.music = None;
            frame.peek = None;
        }
    }

    fn glass_shadow_alpha(&mut self, glass: bool, frame: &Frame, now: f64) -> f64 {
        if !glass || self.reduced() || frame.morphing || self.target() != NotchView::Compact {
            self.glass_shadow_start = None;
            return 1.0;
        }
        if self.music.active()
            && let Some(start) = self.glass_shadow_start
        {
            let t = progress(now - start, 250.0);
            if t >= 1.0 {
                self.glass_shadow_start = None;
                return 1.0;
            }
            return 1.0 - (1.0 - t).powi(2);
        }
        1.0
    }

    fn transition_duration(&self, opening: bool) -> f64 {
        if self.reduced() {
            return 0.0;
        }
        if opening
            && self.transition_kind == Transition::Shell
            && self.target() != NotchView::AiUsage
        {
            576.0
        } else if self.from.page == NotchView::AiUsage && self.target() == NotchView::Media {
            400.0
        } else if self.target() == NotchView::AiUsage {
            620.0
        } else if self.completion.is_some() {
            420.0
        } else {
            SHELL_DURATION
        }
    }

    fn complete_transition_if_due(
        &mut self,
        opening: bool,
        (elapsed, duration, now): (f64, f64, f64),
    ) {
        if !self.running() || elapsed < duration {
            return;
        }
        self.coordinator
            .complete_transition(self.coordinator.snapshot().active_transition_id);
        if opening {
            return;
        }
        // On subsequent reveals the hidden chrome starts 6 DIPs above rest.
        self.compact.nav_y = -6.0;
        self.compact.status_y = -6.0;
        self.compact.network_y = -6.0;
        self.compact.update_y = -6.0;
        self.compact.settings_y = -6.0;
        if self
            .settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass")
            && self.music.active()
            && !self.reduced()
        {
            self.glass_shadow_start = Some(now);
        }
    }

    fn sync_media_lyrics_width(&mut self, now: f64) {
        if self.target() != NotchView::Media {
            return;
        }
        let next_widget = self.effective_media_widget();
        if !self.running() && self.from.widget != next_widget {
            let from_w = self.live_media_width(self.from.widget);
            self.from.widget = next_widget;
            self.start_media_width_tween(now, from_w, next_widget);
        } else {
            self.from.widget = next_widget;
        }
    }

    fn transition(&mut self, now: f64) -> Frame {
        let opening = self.coordinator.is_expanded();
        self.sync_media_lyrics_width(now);
        if !self.running() && !opening {
            return self.compact;
        }
        let elapsed = (now - self.started).max(0.0);
        let duration = self.transition_duration(opening);
        let sample_elapsed = if self.reduced() { 10_000.0 } else { elapsed };
        self.complete_transition_if_due(opening, (elapsed, duration, now));
        let mut frame = if self.transition_kind == Transition::Page {
            self.switch_page(sample_elapsed)
        } else if opening && self.target() == NotchView::Timer && self.from.completion_ms.is_some()
        {
            self.restart(sample_elapsed)
        } else if opening && self.target() != NotchView::Media {
            self.reopen_page(sample_elapsed)
        } else if opening {
            self.reveal(sample_elapsed)
        } else if sample_elapsed >= duration {
            self.compact
        } else {
            self.collapse(sample_elapsed)
        };
        self.animate_idle(&mut frame, sample_elapsed, opening);
        frame
    }

    fn animate_idle(&self, frame: &mut Frame, elapsed: f64, opening: bool) {
        if opening {
            frame.idle_alpha = self.from.idle_alpha * (1.0 - progress(elapsed, 200.0)).powi(2);
        } else {
            let t = progress(elapsed, 400.0);
            frame.idle_alpha = mix(self.from.idle_alpha, 1.0, 1.0 - (1.0 - t).powi(3));
            frame.idle_scale = mix(0.8, 1.0, back_out(t));
        }
    }

    fn usage_elapsed(&self, elapsed: f64) -> f64 {
        if crate::usage_view::motion_reduced(self.reduced(), &self.settings) {
            10_000.0
        } else {
            elapsed
        }
    }

    fn reopen_page(&self, elapsed: f64) -> Frame {
        let from = self.from;
        let mut frame = self.reveal(elapsed);
        let shell = self.apple_out(progress(elapsed, SHELL_DURATION));
        let (width, height) = self.page_bounds(elapsed);
        frame.width = mix(from.width, width, shell);
        frame.height = mix(from.height, height, shell);
        frame.page = self.target();
        frame.content_alpha = mix(from.content_alpha, 0.0, shell);
        frame.timer_restart = None;
        // On expansion the shell owns the fade. Only switches between open tabs slide.
        self.apply_reopen_page_pose(&mut frame, (elapsed, shell));
        frame
    }

    fn apply_reopen_page_pose(&self, frame: &mut Frame, (elapsed, shell): (f64, f64)) {
        let from = self.from;
        match frame.page {
            NotchView::Secondary => {
                frame.tray_alpha = 1.0;
                frame.tray_x = 0.0;
                frame.tray_exit = 0.0;
            }
            NotchView::Camera => {
                let dt = elapsed - 35.0;
                let section = self.apple_out(progress(dt, 280.0));
                frame.camera_alpha = mix(from.camera_alpha, 1.0, shell) * section;
                frame.camera_x = 0.0;
                let scale_t = exponential(progress(dt, 400.0), 6.0);
                frame.camera_scale_delta = mix(-0.06, 0.0, scale_t);
            }
            NotchView::Timer => {
                frame.timer_alpha = mix(from.timer_alpha, 1.0, shell);
                frame.timer_x = 0.0;
            }
            NotchView::AudioMixer => {
                frame.mixer_alpha = mix(from.mixer_alpha, 1.0, shell);
                frame.mixer_x = 0.0;
            }
            NotchView::AiUsage => {
                frame.usage_alpha = mix(from.usage_alpha, 1.0, shell);
                frame.usage_x = 0.0;
                frame.usage_scale_delta = 0.0;
                frame.usage_time = self.usage_elapsed(elapsed);
            }
            _ => {}
        }
    }

    // NotchContentTransitionPresenter switches the pages horizontally while
    // NotchShellPresenter animates the outer bounds on a separate 500 ms clock.
    fn switch_page(&self, elapsed: f64) -> Frame {
        let from = self.from;
        let target = self.target();
        let mut frame = from;
        let (width, height) = self.page_bounds(elapsed);
        let resize = if from.page == NotchView::AiUsage && target == NotchView::Media {
            spline(progress(elapsed, 400.0), (0.4, 0.0), (0.2, 1.0))
        } else {
            self.apple_out(progress(elapsed, 500.0))
        };
        frame.width = mix(from.width, width, resize);
        frame.height = mix(from.height, height, resize);
        frame.page = target;
        frame.timer_restart = None;
        frame.aux_collapse_delta = 0.0;
        frame.aux_collapse_y = 0.0;
        self.apply_page_switch_poses(&mut frame, elapsed);
        self.finish_page_switch(&mut frame, target, elapsed);
        frame
    }

    fn apply_page_switch_poses(&self, frame: &mut Frame, elapsed: f64) {
        let from = self.from;
        let target = self.target();
        frame.collapse_waves = None;
        if matches!(
            (from.page, target),
            (NotchView::Media, NotchView::Timer) | (NotchView::Timer, NotchView::Media)
        ) {
            self.apply_media_timer_vertical(frame, target, elapsed);
            return;
        }
        frame.media_y = 0.0;
        frame.timer_y = 0.0;
        let transition = self.page_motion(elapsed);
        (frame.content_alpha, frame.media_x) =
            transition.pose(NotchView::Media, from.content_alpha, from.media_x);
        (frame.timer_alpha, frame.timer_x) =
            transition.pose(NotchView::Timer, from.timer_alpha, from.timer_x);
        (frame.tray_alpha, frame.tray_x) =
            transition.pose(NotchView::Secondary, from.tray_alpha, from.tray_x);
        (frame.camera_alpha, frame.camera_x) =
            transition.pose(NotchView::Camera, from.camera_alpha, from.camera_x);
        (frame.usage_alpha, frame.usage_x) =
            transition.pose(NotchView::AiUsage, from.usage_alpha, from.usage_x);
        (frame.mixer_alpha, frame.mixer_x) =
            transition.pose(NotchView::AudioMixer, from.mixer_alpha, from.mixer_x);
        frame.media_scale_delta =
            transition.scale_delta(NotchView::Media, from.content_alpha, from.media_scale_delta);
        frame.usage_scale_delta =
            transition.scale_delta(NotchView::AiUsage, from.usage_alpha, from.usage_scale_delta);
        frame.camera_scale_delta = 0.0;
    }

    fn apply_media_timer_vertical(&self, frame: &mut Frame, target: NotchView, elapsed: f64) {
        (frame.media_x, frame.timer_x) = (0.0, 0.0);
        (
            frame.media_scale_delta,
            frame.usage_scale_delta,
            frame.camera_scale_delta,
        ) = (0.0, 0.0, 0.0);
        (
            frame.tray_alpha,
            frame.camera_alpha,
            frame.usage_alpha,
            frame.mixer_alpha,
        ) = (0.0, 0.0, 0.0, 0.0);
        if target == NotchView::Timer {
            self.media_to_timer_vertical(frame, elapsed);
        } else {
            self.timer_to_media_vertical(frame, elapsed);
        }
    }

    fn media_to_timer_vertical(&self, frame: &mut Frame, elapsed: f64) {
        let from = self.from;
        let out_t = progress(elapsed, 190.0);
        frame.content_alpha = mix(from.content_alpha, 0.0, quad_in_out(out_t));
        frame.media_y = mix(from.media_y, -10.0, self.apple_in(out_t));
        let in_t = progress(elapsed - 40.0, 440.0);
        frame.timer_alpha = mix(from.timer_alpha, 1.0, self.apple_out(in_t));
        let start_y = if from.timer_alpha > 0.0 {
            from.timer_y
        } else {
            -22.0
        };
        frame.timer_y = mix(start_y, 0.0, exponential(in_t, 6.0));
    }

    fn timer_to_media_vertical(&self, frame: &mut Frame, elapsed: f64) {
        let from = self.from;
        let out_move = exponential(progress(elapsed, 420.0), 6.0);
        let out_fade = quad_in_out(progress(elapsed, 210.0));
        frame.timer_y = mix(from.timer_y, 40.0, out_move);
        frame.timer_alpha = mix(from.timer_alpha, 0.0, out_fade);
        let in_t = progress(elapsed - 30.0, 440.0);
        let in_ease = self.apple_out(in_t);
        frame.content_alpha = mix(from.content_alpha, 1.0, in_ease);
        let start_y = if from.content_alpha > 0.0 {
            from.media_y
        } else {
            -16.0
        };
        frame.media_y = mix(start_y, 0.0, in_ease);
    }

    fn apply_media_reveal(&self, frame: &mut Frame, elapsed: f64, base_delay: f64) {
        let cover_dt = elapsed - base_delay;
        frame.cover_alpha = self.apple_out(progress(cover_dt, 280.0));
        frame.cover_scale = mix(0.84, 1.0, exponential(progress(cover_dt, 360.0), 6.0));
        let playback = progress(elapsed - (base_delay + 20.0), 340.0);
        frame.playback_alpha = self.apple_out(playback);
        frame.playback_y = mix(10.0, 0.0, exponential(playback, 6.0));
        let widget = progress(elapsed - (base_delay + 60.0), 380.0);
        let widget_motion = exponential(widget, 6.0);
        frame.widget_alpha = self.apple_out(widget);
        frame.widget_scale = mix(0.96, 1.0, widget_motion);
        frame.widget_y = mix(12.0, 0.0, widget_motion);
    }

    fn finish_page_switch(&self, frame: &mut Frame, target: NotchView, elapsed: f64) {
        if target == NotchView::Media {
            frame.content_y = if self.island { 8.5 } else { 4.0 };
            if self.from.page == NotchView::Timer {
                self.apply_media_reveal(frame, elapsed, 30.0);
            } else {
                frame.cover_alpha = 1.0;
                frame.cover_scale = 1.0;
                frame.playback_alpha = 1.0;
                frame.playback_y = 0.0;
                frame.widget_alpha = 1.0;
                frame.widget_scale = 1.0;
                frame.widget_y = 0.0;
            }
        }
        if target == NotchView::AiUsage {
            frame.usage_time = self.usage_elapsed(elapsed);
        }
        frame.tray_exit = if self.from.tray_alpha == 0.0 || target == NotchView::Secondary {
            0.0
        } else {
            (self.from.tray_exit + elapsed).min(220.0)
        };
    }

    fn page_bounds(&self, elapsed: f64) -> (f64, f64) {
        match self.target() {
            NotchView::Secondary => (self.tray.width, 268.0),
            NotchView::Camera => (520.0, 328.0),
            NotchView::AiUsage => (480.0, crate::usage_view::expanded_height(self)),
            NotchView::Timer => (600.0, 376.0),
            NotchView::AudioMixer => (720.0, self.mixer.height(self.started + elapsed)),
            _ => (
                self.from.expanded_width(),
                if self.island { 154.0 } else { 147.0 },
            ),
        }
    }

    fn page_timing(&self, elapsed: f64) -> (f64, f64, f64, f64) {
        let target = self.target();
        let from = self.from;
        let enter = progress(elapsed, 320.0);
        let exit = progress(elapsed, 190.0);
        let fade = |t: f64, power: i32| {
            if t < 0.5 {
                (2.0 * t).powi(power) / 2.0
            } else {
                1.0 - (2.0 - 2.0 * t).powi(power) / 2.0
            }
        };
        let entering_usage = from.page == NotchView::Media && target == NotchView::AiUsage;
        let leaving_usage = from.page == NotchView::AiUsage && target == NotchView::Media;
        if entering_usage {
            let reveal = self.apple_out(progress(elapsed, 280.0));
            let hide = self.apple_out(progress(elapsed, 160.0));
            (reveal, hide, reveal, hide)
        } else if leaving_usage {
            let reveal = spline(progress(elapsed, 400.0), (0.4, 0.0), (0.2, 1.0));
            let hide = (1.0 - progress(elapsed, 150.0)).powi(2);
            (reveal, 1.0 - hide, reveal, 1.0 - hide)
        } else {
            (
                fade(enter, 3),
                fade(exit, 2),
                self.apple_out(enter),
                self.apple_out(exit),
            )
        }
    }

    fn page_motion(&self, elapsed: f64) -> PageMotion {
        let (incoming, outgoing, slide_in, slide_out) = self.page_timing(elapsed);
        let target = self.target();
        let target_slot = self.navigation.slot_index(target);
        let from_slot = self.navigation.slot_index(self.from.page);
        let direction = match (target_slot, from_slot) {
            (Some(t), Some(f)) if t != f => {
                if t > f {
                    1.0
                } else {
                    -1.0
                }
            }
            _ => {
                if (target as i32) > (self.from.page as i32) {
                    1.0
                } else {
                    -1.0
                }
            }
        };
        PageMotion {
            target,
            direction,
            detail: self.from.page == NotchView::Media && target == NotchView::AiUsage,
            fade_in: incoming,
            fade_out: outgoing,
            slide_in,
            slide_out,
        }
    }

    fn restart(&self, elapsed: f64) -> Frame {
        let mut frame = self.reveal(elapsed);
        let shell = exponential(progress(elapsed, 430.0), 6.0);
        frame.width = mix(self.from.width, 600.0, shell);
        frame.height = mix(self.from.height, 376.0, shell);
        frame.page = NotchView::Timer;
        let t = progress(elapsed - 70.0, 430.0);
        frame.timer_alpha = exponential(t, 6.0);
        frame.timer_restart = None;
        if t < 1.0 {
            frame.timer_restart = Some((
                -22.0 * (1.0 - exponential(t, 7.0)),
                0.96 + 0.04 * spring_scale_ease(t),
            ));
        }
        frame.content_alpha = 0.0;
        frame.nav_alpha = 1.0 - (1.0 - progress(elapsed - 120.0, 260.0)).powi(2);
        frame
    }

    fn fade_non_media_pages(frame: &mut Frame, from: &Frame, t: f64) {
        frame.camera_alpha = mix(from.camera_alpha, 0.0, t);
        frame.usage_alpha = mix(from.usage_alpha, 0.0, t);
        frame.tray_alpha = mix(from.tray_alpha, 0.0, t);
        frame.mixer_alpha = mix(from.mixer_alpha, 0.0, t);
        frame.timer_alpha = mix(from.timer_alpha, 0.0, t);
        (frame.media_y, frame.timer_y) = (0.0, 0.0);
    }

    fn reveal_media_layers(&self, frame: &mut Frame, elapsed: f64) {
        let playback = progress(elapsed - 45.0, 340.0);
        let cover_fade = self.apple_out(progress(elapsed - 25.0, 280.0));
        let cover_size = exponential(progress(elapsed - 25.0, 360.0), 6.0);
        let (from_alpha, from_scale) = if self.flying_morph.is_none() {
            (0.0, 0.84)
        } else {
            (self.from.cover_alpha, self.from.cover_scale)
        };
        frame.cover_alpha = mix(from_alpha, 1.0, cover_fade);
        frame.cover_scale = mix(from_scale, 1.0, cover_size);
        frame.playback_alpha = mix(self.from.playback_alpha, 1.0, self.apple_out(playback));
        frame.playback_y = mix(self.from.playback_y, 0.0, exponential(playback, 6.0));
    }

    fn reveal(&self, elapsed: f64) -> Frame {
        let from = self.from;
        if elapsed <= 0.0 {
            return from;
        }
        let shell = self.apple_out(progress(elapsed, SHELL_DURATION));
        let slide = exponential(progress(elapsed, 400.0), 6.0);
        let rad = exponential(progress(elapsed, SHELL_DURATION), 6.0);
        let mut frame = Frame {
            page: NotchView::Media,
            media_x: mix(from.media_x, 0.0, shell),
            collapse_waves: None,
            media_scale_delta: mix(from.media_scale_delta, 0.0, shell),
            width: mix(from.width, from.expanded_width(), shell),
            height: mix(from.height, if self.island { 154.0 } else { 147.0 }, shell),
            radius: mix(from.radius, 24.0, rad),
            content_alpha: mix(from.content_alpha, 1.0, shell),
            content_y: mix(from.content_y, if self.island { 8.5 } else { 4.0 }, slide),
            glow: mix(from.glow, 0.15, progress(elapsed, 200.0)),
            aux_collapse_delta: 0.0,
            aux_collapse_y: 0.0,
            ..from
        };
        self.reveal_media_layers(&mut frame, elapsed);
        Self::fade_non_media_pages(&mut frame, &from, shell);
        self.reveal_chrome(&mut frame, elapsed);
        frame
    }

    fn reveal_chrome(&self, frame: &mut Frame, elapsed: f64) {
        let widget = progress(elapsed - 85.0, 380.0);
        let widget_motion = exponential(widget, 6.0);
        frame.widget_alpha = mix(self.from.widget_alpha, 1.0, self.apple_out(widget));
        frame.widget_scale = mix(self.from.widget_scale, 1.0, widget_motion);
        frame.widget_y = mix(self.from.widget_y, 0.0, widget_motion);
        let chrome_y = if self.island { 5.0 } else { 0.0 };
        let nav = exponential(progress(elapsed, 340.0), 5.0);
        let network = exponential(progress(elapsed - 22.0, 340.0), 5.0);
        let update = exponential(progress(elapsed - 30.0, 340.0), 5.0);
        let settings = elapsed - 56.0;
        frame.network_alpha = network;
        frame.display_alpha = exponential(progress(elapsed - 34.0, 340.0), 5.0);
        frame.update_alpha = update;
        frame.status_y = mix(self.from.status_y, chrome_y, nav);
        frame.network_y = mix(self.from.network_y, chrome_y, network);
        frame.update_y = mix(self.from.update_y, chrome_y, update);
        frame.nav_alpha = nav;
        frame.nav_y = mix(self.from.nav_y, chrome_y, nav);
        frame.settings_alpha = exponential(progress(settings, 340.0), 5.0);
        frame.settings_y = self.from.settings_y
            + (chrome_y - self.from.settings_y) * back_out(progress(settings, 340.0));
        frame.settings_scale = 0.86 + 0.14 * back_out(progress(settings, 460.0));
        frame.settings_angle = mix(20.0, 45.0, exponential(progress(settings, 520.0), 5.0));
    }

    fn aux_collapse(page: NotchView, elapsed: f64, shell: f64) -> (f64, f64, f64) {
        if matches!(page, NotchView::Media | NotchView::Compact) {
            return (shell, 0.0, 0.0);
        }
        let fade = 1.0 - (1.0 - progress(elapsed, 200.0)).powi(2);
        let move_t = 1.0 - (1.0 - progress(elapsed, 250.0)).powi(3);
        (fade, mix(0.0, -0.12, move_t), mix(0.0, -16.0, move_t))
    }

    fn media_collapse_waves(
        page: NotchView,
        elapsed: f64,
        widget_alpha: f64,
    ) -> (f64, Option<(f64, f64, f64)>) {
        if page != NotchView::Media {
            return (widget_alpha, None);
        }
        let wave = |delay: f64, dur: f64| 1.0 - progress(elapsed - delay, dur).powi(2);
        (
            widget_alpha * wave(40.0, 180.0),
            Some((wave(0.0, 180.0), wave(20.0, 180.0), wave(30.0, 150.0))),
        )
    }

    fn collapse(&self, elapsed: f64) -> Frame {
        let duration = self.completion.map_or(SHELL_DURATION, |_| 420.0);
        let shell = exponential(progress(elapsed, duration), 6.0);
        let from = self.from;
        let (aux_fade, aux_delta, aux_y) = Self::aux_collapse(from.page, elapsed, shell);
        let (widget_alpha, collapse_waves) =
            Self::media_collapse_waves(from.page, elapsed, from.widget_alpha);
        let radius = if from.radius >= 24.0 {
            self.compact.radius
        } else {
            mix(from.radius, self.compact.radius, shell)
        };
        let mut frame = Frame {
            width: mix(from.width, self.compact.width, shell),
            height: mix(from.height, self.compact.height, shell),
            radius,
            tray_exit: (from.tray_exit + elapsed).min(220.0),
            aux_collapse_delta: aux_delta,
            aux_collapse_y: aux_y,
            content_alpha: mix(from.content_alpha, 0.0, shell),
            content_y: mix(
                from.content_y,
                -10.0,
                exponential(progress(elapsed, 400.0), 6.0),
            ),
            widget_alpha,
            collapse_waves,
            glow: mix(from.glow, 0.0, progress(elapsed, 150.0)),
            ..from
        };
        Self::fade_non_media_pages(&mut frame, &from, aux_fade);
        (frame.nav_alpha, frame.update_alpha, frame.settings_alpha) = (0.0, 0.0, 0.0);
        (frame.nav_y, frame.update_y, frame.settings_y) = (-6.0, -6.0, -6.0);
        frame
    }
}
