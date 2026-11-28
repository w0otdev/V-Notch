//! Win32 battery, `CfgMgr32` `PnP` Bluetooth battery, and WinRT `DeviceWatcher` OS host.

use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::task::AbortHandle;
use vnotch_core::VnCoreError;
use vnotch_core::power::{
    BatterySnapshot, BluetoothBatteryDevice, BluetoothNotificationState, BtNotifyShowContext,
    MAX_BT_CONSECUTIVE_RESTARTS, NtBatteryStateInput, RawBtBatteryCandidate,
    SystemPowerStatusInput, apply_nt_battery_state, apply_system_power_status,
    compute_bt_restart_delay_ms, dedup_merge_bt_devices, select_battery_source,
};
use windows::Devices::Enumeration::{DeviceInformation, DeviceWatcher};
use windows::core::HSTRING;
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

use super::{ActorCancel, from_wide_z, shared_runtime, to_wide_null};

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
        let mut candidates = Vec::with_capacity(all_ids.len());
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

/// Thread-safe host behind `PowerBtMonitorHandle`.
pub struct PowerBtMonitorHost {
    provider: Arc<dyn BluetoothPnPProvider>,
    cache: Mutex<CachedBtDevices>,
    notify_state: Mutex<BtNotifyTracker>,
    restart_attempts: Mutex<u32>,
    cancel: Arc<ActorCancel>,
    watcher_abort: Mutex<Option<AbortHandle>>,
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
    }
}

impl PowerBtMonitorHost {
    /// Creates a host backed by a custom [`BluetoothPnPProvider`] (used by tests & FFI).
    #[must_use]
    pub fn with_provider(provider: Arc<dyn BluetoothPnPProvider>) -> Self {
        Self {
            provider,
            cache: Mutex::new(CachedBtDevices {
                devices: Vec::new(),
                fetched_at: None,
            }),
            notify_state: Mutex::new(BtNotifyTracker::default()),
            restart_attempts: Mutex::new(0),
            cancel: Arc::new(ActorCancel::new()),
            watcher_abort: Mutex::new(None),
        }
    }

    /// Queries the system battery or a specific/auto Bluetooth device using the 10s BT cache.
    #[must_use]
    pub fn query_battery(&self, device_id: &str) -> BatterySnapshot {
        let sys = sample_system_battery();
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
        self.cache.lock().devices.clone()
    }

    fn fresh_cached_devices(&self) -> Option<Vec<BluetoothBatteryDevice>> {
        let guard = self.cache.lock();
        guard
            .fetched_at
            .filter(|ts| ts.elapsed() < BT_CACHE_TTL)
            .map(|_| guard.devices.clone())
    }

    /// Refreshes Bluetooth devices with a hard `3s` `PnP` timeout so stalling drivers never block callers.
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
        let res = run_pnp_with_timeout(rt, &self.provider, &self.cancel)?;
        let merged = dedup_merge_bt_devices(&res.0, &res.1);
        let mut guard = self.cache.lock();
        guard.devices.clone_from(&merged);
        guard.fetched_at = Some(Instant::now());
        Ok(merged)
    }

    /// Schedules a cancel-safe exponential-backoff WinRT `DeviceWatcher` restart loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.watcher_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Some(attempt) = self.next_restart_attempt() else {
            return;
        };
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let delay = Duration::from_millis(compute_bt_restart_delay_ms(attempt));
        let cancel = Arc::clone(&self.cancel);
        let handle = rt.spawn(async move {
            let notifier = cancel.notifier();
            tokio::select! {
                () = notifier.notified() => return,
                () = tokio::time::sleep(delay) => {}
            }
            if !cancel.is_cancelled() {
                let _ = try_create_bluetooth_device_watcher();
            }
        });
        *guard = Some(handle.abort_handle());
    }

    fn next_restart_attempt(&self) -> Option<i32> {
        let mut attempts = self.restart_attempts.lock();
        if *attempts >= MAX_BT_CONSECUTIVE_RESTARTS {
            return None;
        }
        let cur = i32::try_from(*attempts).unwrap_or(i32::MAX);
        *attempts += 1;
        Some(cur)
    }

    /// Applies one notification state machine command (`0 = try_show`, `1 = expire`, `2 = dismiss`).
    pub fn notification_command(&self, op: u32, flags: u32, auto_dismiss_ms: u32) -> (bool, u64) {
        let mut tracker = self.notify_state.lock();
        match op {
            0 => {
                if auto_dismiss_ms > 0 {
                    tracker.state.set_auto_dismiss_ms(auto_dismiss_ms);
                }
                if let Some(gen_id) = tracker.state.try_show(BtNotifyShowContext { flags }) {
                    tracker.last_generation = gen_id;
                    (true, gen_id)
                } else {
                    (false, tracker.last_generation)
                }
            }
            1 => {
                let expired = tracker
                    .state
                    .expire_if_generation(u64::from(auto_dismiss_ms));
                (expired, tracker.last_generation)
            }
            2 => {
                tracker.state.mark_dismissed();
                (true, tracker.last_generation)
            }
            _ => (tracker.state.is_visible(), tracker.last_generation),
        }
    }
}

fn run_pnp_with_timeout(
    rt: &tokio::runtime::Runtime,
    provider: &Arc<dyn BluetoothPnPProvider>,
    cancel: &Arc<ActorCancel>,
) -> Result<(Vec<String>, Vec<RawBtBatteryCandidate>), VnCoreError> {
    let provider = Arc::clone(provider);
    let cancel = Arc::clone(cancel);
    rt.block_on(async move {
        let mut join = tokio::task::spawn_blocking(move || provider.collect_candidates());
        let notifier = cancel.notifier();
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

fn try_create_bluetooth_device_watcher() -> Option<DeviceWatcher> {
    let aqs =
        HSTRING::from("System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\"");
    DeviceInformation::CreateWatcherAqsFilter(&aqs).ok()
}
