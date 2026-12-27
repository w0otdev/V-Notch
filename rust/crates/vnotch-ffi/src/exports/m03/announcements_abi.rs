//! ABI 2.2 exports for fetching, parsing, and tracking pinned GitHub Discussions announcements.

use std::ptr;

use super::pods::{read_utf8_slice, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::m03::{
    FetchAnnouncementsRequest, MarkAnnouncementsSeenRequest, fetch_unseen_announcements,
    mark_announcements_seen,
};

/// Fetches unseen pinned GitHub Discussions announcements (`vn_announcements_fetch_unseen_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req_json` and `out_json` inside ffi_guard"
)]
pub extern "system" fn vn_announcements_fetch_unseen_utf8(
    req_json: *const u8,
    req_len: u32,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees `(req_json, req_len)` is valid UTF-8.
        let req_str = unsafe { read_utf8_slice(req_json, req_len)? };
        let req: FetchAnnouncementsRequest = if req_str.trim().is_empty() {
            FetchAnnouncementsRequest::default()
        } else {
            serde_json::from_str(req_str).map_err(|_| VnStatus::InvalidArg)?
        };
        let resp = fetch_unseen_announcements(&req).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_json` verified non-null above.
        unsafe { write_owned_json(out_json, &resp) }
    })
}

/// Marks announcement IDs as seen in local cache (`vn_announcements_mark_seen_utf8`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "C ABI validates `req_json` and `out_count` inside ffi_guard"
)]
pub extern "system" fn vn_announcements_mark_seen_utf8(
    req_json: *const u8,
    req_len: u32,
    out_count: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if out_count.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees `(req_json, req_len)` is valid UTF-8.
        let req_str = unsafe { read_utf8_slice(req_json, req_len)? };
        let req: MarkAnnouncementsSeenRequest =
            serde_json::from_str(req_str).map_err(|_| VnStatus::InvalidArg)?;
        let count = mark_announcements_seen(&req).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_count` verified non-null above.
        unsafe {
            ptr::write(out_count, count);
        }
        Ok(())
    })
}
