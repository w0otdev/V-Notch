//! Non-legacy C ABI 2.2 UTF-8 exports for currency parsing and rate validation.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use vnotch_core::translation::currency::{
    RateWindowInput, currency_for_language, decimal_places, has_conflicting_currency,
    is_supported_currency, normalize_amount, resolve_currency_token_owned,
    try_parse_selected_price, validate_rate_window,
};

use super::pods::{
    VnCurrencyRateValidateReq, VnSelectedPriceParseOut, VnUtf8PairReq, VnUtf8QuadReq,
    ensure_out_ptr, ensure_out_u8, read_req, read_utf8_opt, to_status, write_out, write_out_bool,
    write_owned_str_or_empty,
};
use crate::abi::{VnOwnedBytes, ffi_guard};

/// Checks whether `code_utf8` is a supported ISO currency (`vn_currency_supported_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_supported_v2(
    code_utf8: *const u8,
    code_len: u32,
    out_supported: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_supported)?;
        let code = read_utf8_opt(code_utf8, code_len, true)?;
        write_out_bool(out_supported, is_supported_currency(code))
    })
}

/// Returns decimal precision for an ISO currency (`vn_currency_decimal_places_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_decimal_places_v2(
    cur_utf8: *const u8,
    cur_len: u32,
    out_places: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_places)?;
        let cur = read_utf8_opt(cur_utf8, cur_len, true)?;
        write_out(out_places, decimal_places(cur))
    })
}

/// Returns default ISO currency for a language tag (`vn_currency_for_language_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_for_language_v2(
    lang_utf8: *const u8,
    lang_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let lang = read_utf8_opt(lang_utf8, lang_len, true)?;
        write_owned_str_or_empty(out_utf8, currency_for_language(lang).unwrap_or(""))
    })
}

/// Resolves currency token/symbol (`s0 = token`, `s1 = source`, `s2 = local_dollar`) (`vn_currency_resolve_token_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_resolve_token_v2(
    req: *const VnUtf8QuadReq,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let token = read_utf8_opt(r.s0_utf8, r.s0_len, true)?;
        let source = read_utf8_opt(r.s1_utf8, r.s1_len, true)?;
        let local_dollar = read_utf8_opt(r.s2_utf8, r.s2_len, true)?;
        let resolved =
            resolve_currency_token_owned(token, source, local_dollar).unwrap_or_default();
        write_owned_str_or_empty(out_utf8, &resolved)
    })
}

/// Normalizes amount string (`first = value`, `second = currency`) (`vn_currency_normalize_amount_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_normalize_amount_v2(
    req: *const VnUtf8PairReq,
    out_valid: *mut u8,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        ensure_out_ptr(out_utf8)?;
        let r = read_req(req)?;
        let value = read_utf8_opt(r.first_utf8, r.first_len, true)?;
        let currency = read_utf8_opt(r.second_utf8, r.second_len, true)?;
        let normalized = normalize_amount(value, currency);
        write_out_bool(out_valid, normalized.is_some())?;
        write_owned_str_or_empty(out_utf8, &normalized.unwrap_or_default())
    })
}

/// Checks conflicting currency symbols (`s0 = text`, `s1 = source`, `s2 = local_dollar`) (`vn_selected_price_has_conflicting_currency_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_selected_price_has_conflicting_currency_v2(
    req: *const VnUtf8QuadReq,
    out_conflicting: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_conflicting)?;
        let r = read_req(req)?;
        let text = read_utf8_opt(r.s0_utf8, r.s0_len, true)?;
        let source = read_utf8_opt(r.s1_utf8, r.s1_len, true)?;
        let local_dollar = read_utf8_opt(r.s2_utf8, r.s2_len, true)?;
        write_out_bool(
            out_conflicting,
            has_conflicting_currency(text, source, local_dollar),
        )
    })
}

/// Parses selected price (`s0=text, s1=source, s2=local_dollar, s3=override`) (`vn_selected_price_try_parse_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_selected_price_try_parse_v2(
    req: *const VnUtf8QuadReq,
    out_parsed: *mut VnSelectedPriceParseOut,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_parsed)?;
        write_out(out_parsed, empty_price_out())?;
        let r = read_req(req)?;
        let text = read_utf8_opt(r.s0_utf8, r.s0_len, true)?;
        let source = read_utf8_opt(r.s1_utf8, r.s1_len, true)?;
        let local_dollar = read_utf8_opt(r.s2_utf8, r.s2_len, true)?;
        let override_code = read_utf8_opt(r.s3_utf8, r.s3_len, true)?;
        let Some(parsed) = try_parse_selected_price(text, source, local_dollar, override_code)
        else {
            return Ok(());
        };
        let amount_utf8 = VnOwnedBytes::from_string(parsed.amount).map_err(to_status)?;
        let currency_utf8 = VnOwnedBytes::from_string(parsed.currency).map_err(to_status)?;
        write_out(
            out_parsed,
            VnSelectedPriceParseOut {
                amount_utf8,
                currency_utf8,
                assumed_currency: u8::from(parsed.assumed_currency),
                ok: 1,
                reserved: [0; 6],
            },
        )
    })
}

const fn empty_price_out() -> VnSelectedPriceParseOut {
    VnSelectedPriceParseOut {
        amount_utf8: VnOwnedBytes::empty(),
        currency_utf8: VnOwnedBytes::empty(),
        assumed_currency: 0,
        ok: 0,
        reserved: [0; 6],
    }
}

/// Validates cached exchange-rate window (`vn_currency_rate_validate_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_currency_rate_validate_v2(
    req: *const VnCurrencyRateValidateReq,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let r = read_req(req)?;
        let base = read_utf8_opt(r.base_utf8, r.base_len, true)?;
        let quote = read_utf8_opt(r.quote_utf8, r.quote_len, true)?;
        let source = read_utf8_opt(r.source_utf8, r.source_len, true)?;
        let target = read_utf8_opt(r.target_utf8, r.target_len, true)?;
        let valid = validate_rate_window(&RateWindowInput {
            rate_base: base,
            rate_quote: quote,
            source,
            target,
            rate_in_bounds: r.rate_in_bounds != 0,
            rate_date_day_number: r.rate_date_day_number,
            rate_checked_day_number: r.rate_checked_day_number,
            today_day_number: r.today_day_number,
        });
        write_out_bool(out_valid, valid)
    })
}
