//! C ABI 2.2 coarse handle-based exports for `TranslationEngine`.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" export validates raw pointer nullness, length, and alignment inside ffi_guard"
)]

use vnotch_core::translation::PromptKind;

use super::pods::{
    VnCustomModelImportRequest, VnTranslationSubmitResult, ensure_out_ptr, ensure_out_u8, read_req,
    read_utf8_opt, to_status, write_out, write_out_bool, write_owned_json, write_owned_vec,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m11::engine::{TRANSLATION_ENGINES, TranslationEngine};

fn acquire_engine(handle: i64) -> Result<std::sync::Arc<TranslationEngine>, VnStatus> {
    TRANSLATION_ENGINES
        .acquire(handle)
        .ok_or(VnStatus::InvalidArg)
}

/// Creates a `TranslationEngine` actor and returns its generational handle (`vn_translation_engine_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_engine_create(
    _session: i64,
    cfg_json_utf8: *const u8,
    cfg_len: u32,
    out_engine: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_engine)?;
        let cfg = read_utf8_opt(cfg_json_utf8, cfg_len, true)?;
        let engine = TranslationEngine::create(cfg).map_err(to_status)?;
        let handle = TRANSLATION_ENGINES.insert(engine).map_err(to_status)?;
        write_out(out_engine, handle)
    })
}

/// Destroys a `TranslationEngine` handle (`vn_translation_engine_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_engine_destroy(engine: i64) -> i32 {
    ffi_guard(|| {
        if TRANSLATION_ENGINES.remove(engine) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Updates translation engine runtime configuration (`vn_translation_configure`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_configure(
    engine: i64,
    options_json_utf8: *const u8,
    options_len: u32,
) -> i32 {
    ffi_guard(|| {
        let handle = acquire_engine(engine)?;
        let json = read_utf8_opt(options_json_utf8, options_len, false)?;
        handle.configure(json).map_err(to_status)
    })
}

/// Enqueues asynchronous model preparation (`vn_translation_prepare`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_prepare(
    engine: i64,
    model_id_utf8: *const u8,
    model_id_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let handle = acquire_engine(engine)?;
        let model_id = read_utf8_opt(model_id_utf8, model_id_len, true)?;
        let job_id = handle.prepare(model_id).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Checks LRU cache synchronously and queues async inference on miss (`vn_translation_translate`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_translate(
    engine: i64,
    req_json_utf8: *const u8,
    req_len: u32,
    out_result: *mut VnTranslationSubmitResult,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_result)?;
        let handle = acquire_engine(engine)?;
        let req_json = read_utf8_opt(req_json_utf8, req_len, false)?;
        let outcome = handle.translate(req_json).map_err(to_status)?;
        let cached_json = match outcome.cached_json {
            Some(json) => VnOwnedBytes::from_string(json).map_err(to_status)?,
            None => VnOwnedBytes::empty(),
        };
        write_out(
            out_result,
            VnTranslationSubmitResult {
                job_id: outcome.job_id,
                cached_json,
            },
        )
    })
}

/// Enqueues summarization inference (`vn_translation_summarize`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_summarize(
    engine: i64,
    req_json_utf8: *const u8,
    req_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let handle = acquire_engine(engine)?;
        let req_json = read_utf8_opt(req_json_utf8, req_len, false)?;
        let job_id = handle.summarize(req_json).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Cancels an active job (`0` cancels all jobs) (`vn_translation_cancel`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_cancel(engine: i64, job_id: u64) -> i32 {
    ffi_guard(|| {
        let handle = acquire_engine(engine)?;
        handle.cancel(job_id);
        Ok(())
    })
}

/// Releases idle loaded ML weights (`vn_translation_release_idle`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_release_idle(engine: i64, out_released: *mut u8) -> i32 {
    ffi_guard(|| {
        ensure_out_u8(out_released)?;
        let handle = acquire_engine(engine)?;
        let released = handle.release_idle().map_err(to_status)?;
        write_out_bool(out_released, released)
    })
}

/// Enqueues Frankfurter-backed currency conversion (`vn_translation_convert_currency`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_convert_currency(
    engine: i64,
    req_json_utf8: *const u8,
    req_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let handle = acquire_engine(engine)?;
        let req_json = read_utf8_opt(req_json_utf8, req_len, false)?;
        let job_id = handle.convert_currency(req_json).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Enqueues catalog GGUF model download and verification (`vn_translation_model_download`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_model_download(
    engine: i64,
    model_id_utf8: *const u8,
    model_id_len: u32,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let handle = acquire_engine(engine)?;
        let model_id = read_utf8_opt(model_id_utf8, model_id_len, false)?;
        let job_id = handle.download_model(model_id).map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}

/// Imports and verifies a user-selected GGUF model (`vn_translation_model_import_custom`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_model_import_custom(
    engine: i64,
    req: *const VnCustomModelImportRequest,
    out_profile_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_profile_json)?;
        let handle = acquire_engine(engine)?;
        let pod = read_req(req)?;
        let path = read_utf8_opt(pod.path_utf8, pod.path_len, false)?;
        let kind = match pod.prompt_kind {
            0 => PromptKind::General,
            1 => PromptKind::TranslateGemma,
            2 => PromptKind::Hunyuan,
            _ => return Err(VnStatus::InvalidArg),
        };
        let profile = handle.import_custom_model(path, kind).map_err(to_status)?;
        write_owned_json(out_profile_json, &profile)
    })
}

/// Drains queued `TranslationEvent` items as a JSON array (`vn_translation_events_drain`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_events_drain(
    engine: i64,
    max_events: u32,
    out_json_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json_utf8)?;
        let handle = acquire_engine(engine)?;
        let cap = usize::try_from(max_events).unwrap_or(256);
        let bytes = handle.drain_events_json(cap).map_err(to_status)?;
        write_owned_vec(out_json_utf8, bytes)
    })
}

/// Checks LRU cache without launching inference or loading model weights (`vn_translation_cache_lookup`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_cache_lookup(
    engine: i64,
    req_json_utf8: *const u8,
    req_len: u32,
    out_cached_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_cached_json)?;
        let handle = acquire_engine(engine)?;
        let req_json = read_utf8_opt(req_json_utf8, req_len, false)?;
        let owned = match handle.cache_lookup(req_json).map_err(to_status)? {
            Some(json) => VnOwnedBytes::from_string(json).map_err(to_status)?,
            None => VnOwnedBytes::empty(),
        };
        write_out(out_cached_json, owned)
    })
}

/// Enqueues async verification/download of pinned Vulkan runtime DLLs (`vn_translation_ensure_vulkan_runtime_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_ensure_vulkan_runtime_v2(
    engine: i64,
    out_job_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_job_id)?;
        let handle = acquire_engine(engine)?;
        let job_id = handle.ensure_vulkan_runtime().map_err(to_status)?;
        write_out(out_job_id, job_id)
    })
}
