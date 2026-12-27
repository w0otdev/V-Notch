//! ABI 2.2 coarse-grained `PowerBtMonitorHandle` exports.

use vnotch_core::power::{
    BatterySnapshot, NtBatteryStateInput, SystemPowerStatusInput, apply_nt_battery_state,
    apply_system_power_status, compute_bt_restart_delay_ms, detect_bluetooth_device_type,
    extract_bluetooth_name_start_utf8,
};

use super::pods::{
    VnBatterySnapshotPod, VnBtBatteryQueryRequest, VnBtNotifyCommandRequest,
    VnBtWatcherCommandRequest, VnNtBatteryStatePod, VnSystemPowerStatusPod, map_core_err,
    read_aligned_pod, read_utf8_slice, write_aligned_pod, write_owned_json, write_owned_string,
    write_u8_flag,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{BtNotifyCommandInput, PowerBtMonitorHost, wireless_battery};

static POWER_BT_HOSTS: HandleRegistry<PowerBtMonitorHost> = HandleRegistry::new();

/// Creates a `PowerBtMonitorHandle` (`vn_power_bt_create`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates pointer nullness and natural alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_create(session: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() || !out_handle.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = PowerBtMonitorHost::for_session(session);
        let handle = POWER_BT_HOSTS.insert(host).map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys a `PowerBtMonitorHandle` (`vn_power_bt_destroy`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_power_bt_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if POWER_BT_HOSTS.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Queries system or Bluetooth battery snapshot (`vn_power_bt_query_battery`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates all POD and byte pointers before dereferencing inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_query_battery(
    handle: i64,
    req: *const VnBtBatteryQueryRequest,
    out_battery: *mut VnBatterySnapshotPod,
    out_device_name_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_battery.is_null()
            || !out_battery.is_aligned()
            || out_device_name_utf8.is_null()
            || !out_device_name_utf8.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        }
        let host = POWER_BT_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let req_val = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` validates `id_len == 0` or non-null UTF-8 bytes.
        let device_id = unsafe { read_utf8_slice(req_val.device_id_utf8, req_val.id_len) }?;
        let snap = host.query_battery(device_id);
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(out_battery, VnBatterySnapshotPod::from(&snap)) }?;
        // SAFETY: `write_owned_string` validates non-null and natural alignment on `out_device_name_utf8`.
        unsafe { write_owned_string(out_device_name_utf8, snap.device_name) }
    })
}

/// Refreshes Bluetooth `PnP` battery devices synchronously with 3s driver-hang cap (`vn_power_bt_refresh_devices`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_power_bt_refresh_devices(handle: i64, force_refresh: u8) -> i32 {
    ffi_guard(|| {
        let host = POWER_BT_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.refresh_devices_blocking(force_refresh != 0)
            .map(|_| ())
            .map_err(|e| map_core_err(&e))
    })
}

/// Serializes cached Bluetooth battery devices as UTF-8 JSON (`vn_power_bt_snapshot_devices`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates `out_json` nullness and alignment before writing inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_snapshot_devices(
    handle: i64,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = POWER_BT_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let devices = host.snapshot_devices();
        // SAFETY: `write_owned_json` validates non-null and aligned `out_json`.
        unsafe { write_owned_json(out_json, &devices) }
    })
}

/// Reads the wireless battery list used by Control Center.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "write_owned_json checks pointer nullness and alignment"
)]
pub extern "system" fn vn_power_wireless_snapshot_devices(
    handle: i64,
    out_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = POWER_BT_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let devices = wireless_battery::snapshot(&host);
        // SAFETY: The caller provides a writable output checked for nullness and alignment.
        unsafe { write_owned_json(out_json, &devices) }
    })
}

/// Applies a Bluetooth notification banner state-machine command (`vn_power_bt_notification_command`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates request pointer alignment and output byte pointer inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_notification_command(
    handle: i64,
    req: *const VnBtNotifyCommandRequest,
    out_shown: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_shown.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let host = POWER_BT_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_aligned_pod` validates non-null and alignment of `req`.
        let cmd = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` validates `json_len == 0` or readable UTF-8 JSON.
        let device_json = unsafe { read_utf8_slice(cmd.device_json, cmd.json_len) }?;
        let (shown, _) = host.notification_command(&BtNotifyCommandInput {
            op: cmd.op,
            flags: cmd.flags,
            auto_dismiss_ms: cmd.auto_dismiss_ms,
            device_json,
        });
        // SAFETY: `write_u8_flag` validates non-null `out_shown`.
        unsafe { write_u8_flag(out_shown, shown) }
    })
}

/// Detects Bluetooth device icon category from a UTF-8 device name (`vn_power_bt_detect_device_type`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 slice and aligned output pointer inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_detect_device_type(
    name_utf8: *const u8,
    name_len: u32,
    out_type: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_type.is_null() || !out_type.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_utf8_slice` validates `name_len == 0` or readable UTF-8 slice.
        let name = unsafe { read_utf8_slice(name_utf8, name_len) }?;
        let dev_type = detect_bluetooth_device_type(name) as i32;
        // SAFETY: `write_aligned_pod` checks non-null and alignment.
        unsafe { write_aligned_pod(out_type, dev_type) }
    })
}

/// Extracts the friendly device name substring from a WinRT AEP device ID (`vn_power_bt_extract_name_from_id`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates UTF-8 input slice and output VnOwnedBytes alignment inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_extract_name_from_id(
    id_utf8: *const u8,
    id_len: u32,
    out_name_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_utf8_slice` validates `id_len == 0` or readable UTF-8 slice.
        let id = unsafe { read_utf8_slice(id_utf8, id_len) }?;
        let start = extract_bluetooth_name_start_utf8(id);
        let slice = id.get(start..).unwrap_or(id);
        // SAFETY: `write_owned_string` validates non-null and natural alignment on `out_name_utf8`.
        unsafe { write_owned_string(out_name_utf8, slice.to_owned()) }
    })
}

/// Controls the native WinRT AEP Bluetooth watcher or synthetic test state (`vn_power_bt_watcher_command`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned request and output pointers inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_watcher_command(
    handle: i64,
    req: *const VnBtWatcherCommandRequest,
    out_value: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if out_value.is_null() || !out_value.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let host = POWER_BT_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let cmd = unsafe { read_aligned_pod(req) }?;
        // SAFETY: `read_utf8_slice` validates zero length or readable UTF-8 bytes.
        let id = unsafe { read_utf8_slice(cmd.id_utf8, cmd.id_len) }?;
        // SAFETY: `read_utf8_slice` validates zero length or readable UTF-8 bytes.
        let name = unsafe { read_utf8_slice(cmd.name_utf8, cmd.name_len) }?;
        let val = host.watcher_command(cmd.op, id, name);
        // SAFETY: `out_value` was validated non-null and aligned above.
        unsafe { write_aligned_pod(out_value, val) }
    })
}

/// Computes Bluetooth watcher exponential restart backoff in milliseconds (`vn_power_bt_compute_restart_delay_ms`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned output pointer inside ffi_guard"
)]
pub extern "system" fn vn_power_bt_compute_restart_delay_ms(
    attempt: i32,
    out_delay_ms: *mut u64,
) -> i32 {
    ffi_guard(|| {
        if out_delay_ms.is_null() || !out_delay_ms.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let delay = compute_bt_restart_delay_ms(attempt);
        // SAFETY: `out_delay_ms` was validated non-null and aligned above.
        unsafe { write_aligned_pod(out_delay_ms, delay) }
    })
}

/// Applies Win32 `SYSTEM_POWER_STATUS` fields onto a `VnBatterySnapshotPod` (`vn_power_apply_system_power_status_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned input/output PODs inside ffi_guard"
)]
pub extern "system" fn vn_power_apply_system_power_status_v2(
    input: *const VnSystemPowerStatusPod,
    io_snap: *mut VnBatterySnapshotPod,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let pod_in = unsafe { read_aligned_pod(input) }?;
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let cur = unsafe { read_aligned_pod(io_snap) }?;
        let mut snap = snapshot_from_pod(cur);
        apply_system_power_status(
            SystemPowerStatusInput {
                ac_line_status: pod_in.ac_line_status,
                battery_flag: pod_in.battery_flag,
                battery_life_percent: pod_in.battery_life_percent,
                system_status_flag: pod_in.system_status_flag,
                battery_life_time: pod_in.battery_life_time,
                battery_full_life_time: pod_in.battery_full_life_time,
            },
            &mut snap,
        );
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(io_snap, VnBatterySnapshotPod::from(&snap)) }
    })
}

/// Applies NT `SYSTEM_BATTERY_STATE` fields onto a `VnBatterySnapshotPod` (`vn_power_apply_nt_battery_state_v2`).
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry validates aligned input/output PODs inside ffi_guard"
)]
pub extern "system" fn vn_power_apply_nt_battery_state_v2(
    input: *const VnNtBatteryStatePod,
    io_snap: *mut VnBatterySnapshotPod,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let pod_in = unsafe { read_aligned_pod(input) }?;
        // SAFETY: `read_aligned_pod` validates non-null and natural alignment.
        let cur = unsafe { read_aligned_pod(io_snap) }?;
        let mut snap = snapshot_from_pod(cur);
        apply_nt_battery_state(
            NtBatteryStateInput {
                ac_on_line: pod_in.ac_on_line != 0,
                battery_present: pod_in.battery_present != 0,
                charging: pod_in.charging != 0,
                max_capacity: pod_in.max_capacity,
                remaining_capacity: pod_in.remaining_capacity,
                rate: pod_in.rate,
                estimated_time: pod_in.estimated_time,
            },
            &mut snap,
        );
        // SAFETY: `write_aligned_pod` validates non-null and natural alignment.
        unsafe { write_aligned_pod(io_snap, VnBatterySnapshotPod::from(&snap)) }
    })
}

fn snapshot_from_pod(p: VnBatterySnapshotPod) -> BatterySnapshot {
    BatterySnapshot {
        device_id: String::new(),
        device_name: String::new(),
        percentage: p.percentage,
        is_charging: p.is_charging != 0,
        is_plugged_in: p.is_plugged_in != 0,
        is_battery_saver: p.is_battery_saver != 0,
        has_battery: p.has_battery != 0,
        remaining_minutes: p.remaining_minutes,
        power_watts: p.power_watts,
        has_power_rate: p.has_power_rate != 0,
    }
}

/// Queries (0), disables (1) or enables (2) the Bluetooth radios.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Output is checked before writing inside ffi_guard"
)]
pub extern "system" fn vn_bluetooth_radio(operation: u32, out_json: *mut VnOwnedBytes) -> i32 {
    ffi_guard(|| {
        if out_json.is_null() || !out_json.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: The caller supplies a writable aligned output.
        unsafe {
            out_json.write(VnOwnedBytes::empty());
        }
        let snapshot =
            crate::sys::m05::bluetooth_menu::radio(operation).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: The writable output was checked above.
        unsafe { write_owned_json(out_json, &snapshot) }
    })
}

/// Applies native source selection to caller-supplied readings; null means reuse system snapshot.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Validated pointer helpers are used inside ffi_guard"
)]
pub extern "system" fn vn_power_select_source(
    json: *const u8,
    len: u32,
    out: *mut VnOwnedBytes,
) -> i32 {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Request {
        system: BatterySnapshot,
        device_id: String,
        devices: Vec<vnotch_core::power::BluetoothBatteryDevice>,
    }
    ffi_guard(|| {
        // SAFETY: Helper validates non-null and naturally aligned output.
        unsafe { write_aligned_pod(out, VnOwnedBytes::empty()) }?;
        if len > 262_144 {
            return Err(VnStatus::LimitExceeded);
        }
        // SAFETY: Helper checks the input slice and UTF-8 encoding.
        let text = unsafe { read_utf8_slice(json, len) }?;
        let request: Request = serde_json::from_str(text).map_err(|_| VnStatus::InvalidArg)?;
        let selected = vnotch_core::power::select_battery_source(
            &request.system,
            &request.device_id,
            &request.devices,
        );
        let result = if selected == request.system {
            None
        } else {
            Some(selected)
        };
        // SAFETY: Output validated above; helper returns caller-owned bytes.
        unsafe { write_owned_json(out, &result) }
    })
}
