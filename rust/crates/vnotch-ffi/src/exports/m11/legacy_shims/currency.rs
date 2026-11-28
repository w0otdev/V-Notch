//! Frozen ABI 2.1 legacy UTF-16 shims for currency parsing and exchange-rate window validation.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use vnotch_core::translation::currency::{
    RateWindowInput, currency_for_language, decimal_places, has_conflicting_currency,
    is_supported_currency, normalize_amount, resolve_currency_token_owned,
    try_parse_selected_price, validate_rate_window,
};

use super::super::pods::{
    decode_u16_opt, ensure_out_ptr, ensure_out_u8, write_out, write_out_bool, write_str_as_u16_out,
    write_u16_out,
};
use crate::abi::ffi_guard;

/// Legacy ABI 2.1 `vn_currency_supported`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_supported(
    code_ptr: *const u16,
    code_len: i32,
    out_supported: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_supported)?;
        let code = decode_u16_opt(code_ptr, code_len)?;
        write_out_bool(out_supported, is_supported_currency(&code))
    })
}

/// Legacy ABI 2.1 `vn_currency_decimal_places`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_decimal_places(
    currency_ptr: *const u16,
    currency_len: i32,
    out_places: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_places)?;
        let cur = decode_u16_opt(currency_ptr, currency_len)?;
        write_out(out_places, decimal_places(&cur))
    })
}

/// Legacy ABI 2.1 `vn_currency_for_language`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_for_language(
    lang_ptr: *const u16,
    lang_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let lang = decode_u16_opt(lang_ptr, lang_len)?;
        let cur = currency_for_language(&lang).unwrap_or("");
        write_str_as_u16_out(out_buf, out_cap, out_len, cur)
    })
}

/// Legacy ABI 2.1 `vn_currency_resolve_token`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_resolve_token(
    token_ptr: *const u16,
    token_len: i32,
    source_ptr: *const u16,
    source_len: i32,
    local_dollar_ptr: *const u16,
    local_dollar_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let token = decode_u16_opt(token_ptr, token_len)?;
        let source = decode_u16_opt(source_ptr, source_len)?;
        let local_dollar = decode_u16_opt(local_dollar_ptr, local_dollar_len)?;
        let resolved =
            resolve_currency_token_owned(&token, &source, &local_dollar).unwrap_or_default();
        write_str_as_u16_out(out_buf, out_cap, out_len, &resolved)
    })
}

/// Legacy ABI 2.1 `vn_currency_normalize_amount`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_normalize_amount(
    value_ptr: *const u16,
    value_len: i32,
    currency_ptr: *const u16,
    currency_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let value = decode_u16_opt(value_ptr, value_len)?;
        let currency = decode_u16_opt(currency_ptr, currency_len)?;
        let normalized = normalize_amount(&value, &currency);
        let valid = normalized.is_some();
        write_out_bool(out_valid, valid)?;
        write_str_as_u16_out(out_buf, out_cap, out_len, &normalized.unwrap_or_default())
    })
}

/// Legacy ABI 2.1 `vn_selected_price_has_conflicting_currency`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selected_price_has_conflicting_currency(
    text_ptr: *const u16,
    text_len: i32,
    source_ptr: *const u16,
    source_len: i32,
    local_dollar_ptr: *const u16,
    local_dollar_len: i32,
    out_conflicting: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_conflicting)?;
        let text = decode_u16_opt(text_ptr, text_len)?;
        let source = decode_u16_opt(source_ptr, source_len)?;
        let local_dollar = decode_u16_opt(local_dollar_ptr, local_dollar_len)?;
        write_out_bool(
            out_conflicting,
            has_conflicting_currency(&text, &source, &local_dollar),
        )
    })
}

/// Legacy ABI 2.1 `vn_selected_price_try_parse`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_selected_price_try_parse(
    text_ptr: *const u16,
    text_len: i32,
    source_ptr: *const u16,
    source_len: i32,
    local_dollar_ptr: *const u16,
    local_dollar_len: i32,
    override_ptr: *const u16,
    override_len: i32,
    out_amount_buf: *mut u16,
    amount_cap: i32,
    out_amount_len: *mut i32,
    out_currency_buf: *mut u16,
    currency_cap: i32,
    out_currency_len: *mut i32,
    out_assumed_currency: *mut u8,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_assumed_currency)?;
        ensure_out_u8(out_ok)?;
        ensure_out_ptr(out_amount_len)?;
        ensure_out_ptr(out_currency_len)?;
        write_out_bool(out_assumed_currency, false)?;
        write_out_bool(out_ok, false)?;
        write_out(out_amount_len, 0)?;
        write_out(out_currency_len, 0)?;

        let text = decode_u16_opt(text_ptr, text_len)?;
        let source = decode_u16_opt(source_ptr, source_len)?;
        let local_dollar = decode_u16_opt(local_dollar_ptr, local_dollar_len)?;
        let override_code = decode_u16_opt(override_ptr, override_len)?;

        let Some(parsed) = try_parse_selected_price(&text, &source, &local_dollar, &override_code)
        else {
            return Ok(());
        };
        let amt_u16: Vec<u16> = parsed.amount.encode_utf16().collect();
        let cur_u16: Vec<u16> = parsed.currency.encode_utf16().collect();
        let res_amt = write_u16_out(out_amount_buf, amount_cap, out_amount_len, &amt_u16);
        let res_cur = write_u16_out(out_currency_buf, currency_cap, out_currency_len, &cur_u16);
        res_amt?;
        res_cur?;
        write_out_bool(out_assumed_currency, parsed.assumed_currency)?;
        write_out_bool(out_ok, true)
    })
}

/// Legacy ABI 2.1 `vn_currency_rate_validate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_rate_validate(
    base_ptr: *const u16,
    base_len: i32,
    quote_ptr: *const u16,
    quote_len: i32,
    src_ptr: *const u16,
    src_len: i32,
    tgt_ptr: *const u16,
    tgt_len: i32,
    rate_in_bounds: u8,
    rate_date_day_number: i32,
    rate_checked_day_number: i32,
    today_day_number: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let base = decode_u16_opt(base_ptr, base_len)?;
        let quote = decode_u16_opt(quote_ptr, quote_len)?;
        let source = decode_u16_opt(src_ptr, src_len)?;
        let target = decode_u16_opt(tgt_ptr, tgt_len)?;
        let valid = validate_rate_window(&RateWindowInput {
            rate_base: &base,
            rate_quote: &quote,
            source: &source,
            target: &target,
            rate_in_bounds: rate_in_bounds != 0,
            rate_date_day_number,
            rate_checked_day_number,
            today_day_number,
        });
        write_out_bool(out_valid, valid)
    })
}
