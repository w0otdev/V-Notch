//! M05 OS integration seams (`Power/Bluetooth`, `Privacy/CoreAudio`, `Notifications`, `AI Usage`, `Weather`, `Countdown`).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use tokio::runtime::{Builder as TokioBuilder, Runtime};
use vnotch_core::VnCoreError;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::Registry::{HKEY, RegCloseKey};

pub mod ai_usage;
pub mod countdown;
pub mod notifications;
pub mod power;
pub mod privacy;
pub mod weather;

pub use ai_usage::*;
pub use countdown::*;
pub use notifications::*;
pub use power::*;
pub use privacy::*;
pub use weather::*;

/// Returns the shared multi-threaded Tokio runtime for M05 background tasks, HTTP, and stdio RPC.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if OS thread/runtime initialization fails.
pub fn shared_runtime() -> Result<&'static Runtime, VnCoreError> {
    static RT: OnceLock<Result<Runtime, String>> = OnceLock::new();
    let res = RT.get_or_init(|| {
        TokioBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("vnotch-m05-rt")
            .enable_all()
            .build()
            .map_err(|e| format!("tokio runtime init failed: {e}"))
    });
    match res {
        Ok(rt) => Ok(rt),
        Err(msg) => Err(VnCoreError::Failure(msg.clone())),
    }
}

/// Encodes a UTF-8 `&str` as a NUL-terminated UTF-16 `Vec<u16>`.
#[must_use]
pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Converts a NUL-terminated or bounded UTF-16 slice to `String` (stopping at the first NUL).
#[must_use]
pub fn from_wide_z(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// RAII wrapper for a Win32 `HANDLE` closed with `CloseHandle` on drop.
#[derive(Debug)]
pub struct OwnedWinHandle(pub HANDLE);

// SAFETY: Win32 kernel wait/job/event handles are thread-safe to transfer across threads.
unsafe impl Send for OwnedWinHandle {}
// SAFETY: Shared read-only handle operations (`WaitForSingleObject`, `SetEvent`) are thread-safe.
unsafe impl Sync for OwnedWinHandle {}

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is a live kernel handle owned exclusively by this wrapper.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// RAII wrapper for a Win32 registry `HKEY` closed via `RegCloseKey`.
#[derive(Debug)]
pub struct OwnedRegKey(pub HKEY);

// SAFETY: Win32 registry keys can be shared/dropped cleanly across threads (`RegCloseKey`).
unsafe impl Send for OwnedRegKey {}
// SAFETY: Win32 registry queries on immutable `HKEY` are thread-safe.
unsafe impl Sync for OwnedRegKey {}

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was opened via `RegOpenKeyExW` and is owned solely by this wrapper.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

/// Returns `true` if `path` or any of its existing ancestors is a Win32 reparse point (symlink/junction).
#[must_use]
pub fn has_reparse_point(path: &Path) -> bool {
    let mut cur = Some(path);
    while let Some(p) = cur {
        let wide = to_wide_null(&p.to_string_lossy());
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 path.
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
        cur = p.parent();
    }
    false
}

/// Atomically writes `bytes` to `target` using a sibling `.tmp` file after checking reparse points.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on reparse-point violation or filesystem failure.
pub fn atomic_write_checked(target: &Path, bytes: &[u8]) -> Result<(), VnCoreError> {
    if has_reparse_point(target) {
        return Err(VnCoreError::Failure(
            "refusing write across NTFS reparse point".to_owned(),
        ));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| VnCoreError::Failure(e.to_string()))?;
        if has_reparse_point(parent) {
            return Err(VnCoreError::Failure(
                "refusing write inside NTFS reparse directory".to_owned(),
            ));
        }
    }
    let tmp = target.with_extension("tmp");
    if has_reparse_point(&tmp) {
        return Err(VnCoreError::Failure(
            "refusing write to reparse temp path".to_owned(),
        ));
    }
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| VnCoreError::Failure(e.to_string()))?;
        f.write_all(bytes)
            .map_err(|e| VnCoreError::Failure(e.to_string()))?;
        let _ = f.sync_all();
    }
    std::fs::rename(&tmp, target).map_err(|e| VnCoreError::Failure(e.to_string()))
}

/// Shared cancel flag + runtime abort helper for background actors.
#[derive(Debug)]
pub struct ActorCancel {
    cancelled: std::sync::atomic::AtomicBool,
    notify: Arc<tokio::sync::Notify>,
}

impl Default for ActorCancel {
    fn default() -> Self {
        Self::new()
    }
}

impl ActorCancel {
    /// Creates an uncancelled token.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cancelled: std::sync::atomic::AtomicBool::new(false),
            notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Marks cancelled and wakes all waiters.
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        self.notify.notify_waiters();
    }

    /// Returns `true` if cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Returns a cloned waiter handle for async select cancellation.
    #[must_use]
    pub fn notifier(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.notify)
    }
}
