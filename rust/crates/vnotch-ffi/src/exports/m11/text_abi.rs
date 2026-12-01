//! Non-legacy C ABI 2.2 UTF-8 exports for text integrity, weekdays, structured Markdown, glossary, prompts, and input sanitization.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use serde::Serialize;
use vnotch_core::translation::{
    analyze_language, clean_text, contains_emoji, detect_for_passthrough, detect_language,
    detect_unambiguous_script, english_statement_subject, extract_facts, extract_weekdays,
    find_glossary_entry, find_shortcodes, format_text, has_at_least_letters,
    has_letter_outside_shortcodes, has_unresolved_placeholder, inspect_integrity,
    is_clear_statement, is_hunyuan_supported, is_keyboard_mash, preserves_statement,
    preserves_weekdays, sanitize_control_tokens, sanitize_input, split_passthrough_sentences,
    structured::normalize_social_icons,
};

use super::pods::{
    VnIntegrityInspectOut, VnUtf8PairReq, VnUtf8QuadReq, ensure_out_ptr, ensure_out_u8, read_req,
    read_utf8_opt, write_out, write_out_bool, write_owned_json, write_owned_str_or_empty,
};
use crate::abi::{VnOwnedBytes, ffi_guard};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WeekdaySpanDto {
    index: usize,
    length: usize,
    day: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TextFactSpanDto {
    offset: usize,
    length: usize,
    trimmed_length: usize,
    is_numeric: bool,
    is_idiomatic_one: bool,
    is_entity: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubSliceDto {
    offset: usize,
    length: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GlossaryEntryDto<'a> {
    source: &'a str,
    meaning: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LanguageAnalysisDto<'a> {
    text: &'a str,
    detected_language: Option<&'a str>,
    confidence: Option<f64>,
    passthrough_language: Option<&'a str>,
}

/// Checks weekday preservation (`s0=orig, s1=src, s2=trans, s3=tgt`) (`vn_translation_date_preserves_weekdays_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_date_preserves_weekdays_v2(
    req: *const VnUtf8QuadReq,
    out_preserved: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_preserved)?;
        let r = read_req(req)?;
        let orig = read_utf8_opt(r.s0_utf8, r.s0_len, true)?;
        let src = read_utf8_opt(r.s1_utf8, r.s1_len, true)?;
        let trans = read_utf8_opt(r.s2_utf8, r.s2_len, true)?;
        let tgt = read_utf8_opt(r.s3_utf8, r.s3_len, true)?;
        write_out_bool(out_preserved, preserves_weekdays(orig, src, trans, tgt))
    })
}

/// Extracts UTF-8 byte weekday spans as JSON array (`first=text, second=lang`) (`vn_translation_date_extract_weekdays_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_date_extract_weekdays_v2(
    req: *const VnUtf8PairReq,
    sort_by_index: u8,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let text = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let lang = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        let mut spans = Vec::new();
        extract_weekdays(text, lang, sort_by_index != 0, &mut spans);
        let dtos: Vec<WeekdaySpanDto> = spans
            .into_iter()
            .map(|s| WeekdaySpanDto {
                index: s.index,
                length: s.length,
                day: s.day,
            })
            .collect();
        write_owned_json(out_json_utf8, &dtos)
    })
}

/// Extracts UTF-8 byte text fact spans as JSON array (`vn_translation_integrity_extract_facts_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_integrity_extract_facts_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        let mut spans = Vec::new();
        extract_facts(text, &mut spans);
        let dtos: Vec<TextFactSpanDto> = spans
            .into_iter()
            .map(|s| TextFactSpanDto {
                offset: s.offset,
                length: s.length,
                trimmed_length: s.trimmed_length,
                is_numeric: s.is_numeric,
                is_idiomatic_one: s.is_idiomatic_one,
                is_entity: s.is_entity,
            })
            .collect();
        write_owned_json(out_json_utf8, &dtos)
    })
}

/// Inspects literal/placeholder preservation (`first=source, second=translated`) (`vn_translation_integrity_inspect_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_integrity_inspect_v2(
    req: *const VnUtf8PairReq,
    out_res: *mut VnIntegrityInspectOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_res)?;
        let r = read_req(req)?;
        let src = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let dst = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        let res = inspect_integrity(src, dst);
        write_out(
            out_res,
            VnIntegrityInspectOut {
                literals_preserved: u8::from(res.literals_preserved),
                protected_preserved: u8::from(res.protected_preserved),
            },
        )
    })
}

/// Checks for unresolved protected placeholders (`first=source, second=translated`) (`vn_translation_has_unresolved_placeholder_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_has_unresolved_placeholder_v2(
    req: *const VnUtf8PairReq,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let r = read_req(req)?;
        let src = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let dst = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        write_out_bool(out_result, has_unresolved_placeholder(src, dst))
    })
}

/// Cleans model translation text (`vn_translation_clean_text_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_clean_text_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, clean_text(text))
    })
}

/// Checks if source text is a clear statement (`first=text, second=resolved_source`) (`vn_translation_is_clear_statement_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_is_clear_statement_v2(
    req: *const VnUtf8PairReq,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let r = read_req(req)?;
        let text = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let src = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        write_out_bool(out_result, is_clear_statement(text, src))
    })
}

/// Checks statement mood preservation (`s0=text, s1=resolved_source, s2=translated`) (`vn_translation_preserves_statement_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_preserves_statement_v2(
    req: *const VnUtf8QuadReq,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let r = read_req(req)?;
        let text = read_utf8_opt(r.s0_utf8, r.s0_len, true)?;
        let src = read_utf8_opt(r.s1_utf8, r.s1_len, true)?;
        let trans = read_utf8_opt(r.s2_utf8, r.s2_len, true)?;
        write_out_bool(out_result, preserves_statement(text, src, trans))
    })
}

/// Extracts implied English subject (`s0=text, s1=resolved_source, s2=target`) (`vn_translation_english_statement_subject_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_english_statement_subject_v2(
    req: *const VnUtf8QuadReq,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let text = read_utf8_opt(r.s0_utf8, r.s0_len, true)?;
        let src = read_utf8_opt(r.s1_utf8, r.s1_len, true)?;
        let tgt = read_utf8_opt(r.s2_utf8, r.s2_len, true)?;
        write_owned_str_or_empty(
            out_utf8,
            english_statement_subject(text, src, tgt).unwrap_or(""),
        )
    })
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

/// Looks up matching phrase glossary entry (`first=text, second=src`) (`vn_translation_glossary_find_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_glossary_find_v2(
    req: *const VnUtf8PairReq,
    out_found: *mut u8,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_found)?;
        ensure_out_ptr(out_json_utf8)?;
        let r = read_req(req)?;
        let text = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let src = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        let Some(entry) = find_glossary_entry(text, src) else {
            write_out_bool(out_found, false)?;
            return write_out(out_json_utf8, VnOwnedBytes::empty());
        };
        write_out_bool(out_found, true)?;
        write_owned_json(
            out_json_utf8,
            &GlossaryEntryDto {
                source: entry.source,
                meaning: entry.meaning,
            },
        )
    })
}

/// Checks Hunyuan language pair support (`first=source, second=target`) (`vn_transprompts_is_hunyuan_supported_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_transprompts_is_hunyuan_supported_v2(
    req: *const VnUtf8PairReq,
    out_supported: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_supported)?;
        let r = read_req(req)?;
        let src = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let tgt = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        write_out_bool(out_supported, is_hunyuan_supported(src, tgt))
    })
}

/// Strips special LLM control tokens from prompt text (`vn_transprompts_sanitize_control_tokens_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_transprompts_sanitize_control_tokens_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let input = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, &sanitize_control_tokens(input))
    })
}

/// Checks if text has at least `minimum` alphabetic characters (`vn_translation_lang_has_at_least_letters_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_has_at_least_letters_v2(
    text_utf8: *const u8,
    text_len: u32,
    minimum: i32,
    out_has: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_has)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_out_bool(out_has, has_at_least_letters(text, minimum))
    })
}

/// Detects unambiguous script language code (`vn_translation_lang_detect_unambiguous_script_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_detect_unambiguous_script_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_utf8)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        write_owned_str_or_empty(out_utf8, detect_unambiguous_script(text).unwrap_or(""))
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

/// Splits passthrough sentences into UTF-8 byte slices JSON (`vn_translation_lang_split_passthrough_sentences_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_split_passthrough_sentences_v2(
    text_utf8: *const u8,
    text_len: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        let dtos: Vec<SubSliceDto> = split_passthrough_sentences(text)
            .into_iter()
            .map(|(offset, length)| SubSliceDto { offset, length })
            .collect();
        write_owned_json(out_json_utf8, &dtos)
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
