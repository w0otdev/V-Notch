//! Frozen ABI 2.1 legacy UTF-16 shims for Qwen/Lite engines, hardware, cache, models, and app policy.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use std::slice;

use vnotch_core::translation::{
    CacheEligibilityInput, ContextShape, JsonBoundaryState, OutputBudgetInput, TranslationOptions,
    can_reuse_cached_results, compute_output_budget, compute_trim_stop_sequence_end, hardware_fits,
    is_allowed_model_download_uri, is_allowed_runtime_download_uri, is_cache_entry_expired,
    is_split_gguf_file_name, is_valid_custom_model_id, is_valid_sha256_hex, normalize_app_name,
    parse_apps_joined, qwen_try_read_output, recommended_model_id, requires_new_context,
    should_cache_result, validate_gguf_header,
};

use super::super::pods::{
    VnJsonBoundaryStateLegacy, VnTranslationOptionsLegacy, VnTranslationOptionsV2, decode_u16_opt,
    ensure_out_ptr, ensure_out_u8, read_u16_opt, read_unaligned_req, utf8_byte_to_u16_offset,
    write_out, write_out_bool, write_str_as_u16_out, write_unaligned_out,
};
use super::super::policy_abi::options_to_core_v2;
use crate::abi::{VnStatus, ffi_guard};
use crate::ml::ct2_lite::{
    LiteCancelCallback, raw_close, raw_open, raw_release_idle, raw_set_natural, raw_translate,
};
use crate::sys::m11::detect_system_ram_gib;

fn status_from_raw(code: i32) -> Result<(), VnStatus> {
    match code {
        0 => Ok(()),
        -1 => Err(VnStatus::InvalidArg),
        -2 => Err(VnStatus::BufferTooSmall),
        -20 => Err(VnStatus::TranslationCancelled),
        -21 => Err(VnStatus::TranslationLanguage),
        -22 => Err(VnStatus::TranslationRuntime),
        -23 => Err(VnStatus::TranslationModel),
        -24 => Err(VnStatus::TranslationLength),
        _ => Err(VnStatus::Fail),
    }
}

fn to_core_options(legacy: VnTranslationOptionsLegacy) -> TranslationOptions {
    options_to_core_v2(VnTranslationOptionsV2 {
        model_idle_minutes: legacy.model_idle_minutes,
        cache_minutes: legacy.cache_minutes,
        cache_entries: legacy.cache_entries,
        gpu_layers: legacy.gpu_layers,
        threads: legacy.threads,
        batch_threads: legacy.batch_threads,
        context_size: legacy.context_size,
        batch_size: legacy.batch_size,
        output_tokens: legacy.output_tokens,
        temperature_percent: legacy.temperature_percent,
        top_p_percent: legacy.top_p_percent,
        top_k: legacy.top_k,
        timeout_seconds: legacy.timeout_seconds,
        enable_humanizer: legacy.enable_humanizer,
        reserved: [0; 3],
    })
}

/// Legacy ABI 2.1 `vn_qwen_translation_try_read_output`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_qwen_translation_try_read_output(
    json_ptr: *const u16,
    json_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_ok)?;
        ensure_out_ptr(out_len)?;
        write_out_bool(out_ok, false)?;
        write_out(out_len, 0)?;
        let json = decode_u16_opt(json_ptr, json_len)?;
        let Some(output) = qwen_try_read_output(&json) else {
            return Ok(());
        };
        write_out_bool(out_ok, true)?;
        write_str_as_u16_out(out_buf, out_cap, out_len, &output)
    })
}

/// Legacy ABI 2.1 `vn_json_boundary_append`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_json_boundary_append(
    state_ptr: *mut VnJsonBoundaryStateLegacy,
    chunk_ptr: *const u16,
    chunk_len: i32,
    out_completed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_completed)?;
        let legacy = read_unaligned_req(state_ptr)?;
        let chunk = decode_u16_opt(chunk_ptr, chunk_len)?;
        let mut state = JsonBoundaryState {
            quoted: legacy.quoted != 0,
            escaped: legacy.escaped != 0,
            started: legacy.started != 0,
            depth: legacy.depth,
        };
        let completed = state.append(&chunk);
        write_unaligned_out(
            state_ptr,
            VnJsonBoundaryStateLegacy {
                quoted: u8::from(state.quoted),
                escaped: u8::from(state.escaped),
                started: u8::from(state.started),
                depth: state.depth,
            },
        )?;
        write_out_bool(out_completed, completed)
    })
}

/// Legacy ABI 2.1 `vn_qwen_engine_requires_new_context`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_qwen_engine_requires_new_context(
    before_threads: i32,
    after_threads: i32,
    before_batch_threads: i32,
    after_batch_threads: i32,
    before_context_size: i32,
    after_context_size: i32,
    before_batch_size: i32,
    after_batch_size: i32,
    out_requires_new: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_requires_new)?;
        let requires = requires_new_context(
            ContextShape {
                threads: before_threads,
                batch_threads: before_batch_threads,
                context_size: before_context_size,
                batch_size: before_batch_size,
            },
            ContextShape {
                threads: after_threads,
                batch_threads: after_batch_threads,
                context_size: after_context_size,
                batch_size: after_batch_size,
            },
        );
        write_out_bool(out_requires_new, requires)
    })
}

/// Legacy ABI 2.1 `vn_qwen_engine_compute_output_budget`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_qwen_engine_compute_output_budget(
    context_size: i32,
    used_tokens: i32,
    reserve_tokens: i32,
    input_tokens: i32,
    max_output_tokens: i32,
    out_budget: *mut i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_budget)?;
        ensure_out_u8(out_ok)?;
        let budget = compute_output_budget(OutputBudgetInput {
            context_size,
            used_tokens,
            reserve_tokens,
            input_tokens,
            max_output_tokens,
        });
        write_out_bool(out_ok, budget.is_some())?;
        write_out(out_budget, budget.unwrap_or(0))
    })
}

/// Legacy ABI 2.1 `vn_qwen_engine_compute_trim_stop_sequence_end`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_qwen_engine_compute_trim_stop_sequence_end(
    output: *const u16,
    output_len: i32,
    out_end: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_end)?;
        let text = decode_u16_opt(output, output_len)?;
        let byte_end = compute_trim_stop_sequence_end(&text);
        write_out(out_end, utf8_byte_to_u16_offset(&text, byte_end))
    })
}

/// Legacy ABI 2.1 `vn_translation_lite_open`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lite_open(
    root: *const u16,
    length: i32,
    threads: i32,
    handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(handle)?;
        write_out(handle, 0)?;
        let _ = read_u16_opt(root, length)?;
        // SAFETY: Forwards validated pointers to optional sibling `VNotch.Translation.dll`.
        status_from_raw(unsafe { raw_open(root, length, threads, handle) })
    })
}

/// Legacy ABI 2.1 `vn_translation_lite_translate`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lite_translate(
    handle: i64,
    text: *const u16,
    length: i32,
    target: *const u16,
    target_length: i32,
    cancel: Option<LiteCancelCallback>,
    state: isize,
    output: *mut u16,
    capacity: i32,
    written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(written)?;
        write_out(written, 0)?;
        let _ = read_u16_opt(text, length)?;
        let _ = read_u16_opt(target, target_length)?;
        // SAFETY: Forwards validated buffers to optional sibling `VNotch.Translation.dll`.
        status_from_raw(unsafe {
            raw_translate(
                handle,
                text,
                length,
                target,
                target_length,
                cancel,
                state,
                output,
                capacity,
                written,
            )
        })
    })
}

/// Legacy ABI 2.1 `vn_translation_lite_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lite_close(handle: i64) -> i32 {
    ffi_guard(|| status_from_raw(raw_close(handle)))
}

/// Legacy ABI 2.1 `vn_translation_lite_set_natural`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lite_set_natural(handle: i64, enabled: u8) -> i32 {
    ffi_guard(|| status_from_raw(raw_set_natural(handle, enabled)))
}

/// Legacy ABI 2.1 `vn_translation_lite_release_idle`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_lite_release_idle(
    handle: i64,
    idle_minutes: i32,
    released: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(released)?;
        write_out_bool(released, false)?;
        if idle_minutes < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let idle_ms = i64::from(idle_minutes) * 60_000;
        // SAFETY: `released` was verified non-null above.
        status_from_raw(unsafe { raw_release_idle(handle, idle_ms, released) })
    })
}

/// Legacy ABI 2.1 `vn_transhardware_detect_ram_gib`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transhardware_detect_ram_gib(out_ram_gib: *mut f64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_ram_gib)?;
        write_out(out_ram_gib, detect_system_ram_gib())
    })
}

/// Legacy ABI 2.1 `vn_transhardware_fits`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transhardware_fits(
    ram_gib: f64,
    min_ram_gib: i32,
    out_fits: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_fits)?;
        write_out_bool(out_fits, hardware_fits(ram_gib, min_ram_gib))
    })
}

/// Legacy ABI 2.1 `vn_transhardware_recommended_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transhardware_recommended_id(
    ram_gib: f64,
    vram_gib: f64,
    logical_processors: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let id = recommended_model_id(ram_gib, vram_gib, logical_processors).unwrap_or("");
        write_str_as_u16_out(out_buf, out_cap, out_len, id)
    })
}

/// Legacy ABI 2.1 `vn_transoptions_can_reuse_cached`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_transoptions_can_reuse_cached(
    current: *const VnTranslationOptionsLegacy,
    previous: *const VnTranslationOptionsLegacy,
    out_can_reuse: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_can_reuse)?;
        let cur = to_core_options(read_unaligned_req(current)?);
        let prev = to_core_options(read_unaligned_req(previous)?);
        write_out_bool(out_can_reuse, can_reuse_cached_results(&cur, &prev))
    })
}

/// Legacy ABI 2.1 `vn_local_translation_should_cache_result`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_translation_should_cache_result(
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

/// Legacy ABI 2.1 `vn_local_translation_is_cache_entry_expired`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_translation_is_cache_entry_expired(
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

/// Legacy ABI 2.1 `vn_custom_translation_models_is_valid_id`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_is_valid_id(
    id: *const u16,
    id_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let val = decode_u16_opt(id, id_len)?;
        write_out_bool(out_valid, is_valid_custom_model_id(&val))
    })
}

/// Legacy ABI 2.1 `vn_custom_translation_models_is_valid_sha256_hex`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_is_valid_sha256_hex(
    hash: *const u16,
    hash_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        let val = decode_u16_opt(hash, hash_len)?;
        write_out_bool(out_valid, is_valid_sha256_hex(&val))
    })
}

/// Legacy ABI 2.1 `vn_custom_translation_models_is_split_gguf_file_name`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_is_split_gguf_file_name(
    file_name: *const u16,
    file_name_len: i32,
    out_is_split: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_is_split)?;
        let val = decode_u16_opt(file_name, file_name_len)?;
        write_out_bool(out_is_split, is_split_gguf_file_name(&val))
    })
}

/// Legacy ABI 2.1 `vn_custom_translation_models_validate_gguf_header`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_custom_translation_models_validate_gguf_header(
    header: *const u8,
    header_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_valid)?;
        if header_len < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if header_len == 0 {
            return write_out_bool(out_valid, false);
        }
        if header.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let len = usize::try_from(header_len).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: Checked non-null and non-negative `len`.
        let bytes = unsafe { slice::from_raw_parts(header, len) };
        write_out_bool(out_valid, validate_gguf_header(bytes))
    })
}

/// Legacy ABI 2.1 `vn_translation_model_store_is_allowed_uri`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_model_store_is_allowed_uri(
    scheme_ptr: *const u16,
    scheme_len: i32,
    user_info_len: i32,
    is_default_port: u8,
    host_ptr: *const u16,
    host_len: i32,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_allowed)?;
        let scheme = decode_u16_opt(scheme_ptr, scheme_len)?;
        let host = decode_u16_opt(host_ptr, host_len)?;
        let ok = is_allowed_model_download_uri(&scheme, user_info_len, is_default_port != 0, &host);
        write_out_bool(out_allowed, ok)
    })
}

/// Legacy ABI 2.1 `vn_translation_runtime_is_allowed_uri`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_runtime_is_allowed_uri(
    scheme_ptr: *const u16,
    scheme_len: i32,
    user_info_len: i32,
    is_default_port: u8,
    host_ptr: *const u16,
    host_len: i32,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_allowed)?;
        let scheme = decode_u16_opt(scheme_ptr, scheme_len)?;
        let host = decode_u16_opt(host_ptr, host_len)?;
        let ok =
            is_allowed_runtime_download_uri(&scheme, user_info_len, is_default_port != 0, &host);
        write_out_bool(out_allowed, ok)
    })
}

/// Legacy ABI 2.1 `vn_translation_app_normalize_name`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_app_normalize_name(
    name_ptr: *const u16,
    name_len: i32,
    out_trimmed_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_trimmed_len)?;
        let name = decode_u16_opt(name_ptr, name_len)?;
        let normalized = normalize_app_name(&name);
        let u16_len = i32::try_from(normalized.encode_utf16().count()).unwrap_or(i32::MAX);
        write_out(out_trimmed_len, u16_len)
    })
}

/// Legacy ABI 2.1 `vn_translation_app_parse_joined`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_translation_app_parse_joined(
    apps_ptr: *const u16,
    apps_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let apps = decode_u16_opt(apps_ptr, apps_len)?;
        let joined = parse_apps_joined(&apps);
        write_str_as_u16_out(out_buf, out_cap, out_len, &joined)
    })
}
