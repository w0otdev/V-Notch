//! Bounded download handle ABI.
use super::pods::{read_utf8, to_status, write_out};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::download::{DownloadConfig, DownloadRequest};

static DOWNLOADS: HandleRegistry<DownloadRequest> = HandleRegistry::new();

/// Creates a single-use cancellable request from UTF-8 JSON.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI callers retain readable input; UTF-8 and output pointer validation occur inside ffi_guard"
)]
pub extern "system" fn vn_download_create(json: *const u8, len: u32, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        write_out(out_handle, 0)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let raw = unsafe { read_utf8(json, len) }?;
        let config: DownloadConfig = serde_json::from_str(raw).map_err(|_| VnStatus::InvalidArg)?;
        let request = DownloadRequest::new(config).map_err(to_status)?;
        let handle = DOWNLOADS.insert(request).map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Fetches a response into an owned buffer; the caller frees it with `vn_free_bytes`.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_download_send(handle: i64, out_bytes: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        write_out(out_bytes, VnOwnedBytes::empty())?;
        let request = DOWNLOADS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let bytes = request.send().map_err(to_status)?;
        write_out(out_bytes, VnOwnedBytes::from_vec(bytes).map_err(to_status)?)
    })
}

/// Cancels a request, including a request that has not started yet.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_download_cancel(handle: i64) -> i32 {
    ffi_guard(|| {
        DOWNLOADS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?
            .cancel();
        Ok(())
    })
}

/// Releases the handle while outstanding operations retain their leases.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_download_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if DOWNLOADS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}
