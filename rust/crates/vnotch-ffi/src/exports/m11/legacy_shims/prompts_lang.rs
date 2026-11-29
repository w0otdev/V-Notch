//! Frozen ABI 2.1 legacy UTF-16 shims for phrase glossary, prompts, language helpers, and input sanitization.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use vnotch_core::translation::{
    detect_unambiguous_script, find_glossary_entry, has_at_least_letters, is_hunyuan_supported,
    is_keyboard_mash, sanitize_control_tokens, sanitize_input, split_passthrough_sentences,
};

use super::super::pods::{
    VnSubTextSliceLegacy, decode_u16_opt, ensure_out_ptr, ensure_out_u8, utf8_byte_to_u16_offset,
    write_out, write_out_bool, write_str_as_u16_out, write_u16_out, write_unaligned_out,
};
use crate::abi::{VnStatus, ffi_guard};

/// Legacy ABI 2.1 `vn_translation_glossary_find`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_glossary_find(
    text_ptr: *const u16,
    text_len: i32,
    src_ptr: *const u16,
    src_len: i32,
    out_src_buf: *mut u16,
    out_src_cap: i32,
    out_src_len: *mut i32,
    out_meaning_buf: *mut u16,
    out_meaning_cap: i32,
    out_meaning_len: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_found)?;
        ensure_out_ptr(out_src_len)?;
        ensure_out_ptr(out_meaning_len)?;
        write_out_bool(out_found, false)?;
        write_out(out_src_len, 0)?;
        write_out(out_meaning_len, 0)?;

        let text = decode_u16_opt(text_ptr, text_len)?;
        let src = decode_u16_opt(src_ptr, src_len)?;
        let Some(entry) = find_glossary_entry(&text, &src) else {
            return Ok(());
        };
        let src_u16: Vec<u16> = entry.source.encode_utf16().collect();
        let meaning_u16: Vec<u16> = entry.meaning.encode_utf16().collect();
        write_out_bool(out_found, true)?;
        let src_res = write_u16_out(out_src_buf, out_src_cap, out_src_len, &src_u16);
        let meaning_res = write_u16_out(
            out_meaning_buf,
            out_meaning_cap,
            out_meaning_len,
            &meaning_u16,
        );
        if matches!(src_res, Err(VnStatus::InvalidArg)) {
            return src_res;
        }
        meaning_res?;
        src_res
    })
}

/// Legacy ABI 2.1 `vn_transprompts_is_hunyuan_supported`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transprompts_is_hunyuan_supported(
    source: *const u16,
    source_len: i32,
    target: *const u16,
    target_len: i32,
    out_supported: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_supported)?;
        let src = decode_u16_opt(source, source_len)?;
        let tgt = decode_u16_opt(target, target_len)?;
        write_out_bool(out_supported, is_hunyuan_supported(&src, &tgt))
    })
}

/// Legacy ABI 2.1 `vn_transprompts_sanitize_control_tokens`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transprompts_sanitize_control_tokens(
    text: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let input = decode_u16_opt(text, text_len)?;
        let clean = sanitize_control_tokens(&input);
        write_str_as_u16_out(out_buf, out_cap, out_len, &clean)
    })
}

/// Legacy ABI 2.1 `vn_translation_lang_has_at_least_letters`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_has_at_least_letters(
    text_ptr: *const u16,
    text_len: i32,
    minimum: i32,
    out_has: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_has)?;
        let text = decode_u16_opt(text_ptr, text_len)?;
        write_out_bool(out_has, has_at_least_letters(&text, minimum))
    })
}

/// Legacy ABI 2.1 `vn_translation_lang_detect_unambiguous_script`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_detect_unambiguous_script(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let lang = detect_unambiguous_script(&text).unwrap_or("");
        write_str_as_u16_out(out_buf, out_cap, out_len, lang)
    })
}

fn write_subtext_slices(
    text: &str,
    slices: &[(usize, usize)],
    out_slices: *mut VnSubTextSliceLegacy,
    slice_cap: i32,
    out_count: *mut i32,
) -> Result<(), VnStatus> {
    let needed = i32::try_from(slices.len()).map_err(|_| VnStatus::InvalidArg)?;
    write_out(out_count, needed)?;
    if slices.is_empty() {
        return Ok(());
    }
    if out_slices.is_null() {
        return Err(if slice_cap == 0 {
            VnStatus::BufferTooSmall
        } else {
            VnStatus::InvalidArg
        });
    }
    let cap = usize::try_from(slice_cap).map_err(|_| VnStatus::InvalidArg)?;
    if cap < slices.len() {
        return Err(VnStatus::BufferTooSmall);
    }
    for (idx, &(off, len)) in slices.iter().enumerate() {
        let start = utf8_byte_to_u16_offset(text, off);
        let end = utf8_byte_to_u16_offset(text, off + len);
        // SAFETY: `out_slices` has capacity `>= slices.len()`.
        unsafe {
            write_unaligned_out(
                out_slices.add(idx),
                VnSubTextSliceLegacy {
                    offset: start,
                    length: end - start,
                },
            )?;
        }
    }
    Ok(())
}

/// Legacy ABI 2.1 `vn_translation_lang_split_passthrough_sentences`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lang_split_passthrough_sentences(
    text_ptr: *const u16,
    text_len: i32,
    out_slices: *mut VnSubTextSliceLegacy,
    slice_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_count)?;
        if slice_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let text = decode_u16_opt(text_ptr, text_len)?;
        let slices = split_passthrough_sentences(&text);
        write_subtext_slices(&text, &slices, out_slices, slice_cap, out_count)
    })
}

/// Legacy ABI 2.1 `vn_translation_input_sanitize`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_input_sanitize(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let text = decode_u16_opt(text_ptr, text_len)?;
        let clean = sanitize_input(&text);
        write_str_as_u16_out(out_buf, out_cap, out_len, &clean)
    })
}

/// Legacy ABI 2.1 `vn_translation_input_is_keyboard_mash`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_input_is_keyboard_mash(
    text_ptr: *const u16,
    text_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_result)?;
        let text = decode_u16_opt(text_ptr, text_len)?;
        write_out_bool(out_result, is_keyboard_mash(&text))
    })
}
