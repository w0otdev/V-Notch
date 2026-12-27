//! C ABI 2.2 coarse exports for Spotlight AI client (`OpenAI`, Gemini, Claude, `DeepSeek`).

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use vnotch_core::spotlight::{SpotlightAiMessage, format_model_name, prune_chat_request_context};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::ImmortalRegistry;
use crate::sys::m09::ai_client::SpotlightAiClient;
use crate::sys::m09::events::resolve_spotlight_event_queue;

use super::pods::{
    VnSpotlightModelFormatReq, ensure_out_ptr, read_req, read_utf8_slice, to_status, write_out,
};

static SPOTLIGHT_AI_CLIENTS: ImmortalRegistry<SpotlightAiClient> = ImmortalRegistry::new();

/// Creates a persistent [`SpotlightAiClient`] bound to `session`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        let queue = resolve_spotlight_event_queue(session);
        let client = SpotlightAiClient::new(queue).map_err(to_status)?;
        let handle = SPOTLIGHT_AI_CLIENTS.insert(client).map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Destroys a [`SpotlightAiClient`] handle.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if SPOTLIGHT_AI_CLIENTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Starts an asynchronous SSE streaming AI request and writes its `request_id`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_start_stream(
    handle: i64,
    req_json_utf8: *const u8,
    req_len: u32,
    out_request_id: *mut u64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_request_id)?;
        let client = SPOTLIGHT_AI_CLIENTS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let json = read_utf8_slice(req_json_utf8, req_len, false)?;
        let req_id = client.start_stream(json).map_err(to_status)?;
        write_out(out_request_id, req_id)
    })
}

/// Cancels an active SSE streaming request by `request_id`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_cancel_stream(handle: i64, request_id: u64) -> i32 {
    ffi_guard(|| {
        let client = SPOTLIGHT_AI_CLIENTS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        if client.cancel_stream(request_id) {
            Ok(())
        } else {
            Err(VnStatus::Cancelled)
        }
    })
}

/// Executes a blocking non-streaming AI request and returns UTF-8 JSON `{ text, usage }`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_send_once(
    handle: i64,
    req_json_utf8: *const u8,
    req_len: u32,
    out_resp_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_resp_json)?;
        let client = SPOTLIGHT_AI_CLIENTS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let json = read_utf8_slice(req_json_utf8, req_len, false)?;
        let resp = client.send_once(json).map_err(to_status)?;
        let owned = VnOwnedBytes::from_string(resp).map_err(to_status)?;
        write_out(out_resp_json, owned)
    })
}

/// Queries the `DeepSeek` account balance using `api_key_utf8`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_get_balance(
    handle: i64,
    api_key_utf8: *const u8,
    key_len: u32,
    out_balance_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_balance_utf8)?;
        let client = SPOTLIGHT_AI_CLIENTS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let key = read_utf8_slice(api_key_utf8, key_len, false)?;
        let balance = client.get_balance(key).map_err(to_status)?;
        let owned = VnOwnedBytes::from_string(balance).map_err(to_status)?;
        write_out(out_balance_utf8, owned)
    })
}

/// Prunes a JSON array of [`SpotlightAiMessage`]s to the `21`-message / `64,000`-char request window.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_prune_context(
    messages_json_utf8: *const u8,
    json_len: u32,
    out_pruned_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_pruned_json)?;
        let json = read_utf8_slice(messages_json_utf8, json_len, false)?;
        let messages: Vec<SpotlightAiMessage> =
            serde_json::from_str(json).map_err(|_| VnStatus::InvalidArg)?;
        let pruned = prune_chat_request_context(&messages);
        let out_str = serde_json::to_string(&pruned).map_err(|_| VnStatus::Fail)?;
        let owned = VnOwnedBytes::from_string(out_str).map_err(to_status)?;
        write_out(out_pruned_json, owned)
    })
}

/// Formats an AI model display name (`SpotlightAiModelName.Format`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_spotlight_ai_format_model_name(
    req: *const VnSpotlightModelFormatReq,
    out_name_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_name_utf8)?;
        let cmd = read_req(req)?;
        let model = read_utf8_slice(cmd.model_utf8, cmd.model_len, true)?;
        let provider = read_utf8_slice(cmd.provider_utf8, cmd.provider_len, true)?;
        let formatted = format_model_name(model, provider);
        let owned = VnOwnedBytes::from_string(formatted).map_err(to_status)?;
        write_out(out_name_utf8, owned)
    })
}
