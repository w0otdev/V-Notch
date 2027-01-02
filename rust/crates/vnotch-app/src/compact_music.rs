use super::motion::{Frame, MainView, SoftSpring, exponential, progress};
use vnotch_rust::sys::m10::MediaSnapshot;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layout;
    use vnotch_core::platform::NotchView;

    #[test]
    fn clipboard_peek_matches_the_peak_and_lands_even_without_playback() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            widget: false,
            island: false,
        })?;
        let rest = view.frame(0.0);
        assert!(view.clipboard_peek(10.0));
        assert!(view.needs_timer());
        let peak = view.frame(110.0);
        assert!((peak.width - rest.width * 1.06).abs() < 0.001);
        assert!((peak.height - rest.height * 0.95).abs() < 0.001);
        assert!(peak.music.is_none());
        assert_eq!(view.frame(510.0).width, rest.width);
        assert!(!view.needs_timer());
        view.navigate(vnotch_core::platform::NotchView::Media, 600.0);
        assert!(!view.clipboard_peek(605.0));
        view.frame(1550.0);
        assert!(!view.clipboard_peek(1551.0));
        Ok(())
    }

    #[test]
    fn repeated_copy_restarts_the_hold_and_navigation_cancels_the_check() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            widget: false,
            island: true,
        })?;
        view.music.update(
            &MediaSnapshot {
                track: "One".into(),
                is_playing: true,
                ..Default::default()
            },
            0.0,
        );
        assert!(view.clipboard_peek(1000.0));
        let peak = view.frame(1100.0);
        let feedback = peak.peek.unwrap();
        assert!((feedback.text_alpha - 0.64).abs() < 1e-6);
        assert!((view.music.feedback().icon - 0.691_559).abs() < 1e-6);
        assert_eq!(view.frame(1100.0), peak);
        view.frame(1499.0);
        assert!(view.needs_timer());
        view.frame(1500.0);
        assert!(!view.needs_timer());
        assert_eq!(view.music.peek_deadline(), Some(2600.0));
        view.frame(2000.0);
        assert!(view.clipboard_peek(2200.0));
        assert!(view.needs_timer());
        assert_eq!(view.music.peek_deadline(), None);
        let hold = view.frame(3000.0).peek.unwrap();
        assert!(!view.needs_timer());
        assert_eq!(view.music.peek_deadline(), Some(3800.0));
        assert_eq!(hold.text_alpha, 1.0);
        assert_eq!(hold.cover_alpha, 0.0);
        view.frame(3800.0);
        assert!(view.needs_timer());
        let returning = view.frame(3900.0).peek.unwrap();
        assert_eq!(returning.text_alpha, 0.0);
        assert!((returning.cover_alpha - 0.75).abs() < 1e-6);
        assert!((view.music.feedback().icon - 0.308_441).abs() < 1e-6);
        assert_eq!(view.music.feedback().check, 1.0);
        assert!(view.frame(4400.0).peek.is_none());
        assert!(view.clipboard_peek(4500.0));
        view.frame(5000.0);
        assert_eq!(view.music.peek_deadline(), Some(6100.0));
        view.music.update(&MediaSnapshot::default(), 5010.0);
        assert!(view.needs_timer());
        assert_eq!(view.music.peek_deadline(), None);
        view.navigate(vnotch_core::platform::NotchView::Secondary, 5100.0);
        assert!(view.frame(5110.0).peek.is_none());
        Ok(())
    }

    #[test]
    fn rapid_duplicate_clipboard_updates_coalesce_into_a_single_peek() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            widget: false,
            island: true,
        })?;
        view.music.update(
            &MediaSnapshot {
                track: "One".into(),
                is_playing: true,
                ..Default::default()
            },
            0.0,
        );
        assert!(view.clipboard_peek(1000.0));
        assert!(!view.clipboard_peek(1050.0));
        assert!(!view.clipboard_peek(1250.0));
        view.frame(1500.0);
        assert_eq!(view.music.peek_deadline(), Some(2600.0));
        assert!(view.clipboard_peek(1500.0));
        view.frame(2000.0);
        assert_eq!(view.music.peek_deadline(), Some(3100.0));
        Ok(())
    }

    #[test]
    fn playback_morph_reverses_from_its_live_value_and_releases_after_resume() -> crate::Result<()>
    {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let mut song = MediaSnapshot {
            track: "Sample".into(),
            is_playing: true,
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        view.frame(1000.0);
        assert_eq!(view.music.feedback().icon, 0.0);
        song.is_playing = false;
        view.music.update(&song, 1000.0);
        for tick in 1..=6 {
            view.frame(1000.0 + f64::from(tick) * 1000.0 / 60.0);
        }
        let paused = view.music.feedback();
        assert!((paused.icon - 0.691_559).abs() < 1e-6);
        assert!((paused.play - 0.308_441).abs() < 1e-6);
        song.is_playing = true;
        view.music.update(&song, 1100.0);
        view.frame(1100.0);
        assert_eq!(view.music.feedback().play, paused.play);
        for tick in 1..=130 {
            let now = 1100.0 + f64::from(tick) * 1000.0 / 60.0;
            view.music.update(&song, now);
            view.frame(now);
            if tick == 80 {
                assert_eq!(view.music.feedback().icon, 1.0);
                assert_eq!(view.music.feedback().play, 1.0);
            }
        }
        assert_eq!(view.music.feedback().icon, 0.0);
        Ok(())
    }

    #[test]
    fn paused_track_retains_artwork_and_stops_ticking_until_playback_resumes() -> crate::Result<()>
    {
        let mut view = MainView::new(Layout {
            widget: false,
            island: true,
        })?;
        let mut song = MediaSnapshot {
            track: "Sample".into(),
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        assert!(view.frame(0.0).music.is_some());
        assert!(view.needs_timer());
        for step in 1..=180 {
            let now = f64::from(step) * 1000.0 / 60.0;
            view.frame(now);
            view.music.bars.advance(now, false, Default::default());
        }
        assert_eq!(view.frame(3000.0).music.unwrap().alpha, 1.0);
        assert!(!view.needs_timer());
        song.is_playing = true;
        view.music.update(&song, 3500.0);
        assert!(view.needs_timer());
        assert_eq!(view.frame(3500.0).music.unwrap().alpha, 1.0);
        song.is_playing = false;
        view.music.update(&song, 4000.0);
        for step in 1..=180 {
            let now = 4000.0 + f64::from(step) * 1000.0 / 60.0;
            view.frame(now);
            view.music.bars.advance(now, false, Default::default());
        }
        assert_eq!(view.frame(7000.0).music.unwrap().alpha, 1.0);
        assert!(!view.needs_timer());
        Ok(())
    }

    #[test]
    fn playback_reverses_the_outgoing_check_without_waiting_for_the_cover() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            widget: false,
            island: true,
        })?;
        let mut song = MediaSnapshot {
            track: "Sample".into(),
            is_playing: true,
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        assert!(view.clipboard_peek(1000.0));
        view.frame(1500.0);
        song.is_playing = false;
        view.music.update(&song, 2500.0);
        assert_eq!(view.music.feedback().play, 1.0);
        for step in 1..=9 {
            view.frame(2500.0 + f64::from(step) * 1000.0 / 60.0);
        }
        let cover = view.frame(2650.0).peek.unwrap();
        let returning = view.music.feedback();
        assert!((returning.icon - 0.662_627).abs() < 1e-6);
        assert_eq!(returning.check, 1.0);
        song.is_playing = true;
        view.music.update(&song, 2650.0);
        assert_eq!(view.frame(2650.0).peek.unwrap(), cover);
        assert_eq!(view.music.feedback().icon, returning.icon);
        for step in 1..=6 {
            view.frame(2650.0 + f64::from(step) * 1000.0 / 60.0);
        }
        assert!(view.frame(2750.0).peek.is_some());
        let resumed = view.music.feedback();
        assert!((resumed.check - 0.308_441).abs() < 1e-6);
        assert!(resumed.icon > returning.icon);
        assert!(resumed.play < 1.0);
        assert!(view.clipboard_peek(2750.0));
        assert!(view.frame(2750.0).peek.unwrap().holding);
        let repeated = view.music.feedback();
        assert_eq!(repeated.icon, resumed.icon);
        assert_eq!(repeated.check, resumed.check);
        Ok(())
    }

    #[test]
    fn switching_tracks_and_hiding_reset_feedback_while_copy_keeps_priority() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: true,
            widget: true,
        })?;
        let mut song = MediaSnapshot {
            track: "Sample".into(),
            is_playing: true,
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        view.frame(1000.0);
        song.is_playing = false;
        view.music.update(&song, 1000.0);
        view.frame(1200.0);
        let paused = view.music.feedback();
        assert!((paused.icon - 0.337_373).abs() < 1e-6);
        assert!(view.clipboard_peek(1200.0));
        assert!(view.frame(1200.0).peek.unwrap().holding);
        assert_eq!(view.music.feedback().icon, paused.icon);
        song.is_playing = true;
        view.music.update(&song, 1250.0);
        assert!(view.frame(1900.0).peek.unwrap().holding);
        assert_eq!(view.music.feedback().check, 1.0);
        view.frame(3500.0);
        assert_eq!(view.music.feedback().icon, 0.0);
        song.is_playing = false;
        view.music.update(&song, 3600.0);
        view.frame(3650.0);
        song.track = "Second".into();
        song.is_playing = true;
        view.music.update(&song, 3650.0);
        assert_eq!(view.music.feedback().icon, 0.0);
        song.is_playing = false;
        view.music.update(&song, 3700.0);
        view.frame(3750.0);
        view.navigate(NotchView::Media, 3800.0);
        view.frame(4000.0);
        assert_eq!(view.music.feedback().icon, 0.0);
        Ok(())
    }

    #[test]
    fn metadata_gaps_do_not_restart_reveal_or_extend_debounce() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let playing = MediaSnapshot {
            is_playing: true,
            track: "Sample".into(),
            ..Default::default()
        };
        let idle = MediaSnapshot::default();
        view.music.update(
            &MediaSnapshot {
                is_playing: true,
                ..Default::default()
            },
            0.0,
        );
        assert!(view.frame(0.0).music.is_none());
        view.music.update(&playing, 0.0);
        assert_eq!(view.frame(100.0).music.unwrap().alpha, 0.5);
        view.music.update(&idle, 500.0);
        view.music.update(&playing, 1999.0);
        assert_eq!(view.frame(2100.0).music.unwrap().alpha, 1.0);
        view.music.update(&idle, 2400.0);
        view.music.update(&idle, 3500.0);
        assert_eq!(view.frame(3899.0).music.unwrap().alpha, 1.0);
        let squeezing = view.frame(4000.0);
        assert_eq!(squeezing.music.unwrap().alpha, 0.75);
        assert!((squeezing.width / 230.0 - 0.971_598).abs() < 0.000_001);
        assert_eq!(view.frame(4400.0).idle_alpha, 1.0);
        assert!(!view.needs_timer());
        Ok(())
    }

    #[test]
    fn expanded_player_replaces_compact_artwork_until_collapse() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: true,
            widget: false,
        })?;
        view.music.update(
            &MediaSnapshot {
                is_playing: true,
                track: "Sample".into(),
                ..Default::default()
            },
            0.0,
        );
        assert_eq!(view.frame(500.0).idle_alpha, 0.0);
        view.navigate(NotchView::Media, 510.0);
        assert!(view.frame(1300.0).music.is_none());
        view.navigate(NotchView::Compact, 1400.0);
        assert!(view.frame(2100.0).music.is_some());
        Ok(())
    }

    #[test]
    fn compact_thumb_hover_debounces_leave_expands_and_scrolls_marquee() -> crate::Result<()> {
        let mut music = Music::new()?;
        music.update(
            &MediaSnapshot {
                is_playing: true,
                track: "A Very Long Compact Title".into(),
                ..Default::default()
            },
            0.0,
        );
        assert!(music.set_thumbnail_hovered(true, 100.0));
        assert!(!music.set_thumbnail_hovered(true, 110.0));
        assert!(music.animating());
        let mid = music.hover_pose_with_marquee(350.0, false, (260.0, 120.0));
        assert!(mid.width_delta > 20.0 && mid.height_delta > 20.0 && mid.info_alpha > 0.99);
        let full = music.hover_pose_with_marquee(1500.0, true, (260.0, 120.0));
        assert!((full.width_delta - 24.0).abs() < 1e-6 && (full.height_delta - 22.0).abs() < 1e-6);
        assert!((full.cover_scale - 1.28).abs() < 1e-6 && (full.cover_radius - 8.0).abs() < 1e-6);
        assert!(full.marquee_fade && full.marquee_x < -1.0);
        assert!(music.set_thumbnail_hovered(false, 1600.0));
        assert!(!music.set_thumbnail_hovered(false, 1610.0));
        assert_eq!(music.hover_deadline(), Some(1740.0));
        music.advance_thumbnail_hover(1739.0);
        assert!(music.hover_pose(1739.0, false).info_alpha > 0.99);
        music.advance_thumbnail_hover(1740.0);
        assert!(music.thumbnail_hovered());
        music.finish_thumbnail_hover_leave(1740.0);
        let leaving = music.hover_pose_with_marquee(1860.0, false, (260.0, 120.0));
        assert!(leaving.info_alpha < 0.5 && leaving.width_delta < 32.0);
        assert!(leaving.marquee_fade && leaving.marquee_x < -1.0);
        assert!(music.hover_pose(2200.0, false).width_delta.abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn compact_hover_resizes_the_shell_and_restarts_the_marquee_on_change() -> crate::Result<()> {
        for island in [false, true] {
            let mut view = MainView::new(Layout {
                island,
                widget: true,
            })?;
            let mut song = MediaSnapshot {
                track: "First".into(),
                ..Default::default()
            };
            view.music.update(&song, 0.0);
            let mut frame = view.frame(1000.0);
            let base = (frame.width, frame.height);
            view.music.set_thumbnail_hovered(true, 1000.0);
            view.apply_thumbnail_hover(&mut frame, 2500.0);
            assert_eq!(frame.width - base.0, if island { 24.0 } else { 32.0 });
            assert_eq!(frame.height - base.1, if island { 22.0 } else { 36.0 });
            song.track = "Second".into();
            view.music.update(&song, 2500.0);
            let pose = view
                .music
                .hover_pose_with_marquee(2600.0, island, (300.0, 180.0));
            assert_eq!(pose.marquee_x, 0.0);
            assert_eq!(pose.info_alpha, 1.0);
        }
        Ok(())
    }

    #[test]
    fn compact_title_is_clipped_to_the_lower_row_and_suppressed_by_copy() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let song = MediaSnapshot {
            track: "A long title that extends beyond the compact viewport".into(),
            ..Default::default()
        };
        view.playback.update(song.clone());
        view.music.update(&song, 0.0);
        view.music.set_thumbnail_hovered(true, 1000.0);
        let mut frame = view.frame(2400.0);
        frame.width = 160.0;
        frame.height = 66.0;
        let mut font = crate::text::Font::display(96, crate::text::Weight::Bold)?;
        let mut draw = |view: &MainView, frame: &Frame| -> crate::Result<image::RgbaImage> {
            let mut image = image::RgbaImage::new(160, 66);
            view.paint_compact_title(
                frame,
                crate::canvas::Canvas {
                    font: &mut font,
                    target: crate::canvas::Target {
                        image: &mut image,
                        opacity: 1.0,
                        scale: 1.0,
                        origin: (0.0, 0.0),
                        clip: crate::clock::Clip {
                            left: 0,
                            top: 0,
                            right: 160,
                            bottom: 66,
                        },
                    },
                },
                crate::canvas::WHITE,
            )?;
            Ok(image)
        };
        let visible = draw(&view, &frame)?;
        assert!(visible.pixels().any(|p| p[0] > 0));
        assert!(
            visible
                .enumerate_pixels()
                .all(|(x, y, p)| p[0] == 0 || ((8..152).contains(&x) && (42..66).contains(&y)))
        );
        assert!(view.clipboard_peek(2500.0));
        let copied = view.frame(2650.0);
        assert!(draw(&view, &copied)?.pixels().all(|p| p[0] == 0));
        Ok(())
    }

    #[test]
    fn compact_title_keeps_the_first_row_fixed_as_the_island_expands() {
        assert_eq!(title_top(true, 36.0), 39.0);
        assert_eq!(title_top(true, 20.0), 32.0);
        assert_eq!(title_top(false, 30.0), 42.0);
    }

    #[test]
    fn reduced_compact_music_keeps_feedback_holds_without_scaling_or_fading() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.set_reduced(true);
        let rest = view.frame(0.0);
        let song = MediaSnapshot {
            track: "Song".into(),
            has_thumbnail: true,
            ..Default::default()
        };
        view.music.update(&song, 100.0);
        assert_eq!(view.frame(100.0).music.unwrap().alpha, 1.0);
        assert!(view.clipboard_peek(600.0));
        let copied = view.frame(610.0);
        assert_eq!(copied.width, rest.width);
        assert_eq!(copied.peek.unwrap().text_alpha, 1.0);
        assert_eq!(view.music.feedback().check, 1.0);
        assert_eq!(view.music.peek_deadline(), Some(2200.0));
        assert!(view.frame(2200.0).peek.is_none());
        assert_eq!(view.music.feedback().icon, 0.0);
        view.music.update(&MediaSnapshot::default(), 2400.0);
        assert!(view.frame(3899.0).music.is_some());
        assert!(view.frame(3900.0).music.is_none());
        Ok(())
    }

    #[test]
    fn track_change_bounce_and_thumb_reveal_respect_reduced_motion() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: false,
        })?;
        view.music.update(
            &MediaSnapshot {
                is_playing: true,
                track: "Track".into(),
                has_thumbnail: true,
                ..Default::default()
            },
            0.0,
        );
        let early = view.frame(100.0).music.unwrap();
        assert!(early.cover_scale > 0.0 && early.cover_scale < 1.0 && early.alpha > 0.5);
        assert!((view.frame(500.0).music.unwrap().cover_scale - 1.0).abs() < 1e-6);
        view.music.trigger_track_change_bounce(600.0, false);
        let peak = view.frame(750.0).music.unwrap();
        assert!((peak.axes.0 - 1.12).abs() < 1e-3 && (peak.axes.1 - 0.92).abs() < 1e-3);
        let settled = view.frame(1450.0).music.unwrap();
        assert_eq!(settled.axes, (1.0, 1.0));
        view.music.trigger_track_change_bounce(1500.0, true);
        assert_eq!(view.frame(1580.0).music.unwrap().axes, (1.0, 1.0));
        Ok(())
    }

    #[test]
    fn compact_geometry_anchors_top_left_hover_and_keeps_island_row_fixed() -> crate::Result<()> {
        let song = MediaSnapshot {
            is_playing: true,
            track: "Track".into(),
            ..Default::default()
        };
        for island in [false, true] {
            let mut view = MainView::new(Layout {
                island,
                widget: true,
            })?;
            view.music.update(&song, 0.0);
            let base = view.frame(1000.0);
            let base_geom = compact_geometry(&base, island).unwrap();
            view.music.set_thumbnail_hovered(true, 1000.0);
            let mut hovered = view.frame(2500.0);
            let hover_geom = compact_geometry(&hovered, island).unwrap();
            let scale = if island { 1.28 } else { 1.5 };
            assert!(hovered.compact_hover.active());
            assert!((hover_geom.cover_rect[0] - base_geom.cover_rect[0]).abs() < 1e-6);
            assert!((hover_geom.cover_rect[1] - base_geom.cover_rect[1]).abs() < 1e-6);
            assert!((hover_geom.cover_rect[2] - 22.0 * scale).abs() < 1e-6);
            let row_dy = compact_row_center_y(&hovered, island, 1.0)
                - compact_row_center_y(&base, island, 1.0);
            assert!(row_dy.abs() < 1e-6);
            hovered.music.as_mut().unwrap().cover_scale = 0.5;
            let entrance = compact_geometry(&hovered, island).unwrap();
            assert_eq!(entrance.cover_center, hover_geom.cover_center);
            assert!(entrance.cover_rect[2] > 11.0 * scale);
            assert!(entrance.cover_rect[3] < 11.0 * scale);
            assert!(entrance.cover_radius > hover_geom.cover_radius * 0.5);
            assert!(entrance.contains_cover(entrance.cover_center));
        }
        Ok(())
    }

    #[test]
    fn volume_handoff_fades_hover_info_and_morphs_from_hovered_bounds() -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let song = MediaSnapshot {
            is_playing: true,
            track: "Handoff Track".into(),
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        let _ = view.frame(1000.0);
        view.music.set_thumbnail_hovered(true, 1000.0);
        let hovered = view.frame(2500.0);
        assert!((hovered.compact_hover.info_alpha - 1.0).abs() < 1e-6);
        let _ = view.volume.drag((64.0, 128.0), false, 2500.0);
        let start = view.frame(2500.0);
        assert!((start.width - hovered.width).abs() < 1e-6);
        assert!((start.height - hovered.height).abs() < 1e-6);
        assert!((start.compact_hover.info_alpha - 1.0).abs() < 1e-6);
        let mid = view.frame(2600.0);
        assert!((mid.compact_hover.info_alpha - 0.25).abs() < 1e-6);
        assert!(view.frame(2700.0).compact_hover.info_alpha.abs() < 1e-6);
        assert!(view.volume.moving(2850.0));
        Ok(())
    }

    #[test]
    fn thumb_reveal_keeps_bars_solid_and_settled_hover_or_exit_wait_idles_timer()
    -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: false,
        })?;
        let mut song = MediaSnapshot {
            track: "Short".into(),
            has_thumbnail: false,
            is_playing: false,
            ..Default::default()
        };
        view.music.update(&song, 0.0);
        for step in 1..=110 {
            let t = f64::from(step) * 20.0;
            view.frame(t);
            view.music.bars.advance(t, false, Default::default());
        }
        view.music.trigger_thumbnail_reveal(2300.0, false);
        let reveal = view.frame(2350.0).music.unwrap();
        assert!((reveal.alpha - 1.0).abs() < 1e-6);
        assert!(reveal.cover_alpha > 0.0 && reveal.cover_alpha < 1.0);
        let base_r = view.frame(2800.0).radius;
        assert!(!view.music.animating());
        view.music.set_thumbnail_hovered(true, 2900.0);
        let _ = view.frame(3500.0);
        let short = view
            .music
            .hover_pose_with_marquee(3500.0, false, (40.0, 120.0));
        assert!(!short.marquee_fade);
        assert!(!view.music.animating());
        view.music.set_thumbnail_hovered(false, 3600.0);
        let _ = view.frame(3600.0);
        assert_eq!(view.music.hover_deadline(), Some(3740.0));
        assert!(!view.music.animating());
        view.music.finish_thumbnail_hover_leave(3740.0);
        let mid_leave = view.frame(3915.0);
        let exp_r = base_r + (24.0 - base_r) * (1.0 - exponential(0.5, 6.0));
        assert!((mid_leave.radius - exp_r).abs() < 1e-4);
        let _ = view.frame(4200.0);
        song.track.clear();
        view.music.update(&song, 4200.0);
        let _ = view.frame(4200.0);
        assert_eq!(view.music.exit_deadline(), Some(5700.0));
        assert!(!view.music.animating());
        Ok(())
    }

    #[test]
    fn volume_handoff_preserves_live_hover_cover_scale_and_delayed_bounce_replaces_hover()
    -> crate::Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        let mut song = MediaSnapshot {
            session_key: "s1".into(),
            source_app_id: "player".into(),
            track: "First".into(),
            has_thumbnail: true,
            is_playing: true,
            ..Default::default()
        };
        let cover_a = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 100, 200, 255]));
        let cover_b = image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 60, 20, 255]));
        view.playback.update(song.clone());
        view.playback.artwork.receive(0, Some(cover_a), 0.0);
        view.music.update(&song, 0.0);
        let base = view.frame(1000.0);
        view.music.set_thumbnail_hovered(true, 1000.0);
        let _ = view.frame(2000.0);
        let _ = view.volume.drag((64.0, 128.0), false, 2000.0);
        let handoff = view.frame(2000.0).music.unwrap();
        assert!((handoff.cover_scale - 1.5).abs() < 1e-6);
        view.volume.dismiss();
        let _ = view.frame(2200.0);
        view.set_compact_hover(true, 2300.0);
        let _ = view.frame(3000.0);
        song.track = "Second".into();
        song.has_thumbnail = false;
        view.music.update(&song, 3000.0);
        let waiting = view.frame(3050.0);
        assert_eq!(waiting.music.unwrap().axes, (1.0, 1.0));
        view.playback.artwork.receive(0, Some(cover_b), 3100.0);
        let _ = view.frame(3100.0);
        let peak = view.frame(3250.0);
        assert!((peak.music.unwrap().axes.0 - 1.20).abs() < 1e-3);
        assert!((peak.width - base.width * 1.20).abs() < 0.05);
        assert!(peak.compact_hover_dx.abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn volume_handoff_preserves_compact_title_position() -> crate::Result<()> {
        for (track, dims) in [
            ("Short", (40.0, 140.0)),
            ("Long Scrolling Title", (260.0, 120.0)),
        ] {
            let mut view = MainView::new(Layout {
                island: false,
                widget: true,
            })?;
            let song = MediaSnapshot {
                is_playing: true,
                track: track.into(),
                ..Default::default()
            };
            view.music.update(&song, 0.0);
            let _ = view.frame(1000.0);
            view.music.set_thumbnail_hovered(true, 1000.0);
            let _ = view.frame(2500.0);
            let before = view.music.hover_pose_with_marquee(2500.0, false, dims);
            assert!(before.marquee_x.abs() > 1.0);
            let _ = view.volume.drag((64.0, 128.0), false, 2500.0);
            let _ = view.frame(2500.0);
            let during = view.music.hover_pose_with_marquee(2580.0, false, dims);
            assert!((during.marquee_x - before.marquee_x).abs() < 1e-6);
            assert_eq!(during.marquee_fade, before.marquee_fade);
            let after = view.music.hover_pose_with_marquee(2750.0, false, dims);
            assert_eq!(after.marquee_x, 0.0);
        }
        Ok(())
    }

    #[test]
    fn compact_marquee_fade_is_directional() {
        assert_eq!(
            compact_marquee_fade(false, -10.0, (260.0, 120.0)),
            (0.0, 0.0)
        );
        let (l0, r0) = compact_marquee_fade(true, 0.0, (260.0, 120.0));
        assert_eq!(l0, 0.0);
        assert!(r0 > 0.0);
        let (lm, rm) = compact_marquee_fade(true, -20.0, (260.0, 120.0));
        assert!(lm > 0.0 && rm > 0.0);
        let overflow = 260.0 - 120.0 + 12.0;
        let (le, re) = compact_marquee_fade(true, -overflow, (260.0, 120.0));
        assert!(le > 0.0 && re == 0.0);
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    pub alpha: f64,
    pub cover_alpha: f64,
    pub cover_scale: f64,
    pub axes: (f64, f64),
    pub hide_cover: bool,
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            alpha: 0.0,
            cover_alpha: 0.0,
            cover_scale: 1.0,
            axes: (1.0, 1.0),
            hide_cover: false,
        }
    }
}

impl Pose {
    fn preview(alpha: f64) -> Self {
        Self {
            alpha,
            cover_alpha: alpha,
            cover_scale: 1.0,
            axes: (1.0, 1.0),
            hide_cover: false,
        }
    }

    pub(super) fn expanding(self, elapsed: f64, hide_cover: bool) -> Self {
        let fade = (1.0 - progress(elapsed, 200.0)).powi(2);
        Self {
            alpha: self.alpha * fade,
            cover_alpha: self.cover_alpha * fade,
            cover_scale: self.cover_scale,
            axes: (1.0, 1.0),
            hide_cover,
        }
    }

    pub fn transformed(self) -> bool {
        self.axes != (1.0, 1.0)
    }

    pub fn axes(self) -> (f64, f64) {
        self.axes
    }
}

const REVERT_MS: f64 = 1600.0;
const BOUNCE_MS: f64 = 500.0;
const PEEK_COALESCE_MS: f64 = 300.0;
const HOVER_LEAVE_DEBOUNCE_MS: f64 = 140.0;
const HOVER_ENTER_MS: f64 = 500.0;
const HOVER_LEAVE_MS: f64 = 350.0;
const TRACK_BOUNCE_PEAK_MS: f64 = 150.0;
const TRACK_BOUNCE_TOTAL_MS: f64 = 800.0;
const THUMB_REVEAL_SCALE_MS: f64 = 450.0;
const THUMB_REVEAL_ALPHA_MS: f64 = 250.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompactHoverPose {
    pub width_delta: f64,
    pub height_delta: f64,
    pub cover_scale: f64,
    cover_stretch: f64,
    pub cover_radius: f64,
    pub info_alpha: f64,
    pub marquee_x: f64,
    pub marquee_fade: bool,
}

impl Default for CompactHoverPose {
    fn default() -> Self {
        Self {
            width_delta: 0.0,
            height_delta: 0.0,
            cover_scale: 1.0,
            cover_stretch: 0.0,
            cover_radius: 6.0,
            info_alpha: 0.0,
            marquee_x: 0.0,
            marquee_fade: false,
        }
    }
}

impl CompactHoverPose {
    pub fn cover_axes(self) -> (f64, f64) {
        (
            self.cover_scale + self.cover_stretch,
            self.cover_scale - self.cover_stretch,
        )
    }

    pub fn active(self) -> bool {
        self.width_delta > 1e-4
            || self.height_delta > 1e-4
            || (self.cover_scale - 1.0).abs() > 1e-4
            || self.info_alpha > 0.001
    }
}

pub const HOVER_EXIT_MARGIN: f64 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompactGeometry {
    pub axes: (f64, f64),
    pub inset: f64,
    pub cover_center: (f64, f64),
    pub cover_radius: f64,
    pub cover_rect: [f64; 4],
}

impl CompactGeometry {
    pub fn contains_cover(self, (x, y): (f64, f64)) -> bool {
        let [rx, ry, rw, rh] = self.cover_rect;
        rw > 0.0 && rh > 0.0 && (rx..=rx + rw).contains(&x) && (ry..=ry + rh).contains(&y)
    }

    pub fn contains_exit_zone(
        self,
        frame: &Frame,
        (island, hovered): (bool, bool),
        (x, y): (f64, f64),
    ) -> bool {
        let [rx, ry, rw, rh] = self.cover_rect;
        if rw <= 0.0 || rh <= 0.0 {
            return false;
        }
        let (mut left, mut top, mut right, mut bottom) = (rx, ry, rx + rw, ry + rh);
        if hovered {
            if island {
                left = left.min(0.0);
                top = top.min(0.0);
                right = right.max(frame.width);
                bottom = bottom.max(frame.height);
            } else {
                let (sx, sy) = self.axes;
                let margin = (self.inset - 6.0).max(0.0) * sx;
                let row_top = title_top(false, compact_base_height(frame, sy)) * sy;
                left = left.min(margin);
                top = top.min((row_top - 2.0 * sy).max(0.0));
                right = right.max((frame.width - margin).max(margin));
                bottom = bottom.max(row_top + 24.0 * sy);
            }
        }
        let m = HOVER_EXIT_MARGIN;
        (left - m..=right + m).contains(&x) && (top - m..=bottom + m).contains(&y)
    }
}

pub fn compact_base_height(frame: &Frame, sy: f64) -> f64 {
    let unscaled = if sy.abs() > 1e-6 {
        frame.height / sy
    } else {
        frame.height
    };
    unscaled - frame.compact_hover.height_delta
}

pub fn compact_row_top(frame: &Frame, island: bool, sy: f64) -> f64 {
    if !island {
        return 4.0;
    }
    ((compact_base_height(frame, sy) - 22.0) * 0.5).max(0.0)
}

pub fn compact_row_center_y(frame: &Frame, island: bool, sy: f64) -> f64 {
    let row_top = compact_row_top(frame, island, sy);
    let shift = if island && frame.peek.is_some_and(|pose| pose.holding) {
        (22.0 - 13.12667 - 4.0) * 0.5
    } else {
        0.0
    };
    (row_top + 11.0 - shift) * sy
}

pub fn compact_geometry(frame: &Frame, island: bool) -> Option<CompactGeometry> {
    let pose = frame.music?;
    let axes @ (sx, sy) = frame.peek.map_or_else(|| pose.axes(), |peek| peek.axes);
    let inset = if island { 12.0 } else { 8.0 };
    let hover = frame.compact_hover;
    let row_top = compact_row_top(frame, island, sy);
    let (hover_x, hover_y) = hover.cover_axes();
    let cover_center = (
        (inset + 11.0 * hover_x) * sx,
        (row_top + 11.0 * hover_y) * sy,
    );
    let (scale_x, scale_y) = crate::motion::liquid_axes(pose.cover_scale);
    let (half_x, half_y) = (11.0 * hover_x * sx * scale_x, 11.0 * hover_y * sy * scale_y);
    let button = crate::motion::ButtonTransform::scaled(pose.cover_scale);
    Some(CompactGeometry {
        axes,
        inset,
        cover_center,
        cover_radius: button
            .radius(hover.cover_radius)
            .min(11.0 * pose.cover_scale)
            * hover_x.min(hover_y),
        cover_rect: [
            cover_center.0 - half_x,
            cover_center.1 - half_y,
            2.0 * half_x,
            2.0 * half_y,
        ],
    })
}

#[derive(Clone, Copy, Default)]
struct ThumbHover {
    flags: u8,
    started: Option<f64>,
    leave_at: Option<f64>,
    from_size: f64,
    from_scale: f64,
    from_info: f64,
    from_radius: f64,
    marquee_start: Option<f64>,
    marquee_frozen_elapsed: Option<f64>,
}

impl ThumbHover {
    const ACTIVE: u8 = 1;
    const REDUCED: u8 = 2;

    fn active(self) -> bool {
        self.flags & Self::ACTIVE != 0
    }

    fn reduced(self) -> bool {
        self.flags & Self::REDUCED != 0
    }

    fn set_reduced(&mut self, reduced: bool) {
        if reduced {
            self.flags |= Self::REDUCED;
            self.started = None;
            self.marquee_start = None;
            self.marquee_frozen_elapsed = None;
        } else {
            self.flags &= !Self::REDUCED;
        }
    }

    fn radius_progress(self, now: f64) -> f64 {
        let target = f64::from(self.active());
        if self.reduced() {
            return target;
        }
        let Some(started) = self.started else {
            return target;
        };
        let dur = if self.active() {
            HOVER_ENTER_MS
        } else {
            HOVER_LEAVE_MS
        };
        let eased = exponential(progress(now - started, dur), 6.0);
        self.from_radius + (target - self.from_radius) * eased
    }

    fn progress_values(self, now: f64, spring: &SoftSpring) -> (f64, f64, f64) {
        let target = f64::from(self.active());
        if self.reduced() {
            return (target, target, target);
        }
        let Some(started) = self.started else {
            return (target, target, target);
        };
        let dt = now - started;
        let (size_e, scale_e, info_e) = if self.active() {
            (
                exponential(progress(dt, HOVER_ENTER_MS), 6.0),
                spring.ease_out(progress(dt, HOVER_ENTER_MS)),
                1.0 - (1.0 - progress(dt, 200.0)).powi(2),
            )
        } else {
            (
                1.0 - (1.0 - progress(dt, HOVER_LEAVE_MS)).powi(2),
                exponential(progress(dt, HOVER_LEAVE_MS), 6.0),
                1.0 - (1.0 - progress(dt, 240.0)).powi(3),
            )
        };
        let lerp = |from, e| from + (target - from) * e;
        (
            lerp(self.from_size, size_e),
            lerp(self.from_scale, scale_e),
            lerp(self.from_info, info_e).clamp(0.0, 1.0),
        )
    }

    fn transition(&mut self, active: bool, now: f64, spring: &SoftSpring) {
        if self.active() == active {
            return;
        }
        (self.from_size, self.from_scale, self.from_info) = self.progress_values(now, spring);
        self.from_radius = self.radius_progress(now);
        self.started = (!self.reduced()).then_some(now);
        self.leave_at = None;
        if active {
            self.flags |= Self::ACTIVE;
            self.marquee_start = (!self.reduced()).then_some(now);
            self.marquee_frozen_elapsed = None;
        } else {
            self.flags &= !Self::ACTIVE;
            self.marquee_frozen_elapsed = self
                .marquee_start
                .take()
                .map(|start| (now - start).max(0.0));
        }
    }

    fn animating(self, now: f64, marquee_scrolling: bool) -> bool {
        if self.reduced() {
            return false;
        }
        let limit = if self.active() {
            HOVER_ENTER_MS
        } else {
            HOVER_LEAVE_MS
        };
        self.started.is_some_and(|s| now < s + limit) || (self.active() && marquee_scrolling)
    }
}

fn compact_marquee(elapsed: f64, text_width: f64, container_width: f64) -> (f64, bool) {
    if container_width <= 0.0 || text_width <= 0.0 {
        return (0.0, false);
    }
    if text_width <= container_width + 10.0 {
        return (((container_width - text_width) * 0.5).max(0.0), false);
    }
    let overflow = text_width - container_width + 12.0;
    (crate::media::marquee_offset(elapsed, overflow), true)
}

#[derive(Clone, Copy)]
struct TrackBounce {
    started: f64,
    rest_x: f64,
}

impl TrackBounce {
    fn axes(self, now: f64, spring: &SoftSpring) -> (f64, f64) {
        let age = (now - self.started).max(0.0);
        let factor = if age < TRACK_BOUNCE_PEAK_MS {
            1.0 - (1.0 - progress(age, TRACK_BOUNCE_PEAK_MS)).powi(2)
        } else {
            let tail = TRACK_BOUNCE_TOTAL_MS - TRACK_BOUNCE_PEAK_MS;
            1.0 - spring.ease_out(progress(age - TRACK_BOUNCE_PEAK_MS, tail))
        };
        (self.rest_x + 0.12 * factor, 1.0 - 0.08 * factor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeekPose {
    pub holding: bool,
    pub axes: (f64, f64),
    pub text_alpha: f64,
    pub text_x: f64,
    pub cover_alpha: f64,
}

#[derive(Clone, Copy, Default)]
struct Spring {
    value: f64,
    velocity: f64,
}

impl Spring {
    fn at(mut self, target: f64, elapsed: f64) -> Self {
        vnotch_core::audio::step_spring(
            &mut self.value,
            &mut self.velocity,
            target,
            elapsed / 1000.0,
        );
        self
    }
}

#[derive(Default)]
struct PlaybackFeedback {
    playing: bool,
    last: f64,
    until: f64,
    icon: Spring,
    check: Spring,
    play: Spring,
}

impl PlaybackFeedback {
    fn snap(&mut self, now: f64, copied_until: Option<f64>) {
        let copied = copied_until.is_some_and(|end| now < end);
        if now >= self.until {
            self.until = 0.0;
        }
        let spring = |active| Spring {
            value: f64::from(active),
            velocity: 0.0,
        };
        self.icon = spring(copied || now < self.until);
        self.check = spring(copied);
        self.play = spring(self.playing);
        self.last = now;
    }

    fn reset(&mut self, playing: bool) {
        *self = Self {
            playing,
            play: Spring {
                value: f64::from(playing),
                velocity: 0.0,
            },
            ..Self::default()
        };
    }

    fn advance(&mut self, now: f64, copied_until: Option<f64>) {
        if now <= self.last {
            return;
        }
        let elapsed = now - self.last;
        let dt = elapsed.min(50.0);
        if let Some(end) = copied_until {
            let held = (end - self.last).clamp(0.0, elapsed);
            if held > 0.0 {
                self.icon = self.icon.at(1.0, held);
                self.check = self.check.at(1.0, held);
            }
            if elapsed > held {
                self.icon = self.icon.at(0.0, elapsed - held);
            }
        } else if self.until > 0.0 {
            self.icon = self.icon.at(f64::from(now < self.until), dt);
            self.check = self.check.at(0.0, dt);
            if now >= self.until && self.icon.value == 0.0 {
                self.until = 0.0;
            }
        }
        self.last = now;
        self.play = self.play.at(f64::from(self.playing), dt);
    }
}

struct Peek {
    started: f64,
    copied: bool,
    settled: bool,
}

impl Peek {
    fn pose(&self, age: f64, spring: &SoftSpring, hovered: bool) -> PeekPose {
        let bounce = if age < 100.0 {
            1.0 - (1.0 - progress(age, 100.0)).powi(2)
        } else {
            1.0 - spring.ease_out(progress(age - 100.0, 400.0))
        };
        let rest = if hovered { 1.08 } else { 1.0 };
        let holding = self.copied && age < REVERT_MS;
        PeekPose {
            holding,
            axes: (rest + 0.06 * bounce, 1.0 - 0.05 * bounce),
            text_alpha: if holding {
                1.0 - (1.0 - progress(age, 250.0)).powi(2)
            } else {
                0.0
            },
            text_x: -8.0 * (1.0 - exponential(progress(age, 350.0), 6.0)),
            cover_alpha: if self.copied {
                1.0 - (1.0 - progress(age - REVERT_MS, 200.0)).powi(2)
            } else {
                1.0
            },
        }
    }
}

fn compact_marquee_fade(
    active: bool,
    marquee_x: f64,
    (text_width, width): (f64, f64),
) -> (f64, f64) {
    if !active {
        return (0.0, 0.0);
    }
    let overflow = (text_width - width + 12.0).max(0.0);
    let edge = 0.02 * width;
    let scrolled = (-marquee_x).max(0.0);
    let remaining = (overflow + marquee_x).max(0.0);
    (scrolled.clamp(0.0, edge), remaining.clamp(0.0, edge))
}

fn title_top(island: bool, collapsed_height: f64) -> f64 {
    let (top, gap) = if island {
        (((collapsed_height - 22.0) * 0.5).max(0.0), 8.0)
    } else {
        (4.0, 14.0)
    };
    top + 22.0 + gap + 2.0
}

fn clip_title_row(
    target: &mut crate::canvas::Target<'_>,
    (inset, top, width, height): (f64, f64, f64, f64),
) {
    let scale = target.scale;
    let (x, y) = target.origin;
    let bound = crate::canvas::pixel_bound;
    target.clip.left = target.clip.left.max(bound(((x + inset) * scale).ceil()));
    target.clip.right = target
        .clip
        .right
        .min(bound(((x + inset + width) * scale).floor()));
    target.clip.top = target.clip.top.max(bound(((y + top) * scale).ceil()));
    target.clip.bottom = target
        .clip
        .bottom
        .min(bound(((y + top + height) * scale).floor()));
}

fn compact_title_visible(frame: &Frame, (running, completing): (bool, bool)) -> bool {
    !running
        && !completing
        && frame.peek.is_none_or(|peek| !peek.holding)
        && frame.compact_hover.info_alpha > 0.001
}

impl MainView {
    pub fn apply_thumbnail_hover(&mut self, frame: &mut Frame, now: f64) {
        frame.compact_hover = CompactHoverPose::default();
        let Some(pose) = frame.music else {
            return;
        };
        if self.running() || self.completing() || frame.peek.is_some_and(|peek| peek.holding) {
            return;
        }
        self.music.apply_hover(frame, pose, (now, self.island));
    }

    pub fn paint_compact_title(
        &self,
        frame: &Frame,
        canvas: crate::canvas::Canvas<'_>,
        ink: crate::canvas::Color,
    ) -> crate::Result<()> {
        let Some(pose) = frame
            .music
            .filter(|_| compact_title_visible(frame, (self.running(), self.completing())))
        else {
            return Ok(());
        };
        self.music.paint_title(
            (frame, pose),
            (self.island, &self.playback.snapshot.track),
            (canvas, ink),
        )
    }

    pub fn clipboard_peek(&mut self, now: f64) -> bool {
        if !self.accepts_device(vnotch_core::platform::CompactPillSlot::Clipboard, now) {
            return false;
        }
        self.music.begin_peek(now)
    }
}

pub struct Music {
    transport: PlaybackFeedback,
    pub(super) spring: SoftSpring,
    peek: Option<Peek>,
    started: Option<f64>,
    exit: Option<f64>,
    thumb_hover: ThumbHover,
    volume_info_fade: Option<(f64, f64)>,
    bounce: Option<TrackBounce>,
    bounce_needed: bool,
    marquee_scrolling: std::cell::Cell<bool>,
    thumb_reveal: Option<f64>,
    last_now: f64,
    pub bars: crate::visualizer::Bars,
}

impl Music {
    fn apply_hover(&mut self, frame: &mut Frame, pose: Pose, (now, island): (f64, bool)) {
        if frame.volume.is_some() {
            frame.compact_hover.info_alpha = self.volume_info_alpha(now);
            return;
        }
        let hover = self.hover_pose_with_marquee(now, island, (0.0, 0.0));
        frame.compact_hover = hover;
        let (sx, sy) = frame.peek.map_or_else(|| pose.axes(), |peek| peek.axes);
        frame.width += hover.width_delta * sx;
        frame.height += hover.height_delta * sy;
        let radius_p = self.hover_radius_progress(now);
        if island {
            frame.radius += 11.0 * sy * radius_p;
        } else {
            frame.radius += (24.0 - frame.radius) * radius_p;
        }
    }

    fn paint_title(
        &self,
        (frame, pose): (&Frame, Pose),
        (island, track): (bool, &str),
        (canvas, ink): (crate::canvas::Canvas<'_>, crate::canvas::Color),
    ) -> crate::Result<()> {
        let crate::canvas::Canvas { mut target, font } = canvas;
        let inset = if island { 12.0 } else { 8.0 };
        let width = frame.width - inset * 2.0;
        if width <= 0.0 {
            return Ok(());
        }
        let label = font.label(track, 10.5)?;
        let text_width = label.advance / target.scale;
        let hover = self.hover_pose_with_marquee(frame.now, island, (text_width, width));
        let (_, sy) = frame.peek.map_or_else(|| pose.axes(), |peek| peek.axes);
        let top = title_top(island, compact_base_height(frame, sy)) * sy;
        clip_title_row(&mut target, (inset, top, width, 24.0 * sy));
        let base_alpha = if frame.volume.is_some() {
            1.0
        } else {
            pose.alpha
        };
        target.opacity *= frame.compact_hover.info_alpha * base_alpha;
        let fade = compact_marquee_fade(hover.marquee_fade, hover.marquee_x, (text_width, width));
        let cx = inset + hover.marquee_x + text_width * 0.5;
        target.draw_label_faded(label, ((cx, top + 8.0 * sy), fade), ink)
    }

    fn begin_peek(&mut self, now: f64) -> bool {
        if self
            .peek
            .as_ref()
            .is_some_and(|peek| now >= peek.started && now - peek.started < PEEK_COALESCE_MS)
        {
            return false;
        }
        self.transport.advance(now, self.copied_until());
        self.transport.until = 0.0;
        self.cancel_thumbnail_hover(now);
        self.peek = Some(Peek {
            started: now,
            copied: self.active(),
            settled: false,
        });
        true
    }

    pub(super) fn apply_compact(
        &mut self,
        frame: &mut Frame,
        now: f64,
        (preview, hovered): (bool, bool),
    ) {
        self.apply(frame, now, true);
        if preview && frame.music.is_none() {
            frame.music = Some(Pose::preview(frame.idle_alpha));
            frame.idle_alpha = 0.0;
        }
        self.apply_peek(frame, now, hovered);
    }

    pub(super) fn apply_collapse(
        &mut self,
        frame: &mut Frame,
        (now, elapsed): (f64, f64),
        (preview, hide_cover): (bool, bool),
    ) {
        let collapse_alpha = 1.0 - (1.0 - progress(elapsed - 180.0, 220.0)).powi(3);
        frame.idle_alpha = collapse_alpha;
        self.apply(frame, now, true);
        if preview && frame.music.is_none() {
            frame.music = Some(Pose::preview(collapse_alpha));
        }
        frame.idle_alpha = 0.0;
        if let Some(pose) = &mut frame.music {
            pose.hide_cover = hide_cover;
        }
    }

    pub fn new() -> Result<Self, vnotch_core::VnCoreError> {
        Ok(Self {
            spring: SoftSpring::new()?,
            transport: PlaybackFeedback::default(),
            peek: None,
            started: None,
            exit: None,
            thumb_hover: ThumbHover::default(),
            volume_info_fade: None,
            bounce: None,
            bounce_needed: false,
            marquee_scrolling: std::cell::Cell::new(false),
            thumb_reveal: None,
            last_now: 0.0,
            bars: crate::visualizer::Bars::default(),
        })
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.thumb_hover.set_reduced(reduced);
        self.bars.set_reduced(reduced);
        if reduced {
            self.volume_info_fade = None;
            self.bounce = None;
            self.bounce_needed = false;
            self.marquee_scrolling.set(false);
            self.thumb_reveal = None;
        } else if self.thumb_hover.active() {
            self.marquee_scrolling.set(true);
        }
    }

    pub fn set_thumbnail_hovered(&mut self, hovered: bool, now: f64) -> bool {
        self.last_now = now;
        let before = (self.thumb_hover.active(), self.thumb_hover.leave_at);
        if hovered {
            self.volume_info_fade = None;
            self.thumb_hover.leave_at = None;
            self.thumb_hover.transition(true, now, &self.spring);
        } else if self.thumb_hover.active() && self.thumb_hover.leave_at.is_none() {
            self.thumb_hover.leave_at = Some(now + HOVER_LEAVE_DEBOUNCE_MS);
        }
        before != (self.thumb_hover.active(), self.thumb_hover.leave_at)
    }

    pub fn cancel_thumbnail_hover(&mut self, now: f64) {
        self.volume_info_fade = None;
        self.marquee_scrolling.set(false);
        self.thumb_hover.leave_at = None;
        self.thumb_hover.transition(false, now, &self.spring);
    }

    pub fn snap_thumbnail_hover_off(&mut self) {
        self.volume_info_fade = None;
        self.marquee_scrolling.set(false);
        self.thumb_hover = ThumbHover {
            flags: self.thumb_hover.flags & ThumbHover::REDUCED,
            ..ThumbHover::default()
        };
    }

    pub fn handoff_hover_to_volume(
        &mut self,
        now: f64,
        island: bool,
        frame: &Frame,
    ) -> Option<(f64, f64, f64, f64)> {
        self.advance_thumbnail_hover(now);
        let pose = frame.music?;
        let hover = self.hover_pose_with_marquee(now, island, (0.0, 0.0));
        if !hover.active() {
            self.cancel_thumbnail_hover(now);
            return None;
        }
        let (sx, sy) = frame.peek.map_or_else(|| pose.axes(), |peek| peek.axes);
        let width = frame.width + hover.width_delta * sx;
        let height = frame.height + hover.height_delta * sy;
        let radius_p = self.thumb_hover.radius_progress(now);
        let radius = if island {
            frame.radius + 11.0 * sy * radius_p
        } else {
            frame.radius + (24.0 - frame.radius) * radius_p
        };
        let frozen = self
            .thumb_hover
            .marquee_start
            .map(|start| (now - start).max(0.0))
            .or(self.thumb_hover.marquee_frozen_elapsed);
        self.thumb_hover = ThumbHover {
            flags: self.thumb_hover.flags & ThumbHover::REDUCED,
            marquee_frozen_elapsed: frozen,
            ..ThumbHover::default()
        };
        self.marquee_scrolling.set(false);
        self.volume_info_fade = (!self.thumb_hover.reduced() && hover.info_alpha > 0.001)
            .then_some((now, hover.info_alpha));
        Some((width, height, radius, hover.cover_scale))
    }

    fn volume_info_alpha_at(&self, now: f64) -> f64 {
        let Some((started, from)) = self.volume_info_fade else {
            return 0.0;
        };
        let dt = now - started;
        if self.thumb_hover.reduced() || dt >= 200.0 {
            return 0.0;
        }
        let t = progress(dt, 200.0);
        from * (1.0 - t).powi(2)
    }

    pub fn volume_info_alpha(&mut self, now: f64) -> f64 {
        let alpha = self.volume_info_alpha_at(now);
        if alpha <= 0.0 {
            self.volume_info_fade = None;
        }
        alpha
    }

    pub fn advance_thumbnail_hover(&mut self, now: f64) {
        self.last_now = now;
        if !self.thumb_hover.reduced()
            && self.thumb_hover.active()
            && self.thumb_hover.marquee_start.is_none()
        {
            self.thumb_hover.marquee_start = Some(now);
        }
    }

    pub fn hover_radius_progress(&self, now: f64) -> f64 {
        self.thumb_hover.radius_progress(now)
    }

    pub fn thumb_hover_animating(&self, now: f64) -> bool {
        self.thumb_hover
            .animating(now, self.marquee_scrolling.get())
    }

    pub fn thumbnail_hovered(&self) -> bool {
        self.thumb_hover.active()
    }

    pub fn defer_thumbnail_hover_leave(&mut self, now: f64) {
        self.last_now = now;
        if self.thumb_hover.active() {
            self.thumb_hover.leave_at = Some(now + HOVER_LEAVE_DEBOUNCE_MS);
        }
    }

    pub fn finish_thumbnail_hover_leave(&mut self, at: f64) {
        self.last_now = at;
        self.marquee_scrolling.set(false);
        self.thumb_hover.leave_at = None;
        self.thumb_hover.transition(false, at, &self.spring);
    }

    pub fn hover_deadline(&self) -> Option<f64> {
        self.thumb_hover.leave_at
    }

    pub fn exit_deadline(&self) -> Option<f64> {
        self.exit.filter(|&due| self.last_now < due)
    }

    #[cfg(test)]
    pub fn hover_pose(&self, now: f64, island: bool) -> CompactHoverPose {
        self.hover_pose_with_marquee(now, island, (0.0, 0.0))
    }

    fn hover_marquee(
        &self,
        now: f64,
        info_alpha: f64,
        (text_width, container_width): (f64, f64),
    ) -> (f64, bool) {
        if self.thumb_hover.reduced() {
            (((container_width - text_width) * 0.5).max(0.0), false)
        } else if self.thumb_hover.active() {
            let elapsed = self
                .thumb_hover
                .marquee_start
                .map_or(0.0, |start| now - start);
            let res = compact_marquee(elapsed, text_width, container_width);
            if container_width > 0.0 {
                self.marquee_scrolling.set(res.1);
            }
            res
        } else if info_alpha > 0.001
            && let Some(frozen) = self.thumb_hover.marquee_frozen_elapsed
        {
            compact_marquee(frozen, text_width, container_width)
        } else {
            (0.0, false)
        }
    }

    pub fn hover_pose_with_marquee(
        &self,
        now: f64,
        island: bool,
        dims: (f64, f64),
    ) -> CompactHoverPose {
        let (size_p, scale_p, info_alpha) = self.thumb_hover.progress_values(now, &self.spring);
        let (dw, dh, target_scale, target_radius) = if island {
            (24.0, 22.0, 1.28, 8.0)
        } else {
            (32.0, 36.0, 1.5, 6.0)
        };
        let marquee_alpha = info_alpha.max(self.volume_info_alpha_at(now));
        let (marquee_x, marquee_fade) = self.hover_marquee(now, marquee_alpha, dims);
        let (front, back) = crate::motion::liquid_progress(size_p);
        let overshoot = size_p - size_p.clamp(0.0, 1.0);
        let (cover_front, cover_back) = crate::motion::liquid_progress(scale_p);
        let (_, _, radius) = crate::motion::liquid_bounds(
            (22.0, 22.0, 6.0),
            (22.0 * target_scale, 22.0 * target_scale, target_radius),
            scale_p,
        );
        CompactHoverPose {
            width_delta: dw * (front + overshoot),
            height_delta: dh * (back + overshoot),
            cover_scale: 1.0 + (target_scale - 1.0) * scale_p,
            cover_stretch: (target_scale - 1.0) * (cover_front - cover_back) * 0.5,
            cover_radius: radius,
            info_alpha,
            marquee_x,
            marquee_fade,
        }
    }

    #[cfg(test)]
    pub fn trigger_track_change_bounce(&mut self, now: f64, reduced: bool) {
        self.trigger_track_change_bounce_with_rest(now, reduced, 1.0);
    }

    pub fn trigger_track_change_bounce_with_rest(&mut self, now: f64, reduced: bool, rest_x: f64) {
        self.last_now = now;
        self.bounce_needed = false;
        if reduced || !self.active() {
            self.bounce = None;
            return;
        }
        self.bounce = Some(TrackBounce {
            started: now,
            rest_x,
        });
    }

    pub fn take_bounce_needed(&mut self) -> bool {
        std::mem::take(&mut self.bounce_needed)
    }

    pub fn bouncing(&self, now: f64) -> bool {
        self.bounce
            .is_some_and(|b| now < b.started + TRACK_BOUNCE_TOTAL_MS)
    }

    pub fn trigger_thumbnail_reveal(&mut self, now: f64, reduced: bool) {
        self.trigger_thumbnail_reveal_delayed(now, 0.0, reduced);
    }

    pub fn trigger_thumbnail_reveal_delayed(&mut self, now: f64, delay_ms: f64, reduced: bool) {
        self.last_now = now;
        self.thumb_reveal = (!reduced).then_some(now + delay_ms);
    }

    pub fn active(&self) -> bool {
        self.started.is_some()
    }

    pub fn animating(&self) -> bool {
        if self.peek.is_some() {
            return self.peek_deadline().is_none();
        }
        let extra = self
            .thumb_hover
            .animating(self.last_now, self.marquee_scrolling.get())
            || self
                .volume_info_fade
                .is_some_and(|(s, _)| self.last_now < s + 200.0)
            || self
                .bounce
                .is_some_and(|b| self.last_now < b.started + TRACK_BOUNCE_TOTAL_MS)
            || self
                .thumb_reveal
                .is_some_and(|s| self.last_now < s + THUMB_REVEAL_SCALE_MS);
        self.started.is_some_and(|start| {
            self.exit.is_some_and(|due| self.last_now >= due)
                || self.transport.playing
                || self.transport.until > 0.0
                || self.transport.last < start + 200.0
                || !self.bars.settled
                || extra
        })
    }

    fn copied_until(&self) -> Option<f64> {
        self.peek
            .as_ref()
            .filter(|peek| peek.copied && self.transport.until <= 0.0)
            .map(|peek| peek.started + REVERT_MS)
    }

    pub fn peek_deadline(&self) -> Option<f64> {
        let peek = self.peek.as_ref()?;
        (peek.settled && self.exit.is_none()).then_some(peek.started + REVERT_MS)
    }

    pub fn cancel_peek(&mut self) {
        if self.peek.take().is_some_and(|peek| peek.copied) {
            self.transport.reset(self.transport.playing);
        }
    }

    pub fn apply_peek(&mut self, frame: &mut Frame, now: f64, hovered: bool) {
        frame.peek = None;
        let Some(peek) = &mut self.peek else { return };
        let age = (now - peek.started).max(0.0);
        let reduced = self.thumb_hover.reduced();
        let end = if reduced {
            if peek.copied { REVERT_MS } else { 0.0 }
        } else if peek.copied {
            REVERT_MS + BOUNCE_MS
        } else {
            BOUNCE_MS
        };
        if age >= end || (peek.copied && frame.music.is_none()) {
            self.peek = None;
            return;
        }
        let mut pose = peek.pose(age, &self.spring, hovered);
        if reduced {
            pose.axes = (1.0, 1.0);
            pose.text_alpha = 1.0;
            pose.text_x = 0.0;
        }
        peek.settled = pose.holding
            && (reduced || age >= BOUNCE_MS)
            && (self.transport.play.value - f64::from(self.transport.playing)).abs() < 1e-6;
        if let Some(music) = frame.music {
            pose.text_alpha *= music.alpha;
        }
        frame.width *= pose.axes.0;
        frame.height *= pose.axes.1;
        frame.peek = Some(pose);
    }

    pub fn feedback(&self) -> crate::visualizer::Feedback {
        crate::visualizer::Feedback {
            icon: self.transport.icon.value,
            play: self.transport.play.value,
            check: self.transport.check.value,
        }
    }

    fn sync_transport_on_update(&mut self, snapshot: &MediaSnapshot, now: f64, changed: bool) {
        let copied_until = self.copied_until();
        let holding = copied_until.is_some_and(|end| now < end);
        if !self.active() || (changed && !holding) {
            self.transport.reset(snapshot.is_playing);
        } else if self.transport.playing != snapshot.is_playing {
            self.transport.advance(now, copied_until);
            self.transport.playing = snapshot.is_playing;
            if !holding {
                self.transport.until = now + 1500.0;
            }
        }
    }

    pub fn update(&mut self, snapshot: &MediaSnapshot, now: f64) {
        let changed = self.bars.track(snapshot);
        if changed && self.thumb_hover.active() {
            self.thumb_hover.marquee_start = (!self.thumb_hover.reduced()).then_some(now);
            self.marquee_scrolling.set(false);
        }
        self.sync_transport_on_update(snapshot, now, changed);
        let was_active = self.active();
        if !snapshot.track.is_empty() {
            if self.exit.take().is_some_and(|exit| now >= exit) {
                self.started = None;
            }
            let first = self.started.is_none();
            self.started.get_or_insert(now);
            if first && snapshot.has_thumbnail && !self.thumb_hover.reduced() {
                self.thumb_reveal = Some(now);
                self.bounce_needed = false;
            } else if was_active && changed {
                self.bounce_needed = true;
            }
        } else if self.active() {
            self.exit.get_or_insert(now + 1500.0);
        }
    }

    fn reset_hidden(&mut self, now: f64) {
        self.cancel_peek();
        self.cancel_thumbnail_hover(now);
        self.bounce = None;
        self.bounce_needed = false;
        self.transport.reset(self.transport.playing);
    }

    pub fn apply(&mut self, frame: &mut Frame, now: f64, visible: bool) {
        self.last_now = now;
        self.advance_thumbnail_hover(now);
        let reduced = self.thumb_hover.reduced();
        if visible && reduced {
            self.transport.snap(now, self.copied_until());
        } else if visible {
            self.transport.advance(now, self.copied_until());
        } else {
            self.reset_hidden(now);
        }
        let Some(started) = self.started else { return };
        let age = now - started;
        let exit = self.exit.map_or(-1.0, |time| now - time);
        if exit >= 460.0 || (reduced && exit >= 0.0) {
            self.started = None;
            self.exit = None;
            self.bounce = None;
            self.bounce_needed = false;
            self.thumb_reveal = None;
            return;
        }
        if !visible {
            return;
        }
        if exit < 0.0 {
            self.apply_active(frame, now, if reduced { age.max(200.0) } else { age });
            return;
        }
        self.squeeze(frame, exit);
    }

    fn reveal_pose(&mut self, now: f64, age: f64, opacity: f64) -> (f64, f64, f64) {
        if let Some(reveal) = self.thumb_reveal {
            let dt = now - reveal;
            if dt <= 0.0 {
                (opacity, 0.0, 0.0)
            } else if dt >= THUMB_REVEAL_SCALE_MS {
                self.thumb_reveal = None;
                (opacity, opacity, 1.0)
            } else {
                let fade = 1.0 - (1.0 - progress(dt, THUMB_REVEAL_ALPHA_MS)).powi(2);
                let scale = self.spring.ease_out(progress(dt, THUMB_REVEAL_SCALE_MS));
                (opacity, opacity * fade, scale)
            }
        } else {
            let alpha = opacity * progress(age, 200.0);
            (alpha, alpha, 1.0)
        }
    }

    fn apply_active(&mut self, frame: &mut Frame, now: f64, age: f64) {
        let opacity = frame.idle_alpha;
        frame.idle_alpha *= 1.0 - progress(age, 100.0);
        let (alpha, cover_alpha, cover_scale) = self.reveal_pose(now, age, opacity);
        let axes = if let Some(bounce) = self.bounce {
            if now >= bounce.started + TRACK_BOUNCE_TOTAL_MS {
                self.bounce = None;
                (1.0, 1.0)
            } else {
                bounce.axes(now, &self.spring)
            }
        } else {
            (1.0, 1.0)
        };
        let pose = Pose {
            alpha,
            cover_alpha,
            cover_scale,
            axes,
            hide_cover: false,
        };
        frame.music = Some(pose);
        if pose.transformed() {
            frame.width *= axes.0;
            frame.height *= axes.1;
        }
    }

    fn squeeze(&self, frame: &mut Frame, exit: f64) {
        let squeeze = if exit < 130.0 {
            1.0 - (1.0 - progress(exit, 130.0)).powi(2)
        } else {
            1.0 - self.spring.ease_out(progress(exit - 130.0, 270.0))
        };
        let back = progress(exit, 260.0);
        let alpha = frame.idle_alpha * (1.0 - progress(exit, 200.0).powi(2));
        let pose = Pose {
            alpha,
            cover_alpha: alpha,
            cover_scale: 1.0 - back.powi(3) + 0.3 * back * (back * std::f64::consts::PI).sin(),
            axes: (1.0 - 0.03 * squeeze, 1.0 + 0.02 * squeeze),
            hide_cover: false,
        };
        frame.music = Some(pose);
        frame.idle_alpha *= progress(exit - 260.0, 200.0);
        let (sx, sy) = pose.axes();
        frame.width *= sx;
        frame.height *= sy;
    }
}
