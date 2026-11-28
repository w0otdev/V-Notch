//! M10 (`media` + `lyrics`) C ABI 2.2 exports, PODs, and minimal frozen ABI 2.1 shims.

mod abi_v2;
mod legacy_shims;
mod pods;

pub use abi_v2::*;
pub use legacy_shims::*;
pub use pods::{
    VnArtworkBoundsRequest, VnArtworkBoundsResult, VnLyricLinePod, VnLyricWordPod,
    VnLyricsParseRequest, VnParsedLyricsWire, VnProgressTickPod, VnSubtitleFetchRequest,
    VnTogglePinRequest, VnTotpRequest,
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
        let core_bounds = detect_content_bounds(vnotch_core::media::artwork::ArtworkBoundsInput {
            pixels: &bgra,
            width: 4,
            height: 4,
            stride: 16,
            threshold: 24,
        });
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
            2,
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
}
