use super::pods::{read_utf8_opt, to_status, write_out, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
pub use crate::sys::m11::RateStore;
use std::path::PathBuf;
use vnotch_core::translation::currency_rates::RateRequest;

static STORES: HandleRegistry<RateStore> = HandleRegistry::new();

#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_currency_store_create(
    path: *const u8,
    len: u32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        write_out(out_handle, 0)?;
        let root = read_utf8_opt(path, len, false)?;
        if root.is_empty() || root.contains('\0') {
            return Err(VnStatus::InvalidArg);
        }
        let handle = STORES
            .insert(RateStore::new(PathBuf::from(root)))
            .map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_currency_store_resolve(
    handle: i64,
    json: *const u8,
    len: u32,
    out_reply: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_out(out_reply, VnOwnedBytes::empty())?;
        let store = STORES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let request: RateRequest = serde_json::from_str(read_utf8_opt(json, len, false)?)
            .map_err(|_| VnStatus::InvalidArg)?;
        write_owned_json(out_reply, &store.resolve(&request))
    })
}

#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_currency_store_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if STORES.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}
