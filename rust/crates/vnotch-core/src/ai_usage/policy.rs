//! AI usage poll backoff policy, quota threshold alerts, and card/window visual calculations.

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;

use super::parsing::{AiAccountUsage, AiQuotaWindow, AiUsageState, unix_sec_to_utc_ticks};

const TICKS_PER_MINUTE: i64 = 600_000_000;
const TICKS_PER_DAY: i64 = 864_000_000_000;
const STALE_THRESHOLD_TICKS: i64 = 10 * TICKS_PER_MINUTE;
const FUTURE_SKEW_THRESHOLD_TICKS: i64 = TICKS_PER_MINUTE;

const MAX_TRACKED_QUOTA_ENTRIES: usize = 256;
const MAX_QUOTA_TEXT_U16: usize = 1024;

/// Automatic backoff poll policy matching `Services/AiUsage/AiUsagePollPolicy.cs`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AiUsagePollPolicy {
    failures: u32,
}

impl AiUsagePollPolicy {
    /// Resets consecutive failure count to zero.
    pub const fn reset(&mut self) {
        self.failures = 0;
    }

    /// Computes the next polling interval in minutes for `state`.
    pub fn after_minutes(&mut self, state: AiUsageState) -> u32 {
        if state == AiUsageState::Ready {
            self.reset();
            return 2;
        }
        self.failures = (self.failures + 1).min(3);
        match state {
            AiUsageState::NotInstalled => 10,
            AiUsageState::SignedOut | AiUsageState::Unsupported => 5,
            _ => (2u32 << self.failures).min(10),
        }
    }
}

#[derive(Debug, Clone)]
struct QuotaEntry {
    provider: i32,
    account: String,
    bucket: String,
    label: String,
    duration_minutes: i32,
    reset_utc_ticks: i64,
    observed_utc_ticks: i64,
    notified: u8,
}

/// Inputs for evaluating one quota window sample against notification thresholds.
#[derive(Debug, Clone, Copy)]
pub struct QuotaEvalSample<'a> {
    /// Provider ID (`0 = Codex`, `1 = Claude`).
    pub provider: i32,
    /// Usage state (`3 = Ready`).
    pub state: i32,
    /// Account label (optional).
    pub account: &'a str,
    /// Bucket ID (optional).
    pub bucket: &'a str,
    /// Window label key.
    pub label: &'a str,
    /// Window duration in minutes (`0` if unspecified).
    pub duration_minutes: i32,
    /// Consumed quota percentage `[0.0, 100.0]`.
    pub used_percent: f64,
    /// Reset timestamp in .NET UTC ticks (`0` if absent).
    pub reset_utc_ticks: i64,
    /// Sample observed timestamp in .NET UTC ticks.
    pub updated_utc_ticks: i64,
    /// Current wall-clock timestamp in .NET UTC ticks.
    pub now_utc_ticks: i64,
}

/// Emitted low-quota alert (`threshold_percent` is `50` or `20`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiQuotaAlert {
    /// Provider name (`"Codex"` or `"Claude"`).
    pub provider: String,
    /// Window that crossed the threshold.
    pub window: AiQuotaWindow,
    /// Remaining-percentage threshold crossed (`50` or `20`).
    pub threshold_percent: i32,
}

/// Bounded 256-entry quota alert tracker with startup baseline suppression and reset rearming.
#[derive(Debug, Default, Clone)]
pub struct AiQuotaNotificationsTracker {
    entries: Vec<QuotaEntry>,
}

fn valid_quota_text_len(s: &str) -> bool {
    let u16_len: usize = s.chars().map(char::len_utf16).sum();
    u16_len <= MAX_QUOTA_TEXT_U16
}

fn is_fresh_ready_sample(sample: &QuotaEvalSample<'_>) -> bool {
    sample.state == AiUsageState::Ready as i32
        && sample.used_percent.is_finite()
        && (0.0..=100.0).contains(&sample.used_percent)
        && sample.updated_utc_ticks > 0
        && sample.now_utc_ticks > 0
        && sample.updated_utc_ticks >= sample.now_utc_ticks.saturating_sub(10 * TICKS_PER_MINUTE)
        && sample.updated_utc_ticks <= sample.now_utc_ticks.saturating_add(TICKS_PER_MINUTE)
        && (sample.reset_utc_ticks == 0 || sample.reset_utc_ticks > sample.now_utc_ticks)
}

fn apply_quota_hysteresis(entry: &mut QuotaEntry, sample: &QuotaEvalSample<'_>) -> i32 {
    if sample.updated_utc_ticks < entry.observed_utc_ticks {
        return 0;
    }
    if entry.reset_utc_ticks != 0
        && entry.reset_utc_ticks <= sample.now_utc_ticks
        && sample.reset_utc_ticks > sample.now_utc_ticks
    {
        entry.notified = 0;
    }
    if entry.reset_utc_ticks == 0 && sample.reset_utc_ticks == 0 && sample.used_percent <= 50.0 {
        entry.notified = 0;
    }
    if sample.reset_utc_ticks != 0 {
        entry.reset_utc_ticks = sample.reset_utc_ticks;
    }
    entry.observed_utc_ticks = sample.updated_utc_ticks;

    if sample.used_percent > 80.0 && (entry.notified & 2) == 0 {
        entry.notified |= 3;
        return 20;
    }
    if sample.used_percent > 50.0 && (entry.notified & 1) == 0 {
        entry.notified |= 1;
        return 50;
    }
    0
}

impl AiQuotaNotificationsTracker {
    fn find_or_insert_entry(&mut self, sample: &QuotaEvalSample<'_>) -> Option<usize> {
        let pos = self.entries.iter().position(|e| {
            e.provider == sample.provider
                && e.account == sample.account
                && e.bucket == sample.bucket
                && e.label == sample.label
                && e.duration_minutes == sample.duration_minutes
        });
        if let Some(i) = pos {
            return Some(i);
        }
        if self.entries.len() >= MAX_TRACKED_QUOTA_ENTRIES {
            self.entries
                .retain(|e| !(e.reset_utc_ticks != 0 && e.reset_utc_ticks <= sample.now_utc_ticks));
            if self.entries.len() >= MAX_TRACKED_QUOTA_ENTRIES {
                return None;
            }
        }
        let initial_levels = if sample.used_percent > 80.0 {
            3
        } else {
            u8::from(sample.used_percent > 50.0)
        };
        self.entries.push(QuotaEntry {
            provider: sample.provider,
            account: sample.account.to_owned(),
            bucket: sample.bucket.to_owned(),
            label: sample.label.to_owned(),
            duration_minutes: sample.duration_minutes,
            reset_utc_ticks: sample.reset_utc_ticks,
            observed_utc_ticks: sample.updated_utc_ticks,
            notified: initial_levels,
        });
        Some(self.entries.len() - 1)
    }

    /// Evaluates a single window sample, returning `50` or `20` if newly crossed, or `0`.
    ///
    /// # Errors
    ///
    /// Returns [`VnCoreError::InvalidArg`] when text fields exceed the `1024`-unit bound.
    pub fn evaluate_sample(&mut self, sample: &QuotaEvalSample<'_>) -> Result<i32, VnCoreError> {
        if !valid_quota_text_len(sample.account)
            || !valid_quota_text_len(sample.bucket)
            || !valid_quota_text_len(sample.label)
        {
            return Err(VnCoreError::InvalidArg(
                "quota sample field exceeds 1024 UTF-16 code units",
            ));
        }
        if !is_fresh_ready_sample(sample) {
            return Ok(0);
        }
        let Some(idx) = self.find_or_insert_entry(sample) else {
            return Ok(0);
        };
        Ok(apply_quota_hysteresis(&mut self.entries[idx], sample))
    }

    /// Evaluates all windows of `usage` at `now_unix_sec` and appends crossed alerts.
    pub fn evaluate_usage(
        &mut self,
        usage: &AiAccountUsage,
        now_unix_sec: i64,
        out_alerts: &mut Vec<AiQuotaAlert>,
    ) {
        let provider = i32::from(usage.provider == "Claude");
        let now_ticks = unix_sec_to_utc_ticks(now_unix_sec);
        let updated_ticks = usage.updated_at_unix_sec.map_or(0, unix_sec_to_utc_ticks);
        let account = usage.account_label.as_deref().unwrap_or("");

        for window in &usage.windows {
            let sample = QuotaEvalSample {
                provider,
                state: usage.state as i32,
                account,
                bucket: window.bucket.as_deref().unwrap_or(""),
                label: &window.label_key,
                duration_minutes: window.duration_minutes.unwrap_or(0),
                used_percent: window.used_percent,
                reset_utc_ticks: window.resets_at_unix_sec.map_or(0, unix_sec_to_utc_ticks),
                updated_utc_ticks: updated_ticks,
                now_utc_ticks: now_ticks,
            };
            if let Ok(threshold) = self.evaluate_sample(&sample)
                && threshold != 0
            {
                out_alerts.push(AiQuotaAlert {
                    provider: usage.provider.clone(),
                    window: window.clone(),
                    threshold_percent: threshold,
                });
            }
        }
    }
}

/// Returns whether a sample timestamp is missing, stale (`> 10 min`), or future-skewed (`> 1 min`).
#[must_use]
pub const fn compute_is_stale(
    has_updated_at: bool,
    updated_at_utc_ticks: i64,
    now_utc_ticks: i64,
) -> bool {
    if !has_updated_at {
        return true;
    }
    if now_utc_ticks.saturating_sub(updated_at_utc_ticks) > STALE_THRESHOLD_TICKS {
        return true;
    }
    updated_at_utc_ticks > now_utc_ticks.saturating_add(FUTURE_SKEW_THRESHOLD_TICKS)
}

/// Inputs for [`compute_window_visual`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowVisualInput {
    /// Used quota percentage.
    pub used_percent: f64,
    /// Window duration in minutes.
    pub duration_minutes: i32,
    /// Whether `resets_at_utc_ticks` is present.
    pub has_resets_at: bool,
    /// Reset timestamp in .NET UTC ticks.
    pub resets_at_utc_ticks: i64,
    /// Whether `updated_at_utc_ticks` is present.
    pub has_updated_at: bool,
    /// Updated timestamp in .NET UTC ticks.
    pub updated_at_utc_ticks: i64,
    /// Current timestamp in .NET UTC ticks.
    pub now_utc_ticks: i64,
}

/// Visual presentation metrics for a quota row (`AiUsageViewNative.cpp`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AiQuotaWindowVisual {
    /// Clamped used percentage (`0.0` when expired).
    pub clamped_used_percent: f64,
    /// Clamped remaining percentage.
    pub clamped_remaining_percent: f64,
    /// Row opacity (`0.55` when expired or stale, else `1.0`).
    pub row_opacity: f64,
    /// Non-zero when reset timestamp has passed.
    pub is_expired: u8,
    /// Non-zero when sample is missing/stale/skewed.
    pub is_stale: u8,
    /// Severity tier (`0 = normal`, `1 = >= 70%`, `2 = >= 90%`).
    pub severity_tier: u8,
    /// Reset label mode (`0=none, 1=expired, 2=<60m, 3=Xh Ym, 4=>=1d/weekly`).
    pub reset_mode: u8,
    /// Reset hours component for `reset_mode == 3`.
    pub reset_hours: i32,
    /// Reset minutes component for `reset_mode == 2 | 3`.
    pub reset_minutes: i32,
}

/// Computes visual state, severity tier, and reset countdown components for one quota window.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "clamped_minutes is bounded to [1, 1440], fitting safely in i32"
)]
fn compute_reset_countdown(input: WindowVisualInput) -> (u8, i32, i32) {
    if !input.has_resets_at {
        return (0, 0, 0);
    }
    if input.resets_at_utc_ticks <= input.now_utc_ticks {
        return (1, 0, 0);
    }
    let remaining_ticks = input.resets_at_utc_ticks - input.now_utc_ticks;
    if remaining_ticks >= TICKS_PER_DAY || input.duration_minutes == 10_080 {
        return (4, 0, 0);
    }
    let total_minutes = (remaining_ticks + TICKS_PER_MINUTE - 1) / TICKS_PER_MINUTE;
    let clamped = total_minutes.clamp(1, 1_440) as i32;
    if clamped < 60 {
        (2, 0, clamped)
    } else {
        (3, clamped / 60, clamped % 60)
    }
}

/// Computes bar fill, severity tier, opacity, and reset countdown display parameters.
#[must_use]
pub fn compute_window_visual(input: WindowVisualInput) -> AiQuotaWindowVisual {
    let expired = input.has_resets_at && input.resets_at_utc_ticks <= input.now_utc_ticks;
    let stale = compute_is_stale(
        input.has_updated_at,
        input.updated_at_utc_ticks,
        input.now_utc_ticks,
    );
    let sanitized_used = if !expired && input.used_percent.is_finite() {
        input.used_percent.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let severity_tier = if sanitized_used >= 90.0 {
        2
    } else {
        u8::from(sanitized_used >= 70.0)
    };
    let (reset_mode, reset_hours, reset_minutes) = compute_reset_countdown(input);

    AiQuotaWindowVisual {
        clamped_used_percent: sanitized_used,
        clamped_remaining_percent: (100.0 - sanitized_used).clamp(0.0, 100.0),
        row_opacity: if expired || stale { 0.55 } else { 1.0 },
        is_expired: u8::from(expired),
        is_stale: u8::from(stale),
        severity_tier,
        reset_mode,
        reset_hours,
        reset_minutes,
    }
}

/// Summary layout decision for an AI provider card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiProviderCardSummary {
    /// Non-zero when quota rows are visible.
    pub show_quota_rows: u8,
    /// Number of visible rows (`0..=2`).
    pub visible_window_count: i32,
    /// Non-zero when timestamp is stale.
    pub is_stale: u8,
    /// Action button visibility (`0 = none`, `1 = setup/retry`).
    pub action_kind: u8,
}

/// Inputs for [`compute_card_summary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardSummaryInput {
    /// Current `AiUsageState` integer discriminant.
    pub state: i32,
    /// Total number of parsed windows.
    pub window_count: i32,
    /// Whether `updated_at_utc_ticks` is present.
    pub has_updated_at: bool,
    /// Last updated UTC timestamp in 100-ns ticks.
    pub updated_at_utc_ticks: i64,
    /// Current UTC timestamp in 100-ns ticks.
    pub now_utc_ticks: i64,
}

/// Computes provider card display flags and row limit.
#[must_use]
pub fn compute_card_summary(input: CardSummaryInput) -> AiProviderCardSummary {
    let show_rows = input.state == AiUsageState::Ready as i32 && input.window_count > 0;
    let visible_count = if show_rows {
        input.window_count.clamp(0, 2)
    } else {
        0
    };
    let is_stale = u8::from(compute_is_stale(
        input.has_updated_at,
        input.updated_at_utc_ticks,
        input.now_utc_ticks,
    ));
    let is_passive = input.state == AiUsageState::Ready as i32
        || input.state == AiUsageState::Loading as i32
        || input.state == AiUsageState::Waiting as i32
        || input.state == AiUsageState::Unavailable as i32;

    AiProviderCardSummary {
        show_quota_rows: u8::from(show_rows),
        visible_window_count: visible_count,
        is_stale,
        action_kind: u8::from(!is_passive),
    }
}

/// Flag indicating `~/.claude/settings.json` exists.
pub const CLAUDE_SETUP_HAS_SETTINGS_FILE: u32 = 1 << 0;
/// Flag indicating `statusLine` key is present.
pub const CLAUDE_SETUP_HAS_STATUS_LINE: u32 = 1 << 1;
/// Flag indicating `statusLine.command` matches the V-Notch bridge command.
pub const CLAUDE_SETUP_MATCHES_BRIDGE: u32 = 1 << 2;
/// Flag indicating custom API key/token/URL overrides are configured.
pub const CLAUDE_SETUP_HAS_CUSTOM_ENDPOINT: u32 = 1 << 3;
/// Flag indicating the owned bridge script needs to be redeployed.
pub const CLAUDE_SETUP_NEEDS_REPAIR: u32 = 1 << 4;

/// Input flags for [`resolve_claude_setup_state`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaudeSetupStateInput {
    /// Current `AiUsageState` integer discriminant.
    pub usage_state: i32,
    /// Bitmask of `CLAUDE_SETUP_*` flags.
    pub flags: u32,
}

/// Resolves `(action_kind, prompt_mode)` for the Claude setup card banner.
#[must_use]
pub fn resolve_claude_setup_state(input: ClaudeSetupStateInput) -> (u8, i32) {
    if (input.flags & CLAUDE_SETUP_NEEDS_REPAIR) != 0
        && input.usage_state != AiUsageState::Disabled as i32
        && input.usage_state != AiUsageState::Loading as i32
        && input.usage_state != AiUsageState::PrivacyBlocked as i32
    {
        return (1, 1);
    }
    if input.usage_state != AiUsageState::Waiting as i32 {
        let is_passive = input.usage_state == AiUsageState::Ready as i32
            || input.usage_state == AiUsageState::Loading as i32
            || input.usage_state == AiUsageState::Unavailable as i32;
        return (u8::from(!is_passive), 0);
    }
    if (input.flags & CLAUDE_SETUP_HAS_CUSTOM_ENDPOINT) != 0 {
        return (1, 2);
    }
    if (input.flags & CLAUDE_SETUP_MATCHES_BRIDGE) == 0 {
        let has_custom = (input.flags & CLAUDE_SETUP_HAS_SETTINGS_FILE) != 0
            && (input.flags & CLAUDE_SETUP_HAS_STATUS_LINE) != 0;
        let mode = if has_custom { 3 } else { 1 };
        return (1, mode);
    }
    (0, 0)
}

/// Window descriptor passed to [`resolve_account_windows`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiUsageWindowEntry {
    /// Whether this window belongs to the `"codex"` bucket.
    pub is_codex_bucket: bool,
    /// Whether this window matches the first bucket.
    pub matches_first_bucket: bool,
    /// Whether `duration_minutes` is present.
    pub has_duration: bool,
    /// Window duration in minutes.
    pub duration_minutes: i32,
}

/// Selects `(short_idx, long_idx)` quota window indices for compact account display.
#[must_use]
pub fn resolve_account_windows(entries: &[AiUsageWindowEntry]) -> (i32, i32) {
    if entries.is_empty() {
        return (-1, -1);
    }
    let use_codex_bucket = entries.iter().any(|e| e.is_codex_bucket);
    let mut slots = WindowSlots {
        five_hour: -1,
        fallback: -1,
        long: -1,
    };

    for (idx_usize, &entry) in entries.iter().enumerate() {
        let Ok(i) = i32::try_from(idx_usize) else {
            break;
        };
        let in_target = if use_codex_bucket {
            entry.is_codex_bucket
        } else {
            entry.matches_first_bucket
        };
        if in_target {
            classify_window_slot(entry, i, &mut slots);
        }
    }

    let short_idx = if slots.five_hour >= 0 {
        slots.five_hour
    } else {
        slots.fallback
    };
    (short_idx, slots.long)
}

struct WindowSlots {
    five_hour: i32,
    fallback: i32,
    long: i32,
}

const fn classify_window_slot(entry: AiUsageWindowEntry, idx: i32, slots: &mut WindowSlots) {
    if entry.has_duration && entry.duration_minutes == 10_080 {
        if slots.long < 0 {
            slots.long = idx;
        }
        return;
    }
    if slots.fallback < 0 {
        slots.fallback = idx;
    }
    if entry.has_duration && entry.duration_minutes == 300 && slots.five_hour < 0 {
        slots.five_hour = idx;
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
    fn poll_policy_and_account_windows_match_baseline() {
        let mut p = AiUsagePollPolicy::default();
        assert_eq!(p.after_minutes(AiUsageState::Unavailable), 4);
        assert_eq!(p.after_minutes(AiUsageState::Unavailable), 8);
        assert_eq!(p.after_minutes(AiUsageState::Unavailable), 10);
        assert_eq!(p.after_minutes(AiUsageState::Ready), 2);
        assert_eq!(p.after_minutes(AiUsageState::Unavailable), 4);

        let entries = [
            AiUsageWindowEntry {
                is_codex_bucket: false,
                matches_first_bucket: true,
                has_duration: true,
                duration_minutes: 300,
            },
            AiUsageWindowEntry {
                is_codex_bucket: true,
                matches_first_bucket: false,
                has_duration: true,
                duration_minutes: 10_080,
            },
            AiUsageWindowEntry {
                is_codex_bucket: true,
                matches_first_bucket: false,
                has_duration: true,
                duration_minutes: 300,
            },
        ];
        assert_eq!(resolve_account_windows(&entries), (2, 1));
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn window_visual_always_bounded(used in any::<f64>(), dur in any::<i32>()) {
            let vis = compute_window_visual(WindowVisualInput {
                used_percent: used,
                duration_minutes: dur,
                has_resets_at: true,
                resets_at_utc_ticks: 2_000_000_000,
                has_updated_at: true,
                updated_at_utc_ticks: 1_000_000_000,
                now_utc_ticks: 1_000_000_000,
            });
            prop_assert!((0.0..=100.0).contains(&vis.clamped_used_percent));
            prop_assert!((0.0..=100.0).contains(&vis.clamped_remaining_percent));
            prop_assert!(vis.severity_tier <= 2);
            prop_assert!(vis.reset_mode <= 4);
        }
    }
}
