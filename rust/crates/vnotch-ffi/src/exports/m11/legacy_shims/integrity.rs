//! Frozen ABI 2.1 legacy UTF-16 shims for date/fact/meaning/text/structured integrity and formatting.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use vnotch_core::translation::{
    clean_text, contains_emoji, english_statement_subject, extract_facts, extract_weekdays,
    find_shortcodes, format_text, has_letter_outside_shortcodes, has_unresolved_placeholder,
    inspect_integrity, is_clear_statement, preserves_statement, preserves_weekdays,
};

use super::super::pods::{
    VnSubTextSliceLegacy, VnTextFactSpanLegacy, VnWeekdaySpanLegacy, decode_u16_opt,
    ensure_out_ptr, ensure_out_u8, utf8_byte_to_u16_offset, write_out, write_out_bool,
    write_str_as_u16_out, write_unaligned_out,
};
use crate::abi::{VnStatus, ffi_guard};

fn write_packed_slice<T: Copy>(
    out_ptr: *mut T,
    out_cap: i32,
    out_count: *mut i32,
    items: &[T],
) -> Result<(), VnStatus> {
    ensure_out_ptr(out_count)?;
    if out_cap < 0 {
        return Err(VnStatus::InvalidArg);
    }
    let needed = i32::try_from(items.len()).map_err(|_| VnStatus::InvalidArg)?;
    write_out(out_count, needed)?;
    if items.is_empty() {
        return Ok(());
    }
    if out_ptr.is_null() {
        return Err(if out_cap == 0 {
            VnStatus::BufferTooSmall
        } else {
            VnStatus::InvalidArg
        });
    }
    let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
    if cap < items.len() {
        return Err(VnStatus::BufferTooSmall);
    }
    for (idx, item) in items.iter().copied().enumerate() {
        // SAFETY: `out_ptr` has capacity `>= items.len()`; `write_unaligned` handles `Pack = 1`.
        unsafe {
            write_unaligned_out(out_ptr.add(idx), item)?;
        }
    }
    Ok(())
}

/// Legacy ABI 2.1 `vn_translation_date_preserves_weekdays`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_date_preserves_weekdays(
    orig_ptr: *const u16,
    orig_len: i32,
    src_ptr: *const u16,
    src_len: i32,
    trans_ptr: *const u16,
    trans_len: i32,
    tgt_ptr: *const u16,
    tgt_len: i32,
    out_preserved: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_preserved)?;
        let orig = decode_u16_opt(orig_ptr, orig_len)?;
        let src = decode_u16_opt(src_ptr, src_len)?;
        let trans = decode_u16_opt(trans_ptr, trans_len)?;
        let tgt = decode_u16_opt(tgt_ptr, tgt_len)?;
        write_out_bool(out_preserved, preserves_weekdays(&orig, &src, &trans, &tgt))
    })
}

/// Legacy ABI 2.1 `vn_translation_date_extract_weekdays`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_date_extract_weekdays(
    text_ptr: *const u16,
    text_len: i32,
    lang_ptr: *const u16,
    lang_len: i32,
    sort_by_index: u8,
    out_spans: *mut VnWeekdaySpanLegacy,
    out_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let lang = decode_u16_opt(lang_ptr, lang_len)?;
        let mut spans = Vec::new();
        extract_weekdays(&text, &lang, sort_by_index != 0, &mut spans);
        let packed: Vec<VnWeekdaySpanLegacy> = spans
            .into_iter()
            .map(|s| {
                let start = utf8_byte_to_u16_offset(&text, s.index);
                let end = utf8_byte_to_u16_offset(&text, s.index + s.length);
                VnWeekdaySpanLegacy {
                    index: start,
                    length: end - start,
                    day: s.day,
                }
            })
            .collect();
        write_packed_slice(out_spans, out_cap, out_count, &packed)
    })
}

/// Legacy ABI 2.1 `vn_translation_integrity_extract_facts`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_integrity_extract_facts(
    text_ptr: *const u16,
    text_len: i32,
    out_spans: *mut VnTextFactSpanLegacy,
    span_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let mut spans = Vec::new();
        extract_facts(&text, &mut spans);
        let packed: Vec<VnTextFactSpanLegacy> = spans
            .into_iter()
            .map(|s| {
                let start = utf8_byte_to_u16_offset(&text, s.offset);
                let end = utf8_byte_to_u16_offset(&text, s.offset + s.length);
                let trim_end = utf8_byte_to_u16_offset(&text, s.offset + s.trimmed_length);
                VnTextFactSpanLegacy {
                    offset: start,
                    length: end - start,
                    trimmed_length: trim_end - start,
                    is_numeric: u8::from(s.is_numeric),
                    is_idiomatic_one: u8::from(s.is_idiomatic_one),
                    is_entity: u8::from(s.is_entity),
                    reserved: 0,
                }
            })
            .collect();
        write_packed_slice(out_spans, span_cap, out_count, &packed)
    })
}

/// Legacy ABI 2.1 `vn_translation_integrity_inspect`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_integrity_inspect(
    source_ptr: *const u16,
    source_len: i32,
    translated_ptr: *const u16,
    translated_len: i32,
    out_literals_preserved: *mut u8,
    out_protected_preserved: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_literals_preserved)?;
        ensure_out_u8(out_protected_preserved)?;
        let src = decode_u16_opt(source_ptr, source_len)?;
        let dst = decode_u16_opt(translated_ptr, translated_len)?;
        let res = inspect_integrity(&src, &dst);
        write_out_bool(out_literals_preserved, res.literals_preserved)?;
        write_out_bool(out_protected_preserved, res.protected_preserved)
    })
}

/// Legacy ABI 2.1 `vn_translation_has_unresolved_placeholder`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_has_unresolved_placeholder(
    source_ptr: *const u16,
    source_len: i32,
    translated_ptr: *const u16,
    translated_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let src = decode_u16_opt(source_ptr, source_len)?;
        let dst = decode_u16_opt(translated_ptr, translated_len)?;
        write_out_bool(out_result, has_unresolved_placeholder(&src, &dst))
    })
}

/// Legacy ABI 2.1 `vn_translation_clean_text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_clean_text(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let cleaned = clean_text(&text);
        write_str_as_u16_out(out_buf, out_cap, out_len, cleaned)
    })
}

/// Legacy ABI 2.1 `vn_translation_is_clear_statement`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_is_clear_statement(
    text_ptr: *const u16,
    text_len: i32,
    resolved_source_ptr: *const u16,
    resolved_source_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let text = decode_u16_opt(text_ptr, text_len)?;
        let src = decode_u16_opt(resolved_source_ptr, resolved_source_len)?;
        write_out_bool(out_result, is_clear_statement(&text, &src))
    })
}

/// Legacy ABI 2.1 `vn_translation_preserves_statement`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_preserves_statement(
    text_ptr: *const u16,
    text_len: i32,
    resolved_source_ptr: *const u16,
    resolved_source_len: i32,
    translated_ptr: *const u16,
    translated_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let text = decode_u16_opt(text_ptr, text_len)?;
        let src = decode_u16_opt(resolved_source_ptr, resolved_source_len)?;
        let trans = decode_u16_opt(translated_ptr, translated_len)?;
        write_out_bool(out_result, preserves_statement(&text, &src, &trans))
    })
}

/// Legacy ABI 2.1 `vn_translation_english_statement_subject`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_english_statement_subject(
    text_ptr: *const u16,
    text_len: i32,
    resolved_source_ptr: *const u16,
    resolved_source_len: i32,
    target_ptr: *const u16,
    target_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let src = decode_u16_opt(resolved_source_ptr, resolved_source_len)?;
        let tgt = decode_u16_opt(target_ptr, target_len)?;
        let subj = english_statement_subject(&text, &src, &tgt).unwrap_or("");
        write_str_as_u16_out(out_buf, out_cap, out_len, subj)
    })
}

/// Legacy ABI 2.1 `vn_translation_structured_contains_emoji`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_structured_contains_emoji(
    elem_ptr: *const u16,
    elem_len: i32,
    out_contains: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_contains)?;
        let text = decode_u16_opt(elem_ptr, elem_len)?;
        write_out_bool(out_contains, contains_emoji(&text))
    })
}

/// Legacy ABI 2.1 `vn_translation_structured_find_shortcodes`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_structured_find_shortcodes(
    text_ptr: *const u16,
    text_len: i32,
    out_slices: *mut VnSubTextSliceLegacy,
    slice_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let mut slices = Vec::new();
        find_shortcodes(&text, &mut slices);
        let packed: Vec<VnSubTextSliceLegacy> = slices
            .into_iter()
            .map(|(off, len)| {
                let start = utf8_byte_to_u16_offset(&text, off);
                let end = utf8_byte_to_u16_offset(&text, off + len);
                VnSubTextSliceLegacy {
                    offset: start,
                    length: end - start,
                }
            })
            .collect();
        write_packed_slice(out_slices, slice_cap, out_count, &packed)
    })
}

/// Legacy ABI 2.1 `vn_translation_structured_has_letter_outside_shortcodes`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_structured_has_letter_outside_shortcodes(
    text_ptr: *const u16,
    text_len: i32,
    out_has_letter: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_has_letter)?;
        let text = decode_u16_opt(text_ptr, text_len)?;
        write_out_bool(out_has_letter, has_letter_outside_shortcodes(&text))
    })
}

/// Legacy ABI 2.1 `vn_translation_format_text`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_format_text(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let formatted = format_text(&text);
        write_str_as_u16_out(out_buf, out_cap, out_len, &formatted)
    })
}
