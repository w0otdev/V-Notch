//! Stateless label normalization over caller-owned snapshots.
use super::store_abi::{borrow_utf8, write_aligned_pod, write_owned};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use vnotch_core::clipboard::{ClipboardLabel, categories, classifier::is_custom_label_id};
#[derive(serde::Deserialize)]
struct Request {
    #[serde(default)]
    labels: Vec<ClipboardLabel>,
    #[serde(default)]
    order: Vec<String>,
}
/// Normalizes persisted metadata for the presentation shell.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Pointer helpers validate buffers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_categories(
    json: *const u8,
    len: u32,
    out: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out, VnOwnedBytes::empty())?;
        if len > 1_048_576 {
            return Err(VnStatus::LimitExceeded);
        }
        let request: Request =
            serde_json::from_str(borrow_utf8(json, len)?).map_err(|_| VnStatus::InvalidArg)?;
        let labels = categories::labels(&request.labels);
        let result = serde_json::json!({"order": categories::order(&request.order, &labels), "labels": labels});
        write_owned(
            out,
            serde_json::to_vec(&result).map_err(|_| VnStatus::Fail)?,
        )
    })
}

/// Classifies a label without allocating a JSON request or response.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Pointer helpers validate buffers inside ffi_guard"
)]
pub extern "system" fn vn_clipboard_label_kind(id: *const u8, len: u32, out: *mut u8) -> i32 {
    ffi_guard(|| {
        write_aligned_pod(out, 0)?;
        let id = borrow_utf8(id, len)?;
        write_aligned_pod(
            out,
            u8::from(categories::is_label(id)) | (u8::from(is_custom_label_id(id)) << 1),
        )
    })
}
