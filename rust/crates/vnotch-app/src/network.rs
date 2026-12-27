//! Control Center menu model from MainWindow.Network.cs. Each action owns the
//! target seen at pointer down so a refresh cannot redirect it to a new row.
use std::sync::Arc;
use vnotch_core::i18n::LocaleService;
use vnotch_core::network::{
    DNS_PRESET_ADGUARD, DNS_PRESET_CLOUDFLARE, DNS_PRESET_DHCP, DNS_PRESET_GOOGLE,
    DNS_PRESET_QUAD9, NETWORK_KIND_ETHERNET as LAN, NETWORK_KIND_WIFI as WIFI,
    NetworkStatusSnapshot, dns_preset_pair,
};
use vnotch_rust::events::{SharedSlice, share_slice};
use vnotch_rust::sys::m05::network as net;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_and_unplugged_controls_cannot_trigger_actions() {
        let locale = LocaleService::new(&[]);
        let data = Snapshot::default();
        let rows = data.rows(Page::Network, &locale, false);
        assert!(rows.iter().any(|r| r.icon == Icon::Offline && !r.enabled()));
        assert!(!rows.iter().any(|r| matches!(
            r.action,
            Action::Copy(_) | Action::Open(Page::Dns | Page::Wifi)
        )));
        let rows = sample().rows(Page::Network, &locale, false);
        assert!(
            rows.iter()
                .any(|r| r.icon == Icon::Ethernet && !r.enabled())
        );
    }

    #[test]
    fn local_only_hides_public_ip_and_address_rows_never_show_ip() {
        let locale = LocaleService::new(&[]);
        let data = sample();
        for local in [true, false] {
            let rows = data.rows(Page::Details, &locale, local);
            assert_eq!(rows.iter().any(|r| r.action == Action::PublicIp), !local);
            assert!(
                rows.iter()
                    .any(|r| r.detail.is_empty()
                        && r.action == Action::Copy(data.status.ipv4.clone()))
            );
            assert_eq!(
                local,
                matches!(
                    data.rows(Page::Diagnostics, &locale, local)[0].action,
                    Action::Latency(true)
                )
            );
        }
    }

    #[test]
    fn profile_adapter_and_dns_actions_keep_the_backend_contract() {
        let locale = LocaleService::new(&[]);
        let mut data = sample();
        data.status.wifi_networks[1].profile_name = "Profile 1".into();
        let wifi = data.rows(Page::Wifi, &locale, true);
        assert_eq!(wifi[0].action, Action::Selected);
        assert_eq!(
            wifi[1].action,
            request(net::NET_ACTION_CONNECT_WIFI, "Profile 1", 1600)
        );
        assert_eq!(
            data.rows(Page::Adapters, &locale, true)[0].action,
            request(net::NET_ACTION_SET_ADAPTER_ENABLED, "0\nWi-Fi", 1400)
        );
        let dns = data.rows(Page::Dns, &locale, true);
        assert_eq!(dns[2].action, Action::Selected);
        assert_eq!(
            dns[3].action,
            request(net::NET_ACTION_APPLY_DNS_PRESET, "3\nWi-Fi", 1200)
        );
    }

    #[test]
    fn shared_network_snapshot_and_rows_preserve_arc_pointer_identity() {
        let locale = LocaleService::new(&[]);
        let shared = sample().share();
        let cloned = Arc::clone(&shared);
        assert_eq!(Arc::as_ptr(&shared), Arc::as_ptr(&cloned));
        let rows = shared.rows_shared(Page::Wifi, &locale, true);
        let rows_clone = Arc::clone(&rows);
        assert_eq!(rows.as_ptr(), rows_clone.as_ptr());
        assert!(!rows.is_empty());
    }
}

#[allow(
    dead_code,
    reason = "Additive zero-copy snapshot alias for network status views"
)]
pub type SharedSnapshot = Arc<Snapshot>;
#[allow(
    dead_code,
    reason = "Additive zero-copy row slice alias for network menu views"
)]
pub type SharedRows = SharedSlice<Row>;

#[derive(Default, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub status: NetworkStatusSnapshot,
    pub airplane: Option<bool>,
}

impl Snapshot {
    #[allow(
        dead_code,
        reason = "Additive zero-copy snapshot sharing helper for network views"
    )]
    pub fn share(self) -> SharedSnapshot {
        Arc::new(self)
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy row list snapshot helper for network views"
    )]
    pub fn rows_shared(&self, page: Page, locale: &LocaleService, local_only: bool) -> SharedRows {
        share_slice(self.rows(page, locale, local_only))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Network,
    Wifi,
    Adapters,
    Details,
    Dns,
    Proxy,
    Diagnostics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Disabled,
    Selected,
    Open(Page),
    Copy(String),
    PublicIp,
    Latency(bool),
    Airplane(bool),
    Request {
        code: u32,
        argument: String,
        delay_ms: u64,
    },
}

fn request(code: u32, argument: &str, delay_ms: u64) -> Action {
    Action::Request {
        code,
        argument: argument.into(),
        delay_ms,
    }
}

fn settings(target: &str) -> Action {
    request(net::NET_ACTION_OPEN_TARGET, target, 450)
}

// Order matches CaptureNetworkMenu's atlas.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Airplane,
    Wifi,
    Ethernet,
    Offline,
    Adapters,
    Copy,
    Info,
    Dns,
    Proxy,
    Tools,
    Settings,
    Exit,
    Hotspot,
    Restart,
    Reset,
    Check,
    Arrow,
    None,
    Divider,
}

pub struct Row {
    pub title: String,
    pub detail: String,
    pub icon: Icon,
    pub checked: bool,
    pub action: Action,
}

impl Row {
    fn new(icon: Icon, title: String, detail: impl Into<String>, action: Action) -> Self {
        Self {
            icon,
            title,
            detail: detail.into(),
            checked: action == Action::Selected,
            action,
        }
    }

    fn separator() -> Self {
        Self::new(Icon::Divider, String::new(), "", Action::Disabled)
    }

    pub fn enabled(&self) -> bool {
        self.action != Action::Disabled
    }

    pub fn height(&self) -> f64 {
        match self.icon {
            // ItemsControl adds a two-DIP margin on each side. MenuItem submenus do not.
            Icon::Divider => 11.0,
            Icon::None => 30.0,
            _ => 36.0,
        }
    }
}

fn dns_hint(preset: u8) -> &'static str {
    if preset == DNS_PRESET_DHCP {
        "DHCP"
    } else {
        dns_preset_pair(preset).map_or("", |pair| pair.0)
    }
}

fn copy(value: &str) -> Action {
    if value.trim().is_empty() {
        Action::Disabled
    } else {
        Action::Copy(value.into())
    }
}

fn with_suffix(label: String, detail: &str) -> String {
    if detail.trim().is_empty() {
        label
    } else {
        format!("{label} · {detail}")
    }
}

struct Labels<'a>(&'a LocaleService);

impl Labels<'_> {
    fn get(&self, key: &str) -> String {
        self.0.get(&format!("network.{key}"))
    }
    fn toggle(&self, enabled: bool) -> String {
        self.get(if enabled { "on" } else { "off" })
    }

    fn connection(&self, s: &NetworkStatusSnapshot, kind: u8) -> Row {
        let (icon, name) = if kind == WIFI {
            (Icon::Wifi, "wifi")
        } else {
            (Icon::Ethernet, "ethernet")
        };
        let title = if s.primary_title.trim().is_empty() {
            self.get(name)
        } else {
            s.primary_title.clone()
        };
        let reach = self.get(if s.has_internet {
            "internet"
        } else {
            "noInternet"
        });
        Row::new(
            icon,
            title,
            with_suffix(reach, &s.link_speed_label),
            Action::Selected,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep each WPF menu's ordered rows and action bindings together"
    )]
    fn modes(&self, rows: &mut Vec<Row>, s: &NetworkStatusSnapshot) {
        let has_wifi = s.has_wifi_hardware || s.kind == WIFI;
        let eth = s
            .adapters
            .iter()
            .find(|a| a.kind == LAN && (a.is_physical || a.is_primary));
        if !has_wifi && eth.is_none() && s.kind == 0 {
            rows.push(Row::new(
                Icon::Offline,
                self.get("disconnected"),
                self.get("offline"),
                Action::Disabled,
            ));
        }
        if s.kind == WIFI {
            rows.push(self.connection(s, WIFI));
        } else if has_wifi {
            let name = s
                .adapters
                .iter()
                .find(|a| a.kind == WIFI)
                .map_or("", |a| a.friendly_name.as_str());
            rows.push(Row::new(
                Icon::Wifi,
                self.get("switchToWifi"),
                self.get(if s.wifi_enabled { "ready" } else { "off" }),
                request(net::NET_ACTION_SWITCH_TO_WIFI, name, 1800),
            ));
        }
        if s.kind == LAN {
            rows.push(self.connection(s, LAN));
        } else if let Some(a) = eth {
            let available = !a.admin_enabled || a.is_up || a.media_connected;
            let detail = if !a.admin_enabled {
                self.get("disabled")
            } else if available {
                with_suffix(self.get("ready"), &a.link_speed_label)
            } else {
                self.get("unplugged")
            };
            let action = if available {
                request(net::NET_ACTION_SWITCH_TO_ETHERNET, &a.friendly_name, 1600)
            } else {
                Action::Disabled
            };
            rows.push(Row::new(
                Icon::Ethernet,
                self.get(if available {
                    "switchToEthernet"
                } else {
                    "ethernet"
                }),
                detail,
                action,
            ));
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep each WPF menu's ordered rows and action bindings together"
    )]
    fn main(&self, data: &Snapshot) -> Vec<Row> {
        let s = &data.status;
        let action = data.airplane.map_or_else(
            || settings("ms-settings:network-airplanemode"),
            |on| Action::Airplane(!on),
        );
        let mut airplane = Row::new(
            Icon::Airplane,
            self.get("airplaneMode"),
            data.airplane.map_or_else(String::new, |v| self.toggle(v)),
            action,
        );
        airplane.checked = data.airplane == Some(true);
        let mut rows = vec![airplane];
        self.modes(&mut rows, s);
        rows.push(Row::separator());
        if s.has_wifi_hardware || s.kind == WIFI {
            let hint = if s.wifi_enabled && s.kind == WIFI && s.wifi_signal_percent > 0 {
                format!("{}%", s.wifi_signal_percent)
            } else {
                self.toggle(s.wifi_enabled)
            };
            rows.push(Row::new(
                Icon::Wifi,
                self.get("wifiNetworks"),
                hint,
                Action::Open(Page::Wifi),
            ));
        }
        if !s.adapters.is_empty() {
            rows.push(Row::new(
                Icon::Adapters,
                self.get("adapters"),
                s.adapters.len().to_string(),
                Action::Open(Page::Adapters),
            ));
        }
        rows.extend([
            Row::separator(),
            Row::new(Icon::Copy, self.get("copyIpv4"), "", copy(&s.ipv4)),
            Row::new(
                Icon::Info,
                self.get("details"),
                "",
                Action::Open(Page::Details),
            ),
            Row::new(
                Icon::Dns,
                self.get("quickDns"),
                dns_hint(s.active_dns_preset),
                if s.adapter_friendly_name.trim().is_empty() {
                    Action::Disabled
                } else {
                    Action::Open(Page::Dns)
                },
            ),
            Row::new(
                Icon::Proxy,
                self.get("proxyVpn"),
                self.toggle(s.proxy_enabled),
                Action::Open(Page::Proxy),
            ),
            Row::new(
                Icon::Tools,
                self.get("diagnostics"),
                "",
                Action::Open(Page::Diagnostics),
            ),
            Row::separator(),
            Row::new(
                Icon::None,
                self.get("settings") + "…",
                "",
                settings("ms-settings:network-status"),
            ),
        ]);
        rows
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep each WPF menu's ordered rows and action bindings together"
    )]
    fn wifi(&self, s: &NetworkStatusSnapshot) -> Vec<Row> {
        let mut rows = Vec::new();
        for item in &s.wifi_networks {
            let level = format!("{}%", item.signal_percent);
            let hint = if item.connected {
                with_suffix(self.get("connected"), &level)
            } else if item.has_profile {
                with_suffix(self.get("saved"), &level)
            } else {
                level
            };
            let profile = if item.profile_name.trim().is_empty() {
                &item.ssid
            } else {
                &item.profile_name
            };
            let action = if item.connected {
                Action::Selected
            } else {
                request(net::NET_ACTION_CONNECT_WIFI, profile, 1600)
            };
            rows.push(Row::new(Icon::Wifi, item.ssid.clone(), hint, action));
        }
        if !rows.is_empty() {
            rows.push(Row::separator());
        }
        if s.kind == WIFI {
            rows.push(Row::new(
                Icon::Offline,
                self.get("disconnectWifi"),
                "",
                request(net::NET_ACTION_DISCONNECT_WIFI, "", 900),
            ));
        }
        let (icon, key, value, delay) = if s.wifi_enabled {
            (Icon::Exit, "turnOffWifi", "0", 700)
        } else {
            (Icon::Wifi, "turnOnWifi", "1", 1500)
        };
        rows.push(Row::new(
            icon,
            self.get(key),
            self.toggle(s.wifi_enabled),
            request(net::NET_ACTION_SET_WIFI_ENABLED, value, delay),
        ));
        rows
    }

    fn panel(&self) -> Row {
        Row::new(
            Icon::Settings,
            self.get("adapterControlPanel"),
            "ncpa.cpl",
            settings("ncpa.cpl"),
        )
    }

    fn adapters(&self, s: &NetworkStatusSnapshot) -> Vec<Row> {
        let mut rows = Vec::new();
        for a in &s.adapters {
            let on = a.admin_enabled && (a.kind != WIFI || s.wifi_enabled);
            let detail = if !on {
                self.get("clickToEnable")
            } else if a.is_primary || a.is_up {
                self.get("clickToDisable")
            } else {
                with_suffix(self.get("unplugged"), &self.get("clickToDisable"))
            };
            let icon = if a.kind != WIFI {
                Icon::Ethernet
            } else if on {
                Icon::Wifi
            } else {
                Icon::Offline
            };
            let arg = format!("{}\n{}", u8::from(!on), a.friendly_name);
            let mut row = Row::new(
                icon,
                a.friendly_name.clone(),
                detail,
                request(net::NET_ACTION_SET_ADAPTER_ENABLED, &arg, 1400),
            );
            row.checked = on && a.is_primary;
            rows.push(row);
        }
        rows.extend([Row::separator(), self.panel()]);
        rows
    }

    fn details(&self, s: &NetworkStatusSnapshot, local: bool) -> Vec<Row> {
        let mut rows = Vec::new();
        for (key, value) in [
            ("adapter", &s.adapter_description),
            ("ipv4", &s.ipv4),
            ("ipv6", &s.ipv6),
            ("gateway", &s.gateway),
            ("dns", &s.dns_summary),
            ("mac", &s.mac_address),
            ("linkSpeed", &s.link_speed_label),
        ] {
            if key == "ipv6" && value.trim().is_empty() {
                continue;
            }
            let detail = if matches!(key, "ipv4" | "ipv6") {
                ""
            } else if value.trim().is_empty() {
                "—"
            } else {
                value.as_str()
            };
            rows.push(Row::new(Icon::Copy, self.get(key), detail, copy(value)));
        }
        if !local && s.has_internet {
            rows.extend([
                Row::separator(),
                Row::new(Icon::Copy, self.get("copyPublicIp"), "", Action::PublicIp),
            ]);
        }
        rows
    }

    fn dns(&self, s: &NetworkStatusSnapshot) -> Vec<Row> {
        let mut rows = Vec::new();
        for (id, title) in [
            (DNS_PRESET_DHCP, self.get("dnsAutomatic")),
            (DNS_PRESET_CLOUDFLARE, "Cloudflare".into()),
            (DNS_PRESET_GOOGLE, "Google".into()),
            (DNS_PRESET_QUAD9, "Quad9".into()),
            (DNS_PRESET_ADGUARD, "AdGuard".into()),
        ] {
            let action = if id == s.active_dns_preset {
                Action::Selected
            } else {
                request(
                    net::NET_ACTION_APPLY_DNS_PRESET,
                    &format!("{id}\n{}", s.adapter_friendly_name),
                    1200,
                )
            };
            rows.push(Row::new(Icon::Dns, title, dns_hint(id), action));
            if id == DNS_PRESET_DHCP {
                rows.push(Row::separator());
            }
        }
        rows
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep each WPF menu's ordered rows and action bindings together"
    )]
    fn proxy(&self, s: &NetworkStatusSnapshot) -> Vec<Row> {
        let mut hint = self.get(if s.proxy_enabled {
            "clickToDisable"
        } else {
            "clickToEnable"
        });
        if s.proxy_enabled && !s.proxy_server.trim().is_empty() {
            hint = with_suffix(s.proxy_server.clone(), &hint);
        }
        let mut toggle = Row::new(
            Icon::Proxy,
            self.get("systemProxy"),
            hint,
            request(net::NET_ACTION_TOGGLE_PROXY, "", 250),
        );
        toggle.checked = s.proxy_enabled;
        vec![
            toggle,
            Row::separator(),
            Row::new(
                Icon::Settings,
                self.get("proxySettings"),
                "",
                settings("ms-settings:network-proxy"),
            ),
            Row::new(
                Icon::Proxy,
                self.get("vpnSettings"),
                "",
                settings("ms-settings:network-vpn"),
            ),
            Row::new(
                Icon::Hotspot,
                self.get("hotspot"),
                "",
                settings("ms-settings:network-mobilehotspot"),
            ),
        ]
    }

    fn diagnostics(&self, local: bool) -> Vec<Row> {
        vec![
            Row::new(
                Icon::Tools,
                self.get("testLatency"),
                self.get("measuring"),
                Action::Latency(local),
            ),
            Row::new(
                Icon::Restart,
                self.get("flushDns"),
                "",
                request(net::NET_ACTION_FLUSH_DNS, "", 250),
            ),
            Row::new(
                Icon::Adapters,
                self.get("renewDhcp"),
                "",
                request(net::NET_ACTION_RENEW_DHCP, "", 2200),
            ),
            Row::new(
                Icon::Reset,
                self.get("resetStack"),
                "",
                request(net::NET_ACTION_RESET_STACK, "", 1500),
            ),
            Row::separator(),
            self.panel(),
        ]
    }
}

impl Snapshot {
    // The compact query omits scans, proxy and airplane mode. Keep the last full
    // menu until its replacement arrives, unless the active adapter changed.
    pub fn update_header(&mut self, header: Self) {
        if self.status.kind != header.status.kind || self.status.if_index != header.status.if_index
        {
            *self = header;
            return;
        }
        let status = header.status;
        self.status.has_internet = status.has_internet;
        self.status.signal_bars = status.signal_bars;
        self.status.wifi_signal_percent = status.wifi_signal_percent;
        self.status.wifi_enabled = status.wifi_enabled;
        self.status.has_wifi_hardware = status.has_wifi_hardware;
        if !status.primary_title.trim().is_empty() {
            self.status.primary_title = status.primary_title;
        }
    }

    pub fn rows(&self, page: Page, locale: &LocaleService, local: bool) -> Vec<Row> {
        let labels = Labels(locale);
        match page {
            Page::Network => labels.main(self),
            Page::Wifi => labels.wifi(&self.status),
            Page::Adapters => labels.adapters(&self.status),
            Page::Details => labels.details(&self.status, local),
            Page::Dns => labels.dns(&self.status),
            Page::Proxy => labels.proxy(&self.status),
            Page::Diagnostics => labels.diagnostics(local),
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "The complete deterministic snapshot mirrors CaptureNetworkMenu"
)]
pub fn sample() -> Snapshot {
    use vnotch_core::network::{NetworkAdapterSummary, WifiNetworkEntry};
    Snapshot {
        airplane: Some(false),
        status: NetworkStatusSnapshot {
            kind: WIFI,
            has_internet: true,
            wifi_enabled: true,
            has_wifi_hardware: true,
            wifi_signal_percent: 81,
            signal_bars: 3,
            primary_title: "Studio".into(),
            adapter_friendly_name: "Wi-Fi".into(),
            adapter_description: "Wireless LAN".into(),
            link_speed_label: "866 Mbps".into(),
            ipv4: "192.0.2.42".into(),
            gateway: "192.0.2.1".into(),
            dns_summary: "1.1.1.1".into(),
            active_dns_preset: DNS_PRESET_CLOUDFLARE,
            adapters: vec![
                NetworkAdapterSummary {
                    kind: WIFI,
                    friendly_name: "Wi-Fi".into(),
                    admin_enabled: true,
                    is_up: true,
                    is_primary: true,
                    ..Default::default()
                },
                NetworkAdapterSummary {
                    kind: LAN,
                    friendly_name: "Ethernet".into(),
                    admin_enabled: true,
                    is_physical: true,
                    ..Default::default()
                },
            ],
            wifi_networks: vec![
                WifiNetworkEntry {
                    ssid: "Studio".into(),
                    signal_percent: 81,
                    connected: true,
                    ..Default::default()
                },
                WifiNetworkEntry {
                    ssid: "Office".into(),
                    signal_percent: 63,
                    has_profile: true,
                    ..Default::default()
                },
                WifiNetworkEntry {
                    ssid: "Guest".into(),
                    signal_percent: 34,
                    ..Default::default()
                },
            ],
            ..Default::default()
        },
    }
}
