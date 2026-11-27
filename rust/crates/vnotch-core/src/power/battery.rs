//! Battery state normalization, source selection, and Bluetooth device heuristics.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// Device ID constant for the local system battery.
pub const SYSTEM_BATTERY_DEVICE_ID: &str = "";

/// Sentinel device ID selecting the first connected Bluetooth battery device.
pub const AUTO_BLUETOOTH_BATTERY_DEVICE_ID: &str = "__auto_bluetooth__";

/// Maximum plausible charge/discharge rate in milliwatts (`200 W`).
pub const MAX_PLAUSIBLE_RATE_MW: i64 = 200_000;

/// Default auto-dismiss delay for Bluetooth connection toast notifications.
pub const DEFAULT_BT_NOTIFY_DISMISS_MS: u32 = 3_000;

/// Maximum consecutive `DeviceWatcher` restarts before pausing automatic retries.
pub const MAX_BT_CONSECUTIVE_RESTARTS: u32 = 5;

const BASE_RESTART_DELAY_MS: u64 = 500;
const MAX_RESTART_DELAY_MS: u64 = 30_000;

/// Normalized system or Bluetooth battery state snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors C# BatteryInfo JSON DTO schema"
)]
pub struct BatterySnapshot {
    /// Device identifier (`""` for system battery).
    pub device_id: String,
    /// Human-readable device name.
    pub device_name: String,
    /// Battery percentage `0..=100`, or `-1` if unavailable.
    pub percentage: i32,
    /// Whether the battery is actively charging.
    pub is_charging: bool,
    /// Whether external AC power is connected.
    pub is_plugged_in: bool,
    /// Whether Windows battery saver mode is active.
    pub is_battery_saver: bool,
    /// Whether a battery reading is present.
    pub has_battery: bool,
    /// Estimated remaining runtime in minutes, or `-1` if unknown.
    pub remaining_minutes: i32,
    /// Signed charge/discharge rate in watts (positive = charging, negative = discharging).
    pub power_watts: f64,
    /// Whether `power_watts` contains a valid rate reading.
    pub has_power_rate: bool,
}

impl Default for BatterySnapshot {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            device_name: String::new(),
            percentage: -1,
            is_charging: false,
            is_plugged_in: false,
            is_battery_saver: false,
            has_battery: false,
            remaining_minutes: -1,
            power_watts: 0.0,
            has_power_rate: false,
        }
    }
}

impl BatterySnapshot {
    /// Returns `true` when the battery is plugged in and at `>= 99%`.
    #[must_use]
    pub const fn is_fully_charged(&self) -> bool {
        self.has_battery && self.is_plugged_in && self.percentage >= 99
    }

    /// Returns `true` when a present battery is plugged in or charging.
    #[must_use]
    pub const fn is_power_connected(&self) -> bool {
        self.has_battery && (self.is_plugged_in || self.is_charging)
    }

    /// Returns normalized fill ratio in `[0.0, 1.0]` (`0.0` if no battery).
    #[must_use]
    pub fn fill_ratio(&self) -> f64 {
        if self.has_battery {
            (f64::from(self.percentage) / 100.0).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Returns the status glyph for the current battery state.
    #[must_use]
    pub const fn battery_icon(&self) -> &'static str {
        if self.is_power_connected() {
            "⚡"
        } else if self.percentage >= 50 {
            "🔋"
        } else {
            "🪫"
        }
    }

    /// Formats the battery percentage or `"—"` when unavailable.
    #[must_use]
    pub fn percentage_text(&self) -> String {
        if self.percentage < 0 {
            "—".to_owned()
        } else {
            format!("{}%", self.percentage)
        }
    }
}

/// Raw Win32 `SYSTEM_POWER_STATUS` fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemPowerStatusInput {
    /// AC line status (`0` = offline, `1` = online, `255` = unknown).
    pub ac_line_status: u8,
    /// Battery flag bitmask (`8` = charging, `128` = no battery, `255` = unknown).
    pub battery_flag: u8,
    /// Remaining life percentage (`0..=100`, `255` = unknown).
    pub battery_life_percent: u8,
    /// System status flag (`1` = battery saver on).
    pub system_status_flag: u8,
    /// Remaining battery life in seconds, or `-1` if unknown.
    pub battery_life_time: i32,
    /// Full battery life in seconds, or `-1` if unknown.
    pub battery_full_life_time: i32,
}

/// Raw NT `SYSTEM_BATTERY_STATE` fields from `CallNtPowerInformation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtBatteryStateInput {
    /// Non-zero if AC power is online.
    pub ac_on_line: bool,
    /// Non-zero if a battery is physically present.
    pub battery_present: bool,
    /// Non-zero if charging.
    pub charging: bool,
    /// Design/full-charge capacity.
    pub max_capacity: u32,
    /// Current remaining capacity.
    pub remaining_capacity: u32,
    /// Signed charge/discharge rate in mW.
    pub rate: i32,
    /// Estimated remaining seconds.
    pub estimated_time: u32,
}

/// Updates `state` from Win32 `SYSTEM_POWER_STATUS`.
pub fn apply_system_power_status(status: SystemPowerStatusInput, state: &mut BatterySnapshot) {
    let has_battery = status.battery_flag != 255 && (status.battery_flag & 128) == 0;
    state.has_battery = has_battery;
    state.percentage = if has_battery && status.battery_life_percent <= 100 {
        i32::from(status.battery_life_percent)
    } else {
        -1
    };
    state.is_plugged_in = status.ac_line_status == 1;
    state.is_charging = has_battery && (status.battery_flag & 8) != 0;
    state.is_battery_saver = (status.system_status_flag & 1) != 0;
    state.remaining_minutes = if has_battery && status.battery_life_time >= 0 {
        status.battery_life_time / 60
    } else {
        -1
    };
}

/// Updates `state` from NT `SYSTEM_BATTERY_STATE`, recovering missing percentage/rate.
pub fn apply_nt_battery_state(nt: NtBatteryStateInput, state: &mut BatterySnapshot) {
    state.has_battery = nt.battery_present;
    state.is_plugged_in = nt.ac_on_line;
    state.is_charging = nt.battery_present && nt.charging;

    if !nt.battery_present {
        state.percentage = -1;
        state.remaining_minutes = -1;
        state.power_watts = 0.0;
        state.has_power_rate = false;
        return;
    }

    if state.percentage < 0
        && nt.max_capacity > 0
        && nt.max_capacity != u32::MAX
        && nt.remaining_capacity != u32::MAX
    {
        let pct = (u64::from(nt.remaining_capacity) * 100) / u64::from(nt.max_capacity);
        state.percentage = i32::try_from(pct.min(100)).unwrap_or(100);
    }

    let abs_rate = i64::from(nt.rate).abs();
    let has_rate = abs_rate < MAX_PLAUSIBLE_RATE_MW;
    state.has_power_rate = has_rate;
    state.power_watts = if has_rate {
        f64::from(nt.rate) / 1000.0
    } else {
        0.0
    };
}

/// Bluetooth battery device descriptor collected from Windows PnP/GATT.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothBatteryDevice {
    /// Stable device or container identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Battery percentage `0..=100`, or `-1` if unavailable.
    pub percentage: i32,
    /// Whether the device is currently connected.
    pub is_connected: bool,
}

impl BluetoothBatteryDevice {
    /// Returns `true` when the device is connected with a valid `0..=100` reading.
    #[must_use]
    pub const fn has_reading(&self) -> bool {
        self.is_connected && self.percentage >= 0 && self.percentage <= 100
    }
}

/// Selects either the system battery or a matching Bluetooth battery source.
#[must_use]
pub fn select_battery_source(
    system: &BatterySnapshot,
    device_id: &str,
    bt_devices: &[BluetoothBatteryDevice],
) -> BatterySnapshot {
    if device_id.is_empty() {
        return system.clone();
    }

    let automatic = device_id == AUTO_BLUETOOTH_BATTERY_DEVICE_ID;
    let found = if automatic {
        bt_devices.iter().find(|d| d.has_reading())
    } else {
        bt_devices
            .iter()
            .find(|d| d.id.eq_ignore_ascii_case(device_id))
    };

    if automatic && found.is_none() {
        return system.clone();
    }

    let Some(dev) = found else {
        return BatterySnapshot {
            device_id: device_id.to_owned(),
            device_name: device_id.to_owned(),
            percentage: -1,
            has_battery: false,
            is_battery_saver: system.is_battery_saver,
            ..BatterySnapshot::default()
        };
    };

    let has_reading = dev.has_reading();
    BatterySnapshot {
        device_id: dev.id.clone(),
        device_name: dev.name.clone(),
        percentage: if has_reading { dev.percentage } else { -1 },
        has_battery: has_reading,
        is_battery_saver: system.is_battery_saver,
        ..BatterySnapshot::default()
    }
}

/// Parses a single-byte Bluetooth GATT battery percentage (`-1` if invalid or out of range).
#[must_use]
pub const fn parse_bluetooth_battery_percentage(bytes: &[u8]) -> i32 {
    if bytes.len() == 1 && bytes[0] <= 100 {
        bytes[0] as i32
    } else {
        -1
    }
}

/// Bluetooth peripheral category matching `BluetoothDeviceType` in C#.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BluetoothDeviceType {
    /// Unclassified Bluetooth device.
    Unknown = 0,
    /// Earbuds, headphones, or headsets.
    Headphones = 1,
    /// Portable speakers or soundbars.
    Speaker = 2,
    /// Keyboards.
    Keyboard = 3,
    /// Mice or trackpads.
    Mouse = 4,
    /// Game controllers.
    GameController = 5,
    /// Mobile phones.
    Phone = 6,
}

const HEADPHONE_KEYWORDS: &[&str] = &[
    "airpods",
    "buds",
    "earbuds",
    "earpods",
    "wf-",
    "wh-",
    "headphone",
    "earphone",
    "airdots",
    "freebuds",
    "galaxy buds",
    "jabra",
    "beats",
    "bose",
    "sennheiser",
    "sony wf",
    "sony wh",
];

const SPEAKER_KEYWORDS: &[&str] = &[
    "speaker", "soundbar", "jbl", "marshall", "harman", "sonos", "ue boom", "flip",
];

const KEYBOARD_KEYWORDS: &[&str] = &["keyboard", "keychron", "k380", "mx keys"];

const MOUSE_KEYWORDS: &[&str] = &[
    "mouse",
    "mx master",
    "mx anywhere",
    "trackpad",
    "magic mouse",
];

const CONTROLLER_KEYWORDS: &[&str] = &[
    "controller",
    "gamepad",
    "xbox",
    "dualsense",
    "dualshock",
    "pro controller",
    "joy-con",
];

const PHONE_KEYWORDS: &[&str] = &["iphone", "galaxy", "pixel", "phone", "oneplus", "xiaomi"];

fn contains_ascii_icase_any(lower_haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| lower_haystack.contains(n))
}

/// Classifies a Bluetooth device name into a [`BluetoothDeviceType`] via case-insensitive keywords.
#[must_use]
pub fn detect_bluetooth_device_type(name: &str) -> BluetoothDeviceType {
    if name.is_empty() {
        return BluetoothDeviceType::Unknown;
    }
    let lower = name.to_ascii_lowercase();
    let lower = if lower.is_ascii() {
        lower
    } else {
        name.to_lowercase()
    };
    let categories: &[(&[&str], BluetoothDeviceType)] = &[
        (HEADPHONE_KEYWORDS, BluetoothDeviceType::Headphones),
        (SPEAKER_KEYWORDS, BluetoothDeviceType::Speaker),
        (KEYBOARD_KEYWORDS, BluetoothDeviceType::Keyboard),
        (MOUSE_KEYWORDS, BluetoothDeviceType::Mouse),
        (CONTROLLER_KEYWORDS, BluetoothDeviceType::GameController),
        (PHONE_KEYWORDS, BluetoothDeviceType::Phone),
    ];
    for &(keywords, kind) in categories {
        if contains_ascii_icase_any(&lower, keywords) {
            return kind;
        }
    }
    BluetoothDeviceType::Unknown
}

/// Returns the byte index immediately following the last `'#'` or `'\\'` in a `PnP` device ID.
#[must_use]
pub fn extract_bluetooth_name_start_utf8(id: &str) -> usize {
    id.rfind(['#', '\\']).map_or(0, |idx| idx + 1)
}

/// Returns the UTF-16 code-unit index immediately following the last `'#'` or `'\\'` in `id`.
#[must_use]
pub fn extract_bluetooth_name_start_utf16(id: &[u16]) -> usize {
    id.iter()
        .rposition(|&ch| ch == u16::from(b'#') || ch == u16::from(b'\\'))
        .map_or(0, |idx| idx + 1)
}

/// Computes exponential restart backoff delay in milliseconds for `attempt`.
#[must_use]
pub fn compute_bt_restart_delay_ms(attempt: i32) -> u64 {
    let exponent = u32::try_from(attempt.clamp(0, 10)).unwrap_or(0);
    (BASE_RESTART_DELAY_MS << exponent).min(MAX_RESTART_DELAY_MS)
}

/// Raw `PnP` Bluetooth battery candidate used for $O(N \log N)$ deduplication and sorting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawBtBatteryCandidate {
    /// Device instance ID from `CM_Get_Device_ID_ListW`.
    pub instance_id: String,
    /// Resolved container ID or fallback instance ID.
    pub resolved_id: String,
    /// Friendly name or description.
    pub name: String,
    /// Battery percentage `0..=100`.
    pub percentage: i32,
    /// Whether `CM_Get_DevNode_Status` reported connected & problem-free.
    pub devnode_healthy: bool,
}

/// Deduplicates and merges Bluetooth battery candidates against `present_ids` in $O(P + N \log N)$ time.
#[must_use]
pub fn dedup_merge_bt_devices(
    present_ids: &[String],
    candidates: Vec<RawBtBatteryCandidate>,
) -> Vec<BluetoothBatteryDevice> {
    let present_set: HashSet<String> = present_ids.iter().map(|s| s.to_ascii_lowercase()).collect();
    let mut merged: Vec<BluetoothBatteryDevice> = Vec::with_capacity(candidates.len());
    let mut index_by_id: std::collections::HashMap<String, usize> =
        std::collections::HashMap::with_capacity(candidates.len());

    for item in candidates {
        if item.percentage < 0 || item.percentage > 100 {
            continue;
        }
        let is_present = present_set.contains(&item.instance_id.to_ascii_lowercase());
        let is_connected = is_present && item.devnode_healthy;
        let key = item.resolved_id.to_ascii_lowercase();
        let entry = BluetoothBatteryDevice {
            id: item.resolved_id,
            name: item.name,
            percentage: item.percentage,
            is_connected,
        };
        if let Some(&existing_idx) = index_by_id.get(&key) {
            if !merged[existing_idx].is_connected && is_connected {
                merged[existing_idx] = entry;
            }
        } else {
            let idx = merged.len();
            index_by_id.insert(key, idx);
            merged.push(entry);
        }
    }

    merged.sort_unstable_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    merged
}

/// Pure state machine replacing C# `BluetoothNotificationController` locking and timers.
#[derive(Debug, Clone)]
pub struct BluetoothNotificationState {
    is_visible: bool,
    auto_dismiss_ms: u32,
    dismiss_generation: u64,
}

impl Default for BluetoothNotificationState {
    fn default() -> Self {
        Self {
            is_visible: false,
            auto_dismiss_ms: DEFAULT_BT_NOTIFY_DISMISS_MS,
            dismiss_generation: 0,
        }
    }
}

/// Bitflag: device just connected (vs. disconnected).
pub const BT_NOTIFY_FLAG_CONNECTED: u32 = 1 << 0;
/// Bitflag: notch surface is visible.
pub const BT_NOTIFY_FLAG_NOTCH_VISIBLE: u32 = 1 << 1;
/// Bitflag: notch animation is currently running.
pub const BT_NOTIFY_FLAG_ANIMATING: u32 = 1 << 2;
/// Bitflag: notch is expanded.
pub const BT_NOTIFY_FLAG_EXPANDED: u32 = 1 << 3;
/// Bitflag: music card is expanded.
pub const BT_NOTIFY_FLAG_MUSIC_EXPANDED: u32 = 1 << 4;

/// Visibility guard flags for `BluetoothNotificationState::try_show`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BtNotifyShowContext {
    /// Bitmask of `BT_NOTIFY_FLAG_*` flags.
    pub flags: u32,
}

impl BtNotifyShowContext {
    /// Constructs a context from explicit `BT_NOTIFY_FLAG_*` bits.
    #[must_use]
    pub const fn from_flags(flags: u32) -> Self {
        Self { flags }
    }

    /// Returns whether the notification should be shown (visible and idle).
    #[must_use]
    pub const fn can_show(self) -> bool {
        let notch_visible = (self.flags & BT_NOTIFY_FLAG_NOTCH_VISIBLE) != 0;
        let blocked = (self.flags
            & (BT_NOTIFY_FLAG_ANIMATING | BT_NOTIFY_FLAG_EXPANDED | BT_NOTIFY_FLAG_MUSIC_EXPANDED))
            != 0;
        notch_visible && !blocked
    }

    /// Returns whether the event represents a device connection (`true`) or disconnection.
    #[must_use]
    pub const fn is_connected(self) -> bool {
        (self.flags & BT_NOTIFY_FLAG_CONNECTED) != 0
    }
}

impl BluetoothNotificationState {
    /// Returns whether the notification banner is currently visible.
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        self.is_visible
    }

    /// Returns the configured auto-dismiss delay in milliseconds.
    #[must_use]
    pub const fn auto_dismiss_ms(&self) -> u32 {
        self.auto_dismiss_ms
    }

    /// Updates the auto-dismiss duration in milliseconds.
    pub const fn set_auto_dismiss_ms(&mut self, ms: u32) {
        self.auto_dismiss_ms = if ms == 0 {
            DEFAULT_BT_NOTIFY_DISMISS_MS
        } else {
            ms
        };
    }

    /// Attempts to show a Bluetooth notification, returning the new dismiss generation if shown.
    pub const fn try_show(&mut self, ctx: BtNotifyShowContext) -> Option<u64> {
        if !ctx.can_show() {
            return None;
        }
        self.is_visible = true;
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        Some(self.dismiss_generation)
    }

    /// Marks the notification as dismissed and invalidates any pending auto-dismiss generation.
    pub const fn mark_dismissed(&mut self) {
        self.is_visible = false;
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
    }

    /// Expires the notification if `generation` matches the active generation; returns `true` if dismissed.
    pub const fn expire_if_generation(&mut self, generation: u64) -> bool {
        if !self.is_visible || self.dismiss_generation != generation {
            return false;
        }
        self.is_visible = false;
        self.dismiss_generation = self.dismiss_generation.wrapping_add(1);
        true
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn nt_battery_extreme_rate_rejected() {
        let mut s = BatterySnapshot::default();
        apply_nt_battery_state(
            NtBatteryStateInput {
                ac_on_line: true,
                battery_present: true,
                charging: true,
                max_capacity: 0,
                remaining_capacity: 100,
                rate: i32::MIN,
                estimated_time: 0,
            },
            &mut s,
        );
        assert_eq!(s.percentage, -1);
        assert!(!s.has_power_rate);
        assert_eq!(s.power_watts, 0.0);
    }

    #[test]
    fn bt_restart_backoff_clamps_range() {
        assert_eq!(compute_bt_restart_delay_ms(-5), 500);
        assert_eq!(compute_bt_restart_delay_ms(0), 500);
        assert_eq!(compute_bt_restart_delay_ms(1), 1000);
        assert_eq!(compute_bt_restart_delay_ms(10), 30_000);
    }

    #[test]
    fn bt_notification_state_tracks_generations() {
        let mut notif = BluetoothNotificationState::default();
        let blocked = notif.try_show(BtNotifyShowContext::from_flags(
            BT_NOTIFY_FLAG_CONNECTED | BT_NOTIFY_FLAG_NOTCH_VISIBLE | BT_NOTIFY_FLAG_ANIMATING,
        ));
        assert!(blocked.is_none());
        assert!(!notif.is_visible());

        let g1 = notif
            .try_show(BtNotifyShowContext::from_flags(
                BT_NOTIFY_FLAG_CONNECTED | BT_NOTIFY_FLAG_NOTCH_VISIBLE,
            ))
            .unwrap();
        assert!(notif.is_visible());
        let g2 = notif
            .try_show(BtNotifyShowContext::from_flags(
                BT_NOTIFY_FLAG_NOTCH_VISIBLE,
            ))
            .unwrap();
        assert!(!notif.expire_if_generation(g1));
        assert!(notif.is_visible());
        assert!(notif.expire_if_generation(g2));
        assert!(!notif.is_visible());
    }

    #[test]
    fn dedup_merge_upgrades_disconnected_to_connected() {
        let present = vec!["DEV_B".to_owned()];
        let candidates = vec![
            RawBtBatteryCandidate {
                instance_id: "DEV_A".to_owned(),
                resolved_id: "bluetooth:1111".to_owned(),
                name: "Headset".to_owned(),
                percentage: 60,
                devnode_healthy: true,
            },
            RawBtBatteryCandidate {
                instance_id: "DEV_B".to_owned(),
                resolved_id: "BLUETOOTH:1111".to_owned(),
                name: "Headset".to_owned(),
                percentage: 75,
                devnode_healthy: true,
            },
        ];
        let out = dedup_merge_bt_devices(&present, candidates);
        assert_eq!(out.len(), 1);
        assert!(out[0].is_connected);
        assert_eq!(out[0].percentage, 75);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn parse_bt_percentage_only_accepts_single_byte_0_to_100(bytes in proptest::collection::vec(any::<u8>(), 0..8)) {
            let pct = parse_bluetooth_battery_percentage(&bytes);
            if bytes.len() == 1 && bytes[0] <= 100 {
                prop_assert_eq!(pct, i32::from(bytes[0]));
            } else {
                prop_assert_eq!(pct, -1);
            }
        }

        #[test]
        fn extract_name_start_is_in_bounds(s in "\\PC*") {
            let start = extract_bluetooth_name_start_utf8(&s);
            prop_assert!(start <= s.len());
            prop_assert!(s.is_char_boundary(start));
        }
    }
}
