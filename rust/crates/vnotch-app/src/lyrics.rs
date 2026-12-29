//! M10 request ownership and the timeline behind MainWindow.Lyrics.
use crate::Result;
use crate::motion::{exponential, mix, progress, spline};
use std::sync::Arc;
use vnotch_core::lyrics::{ParsedLyrics, classify_sync_tier, find_active_lyric_index};
use vnotch_core::media::platform::{MediaPlatform, is_tidal_preview_duration};
use vnotch_core::media::progress::{TICKS_PER_MILLISECOND, TICKS_PER_SECOND};
use vnotch_core::media::youtube::is_valid_video_id;
use vnotch_core::settings::{NotchSettings, has_accepted_spotify_canvas_consent};
use vnotch_rust::sys::m10::{LyricsSessionHost, MediaEvent, MediaSnapshot, SpotifyCanvasHost};

pub(super) const LINE_HEIGHT: f64 = 18.5;

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::lyrics::{LyricFormatKind, parse_lyrics};

    fn track() -> MediaSnapshot {
        MediaSnapshot {
            track: "Đêm".into(),
            artist: "歌手".into(),
            media_source: "Spotify".into(),
            is_playing: true,
            duration_ticks: 60 * TICKS_PER_SECOND,
            ..Default::default()
        }
    }

    #[test]
    fn search_starts_only_with_permission_and_an_eligible_session() {
        let mut data = NotchSettings {
            enable_spotify_lyrics: true,
            enable_online_lyrics: true,
            enable_you_tube_subtitles: true,
            allow_online_subtitles: true,
            enable_local_only_mode: false,
            enable_spotify_canvas: true,
            allow_online_canvas: true,
            spotify_canvas_consent_version: 0,
            ..Default::default()
        };
        let mut state = Lyrics::default();
        let mut song = track();
        state.configure(&data, false);
        assert!(state.source(&song).is_none());
        state.configure(&data, true);
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        assert!(!state.policy.canvas);
        song.is_playing = false;
        assert_eq!(state.source(&song), None);
        state.expanded = true;
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        song.media_source = "YouTube".into();
        assert_eq!(state.source(&song), None);
        song.youtube_video_id = "abcdefghijk".into();
        assert_eq!(state.source(&song), Some(Source::Subtitles));
        data.enable_local_only_mode = true;
        state.configure(&data, false);
        assert_eq!(state.source(&song), None);
        data.enable_local_only_mode = false;
        state.configure(&data, false);
        assert_eq!(state.source(&song), None);
    }

    #[test]
    fn youtube_music_uses_lyrics_and_canvas_with_or_without_a_video_id() -> Result<()> {
        let mut settings = NotchSettings {
            enable_local_only_mode: false,
            enable_online_lyrics: true,
            enable_spotify_lyrics: true,
            enable_spotify_canvas: true,
            allow_online_canvas: true,
            spotify_canvas_consent_version: vnotch_core::settings::SPOTIFY_CANVAS_CONSENT_VERSION,
            enable_you_tube_subtitles: true,
            allow_online_subtitles: true,
            ..Default::default()
        };
        let mut state = Lyrics::default();
        let mut song = MediaSnapshot {
            media_source: "YouTube Music".into(),
            ..track()
        };
        state.configure(&settings, true);
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        song.youtube_video_id = "abcdefghijk".into();
        state.expanded = true;
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        assert!(state.policy.canvas);
        state.write_lyrics_request(&song, &song.youtube_video_id)?;
        let lyrics: serde_json::Value = serde_json::from_slice(&state.request_buf)?;
        assert_eq!(lyrics["youtubeVideoId"], song.youtube_video_id);
        state.serialize_canvas_request(&song)?;
        let canvas: serde_json::Value = serde_json::from_slice(&state.request_buf)?;
        assert_eq!(canvas["durationMs"], 60_000);
        song.media_source = "YouTube".into();
        assert_eq!(state.source(&song), Some(Source::Subtitles));
        settings.enable_local_only_mode = true;
        state.configure(&settings, true);
        song.media_source = "YouTube Music".into();
        assert_eq!(state.source(&song), None);
        assert!(!state.policy.canvas);
        Ok(())
    }

    #[test]
    fn tidal_preview_uses_full_song_lookup_and_keeps_clip_timing() -> Result<()> {
        let mut state = Lyrics::default();
        let mut song = MediaSnapshot {
            media_source: "TIDAL".into(),
            duration_ticks: 59_989 * TICKS_PER_MILLISECOND,
            position_ticks: 9 * TICKS_PER_SECOND,
            ..track()
        };
        state.policy.lyrics = Some("LRCLIB".into());
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        state.write_lyrics_request(&song, "")?;
        let lyrics: serde_json::Value = serde_json::from_slice(&state.request_buf)?;
        assert_eq!(lyrics["durationSeconds"], 0);
        assert_eq!(lyrics["title"], song.track);
        state.serialize_canvas_request(&song)?;
        let canvas: serde_json::Value = serde_json::from_slice(&state.request_buf)?;
        assert_eq!(canvas["durationMs"], 0);
        assert_eq!(canvas["previewMs"], 59_989);
        assert_eq!(canvas["mediaSource"], "TIDAL");
        assert_eq!(canvas["artist"], song.artist);
        state.sample(song.position_ticks, 0.0);
        assert_eq!(state.position, 9 * TICKS_PER_SECOND);

        song.duration_ticks = 30 * TICKS_PER_SECOND;
        assert_eq!(lookup_duration_ticks(&song), 0);
        song.duration_ticks = 45 * TICKS_PER_SECOND;
        assert_eq!(lookup_duration_ticks(&song), song.duration_ticks);
        assert_eq!(lookup_duration_ticks(&track()), 60 * TICKS_PER_SECOND);
        Ok(())
    }

    #[test]
    fn tidal_preview_to_full_song_invalidates_pending_requests() {
        let preview = MediaSnapshot {
            media_source: "TIDAL".into(),
            ..track()
        };
        let full = MediaSnapshot {
            duration_ticks: 181 * TICKS_PER_SECOND,
            ..preview.clone()
        };
        let mut state = Lyrics::default();
        state.kind = Some(Source::Lyrics);
        state.job = Some(1);
        state.canvas_job = Some(2);
        state.new_track(&preview, &full);
        assert_eq!(state.job, None);
        assert_eq!(state.canvas_job, None);
        assert!(state.dirty);
    }

    #[test]
    fn tidal_uses_song_metadata_and_respects_lyrics_and_canvas_permissions() -> Result<()> {
        let mut data = NotchSettings {
            enable_local_only_mode: false,
            enable_online_lyrics: true,
            enable_spotify_lyrics: true,
            enable_spotify_canvas: true,
            allow_online_canvas: true,
            spotify_canvas_consent_version: vnotch_core::settings::SPOTIFY_CANVAS_CONSENT_VERSION,
            lyrics_provider_priority: "LRCLIB,BetterLyrics".into(),
            ..Default::default()
        };
        let mut state = Lyrics::default();
        let mut song = MediaSnapshot {
            media_source: "TIDAL".into(),
            album: "Album".into(),
            duration_ticks: 181 * TICKS_PER_SECOND,
            ..track()
        };
        state.configure(&data, true);
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        state.write_lyrics_request(&song, "")?;
        let lyrics: serde_json::Value = serde_json::from_slice(&state.request_buf)?;
        assert_eq!(lyrics["album"], song.album);
        assert_eq!(lyrics["durationSeconds"], 181);
        assert_eq!(lyrics["providerOrder"], data.lyrics_provider_priority);

        state.expanded = true;
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        assert!(state.policy.canvas);
        state.serialize_canvas_request(&song)?;
        let canvas: serde_json::Value = serde_json::from_slice(&state.request_buf)?;
        assert_eq!(canvas["title"], song.track);
        assert_eq!(canvas["artist"], song.artist);
        assert_eq!(canvas["durationMs"], 181_000);

        data.allow_online_canvas = false;
        state.configure(&data, true);
        assert!(!state.policy.canvas);
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        data.allow_online_canvas = true;
        data.enable_local_only_mode = true;
        state.configure(&data, true);
        assert!(!state.policy.canvas);
        assert_eq!(state.source(&song), None);

        data.enable_local_only_mode = false;
        state.configure(&data, true);
        song.duration_ticks = 0;
        assert_eq!(state.source(&song), None);
        Ok(())
    }

    #[test]
    fn live_preview_enables_and_reorders_lyrics_and_subtitles_after_startup_consent() {
        let mut data = NotchSettings {
            enable_spotify_lyrics: false,
            enable_online_lyrics: true,
            enable_you_tube_subtitles: false,
            allow_online_subtitles: true,
            enable_local_only_mode: false,
            ignore_you_tube_auto_subtitles: false,
            ..Default::default()
        };
        let mut state = Lyrics::default();
        let mut song = track();
        state.configure(&data, true);
        assert_eq!(state.source(&song), None);
        data.enable_spotify_lyrics = true;
        data.lyrics_provider_priority = "LRCLIB,BetterLyrics".into();
        state.configure(&data, false);
        assert_eq!(state.source(&song), Some(Source::Lyrics));
        assert_eq!(state.policy.lyrics.as_deref(), Some("LRCLIB,BetterLyrics"));
        data.enable_you_tube_subtitles = true;
        data.ignore_you_tube_auto_subtitles = true;
        state.configure(&data, false);
        state.expanded = true;
        song.media_source = "YouTube".into();
        song.youtube_video_id = "abcdefghijk".into();
        assert_eq!(state.source(&song), Some(Source::Subtitles));
        assert_eq!(
            state.policy.subtitles.as_ref().map(|s| s.allow_auto),
            Some(false)
        );
        assert_eq!(
            state.policy.subtitles.as_ref().map(|s| s.language.as_str()),
            Some(data.language.as_str())
        );
        assert_eq!(
            state.policy.subtitles.as_ref().map(|s| s.priority.as_str()),
            Some(data.subtitle_priority.as_str())
        );
        data.language = "vi".into();
        data.subtitle_priority = "english,native,auto".into();
        state.configure(&data, false);
        assert!(state.dirty);
        assert_eq!(
            state.policy.subtitles.as_ref().map(|s| s.language.as_str()),
            Some("vi")
        );
        assert_eq!(
            state.policy.subtitles.as_ref().map(|s| s.priority.as_str()),
            Some("english,native,auto")
        );
    }

    #[test]
    fn lyrics_take_the_right_column_without_enabling_the_clock() -> Result<()> {
        use vnotch_core::platform::NotchView;
        for widget in [false, true] {
            let mut view = crate::motion::MainView::new(crate::Layout {
                island: false,
                widget,
            })?;
            view.toggle(0.);
            let initial = view.frame(800.);
            view.playback.lyrics.job = Some(1);
            let _ = view.frame(900.);
            let searching = view.frame(1300.);
            assert!(searching.widget);
            assert_eq!(searching.width, 480.);
            assert!(!view.press((411., 90.), 1310., 0)?);
            assert_eq!(view.target(), NotchView::Media);
            view.playback.lyrics.reset();
            let _ = view.frame(1400.);
            let restored = view.frame(1800.);
            assert_eq!(restored.widget, widget);
            assert_eq!(restored.width, initial.width);
        }
        Ok(())
    }

    #[test]
    fn syllable_preview_replaces_words_and_survives_a_late_line_result() -> Result<()> {
        let mut state = Lyrics::default();
        state.job = Some(42);
        for (provider, text) in [
            ("word", "[00:01.00]<00:01.00>sun <00:01.50>shine"),
            ("syllable", "[00:01.00]<00:01.00>sun<00:01.50>shine"),
        ] {
            assert!(state.receive(MediaEvent::LyricsPreview {
                job_id: 42,
                provider: provider.into(),
                lyrics: parse_lyrics(text.as_bytes(), false, LyricFormatKind::Lrc)?,
            }));
            assert_eq!(state.provider, provider);
        }
        let line = parse_lyrics(b"[00:01.00]sunshine", false, LyricFormatKind::Lrc)?;
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 42,
            provider: "line".into(),
            lyrics: Some(line),
        }));
        assert_eq!(state.provider, "syllable");
        Ok(())
    }

    #[test]
    fn late_previews_cannot_replace_the_active_word_timeline() -> Result<()> {
        let mut state = Lyrics::default();
        state.job = Some(32);
        state.kind = Some(Source::Lyrics);
        let lines = parse_lyrics(
            "[00:01.00]Đêm\n[00:03.00]歌手".as_bytes(),
            false,
            LyricFormatKind::Lrc,
        )?;
        let preview = |job_id| MediaEvent::LyricsPreview {
            job_id,
            provider: "fixture".into(),
            lyrics: lines.clone(),
        };
        assert!(!state.receive(preview(31)));
        assert!(state.receive(preview(32)));
        state.sample(0, 0.0);
        assert_eq!(state.current, Cue::Info);
        state.sample(TICKS_PER_SECOND, 160.0);
        assert_eq!(state.current, Cue::Line(0));
        state.sample(3 * TICKS_PER_SECOND, 170.0);
        assert_eq!(state.previous, Cue::Line(0));
        assert_eq!(state.current, Cue::Line(1));
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 32,
            provider: "fixture".into(),
            lyrics: None
        }));
        assert!(!state.receive(preview(32)));
        assert_eq!(state.lines.lines.len(), 2);
        state.sample(0, 250.0);
        assert_eq!(state.current, Cue::Info);
        Ok(())
    }

    #[test]
    fn youtube_retains_last_video_id_and_enforces_retry_cooldown() {
        let mut state = Lyrics::default();
        let settings = NotchSettings {
            enable_you_tube_subtitles: true,
            allow_online_subtitles: true,
            enable_local_only_mode: false,
            ..Default::default()
        };
        state.configure(&settings, true);
        state.expanded = true;
        let first = MediaSnapshot {
            session_key: "yt1".into(),
            track: "Video".into(),
            media_source: "YouTube".into(),
            youtube_video_id: "abcdefghijk".into(),
            ..Default::default()
        };
        state.new_track(&MediaSnapshot::default(), &first);
        let dropped = MediaSnapshot {
            youtube_video_id: String::new(),
            ..first.clone()
        };
        state.new_track(&first, &dropped);
        assert_eq!(state.source(&dropped), Some(Source::Subtitles));
        state.now = 1000.0;
        state.job = Some(1);
        assert!(state.receive(MediaEvent::SubtitlesCompleted {
            job_id: 1,
            video_id: "abcdefghijk".into(),
            language: String::new(),
            is_auto_generated: false,
            lyrics: None,
        }));
        assert!(!state.can_retry_subtitles());
        state.now = 6000.0;
        assert!(state.can_retry_subtitles());
    }

    #[test]
    fn collapse_cancels_inflight_canvas_job_without_clearing_url() {
        let mut state = Lyrics::default();
        state.expanded = true;
        state.canvas_job = Some(9);
        state.canvas_url = Some("https://canvaz.scdn.co/a.mp4".into());
        state.reconcile(
            0,
            &MediaSnapshot::default(),
            Presentation {
                expanded: false,
                reduced: false,
            },
        );
        assert_eq!(state.canvas_job, None);
        assert!(state.canvas_url.is_some());
    }

    #[test]
    fn empty_search_result_returns_the_companion_without_restarting_search() {
        let mut state = Lyrics::default();
        state.expanded = true;
        state.kind = Some(Source::Lyrics);
        state.job = Some(9);
        state.sample(0, 0.0);
        state.sample(0, 500.0);
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 9,
            provider: String::new(),
            lyrics: None,
        }));
        state.reconcile(
            0,
            &track(),
            Presentation {
                expanded: true,
                reduced: false,
            },
        );
        assert!(!state.active());
        assert_eq!(state.current, Cue::Hidden);
        assert!(matches!(state.display().current, Cue::Search(_)));
        assert_eq!(state.widget_reveal_alpha(600.0), 0.0);
        assert!(state.widget_reveal_alpha(750.0) > 0.5);
        assert_eq!(state.widget_reveal_alpha(1000.0), 1.0);
    }

    #[test]
    fn compact_prefetch_stays_hidden_and_is_reused_across_repeated_syncs() -> Result<()> {
        let mut state = Lyrics::default();
        state.policy.lyrics = Some(String::new());
        state.kind = Some(Source::Lyrics);
        state.job = Some(8);
        let compact = Presentation {
            expanded: false,
            reduced: false,
        };
        let expanded = Presentation {
            expanded: true,
            reduced: false,
        };
        for now in [0.0, 500.0] {
            state.reconcile(0, &track(), compact);
            state.hide_at(now);
            state.advance_hide(now + 310.0);
            assert_eq!(state.job, Some(8));
            assert!(!state.active() && !state.moving());
        }
        let lines = parse_lyrics(b"[00:01.00]Hello", false, LyricFormatKind::Lrc)?;
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 8,
            provider: " lrclib ".into(),
            lyrics: Some(lines)
        }));
        state.hide_at(850.0);
        assert!(!state.active());
        state.reconcile(0, &track(), expanded);
        assert_eq!(state.widget_reveal_alpha(850.0), 0.0);
        state.sample(TICKS_PER_SECOND, 900.0);
        assert_eq!(state.widget_reveal_alpha(900.0), 0.0);
        assert_eq!(state.widget_reveal_alpha(1000.0), 0.0);
        assert!(state.active());
        assert_eq!(state.current, Cue::Line(0));
        assert_eq!(state.provider, "lrclib");
        assert_eq!(state.container_alpha(900.0), 0.0);
        state.hide_at(1400.0);
        state.reconcile(0, &track(), compact);
        state.advance_hide(1700.0);
        assert!(!state.active());
        state.reconcile(0, &track(), expanded);
        state.sample(TICKS_PER_SECOND, 1800.0);
        assert_eq!(state.current, Cue::Line(0));
        assert_eq!(state.container_alpha(1800.0), 0.0);
        Ok(())
    }

    #[test]
    fn search_leaves_in_160ms_and_reopening_keeps_the_live_line() -> Result<()> {
        let mut state = Lyrics::default();
        state.expanded = true;
        state.job = Some(7);
        state.sample(0, 0.0);
        let lines = parse_lyrics(b"[00:01.00]Hello", false, LyricFormatKind::Lrc)?;
        state.receive(MediaEvent::LyricsCompleted {
            job_id: 7,
            provider: "lrclib".into(),
            lyrics: Some(lines),
        });
        state.sample(TICKS_PER_SECOND, 500.0);
        state.sample(TICKS_PER_SECOND, 580.0);
        assert_eq!(state.pose(true), (0.875, -1.0));
        state.sample(TICKS_PER_SECOND, 660.0);
        assert_eq!(state.pose(true), (0.0, -8.0));
        state.hide_at(1200.0);
        let before = state.container_alpha(1380.0);
        state.advance_hide(1380.0);
        state.reconcile(
            0,
            &track(),
            Presentation {
                expanded: true,
                reduced: false,
            },
        );
        assert!((state.container_alpha(1380.0) - before).abs() < 1e-9);
        state.sample(TICKS_PER_SECOND, 1900.0);
        assert_eq!(state.current, Cue::Line(0));
        assert!(state.active());
        assert_eq!(state.container_alpha(1900.0), 1.0);
        Ok(())
    }

    #[test]
    fn hide_retains_lines_with_exp_in_fade_and_info_uses_wpf_cue_timings() -> Result<()> {
        let mut state = Lyrics::default();
        state.job = Some(7);
        let lines = parse_lyrics("[00:01.00]Hello".as_bytes(), false, LyricFormatKind::Lrc)?;
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 7,
            provider: "lrclib".into(),
            lyrics: Some(lines),
        }));
        state.sample(TICKS_PER_SECOND, 0.0);
        assert_eq!(state.current, Cue::Line(0));
        state.sample(0, 500.0);
        assert_eq!((state.previous, state.current), (Cue::Line(0), Cue::Info));
        state.now = 560.0;
        assert!(state.pose(false).0.abs() < 1e-6);
        state.now = 720.0;
        let (in_a, in_y) = state.pose(false);
        assert!(in_a > 0.7 && in_y > 0.0 && in_y < 8.0);
        assert!(state.pose(true).0.abs() < 1e-6);
        state.sample(TICKS_PER_SECOND, 1000.0);
        state.now = 1110.0;
        let (out_a, out_y) = state.pose(true);
        assert!((out_a - 0.875).abs() < 1e-6 && (out_y + 1.0).abs() < 1e-6);
        state.hide_at(1200.0);
        assert!(state.active() && !state.lines.lines.is_empty());
        assert!(state.container_alpha(1350.0) > 0.5 && state.widget_reveal_alpha(1340.0) == 0.0);
        assert!(state.widget_reveal_alpha(1450.0) > 0.5);
        state.advance_hide(1500.0);
        assert!(!state.active() && state.lines.lines.is_empty());
        assert!(state.widget_reveal_alpha(1500.0) < 1.0);
        assert!(state.moving());
        state.advance_hide(1700.0);
        assert_eq!(state.widget_reveal_alpha(1700.0), 1.0);
        assert!(!state.moving());
        Ok(())
    }

    #[test]
    fn reopening_mid_hide_preserves_lyrics_prefetch_and_does_not_restart_empty_result() {
        let mut state = Lyrics::default();
        state.policy.lyrics = Some(String::new());
        state.expanded = true;
        state.kind = Some(Source::Lyrics);
        state.job = Some(11);
        let song = track();
        let compact = Presentation {
            expanded: false,
            reduced: false,
        };
        let expanded = Presentation {
            expanded: true,
            reduced: false,
        };
        state.sample(0, 0.0);
        assert_eq!(state.current, Cue::Search("lyrics.searching"));
        state.now = 500.0;
        state.reconcile(0, &song, compact);
        assert_eq!(state.hiding_at, Some(500.0));
        assert_eq!(state.job, Some(11));
        state.now = 600.0;
        state.reconcile(0, &song, compact);
        assert_eq!(state.hiding_at, Some(500.0));
        assert_eq!(state.job, Some(11));
        let alpha_before = state.container_alpha(620.0);
        state.advance_hide(620.0);
        state.reconcile(0, &song, expanded);
        assert_eq!(state.hiding_at, None);
        assert_eq!(state.job, Some(11));
        assert!(state.host.is_none());
        assert!(state.active());
        assert_eq!(state.current, Cue::Search("lyrics.searching"));
        assert!((state.container_alpha(620.0) - alpha_before).abs() < 1e-9);
        state.now = 800.0;
        state.reconcile(0, &song, compact);
        assert_eq!(state.hiding_at, Some(800.0));
        state.now = 860.0;
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 11,
            provider: String::new(),
            lyrics: None,
        }));
        assert_eq!(state.job, None);
        state.advance_hide(900.0);
        state.reconcile(0, &song, expanded);
        assert_eq!(state.hiding_at, None);
        assert_eq!(state.job, None);
        assert!(state.host.is_none());
        assert!(!state.active());
        assert_eq!(state.current, Cue::Hidden);
    }

    #[test]
    fn empty_search_result_clears_canvas_and_stays_settled_across_collapse_and_reopen() {
        let mut state = Lyrics::default();
        state.policy.lyrics = Some(String::new());
        state.expanded = true;
        state.kind = Some(Source::Lyrics);
        state.job = Some(12);
        state.canvas_job = Some(22);
        state.canvas_url = Some("https://canvaz.scdn.co/a.mp4".into());
        let song = track();
        let compact = Presentation {
            expanded: false,
            reduced: false,
        };
        let expanded = Presentation {
            expanded: true,
            reduced: false,
        };
        state.sample(0, 0.0);
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 12,
            provider: String::new(),
            lyrics: None,
        }));
        assert!(state.canvas_url.is_none());
        assert_eq!(state.canvas_job, None);
        assert!(!state.active());
        assert_eq!(state.current, Cue::Hidden);
        assert!(!state.receive(MediaEvent::CanvasCompleted {
            job_id: 22,
            track_key: "track".into(),
            canvas_url: Some("https://canvaz.scdn.co/a.mp4".into()),
        }));
        assert!(state.canvas_url.is_none());
        state.reconcile(0, &song, compact);
        state.reconcile(0, &song, expanded);
        assert_eq!(state.job, None);
        assert!(state.host.is_none());
        assert!(!state.active());
    }

    #[test]
    fn track_change_fades_old_cue_without_reusing_jobs_or_flashing_widget() -> Result<()> {
        let mut state = Lyrics::default();
        state.expanded = true;
        state.kind = Some(Source::Lyrics);
        state.apply_lines(
            Some(parse_lyrics(
                b"[00:00.00]First",
                false,
                LyricFormatKind::Lrc,
            )?),
            "lrclib",
        );
        state.sample(0, 0.0);
        state.sample(0, 600.0);
        let first = MediaSnapshot {
            album: "Original".into(),
            ..track()
        };
        let second = MediaSnapshot {
            album: "Live".into(),
            ..first.clone()
        };
        state.new_track(&first, &second);
        assert!(state.lines.lines.is_empty() && !state.active());
        assert_eq!(state.display().current, Cue::Line(0));
        assert_eq!(state.widget_reveal_alpha(600.0), 0.0);
        state.advance_hide(800.0);
        assert!((0.0..1.0).contains(&state.display().container_alpha(800.0)));
        let mid = state.widget_reveal_alpha(800.0);
        assert!(mid > 0.0 && mid < 1.0);
        state.job = Some(2);
        state.sample(0, 800.0);
        assert_eq!(state.widget_reveal_alpha(800.0), mid);
        state.advance_hide(1100.0);
        state.sample(0, 1100.0);
        assert!(matches!(state.display().current, Cue::Search(_)));
        assert_eq!(state.widget_reveal_alpha(1100.0), 0.0);
        state.reduced = true;
        state.new_track(&second, &first);
        assert_eq!(state.display().current, Cue::Hidden);
        assert_eq!(state.widget_reveal_alpha(1100.0), 1.0);
        Ok(())
    }

    #[test]
    fn track_switch_ignores_stale_lyrics_and_canvas_responses_from_previous_track() -> Result<()> {
        let mut state = Lyrics::default();
        state.policy.lyrics = Some(String::new());
        state.expanded = true;
        let first = MediaSnapshot {
            session_key: "sp".into(),
            track: "Track A".into(),
            artist: "Artist A".into(),
            media_source: "Spotify".into(),
            is_playing: true,
            duration_ticks: 60 * TICKS_PER_SECOND,
            ..Default::default()
        };
        let second = MediaSnapshot {
            track: "Track B".into(),
            ..first.clone()
        };
        state.kind = Some(Source::Lyrics);
        state.job = Some(1);
        state.canvas_job = Some(10);
        state.canvas_url = Some("https://canvaz.scdn.co/track-a.mp4".into());
        state.new_track(&first, &second);
        assert_eq!(state.job, None);
        assert_eq!(state.canvas_job, None);
        assert!(state.canvas_url.is_none());
        assert!(state.dirty);
        state.kind = Some(Source::Lyrics);
        state.job = Some(2);
        state.canvas_job = Some(11);
        state.dirty = false;
        let stale_lines = parse_lyrics(b"[00:01.00]Track A line", false, LyricFormatKind::Lrc)?;
        let fresh_lines = parse_lyrics(b"[00:01.00]Track B line", false, LyricFormatKind::Lrc)?;
        assert!(!state.receive(MediaEvent::LyricsPreview {
            job_id: 1,
            provider: "stale".into(),
            lyrics: stale_lines.clone(),
        }));
        assert!(!state.receive(MediaEvent::LyricsCompleted {
            job_id: 1,
            provider: "stale".into(),
            lyrics: Some(stale_lines),
        }));
        assert!(!state.receive(MediaEvent::CanvasCompleted {
            job_id: 10,
            track_key: "Track A".into(),
            canvas_url: Some("https://canvaz.scdn.co/track-a.mp4".into()),
        }));
        assert!(state.lines.lines.is_empty());
        assert!(state.canvas_url.is_none());
        assert_eq!(state.job, Some(2));
        assert_eq!(state.canvas_job, Some(11));
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 2,
            provider: "musixmatch".into(),
            lyrics: Some(fresh_lines),
        }));
        assert!(state.receive(MediaEvent::CanvasCompleted {
            job_id: 11,
            track_key: "Track B".into(),
            canvas_url: Some("https://canvaz.scdn.co/track-b.mp4".into()),
        }));
        assert_eq!(state.lines.lines.len(), 1);
        assert_eq!(state.lines.text, "Track B line");
        assert_eq!(state.provider, "musixmatch");
        assert_eq!(
            state.canvas_url.as_deref(),
            Some("https://canvaz.scdn.co/track-b.mp4")
        );
        assert_eq!(state.job, None);
        assert_eq!(state.canvas_job, None);
        Ok(())
    }

    #[test]
    fn opening_with_pending_lyrics_reserves_widget_slot_before_canvas_arrives() {
        let mut state = Lyrics::default();
        state.policy.lyrics = Some(String::new());
        state.kind = Some(Source::Lyrics);
        state.job = Some(8);
        state.reconcile(
            0,
            &track(),
            Presentation {
                expanded: true,
                reduced: false,
            },
        );
        assert_eq!(state.widget_reveal_alpha(0.0), 0.0);
        state.sample(0, 100.0);
        assert_eq!(state.widget_reveal_alpha(150.0), 0.0);
        state.canvas_url = Some("https://canvaz.scdn.co/track.mp4".into());
        assert_eq!(state.widget_reveal_alpha(200.0), 0.0);
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 8,
            provider: "lrclib".into(),
            lyrics: None,
        }));
        assert_eq!(state.widget_reveal_alpha(1000.0), 1.0);
    }

    #[test]
    fn canvas_with_cached_lyrics_keeps_widget_hidden_across_reopen() -> Result<()> {
        for delay in [200.0, 600.0] {
            let mut state = Lyrics::default();
            state.expanded = true;
            state.kind = Some(Source::Lyrics);
            state.canvas_url = Some("https://canvaz.scdn.co/track.mp4".into());
            state.apply_lines(
                Some(parse_lyrics(
                    b"[00:00.00]Hello",
                    false,
                    LyricFormatKind::Lrc,
                )?),
                "lrclib",
            );
            state.sample(0, 0.0);
            state.hide_at(600.0);
            let reopen = 600.0 + delay;
            state.advance_hide(reopen);
            assert_eq!(state.widget_reveal_alpha(reopen), 0.0);
            state.reconcile(
                0,
                &track(),
                Presentation {
                    expanded: true,
                    reduced: false,
                },
            );
            state.sample(0, reopen);
            assert_eq!(state.current, Cue::Line(0));
            assert_eq!(state.widget_reveal_alpha(reopen), 0.0);
            assert_eq!(state.widget_reveal_alpha(reopen + 100.0), 0.0);
        }
        Ok(())
    }

    #[test]
    fn preview_upgrade_and_same_provider_completion_never_flash_companion_widget() -> Result<()> {
        let mut state = Lyrics::default();
        state.expanded = true;
        state.kind = Some(Source::Lyrics);
        state.job = Some(40);
        let plain = parse_lyrics(b"[00:01.00]Hello world", false, LyricFormatKind::Lrc)?;
        let karaoke = parse_lyrics(
            b"[00:01.00]<00:01.00>Hello <00:01.50>world<00:02.00>",
            false,
            LyricFormatKind::Lrc,
        )?;
        assert!(state.receive(MediaEvent::LyricsPreview {
            job_id: 40,
            provider: "lrclib".into(),
            lyrics: plain.clone(),
        }));
        state.sample(TICKS_PER_SECOND, 0.0);
        state.sample(TICKS_PER_SECOND + 2_000_000, 600.0);
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 40,
            provider: "lrclib".into(),
            lyrics: Some(plain),
        }));
        state.sample(TICKS_PER_SECOND + 3_000_000, 700.0);
        assert_eq!(state.current, Cue::Line(0));
        assert!((state.container_alpha(700.0) - 1.0).abs() < 1e-9);
        assert!(state.widget_reveal_alpha(700.0).abs() < 1e-9);

        state.job = Some(41);
        assert!(state.receive(MediaEvent::LyricsCompleted {
            job_id: 41,
            provider: "musixmatch".into(),
            lyrics: Some(karaoke),
        }));
        state.sample(TICKS_PER_SECOND + 4_000_000, 750.0);
        assert!(!state.lines.words.is_empty() && state.current == Cue::Line(0));
        assert!((state.container_alpha(750.0) - 1.0).abs() < 1e-9);
        assert!(state.widget_reveal_alpha(750.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn late_album_metadata_update_preserves_inflight_and_active_lyrics() -> Result<()> {
        let mut state = Lyrics::default();
        let initial = track();
        let with_album = MediaSnapshot {
            album: "Late Album".into(),
            ..initial.clone()
        };
        state.kind = Some(Source::Lyrics);
        state.job = Some(5);
        state.canvas_url = Some("https://canvaz.scdn.co/keep.mp4".into());
        state.lines = parse_lyrics(b"[00:01.00]Keep me", false, LyricFormatKind::Lrc)?;
        state.new_track(&initial, &with_album);
        assert_eq!(state.job, Some(5));
        assert_eq!(state.lines.lines.len(), 1);
        assert_eq!(
            state.canvas_url.as_deref(),
            Some("https://canvaz.scdn.co/keep.mp4")
        );

        let renamed = MediaSnapshot {
            track: "Other Track".into(),
            ..with_album.clone()
        };
        state.new_track(&with_album, &renamed);
        assert_eq!(state.job, None);
        assert!(state.lines.lines.is_empty());
        Ok(())
    }

    #[test]
    fn lyric_lines_scroll_together_and_settle_slightly_raised() {
        let mut state = Lyrics::default();
        state.current = Cue::Line(0);
        state.now = 1000.0;
        state.outgoing = state.pose(false);
        assert_eq!(state.outgoing, (1.0, -1.25));
        state.previous = state.current;
        state.current = Cue::Line(1);
        state.changed = state.now;
        let distance = 55.5;
        state.now += 140.0;
        let (old_alpha, old_y) = state.row_pose(true, distance, 0.0);
        let (new_alpha, new_y) = state.row_pose(false, distance, 0.0);
        assert!(old_y < -1.25 && new_y > -1.25);
        assert!(new_alpha > old_alpha);
        assert!((new_y - old_y - distance).abs() < 1e-6);
        assert!(state.row_pose(true, distance, -1.0).1 < old_y);
        assert!(state.row_pose(false, distance, 1.0).1 > new_y);
        state.now += 280.0;
        assert_eq!(state.pose(false), (1.0, -1.25));
        assert_eq!(state.row_pose(false, distance, 4.0), (1.0, -1.25));
        assert_eq!(state.pose(true).0, 0.0);
        state.reduced = true;
        assert_eq!(state.pose(false), (1.0, 0.0));
    }

    #[test]
    fn karaoke_baseline_stays_fixed_after_scrolling() -> Result<()> {
        let mut state = Lyrics::default();
        state.lines = parse_lyrics(
            b"[00:01.00]<00:01.00>First <00:02.00>line<00:03.00>",
            false,
            LyricFormatKind::Lrc,
        )?;
        state.current = Cue::Line(0);
        state.previous = Cue::Line(1);
        for (now, position) in [
            (420.0, 14_200_000),
            (650.0, 16_500_000),
            (1000.0, 20_000_000),
        ] {
            state.now = now;
            state.position = position;
            assert_eq!(state.pose(false), (1.0, 0.0));
            assert_eq!(state.row_pose(false, 55.5, 3.0), (1.0, 0.0));
        }
        state.reduced = true;
        assert_eq!(state.pose(false).1, 0.0);
        Ok(())
    }

    #[test]
    fn reduced_motion_quantizes_karaoke_position_to_100ms_steps() {
        let mut state = Lyrics::default();
        state.position = 15_450_000;
        assert_eq!(state.karaoke_position(), 15_450_000);
        state.reduced = true;
        assert_eq!(state.karaoke_position(), 15_000_000);
        state.position = 15_999_999;
        assert_eq!(state.karaoke_position(), 15_000_000);
        state.position = 16_000_000;
        assert_eq!(state.karaoke_position(), 16_000_000);
        state.position = -500_000;
        assert_eq!(state.karaoke_position(), -1_000_000);
    }

    #[test]
    fn timeline_and_request_buffer_reuse_contiguous_storage_across_updates() -> Result<()> {
        let mut state = Lyrics::default();
        let lrc_a = parse_lyrics(
            b"[00:01.00]One\n[00:02.00]Two\n[00:03.00]Three",
            false,
            LyricFormatKind::Lrc,
        )?;
        let lrc_b = parse_lyrics(
            b"[00:04.00]Four\n[00:05.00]Five",
            false,
            LyricFormatKind::Lrc,
        )?;
        state.apply_lines(Some(lrc_a), "lrclib");
        let timeline_ptr = state.timeline.as_ptr();
        let timeline_cap = state.timeline.capacity();
        state.apply_lines(Some(lrc_b), "musixmatch");
        assert_eq!(state.timeline.as_ptr(), timeline_ptr);
        assert_eq!(state.timeline.capacity(), timeline_cap);
        assert_eq!(state.timeline, [40_000_000, 50_000_000]);

        let song = track();
        let mut buf_cap = 0usize;
        for frame in 0..32_u32 {
            state.serialize_canvas_request(&song)?;
            assert!(!state.request_buf.is_empty());
            if frame == 0 {
                buf_cap = state.request_buf.capacity();
            } else {
                assert_eq!(state.request_buf.capacity(), buf_cap);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    Lyrics,
    Subtitles,
}

#[derive(PartialEq)]
struct SubtitlePolicy {
    language: String,
    priority: String,
    allow_auto: bool,
}

#[derive(Default, PartialEq)]
struct Policy {
    lyrics: Option<String>,
    subtitles: Option<SubtitlePolicy>,
    canvas: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    #[default]
    Hidden,
    Search(&'static str),
    Info,
    Line(usize),
}

#[derive(Clone, Copy)]
pub struct Presentation {
    pub expanded: bool,
    pub reduced: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct OnlineConsent {
    lyrics: bool,
    subtitles: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CanvasRequest<'a> {
    title: &'a str,
    album: &'a str,
    media_source: &'a str,
    youtube_video_id: &'a str,
    preview_ms: i64,
    artist: &'a str,
    duration_ms: i64,
    consent_granted: bool,
    feature_enabled: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SubtitleConfigRequest<'a> {
    preferred_language: &'a str,
    subtitle_priority: &'a str,
    allow_auto_generated: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LyricsFetchRequest<'a> {
    title: &'a str,
    artist: &'a str,
    album: &'a str,
    media_source: &'a str,
    duration_seconds: i64,
    provider_order: Option<&'a str>,
    youtube_video_id: &'a str,
    find_word_timing: bool,
}

#[derive(Default)]
pub struct Lyrics {
    policy: Policy,
    consent: OnlineConsent,
    host: Option<Arc<LyricsSessionHost>>,
    canvas: Option<Arc<SpotifyCanvasHost>>,
    canvas_job: Option<u64>,
    pub canvas_url: Option<String>,
    kind: Option<Source>,
    job: Option<u64>,
    expanded: bool,
    dirty: bool,
    last_video_id: String,
    subtitle_failures: u8,
    subtitle_retry_after: f64,
    timeline: Vec<i64>,
    request_buf: Vec<u8>,
    pub lines: ParsedLyrics,
    pub provider: String,
    pub current: Cue,
    pub previous: Cue,
    pub position: i64,
    pub reduced: bool,
    pub now: f64,
    pub started: f64,
    changed: f64,
    outgoing: (f64, f64),
    hiding_at: Option<f64>,
    companion_start: Option<f64>,
    companion_from: f64,
    widget_exit: Option<(f64, f64)>,
    // Only the outgoing presentation survives a track switch, never its jobs or video URL.
    fading: Option<Box<(Lyrics, MediaSnapshot)>>,
    hide_from: f64,
    reveal_from: f64,
}

fn exp_in(t: f64, exponent: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let min_val = (-exponent).exp();
    ((exponent * (t - 1.0)).exp() - min_val) / (1.0 - min_val)
}

fn is_tidal_preview(track: &MediaSnapshot) -> bool {
    MediaPlatform::parse(&track.media_source) == MediaPlatform::Tidal
        && is_tidal_preview_duration(track.duration_ticks)
}

fn lookup_duration_ticks(track: &MediaSnapshot) -> i64 {
    if is_tidal_preview(track) {
        // Zero means unknown full-track length to the catalog and lyrics matchers.
        0
    } else {
        track.duration_ticks
    }
}

impl Lyrics {
    pub fn configure(&mut self, data: &NotchSettings, committed: bool) {
        let online = !data.enable_local_only_mode;
        if committed {
            self.consent.lyrics = online && data.enable_online_lyrics;
            self.consent.subtitles = online && data.allow_online_subtitles;
        } else {
            self.consent.lyrics &= online && data.enable_online_lyrics;
            self.consent.subtitles &= online && data.allow_online_subtitles;
        }
        let lyrics = self.consent.lyrics && data.enable_spotify_lyrics;
        let subtitles = self.consent.subtitles && data.enable_you_tube_subtitles;
        let canvas = lyrics
            && data.enable_spotify_canvas
            && data.allow_online_canvas
            && has_accepted_spotify_canvas_consent(data.spotify_canvas_consent_version)
            && (committed || self.policy.canvas);
        let policy = Policy {
            lyrics: lyrics.then(|| data.lyrics_provider_priority.clone()),
            subtitles: subtitles.then(|| SubtitlePolicy {
                language: data.language.clone(),
                priority: data.subtitle_priority.clone(),
                allow_auto: !data.ignore_you_tube_auto_subtitles,
            }),
            canvas,
        };
        self.apply_policy(policy);
    }

    fn apply_policy(&mut self, policy: Policy) {
        if policy != self.policy {
            self.reset();
            if let Some(host) = self.host.take() {
                host.close();
            }
            self.canvas = None;
            self.policy = policy;
        }
    }

    fn effective_video_id<'a>(&'a self, track: &'a MediaSnapshot) -> &'a str {
        resolve_video_id(&track.youtube_video_id, &self.last_video_id)
    }

    fn source(&self, track: &MediaSnapshot) -> Option<Source> {
        if track.is_metadata_pending || track.track.trim().is_empty() {
            return None;
        }
        let platform = MediaPlatform::parse(&track.media_source);
        if matches!(platform, MediaPlatform::Spotify | MediaPlatform::Tidal)
            || (platform == MediaPlatform::YouTubeMusic && self.policy.lyrics.is_some())
        {
            return (self.policy.lyrics.is_some()
                && track.duration_ticks > 0
                && (self.expanded || track.is_playing && !track.artist.trim().is_empty()))
            .then_some(Source::Lyrics);
        }
        (self.expanded
            && self.policy.subtitles.is_some()
            && is_valid_video_id(self.effective_video_id(track)))
        .then_some(Source::Subtitles)
    }

    pub fn new_track(&mut self, old: &MediaSnapshot, new: &MediaSnapshot) {
        if old.session_key != new.session_key
            || old.track != new.track
            || old.artist != new.artist
            || old.media_source != new.media_source
            || old.recording_changed(&new.album, &new.youtube_video_id)
            || (old.duration_ticks != new.duration_ticks
                && is_tidal_preview(old) != is_tidal_preview(new))
            || (!new.youtube_video_id.is_empty()
                && self.effective_video_id(old) != new.youtube_video_id)
        {
            self.begin_exit(old);
            let fading = self.fading.take();
            let companion = self.companion_start;
            self.reset();
            self.fading = fading;
            self.companion_start = companion;
            self.last_video_id = if is_valid_video_id(&new.youtube_video_id) {
                new.youtube_video_id.clone()
            } else {
                String::new()
            };
        } else {
            if is_valid_video_id(&new.youtube_video_id) {
                self.last_video_id.clone_from(&new.youtube_video_id);
            }
            if self.kind.is_none() {
                self.dirty = true;
            }
        }
    }

    fn begin_exit(&mut self, track: &MediaSnapshot) {
        if self.reduced {
            self.fading = None;
            self.companion_start = None;
            return;
        }
        if !self.expanded || self.current == Cue::Hidden {
            return;
        }
        self.companion_from = self.widget_exit_alpha(self.now);
        self.companion_start = Some(self.now);
        if self.fading.is_some() {
            return;
        }
        let alpha = self.container_alpha(self.now);
        if alpha <= 0.001 {
            return;
        }
        let mut exit = Self::default();
        exit.hide_from = alpha;
        exit.hiding_at = Some(self.now);
        exit.now = self.now;
        exit.started = self.started;
        exit.changed = self.changed;
        exit.outgoing = self.outgoing;
        exit.current = self.current;
        exit.previous = self.previous;
        exit.position = self.position;
        exit.lines = std::mem::take(&mut self.lines);
        exit.provider = std::mem::take(&mut self.provider);
        self.fading = Some(Box::new((exit, track.clone())));
    }

    pub fn display(&self) -> &Self {
        self.fading.as_ref().map_or(self, |exit| &exit.0)
    }

    pub fn display_track<'a>(&'a self, current: &'a MediaSnapshot) -> &'a MediaSnapshot {
        self.fading.as_ref().map_or(current, |exit| &exit.1)
    }

    fn reset(&mut self) {
        self.fading = None;
        self.widget_exit = None;
        if self.job.take().is_some()
            && let Some(host) = self.host.take()
        {
            host.close();
        }
        if let Some(host) = &self.canvas {
            host.cancel_in_flight();
        }
        self.canvas_url = None;
        self.canvas_job = None;
        self.kind = None;
        self.subtitle_failures = 0;
        self.subtitle_retry_after = 0.0;
        self.timeline.clear();
        self.lines = ParsedLyrics::default();
        self.provider.clear();
        self.current = Cue::Hidden;
        self.previous = Cue::Hidden;
        self.hiding_at = None;
        self.companion_start = None;
        self.hide_from = 0.0;
        self.reveal_from = 0.0;
        self.dirty = true;
    }

    pub fn hide_at(&mut self, now: f64) {
        if !self.active() || self.hiding_at.is_some() {
            return;
        }
        self.hide_from = self.container_alpha(now);
        self.companion_from = self.widget_reveal_alpha(now);
        self.expanded = false;
        // Reuse the pending lyrics lookup when the notch expands again.
        if self.kind != Some(Source::Lyrics)
            && self.job.take().is_some()
            && let Some(host) = self.host.take()
        {
            host.close();
        }
        if let Some(host) = &self.canvas {
            host.cancel_in_flight();
        }
        self.canvas_job = None;
        self.hiding_at = Some(now);
        self.companion_start = Some(now);
        self.advance_hide(now);
    }

    pub fn advance_hide(&mut self, now: f64) {
        self.now = now;
        if let Some(exit) = &mut self.fading {
            exit.0.now = now;
            if self.reduced || exit.0.hiding_at.is_some_and(|start| now - start >= 300.0) {
                self.fading = None;
            }
        }
        if self.reduced
            || self
                .companion_start
                .is_some_and(|start| now - start >= 500.0)
        {
            self.companion_start = None;
        }
        if let Some(start) = self.hiding_at
            && (self.reduced || now - start >= 300.0)
        {
            if self.kind == Some(Source::Lyrics) {
                self.hiding_at = None;
                self.reveal_from = 0.0;
                self.current = Cue::Hidden;
                self.previous = Cue::Hidden;
            } else {
                let companion = self.companion_start;
                self.reset();
                self.companion_start = companion;
            }
        }
    }

    pub fn container_alpha(&self, now: f64) -> f64 {
        if let Some(start) = self.hiding_at {
            if self.reduced {
                return 0.0;
            }
            let t = progress(now - start, 300.0);
            return (self.hide_from * (1.0 - exp_in(t, 4.0))).clamp(0.0, 1.0);
        }
        if self.reduced || !self.expanded {
            return f64::from(self.current != Cue::Hidden || self.previous != Cue::Hidden);
        }
        mix(
            self.reveal_from,
            1.0,
            exponential(progress(now - self.started, 420.0), 6.0),
        )
    }

    fn widget_exit_alpha(&self, now: f64) -> f64 {
        let (start, from) = self.widget_exit.unwrap_or((self.started, 1.0));
        from * (1.0 - exp_in(progress(now - start, 250.0), 4.0))
    }

    pub fn widget_reveal_alpha(&self, now: f64) -> f64 {
        // Opening can paint before the first cue or Canvas response arrives.
        if (self.expanded && self.kind == Some(Source::Lyrics) && self.active())
            || (self.canvas_url.is_some() && !self.timeline.is_empty())
        {
            return 0.0;
        }
        if let Some(start) = self.companion_start {
            if self.reduced {
                return 1.0;
            }
            return mix(
                self.companion_from,
                1.0,
                exponential(progress(now - start - 150.0, 350.0), 6.0),
            );
        }
        if self.active() && !self.reduced {
            return self.widget_exit_alpha(now);
        }
        f64::from(!self.active())
    }

    fn can_retry_subtitles(&self) -> bool {
        self.subtitle_failures < 4
            && (self.subtitle_failures == 0 || self.now >= self.subtitle_retry_after)
    }

    fn maybe_fetch_canvas(&mut self, session: i64, track: &MediaSnapshot, source: Source) {
        if self.expanded
            && self.policy.canvas
            && source == Source::Lyrics
            && self.canvas_job.is_none()
            && self.canvas_url.is_none()
            && (self.job.is_some() || !self.timeline.is_empty())
        {
            self.fetch_canvas(session, track);
        }
    }

    fn resume_or_clear_hide(&mut self) {
        if self.timeline.is_empty() && self.job.is_none() {
            self.hiding_at = None;
            self.reveal_from = 0.0;
            self.hide_from = 0.0;
            self.current = Cue::Hidden;
            self.previous = Cue::Hidden;
            self.dirty = true;
        } else {
            self.reveal_from = self.container_alpha(self.now);
            self.started = self.now;
            self.hiding_at = None;
            self.dirty = true;
        }
    }

    fn start_search(&mut self, session: i64, track: &MediaSnapshot, retry: bool) {
        let Some(source) = self.source(track) else {
            return;
        };
        let allow_search = self.kind != Some(source)
            || (retry && source == Source::Subtitles && self.can_retry_subtitles());
        if allow_search {
            self.kind = Some(source);
            let force = retry && self.started > 0.0;
            match self.search(session, track, (source, force)) {
                Ok(job) => self.job = Some(job),
                Err(error) => crate::media::report(format_args!("Synchronized text: {error}")),
            }
        }
        self.maybe_fetch_canvas(session, track, source);
    }

    pub fn reconcile(
        &mut self,
        session: i64,
        track: &MediaSnapshot,
        Presentation { expanded, reduced }: Presentation,
    ) {
        self.reduced = reduced;
        if !expanded && self.expanded {
            self.hide_at(self.now);
        } else if !expanded
            && reduced
            && (self.hiding_at.is_some() || self.companion_start.is_some())
        {
            self.advance_hide(self.now);
        }
        if expanded && !self.expanded {
            self.companion_start = None;
        }
        if expanded && self.hiding_at.is_some() {
            self.resume_or_clear_hide();
        }
        if !self.dirty && self.expanded == expanded {
            return;
        }
        if !expanded
            && self.canvas_job.take().is_some()
            && let Some(host) = &self.canvas
        {
            host.cancel_in_flight();
        }
        let retry = expanded && !self.expanded && self.job.is_none() && self.timeline.is_empty();
        self.expanded = expanded;
        self.dirty = false;
        self.start_search(session, track, retry);
    }

    fn serialize_canvas_request(&mut self, track: &MediaSnapshot) -> Result<()> {
        self.request_buf.clear();
        let request = CanvasRequest {
            title: &track.track,
            album: &track.album,
            media_source: &track.media_source,
            youtube_video_id: resolve_video_id(&track.youtube_video_id, &self.last_video_id),
            preview_ms: if is_tidal_preview(track) {
                track.duration_ticks / TICKS_PER_MILLISECOND
            } else {
                0
            },
            artist: &track.artist,
            duration_ms: lookup_duration_ticks(track) / TICKS_PER_MILLISECOND,
            consent_granted: true,
            feature_enabled: true,
        };
        serde_json::to_writer(&mut self.request_buf, &request)?;
        Ok(())
    }

    fn fetch_canvas(&mut self, session: i64, track: &MediaSnapshot) {
        if let Err(error) = self.serialize_canvas_request(track) {
            crate::media::report(format_args!("Spotify Canvas lookup: {error}"));
            return;
        }
        let host = self
            .canvas
            .get_or_insert_with(|| Arc::new(SpotifyCanvasHost::new(session, "")));
        match host.fetch_async(&self.request_buf) {
            Ok(id) => self.canvas_job = Some(id),
            Err(error) => crate::media::report(format_args!("Spotify Canvas lookup: {error}")),
        }
    }

    fn write_lyrics_request(&mut self, track: &MediaSnapshot, video_id: &str) -> Result<()> {
        self.request_buf.clear();
        serde_json::to_writer(
            &mut self.request_buf,
            &LyricsFetchRequest {
                title: &track.track,
                artist: &track.artist,
                album: &track.album,
                media_source: &track.media_source,
                duration_seconds: lookup_duration_ticks(track) / TICKS_PER_SECOND,
                provider_order: self.policy.lyrics.as_deref(),
                youtube_video_id: video_id,
                find_word_timing: true,
            },
        )?;
        Ok(())
    }

    fn search(
        &mut self,
        session: i64,
        track: &MediaSnapshot,
        (source, force): (Source, bool),
    ) -> Result<u64> {
        let (language, priority, auto) = self
            .policy
            .subtitles
            .as_ref()
            .map_or(("", "", false), |sub| {
                (sub.language.as_str(), sub.priority.as_str(), sub.allow_auto)
            });
        self.request_buf.clear();
        serde_json::to_writer(
            &mut self.request_buf,
            &SubtitleConfigRequest {
                preferred_language: language,
                subtitle_priority: priority,
                allow_auto_generated: auto,
            },
        )?;
        let host = self
            .host
            .get_or_insert_with(|| Arc::new(LyricsSessionHost::new(session, 16)))
            .clone();
        host.configure_subtitles(&self.request_buf)?;
        let video_id = resolve_video_id(&track.youtube_video_id, &self.last_video_id).to_owned();
        match source {
            Source::Lyrics => {
                self.write_lyrics_request(track, &video_id)?;
                Ok(host.fetch_lyrics_async(&self.request_buf)?)
            }
            Source::Subtitles => Ok(host.fetch_subtitles_async(&video_id, force)?),
        }
    }

    fn record_subtitle_result(&mut self, empty: bool) {
        if empty {
            self.subtitle_failures = self.subtitle_failures.saturating_add(1);
            self.subtitle_retry_after = self.now + 5000.0;
        } else {
            self.subtitle_failures = 0;
            self.subtitle_retry_after = 0.0;
        }
    }

    pub fn receive(&mut self, event: MediaEvent) -> bool {
        let (data, provider) = match event {
            MediaEvent::LyricsPreview {
                job_id,
                lyrics,
                provider,
            } if self.job == Some(job_id) => (Some(lyrics), provider),
            MediaEvent::LyricsCompleted {
                job_id,
                lyrics,
                provider,
            } if self.job == Some(job_id) => {
                self.job = None;
                (lyrics, provider)
            }
            MediaEvent::SubtitlesCompleted { job_id, lyrics, .. } if self.job == Some(job_id) => {
                self.job = None;
                self.record_subtitle_result(lyrics.as_ref().is_none_or(|l| l.lines.is_empty()));
                (lyrics, "YouTube".into())
            }
            MediaEvent::CanvasCompleted {
                job_id, canvas_url, ..
            } if self.canvas_job == Some(job_id) => {
                self.canvas_job = None;
                self.canvas_url =
                    canvas_url.filter(|url| vnotch_core::media::spotify::is_valid_canvas_url(url));
                return true;
            }
            _ => return false,
        };
        self.apply_lines(data, &provider);
        true
    }

    fn should_apply_lines(&self, lines: &ParsedLyrics, provider: &str) -> bool {
        if lines.lines.is_empty() {
            return false;
        }
        if classify_sync_tier(lines, false) < classify_sync_tier(&self.lines, false) {
            return false;
        }
        !(lines.words.is_empty()
            && !self.lines.lines.is_empty()
            && (self.provider == provider || self.lines == *lines))
    }

    fn apply_lines(&mut self, data: Option<ParsedLyrics>, provider: &str) {
        let trimmed = provider.trim();
        if let Some(lines) = data.filter(|l| self.should_apply_lines(l, trimmed)) {
            self.timeline.clear();
            self.timeline
                .extend(lines.lines.iter().map(|l| l.start_ticks));
            self.lines = lines;
            trimmed.clone_into(&mut self.provider);
            if matches!(self.previous, Cue::Line(_)) {
                self.previous = Cue::Hidden;
            }
            if matches!(self.current, Cue::Line(_)) {
                self.current =
                    usize::try_from(find_active_lyric_index(&self.timeline, self.position))
                        .map_or(Cue::Info, Cue::Line);
            }
        } else if self.job.is_none() && self.timeline.is_empty() {
            if self.expanded && matches!(self.current, Cue::Search(_)) {
                self.begin_exit(&MediaSnapshot::default());
                self.current = Cue::Hidden;
                self.previous = Cue::Hidden;
            }
            self.canvas_url = None;
            self.canvas_job = None;
            if let Some(host) = &self.canvas {
                host.cancel_in_flight();
            }
        }
    }

    pub fn karaoke_position(&self) -> i64 {
        const REDUCED_STEP_TICKS: i64 = TICKS_PER_SECOND / 10;
        if self.reduced {
            self.position
                .saturating_sub(self.position.rem_euclid(REDUCED_STEP_TICKS))
        } else {
            self.position
        }
    }

    pub fn active(&self) -> bool {
        self.hiding_at.is_some()
            || ((self.expanded || self.kind != Some(Source::Lyrics))
                && (self.job.is_some() || !self.timeline.is_empty()))
    }

    #[cfg(test)]
    pub(crate) fn set_active_for_test(&mut self, active: bool) {
        self.job = active.then_some(1);
    }

    pub fn moving(&self) -> bool {
        if self.reduced {
            return false;
        }
        let hiding = self
            .companion_start
            .is_some_and(|start| self.now - start < 500.0);
        let active = self.active()
            && (matches!(self.current, Cue::Search(_))
                || self.now - self.changed < 560.0
                || self.now - self.started < 420.0);
        self.fading.is_some() || hiding || active
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Sample lyric transitions at one timestamp"
    )]
    pub fn sample(&mut self, position: i64, now: f64) {
        self.now = now;
        self.position = position;
        if self.hiding_at.is_some() {
            self.advance_hide(now);
            return;
        }
        let next = if !self.timeline.is_empty() {
            usize::try_from(find_active_lyric_index(&self.timeline, position))
                .map_or(Cue::Info, Cue::Line)
        } else if self.job.is_some() {
            Cue::Search(if self.kind == Some(Source::Subtitles) {
                "subtitles.searching"
            } else {
                "lyrics.searching"
            })
        } else {
            Cue::Hidden
        };
        if next != self.current {
            self.outgoing = self.pose(false);
            self.previous = self.current;
            self.current = next;
            self.changed = now;
            if self.previous == Cue::Hidden {
                let from = if self.companion_start.is_some() || self.kind == Some(Source::Lyrics) {
                    self.widget_reveal_alpha(now)
                } else {
                    1.0
                };
                self.companion_start = None;
                self.widget_exit = Some((now, from));
                // A fast cache hit can arrive while the previous line is still fading.
                self.started = self
                    .fading
                    .as_ref()
                    .and_then(|exit| exit.0.hiding_at)
                    .map_or(now, |start| now.max(start + 300.0));
                self.changed = self.started;
            }
        }
    }

    fn word_timed(&self) -> bool {
        matches!(
            self.current,
            Cue::Line(i) if self.lines.lines.get(i).is_some_and(|l| l.word_count > 0)
        )
    }

    fn line_entrance(&self) -> (f64, f64, f64) {
        if matches!(self.previous, Cue::Line(_)) {
            return (0.0, 420.0, LINE_HEIGHT);
        }
        let karaoke = self.word_timed();
        let (delay, y) = match self.previous {
            Cue::Search(_) => (75.0, 10.0),
            Cue::Info => (110.0, 10.0),
            _ if karaoke => (0.0, 6.0),
            _ => (25.0, 14.0),
        };
        if karaoke {
            (delay, 220.0, 6.0)
        } else {
            (delay, 450.0, y)
        }
    }

    pub(super) fn edge_fade_slide(&self) -> Option<f64> {
        if self.reduced || self.hiding_at.is_some() || !matches!(self.current, Cue::Line(_)) {
            return None;
        }
        let (delay, duration, y) = self.line_entrance();
        (self.now - self.changed < delay + duration).then_some(y)
    }

    pub fn pose(&self, outgoing: bool) -> (f64, f64) {
        self.row_pose(outgoing, LINE_HEIGHT, 0.0)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep incoming and outgoing row equations together"
    )]
    pub(super) fn row_pose(&self, outgoing: bool, distance: f64, row: f64) -> (f64, f64) {
        if self.reduced {
            return (f64::from(!outgoing), 0.0);
        }
        let elapsed = self.now - self.changed;
        let active_y = if self.word_timed() { 0.0 } else { -1.25 };
        if matches!((self.previous, self.current), (Cue::Line(_), Cue::Line(_))) {
            let (_, duration, _) = self.line_entrance();
            let p = progress(elapsed, duration);
            // Stagger around the cue boundary, keeping both endpoints fixed.
            let p = p - 0.2 * row * p * (1.0 - p);
            let t = spline(p, (0.25, 0.05), (0.22, 1.0));
            let y = mix(self.outgoing.1 + distance, active_y, t);
            return if outgoing {
                (self.outgoing.0 * (1.0 - t).powi(2), y - distance)
            } else {
                (1.0 - (1.0 - t).powi(2), y)
            };
        }
        if outgoing {
            return self.outgoing_pose(elapsed, self.word_timed());
        }
        if matches!(self.current, Cue::Search(_)) {
            let p = (1.0 - progress(elapsed, 240.0)).powi(3);
            return (1.0 - p, 8.0 * p);
        }
        if self.current == Cue::Info {
            let (delay, y) = match self.previous {
                Cue::Search(_) => (70.0, 10.0),
                Cue::Line(_) => (60.0, 8.0),
                _ => (0.0, 6.0),
            };
            let t = exponential(progress(elapsed - delay, 320.0), 5.0);
            return (t, (1.0 - t) * y);
        }
        let (delay, duration, y) = self.line_entrance();
        let t = exponential(progress(elapsed - delay, duration), 5.0);
        (t, mix(y, active_y, t))
    }

    fn outgoing_pose(&self, elapsed: f64, karaoke: bool) -> (f64, f64) {
        let (dur, end_y) = if matches!(self.previous, Cue::Search(_)) {
            (160.0, -8.0)
        } else if self.previous == Cue::Info {
            (220.0, -8.0)
        } else if self.current == Cue::Info {
            (220.0, -10.0)
        } else if karaoke {
            (180.0, -6.0)
        } else {
            (300.0, -14.0)
        };
        let t = progress(elapsed, dur).powi(3);
        (self.outgoing.0 * (1.0 - t), mix(self.outgoing.1, end_y, t))
    }
}

impl Drop for Lyrics {
    fn drop(&mut self) {
        if let Some(host) = &self.host {
            host.close();
        }
        if let Some(host) = &self.canvas {
            host.cancel_in_flight();
        }
    }
}

fn resolve_video_id<'a>(track_id: &'a str, last_id: &'a str) -> &'a str {
    if is_valid_video_id(track_id) {
        track_id
    } else if is_valid_video_id(last_id) {
        last_id
    } else {
        ""
    }
}
