//! ABI 2.2 coarse handle-based and POD M10 exports (`<= 4` args, zero `#[allow(too_many_arguments)]`).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every ABI 2.2 export validates nullness, lengths, alignment, and UTF-8 inside ffi_guard"
)]

use serde::Serialize;
use vnotch_core::lyrics::{LyricFormatKind, decode_krc_to_utf8, parse_lyrics};
use vnotch_core::media::artwork::{ArtworkBoundsInput, detect_content_bounds_checked};
use vnotch_core::media::session::{
    VolumeSessionScoreInput, compute_volume_session_score, contains_source_token,
    extract_process_name_candidates, matches_executable, process_aliases,
    volume_session_matches_source,
};
use vnotch_core::media::spotify::{DEFAULT_TOTP_DIGITS, DEFAULT_TOTP_PERIOD_SECS, generate_totp};
use vnotch_core::media::youtube::extract_youtube_video_id_with_mode;

use super::pods::{
    VnArtworkBoundsRequest, VnArtworkBoundsResult, VnLyricLinePod, VnLyricWordPod,
    VnLyricsParseRequest, VnParsedLyricsWire, VnProgressTickPod, VnSubtitleFetchRequest,
    VnTogglePinRequest, VnTotpRequest, VnVolumeSessionMatchReq, VnVolumeSessionScoreReq,
    VnVolumeUtf8PairReq, ensure_out_ptr, read_bytes, read_req, read_utf8, to_status, write_out,
    write_owned_bytes,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::{HandleRegistry, ImmortalRegistry};
use crate::sys::m10::{
    BrowserTabAction, LyricsSessionHost, MediaEngineHost, SpotifyCanvasHost, TransportAction,
    acquire_media_event_session, create_media_event_session, destroy_media_event_session,
    resolve_source_process_ids,
};

static MEDIA_ENGINES: ImmortalRegistry<MediaEngineHost> = ImmortalRegistry::new();
static LYRICS_SESSIONS: HandleRegistry<LyricsSessionHost> = HandleRegistry::new();
static SPOTIFY_CANVASES: HandleRegistry<SpotifyCanvasHost> = HandleRegistry::new();

const MAX_KRC_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

// ---------------------------------------------------------------------------
// 0. M10 EventQueue Session Helpers (optional direct queue for Media/Lyrics)
// ---------------------------------------------------------------------------

/// Creates an M10 event queue session handle bound to `target_hwnd` (`vn_media_events_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_events_create(target_hwnd: isize, out_session: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_session)?;
        let handle = create_media_event_session(target_hwnd).map_err(to_status)?;
        write_out(out_session, handle)
    })
}

/// Destroys an M10 event queue session handle (`vn_media_events_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_events_destroy(session: i64) -> i32 {
    ffi_guard(|| {
        if !destroy_media_event_session(session) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Drains up to `max_events` queued `MediaEvent` items as a JSON array (`vn_media_events_drain`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_events_drain(
    session: i64,
    max_events: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json)?;
        let queue = acquire_media_event_session(session).ok_or(VnStatus::InvalidArg)?;
        let cap = usize::try_from(max_events.clamp(1, 512)).unwrap_or(64);
        let mut drained = Vec::with_capacity(cap.min(64));
        queue.drain_into(&mut drained, cap);
        let json = serde_json::to_vec(&drained).map_err(|_| VnStatus::Fail)?;
        write_owned_bytes(out_json, json)
    })
}

// ---------------------------------------------------------------------------
// 1. MediaEngine Lifecycle, Commands, Snapshot & 60 Hz Progress Poll
// ---------------------------------------------------------------------------

/// Creates an opaque `MediaEngine` handle (`vn_media_engine_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_create(
    session_handle: i64,
    config_json: *const u8,
    config_len: u32,
    out_engine: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_engine)?;
        let cfg = read_bytes(config_json, config_len)?;
        let host = MediaEngineHost::new(session_handle, cfg).map_err(to_status)?;
        let handle = MEDIA_ENGINES.insert(host).map_err(to_status)?;
        write_out(out_engine, handle)
    })
}

/// Destroys a `MediaEngine` handle (`vn_media_engine_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_destroy(engine: i64) -> i32 {
    ffi_guard(|| {
        if let Some(host) = MEDIA_ENGINES.acquire(engine) {
            host.stop();
        }
        if !MEDIA_ENGINES.remove(engine) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Starts event-driven WinRT SMTC and dedicated STA UIA monitoring (`vn_media_engine_start`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_start(engine: i64) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.start().map_err(to_status)
    })
}

/// Stops WinRT SMTC and STA UIA monitoring cleanly (`vn_media_engine_stop`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_stop(engine: i64) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.stop();
        Ok(())
    })
}

/// Serializes the latest published media snapshot as JSON into `out_json` (`vn_media_engine_snapshot`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_snapshot(engine: i64, out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json)?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        let bytes = host.snapshot_json().map_err(to_status)?;
        write_owned_bytes(out_json, bytes)
    })
}

/// Sends a transport control command (`0=Toggle, 1=Next, 2=Prev, 3=Seek`) (`vn_media_engine_transport`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_transport(
    engine: i64,
    action: i32,
    pos_ticks: i64,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ok)?;
        let act = TransportAction::from_raw(action).ok_or(VnStatus::InvalidArg)?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        let ok = host.transport(act, pos_ticks).map_err(to_status)?;
        write_out(out_ok, u8::from(ok))
    })
}

/// Toggles pinning for a session key (`vn_media_engine_toggle_pin`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_toggle_pin(
    engine: i64,
    req: *const VnTogglePinRequest,
    out_pinned: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_pinned)?;
        let parsed_req = read_req(req)?;
        let key = read_utf8(parsed_req.session_key_utf8, parsed_req.key_len)?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        let pinned = host.toggle_pin(key, parsed_req.keep_on_change != 0);
        write_out(out_pinned, u8::from(pinned))
    })
}

/// Activates or navigates back on the tracked browser media window (`vn_media_engine_browser_tab_action`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_browser_tab_action(
    engine: i64,
    action: u32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ok)?;
        let act = BrowserTabAction::from_raw(action).ok_or(VnStatus::InvalidArg)?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        let ok = host.browser_tab_action(act);
        write_out(out_ok, u8::from(ok))
    })
}

/// Evaluates the 60 Hz UI progress frame POD (`vn_media_engine_progress_tick`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_progress_tick(
    engine: i64,
    now_utc_ticks: i64,
    out_frame: *mut VnProgressTickPod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_frame)?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        let frame = host.progress_tick(now_utc_ticks);
        write_out(
            out_frame,
            VnProgressTickPod {
                position_ticks: frame.position_ticks,
                duration_ticks: frame.duration_ticks,
                state: frame.state as i32,
                show_indeterminate: u8::from(frame.show_indeterminate),
                duration_just_changed: u8::from(frame.duration_just_changed),
                reserved: 0,
            },
        )
    })
}

/// Notifies `ProgressEngine` of an explicit user scrub/seek (`vn_media_engine_seek_notify`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_seek_notify(
    engine: i64,
    target_ticks: i64,
    now_utc_ticks: i64,
) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.seek_notify(target_ticks, now_utc_ticks);
        Ok(())
    })
}

/// Detects non-letterboxed content bounds in a 32bpp BGRA pixel buffer (`vn_media_artwork_detect_bounds`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_artwork_detect_bounds(
    req: *const VnArtworkBoundsRequest,
    out_bounds: *mut VnArtworkBoundsResult,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bounds)?;
        let r = read_req(req)?;
        let len_u32 = u32::try_from(r.pixels_len).map_err(|_| VnStatus::InvalidArg)?;
        let pixels = read_bytes(r.bgra_pixels, len_u32)?;
        if r.width <= 0 || r.height <= 0 || r.stride <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let bounds = detect_content_bounds_checked(ArtworkBoundsInput {
            pixels,
            stride: r.stride,
            sw: if r.sw > 0 { r.sw } else { r.width },
            sh: if r.sh > 0 { r.sh } else { r.height },
            width: r.width,
            height: r.height,
            scale_x: if r.scale_x > 0.0 { r.scale_x } else { 1.0 },
            scale_y: if r.scale_y > 0.0 { r.scale_y } else { 1.0 },
        })
        .map_err(to_status)?;
        write_out(
            out_bounds,
            VnArtworkBoundsResult {
                x: bounds.x,
                y: bounds.y,
                w: bounds.width,
                h: bounds.height,
            },
        )
    })
}

// ---------------------------------------------------------------------------
// 2. Lyrics Session, Async Fetch & Standalone Postcard/KRC Parser
// ---------------------------------------------------------------------------

/// Creates an opaque `LyricsSession` handle (`vn_lyrics_session_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_session_create(
    session_handle: i64,
    cache_capacity: u32,
    out_lyrics: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_lyrics)?;
        let host = LyricsSessionHost::new(session_handle, cache_capacity);
        let handle = LYRICS_SESSIONS.insert(host).map_err(to_status)?;
        write_out(out_lyrics, handle)
    })
}

/// Destroys a `LyricsSession` handle (`vn_lyrics_session_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_session_destroy(lyrics: i64) -> i32 {
    ffi_guard(|| {
        if !LYRICS_SESSIONS.remove(lyrics) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Schedules an async lyrics search job, returning `job_id` (`vn_lyrics_fetch_async`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_fetch_async(
    lyrics: i64,
    req_json: *const u8,
    req_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let bytes = read_bytes(req_json, req_len)?;
        let host = LYRICS_SESSIONS
            .acquire(lyrics)
            .ok_or(VnStatus::InvalidArg)?;
        let job_id = host.fetch_lyrics_async(bytes).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Schedules an async `YouTube` subtitle job, returning `job_id` (`vn_lyrics_fetch_subtitles_async`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_fetch_subtitles_async(
    lyrics: i64,
    req: *const VnSubtitleFetchRequest,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let r = read_req(req)?;
        let video_id = read_utf8(r.video_id_utf8, r.id_len)?;
        let host = LYRICS_SESSIONS
            .acquire(lyrics)
            .ok_or(VnStatus::InvalidArg)?;
        let job_id = host
            .fetch_subtitles_async(video_id, r.force != 0)
            .map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Updates subtitle preference configuration JSON (`vn_lyrics_configure_subtitles`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_configure_subtitles(
    lyrics: i64,
    config_json: *const u8,
    config_len: u32,
) -> i32 {
    ffi_guard(|| {
        let bytes = read_bytes(config_json, config_len)?;
        let host = LYRICS_SESSIONS
            .acquire(lyrics)
            .ok_or(VnStatus::InvalidArg)?;
        host.configure_subtitles(bytes).map_err(to_status)
    })
}

/// Parses lyrics bytes (`TTML`/`XML`/`JSON`/`YRC`/`KRC`/`LRC`/`KRC_RAW`) into postcard bytes (`vn_lyrics_parse_blob`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_parse_blob(
    req: *const VnLyricsParseRequest,
    out_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_postcard)?;
        let r = read_req(req)?;
        let kind = LyricFormatKind::try_from(r.kind).map_err(|_| VnStatus::InvalidArg)?;
        if !matches!(r.encoding, 0 | 1) {
            return Err(VnStatus::InvalidArg);
        }
        let bytes = read_bytes(r.bytes, r.len)?;
        let parsed = parse_lyrics(bytes, r.encoding == 1, kind).map_err(to_status)?;
        let wire = build_parsed_lyrics_wire(parsed);
        let encoded = postcard::to_allocvec(&wire).map_err(|_| VnStatus::Fail)?;
        write_owned_bytes(out_postcard, encoded)
    })
}

fn build_parsed_lyrics_wire(parsed: vnotch_core::lyrics::ParsedLyrics) -> VnParsedLyricsWire {
    let lines = parsed
        .lines
        .iter()
        .map(|l| VnLyricLinePod {
            start_ticks: l.start_ticks,
            utf8_offset: i32::try_from(l.utf8_offset).unwrap_or(0),
            utf8_len: i32::try_from(l.utf8_len).unwrap_or(0),
            word_offset: i32::try_from(l.word_offset).unwrap_or(0),
            word_count: i32::try_from(l.word_count).unwrap_or(0),
        })
        .collect();
    let words = parsed
        .words
        .iter()
        .map(|w| VnLyricWordPod {
            start_ticks: w.start_ticks,
            end_ticks: w.end_ticks,
            utf8_offset: i32::try_from(w.utf8_offset).unwrap_or(0),
            utf8_len: i32::try_from(w.utf8_len).unwrap_or(0),
        })
        .collect();
    VnParsedLyricsWire {
        lines,
        words,
        text_utf8: parsed.text,
    }
}

/// Decodes raw `"krc1"` XOR+zlib bytes into UTF-8 text (`vn_lyrics_decode_krc`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_decode_krc(
    krc_bytes: *const u8,
    krc_len: u32,
    out_utf8_text: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8_text)?;
        let bytes = read_bytes(krc_bytes, krc_len)?;
        let utf8 = decode_krc_to_utf8(bytes, MAX_KRC_OUTPUT_BYTES).map_err(to_status)?;
        write_owned_bytes(out_utf8_text, utf8.into_bytes())
    })
}

// ---------------------------------------------------------------------------
// 3. Spotify Canvas & TOTP
// ---------------------------------------------------------------------------

/// Creates a `SpotifyCanvas` handle (`vn_spotify_canvas_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_create(
    session_handle: i64,
    cache_dir_utf8: *const u8,
    dir_len: u32,
    out_canvas: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_canvas)?;
        let cache_dir = read_utf8(cache_dir_utf8, dir_len)?;
        let host = SpotifyCanvasHost::new(session_handle, cache_dir);
        let handle = SPOTIFY_CANVASES.insert(host).map_err(to_status)?;
        write_out(out_canvas, handle)
    })
}

/// Destroys a `SpotifyCanvas` handle (`vn_spotify_canvas_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_destroy(canvas: i64) -> i32 {
    ffi_guard(|| {
        if !SPOTIFY_CANVASES.remove(canvas) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Schedules an async Spotify Canvas lookup, returning `job_id` (`vn_spotify_canvas_fetch_async`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_fetch_async(
    canvas: i64,
    req_json: *const u8,
    req_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let bytes = read_bytes(req_json, req_len)?;
        let host = SPOTIFY_CANVASES
            .acquire(canvas)
            .ok_or(VnStatus::InvalidArg)?;
        let job_id = host.fetch_async(bytes).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Clears in-memory and disk Spotify Canvas caches (`vn_spotify_canvas_clear_cache`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_clear_cache(canvas: i64) -> i32 {
    ffi_guard(|| {
        let host = SPOTIFY_CANVASES
            .acquire(canvas)
            .ok_or(VnStatus::InvalidArg)?;
        host.clear_cache();
        Ok(())
    })
}

/// Generates a 6-digit RFC 6238 HMAC-SHA1 Spotify TOTP code (`vn_spotify_totp_generate`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_totp_generate(
    req: *const VnTotpRequest,
    out_digits6: *mut u8,
    cap: u32,
    out_len: *mut u32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_len)?;
        let r = read_req(req)?;
        let secret = read_bytes(r.secret, r.secret_len)?;
        if secret.is_empty() {
            return Err(VnStatus::InvalidArg);
        }
        let code = generate_totp(
            secret,
            r.timestamp_ms,
            DEFAULT_TOTP_PERIOD_SECS,
            DEFAULT_TOTP_DIGITS,
        )
        .map_err(to_status)?;
        let len_u32 = u32::try_from(code.len()).unwrap_or(6);
        write_out(out_len, len_u32)?;
        if cap < len_u32 {
            return Err(VnStatus::BufferTooSmall);
        }
        if out_digits6.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_digits6` is non-null with verified capacity `>= code.len()`.
        unsafe {
            core::ptr::copy_nonoverlapping(code.as_ptr(), out_digits6, code.len());
        }
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// 4. Wake Attachment, Browser URL Inspection, YouTube ID & Volume Session ABI 2.2
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProcessAliasDto<'a> {
    token: &'a str,
    process_name: &'a str,
}

/// Attaches or clears the `WM_VNOTCH_WAKE` (`0x8101`) target HWND on an existing M10 event queue (`vn_media_events_set_wake_hwnd`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_events_set_wake_hwnd(events_handle: i64, hwnd: isize) -> i32 {
    ffi_guard(|| {
        let queue = acquire_media_event_session(events_handle).ok_or(VnStatus::InvalidArg)?;
        queue.set_target_hwnd(hwnd);
        Ok(())
    })
}

/// Toggles runtime browser URL inspection on a `MediaEngine` handle (`vn_media_engine_set_browser_url_inspection`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_engine_set_browser_url_inspection(engine: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.set_browser_url_inspection(enabled != 0);
        Ok(())
    })
}

/// Extracts a normalized 11-char `YouTube` video ID from UTF-8 URL or title text (`vn_media_try_get_youtube_video_id_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_try_get_youtube_video_id_v2(
    input_utf8: *const u8,
    input_len: u32,
    mode: i32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let text = read_utf8(input_utf8, input_len)?;
        match extract_youtube_video_id_with_mode(text, mode) {
            Some(id) if !id.is_empty() => write_owned_bytes(out_utf8, id.into_bytes()),
            _ => write_out(out_utf8, VnOwnedBytes::empty()),
        }
    })
}

/// Returns JSON array of built-in `(token, processName)` audio session aliases (`vn_media_session_volume_process_aliases_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_process_aliases_v2(
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json_utf8)?;
        let dtos: Vec<ProcessAliasDto<'_>> = process_aliases()
            .iter()
            .map(|&(token, process_name)| ProcessAliasDto {
                token,
                process_name,
            })
            .collect();
        let json = serde_json::to_vec(&dtos).map_err(|_| VnStatus::Fail)?;
        write_owned_bytes(out_json_utf8, json)
    })
}

/// Computes WASAPI audio session candidate score (`vn_media_session_volume_compute_score_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_compute_score_v2(
    req: *const VnVolumeSessionScoreReq,
    out_score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_score)?;
        let r = read_req(req)?;
        let score = compute_volume_session_score(&VolumeSessionScoreInput {
            process_match: r.process_match != 0,
            metadata_match: r.metadata_match != 0,
            same_source: r.same_source != 0,
            pid: r.pid,
            last_pid: r.last_pid,
            same_session: r.same_session != 0,
            state: r.state,
        });
        write_out(out_score, score)
    })
}

/// Extracts semicolon-separated executable name candidates from `source_app_id` (`vn_media_session_volume_get_process_name_candidates_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_get_process_name_candidates_v2(
    source_app_id_utf8: *const u8,
    len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let src = read_utf8(source_app_id_utf8, len)?;
        let cands = extract_process_name_candidates(src);
        if cands.is_empty() {
            write_out(out_utf8, VnOwnedBytes::empty())
        } else {
            write_owned_bytes(out_utf8, cands.into_bytes())
        }
    })
}

/// Checks whether a WASAPI session matches `source_app_id` (`vn_media_session_volume_matches_source_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_matches_source_v2(
    req: *const VnVolumeSessionMatchReq,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let r = read_req(req)?;
        let disp = read_utf8(r.display_name_utf8, r.display_len)?;
        let sid = read_utf8(r.session_id_utf8, r.session_len)?;
        let iid = read_utf8(r.instance_id_utf8, r.instance_len)?;
        let src = read_utf8(r.source_app_id_utf8, r.source_len)?;
        write_out(
            out_matches,
            u8::from(volume_session_matches_source(disp, sid, iid, src)),
        )
    })
}

/// Checks token-boundary case-insensitive substring containment (`vn_media_session_volume_contains_source_token_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_contains_source_token_v2(
    req: *const VnVolumeUtf8PairReq,
    out_contains: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_contains)?;
        let r = read_req(req)?;
        let left = read_utf8(r.first_utf8, r.first_len)?;
        let right = read_utf8(r.second_utf8, r.second_len)?;
        write_out(out_contains, u8::from(contains_source_token(left, right)))
    })
}

/// Checks whether `metadata` (`first`) matches any semicolon-delimited `candidates` (`second`) `.exe` (`vn_media_session_volume_matches_executable_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_matches_executable_v2(
    req: *const VnVolumeUtf8PairReq,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let r = read_req(req)?;
        let metadata = read_utf8(r.first_utf8, r.first_len)?;
        let candidates = read_utf8(r.second_utf8, r.second_len)?;
        write_out(
            out_matches,
            u8::from(matches_executable(metadata, candidates)),
        )
    })
}

/// Resolves matching OS process IDs for `source_app_id` as a JSON `u32` array (`vn_media_session_volume_get_process_ids_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_get_process_ids_v2(
    source_app_id_utf8: *const u8,
    len: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json_utf8)?;
        let src = read_utf8(source_app_id_utf8, len)?;
        let pids = resolve_source_process_ids(src);
        let json = serde_json::to_vec(&pids).map_err(|_| VnStatus::Fail)?;
        write_owned_bytes(out_json_utf8, json)
    })
}
