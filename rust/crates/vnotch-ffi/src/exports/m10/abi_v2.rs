//! ABI 2.2 coarse handle-based and POD M10 exports (`<= 4` args, zero `#[allow(too_many_arguments)]`).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every ABI 2.2 export validates nullness, lengths, alignment, and UTF-8 inside ffi_guard"
)]

use vnotch_core::lyrics::{LyricTimelineEval, eval_lyric_timeline, normalize_provider_order};
use vnotch_core::media::artwork::{
    ArtworkBoundsInput, detect_content_bounds_checked, detect_spotify_smtc_cover_bounds,
};
use vnotch_core::media::platform::{
    MediaPlatform, has_logical_session_changed, is_browser_progress_source,
};
use vnotch_core::media::progress::{
    MediaTransportLogic, ProgressState, RenderProgressEvalInput, eval_render_progress_step,
};
use vnotch_core::media::session::{
    VolumeSessionScoreInput, compute_volume_session_score, extract_process_name_candidates,
    volume_session_matches_source,
};
use vnotch_core::media::youtube::extract_youtube_video_id_with_mode;

use super::pods::{
    VnArtworkBoundsRequest, VnArtworkBoundsResult, VnLogicalSessionChangeReq, VnLyricTimelineReq,
    VnMediaVolumeCommandReq, VnMediaVolumeResultPod, VnProgressRenderEvalOut,
    VnProgressRenderEvalReq, VnProgressTickPod, VnSubtitleFetchRequest, VnTogglePinRequest,
    VnVolumeSessionMatchReq, VnVolumeSessionScoreReq, ensure_out_ptr, read_bytes, read_i64_slice,
    read_req, read_u32_slice, read_utf8, to_status, write_out, write_owned_bytes,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::{HandleRegistry, ImmortalRegistry};
use crate::sys::m10::{
    BrowserTabAction, LyricsSessionHost, MediaEngineHost, MediaSessionVolumeHost,
    SpotifyCanvasHost, TransportAction, acquire_media_event_session, create_media_event_session,
    destroy_media_event_session, resolve_source_process_ids,
};

static MEDIA_ENGINES: ImmortalRegistry<MediaEngineHost> = ImmortalRegistry::new();
static LYRICS_SESSIONS: HandleRegistry<LyricsSessionHost> = HandleRegistry::new();
static SPOTIFY_CANVASES: HandleRegistry<SpotifyCanvasHost> = HandleRegistry::new();
static MEDIA_VOLUME_HOSTS: HandleRegistry<MediaSessionVolumeHost> = HandleRegistry::new();

// ---------------------------------------------------------------------------
// 0. M10 EventQueue Session Helpers (optional direct queue for Media/Lyrics)
// ---------------------------------------------------------------------------

/// Creates an M10 event queue session handle bound to `target_hwnd` (`vn_media_events_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_events_create(target_hwnd: isize, out_session: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_session)?;
        let handle = create_media_event_session(target_hwnd).map_err(to_status)?;
        write_out(out_session, handle)
    })
}

/// Destroys an M10 event queue session handle (`vn_media_events_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_events_destroy(session: i64) -> i32 {
    ffi_guard(|| {
        if !destroy_media_event_session(session) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Drains up to `max_events` queued `MediaEvent` items as a JSON array (`vn_media_events_drain`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_create(
    session_handle: i64,
    config_json: *const u8,
    config_len: u32,
    out_engine: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_engine)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let cfg = unsafe { read_bytes(config_json, config_len) }?;
        let host = MediaEngineHost::new(session_handle, cfg).map_err(to_status)?;
        let handle = MEDIA_ENGINES.insert(host).map_err(to_status)?;
        write_out(out_engine, handle)
    })
}

/// Destroys a `MediaEngine` handle (`vn_media_engine_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_destroy(engine: i64) -> i32 {
    ffi_guard(|| {
        if let Some(host) = MEDIA_ENGINES.acquire(engine) {
            host.destroy();
        }
        if !MEDIA_ENGINES.remove(engine) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Starts event-driven WinRT SMTC and dedicated STA UIA monitoring (`vn_media_engine_start`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_start(engine: i64) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.start().map_err(to_status)
    })
}

/// Stops WinRT SMTC and STA UIA monitoring cleanly (`vn_media_engine_stop`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_stop(engine: i64) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.stop();
        Ok(())
    })
}

/// Serializes the latest published media snapshot as JSON into `out_json` (`vn_media_engine_snapshot`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_snapshot(engine: i64, out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json)?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        let bytes = host.snapshot_json().map_err(to_status)?;
        write_owned_bytes(out_json, bytes)
    })
}

/// Sends a transport control command (`0=Toggle, 1=Next, 2=Prev, 3=Seek`) (`vn_media_engine_transport`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_toggle_pin(
    engine: i64,
    req: *const VnTogglePinRequest,
    out_pinned: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_pinned)?;
        let parsed_req = read_req(req)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let key = unsafe { read_utf8(parsed_req.session_key_utf8, parsed_req.key_len) }?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        let pinned = host.toggle_pin(key, parsed_req.keep_on_change != 0);
        write_out(out_pinned, u8::from(pinned))
    })
}

/// Activates or navigates back on the tracked browser media window (`vn_media_engine_browser_tab_action`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

fn parse_artwork_bounds_req<'a>(
    req: *const VnArtworkBoundsRequest,
) -> Result<ArtworkBoundsInput<'a>, VnStatus> {
    let r = read_req(req)?;
    let len_u32 = u32::try_from(r.pixels_len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
    let pixels = unsafe { read_bytes(r.bgra_pixels, len_u32) }?;
    if r.width <= 0 || r.height <= 0 || r.stride <= 0 {
        return Err(VnStatus::InvalidArg);
    }
    Ok(ArtworkBoundsInput {
        pixels,
        stride: r.stride,
        sw: if r.sw > 0 { r.sw } else { r.width },
        sh: if r.sh > 0 { r.sh } else { r.height },
        width: r.width,
        height: r.height,
        scale_x: if r.scale_x > 0.0 { r.scale_x } else { 1.0 },
        scale_y: if r.scale_y > 0.0 { r.scale_y } else { 1.0 },
    })
}

/// Detects non-letterboxed content bounds in a 32bpp BGRA pixel buffer (`vn_media_artwork_detect_bounds`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_artwork_detect_bounds(
    req: *const VnArtworkBoundsRequest,
    out_bounds: *mut VnArtworkBoundsResult,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bounds)?;
        let input = parse_artwork_bounds_req(req)?;
        let bounds = detect_content_bounds_checked(input).map_err(to_status)?;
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

/// Detects Spotify Desktop's `300x300` SMTC logo card and writes inner square cover bounds (`w = 0, h = 0` when clean).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_artwork_detect_spotify_cover(
    req: *const VnArtworkBoundsRequest,
    out_bounds: *mut VnArtworkBoundsResult,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_bounds)?;
        let input = parse_artwork_bounds_req(req)?;
        let res = detect_spotify_smtc_cover_bounds(input)
            .map_err(to_status)?
            .map_or_else(VnArtworkBoundsResult::default, |b| VnArtworkBoundsResult {
                x: b.x,
                y: b.y,
                w: b.width,
                h: b.height,
            });
        write_out(out_bounds, res)
    })
}

// ---------------------------------------------------------------------------
// 2. Lyrics Session, Async Fetch & Standalone Postcard/KRC Parser
// ---------------------------------------------------------------------------

/// Creates an opaque `LyricsSession` handle (`vn_lyrics_session_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_lyrics_session_destroy(lyrics: i64) -> i32 {
    ffi_guard(|| {
        if !LYRICS_SESSIONS.remove(lyrics) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Schedules an async lyrics search job, returning `job_id` (`vn_lyrics_fetch_async`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_lyrics_fetch_async(
    lyrics: i64,
    req_json: *const u8,
    req_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let bytes = unsafe { read_bytes(req_json, req_len) }?;
        let host = LYRICS_SESSIONS
            .acquire(lyrics)
            .ok_or(VnStatus::InvalidArg)?;
        let job_id = host.fetch_lyrics_async(bytes).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Schedules an async `YouTube` subtitle job, returning `job_id` (`vn_lyrics_fetch_subtitles_async`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_lyrics_fetch_subtitles_async(
    lyrics: i64,
    req: *const VnSubtitleFetchRequest,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let r = read_req(req)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let video_id = unsafe { read_utf8(r.video_id_utf8, r.id_len) }?;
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_lyrics_configure_subtitles(
    lyrics: i64,
    config_json: *const u8,
    config_len: u32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let bytes = unsafe { read_bytes(config_json, config_len) }?;
        let host = LYRICS_SESSIONS
            .acquire(lyrics)
            .ok_or(VnStatus::InvalidArg)?;
        host.configure_subtitles(bytes).map_err(to_status)
    })
}

// ---------------------------------------------------------------------------
// 3. Spotify Canvas & TOTP
// ---------------------------------------------------------------------------

/// Creates a `SpotifyCanvas` handle (`vn_spotify_canvas_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotify_canvas_create(
    session_handle: i64,
    cache_dir_utf8: *const u8,
    dir_len: u32,
    out_canvas: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_canvas)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let cache_dir = unsafe { read_utf8(cache_dir_utf8, dir_len) }?;
        let host = SpotifyCanvasHost::new(session_handle, cache_dir);
        let handle = SPOTIFY_CANVASES.insert(host).map_err(to_status)?;
        write_out(out_canvas, handle)
    })
}

/// Destroys a `SpotifyCanvas` handle (`vn_spotify_canvas_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotify_canvas_destroy(canvas: i64) -> i32 {
    ffi_guard(|| {
        if let Some(host) = SPOTIFY_CANVASES.acquire(canvas) {
            host.cancel_in_flight();
        }
        if !SPOTIFY_CANVASES.remove(canvas) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Schedules an async Spotify Canvas lookup, returning `job_id` (`vn_spotify_canvas_fetch_async`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotify_canvas_fetch_async(
    canvas: i64,
    req_json: *const u8,
    req_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let bytes = unsafe { read_bytes(req_json, req_len) }?;
        let host = SPOTIFY_CANVASES
            .acquire(canvas)
            .ok_or(VnStatus::InvalidArg)?;
        let job_id = host.fetch_async(bytes).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Clears in-memory and disk Spotify Canvas caches (`vn_spotify_canvas_clear_cache`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotify_canvas_clear_cache(canvas: i64) -> i32 {
    ffi_guard(|| {
        let host = SPOTIFY_CANVASES
            .acquire(canvas)
            .ok_or(VnStatus::InvalidArg)?;
        host.clear_cache();
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// 4. Wake Attachment, Browser URL Inspection, YouTube ID & Volume Session ABI 2.2
// ---------------------------------------------------------------------------

/// Attaches or clears the `WM_VNOTCH_WAKE` (`0x8101`) target HWND on an existing M10 event queue (`vn_media_events_set_wake_hwnd`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_events_set_wake_hwnd(events_handle: i64, hwnd: isize) -> i32 {
    ffi_guard(|| {
        let queue = acquire_media_event_session(events_handle).ok_or(VnStatus::InvalidArg)?;
        queue.set_target_hwnd(hwnd);
        Ok(())
    })
}

/// Updates the policy of the currently pinned session without toggling the pin.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_set_keep_pinned(engine: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.set_keep_pinned(enabled != 0);
        Ok(())
    })
}

/// Toggles runtime browser URL inspection on a `MediaEngine` handle (`vn_media_engine_set_browser_url_inspection`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_set_browser_url_inspection(engine: i64, enabled: u8) -> i32 {
    ffi_guard(|| {
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        host.set_browser_url_inspection(enabled != 0);
        Ok(())
    })
}

/// Resolves a fallback HTTPS artwork URL (`YouTube` or `SoundCloud` oEmbed) when SMTC omits real cover art.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_engine_resolve_artwork_url(
    engine: i64,
    req_json: *const u8,
    req_len: u32,
    out_url: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_url)?;
        let host = MEDIA_ENGINES.acquire(engine).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let payload = unsafe { read_bytes(req_json, req_len) }?;
        let url = host
            .resolve_fallback_artwork_url(payload)
            .map_err(to_status)?;
        write_owned_bytes(out_url, url.into_bytes())
    })
}

/// Extracts a normalized 11-char `YouTube` video ID from UTF-8 URL or title text (`vn_media_try_get_youtube_video_id_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_try_get_youtube_video_id_v2(
    input_utf8: *const u8,
    input_len: u32,
    mode: i32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let text = unsafe { read_utf8(input_utf8, input_len) }?;
        match extract_youtube_video_id_with_mode(text, mode) {
            Some(id) if !id.is_empty() => write_owned_bytes(out_utf8, id.into_bytes()),
            _ => write_out(out_utf8, VnOwnedBytes::empty()),
        }
    })
}

/// Computes WASAPI audio session candidate score (`vn_media_session_volume_compute_score_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_session_volume_get_process_name_candidates_v2(
    source_app_id_utf8: *const u8,
    len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let src = unsafe { read_utf8(source_app_id_utf8, len) }?;
        let cands = extract_process_name_candidates(src);
        if cands.is_empty() {
            write_out(out_utf8, VnOwnedBytes::empty())
        } else {
            write_owned_bytes(out_utf8, cands.into_bytes())
        }
    })
}

/// Checks whether a WASAPI session matches `source_app_id` (`vn_media_session_volume_matches_source_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_session_volume_matches_source_v2(
    req: *const VnVolumeSessionMatchReq,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let r = read_req(req)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let disp = unsafe { read_utf8(r.display_name_utf8, r.display_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let sid = unsafe { read_utf8(r.session_id_utf8, r.session_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let iid = unsafe { read_utf8(r.instance_id_utf8, r.instance_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let src = unsafe { read_utf8(r.source_app_id_utf8, r.source_len) }?;
        write_out(
            out_matches,
            u8::from(volume_session_matches_source(disp, sid, iid, src)),
        )
    })
}

/// Resolves matching OS process IDs for `source_app_id` as a JSON `u32` array (`vn_media_session_volume_get_process_ids_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_session_volume_get_process_ids_v2(
    source_app_id_utf8: *const u8,
    len: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json_utf8)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let src = unsafe { read_utf8(source_app_id_utf8, len) }?;
        let pids = resolve_source_process_ids(src);
        let json = serde_json::to_vec(&pids).map_err(|_| VnStatus::Fail)?;
        write_owned_bytes(out_json_utf8, json)
    })
}

/// Evaluates one UI progress render step (`vn_media_progress_eval_render_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_progress_eval_render_v2(
    req: *const VnProgressRenderEvalReq,
    out_eval: *mut VnProgressRenderEvalOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_eval)?;
        let r = read_req(req)?;
        let res = eval_render_progress_step(&RenderProgressEvalInput {
            display_ratio: r.display_ratio,
            raw_target_ratio: r.raw_target_ratio,
            duration_ticks: r.duration_ticks,
            render_now_ticks: r.render_now_ticks,
            suppress_seek_until_ticks: r.suppress_seek_until_ticks,
            allow_backward_until_ticks: r.allow_backward_until_ticks,
            block_backward_until_ticks: r.block_backward_until_ticks,
            pending_anomaly_since_ticks: r.pending_anomaly_since_ticks,
            state: ProgressState::from_raw(r.state),
            flags: r.flags,
        });
        write_out(
            out_eval,
            VnProgressRenderEvalOut {
                next_display_ratio: res.next_display_ratio,
                next_pending_anomaly_ticks: res.next_pending_anomaly_ticks,
                next_suppress_seek_until_ticks: res.next_suppress_seek_until_ticks,
                action: res.action as i32,
                reserved: 0,
            },
        )
    })
}

/// Clamps user UI seek target ticks with end-of-track safety margin (`vn_media_progress_clamp_seek_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_progress_clamp_seek_v2(
    target_ticks: i64,
    duration_ticks: i64,
    out_clamped_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_clamped_ticks)?;
        write_out(
            out_clamped_ticks,
            MediaTransportLogic::clamp_user_seek_target(target_ticks, duration_ticks),
        )
    })
}

/// Classifies whether a session uses browser/web progress tolerances (`vn_media_is_browser_progress_source_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_is_browser_progress_source_v2(
    platform_and_yt_flag: i32,
    app_id_utf8: *const u8,
    app_id_len: u32,
    out_is_browser: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_browser)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let app_id = unsafe { read_utf8(app_id_utf8, app_id_len) }?;
        let plat = MediaPlatform::from_raw(platform_and_yt_flag & 0xFFFF);
        let has_yt_id = (platform_and_yt_flag & (1 << 16)) != 0;
        write_out(
            out_is_browser,
            u8::from(is_browser_progress_source(plat, has_yt_id, app_id)),
        )
    })
}

/// Evaluates whether the logical media session instance changed (`vn_media_has_logical_session_changed_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_has_logical_session_changed_v2(
    req: *const VnLogicalSessionChangeReq,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_changed)?;
        let r = read_req(req)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let last_app = unsafe { read_utf8(r.last_app_utf8, r.last_app_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let last_key = unsafe { read_utf8(r.last_key_utf8, r.last_key_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let curr_app = unsafe { read_utf8(r.curr_app_utf8, r.curr_app_len) }?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let curr_key = unsafe { read_utf8(r.curr_key_utf8, r.curr_key_len) }?;
        write_out(
            out_changed,
            u8::from(has_logical_session_changed(
                last_app, last_key, curr_app, curr_key,
            )),
        )
    })
}

/// Evaluates active lyric index and adaptive next timer wakeup in milliseconds (`vn_lyrics_eval_timeline_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_lyrics_eval_timeline_v2(
    req: *const VnLyricTimelineReq,
    out_eval: *mut LyricTimelineEval,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_eval)?;
        let r = read_req(req)?;
        let ts = read_i64_slice(r.timestamps_ptr, r.count)?;
        write_out(out_eval, eval_lyric_timeline(ts, r.position_ticks, r.flags))
    })
}

/// Normalizes a comma-separated lyrics provider priority list into newline-joined canonical names (`vn_lyrics_normalize_provider_order_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_lyrics_normalize_provider_order_v2(
    raw_utf8: *const u8,
    raw_len: u32,
    is_null: u8,
    out_joined_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_joined_utf8)?;
        let opt_raw = if is_null != 0 {
            None
        } else {
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            Some(unsafe { read_utf8(raw_utf8, raw_len) }?)
        };
        let joined = normalize_provider_order(opt_raw).join("\n");
        write_owned_bytes(out_joined_utf8, joined.into_bytes())
    })
}

/// Creates an opaque `MediaVolumeHandle` (`vn_media_volume_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_volume_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        let handle = MEDIA_VOLUME_HOSTS
            .insert(MediaSessionVolumeHost::new())
            .map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Destroys a `MediaVolumeHandle` (`vn_media_volume_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_volume_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if MEDIA_VOLUME_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Executes a coarse WASAPI per-session volume command (`0=Get, 1=Set, 2=ToggleMute, 3=Invalidate`) (`vn_media_volume_command_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_media_volume_command_v2(
    handle: i64,
    req: *const VnMediaVolumeCommandReq,
    out_res: *mut VnMediaVolumeResultPod,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let host = MEDIA_VOLUME_HOSTS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let r = read_req(req)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let src = unsafe { read_utf8(r.source_app_utf8, r.source_app_len) }?;
        let pids = read_u32_slice(r.override_pids_ptr, r.override_pid_count)?;
        let outcome = match r.op {
            0 => host.try_get_volume(src, pids),
            1 => host.try_set_volume(src, r.target_volume, pids),
            2 => host.try_toggle_mute(src, pids),
            3 => {
                host.invalidate_cache();
                Some((0.0, false))
            }
            _ => return Err(VnStatus::InvalidArg),
        };
        let pod = outcome.map_or_else(VnMediaVolumeResultPod::default, |(vol, muted)| {
            VnMediaVolumeResultPod {
                volume: vol,
                is_muted: u8::from(muted),
                succeeded: 1,
                pad0: 0,
            }
        });
        write_out(out_res, pod)
    })
}
