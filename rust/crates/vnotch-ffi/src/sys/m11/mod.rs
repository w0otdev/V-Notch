//! Windows integration for translation, selection, runtime downloads, and currency rate caching.
use crate::sys::m03::Win32FileReplacer;
use parking_lot::Mutex;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use vnotch_core::seam::FileReplacer as _;
use vnotch_core::translation::currency_rates::{Rate, RateRequest, RateState};

pub mod engine;
pub mod runtime_dl;
pub mod selection;

use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

/// Returns total physical memory in GiB, or zero if the Windows query fails.
#[must_use]
pub fn detect_system_ram_gib() -> f64 {
    let mut mem = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).unwrap_or(64),
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `mem.dwLength` is initialized to `size_of::<MEMORYSTATUSEX>()` and pointer is valid.
    let ok = unsafe { GlobalMemoryStatusEx(&raw mut mem) };
    if ok == 0 {
        return 0.0;
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Physical RAM GiB is reported as f64 for display and threshold comparisons"
    )]
    {
        (mem.ullTotalPhys as f64) / 1_073_741_824.0
    }
}

pub mod custom_registry;

/// Exchange rate state backed by a directory of per-request JSON cache files.
pub struct RateStore {
    root: PathBuf,
    state: Mutex<RateState>,
}
impl RateStore {
    /// Creates an empty in-memory store that reads cached rates from the supplied directory on demand.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            state: Mutex::new(RateState::default()),
        }
    }

    /// Resolves a rate request using memory and disk caches and attempts to persist fresh results.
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
