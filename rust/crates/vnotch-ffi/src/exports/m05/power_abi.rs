//! ABI 2.2 coarse-grained `PowerBtMonitorHandle` exports.

use super::pods::{
    VnBatterySnapshotPod, VnBtBatteryQueryRequest, VnBtNotifyCommandRequest, map_core_err,
    read_aligned_pod, read_utf8_slice, write_aligned_pod, write_owned_json, write_owned_string,
    write_u8_flag,
};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m05::{BtNotifyCommandInput, PowerBtMonitorHost};

static POWER_BT_HOSTS: HandleRegistry<PowerBtMonitorHost> = HandleRegistry::new();

/// Creates a `PowerBtMonitorHandle` (`vn_power_bt_create`).
#[unsafe(no_mangle)]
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
        host.try_schedule_restart();
        let handle = POWER_BT_HOSTS.insert(host).map_err(|e| map_core_err(&e))?;
        // SAFETY: `out_handle` was checked non-null and aligned above.
        unsafe { write_aligned_pod(out_handle, handle) }
    })
}

/// Destroys a `PowerBtMonitorHandle` (`vn_power_bt_destroy`).
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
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
#[unsafe(no_mangle)]
pub extern "system" fn vn_power_bt_refresh_devices(handle: i64, force_refresh: u8) -> i32 {
    ffi_guard(|| {
        let host = POWER_BT_HOSTS.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        host.refresh_devices_blocking(force_refresh != 0)
            .map(|_| ())
            .map_err(|e| map_core_err(&e))
    })
}

/// Serializes cached Bluetooth battery devices as UTF-8 JSON (`vn_power_bt_snapshot_devices`).
#[unsafe(no_mangle)]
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

/// Applies a Bluetooth notification banner state-machine command (`vn_power_bt_notification_command`).
#[unsafe(no_mangle)]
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
