//! C ABI 2.2 coarse exports for the single-writer encrypted Spotlight chat repository.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Every extern \"system\" FFI export validates pointer nullness, lengths, and alignment inside ffi_guard"
)]

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::ImmortalRegistry;
use crate::sys::m09::chat_repo::ChatRepoActor;
use crate::sys::m09::events::resolve_spotlight_event_queue;

use super::pods::{
    VnChatRepoCreateReq, VnChatRepoLatestReq, VnChatRepoLoadReq, ensure_out_ptr, read_req,
    read_utf8_slice, to_status, write_out, write_out_bool,
};

static CHAT_REPOS: ImmortalRegistry<ChatRepoActor> = ImmortalRegistry::new();

/// Opens an encrypted chat repository at `req.store_dir_utf8` and spawns its serial actor.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_create(
    session: i64,
    req: *const VnChatRepoCreateReq,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        let cmd = read_req(req)?;
        let store_dir = read_utf8_slice(cmd.store_dir_utf8, cmd.dir_len, false)?;
        let legacy = read_utf8_slice(cmd.legacy_path_utf8, cmd.legacy_len, true)?;
        let legacy_opt = (!legacy.is_empty()).then_some(legacy);
        let queue = resolve_spotlight_event_queue(session);
        let actor = ChatRepoActor::open(&queue, store_dir, legacy_opt).map_err(to_status)?;
        let handle = CHAT_REPOS.insert(actor).map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Flushes pending writes and shuts down a [`ChatRepoActor`] handle.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if CHAT_REPOS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Lists a page of conversation summaries serialized via `postcard`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_list(
    handle: i64,
    offset: i32,
    count: i32,
    out_page_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_page_postcard)?;
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let bytes = actor.list_postcard(offset, count).map_err(to_status)?;
        let owned = VnOwnedBytes::from_vec(bytes).map_err(to_status)?;
        write_out(out_page_postcard, owned)
    })
}

/// Loads a message slice for a conversation serialized via `postcard`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_load(
    handle: i64,
    req: *const VnChatRepoLoadReq,
    out_chat_postcard: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_chat_postcard)?;
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let cmd = read_req(req)?;
        let chat_id = read_utf8_slice(cmd.chat_id_utf8, cmd.id_len, false)?;
        let bytes = actor
            .load_postcard(chat_id, cmd.before, cmd.count)
            .map_err(to_status)?;
        let owned = VnOwnedBytes::from_vec(bytes).map_err(to_status)?;
        write_out(out_chat_postcard, owned)
    })
}

/// Loads provider-specific message parts as JSON, with an empty buffer for a missing chat.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_load_json(
    handle: i64,
    req: *const VnChatRepoLoadReq,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_json)?;
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let cmd = read_req(req)?;
        let id = read_utf8_slice(cmd.chat_id_utf8, cmd.id_len, false)?;
        let chat = actor.load(id, cmd.before, cmd.count).map_err(to_status)?;
        let bytes = match chat {
            Some(chat) => serde_json::to_vec(&chat).map_err(|_| VnStatus::Fail)?,
            None => Vec::new(),
        };
        write_out(out_json, VnOwnedBytes::from_vec(bytes).map_err(to_status)?)
    })
}

/// Returns the latest non-empty conversation summary JSON for `(provider, model)`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_latest(
    handle: i64,
    req: *const VnChatRepoLatestReq,
    out_summary_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_summary_json)?;
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let cmd = read_req(req)?;
        let provider = read_utf8_slice(cmd.provider_utf8, cmd.provider_len, true)?;
        let model = read_utf8_slice(cmd.model_utf8, cmd.model_len, true)?;
        let json = actor.latest_json(provider, model).map_err(to_status)?;
        let owned = VnOwnedBytes::from_string(json).map_err(to_status)?;
        write_out(out_summary_json, owned)
    })
}

/// Enqueues a [`vnotch_core::spotlight::SpotlightSavedChat`] JSON snapshot into the `64`-slot coalescing save queue.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_save(
    handle: i64,
    chat_json_utf8: *const u8,
    json_len: u32,
    out_queued: *mut u8,
) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_queued)?;
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let json = read_utf8_slice(chat_json_utf8, json_len, false)?;
        let queued = actor.enqueue_save_json(json).map_err(to_status)?;
        write_out_bool(out_queued, queued)
    })
}

/// Blocks the calling worker until the actor returns the result for this snapshot.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_save_sync(handle: i64, json_utf8: *const u8, len: u32) -> i32 {
    ffi_guard(|| {
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        actor
            .save_json(read_utf8_slice(json_utf8, len, false)?)
            .map_err(to_status)
    })
}

/// Atomically deletes a conversation by `chat_id_utf8` (`N`-format GUID).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_delete(
    handle: i64,
    chat_id_utf8: *const u8,
    id_len: u32,
) -> i32 {
    ffi_guard(|| {
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let chat_id = read_utf8_slice(chat_id_utf8, id_len, false)?;
        actor.delete(chat_id).map_err(to_status)
    })
}

/// Drains queued saves and atomically commits `catalog.enc`.
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_chat_repo_flush(handle: i64) -> i32 {
    ffi_guard(|| {
        let actor = CHAT_REPOS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        actor.flush().map_err(to_status)
    })
}
