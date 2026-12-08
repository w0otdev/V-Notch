//! M05 OS integration seams (`Power/Bluetooth`, `Privacy/CoreAudio`, `Notifications`, `AI Usage`, `Weather`, `Countdown`).

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};

use parking_lot::Mutex;
use serde::Serialize;
use tokio::runtime::{Builder as TokioBuilder, Runtime};
use vnotch_core::VnCoreError;
use vnotch_core::power::{
    BatterySnapshot, BluetoothBatteryDevice, CountdownTickPod, WeatherForecast,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::Registry::{HKEY, RegCloseKey};

use crate::events::{EventQueue, WM_VNOTCH_WAKE};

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

/// Unified M05 event emitted onto the session [`EventQueue`] for WPF UI consumers.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum M05Event {
    /// Updated system/AC battery snapshot.
    BatteryChanged(BatterySnapshot),
    /// Updated Bluetooth battery device list from `PnP` / watcher.
    BtDevicesUpdated {
        /// Deduplicated Bluetooth battery snapshots.
        devices: Vec<BluetoothBatteryDevice>,
    },
    /// WinRT `DeviceWatcher` lifecycle or topology change.
    BtWatcherEvent {
        /// Event name (`"added"`, `"removed"`, `"stopped"`).
        event: &'static str,
        /// Optional AEP device identifier.
        id: String,
    },
    /// Connected AEP Bluetooth device arrived or disconnected (`BluetoothMonitorService` replacement).
    #[serde(rename_all = "camelCase")]
    BtDeviceConnection {
        /// `true` when connected (`DeviceConnected`), `false` when disconnected (`DeviceDisconnected`).
        connected: bool,
        /// AEP device identifier.
        id: String,
        /// Friendly display name.
        name: String,
        /// Classified `BluetoothDeviceType` discriminant (`0..=6`).
        device_type: i32,
    },
    /// Bluetooth notification banner show request.
    BtNotificationShow {
        /// Monotonic notification generation ID.
        generation: u64,
        /// Optional caller-supplied device JSON payload.
        device_json: String,
    },
    /// Bluetooth notification banner dismiss / auto-expire request.
    BtNotificationDismiss {
        /// Generation ID being dismissed.
        generation: u64,
    },
    /// Privacy capability or screen-recorder state transition.
    PrivacyChanged(PrivacyStateSnapshot),
    /// Newly accepted and normalized OS toast notification.
    AppNotificationReceived(AppNotificationEventPayload),
    /// Updated AI usage (`Codex` / `Claude`) and threshold alerts.
    AiUsageUpdated(AiUsageCombinedSnapshot),
    /// Updated Open-Meteo weather forecast (or cleared when disabled).
    WeatherUpdated(Option<WeatherForecast>),
    /// Countdown timer tick or completion edge.
    CountdownTick(CountdownTickPod),
    /// 30-second local calendar date check & midnight rollover signal.
    CalendarTick {
        /// Current local year.
        local_year: i32,
        /// Current local month (`1..=12`).
        local_month: u8,
        /// Current local day of month (`1..=31`).
        local_day: u8,
        /// `true` when the local date changed since the previous tick.
        day_rollover: bool,
    },
}

const M05_SESSION_QUEUE_CAP: usize = 4096;

static SESSION_EVENT_QUEUES: Mutex<Option<HashMap<i64, Weak<EventQueue<M05Event>>>>> =
    Mutex::new(None);
static SESSION_WAKE_HWNDS: Mutex<Option<HashMap<i64, isize>>> = Mutex::new(None);

/// Acquires (or creates) the shared bounded [`EventQueue<M05Event>`] for `session`.
///
/// Passing `session <= 0` creates a dedicated local queue; `session > 0` shares one queue across all
/// M05 handles created under that session until the last `Arc` drops.
#[must_use]
pub fn acquire_m05_session_queue(session: i64) -> Arc<EventQueue<M05Event>> {
    if session <= 0 {
        return Arc::new(EventQueue::new(M05_SESSION_QUEUE_CAP, 0, WM_VNOTCH_WAKE));
    }
    let mut guard = SESSION_EVENT_QUEUES.lock();
    let map = guard.get_or_insert_with(HashMap::new);
    if let Some(existing) = map.get(&session).and_then(Weak::upgrade) {
        return existing;
    }
    map.retain(|_, weak| weak.strong_count() > 0);
    let wake_hwnd = SESSION_WAKE_HWNDS
        .lock()
        .as_ref()
        .and_then(|h| h.get(&session).copied())
        .unwrap_or(0);
    let queue = Arc::new(EventQueue::new(
        M05_SESSION_QUEUE_CAP,
        wake_hwnd,
        WM_VNOTCH_WAKE,
    ));
    map.insert(session, Arc::downgrade(&queue));
    queue
}

/// Updates the `PostMessageW` wake `HWND` (`0` disables wakeups) for `session`.
pub fn set_m05_session_wake_hwnd(session: i64, hwnd: isize) {
    if session <= 0 {
        return;
    }
    {
        let mut hwnds = SESSION_WAKE_HWNDS.lock();
        let map = hwnds.get_or_insert_with(HashMap::new);
        if hwnd == 0 {
            map.remove(&session);
        } else {
            map.insert(session, hwnd);
        }
    }
    let maybe_q = SESSION_EVENT_QUEUES
        .lock()
        .as_ref()
        .and_then(|m| m.get(&session))
        .and_then(Weak::upgrade);
    if let Some(q) = maybe_q {
        q.set_target_hwnd(hwnd);
    }
}

/// Drains up to `max_items` queued [`M05Event`]s for `session`, returning the count appended.
pub fn drain_m05_session_events(session: i64, out: &mut Vec<M05Event>, max_items: usize) -> usize {
    if session <= 0 {
        return 0;
    }
    let maybe_q = SESSION_EVENT_QUEUES
        .lock()
        .as_ref()
        .and_then(|m| m.get(&session))
        .and_then(Weak::upgrade);
    maybe_q.map_or(0, |q| q.drain_into(out, max_items))
}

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
