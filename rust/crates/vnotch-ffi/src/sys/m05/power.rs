//! Win32 battery, `CfgMgr32` `PnP` Bluetooth battery, and WinRT `DeviceWatcher` OS host.

use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::task::AbortHandle;
use vnotch_core::VnCoreError;
use vnotch_core::power::{
    BatterySnapshot, BluetoothBatteryDevice, BluetoothNotificationState, BluetoothWatcherTracker,
    BtNotifyShowContext, ConnectedBtDevice, MAX_BT_CONSECUTIVE_RESTARTS, NtBatteryStateInput,
    RawBtBatteryCandidate, SystemPowerStatusInput, apply_nt_battery_state,
    apply_system_power_status, compute_bt_restart_delay_ms, dedup_merge_bt_devices,
    select_battery_source,
};
use windows::Devices::Enumeration::{
    DeviceInformation, DeviceInformationKind, DeviceInformationUpdate, DeviceWatcher,
};
use windows::Foundation::{IPropertyValue, TypedEventHandler};
use windows::core::{HSTRING, IInspectable, Interface, Ref};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GETIDLIST_FILTER_ENUMERATOR, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW,
    CM_Get_DevNode_Status, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW,
    CM_LOCATE_DEVNODE_NORMAL, CM_LOCATE_DEVNODE_PHANTOM, CM_Locate_DevNodeW, CR_SUCCESS,
    DN_HAS_PROBLEM, DN_STARTED,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_ContainerId, DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName,
    DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING, DEVPROP_TYPE_UINT32,
};
use windows_sys::Win32::Foundation::DEVPROPKEY;
use windows_sys::Win32::System::Power::{
    CallNtPowerInformation, GetSystemPowerStatus, SYSTEM_BATTERY_STATE, SYSTEM_POWER_STATUS,
    SystemBatteryState,
};
use windows_sys::core::GUID;

use super::{
    ActorCancel, M05Event, acquire_m05_session_queue, from_wide_z, shared_runtime, to_wide_null,
};
use crate::events::EventQueue;

const PNP_ENUMERATORS: [&str; 3] = ["BTHENUM", "BTHLE", "BTHLEDEVICE"];
const PNP_READ_TIMEOUT: Duration = Duration::from_secs(3);
const BT_CACHE_TTL: Duration = Duration::from_secs(10);

const DEVPKEY_BATTERY_LEVEL: DEVPROPKEY = DEVPROPKEY {
    fmtid: GUID::from_u128(0x104e_a319_6ee2_4701_bd47_8ddb_f425_bbe5),
    pid: 2,
};

/// Testable `PnP` Bluetooth battery provider seam (allows mock stalling provider in CI tests).
pub trait BluetoothPnPProvider: Send + Sync {
    /// Enumerates `(present_ids, raw_candidates)` from the OS or mock fixture.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] on Win32 `CfgMgr32` failure.
    fn collect_candidates(&self) -> Result<(Vec<String>, Vec<RawBtBatteryCandidate>), VnCoreError>;
}

/// Production Win32 `CfgMgr32` `PnP` Bluetooth battery enumerator.
#[derive(Debug, Default)]
pub struct Win32BluetoothPnPProvider;

impl BluetoothPnPProvider for Win32BluetoothPnPProvider {
    fn collect_candidates(&self) -> Result<(Vec<String>, Vec<RawBtBatteryCandidate>), VnCoreError> {
        let mut present_ids = Vec::new();
        let mut all_ids = Vec::new();
        for enumerator in PNP_ENUMERATORS {
            present_ids.extend(query_cm_device_ids(enumerator, true));
            all_ids.extend(query_cm_device_ids(enumerator, false));
        }
        let mut candidates = Vec::new();
        for instance_id in all_ids {
            if let Some(cand) = read_devnode_battery_candidate(&instance_id) {
                candidates.push(cand);
            }
        }
        Ok((present_ids, candidates))
    }
}

fn query_cm_device_ids(enumerator: &str, present_only: bool) -> Vec<String> {
    let filter_wide = to_wide_null(enumerator);
    let flags = if present_only {
        CM_GETIDLIST_FILTER_ENUMERATOR | CM_GETIDLIST_FILTER_PRESENT
    } else {
        CM_GETIDLIST_FILTER_ENUMERATOR
    };
    let mut cch = 0u32;
    // SAFETY: `filter_wide` is NUL-terminated UTF-16 and `cch` receives the required buffer length.
    let rc = unsafe { CM_Get_Device_ID_List_SizeW(&raw mut cch, filter_wide.as_ptr(), flags) };
    if rc != CR_SUCCESS || cch <= 1 {
        return Vec::new();
    }
    let mut buf = vec![0u16; cch as usize];
    // SAFETY: `buf` has exact capacity `cch` UTF-16 code units matching `CM_Get_Device_ID_List_SizeW`.
    let rc2 = unsafe { CM_Get_Device_ID_ListW(filter_wide.as_ptr(), buf.as_mut_ptr(), cch, flags) };
    if rc2 != CR_SUCCESS {
        return Vec::new();
    }
    parse_multi_sz(&buf)
}

/// Some peripherals expose the same USB serial under separate wired and receiver PIDs.
pub(super) fn usb_sibling_name(vendor: u16, product: u16, serial: &str) -> Option<String> {
    if serial.trim().is_empty() || serial.contains('&') {
        return None;
    }
    let prefix = format!("USB\\VID_{vendor:04X}&PID_");
    let mut sibling = None;
    for id in query_cm_device_ids("USB", false) {
        let upper = id.to_ascii_uppercase();
        let Some((pid, instance)) = upper.strip_prefix(&prefix).and_then(|s| s.split_once('\\'))
        else {
            continue;
        };
        if pid.len() == 4
            && instance.eq_ignore_ascii_case(serial)
            && u16::from_str_radix(pid, 16).is_ok_and(|p| p != product)
        {
            if sibling.is_some() {
                return None;
            }
            sibling = Some(id);
        }
    }
    let (node, _) = locate_devnode(&sibling?)?;
    read_devnode_string_prop(
        node,
        &windows_sys::Win32::Devices::Properties::DEVPKEY_Device_BusReportedDeviceDesc,
    )
}

fn parse_multi_sz(buf: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, &ch) in buf.iter().enumerate() {
        if ch == 0 {
            if idx == start {
                break;
            }
            out.push(String::from_utf16_lossy(&buf[start..idx]));
            start = idx + 1;
        }
    }
    out
}

fn read_devnode_battery_candidate(instance_id: &str) -> Option<RawBtBatteryCandidate> {
    let (devinst, is_present_locate) = locate_devnode(instance_id)?;
    let percentage = read_devnode_battery_level(devinst)?;
    let mut status_flags = 0u32;
    let mut problem = 0u32;
    // SAFETY: `devinst` is a valid CfgMgr32 device instance from `CM_Locate_DevNodeW`.
    let st_rc =
        unsafe { CM_Get_DevNode_Status(&raw mut status_flags, &raw mut problem, devinst, 0) };
    let devnode_healthy = is_present_locate
        && st_rc == CR_SUCCESS
        && (status_flags & DN_STARTED) != 0
        && (status_flags & DN_HAS_PROBLEM) == 0;
    let resolved_id =
        read_devnode_container_id(devinst).unwrap_or_else(|| format!("pnp:{instance_id}"));
    let name = read_devnode_string_prop(devinst, &DEVPKEY_Device_FriendlyName)
        .or_else(|| read_devnode_string_prop(devinst, &DEVPKEY_Device_DeviceDesc))
        .unwrap_or_else(|| instance_id.to_owned());

    Some(RawBtBatteryCandidate {
        instance_id: instance_id.to_owned(),
        resolved_id,
        name,
        percentage,
        devnode_healthy,
    })
}

fn locate_devnode(instance_id: &str) -> Option<(u32, bool)> {
    let wide_id = to_wide_null(instance_id);
    let mut devinst = 0u32;
    // SAFETY: `wide_id` is valid NUL-terminated UTF-16; `devinst` receives a valid CfgMgr32 handle.
    if unsafe { CM_Locate_DevNodeW(&raw mut devinst, wide_id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
        == CR_SUCCESS
    {
        return Some((devinst, true));
    }
    // SAFETY: Retry locating phantom devnode so cached offline devices can still appear.
    let ok = unsafe {
        CM_Locate_DevNodeW(
            &raw mut devinst,
            wide_id.as_ptr(),
            CM_LOCATE_DEVNODE_PHANTOM,
        )
    } == CR_SUCCESS;
    ok.then_some((devinst, false))
}

fn read_devnode_battery_level(devinst: u32) -> Option<i32> {
    let mut prop_type = 0u32;
    let mut buf = [0u8; 4];
    let mut size = u32::try_from(buf.len()).unwrap_or(4);
    // SAFETY: `buf` holds 4 writable bytes and `DEVPKEY_BATTERY_LEVEL` is static.
    let rc = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            &DEVPKEY_BATTERY_LEVEL,
            &raw mut prop_type,
            buf.as_mut_ptr(),
            &raw mut size,
            0,
        )
    };
    if rc != CR_SUCCESS {
        return None;
    }
    if prop_type == DEVPROP_TYPE_BYTE && size >= 1 {
        let pct = i32::from(buf[0]);
        return (0..=100).contains(&pct).then_some(pct);
    }
    if prop_type == DEVPROP_TYPE_UINT32 && size == 4 {
        let raw = u32::from_le_bytes(buf);
        let pct = i32::try_from(raw).ok()?;
        return (0..=100).contains(&pct).then_some(pct);
    }
    None
}

fn read_devnode_container_id(devinst: u32) -> Option<String> {
    let mut prop_type = 0u32;
    let mut raw = [0u8; 16];
    let mut size = 16u32;
    // SAFETY: `raw` is 16 writable bytes matching `GUID`.
    let rc = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            &DEVPKEY_Device_ContainerId,
            &raw mut prop_type,
            raw.as_mut_ptr(),
            &raw mut size,
            0,
        )
    };
    if rc != CR_SUCCESS || prop_type != DEVPROP_TYPE_GUID || size != 16 {
        return None;
    }
    let d1 = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let d2 = u16::from_le_bytes([raw[4], raw[5]]);
    let d3 = u16::from_le_bytes([raw[6], raw[7]]);
    Some(format!(
        "bt:{d1:08x}-{d2:04x}-{d3:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15]
    ))
}

fn read_devnode_string_prop(devinst: u32, key: &DEVPROPKEY) -> Option<String> {
    let mut prop_type = 0u32;
    let mut size = 0u32;
    // SAFETY: Query required buffer size in bytes for `DEVPROPKEY`.
    let _ = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &raw mut prop_type,
            ptr::null_mut(),
            &raw mut size,
            0,
        )
    };
    if prop_type != DEVPROP_TYPE_STRING || !(2..=4096).contains(&size) {
        return None;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let mut byte_size = u32::try_from(buf.len() * 2).unwrap_or(4096);
    // SAFETY: `buf` has exact `byte_size` writable bytes for `CM_Get_DevNode_PropertyW`.
    let rc = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &raw mut prop_type,
            buf.as_mut_ptr().cast::<u8>(),
            &raw mut byte_size,
            0,
        )
    };
    if rc != CR_SUCCESS {
        return None;
    }
    let s = from_wide_z(&buf);
    (!s.trim().is_empty()).then_some(s)
}

/// Samples Win32 `GetSystemPowerStatus` + `CallNtPowerInformation(SystemBatteryState)`.
#[must_use]
pub fn sample_system_battery() -> BatterySnapshot {
    let mut snap = BatterySnapshot::default();
    sample_sps_into(&mut snap);
    sample_nt_battery_into(&mut snap);
    snap
}

fn sample_sps_into(snap: &mut BatterySnapshot) {
    let mut sps = SYSTEM_POWER_STATUS {
        ACLineStatus: 255,
        BatteryFlag: 255,
        BatteryLifePercent: 255,
        SystemStatusFlag: 0,
        BatteryLifeTime: u32::MAX,
        BatteryFullLifeTime: u32::MAX,
    };
    // SAFETY: `sps` is a valid stack `SYSTEM_POWER_STATUS`.
    if unsafe { GetSystemPowerStatus(&raw mut sps) } != 0 {
        apply_system_power_status(
            SystemPowerStatusInput {
                ac_line_status: sps.ACLineStatus,
                battery_flag: sps.BatteryFlag,
                battery_life_percent: sps.BatteryLifePercent,
                system_status_flag: sps.SystemStatusFlag,
                battery_life_time: sps.BatteryLifeTime.cast_signed(),
                battery_full_life_time: sps.BatteryFullLifeTime.cast_signed(),
            },
            snap,
        );
    }
}

fn sample_nt_battery_into(snap: &mut BatterySnapshot) {
    let mut nt = SYSTEM_BATTERY_STATE::default();
    let out_len = u32::try_from(size_of::<SYSTEM_BATTERY_STATE>()).unwrap_or(0);
    // SAFETY: `nt` is a zero-initialized `SYSTEM_BATTERY_STATE` with exact `out_len`.
    let status = unsafe {
        CallNtPowerInformation(
            SystemBatteryState,
            ptr::null(),
            0,
            ptr::from_mut(&mut nt).cast(),
            out_len,
        )
    };
    if status >= 0 {
        apply_nt_battery_state(
            NtBatteryStateInput {
                ac_on_line: nt.AcOnLine,
                battery_present: nt.BatteryPresent,
                charging: nt.Charging,
                max_capacity: nt.MaxCapacity,
                remaining_capacity: nt.RemainingCapacity,
                rate: nt.Rate.cast_signed(),
                estimated_time: nt.EstimatedTime,
            },
            snap,
        );
    }
}

struct CachedBtDevices {
    devices: Vec<BluetoothBatteryDevice>,
    fetched_at: Option<Instant>,
}

#[derive(Default)]
struct BtNotifyTracker {
    state: BluetoothNotificationState,
    last_generation: u64,
}

#[derive(Default)]
struct SingleFlightPnP {
    in_flight: AtomicBool,
    lock: StdMutex<()>,
    cv: Condvar,
}

impl SingleFlightPnP {
    fn try_begin(&self) -> bool {
        self.in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    fn finish(&self) {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.in_flight.store(false, Ordering::Release);
        self.cv.notify_all();
    }

    fn wait_until_idle(&self, timeout: Duration) -> bool {
        let mut guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let deadline = Instant::now() + timeout;
        while self.in_flight.load(Ordering::Acquire) {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let (next, res) = self
                .cv
                .wait_timeout(guard, rem)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = next;
            if res.timed_out() {
                return !self.in_flight.load(Ordering::Acquire);
            }
        }
        true
    }
}

struct SingleFlightGuard(Arc<SingleFlightPnP>);

impl Drop for SingleFlightGuard {
    fn drop(&mut self) {
        self.0.finish();
    }
}

struct PowerBtInner {
    provider: Arc<dyn BluetoothPnPProvider>,
    cache: Mutex<CachedBtDevices>,
    last_battery: Mutex<Option<BatterySnapshot>>,
    notify_state: Mutex<BtNotifyTracker>,
    bt_tracker: Mutex<BluetoothWatcherTracker>,
    watcher_enabled: AtomicBool,
    restart_attempts: Mutex<u32>,
    single_flight: Arc<SingleFlightPnP>,
    events: Arc<EventQueue<M05Event>>,
}

impl PowerBtInner {
    fn publish_battery_if_changed(&self, snap: &BatterySnapshot) {
        let mut last = self.last_battery.lock();
        if last.as_ref() != Some(snap) {
            *last = Some(snap.clone());
            let _ = self.events.push(M05Event::BatteryChanged(snap.clone()));
        }
    }
}

/// Thread-safe host behind `PowerBtMonitorHandle`.
pub struct PowerBtMonitorHost {
    inner: Arc<PowerBtInner>,
    cancel: Arc<ActorCancel>,
    watcher_abort: Arc<Mutex<Option<AbortHandle>>>,
    dismiss_abort: Mutex<Option<AbortHandle>>,
}

impl Default for PowerBtMonitorHost {
    fn default() -> Self {
        Self::with_provider(Arc::new(Win32BluetoothPnPProvider))
    }
}

impl Drop for PowerBtMonitorHost {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.watcher_abort.lock().take() {
            abort.abort();
        }
        if let Some(abort) = self.dismiss_abort.lock().take() {
            abort.abort();
        }
    }
}

impl PowerBtMonitorHost {
    /// Creates a host backed by [`Win32BluetoothPnPProvider`] bound to `session`'s event queue.
    #[must_use]
    pub fn for_session(session: i64) -> Self {
        Self::with_session_and_provider(session, Arc::new(Win32BluetoothPnPProvider))
    }

    /// Creates a host backed by a custom [`BluetoothPnPProvider`] (used by tests & FFI).
    #[must_use]
    pub fn with_provider(provider: Arc<dyn BluetoothPnPProvider>) -> Self {
        Self::with_session_and_provider(0, provider)
    }

    /// Creates a host with explicit `session` and [`BluetoothPnPProvider`].
    #[must_use]
    pub fn with_session_and_provider(
        session: i64,
        provider: Arc<dyn BluetoothPnPProvider>,
    ) -> Self {
        Self {
            inner: Arc::new(PowerBtInner {
                provider,
                cache: Mutex::new(CachedBtDevices {
                    devices: Vec::new(),
                    fetched_at: None,
                }),
                last_battery: Mutex::new(None),
                notify_state: Mutex::new(BtNotifyTracker::default()),
                bt_tracker: Mutex::new(BluetoothWatcherTracker::new()),
                watcher_enabled: AtomicBool::new(false),
                restart_attempts: Mutex::new(0),
                single_flight: Arc::new(SingleFlightPnP::default()),
                events: acquire_m05_session_queue(session),
            }),
            cancel: Arc::new(ActorCancel::new()),
            watcher_abort: Arc::new(Mutex::new(None)),
            dismiss_abort: Mutex::new(None),
        }
    }

    /// Returns the shared session event queue.
    #[must_use]
    pub fn events(&self) -> &Arc<EventQueue<M05Event>> {
        &self.inner.events
    }

    /// Queries the system battery or a specific/auto Bluetooth device using the 10s BT cache.
    #[must_use]
    pub fn query_battery(&self, device_id: &str) -> BatterySnapshot {
        let sys = sample_system_battery();
        self.inner.publish_battery_if_changed(&sys);
        if device_id.is_empty() {
            return sys;
        }
        let devices = self.snapshot_devices();
        select_battery_source(&sys, device_id, &devices)
    }

    /// Returns the currently cached Bluetooth battery devices (refreshing if empty/stale).
    #[must_use]
    pub fn snapshot_devices(&self) -> Vec<BluetoothBatteryDevice> {
        if let Some(cached) = self.fresh_cached_devices() {
            return cached;
        }
        let _ = self.refresh_devices_blocking(false);
        self.inner.cache.lock().devices.clone()
    }

    fn fresh_cached_devices(&self) -> Option<Vec<BluetoothBatteryDevice>> {
        let guard = self.inner.cache.lock();
        guard
            .fetched_at
            .filter(|ts| ts.elapsed() < BT_CACHE_TTL)
            .map(|_| guard.devices.clone())
    }

    /// Refreshes Bluetooth devices with single-flight coalescing and hard `3s` `PnP` timeout.
    ///
    /// # Errors
    /// Returns [`VnCoreError::TimedOut`] or [`VnCoreError::Failure`] on timeout/runtime failure.
    pub fn refresh_devices_blocking(
        &self,
        force: bool,
    ) -> Result<Vec<BluetoothBatteryDevice>, VnCoreError> {
        if !force && let Some(cached) = self.fresh_cached_devices() {
            return Ok(cached);
        }
        let rt = shared_runtime()?;
        if !self.inner.single_flight.try_begin() {
            return self.wait_coalesced_pnp();
        }
        let sf_guard = SingleFlightGuard(Arc::clone(&self.inner.single_flight));
        let merged = run_pnp_with_timeout(rt, &self.inner, &self.cancel, sf_guard)?;
        let mut guard = self.inner.cache.lock();
        guard.devices.clone_from(&merged);
        guard.devices.shrink_to_fit();
        guard.fetched_at = Some(Instant::now());
        drop(guard);
        let _ = self.inner.events.push(M05Event::BtDevicesUpdated {
            devices: merged.clone(),
        });
        Ok(merged)
    }

    fn wait_coalesced_pnp(&self) -> Result<Vec<BluetoothBatteryDevice>, VnCoreError> {
        if self.inner.single_flight.wait_until_idle(PNP_READ_TIMEOUT)
            && let Some(cached) = self.fresh_cached_devices()
        {
            return Ok(cached);
        }
        Err(VnCoreError::TimedOut(
            "bluetooth PnP enumeration timed out after 3s",
        ))
    }

    /// Schedules a cancel-safe exponential-backoff WinRT `DeviceWatcher` restart + watcher loop.
    pub fn try_schedule_restart(&self) {
        self.inner.watcher_enabled.store(true, Ordering::Release);
        let mut guard = self.watcher_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let inner = Arc::clone(&self.inner);
        let abort_slot = Arc::clone(&self.watcher_abort);
        let handle = rt.spawn(async move {
            run_bt_watcher_actor(inner, cancel, abort_slot).await;
        });
        *guard = Some(handle.abort_handle());
    }

    /// Executes a Bluetooth watcher control or synthetic test command (`0..=6`).
    pub fn watcher_command(&self, op: u32, id: &str, name: &str) -> i64 {
        match op {
            0 => self.stop_watcher(),
            1 => self.start_os_watcher(),
            2 => self.start_synthetic_watcher(),
            3 => self.complete_watcher_enum(),
            4 => self.record_watcher_added(id, name),
            5 => self.record_watcher_removed(id),
            6 => self
                .inner
                .bt_tracker
                .lock()
                .next_restart_delay_ms()
                .and_then(|ms| i64::try_from(ms).ok())
                .unwrap_or(-1),
            _ => i64::from(
                self.inner
                    .bt_tracker
                    .lock()
                    .is_initial_enumeration_complete(),
            ),
        }
    }

    fn stop_watcher(&self) -> i64 {
        self.inner.watcher_enabled.store(false, Ordering::Release);
        if let Some(abort) = self.watcher_abort.lock().take() {
            abort.abort();
        }
        self.inner.bt_tracker.lock().reset(true);
        *self.inner.restart_attempts.lock() = 0;
        0
    }

    fn start_os_watcher(&self) -> i64 {
        self.inner.bt_tracker.lock().reset(false);
        self.try_schedule_restart();
        0
    }

    fn start_synthetic_watcher(&self) -> i64 {
        if let Some(abort) = self.watcher_abort.lock().take() {
            abort.abort();
        }
        self.inner.watcher_enabled.store(true, Ordering::Release);
        self.inner.bt_tracker.lock().reset(true);
        0
    }

    fn complete_watcher_enum(&self) -> i64 {
        if !self.inner.watcher_enabled.load(Ordering::Acquire) {
            return 0;
        }
        self.inner.bt_tracker.lock().on_enumeration_completed();
        *self.inner.restart_attempts.lock() = 0;
        1
    }

    fn record_watcher_added(&self, id: &str, name: &str) -> i64 {
        let mut tracker = self.inner.bt_tracker.lock();
        if self.inner.watcher_enabled.load(Ordering::Acquire)
            && let Some(dev) = tracker.on_added(id, name)
        {
            emit_bt_connection(&self.inner.events, true, dev);
        }
        i64::from(tracker.is_initial_enumeration_complete())
    }

    fn record_watcher_removed(&self, id: &str) -> i64 {
        let mut tracker = self.inner.bt_tracker.lock();
        if self.inner.watcher_enabled.load(Ordering::Acquire)
            && let Some(dev) = tracker.on_removed(id)
        {
            emit_bt_connection(&self.inner.events, false, dev);
        }
        i64::from(tracker.is_initial_enumeration_complete())
    }

    /// Applies one notification state machine command (`0 = TryShow`, `1 = MarkDismissed`, `2 = SetAutoDismissMs`).
    pub fn notification_command(&self, cmd: &BtNotifyCommandInput<'_>) -> (bool, u64) {
        match cmd.op {
            0 => self.try_show_notification(cmd.flags, cmd.auto_dismiss_ms, cmd.device_json),
            1 => self.mark_notification_dismissed(),
            2 => {
                let mut tracker = self.inner.notify_state.lock();
                tracker.state.set_auto_dismiss_ms(cmd.auto_dismiss_ms);
                (tracker.state.is_visible(), tracker.last_generation)
            }
            _ => {
                let tracker = self.inner.notify_state.lock();
                (tracker.state.is_visible(), tracker.last_generation)
            }
        }
    }

    fn try_show_notification(
        &self,
        flags: u32,
        auto_dismiss_ms: u32,
        device_json: &str,
    ) -> (bool, u64) {
        let mut tracker = self.inner.notify_state.lock();
        if auto_dismiss_ms > 0 {
            tracker.state.set_auto_dismiss_ms(auto_dismiss_ms);
        }
        let Some(gen_id) = tracker.state.try_show(BtNotifyShowContext { flags }) else {
            return (false, tracker.last_generation);
        };
        tracker.last_generation = gen_id;
        let delay_ms = tracker.state.auto_dismiss_ms();
        drop(tracker);
        let _ = self.inner.events.push(M05Event::BtNotificationShow {
            generation: gen_id,
            device_json: device_json.to_owned(),
        });
        self.schedule_auto_dismiss(gen_id, delay_ms);
        (true, gen_id)
    }

    fn mark_notification_dismissed(&self) -> (bool, u64) {
        let (was_visible, gen_id) = {
            let mut tracker = self.inner.notify_state.lock();
            let vis = tracker.state.is_visible();
            tracker.state.mark_dismissed();
            (vis, tracker.last_generation)
        };
        if let Some(abort) = self.dismiss_abort.lock().take() {
            abort.abort();
        }
        if was_visible {
            let _ = self
                .inner
                .events
                .push(M05Event::BtNotificationDismiss { generation: gen_id });
        }
        (false, gen_id)
    }

    fn schedule_auto_dismiss(&self, generation: u64, delay_ms: u32) {
        let mut guard = self.dismiss_abort.lock();
        if let Some(prev) = guard.take() {
            prev.abort();
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let inner = Arc::clone(&self.inner);
        let handle = rt.spawn(async move {
            let notifier = cancel.notifier();
            tokio::select! {
                () = notifier.notified() => return,
                () = tokio::time::sleep(Duration::from_millis(u64::from(delay_ms))) => {}
            }
            let expired = {
                let mut tracker = inner.notify_state.lock();
                tracker.state.expire_if_generation(generation)
            };
            if expired {
                let _ = inner
                    .events
                    .push(M05Event::BtNotificationDismiss { generation });
            }
        });
        *guard = Some(handle.abort_handle());
    }
}

fn run_pnp_with_timeout(
    rt: &tokio::runtime::Runtime,
    inner: &Arc<PowerBtInner>,
    cancel: &Arc<ActorCancel>,
    sf_guard: SingleFlightGuard,
) -> Result<Vec<BluetoothBatteryDevice>, VnCoreError> {
    let provider = Arc::clone(&inner.provider);
    let inner_clone = Arc::clone(inner);
    let cancel_clone = Arc::clone(cancel);
    rt.block_on(async move {
        let mut join = tokio::task::spawn_blocking(move || {
            let _guard = sf_guard;
            let res = provider.collect_candidates()?;
            let merged = dedup_merge_bt_devices(&res.0, &res.1);
            let mut cache = inner_clone.cache.lock();
            cache.devices.clone_from(&merged);
            cache.fetched_at = Some(Instant::now());
            Ok::<Vec<BluetoothBatteryDevice>, VnCoreError>(merged)
        });
        let notifier = cancel_clone.notifier();
        tokio::select! {
            () = notifier.notified() => Err(VnCoreError::Cancelled),
            () = tokio::time::sleep(PNP_READ_TIMEOUT) => {
                join.abort();
                Err(VnCoreError::TimedOut("bluetooth PnP enumeration timed out after 3s"))
            }
            joined = &mut join => {
                joined.map_err(|e| VnCoreError::Failure(e.to_string()))?
            }
        }
    })
}

struct WatcherAbortReset(Arc<Mutex<Option<AbortHandle>>>);

impl Drop for WatcherAbortReset {
    fn drop(&mut self) {
        *self.0.lock() = None;
    }
}

fn next_bt_restart_delay(attempts: &Mutex<u32>) -> Option<Duration> {
    let mut guard = attempts.lock();
    if *guard >= MAX_BT_CONSECUTIVE_RESTARTS {
        return None;
    }
    let attempt = i32::try_from(*guard).unwrap_or(i32::MAX);
    *guard += 1;
    Some(Duration::from_millis(compute_bt_restart_delay_ms(attempt)))
}

const BT_HEALTHY_UPTIME_RESET: Duration = Duration::from_secs(30);

fn reset_attempts_if_healthy(attempts: &Mutex<u32>, started_at: Instant, threshold: Duration) {
    if started_at.elapsed() >= threshold {
        *attempts.lock() = 0;
    }
}

async fn run_bt_watcher_actor(
    inner: Arc<PowerBtInner>,
    cancel: Arc<ActorCancel>,
    abort_slot: Arc<Mutex<Option<AbortHandle>>>,
) {
    let _reset = WatcherAbortReset(abort_slot);
    let notifier = cancel.notifier();
    tokio::task::yield_now().await;
    while !cancel.is_cancelled() && inner.watcher_enabled.load(Ordering::Acquire) {
        inner.bt_tracker.lock().reset(false);
        let stopped_notify = Arc::new(tokio::sync::Notify::new());
        if let Some(watcher_guard) = start_bt_device_watcher(&inner, &stopped_notify) {
            let started_at = Instant::now();
            tokio::select! {
                () = notifier.notified() => {
                    drop(watcher_guard);
                    break;
                }
                () = stopped_notify.notified() => {
                    drop(watcher_guard);
                    reset_attempts_if_healthy(&inner.restart_attempts, started_at, BT_HEALTHY_UPTIME_RESET);
                }
            }
        }
        if !inner.watcher_enabled.load(Ordering::Acquire) {
            break;
        }
        let Some(delay) = next_bt_restart_delay(&inner.restart_attempts) else {
            break;
        };
        tokio::select! {
            () = notifier.notified() => break,
            () = tokio::time::sleep(delay) => {}
        }
    }
}

struct WatcherGuard {
    watcher: DeviceWatcher,
    added_tok: Option<i64>,
    updated_tok: Option<i64>,
    removed_tok: Option<i64>,
    enum_tok: Option<i64>,
    stopped_tok: Option<i64>,
}

impl WatcherGuard {
    const fn new(watcher: DeviceWatcher) -> Self {
        Self {
            watcher,
            added_tok: None,
            updated_tok: None,
            removed_tok: None,
            enum_tok: None,
            stopped_tok: None,
        }
    }
}

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        if let Some(tok) = self.added_tok {
            let _ = self.watcher.RemoveAdded(tok);
        }
        if let Some(tok) = self.updated_tok {
            let _ = self.watcher.RemoveUpdated(tok);
        }
        if let Some(tok) = self.removed_tok {
            let _ = self.watcher.RemoveRemoved(tok);
        }
        if let Some(tok) = self.enum_tok {
            let _ = self.watcher.RemoveEnumerationCompleted(tok);
        }
        if let Some(tok) = self.stopped_tok {
            let _ = self.watcher.RemoveStopped(tok);
        }
        let _ = self.watcher.Stop();
    }
}

/// Command input for `PowerBtMonitorHost::notification_command`.
#[derive(Debug, Clone, Copy)]
pub struct BtNotifyCommandInput<'a> {
    /// Operation code (`0 = TryShow`, `1 = MarkDismissed`, `2 = SetAutoDismissMs`).
    pub op: u32,
    /// State bitflags (`bit0..bit4`).
    pub flags: u32,
    /// Auto-dismiss duration in ms (`op == 2`).
    pub auto_dismiss_ms: u32,
    /// Optional UTF-8 JSON descriptor (`op == 0`).
    pub device_json: &'a str,
}

fn emit_bt_connection(events: &EventQueue<M05Event>, connected: bool, dev: ConnectedBtDevice) {
    let _ = events.push(M05Event::BtDeviceConnection {
        connected,
        id: dev.id,
        name: dev.name,
        device_type: dev.device_type as i32,
    });
}

fn create_connected_aep_bt_watcher() -> Option<DeviceWatcher> {
    let aqs = HSTRING::from(
        "System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" \
         AND System.Devices.Aep.IsConnected:=System.StructuredQueryType.Boolean#True",
    );
    DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
        &aqs,
        None,
        DeviceInformationKind::AssociationEndpoint,
    )
    .ok()
}

fn start_bt_device_watcher(
    inner: &Arc<PowerBtInner>,
    stopped_notify: &Arc<tokio::sync::Notify>,
) -> Option<WatcherGuard> {
    let watcher = create_connected_aep_bt_watcher()?;
    let mut guard = WatcherGuard::new(watcher);
    guard.added_tok = Some(attach_watcher_added(&guard.watcher, inner)?);
    guard.updated_tok = Some(attach_watcher_updated(&guard.watcher, inner)?);
    guard.removed_tok = Some(attach_watcher_removed(&guard.watcher, inner)?);
    guard.enum_tok = Some(attach_watcher_enum_completed(&guard.watcher, inner)?);
    guard.stopped_tok = Some(attach_watcher_stopped(
        &guard.watcher,
        &inner.events,
        stopped_notify,
    )?);
    guard.watcher.Start().ok()?;
    Some(guard)
}

fn attach_watcher_added(watcher: &DeviceWatcher, inner: &Arc<PowerBtInner>) -> Option<i64> {
    let st = Arc::clone(inner);
    watcher
        .Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
            move |_, info: Ref<'_, DeviceInformation>| {
                let id = info
                    .as_ref()
                    .and_then(|d| d.Id().ok())
                    .map_or_else(String::new, |s| s.to_string_lossy());
                let name = info
                    .as_ref()
                    .and_then(|d| d.Name().ok())
                    .map_or_else(String::new, |s| s.to_string_lossy());
                let _ = st.events.push(M05Event::BtWatcherEvent {
                    event: "added",
                    id: id.clone(),
                });
                if st.watcher_enabled.load(Ordering::Acquire)
                    && let Some(dev) = st.bt_tracker.lock().on_added(&id, &name)
                {
                    emit_bt_connection(&st.events, true, dev);
                }
                Ok(())
            },
        ))
        .ok()
}

fn read_update_bool(upd: &DeviceInformationUpdate, key: &str) -> Option<bool> {
    let val = upd.Properties().ok()?.Lookup(&HSTRING::from(key)).ok()?;
    val.cast::<IPropertyValue>().ok()?.GetBoolean().ok()
}

fn read_update_string(upd: &DeviceInformationUpdate, key: &str) -> Option<String> {
    let val = upd.Properties().ok()?.Lookup(&HSTRING::from(key)).ok()?;
    val.cast::<IPropertyValue>()
        .ok()?
        .GetString()
        .ok()
        .map(|s| s.to_string_lossy())
}

fn attach_watcher_updated(watcher: &DeviceWatcher, inner: &Arc<PowerBtInner>) -> Option<i64> {
    let st = Arc::clone(inner);
    watcher
        .Updated(
            &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(
                move |_, upd: Ref<'_, DeviceInformationUpdate>| {
                    let Some(d) = upd.as_ref() else {
                        return Ok(());
                    };
                    let id = d
                        .Id()
                        .ok()
                        .map_or_else(String::new, |s| s.to_string_lossy());
                    let is_conn = read_update_bool(d, "System.Devices.Aep.IsConnected");
                    let disp = read_update_string(d, "System.ItemNameDisplay");
                    if st.watcher_enabled.load(Ordering::Acquire)
                        && let Some((conn, dev)) =
                            st.bt_tracker
                                .lock()
                                .on_updated(&id, is_conn, disp.as_deref())
                    {
                        emit_bt_connection(&st.events, conn, dev);
                    }
                    Ok(())
                },
            ),
        )
        .ok()
}

fn attach_watcher_removed(watcher: &DeviceWatcher, inner: &Arc<PowerBtInner>) -> Option<i64> {
    let st = Arc::clone(inner);
    watcher
        .Removed(
            &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(
                move |_, upd: Ref<'_, DeviceInformationUpdate>| {
                    let id = upd
                        .as_ref()
                        .and_then(|d| d.Id().ok())
                        .map_or_else(String::new, |s| s.to_string_lossy());
                    let _ = st.events.push(M05Event::BtWatcherEvent {
                        event: "removed",
                        id: id.clone(),
                    });
                    if st.watcher_enabled.load(Ordering::Acquire)
                        && let Some(dev) = st.bt_tracker.lock().on_removed(&id)
                    {
                        emit_bt_connection(&st.events, false, dev);
                    }
                    Ok(())
                },
            ),
        )
        .ok()
}

fn attach_watcher_enum_completed(
    watcher: &DeviceWatcher,
    inner: &Arc<PowerBtInner>,
) -> Option<i64> {
    let st = Arc::clone(inner);
    watcher
        .EnumerationCompleted(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(
            move |_, _| {
                if st.watcher_enabled.load(Ordering::Acquire) {
                    st.bt_tracker.lock().on_enumeration_completed();
                    *st.restart_attempts.lock() = 0;
                }
                Ok(())
            },
        ))
        .ok()
}

fn attach_watcher_stopped(
    watcher: &DeviceWatcher,
    events: &Arc<EventQueue<M05Event>>,
    stopped_notify: &Arc<tokio::sync::Notify>,
) -> Option<i64> {
    let ev = Arc::clone(events);
    let stop_n = Arc::clone(stopped_notify);
    watcher
        .Stopped(&TypedEventHandler::<DeviceWatcher, IInspectable>::new(
            move |_, _| {
                let _ = ev.push(M05Event::BtWatcherEvent {
                    event: "stopped",
                    id: String::new(),
                });
                stop_n.notify_waiters();
                Ok(())
            },
        ))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn battery_events_suppress_identical_consecutive_snapshots() {
        let host = PowerBtMonitorHost::default();
        let s1 = BatterySnapshot {
            percentage: 80,
            ..BatterySnapshot::default()
        };
        host.inner.publish_battery_if_changed(&s1);
        host.inner.publish_battery_if_changed(&s1);
        let mut drained = Vec::new();
        assert_eq!(host.events().drain_into(&mut drained, 8), 1);

        let mut s2 = s1;
        s2.percentage = 79;
        host.inner.publish_battery_if_changed(&s2);
        assert_eq!(host.events().drain_into(&mut drained, 8), 1);
    }
}
