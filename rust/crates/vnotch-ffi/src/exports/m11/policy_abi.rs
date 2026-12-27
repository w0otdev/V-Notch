//! Non-legacy C ABI 2.2 UTF-8 exports for hardware detection, options/cache policy, custom models, URIs, and app policy.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use vnotch_core::translation::{
    hardware_fits, is_allowed_model_download_uri, is_valid_custom_model_id, is_valid_sha256_hex,
    normalize_app_name, parse_apps_joined, recommended_model_id,
};

use super::pods::{
    VnHardwareRecommendReq, VnTranslationUriCheckReq, ensure_out_ptr, ensure_out_u8, read_req,
    read_utf8_opt, write_out, write_out_bool, write_owned_str_or_empty,
};
use crate::abi::{VnOwnedBytes, ffi_guard};
use crate::sys::m11::detect_system_ram_gib;

/// Detects total installed physical RAM in GiB (`vn_transhardware_detect_ram_gib_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_transhardware_detect_ram_gib_v2(out_ram_gib: *mut f64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ram_gib)?;
        write_out(out_ram_gib, detect_system_ram_gib())
    })
}

/// Checks whether installed RAM meets model requirement (`vn_transhardware_fits_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Validates a custom translation model ID (`vn_custom_translation_models_is_valid_id_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Validates allowlisted model download URI components (`vn_translation_model_store_is_allowed_uri_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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

/// Normalizes an application exe/process name (`vn_translation_app_normalize_name_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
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
