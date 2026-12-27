//! ABI for the custom-model registry, separate from the translation runtime.
use super::pods::{read_utf8_opt, write_out, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m11::custom_registry::Registry;
use parking_lot::Mutex;
static STORES: HandleRegistry<Mutex<Registry>> = HandleRegistry::new();

/// Loads registered model manifests.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_custom_registry_create(path: *const u8, len: u32, out: *mut i64) -> i32 {
    ffi_guard(|| {
        write_out(out, 0)?;
        let store = Registry::new(read_utf8_opt(path, len, false)?)?;
        write_out(
            out,
            STORES
                .insert(Mutex::new(store))
                .map_err(|_| VnStatus::Fail)?,
        )
    })
}
/// Lists, commits, forgets or rolls back a registry entry.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_custom_registry_command(
    handle: i64,
    json: *const u8,
    len: u32,
    out: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_out(out, VnOwnedBytes::empty())?;
        if len > 16384 {
            return Err(VnStatus::LimitExceeded);
        }
        let store = STORES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let command = serde_json::from_str(read_utf8_opt(json, len, false)?)
            .map_err(|_| VnStatus::InvalidArg)?;
        write_owned_json(out, &store.lock().command(command)?)
    })
}
/// Releases the registry handle.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_custom_registry_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if STORES.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}
