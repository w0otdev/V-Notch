//! Non-legacy C ABI 2.2 UTF-8 exports for currency parsing and rate validation.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use vnotch_core::translation::currency::{
    RateWindowInput, currency_for_language, decimal_places, has_conflicting_currency,
    is_supported_currency, try_parse_selected_price, validate_rate_window,
};

use super::pods::{
    VnCurrencyRateValidateReq, VnSelectedPriceParseOut, VnUtf8QuadReq, ensure_out_ptr,
    ensure_out_u8, read_req, read_utf8_opt, to_status, write_out, write_out_bool,
    write_owned_str_or_empty,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};

/// Checks whether `code_utf8` is a supported ISO currency (`vn_currency_supported_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Checks conflicting currency symbols (`s0 = text`, `s1 = source`, `s2 = local_dollar`) (`vn_selected_price_has_conflicting_currency_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

fn write_parsed_price_out(
    out_parsed: *mut VnSelectedPriceParseOut,
    amount: String,
    currency: String,
    assumed_currency: bool,
) -> Result<(), VnStatus> {
    let amount_utf8 = VnOwnedBytes::from_string(amount).map_err(to_status)?;
    let currency_utf8 = match VnOwnedBytes::from_string(currency) {
        Ok(owned) => owned,
        Err(err) => {
            // SAFETY: `amount_utf8` was allocated above and has not been transferred.
            unsafe {
                let _ = crate::abi::free_owned_bytes(amount_utf8.ptr, amount_utf8.len);
            }
            return Err(to_status(err));
        }
    };
    if let Err(err) = write_out(
        out_parsed,
        VnSelectedPriceParseOut {
            amount_utf8,
            currency_utf8,
            assumed_currency: u8::from(assumed_currency),
            ok: 1,
            reserved: [0; 6],
        },
    ) {
        // SAFETY: Neither allocation has been transferred when `write_out` fails.
        unsafe {
            let _ = crate::abi::free_owned_bytes(amount_utf8.ptr, amount_utf8.len);
            let _ = crate::abi::free_owned_bytes(currency_utf8.ptr, currency_utf8.len);
        }
        return Err(err);
    }
    Ok(())
}

/// Parses selected price (`s0=text, s1=source, s2=local_dollar, s3=override`) (`vn_selected_price_try_parse_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
        write_parsed_price_out(
            out_parsed,
            parsed.amount,
            parsed.currency,
            parsed.assumed_currency,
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
