//! Frozen ABI 2.1 shims for Battery, Bluetooth, Privacy, Process Snapshot, Recorders, and `MicProbe`.

use std::collections::HashMap;
use std::ptr;

use parking_lot::Mutex;
use vnotch_core::power::{
    BatterySnapshot, NtBatteryStateInput, SystemPowerStatusInput, apply_nt_battery_state,
    apply_system_power_status, detect_bluetooth_device_type, extract_bluetooth_name_start_utf16,
    parse_bluetooth_battery_percentage,
};
use vnotch_core::privacy::{
    ActiveAppItem, MicGateInput, bandicam_is_supported_output_path, evaluate_mic_gate,
    ffmpeg_is_screen_capture_command, has_min_active_duration, is_ignored_mic_process,
    merge_active_apps, normalize_app_name_slice_utf16,
};

use super::{
    fill_fixed_u16, read_utf16_arg, read_utf16_units, write_unaligned_out, write_utf16_out,
};
use crate::abi::{VnStatus, ffi_guard};
use crate::handles::{HandleRegistry, ImmortalRegistry};
use crate::sys::m05::{
    MicProbeHost, PowerBtMonitorHost, PrivacyConsentCacheHost, contains_consumer_icase,
    read_process_command_line, sample_system_battery, take_process_snapshot,
};

/// Packed legacy `VnSystemPowerStatus` (`sizeof == 12`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnSystemPowerStatus {
    /// Win32 `ACLineStatus`.
    pub ac_line_status: u8,
    /// Win32 `BatteryFlag`.
    pub battery_flag: u8,
    /// Win32 `BatteryLifePercent`.
    pub battery_life_percent: u8,
    /// Win32 `SystemStatusFlag`.
    pub system_status_flag: u8,
    /// Win32 `BatteryLifeTime`.
    pub battery_life_time: i32,
    /// Win32 `BatteryFullLifeTime`.
    pub battery_full_life_time: i32,
}

const _: () = assert!(size_of::<VnSystemPowerStatus>() == 12);

/// Packed legacy `VnSystemBatteryState` (`sizeof == 32`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnSystemBatteryState {
    /// Win32 `AcOnLine`.
    pub ac_on_line: u8,
    /// Win32 `BatteryPresent`.
    pub battery_present: u8,
    /// Win32 `Charging`.
    pub charging: u8,
    /// Win32 `Discharging`.
    pub discharging: u8,
    /// Win32 `Spare1[0..4]`.
    pub spare1: [u8; 4],
    /// Win32 `MaxCapacity`.
    pub max_capacity: u32,
    /// Win32 `RemainingCapacity`.
    pub remaining_capacity: u32,
    /// Win32 `Rate`.
    pub rate: i32,
    /// Win32 `EstimatedTime`.
    pub estimated_time: u32,
    /// Win32 `DefaultAlert1`.
    pub default_alert1: u32,
    /// Win32 `DefaultAlert2`.
    pub default_alert2: u32,
}

const _: () = assert!(size_of::<VnSystemBatteryState>() == 32);

/// Packed legacy `VnBatteryStateOut` (`sizeof == 21`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnBatteryStateOut {
    /// Battery percentage `[0, 100]` or `-1`.
    pub percentage: i32,
    /// Charging flag.
    pub is_charging: u8,
    /// Plugged-in flag.
    pub is_plugged_in: u8,
    /// Battery-saver flag.
    pub is_battery_saver: u8,
    /// Battery-present flag.
    pub has_battery: u8,
    /// Remaining minutes or `-1`.
    pub remaining_minutes: i32,
    /// Rate in watts.
    pub power_watts: f64,
    /// Rate-available flag.
    pub has_power_rate: u8,
}

const _: () = assert!(size_of::<VnBatteryStateOut>() == 21);

/// Packed legacy `VnCoreBtBatteryDevice` (`sizeof == 1554`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnCoreBtBatteryDevice {
    /// Battery percentage `[0, 100]`.
    pub percentage: i32,
    /// Connected flag.
    pub is_connected: u8,
    /// Reserved alignment byte.
    pub reserved: u8,
    /// UTF-16 ID length.
    pub id_len: u16,
    /// UTF-16 name length.
    pub name_len: u16,
    /// Fixed UTF-16 ID buffer.
    pub id: [u16; 260],
    /// Fixed UTF-16 name buffer.
    pub name: [u16; 512],
}

const _: () = assert!(size_of::<VnCoreBtBatteryDevice>() == 1554);

/// Packed legacy `VnActiveAppSlice` (`sizeof == 16`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnActiveAppSlice {
    /// Offset in char pool.
    pub name_offset: i32,
    /// UTF-16 length in char pool.
    pub name_len: i32,
    /// Start FILETIME.
    pub last_start_file_time: i64,
}

const _: () = assert!(size_of::<VnActiveAppSlice>() == 16);

/// Packed legacy `VnProcessEntry` (`sizeof == 528`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct VnProcessEntry {
    /// Process ID.
    pub process_id: u32,
    /// Parent process ID.
    pub parent_process_id: u32,
    /// UTF-16 executable filename.
    pub executable_file: [u16; 260],
}

const _: () = assert!(size_of::<VnProcessEntry>() == 528);

fn snapshot_from_legacy(o: VnBatteryStateOut) -> BatterySnapshot {
    BatterySnapshot {
        device_id: String::new(),
        device_name: String::new(),
        percentage: o.percentage,
        is_charging: o.is_charging != 0,
        is_plugged_in: o.is_plugged_in != 0,
        is_battery_saver: o.is_battery_saver != 0,
        has_battery: o.has_battery != 0,
        remaining_minutes: o.remaining_minutes,
        power_watts: o.power_watts,
        has_power_rate: o.has_power_rate != 0,
    }
}

fn legacy_from_snapshot(s: &BatterySnapshot) -> VnBatteryStateOut {
    VnBatteryStateOut {
        percentage: s.percentage,
        is_charging: u8::from(s.is_charging),
        is_plugged_in: u8::from(s.is_plugged_in),
        is_battery_saver: u8::from(s.is_battery_saver),
        has_battery: u8::from(s.has_battery),
        remaining_minutes: s.remaining_minutes,
        power_watts: s.power_watts,
        has_power_rate: u8::from(s.has_power_rate),
    }
}

struct LegacyConsumers {
    procs: Vec<(u32, String)>,
}

struct LegacyMicProbe {
    host: MicProbeHost,
    pids: Mutex<Vec<u32>>,
}

static LEGACY_CONSUMERS: HandleRegistry<LegacyConsumers> = HandleRegistry::new();
static LEGACY_CONSENT_CACHES: HandleRegistry<PrivacyConsentCacheHost> = HandleRegistry::new();
static LEGACY_PKG_CACHE: Mutex<Option<HashMap<u32, (String, i64)>>> = Mutex::new(None);
static LEGACY_MIC_PROBES: ImmortalRegistry<LegacyMicProbe> = ImmortalRegistry::new();

/// Legacy `vn_battery_apply_system_power_status`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates pointers and uses unaligned read/write inside ffi_guard"
)]
pub extern "system" fn vn_battery_apply_system_power_status(
    status: *const VnSystemPowerStatus,
    io_state: *mut VnBatteryStateOut,
) -> i32 {
    ffi_guard(|| {
        if status.is_null() || io_state.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller passed non-null legacy structs; `read_unaligned` handles `Pack = 1`.
        let st = unsafe { ptr::read_unaligned(status) };
        // SAFETY: Caller passed non-null `io_state`; `read_unaligned` handles `Pack = 1`.
        let mut snap = snapshot_from_legacy(unsafe { ptr::read_unaligned(io_state) });
        apply_system_power_status(
            SystemPowerStatusInput {
                ac_line_status: st.ac_line_status,
                battery_flag: st.battery_flag,
                battery_life_percent: st.battery_life_percent,
                system_status_flag: st.system_status_flag,
                battery_life_time: st.battery_life_time,
                battery_full_life_time: st.battery_full_life_time,
            },
            &mut snap,
        );
        // SAFETY: `io_state` is non-null.
        unsafe { write_unaligned_out(io_state, legacy_from_snapshot(&snap)) }
    })
}

/// Legacy `vn_battery_apply_nt_battery_state`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates pointers and uses unaligned read/write inside ffi_guard"
)]
pub extern "system" fn vn_battery_apply_nt_battery_state(
    state: *const VnSystemBatteryState,
    io_state: *mut VnBatteryStateOut,
) -> i32 {
    ffi_guard(|| {
        if state.is_null() || io_state.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `state` is non-null.
        let st = unsafe { ptr::read_unaligned(state) };
        // SAFETY: `io_state` is non-null.
        let mut snap = snapshot_from_legacy(unsafe { ptr::read_unaligned(io_state) });
        apply_nt_battery_state(
            NtBatteryStateInput {
                ac_on_line: st.ac_on_line != 0,
                battery_present: st.battery_present != 0,
                charging: st.charging != 0,
                max_capacity: st.max_capacity,
                remaining_capacity: st.remaining_capacity,
                rate: st.rate,
                estimated_time: st.estimated_time,
            },
            &mut snap,
        );
        // SAFETY: `io_state` is non-null.
        unsafe { write_unaligned_out(io_state, legacy_from_snapshot(&snap)) }
    })
}

/// Legacy `vn_battery_query_all`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output pointer before unaligned write inside ffi_guard"
)]
pub extern "system" fn vn_battery_query_all(out_state: *mut VnBatteryStateOut) -> i32 {
    ffi_guard(|| {
        let snap = sample_system_battery();
        // SAFETY: `write_unaligned_out` validates non-null `out_state`.
        unsafe { write_unaligned_out(out_state, legacy_from_snapshot(&snap)) }
    })
}

/// Legacy `vn_bluetooth_monitor_detect_device_type`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 slice and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_bluetooth_monitor_detect_device_type(
    name_ptr: *const u16,
    name_len: i32,
    out_type: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_type.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_arg` validates `name_len` and nullness.
        let name = unsafe { read_utf16_arg(name_ptr, name_len) }?;
        let dev_type = detect_bluetooth_device_type(&name) as i32;
        // SAFETY: `out_type` is non-null.
        unsafe { write_unaligned_out(out_type, dev_type) }
    })
}

/// Legacy `vn_bluetooth_monitor_extract_name_start`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 slice and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_bluetooth_monitor_extract_name_start(
    id_ptr: *const u16,
    id_len: i32,
    out_start: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_start.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_units` validates length and nullness.
        let units = unsafe { read_utf16_units(id_ptr, id_len) }?;
        let start = i32::try_from(extract_bluetooth_name_start_utf16(&units))
            .map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_start` is non-null.
        unsafe { write_unaligned_out(out_start, start) }
    })
}

/// Legacy `vn_bluetooth_battery_parse_percentage`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates byte slice and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_bluetooth_battery_parse_percentage(
    buf: *const u8,
    len: i32,
    out_percentage: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let len_usize = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
        if (len_usize > 0 && buf.is_null()) || out_percentage.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let slice = if len_usize == 0 {
            &[]
        } else {
            // SAFETY: `buf` is non-null and valid for `len_usize` bytes.
            unsafe { std::slice::from_raw_parts(buf, len_usize) }
        };
        let pct = parse_bluetooth_battery_percentage(slice);
        // SAFETY: `out_percentage` is non-null.
        unsafe { write_unaligned_out(out_percentage, pct) }
    })
}

/// Legacy `vn_bluetooth_battery_read_devices`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output buffer and count pointers inside ffi_guard"
)]
pub extern "system" fn vn_bluetooth_battery_read_devices(
    out_devices: *mut VnCoreBtBatteryDevice,
    cap: i32,
    out_total_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let cap_usize = usize::try_from(cap).map_err(|_| VnStatus::InvalidArg)?;
        if (cap_usize > 0 && out_devices.is_null()) || out_total_count.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PowerBtMonitorHost::default();
        let devices = host
            .refresh_devices_blocking(false)
            .map_err(|e| VnStatus::from(&e))?;
        let total = i32::try_from(devices.len()).unwrap_or(i32::MAX);
        // SAFETY: `out_total_count` is non-null.
        unsafe { write_unaligned_out(out_total_count, total) }?;
        let write_count = cap_usize.min(devices.len());
        for (idx, dev) in devices.iter().take(write_count).enumerate() {
            let mut id_buf = [0u16; 260];
            let mut name_buf = [0u16; 512];
            let id_len = u16::try_from(fill_fixed_u16(&dev.id, &mut id_buf)).unwrap_or(260);
            let name_len = u16::try_from(fill_fixed_u16(&dev.name, &mut name_buf)).unwrap_or(512);
            let item = VnCoreBtBatteryDevice {
                percentage: dev.percentage,
                is_connected: u8::from(dev.is_connected),
                reserved: 0,
                id_len,
                name_len,
                id: id_buf,
                name: name_buf,
            };
            // SAFETY: `idx < cap` and `out_devices` is non-null.
            unsafe { ptr::write_unaligned(out_devices.add(idx), item) };
        }
        if total > cap && !out_devices.is_null() {
            return Err(VnStatus::BufferTooSmall);
        }
        Ok(())
    })
}

/// Legacy `vn_privacy_indicator_has_min_active_duration`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output byte pointer inside ffi_guard"
)]
pub extern "system" fn vn_privacy_indicator_has_min_active_duration(
    start_file_time: i64,
    utc_now_ticks: i64,
    minimum_ticks: i64,
    out_active: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let active = has_min_active_duration(start_file_time, utc_now_ticks, minimum_ticks);
        // SAFETY: `write_unaligned_out` validates non-null `out_active`.
        unsafe { write_unaligned_out(out_active, u8::from(active)) }
    })
}

/// Legacy `vn_privacy_indicator_is_ignored_mic_process`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 slice and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_privacy_indicator_is_ignored_mic_process(
    process_name: *const u16,
    process_name_len: i32,
    out_ignored: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_ignored.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_arg` checks length and nullness.
        let name = unsafe { read_utf16_arg(process_name, process_name_len) }?;
        let ignored = is_ignored_mic_process(&name);
        // SAFETY: `out_ignored` is non-null.
        unsafe { write_unaligned_out(out_ignored, u8::from(ignored)) }
    })
}

/// Legacy `vn_privacy_indicator_normalize_app_name_slice`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 slice and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_privacy_indicator_normalize_app_name_slice(
    raw: *const u16,
    raw_len: i32,
    out_start: *mut i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_start.is_null() || out_len.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_units` checks length and nullness.
        let units = unsafe { read_utf16_units(raw, raw_len) }?;
        let (start, len) = normalize_app_name_slice_utf16(&units);
        let start_i32 = i32::try_from(start).map_err(|_| VnStatus::LimitExceeded)?;
        let len_i32 = i32::try_from(len).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: Output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_start, start_i32)?;
            write_unaligned_out(out_len, len_i32)
        }
    })
}

/// Legacy `vn_privacy_indicator_evaluate_mic_gate`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_privacy_indicator_evaluate_mic_gate(
    has_candidate: u8,
    has_active_session: u8,
    peak_level: f32,
    signal_threshold: f32,
    hold_duration_ticks: i64,
    utc_now_ticks: i64,
    inout_last_signal_utc_ticks: *mut i64,
    out_active: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if inout_last_signal_utc_ticks.is_null() || out_active.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `inout_last_signal_utc_ticks` is non-null.
        let mut last_ticks = unsafe { ptr::read_unaligned(inout_last_signal_utc_ticks) };
        let active = evaluate_mic_gate(
            MicGateInput {
                has_candidate: has_candidate != 0,
                has_active_session: has_active_session != 0,
                peak_level,
                signal_threshold,
                hold_duration_ticks,
                utc_now_ticks,
            },
            &mut last_ticks,
        );
        // SAFETY: Both output pointers are verified non-null.
        unsafe {
            write_unaligned_out(inout_last_signal_utc_ticks, last_ticks)?;
            write_unaligned_out(out_active, u8::from(active))
        }
    })
}

/// Legacy `vn_privacy_indicator_merge_active_apps`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_privacy_indicator_merge_active_apps(
    items: *const VnActiveAppSlice,
    item_count: i32,
    char_pool: *const u16,
    char_pool_len: i32,
    sort_by_name: u8,
    out_indices: *mut i32,
    out_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let count_u = usize::try_from(item_count).map_err(|_| VnStatus::InvalidArg)?;
        if char_pool_len < 0
            || out_cap < 0
            || (count_u > 0 && items.is_null())
            || (out_cap > 0 && out_indices.is_null())
            || out_count.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_units` checks `char_pool_len` and nullness.
        let pool = unsafe { read_utf16_units(char_pool, char_pool_len) }?;
        // SAFETY: `items` verified non-null for `count_u` elements.
        let (names, starts) = unsafe { read_active_app_slices(items, count_u, &pool) }?;
        let active: Vec<ActiveAppItem<'_>> = names
            .iter()
            .zip(starts)
            .map(|(n, ts)| ActiveAppItem {
                name: n.as_str(),
                last_start_file_time: ts,
            })
            .collect();
        let kept = merge_active_apps(&active, sort_by_name != 0);
        let kept_len = i32::try_from(kept.len()).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_count` verified non-null.
        unsafe { write_unaligned_out(out_count, kept_len) }?;
        if out_cap < kept_len {
            return Err(VnStatus::BufferTooSmall);
        }
        for (dst_i, idx) in kept.into_iter().enumerate() {
            let val = i32::try_from(idx).map_err(|_| VnStatus::LimitExceeded)?;
            // SAFETY: `dst_i < out_cap` and `out_indices` verified non-null.
            unsafe { ptr::write_unaligned(out_indices.add(dst_i), val) };
        }
        Ok(())
    })
}

unsafe fn read_active_app_slices(
    items: *const VnActiveAppSlice,
    count: usize,
    pool: &[u16],
) -> Result<(Vec<String>, Vec<i64>), VnStatus> {
    let mut names = Vec::with_capacity(count);
    let mut starts = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: Caller guarantees `items` spans `count` readable `VnActiveAppSlice` entries.
        let s = unsafe { ptr::read_unaligned(items.add(i)) };
        let start = usize::try_from(s.name_offset).map_err(|_| VnStatus::InvalidArg)?;
        let len = usize::try_from(s.name_len).map_err(|_| VnStatus::InvalidArg)?;
        let end = start.checked_add(len).ok_or(VnStatus::InvalidArg)?;
        if end > pool.len() {
            return Err(VnStatus::InvalidArg);
        }
        names.push(String::from_utf16_lossy(&pool[start..end]));
        starts.push(s.last_start_file_time);
    }
    Ok((names, starts))
}

/// Legacy `vn_privacy_consumers_create`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates pointers and handles inside ffi_guard"
)]
pub extern "system" fn vn_privacy_consumers_create(
    entries: *const VnProcessEntry,
    count: i32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        let count_u = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
        if (count_u > 0 && entries.is_null()) || out_handle.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mut procs = Vec::with_capacity(count_u);
        for i in 0..count_u {
            // SAFETY: `i < count` within caller slice.
            let e = unsafe { ptr::read_unaligned(entries.add(i)) };
            let exe_buf = e.executable_file;
            let name = crate::sys::m05::from_wide_z(&exe_buf);
            procs.push((e.process_id, name));
        }
        let handle = LEGACY_CONSUMERS
            .insert(LegacyConsumers { procs })
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` verified non-null.
        unsafe { write_unaligned_out(out_handle, handle) }
    })
}

/// Legacy `vn_privacy_consumers_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_privacy_consumers_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if LEGACY_CONSUMERS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Legacy `vn_privacy_consumers_match`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates pointers and UTF-16 slice inside ffi_guard"
)]
pub extern "system" fn vn_privacy_consumers_match(
    handle: i64,
    raw: *const u16,
    length: i32,
    pid: u32,
    out_match: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let host = LEGACY_CONSUMERS
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        if out_match.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_arg` validates length and nullness.
        let raw_str = unsafe { read_utf16_arg(raw, length) }?;
        let matched = host.procs.iter().any(|(p, exe)| {
            (pid != 0 && *p == pid)
                || (!raw_str.is_empty() && contains_consumer_icase(exe, &raw_str))
        });
        // SAFETY: `out_match` verified non-null.
        unsafe { write_unaligned_out(out_match, u8::from(matched)) }
    })
}

/// Legacy `vn_privacy_consent_cache_create`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output handle pointer inside ffi_guard"
)]
pub extern "system" fn vn_privacy_consent_cache_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = LEGACY_CONSENT_CACHES
            .insert(PrivacyConsentCacheHost::new())
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` verified non-null.
        unsafe { write_unaligned_out(out_handle, handle) }
    })
}

/// Legacy `vn_privacy_consent_cache_close`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_privacy_consent_cache_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if LEGACY_CONSENT_CACHES.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Legacy `vn_privacy_consent_cache_refresh`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_privacy_consent_cache_refresh(handle: i64, changed: u8) -> i32 {
    ffi_guard(|| {
        let cache = LEGACY_CONSENT_CACHES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        if changed != 0 {
            cache.mark_dirty();
        }
        let _ = cache.check_and_rearm();
        Ok(())
    })
}

/// Legacy `vn_privacy_consumers_cache_package`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_privacy_consumers_cache_package(
    pid: u32,
    family: *const u16,
    length: i32,
    expires: i64,
    now: i64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_utf16_arg` validates length and nullness.
        let fam = unsafe { read_utf16_arg(family, length) }?;
        let mut guard = LEGACY_PKG_CACHE.lock();
        let map = guard.get_or_insert_with(HashMap::new);
        if now >= expires {
            map.remove(&pid);
        } else {
            map.insert(pid, (fam, expires));
        }
        Ok(())
    })
}

/// Legacy `vn_privacy_consumers_query_package_cache`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output pointers inside ffi_guard"
)]
pub extern "system" fn vn_privacy_consumers_query_package_cache(
    pid: u32,
    out_count: *mut i32,
    out_contains: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_count.is_null() || out_contains.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let guard = LEGACY_PKG_CACHE.lock();
        let (count, contains) = guard.as_ref().map_or((0, false), |m| {
            (
                i32::try_from(m.len()).unwrap_or(i32::MAX),
                m.contains_key(&pid),
            )
        });
        // SAFETY: Both output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_count, count)?;
            write_unaligned_out(out_contains, u8::from(contains))
        }
    })
}

/// Legacy `vn_privacy_consumers_clear_package_cache`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_privacy_consumers_clear_package_cache() -> i32 {
    ffi_guard(|| {
        if let Some(map) = LEGACY_PKG_CACHE.lock().as_mut() {
            map.clear();
        }
        Ok(())
    })
}

/// Legacy `vn_privproc_matches_exe_name`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 pointers inside ffi_guard"
)]
pub extern "system" fn vn_privproc_matches_exe_name(
    entry_exe_file: *const u16,
    exe_name: *const u16,
    exe_name_len: i32,
    out_matches: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if entry_exe_file.is_null() || out_matches.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `entry_exe_file` is a fixed 260-char Win32 entry field.
        let entry = unsafe { read_utf16_units(entry_exe_file, 260) }?;
        let entry_str = crate::sys::m05::from_wide_z(&entry);
        // SAFETY: `read_utf16_arg` validates `exe_name_len` and nullness.
        let expected = unsafe { read_utf16_arg(exe_name, exe_name_len) }?;
        let matches = !expected.is_empty() && entry_str.eq_ignore_ascii_case(&expected);
        // SAFETY: `out_matches` verified non-null.
        unsafe { write_unaligned_out(out_matches, u8::from(matches)) }
    })
}

/// Legacy `vn_privproc_contains_consumer`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen ABI 2.1 shim signature required by M05_PowerPrivacyNotifyBaselineTests.cs until Gate C"
)]
pub extern "system" fn vn_privproc_contains_consumer(
    entries: *const VnProcessEntry,
    count: i32,
    consumer: *const u16,
    length: i32,
    _package: u8,
    out_running: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let count_u = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
        if (count_u > 0 && entries.is_null()) || out_running.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_arg` validates `length` and nullness.
        let needle = unsafe { read_utf16_arg(consumer, length) }?;
        let mut running = false;
        for i in 0..count_u {
            // SAFETY: `i < count` within caller slice.
            let e = unsafe { ptr::read_unaligned(entries.add(i)) };
            let exe_buf = e.executable_file;
            let exe = crate::sys::m05::from_wide_z(&exe_buf);
            if contains_consumer_icase(&exe, &needle) {
                running = true;
                break;
            }
        }
        // SAFETY: `out_running` verified non-null.
        unsafe { write_unaligned_out(out_running, u8::from(running)) }
    })
}

/// Legacy `vn_process_snapshot`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates buffer and count pointers inside ffi_guard"
)]
pub extern "system" fn vn_process_snapshot(
    buffer: *mut VnProcessEntry,
    capacity: i32,
    out_written: *mut i32,
    out_total: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let cap_u = usize::try_from(capacity).map_err(|_| VnStatus::InvalidArg)?;
        if (cap_u > 0 && buffer.is_null()) || out_written.is_null() || out_total.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let procs = take_process_snapshot();
        let total = i32::try_from(procs.len()).unwrap_or(i32::MAX);
        let written_usize = cap_u.min(procs.len());
        let written = i32::try_from(written_usize).unwrap_or(0);
        for (idx, p) in procs.iter().take(written_usize).enumerate() {
            let mut exe_buf = [0u16; 260];
            let _ = fill_fixed_u16(&p.exe_name, &mut exe_buf);
            let item = VnProcessEntry {
                process_id: p.pid,
                parent_process_id: 0,
                executable_file: exe_buf,
            };
            // SAFETY: `idx < capacity` and `buffer` verified non-null.
            unsafe { ptr::write_unaligned(buffer.add(idx), item) };
        }
        // SAFETY: Output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_written, written)?;
            write_unaligned_out(out_total, total)
        }
    })
}

/// Legacy `vn_bandicam_is_supported_output_path`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 slice and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_bandicam_is_supported_output_path(
    path_ptr: *const u16,
    path_len: i32,
    out_supported: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_supported.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_arg` validates length and nullness.
        let path = unsafe { read_utf16_arg(path_ptr, path_len) }?;
        let ok = bandicam_is_supported_output_path(&path);
        // SAFETY: `out_supported` verified non-null.
        unsafe { write_unaligned_out(out_supported, u8::from(ok)) }
    })
}

/// Legacy `vn_ffmpeg_is_screen_capture_command`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates UTF-16 slice and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_ffmpeg_is_screen_capture_command(
    cmd_ptr: *const u16,
    cmd_len: i32,
    out_is_capture: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_is_capture.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf16_arg` validates length and nullness.
        let cmd = unsafe { read_utf16_arg(cmd_ptr, cmd_len) }?;
        let ok = ffmpeg_is_screen_capture_command(&cmd);
        // SAFETY: `out_is_capture` verified non-null.
        unsafe { write_unaligned_out(out_is_capture, u8::from(ok)) }
    })
}

/// Legacy `vn_ffmpeg_read_process_command_line`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output buffer and count pointers inside ffi_guard"
)]
pub extern "system" fn vn_ffmpeg_read_process_command_line(
    process_id: u32,
    out_buf: *mut u16,
    out_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if process_id == 0
            || out_written.is_null()
            || out_cap < 0
            || (out_cap > 0 && out_buf.is_null())
        {
            return Err(VnStatus::InvalidArg);
        }
        let cmd = read_process_command_line(process_id).unwrap_or_default();
        // SAFETY: Output pointers checked above.
        unsafe { write_utf16_out(&cmd, out_buf, out_cap, out_written) }
    })
}

/// Legacy `vn_privacy_poll_recorders`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates entries and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_privacy_poll_recorders(
    entries: *const VnProcessEntry,
    count: i32,
    capture: u8,
    out_active: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let count_u = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
        if (count_u > 0 && entries.is_null()) || out_active.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mut active = capture != 0;
        for i in 0..count_u {
            if active {
                break;
            }
            // SAFETY: `i < count` within caller slice.
            let e = unsafe { ptr::read_unaligned(entries.add(i)) };
            let exe_buf = e.executable_file;
            let exe = crate::sys::m05::from_wide_z(&exe_buf);
            if exe.eq_ignore_ascii_case("ffmpeg.exe")
                && let Some(cmd) = read_process_command_line(e.process_id)
                && ffmpeg_is_screen_capture_command(&cmd)
            {
                active = true;
            }
        }
        // SAFETY: `out_active` verified non-null.
        unsafe { write_unaligned_out(out_active, u8::from(active)) }
    })
}

/// Legacy `vn_mic_probe_create` (`ImmortalRegistry`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates callback and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_mic_probe_create(
    callback: isize,
    _context: i64,
    out_handle: *mut i64,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if callback == 0 || out_handle.is_null() || out_hresult.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let handle = LEGACY_MIC_PROBES
            .insert(LegacyMicProbe {
                host: MicProbeHost::new(),
                pids: Mutex::new(Vec::new()),
            })
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: Both output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_hresult, 0)?;
            write_unaligned_out(out_handle, handle)
        }
    })
}

/// Legacy `vn_mic_probe_destroy`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mic_probe_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if LEGACY_MIC_PROBES.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Legacy `vn_mic_probe_clear`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_mic_probe_clear(handle: i64) -> i32 {
    ffi_guard(|| {
        let probe = LEGACY_MIC_PROBES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        probe.host.clear();
        probe.pids.lock().clear();
        Ok(())
    })
}

/// Legacy `vn_mic_probe_rebuild`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output pointers inside ffi_guard"
)]
pub extern "system" fn vn_mic_probe_rebuild(
    handle: i64,
    out_count: *mut i32,
    out_hresult: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let probe = LEGACY_MIC_PROBES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        if out_count.is_null() || out_hresult.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let pids = probe.pids.lock().clone();
        let matched = probe.host.rebuild(&pids);
        let count = i32::from(matched != 0);
        // SAFETY: Output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_hresult, 0)?;
            write_unaligned_out(out_count, count)
        }
    })
}

/// Legacy `vn_mic_probe_get_process_id`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates index bounds and output pointer inside ffi_guard"
)]
pub extern "system" fn vn_mic_probe_get_process_id(
    handle: i64,
    index: i32,
    out_process_id: *mut u32,
) -> i32 {
    ffi_guard(|| {
        let probe = LEGACY_MIC_PROBES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let idx_u = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        if out_process_id.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let pid = *probe.pids.lock().get(idx_u).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `out_process_id` verified non-null.
        unsafe { write_unaligned_out(out_process_id, pid) }
    })
}

/// Legacy `vn_mic_probe_keep`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates PID slice and output count pointer inside ffi_guard"
)]
pub extern "system" fn vn_mic_probe_keep(
    handle: i64,
    process_ids: *const u32,
    count: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let probe = LEGACY_MIC_PROBES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        let count_u = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
        if (count_u > 0 && process_ids.is_null()) || out_count.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let mut next = Vec::with_capacity(count_u);
        for i in 0..count_u {
            // SAFETY: `i < count` within caller slice.
            next.push(unsafe { ptr::read_unaligned(process_ids.add(i)) });
        }
        let len = i32::try_from(next.len()).unwrap_or(i32::MAX);
        *probe.pids.lock() = next;
        // SAFETY: `out_count` verified non-null.
        unsafe { write_unaligned_out(out_count, len) }
    })
}

/// Legacy `vn_mic_probe_sample`.
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen ABI 2.1 shim validates output pointers inside ffi_guard"
)]
pub extern "system" fn vn_mic_probe_sample(
    handle: i64,
    out_has_active: *mut u8,
    out_peak: *mut f32,
    out_any_invalid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let probe = LEGACY_MIC_PROBES
            .acquire(handle)
            .ok_or(VnStatus::InvalidArg)?;
        if out_has_active.is_null() || out_peak.is_null() || out_any_invalid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let has_cand = !probe.pids.lock().is_empty();
        let now_ticks = crate::sys::m05::utc_now_dotnet_ticks();
        let (active, peak) = probe.host.sample(now_ticks, has_cand);
        // SAFETY: Output pointers verified non-null.
        unsafe {
            write_unaligned_out(out_has_active, u8::from(active))?;
            write_unaligned_out(out_peak, peak)?;
            write_unaligned_out(out_any_invalid, 0)
        }
    })
}
