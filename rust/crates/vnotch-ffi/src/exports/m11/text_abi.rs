//! Non-legacy C ABI 2.2 UTF-8 exports for text integrity, weekdays, structured Markdown, glossary, prompts, and input sanitization.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use serde::Serialize;
use vnotch_core::translation::{
    analyze_language, contains_emoji, detect_for_passthrough, detect_language, find_shortcodes,
    format_text, has_letter_outside_shortcodes, is_keyboard_mash, sanitize_input,
    structured::normalize_social_icons,
};

use super::pods::{
    ensure_out_ptr, ensure_out_u8, read_utf8_opt, write_out_bool, write_owned_json,
    write_owned_str_or_empty,
};
use crate::abi::{VnOwnedBytes, ffi_guard};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubSliceDto {
    offset: usize,
    length: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LanguageAnalysisDto<'a> {
    text: &'a str,
    detected_language: Option<&'a str>,
    confidence: Option<f64>,
    passthrough_language: Option<&'a str>,
}

/// Checks if text element contains emoji (`vn_translation_structured_contains_emoji_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_structured_contains_emoji_v2(
    elem_utf8: *const u8,
    elem_len: u32,
    out_contains: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_contains)?;
        let text = read_utf8_opt(elem_utf8, elem_len, true)?;
        write_out_bool(out_contains, contains_emoji(text))
    })
}

/// Finds emoji shortcode UTF-8 byte slices as JSON array (`vn_translation_structured_find_shortcodes_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_structured_find_shortcodes_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        let mut slices = Vec::new();
        find_shortcodes(text, &mut slices);
        let dtos: Vec<SubSliceDto> = slices
            .into_iter()
            .map(|(offset, length)| SubSliceDto { offset, length })
            .collect();
        write_owned_json(out_json_utf8, &dtos)
    })
}

/// Checks if text contains prose letters outside shortcodes (`vn_translation_structured_has_letter_outside_shortcodes_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_structured_has_letter_outside_shortcodes_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_has_letter: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_has_letter)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_out_bool(out_has_letter, has_letter_outside_shortcodes(text))
    })
}

/// Formats translated text (`vn_translation_format_text_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_format_text_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, &format_text(text))
    })
}

/// Normalizes Facebook CDN social emoji links (`vn_translation_structured_normalize_social_icons_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_structured_normalize_social_icons_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, &normalize_social_icons(text))
    })
}

/// Detects primary language code via glossary/script/whatlang (`vn_translation_lang_detect_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_detect_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, detect_language(text).unwrap_or(""))
    })
}

/// Detects uniform high-confidence passthrough language (`vn_translation_lang_detect_for_passthrough_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_detect_for_passthrough_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, detect_for_passthrough(text).unwrap_or(""))
    })
}

/// Analyzes language, statistical confidence, and passthrough suitability as JSON (`vn_translation_lang_analyze_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_analyze_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json_utf8)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        let analysis = analyze_language(text);
        let dto = LanguageAnalysisDto {
            text: &analysis.text,
            detected_language: analysis.detected_language,
            confidence: analysis.confidence,
            passthrough_language: analysis.passthrough_language,
        };
        write_owned_json(out_json_utf8, &dto)
    })
}

/// Sanitizes user translation input (`vn_translation_input_sanitize_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_input_sanitize_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, &sanitize_input(text))
    })
}

/// Detects non-translatable keyboard mash strings (`vn_translation_input_is_keyboard_mash_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_input_is_keyboard_mash_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_out_bool(out_result, is_keyboard_mash(text))
    })
}
