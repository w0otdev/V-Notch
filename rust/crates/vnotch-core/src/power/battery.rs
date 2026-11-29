//! Battery state normalization, source selection, and Bluetooth device heuristics.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::OnceLock;

use aho_corasick::{AhoCorasick, MatchKind};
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

struct BtMatcher {
    ac: AhoCorasick,
    categories: Vec<BluetoothDeviceType>,
}

fn bt_matcher() -> &'static BtMatcher {
    static MATCHER: OnceLock<BtMatcher> = OnceLock::new();
    MATCHER.get_or_init(|| {
        let groups: &[(&[&str], BluetoothDeviceType)] = &[
            (HEADPHONE_KEYWORDS, BluetoothDeviceType::Headphones),
            (SPEAKER_KEYWORDS, BluetoothDeviceType::Speaker),
            (KEYBOARD_KEYWORDS, BluetoothDeviceType::Keyboard),
            (MOUSE_KEYWORDS, BluetoothDeviceType::Mouse),
            (CONTROLLER_KEYWORDS, BluetoothDeviceType::GameController),
            (PHONE_KEYWORDS, BluetoothDeviceType::Phone),
        ];
        let mut patterns = Vec::with_capacity(48);
        let mut categories = Vec::with_capacity(48);
        for &(keywords, kind) in groups {
            for &kw in keywords {
                patterns.push(kw);
                categories.push(kind);
            }
        }
        let ac = AhoCorasick::builder()
            .ascii_case_insensitive(true)
            .match_kind(MatchKind::Standard)
            .build(&patterns);
        match ac {
            Ok(ac) => BtMatcher { ac, categories },
            Err(_) => unreachable!("static ASCII BT keywords build cleanly"),
        }
    })
}

/// Classifies a Bluetooth device name into a [`BluetoothDeviceType`] via case-insensitive keywords.
#[must_use]
pub fn detect_bluetooth_device_type(name: &str) -> BluetoothDeviceType {
    if name.is_empty() {
        return BluetoothDeviceType::Unknown;
    }
    let matcher = bt_matcher();
    let mut best_rank = usize::MAX;
    let mut best_kind = BluetoothDeviceType::Unknown;
    for mat in matcher.ac.find_overlapping_iter(name.as_bytes()) {
        let kind = matcher.categories[mat.pattern().as_usize()];
        let rank = kind as usize;
        if rank < best_rank {
            best_rank = rank;
            best_kind = kind;
            if best_rank == 1 {
                break;
            }
        }
    }
    best_kind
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

#[derive(Default)]
struct FxFoldHasher(u64);

impl Hasher for FxFoldHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = i;
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h;
    }
}

type FxFoldBuildHasher = BuildHasherDefault<FxFoldHasher>;

#[derive(Clone, Copy)]
struct AsciiIcase<'a>(&'a str);

impl PartialEq for AsciiIcase<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(other.0)
    }
}

impl Eq for AsciiIcase<'_> {}

impl Hash for AsciiIcase<'_> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Setting bit 0x20 preserves equality for every byte pair satisfying `eq_ignore_ascii_case`.
        const CASE_FOLD_MASK: u64 = 0x2020_2020_2020_2020;
        const K: u64 = 0x517c_c1b7_2722_0a95;
        let bytes = self.0.as_bytes();
        let mut h = bytes.len() as u64;
        let (chunks, rem) = bytes.as_chunks::<8>();
        for &chunk in chunks {
            let word = u64::from_ne_bytes(chunk) | CASE_FOLD_MASK;
            h = (h.rotate_left(5) ^ word).wrapping_mul(K);
        }
        for &b in rem {
            h = (h.rotate_left(5) ^ u64::from(b | 0x20)).wrapping_mul(K);
        }
        state.write_u64(h);
    }
}

#[inline]
fn fold_hash64(s: &str) -> u64 {
    const CASE_FOLD_MASK: u64 = 0x2020_2020_2020_2020;
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let bytes = s.as_bytes();
    let mut h = bytes.len() as u64;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        let word = u64::from_ne_bytes(chunk) | CASE_FOLD_MASK;
        h = (h.rotate_left(5) ^ word).wrapping_mul(K);
    }
    for &b in rem {
        h = (h.rotate_left(5) ^ u64::from(b | 0x20)).wrapping_mul(K);
    }
    h ^ (h >> 33)
}

#[inline]
fn pack_lower_prefix8(s: &str) -> u64 {
    let mut buf = [0u8; 8];
    for (dst, &src) in buf.iter_mut().zip(s.as_bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    u64::from_be_bytes(buf)
}

#[inline]
fn cmp_ascii_icase(a: &[u8], b: &[u8]) -> std::cmp::Ordering {
    for (&ba, &bb) in a.iter().zip(b) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if !ord.is_eq() {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn build_flat_present_tbl(present_ids: &[String]) -> [u16; 512] {
    const MASK: usize = 511;
    let mut present_tbl = [0u16; 512];
    for (i, id) in present_ids.iter().enumerate() {
        let mut slot = usize::try_from(fold_hash64(id) & (MASK as u64)).unwrap_or(0);
        while present_tbl[slot] != 0 {
            let prev = usize::from(present_tbl[slot] - 1);
            if present_ids[prev].eq_ignore_ascii_case(id) {
                break;
            }
            slot = (slot + 1) & MASK;
        }
        present_tbl[slot] = u16::try_from(i + 1).unwrap_or(u16::MAX);
    }
    present_tbl
}

fn dedup_merge_bt_small(
    present_ids: &[String],
    candidates: &[RawBtBatteryCandidate],
) -> Vec<(usize, bool)> {
    const MASK: usize = 511;
    let present_tbl = build_flat_present_tbl(present_ids);
    let mut id_tbl = [0u16; 512];
    let mut winners: Vec<(u64, usize, bool)> = Vec::with_capacity(candidates.len());
    for (cand_idx, item) in candidates.iter().enumerate() {
        if !(0..=100).contains(&item.percentage) {
            continue;
        }
        let is_connected =
            item.devnode_healthy && flat_set_contains(&present_tbl, present_ids, &item.instance_id);
        let mut slot = usize::try_from(fold_hash64(&item.resolved_id) & (MASK as u64)).unwrap_or(0);
        loop {
            let entry = id_tbl[slot];
            if entry == 0 {
                id_tbl[slot] = u16::try_from(winners.len() + 1).unwrap_or(u16::MAX);
                winners.push((pack_lower_prefix8(&item.name), cand_idx, is_connected));
                break;
            }
            let w_idx = usize::from(entry - 1);
            if candidates[winners[w_idx].1]
                .resolved_id
                .eq_ignore_ascii_case(&item.resolved_id)
            {
                if !winners[w_idx].2 && is_connected {
                    winners[w_idx] = (pack_lower_prefix8(&item.name), cand_idx, true);
                }
                break;
            }
            slot = (slot + 1) & MASK;
        }
    }
    sort_bt_winners(winners, candidates)
}

fn flat_set_contains(tbl: &[u16; 512], items: &[String], needle: &str) -> bool {
    const MASK: usize = 511;
    let mut slot = usize::try_from(fold_hash64(needle) & (MASK as u64)).unwrap_or(0);
    while tbl[slot] != 0 {
        let idx = usize::from(tbl[slot] - 1);
        if items[idx].eq_ignore_ascii_case(needle) {
            return true;
        }
        slot = (slot + 1) & MASK;
    }
    false
}

fn sort_bt_winners(
    mut winners: Vec<(u64, usize, bool)>,
    candidates: &[RawBtBatteryCandidate],
) -> Vec<(usize, bool)> {
    winners.sort_unstable_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| {
                let na = candidates[a.1].name.as_bytes();
                let nb = candidates[b.1].name.as_bytes();
                cmp_ascii_icase(&na[na.len().min(8)..], &nb[nb.len().min(8)..])
            })
            .then_with(|| {
                candidates[a.1]
                    .resolved_id
                    .cmp(&candidates[b.1].resolved_id)
            })
    });
    winners.into_iter().map(|(_, i, c)| (i, c)).collect()
}

fn build_present_set(present_ids: &[String]) -> HashSet<AsciiIcase<'_>, FxFoldBuildHasher> {
    let mut set =
        HashSet::with_capacity_and_hasher(present_ids.len(), FxFoldBuildHasher::default());
    for id in present_ids {
        set.insert(AsciiIcase(id));
    }
    set
}

/// Deduplicates and sorts Bluetooth candidate indices against `present_ids` without cloning strings.
///
/// Returns sorted `(candidate_index, is_connected)` pairs.
#[must_use]
pub fn dedup_merge_bt_indices(
    present_ids: &[String],
    candidates: &[RawBtBatteryCandidate],
) -> Vec<(usize, bool)> {
    if present_ids.len() <= 256 && candidates.len() <= 256 {
        return dedup_merge_bt_small(present_ids, candidates);
    }
    let present_set = build_present_set(present_ids);
    let mut winners: Vec<(u64, usize, bool)> = Vec::with_capacity(candidates.len());
    let mut index_by_id: HashMap<AsciiIcase<'_>, usize, FxFoldBuildHasher> =
        HashMap::with_capacity_and_hasher(candidates.len(), FxFoldBuildHasher::default());

    for (cand_idx, item) in candidates.iter().enumerate() {
        if !(0..=100).contains(&item.percentage) {
            continue;
        }
        let is_connected =
            item.devnode_healthy && present_set.contains(&AsciiIcase(&item.instance_id));
        if let Some(&slot) = index_by_id.get(&AsciiIcase(&item.resolved_id)) {
            if !winners[slot].2 && is_connected {
                winners[slot] = (pack_lower_prefix8(&item.name), cand_idx, true);
            }
        } else {
            index_by_id.insert(AsciiIcase(&item.resolved_id), winners.len());
            winners.push((pack_lower_prefix8(&item.name), cand_idx, is_connected));
        }
    }
    sort_bt_winners(winners, candidates)
}

/// Deduplicates and merges Bluetooth battery candidates against `present_ids` in $O(P + N \log N)$ time.
#[must_use]
pub fn dedup_merge_bt_devices(
    present_ids: &[String],
    candidates: &[RawBtBatteryCandidate],
) -> Vec<BluetoothBatteryDevice> {
    dedup_merge_bt_indices(present_ids, candidates)
        .into_iter()
        .map(|(cand_idx, is_connected)| {
            let item = &candidates[cand_idx];
            BluetoothBatteryDevice {
                id: item.resolved_id.clone(),
                name: item.name.clone(),
                percentage: item.percentage,
                is_connected,
            }
        })
        .collect()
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
        let out = dedup_merge_bt_devices(&present, &candidates);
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
