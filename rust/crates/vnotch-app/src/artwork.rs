//! System media artwork. Keep only the newest request and two images during a switch.

use image::{RgbaImage, imageops};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use vnotch_core::imaging::artwork::{detect_any_frame, is_likely_browser_icon_bgra};
use vnotch_core::imaging::{palette, pipeline, smartcrop};
use vnotch_core::media::artwork::{
    ArtworkBoundsInput, compute_square_crop_metrics, detect_content_bounds_checked,
    detect_spotify_smtc_cover_bounds,
};
use vnotch_core::media::platform::MediaPlatform;
use vnotch_core::settings::NotchSettings;
use vnotch_rust::events::{EventQueue, WM_VNOTCH_WAKE};
use vnotch_rust::ml::ort_dml::{SmartCropEngine, SmartCropEngineConfig};
use vnotch_rust::sys::download::{DownloadConfig, DownloadRequest};
use vnotch_rust::sys::m10::{MediaEngineHost, MediaSnapshot};
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

use super::Result;
use super::motion::progress;

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn song(name: &str) -> MediaSnapshot {
        MediaSnapshot {
            session_key: "session".into(),
            source_app_id: "player".into(),
            track: name.into(),
            has_thumbnail: true,
            ..Default::default()
        }
    }

    #[test]
    fn youtube_music_uses_embedded_art_and_passes_video_id_to_online_fallback() -> Result<()> {
        let mut art = Artwork::default();
        let track = MediaSnapshot {
            media_source: "YouTube Music".into(),
            youtube_video_id: "abcdefghijk".into(),
            ..song("Song")
        };
        let mut settings = NotchSettings {
            enable_local_only_mode: true,
            enable_online_artwork_lookup: true,
            ..Default::default()
        };
        art.configure(&settings, true, &track);
        let local = art.changed(&MediaSnapshot::default(), &track).unwrap();
        assert!(local.local && local.fallback.is_none());
        let image = RgbaImage::new(128, 128);
        assert_eq!(crop_bounds(&image, &local)?, None);
        settings.enable_local_only_mode = false;
        let missing = MediaSnapshot {
            has_thumbnail: false,
            ..track
        };
        let remote = art.configure(&settings, true, &missing).unwrap();
        assert!(!remote.local);
        let request: serde_json::Value =
            serde_json::from_slice(remote.fallback.as_deref().unwrap())?;
        assert_eq!(request["youtubeVideoId"], "abcdefghijk");
        assert_eq!(request["mediaSource"], "YouTube Music");
        Ok(())
    }

    #[test]
    fn same_title_from_another_session_rejects_the_old_thumbnail() {
        let mut art = Artwork::default();
        let first = song("Same");
        let second = MediaSnapshot {
            session_key: "other".into(),
            ..first.clone()
        };
        let old = art.changed(&MediaSnapshot::default(), &first).unwrap();
        let new = art.changed(&first, &second).unwrap();
        assert_ne!(old.generation, new.generation);
        assert!(new.properties.is_none());
    }

    #[test]
    fn missing_thumbnail_respects_permission_and_revocation() {
        let mut cover = Artwork::default();
        let mut track = song("track");
        track.has_thumbnail = false;
        let mut data = NotchSettings {
            enable_online_artwork_lookup: true,
            enable_local_only_mode: false,
            ..Default::default()
        };
        assert!(cover.configure(&data, false, &track).is_none());
        assert!(cover.changed(&MediaSnapshot::default(), &track).is_none());
        let request = cover.configure(&data, true, &track).unwrap();
        assert!(!request.local && request.fallback.is_some());
        assert!(cover.changed(&track, &track).is_none());
        data.enable_local_only_mode = true;
        assert!(cover.configure(&data, false, &track).is_none());
        cover.receive(request.generation, Some(RgbaImage::new(2, 2)), 1.0);
        assert!(cover.current.is_none());
    }

    #[test]
    fn same_track_keeps_cover_through_missing_thumbnail_and_failed_refresh() {
        let mut art = Artwork::default();
        let mut song = song("Nhạc");
        song.artist = "Browser".into();
        let initial = art.changed(&MediaSnapshot::default(), &song).unwrap();
        let image = RgbaImage::new(4, 4);
        art.receive(initial.generation, Some(image.clone()), 0.);
        let revision = art.revision;
        let mut missing = song.clone();
        missing.artist = "Artist".into();
        missing.has_thumbnail = false;
        assert!(art.changed(&song, &missing).is_none());
        assert_eq!(art.current.as_ref(), Some(&image));
        let refresh = art.changed(&missing, &song).unwrap();
        art.accept((refresh.generation, None, None), 10.);
        assert_eq!(art.current, Some(image));
        assert_eq!(art.revision, revision);
        missing.is_metadata_pending = true;
        missing.has_thumbnail = true;
        assert!(art.changed(&song, &missing).is_none());
        assert!(art.current.is_none());
        art.receive(refresh.generation, Some(RgbaImage::new(2, 2)), 20.);
        assert!(art.current.is_none());
    }

    #[test]
    fn pending_metadata_keeps_outgoing_cover_until_latest_request_arrives() {
        let mut art = Artwork::default();
        let first = song("First");
        let request = art.changed(&MediaSnapshot::default(), &first).unwrap();
        let image = RgbaImage::new(4, 4);
        art.receive(request.generation, Some(image.clone()), 0.0);
        let mut pending = song("");
        pending.is_metadata_pending = true;
        pending.has_thumbnail = false;
        assert!(art.changed_at(&first, &pending, (100.0, false)).is_none());
        let next = art
            .changed_at(&pending, &song("Next"), (150.0, false))
            .unwrap();
        art.receive(request.generation, None, 160.0);
        assert_eq!(art.current, Some(image));
        let replacement = RgbaImage::new(6, 6);
        art.receive(next.generation, Some(replacement.clone()), 180.0);
        assert_eq!(art.current, Some(replacement));
    }

    #[test]
    fn failed_new_track_refresh_never_adopts_the_outgoing_cover() {
        let mut art = Artwork::default();
        let first = song("first");
        let second = song("second");
        let initial = art.changed(&MediaSnapshot::default(), &first).unwrap();
        art.receive(initial.generation, Some(RgbaImage::new(2, 2)), 0.);
        art.changed(&first, &second);
        let mut retry = second.clone();
        retry.media_props_seq += 1;
        let refresh = art.changed(&second, &retry).unwrap();
        art.accept((refresh.generation, None, None), 10.);
        assert!(art.current.is_none());
    }

    #[test]
    fn changes_ignore_timeline_updates_and_discard_out_of_order_images() {
        let mut cover = Artwork::default();
        let mut first = song("first");
        let second = song("second");
        let request = cover.changed(&MediaSnapshot::default(), &first).unwrap();
        let previous = first.clone();
        first.position_ticks = 1200;
        assert!(cover.changed(&previous, &first).is_none());
        let newer = cover.changed(&first, &second).unwrap();
        let pixels = RgbaImage::from_pixel(4, 4, Rgba([25, 40, 180, 255]));
        cover.receive(request.generation, Some(pixels.clone()), 0.0);
        assert!(cover.current.is_none());
        cover.receive(newer.generation, Some(pixels.clone()), 10.0);
        assert_eq!(cover.current, Some(pixels));
        let prior_revision = cover.revision;
        cover.changed(&second, &MediaSnapshot::default());
        assert_ne!(cover.revision, prior_revision);
        assert!(cover.current.is_none());
        assert!(!cover.animating());
    }

    #[test]
    fn reused_cover_ends_pending_blur_and_reduced_motion_finishes_a_switch() {
        let mut art = Artwork::default();
        let cover = RgbaImage::new(4, 4);
        art.receive(0, Some(cover.clone()), -1000.0);
        art.advance(0.0);
        art.start_pending_out_blur(100.0, false);
        art.receive(0, Some(cover), 200.0);
        assert_eq!(art.out_blur_radius(200.0, false), 0.0);
        assert!(!art.animating());
        art.receive(0, Some(RgbaImage::new(3, 3)), 250.0);
        assert!(art.animating());
        art.sync_lyrics(
            &NotchSettings::default(),
            crate::lyrics::Presentation {
                expanded: false,
                reduced: true,
            },
            270.0,
        );
        assert!(!art.animating());
        assert!(art.previous.is_none() && art.current.is_some());
        assert_eq!(art.elapsed(270.0), 820.0);
    }

    #[test]
    fn switching_covers_overlaps_for_340ms_and_releases_the_old_image() {
        let mut cover = Artwork::default();
        let first = RgbaImage::from_pixel(8, 8, Rgba([255, 0, 0, 255]));
        let second = RgbaImage::from_pixel(8, 8, Rgba([0, 255, 0, 255]));
        cover.receive(0, Some(first), 100.0);
        assert!(cover.animating());
        cover.receive(0, Some(second.clone()), 200.0);
        let (outgoing, incoming) = transition(220.0);
        assert_eq!(incoming, (0.0, 1.05));
        assert!(outgoing.0 > 0.9);
        assert_eq!(transition(560.0).0.0, 0.0);
        assert_eq!(transition(820.0).1, (1.0, 1.0));
        assert_eq!(cover.advance(810.0), 610.0);
        cover.advance(1020.0);
        assert!(!cover.animating());
        assert_eq!(cover.current, Some(second));
        assert!(cover.previous.is_none());
    }

    #[test]
    fn background_follows_artwork_generation_and_live_blur_preferences() -> Result<()> {
        let mut art = Artwork::default();
        let mut settings = vnotch_core::settings::NotchSettings {
            show_media_art_background: true,
            enable_blur_effects: true,
            enable_subject_blur: false,
            media_blur_brightness_boost: 1.0,
            ..Default::default()
        };
        let first = song("first");
        let second = song("second");
        let stale = art
            .changed(&MediaSnapshot::default(), &first)
            .ok_or("missing request")?;
        let current = art.changed(&first, &second).ok_or("missing replacement")?;
        let cover = RgbaImage::from_fn(96, 96, |x, _| {
            if x < 72 {
                Rgba([190, 85, 65, 255])
            } else {
                Rgba([30, 125, 210, 255])
            }
        });
        let background = Backdrop::prepare(&cover)?;
        art.accept(
            (current.generation, Some(cover.clone()), Some(background)),
            0.0,
        );
        art.accept((stale.generation, None, None), 10.0);
        assert_eq!(transition(art.advance(0.0)).1, (0.0, 1.05));
        assert!(art.animating());
        let next = RgbaImage::from_pixel(96, 96, Rgba([40, 140, 215, 255]));
        let next_bg = Backdrop::prepare(&next)?;
        art.accept((current.generation, Some(next), Some(next_bg)), 20.0);
        assert_eq!(art.advance(519.0), 499.0);
        assert_eq!(art.advance(520.0), 500.0);
        assert_eq!(art.advance(839.0), 819.0);
        assert!(art.animating());
        assert_eq!(art.advance(840.0), 820.0);
        assert!(!art.animating());
        let third = song("third");
        let back = art.changed(&second, &third).ok_or("missing third")?;
        art.accept(
            (
                back.generation,
                Some(cover.clone()),
                Some(Backdrop::prepare(&cover)?),
            ),
            900.0,
        );
        art.advance(1800.0);
        let (image, initial) = art.backdrop(&settings).ok_or("missing backdrop")?;
        assert_eq!(image.width(), 128);
        assert!(image.get_pixel(5, 5)[0] > image.get_pixel(5, 5)[2]);
        settings.media_blur_brightness_boost = 2.0;
        assert!(
            art.backdrop(&settings)
                .ok_or("missing brightened backdrop")?
                .1
                > initial
        );
        settings.enable_subject_blur = true;
        assert_eq!(
            art.backdrop(&settings)
                .ok_or("missing subject backdrop")?
                .0
                .width(),
            192
        );
        settings.enable_blur_effects = false;
        assert!(art.backdrop(&settings).is_none());
        settings.enable_blur_effects = true;
        settings.show_media_art_background = false;
        assert!(art.backdrop(&settings).is_none());
        settings.show_media_art_background = true;
        art.changed(&second, &MediaSnapshot::default());
        assert!(art.backdrop(&settings).is_none());
        Ok(())
    }

    #[test]
    fn expanded_media_renders_the_background_behind_the_controls_at_each_dpi() -> Result<()> {
        use crate::{Layout, motion::MainView, render::Renderer};
        let mut view = MainView::new(Layout {
            island: false,
            widget: true,
        })?;
        view.settings.enable_blur_effects = true;
        view.settings.enable_subject_blur = false;
        view.settings.notch_style = "classic".into();
        view.settings.media_blur_brightness_boost = 1.0;
        let image = RgbaImage::from_pixel(64, 64, Rgba([185, 35, 70, 255]));
        let bg = Backdrop::prepare(&image)?;
        view.playback
            .artwork
            .accept((0, Some(image), Some(bg)), 0.0);
        view.toggle(0.0);
        let frame = view.frame(1100.0);
        for dpi in [96, 120, 144] {
            let mut renderer = Renderer::new(dpi, false)?;
            let mut render = |view: &MainView| -> Result<_> {
                renderer.configure(&view.settings);
                renderer.draw(&frame, &Default::default(), view)?;
                Ok(renderer.surface.clone())
            };
            view.settings.show_media_art_background = false;
            let plain = render(&view)?;
            view.settings.show_media_art_background = true;
            let blurred = render(&view)?;
            assert!(plain != blurred);
            assert!(
                plain
                    .pixels()
                    .zip(blurred.pixels())
                    .all(|(a, b)| a[3] == b[3])
            );
            view.settings.enable_blur_effects = false;
            assert!(plain == render(&view)?);
            view.settings.enable_blur_effects = true;
        }
        Ok(())
    }

    #[test]
    fn lyrics_adjustments_preserve_the_album_and_update_while_paused() -> Result<()> {
        let mut art = Artwork::default();
        let mut settings = NotchSettings {
            enable_blur_effects: true,
            notch_style: "classic".to_owned(),
            show_media_art_background: false,
            ..Default::default()
        };
        for level in [35, 90, 110, 180] {
            let source = RgbaImage::from_pixel(64, 64, Rgba([level, level, level, 255]));
            let backdrop = Backdrop::prepare(&source)?;
            art.accept((0, Some(source.clone()), Some(backdrop)), 10.);
            settings.brighten_dark_lyrics_background = false;
            let dim = art
                .lyrics_backdrop(&settings, false)
                .unwrap()
                .get_pixel(20, 20)[0];
            settings.brighten_dark_lyrics_background = true;
            let bright = art
                .lyrics_backdrop(&settings, false)
                .unwrap()
                .get_pixel(20, 20)[0];
            assert_eq!(bright > dim, level < 150);
            assert_eq!(art.current.as_ref(), Some(&source));
            assert!(art.backdrop(&settings).is_none());
        }
        assert!(art.lyrics_backdrop(&settings, true).is_some());
        art.advance(900.);
        assert!(art.lyrics_backdrop(&settings, true).is_none());
        settings.enable_blur_effects = false;
        assert!(art.lyrics_backdrop(&settings, false).is_none());
        settings.enable_blur_effects = true;
        settings.notch_style = "liquidglass".to_owned();
        assert!(art.lyrics_backdrop(&settings, false).is_none());
        Ok(())
    }

    #[test]
    fn lyrics_layers_fade_on_open_and_switch_without_a_new_media_event() -> Result<()> {
        let mut art = Artwork::default();
        let mut settings = NotchSettings {
            enable_blur_effects: true,
            notch_style: "classic".into(),
            brighten_dark_lyrics_background: false,
            media_blur_dark_overlay: 0.95,
            ..Default::default()
        };
        let cover = RgbaImage::from_pixel(64, 64, Rgba([40, 40, 40, 255]));
        let backdrop = Backdrop::prepare(&cover)?;
        art.accept((0, Some(cover), Some(backdrop)), 0.);
        art.advance(900.);
        let mut state = crate::lyrics::Presentation {
            expanded: true,
            reduced: false,
        };
        art.sync_lyrics(&settings, state, 1000.);
        assert_eq!(art.lyrics_layers(&settings)[1].unwrap().1, 0.);
        assert!(art.animating());
        art.sync_lyrics(&settings, state, 1400.);
        assert!((art.lyrics_layers(&settings)[1].unwrap().1 - 0.11).abs() < 1e-6);
        assert!(!art.animating());
        settings.brighten_dark_lyrics_background = true;
        art.sync_lyrics(&settings, state, 1500.);
        art.sync_lyrics(&settings, state, 1600.);
        let [Some((old, a)), Some((new, b))] = art.lyrics_layers(&settings) else {
            return Err("Missing lyrics crossfade".into());
        };
        assert!(new.get_pixel(10, 10)[0] > old.get_pixel(10, 10)[0]);
        assert!(b > a && a > 0.);
        settings.brighten_dark_lyrics_background = false;
        state.reduced = true;
        art.sync_lyrics(&settings, state, 1610.);
        assert!(!art.animating());
        state.expanded = false;
        art.sync_lyrics(&settings, state, 1620.);
        assert!(art.lyrics_layers(&settings).iter().all(Option::is_none));
        Ok(())
    }

    #[test]
    fn artwork_releases_idle_inference_between_tracks_but_keeps_the_crop_cache() {
        let config = Artwork::crop_config();
        assert!(!config.idle_timeout.is_zero());
        assert!(config.idle_timeout <= Duration::from_secs(2));
        assert!(!config.prefer_dml);
        assert_eq!(config.max_cache_entries, 12);
    }

    #[test]
    fn trim_idle_keeps_active_track_cover_instant_while_clearing_settled_buffers() -> Result<()> {
        let mut art = Artwork::default();
        let cover = RgbaImage::from_pixel(32, 32, Rgba([40, 120, 220, 255]));
        art.load_with_backdrop(cover.clone(), 0.0)?;
        art.load_with_backdrop(
            RgbaImage::from_pixel(32, 32, Rgba([90, 20, 180, 255])),
            10.0,
        )?;
        assert!(art.animating());
        art.advance(900.0);
        assert!(!art.animating());
        art.trim_idle();
        assert!(art.current.is_some());
        assert!(art.has_backdrop());
        assert!(art.previous.is_none() && art.outgoing.is_none() && art.exit_cover.is_none());
        Ok(())
    }

    #[test]
    fn next_worker_request_timeout_runs_on_non_tokio_thread_without_panic() -> Result<()> {
        let (wake_tx, mut wake_rx) = watch::channel(0u64);
        let state = Arc::new(Mutex::new(LoaderState {
            pending: None,
            worker_active: true,
            closed: false,
        }));
        let worker_state = Arc::clone(&state);
        let timed_out = std::thread::spawn(move || -> std::result::Result<bool, String> {
            let runtime =
                vnotch_rust::sys::runtime::shared_tokio_runtime().map_err(|e| e.to_string())?;
            let mut active_guard = ActiveWorkerGuard {
                state: &worker_state,
                armed: true,
            };
            let req = next_worker_request_with_timeout(
                (runtime, Duration::from_millis(25)),
                &mut wake_rx,
                &worker_state,
                &mut active_guard,
            );
            Ok(req.is_none())
        })
        .join()
        .map_err(|_| "Artwork timeout test thread panicked")?
        .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
        drop(wake_tx);
        assert!(timed_out);
        assert!(!state.lock().unwrap().worker_active);
        Ok(())
    }

    #[test]
    fn smart_crop_reloads_a_paused_cover_without_enabling_remote_lookups() -> Result<()> {
        let track = song("track");
        let mut data = NotchSettings {
            enable_smart_crop: true,
            enable_local_only_mode: true,
            ..Default::default()
        };
        let mut art = Artwork::default();
        let smart = art
            .configure(&data, true, &track)
            .ok_or("Missing smart crop request")?;
        assert!(smart.smart.is_some() && smart.fallback.is_none());
        assert!(art.configure(&data, false, &track).is_none());
        data.enable_smart_crop = false;
        let plain = art
            .configure(&data, false, &track)
            .ok_or("Missing center crop request")?;
        assert!(plain.smart.is_none() && plain.generation != smart.generation);
        Ok(())
    }

    #[test]
    fn smart_crop_reloads_remote_fallback_cover_without_smtc_thumbnail() -> Result<()> {
        let mut track = song("remote-track");
        track.has_thumbnail = false;
        let mut data = NotchSettings {
            enable_smart_crop: true,
            enable_online_artwork_lookup: true,
            enable_local_only_mode: false,
            ..Default::default()
        };
        let mut art = Artwork::default();
        let initial = art
            .configure(&data, true, &track)
            .ok_or("Missing initial remote artwork request")?;
        assert!(initial.smart.is_some() && initial.fallback.is_some());
        art.receive(
            initial.generation,
            Some(RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]))),
            10.0,
        );
        data.enable_smart_crop = false;
        let recrop = art
            .configure(&data, false, &track)
            .ok_or("Missing remote smart-crop reload request")?;
        assert!(recrop.smart.is_none() && recrop.fallback.is_some());
        assert_ne!(recrop.generation, initial.generation);
        Ok(())
    }

    #[test]
    fn spotify_prefers_catalog_even_with_a_windows_thumbnail() -> Result<()> {
        let mut track = song("Track");
        track.media_source = "Spotify".into();
        track.artist = "Singer".into();
        track.album = "Album".into();
        let settings = NotchSettings {
            enable_online_artwork_lookup: true,
            enable_local_only_mode: false,
            ..Default::default()
        };
        let mut art = Artwork::default();
        let request = art.configure(&settings, true, &track).unwrap();
        assert!(!request.local);
        let payload: serde_json::Value =
            serde_json::from_slice(request.fallback.as_ref().unwrap())?;
        assert_eq!(payload["album"], "Album");
        Ok(())
    }

    #[test]
    fn spotify_rejects_green_icon_but_keeps_a_square_cover() -> Result<()> {
        let mut track = song("Track");
        track.media_source = "Spotify".into();
        let request = Request::new(1, &track);
        let icon = RgbaImage::from_fn(128, 128, |x, y| {
            if x.abs_diff(64).pow(2) + y.abs_diff(64).pow(2) < 60 * 60 {
                image::Rgba([84, 185, 29, 255])
            } else {
                image::Rgba([0, 0, 0, 255])
            }
        });
        assert!(crop(icon, &request, (128, 128))?.is_none());
        let cover = RgbaImage::from_pixel(128, 128, image::Rgba([84, 185, 29, 255]));
        assert_eq!(
            crop(cover, &request, (128, 128))?.unwrap().dimensions(),
            (128, 128)
        );
        Ok(())
    }

    #[test]
    fn crop_uses_source_rules_and_filters_browser_placeholders() -> Result<()> {
        let input = RgbaImage::from_pixel(120, 80, Rgba([7, 90, 230, 255]));
        let mut request = Request::new(1, &song("sample"));
        let cropped = crop(input.clone(), &request, (120, 80))?.unwrap();
        assert_eq!(cropped.dimensions(), (77, 77));
        assert_eq!(cropped.get_pixel(15, 15).0, [230, 90, 7, 255]);
        request.platform = MediaPlatform::AppleMusic;
        assert_eq!(
            crop(input.clone(), &request, (120, 80))?
                .unwrap()
                .dimensions(),
            (120, 80)
        );
        request.browser = true;
        assert!(crop(input, &request, (60, 40))?.is_none());
        Ok(())
    }

    #[test]
    fn lift_dark_color_and_sparse_crimson_cover_produce_visible_tint_and_backdrop() -> Result<()> {
        assert_eq!(lift_dark_color([180, 180, 180]), [240, 240, 245]);
        assert_eq!(lift_dark_color([245, 245, 245]), [245, 245, 245]);
        assert_eq!(lift_dark_color([201, 20, 25]), [201, 20, 25]);
        let lifted = lift_dark_color([60, 10, 12]);
        assert!(lifted[0] >= 135 && lifted[0] > lifted[1].saturating_mul(4));
        let cover = dark_crimson_cover();
        let mut art = Artwork::default();
        art.receive(0, Some(cover.clone()), 0.0);
        assert!(art.tint().is_none() && !art.has_backdrop());
        art.receive(0, None, 5.0);
        art.load_with_backdrop(cover, 10.0)?;
        let tint = art.tint().ok_or("missing crimson tint")?;
        assert!(art.has_backdrop());
        assert!(tint[0] >= 140 && tint[0] > tint[1].saturating_mul(3));
        let settings = NotchSettings {
            show_media_art_background: true,
            enable_blur_effects: true,
            enable_subject_blur: true,
            media_blur_brightness_boost: 2.0,
            ..Default::default()
        };
        let (bg, _) = art.backdrop(&settings).ok_or("missing dark backdrop")?;
        let center = bg.get_pixel(bg.width() * 3 / 10, bg.height() / 2);
        assert!(center[0] >= 30 && center[0] > center[1].saturating_mul(2));
        assert!(art.backdrop_gain(&settings) > 1.2);
        Ok(())
    }

    #[test]
    fn clear_cover_exit_and_pending_track_out_blur_animate_smoothly() {
        let mut art = Artwork::default();
        let first = song("first");
        let second = song("second");
        let req = art
            .changed_at(&MediaSnapshot::default(), &first, (-1000.0, false))
            .unwrap();
        let cover = RgbaImage::from_pixel(4, 4, Rgba([20, 100, 200, 255]));
        art.receive(req.generation, Some(cover.clone()), -1000.0);
        art.advance(0.0);
        assert!(art.changed_at(&first, &second, (100.0, false)).is_some());
        assert!(art.animating());
        let exp_mid = art.out_blur_radius(250.0, false);
        let cmp_mid = art.out_blur_radius(250.0, true);
        assert!(exp_mid > 6.0 && exp_mid < 12.0 && (exp_mid - cmp_mid * 2.0).abs() < 1e-6);
        art.advance(450.0);
        assert!(!art.animating());
        assert!((art.out_blur_radius(450.0, false) - 12.0).abs() < 1e-6);
        art.clear_cover_at(500.0, false);
        assert!(art.current.is_none() && art.animating());
        let (_, alpha, scale, blur) = art.exit_pose(660.0).unwrap();
        assert!((alpha - 0.25).abs() < 1e-6 && (scale - 0.91).abs() < 1e-6);
        assert!((blur - 6.0).abs() < 1e-6);
        art.advance(820.0);
        assert!(art.exit_pose(820.0).is_none() && !art.animating());
    }

    #[test]
    fn out_blur_hands_off_smoothly_on_arrival_and_clears_on_same_album_or_reduced() {
        let mut art = Artwork::default();
        let (first, second, third) = (song("first"), song("second"), song("third"));
        let req1 = art
            .changed_at(&MediaSnapshot::default(), &first, (0.0, false))
            .unwrap();
        let cover_a = RgbaImage::from_pixel(4, 4, Rgba([20, 100, 200, 255]));
        let cover_b = RgbaImage::from_pixel(4, 4, Rgba([200, 60, 20, 255]));
        art.receive(req1.generation, Some(cover_a), 10.0);
        let req2 = art.changed_at(&first, &second, (100.0, false)).unwrap();
        let mid_exp = art.out_blur_radius(250.0, false);
        let mid_cmp = art.out_blur_radius(250.0, true);
        assert!(art.pending_blur_active() && (mid_exp - 10.5).abs() < 1e-6);
        art.receive(req2.generation, Some(cover_b.clone()), 250.0);
        assert!(!art.pending_blur_active() && art.previous.is_some());
        assert!((art.out_blur_radius(250.0, false) - mid_exp).abs() < 1e-6);
        assert!((art.out_blur_radius(250.0, true) - mid_cmp).abs() < 1e-6);
        assert!((art.out_blur_radius(350.0, false) - mid_exp).abs() < 1e-6);
        assert!((art.out_blur_radius(550.0, false) - mid_exp).abs() < 1e-6);
        assert!((art.out_blur_radius(810.0, false)).abs() < 1e-6);
        art.advance(1100.0);
        let req3 = art.changed_at(&second, &third, (1100.0, false)).unwrap();
        assert!(art.pending_blur_active());
        art.receive(req3.generation, Some(cover_b), 1200.0);
        assert!(!art.pending_blur_active() && !art.animating());
        assert!(art.out_blur_radius(1200.0, false).abs() < 1e-6);
        assert!(art.changed_at(&third, &first, (1300.0, true)).is_some());
        assert!(!art.pending_blur_active() && art.out_blur_radius(1400.0, false).abs() < 1e-6);
    }

    #[test]
    fn late_thumbnail_animates_from_delivery_and_duplicate_does_not_restart_it() {
        let mut art = Artwork::default();
        let mut track = song("video");
        track.has_thumbnail = false;
        art.changed_at(&MediaSnapshot::default(), &track, (0.0, false));
        let mut ready = track.clone();
        ready.has_thumbnail = true;
        let request = art.changed_at(&track, &ready, (1000.0, false)).unwrap();
        let cover_a = RgbaImage::from_pixel(4, 4, Rgba([20, 100, 200, 255]));
        let cover_b = RgbaImage::from_pixel(4, 4, Rgba([200, 60, 20, 255]));
        art.receive(request.generation, Some(cover_a.clone()), 2000.0);
        assert!(art.animating());
        assert_eq!(transition(art.advance(2000.0)).1, (0.0, 1.05));
        let (alpha, scale) = transition(art.advance(2100.0)).1;
        assert!(alpha > 0.0 && alpha < 1.0 && scale > 1.0);
        art.receive(request.generation, Some(cover_a), 2200.0);
        assert_eq!(transition(art.advance(2600.0)).1, (1.0, 1.0));
        assert!(!art.animating());
        art.receive(request.generation, Some(cover_b), 2700.0);
        assert!(art.previous.is_some());
        assert_eq!(art.out_blur_radius(2800.0, false), 0.0);
        assert_eq!(art.out_blur_radius(2800.0, true), 0.0);
    }

    #[test]
    fn session_switch_preserves_cover_for_active_track_and_defers_during_morph() {
        let mut art = Artwork::default();
        let first = song("first");
        let mut other = song("second");
        other.session_key = "other-session".into();
        other.source_app_id = "other-player".into();
        other.is_playing = true;
        let cover_a = RgbaImage::from_pixel(4, 4, Rgba([20, 100, 200, 255]));
        let cover_b = RgbaImage::from_pixel(4, 4, Rgba([200, 60, 20, 255]));
        let req1 = art
            .changed_at(&MediaSnapshot::default(), &first, (0.0, false))
            .unwrap();
        art.receive(req1.generation, Some(cover_a.clone()), 10.0);
        let req2 = art.changed_at(&first, &other, (100.0, false)).unwrap();
        assert_eq!(art.current.as_ref(), Some(&cover_a));
        assert!(art.exit_pose(110.0).is_none());
        art.set_defer_switch(true);
        art.receive(req2.generation, Some(cover_b.clone()), 120.0);
        assert_eq!(art.current.as_ref(), Some(&cover_a));
        assert!(art.previous.is_none());
        assert!(art.apply_deferred(500.0));
        assert_eq!(art.current.as_ref(), Some(&cover_b));
        assert_eq!(art.previous.as_ref(), Some(&cover_a));
        art.changed_at(&other, &MediaSnapshot::default(), (600.0, false));
        assert!(art.current.is_none() && art.exit_pose(650.0).is_some());
    }
}

#[cfg(test)]
pub(super) fn dark_crimson_cover() -> RgbaImage {
    // ~91% black [0, 0, 0] and ~9% bright crimson [201, 20, 25] upper-right diagonal figure.
    RgbaImage::from_fn(96, 96, |x, y| {
        if x >= 56 && y < 40 && (x - 56) + (39 - y) >= 38 {
            image::Rgba([201, 20, 25, 255])
        } else {
            image::Rgba([0, 0, 0, 255])
        }
    })
}

pub(super) fn lift_dark_color([r, g, b]: [u8; 3]) -> [u8; 3] {
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    if max_c - min_c <= 12 && max_c < 240 {
        return [240, 240, 245];
    }
    let value = f64::from(max_c) / 255.0;
    if value >= 0.50 {
        return [r, g, b];
    }
    let scale = 0.55 / value.max(0.01);
    [r, g, b].map(|c| crate::render::byte((f64::from(c) * scale).clamp(0.0, 255.0)))
}

fn mean_luminance(image: &RgbaImage) -> f64 {
    let total = f64::from(image.width()) * f64::from(image.height());
    if total <= 0.0 {
        return 0.0;
    }
    let sum: f64 = image
        .pixels()
        .map(|p| {
            (0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])) / 255.0
        })
        .sum();
    sum / total
}

fn blend_dark_ambient(image: &mut RgbaImage, wide: &RgbaImage, vibrant: [u8; 3], darkness: f64) {
    if wide.dimensions() != image.dimensions() {
        return;
    }
    let width = f64::from(image.width().max(1));
    let height = f64::from(image.height().max(1));
    for (x, y, px) in image.enumerate_pixels_mut() {
        let u = (f64::from(x) + 0.5) / width;
        let v = (f64::from(y) + 0.5) / height;
        let falloff = (1.0 - ((u - 0.30) / 0.55).hypot((v - 0.50) / 0.55)).clamp(0.0, 1.0);
        let smooth = falloff * falloff * (3.0 - 2.0 * falloff);
        let ambient = darkness * (0.14 + 0.16 * smooth);
        let spread_px = wide.get_pixel(x, y);
        for c in 0..3 {
            let base = f64::from(px[c]);
            let spread = (f64::from(spread_px[c]) * (1.0 + 1.2 * darkness)).min(255.0);
            let lifted = base + (spread - base) * (0.45 * darkness);
            let glow = f64::from(vibrant[c]) * ambient;
            px[c] = crate::render::byte((lifted + glow * (1.0 - lifted / 255.0)).min(255.0));
        }
    }
}

struct BlurSource<'a> {
    bgra: &'a [u8],
    dims: [i32; 3],
    dim: f64,
    darken: f32,
}

impl BlurSource<'_> {
    fn subject(&self) -> Result<RgbaImage> {
        let [width, height, stride] = self.dims;
        let bounds = if width >= 8 && height >= 8 {
            smartcrop::compute_saliency_subject_bounds(self.bgra, width, height, stride)?
        } else {
            None
        };
        self.blur(
            192,
            16,
            bounds.map(|b| [b.center_x, b.center_y, b.width, b.height]),
        )
    }

    fn blur(&self, size: i32, radius: i32, bounds: Option<[f32; 4]>) -> Result<RgbaImage> {
        let [width, height, _] = self.dims;
        // The source has already been bounded to a 256px edge by decode.
        let rows = (height * size / width).clamp(1, 256);
        let mut result = RgbaImage::new(size.try_into()?, rows.try_into()?);
        let params = pipeline::DownscaleBlurParams {
            dst_width: size,
            dst_height: rows,
            bg_radius: radius,
            sub_radius: 6,
            passes: 3,
            bg_darken: if bounds.is_some() { 0.78 } else { self.darken },
            sub_brighten: 1.04,
            subject_rect: bounds.unwrap_or_default(),
        };
        if bounds.is_some() {
            pipeline::downscale_subject_blur_bgra32(
                self.bgra,
                self.dims,
                result.as_mut(),
                &params,
            )?;
        } else {
            pipeline::downscale_fast_blur_bgra32(self.bgra, self.dims, result.as_mut(), &params)?;
        }
        for pixel in result.pixels_mut() {
            pixel.0.swap(0, 2);
            for channel in &mut pixel.0[..3] {
                *channel = crate::render::byte(f64::from(*channel) * self.dim);
            }
        }
        Ok(result)
    }
}

struct Backdrop {
    tint: Option<[u8; 3]>,
    fast: RgbaImage,
    subject: RgbaImage,
    lyrics: RgbaImage,
    bright_lyrics: Option<RgbaImage>,
    luminance: f64,
    dark_boost: f64,
}

impl Backdrop {
    fn vibrant_tint(analysis: &pipeline::UnifiedArtworkAnalysis) -> ([u8; 3], bool) {
        let colors = analysis.palette;
        let colored = colors.is_monotone == 0 && colors.primary_a != 0;
        let sub = if colored {
            [
                analysis.resolved_sub_r,
                analysis.resolved_sub_g,
                analysis.resolved_sub_b,
            ]
        } else {
            [180, 180, 180]
        };
        (lift_dark_color(sub), colored)
    }

    fn lift_sparse_dark(
        source: &BlurSource<'_>,
        (fast, subject): (&mut RgbaImage, &mut RgbaImage),
        vibrant: [u8; 3],
        colored: bool,
    ) -> Result<f64> {
        if !colored {
            return Ok(0.0);
        }
        let avg_lum = mean_luminance(fast).min(mean_luminance(subject));
        if avg_lum >= 0.12 {
            return Ok(0.0);
        }
        let darkness = ((0.12 - avg_lum) / 0.12).clamp(0.0, 1.0);
        for image in [fast, subject] {
            let size = i32::try_from(image.width())?;
            let wide = source.blur(size, 24, None)?;
            blend_dark_ambient(image, &wide, vibrant, darkness);
        }
        Ok(darkness)
    }

    fn luminance(colors: &vnotch_core::imaging::PaletteResult) -> f64 {
        if colors.is_monotone != 0 || colors.primary_a == 0 {
            34.0 / 255.0
        } else {
            (0.2126 * f64::from(colors.primary_r)
                + 0.7152 * f64::from(colors.primary_g)
                + 0.0722 * f64::from(colors.primary_b))
                / 255.0
        }
    }

    fn cover_dimensions(cover: &RgbaImage) -> Result<[i32; 3]> {
        let width = i32::try_from(cover.width())?;
        let height = i32::try_from(cover.height())?;
        if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
            return Err("Invalid decoded cover size".into());
        }
        Ok([width, height, width * 4])
    }

    fn lyrics_images(bgra: &mut [u8], dims: [i32; 3]) -> Result<(RgbaImage, Option<RgbaImage>)> {
        // The lyrics image uses its own opacity and a 28 DIP blur, independent
        // of the subject mask and adaptive dimming on the left of the notch.
        let blur = |pixels: &[u8]| {
            BlurSource {
                bgra: pixels,
                dims,
                dim: 1.,
                darken: 1.,
            }
            .blur(128, 14, None)
        };
        let original = blur(bgra)?;
        let bright = palette::brighten_lyrics_in_place(bgra)
            .then(|| blur(bgra))
            .transpose()?;
        Ok((original, bright))
    }

    // Build the previews on the artwork worker so changing the blur mode during
    // a paused track needs neither a second SMTC read nor a filter pass on the UI.
    fn prepare(cover: &RgbaImage) -> Result<Self> {
        let dims = Self::cover_dimensions(cover)?;
        let mut bgra = cover.as_raw().clone();
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let analysis =
            pipeline::analyze_artwork_unified_with(&bgra, dims, palette::extract_advanced_palette)?;
        let luminance = Self::luminance(&analysis.palette);
        let (vibrant, colored) = Self::vibrant_tint(&analysis);
        let source = BlurSource {
            bgra: &bgra,
            dims,
            dim: 1.0 - analysis.brightness_dim,
            darken: 0.96,
        };
        let mut fast = source.blur(128, 8, None)?;
        let mut subject = source.subject()?;
        let dark_boost =
            Self::lift_sparse_dark(&source, (&mut fast, &mut subject), vibrant, colored)?;
        let (lyrics, bright_lyrics) = Self::lyrics_images(&mut bgra, dims)?;
        Ok(Self {
            tint: Some(vibrant),
            fast,
            subject,
            lyrics,
            bright_lyrics,
            luminance,
            dark_boost,
        })
    }

    fn gain(&self, settings: &NotchSettings) -> f64 {
        let boost = (settings.media_blur_brightness_boost - 1.0).clamp(0.0, 1.5);
        1.0 + self.dark_boost * boost * 0.35
    }

    fn layer(&self, settings: &NotchSettings) -> (&RgbaImage, f64) {
        let mut opacity = palette::get_adaptive_blur_opacity(
            self.luminance,
            settings.media_blur_brightness_boost,
        );
        if self.luminance < 0.25 {
            opacity = (opacity * (1.0 + (0.25 - self.luminance) * 1.4)).min(0.95);
        }
        let image = if settings.enable_subject_blur {
            &self.subject
        } else {
            &self.fast
        };
        (image, opacity)
    }
}

#[derive(Default, PartialEq)]
struct Lookup {
    youtube_api_key: Option<String>,
}

#[derive(Default)]
struct LyricsFade {
    shown: f64,
    switched: f64,
    opacity: f64,
    mix: f64,
    revision: u64,
    bright: bool,
    from_previous_cover: bool,
    from_bright: bool,
}

struct ExitCover {
    image: RgbaImage,
    started: f64,
    blur_enabled: bool,
}

const ART_FLAG_MATCHES: u8 = 1;
const ART_FLAG_FADING_IN: u8 = 2;
const ART_FLAG_BLUR_DISABLED: u8 = 4;
const ART_FLAG_PENDING_BLUR_MOVING: u8 = 8;
const ART_FLAG_DEFER: u8 = 16;
const COVER_OVERLAP_DELAY_MS: f64 = 220.0;

#[derive(Default)]
pub struct Artwork {
    smart: Option<Arc<SmartCropEngine>>,
    lookup: Option<Lookup>,
    pub(super) generation: u64,
    pub(super) delivered: u64,
    flags: u8,
    background: Option<Backdrop>,
    outgoing: Option<Backdrop>,
    lyrics_fade: Option<LyricsFade>,
    exit_cover: Option<ExitCover>,
    pending_blur_started: Option<f64>,
    out_blur_start: (f64, f64),
    pending_reply: Option<Reply>,
    pub revision: u64,
    pub current: Option<RgbaImage>,
    pub previous: Option<RgbaImage>,
    started: f64,
}

impl Artwork {
    fn flag(&self, bit: u8) -> bool {
        self.flags & bit != 0
    }

    fn set_flag(&mut self, bit: u8, on: bool) {
        if on {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    fn blur_enabled(&self) -> bool {
        !self.flag(ART_FLAG_BLUR_DISABLED)
    }

    pub fn tint(&self) -> Option<[u8; 3]> {
        self.background.as_ref().and_then(|image| image.tint)
    }

    #[cfg(test)]
    pub fn has_backdrop(&self) -> bool {
        self.background.is_some()
    }

    pub fn backdrop_gain(&self, data: &NotchSettings) -> f64 {
        self.background.as_ref().map_or(1.0, |bg| bg.gain(data))
    }

    pub fn outgoing_backdrop_gain(&self, data: &NotchSettings) -> f64 {
        self.outgoing.as_ref().map_or(1.0, |bg| bg.gain(data))
    }

    #[cfg(test)]
    pub(super) fn load_with_backdrop(&mut self, cover: RgbaImage, now: f64) -> Result<()> {
        let backdrop = Backdrop::prepare(&cover)?;
        self.accept((self.generation, Some(cover), Some(backdrop)), now);
        Ok(())
    }

    fn crop_config() -> SmartCropEngineConfig {
        let runtime_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_owned));
        let model_path = runtime_dir
            .as_ref()
            .map_or_default(|dir| dir.join("Models/yolox_nano.onnx"));
        SmartCropEngineConfig {
            model_path,
            runtime_dir,
            // Metadata and thumbnail changes arrive in bursts. Only the ONNX
            // session needs to expire after a burst. Cached crops remain usable.
            idle_timeout: Duration::from_millis(1500),
            max_cache_entries: 12,
            // Match SmartThumbnailCropService. DirectML pins ORT beyond the idle timeout.
            prefer_dml: false,
        }
    }

    pub fn configure(
        &mut self,
        data: &NotchSettings,
        committed: bool,
        snapshot: &MediaSnapshot,
    ) -> Option<Request> {
        self.set_flag(ART_FLAG_BLUR_DISABLED, !data.enable_blur_effects);
        let crop_changed = data.enable_smart_crop != self.smart.is_some();
        if crop_changed {
            self.smart = data
                .enable_smart_crop
                .then(|| Arc::new(SmartCropEngine::new(0, Self::crop_config())));
        }
        let recrop = crop_changed && (snapshot.has_thumbnail || self.current.is_some());
        let online = data.enable_online_artwork_lookup && !data.enable_local_only_mode;
        let next = if online && committed {
            Some(Lookup {
                youtube_api_key: data
                    .you_tube_api_key
                    .clone()
                    .filter(|_| data.enable_you_tube_api),
            })
        } else if online && !data.enable_you_tube_api && self.lookup.is_some() {
            Some(Lookup::default())
        } else if online {
            return if recrop {
                self.set_flag(ART_FLAG_MATCHES, false);
                self.reload(snapshot, false)
            } else {
                None
            };
        } else {
            None
        };
        if self.lookup == next && !recrop {
            return None;
        }
        self.lookup = next;
        self.set_flag(ART_FLAG_MATCHES, false);
        self.reload(snapshot, false)
    }

    fn same_track(old: &MediaSnapshot, new: &MediaSnapshot) -> bool {
        if new.track.trim().is_empty() || old.recording_changed(&new.album, &new.youtube_video_id) {
            return false;
        }
        let identity = |song: &MediaSnapshot| {
            [
                &song.track,
                &song.artist,
                &song.media_source,
                &song.session_key,
            ]
            .map(|field| field.encode_utf16().collect::<Vec<_>>())
        };
        let left = identity(old);
        let right = identity(new);
        vnotch_core::media::identity::same_track(
            left.each_ref().map(Vec::as_slice),
            right.each_ref().map(Vec::as_slice),
        )
    }

    pub fn changed(&mut self, old: &MediaSnapshot, new: &MediaSnapshot) -> Option<Request> {
        self.changed_core(old, new, None)
    }

    pub fn changed_at(
        &mut self,
        old: &MediaSnapshot,
        new: &MediaSnapshot,
        timing: (f64, bool),
    ) -> Option<Request> {
        self.changed_core(old, new, Some(timing))
    }

    fn changed_core(
        &mut self,
        old: &MediaSnapshot,
        new: &MediaSnapshot,
        timing: Option<(f64, bool)>,
    ) -> Option<Request> {
        let session_changed =
            old.session_key != new.session_key || old.source_app_id != new.source_app_id;
        if !session_changed
            && old.track == new.track
            && old.artist == new.artist
            && old.album == new.album
            && old.media_source == new.media_source
            && old.youtube_video_id == new.youtube_video_id
            && old.is_metadata_pending == new.is_metadata_pending
            && old.media_props_seq == new.media_props_seq
            && old.has_thumbnail == new.has_thumbnail
        {
            return None;
        }
        // Only a confirmed cover can survive a partial metadata update. The
        // outgoing image may still be visible while the next track loads.
        let matches = self.flag(ART_FLAG_MATCHES)
            && !session_changed
            && !new.is_metadata_pending
            && Self::same_track(old, new);
        self.set_flag(ART_FLAG_MATCHES, matches);
        if matches && !new.has_thumbnail {
            self.generation = self.generation.wrapping_add(1);
            return None;
        }
        self.reload_timed(new, session_changed, timing)
    }

    pub fn clear_cover_at(&mut self, now: f64, reduced: bool) {
        self.set_flag(ART_FLAG_MATCHES, false);
        self.set_flag(ART_FLAG_FADING_IN, false);
        self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, false);
        self.pending_blur_started = None;
        self.out_blur_start = (0.0, 0.0);
        self.pending_reply = None;
        self.previous = None;
        self.background = None;
        self.lyrics_fade = None;
        self.outgoing = None;
        if let Some(image) = self.current.take() {
            self.revision = self.revision.wrapping_add(1);
            self.exit_cover = (!reduced).then_some(ExitCover {
                image,
                started: now,
                blur_enabled: self.blur_enabled(),
            });
        }
    }

    pub fn start_pending_out_blur(&mut self, now: f64, reduced: bool) {
        if reduced || self.current.is_none() || !self.blur_enabled() {
            self.pending_blur_started = None;
            self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, false);
            return;
        }
        self.pending_blur_started = Some(now);
        self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, true);
    }

    pub fn exit_pose(&self, now: f64) -> Option<(&RgbaImage, f64, f64, f64)> {
        let exit = self.exit_cover.as_ref()?;
        let t = progress(now - exit.started, 320.0);
        if t >= 1.0 {
            return None;
        }
        let eased = 1.0 - (1.0 - t).powi(2);
        let blur = if exit.blur_enabled { 8.0 * eased } else { 0.0 };
        Some((&exit.image, 1.0 - eased, 1.0 - 0.12 * eased, blur))
    }

    pub fn fallback_alpha(&self, now: f64) -> f64 {
        if let Some(exit) = &self.exit_cover {
            let t = progress(now - exit.started, 320.0);
            1.0 - (1.0 - t).powi(2)
        } else if self.current.is_none() {
            1.0
        } else {
            0.0
        }
    }

    pub fn pending_blur_active(&self) -> bool {
        self.pending_blur_started.is_some()
    }

    pub fn out_blur_radius(&self, now: f64, compact: bool) -> f64 {
        if !self.blur_enabled() {
            return 0.0;
        }
        let max_radius = if compact { 6.0 } else { 12.0 };
        if let Some(start) = self.pending_blur_started {
            let eased = 1.0 - (1.0 - progress(now - start, 300.0)).powi(3);
            return max_radius * eased;
        }
        if self.previous.is_some() && self.elapsed(now) < 560.0 {
            return if compact {
                self.out_blur_start.1
            } else {
                self.out_blur_start.0
            };
        }
        0.0
    }

    fn clear_cover(&mut self) {
        self.set_flag(ART_FLAG_MATCHES, false);
        self.set_flag(ART_FLAG_FADING_IN, false);
        self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, false);
        self.pending_blur_started = None;
        self.out_blur_start = (0.0, 0.0);
        self.pending_reply = None;
        self.exit_cover = None;
        self.previous = None;
        self.background = None;
        self.lyrics_fade = None;
        self.outgoing = None;
        if self.current.take().is_some() {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn reload(&mut self, new: &MediaSnapshot, session_changed: bool) -> Option<Request> {
        self.reload_timed(new, session_changed, None)
    }

    fn reload_timed(
        &mut self,
        new: &MediaSnapshot,
        session_changed: bool,
        timing: Option<(f64, bool)>,
    ) -> Option<Request> {
        self.generation = self.generation.wrapping_add(1);
        self.pending_reply = None;
        // Invalidate old requests, but retain the outgoing image across an empty
        // metadata frame from the same player until it identifies the new track.
        if !session_changed
            && new.is_metadata_pending
            && new.track.trim().is_empty()
            && let Some((now, reduced)) = timing
        {
            if self.pending_blur_started.is_none() {
                self.start_pending_out_blur(now, reduced);
            }
            return None;
        }
        let lookup = self.lookup.is_some() && !new.track.trim().is_empty();
        let load = !new.is_metadata_pending
            && ((new.has_thumbnail && !new.source_app_id.is_empty()) || lookup);
        let active_media = new.is_playing || !new.track.trim().is_empty();
        if !load || (session_changed && !active_media) {
            match timing {
                Some((now, reduced)) if !new.is_metadata_pending => {
                    self.clear_cover_at(now, reduced);
                }
                _ => self.clear_cover(),
            }
        } else if let Some((now, reduced)) = timing
            && !self.flag(ART_FLAG_MATCHES)
            && !self.flag(ART_FLAG_DEFER)
            && self.current.is_some()
        {
            self.start_pending_out_blur(now, reduced);
        }
        load.then(|| self.build_request(new, lookup))
    }

    fn build_request(&self, new: &MediaSnapshot, lookup: bool) -> Request {
        let mut request = Request::new(self.generation, new);
        request.smart.clone_from(&self.smart);
        // Windows can embed Spotify branding directly into the thumbnail.
        if lookup && request.platform == MediaPlatform::Spotify && !new.artist.trim().is_empty() {
            request.local = false;
        }
        request.fallback = self.lookup.as_ref().filter(|_| lookup).map(|policy| {
            let key = policy
                .youtube_api_key
                .as_deref()
                .filter(|_| request.platform.is_youtube());
            serde_json::json!({
                "track": new.track, "artist": new.artist, "sourceAppId": new.source_app_id,
                "album": new.album, "durationMs": new.duration_ticks / 10_000,
                "youtubeVideoId": new.youtube_video_id, "mediaSource": new.media_source,
                "browserLookupDone": request.platform.is_youtube() || request.platform == MediaPlatform::Browser,
                "enableYoutubeApi": key.is_some(), "youtubeApiKey": key.unwrap_or_default()
            })
            .to_string()
            .into_bytes()
        });
        request
    }

    pub fn set_defer_switch(&mut self, defer: bool) {
        self.set_flag(ART_FLAG_DEFER, defer);
    }

    pub fn apply_deferred(&mut self, now: f64) -> bool {
        self.set_flag(ART_FLAG_DEFER, false);
        let Some(reply) = self.pending_reply.take() else {
            return false;
        };
        let before = (self.revision, self.delivered);
        self.accept_now(reply, now);
        (self.revision, self.delivered) != before
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn receive(&mut self, generation: u64, image: Option<RgbaImage>, now: f64) {
        if generation == self.generation && image.is_none() {
            self.set_flag(ART_FLAG_MATCHES, false);
        }
        self.accept((generation, image, None), now);
    }

    fn accept(&mut self, reply: Reply, now: f64) {
        if reply.0 != self.generation || (reply.1.is_none() && self.flag(ART_FLAG_MATCHES)) {
            return;
        }
        if self.flag(ART_FLAG_DEFER) && self.current.is_some() {
            self.pending_reply = Some(reply);
            return;
        }
        self.accept_now(reply, now);
    }

    fn accept_now(&mut self, (generation, image, background): Reply, now: f64) {
        if generation != self.generation || (image.is_none() && self.flag(ART_FLAG_MATCHES)) {
            return;
        }
        self.set_flag(ART_FLAG_MATCHES, image.is_some());
        if image.is_some() {
            self.delivered = self.delivered.wrapping_add(1);
        }
        if image == self.current {
            // Adjacent tracks can share the same album artwork.
            if self.pending_blur_started.take().is_some() {
                self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, false);
                self.revision = self.revision.wrapping_add(1);
            }
            return;
        }
        self.out_blur_start = self.pending_blur_started.map_or((0.0, 0.0), |_| {
            (
                self.out_blur_radius(now, false),
                self.out_blur_radius(now, true),
            )
        });
        self.pending_blur_started = None;
        self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, false);
        self.exit_cover = None;
        self.outgoing = self.background.take().filter(|_| background.is_some());
        self.set_flag(
            ART_FLAG_FADING_IN,
            image.is_some() && self.current.is_none(),
        );
        self.background = background;
        self.revision = self.revision.wrapping_add(1);
        self.previous = image.as_ref().and_then(|_| self.current.take());
        self.current = image;
        self.started = now;
    }

    pub fn backdrop(&self, data: &NotchSettings) -> Option<(&RgbaImage, f64)> {
        if !data.show_media_art_background
            || !data.enable_blur_effects
            || data.notch_style.eq_ignore_ascii_case("liquidglass")
        {
            return None;
        }
        Some(self.background.as_ref()?.layer(data))
    }

    pub fn outgoing_backdrop(&self, data: &NotchSettings) -> Option<(&RgbaImage, f64)> {
        Some(self.outgoing.as_ref()?.layer(data))
    }

    fn lyrics_backdrop(&self, data: &NotchSettings, outgoing: bool) -> Option<&RgbaImage> {
        if !data.enable_blur_effects || data.notch_style.eq_ignore_ascii_case("liquidglass") {
            return None;
        }
        let bg = if outgoing {
            self.outgoing.as_ref()?
        } else {
            self.background.as_ref()?
        };
        Some(Self::lyrics_image(bg, data.brighten_dark_lyrics_background))
    }

    fn lyrics_image(bg: &Backdrop, bright: bool) -> &RgbaImage {
        if bright {
            bg.bright_lyrics.as_ref().unwrap_or(&bg.lyrics)
        } else {
            &bg.lyrics
        }
    }

    fn settle_for_reduced(&mut self, now: f64) {
        self.started = now - 820.0;
        self.pending_blur_started = None;
        self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, false);
        self.exit_cover = None;
        self.advance(now);
    }

    fn ease_lyrics_fade(fade: &mut LyricsFade, now: f64, reduced: bool) {
        if reduced {
            fade.shown = now - 400.;
            fade.switched = now - 400.;
        }
        let ease = |start| crate::motion::exponential(progress(now - start, 400.), 4.);
        fade.opacity = ease(fade.shown);
        fade.mix = ease(fade.switched);
    }

    pub fn sync_lyrics(
        &mut self,
        data: &NotchSettings,
        state: crate::lyrics::Presentation,
        now: f64,
    ) {
        if state.reduced {
            self.settle_for_reduced(now);
        }
        if !state.expanded || self.lyrics_backdrop(data, false).is_none() {
            self.lyrics_fade = None;
            return;
        }
        let bright = data.brighten_dark_lyrics_background
            && self
                .background
                .as_ref()
                .is_some_and(|bg| bg.bright_lyrics.is_some());
        let fade = self.lyrics_fade.get_or_insert_with(|| LyricsFade {
            shown: now,
            switched: now - 400.,
            revision: self.revision,
            bright,
            ..Default::default()
        });
        if fade.revision != self.revision || fade.bright != bright {
            fade.from_previous_cover = fade.revision != self.revision;
            fade.from_bright = fade.bright;
            fade.revision = self.revision;
            fade.bright = bright;
            fade.switched = now;
        }
        Self::ease_lyrics_fade(fade, now, state.reduced);
    }

    pub fn lyrics_layers(&self, data: &NotchSettings) -> [Option<(&RgbaImage, f64)>; 2] {
        let Some(fade) = &self.lyrics_fade else {
            return [None, None];
        };
        let opacity = 0.55 * fade.opacity * (1.0 - data.media_blur_dark_overlay).max(0.2);
        let previous = if fade.mix < 1. {
            let old = if fade.from_previous_cover {
                &self.outgoing
            } else {
                &self.background
            };
            old.as_ref()
                .map(|bg| Self::lyrics_image(bg, fade.from_bright))
        } else {
            None
        };
        let mix = if previous.is_some() { fade.mix } else { 1. };
        [
            previous.map(|image| (image, opacity * (1. - mix))),
            self.lyrics_backdrop(data, false)
                .map(|image| (image, opacity * mix)),
        ]
    }

    pub fn animating(&self) -> bool {
        self.previous.is_some()
            || self.flag(ART_FLAG_FADING_IN)
            || self.exit_cover.is_some()
            || self.flag(ART_FLAG_PENDING_BLUR_MOVING)
            || self
                .lyrics_fade
                .as_ref()
                .is_some_and(|fade| fade.opacity < 1. || fade.mix < 1.)
    }

    pub fn elapsed(&self, now: f64) -> f64 {
        let elapsed = (now - self.started).max(0.0);
        if self.flag(ART_FLAG_FADING_IN) {
            // With no outgoing cover, begin the entrance as soon as pixels arrive.
            return (elapsed + COVER_OVERLAP_DELAY_MS).min(820.0);
        }
        if self.previous.is_none() {
            return 820.0;
        }
        elapsed.min(820.0)
    }

    pub fn trim_idle(&mut self) {
        if self.animating() {
            return;
        }
        self.previous = None;
        self.outgoing = None;
        self.exit_cover = None;
        self.pending_reply = None;
    }

    pub fn advance(&mut self, now: f64) -> f64 {
        if self
            .exit_cover
            .as_ref()
            .is_some_and(|exit| now - exit.started >= 320.0)
        {
            self.exit_cover = None;
        }
        if self
            .pending_blur_started
            .is_some_and(|start| now - start >= 300.0)
        {
            self.set_flag(ART_FLAG_PENDING_BLUR_MOVING, false);
        }
        let elapsed = self.elapsed(now);
        // Keep drawing a paused track until the incoming cover settles.
        if elapsed >= 820.0 {
            self.set_flag(ART_FLAG_FADING_IN, false);
            self.previous = None;
            self.outgoing = None;
            self.out_blur_start = (0.0, 0.0);
        }
        elapsed
    }
}

// MainWindow.Media.cs fades out over 560ms and starts the 600ms incoming
// quintic scale and cubic fade after a 220ms delay.
pub fn transition(elapsed: f64) -> ((f64, f64), (f64, f64)) {
    let incoming = 1.0 - progress(elapsed - COVER_OVERLAP_DELAY_MS, 600.0);
    let outgoing = progress(elapsed, 560.0);
    let angle = std::f64::consts::PI * progress(elapsed, 820.0);
    (
        (1.0 - outgoing.powi(3), 0.98 + 0.02 * angle.cos()),
        (1.0 - incoming.powi(3), 1.0 + 0.05 * incoming.powi(5)),
    )
}

#[derive(Clone)]
pub struct Request {
    smart: Option<Arc<SmartCropEngine>>,
    local: bool,
    fallback: Option<Vec<u8>>,
    generation: u64,
    properties: Option<GlobalSystemMediaTransportControlsSessionMediaProperties>,
    platform: MediaPlatform,
    browser: bool,
    topic: bool,
}

impl Request {
    fn new(generation: u64, snapshot: &MediaSnapshot) -> Self {
        Self {
            smart: None,
            local: snapshot.has_thumbnail && !snapshot.source_app_id.is_empty(),
            fallback: None,
            generation,
            properties: snapshot.properties.clone(),
            platform: MediaPlatform::parse(&snapshot.media_source),
            browser: snapshot.is_browser_session,
            topic: snapshot.artist.to_ascii_lowercase().ends_with(" - topic"),
        }
    }
}

type Reply = (u64, Option<RgbaImage>, Option<Backdrop>);

const IDLE_WORKER_TIMEOUT: Duration = Duration::from_secs(5);

struct LoaderState {
    pending: Option<Request>,
    worker_active: bool,
    closed: bool,
}

struct ActiveWorkerGuard<'a> {
    state: &'a Mutex<LoaderState>,
    armed: bool,
}

impl ActiveWorkerGuard<'_> {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ActiveWorkerGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.worker_active = false;
        }
    }
}

struct RoMtaGuard;

impl RoMtaGuard {
    fn enter() -> Result<Self> {
        // SAFETY: Balanced with `RoUninitialize` in `Drop` on the same worker thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for RoMtaGuard {
    fn drop(&mut self) {
        // SAFETY: Matches the successful `RoInitialize` call in `RoMtaGuard::enter`.
        unsafe { RoUninitialize() };
    }
}

pub struct Loader {
    download: Arc<Mutex<Option<Arc<DownloadRequest>>>>,
    state: Arc<Mutex<LoaderState>>,
    wake: watch::Sender<u64>,
    output: Arc<EventQueue<Reply>>,
    engine: Arc<MediaEngineHost>,
}

struct WorkerContext {
    state: Arc<Mutex<LoaderState>>,
    replies: Arc<EventQueue<Reply>>,
    engine: Arc<MediaEngineHost>,
    download: Arc<Mutex<Option<Arc<DownloadRequest>>>>,
}

impl Loader {
    #[allow(
        clippy::unnecessary_wraps,
        reason = "Preserves Loader::start Result signature while spawning the worker lazily on first artwork request"
    )]
    pub fn start(hwnd: isize, engine: Arc<MediaEngineHost>) -> Result<Self> {
        let (wake, _) = watch::channel(0u64);
        let output = Arc::new(EventQueue::new(4, hwnd, WM_VNOTCH_WAKE));
        let download = Arc::new(Mutex::new(None));
        let state = Arc::new(Mutex::new(LoaderState {
            pending: None,
            worker_active: false,
            closed: false,
        }));
        Ok(Self {
            download,
            state,
            wake,
            output,
            engine,
        })
    }

    fn spawn_worker(&self) {
        let wake_rx = self.wake.subscribe();
        let ctx = WorkerContext {
            state: Arc::clone(&self.state),
            replies: Arc::clone(&self.output),
            engine: Arc::clone(&self.engine),
            download: Arc::clone(&self.download),
        };
        if let Err(err) = std::thread::Builder::new()
            .name("preview-artwork".into())
            .stack_size(384 * 1024)
            .spawn(move || {
                if let Err(err) = worker(wake_rx, &ctx) {
                    super::media::report(format_args!("Artwork worker stopped: {err}"));
                }
            })
        {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.worker_active = false;
            super::media::report(format_args!("Artwork worker spawn: {err}"));
        }
    }

    pub fn send(&self, request: Option<Request>) {
        let mut active = self
            .download
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(job) = active.take() {
            job.cancel();
        }
        drop(active);
        let should_spawn = {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.pending = request;
            self.wake.send_modify(|seq| *seq = seq.wrapping_add(1));
            if guard.pending.is_some() && !guard.worker_active && !guard.closed {
                guard.worker_active = true;
                true
            } else {
                false
            }
        };
        if should_spawn {
            self.spawn_worker();
        }
    }

    pub fn drain(&self, cover: &mut Artwork, now: f64) {
        let mut replies = Vec::new();
        self.output.drain_into(&mut replies, 4);
        for reply in replies {
            cover.accept(reply, now);
        }
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.output.set_target_hwnd(0);
        let mut active = self
            .download
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(job) = active.take() {
            job.cancel();
        }
        drop(active);
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.closed = true;
        guard.pending = None;
        self.wake.send_modify(|seq| *seq = seq.wrapping_add(1));
    }
}

async fn local_image(request: &Request) -> Option<RgbaImage> {
    match tokio::time::timeout(Duration::from_secs(3), load(request)).await {
        Ok(Ok(value)) => value,
        Ok(Err(err)) => {
            super::media::report(format_args!("Local artwork unavailable: {err}"));
            None
        }
        Err(_) => {
            super::media::report(format_args!("Local artwork request timed out"));
            None
        }
    }
}

fn prepare_background(cover: &RgbaImage) -> Option<Backdrop> {
    match Backdrop::prepare(cover) {
        Ok(layer) => Some(layer),
        Err(err) => {
            super::media::report(format_args!("Media background: {err}"));
            None
        }
    }
}

fn next_worker_request_with_timeout(
    (runtime, timeout): (&tokio::runtime::Runtime, Duration),
    wake: &mut watch::Receiver<u64>,
    state: &Mutex<LoaderState>,
    active_guard: &mut ActiveWorkerGuard<'_>,
) -> Option<Request> {
    loop {
        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = wake.borrow_and_update();
        if guard.closed {
            guard.worker_active = false;
            active_guard.disarm();
            return None;
        }
        if let Some(request) = guard.pending.take() {
            return Some(request);
        }
        drop(guard);
        // Construct `tokio::time::timeout` inside the async block so `Sleep` sees
        // the shared Tokio reactor instead of panicking on a non-Tokio OS thread.
        let woken = runtime
            .block_on(async { tokio::time::timeout(timeout, wake.changed()).await })
            .is_ok_and(|res| res.is_ok());
        if woken {
            continue;
        }
        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.pending.is_none() || guard.closed {
            guard.worker_active = false;
            active_guard.disarm();
            return None;
        }
    }
}

fn next_worker_request(
    runtime: &tokio::runtime::Runtime,
    wake: &mut watch::Receiver<u64>,
    state: &Mutex<LoaderState>,
    active_guard: &mut ActiveWorkerGuard<'_>,
) -> Option<Request> {
    next_worker_request_with_timeout((runtime, IDLE_WORKER_TIMEOUT), wake, state, active_guard)
}

fn process_worker_request(
    runtime: &tokio::runtime::Runtime,
    wake: &watch::Receiver<u64>,
    ctx: &WorkerContext,
    request: &Request,
) {
    let mut image = runtime.block_on(local_image(request));
    if wake.has_changed().unwrap_or(true) {
        return;
    }
    if image.is_none() && request.fallback.is_some() {
        match fallback(&ctx.engine, wake, request, &ctx.download) {
            Ok(remote) => image = remote,
            Err(_) if wake.has_changed().unwrap_or(true) => return,
            Err(_) => super::media::report(format_args!("Remote artwork unavailable")),
        }
    }
    let background = image.as_ref().and_then(prepare_background);
    if wake.has_changed().unwrap_or(true) {
        return;
    }
    if let Err(err) = ctx.replies.push((request.generation, image, background)) {
        super::media::report(format_args!("Artwork queue: {err}"));
    }
}

fn worker(mut wake: watch::Receiver<u64>, ctx: &WorkerContext) -> Result<()> {
    let mut active_guard = ActiveWorkerGuard {
        state: &ctx.state,
        armed: true,
    };
    let runtime = vnotch_rust::sys::runtime::shared_tokio_runtime()?;
    let _ro = RoMtaGuard::enter()?;
    while let Some(request) = next_worker_request(runtime, &mut wake, &ctx.state, &mut active_guard)
    {
        process_worker_request(runtime, &wake, ctx, &request);
    }
    Ok(())
}

fn fallback(
    engine: &MediaEngineHost,
    wake: &watch::Receiver<u64>,
    request: &Request,
    active: &Mutex<Option<Arc<DownloadRequest>>>,
) -> Result<Option<RgbaImage>> {
    // The resolver and downloader enter the shared network runtime. Do not nest
    // their block_on calls inside the WinRT executor.
    let Some(payload) = &request.fallback else {
        return Ok(None);
    };
    let url = engine.resolve_fallback_artwork_url(payload)?;
    if url.is_empty() {
        return Ok(None);
    }
    let job = Arc::new(DownloadRequest::new(DownloadConfig {
        url,
        timeout_ms: 4000,
        max_bytes: 8 * 1024 * 1024,
    })?);
    {
        let mut slot = active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if wake.has_changed().unwrap_or(true) {
            return Ok(None);
        }
        *slot = Some(Arc::clone(&job));
    }
    let response = job.send();
    active
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    if wake.has_changed().unwrap_or(true) {
        return Ok(None);
    }
    decode_remote(response?, request)
}

fn decode_remote(bytes: Vec<u8>, request: &Request) -> Result<Option<RgbaImage>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode()?;
    let original = (image.width().try_into()?, image.height().try_into()?);
    let mut bgra = image.thumbnail(256, 256).into_rgba8();
    drop(image);
    // The catalog returns album art directly, without the Windows media card.
    if request.platform == MediaPlatform::Spotify {
        return Ok(Some(bgra));
    }
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    crop(bgra, request, original)
}

async fn load(request: &Request) -> Result<Option<RgbaImage>> {
    if !request.local {
        return Ok(None);
    }
    let Some(props) = &request.properties else {
        return Ok(None);
    };
    let stream = props.Thumbnail()?.OpenReadAsync()?.await?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?.await?;
    decode(&decoder, request).await
}

async fn decode(decoder: &BitmapDecoder, request: &Request) -> Result<Option<RgbaImage>> {
    let (w, h) = (decoder.PixelWidth()?, decoder.PixelHeight()?);
    let edge = w.max(h);
    if w == 0 || h == 0 || edge > 16384 {
        return Err("Invalid SMTC image dimensions".into());
    }
    // Bound both in-flight images even when a player provides a full-size poster.
    let dims = |size: u32| (size * edge.min(256) / edge).max(1);
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(dims(w))?;
    transform.SetScaledHeight(dims(h))?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .await?
        .DetachPixelData()?;
    let image = RgbaImage::from_raw(dims(w), dims(h), pixels.to_vec())
        .ok_or("Invalid SMTC image buffer")?;
    drop(pixels);
    crop(image, request, (i32::try_from(w)?, i32::try_from(h)?))
}

fn spotify_icon(source: &RgbaImage) -> bool {
    if source.width() != source.height() {
        return false;
    }
    let sample = imageops::resize(source, 32, 32, imageops::FilterType::Triangle);
    let mut green = 0;
    let mut background = 0;
    for pixel in sample.pixels() {
        let [blue, g, red, alpha] = pixel.0;
        if alpha < 32 || g.max(red).max(blue) < 48 {
            background += 1;
        } else if g >= 150 && red < 65 && (55..=135).contains(&blue) {
            green += 1;
        }
    }
    green > 240 && background > 100 && green + background >= 920
}

fn is_spotify_placeholder(source: &RgbaImage) -> Result<bool> {
    let width = i32::try_from(source.width())?;
    let height = i32::try_from(source.height())?;
    let input = ArtworkBoundsInput::unscaled(source, width, height, width * 4);
    Ok(spotify_icon(source) || detect_spotify_smtc_cover_bounds(input)?.is_some())
}

fn crop(
    mut source: RgbaImage,
    request: &Request,
    original: (i32, i32),
) -> Result<Option<RgbaImage>> {
    if request.platform == MediaPlatform::Spotify && is_spotify_placeholder(&source)? {
        return Ok(None);
    }
    if request.browser {
        let sample = imageops::resize(&source, 32, 32, imageops::FilterType::Triangle);
        if is_likely_browser_icon_bgra(&sample, original) {
            return Ok(None);
        }
    }
    if let Some((x, y, width, height)) = crop_bounds(&source, request)? {
        if width <= 0
            || height <= 0
            || x < 0
            || y < 0
            || u32::try_from(x + width)? > source.width()
            || u32::try_from(y + height)? > source.height()
        {
            return Err("Invalid artwork crop".into());
        }
        source = imageops::crop_imm(
            &source,
            x.try_into()?,
            y.try_into()?,
            width.try_into()?,
            height.try_into()?,
        )
        .to_image();
    }
    for pixel in source.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Some(source))
}

fn crop_bounds(source: &RgbaImage, request: &Request) -> Result<Option<(i32, i32, i32, i32)>> {
    let width = i32::try_from(source.width())?;
    let height = i32::try_from(source.height())?;
    let bounds = match request.platform {
        MediaPlatform::YouTubeMusic if width == height => None,
        MediaPlatform::Spotify
        | MediaPlatform::AppleMusic
        | MediaPlatform::Tidal
        | MediaPlatform::Deezer
        | MediaPlatform::SoundCloud
        | MediaPlatform::Bandcamp => None,
        _ => square_bounds(source, request, (width, height))?,
    };
    Ok(bounds)
}

fn square_bounds(
    source: &RgbaImage,
    request: &Request,
    (width, height): (i32, i32),
) -> Result<Option<(i32, i32, i32, i32)>> {
    let input = ArtworkBoundsInput::unscaled(source, width, height, width * 4);
    let inset = detect_any_frame(source, [width, height], [width, height])?;
    if inset.is_none() && !request.topic && (width - height).abs() * 50 < height {
        return Ok(None);
    }
    let content = detect_content_bounds_checked(input)?;
    let (x, y, width, height) = if let Some(rect) = inset {
        (rect.x, rect.y, rect.width, rect.height)
    } else if content.width * 100 < width * 95 || content.height * 100 < height * 95 {
        (content.x, content.y, content.width, content.height)
    } else {
        (0, 0, width, height)
    };
    let square = compute_square_crop_metrics(width, height);
    // A topic thumbnail or a framed album cover is deliberately centered.
    if inset.is_none()
        && request.platform != MediaPlatform::YouTubeMusic
        && !request.topic
        && let Some(engine) = &request.smart
    {
        match smart_bounds(engine, source, (x, y, width, height), square.size) {
            Ok(Some(rect)) => {
                return Ok(Some((x + rect.x, y + rect.y, rect.width, rect.height)));
            }
            Ok(None) => {}
            Err(err) => super::media::report(format_args!("Smart crop: {err}")),
        }
    }
    Ok(Some((x + square.x, y + square.y, square.size, square.size)))
}

fn smart_bounds(
    engine: &SmartCropEngine,
    image: &RgbaImage,
    (x, y, width, height): (i32, i32, i32, i32),
    size: i32,
) -> Result<Option<vnotch_core::imaging::CoreRect>> {
    use smartcrop::cache::CropRequestParams;
    use vnotch_core::imaging::artwork::artwork_fingerprint_fnv1a;
    let cropped;
    let pixels = if (u32::try_from(width)?, u32::try_from(height)?) == image.dimensions() {
        image
    } else {
        cropped = imageops::crop_imm(
            image,
            x.try_into()?,
            y.try_into()?,
            width.try_into()?,
            height.try_into()?,
        )
        .to_image();
        &cropped
    };
    let dims = [width, height];
    let fingerprint = artwork_fingerprint_fnv1a(pixels, dims, dims);
    Ok(engine.crop_bgra32(
        pixels,
        CropRequestParams {
            width,
            height,
            stride: width * 4,
            target_square_size: size,
            use_object_detection: true,
            mode: 0,
        },
        (fingerprint, None),
    )?)
}
