//! Dynamic `System32\wlanapi.dll` `Wi-Fi` state, radio power toggle, `SSID` scan, and profile connect/disconnect seam.

use std::ffi::{CStr, c_void};
use std::mem::size_of;
use std::ptr;
use std::sync::OnceLock;

use vnotch_core::network::{WifiNetworkEntry, normalize_wifi_networks};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HANDLE};
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::core::GUID;

use super::{from_wide_z, to_wide_null};
use crate::ml::resolve_proc;

const WLAN_INTF_OPCODE_RADIO_STATE: i32 = 4;
const WLAN_INTF_OPCODE_CURRENT_CONNECTION: i32 = 7;
const WLAN_INTERFACE_STATE_CONNECTED: i32 = 1;
const DOT11_RADIO_STATE_ON: i32 = 1;
const DOT11_RADIO_STATE_OFF: i32 = 2;
const WLAN_AVAILABLE_NETWORK_CONNECTED: u32 = 0x0000_0001;
const WLAN_AVAILABLE_NETWORK_HAS_PROFILE: u32 = 0x0000_0002;
const WLAN_AVAILABLE_NETWORK_INCLUDE_ALL_MANUAL_HIDDEN_PROFILES: u32 = 0x0000_0002;
const WLAN_CONNECTION_MODE_PROFILE: i32 = 0;
const DOT11_BSS_TYPE_ANY: i32 = 3;

#[repr(C)]
#[derive(Clone, Copy)]
struct WlanPhyRadioState {
    phy_index: u32,
    software_radio_state: i32,
    hardware_radio_state: i32,
}

const _: () = assert!(size_of::<WlanPhyRadioState>() == 12);

#[repr(C)]
#[derive(Clone, Copy)]
struct WlanInterfaceInfo {
    interface_guid: GUID,
    interface_description: [u16; 256],
    state: i32,
}

const _: () = assert!(size_of::<WlanInterfaceInfo>() == 532);

#[repr(C)]
struct WlanInterfaceInfoListHeader {
    number_of_items: u32,
    index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Dot11Ssid {
    ssid_len: u32,
    ssid: [u8; 32],
}

const _: () = assert!(size_of::<Dot11Ssid>() == 36);

#[repr(C)]
#[derive(Clone, Copy)]
struct WlanAssociationAttributes {
    dot11_ssid: Dot11Ssid,
    dot11_bss_type: i32,
    dot11_bssid: [u8; 6],
    pad0: [u8; 2],
    dot11_phy_type: i32,
    dot11_phy_index: u32,
    wlan_signal_quality: u32,
    rx_rate: u32,
    tx_rate: u32,
}

const _: () = assert!(size_of::<WlanAssociationAttributes>() == 68);

#[repr(C)]
#[derive(Clone, Copy)]
struct WlanSecurityAttributes {
    security_enabled: i32,
    onex_enabled: i32,
    auth_algo: i32,
    cipher_algo: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WlanConnectionAttributes {
    state: i32,
    connection_mode: i32,
    profile_name: [u16; 256],
    assoc: WlanAssociationAttributes,
    security: WlanSecurityAttributes,
}

const _: () = assert!(size_of::<WlanConnectionAttributes>() == 604);

#[repr(C)]
#[derive(Clone, Copy)]
struct WlanAvailableNetwork {
    profile_name: [u16; 256],
    dot11_ssid: Dot11Ssid,
    dot11_bss_type: i32,
    number_of_bssids: u32,
    network_connectable: i32,
    not_connectable_reason: u32,
    number_of_phy_types: u32,
    dot11_phy_types: [i32; 8],
    more_phy_types: i32,
    wlan_signal_quality: u32,
    security_enabled: i32,
    default_auth_algo: i32,
    default_cipher_algo: i32,
    flags: u32,
    reserved: u32,
}

const _: () = assert!(size_of::<WlanAvailableNetwork>() == 628);

#[repr(C)]
struct WlanConnectionParameters {
    connection_mode: i32,
    profile: *const u16,
    dot11_ssid: *const Dot11Ssid,
    desired_bssid_list: *const c_void,
    bss_type: i32,
    flags: u32,
}

type FnOpenHandle = unsafe extern "system" fn(u32, *mut c_void, *mut u32, *mut HANDLE) -> u32;
type FnCloseHandle = unsafe extern "system" fn(HANDLE, *mut c_void) -> u32;
type FnFreeMemory = unsafe extern "system" fn(*mut c_void);
type FnEnumInterfaces = unsafe extern "system" fn(HANDLE, *mut c_void, *mut *mut c_void) -> u32;
type FnQueryInterface = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    i32,
    *mut c_void,
    *mut u32,
    *mut *mut c_void,
    *mut i32,
) -> u32;
type FnSetInterface =
    unsafe extern "system" fn(HANDLE, *const GUID, i32, u32, *const c_void, *mut c_void) -> u32;
type FnGetAvailableList =
    unsafe extern "system" fn(HANDLE, *const GUID, u32, *mut c_void, *mut *mut c_void) -> u32;
type FnConnect = unsafe extern "system" fn(
    HANDLE,
    *const GUID,
    *const WlanConnectionParameters,
    *mut c_void,
) -> u32;
type FnDisconnect = unsafe extern "system" fn(HANDLE, *const GUID, *mut c_void) -> u32;

struct WlanApi {
    open_handle: FnOpenHandle,
    close_handle: FnCloseHandle,
    free_memory: FnFreeMemory,
    enum_interfaces: FnEnumInterfaces,
    query_interface: FnQueryInterface,
    set_interface: Option<FnSetInterface>,
    get_available_list: FnGetAvailableList,
    connect: FnConnect,
    disconnect: FnDisconnect,
}

/// Active `Wi-Fi` connection & radio power info queried from `wlanapi.dll`.
#[derive(Debug, Clone, Default)]
pub struct WlanSnapshot {
    /// Whether at least one `WLAN` radio interface exists.
    pub has_hardware: bool,
    /// Whether at least one `WLAN` PHY radio is currently switched on.
    pub radio_enabled: bool,
    /// Active connected `(description_lower, ssid, signal_percent)` tuples.
    pub connections: Vec<(String, String, u8)>,
    /// Available nearby/saved `Wi-Fi` networks when requested.
    pub available_networks: Vec<WifiNetworkEntry>,
}

static WLAN_API: OnceLock<Option<WlanApi>> = OnceLock::new();

unsafe fn load_proc<T: Copy>(module: *mut c_void, symbol: &CStr) -> Option<T> {
    // SAFETY: Caller supplies exact `extern "system" fn` type matching `wlanapi.dll` export.
    unsafe { resolve_proc::<T>(module, symbol).ok() }
}

fn resolve_wlan_api() -> Option<&'static WlanApi> {
    WLAN_API
        .get_or_init(|| {
            let dll = to_wide_null("wlanapi.dll");
            // SAFETY: Loads `wlanapi.dll` strictly from `System32` to prevent DLL search-order hijacking.
            let module = unsafe {
                LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32)
            };
            if module.is_null() {
                return None;
            }
            // SAFETY: `module` is non-null `System32\wlanapi.dll` kept resident for process lifetime.
            unsafe {
                Some(WlanApi {
                    open_handle: load_proc(module, c"WlanOpenHandle")?,
                    close_handle: load_proc(module, c"WlanCloseHandle")?,
                    free_memory: load_proc(module, c"WlanFreeMemory")?,
                    enum_interfaces: load_proc(module, c"WlanEnumInterfaces")?,
                    query_interface: load_proc(module, c"WlanQueryInterface")?,
                    set_interface: load_proc(module, c"WlanSetInterface"),
                    get_available_list: load_proc(module, c"WlanGetAvailableNetworkList")?,
                    connect: load_proc(module, c"WlanConnect")?,
                    disconnect: load_proc(module, c"WlanDisconnect")?,
                })
            }
        })
        .as_ref()
}

fn decode_ssid(dot11: &Dot11Ssid) -> String {
    let len = (dot11.ssid_len as usize).min(dot11.ssid.len());
    if len == 0 {
        return String::new();
    }
    String::from_utf8_lossy(&dot11.ssid[..len])
        .trim()
        .to_owned()
}

fn with_wlan_interfaces<R>(
    f: impl FnOnce(&WlanApi, HANDLE, &[WlanInterfaceInfo]) -> R,
) -> Option<R> {
    let api = resolve_wlan_api()?;
    let mut negotiated = 0u32;
    let mut handle: HANDLE = ptr::null_mut();
    // SAFETY: Valid stack pointers passed to `WlanOpenHandle` (client version 2).
    if unsafe { (api.open_handle)(2, ptr::null_mut(), &raw mut negotiated, &raw mut handle) }
        != ERROR_SUCCESS
        || handle.is_null()
    {
        return None;
    }
    let mut list_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: `handle` is an open WLAN client handle; `list_ptr` receives WLAN-allocated memory.
    let rc = unsafe { (api.enum_interfaces)(handle, ptr::null_mut(), &raw mut list_ptr) };
    let result = if rc == ERROR_SUCCESS && !list_ptr.is_null() {
        // SAFETY: `list_ptr` points to `WlanInterfaceInfoListHeader` followed by `number_of_items` entries.
        let count =
            unsafe { (*list_ptr.cast::<WlanInterfaceInfoListHeader>()).number_of_items as usize };
        // SAFETY: `WlanInterfaceInfo` array starts right after the 8-byte `WlanInterfaceInfoListHeader`.
        let infos = unsafe {
            let base = list_ptr
                .cast::<WlanInterfaceInfoListHeader>()
                .add(1)
                .cast::<WlanInterfaceInfo>();
            std::slice::from_raw_parts(base, count.min(32))
        };
        Some(f(api, handle, infos))
    } else {
        None
    };
    if !list_ptr.is_null() {
        // SAFETY: Frees buffer allocated by `WlanEnumInterfaces`.
        unsafe { (api.free_memory)(list_ptr) };
    }
    // SAFETY: Closes client handle returned by `WlanOpenHandle`.
    let _ = unsafe { (api.close_handle)(handle, ptr::null_mut()) };
    result
}

fn query_radio_phys(api: &WlanApi, handle: HANDLE, guid: &GUID) -> Vec<WlanPhyRadioState> {
    let mut data_size = 0u32;
    let mut data_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: Queries `WLAN_RADIO_STATE` (`dwNumberOfPhys` + `WlanPhyRadioState[]`) for `guid`.
    let rc = unsafe {
        (api.query_interface)(
            handle,
            guid,
            WLAN_INTF_OPCODE_RADIO_STATE,
            ptr::null_mut(),
            &raw mut data_size,
            &raw mut data_ptr,
            ptr::null_mut(),
        )
    };
    let mut phys = Vec::new();
    if rc == ERROR_SUCCESS && !data_ptr.is_null() && (data_size as usize) >= 16 {
        // SAFETY: First 4 bytes hold `dwNumberOfPhys`, followed by `WlanPhyRadioState` items at offset 4.
        let count = unsafe { (*data_ptr.cast::<u32>()) as usize }.min(16);
        let avail = ((data_size as usize).saturating_sub(4)) / size_of::<WlanPhyRadioState>();
        // SAFETY: Slice bounded by `count.min(avail)` inside `data_size` right after 4-byte `dwNumberOfPhys`.
        let slice = unsafe {
            let base = data_ptr.cast::<u32>().add(1).cast::<WlanPhyRadioState>();
            std::slice::from_raw_parts(base, count.min(avail))
        };
        phys.extend_from_slice(slice);
    }
    if !data_ptr.is_null() {
        // SAFETY: Frees `WlanQueryInterface` buffer.
        unsafe { (api.free_memory)(data_ptr) };
    }
    phys
}

fn is_interface_radio_on(api: &WlanApi, handle: HANDLE, guid: &GUID) -> bool {
    let phys = query_radio_phys(api, handle, guid);
    if phys.is_empty() {
        return true;
    }
    phys.iter().any(|p| {
        p.software_radio_state != DOT11_RADIO_STATE_OFF
            && p.hardware_radio_state != DOT11_RADIO_STATE_OFF
    })
}

fn query_active_connection(api: &WlanApi, handle: HANDLE, guid: &GUID) -> Option<(String, u8)> {
    let mut data_size = 0u32;
    let mut data_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: Queries `WLAN_CONNECTION_ATTRIBUTES` for `guid`; freed via `WlanFreeMemory` below.
    let rc = unsafe {
        (api.query_interface)(
            handle,
            guid,
            WLAN_INTF_OPCODE_CURRENT_CONNECTION,
            ptr::null_mut(),
            &raw mut data_size,
            &raw mut data_ptr,
            ptr::null_mut(),
        )
    };
    let out = if rc == ERROR_SUCCESS
        && !data_ptr.is_null()
        && (data_size as usize) >= size_of::<WlanConnectionAttributes>()
    {
        // SAFETY: `data_ptr` is at least `size_of::<WlanConnectionAttributes>()` bytes from `wlanapi.dll`.
        let attr = unsafe { &*data_ptr.cast::<WlanConnectionAttributes>() };
        let ssid = decode_ssid(&attr.assoc.dot11_ssid);
        let pct = u8::try_from(attr.assoc.wlan_signal_quality.min(100)).unwrap_or(0);
        (!ssid.is_empty()).then_some((ssid, pct))
    } else {
        None
    };
    if !data_ptr.is_null() {
        // SAFETY: Frees `WlanQueryInterface` buffer.
        unsafe { (api.free_memory)(data_ptr) };
    }
    out
}

fn convert_available_network(item: &WlanAvailableNetwork) -> Option<WifiNetworkEntry> {
    let ssid = decode_ssid(&item.dot11_ssid);
    let profile = from_wide_z(&item.profile_name);
    let display_ssid = if ssid.is_empty() {
        profile.clone()
    } else {
        ssid
    };
    (!display_ssid.is_empty()).then(|| WifiNetworkEntry {
        ssid: display_ssid,
        profile_name: profile,
        signal_percent: u8::try_from(item.wlan_signal_quality.min(100)).unwrap_or(0),
        signal_bars: 0,
        secured: item.security_enabled != 0,
        connected: (item.flags & WLAN_AVAILABLE_NETWORK_CONNECTED) != 0,
        has_profile: (item.flags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE) != 0,
    })
}

fn query_available_on_guid(api: &WlanApi, handle: HANDLE, guid: &GUID) -> Vec<WifiNetworkEntry> {
    let mut list_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: Queries available networks for `guid`; buffer freed via `WlanFreeMemory` below.
    let rc = unsafe {
        (api.get_available_list)(
            handle,
            guid,
            WLAN_AVAILABLE_NETWORK_INCLUDE_ALL_MANUAL_HIDDEN_PROFILES,
            ptr::null_mut(),
            &raw mut list_ptr,
        )
    };
    let mut entries = Vec::new();
    if rc == ERROR_SUCCESS && !list_ptr.is_null() {
        // SAFETY: Header is `{ dwNumberOfItems: u32, dwIndex: u32 }` followed by `WlanAvailableNetwork` array at offset 8.
        let count =
            unsafe { (*list_ptr.cast::<WlanInterfaceInfoListHeader>()).number_of_items as usize };
        // SAFETY: `WlanAvailableNetwork` items start right after the 8-byte `WlanInterfaceInfoListHeader`.
        let items = unsafe {
            let base = list_ptr
                .cast::<WlanInterfaceInfoListHeader>()
                .add(1)
                .cast::<WlanAvailableNetwork>();
            std::slice::from_raw_parts(base, count.min(64))
        };
        entries.extend(items.iter().filter_map(convert_available_network));
    }
    if !list_ptr.is_null() {
        // SAFETY: Frees `WlanGetAvailableNetworkList` buffer.
        unsafe { (api.free_memory)(list_ptr) };
    }
    entries
}

/// Queries live `WLAN` hardware presence, radio power state, connected `SSID`s, and optionally available networks.
#[must_use]
pub fn query_wlan_snapshot(include_available_list: bool) -> WlanSnapshot {
    with_wlan_interfaces(|api, handle, infos| {
        let mut snap = WlanSnapshot {
            has_hardware: !infos.is_empty(),
            radio_enabled: false,
            ..WlanSnapshot::default()
        };
        for info in infos {
            let radio_on = is_interface_radio_on(api, handle, &info.interface_guid);
            snap.radio_enabled |= radio_on;
            if info.state == WLAN_INTERFACE_STATE_CONNECTED
                && let Some((ssid, pct)) =
                    query_active_connection(api, handle, &info.interface_guid)
            {
                snap.radio_enabled = true;
                let desc = from_wide_z(&info.interface_description).to_ascii_lowercase();
                snap.connections.push((desc, ssid, pct));
            }
            if include_available_list && radio_on {
                snap.available_networks.extend(query_available_on_guid(
                    api,
                    handle,
                    &info.interface_guid,
                ));
            }
        }
        snap
    })
    .unwrap_or_default()
}

fn set_interface_radio(api: &WlanApi, handle: HANDLE, guid: &GUID, target_state: i32) -> bool {
    let Some(set_fn) = api.set_interface else {
        return false;
    };
    let phys = query_radio_phys(api, handle, guid);
    let indices: Vec<u32> = if phys.is_empty() {
        vec![0]
    } else {
        phys.iter().map(|p| p.phy_index).collect()
    };
    let mut ok_any = false;
    for phy_index in indices {
        let req = WlanPhyRadioState {
            phy_index,
            software_radio_state: target_state,
            hardware_radio_state: DOT11_RADIO_STATE_ON,
        };
        // SAFETY: Passes 12-byte `WlanPhyRadioState` to `WlanSetInterface`.
        let rc = unsafe {
            set_fn(
                handle,
                guid,
                WLAN_INTF_OPCODE_RADIO_STATE,
                u32::try_from(size_of::<WlanPhyRadioState>()).unwrap_or(12),
                (&raw const req).cast::<c_void>(),
                ptr::null_mut(),
            )
        };
        ok_any |= rc == ERROR_SUCCESS;
    }
    ok_any
}

/// Switches `Wi-Fi` software radio power directly on or off via `WlanSetInterface` (requires no UAC).
#[must_use]
pub fn set_wifi_radio_enabled(enable: bool) -> bool {
    let target = if enable {
        DOT11_RADIO_STATE_ON
    } else {
        DOT11_RADIO_STATE_OFF
    };
    with_wlan_interfaces(|api, handle, infos| {
        infos
            .iter()
            .any(|info| set_interface_radio(api, handle, &info.interface_guid, target))
    })
    .unwrap_or(false)
}

/// Attempts 1-click connection to a saved `Wi-Fi` profile name; returns `true` when `WlanConnect` accepted the profile.
#[must_use]
pub fn try_connect_wifi_profile(profile_name: &str) -> bool {
    let trimmed = profile_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let wide_profile = to_wide_null(trimmed);
    with_wlan_interfaces(|api, handle, infos| {
        let params = WlanConnectionParameters {
            connection_mode: WLAN_CONNECTION_MODE_PROFILE,
            profile: wide_profile.as_ptr(),
            dot11_ssid: ptr::null(),
            desired_bssid_list: ptr::null(),
            bss_type: DOT11_BSS_TYPE_ANY,
            flags: 0,
        };
        infos.iter().any(|info| {
            // SAFETY: `handle`, `interface_guid`, and `wide_profile`-backed `params` are valid for call duration.
            unsafe {
                (api.connect)(
                    handle,
                    &raw const info.interface_guid,
                    &raw const params,
                    ptr::null_mut(),
                ) == ERROR_SUCCESS
            }
        })
    })
    .unwrap_or(false)
}

/// Auto-connects to the highest-signal saved `Wi-Fi` profile currently in range.
#[must_use]
pub fn auto_connect_best_saved_wifi() -> bool {
    let snap = query_wlan_snapshot(true);
    if !snap.connections.is_empty() {
        return true;
    }
    let sorted = normalize_wifi_networks(snap.available_networks);
    for net in sorted {
        if net.has_profile
            && !net.profile_name.is_empty()
            && try_connect_wifi_profile(&net.profile_name)
        {
            return true;
        }
    }
    false
}

/// Disconnects active `Wi-Fi` interfaces.
#[must_use]
pub fn disconnect_wifi() -> bool {
    with_wlan_interfaces(|api, handle, infos| {
        let mut disconnected = false;
        for info in infos {
            // SAFETY: `handle` and `interface_guid` are valid.
            if unsafe { (api.disconnect)(handle, &raw const info.interface_guid, ptr::null_mut()) }
                == ERROR_SUCCESS
            {
                disconnected = true;
            }
        }
        disconnected
    })
    .unwrap_or(false)
}
