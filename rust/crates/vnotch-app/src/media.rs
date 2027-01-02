use crossbeam_channel::{Receiver, Sender, bounded};
use std::io::{self, Write};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use vnotch_core::foundation::controls::progress_format_time;
use vnotch_core::foundation::math::{ProgressSpringState, progress_spring_step};
use vnotch_core::log::runtime_log::{LogLevel, RuntimeLogEngine};
use vnotch_core::media::progress::{
    DEFAULT_CONSECUTIVE_REWIND_MS, DEFAULT_REWIND_THRESHOLD_MS, MediaTransportLogic, ProgressState,
    TICKS_PER_MILLISECOND, TICKS_PER_SECOND,
};
use vnotch_rust::events::{EventQueue, SharedStr, share_str};
use vnotch_rust::sys::m10::{
    BrowserTabAction, MediaEngineHost, MediaEvent, MediaSnapshot, TransportAction,
    acquire_media_event_session, create_media_event_session, destroy_media_event_session,
};

use super::Result;
use super::artwork::{Artwork, Loader};
use crate::motion::{Curve, PressBounce, ValueTween, blend_rgb, exponential, mix, progress};
use vnotch_core::settings::NotchSettings;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_and_transport_feedback_retarget_without_jumping() {
        let mut player = Playback::default();
        player.set_pin(true, Some(0.0));
        let middle = player.pin.sample(120.0);
        assert!((middle - 0.875).abs() < 1e-9);
        player.set_pin(false, Some(120.0));
        assert!((player.pin.sample(120.0) - middle).abs() < 1e-9);
        assert!(player.pin.sample(280.0).abs() < 1e-9);
        player.hover(Some((138.0, 122.0)), 300.0, false);
        assert!(player.buttons[0].value(450.0) > 0.99);
        player.hover(Some((285.0, 122.0)), 450.0, false);
        assert!(player.buttons[0].value(650.0).abs() < 1e-9);
        assert!(player.buttons[2].value(650.0) > 0.99);
        player.update(MediaSnapshot::default());
        assert!(!player.snapshot.is_pinned);
    }

    #[test]
    fn keyboard_transport_feedback_uses_the_same_press_and_release_motion() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Track".into(),
            ..Default::default()
        });
        assert!(
            player
                .activate_button(TransportAction::Next, 100.0, false)
                .is_some()
        );
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 180.0, false);
        assert!(frame.transport.scales[2] < 0.9 && frame.transport.skip[1] > 0.0);
        assert!(
            player
                .activate_button(TransportAction::Next, 200.0, false)
                .is_none()
        );
        assert!(player.held.is_none());
    }

    #[test]
    fn lost_capture_cancels_seek_preview_and_releases_the_drag() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Track".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            position_ticks: 20 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        });
        assert!(player.press_at((150.0, 85.0), 0.0, false));
        player.drag_at(270.0, 40.0);
        assert!(player.is_seek_dragging());
        player.cancel_press(55.0);
        assert!(player.held.is_none());
        assert!(!player.is_seek_dragging());
        assert_eq!(player.position, 20 * TICKS_PER_SECOND);
        assert!(player.release((270.0, 85.0), 60.0).is_none());
        assert!(player.pending_seek_notify.is_none());
        assert!(!player.seek_hover.moving(500.0));
    }

    #[test]
    fn transport_pull_follows_only_the_captured_button_and_cancels_outside() {
        let mut player = Playback::default();
        assert!(player.press_at((211.0, 122.0), 0.0, false));
        assert!(player.hover(Some((285.0, 122.0)), 90.0, false));
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 450.0, false);
        assert!(frame.transport.offsets[1].0 > 0.0);
        assert_eq!(frame.transport.offsets[2], (0.0, 0.0));
        assert!(player.release_at((285.0, 122.0), 450.0, false).is_none());
        player.sample(&mut frame, 750.0, false);
        assert_eq!(frame.transport.offsets, [(0.0, 0.0); 3]);
        assert!(!player.moving(750.0));
    }

    #[test]
    fn transport_press_morph_skip_and_seek_hover_settle_to_idle() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Track".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        });
        assert!(player.press_at((211.0, 122.0), 100.0, false));
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 180.0, false);
        assert!((0.82..0.85).contains(&frame.transport.scales[1]));
        assert!(player.release_at((211.0, 122.0), 190.0, false).is_some());
        player.sample(&mut frame, 280.0, false);
        assert!(frame.transport.play_morph > 0.1 && frame.transport.play_morph < 0.9);
        assert!(player.press_at((285.0, 122.0), 500.0, false));
        assert!(player.release_at((285.0, 122.0), 520.0, false).is_some());
        player.sample(&mut frame, 620.0, false);
        assert!(frame.transport.skip[1] > 0.2 && frame.transport.skip[1] < 0.99);
        assert!(player.hover(Some((200.0, 85.0)), 700.0, false));
        player.sample(&mut frame, 820.0, false);
        assert!(frame.transport.seek_hover > 0.5);
        assert!(player.hover(None, 1100.0, false));
        assert!(!player.moving(1400.0));
    }

    #[test]
    fn thumbnail_hit_follows_island_and_expanded_cover() {
        let mut frame = crate::motion::Frame {
            page: vnotch_core::platform::NotchView::Media,
            content_alpha: 1.0,
            cover_alpha: 1.0,
            ..Default::default()
        };
        frame.width = frame.expanded_width();
        assert!(thumbnail_hit(&frame, false, (63.0, 78.5)));
        assert!(!thumbnail_hit(&frame, true, (122.0, 80.0)));
        frame.page = vnotch_core::platform::NotchView::Compact;
        assert!(!thumbnail_hit(&frame, true, (23.0, 14.0)));
        frame.height = 36.0;
        frame.music = Some(crate::compact_music::Pose {
            alpha: 1.0,
            cover_alpha: 1.0,
            cover_scale: 1.0,
            axes: (1.0, 1.0),
            hide_cover: false,
        });
        assert!(thumbnail_hit(&frame, true, (23.0, 18.0)));
        assert!(!thumbnail_hit(&frame, true, (10.0, 18.0)));
    }

    #[test]
    fn thumbnail_hit_aligns_with_compact_geometry_for_notch_and_island() -> Result<()> {
        let song = MediaSnapshot {
            is_playing: true,
            track: "Track".into(),
            ..Default::default()
        };
        for island in [false, true] {
            let mut view = crate::motion::MainView::new(crate::Layout {
                island,
                widget: true,
            })?;
            view.music.update(&song, 0.0);
            view.frame(1000.0);
            view.music.set_thumbnail_hovered(true, 1000.0);
            let mut hovered = view.frame(2500.0);
            let geom = crate::compact_music::compact_geometry(&hovered, island).unwrap();
            let [x, y, w, h] = geom.cover_rect;
            assert!(thumbnail_hit(&hovered, island, (x + 1.0, y + 1.0)));
            assert!(thumbnail_hit(&hovered, island, (x + w - 1.0, y + h - 1.0)));
            assert!(!thumbnail_hit(&hovered, island, (x + w + 1.0, y + h * 0.5)));
            assert!(!thumbnail_hit(&hovered, island, (x + w * 0.5, y + h + 1.0)));
            hovered.music.as_mut().unwrap().cover_scale = 0.5;
            assert!(!thumbnail_hit(&hovered, island, (x + 1.0, y + 1.0)));
            assert!(thumbnail_hit(&hovered, island, geom.cover_center));
        }
        Ok(())
    }

    #[test]
    fn browser_inspection_tracks_saved_permission_and_cancel() -> Result<()> {
        let engine = MediaEngineHost::new(0, &[])?;
        let enabled = NotchSettings::default();
        let mut disabled = enabled.clone_clean();
        disabled.enable_browser_url_inspection = false;
        apply_inspection(&engine, &disabled, true);
        assert!(!engine.browser_url_inspection_enabled());
        apply_inspection(&engine, &enabled, false);
        assert!(!engine.browser_url_inspection_enabled());
        apply_inspection(&engine, &enabled, true);
        assert!(engine.browser_url_inspection_enabled());
        apply_inspection(&engine, &disabled, false);
        assert!(!engine.browser_url_inspection_enabled());
        apply_inspection(&engine, &enabled, true);
        assert!(engine.browser_url_inspection_enabled());
        Ok(())
    }

    #[test]
    fn middle_click_and_swipe_share_the_transport_clock_with_buttons() {
        let mut playback = Playback::default();
        let toggle = TransportAction::TogglePlayPause;
        assert_eq!(playback.command(toggle, 0.0, 250.0), Some((toggle, 0)));
        assert_eq!(playback.command(toggle, 249.0, 250.0), None);
        assert_eq!(playback.command(TransportAction::Next, 499.0, 500.0), None);
        assert!(
            playback
                .command(TransportAction::Next, 500.0, 500.0)
                .is_some()
        );
        assert!(playback.press((138.0, 122.0)));
        assert_eq!(playback.release((138.0, 122.0), 749.0), None);
        assert!(playback.press((138.0, 122.0)));
        assert_eq!(
            playback.release((138.0, 122.0), 750.0),
            Some((TransportAction::Previous, 0))
        );
    }

    #[test]
    fn transport_dispatches_on_matching_release_and_observes_throttle() {
        let mut media = Playback::default();
        for (x, action) in [
            (138.0, TransportAction::Previous),
            (211.5, TransportAction::TogglePlayPause),
            (285.0, TransportAction::Next),
        ] {
            let mut player = Playback::default();
            assert!(player.press((x, 122.265)));
            assert_eq!(player.release((x, 122.265), 100.0), Some((action, 0)));
            assert_eq!(player.release((x, 122.265), 110.0), None);
            assert!(player.press((x, 122.265)));
            assert_eq!(player.release((x, 122.265), 150.0), None);
            assert!(player.press((x, 122.265)));
            assert_eq!(player.release((x, 122.265), 350.0), Some((action, 0)));
        }
        assert!(media.press((138.0, 122.0)));
        assert_eq!(media.release((211.5, 122.0), 0.0), None);
        assert!(!media.press((25.0, 14.0)));
    }

    #[test]
    fn long_titles_do_not_invalidate_the_cover_on_progress_events() {
        let mut playback = Playback::default();
        let mut song = MediaSnapshot {
            track: "🎧".repeat(300),
            artist: "歌".repeat(320),
            ..Default::default()
        };
        playback.replace_snapshot(song.clone(), None);
        let generation = playback.artwork.generation;
        song.position_ticks = TICKS_PER_SECOND;
        playback.replace_snapshot(song, None);
        assert_eq!(playback.artwork.generation, generation);
        assert_eq!(playback.snapshot.track.chars().count(), 256);
    }

    #[test]
    fn metadata_snapshots_and_text_rows_share_arc_str_zero_copy() {
        let mut playback = Playback::default();
        let mut song = MediaSnapshot {
            track: "Midnight City".into(),
            artist: "M83".into(),
            ..Default::default()
        };
        playback.replace_snapshot(song.clone(), None);
        let (track_a, artist_a) = playback.metadata_snapshot();
        let row_track = playback.display_text_shared(0);
        let row_artist = playback.display_text_shared(1);
        assert_eq!(track_a.as_ptr(), row_track.as_ptr());
        assert_eq!(artist_a.as_ptr(), row_artist.as_ptr());

        song.position_ticks = 5 * TICKS_PER_SECOND;
        playback.replace_snapshot(song, Some((100.0, false)));
        let (track_b, artist_b) = playback.metadata_snapshot();
        assert_eq!(track_a.as_ptr(), track_b.as_ptr());
        assert_eq!(artist_a.as_ptr(), artist_b.as_ptr());
    }

    #[test]
    fn scrubbing_clamps_and_cancels_when_the_track_changes() {
        let mut media = Playback::default();
        let snapshot = MediaSnapshot {
            track: "Sample".into(),
            artist: "Artist".into(),
            is_seek_enabled: true,
            duration_ticks: 90 * TICKS_PER_SECOND,
            ..Default::default()
        };
        media.update(snapshot.clone());
        assert!(media.press((122.0, 85.735)));
        media.drag(211.5);
        assert_eq!(media.times(), ("0:45".to_owned(), "1:30".to_owned()));
        let limit = MediaTransportLogic::clamp_user_seek_target(i64::MAX, snapshot.duration_ticks);
        assert_eq!(
            media.release((380.0, 100.0), 100.0),
            Some((TransportAction::Seek, limit))
        );
        assert!(media.press((150.0, 85.735)));
        media.update(MediaSnapshot {
            track: "Other".into(),
            ..snapshot
        });
        assert_eq!(media.release((200.0, 85.735), 500.0), None);
        media.update(MediaSnapshot::default());
        assert!(!media.active());
        assert!(!media.press((150.0, 85.735)));
        assert_eq!(media.release((200.0, 85.735), 600.0), None);
    }

    #[test]
    fn album_palette_tweens_smoothly_and_keeps_receive_neutral() -> Result<()> {
        let mut player = Playback::default();
        let mut frame = crate::motion::Frame::default();
        let cover = crate::artwork::dark_crimson_cover();
        player.artwork.receive(0, Some(cover.clone()), 0.0);
        player.sample(&mut frame, 0.0, false);
        assert_eq!(frame.transport.palette, MediaPalette::default());
        assert!(!player.moving(0.0));
        player.artwork.receive(0, None, 50.0);
        player.artwork.load_with_backdrop(cover, 100.0)?;
        let expected = MediaPalette::from_tint(player.artwork.tint());
        assert!(
            expected.progress_start[0] >= 140
                && expected.progress_start[0] > expected.progress_start[1].saturating_mul(3)
        );
        player.sample(&mut frame, 100.0, false);
        assert!(player.moving(100.0));
        player.sample(&mut frame, 310.0, false);
        assert_ne!(frame.transport.palette, MediaPalette::default());
        assert_ne!(frame.transport.palette, expected);
        assert!(player.moving(520.0));
        player.sample(&mut frame, 600.0, false);
        assert_eq!(frame.transport.palette, expected);
        assert!(!player.moving(600.0));
        player.artwork.receive(0, None, 700.0);
        player.sample(&mut frame, 700.0, false);
        assert!(player.moving(900.0));
        player.sample(&mut frame, 1100.0, false);
        assert_eq!(frame.transport.palette, MediaPalette::default());
        assert!(!player.moving(1100.0));
        Ok(())
    }

    #[test]
    fn empty_timeline_distinguishes_zero_pending_and_live() {
        let mut player = Playback::default();
        assert_eq!(player.times(), ("0:00".into(), "0:00".into()));
        player.snapshot.is_indeterminate = true;
        assert_eq!(player.times(), (String::new(), "LIVE".into()));
        player.snapshot.is_timeline_pending = true;
        assert_eq!(player.times(), ("0:00".into(), "--:--".into()));
    }

    #[test]
    fn identical_progress_snapshots_do_not_extend_an_external_seek() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            track: "Song".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        };
        player.update(song.clone());
        song.position_ticks = 80 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 100.0, false);
        let expected = player.active_fraction(180.0);
        player.update_animated(song.clone(), 115.0, false);
        assert_eq!(player.active_fraction(180.0), expected);
        song.position_ticks = 81 * TICKS_PER_SECOND;
        player.update_animated(song, 150.0, false);
        assert!(!player.seek_tween.animating(520.0));
    }

    #[test]
    fn external_seek_uses_ticks_for_long_tracks_track_changes_and_active_drag() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "podcast".into(),
            track: "Episode 1".into(),
            duration_ticks: 7200 * TICKS_PER_SECOND,
            position_ticks: 3600 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            is_playing: true,
            ..Default::default()
        };
        player.update(song.clone());
        song.position_ticks = 3601 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 100.0, false);
        assert!(!player.seek_tween.animating(120.0));
        assert_eq!(player.position, 3601 * TICKS_PER_SECOND);
        song.position_ticks = 3616 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 200.0, false);
        assert!(player.seek_tween.animating(260.0));
        let mid = player.active_fraction(260.0);
        assert!(mid > 3601.0 / 7200.0 && mid < 3616.0 / 7200.0);
        assert!(!player.seek_tween.animating(500.0));
        song.position_ticks = 3606 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 600.0, false);
        let back = player.active_fraction(660.0);
        assert!(player.seek_tween.animating(660.0));
        assert!(back < 3616.0 / 7200.0 && back > 3606.0 / 7200.0);
        assert!(player.press_at((150.0, 85.735), 1000.0, false));
        player.drag_at(211.5, 1020.0);
        assert!(player.is_seek_dragging());
        let dragged = player.position;
        song.position_ticks = 6000 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 1040.0, false);
        assert!(player.is_seek_dragging());
        assert_eq!(player.position, dragged);
        assert!(!player.seek_tween.animating(1060.0));
        song.track = "Episode 2".into();
        song.position_ticks = 0;
        player.update_animated(song, 1100.0, false);
        assert!(!player.is_seeking() && !player.is_seek_dragging());
        assert_eq!(player.position, 0);
        assert!(player.seek_tween.animating(1160.0));
    }

    #[test]
    fn empty_and_live_playback_reject_seek_press_but_keep_transport_buttons() {
        let mut player = Playback::default();
        assert!(!player.active() && !player.can_seek());
        assert!(!player.press_at((200.0, 85.735), 10.0, false));
        assert!(player.held.is_none() && !player.is_seeking() && !player.is_seek_dragging());
        assert!(player.hover(Some((200.0, 85.735)), 20.0, false));
        assert!(player.press_at((211.5, 122.0), 30.0, false));
        assert_eq!(
            player.release_at((211.5, 122.0), 40.0, false),
            Some((TransportAction::TogglePlayPause, 0))
        );
        assert_eq!(
            player.activate_button(TransportAction::Next, 350.0, false),
            Some((TransportAction::Next, 0))
        );
        player.update(MediaSnapshot {
            track: "Live Broadcast".into(),
            is_playing: true,
            is_indeterminate: true,
            is_seek_enabled: true,
            duration_ticks: 7200 * TICKS_PER_SECOND,
            ..Default::default()
        });
        assert!(player.active() && !player.can_seek());
        assert!(!player.press_at((200.0, 85.735), 400.0, false));
        assert!(player.held.is_none() && !player.is_seek_dragging());
        assert!(player.press_at((138.0, 122.0), 700.0, false));
        assert_eq!(
            player.release_at((138.0, 122.0), 710.0, false),
            Some((TransportAction::Previous, 0))
        );
        player.update(MediaSnapshot {
            track: "VOD".into(),
            is_playing: true,
            is_seek_enabled: true,
            duration_ticks: 100 * TICKS_PER_SECOND,
            ..Default::default()
        });
        assert!(player.can_seek());
        assert!(player.press_at((150.0, 85.735), 1000.0, false));
        assert!(player.is_seeking() && !player.is_seek_dragging());
        player.drag_at(160.0, 1020.0);
        assert!(player.is_seeking() && !player.is_seek_dragging());
        player.drag_at(211.5, 1040.0);
        assert!(player.is_seeking() && player.is_seek_dragging());
        assert!(player.release_at((211.5, 85.735), 1060.0, false).is_some());
        assert!(!player.is_seeking() && !player.is_seek_dragging());
    }

    #[test]
    fn switching_players_releases_the_previous_canvas_with_a_fade() {
        let mut player = Playback::default();
        player.snapshot.session_key = "first".into();
        player.lyrics.canvas_url = Some("https://canvaz.scdn.co/first.mp4".into());
        player.video.frame = Some(image::RgbaImage::new(2, 2));
        player.video.started = 0.0;
        player.update_animated(
            MediaSnapshot {
                session_key: "second".into(),
                track: "Another".into(),
                ..Default::default()
            },
            600.0,
            false,
        );
        assert!(player.video.frame.is_none());
        assert!(player.lyrics.canvas_url.is_none());
        assert!((player.video.canvas_opacity(720.0, false) - 0.75).abs() < 1e-6);
        assert!(player.video.visible_frame(850.0, false).is_none());
    }

    #[test]
    fn sync_video_preserves_fade_out_across_hidden_frames_and_keeps_canvas_url() {
        let mut player = Playback::default();
        let url = "https://canvaz.scdn.co/a.mp4";
        player.lyrics.set_active_for_test(true);
        player.lyrics.canvas_url = Some(url.into());
        player.video.frame = Some(image::RgbaImage::new(2, 2));
        player.video.started = 0.0;
        let compact = crate::lyrics::Presentation {
            expanded: false,
            reduced: false,
        };
        player.set_now(600.0);
        player.sync_video(compact, 0);
        assert!(player.video.visible_frame(660.0, false).is_some());
        player.set_now(660.0);
        player.sync_video(compact, 0);
        player.set_now(720.0);
        player.sync_video(compact, 0);
        assert!((player.video.canvas_opacity(720.0, false) - 0.75).abs() < 1e-6);
        player.set_now(860.0);
        player.sync_video(compact, 0);
        assert!(player.video.visible_frame(860.0, false).is_none());
        assert!(player.video.blur_fallback_opacity(860.0, false) < 1.0);
        assert!(player.video.animating(860.0, false));
        player.video.advance(950.0, false);
        assert!(!player.video.animating(950.0, false));
        assert_eq!(player.lyrics.canvas_url.as_deref(), Some(url));
    }

    #[test]
    fn repeated_snapshots_do_not_restart_play_morph_or_override_a_live_seek() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            track: "Title".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        };
        player.update(song.clone());
        song.is_playing = true;
        player.update_animated(song.clone(), 100.0, false);
        player.update_animated(song.clone(), 190.0, false);
        assert!(!player.play_morph.animating(280.0));
        assert!(player.press_at((211.5, 85.0), 300.0, false));
        assert_eq!(player.times().0, "0:50");
        song.is_seek_enabled = false;
        song.position_ticks = TICKS_PER_SECOND;
        player.update_animated(song, 330.0, false);
        assert!(!player.is_seeking());
        assert_eq!(player.position, TICKS_PER_SECOND);
        assert!(player.release_at((170.0, 85.0), 340.0, false).is_none());
    }

    #[test]
    fn play_pause_toggle_holds_morph_across_slow_smtc_ignores_stale_ticks_and_reverts_on_timeout() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            track: "Title".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_playing: true,
            ..Default::default()
        };
        player.update(song.clone());
        assert!(player.press_at((211.5, 114.0), 90.0, false));
        assert!(player.release_at((211.5, 114.0), 100.0, false).is_some());

        player.update_animated(song.clone(), 150.0, false);
        assert!(player.play_morph.value(200.0) < 0.5);

        let mut late_frame = crate::motion::Frame::default();
        player.sample(&mut late_frame, 350.0, false);
        assert!((late_frame.transport.play_morph - 0.0).abs() < 1e-6);
        assert!(late_frame.transport.play_morph_animating);

        song.is_playing = false;
        player.update_animated(song, 400.0, false);
        assert!(player.pending_play.is_none());
        assert!(!player.play_morph.animating(410.0));
        assert!((player.play_morph.value(410.0) - 0.0).abs() < 1e-6);

        assert!(player.press_at((211.5, 114.0), 690.0, false));
        assert!(player.release_at((211.5, 114.0), 700.0, false).is_some());
        player.set_now(1600.0);
        assert!(player.pending_play.is_none());
        assert!(player.play_morph.animating(1650.0));
        assert!((player.play_morph.value(1780.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn pending_pause_holds_progress_and_lyrics_until_confirmation_or_timeout() {
        for reduced in [false, true] {
            let mut player = Playback::default();
            let mut song = MediaSnapshot {
                track: "Title".into(),
                duration_ticks: 100 * TICKS_PER_SECOND,
                position_ticks: 10 * TICKS_PER_SECOND,
                is_playing: true,
                ..Default::default()
            };
            player.update(song.clone());
            player.lyrics.set_active_for_test(true);
            let toggle = TransportAction::TogglePlayPause;
            assert!(player.activate_button(toggle, 100.0, reduced).is_some());
            song.position_ticks += 300 * TICKS_PER_MILLISECOND;
            player.update_animated(song.clone(), 400.0, reduced);
            player.apply_host_progress(song.position_ticks + TICKS_PER_MILLISECOND);
            player.sample(&mut crate::motion::Frame::default(), 420.0, false);
            assert_eq!(player.position, 10 * TICKS_PER_SECOND);
            assert_eq!(player.lyrics.position, player.position);

            player.set_now(100.0 + PENDING_PLAY_TIMEOUT_MS);
            player.apply_host_progress(song.position_ticks);
            assert_eq!(player.position, song.position_ticks);
            assert!(player.activate_button(toggle, 1100.0, reduced).is_some());
            song.is_playing = false;
            song.position_ticks += 50 * TICKS_PER_MILLISECOND;
            player.update_animated(song.clone(), 1200.0, reduced);
            assert_eq!(player.position, song.position_ticks);
            assert!(player.pending_play.is_none());
        }
    }

    #[test]
    fn reduced_motion_settles_active_transport_text_pin_and_seek() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            track: "Title".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        };
        player.update(song.clone());
        song.track = "Next".into();
        song.is_playing = true;
        player.update_animated(song, 10.0, false);
        player.set_pin(true, Some(15.0));
        player.hover(Some((211.5, 85.0)), 20.0, false);
        player.animate_external_seek(50 * TICKS_PER_SECOND, 30.0, false);
        player.set_reduced(true);
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 40.0, false);
        assert_eq!(frame.pin, 1.0);
        assert_eq!(frame.transport.seek_hover, 1.0);
        assert_eq!(frame.transport.play_morph, 1.0);
        assert!(frame.transport.text[0].outgoing.is_none());
        assert!(!player.moving(40.0));
    }

    #[test]
    fn marquee_holds_at_home_between_loops() {
        assert_eq!(marquee_offset(1000.0, 25.0), marquee_offset(5700.0, 25.0));
        assert_eq!(marquee_offset(5000.0, 25.0), 0.0);
        let tiny = edge_fade(40.0, -0.2);
        assert!((tiny.0 - 0.2).abs() < 1e-9 && (tiny.1 - 18.0).abs() < 1e-9);
    }

    #[test]
    fn marquee_scrolls_long_title_with_edge_fade_and_stops_when_collapsed() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Very Long Song Title That Exceeds Media Viewport Width".into(),
            artist: "M83".into(),
            ..Default::default()
        });
        let mut frame = crate::motion::Frame {
            page: vnotch_core::platform::NotchView::Media,
            content_alpha: 1.0,
            ..Default::default()
        };
        player.sample(&mut frame, 0.0, false);
        let t0 = frame.transport.text[0].incoming;
        assert!(frame.transport.text_animating && player.moving(0.0));
        assert!(t0.x.abs() < 1e-9 && t0.fade.0.abs() < 1e-9 && t0.fade.1 > 1.0);
        let a0 = frame.transport.text[1].incoming;
        assert!(a0.fade.0.abs() < 1e-9 && a0.fade.1.abs() < 1e-9);
        player.sample(&mut frame, 899.0, false);
        assert!(frame.transport.text[0].incoming.x.abs() < 1e-9);
        player.sample(&mut frame, 1600.0, false);
        let mid = frame.transport.text[0].incoming;
        assert!(mid.x < -1.0 && mid.fade.0 > 0.0 && mid.fade.1 > 0.0);
        frame.page = vnotch_core::platform::NotchView::Compact;
        player.sample(&mut frame, 1700.0, false);
        let end = frame.transport.text[0].incoming;
        assert!(!player.moving(1700.0) && end.x.abs() < 1e-9);
        assert!(end.fade.0.abs() < 1e-9 && end.fade.1.abs() < 1e-9);
    }

    #[test]
    fn text_cross_morph_throttles_single_field_and_swaps_unthrottled_on_track_change() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            track: "Song One".into(),
            artist: "Artist One".into(),
            ..Default::default()
        };
        let mut frame = crate::motion::Frame {
            page: vnotch_core::platform::NotchView::Media,
            content_alpha: 1.0,
            ..Default::default()
        };
        player.update_animated(song.clone(), 0.0, false);
        player.update_title_text("Song Two", 100.0, false);
        player.sample(&mut frame, 250.0, false);
        assert_eq!(player.outgoing_text(0), Some("Song One"));
        assert!(frame.transport.text[0].incoming.x > 0.0);
        assert!(frame.transport.text[0].outgoing.is_some_and(|o| o.x < 0.0));
        player.update_title_text("Song Three", 250.0, false);
        player.sample(&mut frame, 499.0, false);
        assert_eq!(player.display_text(0), "Song Two");
        player.sample(&mut frame, 500.0, false);
        assert_eq!(player.display_text(0), "Song Three");
        (song.track, song.artist) = ("Track B".into(), "Artist B".into());
        player.update_animated(song, 550.0, false);
        assert_eq!(
            (player.display_text(0), player.display_text(1)),
            ("Track B", "Artist B")
        );
        player.sample(&mut frame, 1200.0, false);
        assert!(!player.moving(1200.0));
    }

    #[test]
    fn previous_track_rewinds_to_zero_then_skips_on_consecutive_press() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Track".into(),
            duration_ticks: 120 * TICKS_PER_SECOND,
            position_ticks: 45 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        });
        assert!(player.prepare_previous_track(1000.0, false));
        assert_eq!(player.position, 0);
        assert_eq!(player.pending_seek_notify, Some(0));
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 1060.0, false);
        assert!(frame.transport.seek_fraction.is_some_and(|f| f > 0.05));
        assert_ne!(player.times().0, "0:00");
        player.apply_progress_tick(45 * TICKS_PER_SECOND);
        assert_eq!(player.position, 0);
        player.position = 20 * TICKS_PER_SECOND;
        assert!(!player.prepare_previous_track(2500.0, false));
        player.position = 3 * TICKS_PER_SECOND;
        assert!(player.prepare_previous_track(7000.0, false));
        player.position = 2 * TICKS_PER_SECOND;
        assert!(!player.prepare_previous_track(12_000.0, false));
    }

    #[test]
    fn same_title_different_artist_resets_track_state_and_rewinds_progress() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "Spotify.exe|0".into(),
            track: "Home".into(),
            artist: "Artist A".into(),
            duration_ticks: 180 * TICKS_PER_SECOND,
            position_ticks: 90 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            is_playing: true,
            ..Default::default()
        };
        player.update_animated(song.clone(), 0.0, false);
        player.notify_user_seek(90 * TICKS_PER_SECOND, 100.0, false);
        assert!(player.seek_guard.is_some());

        song.artist = "Artist B".into();
        song.position_ticks = 0;
        player.update_animated(song, 200.0, false);
        assert!(player.seek_guard.is_none());
        assert_eq!(player.position, 0);
        assert_eq!(player.display_text(1), "Artist B");
        assert!(player.active_fraction(240.0) > 0.05 && player.active_fraction(240.0) < 0.5);
    }

    #[test]
    fn pin_reveal_animates_without_pin_bounce_squish() {
        let mut player = Playback::default();
        player.set_pin(true, Some(100.0));
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 140.0, false);
        assert!(frame.pin > 0.0 && frame.pin < 1.0);
        assert!((frame.transport.pin_scale - 1.0).abs() < 1e-9);
        assert!((player.pin_scale(140.0) - 1.0).abs() < 1e-9);
        player.sample(&mut frame, 140.0, true);
        assert!((frame.transport.pin_scale - 1.0).abs() < 1e-9);
        assert!(!player.moving(140.0));
    }

    #[test]
    fn playing_snapshot_does_not_clobber_extrapolated_position_backward() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            track: "Live Song".into(),
            is_playing: true,
            duration_ticks: 120 * TICKS_PER_SECOND,
            position_ticks: 10 * TICKS_PER_SECOND,
            ..Default::default()
        };
        player.update_animated(song.clone(), 0.0, false);
        player.apply_progress_tick(25 * TICKS_PER_SECOND);
        song.is_pinned = true;
        player.update_animated(song.clone(), 100.0, false);
        assert_eq!(player.position, 25 * TICKS_PER_SECOND);
        song.position_ticks = 24 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 200.0, false);
        assert_eq!(player.position, 25 * TICKS_PER_SECOND);
        song.position_ticks = 5 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 300.0, false);
        assert_eq!(player.position, 5 * TICKS_PER_SECOND);
        player.apply_progress_tick(20 * TICKS_PER_SECOND);
        song.is_playing = false;
        song.position_ticks = 19 * TICKS_PER_SECOND;
        player.update_animated(song, 400.0, false);
        assert_eq!(player.position, 19 * TICKS_PER_SECOND);
    }

    #[test]
    fn track_text_hit_matches_expanded_title_artist_band() {
        let mut frame = crate::motion::Frame {
            page: vnotch_core::platform::NotchView::Media,
            content_alpha: 1.0,
            playback_alpha: 1.0,
            content_y: 4.0,
            ..Default::default()
        };
        frame.width = frame.expanded_width();
        assert!(track_text_hit(&frame, false, (180.0, 42.0)));
        assert!(track_text_hit(&frame, false, (260.0, 62.0)));
        assert!(!track_text_hit(&frame, false, (63.0, 50.0)));
        assert!(!track_text_hit(&frame, false, (180.0, 82.0)));
        frame.content_y = 8.5;
        assert!(track_text_hit(&frame, true, (180.0, 42.0)));
        assert!(!track_text_hit(&frame, true, (180.0, 86.0)));
        frame.page = vnotch_core::platform::NotchView::Compact;
        assert!(!track_text_hit(&frame, false, (180.0, 42.0)));
    }

    #[test]
    fn indeterminate_stream_pulses_when_playing_and_idles_when_collapsed() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Live Radio".into(),
            is_playing: true,
            is_indeterminate: true,
            ..Default::default()
        });
        let mut frame = crate::motion::Frame {
            page: vnotch_core::platform::NotchView::Media,
            content_alpha: 1.0,
            ..Default::default()
        };
        player.sample(&mut frame, 0.0, false);
        assert!(player.moving(0.0));
        assert!((frame.transport.indeterminate_alpha.unwrap() - 0.3).abs() < 1e-6);
        player.sample(&mut frame, 1000.0, false);
        assert!((frame.transport.indeterminate_alpha.unwrap() - 0.8).abs() < 1e-6);
        player.snapshot.is_playing = false;
        player.sample(&mut frame, 1200.0, false);
        assert!((frame.transport.indeterminate_alpha.unwrap() - 0.55).abs() < 1e-6);
        assert!(!player.moving(1200.0));
        player.snapshot.is_playing = true;
        frame.page = vnotch_core::platform::NotchView::Compact;
        player.sample(&mut frame, 1300.0, false);
        assert!(!player.moving(1300.0));
    }

    #[test]
    fn drag_and_final_release_animate_from_the_visible_position() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Track".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        });
        assert!(player.press_at((150.0, 85.0), 100.0, false));
        let before = player.active_fraction(120.0);
        player.drag_at(270.0, 120.0);
        assert_eq!(player.active_fraction(120.0), before);
        let mid = player.active_fraction(140.0);
        assert!(mid > before && mid < player.fraction());
        let cmd = player.release_at((211.5, 85.0), 140.0, false);
        assert_eq!(cmd, Some((TransportAction::Seek, 50 * TICKS_PER_SECOND)));
        assert_eq!(player.active_fraction(140.0), mid);
        assert_eq!(player.active_fraction(200.0), 0.5);
    }

    #[test]
    fn host_seek_animates_before_the_matching_snapshot() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            track: "Track".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        };
        player.update(song.clone());
        player.set_now(100.0);
        player.apply_host_progress(TICKS_PER_SECOND);
        assert!(!player.seek_animating(100.0));
        song.position_ticks = 80 * TICKS_PER_SECOND;
        player.apply_host_progress(song.position_ticks);
        let mid = player.active_fraction(180.0);
        assert!(mid > 0.01 && mid < 0.8);
        player.update_animated(song, 180.0, false);
        assert_eq!(player.active_fraction(180.0), mid);
        assert!(!player.seek_animating(530.0));
    }

    #[test]
    fn click_to_seek_preserves_tween_on_release_until_drag_threshold() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Track".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        });
        assert!(player.press_at((211.5, 85.735), 100.0, false));
        assert!(player.is_seeking());
        player.drag_at(225.0, 120.0);
        let cmd = player.release_at((225.0, 85.735), 130.0, false);
        assert_eq!(cmd, Some((TransportAction::Seek, 50 * TICKS_PER_SECOND)));
        assert!(!player.is_seeking());
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 150.0, false);
        assert!(
            frame
                .transport
                .seek_fraction
                .is_some_and(|f| f > 0.0 && f < 0.5)
        );
        assert!(player.press_at((122.0, 85.735), 400.0, false));
        player.drag_at(211.5, 420.0);
        assert_eq!(player.times(), ("0:50".to_owned(), "1:40".to_owned()));
        assert_eq!(
            player.release_at((211.5, 85.735), 430.0, false),
            Some((TransportAction::Seek, 50 * TICKS_PER_SECOND))
        );
    }

    #[test]
    fn track_change_next_external_seek_and_catch_up_animate_progress() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            track: "First".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            position_ticks: 60 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        };
        player.update_animated(song.clone(), 0.0, false);
        assert!(
            player
                .command(TransportAction::Next, 100.0, 250.0)
                .is_some()
        );
        let mut frame = crate::motion::Frame::default();
        player.sample(&mut frame, 180.0, false);
        assert!(frame.transport.seek_fraction.is_none());
        assert_eq!(player.position, 60 * TICKS_PER_SECOND);
        song.track = "Second".into();
        song.position_ticks = 0;
        player.position = 50 * TICKS_PER_SECOND;
        player.update_animated(song, 500.0, false);
        player.sample(&mut frame, 580.0, false);
        assert!(
            frame
                .transport
                .seek_fraction
                .is_some_and(|f| f > 0.01 && f < 0.5)
        );
        player.animate_external_seek(80 * TICKS_PER_SECOND, 1000.0, false);
        player.sample(&mut frame, 1080.0, false);
        assert!(
            frame
                .transport
                .seek_fraction
                .is_some_and(|f| f > 0.05 && f < 0.8)
        );
        player.last_rendered_fraction = 0.1;
        player.start_expand_catch_up(1500.0, false);
        player.sample(&mut frame, 1620.0, false);
        assert!(
            frame
                .transport
                .seek_fraction
                .is_some_and(|f| f > 0.1 && f < 0.8)
        );
    }

    #[test]
    fn expanding_notch_renders_live_progress_without_backward_catch_up_jerk() {
        use vnotch_core::platform::NotchView;
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            track: "Song".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            position_ticks: 20 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            is_playing: true,
            ..Default::default()
        };
        let mut frame = crate::motion::Frame {
            page: NotchView::Media,
            content_alpha: 1.0,
            ..Default::default()
        };
        player.update_animated(song.clone(), 0.0, false);
        player.sample(&mut frame, 100.0, false);
        frame.page = NotchView::Compact;
        frame.content_alpha = 0.0;
        player.sample(&mut frame, 200.0, false);
        song.position_ticks = 70 * TICKS_PER_SECOND;
        player.update_animated(song, 50_000.0, false);
        frame.page = NotchView::Media;
        frame.content_alpha = 0.8;
        player.sample(&mut frame, 50_100.0, true);
        assert!(frame.transport.seek_fraction.is_none());
        frame.content_alpha = 1.0;
        player.sample(&mut frame, 50_450.0, false);
        assert!(frame.transport.seek_fraction.is_none());
        assert!((player.fraction() - 0.7).abs() < 1e-6);
    }

    #[test]
    fn click_to_seek_follows_wpf_progress_spring_cadence_instead_of_180ms_snap() {
        let mut player = Playback::default();
        player.update(MediaSnapshot {
            track: "Track".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            ..Default::default()
        });
        assert!(player.press_at((211.5, 85.735), 100.0, false));
        let early = player.active_fraction(190.0);
        assert!(early > 0.05 && early < 0.35);
        assert!(player.seek_animating(320.0));
        assert!(player.active_fraction(700.0) > 0.45);
        assert!(!player.seek_animating(1550.0));
        assert!((player.active_fraction(1550.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn marquee_fade_and_scroll_stay_active_while_opening_and_reopening() -> Result<()> {
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: false,
            widget: true,
        })?;
        view.playback.update(MediaSnapshot {
            track: "Sóng Gió | ICM x JACK | OFFICIAL MUSIC VIDEO".into(),
            artist: "ICM Entertainment".into(),
            is_playing: true,
            ..Default::default()
        });
        view.toggle(0.0);
        let mid_open = view.frame(150.0);
        assert!(view.running() && mid_open.playback_alpha > 0.0);
        let fade_mid = mid_open.transport.text[0].incoming.fade;
        assert!(fade_mid.1 > 1.0);
        let settled = view.frame(620.0);
        assert!(!view.running());
        assert!((fade_mid.1 - settled.transport.text[0].incoming.fade.1).abs() < 1e-9);
        let scrolling = view.frame(1800.0);
        let scroll_fade = scrolling.transport.text[0].incoming.fade;
        assert!(scroll_fade.0 > 1.0 && scroll_fade.1 > 1.0);
        view.toggle(1850.0);
        let _ = view.frame(1900.0);
        view.toggle(1950.0);
        let reopening = view.frame(2050.0);
        assert!(view.running());
        let reopen_fade = reopening.transport.text[0].incoming.fade;
        assert!(reopen_fade.0 > 1.0 && reopen_fade.1 > 1.0);
        Ok(())
    }

    #[test]
    fn seek_release_guards_stale_ticks_and_snapshots_and_keeps_click_time() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            track: "Track".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            position_ticks: 10 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            is_playing: true,
            ..Default::default()
        };
        player.update(song.clone());
        assert!(player.press_at((211.5, 85.735), 100.0, false));
        assert_eq!(
            player.release_at((211.5, 85.735), 130.0, false),
            Some((TransportAction::Seek, 50 * TICKS_PER_SECOND))
        );
        assert_eq!(player.pending_seek_notify, Some(50 * TICKS_PER_SECOND));
        assert_eq!(player.times().0, "0:50");
        player.set_now(150.0);
        player.apply_progress_tick(10 * TICKS_PER_SECOND);
        assert_eq!(player.position, 50 * TICKS_PER_SECOND);
        player.set_now(200.0);
        player.apply_progress_tick(51 * TICKS_PER_SECOND);
        assert!((player.seek_spring.state.target_ratio - 0.51).abs() < 1e-6);
        song.position_ticks = 10 * TICKS_PER_SECOND;
        player.update_animated(song.clone(), 220.0, false);
        assert_eq!(player.position, 51 * TICKS_PER_SECOND);
        assert!(!player.seek_tween.animating(240.0));
        song.position_ticks = 51 * TICKS_PER_SECOND;
        player.update_animated(song, 300.0, false);
        assert!(player.seek_guard.is_none());
    }

    #[test]
    fn next_without_track_change_keeps_live_progress_and_non_seekable_prev_does_not_reset() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            track: "First".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            position_ticks: 60 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            is_playing: true,
            ..Default::default()
        };
        player.update_animated(song.clone(), 0.0, false);
        assert!(
            player
                .command(TransportAction::Next, 100.0, 250.0)
                .is_some()
        );
        assert_eq!(player.position, 60 * TICKS_PER_SECOND);
        player.set_now(140.0);
        player.apply_progress_tick(62 * TICKS_PER_SECOND);
        assert_eq!(player.position, 62 * TICKS_PER_SECOND);
        song.track = "Second".into();
        song.position_ticks = 0;
        player.update_animated(song.clone(), 180.0, false);
        assert!(player.active_fraction(220.0) > 0.05 && player.active_fraction(220.0) < 0.62);

        song.is_seek_enabled = false;
        song.position_ticks = 40 * TICKS_PER_SECOND;
        player.update(song);
        assert!(!player.prepare_previous_track(1000.0, false));
        assert_eq!(player.position, 40 * TICKS_PER_SECOND);
    }

    #[test]
    fn repeated_pending_updates_keep_the_rewind_and_elapsed_label() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "player".into(),
            track: "First".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            position_ticks: 70 * TICKS_PER_SECOND,
            ..Default::default()
        };
        player.update(song.clone());
        song.duration_ticks = 0;
        song.position_ticks = 0;
        song.is_indeterminate = true;
        song.is_timeline_pending = true;
        player.update_animated(song.clone(), 100.0, false);
        assert_eq!(player.times().0, "1:10");
        player.update_animated(song.clone(), 170.0, false);
        let mid = player.active_fraction(170.0);
        assert!(mid > 0.0 && mid < 0.7);
        assert!(!player.times().0.is_empty());
        song.track = "Next".into();
        player.update_animated(song, 220.0, false);
        assert!(player.active_fraction(220.0) < mid);
        player.set_now(600.0);
        assert_eq!(player.times().0, "0:00");
    }

    #[test]
    fn pending_timeline_track_switch_rewinds_without_live_shimmer() {
        let mut player = Playback::default();
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            track: "First".into(),
            duration_ticks: 100 * TICKS_PER_SECOND,
            position_ticks: 70 * TICKS_PER_SECOND,
            is_seek_enabled: true,
            is_playing: true,
            ..Default::default()
        };
        player.update_animated(song.clone(), 0.0, false);
        song.track = "Next".into();
        song.duration_ticks = 0;
        song.position_ticks = 0;
        song.is_indeterminate = true;
        song.is_timeline_pending = true;
        player.update_animated(song, 100.0, false);
        let mut frame = crate::motion::Frame {
            page: vnotch_core::platform::NotchView::Media,
            content_alpha: 1.0,
            ..Default::default()
        };
        player.sample(&mut frame, 160.0, false);
        assert!(frame.transport.indeterminate_alpha.is_none());
        assert!(
            frame
                .transport
                .seek_fraction
                .is_some_and(|f| f > 0.05 && f < 0.7)
        );
    }
}

pub const TRACK_LEFT: f64 = 122.0;
pub const TRACK_WIDTH: f64 = 179.0;
const MARQUEE_PAUSE_MS: f64 = 900.0;
const MARQUEE_MIN_TRAVEL_MS: f64 = 900.0;
const MARQUEE_MAX_TRAVEL_MS: f64 = 14_000.0;
const MARQUEE_MS_PER_DIP: f64 = 40.0;
const MORPH_THROTTLE_MS: f64 = 400.0;
const MORPH_TOTAL_MS: f64 = 600.0;
const PREV_REWIND_THRESHOLD_TICKS: i64 = DEFAULT_REWIND_THRESHOLD_MS * TICKS_PER_MILLISECOND;
const EXTERNAL_SEEK_THRESHOLD_TICKS: u64 = 2 * TICKS_PER_SECOND.unsigned_abs();
#[allow(
    clippy::cast_precision_loss,
    reason = "Small millisecond constant (3000) fits f64 exactly"
)]
const PREV_CONSECUTIVE_WINDOW_MS: f64 = DEFAULT_CONSECUTIVE_REWIND_MS as f64;
const PREV_REWIND_GUARD_MS: f64 = 5000.0;
const USER_SEEK_GUARD_MS: f64 = 1500.0;
pub(crate) type Command = (TransportAction, i64);

enum Work {
    Transport(Command, String),
    Activate(String),
}

pub fn thumbnail_hit(frame: &crate::motion::Frame, island: bool, (x, y): (f64, f64)) -> bool {
    use vnotch_core::platform::NotchView;
    match frame.page {
        NotchView::Compact => {
            let Some(pose) = frame.music else {
                return false;
            };
            if pose.alpha <= 0.0
                || pose.cover_scale <= 0.0
                || frame.device.is_some()
                || frame.notification.is_some()
                || frame.peek.is_some_and(|p| p.holding)
            {
                return false;
            }
            crate::compact_music::compact_geometry(frame, island)
                .is_some_and(|geom| geom.contains_cover((x, y)))
        }
        NotchView::Media if frame.content_alpha * frame.cover_alpha > 0.0 => {
            let left = (frame.width - frame.expanded_width()) * 0.5 + frame.media_x;
            let top = frame.content_y + if island { 3.5 } else { 0.0 };
            (x - left - 63.0).abs() <= 51.0 && (y - top - 78.5).abs() <= 51.0
        }
        _ => false,
    }
}

pub fn track_text_hit(frame: &crate::motion::Frame, island: bool, (x, y): (f64, f64)) -> bool {
    use vnotch_core::platform::NotchView;
    if frame.page != NotchView::Media || frame.content_alpha * frame.playback_alpha <= 0.0 {
        return false;
    }
    let left = (frame.width - frame.expanded_width()) * 0.5 + frame.media_x;
    let text_y = frame.content_y + if island { 3.5 } else { 0.0 } + frame.playback_y + 24.735;
    (left + TRACK_LEFT..=left + TRACK_LEFT + TRACK_WIDTH).contains(&x)
        && (text_y - 1.0..text_y + 47.0).contains(&y)
}

#[derive(Default)]
struct Fade {
    start: f64,
    from: f64,
    target: bool,
    duration: f64,
    curve: Curve,
}

impl Fade {
    fn sample(&self, now: f64) -> f64 {
        let to = f64::from(self.target);
        if self.duration <= 0.0 || now >= self.start + self.duration {
            return to;
        }
        let t = crate::motion::progress(now - self.start, self.duration);
        self.from + (to - self.from) * self.curve.sample(t)
    }

    fn set(&mut self, target: bool, now: f64, (duration, curve): (f64, Curve)) -> bool {
        if self.target == target {
            return false;
        }
        self.from = self.sample(now);
        self.target = target;
        self.duration = duration;
        self.curve = curve;
        self.start = now;
        true
    }

    fn moving(&self, now: f64) -> bool {
        now < self.start + self.duration
    }
}

pub(crate) fn hit((x, y): (f64, f64)) -> Option<TransportAction> {
    if (75.735..95.735).contains(&y) && (TRACK_LEFT..=TRACK_LEFT + TRACK_WIDTH).contains(&x) {
        return Some(TransportAction::Seek);
    }
    if !(109.265..135.265).contains(&y) {
        return None;
    }
    match x {
        122.0..154.0 => Some(TransportAction::Previous),
        195.5..227.5 => Some(TransportAction::TogglePlayPause),
        269.0..301.0 => Some(TransportAction::Next),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaPalette {
    pub progress_start: [u8; 3],
    pub progress_end: [u8; 3],
    pub time_ink: [u8; 3],
    pub title_ink: [u8; 3],
    pub artist_ink: [u8; 3],
    pub visualizer_ink: [u8; 3],
}

impl Default for MediaPalette {
    fn default() -> Self {
        Self {
            progress_start: [255; 3],
            progress_end: [179; 3],
            time_ink: [204; 3],
            title_ink: [255; 3],
            artist_ink: [179; 3],
            visualizer_ink: [255; 3],
        }
    }
}

impl MediaPalette {
    pub fn from_tint(tint: Option<[u8; 3]>) -> Self {
        let Some(v) = tint else {
            return Self::default();
        };
        let title_ink = v.map(|c| crate::render::byte(255.0 - (255.0 - f64::from(c)) * 0.15));
        Self {
            progress_start: v,
            progress_end: v.map(|c| crate::render::byte(f64::from(c) * 0.65)),
            time_ink: v,
            title_ink,
            artist_ink: title_ink.map(|c| crate::render::byte(f64::from(c) * (191.0 / 255.0))),
            visualizer_ink: v,
        }
    }
}

fn quad_out(elapsed: f64, duration: f64) -> f64 {
    if duration <= 0.0 {
        return 1.0;
    }
    let t = progress(elapsed, duration);
    1.0 - (1.0 - t).powi(2)
}

#[derive(Default)]
struct PaletteTween {
    target: Option<[u8; 3]>,
    from: MediaPalette,
    to: MediaPalette,
    start: f64,
    vibrant_ms: f64,
    title_ms: f64,
}

impl PaletteTween {
    fn sync(&mut self, tint: Option<[u8; 3]>, now: f64, instant: bool) {
        if instant {
            self.target = tint;
            self.to = MediaPalette::from_tint(tint);
            self.from = self.to;
            self.vibrant_ms = 0.0;
            self.title_ms = 0.0;
            return;
        }
        if self.target == tint {
            return;
        }
        self.from = self.sample(now);
        self.target = tint;
        self.to = MediaPalette::from_tint(tint);
        self.start = now;
        (self.vibrant_ms, self.title_ms) = if tint.is_some() {
            (420.0, 500.0)
        } else {
            (400.0, 400.0)
        };
    }

    fn sample(&self, now: f64) -> MediaPalette {
        let elapsed = now - self.start;
        let v = quad_out(elapsed, self.vibrant_ms);
        let t = quad_out(elapsed, self.title_ms);
        MediaPalette {
            progress_start: blend_rgb(self.from.progress_start, self.to.progress_start, v),
            progress_end: blend_rgb(self.from.progress_end, self.to.progress_end, v),
            time_ink: blend_rgb(self.from.time_ink, self.to.time_ink, v),
            title_ink: blend_rgb(self.from.title_ink, self.to.title_ink, t),
            artist_ink: blend_rgb(self.from.artist_ink, self.to.artist_ink, t),
            visualizer_ink: blend_rgb(self.from.visualizer_ink, self.to.visualizer_ink, v),
        }
    }

    fn moving(&self, now: f64) -> bool {
        let limit = self.vibrant_ms.max(self.title_ms);
        limit > 0.0 && now < self.start + limit
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextLayerPose {
    pub x: f64,
    pub alpha: f64,
    pub fade: (f64, f64),
}

impl Default for TextLayerPose {
    fn default() -> Self {
        Self {
            x: 0.0,
            alpha: 1.0,
            fade: (0.0, 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextRowPose {
    pub incoming: TextLayerPose,
    pub outgoing: Option<TextLayerPose>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum MarqueeMode {
    #[default]
    Hidden,
    Static,
    Active,
}

fn sine_in_out(t: f64) -> f64 {
    0.5 * (1.0 - (std::f64::consts::PI * t.clamp(0.0, 1.0)).cos())
}

pub(super) fn marquee_offset(elapsed: f64, overflow: f64) -> f64 {
    if overflow <= 1.0 {
        return 0.0;
    }
    let travel =
        (overflow * MARQUEE_MS_PER_DIP).clamp(MARQUEE_MIN_TRAVEL_MS, MARQUEE_MAX_TRAVEL_MS);
    let half = MARQUEE_PAUSE_MS + travel;
    let t = elapsed.max(0.0).rem_euclid(2.0 * half + MARQUEE_PAUSE_MS);
    if t < MARQUEE_PAUSE_MS || t >= 2.0 * half {
        0.0
    } else if t < half {
        -overflow * sine_in_out((t - MARQUEE_PAUSE_MS) / travel)
    } else if t < half + MARQUEE_PAUSE_MS {
        -overflow
    } else {
        -overflow * (1.0 - sine_in_out((t - half - MARQUEE_PAUSE_MS) / travel))
    }
}

fn edge_fade(overflow: f64, scroll_x: f64) -> (f64, f64) {
    if overflow <= 1.0 {
        return (0.0, 0.0);
    }
    let scrolled = (-scroll_x).max(0.0);
    let remaining = (overflow + scroll_x).max(0.0);
    (scrolled.clamp(0.0, 14.0), remaining.clamp(0.0, 18.0))
}

fn empty_shared_str() -> SharedStr {
    share_str("")
}

struct TextRow {
    size: f32,
    current: SharedStr,
    width: f64,
    measured: bool,
    marquee_start: Option<f64>,
    morph_start: Option<f64>,
    last_morph: Option<f64>,
    out_text: SharedStr,
    out_scroll_x: f64,
    out_overflow: f64,
    out_start_alpha: f64,
    pending: Option<(SharedStr, f64)>,
}

impl TextRow {
    fn new(size: f32) -> Self {
        Self {
            size,
            current: empty_shared_str(),
            width: 0.0,
            measured: false,
            marquee_start: None,
            morph_start: None,
            last_morph: None,
            out_text: empty_shared_str(),
            out_scroll_x: 0.0,
            out_overflow: 0.0,
            out_start_alpha: 0.0,
            pending: None,
        }
    }

    fn snap_shared(&mut self, text: &SharedStr) {
        if self.current != *text {
            self.current = Arc::clone(text);
            self.width = 0.0;
            self.measured = text.is_empty();
            self.marquee_start = None;
        }
        self.morph_start = None;
        if !self.out_text.is_empty() {
            self.out_text = empty_shared_str();
        }
        self.out_scroll_x = 0.0;
        self.out_overflow = 0.0;
        self.out_start_alpha = 0.0;
        self.pending = None;
    }

    fn snap(&mut self, text: &str) {
        if &*self.current != text {
            self.current = share_str(text);
            self.width = 0.0;
            self.measured = text.is_empty();
            self.marquee_start = None;
        }
        self.morph_start = None;
        if !self.out_text.is_empty() {
            self.out_text = empty_shared_str();
        }
        self.out_scroll_x = 0.0;
        self.out_overflow = 0.0;
        self.out_start_alpha = 0.0;
        self.pending = None;
    }

    fn overflow(&self) -> f64 {
        if self.width > TRACK_WIDTH {
            self.width - TRACK_WIDTH + 15.0
        } else {
            0.0
        }
    }

    fn scroll_x(&self, now: f64, mode: MarqueeMode) -> f64 {
        if mode != MarqueeMode::Active {
            return 0.0;
        }
        let Some(start) = self.marquee_start else {
            return 0.0;
        };
        marquee_offset(now - start, self.overflow())
    }

    fn incoming_alpha(&self, now: f64) -> f64 {
        match self.morph_start {
            Some(start) => exponential(progress(now - start - 70.0, 500.0), 6.0),
            None => 1.0,
        }
    }

    fn begin_morph(&mut self, next: SharedStr, now: f64, mode: MarqueeMode) {
        self.out_start_alpha = self.incoming_alpha(now);
        self.out_scroll_x = self.scroll_x(now, mode);
        self.out_overflow = self.overflow();
        self.out_text = std::mem::replace(&mut self.current, next);
        self.width = 0.0;
        self.measured = self.current.is_empty();
        self.marquee_start = (mode == MarqueeMode::Active).then_some(now);
        self.morph_start = Some(now);
        self.last_morph = Some(now);
    }

    fn transition_shared(
        &mut self,
        next: &SharedStr,
        (now, reduced): (f64, bool),
        mode: MarqueeMode,
    ) {
        self.pending = None;
        if reduced {
            self.snap_shared(next);
            return;
        }
        if self.current != *next {
            self.begin_morph(Arc::clone(next), now, mode);
        }
    }

    fn update_throttled_shared(
        &mut self,
        next: &SharedStr,
        (now, reduced): (f64, bool),
        mode: MarqueeMode,
    ) {
        if reduced {
            self.snap_shared(next);
            return;
        }
        if self.pending.as_ref().is_some_and(|(p, _)| p == next)
            || (self.pending.is_none() && self.current == *next)
        {
            return;
        }
        if let Some(last) = self.last_morph
            && now - last < MORPH_THROTTLE_MS
        {
            self.pending = Some((Arc::clone(next), last + MORPH_THROTTLE_MS));
            return;
        }
        self.pending = None;
        self.begin_morph(Arc::clone(next), now, mode);
    }

    fn ensure_measured(&mut self, font: &mut Option<crate::text::Font>) {
        if self.measured {
            return;
        }
        if self.current.is_empty() {
            self.width = 0.0;
            self.measured = true;
            return;
        }
        let measure_font = match font.as_mut() {
            Some(f) => f,
            None => match crate::text::Font::new(96) {
                Ok(f) => font.insert(f),
                Err(_) => return,
            },
        };
        if let Ok(label) = measure_font.label(&self.current, self.size) {
            self.width = label.advance;
            self.measured = true;
        }
    }

    fn sync(&mut self, font: &mut Option<crate::text::Font>, now: f64, mode: MarqueeMode) {
        if self.pending.as_ref().is_some_and(|&(_, due)| now >= due)
            && let Some((next, _)) = self.pending.take()
            && self.current != next
        {
            self.begin_morph(next, now, mode);
        }
        if self.morph_start.is_some_and(|s| now - s >= MORPH_TOTAL_MS) {
            self.morph_start = None;
            if !self.out_text.is_empty() {
                self.out_text = empty_shared_str();
            }
        }
        if mode == MarqueeMode::Hidden {
            self.marquee_start = None;
            return;
        }
        self.ensure_measured(font);
        if mode == MarqueeMode::Active && self.overflow() > 1.0 {
            self.marquee_start.get_or_insert(now);
        } else {
            self.marquee_start = None;
        }
    }

    fn outgoing_pose(&self, elapsed: f64) -> Option<TextLayerPose> {
        let alpha = self.out_start_alpha * (1.0 - progress(elapsed, 350.0).powi(2));
        (alpha > 0.001 && !self.out_text.is_empty()).then(|| TextLayerPose {
            x: self.out_scroll_x - 18.0 * progress(elapsed, 400.0).powi(2),
            alpha,
            fade: edge_fade(self.out_overflow, self.out_scroll_x),
        })
    }

    fn sample(&self, now: f64, mode: MarqueeMode) -> TextRowPose {
        let scroll_x = self.scroll_x(now, mode);
        let fade = if mode == MarqueeMode::Hidden {
            (0.0, 0.0)
        } else {
            edge_fade(self.overflow(), scroll_x)
        };
        let Some(start) = self.morph_start else {
            return TextRowPose {
                incoming: TextLayerPose {
                    x: scroll_x,
                    alpha: 1.0,
                    fade,
                },
                outgoing: None,
            };
        };
        let elapsed = now - start;
        let x = scroll_x + 20.0 * (1.0 - exponential(progress(elapsed, MORPH_TOTAL_MS), 6.0));
        TextRowPose {
            incoming: TextLayerPose {
                x,
                alpha: self.incoming_alpha(now),
                fade,
            },
            outgoing: self.outgoing_pose(elapsed),
        }
    }

    fn moving(&self, now: f64, mode: MarqueeMode) -> bool {
        let morph = self.morph_start.is_some_and(|s| now - s < MORPH_TOTAL_MS);
        let marquee = mode == MarqueeMode::Active && self.overflow() > 1.0;
        morph || self.pending.is_some() || marquee
    }
}

struct MediaText {
    rows: [TextRow; 2],
    font: Option<crate::text::Font>,
    mode: MarqueeMode,
}

impl Default for MediaText {
    fn default() -> Self {
        Self {
            rows: [TextRow::new(14.0), TextRow::new(11.0)],
            font: None,
            mode: MarqueeMode::Hidden,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransportPose {
    pub scales: [f64; 3],
    pub offsets: [(f64, f64); 3],
    pub play_morph: f64,
    pub play_morph_animating: bool,
    pub skip: [f64; 2],
    pub seek_hover: f64,
    pub seek_active: bool,
    pub seek_fraction: Option<f64>,
    pub indeterminate_alpha: Option<f64>,
    pub pin_scale: f64,
    pub palette: MediaPalette,
    pub text: [TextRowPose; 2],
    pub text_animating: bool,
}

impl Default for TransportPose {
    fn default() -> Self {
        Self {
            scales: [1.0; 3],
            offsets: [(0.0, 0.0); 3],
            play_morph: 0.0,
            play_morph_animating: false,
            skip: [0.0; 2],
            seek_hover: 0.0,
            seek_active: false,
            seek_fraction: None,
            indeterminate_alpha: None,
            pin_scale: 1.0,
            palette: MediaPalette::default(),
            text: [TextRowPose::default(); 2],
            text_animating: false,
        }
    }
}

#[derive(Default)]
struct SeekHover {
    start: f64,
    from: f64,
    duration: f64,
    active: bool,
}

impl SeekHover {
    fn sample(&self, now: f64) -> f64 {
        let to = f64::from(self.active);
        if self.duration <= 0.0 || now >= self.start + self.duration {
            return to;
        }
        let t = progress(now - self.start, self.duration);
        let eased = if self.active {
            exponential(t, 6.0)
        } else {
            1.0 - (1.0 - t).powi(3)
        };
        mix(self.from, to, eased)
    }

    fn set(&mut self, active: bool, (now, reduced): (f64, bool)) -> bool {
        if self.active == active {
            return false;
        }
        self.from = self.sample(now);
        self.active = active;
        self.start = now;
        self.duration = if reduced {
            0.0
        } else if active {
            350.0
        } else {
            250.0
        };
        true
    }

    fn moving(&self, now: f64) -> bool {
        self.duration > 0.0 && now < self.start + self.duration
    }
}

#[derive(Clone, Copy)]
struct SeekSpring {
    state: ProgressSpringState,
    started: f64,
    active: bool,
}

impl Default for SeekSpring {
    fn default() -> Self {
        Self {
            state: ProgressSpringState {
                display_ratio: 0.0,
                target_ratio: 0.0,
                spring_target_ratio: 0.0,
                velocity: 0.0,
                settle_frames: 0,
            },
            started: 0.0,
            active: false,
        }
    }
}

impl SeekSpring {
    fn step_to(&self, now: f64) -> (ProgressSpringState, bool) {
        if !self.active || !now.is_finite() {
            return (self.state, false);
        }
        let total_ms = (now - self.started).max(0.0);
        if total_ms <= 0.0 {
            return (self.state, true);
        }
        let mut cur = self.state;
        if total_ms > 1500.0 {
            cur.display_ratio = cur.target_ratio.clamp(0.0, 1.0);
            cur.velocity = 0.0;
            cur.settle_frames = 0;
            return (cur, false);
        }
        let mut elapsed = 0.0;
        while elapsed < total_ms {
            let step_ms = (total_ms - elapsed).min(16.666_666_7);
            elapsed += step_ms;
            if progress_spring_step(&mut cur, step_ms * 0.001, 1.0, elapsed) {
                return (cur, false);
            }
        }
        (cur, true)
    }

    fn animating(&self, now: f64) -> bool {
        self.step_to(now).1
    }

    fn value(&self, now: f64) -> f64 {
        self.step_to(now).0.display_ratio
    }

    fn snap(&mut self, ratio: f64) {
        let clamped = ratio.clamp(0.0, 1.0);
        self.state = ProgressSpringState {
            display_ratio: clamped,
            target_ratio: clamped,
            spring_target_ratio: clamped,
            velocity: 0.0,
            settle_frames: 0,
        };
        self.active = false;
    }

    fn target(&mut self, from: f64, to: f64, (now, reduced): (f64, bool)) {
        let from = from.clamp(0.0, 1.0);
        let to = to.clamp(0.0, 1.0);
        if reduced || (to - from).abs() <= 0.001 {
            self.snap(to);
            return;
        }
        let (mut cur, live) = self.step_to(now);
        if live {
            cur.target_ratio = to;
            cur.settle_frames = 0;
            self.state = cur;
        } else {
            self.state = ProgressSpringState {
                display_ratio: from,
                target_ratio: to,
                spring_target_ratio: from,
                velocity: 0.0,
                settle_frames: 0,
            };
        }
        self.started = now;
        self.active = true;
    }
}

#[derive(Default)]
pub struct Playback {
    pub video: crate::canvas_video::Video,
    pub lyrics: crate::lyrics::Lyrics,
    pin: Fade,
    buttons: [ValueTween; 3],
    presses: [PressBounce; 3],
    play_morph: ValueTween,
    pending_play: Option<(bool, f64)>,
    skip_start: [Option<f64>; 2],
    seek_hover: SeekHover,
    seek_spring: SeekSpring,
    seek_tween: ValueTween,
    rewind_duration_ticks: i64,
    seek_origin: Option<(f64, i64)>,
    seek_flags: u8,
    last_rendered_fraction: f64,
    palette: PaletteTween,
    text: MediaText,
    shared_track: SharedStr,
    shared_artist: SharedStr,
    reduced: bool,
    pub seeking: bool,
    pub snapshot: MediaSnapshot,
    pub artwork: Artwork,
    pub held: Option<TransportAction>,
    position: i64,
    revision: u64,
    last_action: Option<f64>,
    last_now: f64,
    last_prev_rewind: Option<f64>,
    rewind_guard_until: Option<f64>,
    seek_guard: Option<(f64, i64)>,
    pending_seek_notify: Option<i64>,
}

const SEEK_FLAG_DRAGGING: u8 = 1;
const SEEK_FLAG_RENDERED: u8 = 2;
const SEEK_FLAG_COLLAPSED: u8 = 4;
const PENDING_PLAY_TIMEOUT_MS: f64 = 800.0;

fn rewind_duration_ms(delta: f64) -> f64 {
    (280.0 + delta.abs() * 180.0).clamp(300.0, 450.0)
}

fn external_seek_duration_ms(delta: f64) -> f64 {
    (220.0 + delta.abs() * 320.0).clamp(240.0, 420.0)
}

#[cfg(test)]
fn catch_up_duration_ms(gap: f64) -> f64 {
    (400.0 + gap.abs() * 300.0).clamp(400.0, 650.0)
}

fn button_index(action: TransportAction) -> Option<usize> {
    match action {
        TransportAction::Previous => Some(0),
        TransportAction::TogglePlayPause => Some(1),
        TransportAction::Next => Some(2),
        TransportAction::Seek => None,
    }
}

fn skip_progress(start: Option<f64>, now: f64) -> f64 {
    start.map_or(0.0, |s| {
        let t = progress(now - s, 250.0);
        if t >= 1.0 {
            0.0
        } else {
            1.0 - (1.0 - t).powi(2)
        }
    })
}

impl Playback {
    pub(super) fn leave_page(&mut self, now: f64, reduced: bool) {
        self.cancel_press(now);
        self.lyrics.hide_at(now);
        self.video.hide_at(now, reduced);
    }

    pub(super) fn advance_artwork(
        &mut self,
        settings: &NotchSettings,
        (now, reduced): (f64, bool),
        media_visible: bool,
    ) -> f64 {
        self.video.advance(now, reduced);
        self.lyrics.advance_hide(now);
        let expanded = media_visible && self.lyrics.active() && self.video.frame.is_none();
        self.artwork.sync_lyrics(
            settings,
            crate::lyrics::Presentation {
                expanded,
                reduced: self.lyrics.reduced,
            },
            now,
        );
        self.artwork.advance(now)
    }

    pub fn needs_high_fps(&self, now: f64) -> bool {
        self.snapshot.is_playing
            || self.seeking
            || self.artwork.animating()
            || self.lyrics.moving()
            || self.moving(now)
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.lyrics.reduced = reduced;
        if self.reduced == reduced {
            return;
        }
        self.reduced = reduced;
        if reduced {
            self.pin.duration = 0.0;
            self.presses = Default::default();
            self.skip_start = [None; 2];
            for button in &mut self.buttons {
                *button = ValueTween::snap(button.value(f64::INFINITY), Curve::Button);
            }
            self.seek_hover.duration = 0.0;
            self.snap_seek(self.fraction());
            self.play_morph = ValueTween::snap(
                f64::from(self.effective_playing(self.last_now)),
                Curve::QuadInOut,
            );
            self.text.rows[0].snap(&self.snapshot.track);
            self.text.rows[1].snap(&self.snapshot.artist);
            self.palette.sync(self.artwork.tint(), self.last_now, true);
        }
    }

    pub fn set_pin(&mut self, pinned: bool, animate_at: Option<f64>) {
        let animate_at = animate_at.filter(|_| !self.reduced);
        let duration = if animate_at.is_none() {
            0.0
        } else if pinned {
            240.0
        } else {
            160.0
        };
        self.pin.set(
            pinned,
            animate_at.unwrap_or_default(),
            (duration, Curve::CubicOut),
        );
        self.snapshot.is_pinned = pinned;
    }

    #[allow(
        clippy::unused_self,
        reason = "Keep public Playback::pin_scale(&self, now) contract without pin bounce squish"
    )]
    pub fn pin_scale(&self, _now: f64) -> f64 {
        1.0
    }

    pub fn hover(&mut self, point: Option<(f64, f64)>, now: f64, reduced: bool) -> bool {
        self.set_reduced(reduced);
        let hovered = point.and_then(hit);
        let mut changed = false;
        for (button, action) in self.buttons.iter_mut().zip([
            TransportAction::Previous,
            TransportAction::TogglePlayPause,
            TransportAction::Next,
        ]) {
            let active = hovered == Some(action);
            let duration = if reduced {
                0.0
            } else if active {
                150.0
            } else {
                200.0
            };
            changed |= button.set_button(f64::from(active), now, duration);
        }
        if let Some(index) = self.held.and_then(button_index)
            && let Some(point) = point
        {
            changed |= self.presses[index].drag(point);
        }
        let seek =
            hovered == Some(TransportAction::Seek) || self.held == Some(TransportAction::Seek);
        changed |= self.seek_hover.set(seek, (now, reduced));
        changed
    }

    fn is_live_indeterminate(&self) -> bool {
        self.snapshot.is_indeterminate && !self.snapshot.is_timeline_pending
    }

    fn indeterminate_animating(&self) -> bool {
        self.is_live_indeterminate()
            && self.snapshot.is_playing
            && !(self.reduced || self.lyrics.reduced)
            && self.text.mode == MarqueeMode::Active
    }

    fn indeterminate_pulse(&self, now: f64) -> Option<f64> {
        self.is_live_indeterminate().then(|| {
            if self.indeterminate_animating() {
                let phase = (now.max(0.0) / 1000.0).rem_euclid(2.0);
                let pulse = if phase <= 1.0 { phase } else { 2.0 - phase };
                0.3 + 0.5 * pulse
            } else {
                0.55
            }
        })
    }

    pub fn moving(&self, now: f64) -> bool {
        let reduced = self.reduced || self.lyrics.reduced;
        let text_moving = self
            .text
            .rows
            .iter()
            .any(|row| row.moving(now, self.text.mode));
        self.pin.moving(now)
            || self.buttons.iter().any(|button| button.animating(now))
            || self.presses.iter().any(|bounce| bounce.animating(now))
            || self.play_morph.animating(now)
            || self
                .skip_start
                .iter()
                .flatten()
                .any(|start| now < start + 250.0)
            || self.seek_hover.moving(now)
            || self.seek_animating(now)
            || self.indeterminate_animating()
            || self.palette.moving(now)
            || text_moving
            || self.video.animating(now, reduced)
    }

    pub fn display_text(&self, row: usize) -> &str {
        match self.text.rows.get(row) {
            Some(r) if !r.current.is_empty() || r.morph_start.is_some() || r.pending.is_some() => {
                &r.current
            }
            _ => match row {
                0 => self.snapshot.track.as_str(),
                1 => self.snapshot.artist.as_str(),
                _ => "",
            },
        }
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy accessor for media display text snapshots"
    )]
    pub fn display_text_shared(&self, row: usize) -> SharedStr {
        match self.text.rows.get(row) {
            Some(r) if !r.current.is_empty() || r.morph_start.is_some() || r.pending.is_some() => {
                Arc::clone(&r.current)
            }
            _ => match row {
                0 => Arc::clone(&self.shared_track),
                1 => Arc::clone(&self.shared_artist),
                _ => empty_shared_str(),
            },
        }
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy accessor for media track and artist metadata snapshots"
    )]
    pub fn metadata_snapshot(&self) -> (SharedStr, SharedStr) {
        (
            Arc::clone(&self.shared_track),
            Arc::clone(&self.shared_artist),
        )
    }

    pub fn outgoing_text(&self, row: usize) -> Option<&str> {
        self.text
            .rows
            .get(row)
            .filter(|r| !r.out_text.is_empty())
            .map(|r| &*r.out_text)
    }

    #[allow(
        dead_code,
        reason = "Preserved public Playback text transition API alongside zero-copy shared path"
    )]
    pub fn transition_track_text(
        &mut self,
        (title, artist): (&str, &str),
        (now, reduced): (f64, bool),
    ) {
        let mode = self.text.mode;
        self.text.rows[0].transition_shared(&share_str(title), (now, reduced), mode);
        self.text.rows[1].transition_shared(&share_str(artist), (now, reduced), mode);
    }

    #[allow(
        dead_code,
        reason = "Preserved public Playback title text API alongside zero-copy shared path"
    )]
    pub fn update_title_text(&mut self, title: &str, now: f64, reduced: bool) {
        self.text.rows[0].update_throttled_shared(
            &share_str(title),
            (now, reduced),
            self.text.mode,
        );
    }

    #[allow(
        dead_code,
        reason = "Preserved public Playback artist text API alongside zero-copy shared path"
    )]
    pub fn update_artist_text(&mut self, artist: &str, now: f64, reduced: bool) {
        self.text.rows[1].update_throttled_shared(
            &share_str(artist),
            (now, reduced),
            self.text.mode,
        );
    }

    fn button_scales(&self, now: f64, hover: [f64; 3]) -> [f64; 3] {
        if self.reduced {
            return [1.0; 3];
        }
        std::array::from_fn(|i| self.presses[i].scale(now, 1.0 + 0.18 * hover[i]))
    }

    fn transport_pose(&self, now: f64, hover: [f64; 3]) -> TransportPose {
        let skip = std::array::from_fn(|i| skip_progress(self.skip_start[i], now));
        let mode = self.text.mode;
        let text = std::array::from_fn(|i| self.text.rows[i].sample(now, mode));
        let text_animating = self.text.rows.iter().any(|row| row.moving(now, mode));
        TransportPose {
            scales: self.button_scales(now, hover),
            offsets: self.presses.map(|press| press.offset(now)),
            play_morph: self.play_morph.value(now),
            play_morph_animating: self.play_morph.animating(now)
                || self.pending_play.is_some_and(|(_, until)| now < until),
            skip,
            seek_hover: self.seek_hover.sample(now),
            seek_active: self.held == Some(TransportAction::Seek),
            seek_fraction: self.seek_animating(now).then(|| self.active_fraction(now)),
            indeterminate_alpha: self.indeterminate_pulse(now),
            pin_scale: self.pin_scale(now),
            palette: self.palette.sample(now),
            text,
            text_animating,
        }
    }

    fn sync_text(&mut self, frame: &crate::motion::Frame, now: f64) {
        use vnotch_core::platform::NotchView;
        for (idx, fallback) in [
            (0, self.snapshot.track.as_str()),
            (1, self.snapshot.artist.as_str()),
        ] {
            let row = &mut self.text.rows[idx];
            if row.current.is_empty()
                && row.morph_start.is_none()
                && row.pending.is_none()
                && !fallback.is_empty()
            {
                row.snap(fallback);
            }
        }
        let reduced = self.reduced || self.lyrics.reduced;
        let visible = frame.page == NotchView::Media && frame.content_alpha > 0.0 && self.active();
        self.text.mode = match (visible, reduced) {
            (false, _) => MarqueeMode::Hidden,
            (true, true) => MarqueeMode::Static,
            (true, false) => MarqueeMode::Active,
        };
        for row in &mut self.text.rows {
            row.sync(&mut self.text.font, now, self.text.mode);
        }
    }

    pub fn is_seeking(&self) -> bool {
        self.held == Some(TransportAction::Seek)
    }

    pub(super) fn is_seek_dragging(&self) -> bool {
        self.seek_flags & SEEK_FLAG_DRAGGING != 0
    }

    pub(super) fn set_now(&mut self, now: f64) {
        self.last_now = now;
        if self.pending_play.is_some_and(|(_, until)| now >= until) {
            self.pending_play = None;
            let duration = if self.reduced { 0.0 } else { 180.0 };
            self.play_morph
                .set(f64::from(self.snapshot.is_playing), now, duration);
        }
    }

    fn effective_playing(&self, now: f64) -> bool {
        self.pending_play
            .filter(|&(_, until)| now < until)
            .map_or(self.snapshot.is_playing, |(target, _)| target)
    }

    fn pause_pending(&self) -> bool {
        self.pending_play
            .is_some_and(|(playing, until)| !playing && self.last_now < until)
    }

    pub(super) fn receive_canvas(&mut self, now: f64) {
        if self.video.receive(now) {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub(super) fn sync_video(&mut self, presentation: crate::lyrics::Presentation, hwnd: isize) {
        let visible = presentation.expanded && self.lyrics.active();
        let url = self.lyrics.canvas_url.as_deref();
        self.video.sync_at(
            (url, visible.then_some(self.snapshot.is_playing)),
            hwnd,
            (self.last_now, presentation.reduced),
        );
    }

    fn set_seek_dragging(&mut self, dragging: bool) {
        if dragging {
            self.seek_flags |= SEEK_FLAG_DRAGGING;
        } else {
            self.seek_flags &= !SEEK_FLAG_DRAGGING;
        }
    }

    fn snap_seek(&mut self, ratio: f64) {
        self.seek_spring.snap(ratio);
        self.seek_tween = ValueTween::snap(ratio, Curve::ExpOut6);
    }

    fn seek_animating(&self, now: f64) -> bool {
        self.seek_spring.animating(now) || self.seek_tween.animating(now)
    }

    fn active_fraction(&self, now: f64) -> f64 {
        if self.seek_spring.animating(now) {
            self.seek_spring.value(now).clamp(0.0, 1.0)
        } else if self.seek_tween.animating(now) {
            self.seek_tween.value(now).clamp(0.0, 1.0)
        } else {
            self.fraction()
        }
    }

    fn sync_media_visibility(&mut self, frame: &crate::motion::Frame, now: f64) {
        let media_visible = frame.page == vnotch_core::platform::NotchView::Media
            && frame.content_alpha > 0.0
            && self.active();
        if !media_visible {
            if self.seek_flags & SEEK_FLAG_RENDERED != 0 {
                self.seek_flags |= SEEK_FLAG_COLLAPSED;
                if !self.is_seeking() {
                    self.snap_seek(self.fraction());
                }
            }
            return;
        }
        if self.seek_flags & SEEK_FLAG_COLLAPSED != 0 {
            self.seek_flags &= !SEEK_FLAG_COLLAPSED;
            if !self.is_seeking() {
                self.snap_seek(self.fraction());
            }
        }
        self.last_rendered_fraction = self.active_fraction(now);
        self.seek_flags |= SEEK_FLAG_RENDERED;
    }

    pub fn sample(&mut self, frame: &mut crate::motion::Frame, now: f64, transition: bool) {
        self.last_now = now;
        if self.lyrics.active() {
            self.lyrics.sample(self.position, now);
        }
        if transition {
            self.pin.duration = 0.0;
            self.buttons = Default::default();
            self.seek_hover = SeekHover::default();
        }
        self.sync_text(frame, now);
        self.sync_media_visibility(frame, now);
        self.palette.sync(
            self.artwork.tint(),
            now,
            transition || self.reduced || self.lyrics.reduced,
        );
        frame.pin = self.pin.sample(now);
        frame.button_hover = std::array::from_fn(|i| self.buttons[i].value(now));
        frame.transport = self.transport_pose(now, frame.button_hover);
    }

    pub fn active(&self) -> bool {
        !self.snapshot.track.is_empty() || !self.snapshot.session_key.is_empty()
    }

    fn replace_snapshot(
        &mut self,
        mut snapshot: MediaSnapshot,
        timing: Option<(f64, bool)>,
    ) -> Option<crate::artwork::Request> {
        for field in [&mut snapshot.track, &mut snapshot.artist] {
            if let Some((limit, _)) = field.char_indices().nth(256) {
                field.truncate(limit);
            }
        }
        let request = match timing {
            Some(at) => self.artwork.changed_at(&self.snapshot, &snapshot, at),
            None => self.artwork.changed(&self.snapshot, &snapshot),
        };
        if let Some((now, reduced)) = timing {
            self.update_animated(snapshot, now, reduced);
        } else {
            self.update(snapshot);
        }
        request
    }

    fn reset_track_state(&mut self) {
        if self.is_seeking() {
            self.seek_hover.set(false, (self.last_now, self.reduced));
        }
        self.release_transport(self.last_now);
        self.seek_origin = None;
        self.set_seek_dragging(false);
        self.snap_seek(0.0);
        self.last_prev_rewind = None;
        self.rewind_guard_until = None;
        self.seek_guard = None;
        self.pending_seek_notify = None;
        self.pending_play = None;
        self.seeking = false;
    }

    fn is_guarded_stale_seek(&mut self, position_ticks: i64, confirm_on_match: bool) -> bool {
        let Some((until, target)) = self.seek_guard else {
            return false;
        };
        if self.last_now >= until {
            self.seek_guard = None;
            return false;
        }
        if position_ticks.abs_diff(target) < EXTERNAL_SEEK_THRESHOLD_TICKS {
            if confirm_on_match {
                self.seek_guard = None;
            }
            return false;
        }
        true
    }

    fn is_stale_backward_snapshot(&self, snapshot: &MediaSnapshot, track_changed: bool) -> bool {
        !track_changed
            && snapshot.is_playing
            && snapshot.position_ticks < self.position
            && (snapshot.position_ticks == self.snapshot.position_ticks
                || self.position.abs_diff(snapshot.position_ticks) < EXTERNAL_SEEK_THRESHOLD_TICKS)
    }

    fn is_track_change(&self, snapshot: &MediaSnapshot) -> bool {
        self.snapshot.session_key != snapshot.session_key
            || self.snapshot.track != snapshot.track
            || self.snapshot.artist != snapshot.artist
            || self
                .snapshot
                .recording_changed(&snapshot.album, &snapshot.youtube_video_id)
    }

    fn apply_snapshot(&mut self, snapshot: MediaSnapshot) {
        if self.is_seeking() && !Self::seekable(&snapshot) {
            self.cancel_press(self.last_now);
        }
        let track_changed = self.is_track_change(&snapshot);
        if track_changed {
            self.video.hide_at(self.last_now, self.reduced);
            self.reset_track_state();
        }
        if self.held != Some(TransportAction::Seek)
            && !(snapshot.is_playing && self.pause_pending())
            && !self.is_stale_backward_snapshot(&snapshot, track_changed)
            && (track_changed || !self.is_guarded_stale_seek(snapshot.position_ticks, true))
        {
            self.apply_progress_tick(snapshot.position_ticks);
        }
        self.lyrics.now = self.last_now;
        self.lyrics.new_track(&self.snapshot, &snapshot);
        self.pin
            .set(snapshot.is_pinned, 0.0, (0.0, Curve::CubicOut));
        self.play_morph = ValueTween::snap(f64::from(snapshot.is_playing), Curve::QuadInOut);
        if &*self.shared_track != snapshot.track.as_str() {
            self.shared_track = share_str(snapshot.track.as_str());
        }
        if &*self.shared_artist != snapshot.artist.as_str() {
            self.shared_artist = share_str(snapshot.artist.as_str());
        }
        self.snapshot = snapshot;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn update(&mut self, snapshot: MediaSnapshot) {
        self.pending_play = None;
        self.apply_snapshot(snapshot);
        self.text.rows[0].snap_shared(&self.shared_track);
        self.text.rows[1].snap_shared(&self.shared_artist);
    }

    fn reconcile_play_morph(
        &mut self,
        (prev_morph, prev_pending): (ValueTween, Option<(bool, f64)>),
        (was_active, track_changed): (bool, bool),
        (now, reduced): (f64, bool),
    ) {
        if !was_active {
            self.pending_play = None;
            return;
        }
        let next_playing = f64::from(self.snapshot.is_playing);
        self.play_morph = prev_morph;
        if !track_changed && let Some((target, until)) = prev_pending {
            if self.snapshot.is_playing == target {
                self.pending_play = None;
                return;
            }
            if now < until {
                self.pending_play = Some((target, until));
                return;
            }
        }
        self.pending_play = None;
        self.play_morph
            .set(next_playing, now, if reduced { 0.0 } else { 180.0 });
    }

    pub fn update_animated(&mut self, snapshot: MediaSnapshot, now: f64, reduced: bool) {
        self.set_reduced(reduced);
        self.last_now = now;
        let was_active = self.active();
        let old_position = self.seek_origin.map_or(self.position, |(_, pos)| pos);
        let old_fraction = self.active_fraction(now);
        let pending = snapshot.is_timeline_pending;
        let entering_pending = pending && !self.snapshot.is_timeline_pending;
        if entering_pending {
            self.rewind_duration_ticks = self.snapshot.duration_ticks;
        }
        let rewind = (self.snapshot.is_timeline_pending && self.seek_tween.animating(now))
            .then_some(self.seek_tween);
        let prev_play = (self.play_morph, self.pending_play);
        let track_changed = self.is_track_change(&snapshot);
        self.apply_snapshot(snapshot);
        let flags = (was_active, track_changed);
        self.update_animated_text((now, reduced), flags);
        if let Some(rewind) = rewind
            && !reduced
            && !self.is_live_indeterminate()
            && self.fraction() == 0.0
        {
            self.seek_tween = rewind;
        } else if !pending || entering_pending {
            self.update_animated_progress(
                (old_position, old_fraction),
                (now, reduced),
                (was_active, track_changed || entering_pending),
            );
        }
        self.reconcile_play_morph(prev_play, flags, (now, reduced));
    }

    fn update_animated_text(
        &mut self,
        (now, reduced): (f64, bool),
        (was_active, track_changed): (bool, bool),
    ) {
        let mode = self.text.mode;
        if !was_active || self.shared_track.is_empty() || reduced {
            self.text.rows[0].snap_shared(&self.shared_track);
            self.text.rows[1].snap_shared(&self.shared_artist);
        } else if track_changed {
            self.text.rows[0].transition_shared(&self.shared_track, (now, false), mode);
            self.text.rows[1].transition_shared(&self.shared_artist, (now, false), mode);
        } else {
            self.text.rows[0].update_throttled_shared(&self.shared_track, (now, false), mode);
            self.text.rows[1].update_throttled_shared(&self.shared_artist, (now, false), mode);
        }
    }

    fn update_animated_progress(
        &mut self,
        (old_position, old_fraction): (i64, f64),
        (now, reduced): (f64, bool),
        (was_active, track_changed): (bool, bool),
    ) {
        if !was_active
            || reduced
            || self.is_live_indeterminate()
            || (self.seek_flags & SEEK_FLAG_COLLAPSED != 0)
        {
            return;
        }
        let target = self.fraction();
        let delta = (old_fraction - target).abs();
        if track_changed {
            if delta > 0.005 {
                self.seek_spring.snap(target);
                self.seek_tween = ValueTween::snap(old_fraction, Curve::ExpOut6);
                self.seek_tween.set(target, now, rewind_duration_ms(delta));
            }
        } else if self.held != Some(TransportAction::Seek)
            && self.snapshot.duration_ticks > 0
            && self.position.abs_diff(old_position) >= EXTERNAL_SEEK_THRESHOLD_TICKS
            && delta > f64::EPSILON
        {
            self.seek_spring.snap(target);
            if !self.seek_tween.animating(now) {
                self.seek_tween = ValueTween::snap(old_fraction, Curve::ExpOut6);
            }
            self.seek_tween
                .set(target, now, external_seek_duration_ms(delta));
        }
    }

    #[cfg(test)]
    pub fn animate_external_seek(&mut self, target_ticks: i64, now: f64, reduced: bool) {
        self.last_now = now;
        let old = self.active_fraction(now);
        self.position =
            MediaTransportLogic::clamp_user_seek_target(target_ticks, self.snapshot.duration_ticks);
        let next = self.fraction();
        let delta = (next - old).abs();
        self.seek_spring.snap(next);
        self.seek_tween = ValueTween::snap(old, Curve::ExpOut6);
        let ms = if reduced || delta <= f64::EPSILON {
            0.0
        } else {
            external_seek_duration_ms(delta)
        };
        self.seek_tween.set(next, now, ms);
        self.revision = self.revision.wrapping_add(1);
    }

    #[cfg(test)]
    pub fn start_expand_catch_up(&mut self, now: f64, reduced: bool) {
        self.last_now = now;
        if reduced || self.snapshot.is_indeterminate || self.snapshot.duration_ticks <= 0 {
            return;
        }
        let target = self.fraction();
        let gap = (target - self.last_rendered_fraction).abs();
        if gap > 0.015 {
            self.seek_spring.snap(target);
            self.seek_tween = ValueTween::snap(self.last_rendered_fraction, Curve::ExpOut6);
            self.seek_tween.set(target, now, catch_up_duration_ms(gap));
        }
    }

    pub fn notify_user_seek(&mut self, target_ticks: i64, now: f64, reduced: bool) {
        self.last_now = now;
        let clamped =
            MediaTransportLogic::clamp_user_seek_target(target_ticks, self.snapshot.duration_ticks);
        let old = self.active_fraction(now);
        self.position = clamped;
        let target = self.fraction();
        self.seek_tween = ValueTween::snap(target, Curve::ExpOut6);
        self.seek_spring.target(old, target, (now, reduced));
        self.seek_guard = Some((now + USER_SEEK_GUARD_MS, clamped));
        self.pending_seek_notify = Some(clamped);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn prepare_previous_track(&mut self, now: f64, reduced: bool) -> bool {
        let consecutive = self
            .last_prev_rewind
            .is_some_and(|last| now - last < PREV_CONSECUTIVE_WINDOW_MS);
        let should_rewind =
            !consecutive && self.can_seek() && self.position >= PREV_REWIND_THRESHOLD_TICKS;
        if should_rewind {
            self.last_prev_rewind = Some(now);
            self.rewind_guard_until = Some(now + PREV_REWIND_GUARD_MS);
            self.notify_user_seek(0, now, reduced);
            return true;
        }
        self.last_prev_rewind = None;
        self.rewind_guard_until = None;
        false
    }

    fn apply_host_progress(&mut self, position_ticks: i64) {
        if self.pause_pending() {
            return;
        }
        if self.position.abs_diff(position_ticks) < EXTERNAL_SEEK_THRESHOLD_TICKS {
            self.apply_progress_tick(position_ticks);
            return;
        }
        let previous = (self.position, self.active_fraction(self.last_now));
        self.apply_progress_tick(position_ticks);
        self.update_animated_progress(
            previous,
            (self.last_now, self.reduced),
            (self.active(), false),
        );
    }

    fn apply_progress_tick(&mut self, position_ticks: i64) {
        if let Some(until) = self.rewind_guard_until {
            if self.last_now < until && position_ticks > PREV_REWIND_THRESHOLD_TICKS {
                return;
            }
            self.rewind_guard_until = None;
        }
        if self.is_guarded_stale_seek(position_ticks, false) {
            return;
        }
        self.position = position_ticks;
        if self.seek_spring.active && !self.is_seeking() && !self.snapshot.is_indeterminate {
            self.seek_spring.state.target_ratio = self.fraction();
        }
    }

    pub fn key(&self) -> (u64, i64, f64, Option<TransportAction>) {
        (
            self.revision,
            self.position / TICKS_PER_SECOND,
            (self.fraction() * TRACK_WIDTH * 8.0).round(),
            self.held,
        )
    }

    pub fn times(&self) -> (String, String) {
        if self.snapshot.is_timeline_pending {
            let elapsed = self.displayed_ticks(self.rewind_duration_ticks, 0);
            return (progress_format_time(elapsed), "--:--".into());
        }
        if self.snapshot.is_indeterminate {
            return (String::new(), "LIVE".into());
        }
        if self.snapshot.duration_ticks <= 0 {
            return (progress_format_time(0), progress_format_time(0));
        }
        let ticks = self.displayed_ticks(self.snapshot.duration_ticks, self.position);
        (
            progress_format_time(ticks),
            progress_format_time(self.snapshot.duration_ticks),
        )
    }

    fn displayed_ticks(&self, duration: i64, position: i64) -> i64 {
        let rewinding = self.last_prev_rewind.is_some()
            && self.seek_spring.state.target_ratio < self.seek_spring.state.display_ratio
            && self.seek_spring.animating(self.last_now);
        if !self.is_seeking() && (self.seek_tween.animating(self.last_now) || rewinding) {
            let frac = self.active_fraction(self.last_now);
            let total_secs = duration / TICKS_PER_SECOND;
            let secs = u32::try_from(total_secs.max(0)).unwrap_or(u32::MAX);
            let shown = vnotch_core::platform::round_to_i32_ties_even(frac * f64::from(secs));
            i64::from(shown.max(0)) * TICKS_PER_SECOND
        } else {
            position
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Only the on-screen fraction uses floating point"
    )]
    pub fn fraction(&self) -> f64 {
        let duration = self.snapshot.duration_ticks;
        if duration <= 0 || self.snapshot.is_indeterminate {
            return 0.0;
        }
        (self.position as f64 / duration as f64).clamp(0.0, 1.0)
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Seek coordinates are normalized to the track's nonnegative duration"
    )]
    fn seek_ticks_for_x(&self, x: f64) -> i64 {
        let fraction = ((x - TRACK_LEFT) / TRACK_WIDTH).clamp(0.0, 1.0);
        let duration = self.snapshot.duration_ticks;
        let target = (fraction * duration as f64).round() as i64;
        MediaTransportLogic::clamp_user_seek_target(target, duration)
    }

    pub fn press(&mut self, point: (f64, f64)) -> bool {
        let Some(action) = hit(point) else {
            return false;
        };
        if action == TransportAction::Seek && !self.can_seek() {
            return false;
        }
        self.held = Some(action);
        if action == TransportAction::Seek {
            self.last_prev_rewind = None;
            self.rewind_guard_until = None;
            self.seek_guard = None;
            self.seek_origin = Some((point.0, self.position));
            self.set_seek_dragging(false);
            self.position = self.seek_ticks_for_x(point.0);
            self.snap_seek(self.fraction());
        }
        true
    }

    pub fn press_at(&mut self, point: (f64, f64), now: f64, reduced: bool) -> bool {
        self.set_reduced(reduced);
        self.last_now = now;
        let old = self.active_fraction(now);
        let prev_spring = self.seek_spring;
        if !self.press(point) {
            return false;
        }
        if let Some(action) = self.held {
            if let Some(index) = button_index(action) {
                self.presses[index].hold(now, 0.82, reduced);
                self.presses[index].drag(point);
            } else if action == TransportAction::Seek {
                self.seek_hover.set(true, (now, reduced));
                self.seek_spring = prev_spring;
                let target = self.fraction();
                self.seek_tween = ValueTween::snap(target, Curve::ExpOut6);
                self.seek_spring.target(old, target, (now, reduced));
            }
        }
        true
    }

    pub fn can_seek(&self) -> bool {
        Self::seekable(&self.snapshot)
    }

    fn seekable(snapshot: &MediaSnapshot) -> bool {
        (!snapshot.track.is_empty() || !snapshot.session_key.is_empty())
            && snapshot.is_seek_enabled
            && !snapshot.is_indeterminate
            && !snapshot.is_timeline_pending
            && snapshot.duration_ticks > 0
    }

    pub fn drag(&mut self, x: f64) {
        if self.held != Some(TransportAction::Seek) {
            return;
        }
        if !self.is_seek_dragging() {
            let threshold = if self.seek_animating(self.last_now) {
                25.0
            } else {
                3.0
            };
            if self
                .seek_origin
                .is_some_and(|(down, _)| (x - down).abs() < threshold)
            {
                return;
            }
            self.set_seek_dragging(true);
            let visible = self.active_fraction(self.last_now);
            self.snap_seek(visible);
        }
        self.position = self.seek_ticks_for_x(x);
        let target = self.fraction();
        if self.reduced {
            self.snap_seek(target);
        } else {
            self.seek_tween.set(target, self.last_now, 40.0);
        }
    }

    pub fn drag_at(&mut self, x: f64, now: f64) {
        self.last_now = now;
        self.drag(x);
    }

    fn release_transport(&mut self, now: f64) -> Option<TransportAction> {
        let action = self.held.take()?;
        if let Some(index) = button_index(action) {
            self.presses[index].release(now);
        }
        Some(action)
    }

    pub fn cancel_press(&mut self, now: f64) {
        self.release_transport(now);
        self.set_seek_dragging(false);
        self.seek_guard = None;
        if let Some((_, position)) = self.seek_origin.take() {
            self.position = position;
            self.snap_seek(self.fraction());
            self.seek_hover.set(false, (now, self.reduced));
        }
    }

    pub fn release(&mut self, point: (f64, f64), now: f64) -> Option<Command> {
        if self.is_seek_dragging() {
            self.drag_at(point.0, now);
        }
        self.seek_origin = None;
        self.set_seek_dragging(false);
        let action = self.release_transport(now)?;
        if action == TransportAction::Seek {
            if !self.can_seek() {
                return None;
            }
            self.pending_seek_notify = Some(self.position);
            self.seek_guard = Some((now + USER_SEEK_GUARD_MS, self.position));
            return Some((action, self.position));
        }
        if hit(point) != Some(action) {
            return None;
        }
        self.command(action, now, 250.0)
    }

    pub fn release_at(&mut self, point: (f64, f64), now: f64, reduced: bool) -> Option<Command> {
        self.set_reduced(reduced);
        self.last_now = now;
        let was_seek = self.held == Some(TransportAction::Seek);
        let command = self.release(point, now);
        if was_seek {
            let over = hit(point) == Some(TransportAction::Seek);
            self.seek_hover.set(over, (now, reduced));
        }
        command
    }

    pub fn activate_button(
        &mut self,
        action: TransportAction,
        now: f64,
        reduced: bool,
    ) -> Option<Command> {
        let index = button_index(action)?;
        if self.held.is_some() {
            return None;
        }
        self.set_reduced(reduced);
        let command = self.command(action, now, 250.0)?;
        self.presses[index].trigger(now, 0.82, reduced);
        Some(command)
    }

    fn button_feedback(&mut self, action: TransportAction, now: f64, reduced: bool) {
        match action {
            TransportAction::Previous => self.skip_start[0] = (!reduced).then_some(now),
            TransportAction::Next => self.skip_start[1] = (!reduced).then_some(now),
            TransportAction::TogglePlayPause => {
                let target = !self.effective_playing(now);
                self.pending_play = Some((target, now + PENDING_PLAY_TIMEOUT_MS));
                self.play_morph
                    .set(f64::from(target), now, if reduced { 0.0 } else { 180.0 });
            }
            TransportAction::Seek => {}
        }
    }

    pub fn command(&mut self, action: TransportAction, now: f64, delay: f64) -> Option<Command> {
        self.last_now = now;
        if self.last_action.is_some_and(|last| now - last < delay) {
            return None;
        }
        self.last_action = Some(now);
        self.button_feedback(action, now, self.reduced);
        match action {
            TransportAction::Previous => {
                let _ = self.prepare_previous_track(now, self.reduced);
            }
            TransportAction::Next => {
                self.last_prev_rewind = None;
                self.rewind_guard_until = None;
                self.seek_guard = None;
            }
            TransportAction::TogglePlayPause | TransportAction::Seek => {}
        }
        Some((action, 0))
    }
}

fn current_utc_dotnet_ticks() -> i64 {
    const UNIX_EPOCH_DOTNET_TICKS: i64 = 621_355_968_000_000_000;
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = i64::try_from(elapsed.as_nanos() / 100).unwrap_or(0);
    UNIX_EPOCH_DOTNET_TICKS.saturating_add(ticks)
}

static LOG: std::sync::Mutex<std::sync::Weak<RuntimeLogEngine>> =
    std::sync::Mutex::new(std::sync::Weak::new());

pub(super) fn start_logging(
    path: &std::path::Path,
    enabled: bool,
) -> Option<Arc<RuntimeLogEngine>> {
    let level = if enabled {
        LogLevel::Info
    } else {
        LogLevel::None
    };
    match RuntimeLogEngine::create(path, level, true) {
        Ok(engine) => {
            let logger = Arc::new(engine);
            *LOG.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::downgrade(&logger);
            Some(logger)
        }
        Err(error) => {
            report(format_args!("Starting diagnostic log: {error}"));
            None
        }
    }
}

type Diagnostics = vnotch_rust::sys::m03::perf::PerfMonitorHost;
static DIAGNOSTICS: std::sync::Mutex<std::sync::Weak<Diagnostics>> =
    std::sync::Mutex::new(std::sync::Weak::new());

pub(super) fn observe_logs(monitor: &Arc<Diagnostics>) {
    *DIAGNOSTICS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::downgrade(monitor);
}

pub(super) fn report(message: std::fmt::Arguments<'_>) {
    let diagnostics = DIAGNOSTICS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .upgrade();
    if let Some(monitor) = diagnostics {
        let line = message.to_string();
        let category = line.split([' ', ':']).next().unwrap_or("NativePreview");
        let _ = monitor.push_log(vnotch_core::perf::PerfHealthLevel::Warning, category, &line);
    }
    let logger = LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .upgrade();
    if let Some(log) = logger
        && log.is_enabled(LogLevel::Warn)
    {
        log.write(LogLevel::Warn, "NativePreview", &message.to_string());
    }
    let _ = writeln!(io::stderr().lock(), "{message}");
}

struct Session(i64);

impl Drop for Session {
    fn drop(&mut self) {
        if !destroy_media_event_session(self.0) {
            report(format_args!("Media event session was already closed"));
        }
    }
}

pub struct Player {
    session: Session,
    loader: Option<Loader>,
    host: Arc<MediaEngineHost>,
    queue: Arc<EventQueue<MediaEvent>>,
    transport: parking_lot::Mutex<Option<(Sender<Work>, JoinHandle<()>)>>,
}

fn apply_inspection(host: &MediaEngineHost, settings: &NotchSettings, committed: bool) {
    if committed || !settings.enable_browser_url_inspection {
        host.set_browser_url_inspection(settings.enable_browser_url_inspection);
    }
}

impl Player {
    pub fn configure(
        &mut self,
        playback: &mut Playback,
        settings: &NotchSettings,
        committed: bool,
    ) {
        playback.lyrics.configure(settings, committed);
        apply_inspection(&self.host, settings, committed);
        self.host
            .set_keep_pinned(settings.keep_media_pinned_on_track_change);
        let old = playback.artwork.generation;
        let request = playback
            .artwork
            .configure(settings, committed, &playback.snapshot);
        if old != playback.artwork.generation {
            self.load_cover(request);
        }
    }

    fn transport_loop(transport: &MediaEngineHost, receiver: Receiver<Work>) {
        for work in receiver {
            if !transport.is_running() {
                break;
            }
            let ((action, ticks), key) = match work {
                Work::Activate(key) => {
                    if transport.is_current_session(&key)
                        && !transport.browser_tab_action(BrowserTabAction::Activate)
                    {
                        report(format_args!("Media source window unavailable"));
                    }
                    continue;
                }
                Work::Transport(command, key) => (command, key),
            };
            match transport.transport_for(&key, action, ticks) {
                Ok(true) => {}
                Ok(false) => report(format_args!("Media session declined {action:?}")),
                Err(error) => {
                    report(format_args!("Media command {action:?} failed: {error}"));
                }
            }
        }
    }

    pub fn start(
        hwnd: isize,
        settings: Option<&NotchSettings>,
        playback: &mut Playback,
    ) -> Result<Self> {
        let session = Session(create_media_event_session(hwnd)?);
        let queue = acquire_media_event_session(session.0).ok_or("Missing media event session")?;
        let host = Arc::new(MediaEngineHost::new(session.0, &[])?);
        let mut player = Self {
            session,
            loader: None,
            host,
            queue,
            transport: parking_lot::Mutex::new(None),
        };
        if let Some(settings) = settings {
            player.configure(playback, settings, true);
        }
        player.host.start()?;
        Ok(player)
    }

    pub fn toggle_pin(&self, key: &str, keep: bool) -> bool {
        self.host.toggle_pin(key, keep)
    }

    pub fn activate(&self, key: &str) {
        self.enqueue(Work::Activate(key.to_owned()));
    }

    pub fn send(&self, command: Command, key: &str) {
        self.enqueue(Work::Transport(command, key.to_owned()));
    }

    fn enqueue(&self, command: Work) {
        let mut guard = self.transport.lock();
        if guard.is_none() {
            let (sender, receiver) = bounded::<Work>(4);
            let transport = Arc::clone(&self.host);
            match thread::Builder::new()
                .name("preview-transport".into())
                .stack_size(512 * 1024)
                .spawn(move || Self::transport_loop(&transport, receiver))
            {
                Ok(worker) => *guard = Some((sender, worker)),
                Err(error) => {
                    report(format_args!("Cannot start media transport worker: {error}"));
                    return;
                }
            }
        }
        if let Some((sender, _)) = guard.as_ref()
            && let Err(error) = sender.try_send(command)
        {
            report(format_args!("Media command not queued: {error}"));
        }
    }

    fn load_cover(&mut self, request: Option<crate::artwork::Request>) {
        if self.loader.is_none() && request.is_some() {
            match Loader::start(self.queue.target_hwnd(), Arc::clone(&self.host)) {
                Ok(loader) => self.loader = Some(loader),
                Err(error) => report(format_args!("Cannot start artwork loader: {error}")),
            }
        }
        if let Some(loader) = &self.loader {
            loader.send(request);
        }
    }

    pub fn sync_lyrics(&self, playback: &mut Playback, presentation: crate::lyrics::Presentation) {
        playback.set_reduced(presentation.reduced);
        playback.lyrics.now = playback.lyrics.now.max(playback.last_now);
        playback
            .lyrics
            .reconcile(self.session.0, &playback.snapshot, presentation);
        playback.sync_video(presentation, self.queue.target_hwnd());
    }

    fn sync_host_progress(&self, playback: &mut Playback) -> ProgressState {
        let frame = self.host.progress_tick(0);
        if !self.host.is_current_session(&playback.snapshot.session_key) {
            return ProgressState::Idle;
        }
        if frame.duration_ticks == playback.snapshot.duration_ticks {
            playback.apply_host_progress(frame.position_ticks);
        }
        frame.state
    }

    pub fn refresh(
        &mut self,
        playback: &mut Playback,
        volume: &mut crate::volume::Volume,
        (now, reduced): (f64, bool),
    ) {
        playback.set_reduced(reduced);
        playback.last_now = now;
        let mut events = Vec::new();
        self.queue.drain_into(&mut events, 64);
        if !events.is_empty()
            && !events
                .iter()
                .any(|e| matches!(e, MediaEvent::SnapshotChanged { .. }))
            && playback.active()
            && playback.held != Some(TransportAction::Seek)
        {
            let _ = self.sync_host_progress(playback);
        }
        for event in events {
            if let MediaEvent::SnapshotChanged { snapshot } = event {
                if playback.snapshot.source_app_id != snapshot.source_app_id
                    || playback.snapshot.session_key != snapshot.session_key
                {
                    volume.dismiss();
                }
                let old = playback.artwork.generation;
                let request = playback.replace_snapshot(snapshot, Some((now, reduced)));
                if old != playback.artwork.generation {
                    self.load_cover(request);
                }
            } else if playback.lyrics.receive(event) {
                playback.revision = playback.revision.wrapping_add(1);
            }
        }
        if let Some(loader) = &self.loader {
            loader.drain(&mut playback.artwork, now);
        }
    }

    pub fn tick(&self, playback: &mut Playback) {
        if let Some(target) = playback.pending_seek_notify.take()
            && self.host.is_current_session(&playback.snapshot.session_key)
        {
            self.host.seek_notify(target, current_utc_dotnet_ticks());
        }
        if playback.active()
            && playback.held != Some(TransportAction::Seek)
            && !self.queue.is_wake_pending()
        {
            let state = self.sync_host_progress(playback);
            playback.seeking = matches!(state, ProgressState::Seeking);
        } else {
            playback.seeking = false;
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.queue.set_target_hwnd(0);
        self.loader = None;
        let transport = self.transport.lock().take();
        self.host.stop();
        if let Some((sender, worker)) = transport {
            drop(sender);
            if worker.is_finished() && worker.join().is_err() {
                report(format_args!(
                    "Media transport thread terminated unexpectedly"
                ));
            }
        }
    }
}
