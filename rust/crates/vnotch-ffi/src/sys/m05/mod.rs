//! M05 OS integration seams (`Power/Bluetooth`, `Privacy/CoreAudio`, `Notifications`, `AI Usage`, `Weather`, `Countdown`).

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::{Arc, Weak};

use parking_lot::Mutex;
use serde::Serialize;
use tokio::runtime::Runtime;
use vnotch_core::VnCoreError;
use vnotch_core::power::{
    BatterySnapshot, BluetoothBatteryDevice, CountdownTickPod, WeatherForecast,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    GetFileAttributesW, GetFileInformationByHandle, INVALID_FILE_ATTRIBUTES,
};
use windows_sys::Win32::System::Registry::{HKEY, RegCloseKey};

use crate::events::{EventQueue, WM_VNOTCH_WAKE};

pub mod ai_usage;
pub mod countdown;
pub mod display_brightness;
pub mod display_settings;
pub mod network;
pub mod network_pnp;
pub mod network_wlan;
pub mod notifications;
pub mod power;
pub mod privacy;
pub mod toast_activation;
mod toast_history;
pub mod weather;
pub mod wireless_battery;

pub use ai_usage::*;
pub use countdown::*;
pub use network::*;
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

const M05_LOCAL_QUEUE_CAP: usize = 64;
const M05_SESSION_QUEUE_CAP: usize = 256;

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
        return Arc::new(EventQueue::new(M05_LOCAL_QUEUE_CAP, 0, WM_VNOTCH_WAKE));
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
pub fn set_m05_session_wake_hwnd(session: i64, hwnd: isize) -> bool {
    if session <= 0 {
        return false;
    }
    let queues = SESSION_EVENT_QUEUES.lock();
    let mut hwnds = SESSION_WAKE_HWNDS.lock();
    let map = hwnds.get_or_insert_with(HashMap::new);
    if hwnd == 0 {
        map.remove(&session);
    } else {
        // Legacy clients use small caller-defined IDs. Generational handles must
        // still exist when registered under the same lock used for teardown.
        if session > i64::from(u32::MAX) {
            if crate::sys::app_session::AppSession::acquire(session).is_none()
                && crate::events::acquire_shell_event_session(session).is_none()
            {
                return false;
            }
        } else if !map.contains_key(&session)
            && map.keys().filter(|&&id| id <= i64::from(u32::MAX)).count() >= M05_SESSION_QUEUE_CAP
        {
            return false;
        }
        map.insert(session, hwnd);
    }
    if let Some(q) = queues
        .as_ref()
        .and_then(|m| m.get(&session))
        .and_then(Weak::upgrade)
    {
        q.set_target_hwnd(hwnd);
    }
    true
}

pub(crate) fn release_m05_session(session: i64) {
    let mut queues = SESSION_EVENT_QUEUES.lock();
    if let Some(map) = SESSION_WAKE_HWNDS.lock().as_mut() {
        map.remove(&session);
    }
    if let Some(queue) = queues
        .as_mut()
        .and_then(|m| m.remove(&session))
        .and_then(|q| q.upgrade())
    {
        queue.set_target_hwnd(0);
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
    crate::sys::runtime::shared_tokio_runtime()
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

/// Generates a 64-bit OS CSPRNG token via `BCryptGenRandom`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `BCryptGenRandom` fails.
pub fn csprng_u64() -> Result<u64, VnCoreError> {
    let mut buf = [0u8; 8];
    // SAFETY: `buf` is an 8-byte stack buffer populated by the system preferred RNG.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            8,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(VnCoreError::Failure("BCryptGenRandom failed".to_owned()));
    }
    Ok(u64::from_le_bytes(buf))
}

/// Opens `path` with `FILE_FLAG_OPEN_REPARSE_POINT` and verifies the opened handle is not a reparse point.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on reparse-point violation or I/O failure.
pub fn open_file_non_reparse_checked(
    path: &Path,
    create_new_write: bool,
) -> Result<std::fs::File, VnCoreError> {
    if has_reparse_point(path) {
        return Err(VnCoreError::Failure(
            "refusing I/O across NTFS reparse point".to_owned(),
        ));
    }
    let mut opts = OpenOptions::new();
    if create_new_write {
        opts.write(true).create_new(true);
    } else {
        let meta =
            std::fs::symlink_metadata(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(VnCoreError::Failure(
                "refusing read on symlink or non-file".to_owned(),
            ));
        }
        opts.read(true);
    }
    let file = opts
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    // SAFETY: `BY_HANDLE_FILE_INFORMATION` is a plain POD C struct safely zero-initialized.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `file.as_raw_handle()` is a valid open file handle for the duration of this call.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &raw mut info) };
    if ok == 0 || (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(VnCoreError::Failure(
            "refusing I/O on NTFS reparse handle".to_owned(),
        ));
    }
    Ok(file)
}

fn write_csprng_tmp(target: &Path, bytes: &[u8]) -> Result<std::path::PathBuf, VnCoreError> {
    let stem = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("vnotch");
    let nonce = csprng_u64()?;
    let tmp = target.with_file_name(format!("{stem}.{}.{nonce:016x}.tmp", std::process::id()));
    let write_res = (|| -> Result<(), VnCoreError> {
        let mut f = open_file_non_reparse_checked(&tmp, true)?;
        f.write_all(bytes)
            .map_err(|e| VnCoreError::Failure(e.to_string()))?;
        let _ = f.sync_all();
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(tmp)
}

/// Atomically writes `bytes` to `target` using a CSPRNG `create_new` temp file after checking reparse points.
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
    let tmp = write_csprng_tmp(target, bytes)?;
    if has_reparse_point(target)
        || std::fs::symlink_metadata(target).is_ok_and(|m| m.file_type().is_symlink())
    {
        let _ = std::fs::remove_file(&tmp);
        return Err(VnCoreError::Failure(
            "refusing atomic replace across NTFS reparse point".to_owned(),
        ));
    }
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        VnCoreError::Failure(e.to_string())
    })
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

pub mod bluetooth_menu;

#[cfg(test)]
mod queue_budget_tests {
    use super::*;

    fn assert_queue_cap(session: i64, expected: usize) {
        let queue = acquire_m05_session_queue(session);
        for i in 0..expected {
            assert!(
                queue
                    .push(M05Event::BtNotificationDismiss {
                        generation: i as u64
                    })
                    .is_ok()
            );
        }
        assert!(
            queue
                .push(M05Event::BtNotificationDismiss { generation: 999 })
                .is_err()
        );
        let mut drained = Vec::new();
        assert_eq!(queue.drain_into(&mut drained, usize::MAX), expected);
    }

    #[test]
    fn local_and_session_queues_enforce_compact_bounds() {
        assert_queue_cap(0, M05_LOCAL_QUEUE_CAP);
        assert_queue_cap(0x7051_0001, M05_SESSION_QUEUE_CAP);
    }
}
