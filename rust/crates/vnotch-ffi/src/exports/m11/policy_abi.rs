//! Non-legacy C ABI 2.2 UTF-8 exports for hardware detection, options/cache policy, custom models, URIs, and app policy.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use std::slice;

use vnotch_core::translation::{
    CacheEligibilityInput, TranslationOptions, can_reuse_cached_results, hardware_fits,
    is_allowed_model_download_uri, is_allowed_runtime_download_uri, is_cache_entry_expired,
    is_split_gguf_file_name, is_valid_custom_model_id, is_valid_sha256_hex, normalize_app_name,
    parse_apps_joined, recommended_model_id, should_cache_result, validate_gguf_header,
};

use super::pods::{
    VnHardwareRecommendReq, VnTranslationOptionsV2, VnTranslationUriCheckReq, ensure_out_ptr,
    ensure_out_u8, read_req, read_utf8_opt, write_out, write_out_bool, write_owned_str_or_empty,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m11::detect_system_ram_gib;

pub(crate) const fn options_to_core_v2(v: VnTranslationOptionsV2) -> TranslationOptions {
    TranslationOptions {
        model_idle_minutes: v.model_idle_minutes,
        cache_minutes: v.cache_minutes,
        cache_entries: v.cache_entries,
        gpu_layers: v.gpu_layers,
        threads: v.threads,
        batch_threads: v.batch_threads,
        context_size: v.context_size,
        batch_size: v.batch_size,
        output_tokens: v.output_tokens,
        temperature_percent: v.temperature_percent,
        top_p_percent: v.top_p_percent,
        top_k: v.top_k,
        timeout_seconds: v.timeout_seconds,
        enable_humanizer: v.enable_humanizer != 0,
    }
}

/// Detects total installed physical RAM in GiB (`vn_transhardware_detect_ram_gib_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_transhardware_detect_ram_gib_v2(out_ram_gib: *mut f64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ram_gib)?;
        write_out(out_ram_gib, detect_system_ram_gib())
    })
}

/// Checks whether installed RAM meets model requirement (`vn_transhardware_fits_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_transhardware_fits_v2(
    ram_gib: f64,
    min_ram_gib: i32,
    out_fits: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_fits)?;
        write_out_bool(out_fits, hardware_fits(ram_gib, min_ram_gib))
    })
}

/// Returns recommended built-in translation model ID (`vn_transhardware_recommended_id_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_transhardware_recommended_id_v2(
    req: *const VnHardwareRecommendReq,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let r = read_req(req)?;
        let id = recommended_model_id(r.ram_gib, r.vram_gib, r.logical_processors).unwrap_or("");
        write_owned_str_or_empty(out_utf8, id)
    })
}

/// Checks whether cached translation outputs remain valid across options changes (`vn_transoptions_can_reuse_cached_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_transoptions_can_reuse_cached_v2(
    current: *const VnTranslationOptionsV2,
    previous: *const VnTranslationOptionsV2,
    out_can_reuse: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_can_reuse)?;
        let cur = options_to_core_v2(read_req(current)?);
        let prev = options_to_core_v2(read_req(previous)?);
        write_out_bool(out_can_reuse, can_reuse_cached_results(&cur, &prev))
    })
}

/// Checks whether a translation result qualifies for cache insertion (`vn_local_translation_should_cache_result_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_translation_should_cache_result_v2(
    literals_preserved: u8,
    weekdays_preserved: u8,
    cache_entries: i32,
    out_should_cache: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_should_cache)?;
        let res = should_cache_result(CacheEligibilityInput {
            literals_preserved: literals_preserved != 0,
            weekdays_preserved: weekdays_preserved != 0,
            cache_entries,
        });
        write_out_bool(out_should_cache, res)
    })
}

/// Checks whether a cache entry expiration timestamp has passed (`vn_local_translation_is_cache_entry_expired_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_translation_is_cache_entry_expired_v2(
    expires_utc_ticks: i64,
    now_utc_ticks: i64,
    out_expired: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_expired)?;
        write_out_bool(
            out_expired,
            is_cache_entry_expired(expires_utc_ticks, now_utc_ticks),
        )
    })
}

/// Validates a custom translation model ID (`vn_custom_translation_models_is_valid_id_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_is_valid_id_v2(
    id_utf8: *const u8,
    id_len: u32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let val = read_utf8_opt(id_utf8, id_len, true)?;
        write_out_bool(out_valid, is_valid_custom_model_id(val))
    })
}

/// Validates a 64-char SHA-256 hex string (`vn_custom_translation_models_is_valid_sha256_hex_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_is_valid_sha256_hex_v2(
    hash_utf8: *const u8,
    hash_len: u32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let val = read_utf8_opt(hash_utf8, hash_len, true)?;
        write_out_bool(out_valid, is_valid_sha256_hex(val))
    })
}

/// Detects split GGUF file naming (`vn_custom_translation_models_is_split_gguf_file_name_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_is_split_gguf_file_name_v2(
    file_name_utf8: *const u8,
    file_name_len: u32,
    out_is_split: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_is_split)?;
        let val = read_utf8_opt(file_name_utf8, file_name_len, true)?;
        write_out_bool(out_is_split, is_split_gguf_file_name(val))
    })
}

/// Validates a GGUF file magic/version header (`vn_custom_translation_models_validate_gguf_header_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_validate_gguf_header_v2(
    header: *const u8,
    header_len: u32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        if header_len == 0 {
            return write_out_bool(out_valid, false);
        }
        if header.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let len = usize::try_from(header_len).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: Checked non-null and bounded `len`.
        let bytes = unsafe { slice::from_raw_parts(header, len) };
        write_out_bool(out_valid, validate_gguf_header(bytes))
    })
}

/// Validates allowlisted model download URI components (`vn_translation_model_store_is_allowed_uri_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_model_store_is_allowed_uri_v2(
    req: *const VnTranslationUriCheckReq,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_allowed)?;
        let r = read_req(req)?;
        let scheme = read_utf8_opt(r.scheme_utf8, r.scheme_len, true)?;
        let host = read_utf8_opt(r.host_utf8, r.host_len, true)?;
        write_out_bool(
            out_allowed,
            is_allowed_model_download_uri(scheme, r.user_info_len, r.is_default_port != 0, host),
        )
    })
}

/// Validates allowlisted runtime download URI components (`vn_translation_runtime_is_allowed_uri_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_runtime_is_allowed_uri_v2(
    req: *const VnTranslationUriCheckReq,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_allowed)?;
        let r = read_req(req)?;
        let scheme = read_utf8_opt(r.scheme_utf8, r.scheme_len, true)?;
        let host = read_utf8_opt(r.host_utf8, r.host_len, true)?;
        write_out_bool(
            out_allowed,
            is_allowed_runtime_download_uri(scheme, r.user_info_len, r.is_default_port != 0, host),
        )
    })
}

/// Normalizes an application exe/process name (`vn_translation_app_normalize_name_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_app_normalize_name_v2(
    name_utf8: *const u8,
    name_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let name = read_utf8_opt(name_utf8, name_len, true)?;
        write_owned_str_or_empty(out_utf8, normalize_app_name(name))
    })
}

/// Parses and deduplicates joined app identifiers (`vn_translation_app_parse_joined_v2`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_app_parse_joined_v2(
    apps_utf8: *const u8,
    apps_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        let apps = read_utf8_opt(apps_utf8, apps_len, true)?;
        write_owned_str_or_empty(out_utf8, &parse_apps_joined(apps))
    })
}
