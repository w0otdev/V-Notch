//! M10 (`media` + `lyrics`) C ABI 2.2 exports and PODs.

mod abi_v2;
mod download_abi;
mod identity_abi;
pub use identity_abi::*;
mod pods;

pub use abi_v2::*;
pub use download_abi::*;
pub use pods::{
    VnArtworkBoundsRequest, VnArtworkBoundsResult, VnLogicalSessionChangeReq,
    VnProgressRenderEvalOut, VnProgressRenderEvalReq, VnProgressTickPod, VnSubtitleFetchRequest,
    VnTogglePinRequest, VnVolumeSessionMatchReq, VnVolumeSessionScoreReq,
};

#[cfg(test)]
mod tests {
    use std::mem::{align_of, size_of};
    use std::ptr::{null, null_mut};

    use vnotch_core::media::artwork::detect_content_bounds;

    use super::*;
    use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};

    #[test]
    fn abi_v2_pods_match_natural_sizes_and_alignment() {
        assert_eq!(size_of::<VnProgressTickPod>(), 24);
        assert_eq!(align_of::<VnProgressTickPod>(), 8);
        assert_eq!(size_of::<VnTogglePinRequest>(), 16);
        assert_eq!(size_of::<VnArtworkBoundsRequest>(), 48);
        assert_eq!(size_of::<VnArtworkBoundsResult>(), 16);
        assert_eq!(size_of::<VnSubtitleFetchRequest>(), 16);
        assert_eq!(size_of::<VnProgressRenderEvalReq>(), 72);
        assert_eq!(size_of::<VnProgressRenderEvalOut>(), 32);
        assert_eq!(size_of::<VnLogicalSessionChangeReq>(), 48);
    }

    #[test]
    fn media_engine_lifecycle_progress_and_pin() {
        let mut engine: i64 = 0;
        let cfg = br#"{"pinned_apps":["Spotify.exe"]}"#;
        let cfg_len = u32::try_from(cfg.len()).unwrap_or(0);
        assert_eq!(
            vn_media_engine_create(0, cfg.as_ptr(), cfg_len, &raw mut engine),
            VnStatus::Ok as i32
        );
        assert_ne!(engine, 0);

        let mut tick = VnProgressTickPod::default();
        assert_eq!(
            vn_media_engine_progress_tick(engine, 10_000_000, &raw mut tick),
            VnStatus::Ok as i32
        );
        assert_eq!(
            vn_media_engine_seek_notify(engine, 25_000_000, 10_000_000),
            VnStatus::Ok as i32
        );

        let key = b"Spotify.exe";
        let pin_req = VnTogglePinRequest {
            session_key_utf8: key.as_ptr(),
            key_len: u32::try_from(key.len()).unwrap_or(0),
            keep_on_change: 1,
            reserved: [0; 3],
        };
        let mut is_pinned: u8 = 0;
        assert_eq!(
            vn_media_engine_toggle_pin(engine, &raw const pin_req, &raw mut is_pinned),
            VnStatus::Ok as i32
        );
        assert_eq!(is_pinned, 1);
        assert_eq!(vn_media_engine_destroy(engine), VnStatus::Ok as i32);
    }

    #[test]
    fn media_engine_snapshot_and_error_guards() {
        let mut engine: i64 = 0;
        assert_eq!(
            vn_media_engine_create(0, null(), 0, &raw mut engine),
            VnStatus::Ok as i32
        );
        let mut snap = VnOwnedBytes::empty();
        assert_eq!(
            vn_media_engine_snapshot(engine, &raw mut snap),
            VnStatus::Ok as i32
        );
        assert!(!snap.ptr.is_null() && snap.len > 0);
        assert_eq!(vn_free_bytes(snap.ptr, snap.len), VnStatus::Ok as i32);
        assert_eq!(vn_media_engine_destroy(engine), VnStatus::Ok as i32);
        assert_eq!(vn_media_engine_destroy(engine), VnStatus::InvalidArg as i32);
        assert_eq!(
            vn_media_engine_create(0, null(), 4, &raw mut engine),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(
            vn_media_engine_snapshot(engine, null_mut()),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn lyrics_session_create_and_destroy_roundtrip() {
        let mut lyrics_h: i64 = 0;
        assert_eq!(
            vn_lyrics_session_create(0, 64, &raw mut lyrics_h),
            VnStatus::Ok as i32
        );
        assert_eq!(vn_lyrics_session_destroy(lyrics_h), VnStatus::Ok as i32);
    }

    fn make_4x4_box_bgra() -> Vec<u8> {
        let mut bgra = vec![0u8; 4 * 4 * 4];
        for y in 1..3 {
            for x in 1..3 {
                let idx = (y * 4 + x) * 4;
                bgra[idx..idx + 4].copy_from_slice(&[200, 200, 200, 255]);
            }
        }
        bgra
    }

    #[test]
    fn artwork_bounds_abi_v2_matches_core() {
        let bgra = make_4x4_box_bgra();
        let art_req = VnArtworkBoundsRequest {
            bgra_pixels: bgra.as_ptr(),
            scale_x: 1.0,
            scale_y: 1.0,
            pixels_len: i32::try_from(bgra.len()).unwrap_or(0),
            stride: 16,
            sw: 4,
            sh: 4,
            width: 4,
            height: 4,
        };
        let mut bounds = VnArtworkBoundsResult::default();
        assert_eq!(
            vn_media_artwork_detect_bounds(&raw const art_req, &raw mut bounds),
            VnStatus::Ok as i32
        );
        let core_bounds = detect_content_bounds(
            vnotch_core::media::artwork::ArtworkBoundsInput::unscaled(&bgra, 4, 4, 16),
        );
        assert_eq!(bounds.x, core_bounds.x);
        assert_eq!(bounds.y, core_bounds.y);
        assert_eq!(
            (bounds.w, bounds.h),
            (core_bounds.width, core_bounds.height)
        );
    }

    fn make_spotify_card_64() -> Vec<u8> {
        let mut card = vec![0u8; 64 * 64 * 4];
        for px in card.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[74, 68, 70, 255]);
        }
        for y in 6..49 {
            for x in 10..54 {
                let idx = (y * 64 + x) * 4;
                card[idx..idx + 4].copy_from_slice(&[20, 20, 220, 255]);
            }
        }
        for y in 52..59 {
            for x in 17..47 {
                let idx = (y * 64 + x) * 4;
                card[idx..idx + 4].copy_from_slice(&[245, 245, 245, 255]);
            }
        }
        card
    }

    #[test]
    fn spotify_cover_abi_v2_crops_logo_card_and_skips_clean_square() {
        let card = make_spotify_card_64();
        let req = VnArtworkBoundsRequest {
            bgra_pixels: card.as_ptr(),
            scale_x: 64.0 / 300.0,
            scale_y: 64.0 / 300.0,
            pixels_len: i32::try_from(card.len()).unwrap_or(0),
            stride: 64 * 4,
            sw: 64,
            sh: 64,
            width: 300,
            height: 300,
        };
        let mut bounds = VnArtworkBoundsResult::default();
        assert_eq!(
            vn_media_artwork_detect_spotify_cover(&raw const req, &raw mut bounds),
            VnStatus::Ok as i32
        );
        assert_eq!((bounds.x, bounds.y, bounds.w, bounds.h), (51, 30, 198, 198));

        let mut clean = vec![0u8; 64 * 64 * 4];
        for px in clean.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[60, 120, 200, 255]);
        }
        let clean_req = VnArtworkBoundsRequest {
            bgra_pixels: clean.as_ptr(),
            ..req
        };
        assert_eq!(
            vn_media_artwork_detect_spotify_cover(&raw const clean_req, &raw mut bounds),
            VnStatus::Ok as i32
        );
        assert_eq!(bounds, VnArtworkBoundsResult::default());
    }

    #[test]
    fn media_events_and_spotify_canvas_handles() {
        let mut evt_h: i64 = 0;
        assert_eq!(
            vn_media_events_create(0, &raw mut evt_h),
            VnStatus::Ok as i32
        );
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_media_events_drain(evt_h, 16, &raw mut out),
            VnStatus::Ok as i32
        );
        assert_eq!(vn_free_bytes(out.ptr, out.len), VnStatus::Ok as i32);
        assert_eq!(vn_media_events_destroy(evt_h), VnStatus::Ok as i32);

        let mut canvas_h: i64 = 0;
        assert_eq!(
            vn_spotify_canvas_create(0, null(), 0, &raw mut canvas_h),
            VnStatus::Ok as i32
        );
        assert_eq!(vn_spotify_canvas_clear_cache(canvas_h), VnStatus::Ok as i32);
        assert_eq!(vn_spotify_canvas_destroy(canvas_h), VnStatus::Ok as i32);
    }

    #[test]
    fn miri_safe_m10_abi_v2_wake_and_browser_inspection() {
        let mut sess = 0i64;
        assert_eq!(vn_media_events_create(0, &raw mut sess), 0);
        assert_eq!(vn_media_events_set_wake_hwnd(sess, 0x1234), 0);
        assert_eq!(
            vn_media_events_set_wake_hwnd(999_999, 0x1234),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(vn_media_events_destroy(sess), 0);

        let (mut eng, cfg) = (0i64, br#"{"enableBrowserUrlInspection":true}"#);
        assert_eq!(
            vn_media_engine_create(
                0,
                cfg.as_ptr(),
                u32::try_from(cfg.len()).unwrap_or(0),
                &raw mut eng
            ),
            0
        );
        assert_eq!(vn_media_engine_set_browser_url_inspection(eng, 0), 0);
        let mut snap = VnOwnedBytes::empty();
        assert_eq!(vn_media_engine_snapshot(eng, &raw mut snap), 0);
        // SAFETY: valid owned bytes from FFI export.
        let s = String::from_utf8_lossy(unsafe {
            std::slice::from_raw_parts(snap.ptr, snap.len as usize)
        })
        .into_owned();
        assert_eq!(vn_free_bytes(snap.ptr, snap.len), 0);
        assert!(
            s.contains("youtubeVideoId")
                && s.contains("playbackRate")
                && s.contains("isPictureInPicture")
        );
        assert!(s.contains("isIndeterminate") && s.contains("isMetadataPending"));
        assert_eq!(vn_media_engine_destroy(eng), 0);
    }

    #[test]
    fn miri_safe_m10_abi_v2_youtube_id_and_aliases() {
        let url = b"https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        let mut vid = VnOwnedBytes::empty();
        assert_eq!(
            vn_media_try_get_youtube_video_id_v2(
                url.as_ptr(),
                u32::try_from(url.len()).unwrap_or(0),
                2,
                &raw mut vid
            ),
            0
        );
        // SAFETY: valid owned bytes from FFI export.
        let id = String::from_utf8_lossy(unsafe {
            std::slice::from_raw_parts(vid.ptr, vid.len as usize)
        })
        .into_owned();
        assert_eq!(id, "dQw4w9WgXcQ");
        assert_eq!(vn_free_bytes(vid.ptr, vid.len), 0);
    }

    #[test]
    fn miri_safe_m10_abi_v2_volume_score_and_candidates() {
        let req = VnVolumeSessionScoreReq {
            pid: 42,
            last_pid: 42,
            state: 1,
            process_match: 1,
            metadata_match: 1,
            same_source: 1,
            same_session: 1,
        };
        let mut score = 0.0f64;
        assert_eq!(
            vn_media_session_volume_compute_score_v2(&raw const req, &raw mut score),
            0
        );
        assert!((score - 11_900.0).abs() < 1e-6);

        let src = b"Spotify.exe";
        let mut cands = VnOwnedBytes::empty();
        assert_eq!(
            vn_media_session_volume_get_process_name_candidates_v2(
                src.as_ptr(),
                11,
                &raw mut cands
            ),
            0
        );
        assert!(cands.len > 0 && vn_free_bytes(cands.ptr, cands.len) == 0);
    }

    #[test]
    fn miri_safe_m10_abi_v2_volume_matching_helpers() {
        let m_req = VnVolumeSessionMatchReq {
            display_name_utf8: b"Spotify".as_ptr(),
            session_id_utf8: b"Spotify.exe|1".as_ptr(),
            instance_id_utf8: b"inst".as_ptr(),
            source_app_id_utf8: b"Spotify.exe".as_ptr(),
            display_len: 7,
            session_len: 13,
            instance_len: 4,
            source_len: 11,
        };
        let mut matched = 0u8;
        assert_eq!(
            vn_media_session_volume_matches_source_v2(&raw const m_req, &raw mut matched),
            0
        );
        assert_eq!(matched, 1);
    }

    #[test]
    fn miri_safe_m10_progress_render_and_browser_helpers() {
        let mut clamped = 0i64;
        assert_eq!(
            vn_media_progress_clamp_seek_v2(1_000_000_000, 1_000_000_000, &raw mut clamped),
            0
        );
        assert_eq!(clamped, 985_000_000);

        let mut is_browser = 0u8;
        assert_eq!(
            vn_media_is_browser_progress_source_v2(
                0,
                b"Helium.exe".as_ptr(),
                10,
                &raw mut is_browser
            ),
            0
        );
        assert_eq!(is_browser, 1);

        let eval_req = VnProgressRenderEvalReq {
            display_ratio: 0.3,
            raw_target_ratio: 0.296,
            duration_ticks: 1_000_000_000,
            render_now_ticks: 50_000_000,
            suppress_seek_until_ticks: 90_000_000,
            state: 2,
            flags: 12,
            ..VnProgressRenderEvalReq::default()
        };
        let mut eval_out = VnProgressRenderEvalOut::default();
        assert_eq!(
            vn_media_progress_eval_render_v2(&raw const eval_req, &raw mut eval_out),
            0
        );
        assert_eq!(eval_out.action, 0);
        assert!((eval_out.next_display_ratio - 0.296).abs() < 1e-6);
    }
}
