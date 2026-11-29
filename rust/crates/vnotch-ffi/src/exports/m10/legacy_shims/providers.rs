//! Frozen ABI 2.1 compatibility shims for `Musixmatch`, `SoundCloud`, `Spotify`, and `YouTube` services.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 compatibility shims matching C# [LibraryImport] signatures"
)]

use vnotch_core::foundation::catalog_match::normalize_for_loose_match;
use vnotch_core::lyrics::decode_html_entities;
use vnotch_core::media::soundcloud::{
    SoundcloudCandidate, extract_anchor_href_spans, extract_track_url, is_oembed_match,
    is_valid_track_candidate, normalize_artwork_url, sanitize_search_text,
    score_user_slug_against_target,
};
use vnotch_core::media::spotify::{
    DEFAULT_TOTP_DIGITS, DEFAULT_TOTP_PERIOD_SECS, generate_totp, parse_canvas_response,
};
use vnotch_core::media::youtube::{
    hash_api_key, is_valid_video_id, next_quota_reset_ticks, parse_iso8601_duration_seconds,
    youtube_title_matches,
};

use super::super::pods::{ensure_out_ptr, read_bytes, to_status, write_out};
use super::lyrics::{read_u16_slice, write_u16_buf};
use crate::abi::{VnStatus, ffi_guard};

const TICKS_PER_SECOND: i64 = 10_000_000;

/// Legacy ABI 2.1 `vn_musixmatch_resolver_compute_duration_seconds`.
#[unsafe(no_mangle)]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Track durations fit cleanly inside signed 32-bit seconds"
)]
pub extern "system" fn vn_musixmatch_resolver_compute_duration_seconds(
    total_seconds: f64,
    out_seconds: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_seconds)?;
        let secs = if total_seconds.is_finite() {
            (total_seconds.round() as i32).max(1)
        } else {
            1
        };
        write_out(out_seconds, secs)
    })
}

/// Legacy ABI 2.1 `vn_musixmatch_resolver_is_token_valid`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_musixmatch_resolver_is_token_valid(
    token: *const u16,
    token_len: i32,
    expires_at_utc_ticks: i64,
    now_utc_ticks: i64,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        let tok = read_u16_slice(token, token_len)?;
        let valid =
            !tok.trim().is_empty() && expires_at_utc_ticks > now_utc_ticks + 60 * TICKS_PER_SECOND;
        write_out(out_valid, u8::from(valid))
    })
}

/// Legacy ABI 2.1 `vn_soundcloud_is_valid_track_candidate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_soundcloud_is_valid_track_candidate(
    user_ptr: *const u16,
    user_len: i32,
    slug_ptr: *const u16,
    slug_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        let user = read_u16_slice(user_ptr, user_len)?;
        let slug = read_u16_slice(slug_ptr, slug_len)?;
        write_out(out_valid, u8::from(is_valid_track_candidate(&user, &slug)))
    })
}

/// Legacy ABI 2.1 `vn_soundcloud_extract_track_url`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_soundcloud_extract_track_url(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_found)?;
        let text = read_u16_slice(text_ptr, text_len)?;
        if let Some(url) = extract_track_url(&text) {
            write_out(out_found, 1u8)?;
            write_u16_buf(&url, out_buf, out_cap, out_len)
        } else {
            ensure_out_ptr(out_len)?;
            write_out(out_found, 0u8)?;
            write_out(out_len, 0)
        }
    })
}

/// Legacy ABI 2.1 `vn_soundcloud_sanitize_search_text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_soundcloud_sanitize_search_text(
    val_ptr: *const u16,
    val_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(val_ptr, val_len)?;
        write_u16_buf(&sanitize_search_text(&s), out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_soundcloud_score_candidate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_soundcloud_score_candidate(
    user_ptr: *const u16,
    user_len: i32,
    slug_ptr: *const u16,
    slug_len: i32,
    norm_title_ptr: *const u16,
    norm_title_len: i32,
    norm_artist_ptr: *const u16,
    norm_artist_len: i32,
    out_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_score)?;
        let user = read_u16_slice(user_ptr, user_len)?;
        let slug = read_u16_slice(slug_ptr, slug_len)?;
        let nt = read_u16_slice(norm_title_ptr, norm_title_len)?;
        let na = read_u16_slice(norm_artist_ptr, norm_artist_len)?;
        let score = score_user_slug_against_target(&user, &slug, &nt, &na);
        write_out(out_score, score)
    })
}

/// Legacy ABI 2.1 `vn_soundcloud_is_oembed_match`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_soundcloud_is_oembed_match(
    exp_title_ptr: *const u16,
    exp_title_len: i32,
    exp_artist_ptr: *const u16,
    exp_artist_len: i32,
    cand_title_ptr: *const u16,
    cand_title_len: i32,
    cand_author_ptr: *const u16,
    cand_author_len: i32,
    cand_score: i32,
    strict_mode: u8,
    out_match: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_match)?;
        let et = read_u16_slice(exp_title_ptr, exp_title_len)?;
        let ea = read_u16_slice(exp_artist_ptr, exp_artist_len)?;
        let ct = read_u16_slice(cand_title_ptr, cand_title_len)?;
        let ca = read_u16_slice(cand_author_ptr, cand_author_len)?;
        let ok = is_oembed_match(SoundcloudCandidate {
            target_title: &et,
            target_artist: &ea,
            candidate_title: &ct,
            candidate_author: &ca,
        }) || (strict_mode == 0 && cand_score >= 5);
        write_out(out_match, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_soundcloud_normalize_artwork_url`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_soundcloud_normalize_artwork_url(
    url_ptr: *const u16,
    url_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let u = read_u16_slice(url_ptr, url_len)?;
        write_u16_buf(&normalize_artwork_url(&u), out_buf, out_cap, out_len)
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnCoreTextSliceLegacy {
    offset: i32,
    length: i32,
}

fn build_utf16_href_spans(html: &str) -> Vec<(usize, usize)> {
    let href_spans = extract_anchor_href_spans(html);
    let mut spans = Vec::with_capacity(href_spans.len());
    let mut prev_byte = 0usize;
    let mut prev_u16 = 0usize;
    for (byte_off, byte_len) in href_spans {
        if byte_off >= prev_byte
            && let Some(delta) = html.get(prev_byte..byte_off)
        {
            prev_u16 += delta.encode_utf16().count();
        } else {
            prev_u16 = html.get(..byte_off).map_or(0, |p| p.encode_utf16().count());
        }
        prev_byte = byte_off;
        let len16 = html
            .get(byte_off..byte_off + byte_len)
            .map_or(0, |s| s.encode_utf16().count());
        spans.push((prev_u16, len16));
    }
    spans
}

/// Legacy ABI 2.1 `vn_soundcloud_extract_anchor_hrefs`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_soundcloud_extract_anchor_hrefs(
    html_ptr: *const u16,
    html_len: i32,
    out_slices: *mut core::ffi::c_void,
    slice_cap: i32,
    out_total_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_total_count)?;
        if slice_cap < 0 || (slice_cap > 0 && out_slices.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let html = read_u16_slice(html_ptr, html_len)?;
        let spans = build_utf16_href_spans(&html);
        let total = i32::try_from(spans.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_total_count, total)?;
        if total > slice_cap {
            return Err(VnStatus::BufferTooSmall);
        }
        for (idx, (off, len)) in spans.into_iter().enumerate() {
            let packed = VnCoreTextSliceLegacy {
                offset: i32::try_from(off).unwrap_or(0),
                length: i32::try_from(len).unwrap_or(0),
            };
            // SAFETY: Validated `out_slices` fits `slice_cap >= total` elements.
            unsafe {
                out_slices
                    .cast::<VnCoreTextSliceLegacy>()
                    .add(idx)
                    .write_unaligned(packed);
            }
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_spotify_canvas_client_is_metadata_rejected_status`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_client_is_metadata_rejected_status(
    status_code: i32,
    out_rejected: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_rejected)?;
        write_out(
            out_rejected,
            u8::from(matches!(status_code, 400 | 404 | 412)),
        )
    })
}

/// Legacy ABI 2.1 `vn_spotify_canvas_client_should_refresh_metadata`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_client_should_refresh_metadata(
    query_metadata_rejected: u8,
    has_json: u8,
    persisted_query_not_found: u8,
    out_refresh: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_refresh)?;
        let refresh =
            query_metadata_rejected != 0 || (has_json != 0 && persisted_query_not_found != 0);
        write_out(out_refresh, u8::from(refresh))
    })
}

/// Legacy ABI 2.1 `vn_spotify_canvas_extract_next_candidate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_extract_next_candidate(
    protobuf_ptr: *const u8,
    protobuf_len: i32,
    io_outer_offset: *mut i32,
    out_url_offset: *mut i32,
    out_url_len: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(io_outer_offset)?;
        ensure_out_ptr(out_url_offset)?;
        ensure_out_ptr(out_url_len)?;
        ensure_out_ptr(out_found)?;
        let len_u32 = u32::try_from(protobuf_len).map_err(|_| VnStatus::InvalidArg)?;
        let bytes = read_bytes(protobuf_ptr, len_u32)?;
        // SAFETY: Validated non-null `io_outer_offset`.
        let start =
            usize::try_from(unsafe { *io_outer_offset }).map_err(|_| VnStatus::InvalidArg)?;
        let slice = bytes.get(start..).unwrap_or(&[]);
        if let Ok(entries) = parse_canvas_response(slice)
            && let Some(first) = entries.into_iter().find(|e| !e.canvas_url.is_empty())
            && let Some(rel) = slice
                .windows(first.canvas_url.len())
                .position(|w| w == first.canvas_url.as_bytes())
        {
            write_out(out_url_offset, i32::try_from(start + rel).unwrap_or(0))?;
            write_out(
                out_url_len,
                i32::try_from(first.canvas_url.len()).unwrap_or(0),
            )?;
            write_out(io_outer_offset, i32::try_from(bytes.len()).unwrap_or(0))?;
            return write_out(out_found, 1u8);
        }
        write_out(out_url_offset, 0)?;
        write_out(out_url_len, 0)?;
        write_out(out_found, 0u8)
    })
}

/// Legacy ABI 2.1 `vn_spotify_canvas_may_be_mp4_utf8`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_may_be_mp4_utf8(
    utf8: *const u8,
    len: i32,
    out_maybe: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_maybe)?;
        let len_u32 = u32::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
        let bytes = read_bytes(utf8, len_u32)?;
        let start = bytes.iter().position(|&b| b > 0x20).unwrap_or(bytes.len());
        let rem = &bytes[start..];
        let ok = rem.len() >= 20
            && (rem[0] >= 0x80
                || rem
                    .get(..6)
                    .is_some_and(|p| p.eq_ignore_ascii_case(b"https:")));
        write_out(out_maybe, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_spotify_canvas_is_trusted_uri_parts`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_is_trusted_uri_parts(
    scheme: *const u16,
    scheme_len: i32,
    host: *const u16,
    host_len: i32,
    abs_path: *const u16,
    abs_path_len: i32,
    out_trusted: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_trusted)?;
        let sc = read_u16_slice(scheme, scheme_len)?;
        let ho = read_u16_slice(host, host_len)?;
        let pa = read_u16_slice(abs_path, abs_path_len)?;
        let host_low = ho.to_ascii_lowercase();
        let trusted_host = host_low == "scdn.co" || host_low.ends_with(".scdn.co");
        let ok = sc.eq_ignore_ascii_case("https")
            && trusted_host
            && pa.to_ascii_lowercase().ends_with(".mp4");
        write_out(out_trusted, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_spotify_canvas_service_normalize_cookie`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_canvas_service_normalize_cookie(
    val_ptr: *const u16,
    val_len: i32,
    out_valid: *mut u8,
    out_start: *mut i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        ensure_out_ptr(out_start)?;
        ensure_out_ptr(out_len)?;
        let s = read_u16_slice(val_ptr, val_len)?;
        let trimmed = s.trim();
        if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.contains([';', '\r', '\n']) {
            write_out(out_valid, 0u8)?;
            write_out(out_start, 0)?;
            return write_out(out_len, 0);
        }
        let start_u16 = s[..s.len() - s.trim_start().len()].encode_utf16().count();
        let len_u16 = trimmed.encode_utf16().count();
        write_out(out_valid, 1u8)?;
        write_out(out_start, i32::try_from(start_u16).unwrap_or(0))?;
        write_out(out_len, i32::try_from(len_u16).unwrap_or(0))
    })
}

/// Legacy ABI 2.1 `vn_spotify_catalog_client_build_query`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_catalog_client_build_query(
    track_name: *const u16,
    track_len: i32,
    artist_name: *const u16,
    artist_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let t = read_u16_slice(track_name, track_len)?;
        let a = read_u16_slice(artist_name, artist_len)?;
        let q = if a.trim().is_empty() {
            t.trim().to_owned()
        } else {
            format!("{} {}", t.trim(), a.trim())
        };
        write_u16_buf(&q, out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_spotify_catalog_client_is_metadata_rejected_status`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_catalog_client_is_metadata_rejected_status(
    status_code: i32,
    out_rejected: *mut u8,
) -> i32 {
    vn_spotify_canvas_client_is_metadata_rejected_status(status_code, out_rejected)
}

/// Legacy ABI 2.1 `vn_spotify_http_response_reader_resolve_initial_capacity`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_http_response_reader_resolve_initial_capacity(
    has_content_length: u8,
    content_length: i64,
    max_response_bytes: i32,
    out_initial_capacity: *mut i32,
    out_exceeds_limit: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_initial_capacity)?;
        ensure_out_ptr(out_exceeds_limit)?;
        if has_content_length != 0 && content_length > i64::from(max_response_bytes) {
            write_out(out_initial_capacity, 0)?;
            return write_out(out_exceeds_limit, 1u8);
        }
        write_out(out_exceeds_limit, 0u8)?;
        let cap = if has_content_length != 0 && content_length >= 0 {
            i32::try_from(content_length.min(i64::from(max_response_bytes)))
                .unwrap_or(max_response_bytes)
        } else {
            8192
        };
        write_out(out_initial_capacity, cap)
    })
}

/// Legacy ABI 2.1 `vn_spotify_http_response_reader_is_total_within_limit`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_http_response_reader_is_total_within_limit(
    total_read: i32,
    max_response_bytes: i32,
    out_within_limit: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_within_limit)?;
        write_out(out_within_limit, u8::from(total_read <= max_response_bytes))
    })
}

/// Legacy ABI 2.1 `vn_spotify_json_is_depth_within_limit`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_json_is_depth_within_limit(
    depth: i32,
    out_within_limit: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_within_limit)?;
        write_out(out_within_limit, u8::from(depth <= 32))
    })
}

/// Legacy ABI 2.1 `vn_spotify_json_matches_property_icase`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_json_matches_property_icase(
    prop_name: *const u16,
    prop_len: i32,
    target_name: *const u16,
    target_len: i32,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let p = read_u16_slice(prop_name, prop_len)?;
        let t = read_u16_slice(target_name, target_len)?;
        write_out(out_matches, u8::from(p.eq_ignore_ascii_case(&t)))
    })
}

/// Legacy ABI 2.1 `vn_spotify_json_is_non_whitespace`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_json_is_non_whitespace(
    value: *const u16,
    value_len: i32,
    out_non_ws: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_non_ws)?;
        let s = read_u16_slice(value, value_len)?;
        write_out(out_non_ws, u8::from(!s.trim().is_empty()))
    })
}

/// Legacy ABI 2.1 `vn_spotify_read_local_track`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_read_local_track(
    include_track_id: u8,
    out_title: *mut u16,
    title_cap: i32,
    out_title_len: *mut i32,
    out_artists: *mut u16,
    artists_cap: i32,
    out_artists_len: *mut i32,
    out_track_url: *mut u16,
    url_cap: i32,
    out_url_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_title_len)?;
        ensure_out_ptr(out_artists_len)?;
        ensure_out_ptr(out_url_len)?;
        if out_title.is_null()
            || title_cap <= 0
            || out_artists.is_null()
            || artists_cap <= 0
            || out_track_url.is_null()
            || url_cap <= 0
        {
            return Err(VnStatus::InvalidArg);
        }
        #[cfg(all(windows, not(miri)))]
        let found = crate::sys::m10::uia_com::read_spotify_local_track(include_track_id != 0);
        #[cfg(not(all(windows, not(miri))))]
        let found: Option<(String, String, String)> = {
            let _ = include_track_id;
            None
        };
        if let Some((t, a, u)) = found {
            write_u16_buf(&t, out_title, title_cap, out_title_len)?;
            write_u16_buf(&a, out_artists, artists_cap, out_artists_len)?;
            write_u16_buf(&u, out_track_url, url_cap, out_url_len)
        } else {
            write_out(out_title_len, 0)?;
            write_out(out_artists_len, 0)?;
            write_out(out_url_len, 0)
        }
    })
}

/// Legacy ABI 2.1 `vn_spotify_query_meta_find_script_url`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_query_meta_find_script_url(
    html_ptr: *const u16,
    html_len: i32,
    prefer_mobile: u8,
    out_found: *mut u8,
    out_start: *mut i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_found)?;
        ensure_out_ptr(out_start)?;
        ensure_out_ptr(out_len)?;
        let html = read_u16_slice(html_ptr, html_len)?;
        let m = "https://open.spotifycdn.com/cdn/build/mobile-web-player/mobile-web-player.";
        let d = "https://open.spotifycdn.com/cdn/build/web-player/web-player.";
        let (first, second) = if prefer_mobile != 0 { (m, d) } else { (d, m) };
        if let Some((s, l)) =
            find_script_span(&html, first).or_else(|| find_script_span(&html, second))
        {
            let s16 = html[..s].encode_utf16().count();
            let l16 = html[s..s + l].encode_utf16().count();
            write_out(out_found, 1u8)?;
            write_out(out_start, i32::try_from(s16).unwrap_or(0))?;
            return write_out(out_len, i32::try_from(l16).unwrap_or(0));
        }
        write_out(out_found, 0u8)?;
        write_out(out_start, 0)?;
        write_out(out_len, 0)
    })
}

fn find_script_span(html: &str, prefix: &str) -> Option<(usize, usize)> {
    let mut from = 0usize;
    while from < html.len() {
        let rel = html[from..].find(prefix)?;
        let start = from + rel;
        let rest = &html[start + prefix.len()..];
        let hex_len = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        if hex_len > 0 {
            let tail = &rest[hex_len..];
            if tail.starts_with(".mjs") {
                return Some((start, prefix.len() + hex_len + 4));
            }
            if tail.starts_with(".js") {
                return Some((start, prefix.len() + hex_len + 3));
            }
        }
        from = start + 1;
    }
    None
}

/// Legacy ABI 2.1 `vn_spotify_query_meta_contains_not_found`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_query_meta_contains_not_found(
    json_ptr: *const u16,
    json_len: i32,
    out_contains: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_contains)?;
        let s = read_u16_slice(json_ptr, json_len)?;
        let yes = s.to_ascii_lowercase().contains("persistedquerynotfound");
        write_out(out_contains, u8::from(yes))
    })
}

/// Legacy ABI 2.1 `vn_spotify_script_find_hash`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_script_find_hash(
    window_ptr: *const u16,
    window_len: i32,
    op_ptr: *const u16,
    op_len: i32,
    out_hash64: *mut u16,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_found)?;
        if out_hash64.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let win = read_u16_slice(window_ptr, window_len)?;
        let op = read_u16_slice(op_ptr, op_len)?;
        if let Some(hash) = find_op_hash(&win, &op) {
            let u16_hash: Vec<u16> = hash.encode_utf16().collect();
            if u16_hash.len() == 64 {
                // SAFETY: Validated non-null `out_hash64` pointing to caller 64-char buffer.
                unsafe { std::ptr::copy_nonoverlapping(u16_hash.as_ptr(), out_hash64, 64) };
                return write_out(out_found, 1u8);
            }
        }
        write_out(out_found, 0u8)
    })
}

fn is_quote_u8(b: u8) -> bool {
    b == b'"' || b == b'\''
}

fn find_op_hash(script: &str, op: &str) -> Option<String> {
    if op.is_empty() || script.len() < op.len() + 74 {
        return None;
    }
    let bytes = script.as_bytes();
    let op_bytes = op.as_bytes();
    for i in 0..=bytes.len().saturating_sub(op_bytes.len() + 74) {
        if !is_quote_u8(bytes[i]) {
            continue;
        }
        let Some(hash) = match_op_hash_at(script, bytes, op_bytes, i + 1) else {
            continue;
        };
        return Some(hash);
    }
    None
}

fn consume_quoted_ascii_icase(bytes: &[u8], pos: usize, needle: &[u8]) -> Option<usize> {
    if !is_quote_u8(*bytes.get(pos)?) {
        return None;
    }
    let start = pos + 1;
    let slice = bytes.get(start..start + needle.len())?;
    if !slice.eq_ignore_ascii_case(needle) || !is_quote_u8(*bytes.get(start + needle.len())?) {
        return None;
    }
    Some(start + needle.len() + 1)
}

fn match_op_hash_at(script: &str, bytes: &[u8], op: &[u8], start: usize) -> Option<String> {
    let pos = consume_quoted_ascii_icase(bytes, start.saturating_sub(1), op)?;
    let pos = skip_ws_bounded(script, pos)?;
    if *bytes.get(pos)? != b',' {
        return None;
    }
    let pos = skip_ws_bounded(script, pos + 1)?;
    let pos = consume_quoted_ascii_icase(bytes, pos, b"query")?;
    let pos = skip_ws_bounded(script, pos)?;
    if *bytes.get(pos)? != b',' {
        return None;
    }
    let pos = skip_ws_bounded(script, pos + 1)?;
    if !is_quote_u8(*bytes.get(pos)?) {
        return None;
    }
    let hash_start = pos + 1;
    let hash = bytes.get(hash_start..hash_start + 64)?;
    if !hash.iter().all(u8::is_ascii_hexdigit) || !is_quote_u8(*bytes.get(hash_start + 64)?) {
        return None;
    }
    String::from_utf8(hash.to_vec()).ok()
}

fn skip_ws_bounded(script: &str, mut pos: usize) -> Option<usize> {
    let mut count = 0usize;
    while let Some(ch) = script.get(pos..)?.chars().next() {
        if !ch.is_whitespace() {
            return Some(pos);
        }
        pos += ch.len_utf8();
        count += 1;
        if count > 128 {
            return None;
        }
    }
    Some(pos)
}

/// Legacy ABI 2.1 `vn_spotify_generate_totp`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_generate_totp(
    secret_ptr: *const u8,
    secret_len: i32,
    timestamp_ms: i64,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let len_u32 = u32::try_from(secret_len).map_err(|_| VnStatus::InvalidArg)?;
        let secret = read_bytes(secret_ptr, len_u32)?;
        let code = generate_totp(
            secret,
            timestamp_ms,
            DEFAULT_TOTP_PERIOD_SECS,
            DEFAULT_TOTP_DIGITS,
        )
        .map_err(to_status)?;
        write_u16_buf(&code, out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_spotify_normalize_for_match`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotify_normalize_for_match(
    val_ptr: *const u16,
    val_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = read_u16_slice(val_ptr, val_len)?;
        write_u16_buf(&normalize_for_loose_match(&s), out_buf, out_cap, out_len)
    })
}

/// Legacy ABI 2.1 `vn_youtube_title_matches`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_title_matches(
    title_ptr: *const u16,
    title_len: i32,
    other_ptr: *const u16,
    other_len: i32,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_matches)?;
        let t = read_u16_slice(title_ptr, title_len)?;
        let o = read_u16_slice(other_ptr, other_len)?;
        write_out(out_matches, u8::from(youtube_title_matches(&t, &o)))
    })
}

/// Legacy ABI 2.1 `vn_youtube_parse_iso8601_duration_ticks`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_parse_iso8601_duration_ticks(
    iso_ptr: *const u16,
    iso_len: i32,
    out_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ticks)?;
        let iso = read_u16_slice(iso_ptr, iso_len)?;
        let secs = parse_iso8601_duration_seconds(&iso).unwrap_or(0);
        write_out(out_ticks, secs.saturating_mul(TICKS_PER_SECOND))
    })
}

/// Legacy ABI 2.1 `vn_youtube_quota_hash_key`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_quota_hash_key(
    key_ptr: *const u16,
    key_len: i32,
    out_hex64: *mut u16,
) -> i32 {
    ffi_guard(|| {
        if out_hex64.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let key = read_u16_slice(key_ptr, key_len)?;
        let hex = hash_api_key(&key);
        let u16_hex: Vec<u16> = hex.encode_utf16().collect();
        if u16_hex.len() != 64 {
            return Err(VnStatus::Fail);
        }
        // SAFETY: Validated non-null `out_hex64` pointing to caller 64-u16 buffer.
        unsafe { std::ptr::copy_nonoverlapping(u16_hex.as_ptr(), out_hex64, 64) };
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_youtube_quota_compute_until_ticks`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_quota_compute_until_ticks(
    now_ticks: i64,
    out_until_ticks: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_until_ticks)?;
        write_out(out_until_ticks, next_quota_reset_ticks(now_ticks))
    })
}

/// Legacy ABI 2.1 `vn_youtube_subtitle_is_placeholder_lyric`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_subtitle_is_placeholder_lyric(
    text: *const u16,
    text_len: i32,
    out_is_placeholder: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_placeholder)?;
        let raw = read_u16_slice(text, text_len)?;
        let t = raw.trim();
        let yes = t.is_empty()
            || t.eq_ignore_ascii_case("[music]")
            || t.eq_ignore_ascii_case("[applause]")
            || t.to_lowercase() == "[âm nhạc]"
            || t.to_lowercase() == "[tiếng vỗ tay]"
            || t == "♪"
            || t == "♫";
        write_out(out_is_placeholder, u8::from(yes))
    })
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct VnCaptionTrackMetaLegacy {
    lang_offset: i32,
    lang_len: i32,
    is_auto_generated: u8,
    is_vss_a_prefix: u8,
}

/// Legacy ABI 2.1 `vn_youtube_subtitle_order_candidate_tracks`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_youtube_subtitle_order_candidate_tracks(
    tracks: *const core::ffi::c_void,
    track_count: i32,
    lang_pool: *const u16,
    lang_pool_len: i32,
    priority_modes: *const u8,
    priority_count: i32,
    native_lang_hint: *const u16,
    native_lang_hint_len: i32,
    ignore_auto_generated: u8,
    out_indices: *mut i32,
    out_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_count)?;
        if track_count < 0
            || priority_count < 0
            || out_cap < 0
            || (track_count > 0 && tracks.is_null())
            || (priority_count > 0 && priority_modes.is_null())
            || (out_cap > 0 && out_indices.is_null())
        {
            return Err(VnStatus::InvalidArg);
        }
        order_caption_tracks_checked(
            (tracks, track_count),
            (lang_pool, lang_pool_len, priority_modes, priority_count),
            (
                native_lang_hint,
                native_lang_hint_len,
                ignore_auto_generated != 0,
            ),
            (out_indices, out_cap, out_count),
        )
    })
}

fn order_caption_tracks_checked(
    src_tracks: (*const core::ffi::c_void, i32),
    inputs: (*const u16, i32, *const u8, i32),
    hint_cfg: (*const u16, i32, bool),
    outputs: (*mut i32, i32, *mut i32),
) -> Result<(), VnStatus> {
    let (tracks, track_count) = src_tracks;
    let (lang_pool, lang_pool_len, priority_modes, priority_count) = inputs;
    let (native_lang_hint, native_lang_hint_len, ignore_auto) = hint_cfg;
    let (out_indices, out_cap, out_count) = outputs;
    write_out(out_count, 0)?;
    if track_count == 0 {
        return Ok(());
    }
    if out_cap < track_count {
        write_out(out_count, track_count)?;
        return Err(VnStatus::BufferTooSmall);
    }
    let pool_u16 = read_u16_slice(lang_pool, lang_pool_len)?;
    let hint = read_u16_slice(native_lang_hint, native_lang_hint_len)?;
    // SAFETY: Caller validated `tracks`/`priority_modes` and `out_indices` capacities (`out_cap >= track_count`).
    let count_written = unsafe {
        write_ordered_caption_tracks(
            tracks,
            (track_count, priority_modes, priority_count),
            (&pool_u16, &hint, ignore_auto),
            out_indices,
        )
    };
    write_out(out_count, count_written)
}

unsafe fn write_ordered_caption_tracks(
    tracks: *const core::ffi::c_void,
    counts: (i32, *const u8, i32),
    params: (&str, &str, bool),
    out_indices: *mut i32,
) -> i32 {
    let (track_count, priority_modes, priority_count) = counts;
    let (pool_u16, hint, ignore_auto) = params;
    let tc = usize::try_from(track_count).unwrap_or(0);
    let pc = usize::try_from(priority_count).unwrap_or(0);
    let modes = if pc == 0 {
        &[]
    } else {
        // SAFETY: Caller guarantees `priority_modes` points to `pc` bytes.
        unsafe { core::slice::from_raw_parts(priority_modes, pc) }
    };
    let metas: Vec<VnCaptionTrackMetaLegacy> = (0..tc)
        // SAFETY: Caller guarantees `tracks` points to `tc` unaligned `VnCaptionTrackMetaLegacy` values.
        .map(|i| unsafe { tracks.cast::<VnCaptionTrackMetaLegacy>().add(i).read_unaligned() })
        .collect();
    let ordered = order_tracks(&metas, pool_u16, modes, hint, ignore_auto);
    for (i, &val) in ordered.iter().enumerate() {
        // SAFETY: Caller guarantees `out_indices` is writable for at least `tc >= ordered.len()` items.
        unsafe { out_indices.add(i).write(val) };
    }
    i32::try_from(ordered.len()).unwrap_or(0)
}

fn lang_matches(cand: &str, target: &str) -> bool {
    cand.eq_ignore_ascii_case(target)
        || (cand.len() > target.len()
            && cand[..target.len()].eq_ignore_ascii_case(target)
            && cand.as_bytes()[target.len()] == b'-')
}

struct TrackOrderCtx<'a> {
    tracks: &'a [VnCaptionTrackMetaLegacy],
    pool_u16: Vec<u16>,
    native: String,
    ignore_auto: bool,
}

impl TrackOrderCtx<'_> {
    fn lang(&self, i: usize) -> String {
        let m = self.tracks[i];
        let (off, len) = (
            usize::try_from(m.lang_offset).ok(),
            usize::try_from(m.lang_len).ok(),
        );
        if let (Some(o), Some(l)) = (off, len)
            && o + l <= self.pool_u16.len()
        {
            String::from_utf16_lossy(&self.pool_u16[o..o + l])
        } else {
            String::new()
        }
    }

    fn push_if(&self, out: &mut Vec<i32>, idx: usize) {
        if !(self.ignore_auto && self.tracks[idx].is_auto_generated != 0)
            && let Ok(v) = i32::try_from(idx)
            && !out.contains(&v)
        {
            out.push(v);
        }
    }

    fn push_where(&self, out: &mut Vec<i32>, pred: impl Fn(usize) -> bool) {
        for i in 0..self.tracks.len() {
            if pred(i) {
                self.push_if(out, i);
            }
        }
    }

    fn apply_mode(&self, out: &mut Vec<i32>, mode: u8) {
        match mode {
            1 if !self.native.is_empty() => {
                self.push_where(out, |i| {
                    self.tracks[i].is_auto_generated == 0
                        && lang_matches(&self.lang(i), &self.native)
                });
                if !self.ignore_auto {
                    self.push_where(out, |i| {
                        self.tracks[i].is_auto_generated != 0
                            && lang_matches(&self.lang(i), &self.native)
                    });
                }
            }
            1 => self.push_where(out, |i| {
                self.tracks[i].is_auto_generated == 0 && !lang_matches(&self.lang(i), "en")
            }),
            2 => self.push_english(out),
            3 => {
                self.push_where(out, |i| {
                    self.tracks[i].is_auto_generated == 0 && !lang_matches(&self.lang(i), "en")
                });
                self.push_english(out);
            }
            _ => {}
        }
    }

    fn push_english(&self, out: &mut Vec<i32>) {
        self.push_where(out, |i| {
            self.tracks[i].is_auto_generated == 0 && lang_matches(&self.lang(i), "en")
        });
        if !self.ignore_auto {
            self.push_where(out, |i| {
                self.tracks[i].is_auto_generated != 0 && lang_matches(&self.lang(i), "en")
            });
        }
    }
}

fn order_tracks(
    tracks: &[VnCaptionTrackMetaLegacy],
    pool: &str,
    modes: &[u8],
    hint: &str,
    ignore_auto: bool,
) -> Vec<i32> {
    if !tracks
        .iter()
        .any(|t| !ignore_auto || t.is_auto_generated == 0)
    {
        return Vec::new();
    }
    let auto_idx = tracks
        .iter()
        .position(|t| t.is_auto_generated != 0 && t.is_vss_a_prefix != 0)
        .or_else(|| tracks.iter().position(|t| t.is_auto_generated != 0));
    let mut ctx = TrackOrderCtx {
        tracks,
        pool_u16: pool.encode_utf16().collect(),
        native: String::new(),
        ignore_auto,
    };
    ctx.native = if hint.is_empty() {
        auto_idx.map_or_else(String::new, |i| ctx.lang(i))
    } else {
        hint.to_owned()
    };
    let mut out = Vec::with_capacity(tracks.len());
    for &mode in modes {
        ctx.apply_mode(&mut out, mode);
    }
    ctx.push_where(&mut out, |i| tracks[i].is_auto_generated == 0);
    if !ignore_auto {
        ctx.push_where(&mut out, |i| tracks[i].is_auto_generated != 0);
    }
    out
}

/// Legacy ABI 2.1 `vn_media_metadata_is_valid_api_key_format`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_metadata_is_valid_api_key_format(
    key: *const u16,
    key_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_valid)?;
        let k = read_u16_slice(key, key_len)?;
        let ok = k.len() >= 20
            && k.len() <= 128
            && k.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        write_out(out_valid, u8::from(ok))
    })
}

/// Legacy ABI 2.1 `vn_media_metadata_is_direct_video_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_metadata_is_direct_video_id(
    title: *const u16,
    title_len: i32,
    out_is_video_id: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_video_id)?;
        let t = read_u16_slice(title, title_len)?;
        write_out(out_is_video_id, u8::from(is_valid_video_id(&t)))
    })
}

/// Legacy ABI 2.1 `vn_media_metadata_extract_yt_initial_data_slice`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_media_metadata_extract_yt_initial_data_slice(
    html: *const u16,
    html_len: i32,
    out_start: *mut i32,
    out_len: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_start)?;
        ensure_out_ptr(out_len)?;
        ensure_out_ptr(out_found)?;
        let s = read_u16_slice(html, html_len)?;
        if let Some(pos) = s.find("var ytInitialData = ")
            && let Some(brace) = s[pos..].find('{')
        {
            let b_start = pos + brace;
            if let Some(b_end) = s[b_start..].find(";</script>").map(|e| b_start + e) {
                let s16 = s[..b_start].encode_utf16().count();
                let l16 = s[b_start..b_end].encode_utf16().count();
                write_out(out_start, i32::try_from(s16).unwrap_or(0))?;
                write_out(out_len, i32::try_from(l16).unwrap_or(0))?;
                return write_out(out_found, 1u8);
            }
        }
        write_out(out_start, 0)?;
        write_out(out_len, 0)?;
        write_out(out_found, 0u8)
    })
}

/// Legacy ABI 2.1 `vn_yt_next_scrape_candidate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_yt_next_scrape_candidate(
    json: *const u16,
    json_len: i32,
    start_pos: i32,
    out_next_pos: *mut i32,
    out_video_id: *mut u16,
    video_id_cap: i32,
    out_video_id_len: *mut i32,
    out_title: *mut u16,
    title_cap: i32,
    out_title_len: *mut i32,
    out_channel: *mut u16,
    channel_cap: i32,
    out_channel_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_next_pos)?;
        ensure_out_ptr(out_video_id_len)?;
        ensure_out_ptr(out_title_len)?;
        ensure_out_ptr(out_channel_len)?;
        if start_pos < 0 || video_id_cap < 11 || title_cap <= 0 || channel_cap <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        let s = read_u16_slice(json, json_len)?;
        let s16: Vec<u16> = s.encode_utf16().collect();
        let idx = usize::try_from(start_pos).unwrap_or(s16.len());
        let tail = if idx < s16.len() {
            String::from_utf16_lossy(&s16[idx..])
        } else {
            String::new()
        };
        if let Some((adv, vid, title, chan)) = find_next_scrape_in_tail(&tail) {
            write_out(out_next_pos, i32::try_from(idx + adv).unwrap_or(0))?;
            write_u16_buf(&vid, out_video_id, video_id_cap, out_video_id_len)?;
            write_u16_buf(&title, out_title, title_cap, out_title_len)?;
            return write_u16_buf(&chan, out_channel, channel_cap, out_channel_len);
        }
        write_out(out_next_pos, i32::try_from(s16.len()).unwrap_or(0))?;
        write_out(out_video_id_len, 0)?;
        write_out(out_title_len, 0)?;
        write_out(out_channel_len, 0)
    })
}

fn find_next_scrape_in_tail(tail: &str) -> Option<(usize, String, String, String)> {
    let rel = tail.find("\"videoId\"")?;
    let (vid, next_rel) = find_vid_at(tail, rel)?;
    let window_end = tail[next_rel..]
        .find("\"videoRenderer\"")
        .map_or(tail.len().min(next_rel + 32768), |r| next_rel + r);
    let win = &tail[next_rel..window_end];
    let title = decode_html_entities(&extract_field_text(win, "\"title\"").unwrap_or_default());
    let chan = decode_html_entities(
        &extract_field_text(win, "\"ownerText\"")
            .or_else(|| extract_field_text(win, "\"longBylineText\""))
            .unwrap_or_default(),
    );
    let adv = tail[..next_rel].encode_utf16().count();
    Some((adv, vid, title, chan))
}

fn find_vid_at(s: &str, key_pos: usize) -> Option<(String, usize)> {
    let rest = s[key_pos + "\"videoId\"".len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    if rest.len() >= 12 && rest.as_bytes()[11] == b'"' && is_valid_video_id(&rest[..11]) {
        let off = s.len() - rest.len() + 12;
        return Some((rest[..11].to_owned(), off));
    }
    None
}

fn extract_field_text(win: &str, key: &str) -> Option<String> {
    let pos = win.find(key)?;
    let obj = win[pos + key.len()..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    if let Some(after) = obj.split("\"simpleText\"").nth(1)
        && let Some(val) = after
            .trim_start()
            .strip_prefix(':')
            .map(str::trim_start)
            .and_then(|v| v.strip_prefix('"'))
        && let Some(end) = val.find('"')
    {
        return Some(val[..end].to_owned());
    }
    None
}
