//! Frozen ABI 2.1 compatibility shims for M10 detection, heuristics, recovery, source, session/timeline, activator, volume, and GSMTC helpers.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 compatibility shims matching C# [LibraryImport] signatures"
)]

use vnotch_core::foundation::catalog_match::normalize_for_loose_match;
use vnotch_core::media::heuristics::{
    PublishedTrackQuery, PublishedTrackSnapshot, ThumbnailSourceInputs, build_source_override_key,
    build_track_identity, classify_thumbnail_sources, extract_core_track_name,
    is_ignored_source_app, is_likely_soundcloud_placeholder_url, is_new_track_for_thumbnail,
    is_same_published_track, is_track_compatible_with_window_title, normalize_track_for_comparison,
    spotify_title_contains_track,
};
use vnotch_core::media::platform::{
    MediaPlatform, WindowTitleDetectInput, classify_app_id, detect_from_app_id,
    detect_from_window_title, detect_platform_from_metadata, detect_single_window_title,
    extract_title_from_window, is_browser_app, is_junk_title, is_known_browser_process,
    parse_soundcloud_title, parse_spotify_title,
};
use vnotch_core::media::policy::{
    DetectionMode, DetectionModeInput, MediaPublishInputs, SessionGapEvalInput,
    SoundCloudPreserveInputs, can_use_browser_window_title_fallback, eval_transient_session_gap,
    evaluate_should_publish, evaluate_spotify_secondary_correction, extract_process_name,
    get_awaiting_metadata_poll_interval_ticks, is_long_hold_source, select_detection_mode,
    should_preserve_soundcloud, should_skip_heartbeat,
};
use vnotch_core::media::progress::{
    EffectiveSnapshotParams, MediaTimelinePolicy, TICKS_PER_SECOND, effective_snapshot_position,
};
use vnotch_core::media::session::{
    TimelineAdvanceState, extract_process_name_candidates, session_switch_hold_seconds,
};
use vnotch_core::media::youtube::extract_youtube_video_id_with_mode;

use super::super::pods::{ensure_out_ptr, write_out};
use super::lyrics::{read_u16_slice, write_u16_buf};
use crate::abi::{VnStatus, ffi_guard};

/// Legacy ABI 2.1 `vn_media_detection_resolve_heartbeat_interval_ms`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_resolve_heartbeat_interval_ms(
    detection_mode: i32,
    out_interval_ms: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_interval_ms)?;
        let ms = match detection_mode {
            0 => 5000,
            3 => 1500,
            _ => 3000,
        };
        write_out(out_interval_ms, ms)
    })
}

/// Legacy ABI 2.1 `vn_media_detection_should_skip_heartbeat`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_should_skip_heartbeat(
    detection_mode: i32,
    last_event_ticks: i64,
    now_utc_ticks: i64,
    out_skip: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_skip)?;
        let mode = match detection_mode {
            0 => DetectionMode::Idle,
            1 => DetectionMode::AwaitingMetadata,
            3 => DetectionMode::ThrottledMedia,
            _ => DetectionMode::EventDriven,
        };
        write_out(
            out_skip,
            u8::from(should_skip_heartbeat(mode, last_event_ticks, now_utc_ticks)),
        )
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnMediaPublishParamsLegacy {
    force_refresh: u8,
    metadata_changed: u8,
    thumbnail_changed: u8,
    playback_changed: u8,
    timeline_changed: u8,
    source_changed: u8,
    seek_capability_changed: u8,
    pip_changed: u8,
    throttle_changed: u8,
    is_throttled: u8,
    is_playing: u8,
    position_ticks: i64,
    last_position_ticks: i64,
    duration_ticks: i64,
    now_utc_ticks: i64,
    startup_sync_until_utc_ticks: i64,
}

/// Legacy ABI 2.1 `vn_media_detection_evaluate_should_publish`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_evaluate_should_publish(
    params: *const core::ffi::c_void,
    out_should_publish: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_should_publish)?;
        if params.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnMediaPublishParams`.
        let p = unsafe { params.cast::<VnMediaPublishParamsLegacy>().read_unaligned() };
        let yes = evaluate_should_publish(&MediaPublishInputs {
            force_refresh: p.force_refresh != 0,
            metadata_changed: p.metadata_changed != 0,
            thumbnail_changed: p.thumbnail_changed != 0,
            playback_changed: p.playback_changed != 0,
            timeline_changed: p.timeline_changed != 0,
            source_changed: p.source_changed != 0,
            seek_capability_changed: p.seek_capability_changed != 0,
            pip_changed: p.pip_changed != 0,
            throttle_changed: p.throttle_changed != 0,
            is_throttled: p.is_throttled != 0,
            is_playing: p.is_playing != 0,
            position_ticks: p.position_ticks,
            last_position_ticks: p.last_position_ticks,
            duration_ticks: p.duration_ticks,
            now_utc_ticks: p.now_utc_ticks,
            startup_sync_until_utc_ticks: p.startup_sync_until_utc_ticks,
        });
        write_out(out_should_publish, u8::from(yes))
    })
}

/// Legacy ABI 2.1 `vn_media_detection_build_session_instance_key`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_build_session_instance_key(
    unk_ptr: isize,
    source_app: *const u16,
    source_app_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_len)?;
        if unk_ptr == 0 || out_buf.is_null() || out_cap <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let app = read_u16_slice(source_app, source_app_len)?;
        let addr = winrt_com_identity_addr(unk_ptr).unwrap_or(unk_ptr.cast_unsigned());
        let formatted = format!("{app}|{addr:X}");
        write_u16_buf(&formatted, out_buf, out_cap, out_len)
    })
}

fn winrt_com_identity_addr(unk_ptr: isize) -> Option<usize> {
    #[cfg(all(windows, not(miri)))]
    {
        use std::ffi::c_void;
        use windows::core::{IUnknown, Interface};
        let raw_ptr = unk_ptr as *mut c_void;
        // SAFETY: `unk_ptr` is a borrowed WinRT `IUnknown*` COM interface pointer; Borrowed skips release.
        let unk = unsafe { IUnknown::from_raw_borrowed(&raw_ptr) }?;
        let qi: IUnknown = unk.cast().ok()?;
        Some(qi.as_raw() as usize)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = unk_ptr;
        None
    }
}

/// Legacy ABI 2.1 `vn_media_detection_extract_process_name`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_extract_process_name(
    source_app: *const u16,
    source_app_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let app = read_u16_slice(source_app, source_app_len)?;
        write_u16_buf(extract_process_name(&app), out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_media_detection_extract_youtube_video_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_extract_youtube_video_id(
    url: *const u16,
    url_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(url, url_len)?;
        let id = extract_youtube_video_id_with_mode(&s, 2).unwrap_or_default();
        write_u16_buf(&id, out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_media_detection_get_spotify_window_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_get_spotify_window_title(
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let title = find_spotify_window_title().unwrap_or_default();
        write_u16_buf(&title, out_buf, out_cap, out_len)
    })
}

fn find_spotify_window_title() -> Option<String> {
    #[cfg(all(windows, not(miri)))]
    {
        use crate::sys::m10::uia_winevent::StaUiaWorker;
        let wins = StaUiaWorker::new().scan_visible_windows();
        wins.into_iter()
            .find(|w| w.process_name.eq_ignore_ascii_case("spotify") && !w.title.trim().is_empty())
            .map(|w| w.title)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        None
    }
}

/// Legacy ABI 2.1 `vn_media_detection_evaluate_spotify_secondary_correction`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_detection_evaluate_spotify_secondary_correction(
    ground_truth: *const u16,
    ground_truth_len: i32,
    current_track: *const u16,
    current_track_len: i32,
    current_artist: *const u16,
    current_artist_len: i32,
    out_track: *mut u16,
    track_cap: i32,
    out_track_len: *mut i32,
    out_artist: *mut u16,
    artist_cap: i32,
    out_artist_len: *mut i32,
    out_corrected: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_corrected)?;
        let gt = read_u16_slice(ground_truth, ground_truth_len)?;
        let ct = read_u16_slice(current_track, current_track_len)?;
        let ca = read_u16_slice(current_artist, current_artist_len)?;
        if let Some((nt, na)) = evaluate_spotify_secondary_correction(&gt, &ct, &ca) {
            write_u16_buf(nt, out_track, track_cap, out_track_len)?;
            write_u16_buf(na, out_artist, artist_cap, out_artist_len)?;
            write_out(out_corrected, 1u8)
        } else {
            ensure_out_ptr(out_track_len)?;
            ensure_out_ptr(out_artist_len)?;
            write_out(out_track_len, 0)?;
            write_out(out_artist_len, 0)?;
            write_out(out_corrected, 0u8)
        }
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_build_track_identity`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_build_track_identity(
    track_ptr: *const u16,
    track_len: i32,
    artist_ptr: *const u16,
    artist_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let t = read_u16_slice(track_ptr, track_len)?;
        let a = read_u16_slice(artist_ptr, artist_len)?;
        write_u16_buf(&build_track_identity(&t, &a), out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_build_source_override_key`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_build_source_override_key(
    session_key_ptr: *const u16,
    session_key_len: i32,
    app_id_ptr: *const u16,
    app_id_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let sk = read_u16_slice(session_key_ptr, session_key_len)?;
        let app = read_u16_slice(app_id_ptr, app_id_len)?;
        write_u16_buf(
            &build_source_override_key(&sk, &app),
            out_buf,
            out_cap,
            out_len,
        )
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_is_track_compatible_with_window_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_is_track_compatible_with_window_title(
    track_ptr: *const u16,
    track_len: i32,
    title_ptr: *const u16,
    title_len: i32,
    out_compatible: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_compatible)?;
        let t = read_u16_slice(track_ptr, track_len)?;
        let title = read_u16_slice(title_ptr, title_len)?;
        write_out(
            out_compatible,
            u8::from(is_track_compatible_with_window_title(&t, &title)),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_is_ignored_source_app`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_is_ignored_source_app(
    app_id_ptr: *const u16,
    app_id_len: i32,
    out_ignored: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ignored)?;
        let app = read_u16_slice(app_id_ptr, app_id_len)?;
        write_out(out_ignored, u8::from(is_ignored_source_app(&app)))
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_is_likely_soundcloud_placeholder_url`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_is_likely_soundcloud_placeholder_url(
    url_ptr: *const u16,
    url_len: i32,
    out_is_placeholder: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_placeholder)?;
        let u = read_u16_slice(url_ptr, url_len)?;
        write_out(
            out_is_placeholder,
            u8::from(is_likely_soundcloud_placeholder_url(&u)),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_normalize_track_for_comparison`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_normalize_track_for_comparison(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(text_ptr, text_len)?;
        write_u16_buf(
            &normalize_track_for_comparison(&s),
            out_buf,
            out_cap,
            out_len,
        )
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_extract_core_track_name`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_extract_core_track_name(
    track_ptr: *const u16,
    track_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(track_ptr, track_len)?;
        write_u16_buf(extract_core_track_name(&s), out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_media_heuristics_spotify_title_contains_track`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_heuristics_spotify_title_contains_track(
    title_ptr: *const u16,
    title_len: i32,
    track_ptr: *const u16,
    track_len: i32,
    out_contains: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_contains)?;
        let title = read_u16_slice(title_ptr, title_len)?;
        let track = read_u16_slice(track_ptr, track_len)?;
        write_out(
            out_contains,
            u8::from(spotify_title_contains_track(&title, &track)),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_recovery_select_detection_mode`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_recovery_select_detection_mode(
    is_any_playing: u8,
    cur_track_ptr: *const u16,
    cur_track_len: i32,
    is_throttled: u8,
    is_session_gap_recovery: u8,
    out_mode: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_mode)?;
        let cur = read_u16_slice(cur_track_ptr, cur_track_len)?;
        let mode = select_detection_mode(&DetectionModeInput {
            is_any_playing: is_any_playing != 0,
            cur_track: &cur,
            is_throttled: is_throttled != 0,
            is_session_gap_recovery: is_session_gap_recovery != 0,
        });
        write_out(out_mode, mode as i32)
    })
}

/// Legacy ABI 2.1 `vn_media_recovery_get_poll_interval_ticks`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_recovery_get_poll_interval_ticks(
    elapsed_ticks: i64,
    out_interval_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_interval_ticks)?;
        write_out(
            out_interval_ticks,
            get_awaiting_metadata_poll_interval_ticks(elapsed_ticks),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_recovery_can_use_browser_title_fallback`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_recovery_can_use_browser_title_fallback(
    is_spotify_playing: u8,
    media_source_ptr: *const u16,
    media_source_len: i32,
    out_can_use: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_can_use)?;
        let src = read_u16_slice(media_source_ptr, media_source_len)?;
        write_out(
            out_can_use,
            u8::from(can_use_browser_window_title_fallback(
                is_spotify_playing != 0,
                &src,
            )),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_recovery_should_continue_after_junk_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_recovery_should_continue_after_junk_title(
    is_junk: u8,
    is_browser_session: u8,
    out_continue: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_continue)?;
        write_out(
            out_continue,
            u8::from(is_junk != 0 && is_browser_session != 0),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_recovery_should_suppress_active_empty_publish`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_recovery_should_suppress_active_empty_publish(
    is_any_playing: u8,
    cur_track_ptr: *const u16,
    cur_track_len: i32,
    out_suppress: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_suppress)?;
        let cur = read_u16_slice(cur_track_ptr, cur_track_len)?;
        write_out(
            out_suppress,
            u8::from(is_any_playing != 0 && cur.trim().is_empty()),
        )
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnTransientSessionGapDecisionLegacy {
    should_hold: u8,
    gap_started_utc_ticks: i64,
}

/// Legacy ABI 2.1 `vn_media_recovery_eval_transient_session_gap`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_recovery_eval_transient_session_gap(
    has_resolved_session: u8,
    has_stable_track: u8,
    last_source_ptr: *const u16,
    last_source_len: i32,
    gap_started_utc_ticks: i64,
    now_utc_ticks: i64,
    out_decision: *mut core::ffi::c_void,
) -> i32 {
    ffi_guard(|| {
        if out_decision.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let src = read_u16_slice(last_source_ptr, last_source_len)?;
        let (hold, started) = eval_transient_session_gap(&SessionGapEvalInput {
            has_resolved_session: has_resolved_session != 0,
            has_stable_track: has_stable_track != 0,
            last_source: &src,
            gap_started_utc_ticks,
            now_utc_ticks,
        });
        let packed = VnTransientSessionGapDecisionLegacy {
            should_hold: u8::from(hold),
            gap_started_utc_ticks: started,
        };
        // SAFETY: `out_decision` is non-null caller buffer for `VnTransientSessionGapDecision`.
        unsafe {
            out_decision
                .cast::<VnTransientSessionGapDecisionLegacy>()
                .write_unaligned(packed);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_media_pin_reconnect_has_expired`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_pin_reconnect_has_expired(
    waiting: u8,
    elapsed_ticks: i64,
    grace_period_ticks: i64,
    out_expired: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_expired)?;
        write_out(
            out_expired,
            u8::from(waiting != 0 && elapsed_ticks >= grace_period_ticks),
        )
    })
}

/// Legacy ABI 2.1 `vn_media_pin_reconnect_remaining_ticks`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_pin_reconnect_remaining_ticks(
    elapsed_ticks: i64,
    grace_period_ticks: i64,
    out_remaining_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_remaining_ticks)?;
        write_out(out_remaining_ticks, grace_period_ticks - elapsed_ticks)
    })
}

/// Legacy ABI 2.1 `vn_media_progress_has_logical_session_changed`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_progress_has_logical_session_changed(
    last_app_ptr: *const u16,
    last_app_len: i32,
    last_key_ptr: *const u16,
    last_key_len: i32,
    cur_app_ptr: *const u16,
    cur_app_len: i32,
    cur_key_ptr: *const u16,
    cur_key_len: i32,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_changed)?;
        let la = read_u16_slice(last_app_ptr, last_app_len)?;
        let lk = read_u16_slice(last_key_ptr, last_key_len)?;
        let ca = read_u16_slice(cur_app_ptr, cur_app_len)?;
        let ck = read_u16_slice(cur_key_ptr, cur_key_len)?;
        let changed = !la.eq_ignore_ascii_case(&ca) || lk != ck;
        write_out(out_changed, u8::from(changed))
    })
}

/// Legacy ABI 2.1 `vn_media_protocol_validate_scalars`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_protocol_validate_scalars(
    schema_version: i32,
    totp_ver_ptr: *const u16,
    totp_ver_len: i32,
    secret_b64_len: i32,
    secret_decoded_len: i32,
    find_hash_ptr: *const u16,
    find_hash_len: i32,
    canvas_hash_ptr: *const u16,
    canvas_hash_len: i32,
    yt_key_ptr: *const u16,
    yt_key_len: i32,
    yt_ver_ptr: *const u16,
    yt_ver_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        let tv = read_u16_slice(totp_ver_ptr, totp_ver_len)?;
        let fh = read_u16_slice(find_hash_ptr, find_hash_len)?;
        let ch = read_u16_slice(canvas_hash_ptr, canvas_hash_len)?;
        let yk = read_u16_slice(yt_key_ptr, yt_key_len)?;
        let yv = read_u16_slice(yt_ver_ptr, yt_ver_len)?;
        let is_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let ok = schema_version == 1
            && !tv.is_empty()
            && tv.len() <= 8
            && tv.bytes().all(|b| b.is_ascii_digit())
            && (1..=512).contains(&secret_b64_len)
            && (16..=256).contains(&secret_decoded_len)
            && is_hex64(&fh)
            && is_hex64(&ch)
            && !yk.is_empty()
            && yk.len() <= 256
            && yk
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            && !yv.is_empty()
            && yv.len() <= 32
            && yv.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        write_out(out_valid, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_media_protocol_is_allowed_host_basic`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_protocol_is_allowed_host_basic(
    host_ptr: *const u16,
    host_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        let host = read_u16_slice(host_ptr, host_len)?;
        let ok = !host.is_empty()
            && host.len() <= 253
            && host.trim().len() == host.len()
            && host.contains('.')
            && !host.ends_with('.')
            && !host.to_ascii_lowercase().ends_with(".localhost")
            && !host.to_ascii_lowercase().ends_with(".local");
        write_out(out_valid, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_media_session_volume_extract_candidates`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_extract_candidates(
    source_app_ptr: *const u16,
    source_app_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let app = read_u16_slice(source_app_ptr, source_app_len)?;
        write_u16_buf(
            &extract_process_name_candidates(&app),
            out_buf,
            out_cap,
            out_len,
        )
    })
}

/// Legacy ABI 2.1 `vn_media_session_volume_get_process_ids`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_session_volume_get_process_ids(
    source: *const u16,
    source_length: i32,
    process_ids: *mut u32,
    capacity: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_count)?;
        if capacity < 0 || (capacity > 0 && process_ids.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let src = read_u16_slice(source, source_length)?;
        let trimmed = src.trim();
        if trimmed.is_empty() {
            return write_out(out_count, 0);
        }
        let ids = resolve_volume_process_ids(trimmed);
        let total = i32::try_from(ids.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_count, total)?;
        if total > capacity {
            return Err(VnStatus::BufferTooSmall);
        }
        if total > 0 {
            // SAFETY: Validated `process_ids` has capacity >= `ids.len()`.
            unsafe {
                std::ptr::copy_nonoverlapping(ids.as_ptr(), process_ids, ids.len());
            }
        }
        Ok(())
    })
}

fn resolve_volume_process_ids(source: &str) -> Vec<u32> {
    #[cfg(all(windows, not(miri)))]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPPROCESS,
        };
        let candidates = extract_process_name_candidates(source);
        // SAFETY: `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS)` handle is closed before returning.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return Vec::new();
            }
            let out = collect_matching_pids(snap, &candidates);
            CloseHandle(snap);
            out
        }
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = source;
        Vec::new()
    }
}

#[cfg(all(windows, not(miri)))]
unsafe fn collect_matching_pids(
    snap: windows_sys::Win32::Foundation::HANDLE,
    candidates: &str,
) -> Vec<u32> {
    use vnotch_core::media::session::matches_executable;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        PROCESSENTRY32W, Process32FirstW, Process32NextW,
    };
    let mut out = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(core::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: Caller passes a valid toolhelp snapshot handle with initialized `entry.dwSize`.
    if unsafe { Process32FirstW(snap, &raw mut entry) } == 0 {
        return out;
    }
    loop {
        let nul = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let exe = String::from_utf16_lossy(&entry.szExeFile[..nul]);
        if matches_executable(&exe, candidates) {
            out.push(entry.th32ProcessID);
        }
        // SAFETY: `snap` and `entry` remain valid across `Process32NextW` iteration.
        if unsafe { Process32NextW(snap, &raw mut entry) } == 0 {
            break;
        }
    }
    out
}

/// Legacy ABI 2.1 `vn_media_source_cache_matches_source`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_source_cache_matches_source(
    cached_source: *const u16,
    cached_len: i32,
    expected_source: *const u16,
    expected_len: i32,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let c = read_u16_slice(cached_source, cached_len)?;
        let e = read_u16_slice(expected_source, expected_len)?;
        write_out(out_matches, u8::from(c.eq_ignore_ascii_case(&e)))
    })
}

/// Legacy ABI 2.1 `vn_media_source_classify_app_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_source_classify_app_id(
    app_ptr: *const u16,
    app_len: i32,
    out_platform: *mut i32,
    out_is_spotify_playing: *mut u8,
    out_set_running: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_platform)?;
        ensure_out_ptr(out_is_spotify_playing)?;
        ensure_out_ptr(out_set_running)?;
        let app = read_u16_slice(app_ptr, app_len)?;
        let cls = classify_app_id(&app);
        write_out(out_platform, cls.platform as i32)?;
        write_out(out_is_spotify_playing, u8::from(cls.is_spotify_playing))?;
        write_out(out_set_running, u8::from(cls.set_running))
    })
}

/// Legacy ABI 2.1 `vn_media_source_detect_from_metadata`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_source_detect_from_metadata(
    title_ptr: *const u16,
    title_len: i32,
    artist_ptr: *const u16,
    artist_len: i32,
    album_ptr: *const u16,
    album_len: i32,
    out_platform: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_platform)?;
        let t = read_u16_slice(title_ptr, title_len)?;
        let a = read_u16_slice(artist_ptr, artist_len)?;
        let al = read_u16_slice(album_ptr, album_len)?;
        write_out(
            out_platform,
            detect_platform_from_metadata(&t, &a, &al) as i32,
        )
    })
}

/// Legacy ABI 2.1 `vn_media_source_detect_from_window_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_source_detect_from_window_title(
    win_title_ptr: *const u16,
    win_title_len: i32,
    track_lower_ptr: *const u16,
    track_lower_len: i32,
    track_norm_ptr: *const u16,
    track_norm_len: i32,
    has_track: u8,
    cur_track_ptr: *const u16,
    cur_track_len: i32,
    out_platform: *mut i32,
    out_matched: *mut u8,
    out_better_track_buf: *mut u16,
    out_better_track_cap: i32,
    out_better_track_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_platform)?;
        ensure_out_ptr(out_matched)?;
        ensure_out_ptr(out_better_track_len)?;
        let wt = read_u16_slice(win_title_ptr, win_title_len)?;
        let tl = read_u16_slice(track_lower_ptr, track_lower_len)?;
        let tn = read_u16_slice(track_norm_ptr, track_norm_len)?;
        let ct = read_u16_slice(cur_track_ptr, cur_track_len)?;
        let res = detect_from_window_title(&WindowTitleDetectInput {
            win_title: &wt,
            track_lower: &tl,
            track_norm: &tn,
            has_track: has_track != 0,
            cur_track: &ct,
        });
        if let Some((plat, better_opt)) = res {
            write_out(out_platform, plat as i32)?;
            write_out(out_matched, 1u8)?;
            if let Some(better) = better_opt {
                return write_u16_buf(
                    &better,
                    out_better_track_buf,
                    out_better_track_cap,
                    out_better_track_len,
                );
            }
        } else {
            write_out(out_platform, 0i32)?;
            write_out(out_matched, 0u8)?;
        }
        write_out(out_better_track_len, 0)
    })
}

/// Legacy ABI 2.1 `vn_media_source_is_junk_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_source_is_junk_title(
    title_ptr: *const u16,
    title_len: i32,
    artist_ptr: *const u16,
    artist_len: i32,
    out_is_junk: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_junk)?;
        let t = read_u16_slice(title_ptr, title_len)?;
        let a = read_u16_slice(artist_ptr, artist_len)?;
        write_out(out_is_junk, u8::from(is_junk_title(&t, &a)))
    })
}

/// Legacy ABI 2.1 `vn_media_timing_is_long_hold_source`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_timing_is_long_hold_source(
    src_ptr: *const u16,
    src_len: i32,
    out_long_hold: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_long_hold)?;
        let src = read_u16_slice(src_ptr, src_len)?;
        write_out(out_long_hold, u8::from(is_long_hold_source(&src)))
    })
}

/// Legacy ABI 2.1 `vn_media_timing_should_preserve_soundcloud`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_timing_should_preserve_soundcloud(
    media_source_ptr: *const u16,
    media_source_len: i32,
    cur_track_ptr: *const u16,
    cur_track_len: i32,
    cur_artist_ptr: *const u16,
    cur_artist_len: i32,
    source_app_id_ptr: *const u16,
    source_app_id_len: i32,
    session_key_ptr: *const u16,
    session_key_len: i32,
    last_source_ptr: *const u16,
    last_source_len: i32,
    last_session_key_ptr: *const u16,
    last_session_key_len: i32,
    last_meta_change_ticks: i64,
    now_ticks: i64,
    has_session_override: u8,
    session_override_ptr: *const u16,
    session_override_len: i32,
    freshness_seconds: f64,
    out_preserve: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_preserve)?;
        let ms = read_u16_slice(media_source_ptr, media_source_len)?;
        let ct = read_u16_slice(cur_track_ptr, cur_track_len)?;
        let ca = read_u16_slice(cur_artist_ptr, cur_artist_len)?;
        let sa = read_u16_slice(source_app_id_ptr, source_app_id_len)?;
        let sk = read_u16_slice(session_key_ptr, session_key_len)?;
        let ls = read_u16_slice(last_source_ptr, last_source_len)?;
        let lsk = read_u16_slice(last_session_key_ptr, last_session_key_len)?;
        let so = read_u16_slice(session_override_ptr, session_override_len)?;
        let ok = should_preserve_soundcloud(&SoundCloudPreserveInputs {
            media_source: &ms,
            current_track: &ct,
            current_artist: &ca,
            source_app_id: &sa,
            session_key: &sk,
            last_source: &ls,
            last_session_key: &lsk,
            last_meta_change_ticks,
            now_ticks,
            has_session_override: has_session_override != 0,
            session_override: &so,
            freshness_seconds,
        });
        write_out(out_preserve, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_media_update_queue_same_track`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_update_queue_same_track(
    left_track: *const u16,
    left_track_len: i32,
    right_track: *const u16,
    right_track_len: i32,
    left_artist: *const u16,
    left_artist_len: i32,
    right_artist: *const u16,
    right_artist_len: i32,
    left_source: *const u16,
    left_source_len: i32,
    right_source: *const u16,
    right_source_len: i32,
    left_session_key: *const u16,
    left_session_len: i32,
    right_session_key: *const u16,
    right_session_len: i32,
    out_same: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_same)?;
        let lt = read_u16_slice(left_track, left_track_len)?;
        let rt = read_u16_slice(right_track, right_track_len)?;
        let la = read_u16_slice(left_artist, left_artist_len)?;
        let ra = read_u16_slice(right_artist, right_artist_len)?;
        let ls = read_u16_slice(left_source, left_source_len)?;
        let rs = read_u16_slice(right_source, right_source_len)?;
        let lk = read_u16_slice(left_session_key, left_session_len)?;
        let rk = read_u16_slice(right_session_key, right_session_len)?;
        let same = is_same_published_track(
            &PublishedTrackSnapshot {
                track_identity: build_track_identity(&lt, &la),
                track_only_identity: build_track_identity(&lt, ""),
                app_id: ls,
                session_key: lk,
            },
            PublishedTrackQuery {
                track: &rt,
                artist: &ra,
                app_id: &rs,
                session_key: &rk,
            },
        );
        write_out(out_same, u8::from(same))
    })
}

/// Legacy ABI 2.1 `vn_mediaactivator_is_browser_process`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediaactivator_is_browser_process(
    proc_name: *const u16,
    proc_len: i32,
    out_is_browser: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_browser)?;
        let name = read_u16_slice(proc_name, proc_len)?;
        write_out(out_is_browser, u8::from(is_known_browser_process(&name)))
    })
}

/// Legacy ABI 2.1 `vn_mediaactivator_is_chromium_window`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediaactivator_is_chromium_window(
    hwnd_val: isize,
    out_is_chromium: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_chromium)?;
        let is_chr = check_is_chromium_window(hwnd_val);
        write_out(out_is_chromium, u8::from(is_chr))
    })
}

fn check_is_chromium_window(hwnd_val: isize) -> bool {
    #[cfg(all(windows, not(miri)))]
    {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
        if hwnd_val == 0 {
            return false;
        }
        let mut cls = [0u16; 64];
        // SAFETY: `GetClassNameW` safely validates `hwnd` and writes at most 64 u16 units.
        let len = unsafe { GetClassNameW(hwnd_val as HWND, cls.as_mut_ptr(), 63) };
        if len <= 0 {
            return false;
        }
        let s = String::from_utf16_lossy(&cls[..usize::try_from(len).unwrap_or(0)]);
        s.starts_with("Chrome_WidgetWin")
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = hwnd_val;
        false
    }
}

/// Legacy ABI 2.1 `vn_mediaactivator_try_activate_window`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediaactivator_try_activate_window(
    hwnd_val: isize,
    out_activated: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_activated)?;
        #[cfg(all(windows, not(miri)))]
        let ok = crate::sys::m10::uia_winevent::win32_sta::activate_hwnd_only(hwnd_val);
        #[cfg(not(all(windows, not(miri))))]
        let ok = {
            let _ = hwnd_val;
            false
        };
        write_out(out_activated, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_media_browser_tab_action`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_browser_tab_action(
    windows: *const isize,
    count: i32,
    back: u8,
    track: *const u16,
    track_length: i32,
    artist: *const u16,
    artist_length: i32,
    youtube_title: *const u16,
    youtube_title_length: i32,
    youtube_id: *const u16,
    youtube_id_length: i32,
    source: *const u16,
    source_length: i32,
    platform: i32,
    out_success: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_success)?;
        if count < 0 || (count > 0 && windows.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let win_cnt = usize::try_from(count).unwrap_or(0);
        let win_slice = if win_cnt == 0 {
            &[]
        } else {
            // SAFETY: Validated non-null `windows` pointer of length `win_cnt`.
            unsafe { core::slice::from_raw_parts(windows, win_cnt) }
        };
        let tr = read_u16_slice(track, track_length)?;
        let ar = read_u16_slice(artist, artist_length)?;
        let yt = read_u16_slice(youtube_title, youtube_title_length)?;
        let yid = read_u16_slice(youtube_id, youtube_id_length)?;
        let src = read_u16_slice(source, source_length)?;
        let ok = dispatch_browser_tab_action(
            win_slice,
            back != 0,
            (&tr, &ar, &yt, &yid, &src),
            platform,
        );
        write_out(out_success, u8::from(ok))
    })
}

fn dispatch_browser_tab_action(
    win_slice: &[isize],
    back: bool,
    texts: (&str, &str, &str, &str, &str),
    platform: i32,
) -> bool {
    let (tr, ar, yt, yid, src) = texts;
    #[cfg(all(windows, not(miri)))]
    return crate::sys::m10::uia_com::activate_or_back_browser_tab(
        win_slice,
        &crate::sys::m10::uia_com::TabActionQuery {
            back,
            track: tr,
            artist: ar,
            youtube_title: yt,
            youtube_id: yid,
            source: src,
            platform,
        },
    );
    #[cfg(not(all(windows, not(miri))))]
    {
        let _ = (win_slice, back, tr, ar, yt, yid, src, platform);
        false
    }
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnTimelineAdvanceStateLegacy {
    last_timeline_position_ticks: i64,
    last_timeline_sample_utc_ticks: i64,
    last_position_advance_utc_ticks: i64,
    has_timeline_position: u8,
    has_timeline_sample: u8,
    has_position_advance: u8,
}

/// Legacy ABI 2.1 `vn_mediasess_record_timeline_position`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediasess_record_timeline_position(
    state_ptr: *mut core::ffi::c_void,
    position_ticks: i64,
    now_utc_ticks: i64,
    out_result: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_result)?;
        if state_ptr.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnTimelineAdvanceState`.
        let raw = unsafe {
            state_ptr
                .cast::<VnTimelineAdvanceStateLegacy>()
                .read_unaligned()
        };
        let mut st = TimelineAdvanceState {
            last_timeline_position_ticks: raw.last_timeline_position_ticks,
            last_timeline_sample_utc_ticks: raw.last_timeline_sample_utc_ticks,
            last_position_advance_utc_ticks: raw.last_position_advance_utc_ticks,
            has_timeline_position: raw.has_timeline_position != 0,
            has_timeline_sample: raw.has_timeline_sample != 0,
            has_position_advance: raw.has_position_advance != 0,
        };
        let res = st.record_position(position_ticks, now_utc_ticks);
        let updated = VnTimelineAdvanceStateLegacy {
            last_timeline_position_ticks: st.last_timeline_position_ticks,
            last_timeline_sample_utc_ticks: st.last_timeline_sample_utc_ticks,
            last_position_advance_utc_ticks: st.last_position_advance_utc_ticks,
            has_timeline_position: u8::from(st.has_timeline_position),
            has_timeline_sample: u8::from(st.has_timeline_sample),
            has_position_advance: u8::from(st.has_position_advance),
        };
        // SAFETY: Non-null mutable caller pointer.
        unsafe {
            state_ptr
                .cast::<VnTimelineAdvanceStateLegacy>()
                .write_unaligned(updated);
        }
        write_out(out_result, res as i32)
    })
}

/// Legacy ABI 2.1 `vn_mediasess_is_recently_advancing`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mediasess_is_recently_advancing(
    state_ptr: *const core::ffi::c_void,
    now_utc_ticks: i64,
    window_ticks: i64,
    out_advancing: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_advancing)?;
        if state_ptr.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnTimelineAdvanceState`.
        let raw = unsafe {
            state_ptr
                .cast::<VnTimelineAdvanceStateLegacy>()
                .read_unaligned()
        };
        let st = TimelineAdvanceState {
            last_timeline_position_ticks: raw.last_timeline_position_ticks,
            last_timeline_sample_utc_ticks: raw.last_timeline_sample_utc_ticks,
            last_position_advance_utc_ticks: raw.last_position_advance_utc_ticks,
            has_timeline_position: raw.has_timeline_position != 0,
            has_timeline_sample: raw.has_timeline_sample != 0,
            has_position_advance: raw.has_position_advance != 0,
        };
        write_out(
            out_advancing,
            u8::from(st.is_recently_advancing(now_utc_ticks, window_ticks)),
        )
    })
}

/// Legacy ABI 2.1 `vn_progress_engine_effective_snapshot_position`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_progress_engine_effective_snapshot_position(
    pos_ticks: i64,
    dur_ticks: i64,
    is_playing: u8,
    is_youtube: u8,
    is_indeterminate_effective: u8,
    playback_rate: f64,
    snapshot_ts_ticks: i64,
    now_utc_ticks: i64,
    out_effective_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_effective_ticks)?;
        let res = effective_snapshot_position(EffectiveSnapshotParams {
            position_ticks: pos_ticks,
            duration_ticks: dur_ticks,
            is_playing: is_playing != 0,
            is_youtube: is_youtube != 0,
            is_indeterminate_effective: is_indeterminate_effective != 0,
            playback_rate,
            snapshot_ts_ticks,
            now_utc_ticks,
        });
        write_out(out_effective_ticks, res)
    })
}

/// Legacy ABI 2.1 `vn_session_switch_hold_seconds`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_session_switch_hold_seconds(
    current_is_premium: u8,
    out_seconds: *mut f64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_seconds)?;
        write_out(
            out_seconds,
            session_switch_hold_seconds(current_is_premium != 0),
        )
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnTimelineClassifierStateLegacy {
    last_end_ticks: i64,
    last_end_observed_utc_ticks: i64,
    has_last_end_observed: u8,
    growth_samples: i32,
    is_live: u8,
    was_playing: u8,
}

/// Legacy ABI 2.1 `vn_timeline_classifier_observe`.
#[unsafe(no_mangle)]
#[allow(
    clippy::cast_precision_loss,
    reason = "Tick spans <= 30d fit cleanly in f64"
)]
pub extern "system" fn vn_timeline_classifier_observe(
    state_ptr: *mut core::ffi::c_void,
    identity_changed: u8,
    end_time_ticks: i64,
    seek_window_start_ticks: i64,
    now_utc_ticks: i64,
    is_playing: u8,
    out_is_live: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_live)?;
        if state_ptr.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnTimelineClassifierState`.
        let mut s = unsafe {
            state_ptr
                .cast::<VnTimelineClassifierStateLegacy>()
                .read_unaligned()
        };
        step_timeline_classifier(
            &mut s,
            (identity_changed != 0, is_playing != 0),
            (end_time_ticks, seek_window_start_ticks, now_utc_ticks),
        );
        // SAFETY: Non-null caller pointer.
        unsafe {
            state_ptr
                .cast::<VnTimelineClassifierStateLegacy>()
                .write_unaligned(s);
        }
        write_out(out_is_live, s.is_live)
    })
}

fn reset_classifier_state() -> VnTimelineClassifierStateLegacy {
    VnTimelineClassifierStateLegacy {
        last_end_ticks: 0,
        last_end_observed_utc_ticks: 0,
        has_last_end_observed: 0,
        growth_samples: 0,
        is_live: 0,
        was_playing: 0,
    }
}

fn step_timeline_classifier(
    s: &mut VnTimelineClassifierStateLegacy,
    flags: (bool, bool),
    ticks: (i64, i64, i64),
) {
    let (identity_changed, is_playing) = flags;
    let (end_time_ticks, seek_window_start_ticks, now_utc_ticks) = ticks;
    if identity_changed
        || end_time_ticks < s.last_end_ticks
        || (s.has_last_end_observed != 0 && now_utc_ticks < s.last_end_observed_utc_ticks)
    {
        *s = reset_classifier_state();
    }
    if seek_window_start_ticks > 0 {
        s.is_live = 1;
    }
    let resumed = is_playing && s.was_playing == 0 && s.has_last_end_observed != 0;
    if resumed {
        s.last_end_ticks = end_time_ticks;
        s.last_end_observed_utc_ticks = now_utc_ticks;
        s.has_last_end_observed = 1;
    } else if s.has_last_end_observed != 0 {
        observe_end_growth(
            s,
            end_time_ticks,
            seek_window_start_ticks,
            (now_utc_ticks, is_playing),
        );
    }
    if end_time_ticks != s.last_end_ticks || s.has_last_end_observed == 0 {
        s.last_end_ticks = end_time_ticks;
        s.last_end_observed_utc_ticks = now_utc_ticks;
        s.has_last_end_observed = 1;
    }
    s.was_playing = u8::from(is_playing);
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Tick spans <= 30d fit cleanly in f64"
)]
fn observe_end_growth(
    s: &mut VnTimelineClassifierStateLegacy,
    end_time_ticks: i64,
    seek_window_start_ticks: i64,
    state: (i64, bool),
) {
    let (now_utc_ticks, is_playing) = state;
    let elapsed = ((now_utc_ticks - s.last_end_observed_utc_ticks) as f64) / 10_000_000.0;
    let growth = ((end_time_ticks - s.last_end_ticks) as f64) / 10_000_000.0;
    if growth > 0.0 {
        let tol = 0.75_f64.max(elapsed * 0.25);
        let grows =
            (0.5..=15.0).contains(&elapsed) && growth >= 0.5 && (growth - elapsed).abs() <= tol;
        s.growth_samples = if grows { s.growth_samples + 1 } else { 0 };
        if s.growth_samples >= 2 {
            s.is_live = 1;
        } else if !grows && seek_window_start_ticks <= 0 {
            s.is_live = 0;
        }
    } else if is_playing && elapsed > 15.0 && seek_window_start_ticks <= 0 {
        s.is_live = 0;
        s.growth_samples = 0;
    }
}

/// Legacy ABI 2.1 `vn_timelinesim_is_at_end_stuck`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_timelinesim_is_at_end_stuck(
    progress: f64,
    now_utc_ticks: i64,
    last_metadata_change_ticks: i64,
    threshold_ticks: i64,
    out_stuck: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_stuck)?;
        let stuck =
            progress > 0.98 && (now_utc_ticks - last_metadata_change_ticks) > threshold_ticks;
        write_out(out_stuck, u8::from(stuck))
    })
}

/// Legacy ABI 2.1 `vn_timelinesim_compute_position_ticks`.
#[unsafe(no_mangle)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Timeline simulation tick/second conversion matches MediaTimelineSimulator.cpp"
)]
pub extern "system" fn vn_timelinesim_compute_position_ticks(
    sim_base_position_ticks: i64,
    sim_base_wall_utc_ticks: i64,
    now_utc_ticks: i64,
    playback_rate: f64,
    duration_ticks: i64,
    at_end_stuck: u8,
    out_sim_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_sim_ticks)?;
        let elapsed_secs =
            ((now_utc_ticks - sim_base_wall_utc_ticks) as f64) / (TICKS_PER_SECOND as f64);
        let mut sim = sim_base_position_ticks
            + ((elapsed_secs * playback_rate * (TICKS_PER_SECOND as f64)) as i64);
        if at_end_stuck == 0 && duration_ticks > 0 && sim > duration_ticks {
            sim = duration_ticks;
        }
        write_out(out_sim_ticks, sim)
    })
}

/// Legacy ABI 2.1 `vn_timeline_policy_has_finite_duration`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_timeline_policy_has_finite_duration(
    duration_ticks: i64,
    out_finite: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_finite)?;
        write_out(
            out_finite,
            u8::from(MediaTimelinePolicy::has_finite_duration(duration_ticks)),
        )
    })
}

/// Legacy ABI 2.1 `vn_timeline_policy_is_indeterminate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_timeline_policy_is_indeterminate(
    duration_ticks: i64,
    reported_indeterminate: u8,
    out_indeterminate: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_indeterminate)?;
        write_out(
            out_indeterminate,
            u8::from(MediaTimelinePolicy::is_indeterminate(
                duration_ticks,
                reported_indeterminate != 0,
            )),
        )
    })
}

/// Legacy ABI 2.1 `vn_published_track_is_same_track`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_published_track_is_same_track(
    last_track_id_ptr: *const u16,
    last_track_id_len: i32,
    last_track_only_ptr: *const u16,
    last_track_only_len: i32,
    last_app_id_ptr: *const u16,
    last_app_id_len: i32,
    last_session_key_ptr: *const u16,
    last_session_key_len: i32,
    exp_track_ptr: *const u16,
    exp_track_len: i32,
    exp_artist_ptr: *const u16,
    exp_artist_len: i32,
    exp_app_id_ptr: *const u16,
    exp_app_id_len: i32,
    exp_session_key_ptr: *const u16,
    exp_session_key_len: i32,
    out_same: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_same)?;
        let last = PublishedTrackSnapshot {
            track_identity: read_u16_slice(last_track_id_ptr, last_track_id_len)?,
            track_only_identity: read_u16_slice(last_track_only_ptr, last_track_only_len)?,
            app_id: read_u16_slice(last_app_id_ptr, last_app_id_len)?,
            session_key: read_u16_slice(last_session_key_ptr, last_session_key_len)?,
        };
        let exp_track = read_u16_slice(exp_track_ptr, exp_track_len)?;
        let exp_artist = read_u16_slice(exp_artist_ptr, exp_artist_len)?;
        let exp_app_id = read_u16_slice(exp_app_id_ptr, exp_app_id_len)?;
        let exp_session_key = read_u16_slice(exp_session_key_ptr, exp_session_key_len)?;
        let same = is_same_published_track(
            &last,
            PublishedTrackQuery {
                track: &exp_track,
                artist: &exp_artist,
                app_id: &exp_app_id,
                session_key: &exp_session_key,
            },
        );
        write_out(out_same, u8::from(same))
    })
}

/// Legacy ABI 2.1 `vn_published_track_is_new_for_thumbnail`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_published_track_is_new_for_thumbnail(
    last_track_only_ptr: *const u16,
    last_track_only_len: i32,
    cur_track_ptr: *const u16,
    cur_track_len: i32,
    out_is_new: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_new)?;
        let last = read_u16_slice(last_track_only_ptr, last_track_only_len)?;
        let cur = read_u16_slice(cur_track_ptr, cur_track_len)?;
        write_out(
            out_is_new,
            u8::from(is_new_track_for_thumbnail(&last, &cur)),
        )
    })
}

/// Legacy ABI 2.1 `vn_platform_parse`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_parse(
    val_ptr: *const u16,
    val_len: i32,
    out_platform: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_platform)?;
        let s = read_u16_slice(val_ptr, val_len)?;
        write_out(out_platform, MediaPlatform::parse(&s) as i32)
    })
}

/// Legacy ABI 2.1 `vn_platform_to_display_string`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_to_display_string(
    platform: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let disp = MediaPlatform::from_raw_id(platform).to_display_string();
        write_u16_buf(disp, out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_platform_detect_from_app_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_detect_from_app_id(
    app_ptr: *const u16,
    app_len: i32,
    out_platform: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_platform)?;
        let s = read_u16_slice(app_ptr, app_len)?;
        write_out(out_platform, detect_from_app_id(&s) as i32)
    })
}

/// Legacy ABI 2.1 `vn_platform_is_browser_app`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_is_browser_app(
    app_ptr: *const u16,
    app_len: i32,
    out_is_browser: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_browser)?;
        let s = read_u16_slice(app_ptr, app_len)?;
        write_out(out_is_browser, u8::from(is_browser_app(&s)))
    })
}

/// Legacy ABI 2.1 `vn_platform_detect_single_window_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_detect_single_window_title(
    title_ptr: *const u16,
    title_len: i32,
    out_immediate_platform: *mut i32,
    out_fallback_platform: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_immediate_platform)?;
        ensure_out_ptr(out_fallback_platform)?;
        let title = read_u16_slice(title_ptr, title_len)?;
        let (imm, fb) = detect_single_window_title(&title);
        write_out(out_immediate_platform, imm as i32)?;
        write_out(out_fallback_platform, fb as i32)
    })
}

/// Legacy ABI 2.1 `vn_platform_extract_title_from_window`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_extract_title_from_window(
    title_ptr: *const u16,
    title_len: i32,
    fallback_ptr: *const u16,
    fallback_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let title = read_u16_slice(title_ptr, title_len)?;
        let fb = read_u16_slice(fallback_ptr, fallback_len)?;
        let res = extract_title_from_window(&title, &fb);
        write_u16_buf(&res, out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_platform_parse_spotify_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_parse_spotify_title(
    title_ptr: *const u16,
    title_len: i32,
    out_artist_buf: *mut u16,
    out_artist_cap: i32,
    out_artist_len: *mut i32,
    out_track_buf: *mut u16,
    out_track_cap: i32,
    out_track_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let title = read_u16_slice(title_ptr, title_len)?;
        let (artist, track) = parse_spotify_title(&title);
        write_u16_buf(&artist, out_artist_buf, out_artist_cap, out_artist_len)?;
        write_u16_buf(&track, out_track_buf, out_track_cap, out_track_len)
    })
}

/// Legacy ABI 2.1 `vn_platform_parse_soundcloud_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_parse_soundcloud_title(
    title_ptr: *const u16,
    title_len: i32,
    out_artist_buf: *mut u16,
    out_artist_cap: i32,
    out_artist_len: *mut i32,
    out_track_buf: *mut u16,
    out_track_cap: i32,
    out_track_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let title = read_u16_slice(title_ptr, title_len)?;
        let (artist, track) = parse_soundcloud_title(&title);
        write_u16_buf(&artist, out_artist_buf, out_artist_cap, out_artist_len)?;
        write_u16_buf(&track, out_track_buf, out_track_cap, out_track_len)
    })
}

/// Legacy ABI 2.1 `vn_platform_normalize_for_loose_match`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_platform_normalize_for_loose_match(
    val_ptr: *const u16,
    val_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(val_ptr, val_len)?;
        let norm = normalize_for_loose_match(&s);
        write_u16_buf(&norm, out_buf, out_cap, out_len)
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnThumbnailSourceInputsLegacy {
    platform_is_youtube: u8,
    platform_is_browser: u8,
    platform_is_soundcloud: u8,
    has_source_app: u8,
    is_likely_youtube: u8,
    has_soundcloud_session_override: u8,
    browser_has_youtube_tab_open: u8,
    has_track: u8,
    thumbnail_is_null_or_placeholder: u8,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnThumbnailSourcePlanLegacy {
    is_potential_youtube: u8,
    is_potential_soundcloud: u8,
}

/// Legacy ABI 2.1 `vn_thumbnail_classify_sources`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_thumbnail_classify_sources(
    x: *const core::ffi::c_void,
    out_plan: *mut core::ffi::c_void,
) -> i32 {
    ffi_guard(|| {
        if x.is_null() || out_plan.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointers to `#[repr(C, packed)] VnThumbnailSource*`.
        let r = unsafe { x.cast::<VnThumbnailSourceInputsLegacy>().read_unaligned() };
        let plan = classify_thumbnail_sources(&ThumbnailSourceInputs {
            platform_is_youtube: r.platform_is_youtube != 0,
            platform_is_browser: r.platform_is_browser != 0,
            platform_is_soundcloud: r.platform_is_soundcloud != 0,
            has_source_app: r.has_source_app != 0,
            is_likely_youtube: r.is_likely_youtube != 0,
            has_soundcloud_session_override: r.has_soundcloud_session_override != 0,
            browser_has_youtube_tab_open: r.browser_has_youtube_tab_open != 0,
            has_track: r.has_track != 0,
            thumbnail_is_null_or_placeholder: r.thumbnail_is_null_or_placeholder != 0,
        });
        let packed = VnThumbnailSourcePlanLegacy {
            is_potential_youtube: u8::from(plan.is_potential_youtube),
            is_potential_soundcloud: u8::from(plan.is_potential_soundcloud),
        };
        // SAFETY: Non-null output pointer.
        unsafe {
            out_plan
                .cast::<VnThumbnailSourcePlanLegacy>()
                .write_unaligned(packed);
        }
        Ok(())
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnSoundCloudFetchInputsLegacy {
    is_new_soundcloud_track: u8,
    same_track_fetch_running: u8,
    thumbnail_is_null_or_placeholder: u8,
    has_mismatched_thumb_source: u8,
    retry_interval_elapsed: u8,
}

/// Legacy ABI 2.1 `vn_thumbnail_should_start_soundcloud`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_thumbnail_should_start_soundcloud(
    x: *const core::ffi::c_void,
    out_should_start: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_should_start)?;
        if x.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnSoundCloudFetchInputs`.
        let r = unsafe { x.cast::<VnSoundCloudFetchInputsLegacy>().read_unaligned() };
        let yes = if r.is_new_soundcloud_track == 0 && r.same_track_fetch_running != 0 {
            false
        } else {
            r.is_new_soundcloud_track != 0
                || ((r.thumbnail_is_null_or_placeholder != 0 || r.has_mismatched_thumb_source != 0)
                    && r.retry_interval_elapsed != 0)
        };
        write_out(out_should_start, u8::from(yes))
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnYouTubeFetchInputsLegacy {
    is_new_track: u8,
    same_track_fetch_running: u8,
    needs_better_thumbnail: u8,
    retry_interval_elapsed: u8,
}

/// Legacy ABI 2.1 `vn_thumbnail_should_start_youtube`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_thumbnail_should_start_youtube(
    x: *const core::ffi::c_void,
    out_should_start: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_should_start)?;
        if x.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Non-null caller pointer to `#[repr(C, packed)] VnYouTubeFetchInputs`.
        let r = unsafe { x.cast::<VnYouTubeFetchInputsLegacy>().read_unaligned() };
        let yes = if r.is_new_track == 0 && r.same_track_fetch_running != 0 {
            false
        } else {
            r.is_new_track != 0 || (r.needs_better_thumbnail != 0 && r.retry_interval_elapsed != 0)
        };
        write_out(out_should_start, u8::from(yes))
    })
}

/// Legacy ABI 2.1 `vn_gsmtc_get_source_app_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gsmtc_get_source_app_id(
    session_ptr: isize,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if session_ptr == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let s = gsmtc_bridge::get_source_app_id(session_ptr).ok_or(VnStatus::Fail)?;
        write_u16_buf(&s, out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_gsmtc_get_controls`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gsmtc_get_controls(
    session_ptr: isize,
    out_has_controls: *mut u8,
    out_is_next_enabled: *mut u8,
    out_is_prev_enabled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_has_controls)?;
        ensure_out_ptr(out_is_next_enabled)?;
        ensure_out_ptr(out_is_prev_enabled)?;
        if session_ptr == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let (has, next, prev) = gsmtc_bridge::get_controls(session_ptr).ok_or(VnStatus::Fail)?;
        write_out(out_has_controls, u8::from(has))?;
        write_out(out_is_next_enabled, u8::from(next))?;
        write_out(out_is_prev_enabled, u8::from(prev))
    })
}

/// Legacy ABI 2.1 `vn_gsmtc_get_timeline`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gsmtc_get_timeline(
    session_ptr: isize,
    out_has_timeline: *mut u8,
    out_start_ticks: *mut i64,
    out_end_ticks: *mut i64,
    out_position_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_has_timeline)?;
        ensure_out_ptr(out_start_ticks)?;
        ensure_out_ptr(out_end_ticks)?;
        ensure_out_ptr(out_position_ticks)?;
        if session_ptr == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let (has, start, end, pos) =
            gsmtc_bridge::get_timeline(session_ptr).ok_or(VnStatus::Fail)?;
        write_out(out_has_timeline, u8::from(has))?;
        write_out(out_start_ticks, start)?;
        write_out(out_end_ticks, end)?;
        write_out(out_position_ticks, pos)
    })
}

/// Legacy ABI 2.1 `vn_gsmtc_try_action`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gsmtc_try_action(
    session_ptr: isize,
    action: i32,
    position_ticks: i64,
    out_success: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_success)?;
        if session_ptr == 0 || !(0..=3).contains(&action) {
            return Err(VnStatus::InvalidArg);
        }
        let ok =
            gsmtc_bridge::try_action(session_ptr, action, position_ticks).ok_or(VnStatus::Fail)?;
        write_out(out_success, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_gsmtc_get_title`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_gsmtc_get_title(
    session_ptr: isize,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_has_title: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_has_title)?;
        if session_ptr == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let (has, title) = gsmtc_bridge::get_title(session_ptr).ok_or(VnStatus::Fail)?;
        write_out(out_has_title, u8::from(has))?;
        write_u16_buf(&title, out_buf, out_cap, out_len)
    })
}

#[cfg(all(windows, not(miri)))]
mod gsmtc_bridge {
    use std::ffi::c_void;
    use windows::Media::Control::GlobalSystemMediaTransportControlsSession as SmtcSession;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::{IUnknown, Interface};

    fn qi_session(ptr: isize) -> Option<SmtcSession> {
        let raw_ptr = ptr as *mut c_void;
        // SAFETY: `ptr` is a valid non-null WinRT COM interface pointer borrowed for the call.
        let unk = unsafe { IUnknown::from_raw_borrowed(&raw_ptr) }?;
        unk.cast().ok()
    }

    pub fn get_source_app_id(ptr: isize) -> Option<String> {
        let s = qi_session(ptr)?;
        Some(s.SourceAppUserModelId().ok()?.to_string_lossy())
    }

    pub fn get_controls(ptr: isize) -> Option<(bool, bool, bool)> {
        let s = qi_session(ptr)?;
        let Ok(pb) = s.GetPlaybackInfo() else {
            return Some((false, false, false));
        };
        let Ok(ctrl) = pb.Controls() else {
            return Some((false, false, false));
        };
        let next = ctrl.IsNextEnabled().ok()?;
        let prev = ctrl.IsPreviousEnabled().ok()?;
        Some((true, next, prev))
    }

    pub fn get_timeline(ptr: isize) -> Option<(bool, i64, i64, i64)> {
        let s = qi_session(ptr)?;
        let Ok(tl) = s.GetTimelineProperties() else {
            return Some((false, 0, 0, 0));
        };
        let start = tl.StartTime().ok()?.Duration;
        let end = tl.EndTime().ok()?.Duration;
        let pos = tl.Position().ok()?.Duration;
        Some((true, start, end, pos))
    }

    pub fn try_action(ptr: isize, action: i32, pos_ticks: i64) -> Option<bool> {
        // SAFETY: Idempotent MTA init on calling worker thread.
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        };
        let s = qi_session(ptr)?;
        let op = match action {
            0 => s.TryTogglePlayPauseAsync().ok()?,
            1 => s.TrySkipNextAsync().ok()?,
            2 => s.TrySkipPreviousAsync().ok()?,
            3 => s.TryChangePlaybackPositionAsync(pos_ticks).ok()?,
            _ => return None,
        };
        let rt = crate::sys::m10::http_shared::runtime().ok()?;
        rt.block_on(async move { op.await.ok() })
    }

    pub fn get_title(ptr: isize) -> Option<(bool, String)> {
        // SAFETY: Idempotent MTA init on calling worker thread.
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        };
        let s = qi_session(ptr)?;
        let op = s.TryGetMediaPropertiesAsync().ok()?;
        let rt = crate::sys::m10::http_shared::runtime().ok()?;
        let props = rt.block_on(async move { op.await.ok() })?;
        let title = props.Title().ok()?.to_string_lossy();
        Some((true, title))
    }
}

#[cfg(not(all(windows, not(miri))))]
mod gsmtc_bridge {
    pub fn get_source_app_id(_ptr: isize) -> Option<String> {
        None
    }
    pub fn get_controls(_ptr: isize) -> Option<(bool, bool, bool)> {
        None
    }
    pub fn get_timeline(_ptr: isize) -> Option<(bool, i64, i64, i64)> {
        None
    }
    pub fn try_action(_ptr: isize, _action: i32, _pos: i64) -> Option<bool> {
        None
    }
    pub fn get_title(_ptr: isize) -> Option<(bool, String)> {
        None
    }
}
