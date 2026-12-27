//! Currency-rate state handle and bounded persistence boundary.
use super::pods::{read_utf8_opt, to_status, write_out, write_owned_json};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m03::Win32FileReplacer;
use parking_lot::Mutex;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use vnotch_core::seam::FileReplacer as _;
use vnotch_core::translation::currency_rates::{Rate, RateRequest, RateState};

/// Shared M11 disk and retry policy for managed and native translation clients.
pub struct RateStore {
    root: PathBuf,
    state: Mutex<RateState>,
}
static STORES: HandleRegistry<RateStore> = HandleRegistry::new();

/// Creates an isolated rate cache and retry state.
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
            .insert(RateStore {
                root: PathBuf::from(root),
                state: Mutex::new(RateState::default()),
            })
            .map_err(to_status)?;
        write_out(out_handle, handle)
    })
}

/// Plans a fetch or resolves a completed attempt using Rust-owned policy and cache.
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

impl RateStore {
    /// Use an isolated rate cache for the current profile.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            state: Mutex::new(RateState::default()),
        }
    }

    /// Resolve cached prices or request a consent-checked fetch of the currency pair.
    pub fn resolve(
        &self,
        request: &RateRequest,
    ) -> vnotch_core::translation::currency_rates::RateReply {
        let mut state = self.state.lock();
        let path = request
            .valid()
            .then(|| self.root.join(format!("{}.json", request.key())));
        let disk = if state.has_rate(request) {
            None
        } else {
            path.as_deref().and_then(read_cache)
        };
        let reply = state.resolve(request, disk);
        if request.completed
            && !reply.cached
            && let (Some(path), Some(rate)) = (path, &reply.rate)
        {
            write_cache(&path, rate);
        }
        reply
    }
}

/// Releases a cache and retry state.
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

fn read_cache(path: &Path) -> Option<Rate> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(16385).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 16384 {
        return None;
    }
    Rate::from_cache(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
}

fn write_cache(path: &Path, rate: &Rate) {
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = path.with_extension(format!("{stamp}.tmp"));
    if let Ok(bytes) = serde_json::to_vec(rate)
        && std::fs::write(&temp, bytes).is_ok()
    {
        let _ = Win32FileReplacer.replace_file(&temp.to_string_lossy(), &path.to_string_lossy());
    }
    let _ = std::fs::remove_file(temp);
}
