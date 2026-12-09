//! `CfgMgr32` + `Control\Network` physical/disabled NIC discovery and `GetIfTable2` media state map.

use std::collections::HashMap;
use std::mem::size_of;
use std::ptr;

use vnotch_core::network::{
    AdapterStateFlags, IF_TYPE_ETHERNET, IF_TYPE_WIFI, NETWORK_KIND_WIFI, RawAdapterInput,
    classify_adapter_kind, is_physical_pnp_id,
};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_DevNode_Status, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW,
    CR_SUCCESS, DN_STARTED,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName, DEVPROP_TYPE_STRING,
};
use windows_sys::Win32::Foundation::{DEVPROPKEY, ERROR_SUCCESS, FILETIME, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
    RegQueryValueExW,
};

use super::{from_wide_z, to_wide_null};

const NET_CLASS_CONNECTIONS_KEY: &str =
    "SYSTEM\\CurrentControlSet\\Control\\Network\\{4D36E972-E325-11CE-BFC1-08002BE10318}";
const MEDIA_CONNECT_STATE_CONNECTED: i32 = 1;

/// Physical `PnP` connection record discovered from `Control\Network` + `CfgMgr32`.
#[derive(Debug, Clone)]
pub struct PnpNetConnection {
    /// Adapter GUID string (`"{...}"`).
    pub guid: String,
    /// Friendly name (`"Ethernet"`, `"Wi-Fi"`).
    pub friendly_name: String,
    /// Hardware device description.
    pub description: String,
    /// Whether `DN_STARTED` is set on the `PnP` devnode.
    pub admin_enabled: bool,
    /// Whether backed by physical `PCI`/`USB`/`ACPI`/`SD` bus.
    pub is_physical: bool,
}

/// Queries `GetIfTable2` into a map `if_index -> (media_connected, is_hardware_interface)`.
#[must_use]
pub fn query_if_table_media_map() -> HashMap<u32, (bool, bool)> {
    let mut map = HashMap::new();
    let mut table: *mut MIB_IF_TABLE2 = ptr::null_mut();
    // SAFETY: `table` receives an OS-allocated `MIB_IF_TABLE2*` freed via `FreeMibTable`.
    let status = unsafe { GetIfTable2(&raw mut table) };
    if status == NO_ERROR && !table.is_null() {
        // SAFETY: `table` points to `NumEntries` `MIB_IF_ROW2` elements until `FreeMibTable`.
        let rows = unsafe {
            let count = usize::try_from((*table).NumEntries).unwrap_or(0);
            std::slice::from_raw_parts((*table).Table.as_ptr(), count.min(256))
        };
        for row in rows {
            let media_connected = row.MediaConnectState == MEDIA_CONNECT_STATE_CONNECTED;
            let hw = (row.InterfaceAndOperStatusFlags._bitfield & 1) != 0;
            map.insert(row.InterfaceIndex, (media_connected, hw));
        }
    }
    if !table.is_null() {
        // SAFETY: Frees table allocated by `GetIfTable2`.
        unsafe { FreeMibTable(table.cast()) };
    }
    map
}

fn read_reg_sz_value(hkey: HKEY, name: &str) -> Option<String> {
    let wide_name = to_wide_null(name);
    let mut kind = 0u32;
    let mut buf = [0u16; 260];
    let mut cb = u32::try_from(size_of::<[u16; 260]>()).unwrap_or(520);
    // SAFETY: Queries `REG_SZ` string into stack buffer `buf`.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            wide_name.as_ptr(),
            ptr::null(),
            &raw mut kind,
            buf.as_mut_ptr().cast::<u8>(),
            &raw mut cb,
        )
    };
    if rc != ERROR_SUCCESS || kind != REG_SZ {
        return None;
    }
    let val = from_wide_z(&buf).trim().to_owned();
    (!val.is_empty()).then_some(val)
}

fn read_devnode_prop_str(devinst: u32, key: &DEVPROPKEY) -> Option<String> {
    let mut prop_type = 0u32;
    let mut buf = [0u16; 256];
    let mut cb = u32::try_from(size_of::<[u16; 256]>()).unwrap_or(512);
    // SAFETY: Queries UTF-16 device property into `buf`.
    let rc = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            key,
            &raw mut prop_type,
            buf.as_mut_ptr().cast::<u8>(),
            &raw mut cb,
            0,
        )
    };
    if rc != CR_SUCCESS || prop_type != DEVPROP_TYPE_STRING {
        return None;
    }
    let text = from_wide_z(&buf).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn locate_present_devnode(pnp_instance: &str) -> Option<(u32, bool)> {
    let wide_pnp = to_wide_null(pnp_instance);
    let mut devinst = 0u32;
    // SAFETY: `CM_LOCATE_DEVNODE_NORMAL` succeeds only for currently present hardware/devices.
    if unsafe {
        CM_Locate_DevNodeW(
            &raw mut devinst,
            wide_pnp.as_ptr(),
            CM_LOCATE_DEVNODE_NORMAL,
        )
    } != CR_SUCCESS
    {
        return None;
    }
    let mut status_flags = 0u32;
    let mut problem = 0u32;
    // SAFETY: Queries devnode status for valid `devinst`.
    let st_ok =
        unsafe { CM_Get_DevNode_Status(&raw mut status_flags, &raw mut problem, devinst, 0) }
            == CR_SUCCESS;
    Some((devinst, !st_ok || (status_flags & DN_STARTED) != 0))
}

fn inspect_pnp_connection(root_key: HKEY, guid_name: &str) -> Option<PnpNetConnection> {
    if !guid_name.starts_with('{') {
        return None;
    }
    let conn_sub = to_wide_null(&format!("{guid_name}\\Connection"));
    let mut conn_key: HKEY = ptr::null_mut();
    // SAFETY: Read-only open of `{GUID}\Connection`.
    if unsafe { RegOpenKeyExW(root_key, conn_sub.as_ptr(), 0, KEY_READ, &raw mut conn_key) }
        != ERROR_SUCCESS
    {
        return None;
    }
    let friendly = read_reg_sz_value(conn_key, "Name");
    let pnp_id = read_reg_sz_value(conn_key, "PnpInstanceID");
    // SAFETY: Closes `conn_key`.
    let _ = unsafe { RegCloseKey(conn_key) };
    let (friendly_name, pnp_instance) = (friendly?, pnp_id?);
    let (devinst, admin_enabled) = locate_present_devnode(&pnp_instance)?;
    let description = read_devnode_prop_str(devinst, &DEVPKEY_Device_FriendlyName)
        .or_else(|| read_devnode_prop_str(devinst, &DEVPKEY_Device_DeviceDesc))
        .unwrap_or_else(|| friendly_name.clone());
    Some(PnpNetConnection {
        guid: guid_name.to_ascii_uppercase(),
        friendly_name,
        description,
        admin_enabled,
        is_physical: is_physical_pnp_id(&pnp_instance),
    })
}

fn enum_subkey_name(root_key: HKEY, index: u32) -> Option<String> {
    let mut name_buf = [0u16; 128];
    let mut cch = u32::try_from(name_buf.len()).unwrap_or(128);
    let mut ft = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: Enumerates subkey at `index` into `name_buf`.
    let rc = unsafe {
        RegEnumKeyExW(
            root_key,
            index,
            name_buf.as_mut_ptr(),
            &raw mut cch,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut ft,
        )
    };
    (rc == ERROR_SUCCESS).then(|| from_wide_z(&name_buf))
}

/// Enumerates present `Control\Network` connections (including administratively disabled physical NICs).
#[must_use]
pub fn enumerate_pnp_net_connections() -> Vec<PnpNetConnection> {
    let wide_root = to_wide_null(NET_CLASS_CONNECTIONS_KEY);
    let mut root_key: HKEY = ptr::null_mut();
    // SAFETY: Read-only open of `Control\Network\{4D36E972-...}`.
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide_root.as_ptr(),
            0,
            KEY_READ,
            &raw mut root_key,
        )
    } != ERROR_SUCCESS
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for index in 0..256 {
        let Some(sub_name) = enum_subkey_name(root_key, index) else {
            break;
        };
        if let Some(conn) = inspect_pnp_connection(root_key, &sub_name) {
            out.push(conn);
        }
    }
    // SAFETY: Closes `root_key`.
    let _ = unsafe { RegCloseKey(root_key) };
    out
}

/// Converts a disabled [`PnpNetConnection`] absent from `GetAdaptersAddresses` into a [`RawAdapterInput`].
#[must_use]
pub fn disabled_pnp_to_raw_adapter(conn: &PnpNetConnection) -> RawAdapterInput {
    let kind = classify_adapter_kind(0, &conn.friendly_name, &conn.description);
    RawAdapterInput {
        if_type: if kind == NETWORK_KIND_WIFI {
            IF_TYPE_WIFI
        } else {
            IF_TYPE_ETHERNET
        },
        flags: AdapterStateFlags {
            admin_enabled: conn.admin_enabled,
            is_up: false,
            media_connected: false,
            is_physical: conn.is_physical,
            dns_from_dhcp: true,
        },
        friendly_name: conn.friendly_name.clone(),
        description: conn.description.clone(),
        ..RawAdapterInput::default()
    }
}
