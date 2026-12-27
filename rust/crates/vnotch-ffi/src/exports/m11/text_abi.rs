//! Non-legacy C ABI 2.2 UTF-8 exports for text integrity, weekdays, structured Markdown, glossary, prompts, and input sanitization.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use serde::Serialize;
use vnotch_core::translation::{
    analyze_language, contains_emoji, detect_for_passthrough, detect_language, find_shortcodes,
    format_text, has_letter_outside_shortcodes, is_keyboard_mash, sanitize_input,
    structured::{
        has_markdown, has_translatable_prose, is_only_icons, is_social_icon,
        normalize_social_icons, source_structured_signature, verify_structured_translation,
    },
};

use super::pods::{
    VnUtf8PairReq, ensure_out_ptr, ensure_out_u8, read_req, read_utf8_opt, write_out_bool,
    write_owned_json, write_owned_str_or_empty,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m11::runtime_dl::{ModelStoreFsRequest, run_model_store_fs_op};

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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Classifies structured text (`0 = HasMarkdown, 1 = IsOnlyIcons, 2 = HasTranslatableProse`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_structured_classify_v2(
    text_utf8: *const u8,
    text_len: u32,
    mode: u32,
    out_flag: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_flag)?;
        let text = read_utf8_opt(text_utf8, text_len, true)?;
        let res = match mode {
            0 => has_markdown(text),
            1 => is_only_icons(text),
            2 => has_translatable_prose(text),
            _ => return Err(VnStatus::InvalidArg),
        };
        write_out_bool(out_flag, res)
    })
}

/// Evaluates paired structured strings (`0 = IsSocialIcon(url, label), 1 = VerifySignature(src, dst)`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_structured_eval_pair_v2(
    req: *const VnUtf8PairReq,
    mode: u32,
    out_flag: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_flag)?;
        let r = read_req(req)?;
        let first = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let second = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        let res = match mode {
            0 => is_social_icon(Some(first), second),
            1 => source_structured_signature(first)
                .is_none_or(|sig| verify_structured_translation(&sig, second).is_ok()),
            _ => return Err(VnStatus::InvalidArg),
        };
        write_out_bool(out_flag, res)
    })
}

/// Executes a `TranslationModelStore` filesystem operation (`0=IsInstalled, 1=VerifyAll, 2=ImportFolder, 3=Remove, 4=VerifySingle`) (`vn_translation_model_store_fs_op_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_model_store_fs_op_v2(
    op: u32,
    req_json_utf8: *const u8,
    req_len: u32,
    out_flag: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_flag)?;
        let raw = read_utf8_opt(req_json_utf8, req_len, false)?;
        let req: ModelStoreFsRequest =
            serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let ok = run_model_store_fs_op(op, &req).map_err(|ref e| VnStatus::from(e))?;
        write_out_bool(out_flag, ok)
    })
}
