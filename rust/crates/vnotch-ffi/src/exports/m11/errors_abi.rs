//! Translation exception descriptors at the managed boundary.
use super::pods::{read_utf8_opt, write_out, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
#[derive(serde::Deserialize)]
struct Request {
    status: Option<i32>,
    code: Option<String>,
    detail: Option<String>,
}
/// Converts an engine failure to a typed, localized descriptor.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_translation_describe_error(
    json: *const u8,
    len: u32,
    out: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_out(out, VnOwnedBytes::empty())?;
        if len > 1_048_576 {
            return Err(VnStatus::LimitExceeded);
        }
        let request: Request = serde_json::from_str(read_utf8_opt(json, len, false)?)
            .map_err(|_| VnStatus::InvalidArg)?;
        let error = vnotch_core::translation::errors::classify(
            request.status == Some(VnStatus::Cancelled as i32),
            request.code.as_deref().unwrap_or_default(),
            request.detail.as_deref().unwrap_or_default(),
        );
        write_owned_json(out, &error)
    })
}
