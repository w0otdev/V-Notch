//! Frozen ABI 2.1 legacy `vn_lyrics_*` shims required by `M10_MediaLyricsBaselineTests`.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim"
)]

use std::ptr::{copy_nonoverlapping, null, null_mut};
use std::slice;

use vnotch_core::lyrics::{
    LyricFormatKind, apply_brightness_bgra, clean_artist_span, contains_whole_phrase,
    decode_krc_payload, is_credit_header_line, is_generic_platform_name,
    lyrics_normalize_for_matching, parse_enhanced, parse_lyrics, parse_provider_order,
    strip_title_extras, try_parse_lrc_line,
};

use super::super::pods::{ensure_out_ptr, read_bytes, to_status, write_out};
use crate::abi::{VnStatus, ffi_guard};
use crate::handles::HandleRegistry;

/// Packed ABI 2.1 legacy word timing descriptor (`24` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct VnLyricWordLegacy {
    /// Word start time in `.NET` ticks.
    pub start: i64,
    /// Word end time in `.NET` ticks.
    pub end: i64,
    /// UTF-16 code unit offset relative to the line text.
    pub offset: i32,
    /// UTF-16 code unit length of the word.
    pub length: i32,
}
const _: () = assert!(core::mem::size_of::<VnLyricWordLegacy>() == 24);

/// Packed ABI 2.1 legacy lyric line descriptor (`24` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct VnLyricLineLegacy {
    /// Line start time in `.NET` ticks.
    pub start: i64,
    /// UTF-16 code unit offset in the concatenated text arena.
    pub offset: i32,
    /// UTF-16 code unit length of the line text.
    pub length: i32,
    /// Starting index inside the flat word array.
    pub word_offset: i32,
    /// Number of words in this line.
    pub word_count: i32,
}
const _: () = assert!(core::mem::size_of::<VnLyricLineLegacy>() == 24);

struct ParsedLyricsBlob {
    lines: Vec<VnLyricLineLegacy>,
    words: Vec<VnLyricWordLegacy>,
    text_u16: Vec<u16>,
}

static PARSED_LYRICS_BLOBS: HandleRegistry<ParsedLyricsBlob> = HandleRegistry::new();

pub(crate) fn read_u16_slice(ptr: *const u16, len: i32) -> Result<String, VnStatus> {
    if len < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if len == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Non-null aligned UTF-16 slice of `len` `u16` code units for duration of call.
    let slice = unsafe { slice::from_raw_parts(ptr, usize::try_from(len).unwrap_or(0)) };
    Ok(String::from_utf16_lossy(slice))
}

pub(crate) fn write_u16_buf(
    text: &str,
    out_buf: *mut u16,
    out_cap: i32,
    out_written: *mut i32,
) -> Result<(), VnStatus> {
    ensure_out_ptr(out_written)?;
    let units: Vec<u16> = text.encode_utf16().collect();
    let len_i32 = i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)?;
    write_out(out_written, len_i32)?;
    if out_cap < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if out_cap < len_i32 {
        return Err(VnStatus::BufferTooSmall);
    }
    if units.is_empty() {
        return Ok(());
    }
    if out_buf.is_null() || !out_buf.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_buf` is non-null, aligned, and `out_cap >= units.len()`.
    unsafe {
        copy_nonoverlapping(units.as_ptr(), out_buf, units.len());
    }
    Ok(())
}

fn utf8_byte_to_utf16_offset(s: &str, byte_off: usize) -> usize {
    s.get(..byte_off).map_or_else(
        || s.encode_utf16().count(),
        |prefix| prefix.encode_utf16().count(),
    )
}

/// Legacy ABI 2.1 `vn_lyrics_parse`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_parse(
    bytes: *const u8,
    length: i32,
    encoding: i32,
    kind: i32,
    out_handle: *mut i64,
    out_lines: *mut *const VnLyricLineLegacy,
    out_count: *mut i32,
    out_words: *mut *const VnLyricWordLegacy,
    out_text: *mut *const u16,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        ensure_out_ptr(out_lines)?;
        ensure_out_ptr(out_count)?;
        ensure_out_ptr(out_words)?;
        ensure_out_ptr(out_text)?;
        let len_u32 = u32::try_from(length).map_err(|_| VnStatus::InvalidArg)?;
        let raw = read_bytes(bytes, len_u32)?;
        let fmt = LyricFormatKind::try_from(kind).map_err(|_| VnStatus::InvalidArg)?;
        if !matches!(encoding, 0 | 1) {
            return Err(VnStatus::InvalidArg);
        }
        let parsed = parse_lyrics(raw, encoding == 1, fmt).map_err(to_status)?;
        let blob = build_legacy_lyrics_blob(&parsed);
        publish_legacy_lyrics_blob(
            blob,
            (out_handle, out_count),
            (out_lines, out_words, out_text),
        )
    })
}

fn vec_or_null<T>(v: &[T]) -> *const T {
    if v.is_empty() { null() } else { v.as_ptr() }
}

fn publish_legacy_lyrics_blob(
    blob: ParsedLyricsBlob,
    scalars: (*mut i64, *mut i32),
    ptrs: (
        *mut *const VnLyricLineLegacy,
        *mut *const VnLyricWordLegacy,
        *mut *const u16,
    ),
) -> Result<(), VnStatus> {
    let count_i32 = i32::try_from(blob.lines.len()).map_err(|_| VnStatus::LimitExceeded)?;
    let handle = PARSED_LYRICS_BLOBS.insert(blob).map_err(to_status)?;
    let lease = PARSED_LYRICS_BLOBS.acquire(handle).ok_or(VnStatus::Fail)?;
    write_out(scalars.0, handle)?;
    write_out(scalars.1, count_i32)?;
    write_out(ptrs.0, vec_or_null(&lease.lines))?;
    write_out(ptrs.1, vec_or_null(&lease.words))?;
    write_out(ptrs.2, vec_or_null(&lease.text_u16))
}

fn build_legacy_lyrics_blob(parsed: &vnotch_core::lyrics::ParsedLyrics) -> ParsedLyricsBlob {
    let mut text_u16 = Vec::new();
    let mut lines = Vec::with_capacity(parsed.lines.len());
    let mut words = Vec::with_capacity(parsed.words.len());
    for l in &parsed.lines {
        let line_str = parsed.line_text(l);
        let line_off_u16 = text_u16.len();
        text_u16.extend(line_str.encode_utf16());
        let line_len_u16 = text_u16.len() - line_off_u16;
        let w_start = words.len();
        for w in parsed.line_words(l) {
            let b_off = usize::try_from(w.utf8_offset).unwrap_or(0);
            let b_len = usize::try_from(w.utf8_len).unwrap_or(0);
            let u16_off = utf8_byte_to_utf16_offset(line_str, b_off);
            let u16_end = utf8_byte_to_utf16_offset(line_str, b_off.saturating_add(b_len));
            words.push(VnLyricWordLegacy {
                start: w.start_ticks,
                end: w.end_ticks,
                offset: i32::try_from(u16_off).unwrap_or(0),
                length: i32::try_from(u16_end.saturating_sub(u16_off)).unwrap_or(0),
            });
        }
        lines.push(VnLyricLineLegacy {
            start: l.start_ticks,
            offset: i32::try_from(line_off_u16).unwrap_or(0),
            length: i32::try_from(line_len_u16).unwrap_or(0),
            word_offset: i32::try_from(w_start).unwrap_or(0),
            word_count: i32::try_from(words.len() - w_start).unwrap_or(0),
        });
    }
    ParsedLyricsBlob {
        lines,
        words,
        text_u16,
    }
}

/// Legacy ABI 2.1 `vn_lyrics_parsed_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_parsed_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if handle <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        if !PARSED_LYRICS_BLOBS.remove(handle) {
            return Err(VnStatus::InvalidArg);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_lyrics_parse_enhanced`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_parse_enhanced(
    source: *const u16,
    length: i32,
    time: i64,
    output: *mut u16,
    capacity: i32,
    out_written: *mut i32,
    words: *mut VnLyricWordLegacy,
    word_capacity: i32,
    out_word_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_written)?;
        ensure_out_ptr(out_word_count)?;
        let src = read_u16_slice(source, length)?;
        let (plain, parsed_words) = parse_enhanced(time, &src);
        write_u16_buf(&plain, output, capacity, out_written)?;

        let wc = i32::try_from(parsed_words.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_word_count, wc)?;
        if word_capacity < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if word_capacity < wc {
            return Err(VnStatus::BufferTooSmall);
        }
        write_legacy_words(&plain, &parsed_words, words, word_capacity)
    })
}

fn write_legacy_words(
    plain: &str,
    parsed_words: &[vnotch_core::lyrics::ParsedLyricWord],
    words: *mut VnLyricWordLegacy,
    word_capacity: i32,
) -> Result<(), VnStatus> {
    if parsed_words.is_empty() {
        return Ok(());
    }
    if words.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let _ = word_capacity;
    for (idx, w) in parsed_words.iter().enumerate() {
        let b_off = usize::try_from(w.utf8_offset).unwrap_or(0);
        let b_len = usize::try_from(w.utf8_len).unwrap_or(0);
        let u16_off = utf8_byte_to_utf16_offset(plain, b_off);
        let u16_end = utf8_byte_to_utf16_offset(plain, b_off.saturating_add(b_len));
        let packed = VnLyricWordLegacy {
            start: w.start_ticks,
            end: w.end_ticks,
            offset: i32::try_from(u16_off).unwrap_or(0),
            length: i32::try_from(u16_end.saturating_sub(u16_off)).unwrap_or(0),
        };
        // SAFETY: `words` is non-null and `idx < word_capacity`.
        unsafe {
            words.add(idx).write_unaligned(packed);
        }
    }
    Ok(())
}

/// Legacy ABI 2.1 `vn_lyrics_try_parse_lrc_line`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_try_parse_lrc_line(
    raw_line: *const u16,
    raw_line_len: i32,
    out_ticks: *mut i64,
    out_text_start: *mut i32,
    out_text_len: *mut i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ticks)?;
        ensure_out_ptr(out_text_start)?;
        ensure_out_ptr(out_text_len)?;
        ensure_out_ptr(out_ok)?;
        let line = read_u16_slice(raw_line, raw_line_len)?;
        if let Some((ticks, start_b, len_b)) = try_parse_lrc_line(&line) {
            let start_u16 = utf8_byte_to_utf16_offset(&line, start_b);
            let end_u16 = utf8_byte_to_utf16_offset(&line, start_b.saturating_add(len_b));
            let len_u16 = end_u16.saturating_sub(start_u16);
            write_out(out_ticks, ticks)?;
            write_out(out_text_start, i32::try_from(start_u16).unwrap_or(0))?;
            write_out(out_text_len, i32::try_from(len_u16).unwrap_or(0))?;
            write_out(out_ok, 1)
        } else {
            write_out(out_ticks, 0)?;
            write_out(out_text_start, 0)?;
            write_out(out_text_len, 0)?;
            write_out(out_ok, 0)
        }
    })
}

/// Legacy ABI 2.1 `vn_lyrics_contains_whole_phrase`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_contains_whole_phrase(
    text: *const u16,
    text_len: i32,
    phrase: *const u16,
    phrase_len: i32,
    out_contains: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_contains)?;
        let t = read_u16_slice(text, text_len)?;
        let p = read_u16_slice(phrase, phrase_len)?;
        write_out(out_contains, u8::from(contains_whole_phrase(&t, &p)))
    })
}

/// Legacy ABI 2.1 `vn_lyrics_is_generic_platform_name`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_is_generic_platform_name(
    artist: *const u16,
    artist_len: i32,
    out_is_generic: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_generic)?;
        let a = read_u16_slice(artist, artist_len)?;
        write_out(out_is_generic, u8::from(is_generic_platform_name(&a)))
    })
}

/// Legacy ABI 2.1 `vn_lyrics_clean_artist_span`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_clean_artist_span(
    artist: *const u16,
    artist_len: i32,
    out_start: *mut i32,
    out_length: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_start)?;
        ensure_out_ptr(out_length)?;
        let a = read_u16_slice(artist, artist_len)?;
        let cleaned = clean_artist_span(&a);
        if cleaned.is_empty() {
            write_out(out_start, 0)?;
            return write_out(out_length, 0);
        }
        let byte_start = cleaned.as_ptr() as usize - a.as_ptr() as usize;
        let u16_start = utf8_byte_to_utf16_offset(&a, byte_start);
        let u16_len = cleaned.encode_utf16().count();
        write_out(out_start, i32::try_from(u16_start).unwrap_or(0))?;
        write_out(out_length, i32::try_from(u16_len).unwrap_or(0))
    })
}

/// Legacy ABI 2.1 `vn_lyrics_normalize_for_matching`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_normalize_for_matching(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let t = read_u16_slice(text_ptr, text_len)?;
        let norm = lyrics_normalize_for_matching(&t);
        write_u16_buf(&norm, out_buf, out_cap, out_written)
    })
}

/// Legacy ABI 2.1 `vn_lyrics_strip_title_extras`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_strip_title_extras(
    title_ptr: *const u16,
    title_len: i32,
    is_turkic: u8,
    out_buf: *mut u16,
    out_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let t = read_u16_slice(title_ptr, title_len)?;
        let stripped = strip_title_extras(&t, is_turkic != 0);
        write_u16_buf(&stripped, out_buf, out_cap, out_written)
    })
}

/// Legacy ABI 2.1 `vn_lyrics_is_credit_header_line`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_is_credit_header_line(
    text_ptr: *const u16,
    text_len: i32,
    time_ticks: i64,
    out_is_credit: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_is_credit)?;
        let t = read_u16_slice(text_ptr, text_len)?;
        write_out(
            out_is_credit,
            u8::from(is_credit_header_line(&t, time_ticks)),
        )
    })
}

/// Legacy ABI 2.1 `vn_lyrics_decode_krc_payload`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_decode_krc_payload(
    raw_bytes: *const u8,
    raw_len: i32,
    out_zlib_bytes: *mut u8,
    out_zlib_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_zlib_len)?;
        let len_u32 = u32::try_from(raw_len).map_err(|_| VnStatus::InvalidArg)?;
        let raw = read_bytes(raw_bytes, len_u32)?;
        let decoded = decode_krc_payload(raw).map_err(to_status)?;
        let out_len_i32 = i32::try_from(decoded.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_zlib_len, out_len_i32)?;
        if out_zlib_bytes.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Legacy caller passes `out_zlib_bytes` sized >= `raw_len - 4` (`decoded.len()`).
        unsafe {
            copy_nonoverlapping(decoded.as_ptr(), out_zlib_bytes, decoded.len());
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 `vn_lyrics_brightness_apply`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_brightness_apply(
    pixels: *mut u8,
    byte_count: i32,
    out_modified: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_modified)?;
        if byte_count < 0 || byte_count % 4 != 0 {
            return Err(VnStatus::InvalidArg);
        }
        if byte_count == 0 {
            return write_out(out_modified, 0);
        }
        if pixels.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let len = usize::try_from(byte_count).unwrap_or(0);
        // SAFETY: Caller supplies mutable BGRA byte slice of `byte_count` bytes.
        let slice = unsafe { slice::from_raw_parts_mut(pixels, len) };
        let modified = apply_brightness_bgra(slice).map_err(to_status)?;
        write_out(out_modified, u8::from(modified))
    })
}

/// Legacy ABI 2.1 `vn_lyrics_provider_order_parse`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_lyrics_provider_order_parse(
    raw: *const u16,
    raw_len: i32,
    is_null: u8,
    out_indices: *mut u8,
    cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_count)?;
        let order = if is_null != 0 {
            parse_provider_order(None)
        } else {
            let s = read_u16_slice(raw, raw_len)?;
            parse_provider_order(Some(&s))
        };
        let count_i32 = i32::try_from(order.len()).unwrap_or(6);
        write_out(out_count, count_i32)?;
        if cap < count_i32 {
            return Err(VnStatus::BufferTooSmall);
        }
        if out_indices.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_indices` is non-null with capacity `>= order.len()`.
        unsafe {
            copy_nonoverlapping(order.as_ptr(), out_indices, order.len());
        }
        Ok(())
    })
}

// Keep unused null_mut import suppressed if not used
const _: fn() -> *mut u8 = null_mut;
