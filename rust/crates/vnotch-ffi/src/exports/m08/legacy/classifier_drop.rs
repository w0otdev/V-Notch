//! Frozen ABI 2.1 shims for classifier, sensitive scanner, SSRF/drop parsers, and path checks.
#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures"
)]

use std::slice;

use vnotch_core::clipboard::classifier::{
    classify_groups, contains_email, is_image_path, looks_like_code, try_extract_hex_color,
    try_parse_color,
};
use vnotch_core::clipboard::sensitive::{analyze_utf16, is_sensitive_file_name};
use vnotch_core::clipboard::ssrf::{
    extract_download_url_image, extract_html_img_src, extract_source_url, is_blocked_device_path,
    is_cloud_placeholder_tag, is_public_ip_bytes, strip_html_fragment_tags,
    validate_data_uri_image,
};

use super::{borrow_u16_slice, borrow_utf16_as_string, write_u16_out, write_val};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m08::fs_win32::{validate_file_handle_u16, validate_reparse_point_u16};

fn utf16_offset_to(s: &str, byte_idx: usize) -> i32 {
    let prefix = s.get(..byte_idx).unwrap_or(s);
    i32::try_from(prefix.encode_utf16().count()).unwrap_or(i32::MAX)
}

/// Checks if a path has a supported image extension (`vn_clipboard_is_image_path`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_is_image_path(
    path_ptr: *const u16,
    path_len: i32,
    out_is_image: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_is_image, 0)?;
        let s = borrow_utf16_as_string(path_ptr, path_len)?;
        write_val(out_is_image, u8::from(is_image_path(&s)))
    })
}

/// Parses CSS hex/rgb/rgba/hsl/hsla color literal to ARGB (`vn_clipboard_try_parse_color`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_try_parse_color(
    val_ptr: *const u16,
    val_len: i32,
    out_argb: *mut u32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_argb, 0)?;
        write_val(out_ok, 0)?;
        let s = borrow_utf16_as_string(val_ptr, val_len)?;
        if let Some(argb) = try_parse_color(&s) {
            write_val(out_argb, argb)?;
            write_val(out_ok, 1)?;
        }
        Ok(())
    })
}

/// Extracts `#RRGGBB` / `#AARRGGBB` hex token (`vn_clipboard_try_extract_hex_color`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_try_extract_hex_color(
    text_ptr: *const u16,
    text_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_ok, 0)?;
        write_val(out_len, 0)?;
        let s = borrow_utf16_as_string(text_ptr, text_len)?;
        let Some(hex) = try_extract_hex_color(&s) else {
            return Ok(());
        };
        write_u16_out(&hex, out_buf, out_cap, out_len)?;
        write_val(out_ok, 1)
    })
}

/// Computes semantic group bitmask (`vn_clipboard_classify_groups`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_classify_groups(
    text_ptr: *const u16,
    text_len: i32,
    out_group_mask: *mut u32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_group_mask, 0)?;
        let s = borrow_utf16_as_string(text_ptr, text_len)?;
        write_val(out_group_mask, classify_groups(&s))
    })
}

/// Classifies email and code traits (`vn_clipboard_classify_text_traits`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_classify_text_traits(
    text_ptr: *const u16,
    text_len: i32,
    out_has_email: *mut u8,
    out_looks_like_code: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_has_email, 0)?;
        write_val(out_looks_like_code, 0)?;
        let s = borrow_utf16_as_string(text_ptr, text_len)?;
        write_val(out_has_email, u8::from(contains_email(&s)))?;
        write_val(out_looks_like_code, u8::from(looks_like_code(&s)))
    })
}

/// Checks whether a filename matches secret/key patterns (`vn_clipboard_is_secret_filename`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_is_secret_filename(
    path_ptr: *const u16,
    path_len: i32,
    out_is_secret: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_is_secret, 0)?;
        let s = borrow_utf16_as_string(path_ptr, path_len)?;
        write_val(out_is_secret, u8::from(is_sensitive_file_name(&s)))
    })
}

/// Runs NFC-normalized sensitive/JWT/secret scan on UTF-16 inputs (`vn_clipboard_sensitive_analyze`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_sensitive_analyze(
    text_ptr: *const u16,
    text_len: i32,
    app_ptr: *const u16,
    app_len: i32,
    exe_ptr: *const u16,
    exe_len: i32,
    out_reason: *mut i32,
    out_confidence: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_reason, 0)?;
        write_val(out_confidence, 0)?;
        let text = borrow_u16_slice(text_ptr, text_len)?;
        let app = borrow_u16_slice(app_ptr, app_len)?;
        let exe = borrow_u16_slice(exe_ptr, exe_len)?;
        let res = analyze_utf16(text, app, exe);
        write_val(out_reason, res.reason as i32)?;
        write_val(out_confidence, res.confidence as i32)
    })
}

/// Checks if raw IPv4/IPv6 bytes represent a globally routable public IP (`vn_clipboard_is_public_ip_bytes`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_is_public_ip_bytes(
    addr_ptr: *const u8,
    addr_len: i32,
    out_is_public: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_is_public, 0)?;
        if addr_ptr.is_null() || (addr_len != 4 && addr_len != 16) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `addr_ptr` was validated non-null with `addr_len` in `{4, 16}`.
        let bytes = unsafe { slice::from_raw_parts(addr_ptr, addr_len.cast_unsigned() as usize) };
        let public = is_public_ip_bytes(bytes).map_err(|e| VnStatus::from(&e))?;
        write_val(out_is_public, u8::from(public))
    })
}

/// Checks blocked Windows device paths (`vn_clipboard_drop_is_blocked_device_path`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_drop_is_blocked_device_path(
    path_ptr: *const u16,
    path_len: i32,
    out_blocked: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_blocked, 0)?;
        let s = borrow_utf16_as_string(path_ptr, path_len)?;
        write_val(out_blocked, u8::from(is_blocked_device_path(&s)))
    })
}

/// Extracts URL start offset from `DownloadURL` format (`vn_clipboard_drop_extract_download_url_image`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_drop_extract_download_url_image(
    download_ptr: *const u16,
    download_len: i32,
    out_found: *mut u8,
    out_start_index: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_found, 0)?;
        write_val(out_start_index, -1)?;
        let s = borrow_utf16_as_string(download_ptr, download_len)?;
        if let Some(url) = extract_download_url_image(&s) {
            let byte_off = url.as_ptr() as usize - s.as_ptr() as usize;
            write_val(out_found, 1)?;
            write_val(out_start_index, utf16_offset_to(&s, byte_off))?;
        }
        Ok(())
    })
}

/// Validates bounded `data:image/...;base64,...` URI (`vn_clipboard_drop_validate_data_uri_image`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_drop_validate_data_uri_image(
    uri_ptr: *const u16,
    uri_len: i32,
    max_image_bytes: i32,
    out_valid: *mut u8,
    out_comma_index: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_valid, 0)?;
        write_val(out_comma_index, -1)?;
        let s = borrow_utf16_as_string(uri_ptr, uri_len)?;
        if let Some(comma_byte) = validate_data_uri_image(&s, max_image_bytes) {
            write_val(out_valid, 1)?;
            write_val(out_comma_index, utf16_offset_to(&s, comma_byte))?;
        }
        Ok(())
    })
}

/// Strips HTML tags and decodes common entities (`vn_clipboard_drop_strip_html_fragment_tags`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_drop_strip_html_fragment_tags(
    html_ptr: *const u16,
    html_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let s = borrow_utf16_as_string(html_ptr, html_len)?;
        let stripped = strip_html_fragment_tags(&s);
        write_u16_out(&stripped, out_buf, out_cap, out_len)
    })
}

/// Extracts `<img src=...>` offset and length in UTF-16 code units (`vn_clipboard_drop_extract_html_img_src`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_drop_extract_html_img_src(
    html_ptr: *const u16,
    html_len: i32,
    out_offset: *mut i32,
    out_length: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_offset, 0)?;
        write_val(out_length, 0)?;
        write_val(out_found, 0)?;
        let s = borrow_utf16_as_string(html_ptr, html_len)?;
        if let Some((byte_off, byte_len)) = extract_html_img_src(&s) {
            let u16_off = utf16_offset_to(&s, byte_off);
            let u16_end = utf16_offset_to(&s, byte_off + byte_len);
            write_val(out_offset, u16_off)?;
            write_val(out_length, u16_end - u16_off)?;
            write_val(out_found, 1)?;
        }
        Ok(())
    })
}

/// Extracts `SourceURL:` offset and length in UTF-16 code units (`vn_clipboard_drop_extract_source_url`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_drop_extract_source_url(
    html_ptr: *const u16,
    html_len: i32,
    out_offset: *mut i32,
    out_length: *mut i32,
    out_found: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_offset, 0)?;
        write_val(out_length, 0)?;
        write_val(out_found, 0)?;
        let s = borrow_utf16_as_string(html_ptr, html_len)?;
        if let Some((byte_off, byte_len)) = extract_source_url(&s) {
            let u16_off = utf16_offset_to(&s, byte_off);
            let u16_end = utf16_offset_to(&s, byte_off + byte_len);
            write_val(out_offset, u16_off)?;
            write_val(out_length, u16_end - u16_off)?;
            write_val(out_found, 1)?;
        }
        Ok(())
    })
}

/// Checks whether a Win32 reparse tag is a cloud files placeholder (`vn_clipboard_is_cloud_placeholder`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_is_cloud_placeholder(tag: u32, out_is_cloud: *mut u8) -> i32 {
    ffi_guard(|| write_val(out_is_cloud, u8::from(is_cloud_placeholder_tag(tag))))
}

/// Validates a Win32 reparse point via `FindFirstFileW` (`vn_clipboard_validate_reparse_point`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_validate_reparse_point(
    path_ptr: *const u16,
    path_len: i32,
    file_attributes: u32,
    out_error_kind: *mut i32,
    out_win32_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_error_kind, 0)?;
        write_val(out_win32_error, 0)?;
        let path_u16 = borrow_u16_slice(path_ptr, path_len)?;
        let (kind, win32) = validate_reparse_point_u16(path_u16, file_attributes)?;
        write_val(out_error_kind, kind)?;
        write_val(out_win32_error, win32)
    })
}

/// Validates an open Win32 file handle against an expected path (`vn_clipboard_validate_file_handle`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_validate_file_handle(
    file_handle: isize,
    expected_full_path_ptr: *const u16,
    expected_full_path_len: i32,
    out_error_kind: *mut i32,
    out_win32_error: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_error_kind, 0)?;
        write_val(out_win32_error, 0)?;
        let expected_u16 = borrow_u16_slice(expected_full_path_ptr, expected_full_path_len)?;
        let (kind, win32) = validate_file_handle_u16(file_handle, expected_u16)?;
        write_val(out_error_kind, kind)?;
        write_val(out_win32_error, win32)
    })
}
