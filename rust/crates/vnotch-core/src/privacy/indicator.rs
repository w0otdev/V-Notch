//! Privacy capability aggregation, active app merging, microphone gate, and capture overlay rules.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

struct PrivacyFnvHasher(u64);

impl Default for PrivacyFnvHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for PrivacyFnvHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}

type PrivacyFnvBuildHasher = BuildHasherDefault<PrivacyFnvHasher>;

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;

/// Offset between Windows `FILETIME` (1601-01-01) and .NET `DateTime.Ticks` (0001-01-01).
pub const FILETIME_OFFSET_TICKS: i64 = 504_911_232_000_000_000;

/// Maximum valid Windows `FILETIME` value (`9999-12-31T23:59:59.9999999Z`).
pub const MAX_FILETIME: i64 = 2_650_467_743_999_999_999;

/// Default microphone signal peak threshold.
pub const MICROPHONE_SIGNAL_THRESHOLD: f32 = 0.0125;

/// Default microphone activity hold window (`1400 ms` in 100ns ticks).
pub const MICROPHONE_HOLD_TICKS: i64 = 14_000_000;

/// Default screen-capture overlay handoff window in milliseconds (`1000 ms`).
pub const CAPTURE_INPUT_HANDOFF_MS: i64 = 1_000;

/// Ordered list of Windows `ConsentStore` capability names monitored by V-Notch.
pub const CAPABILITY_NAMES: [&str; 5] = [
    "microphone",
    "webcam",
    "graphicsCaptureProgrammatic",
    "graphicsCaptureWithoutBorder",
    "location",
];

const CAPTURE_PROCESS_NAMES: [&str; 12] = [
    "snippingtool",
    "screenclippinghost",
    "screensketch",
    "sharex",
    "greenshot",
    "lightshot",
    "snagit32",
    "snagiteditor",
    "flameshot",
    "picpick",
    "screenpresso",
    "ksnip",
];

const fn is_unicode_ws(ch: char) -> bool {
    matches!(
        ch,
        '\t'..='\r'
            | ' '
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Returns `true` when `start_file_time` has been active for at least `minimum_ticks` at `utc_now_ticks`.
#[must_use]
pub const fn has_min_active_duration(
    start_file_time: i64,
    utc_now_ticks: i64,
    minimum_ticks: i64,
) -> bool {
    if start_file_time <= 0 || start_file_time > MAX_FILETIME || minimum_ticks < 0 {
        return false;
    }
    let start_ticks = start_file_time + FILETIME_OFFSET_TICKS;
    start_ticks <= utc_now_ticks && (utc_now_ticks - start_ticks) >= minimum_ticks
}

/// Returns `true` for OS audio/system daemons excluded from microphone consumer attribution.
#[must_use]
pub fn is_ignored_mic_process(process_name: &str) -> bool {
    let lower = process_name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "audiodg" | "svchost" | "system" | "registry" | "elgato.wavelink"
    ) {
        return true;
    }
    lower.ends_with("service")
        || lower.ends_with("services")
        || lower.ends_with("svc")
        || lower.ends_with("daemon")
}

/// Returns `(start_byte, byte_len)` for the display app name slice inside a raw `ConsentStore` key name.
#[must_use]
pub fn normalize_app_name_slice_utf8(raw: &str) -> (usize, usize) {
    if raw.trim_matches(is_unicode_ws).is_empty() {
        return (0, raw.len());
    }
    if let Some(last_hash) = raw.rfind('#') {
        let part = &raw[last_hash + 1..];
        if !part.trim_matches(is_unicode_ws).is_empty() {
            return (last_hash + 1, part.len());
        }
    }
    if let Some(underscore) = raw.find('_')
        && underscore > 0
    {
        return (0, underscore);
    }
    (0, raw.len())
}

/// Returns `(start_u16, len_u16)` for UTF-16 `ConsentStore` key slices (ABI 2.1 parity).
#[must_use]
pub fn normalize_app_name_slice_utf16(raw: &[u16]) -> (usize, usize) {
    let is_ws_u16 = |c: u16| char::from_u32(u32::from(c)).is_some_and(is_unicode_ws);
    if raw.iter().all(|&c| is_ws_u16(c)) {
        return (0, raw.len());
    }
    if let Some(last_hash) = raw.iter().rposition(|&c| c == u16::from(b'#')) {
        let part = &raw[last_hash + 1..];
        if !part.iter().all(|&c| is_ws_u16(c)) {
            return (last_hash + 1, part.len());
        }
    }
    if let Some(underscore) = raw.iter().position(|&c| c == u16::from(b'_'))
        && underscore > 0
    {
        return (0, underscore);
    }
    (0, raw.len())
}

/// Inputs for [`evaluate_mic_gate`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicGateInput {
    /// Whether at least one non-ignored microphone consumer candidate is running.
    pub has_candidate: bool,
    /// Whether `CoreAudio` reports an active, unmuted capture session.
    pub has_active_session: bool,
    /// Highest sampled audio peak level in `[0.0, 1.0]`.
    pub peak_level: f32,
    /// Minimum peak threshold to refresh the hold timer.
    pub signal_threshold: f32,
    /// Hold duration in 100ns ticks after peak drops below threshold.
    pub hold_duration_ticks: i64,
    /// Current UTC timestamp in 100ns ticks.
    pub utc_now_ticks: i64,
}

/// Evaluates the microphone activity gate with hold hysteresis.
pub fn evaluate_mic_gate(input: MicGateInput, last_signal_utc_ticks: &mut i64) -> bool {
    if !input.has_candidate || !input.has_active_session {
        *last_signal_utc_ticks = 0;
        return false;
    }
    if input.peak_level.is_finite() && input.peak_level >= input.signal_threshold {
        *last_signal_utc_ticks = input.utc_now_ticks;
    }
    if *last_signal_utc_ticks == 0 || input.utc_now_ticks < *last_signal_utc_ticks {
        return false;
    }
    (input.utc_now_ticks - *last_signal_utc_ticks) <= input.hold_duration_ticks
}

/// Stateful wrapper around [`evaluate_mic_gate`].
#[derive(Debug, Clone)]
pub struct MicrophoneActivityGate {
    signal_threshold: f32,
    hold_duration_ticks: i64,
    last_signal_utc_ticks: i64,
}

impl Default for MicrophoneActivityGate {
    fn default() -> Self {
        Self::new(MICROPHONE_SIGNAL_THRESHOLD, MICROPHONE_HOLD_TICKS)
    }
}

/// Presence state for [`MicrophoneActivityGate::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicGatePresence {
    /// No consumer candidate or no active audio capture session.
    Inactive,
    /// Candidate present and active `CoreAudio` capture session running.
    ActiveCandidate,
}

impl MicrophoneActivityGate {
    /// Creates a new gate with sanitized threshold and hold duration.
    #[must_use]
    pub const fn new(signal_threshold: f32, hold_duration_ticks: i64) -> Self {
        let threshold = if signal_threshold > 0.0 {
            signal_threshold
        } else {
            0.0
        };
        let hold = if hold_duration_ticks > 0 {
            hold_duration_ticks
        } else {
            0
        };
        Self {
            signal_threshold: threshold,
            hold_duration_ticks: hold,
            last_signal_utc_ticks: 0,
        }
    }

    /// Evaluates the gate for the current sample and updates internal hold state.
    pub fn evaluate(
        &mut self,
        presence: MicGatePresence,
        peak_level: f32,
        utc_now_ticks: i64,
    ) -> bool {
        let active = presence == MicGatePresence::ActiveCandidate;
        evaluate_mic_gate(
            MicGateInput {
                has_candidate: active,
                has_active_session: active,
                peak_level,
                signal_threshold: self.signal_threshold,
                hold_duration_ticks: self.hold_duration_ticks,
                utc_now_ticks,
            },
            &mut self.last_signal_utc_ticks,
        )
    }

    /// Resets the hold timer.
    pub const fn reset(&mut self) {
        self.last_signal_utc_ticks = 0;
    }
}

/// Input item for [`merge_active_apps`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveAppItem<'a> {
    /// App raw or display name.
    pub name: &'a str,
    /// `FILETIME` timestamp when capability usage started.
    pub last_start_file_time: i64,
}

struct IcaseKey<'a>(&'a str);

impl PartialEq for IcaseKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        if self.0.is_ascii() && other.0.is_ascii() {
            self.0.eq_ignore_ascii_case(other.0)
        } else {
            cmp_ordinal_icase(self.0, other.0).is_eq()
        }
    }
}

impl Eq for IcaseKey<'_> {}

impl std::hash::Hash for IcaseKey<'_> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        if self.0.is_ascii() {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            for &b in self.0.as_bytes() {
                h ^= u64::from(b.to_ascii_uppercase());
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            state.write_u64(h);
            return;
        }
        for ch in self.0.chars().flat_map(char::to_uppercase) {
            let mut utf8 = [0u8; 4];
            state.write(ch.encode_utf8(&mut utf8).as_bytes());
        }
        state.write_u8(0xFF);
    }
}

fn cmp_ordinal_icase(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (&ba, &bb) in a.as_bytes().iter().zip(b.as_bytes()) {
            let ua = ba.to_ascii_uppercase();
            let ub = bb.to_ascii_uppercase();
            if ua != ub {
                return ua.cmp(&ub);
            }
        }
        return a.len().cmp(&b.len());
    }
    a.chars()
        .flat_map(char::to_uppercase)
        .cmp(b.chars().flat_map(char::to_uppercase))
}

/// Deduplicates `items` case-insensitively in $O(N)$ (or $O(N \log N)$ when `sort_by_name`).
///
/// When `sort_by_name` is `false`, keeps the index with the largest `last_start_file_time`.
/// When `sort_by_name` is `true`, sorts unique indices case-insensitively by name.
#[must_use]
pub fn merge_active_apps(items: &[ActiveAppItem<'_>], sort_by_name: bool) -> Vec<usize> {
    if items.is_empty() {
        return Vec::new();
    }
    let mut seen: HashMap<IcaseKey<'_>, usize, PrivacyFnvBuildHasher> =
        HashMap::with_capacity_and_hasher(items.len(), PrivacyFnvBuildHasher::default());
    let mut out: Vec<usize> = Vec::with_capacity(items.len());

    for (idx, item) in items.iter().enumerate() {
        let key = IcaseKey(item.name);
        if let Some(&slot) = seen.get(&key) {
            if !sort_by_name && item.last_start_file_time > items[out[slot]].last_start_file_time {
                out[slot] = idx;
            }
        } else {
            let slot = out.len();
            seen.insert(key, slot);
            out.push(idx);
        }
    }

    if sort_by_name && out.len() > 1 {
        out.sort_unstable_by(|&a, &b| cmp_ordinal_icase(items[a].name, items[b].name));
    }
    out
}

/// Active capability usage entry from `ConsentStore` or synthetic scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityUsage {
    /// Raw registry key name / executable path encoding.
    pub raw_name: String,
    /// Normalized display app name.
    pub display_name: String,
    /// `FILETIME` start timestamp.
    pub last_start_file_time: i64,
}

/// 5-capability usage snapshot cache skipping idle capabilities for up to 30 seconds.
#[derive(Debug, Default)]
pub struct CapabilityUsageCache {
    snapshot: Option<[Vec<CapabilityUsage>; 5]>,
    next_full_scan_ms: i64,
}

fn refresh_cap_slot<F>(
    prev: Option<&[Vec<CapabilityUsage>; 5]>,
    idx: usize,
    full_scan: bool,
    scanner: &mut F,
) -> Result<Vec<CapabilityUsage>, VnCoreError>
where
    F: FnMut(&str) -> Result<Vec<CapabilityUsage>, VnCoreError>,
{
    let should_scan = full_scan || prev.is_some_and(|p| !p[idx].is_empty());
    if should_scan {
        scanner(CAPABILITY_NAMES[idx])
    } else {
        Ok(Vec::new())
    }
}

impl CapabilityUsageCache {
    /// Refreshes capability lists using `scanner`, skipping empty capabilities unless `registry_changed`
    /// or the 30-second reconciliation deadline elapsed.
    ///
    /// # Errors
    /// Propagates any error returned by `scanner`.
    pub fn get_snapshot<F>(
        &mut self,
        registry_changed: bool,
        now_ms: i64,
        mut scanner: F,
    ) -> Result<&[Vec<CapabilityUsage>; 5], VnCoreError>
    where
        F: FnMut(&str) -> Result<Vec<CapabilityUsage>, VnCoreError>,
    {
        let full_scan =
            self.snapshot.is_none() || registry_changed || now_ms >= self.next_full_scan_ms;
        let reuse_empty = !full_scan
            && self
                .snapshot
                .as_ref()
                .is_some_and(|snap| snap.iter().all(Vec::is_empty));
        if reuse_empty {
            return Ok(self.snapshot.as_ref().unwrap_or_else(|| unreachable!()));
        }

        let prev = self.snapshot.as_ref();
        let next = [
            refresh_cap_slot(prev, 0, full_scan, &mut scanner)?,
            refresh_cap_slot(prev, 1, full_scan, &mut scanner)?,
            refresh_cap_slot(prev, 2, full_scan, &mut scanner)?,
            refresh_cap_slot(prev, 3, full_scan, &mut scanner)?,
            refresh_cap_slot(prev, 4, full_scan, &mut scanner)?,
        ];
        self.snapshot = Some(next);
        if full_scan {
            self.next_full_scan_ms = now_ms.saturating_add(30_000);
        }
        Ok(self.snapshot.as_ref().unwrap_or_else(|| unreachable!()))
    }
}

/// Aggregated privacy indicator state emitted to the WPF shell.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors C# PrivacyIndicatorState JSON DTO schema"
)]
pub struct PrivacyIndicatorState {
    /// Whether an unmuted microphone capture session is active.
    pub microphone_in_use: bool,
    /// Whether a webcam consumer is active.
    pub camera_in_use: bool,
    /// Whether Windows screen capture or an external recorder is active.
    pub screen_recording_active: bool,
    /// Whether location access is active.
    pub location_in_use: bool,
    /// Active microphone consumer names.
    pub microphone_consumers: Vec<String>,
    /// Active camera consumer names.
    pub camera_consumers: Vec<String>,
    /// Active location consumer names.
    pub location_consumers: Vec<String>,
}

/// Returns `true` if `name` matches a known screenshot/capture utility executable stem.
#[must_use]
pub fn is_capture_process_name(name: &str) -> bool {
    CAPTURE_PROCESS_NAMES
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

/// Returns `true` when `(class_name, process_name, borderless_fullscreen)` identifies a capture overlay.
#[must_use]
pub fn is_capture_overlay(
    class_name: &str,
    process_name: &str,
    borderless_fullscreen: bool,
) -> bool {
    class_name.to_ascii_lowercase().contains("screenclipping")
        || process_name.eq_ignore_ascii_case("screenclippinghost")
        || (borderless_fullscreen && is_capture_process_name(process_name))
}

/// Tracks active screen-capture overlay state with a 1-second handoff window.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScreenCaptureActivityGate {
    protected_until_ms: i64,
}

impl ScreenCaptureActivityGate {
    /// Updates handoff state at `now_ms` and returns whether input should remain protected.
    pub const fn update(&mut self, capture_observed: bool, now_ms: i64) -> bool {
        if capture_observed {
            self.protected_until_ms = now_ms.saturating_add(CAPTURE_INPUT_HANDOFF_MS);
            return true;
        }
        now_ms < self.protected_until_ms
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
    fn capability_usage_cache_skips_idle_until_30s() {
        let mut calls = 0usize;
        let mut cache = CapabilityUsageCache::default();
        let _ = cache
            .get_snapshot(false, 1000, |cap| {
                calls += 1;
                Ok(if cap == "microphone" {
                    vec![CapabilityUsage {
                        raw_name: "Zoom".to_owned(),
                        display_name: "Zoom".to_owned(),
                        last_start_file_time: 1,
                    }]
                } else {
                    Vec::new()
                })
            })
            .unwrap();
        assert_eq!(calls, 5);
        let _ = cache
            .get_snapshot(false, 2000, |_| {
                calls += 1;
                Ok(Vec::new())
            })
            .unwrap();
        assert_eq!(calls, 6);
    }

    #[test]
    fn mic_gate_handles_nan_and_hold_window() {
        let mut last = 0i64;
        assert!(!evaluate_mic_gate(
            MicGateInput {
                has_candidate: true,
                has_active_session: true,
                peak_level: f32::NAN,
                signal_threshold: 0.01,
                hold_duration_ticks: 1000,
                utc_now_ticks: 5000,
            },
            &mut last
        ));
        assert_eq!(last, 0);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn normalize_slice_stays_within_utf8_bounds(raw in "\\PC*") {
            let (start, len) = normalize_app_name_slice_utf8(&raw);
            prop_assert!(start <= raw.len());
            prop_assert!(start + len <= raw.len());
            prop_assert!(raw.is_char_boundary(start));
            prop_assert!(raw.is_char_boundary(start + len));
        }

        #[test]
        fn merge_active_apps_never_duplicates_case_insensitively(
            names in proptest::collection::vec("[A-Za-z0-9_]{1,8}", 0..40),
            sort_by_name in any::<bool>()
        ) {
            let items: Vec<ActiveAppItem<'_>> = names
                .iter()
                .enumerate()
                .map(|(i, n)| ActiveAppItem {
                    name: n.as_str(),
                    last_start_file_time: i64::try_from(i).unwrap_or(0),
                })
                .collect();
            let merged = merge_active_apps(&items, sort_by_name);
            let unique_lower: std::collections::HashSet<String> = merged
                .iter()
                .map(|&i| items[i].name.to_ascii_lowercase())
                .collect();
            prop_assert_eq!(unique_lower.len(), merged.len());
        }
    }
}
