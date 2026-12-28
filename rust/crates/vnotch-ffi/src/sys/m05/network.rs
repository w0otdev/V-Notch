//! Win32 `GetAdaptersAddresses`, `INetworkListManager` internet check, direct adapter/radio switching, and diagnostics.

use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::mem::size_of;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr;
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use vnotch_core::VnCoreError;
use vnotch_core::network::{
    AdapterStateFlags, IF_TYPE_ETHERNET, IF_TYPE_WIFI, NETWORK_KIND_ETHERNET, NETWORK_KIND_WIFI,
    NetworkEvalInput, NetworkStatusSnapshot, ProxyConfigInput, RawAdapterInput,
    build_netsh_adapter_toggle_cmdline, build_netsh_dns_script, build_netsh_route_priority_script,
    classify_adapter_kind, evaluate_network_status, format_mac_bytes, is_usable_ipv4,
    select_primary_index, validate_interface_name,
};
use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX, GetAdaptersAddresses,
    IP_ADAPTER_ADDRESSES_LH, IP_ADAPTER_DNS_SERVER_ADDRESS_XP, IP_ADAPTER_GATEWAY_ADDRESS_LH,
    IP_ADAPTER_UNICAST_ADDRESS_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_SZ,
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
use windows_sys::core::GUID;

use super::network_pnp::{
    PnpNetConnection, disabled_pnp_to_raw_adapter, enumerate_pnp_net_connections,
    query_if_table_media_map,
};
use super::network_wlan::{
    WlanSnapshot, auto_connect_best_saved_wifi, disconnect_wifi, query_wlan_snapshot,
    set_wifi_radio_enabled, try_connect_wifi_profile,
};
use super::{from_wide_z, to_wide_null};

const AF_UNSPEC_U32: u32 = 0;
const AF_INET_U16: u16 = 2;
const AF_INET6_U16: u16 = 23;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Opens an allowlisted Windows network settings page or control panel.
pub const NET_ACTION_OPEN_TARGET: u32 = 1;
/// Connects to a `Wi-Fi` profile or signals `"needs_ui"` for password entry.
pub const NET_ACTION_CONNECT_WIFI: u32 = 2;
/// Disconnects active `Wi-Fi`.
pub const NET_ACTION_DISCONNECT_WIFI: u32 = 3;
/// Toggles `HKCU` system proxy on/off (or opens proxy settings if unconfigured).
pub const NET_ACTION_TOGGLE_PROXY: u32 = 4;
/// Runs `ipconfig /flushdns`.
pub const NET_ACTION_FLUSH_DNS: u32 = 5;
/// Runs `ipconfig /renew`.
pub const NET_ACTION_RENEW_DHCP: u32 = 6;
/// Measures gateway and `1.1.1.1` latency in milliseconds.
pub const NET_ACTION_PING_TEST: u32 = 7;
/// Applies an elevated `DNS` preset (`"<preset_id>\n<interface_name>"`).
pub const NET_ACTION_APPLY_DNS_PRESET: u32 = 8;
/// Resets `Winsock` and `TCP/IP` stack with UAC elevation.
pub const NET_ACTION_RESET_STACK: u32 = 9;
/// Fetches external public IP (`https://api.ipify.org`) when online mode is allowed.
pub const NET_ACTION_FETCH_PUBLIC_IP: u32 = 10;
/// Toggles `Wi-Fi` radio & adapter directly on (`"1"`) or off (`"0"`).
pub const NET_ACTION_SET_WIFI_ENABLED: u32 = 11;
/// Directly enables or disables a network adapter (`"<0|1>\n<AdapterFriendlyName>"`).
pub const NET_ACTION_SET_ADAPTER_ENABLED: u32 = 12;
/// Directly enables Ethernet (if off) and switches active traffic onto Ethernet.
pub const NET_ACTION_SWITCH_TO_ETHERNET: u32 = 13;
/// Directly enables `Wi-Fi`, connects saved network, and switches active traffic onto `Wi-Fi`.
pub const NET_ACTION_SWITCH_TO_WIFI: u32 = 14;

static CLSID_NETWORK_LIST_MANAGER: GUID =
    GUID::from_u128(0xdcb0_0c01_570f_4a9b_8d69_199f_dba5_723b);
static IID_INETWORK_LIST_MANAGER: GUID = GUID::from_u128(0xdcb0_0000_570f_4a9b_8d69_199f_dba5_723b);

#[repr(C)]
struct NetworkListManagerVtbl {
    base_iunknown_idispatch: [usize; 7],
    get_networks: usize,
    get_network: usize,
    get_network_connections: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    get_network_connection: usize,
    get_is_connected_to_internet: usize,
    get_is_connected: usize,
    get_connectivity: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
}

#[repr(C)]
struct EnumNetworkConnectionsVtbl {
    base_iunknown_idispatch: [usize; 7],
    get_new_enum: usize,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32,
}

#[repr(C)]
struct NetworkConnectionVtbl {
    base_iunknown_idispatch: [usize; 7],
    get_network: usize,
    get_is_connected_to_internet: unsafe extern "system" fn(*mut c_void, *mut i16) -> i32,
    get_is_connected: unsafe extern "system" fn(*mut c_void, *mut i16) -> i32,
    get_connectivity: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32,
}

#[repr(C)]
struct RawComInterface {
    vtbl: *const NetworkListManagerVtbl,
}

#[repr(C)]
struct RawEnumConnections {
    vtbl: *const EnumNetworkConnectionsVtbl,
}

#[repr(C)]
struct RawNetworkConnection {
    vtbl: *const NetworkConnectionVtbl,
}

#[allow(
    clippy::cast_lossless,
    reason = "u16::from is not const inside const fn byte widening to UTF-16"
)]
const fn encode_ascii_u16<const N: usize>(bytes: &[u8; N]) -> [u16; N] {
    let mut out = [0u16; N];
    let mut i = 0;
    while i < N {
        out[i] = bytes[i] as u16;
        i += 1;
    }
    out
}

const NAME_SERVER_W: [u16; b"NameServer\0".len()] = encode_ascii_u16(b"NameServer\0");
const PROXY_ENABLE_W: [u16; b"ProxyEnable\0".len()] = encode_ascii_u16(b"ProxyEnable\0");
const PROXY_SERVER_W: [u16; b"ProxyServer\0".len()] = encode_ascii_u16(b"ProxyServer\0");
const INTERNET_SETTINGS_W: [u16;
    b"Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\0".len()] =
    encode_ascii_u16(b"Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings\0");

#[derive(Clone, Copy)]
struct AsciiIcaseStr<'a>(&'a str);

impl PartialEq for AsciiIcaseStr<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(other.0)
    }
}

impl Eq for AsciiIcaseStr<'_> {}

impl std::hash::Hash for AsciiIcaseStr<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for &b in self.0.as_bytes() {
            state.write_u8(b.to_ascii_lowercase());
        }
        state.write_u8(0xFF);
    }
}

struct AdapterProbeMaps<'a> {
    wlan: &'a WlanSnapshot,
    media_map: &'a HashMap<u32, (bool, bool)>,
    pnp_by_guid: &'a HashMap<AsciiIcaseStr<'a>, &'a PnpNetConnection>,
    include_details: bool,
}

unsafe fn query_com_release(obj: *mut c_void) {
    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    // SAFETY: Slot 2 of every COM `IUnknown` vtable is `Release(this) -> u32`.
    unsafe {
        let vtbl_ptr = *(obj.cast::<*const usize>());
        let slot = *vtbl_ptr.add(2);
        let release_fn = std::mem::transmute_copy::<usize, ReleaseFn>(&slot);
        let _ = release_fn(obj);
    }
}

#[test]
fn internet_flags_accept_either_protocol_but_exclude_local_only() {
    assert!(has_internet_connectivity(0x42));
    assert!(has_internet_connectivity(0x400));
    assert!(!has_internet_connectivity(0x110));
    assert!(!has_internet_connectivity(0));
}

#[test]
fn connection_internet_check_handles_vpn_plus_ethernet_profiles() {
    assert!(connection_has_internet(true, 0x42, 0));
    assert!(connection_has_internet(true, 0x22, -1));
    assert!(!connection_has_internet(true, 0x22, 0));
    assert!(!connection_has_internet(false, 0x42, -1));
}

fn has_internet_connectivity(flags: i32) -> bool {
    const NLM_CONNECTIVITY_IPV4_INTERNET: i32 = 0x40;
    const NLM_CONNECTIVITY_IPV6_INTERNET: i32 = 0x400;
    flags & (NLM_CONNECTIVITY_IPV4_INTERNET | NLM_CONNECTIVITY_IPV6_INTERNET) != 0
}

fn connection_has_internet(connected: bool, flags: i32, is_inet: i16) -> bool {
    connected && (has_internet_connectivity(flags) || is_inet != 0)
}

unsafe fn query_connection_has_internet(conn: *mut c_void) -> bool {
    let (mut is_connected, mut is_inet, mut flags) = (0_i16, 0_i16, 0_i32);
    // SAFETY: `conn` is a valid `INetworkConnection` returned by `IEnumNetworkConnections::Next`.
    unsafe {
        let iface = &*conn.cast::<RawNetworkConnection>();
        let conn_hr = ((*iface.vtbl).get_is_connected)(conn, &raw mut is_connected);
        let inet_hr = ((*iface.vtbl).get_is_connected_to_internet)(conn, &raw mut is_inet);
        let flags_hr = ((*iface.vtbl).get_connectivity)(conn, &raw mut flags);
        connection_has_internet(
            conn_hr < 0 || is_connected != 0,
            if flags_hr >= 0 { flags } else { 0 },
            if inet_hr >= 0 { is_inet } else { 0 },
        )
    }
}

unsafe fn any_network_connection_has_internet(nlm: *mut c_void) -> bool {
    let mut enum_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: INetworkListManager slot 9 returns `IEnumNetworkConnections*`.
    let hr = unsafe {
        let iface = &*nlm.cast::<RawComInterface>();
        ((*iface.vtbl).get_network_connections)(nlm, &raw mut enum_ptr)
    };
    if hr < 0 || enum_ptr.is_null() {
        return false;
    }
    let mut found = false;
    for _ in 0..64 {
        let (mut conn, mut fetched) = (ptr::null_mut(), 0_u32);
        // SAFETY: `enum_ptr` is a valid `IEnumNetworkConnections`; slot 8 is `Next`.
        let next_hr = unsafe {
            let iface = &*enum_ptr.cast::<RawEnumConnections>();
            ((*iface.vtbl).next)(enum_ptr, 1, &raw mut conn, &raw mut fetched)
        };
        if next_hr != 0 || fetched == 0 || conn.is_null() {
            if !conn.is_null() {
                // SAFETY: Releases non-null pointer if returned alongside non-OK status.
                unsafe { query_com_release(conn) };
            }
            break;
        }
        // SAFETY: `conn` is a valid `INetworkConnection`; release unconditionally after querying.
        let has_inet = unsafe {
            let ok = query_connection_has_internet(conn);
            query_com_release(conn);
            ok
        };
        if has_inet {
            found = true;
            break;
        }
    }
    // SAFETY: Releases `IEnumNetworkConnections` acquired from `GetNetworkConnections`.
    unsafe { query_com_release(enum_ptr) };
    found
}

unsafe fn query_nlm_has_internet(nlm: *mut c_void) -> Option<bool> {
    let mut flags = 0;
    // SAFETY: INetworkListManager slot 13 writes a 32-bit NLM_CONNECTIVITY mask.
    let call_hr = unsafe {
        let iface = &*nlm.cast::<RawComInterface>();
        ((*iface.vtbl).get_connectivity)(nlm, &raw mut flags)
    };
    if call_hr >= 0 && has_internet_connectivity(flags) {
        return Some(true);
    }
    // VPN/WARP tunnels often downgrade global `GetConnectivity()` to LocalNetwork even while
    // the underlying Ethernet/Wi-Fi `INetworkConnection` reports full Internet connectivity.
    // SAFETY: `nlm` is a valid `INetworkListManager` interface pointer.
    if unsafe { any_network_connection_has_internet(nlm) } {
        return Some(true);
    }
    (call_hr >= 0).then_some(false)
}

fn query_os_internet_connectivity() -> Option<bool> {
    let coinit = u32::try_from(COINIT_APARTMENTTHREADED).unwrap_or(2);
    // SAFETY: Initializes STA/MTA COM if not already initialized on this thread.
    let hr_init = unsafe { CoInitializeEx(ptr::null(), coinit) };
    let must_uninit = hr_init == 0 || hr_init == 1;
    let mut nlm: *mut c_void = ptr::null_mut();
    // SAFETY: Standard `CoCreateInstance` for built-in OS `CLSID_NetworkListManager`.
    let hr = unsafe {
        CoCreateInstance(
            &raw const CLSID_NETWORK_LIST_MANAGER,
            ptr::null_mut(),
            CLSCTX_ALL,
            &raw const IID_INETWORK_LIST_MANAGER,
            &raw mut nlm,
        )
    };
    let verdict = if hr >= 0 && !nlm.is_null() {
        // SAFETY: `nlm` is a valid `INetworkListManager` acquired from `CoCreateInstance`.
        let out = unsafe { query_nlm_has_internet(nlm) };
        // SAFETY: Releases `nlm` acquired from `CoCreateInstance`.
        unsafe { query_com_release(nlm) };
        out
    } else {
        None
    };
    if must_uninit {
        // SAFETY: Balances successful `CoInitializeEx` on this thread.
        unsafe { CoUninitialize() };
    }
    verdict
}

unsafe fn parse_sockaddr_ip(ptr_addr: *const u8, byte_len: i32) -> Option<IpAddr> {
    let len = usize::try_from(byte_len).ok()?;
    if ptr_addr.is_null() || len < 8 {
        return None;
    }
    // SAFETY: Caller supplies `SOCKET_ADDRESS` pointer and length returned by `GetAdaptersAddresses`.
    let bytes = unsafe { std::slice::from_raw_parts(ptr_addr, len) };
    let family = u16::from_ne_bytes([bytes[0], bytes[1]]);
    if family == AF_INET_U16 && len >= 8 {
        return Some(IpAddr::V4(Ipv4Addr::new(
            bytes[4], bytes[5], bytes[6], bytes[7],
        )));
    }
    if family == AF_INET6_U16 && len >= 24 {
        let mut octets = [0u8; 16];
        octets.copy_from_slice(&bytes[8..24]);
        return Some(IpAddr::V6(Ipv6Addr::from(octets)));
    }
    None
}

unsafe fn wide_ptr_to_string(ptr_wide: *const u16) -> String {
    if ptr_wide.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    // SAFETY: Win32 wide strings inside `IP_ADAPTER_ADDRESSES_LH` are NUL-terminated.
    while unsafe { *ptr_wide.add(len) } != 0 && len < 512 {
        len += 1;
    }
    // SAFETY: `ptr_wide..ptr_wide+len` contains valid UTF-16 code units before the NUL terminator.
    let slice = unsafe { std::slice::from_raw_parts(ptr_wide, len) };
    from_wide_z(slice)
}

fn is_adapter_dns_dhcp(adapter_guid_ascii: &str) -> bool {
    if adapter_guid_ascii.is_empty() {
        return true;
    }
    let subkey = format!(
        "SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces\\{adapter_guid_ascii}"
    );
    let wide_sub = to_wide_null(&subkey);
    let mut hkey: HKEY = ptr::null_mut();
    // SAFETY: Read-only open of HKLM Tcpip interface key.
    if unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide_sub.as_ptr(),
            0,
            KEY_READ,
            &raw mut hkey,
        )
    } != ERROR_SUCCESS
    {
        return true;
    }
    let (rc, kind, buf) = query_dns_name_server(hkey);
    // SAFETY: Closes `hkey` opened above.
    let _ = unsafe { RegCloseKey(hkey) };
    if rc != ERROR_SUCCESS || kind != REG_SZ {
        return true;
    }
    from_wide_z(&buf).trim().is_empty()
}

fn query_dns_name_server(hkey: HKEY) -> (u32, u32, [u16; 128]) {
    let mut kind = 0u32;
    let mut buf = [0u16; 128];
    let mut cb = u32::try_from(size_of::<[u16; 128]>()).unwrap_or(256);
    // SAFETY: Queries `NameServer` REG_SZ into stack buffer `buf`.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            NAME_SERVER_W.as_ptr(),
            ptr::null(),
            &raw mut kind,
            buf.as_mut_ptr().cast::<u8>(),
            &raw mut cb,
        )
    };
    (rc, kind, buf)
}

const fn is_global_unicast_v6(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xe000) == 0x2000
}

fn should_replace_ipv6(current: Option<Ipv6Addr>, candidate: Ipv6Addr) -> bool {
    let Some(cur) = current else {
        return true;
    };
    !is_global_unicast_v6(cur) && !candidate.is_unicast_link_local()
}

unsafe fn collect_unicast_ips(mut cur: *mut IP_ADAPTER_UNICAST_ADDRESS_LH) -> (String, u8, String) {
    let mut ipv4 = String::new();
    let mut prefix = 0u8;
    let mut best_v6: Option<Ipv6Addr> = None;
    while !cur.is_null() {
        // SAFETY: `cur` walks the OS-populated `FirstUnicastAddress` linked list.
        let node = unsafe { &*cur };
        // SAFETY: `Address` comes from `GetAdaptersAddresses`.
        if let Some(ip) = unsafe {
            parse_sockaddr_ip(
                node.Address.lpSockaddr.cast::<u8>(),
                node.Address.iSockaddrLength,
            )
        } {
            match ip {
                IpAddr::V4(v4) if ipv4.is_empty() || !is_usable_ipv4(&ipv4) => {
                    ipv4 = v4.to_string();
                    prefix = node.OnLinkPrefixLength;
                }
                IpAddr::V6(v6) if should_replace_ipv6(best_v6, v6) => {
                    best_v6 = Some(v6);
                }
                _ => {}
            }
        }
        cur = node.Next;
    }
    let ipv6 = best_v6.map_or_else(String::new, |v| v.to_string());
    (ipv4, prefix, ipv6)
}

unsafe fn collect_gateway(mut cur: *mut IP_ADAPTER_GATEWAY_ADDRESS_LH) -> String {
    let mut fallback_v6 = String::new();
    while !cur.is_null() {
        // SAFETY: `cur` walks `FirstGatewayAddress` linked list.
        let node = unsafe { &*cur };
        // SAFETY: `Address` comes from `GetAdaptersAddresses`.
        if let Some(ip) = unsafe {
            parse_sockaddr_ip(
                node.Address.lpSockaddr.cast::<u8>(),
                node.Address.iSockaddrLength,
            )
        } {
            match ip {
                IpAddr::V4(v4) => return v4.to_string(),
                IpAddr::V6(v6) if fallback_v6.is_empty() => fallback_v6 = v6.to_string(),
                IpAddr::V6(_) => {}
            }
        }
        cur = node.Next;
    }
    fallback_v6
}

unsafe fn collect_dns(mut cur: *mut IP_ADAPTER_DNS_SERVER_ADDRESS_XP) -> Vec<String> {
    let mut v4_list = Vec::new();
    let mut v6_list = Vec::new();
    while !cur.is_null() {
        // SAFETY: `cur` walks `FirstDnsServerAddress` linked list.
        let node = unsafe { &*cur };
        // SAFETY: `Address` comes from `GetAdaptersAddresses`.
        if let Some(ip) = unsafe {
            parse_sockaddr_ip(
                node.Address.lpSockaddr.cast::<u8>(),
                node.Address.iSockaddrLength,
            )
        } {
            match ip {
                IpAddr::V4(v4) => v4_list.push(v4.to_string()),
                IpAddr::V6(v6) if !v6.octets().starts_with(&[0xfe, 0xc0]) => {
                    v6_list.push(v6.to_string());
                }
                IpAddr::V6(_) => {}
            }
        }
        cur = node.Next;
    }
    if v4_list.is_empty() { v6_list } else { v4_list }
}

fn match_wifi_connection(if_type: u32, description: &str, wlan: &WlanSnapshot) -> (String, u8) {
    if wlan.connections.is_empty() {
        return (String::new(), 0);
    }
    let lower_desc = description.to_ascii_lowercase();
    if let Some((_, ssid, pct)) = wlan.connections.iter().find(|(d, _, _)| *d == lower_desc) {
        return (ssid.clone(), *pct);
    }
    if if_type == IF_TYPE_WIFI
        && let Some((_, ssid, pct)) = wlan.connections.first()
    {
        return (ssid.clone(), *pct);
    }
    (String::new(), 0)
}

unsafe fn adapter_guid_str(item: &IP_ADAPTER_ADDRESSES_LH) -> &str {
    if item.AdapterName.is_null() {
        return "";
    }
    // SAFETY: `AdapterName` is a NUL-terminated ANSI adapter GUID string inside `item`.
    unsafe { CStr::from_ptr(item.AdapterName.cast::<i8>()) }
        .to_str()
        .unwrap_or("")
}

fn resolve_adapter_flags(
    item: &IP_ADAPTER_ADDRESSES_LH,
    if_index: u32,
    guid_str: &str,
    ctx: &AdapterProbeMaps<'_>,
) -> AdapterStateFlags {
    let is_up = item.OperStatus == IfOperStatusUp;
    let (media_if, hw_if) = ctx.media_map.get(&if_index).copied().unwrap_or((
        is_up,
        item.IfType == IF_TYPE_ETHERNET || item.IfType == IF_TYPE_WIFI,
    ));
    let pnp = ctx.pnp_by_guid.get(&AsciiIcaseStr(guid_str)).copied();
    AdapterStateFlags {
        admin_enabled: pnp.is_none_or(|c| c.admin_enabled),
        is_up,
        media_connected: media_if || is_up,
        is_physical: pnp.map_or(hw_if, |c| c.is_physical),
        dns_from_dhcp: !ctx.include_details || is_adapter_dns_dhcp(guid_str),
    }
}

unsafe fn collect_adapter_addresses(
    item: &IP_ADAPTER_ADDRESSES_LH,
    include_details: bool,
) -> ((String, u8, String), String, Vec<String>) {
    // SAFETY: Linked-list pointers come directly from `GetAdaptersAddresses` buffer `item`.
    unsafe {
        let unicast = collect_unicast_ips(item.FirstUnicastAddress);
        let gateway = collect_gateway(item.FirstGatewayAddress);
        let dns = if include_details {
            collect_dns(item.FirstDnsServerAddress)
        } else {
            Vec::new()
        };
        (unicast, gateway, dns)
    }
}

unsafe fn build_raw_adapter(
    item: &IP_ADAPTER_ADDRESSES_LH,
    ctx: &AdapterProbeMaps<'_>,
) -> RawAdapterInput {
    // SAFETY: `FriendlyName`, `Description`, `AdapterName`, `IfIndex`, and address lists belong to live `item`.
    let (friendly_name, description, guid_str, if_index) = unsafe {
        (
            wide_ptr_to_string(item.FriendlyName),
            wide_ptr_to_string(item.Description),
            adapter_guid_str(item),
            item.Anonymous1.Anonymous.IfIndex,
        )
    };
    // SAFETY: All address-list pointers are owned by the same live OS adapter buffer.
    let ((ipv4, ipv4_prefix, ipv6), gateway, dns_servers) =
        unsafe { collect_adapter_addresses(item, ctx.include_details) };
    let mac_len = (item.PhysicalAddressLength as usize).min(item.PhysicalAddress.len());
    let (wifi_ssid, wifi_signal_percent) =
        match_wifi_connection(item.IfType, &description, ctx.wlan);
    RawAdapterInput {
        if_index,
        if_type: item.IfType,
        ipv4_metric: item.Ipv4Metric,
        flags: resolve_adapter_flags(item, if_index, guid_str, ctx),
        friendly_name,
        description,
        rx_bps: item.ReceiveLinkSpeed,
        tx_bps: item.TransmitLinkSpeed,
        ipv4,
        ipv4_prefix,
        ipv6,
        gateway,
        dns_servers,
        mac_address: format_mac_bytes(&item.PhysicalAddress[..mac_len]),
        wifi_ssid,
        wifi_signal_percent,
    }
}

fn append_disabled_pnp_adapters(out: &mut Vec<RawAdapterInput>, pnp_list: &[PnpNetConnection]) {
    for conn in pnp_list {
        let already_present = out
            .iter()
            .any(|a| a.friendly_name.eq_ignore_ascii_case(&conn.friendly_name));
        if !already_present && (!conn.admin_enabled || conn.is_physical) {
            out.push(disabled_pnp_to_raw_adapter(conn));
        }
    }
}

fn enumerate_raw_adapters(wlan: &WlanSnapshot, include_details: bool) -> Vec<RawAdapterInput> {
    let media_map = if include_details {
        query_if_table_media_map()
    } else {
        HashMap::new()
    };
    let pnp_list = if include_details {
        enumerate_pnp_net_connections()
    } else {
        Vec::new()
    };
    let pnp_by_guid: HashMap<AsciiIcaseStr<'_>, &PnpNetConnection> = pnp_list
        .iter()
        .map(|c| (AsciiIcaseStr(c.guid.as_str()), c))
        .collect();
    let ctx = AdapterProbeMaps {
        wlan,
        media_map: &media_map,
        pnp_by_guid: &pnp_by_guid,
        include_details,
    };
    let mut out = query_ip_helper_adapters(&ctx);
    if include_details {
        append_disabled_pnp_adapters(&mut out, &pnp_list);
    }
    out
}

fn query_ip_helper_adapters(ctx: &AdapterProbeMaps<'_>) -> Vec<RawAdapterInput> {
    let flags = GAA_FLAG_INCLUDE_PREFIX | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut buf_len: u32 = 32 * 1024;
    let mut buf: Vec<u64> = vec![0u64; (buf_len as usize) / 8];
    for _ in 0..3 {
        // SAFETY: `buf` is 8-byte aligned with byte capacity `buf.len() * 8 == buf_len`.
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC_U32,
                flags,
                ptr::null(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &raw mut buf_len,
            )
        };
        if rc == ERROR_BUFFER_OVERFLOW {
            buf.resize((buf_len as usize).div_ceil(8) + 16, 0);
            buf_len = u32::try_from(buf.len() * 8).unwrap_or(u32::MAX);
            continue;
        }
        if rc != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !cur.is_null() {
            // SAFETY: `cur` points within `buf` populated by `GetAdaptersAddresses`.
            let item = unsafe { &*cur };
            // SAFETY: `item` belongs to live `buf` for this iteration.
            out.push(unsafe { build_raw_adapter(item, ctx) });
            cur = item.Next;
        }
        return out;
    }
    Vec::new()
}

fn read_proxy_values(hkey: HKEY) -> ProxyConfigInput {
    let mut enable_val = 0u32;
    let mut cb_dword = 4u32;
    // SAFETY: Reads 4-byte `ProxyEnable` DWORD from `hkey`.
    let _ = unsafe {
        RegQueryValueExW(
            hkey,
            PROXY_ENABLE_W.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            (&raw mut enable_val).cast::<u8>(),
            &raw mut cb_dword,
        )
    };
    let mut buf = [0u16; 256];
    let mut cb_str = u32::try_from(size_of::<[u16; 256]>()).unwrap_or(512);
    // SAFETY: Reads `ProxyServer` wide string into `buf`.
    let rc_str = unsafe {
        RegQueryValueExW(
            hkey,
            PROXY_SERVER_W.as_ptr(),
            ptr::null(),
            ptr::null_mut(),
            buf.as_mut_ptr().cast::<u8>(),
            &raw mut cb_str,
        )
    };
    ProxyConfigInput {
        enabled: enable_val != 0,
        server: if rc_str == ERROR_SUCCESS {
            from_wide_z(&buf).trim().to_owned()
        } else {
            String::new()
        },
    }
}

fn query_system_proxy() -> ProxyConfigInput {
    let mut hkey: HKEY = ptr::null_mut();
    // SAFETY: Opens `HKCU` Internet Settings key for reading.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            INTERNET_SETTINGS_W.as_ptr(),
            0,
            KEY_READ,
            &raw mut hkey,
        )
    } != ERROR_SUCCESS
    {
        return ProxyConfigInput::default();
    }
    let out = read_proxy_values(hkey);
    // SAFETY: Closes `hkey`.
    let _ = unsafe { RegCloseKey(hkey) };
    out
}

/// Queries live Windows network status; `include_details` loads full `DNS`, proxy, `PnP`, and `Wi-Fi` scan lists.
#[must_use]
pub fn query_network_status(include_details: bool) -> NetworkStatusSnapshot {
    let wlan = query_wlan_snapshot(include_details);
    let adapters = enumerate_raw_adapters(&wlan, include_details);
    let os_has_internet = query_os_internet_connectivity();
    let proxy = if include_details {
        query_system_proxy()
    } else {
        ProxyConfigInput::default()
    };
    evaluate_network_status(NetworkEvalInput {
        os_has_internet,
        has_wifi_hardware: wlan.has_hardware,
        wifi_radio_enabled: wlan.radio_enabled,
        proxy,
        adapters,
        wifi_networks: wlan.available_networks,
    })
}

fn shell_open_file_and_arg(file: &str, arg: Option<&str>) {
    let wide_file = to_wide_null(file);
    let wide_arg = arg.map(to_wide_null);
    let arg_ptr = wide_arg.as_ref().map_or(ptr::null(), Vec::as_ptr);
    // SAFETY: Invokes `ShellExecuteW` with valid NUL-terminated wide buffers.
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            ptr::null(),
            wide_file.as_ptr(),
            arg_ptr,
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn open_allowlisted_target(target: &str) -> Result<String, VnCoreError> {
    let trimmed = target.trim();
    if trimmed == "ncpa.cpl" {
        let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
        shell_open_file_and_arg(
            &format!("{sys_root}\\System32\\control.exe"),
            Some("ncpa.cpl"),
        );
        return Ok("ok".to_owned());
    }
    let allowed = matches!(
        trimmed,
        "ms-settings:network-status"
            | "ms-settings:network-wifi"
            | "ms-settings:network-ethernet"
            | "ms-settings:network-vpn"
            | "ms-settings:network-proxy"
            | "ms-settings:network-mobilehotspot"
            | "ms-settings:network-airplanemode"
            | "ms-availablenetworks:"
    );
    if !allowed {
        return Err(VnCoreError::InvalidArg("target not allowlisted"));
    }
    shell_open_file_and_arg(trimmed, None);
    Ok("ok".to_owned())
}

fn toggle_system_proxy() -> Result<String, VnCoreError> {
    let current = query_system_proxy();
    if !current.enabled && current.server.is_empty() {
        let _ = open_allowlisted_target("ms-settings:network-proxy")?;
        return Ok("opened_settings".to_owned());
    }
    let subkey = to_wide_null("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    let mut hkey: HKEY = ptr::null_mut();
    // SAFETY: Opens `HKCU` Internet Settings with `KEY_SET_VALUE` to toggle user proxy.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &raw mut hkey,
        )
    } != ERROR_SUCCESS
    {
        return Err(VnCoreError::Failure(
            "failed to open proxy registry".to_owned(),
        ));
    }
    let new_val: u32 = u32::from(!current.enabled);
    let rc = write_proxy_enabled(hkey, new_val);
    // SAFETY: Closes `hkey`.
    let _ = unsafe { RegCloseKey(hkey) };
    if rc != ERROR_SUCCESS {
        return Err(VnCoreError::Failure(
            "failed to write ProxyEnable".to_owned(),
        ));
    }
    let _ = notify_wininet_proxy_changed();
    Ok(if new_val != 0 { "enabled" } else { "disabled" }.to_owned())
}

type FnInternetSetOptionW = unsafe extern "system" fn(*mut c_void, u32, *mut c_void, u32) -> i32;

const INTERNET_OPTION_REFRESH: u32 = 37;
const INTERNET_OPTION_SETTINGS_CHANGED: u32 = 39;

static WININET_SET_OPTION: OnceLock<Option<FnInternetSetOptionW>> = OnceLock::new();

fn resolve_internet_set_option() -> Option<FnInternetSetOptionW> {
    *WININET_SET_OPTION.get_or_init(|| {
        let dll = to_wide_null("wininet.dll");
        // SAFETY: Loads `wininet.dll` strictly from `System32` to prevent DLL search-order hijacking.
        let module =
            unsafe { LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return None;
        }
        // SAFETY: `module` is a live `System32\wininet.dll` handle kept resident for process lifetime.
        unsafe {
            crate::ml::resolve_proc::<FnInternetSetOptionW>(module, c"InternetSetOptionW").ok()
        }
    })
}

fn notify_wininet_proxy_changed() -> bool {
    let Some(set_option) = resolve_internet_set_option() else {
        return false;
    };
    // SAFETY: Passing NULL handle/buffer with length 0 is the documented WinINet global proxy refresh call.
    unsafe {
        let changed = set_option(
            ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            ptr::null_mut(),
            0,
        ) != 0;
        let refreshed =
            set_option(ptr::null_mut(), INTERNET_OPTION_REFRESH, ptr::null_mut(), 0) != 0;
        changed && refreshed
    }
}

fn write_proxy_enabled(hkey: HKEY, new_val: u32) -> u32 {
    let name = to_wide_null("ProxyEnable");
    // SAFETY: Writes 4-byte `REG_DWORD` `ProxyEnable`.
    unsafe {
        RegSetValueExW(
            hkey,
            name.as_ptr(),
            0,
            REG_DWORD,
            (&raw const new_val).cast::<u8>(),
            4,
        )
    }
}

fn run_system32_ipconfig(arg: &'static str, background: bool) -> Result<String, VnCoreError> {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    let exe = format!("{sys_root}\\System32\\ipconfig.exe");
    let mut cmd = Command::new(exe);
    cmd.arg(arg).creation_flags(CREATE_NO_WINDOW);
    if background {
        let _ = cmd
            .spawn()
            .map_err(|e| VnCoreError::Failure(format!("ipconfig spawn failed: {e}")))?;
        return Ok("started".to_owned());
    }
    let status = cmd
        .status()
        .map_err(|e| VnCoreError::Failure(format!("ipconfig failed: {e}")))?;
    Ok(if status.success() { "ok" } else { "failed" }.to_owned())
}

fn run_elevated_exe(exe_path: &str, params_str: &str) -> String {
    let wide_exe = to_wide_null(exe_path);
    let verb = to_wide_null("runas");
    let params = to_wide_null(params_str);
    // SAFETY: Invokes `System32` tool via UAC `"runas"` hidden in background (`SW_HIDE`).
    let rc = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            wide_exe.as_ptr(),
            params.as_ptr(),
            ptr::null(),
            SW_HIDE,
        )
    };
    if (rc as isize) <= 32 {
        "cancelled"
    } else {
        "ok"
    }
    .to_owned()
}

fn run_elevated_cmd(script_args: &str) -> String {
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    run_elevated_exe(&format!("{sys_root}\\System32\\cmd.exe"), script_args)
}

fn set_adapter_admin_state(interface_name: &str, enable: bool) -> Result<String, VnCoreError> {
    let iface = validate_interface_name(interface_name)?;
    let cmdline = build_netsh_adapter_toggle_cmdline(iface, enable)?;
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    let netsh_exe = format!("{sys_root}\\System32\\netsh.exe");
    let state_arg = if enable {
        "admin=enabled"
    } else {
        "admin=disabled"
    };
    let direct_ok = Command::new(&netsh_exe)
        .args([
            "interface",
            "set",
            "interface",
            &format!("name={iface}"),
            state_arg,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success());
    if direct_ok {
        return Ok("ok".to_owned());
    }
    Ok(run_elevated_exe(&netsh_exe, &cmdline))
}

fn set_wifi_enabled_direct(enable: bool) -> Result<String, VnCoreError> {
    let pnp = enumerate_pnp_net_connections();
    if enable {
        for conn in &pnp {
            let kind = classify_adapter_kind(0, &conn.friendly_name, &conn.description);
            if kind == NETWORK_KIND_WIFI && !conn.admin_enabled {
                let _ = set_adapter_admin_state(&conn.friendly_name, true)?;
                thread::sleep(Duration::from_millis(600));
            }
        }
        let radio_ok = set_wifi_radio_enabled(true);
        thread::sleep(Duration::from_millis(350));
        let _ = auto_connect_best_saved_wifi();
        return Ok(if radio_ok { "enabled" } else { "ok" }.to_owned());
    }
    if set_wifi_radio_enabled(false) {
        return Ok("disabled".to_owned());
    }
    if let Some(wifi_conn) = pnp
        .iter()
        .find(|c| classify_adapter_kind(0, &c.friendly_name, &c.description) == NETWORK_KIND_WIFI)
    {
        return set_adapter_admin_state(&wifi_conn.friendly_name, false);
    }
    let _ = disconnect_wifi();
    Ok("disabled".to_owned())
}

fn toggle_adapter_action(arg: &str) -> Result<String, VnCoreError> {
    let (flag_str, iface_name) = arg
        .split_once('\n')
        .ok_or(VnCoreError::InvalidArg("expected 0|1\\ninterface"))?;
    let enable = flag_str.trim() != "0";
    let pnp = enumerate_pnp_net_connections();
    let matched = pnp
        .iter()
        .find(|c| c.friendly_name.eq_ignore_ascii_case(iface_name.trim()));
    let is_wifi = matched.map_or_else(
        || classify_adapter_kind(0, iface_name, "") == NETWORK_KIND_WIFI,
        |c| classify_adapter_kind(0, &c.friendly_name, &c.description) == NETWORK_KIND_WIFI,
    );
    if is_wifi
        && matched.is_none_or(|c| c.admin_enabled)
        && !enable
        && set_wifi_radio_enabled(false)
    {
        return Ok("disabled".to_owned());
    }
    if is_wifi && enable {
        return set_wifi_enabled_direct(true);
    }
    set_adapter_admin_state(iface_name, enable)
}

fn switch_to_ethernet_direct(eth_arg: &str) -> Result<String, VnCoreError> {
    let pnp = enumerate_pnp_net_connections();
    let target_eth = if eth_arg.trim().is_empty() {
        pnp.iter()
            .find(|c| {
                c.is_physical
                    && classify_adapter_kind(0, &c.friendly_name, &c.description)
                        == NETWORK_KIND_ETHERNET
            })
            .map(|c| c.friendly_name.clone())
    } else {
        Some(eth_arg.trim().to_owned())
    };
    let Some(eth_name) = target_eth else {
        return Err(VnCoreError::InvalidArg("no ethernet adapter found"));
    };
    let is_disabled = pnp
        .iter()
        .any(|c| c.friendly_name.eq_ignore_ascii_case(&eth_name) && !c.admin_enabled);
    if is_disabled {
        let res = set_adapter_admin_state(&eth_name, true)?;
        if res == "cancelled" {
            return Ok("cancelled".to_owned());
        }
    }
    if !set_wifi_radio_enabled(false) {
        let _ = disconnect_wifi();
    }
    Ok("switched_ethernet".to_owned())
}

fn switch_to_wifi_direct(wifi_arg: &str) -> Result<String, VnCoreError> {
    let _ = set_wifi_enabled_direct(true)?;
    let snap = query_network_status(true);
    let wifi_iface = if wifi_arg.trim().is_empty() {
        snap.adapters
            .iter()
            .find(|a| a.kind == NETWORK_KIND_WIFI)
            .map_or_else(|| "Wi-Fi".to_owned(), |a| a.friendly_name.clone())
    } else {
        wifi_arg.trim().to_owned()
    };
    if snap.kind == NETWORK_KIND_ETHERNET && !snap.adapter_friendly_name.is_empty() {
        let script = build_netsh_route_priority_script(
            &wifi_iface,
            Some(&snap.adapter_friendly_name),
            false,
        )?;
        if run_elevated_cmd(&script) == "cancelled" {
            return Ok("cancelled".to_owned());
        }
    }
    Ok("switched_wifi".to_owned())
}

fn connect_wifi_direct(profile_or_ssid: &str) -> Result<String, VnCoreError> {
    let wlan = query_wlan_snapshot(false);
    if !wlan.radio_enabled {
        let _ = set_wifi_enabled_direct(true)?;
    }
    if try_connect_wifi_profile(profile_or_ssid) {
        Ok("connected".to_owned())
    } else {
        let _ = open_allowlisted_target("ms-availablenetworks:")?;
        Ok("needs_ui".to_owned())
    }
}

fn apply_dns_preset_action(arg: &str) -> Result<String, VnCoreError> {
    let (preset_str, iface_name) = arg
        .split_once('\n')
        .ok_or(VnCoreError::InvalidArg("expected preset\\ninterface"))?;
    let preset: u8 = preset_str
        .trim()
        .parse()
        .map_err(|_| VnCoreError::InvalidArg("invalid preset id"))?;
    let script = build_netsh_dns_script(iface_name, preset)?;
    Ok(run_elevated_cmd(&script))
}

fn probe_tcp_latency_ms(ip: IpAddr, ports: &[u16]) -> Option<u128> {
    for &port in ports {
        let start = Instant::now();
        if TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(650))
            .is_ok()
        {
            return Some(start.elapsed().as_millis().max(1));
        }
    }
    None
}

fn measure_latency_summary(local_only: bool) -> String {
    let wlan = WlanSnapshot::default();
    let adapters = enumerate_raw_adapters(&wlan, false);
    let mut parts = Vec::new();
    if let Some(idx) = select_primary_index(&adapters)
        && let Ok(gw_ip) = adapters[idx].gateway.parse::<IpAddr>()
        && let Some(ms) = probe_tcp_latency_ms(gw_ip, &[53, 80, 443])
    {
        parts.push(format!("Gateway {ms} ms"));
    }
    if !local_only
        && let Some(ms) = probe_tcp_latency_ms(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), &[53, 443])
    {
        parts.push(format!("1.1.1.1 {ms} ms"));
    }
    if parts.is_empty() {
        "timeout".to_owned()
    } else {
        parts.join(" · ")
    }
}

async fn read_bounded_public_ip(mut resp: reqwest::Response) -> Result<String, VnCoreError> {
    const MAX_PUBLIC_IP_BYTES: usize = 256;

    if !resp.status().is_success() {
        return Err(VnCoreError::Failure(format!(
            "public ip status {}",
            resp.status().as_u16()
        )));
    }
    if resp
        .content_length()
        .is_some_and(|len| !usize::try_from(len).is_ok_and(|n| n <= MAX_PUBLIC_IP_BYTES))
    {
        return Err(VnCoreError::LimitExceeded("public ip response too large"));
    }
    let mut buf = Vec::with_capacity(64);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| VnCoreError::Failure(format!("public ip body failed: {e}")))?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_PUBLIC_IP_BYTES {
            return Err(VnCoreError::LimitExceeded("public ip response too large"));
        }
        buf.extend_from_slice(&chunk);
    }
    let text = std::str::from_utf8(&buf)
        .map_err(|_| VnCoreError::Failure("invalid public ip response".to_owned()))?;
    let trimmed = text.trim();
    let _ = trimmed
        .parse::<IpAddr>()
        .map_err(|_| VnCoreError::Failure("invalid public ip response".to_owned()))?;
    Ok(trimmed.to_owned())
}

fn fetch_public_ip(local_only: bool) -> Result<String, VnCoreError> {
    if local_only {
        return Err(VnCoreError::InvalidArg("local-only mode active"));
    }
    super::shared_runtime()?.block_on(async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(crate::sys::m08::http::SsrfSafeDnsResolver))
            .timeout(Duration::from_secs(4))
            .build()
            .map_err(|e| VnCoreError::Failure(format!("http client error: {e}")))?;
        let resp = client
            .get("https://api.ipify.org")
            .send()
            .await
            .map_err(|e| VnCoreError::Failure(format!("public ip fetch failed: {e}")))?;
        read_bounded_public_ip(resp).await
    })
}

/// Dispatches a network action (`NET_ACTION_*`) and returns a status or measured payload string.
///
/// # Errors
/// Returns [`VnCoreError`] when arguments are invalid or an OS operation fails.
pub fn execute_network_action(action: u32, arg: &str) -> Result<String, VnCoreError> {
    let local_only = arg.trim() == "local_only";
    match action {
        NET_ACTION_OPEN_TARGET => open_allowlisted_target(arg),
        NET_ACTION_CONNECT_WIFI => connect_wifi_direct(arg),
        NET_ACTION_DISCONNECT_WIFI => Ok(if disconnect_wifi() { "ok" } else { "noop" }.to_owned()),
        NET_ACTION_TOGGLE_PROXY => toggle_system_proxy(),
        NET_ACTION_FLUSH_DNS => run_system32_ipconfig("/flushdns", false),
        NET_ACTION_RENEW_DHCP => run_system32_ipconfig("/renew", true),
        NET_ACTION_PING_TEST => Ok(measure_latency_summary(local_only)),
        NET_ACTION_APPLY_DNS_PRESET => apply_dns_preset_action(arg),
        NET_ACTION_RESET_STACK => Ok(run_elevated_cmd(
            "/c netsh winsock reset & netsh int ip reset & ipconfig /flushdns",
        )),
        NET_ACTION_FETCH_PUBLIC_IP => fetch_public_ip(local_only),
        NET_ACTION_SET_WIFI_ENABLED => set_wifi_enabled_direct(arg.trim() != "0"),
        NET_ACTION_SET_ADAPTER_ENABLED => toggle_adapter_action(arg),
        NET_ACTION_SWITCH_TO_ETHERNET => switch_to_ethernet_direct(arg),
        NET_ACTION_SWITCH_TO_WIFI => switch_to_wifi_direct(arg),
        _ => Err(VnCoreError::InvalidArg("unknown network action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pnp_guid_lookup_is_case_insensitive_and_wide_literals_match() {
        let conn = PnpNetConnection {
            guid: "{ABCDEF01-2345-6789-ABCD-EF0123456789}".to_owned(),
            friendly_name: "Ethernet".to_owned(),
            description: "Ethernet Adapter".to_owned(),
            admin_enabled: true,
            is_physical: true,
        };
        let mut map = HashMap::new();
        map.insert(AsciiIcaseStr(conn.guid.as_str()), &conn);
        assert_eq!(
            map.get(&AsciiIcaseStr("{abcdef01-2345-6789-abcd-ef0123456789}"))
                .map(|c| c.friendly_name.as_str()),
            Some("Ethernet")
        );
        assert_eq!(NAME_SERVER_W.as_slice(), to_wide_null("NameServer"));
        assert_eq!(PROXY_ENABLE_W.as_slice(), to_wide_null("ProxyEnable"));
        assert_eq!(PROXY_SERVER_W.as_slice(), to_wide_null("ProxyServer"));
        assert_eq!(
            INTERNET_SETTINGS_W.as_slice(),
            to_wide_null("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        );
    }

    #[test]
    fn ipv6_preference_preserves_global_3000_prefix_over_ula_and_link_local() {
        let link_local_1: Ipv6Addr = "fe80::1".parse().unwrap();
        let link_local_2: Ipv6Addr = "fe81::2".parse().unwrap();
        let ula: Ipv6Addr = "fd00::1".parse().unwrap();
        let global_2: Ipv6Addr = "2001:db8::1".parse().unwrap();
        let global_3: Ipv6Addr = "3001:db8::1".parse().unwrap();

        let pick = |addrs: &[Ipv6Addr]| -> Option<Ipv6Addr> {
            let mut best = None;
            for &addr in addrs {
                if should_replace_ipv6(best, addr) {
                    best = Some(addr);
                }
            }
            best
        };

        assert_eq!(pick(&[global_3, ula, link_local_1]), Some(global_3));
        assert_eq!(pick(&[global_2, ula, link_local_1]), Some(global_2));
        assert_eq!(pick(&[link_local_1, link_local_2, ula]), Some(ula));
        assert_eq!(pick(&[link_local_1, ula, global_3]), Some(global_3));
        assert_eq!(pick(&[ula, link_local_2]), Some(ula));
    }

    #[test]
    fn wininet_proxy_refresh_resolves_and_notifies_without_error() {
        assert_eq!(INTERNET_OPTION_SETTINGS_CHANGED, 39);
        assert_eq!(INTERNET_OPTION_REFRESH, 37);
        assert!(notify_wininet_proxy_changed());
    }
}
