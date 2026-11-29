//! Frozen ABI 2.1 legacy `vn_youtube_*`, `vn_media_*`, `vn_session_*`, `vn_timeline_*`,
//! `vn_progress_engine_*`, `vn_browser_media_*`, and `vn_spotify_canvas_build_request` shims.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim"
)]

use std::ptr::{copy_nonoverlapping, null};

use vnotch_core::foundation::catalog_match::{
    FormatSpotifyArtistsInput, media_metadata_format_spotify_artists,
};
use vnotch_core::lyrics::normalize_cue_text;
use vnotch_core::lyrics::parser::clamp_youtube_xml_timestamp;
use vnotch_core::media::artwork::{
    ArtworkBoundsInput, compute_square_crop_metrics, detect_content_bounds,
};
use vnotch_core::media::heuristics::{resolve_source_cache_capacity, source_cache_should_evict};
use vnotch_core::media::platform::{MediaPlatform, extract_title_from_window};
use vnotch_core::media::policy::{
    CarryYouTubeSourceInput, YouTubeAdEvalInputs, YouTubeJunkEvalInput, eval_likely_youtube_ad,
    eval_youtube_junk_metadata, should_carry_youtube_source,
};
use vnotch_core::media::progress::{
    PredictPositionParams, ProgressState, RewindDecisionInput, TICKS_PER_SECOND,
    TimelinePositionSolver, TimelineSolveTicksInput, clamp_position, did_duration_change,
    normalize_playback_rate, predict_position, smooth_correction,
};
use vnotch_core::media::session::{
    SessionScoreInputs, SessionSwitchInputs, VolumeSessionScoreInput, compute_volume_session_score,
    score_session, should_hold_current_session, volume_session_matches_source,
};
use vnotch_core::media::youtube::{
    YoutubeParseKind, determine_is_auto_generated, extract_youtube_video_id_with_mode,
    parse_youtube_payload_with_expected,
};

use super::super::pods::{ensure_out_ptr, read_bytes, read_utf8, to_status, write_out};
use super::lyrics::{read_u16_slice, write_u16_buf};
use crate::abi::{VnStatus, ffi_guard};
use crate::handles::HandleRegistry;

/// Packed ABI 2.1 legacy `YouTube` parse row (`52` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct VnYoutubeJsonRowLegacy {
    /// UTF-16 character arena offsets per column.
    pub offset: [i32; 5],
    /// UTF-16 character arena lengths per column.
    pub length: [i32; 5],
    /// Timestamp or duration value in `.NET` ticks / seconds.
    pub ticks: i64,
    /// Row discriminant flags (`0`/`1`).
    pub flags: i32,
}
const _: () = assert!(core::mem::size_of::<VnYoutubeJsonRowLegacy>() == 52);

struct YoutubeParsedBlob {
    rows: Vec<VnYoutubeJsonRowLegacy>,
    chars_u16: Vec<u16>,
}

struct TitleWatchEntry {
    source_app: parking_lot::Mutex<String>,
}

static YOUTUBE_PARSED_BLOBS: HandleRegistry<YoutubeParsedBlob> = HandleRegistry::new();
static TITLE_WATCHES: HandleRegistry<TitleWatchEntry> = HandleRegistry::new();

fn push_u16_field(arena: &mut Vec<u16>, text: &str) -> (i32, i32) {
    if text.is_empty() {
        return (0, 0);
    }
    let off = arena.len();
    arena.extend(text.encode_utf16());
    let len = arena.len() - off;
    (
        i32::try_from(off).unwrap_or(0),
        i32::try_from(len).unwrap_or(0),
    )
}

/// Legacy ABI 2.1 `vn_youtube_parse_utf8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_parse_utf8(
    bytes: *const u8,
    length: i32,
    kind: i32,
    expected: *const u16,
    expected_length: i32,
    out_handle: *mut i64,
    out_rows: *mut *const VnYoutubeJsonRowLegacy,
    out_count: *mut i32,
    out_characters: *mut *const u16,
    out_has_collection: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        ensure_out_ptr(out_rows)?;
        ensure_out_ptr(out_count)?;
        ensure_out_ptr(out_characters)?;
        ensure_out_ptr(out_has_collection)?;
        let len_u32 = u32::try_from(length).map_err(|_| VnStatus::InvalidArg)?;
        if len_u32 as usize > 2 * 1024 * 1024 {
            return Err(VnStatus::InvalidArg);
        }
        let parsed_kind = YoutubeParseKind::from_raw(kind).ok_or(VnStatus::InvalidArg)?;
        let raw = read_utf8(bytes, len_u32)?;
        let exp = read_u16_slice(expected, expected_length)?;
        let parsed =
            parse_youtube_payload_with_expected(parsed_kind, raw, &exp).map_err(to_status)?;
        let blob = build_youtube_blob(&parsed);
        publish_youtube_blob(
            blob,
            u8::from(parsed.has_collection || !parsed.rows.is_empty()),
            (out_handle, out_count, out_has_collection),
            (out_rows, out_characters),
        )
    })
}

fn publish_youtube_blob(
    blob: YoutubeParsedBlob,
    has_coll: u8,
    scalars: (*mut i64, *mut i32, *mut u8),
    ptrs: (*mut *const VnYoutubeJsonRowLegacy, *mut *const u16),
) -> Result<(), VnStatus> {
    let count_i32 = i32::try_from(blob.rows.len()).map_err(|_| VnStatus::LimitExceeded)?;
    let handle = YOUTUBE_PARSED_BLOBS.insert(blob).map_err(to_status)?;
    let lease = YOUTUBE_PARSED_BLOBS.acquire(handle).ok_or(VnStatus::Fail)?;
    write_out(scalars.0, handle)?;
    write_out(scalars.1, count_i32)?;
    write_out(scalars.2, has_coll)?;
    write_out(
        ptrs.0,
        if lease.rows.is_empty() {
            null()
        } else {
            lease.rows.as_ptr()
        },
    )?;
    write_out(
        ptrs.1,
        if lease.chars_u16.is_empty() {
            null()
        } else {
            lease.chars_u16.as_ptr()
        },
    )
}

fn build_youtube_blob(
    parsed: &vnotch_core::media::youtube::YoutubeParsedPayload,
) -> YoutubeParsedBlob {
    if !parsed.rows.is_empty() {
        return push_youtube_rows_u16(&parsed.rows);
    }
    let mut chars_u16 = Vec::new();
    let mut rows = Vec::new();
    for v in &parsed.videos {
        let f0 = push_u16_field(&mut chars_u16, &v.video_id);
        let f1 = push_u16_field(&mut chars_u16, &v.title);
        let f2 = push_u16_field(&mut chars_u16, &v.channel_title);
        let f3 = push_u16_field(&mut chars_u16, &v.thumbnail_url);
        rows.push(VnYoutubeJsonRowLegacy {
            offset: [f0.0, f1.0, f2.0, f3.0, 0],
            length: [f0.1, f1.1, f2.1, f3.1, 0],
            ticks: v.duration_seconds,
            flags: i32::from(v.is_live),
        });
    }
    for t in &parsed.subtitle_tracks {
        let name_or_lang = if t.name.is_empty() {
            &t.language_code
        } else {
            &t.name
        };
        let f0 = push_u16_field(&mut chars_u16, &t.base_url);
        let f1 = push_u16_field(&mut chars_u16, &t.language_code);
        let f2 = push_u16_field(&mut chars_u16, name_or_lang);
        let f3 = push_u16_field(&mut chars_u16, &t.vss_id);
        rows.push(VnYoutubeJsonRowLegacy {
            offset: [f0.0, f1.0, f2.0, f3.0, 0],
            length: [f0.1, f1.1, f2.1, f3.1, 0],
            ticks: 0,
            flags: i32::from(t.is_auto_generated),
        });
    }
    YoutubeParsedBlob { rows, chars_u16 }
}

fn push_youtube_rows_u16(
    src_rows: &[vnotch_core::media::youtube::YoutubeJsonRow],
) -> YoutubeParsedBlob {
    let mut chars_u16 = Vec::new();
    let mut rows = Vec::with_capacity(src_rows.len());
    for r in src_rows {
        let f0 = push_u16_field(&mut chars_u16, &r.fields[0]);
        let f1 = push_u16_field(&mut chars_u16, &r.fields[1]);
        let f2 = push_u16_field(&mut chars_u16, &r.fields[2]);
        let f3 = push_u16_field(&mut chars_u16, &r.fields[3]);
        let f4 = push_u16_field(&mut chars_u16, &r.fields[4]);
        rows.push(VnYoutubeJsonRowLegacy {
            offset: [f0.0, f1.0, f2.0, f3.0, f4.0],
            length: [f0.1, f1.1, f2.1, f3.1, f4.1],
            ticks: r.ticks,
            flags: r.flags,
        });
    }
    YoutubeParsedBlob { rows, chars_u16 }
}

/// Legacy ABI 2.1 `vn_youtube_parsed_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_parsed_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if handle <= 0 || !YOUTUBE_PARSED_BLOBS.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_youtube_subtitle_normalize_cue_text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_subtitle_normalize_cue_text(
    raw_text: *const u16,
    raw_len: i32,
    strip_xml_tags: u8,
    out_buf: *mut u16,
    out_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(raw_text, raw_len)?;
        let norm = normalize_cue_text(&s, strip_xml_tags != 0);
        write_u16_buf(&norm, out_buf, out_cap, out_written)
    })
}

/// Legacy ABI 2.1 `vn_youtube_subtitle_clamp_timestamp_ticks`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_subtitle_clamp_timestamp_ticks(
    raw_ms: i64,
    raw_seconds: f64,
    use_seconds: u8,
    out_ticks: *mut i64,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ticks)?;
        ensure_out_ptr(out_valid)?;
        if let Some(ticks) = clamp_youtube_xml_timestamp(raw_ms, raw_seconds, use_seconds != 0) {
            write_out(out_ticks, ticks)?;
            write_out(out_valid, 1)
        } else {
            write_out(out_ticks, 0)?;
            write_out(out_valid, 0)
        }
    })
}

/// Legacy ABI 2.1 `vn_youtube_subtitle_determine_is_auto_generated`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_subtitle_determine_is_auto_generated(
    kind: *const u16,
    kind_len: i32,
    vss_id: *const u16,
    vss_id_len: i32,
    base_url: *const u16,
    base_url_len: i32,
    name: *const u16,
    name_len: i32,
    json_is_auto: u8,
    json_is_asr: u8,
    out_is_auto: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_auto)?;
        let k = read_u16_slice(kind, kind_len)?;
        let v = read_u16_slice(vss_id, vss_id_len)?;
        let u = read_u16_slice(base_url, base_url_len)?;
        let n = read_u16_slice(name, name_len)?;
        let is_auto = json_is_auto != 0
            || json_is_asr != 0
            || u.contains("kind=asr")
            || determine_is_auto_generated(&k, &n, &v);
        write_out(out_is_auto, u8::from(is_auto))
    })
}

/// Legacy ABI 2.1 `vn_media_metadata_extract_youtube_video_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_metadata_extract_youtube_video_id(
    input: *const u16,
    input_len: i32,
    mode: u8,
    out_start: *mut i32,
    out_len: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_start)?;
        ensure_out_ptr(out_len)?;
        ensure_out_ptr(out_found)?;
        let text = read_u16_slice(input, input_len)?;
        if let Some(id) = extract_youtube_video_id_with_mode(&text, i32::from(mode))
            && let Some(byte_off) = text.find(&id)
        {
            let u16_off = text[..byte_off].encode_utf16().count();
            let u16_len = id.encode_utf16().count();
            write_out(out_start, i32::try_from(u16_off).unwrap_or(0))?;
            write_out(out_len, i32::try_from(u16_len).unwrap_or(0))?;
            return write_out(out_found, 1);
        }
        write_out(out_start, 0)?;
        write_out(out_len, 0)?;
        write_out(out_found, 0)
    })
}

/// Legacy ABI 2.1 `vn_media_metadata_format_spotify_artists`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_metadata_format_spotify_artists(
    raw_artist: *const u16,
    raw_artist_len: i32,
    primary_artist: *const u16,
    primary_artist_len: i32,
    cand_title: *const u16,
    cand_title_len: i32,
    exp_title: *const u16,
    exp_title_len: i32,
    cand_dur_ms: i64,
    exp_dur_ms: i64,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_score)?;
        let ra = read_u16_slice(raw_artist, raw_artist_len)?;
        let pa = read_u16_slice(primary_artist, primary_artist_len)?;
        let ct = read_u16_slice(cand_title, cand_title_len)?;
        let et = read_u16_slice(exp_title, exp_title_len)?;
        if let Some((formatted, score)) =
            media_metadata_format_spotify_artists(&FormatSpotifyArtistsInput {
                raw_artist: &ra,
                primary_artist: &pa,
                cand_title: &ct,
                exp_title: &et,
                cand_dur_ms,
                exp_dur_ms,
            })
        {
            write_out(out_score, score)?;
            write_u16_buf(&formatted, out_buf, out_cap, out_len)
        } else {
            write_out(out_score, 0)?;
            write_u16_buf("", out_buf, out_cap, out_len)
        }
    })
}

/// Legacy ABI 2.1 `vn_media_title_watch_create`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_title_watch_create(_signal: isize, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        let h = TITLE_WATCHES
            .insert(TitleWatchEntry {
                source_app: parking_lot::Mutex::new(String::new()),
            })
            .map_err(to_status)?;
        write_out(out_handle, h)
    })
}

/// Legacy ABI 2.1 `vn_media_title_watch_set_source`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_title_watch_set_source(
    handle: i64,
    source_app: *const u16,
    source_app_len: i32,
    out_active: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_active)?;
        let entry = TITLE_WATCHES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let app = read_u16_slice(source_app, source_app_len)?;
        let plat = MediaPlatform::parse(&app);
        let active = !app.trim().is_empty()
            && (plat != MediaPlatform::Unknown
                || vnotch_core::media::platform::is_browser_app(&app));
        *entry.source_app.lock() = app;
        write_out(out_active, u8::from(active))
    })
}

/// Legacy ABI 2.1 `vn_media_title_watch_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_title_watch_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if handle <= 0 || !TITLE_WATCHES.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_media_source_cache_resolve_capacity`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_source_cache_resolve_capacity(
    capacity: i32,
    default_capacity: i32,
    out_capacity: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_capacity)?;
        write_out(
            out_capacity,
            resolve_source_cache_capacity(capacity, default_capacity),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_source_cache_should_evict`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_source_cache_should_evict(
    current_count: i32,
    capacity: i32,
    has_last: u8,
    out_evict: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_evict)?;
        write_out(
            out_evict,
            u8::from(source_cache_should_evict(
                current_count,
                capacity,
                has_last != 0,
            )),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_session_volume_matches_source`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_matches_source(
    display_ptr: *const u16,
    display_len: i32,
    session_id_ptr: *const u16,
    session_id_len: i32,
    instance_id_ptr: *const u16,
    instance_id_len: i32,
    source_app_ptr: *const u16,
    source_app_len: i32,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let disp = read_u16_slice(display_ptr, display_len)?;
        let sid = read_u16_slice(session_id_ptr, session_id_len)?;
        let iid = read_u16_slice(instance_id_ptr, instance_id_len)?;
        let src = read_u16_slice(source_app_ptr, source_app_len)?;
        let ok = volume_session_matches_source(&disp, &sid, &iid, &src);
        write_out(out_matches, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_media_session_volume_compute_score`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_compute_score(
    process_match: u8,
    metadata_match: u8,
    same_source: u8,
    pid: u32,
    last_pid: u32,
    same_session: u8,
    state: i32,
    out_score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_score)?;
        let score = compute_volume_session_score(&VolumeSessionScoreInput {
            process_match: process_match != 0,
            metadata_match: metadata_match != 0,
            same_source: same_source != 0,
            pid,
            last_pid,
            same_session: same_session != 0,
            state,
        });
        write_out(out_score, score)
    })
}

/// Legacy ABI 2.1 `vn_media_transport_should_rewind_track`.
#[unsafe(no_mangle)]
#[allow(
    clippy::cast_precision_loss,
    reason = "Playback seconds within <=24h tracks fit cleanly in f64"
)]
pub extern "system" fn vn_media_transport_should_rewind_track(
    current_pos_ticks: i64,
    start_time_ticks: i64,
    end_time_ticks: i64,
    has_timeline: u8,
    now_utc_ticks: i64,
    last_rewind_utc_ticks: i64,
    last_session_id: *const u16,
    last_session_len: i32,
    current_session_id: *const u16,
    current_session_len: i32,
    out_start_target_ticks: *mut i64,
    out_relative_seconds: *mut f64,
    out_should_rewind: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_start_target_ticks)?;
        ensure_out_ptr(out_relative_seconds)?;
        ensure_out_ptr(out_should_rewind)?;
        let last_sid = read_u16_slice(last_session_id, last_session_len)?;
        let cur_sid = read_u16_slice(current_session_id, current_session_len)?;
        let rel_ticks = current_pos_ticks.saturating_sub(start_time_ticks);
        let rel_secs = (rel_ticks as f64) / (TICKS_PER_SECOND as f64);
        let elapsed_secs = if last_rewind_utc_ticks > 0 && now_utc_ticks >= last_rewind_utc_ticks {
            ((now_utc_ticks - last_rewind_utc_ticks) as f64) / (TICKS_PER_SECOND as f64)
        } else {
            999.0
        };
        let same_session = !last_sid.is_empty() && last_sid == cur_sid;
        let should = vnotch_core::media::progress::MediaTransportLogic::should_rewind_with_bounds(
            RewindDecisionInput {
                position_seconds: (current_pos_ticks as f64) / (TICKS_PER_SECOND as f64),
                start_seconds: (start_time_ticks as f64) / (TICKS_PER_SECOND as f64),
                end_seconds: (end_time_ticks as f64) / (TICKS_PER_SECOND as f64),
                has_timeline: has_timeline != 0,
                elapsed_since_rewind_seconds: elapsed_secs,
                same_session,
            },
        );
        write_out(out_start_target_ticks, start_time_ticks.max(0))?;
        write_out(out_relative_seconds, rel_secs)?;
        write_out(out_should_rewind, u8::from(should))
    })
}

/// Legacy ABI 2.1 `vn_media_transport_clamp_seek_target`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_transport_clamp_seek_target(
    target_ticks: i64,
    end_time_ticks: i64,
    out_clamped_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_clamped_ticks)?;
        write_out(
            out_clamped_ticks,
            clamp_position(target_ticks, end_time_ticks),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_artwork_detect_content_bounds`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_artwork_detect_content_bounds(
    pixels: *const u8,
    pixels_len: i32,
    stride: i32,
    sw: i32,
    sh: i32,
    width: i32,
    height: i32,
    scale_x: f64,
    scale_y: f64,
    out_x: *mut i32,
    out_y: *mut i32,
    out_w: *mut i32,
    out_h: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_x)?;
        ensure_out_ptr(out_y)?;
        ensure_out_ptr(out_w)?;
        ensure_out_ptr(out_h)?;
        let len_u32 = u32::try_from(pixels_len).map_err(|_| VnStatus::InvalidArg)?;
        let raw = read_bytes(pixels, len_u32)?;
        let bounds = detect_content_bounds(ArtworkBoundsInput {
            pixels: raw,
            stride,
            sw: if sw > 0 { sw } else { width },
            sh: if sh > 0 { sh } else { height },
            width,
            height,
            scale_x: if scale_x > 0.0 { scale_x } else { 1.0 },
            scale_y: if scale_y > 0.0 { scale_y } else { 1.0 },
        });
        write_out(out_x, bounds.x)?;
        write_out(out_y, bounds.y)?;
        write_out(out_w, bounds.width)?;
        write_out(out_h, bounds.height)
    })
}

/// Legacy ABI 2.1 `vn_media_artwork_compute_square_crop_metrics`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_artwork_compute_square_crop_metrics(
    width: i32,
    height: i32,
    out_aspect: *mut f64,
    out_square_size: *mut i32,
    out_center_x: *mut i32,
    out_center_y: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_aspect)?;
        ensure_out_ptr(out_square_size)?;
        ensure_out_ptr(out_center_x)?;
        ensure_out_ptr(out_center_y)?;
        let metrics = compute_square_crop_metrics(width, height);
        write_out(out_aspect, metrics.aspect)?;
        write_out(out_square_size, metrics.size)?;
        write_out(out_center_x, metrics.x)?;
        write_out(out_center_y, metrics.y)
    })
}

/// Legacy ABI 2.1 `vn_mediaactivator_normalize_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediaactivator_normalize_title(
    val: *const u16,
    val_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(val, val_len)?;
        let cleaned = extract_title_from_window(&s, "");
        write_u16_buf(&cleaned, out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_mediaactivator_score_tab_item`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediaactivator_score_tab_item(
    tab_title: *const u16,
    tab_title_len: i32,
    tab_help: *const u16,
    tab_help_len: i32,
    track: *const u16,
    track_len: i32,
    artist: *const u16,
    artist_len: i32,
    yt_title: *const u16,
    yt_title_len: i32,
    yt_video_id: *const u16,
    yt_video_id_len: i32,
    media_src: *const u16,
    media_src_len: i32,
    _platform: i32,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_score)?;
        let tab = read_u16_slice(tab_title, tab_title_len)?.to_lowercase();
        let help = read_u16_slice(tab_help, tab_help_len)?.to_lowercase();
        let tr = read_u16_slice(track, track_len)?.to_lowercase();
        let ar = read_u16_slice(artist, artist_len)?.to_lowercase();
        let yt = read_u16_slice(yt_title, yt_title_len)?.to_lowercase();
        let vid = read_u16_slice(yt_video_id, yt_video_id_len)?;
        let src = read_u16_slice(media_src, media_src_len)?.to_lowercase();

        let mut score = 0i32;
        if !vid.is_empty() && help.contains(&vid.to_lowercase()) {
            score += 200;
        }
        if !yt.is_empty() && tab.contains(&yt) {
            score += 120;
        }
        if !tr.is_empty() && tab.contains(&tr) {
            score += 100;
        }
        if !ar.is_empty() && tab.contains(&ar) {
            score += 40;
        }
        if !src.is_empty() && (tab.contains(&src) || help.contains(&src)) {
            score += 25;
        }
        write_out(out_score, score)
    })
}

/// Legacy ABI 2.1 `vn_mediaactivator_score_window`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediaactivator_score_window(
    title: *const u16,
    title_len: i32,
    proc_name: *const u16,
    proc_name_len: i32,
    track: *const u16,
    track_len: i32,
    artist: *const u16,
    artist_len: i32,
    media_src: *const u16,
    media_src_len: i32,
    _platform: i32,
    is_video_source: u8,
    is_pip_title: u8,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_score)?;
        let win = read_u16_slice(title, title_len)?.to_lowercase();
        let _proc = read_u16_slice(proc_name, proc_name_len)?;
        let tr = read_u16_slice(track, track_len)?.to_lowercase();
        let ar = read_u16_slice(artist, artist_len)?.to_lowercase();
        let src = read_u16_slice(media_src, media_src_len)?.to_lowercase();

        let mut score = 0i32;
        if !tr.is_empty() && win.contains(&tr) {
            score += 100;
        }
        if !ar.is_empty() && win.contains(&ar) {
            score += 40;
        }
        if !src.is_empty() && win.contains(&src) {
            score += 25;
        }
        if is_video_source != 0 && is_pip_title != 0 {
            score += 10;
        }
        write_out(out_score, score)
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnSessionScoreInputsLegacy {
    has_title: u8,
    has_artist: u8,
    has_thumbnail: u8,
    artist_is_non_generic: u8,
    is_spotify: u8,
    is_music: u8,
    is_youtube: u8,
    is_browser: u8,
    is_os_current: u8,
    dedicated_music_app_playing: u8,
    is_active: u8,
    has_play_start_age: u8,
    play_start_age_seconds: f64,
    has_latest_playing_age: u8,
    latest_playing_age_seconds: f64,
    has_last_playing_idle: u8,
    last_playing_idle_seconds: f64,
    has_timeline_age: u8,
    timeline_age_seconds: f64,
    timeline_boost: u8,
    timeline_penalty: u8,
}

/// Legacy ABI 2.1 `vn_session_scorer_score`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_session_scorer_score(
    x: *const core::ffi::c_void,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_score)?;
        if x.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnSessionScoreInputs`.
        let raw = unsafe { x.cast::<VnSessionScoreInputsLegacy>().read_unaligned() };
        let score = score_session(&SessionScoreInputs {
            has_title: raw.has_title != 0,
            has_artist: raw.has_artist != 0,
            has_thumbnail: raw.has_thumbnail != 0,
            artist_is_non_generic: raw.artist_is_non_generic != 0,
            is_spotify: raw.is_spotify != 0,
            is_music: raw.is_music != 0,
            is_youtube: raw.is_youtube != 0,
            is_browser: raw.is_browser != 0,
            is_os_current: raw.is_os_current != 0,
            dedicated_music_app_playing: raw.dedicated_music_app_playing != 0,
            is_active: raw.is_active != 0,
            play_start_age_seconds: (raw.has_play_start_age != 0)
                .then_some(raw.play_start_age_seconds),
            latest_playing_age_seconds: (raw.has_latest_playing_age != 0)
                .then_some(raw.latest_playing_age_seconds),
            last_playing_idle_seconds: (raw.has_last_playing_idle != 0)
                .then_some(raw.last_playing_idle_seconds),
            timeline_age_seconds: (raw.has_timeline_age != 0).then_some(raw.timeline_age_seconds),
            timeline_boost: raw.timeline_boost != 0,
            timeline_penalty: raw.timeline_penalty != 0,
        });
        write_out(out_score, score)
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnSessionSwitchInputsLegacy {
    current_is_premium: u8,
    best_is_os_current: u8,
    best_is_recent_latest_playback: u8,
    current_still_playing: u8,
    best_has_fresh_timeline: u8,
    pending_elapsed_seconds: f64,
}

/// Legacy ABI 2.1 `vn_session_switch_should_hold`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_session_switch_should_hold(
    inputs: *const core::ffi::c_void,
    out_should_hold: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_should_hold)?;
        if inputs.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnSessionSwitchInputs`.
        let raw = unsafe {
            inputs
                .cast::<VnSessionSwitchInputsLegacy>()
                .read_unaligned()
        };
        let hold = should_hold_current_session(&SessionSwitchInputs {
            current_is_premium: raw.current_is_premium != 0,
            best_is_os_current: raw.best_is_os_current != 0,
            best_is_recent_latest_playback: raw.best_is_recent_latest_playback != 0,
            current_still_playing: raw.current_still_playing != 0,
            best_has_fresh_timeline: raw.best_has_fresh_timeline != 0,
            pending_elapsed_seconds: raw.pending_elapsed_seconds,
        });
        write_out(out_should_hold, u8::from(hold))
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnTimelineSolveInputsLegacy {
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
#[derive(Clone, Copy)]
struct VnTimelineSolveResultLegacy {
    position_ticks: i64,
    duration_ticks: i64,
    last_updated_utc_ticks: i64,
    last_updated_offset_ticks: i64,
    is_indeterminate: u8,
}

/// Legacy ABI 2.1 `vn_timeline_solver_solve`.
#[unsafe(no_mangle)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Frozen ABI 2.1 tick/second conversions match TimelinePositionSolver.cpp"
)]
pub extern "system" fn vn_timeline_solver_solve(
    x: *const core::ffi::c_void,
    out_res: *mut core::ffi::c_void,
) -> i32 {
    ffi_guard(|| {
        if x.is_null() || out_res.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointers to `#[repr(C, packed)]` legacy solver structs.
        let raw = unsafe { x.cast::<VnTimelineSolveInputsLegacy>().read_unaligned() };
        let solved = TimelinePositionSolver::solve_ticks(&TimelineSolveTicksInput {
            start_time_ticks: raw.start_time_ticks,
            end_time_ticks: raw.end_time_ticks,
            max_seek_time_ticks: raw.max_seek_time_ticks,
            position_ticks: raw.position_ticks,
            last_updated_utc_ticks: raw.last_updated_utc_ticks,
            last_updated_offset_ticks: raw.last_updated_offset_ticks,
            is_initial_or_big_change: raw.is_initial_or_big_change != 0,
            is_new_track: raw.is_new_track != 0,
            is_browser_timeline_track: raw.is_browser_timeline_track != 0,
            is_live_timeline: raw.is_live_timeline != 0,
            is_playing: raw.is_playing != 0,
            playback_rate: raw.playback_rate,
            now_utc_ticks: raw.now_utc_ticks,
            now_offset_ticks: raw.now_offset_ticks,
        });
        let packed = VnTimelineSolveResultLegacy {
            position_ticks: solved.position_ticks,
            duration_ticks: solved.duration_ticks,
            last_updated_utc_ticks: solved.last_updated_utc_ticks,
            last_updated_offset_ticks: solved.last_updated_offset_ticks,
            is_indeterminate: u8::from(solved.is_indeterminate),
        };
        // SAFETY: `out_res` is non-null caller buffer for `VnTimelineSolveResultLegacy`.
        unsafe {
            out_res
                .cast::<VnTimelineSolveResultLegacy>()
                .write_unaligned(packed);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_progress_engine_normalize_playback_rate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_progress_engine_normalize_playback_rate(
    reported_rate: f64,
    is_youtube: u8,
    out_rate: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_rate)?;
        write_out(
            out_rate,
            normalize_playback_rate(reported_rate, is_youtube != 0),
        )
    })
}

/// Legacy ABI 2.1 `vn_progress_engine_predict_position`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_progress_engine_predict_position(
    base_pos_ticks: i64,
    base_time_ticks: i64,
    now_utc_ticks: i64,
    playback_rate: f64,
    is_indeterminate: u8,
    is_playing: u8,
    state: i32,
    out_predicted_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_predicted_ticks)?;
        let predicted = predict_position(PredictPositionParams {
            base_pos_ticks,
            base_time_ticks,
            now_utc_ticks,
            playback_rate,
            is_indeterminate: is_indeterminate != 0,
            is_playing: is_playing != 0,
            state: ProgressState::from_raw(state),
        });
        write_out(out_predicted_ticks, predicted)
    })
}

/// Legacy ABI 2.1 `vn_progress_engine_clamp_position`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_progress_engine_clamp_position(
    pos_ticks: i64,
    dur_ticks: i64,
    out_clamped_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_clamped_ticks)?;
        write_out(out_clamped_ticks, clamp_position(pos_ticks, dur_ticks))
    })
}

/// Legacy ABI 2.1 `vn_progress_engine_did_duration_change`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_progress_engine_did_duration_change(
    prev_ticks: i64,
    curr_ticks: i64,
    is_youtube: u8,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_changed)?;
        write_out(
            out_changed,
            u8::from(did_duration_change(prev_ticks, curr_ticks, is_youtube != 0)),
        )
    })
}

/// Legacy ABI 2.1 `vn_progress_engine_smooth_correction`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_progress_engine_smooth_correction(
    diff_ticks: i64,
    predicted_now_ticks: i64,
    dur_ticks: i64,
    is_youtube: u8,
    out_corrected_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_corrected_ticks)?;
        write_out(
            out_corrected_ticks,
            smooth_correction(diff_ticks, predicted_now_ticks, dur_ticks, is_youtube != 0),
        )
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnBrowserAdTransitionDecisionLegacy {
    should_hold: u8,
    transition_started_utc_ticks: i64,
    was_transition_active: u8,
}

/// Legacy ABI 2.1 `vn_browser_media_eval_likely_youtube_ad`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_browser_media_eval_likely_youtube_ad(
    is_browser_session: u8,
    has_stable_track: u8,
    last_source_ptr: *const u16,
    last_source_len: i32,
    last_session_key_ptr: *const u16,
    last_session_key_len: i32,
    cur_session_key_ptr: *const u16,
    cur_session_key_len: i32,
    cur_track_ptr: *const u16,
    cur_track_len: i32,
    cur_duration_ticks: i64,
    has_youtube_window: u8,
    cur_track_matches_youtube_window: u8,
    transition_started_utc_ticks: i64,
    now_utc_ticks: i64,
    out_decision: *mut core::ffi::c_void,
) -> i32 {
    ffi_guard(|| {
        if out_decision.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let last_source = read_u16_slice(last_source_ptr, last_source_len)?;
        let last_session_key = read_u16_slice(last_session_key_ptr, last_session_key_len)?;
        let current_session_key = read_u16_slice(cur_session_key_ptr, cur_session_key_len)?;
        let current_track = read_u16_slice(cur_track_ptr, cur_track_len)?;
        let dec = eval_likely_youtube_ad(&YouTubeAdEvalInputs {
            is_browser_session: is_browser_session != 0,
            has_stable_track: has_stable_track != 0,
            last_source: &last_source,
            last_session_key: &last_session_key,
            current_session_key: &current_session_key,
            current_track: &current_track,
            current_duration_ticks: cur_duration_ticks,
            has_youtube_window: has_youtube_window != 0,
            current_track_matches_youtube_window: cur_track_matches_youtube_window != 0,
            transition_started_utc_ticks,
            now_utc_ticks,
        });
        let packed = VnBrowserAdTransitionDecisionLegacy {
            should_hold: u8::from(dec.should_hold),
            transition_started_utc_ticks: dec.transition_started_utc_ticks,
            was_transition_active: u8::from(dec.was_transition_active),
        };
        // SAFETY: `out_decision` is non-null caller buffer for `VnBrowserAdTransitionDecisionLegacy`.
        unsafe {
            out_decision
                .cast::<VnBrowserAdTransitionDecisionLegacy>()
                .write_unaligned(packed);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_browser_media_eval_youtube_junk_metadata`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_browser_media_eval_youtube_junk_metadata(
    is_browser_session: u8,
    has_stable_track: u8,
    last_source_ptr: *const u16,
    last_source_len: i32,
    has_youtube_window: u8,
    transition_started_utc_ticks: i64,
    now_utc_ticks: i64,
    out_decision: *mut core::ffi::c_void,
) -> i32 {
    ffi_guard(|| {
        if out_decision.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let last_source = read_u16_slice(last_source_ptr, last_source_len)?;
        let dec = eval_youtube_junk_metadata(&YouTubeJunkEvalInput {
            is_browser_session: is_browser_session != 0,
            has_stable_track: has_stable_track != 0,
            last_source: &last_source,
            has_youtube_window: has_youtube_window != 0,
            transition_started_utc_ticks,
            now_utc_ticks,
        });
        let packed = VnBrowserAdTransitionDecisionLegacy {
            should_hold: u8::from(dec.should_hold),
            transition_started_utc_ticks: dec.transition_started_utc_ticks,
            was_transition_active: u8::from(dec.was_transition_active),
        };
        // SAFETY: `out_decision` is non-null caller buffer for `VnBrowserAdTransitionDecisionLegacy`.
        unsafe {
            out_decision
                .cast::<VnBrowserAdTransitionDecisionLegacy>()
                .write_unaligned(packed);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_browser_media_should_carry_youtube_source`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_browser_media_should_carry_youtube_source(
    is_browser_session: u8,
    hint_ptr: *const u16,
    hint_len: i32,
    last_source_ptr: *const u16,
    last_source_len: i32,
    stable_source_ptr: *const u16,
    stable_source_len: i32,
    is_completing_ad_transition: u8,
    out_carry: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_carry)?;
        let hint = read_u16_slice(hint_ptr, hint_len)?;
        let last_source = read_u16_slice(last_source_ptr, last_source_len)?;
        let stable_source = read_u16_slice(stable_source_ptr, stable_source_len)?;
        let carry = should_carry_youtube_source(&CarryYouTubeSourceInput {
            is_browser_session: is_browser_session != 0,
            hint: &hint,
            last_source: &last_source,
            stable_source: &stable_source,
            is_completing_ad_transition: is_completing_ad_transition != 0,
        });
        write_out(out_carry, u8::from(carry))
    })
}

fn push_proto_varint(out: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        out.push(u8::try_from((value & 0x7F) | 0x80).unwrap_or(0x80));
        value >>= 7;
    }
    out.push(u8::try_from(value).unwrap_or(0));
}

fn build_legacy_canvas_request(id_bytes: &[u8]) -> Vec<u8> {
    let mut entity = Vec::with_capacity(16 + id_bytes.len());
    entity.push(0x0A);
    push_proto_varint(&mut entity, 14 + id_bytes.len());
    entity.extend_from_slice(b"spotify:track:");
    entity.extend_from_slice(id_bytes);
    let mut request = Vec::with_capacity(2 + entity.len());
    request.push(0x0A);
    push_proto_varint(&mut request, entity.len());
    request.extend_from_slice(&entity);
    request
}

/// Legacy ABI 2.1 `vn_spotify_canvas_build_request`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_build_request(
    track_id_utf8: *const u8,
    track_id_len: i32,
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_len)?;
        let len_usize = usize::try_from(track_id_len).map_err(|_| VnStatus::InvalidArg)?;
        if len_usize > 0 && track_id_utf8.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let id_bytes = if len_usize == 0 {
            &[][..]
        } else {
            // SAFETY: Non-null caller slice of `len_usize` bytes.
            unsafe { std::slice::from_raw_parts(track_id_utf8, len_usize) }
        };
        let request = build_legacy_canvas_request(id_bytes);
        let req_len = i32::try_from(request.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_len, req_len)?;
        if out_buf.is_null() || out_cap < req_len {
            return Err(VnStatus::BufferTooSmall);
        }
        // SAFETY: `out_buf` is non-null with capacity `>= request.len()`.
        unsafe {
            copy_nonoverlapping(request.as_ptr(), out_buf, request.len());
        }
        Ok(())
    })
}
