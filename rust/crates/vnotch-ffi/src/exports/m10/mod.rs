//! M10 (`media` + `lyrics`) C ABI 2.2 exports, PODs, and minimal frozen ABI 2.1 shims.

mod abi_v2;
mod legacy_shims;
mod pods;

pub use abi_v2::*;
pub use legacy_shims::*;
pub use pods::{
    VnArtworkBoundsRequest, VnArtworkBoundsResult, VnLyricLinePod, VnLyricWordPod,
    VnLyricsParseRequest, VnParsedLyricsWire, VnProgressTickPod, VnSubtitleFetchRequest,
    VnTogglePinRequest, VnTotpRequest, VnVolumeSessionMatchReq, VnVolumeSessionScoreReq,
    VnVolumeUtf8PairReq,
};

#[cfg(test)]
mod tests {
    use std::mem::{align_of, size_of};
    use std::ptr::{null, null_mut};

    use vnotch_core::lyrics::LyricFormatKind;
    use vnotch_core::media::artwork::detect_content_bounds;

    use super::*;
    use crate::abi::{VnOwnedBytes, VnStatus, vn_free_bytes};

    #[test]
    fn abi_v2_pods_match_natural_sizes_and_alignment() {
        assert_eq!(size_of::<VnProgressTickPod>(), 24);
        assert_eq!(align_of::<VnProgressTickPod>(), 8);
        assert_eq!(size_of::<VnLyricWordPod>(), 24);
        assert_eq!(size_of::<VnLyricLinePod>(), 24);
        assert_eq!(size_of::<VnTogglePinRequest>(), 16);
        assert_eq!(size_of::<VnArtworkBoundsRequest>(), 48);
        assert_eq!(size_of::<VnArtworkBoundsResult>(), 16);
        assert_eq!(size_of::<VnSubtitleFetchRequest>(), 16);
        assert_eq!(size_of::<VnLyricsParseRequest>(), 24);
        assert_eq!(size_of::<VnTotpRequest>(), 24);
        assert_eq!(size_of::<VnLyricWordLegacy>(), 24);
        assert_eq!(size_of::<VnLyricLineLegacy>(), 24);
        assert_eq!(size_of::<VnYoutubeJsonRowLegacy>(), 52);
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
    fn lyrics_session_parse_blob_and_krc_roundtrip() {
        let mut lyrics_h: i64 = 0;
        assert_eq!(
            vn_lyrics_session_create(0, 64, &raw mut lyrics_h),
            VnStatus::Ok as i32
        );
        let lrc = b"[00:01.00]Hello\n[00:02.50]World\n";
        let req = VnLyricsParseRequest {
            bytes: lrc.as_ptr(),
            len: u32::try_from(lrc.len()).unwrap_or(0),
            kind: LyricFormatKind::Lrc as i32,
            encoding: 0,
            reserved: 0,
        };
        let mut out = VnOwnedBytes::empty();
        assert_eq!(
            vn_lyrics_parse_blob(&raw const req, &raw mut out),
            VnStatus::Ok as i32
        );
        // SAFETY: `vn_lyrics_parse_blob` guarantees `out.ptr` points to `out.len` valid bytes.
        let slice = unsafe { std::slice::from_raw_parts(out.ptr, out.len as usize) };
        let decoded = postcard::from_bytes::<VnParsedLyricsWire>(slice);
        assert!(decoded.is_ok());
        if let Ok(wire) = decoded {
            assert_eq!(wire.lines.len(), 2);
            assert!(wire.text_utf8.contains("Hello"));
        }
        assert_eq!(vn_free_bytes(out.ptr, out.len), VnStatus::Ok as i32);
        assert_eq!(vn_lyrics_session_destroy(lyrics_h), VnStatus::Ok as i32);
        assert_eq!(
            vn_lyrics_decode_krc(null(), 4, &raw mut out),
            VnStatus::InvalidArg as i32
        );
    }

    #[test]
    fn spotify_totp_abi_v2_roundtrip() {
        let secret = b"12345678901234567890";
        let req = VnTotpRequest {
            secret: secret.as_ptr(),
            timestamp_ms: 59_000,
            secret_len: u32::try_from(secret.len()).unwrap_or(0),
            reserved: 0,
        };
        let mut digits = [0u8; 6];
        let mut out_len = 0u32;
        assert_eq!(
            vn_spotify_totp_generate(&raw const req, digits.as_mut_ptr(), 4, &raw mut out_len),
            VnStatus::BufferTooSmall as i32
        );
        assert_eq!(out_len, 6);
        assert_eq!(
            vn_spotify_totp_generate(&raw const req, digits.as_mut_ptr(), 6, &raw mut out_len),
            VnStatus::Ok as i32
        );
        assert_eq!(&digits, b"287082");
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

    #[test]
    fn legacy_abi21_lyrics_parse_roundtrip() {
        let lrc = "[00:01.00]🎵Song\n".as_bytes();
        let mut handle: i64 = 0;
        let mut lines: *const VnLyricLineLegacy = null();
        let mut count: i32 = 0;
        let mut words: *const VnLyricWordLegacy = null();
        let mut text: *const u16 = null();
        let status = vn_lyrics_parse(
            lrc.as_ptr(),
            i32::try_from(lrc.len()).unwrap_or(0),
            0,
            LyricFormatKind::Lrc as i32,
            &raw mut handle,
            &raw mut lines,
            &raw mut count,
            &raw mut words,
            &raw mut text,
        );
        assert_eq!(status, VnStatus::Ok as i32);
        assert_eq!(count, 1);
        // SAFETY: `vn_lyrics_parse` keeps `handle` alive in `PARSED_LYRICS_BLOBS` until `vn_lyrics_parsed_close`.
        let first_line = unsafe { lines.read_unaligned() };
        assert_eq!(usize::try_from(first_line.length).unwrap_or(0), 6);
        assert_eq!(vn_lyrics_parsed_close(handle), VnStatus::Ok as i32);
    }

    #[test]
    fn legacy_abi21_youtube_parse_roundtrip() {
        let json3 = br#"{"events":[{"tStartMs":1000,"dDurationMs":2000,"segs":[{"utf8":"Hi"}]}]}"#;
        let mut yt_h: i64 = 0;
        let mut yt_rows: *const VnYoutubeJsonRowLegacy = null();
        let mut yt_count: i32 = 0;
        let mut yt_chars: *const u16 = null();
        let mut has_coll: u8 = 0;
        let status = vn_youtube_parse_utf8(
            json3.as_ptr(),
            i32::try_from(json3.len()).unwrap_or(0),
            6,
            null(),
            0,
            &raw mut yt_h,
            &raw mut yt_rows,
            &raw mut yt_count,
            &raw mut yt_chars,
            &raw mut has_coll,
        );
        assert_eq!(status, VnStatus::Ok as i32);
        assert_eq!(yt_count, 1);
        assert_eq!(vn_youtube_parsed_close(yt_h), VnStatus::Ok as i32);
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
    fn legacy_artwork_dark_bars_and_scale() {
        let mut bgra = vec![0u8; 16 * 16 * 4];
        for y in 3..13 {
            for x in 0..16 {
                let idx = (y * 16 + x) * 4;
                bgra[idx..idx + 4].copy_from_slice(&[200, 200, 200, 255]);
            }
        }
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        let len = i32::try_from(bgra.len()).unwrap_or(0);
        let status = vn_media_artwork_detect_content_bounds(
            bgra.as_ptr(),
            len,
            64,
            16,
            16,
            32,
            32,
            0.5,
            0.5,
            &raw mut x,
            &raw mut y,
            &raw mut w,
            &raw mut h,
        );
        assert_eq!(status, VnStatus::Ok as i32);
        assert_eq!((x, y, w, h), (0, 6, 32, 20));
    }

    #[test]
    fn legacy_artwork_square_crop_zoom() {
        let (mut aspect, mut sq, mut cx, mut cy) = (0.0f64, 0, 0, 0);
        let st = vn_media_artwork_compute_square_crop_metrics(
            100,
            200,
            &raw mut aspect,
            &raw mut sq,
            &raw mut cx,
            &raw mut cy,
        );
        assert_eq!(st, VnStatus::Ok as i32);
        assert!((aspect - 0.5).abs() < 1e-9);
        assert_eq!(sq, 97);
    }

    #[test]
    fn legacy_youtube_piped_invidious_and_oembed_parse() {
        let cases: &[(i32, &[u8])] = &[
            (
                1,
                br#"{"items":[{"url":"/watch?v=dQw4w9WgXcQ","title":"Never","uploaderName":"Rick","duration":212}]}"#,
            ),
            (
                2,
                br#"[{"videoId":"dQw4w9WgXcQ","title":"Never","author":"Rick","lengthSeconds":212}]"#,
            ),
            (3, br#"{"title":"Never","author_name":"Rick"}"#),
        ];
        let exp: Vec<u16> = "Never".encode_utf16().collect();
        for &(kind, json) in cases {
            let (mut h, mut count, mut has_coll) = (0i64, 0i32, 0u8);
            let mut rows: *const VnYoutubeJsonRowLegacy = null();
            let mut chars: *const u16 = null();
            assert_eq!(
                vn_youtube_parse_utf8(
                    json.as_ptr(),
                    i32::try_from(json.len()).unwrap_or(0),
                    kind,
                    exp.as_ptr(),
                    i32::try_from(exp.len()).unwrap_or(0),
                    &raw mut h,
                    &raw mut rows,
                    &raw mut count,
                    &raw mut chars,
                    &raw mut has_coll,
                ),
                VnStatus::Ok as i32
            );
            assert_eq!(count, 1, "expected 1 row for kind {kind}");
            assert_eq!(vn_youtube_parsed_close(h), VnStatus::Ok as i32);
        }
    }

    #[repr(C, packed)]
    struct SolverInputsPacked {
        start_time_ticks: i64,
        end_time_ticks: i64,
        max_seek_time_ticks: i64,
        position_ticks: i64,
        last_updated_utc_ticks: i64,
        last_updated_offset_ticks: i64,
        is_initial_or_big_change: u8,
        is_new_track: u8,
        is_browser_timeline_track: u8,
        is_live_timeline: u8,
        is_playing: u8,
        playback_rate: f64,
        now_utc_ticks: i64,
        now_offset_ticks: i64,
    }

    #[repr(C, packed)]
    #[derive(Default)]
    struct SolverOutputPacked {
        position_ticks: i64,
        duration_ticks: i64,
        last_updated_utc_ticks: i64,
        last_updated_offset_ticks: i64,
        is_indeterminate: u8,
    }

    #[test]
    fn legacy_timeline_solver_preserves_last_updated_utc_ticks() {
        let expected_utc = 638_700_000_000_000_000_i64;
        let input = SolverInputsPacked {
            start_time_ticks: 0,
            end_time_ticks: 200_000_000,
            max_seek_time_ticks: 0,
            position_ticks: 10_000_000,
            last_updated_utc_ticks: expected_utc,
            last_updated_offset_ticks: 36_000_000_000,
            is_initial_or_big_change: 0,
            is_new_track: 0,
            is_browser_timeline_track: 0,
            is_live_timeline: 0,
            is_playing: 1,
            playback_rate: 1.0,
            now_utc_ticks: expected_utc + 500_000,
            now_offset_ticks: 36_000_000_000,
        };
        let mut out = SolverOutputPacked::default();
        assert_eq!(
            vn_timeline_solver_solve((&raw const input).cast(), (&raw mut out).cast()),
            VnStatus::Ok as i32
        );
        let out_utc = out.last_updated_utc_ticks;
        let out_dur = out.duration_ticks;
        assert_eq!(out_utc, expected_utc);
        assert_eq!(out_dur, 200_000_000);
    }

    #[test]
    fn legacy_youtube_caption_tracks_kind5_packing() {
        let json = br#"{"captions":{"playerCaptionsTracklistRenderer":{"captionTracks":[{"baseUrl":"https://www.youtube.com/api/timedtext?v=abc&lang=en","languageCode":"en","vssId":".en"},{"baseUrl":"https://www.youtube.com/api/timedtext?v=abc&lang=ja","languageCode":"ja","vssId":"a.ja","kind":"asr"}]}}}"#;
        let (mut h, mut count, mut has_coll) = (0i64, 0i32, 0u8);
        let (mut rows, mut chars) = (null::<VnYoutubeJsonRowLegacy>(), null::<u16>());
        let st = vn_youtube_parse_utf8(
            json.as_ptr(),
            i32::try_from(json.len()).unwrap_or(0),
            5,
            null(),
            0,
            &raw mut h,
            &raw mut rows,
            &raw mut count,
            &raw mut chars,
            &raw mut has_coll,
        );
        assert_eq!(st, VnStatus::Ok as i32);
        assert_eq!((count, has_coll), (2, 1));
        // SAFETY: `vn_youtube_parse_utf8` populated 2 rows and valid UTF-16 pool until close.
        let (r0, r1) = unsafe { (rows.read_unaligned(), rows.add(1).read_unaligned()) };
        let read_f = |r: VnYoutubeJsonRowLegacy, i: usize| -> String {
            let (off, len) = (
                usize::try_from(r.offset[i]).unwrap_or(0),
                usize::try_from(r.length[i]).unwrap_or(0),
            );
            // SAFETY: Valid offsets inside `chars`.
            let s = unsafe { std::slice::from_raw_parts(chars.add(off), len) };
            String::from_utf16_lossy(s)
        };
        assert_eq!(
            (read_f(r0, 2), read_f(r0, 3), read_f(r0, 4), r0.flags),
            ("en".into(), ".en".into(), String::new(), 0)
        );
        assert_eq!(
            (read_f(r1, 2), read_f(r1, 3), read_f(r1, 4), r1.flags),
            ("ja".into(), "a.ja".into(), String::new(), 1)
        );
        assert_eq!(vn_youtube_parsed_close(h), VnStatus::Ok as i32);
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

        let mut aliases = VnOwnedBytes::empty();
        assert_eq!(
            vn_media_session_volume_process_aliases_v2(&raw mut aliases),
            0
        );
        assert!(aliases.len > 10 && vn_free_bytes(aliases.ptr, aliases.len) == 0);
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
    fn miri_safe_m10_abi_v2_volume_exe_and_token_helpers() {
        let mut matched = 0u8;
        let pair = VnVolumeUtf8PairReq {
            first_utf8: b"path\\Spotify.exe|0".as_ptr(),
            second_utf8: b"Spotify".as_ptr(),
            first_len: 18,
            second_len: 7,
        };
        assert_eq!(
            vn_media_session_volume_matches_executable_v2(&raw const pair, &raw mut matched),
            0
        );
        assert_eq!(matched, 1);
        let tok_pair = VnVolumeUtf8PairReq {
            first_utf8: b"Spotify Music".as_ptr(),
            second_utf8: b"Spotify".as_ptr(),
            first_len: 13,
            second_len: 7,
        };
        assert_eq!(
            vn_media_session_volume_contains_source_token_v2(&raw const tok_pair, &raw mut matched),
            0
        );
        assert_eq!(matched, 1);
    }
}
