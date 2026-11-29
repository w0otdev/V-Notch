//! Frozen ABI 2.1 UTF-16 compatibility shims for Spotlight AI (`vn_spotlight_ai_*`).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use vnotch_core::spotlight::{
    AiProvider, extract_json_delta_fast, extract_response_text, parse_sse_data_line,
    resolve_provider_error, resolve_stream_error, validate_api_key,
};

use crate::abi::{VnStatus, ffi_guard};

use super::super::pods::{
    ensure_out_ptr, read_u16_lossy_string, write_out, write_out_bool, write_u16_out,
};

/// Validates an API key UTF-16 string (`vn_spotlight_ai_validate_api_key`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_ai_validate_api_key(
    key_ptr: *const u16,
    key_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let key = read_u16_lossy_string(key_ptr, key_len)?;
        write_out_bool(out_valid, validate_api_key(&key))
    })
}

/// Resolves an HTTP status code into localized error key and diagnostic (`vn_spotlight_ai_resolve_provider_error`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_ai_resolve_provider_error(
    code: i32,
    streaming: u8,
    out_key_buf: *mut u16,
    key_cap: i32,
    out_key_len: *mut i32,
    out_diag_buf: *mut u16,
    diag_cap: i32,
    out_diag_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let (key, diag) = resolve_provider_error(code, streaming != 0);
        write_u16_out(key, out_key_buf, key_cap, out_key_len)?;
        write_u16_out(&diag, out_diag_buf, diag_cap, out_diag_len)
    })
}

/// Resolves a streaming error label/code into localized error key and diagnostic (`vn_spotlight_ai_resolve_stream_error`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_ai_resolve_stream_error(
    label_ptr: *const u16,
    label_len: i32,
    code: i32,
    out_key_buf: *mut u16,
    key_cap: i32,
    out_key_len: *mut i32,
    out_diag_buf: *mut u16,
    diag_cap: i32,
    out_diag_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let label = read_u16_lossy_string(label_ptr, label_len)?;
        let (key, diag) = resolve_stream_error(&label, code);
        write_u16_out(key, out_key_buf, key_cap, out_key_len)?;
        write_u16_out(&diag, out_diag_buf, diag_cap, out_diag_len)
    })
}

/// Parses an SSE `data:` line returning UTF-16 code-unit payload offset and length (`vn_spotlight_ai_parse_sse_data_line`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_ai_parse_sse_data_line(
    line_ptr: *const u16,
    line_len: i32,
    out_payload_offset: *mut i32,
    out_payload_len: *mut i32,
    out_is_data: *mut u8,
    out_is_done: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let line = read_u16_lossy_string(line_ptr, line_len)?;
        let parsed = parse_sse_data_line(&line);
        let (off_u16, len_u16) = if parsed.is_data {
            let prefix = line[..parsed.payload_offset].encode_utf16().count();
            let pay = line[parsed.payload_offset..parsed.payload_offset + parsed.payload_len]
                .encode_utf16()
                .count();
            (
                i32::try_from(prefix).map_err(|_| VnStatus::LimitExceeded)?,
                i32::try_from(pay).map_err(|_| VnStatus::LimitExceeded)?,
            )
        } else {
            (0, 0)
        };
        write_out(out_payload_offset, off_u16)?;
        write_out(out_payload_len, len_u16)?;
        write_out_bool(out_is_data, parsed.is_data)?;
        write_out_bool(out_is_done, parsed.is_done)
    })
}

/// Fast-path JSON SSE delta extractor (`vn_spotlight_ai_extract_json_delta`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_ai_extract_json_delta(
    payload_ptr: *const u16,
    payload_len: i32,
    provider_ptr: *const u16,
    provider_len: i32,
    out_delta_buf: *mut u16,
    delta_cap: i32,
    out_delta_len: *mut i32,
    out_status: *mut u8,
    out_completed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_delta_len)?;
        ensure_out_ptr(out_status)?;
        ensure_out_ptr(out_completed)?;
        let cap = usize::try_from(delta_cap).map_err(|_| VnStatus::InvalidArg)?;
        if cap > 0 && (out_delta_buf.is_null() || !out_delta_buf.is_aligned()) {
            return Err(VnStatus::InvalidArg);
        }
        let payload = read_u16_lossy_string(payload_ptr, payload_len)?;
        let provider = read_u16_lossy_string(provider_ptr, provider_len)?;
        let outcome = extract_json_delta_fast(&payload, &provider);
        let delta_u16_len = outcome.delta.encode_utf16().count();
        if delta_u16_len > cap {
            write_out(out_status, 0)?;
            write_out_bool(out_completed, false)?;
            return write_out(out_delta_len, 0);
        }
        write_out(out_status, outcome.status)?;
        write_out_bool(out_completed, outcome.completed)?;
        write_u16_out(&outcome.delta, out_delta_buf, delta_cap, out_delta_len)
    })
}

/// Non-streaming AI response text extractor (`vn_spotlight_ai_extract_response_text`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_ai_extract_response_text(
    json_ptr: *const u16,
    json_len: i32,
    provider_kind: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let json = read_u16_lossy_string(json_ptr, json_len)?;
        let provider = AiProvider::from_kind_i32(provider_kind);
        if let Some(text) = extract_response_text(&json, provider) {
            write_out_bool(out_ok, true)?;
            write_u16_out(&text, out_buf, out_cap, out_len)
        } else {
            write_out_bool(out_ok, false)?;
            write_out(out_len, 0)
        }
    })
}
