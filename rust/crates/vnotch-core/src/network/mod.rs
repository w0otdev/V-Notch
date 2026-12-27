//! Pure safe network status classification, adapter scoring, `Wi-Fi` list normalization, and `DNS`/adapter helpers.

use serde::{Deserialize, Serialize};

use crate::VnCoreError;

/// `IANA` interface type for wired Ethernet (`IF_TYPE_ETHERNET_CSMACD`).
pub const IF_TYPE_ETHERNET: u32 = 6;
/// `IANA` interface type for `IEEE 802.11` wireless (`IF_TYPE_IEEE80211`).
pub const IF_TYPE_WIFI: u32 = 71;
/// `IANA` interface type for software loopback (`IF_TYPE_SOFTWARE_LOOPBACK`).
pub const IF_TYPE_LOOPBACK: u32 = 24;
/// `IANA` interface type for tunnel / `VPN` (`IF_TYPE_TUNNEL`).
pub const IF_TYPE_TUNNEL: u32 = 131;

/// Disconnected header icon kind.
pub const NETWORK_KIND_DISCONNECTED: u8 = 0;
/// Wireless `Wi-Fi` header icon kind.
pub const NETWORK_KIND_WIFI: u8 = 1;
/// Wired Ethernet header icon kind.
pub const NETWORK_KIND_ETHERNET: u8 = 2;

/// Custom or unrecognized static `DNS` servers.
pub const DNS_PRESET_CUSTOM: u8 = 0;
/// Automatic `DHCP`-assigned `DNS`.
pub const DNS_PRESET_DHCP: u8 = 1;
/// Cloudflare `DNS` (`1.1.1.1`, `1.0.0.1`).
pub const DNS_PRESET_CLOUDFLARE: u8 = 2;
/// Google Public `DNS` (`8.8.8.8`, `8.8.4.4`).
pub const DNS_PRESET_GOOGLE: u8 = 3;
/// Quad9 `DNS` (`9.9.9.9`, `149.112.112.112`).
pub const DNS_PRESET_QUAD9: u8 = 4;
/// `AdGuard` `DNS` (`94.140.14.14`, `94.140.15.15`).
pub const DNS_PRESET_ADGUARD: u8 = 5;

const MAX_WIFI_MENU_NETWORKS: usize = 12;

/// Bitflags describing adapter hardware, admin, and media states.
#[allow(
    clippy::struct_excessive_bools,
    reason = "POD state flags mirroring distinct OS adapter and DHCP states"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterStateFlags {
    /// Whether the adapter is administratively enabled in Windows.
    pub admin_enabled: bool,
    /// Whether `OperStatus == IfOperStatusUp`.
    pub is_up: bool,
    /// Whether physical cable / wireless media is connected.
    pub media_connected: bool,
    /// Whether backed by physical hardware (`PCI`/`USB`/`ACPI`/`SD`).
    pub is_physical: bool,
    /// Whether `DNS` servers come from `DHCP`.
    pub dns_from_dhcp: bool,
}

impl Default for AdapterStateFlags {
    fn default() -> Self {
        Self {
            admin_enabled: true,
            is_up: false,
            media_connected: false,
            is_physical: false,
            dns_from_dhcp: true,
        }
    }
}

/// Raw OS adapter telemetry collected by `vnotch-ffi`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawAdapterInput {
    /// OS interface index (`0` when administratively disabled).
    pub if_index: u32,
    /// `IANA` `IfType`.
    pub if_type: u32,
    /// OS `IPv4` routing metric (lower = higher priority).
    pub ipv4_metric: u32,
    /// Hardware/admin/media state flags.
    pub flags: AdapterStateFlags,
    /// Adapter friendly name (e.g. `"Wi-Fi"`, `"Ethernet"`).
    pub friendly_name: String,
    /// Hardware description (e.g. `"Intel(R) Wi-Fi 6E AX211"`).
    pub description: String,
    /// Receive link speed in bits per second.
    pub rx_bps: u64,
    /// Transmit link speed in bits per second.
    pub tx_bps: u64,
    /// Primary `IPv4` address.
    pub ipv4: String,
    /// `IPv4` prefix length (`0..=32`).
    pub ipv4_prefix: u8,
    /// Primary `IPv6` address.
    pub ipv6: String,
    /// Default gateway address.
    pub gateway: String,
    /// Configured `DNS` servers in priority order.
    pub dns_servers: Vec<String>,
    /// Formatted `MAC` address (`AA:BB:CC:DD:EE:FF`).
    pub mac_address: String,
    /// Connected `Wi-Fi` `SSID` when associated.
    pub wifi_ssid: String,
    /// `Wi-Fi` signal quality (`0..=100`).
    pub wifi_signal_percent: u8,
}

/// Discovered `Wi-Fi` network row for the quick-switch submenu.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiNetworkEntry {
    /// Network `SSID`.
    pub ssid: String,
    /// Saved Windows `WLAN` profile name if present.
    pub profile_name: String,
    /// Signal quality (`0..=100`).
    pub signal_percent: u8,
    /// Signal bar count (`1..=3`).
    pub signal_bars: u8,
    /// Whether authentication/encryption is enabled.
    pub secured: bool,
    /// Whether currently connected to this `SSID`.
    pub connected: bool,
    /// Whether a saved profile exists for 1-click `WlanConnect`.
    pub has_profile: bool,
}

/// Summarized network interface row for the adapters and Ethernet submenus.
#[allow(
    clippy::struct_excessive_bools,
    reason = "JSON DTO serialized directly to C# network menu contract"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkAdapterSummary {
    /// OS interface index.
    pub if_index: u32,
    /// Friendly name (`"Wi-Fi"`, `"Ethernet"`, `"Tailscale"`).
    pub friendly_name: String,
    /// Adapter hardware/driver description.
    pub description: String,
    /// Classified kind (`1 = Wi-Fi`, `2 = Ethernet`).
    pub kind: u8,
    /// Whether administratively enabled in Windows.
    pub admin_enabled: bool,
    /// Whether operationally up.
    pub is_up: bool,
    /// Whether cable/media is physically connected.
    pub media_connected: bool,
    /// Whether backed by physical hardware NIC (not virtual/WSL/VPN).
    pub is_physical: bool,
    /// Whether selected as the active primary connection.
    pub is_primary: bool,
    /// Primary `IPv4` address if assigned.
    pub ipv4: String,
    /// Formatted link speed (`"1.0 Gbps"`, `"866 Mbps"`).
    pub link_speed_label: String,
}

/// Current `HKCU` system proxy configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyConfigInput {
    /// Whether `ProxyEnable != 0`.
    pub enabled: bool,
    /// Configured `ProxyServer` host:port string.
    pub server: String,
}

/// Bundle of OS telemetry inputs evaluated into [`NetworkStatusSnapshot`].
#[derive(Debug, Clone, Default)]
pub struct NetworkEvalInput {
    /// Optional OS `NLM` internet connectivity verdict.
    pub os_has_internet: Option<bool>,
    /// Whether at least one wireless interface exists on the machine.
    pub has_wifi_hardware: bool,
    /// Whether the wireless radio is currently powered on.
    pub wifi_radio_enabled: bool,
    /// System proxy settings.
    pub proxy: ProxyConfigInput,
    /// All enumerated OS network adapters (including disabled physical NICs).
    pub adapters: Vec<RawAdapterInput>,
    /// Optional discovered `Wi-Fi` networks.
    pub wifi_networks: Vec<WifiNetworkEntry>,
}

/// Complete JSON-serializable network state consumed by the UI menu and header icon.
#[allow(
    clippy::struct_excessive_bools,
    reason = "JSON DTO serialized directly to C# network menu contract"
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkStatusSnapshot {
    /// Header icon kind (`0 = Disconnected`, `1 = Wi-Fi`, `2 = Ethernet`).
    pub kind: u8,
    /// Whether internet reachability is active.
    pub has_internet: bool,
    /// `Wi-Fi` signal bars (`0..=3`).
    pub signal_bars: u8,
    /// `Wi-Fi` signal quality (`0..=100`).
    pub wifi_signal_percent: u8,
    /// Primary display label (`SSID` or adapter friendly name; empty when disconnected).
    pub primary_title: String,
    /// Active adapter friendly name.
    pub adapter_friendly_name: String,
    /// Active adapter hardware description.
    pub adapter_description: String,
    /// Active adapter OS interface index.
    pub if_index: u32,
    /// Active `Wi-Fi` `SSID` if connected over wireless.
    pub ssid: String,
    /// Formatted link speed (`"866 Mbps"`, `"1.0 Gbps"`).
    pub link_speed_label: String,
    /// Primary `IPv4` address.
    pub ipv4: String,
    /// Primary `IPv4` with prefix (`"192.168.1.42/24"`).
    pub ipv4_cidr: String,
    /// Primary `IPv6` address.
    pub ipv6: String,
    /// Default gateway address.
    pub gateway: String,
    /// Comma-joined `DNS` servers.
    pub dns_summary: String,
    /// Detected `DNS` preset (`DNS_PRESET_*`).
    pub active_dns_preset: u8,
    /// Active adapter `MAC` address.
    pub mac_address: String,
    /// Whether Windows System Proxy is enabled.
    pub proxy_enabled: bool,
    /// Configured Windows System Proxy server (`host:port`).
    pub proxy_server: String,
    /// Whether wireless hardware is available on the host.
    pub has_wifi_hardware: bool,
    /// Whether `Wi-Fi` adapter and software radio are currently enabled.
    pub wifi_enabled: bool,
    /// Whether at least one physical wired Ethernet NIC exists on the host.
    pub has_ethernet_hardware: bool,
    /// Non-loopback adapters ordered with primary, physical, & up interfaces first.
    pub adapters: Vec<NetworkAdapterSummary>,
    /// Deduplicated, signal-sorted nearby/saved `Wi-Fi` networks.
    pub wifi_networks: Vec<WifiNetworkEntry>,
}

/// Maps `0..=100` `Wi-Fi` signal percentage to `0..=3` status-bar arcs.
#[must_use]
pub const fn wifi_signal_to_bars(signal_percent: u8) -> u8 {
    match signal_percent {
        0 => 0,
        1..=35 => 1,
        36..=70 => 2,
        _ => 3,
    }
}

/// Formats link speed in bits/sec into compact human units (`"1.0 Gbps"`, `"867 Mbps"`).
#[must_use]
pub fn format_link_speed(bps: u64) -> String {
    if bps == 0 || bps == u64::MAX {
        return String::new();
    }
    if bps >= 1_000_000_000 {
        let tenths = (bps + 50_000_000) / 100_000_000;
        return format!("{}.{} Gbps", tenths / 10, tenths % 10);
    }
    if bps >= 1_000_000 {
        let mbps = (bps + 500_000) / 1_000_000;
        return format!("{mbps} Mbps");
    }
    let kbps = (bps + 500) / 1_000;
    format!("{kbps} Kbps")
}

/// Formats raw physical address bytes as uppercase colon-separated hex (`"A4:B1:C2:D3:E4:F5"`).
#[must_use]
pub fn format_mac_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() || bytes.iter().all(|&b| b == 0) {
        return String::new();
    }
    let mut out = String::with_capacity(bytes.len() * 3);
    for (idx, &byte) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(':');
        }
        out.push_str(&crate::encode_hex_upper(&[byte]));
    }
    out
}

/// Returns `true` when `ip` is a routable/LAN `IPv4` address (not empty, loopback, unspecified, or `APIPA`).
#[must_use]
pub fn is_usable_ipv4(ip: &str) -> bool {
    let trimmed = ip.trim();
    !trimmed.is_empty()
        && trimmed != "0.0.0.0"
        && !trimmed.starts_with("127.")
        && !trimmed.starts_with("169.254.")
}

/// Returns `true` if `pnp_instance_id` belongs to physical bus hardware (`PCI\`, `USB\`, `ACPI\`, `SD\`).
#[must_use]
pub fn is_physical_pnp_id(pnp_instance_id: &str) -> bool {
    let upper = pnp_instance_id.trim().to_ascii_uppercase();
    upper.starts_with("PCI\\")
        || upper.starts_with("USB\\")
        || upper.starts_with("ACPI\\")
        || upper.starts_with("SD\\")
}

/// Returns `true` if the adapter name/description looks like a local virtual switch (`Hyper-V`, `WSL`, `VMware`, `VirtualBox`).
#[must_use]
pub fn is_virtual_switch_name(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "vethernet",
        "hyper-v",
        "wsl",
        "vmware",
        "virtualbox",
        "vbox",
        "docker",
        "npcap",
        "loopback",
        "bluetooth",
        "wan miniport",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Classifies an OS interface into `NETWORK_KIND_WIFI` or `NETWORK_KIND_ETHERNET`.
#[must_use]
pub fn classify_adapter_kind(if_type: u32, friendly_name: &str, description: &str) -> u8 {
    if if_type == IF_TYPE_WIFI {
        return NETWORK_KIND_WIFI;
    }
    let lower_name = friendly_name.to_ascii_lowercase();
    let lower_desc = description.to_ascii_lowercase();
    if lower_name.contains("wi-fi")
        || lower_name.contains("wifi")
        || lower_name.contains("wlan")
        || lower_desc.contains("wi-fi")
        || lower_desc.contains("wireless")
        || lower_desc.contains("802.11")
    {
        return NETWORK_KIND_WIFI;
    }
    NETWORK_KIND_ETHERNET
}

fn score_primary_adapter(adapter: &RawAdapterInput) -> i32 {
    if !adapter.flags.admin_enabled || !adapter.flags.is_up || adapter.if_type == IF_TYPE_LOOPBACK {
        return -1;
    }
    let has_ip = is_usable_ipv4(&adapter.ipv4) || !adapter.ipv6.trim().is_empty();
    let has_gw = !adapter.gateway.trim().is_empty();
    let virtual_sw = is_virtual_switch_name(&adapter.friendly_name)
        || is_virtual_switch_name(&adapter.description);
    let mut score = 10;
    if has_ip {
        score += 200;
    }
    if has_gw {
        score += 1000;
        if adapter.ipv4_metric > 0 {
            let clamped = i32::try_from(adapter.ipv4_metric.min(280)).unwrap_or(280);
            score += 300 - clamped;
        }
    }
    let kind = classify_adapter_kind(
        adapter.if_type,
        &adapter.friendly_name,
        &adapter.description,
    );
    score += match kind {
        NETWORK_KIND_ETHERNET if adapter.if_type == IF_TYPE_ETHERNET => 80,
        NETWORK_KIND_WIFI => 50 + i32::from(!adapter.wifi_ssid.is_empty()) * 15,
        _ if adapter.if_type == IF_TYPE_TUNNEL => 20,
        _ => 30,
    };
    if virtual_sw && !has_gw {
        score -= 400;
    }
    score
}

/// Selects the highest-priority active adapter index, or `None` when completely disconnected.
#[must_use]
pub fn select_primary_index(adapters: &[RawAdapterInput]) -> Option<usize> {
    adapters
        .iter()
        .enumerate()
        .filter_map(|(idx, a)| {
            let s = score_primary_adapter(a);
            (s > 0).then_some((idx, s))
        })
        .max_by_key(|&(_, s)| s)
        .map(|(idx, _)| idx)
}

/// Classifies active `DNS` servers into one of the `DNS_PRESET_*` constants.
#[must_use]
pub fn detect_dns_preset(dns_servers: &[String], dns_from_dhcp: bool) -> u8 {
    if dns_from_dhcp {
        return DNS_PRESET_DHCP;
    }
    let Some(first) = dns_servers.first().map(|s| s.trim()) else {
        return DNS_PRESET_DHCP;
    };
    match first {
        "1.1.1.1" | "1.0.0.1" => DNS_PRESET_CLOUDFLARE,
        "8.8.8.8" | "8.8.4.4" => DNS_PRESET_GOOGLE,
        "9.9.9.9" | "149.112.112.112" => DNS_PRESET_QUAD9,
        "94.140.14.14" | "94.140.15.15" => DNS_PRESET_ADGUARD,
        _ => DNS_PRESET_CUSTOM,
    }
}

/// Returns `(primary_ipv4, secondary_ipv4)` for a static `DNS` preset ID.
#[must_use]
pub const fn dns_preset_pair(preset: u8) -> Option<(&'static str, &'static str)> {
    match preset {
        DNS_PRESET_CLOUDFLARE => Some(("1.1.1.1", "1.0.0.1")),
        DNS_PRESET_GOOGLE => Some(("8.8.8.8", "8.8.4.4")),
        DNS_PRESET_QUAD9 => Some(("9.9.9.9", "149.112.112.112")),
        DNS_PRESET_ADGUARD => Some(("94.140.14.14", "94.140.15.15")),
        _ => None,
    }
}

/// Validates an adapter friendly name against command-injection characters before passing to `netsh`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if the name is empty or contains quotes/control characters.
pub fn validate_interface_name(name: &str) -> Result<&str, VnCoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.chars().any(|c| {
            matches!(
                c,
                '"' | '&' | '|' | ';' | '%' | '!' | '^' | '<' | '>' | '\r' | '\n'
            ) || c.is_control()
        })
    {
        return Err(VnCoreError::InvalidArg("invalid interface name"));
    }
    Ok(trimmed)
}

/// Builds validated `netsh.exe` command-line arguments to enable or disable an adapter directly.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `interface_name` is invalid.
pub fn build_netsh_adapter_toggle_cmdline(
    interface_name: &str,
    enable: bool,
) -> Result<String, VnCoreError> {
    let iface = validate_interface_name(interface_name)?;
    let state = if enable { "enabled" } else { "disabled" };
    Ok(format!(
        "interface set interface name=\"{iface}\" admin={state}"
    ))
}

/// Builds a validated `cmd.exe /c` script prioritizing `preferred_iface` route metric over `secondary_iface`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if either interface name is invalid.
pub fn build_netsh_route_priority_script(
    preferred_iface: &str,
    secondary_iface: Option<&str>,
    enable_preferred: bool,
) -> Result<String, VnCoreError> {
    let pref = validate_interface_name(preferred_iface)?;
    let mut parts = Vec::with_capacity(3);
    if enable_preferred {
        parts.push(format!(
            "netsh interface set interface name=\"{pref}\" admin=enabled"
        ));
    }
    parts.push(format!(
        "netsh interface ipv4 set interface \"{pref}\" metric=5"
    ));
    if let Some(sec_raw) = secondary_iface
        && !sec_raw.trim().is_empty()
    {
        let sec = validate_interface_name(sec_raw)?;
        parts.push(format!(
            "netsh interface ipv4 set interface \"{sec}\" metric=45"
        ));
    }
    Ok(format!("/c {}", parts.join(" & ")))
}

/// Builds a validated `cmd.exe /c` argument string applying a `DNS` preset via `netsh`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `interface_name` or `preset` is invalid.
pub fn build_netsh_dns_script(interface_name: &str, preset: u8) -> Result<String, VnCoreError> {
    let iface = validate_interface_name(interface_name)?;
    if preset == DNS_PRESET_DHCP {
        return Ok(format!(
            "/c netsh interface ipv4 set dnsservers name=\"{iface}\" source=dhcp & ipconfig /flushdns"
        ));
    }
    let (primary, secondary) =
        dns_preset_pair(preset).ok_or(VnCoreError::InvalidArg("unsupported dns preset"))?;
    Ok(format!(
        "/c netsh interface ipv4 set dnsservers name=\"{iface}\" static {primary} primary validate=no & netsh interface ipv4 add dnsservers name=\"{iface}\" {secondary} index=2 validate=no & ipconfig /flushdns"
    ))
}

fn merge_wifi_entry(merged: &mut Vec<WifiNetworkEntry>, mut item: WifiNetworkEntry) {
    let trimmed = item.ssid.trim().to_owned();
    if trimmed.is_empty() {
        return;
    }
    item.ssid = trimmed;
    item.signal_percent = item.signal_percent.min(100);
    item.signal_bars = wifi_signal_to_bars(item.signal_percent).max(1);
    if let Some(existing) = merged.iter_mut().find(|e| e.ssid == item.ssid) {
        existing.connected |= item.connected;
        existing.has_profile |= item.has_profile;
        existing.secured |= item.secured;
        if existing.profile_name.is_empty() && !item.profile_name.is_empty() {
            existing.profile_name = item.profile_name;
        }
        if item.signal_percent > existing.signal_percent {
            existing.signal_percent = item.signal_percent;
            existing.signal_bars = item.signal_bars;
        }
    } else {
        merged.push(item);
    }
}

/// Deduplicates `Wi-Fi` `SSID` entries, keeping highest signal strength and putting active/saved networks first.
#[must_use]
pub fn normalize_wifi_networks(entries: Vec<WifiNetworkEntry>) -> Vec<WifiNetworkEntry> {
    let mut merged: Vec<WifiNetworkEntry> = Vec::new();
    for item in entries {
        merge_wifi_entry(&mut merged, item);
    }
    merged.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.has_profile.cmp(&a.has_profile))
            .then_with(|| b.signal_percent.cmp(&a.signal_percent))
            .then_with(|| a.ssid.cmp(&b.ssid))
    });
    merged.truncate(MAX_WIFI_MENU_NETWORKS);
    merged
}

fn summarize_adapters(
    adapters: &[RawAdapterInput],
    primary_idx: Option<usize>,
) -> Vec<NetworkAdapterSummary> {
    let mut list: Vec<NetworkAdapterSummary> = adapters
        .iter()
        .enumerate()
        .filter(|(_, a)| a.if_type != IF_TYPE_LOOPBACK && !a.friendly_name.trim().is_empty())
        .map(|(idx, a)| summarize_single_adapter(a, primary_idx == Some(idx)))
        .collect();
    list.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| b.is_physical.cmp(&a.is_physical))
            .then_with(|| b.is_up.cmp(&a.is_up))
            .then_with(|| b.admin_enabled.cmp(&a.admin_enabled))
            .then_with(|| a.friendly_name.cmp(&b.friendly_name))
    });
    list
}

fn summarize_single_adapter(a: &RawAdapterInput, is_primary: bool) -> NetworkAdapterSummary {
    let speed_bps = a.rx_bps.max(a.tx_bps);
    let kind = classify_adapter_kind(a.if_type, &a.friendly_name, &a.description);
    let physical = a.flags.is_physical
        && !is_virtual_switch_name(&a.friendly_name)
        && !is_virtual_switch_name(&a.description);
    NetworkAdapterSummary {
        if_index: a.if_index,
        friendly_name: a.friendly_name.clone(),
        description: a.description.clone(),
        kind,
        admin_enabled: a.flags.admin_enabled,
        is_up: a.flags.is_up,
        media_connected: a.flags.media_connected || a.flags.is_up,
        is_physical: physical,
        is_primary,
        ipv4: a.ipv4.clone(),
        link_speed_label: if a.flags.is_up {
            format_link_speed(speed_bps)
        } else {
            String::new()
        },
    }
}

fn compute_wifi_bars(kind: u8, wifi_signal_percent: u8) -> u8 {
    if kind != NETWORK_KIND_WIFI {
        return 0;
    }
    let pct = if wifi_signal_percent > 0 {
        wifi_signal_percent
    } else {
        85
    };
    wifi_signal_to_bars(pct)
}

fn populate_primary_details(
    snap: &mut NetworkStatusSnapshot,
    primary: &RawAdapterInput,
    os_has_internet: Option<bool>,
) {
    let kind = classify_adapter_kind(
        primary.if_type,
        &primary.friendly_name,
        &primary.description,
    );
    let fallback_inet = is_usable_ipv4(&primary.ipv4) && !primary.gateway.trim().is_empty();
    snap.kind = kind;
    snap.has_internet = os_has_internet.unwrap_or(fallback_inet);
    snap.if_index = primary.if_index;
    snap.adapter_friendly_name
        .clone_from(&primary.friendly_name);
    snap.adapter_description.clone_from(&primary.description);
    snap.ssid.clone_from(&primary.wifi_ssid);
    snap.wifi_signal_percent = primary.wifi_signal_percent.min(100);
    snap.signal_bars = compute_wifi_bars(kind, snap.wifi_signal_percent);
    snap.primary_title = if kind == NETWORK_KIND_WIFI && !primary.wifi_ssid.trim().is_empty() {
        primary.wifi_ssid.trim().to_owned()
    } else {
        primary.friendly_name.trim().to_owned()
    };
    populate_primary_addresses(snap, primary);
}

fn populate_primary_addresses(snap: &mut NetworkStatusSnapshot, primary: &RawAdapterInput) {
    snap.link_speed_label = format_link_speed(primary.rx_bps.max(primary.tx_bps));
    snap.ipv4.clone_from(&primary.ipv4);
    snap.ipv4_cidr = if !primary.ipv4.is_empty() && primary.ipv4_prefix > 0 {
        format!("{}/{}", primary.ipv4, primary.ipv4_prefix)
    } else {
        primary.ipv4.clone()
    };
    snap.ipv6.clone_from(&primary.ipv6);
    snap.gateway.clone_from(&primary.gateway);
    snap.dns_summary = primary.dns_servers.join(", ");
    snap.active_dns_preset = detect_dns_preset(&primary.dns_servers, primary.flags.dns_from_dhcp);
    snap.mac_address.clone_from(&primary.mac_address);
}

/// Evaluates raw OS telemetry into a complete, deterministic [`NetworkStatusSnapshot`].
#[must_use]
pub fn evaluate_network_status(input: NetworkEvalInput) -> NetworkStatusSnapshot {
    let primary_idx = select_primary_index(&input.adapters);
    let summaries = summarize_adapters(&input.adapters, primary_idx);
    let any_wifi_nic = summaries.iter().any(|a| a.kind == NETWORK_KIND_WIFI);
    let any_wifi_admin_on = summaries
        .iter()
        .any(|a| a.kind == NETWORK_KIND_WIFI && a.admin_enabled);
    let has_eth_hw = summaries
        .iter()
        .any(|a| a.kind == NETWORK_KIND_ETHERNET && a.is_physical);
    let mut snap = NetworkStatusSnapshot {
        kind: NETWORK_KIND_DISCONNECTED,
        proxy_enabled: input.proxy.enabled,
        proxy_server: input.proxy.server,
        has_wifi_hardware: input.has_wifi_hardware || any_wifi_nic,
        wifi_enabled: input.wifi_radio_enabled && (input.has_wifi_hardware || any_wifi_admin_on),
        has_ethernet_hardware: has_eth_hw,
        adapters: summaries,
        wifi_networks: normalize_wifi_networks(input.wifi_networks),
        ..NetworkStatusSnapshot::default()
    };
    if let Some(idx) = primary_idx
        && let Some(primary) = input.adapters.get(idx)
    {
        populate_primary_details(&mut snap, primary, input.os_has_internet);
    }
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_disabled_eth() -> RawAdapterInput {
        RawAdapterInput {
            if_type: IF_TYPE_ETHERNET,
            flags: AdapterStateFlags {
                admin_enabled: false,
                is_up: false,
                media_connected: false,
                is_physical: true,
                dns_from_dhcp: true,
            },
            friendly_name: "Ethernet".to_owned(),
            description: "Realtek PCIe 2.5GbE Family Controller".to_owned(),
            ..RawAdapterInput::default()
        }
    }

    #[test]
    fn prefers_lower_metric_ethernet_and_keeps_disabled_ethernet_visible() {
        let wifi = RawAdapterInput {
            if_index: 12,
            if_type: IF_TYPE_WIFI,
            ipv4_metric: 35,
            flags: AdapterStateFlags {
                admin_enabled: true,
                is_up: true,
                media_connected: true,
                is_physical: true,
                dns_from_dhcp: false,
            },
            friendly_name: "Wi-Fi".to_owned(),
            description: "Intel(R) Wi-Fi 6E AX211".to_owned(),
            ipv4: "192.168.1.25".to_owned(),
            ipv4_prefix: 24,
            gateway: "192.168.1.1".to_owned(),
            dns_servers: vec!["1.1.1.1".to_owned()],
            wifi_ssid: "Studio_5G".to_owned(),
            wifi_signal_percent: 88,
            rx_bps: 866_700_000,
            ..RawAdapterInput::default()
        };
        let snap = evaluate_network_status(NetworkEvalInput {
            os_has_internet: Some(true),
            has_wifi_hardware: true,
            wifi_radio_enabled: true,
            adapters: vec![sample_disabled_eth(), wifi],
            ..NetworkEvalInput::default()
        });
        assert_eq!(snap.kind, NETWORK_KIND_WIFI);
        assert!(snap.has_ethernet_hardware);
        assert!(snap.wifi_enabled);
        assert_eq!(snap.adapters.len(), 2);
        assert!(!snap.adapters[1].admin_enabled);
    }

    #[test]
    fn validates_toggle_and_priority_scripts() {
        assert!(is_physical_pnp_id("PCI\\VEN_10EC&DEV_8125"));
        assert!(!is_physical_pnp_id("ROOT\\NET\\0000"));
        let cmd = build_netsh_adapter_toggle_cmdline("Ethernet", false);
        assert!(cmd.is_ok());
        let prio = build_netsh_route_priority_script("Ethernet", Some("Wi-Fi"), true);
        assert!(prio.is_ok());
        for bad in [
            "Eth%PATH%",
            "Eth!PATH!",
            "Eth^name",
            "Eth<name",
            "Eth>name",
            "Eth\r\nname",
            "Eth\"&whoami",
        ] {
            assert!(validate_interface_name(bad).is_err(), "{bad}");
            assert!(build_netsh_dns_script(bad, 1).is_err(), "{bad}");
        }
    }
}
