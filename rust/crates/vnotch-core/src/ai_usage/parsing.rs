//! Codex JSON-RPC and Claude status-line usage payload parsing.

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::error::VnCoreError;

/// Maximum number of Codex rate-limit buckets retained per response (`16 * 2 = 32` windows).
pub const MAX_CODEX_BUCKETS: usize = 16;

/// Maximum length of a sanitized bucket identifier.
pub const MAX_BUCKET_ID_LEN: usize = 64;

/// Maximum length of a sanitized account email label (UTF-16 code units).
pub const MAX_EMAIL_LEN_U16: usize = 254;

/// Minimum supported Unix timestamp for reset times (`0001-01-01T00:00:00Z`).
pub const MIN_UNIX_SEC: i64 = -62_135_596_800;

/// Maximum supported Unix timestamp for reset times (`9999-12-31T23:59:59Z`).
pub const MAX_UNIX_SEC: i64 = 253_402_300_799;

/// .NET `DateTime.Ticks` at Unix epoch (`1970-01-01T00:00:00Z`).
pub const TICKS_AT_UNIX_EPOCH: i64 = 621_355_968_000_000_000;

/// 100-nanosecond ticks per second.
pub const TICKS_PER_SECOND: i64 = 10_000_000;

/// Provider status matching C# `Models/AiAccountUsage.cs`.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiUsageState {
    /// Usage monitoring disabled by user.
    Disabled = 0,
    /// Blocked by local-only / privacy policy.
    PrivacyBlocked = 1,
    /// Initial fetch in progress.
    Loading = 2,
    /// Quota data available.
    Ready = 3,
    /// CLI/bridge not installed.
    NotInstalled = 4,
    /// User signed out of CLI.
    SignedOut = 5,
    /// Account plan/type unsupported.
    Unsupported = 6,
    /// Waiting for first bridge sample.
    Waiting = 7,
    /// Transiently unavailable.
    Unavailable = 8,
}

/// Single quota window reading for Codex or Claude.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiQuotaWindow {
    /// Localization key (`"aiUsage.primary"`, `"aiUsage.fiveHour"`, etc.).
    pub label_key: String,
    /// Percentage of quota consumed in `[0.0, 100.0]`.
    pub used_percent: f64,
    /// Optional window duration in minutes (`300` = 5h, `10080` = 7d).
    pub duration_minutes: Option<i32>,
    /// Optional reset timestamp in Unix seconds.
    pub resets_at_unix_sec: Option<i64>,
    /// Optional sanitized bucket ID (`"codex"`, `"spark"`, etc.).
    pub bucket: Option<String>,
}

/// Normalized AI provider usage snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiAccountUsage {
    /// Provider name (`"Codex"` or `"Claude"`).
    pub provider: String,
    /// Current state.
    pub state: AiUsageState,
    /// Last updated timestamp in Unix seconds.
    pub updated_at_unix_sec: Option<i64>,
    /// Parsed quota windows.
    pub windows: Vec<AiQuotaWindow>,
    /// Account plan type (e.g. `"plus"`, `"pro"`).
    pub plan: Option<String>,
    /// Sanitized account email/label.
    pub account_label: Option<String>,
}

impl AiAccountUsage {
    /// Creates a status-only usage record with empty window list.
    #[must_use]
    pub fn with_state(provider: &str, state: AiUsageState) -> Self {
        Self {
            provider: provider.to_owned(),
            state,
            updated_at_unix_sec: None,
            windows: Vec::new(),
            plan: None,
            account_label: None,
        }
    }
}

/// Converts Unix seconds into .NET UTC `DateTime.Ticks`.
#[must_use]
pub const fn unix_sec_to_utc_ticks(unix_sec: i64) -> i64 {
    TICKS_AT_UNIX_EPOCH.saturating_add(unix_sec.saturating_mul(TICKS_PER_SECOND))
}

fn sanitize_bucket_id(id: &str) -> Option<String> {
    if id.len() <= MAX_BUCKET_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Some(id.to_owned())
    } else {
        None
    }
}

#[derive(Clone, Copy)]
struct WindowFieldSpec<'a> {
    percent_key: &'a str,
    reset_key: &'a str,
    label_key: &'a str,
    duration_minutes: Option<i32>,
    bucket: Option<&'a str>,
}

fn parse_window_value(
    value: &serde_json::Value,
    spec: WindowFieldSpec<'_>,
) -> Option<AiQuotaWindow> {
    let obj = value.as_object()?;
    let used_percent = obj
        .get(spec.percent_key)
        .and_then(serde_json::Value::as_f64)
        .filter(|&p| p.is_finite() && (0.0..=100.0).contains(&p))?;

    let resets_at_unix_sec = match obj.get(spec.reset_key) {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => {
            let unix_sec = v.as_i64()?;
            if !(MIN_UNIX_SEC..=MAX_UNIX_SEC).contains(&unix_sec) {
                return None;
            }
            Some(unix_sec)
        }
    };

    Some(AiQuotaWindow {
        label_key: spec.label_key.to_owned(),
        used_percent,
        duration_minutes: spec.duration_minutes,
        resets_at_unix_sec,
        bucket: spec.bucket.map(str::to_owned),
    })
}

fn append_codex_bucket(bucket: &serde_json::Value, id: &str, windows: &mut Vec<AiQuotaWindow>) {
    let Some(obj) = bucket.as_object() else {
        return;
    };
    let safe_id = sanitize_bucket_id(id);
    for (slot, label) in [
        ("primary", "aiUsage.primary"),
        ("secondary", "aiUsage.secondary"),
    ] {
        let Some(slot_val) = obj.get(slot) else {
            continue;
        };
        let duration = slot_val
            .get("windowDurationMins")
            .and_then(serde_json::Value::as_i64)
            .and_then(|d| i32::try_from(d).ok())
            .filter(|&d| d > 0);
        if let Some(win) = parse_window_value(
            slot_val,
            WindowFieldSpec {
                percent_key: "usedPercent",
                reset_key: "resetsAt",
                label_key: label,
                duration_minutes: duration,
                bucket: safe_id.as_deref(),
            },
        ) {
            windows.push(win);
        }
    }
}

/// Ordered entry list preserving JSON protocol key order without `indexmap`.
struct OrderedBuckets(Vec<(String, serde_json::Value)>);

impl<'de> Deserialize<'de> for OrderedBuckets {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct OrderedMapVisitor;
        impl<'de> Visitor<'de> for OrderedMapVisitor {
            type Value = OrderedBuckets;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object of Codex rate-limit buckets")
            }

            fn visit_map<M>(self, mut access: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut entries = Vec::with_capacity(MAX_CODEX_BUCKETS.min(4));
                while let Some((k, v)) = access.next_entry::<String, serde_json::Value>()? {
                    if entries.len() < MAX_CODEX_BUCKETS {
                        entries.push((k, v));
                    }
                }
                Ok(OrderedBuckets(entries))
            }
        }
        deserializer.deserialize_any(OrderedMapVisitor)
    }
}

#[derive(Deserialize)]
struct CodexRateLimitsRaw {
    #[serde(rename = "rateLimitsByLimitId")]
    by_limit_id: Option<OrderedBuckets>,
    #[serde(rename = "rateLimits")]
    legacy: Option<serde_json::Value>,
}

fn collect_codex_entries<'a>(
    entries: &[(&'a str, &'a serde_json::Value)],
    legacy: Option<&serde_json::Value>,
) -> Vec<AiQuotaWindow> {
    let mut windows = Vec::with_capacity(4);
    for &(name, val) in entries {
        if name == "codex" {
            append_codex_bucket(val, name, &mut windows);
        }
    }
    for &(name, val) in entries {
        if name != "codex" {
            append_codex_bucket(val, name, &mut windows);
        }
    }
    if windows.is_empty()
        && let Some(legacy_val) = legacy
    {
        append_codex_bucket(legacy_val, "codex", &mut windows);
    }
    windows
}

fn build_codex_usage(
    windows: Vec<AiQuotaWindow>,
    now_unix_sec: i64,
    plan: Option<&str>,
    account_label: Option<&str>,
) -> AiAccountUsage {
    AiAccountUsage {
        provider: "Codex".to_owned(),
        state: if windows.is_empty() {
            AiUsageState::Unavailable
        } else {
            AiUsageState::Ready
        },
        updated_at_unix_sec: Some(now_unix_sec),
        windows,
        plan: plan.map(str::to_owned),
        account_label: account_label.map(str::to_owned),
    }
}

/// Parses a Codex `account/rateLimits/read` JSON `result` object from raw JSON bytes.
///
/// Preserves protocol bucket order (`"codex"` first, then up to 15 remaining buckets).
#[must_use]
pub fn parse_codex_usage_bytes(
    result_json: &[u8],
    now_unix_sec: i64,
    plan: Option<&str>,
    account_label: Option<&str>,
) -> AiAccountUsage {
    let windows = if let Ok(raw) = serde_json::from_slice::<CodexRateLimitsRaw>(result_json) {
        let pairs: Vec<(&str, &serde_json::Value)> = raw
            .by_limit_id
            .as_ref()
            .map_or_default(|OrderedBuckets(e)| e.iter().map(|(k, v)| (k.as_str(), v)).collect());
        collect_codex_entries(&pairs, raw.legacy.as_ref())
    } else {
        Vec::new()
    };
    build_codex_usage(windows, now_unix_sec, plan, account_label)
}

/// Parses a Codex `account/rateLimits/read` [`serde_json::Value`] `result` object.
#[must_use]
pub fn parse_codex_usage(
    result: &serde_json::Value,
    now_unix_sec: i64,
    plan: Option<&str>,
    account_label: Option<&str>,
) -> AiAccountUsage {
    let pairs: Vec<(&str, &serde_json::Value)> = result
        .get("rateLimitsByLimitId")
        .and_then(serde_json::Value::as_object)
        .map_or_default(|buckets| {
            buckets
                .iter()
                .take(MAX_CODEX_BUCKETS)
                .map(|(k, v)| (k.as_str(), v))
                .collect()
        });
    let windows = collect_codex_entries(&pairs, result.get("rateLimits"));
    build_codex_usage(windows, now_unix_sec, plan, account_label)
}

fn collect_claude_windows(root: &serde_json::Value) -> Vec<AiQuotaWindow> {
    let mut windows = Vec::with_capacity(2);
    let Some(limits) = root
        .get("rate_limits")
        .and_then(serde_json::Value::as_object)
    else {
        return windows;
    };
    for (key, label, duration) in [
        ("five_hour", "aiUsage.fiveHour", 300),
        ("seven_day", "aiUsage.sevenDay", 10_080),
    ] {
        if let Some(slot) = limits.get(key)
            && let Some(win) = parse_window_value(
                slot,
                WindowFieldSpec {
                    percent_key: "used_percentage",
                    reset_key: "resets_at",
                    label_key: label,
                    duration_minutes: Some(duration),
                    bucket: None,
                },
            )
        {
            windows.push(win);
        }
    }
    windows
}

/// Parses a Claude `claude.json` root object into [`AiAccountUsage`].
#[must_use]
pub fn parse_claude_usage(root: &serde_json::Value, observed_unix_sec: i64) -> AiAccountUsage {
    let windows = collect_claude_windows(root);
    AiAccountUsage {
        provider: "Claude".to_owned(),
        state: if windows.is_empty() {
            AiUsageState::Waiting
        } else {
            AiUsageState::Ready
        },
        updated_at_unix_sec: Some(observed_unix_sec),
        windows,
        plan: None,
        account_label: None,
    }
}

/// Parses a Codex `account/read` result object into `(state, plan, sanitized_email)`.
#[must_use]
pub fn parse_codex_account_identity(
    result: &serde_json::Value,
) -> (AiUsageState, Option<String>, Option<String>) {
    let Some(identity) = result.get("account") else {
        return (AiUsageState::SignedOut, None, None);
    };
    if identity.is_null() {
        return (AiUsageState::SignedOut, None, None);
    }
    let Some(obj) = identity.as_object() else {
        return (AiUsageState::Unsupported, None, None);
    };
    let Some(acc_type) = obj.get("type").and_then(serde_json::Value::as_str) else {
        return (AiUsageState::Unsupported, None, None);
    };
    if acc_type != "chatgpt" && acc_type != "chatgptAuthTokens" {
        return (AiUsageState::Unsupported, None, None);
    }
    let plan = obj
        .get("planType")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let email = obj
        .get("email")
        .and_then(serde_json::Value::as_str)
        .filter(|e| {
            let u16_len: usize = e.chars().map(char::len_utf16).sum();
            u16_len <= MAX_EMAIL_LEN_U16 && !e.chars().any(char::is_control)
        })
        .map(str::to_owned);
    (AiUsageState::Ready, plan, email)
}

const fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_two_digits(bytes: &[u8], offset: usize) -> Option<i64> {
    let a = *bytes.get(offset)?;
    let b = *bytes.get(offset + 1)?;
    if !a.is_ascii_digit() || !b.is_ascii_digit() {
        return None;
    }
    Some(i64::from((a - b'0') * 10 + (b - b'0')))
}

fn parse_four_digits(bytes: &[u8], offset: usize) -> Option<i64> {
    let hi = parse_two_digits(bytes, offset)?;
    let lo = parse_two_digits(bytes, offset + 2)?;
    Some(hi * 100 + lo)
}

struct IsoDateTimeParts {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
}

fn parse_iso_date_time(b: &[u8]) -> Option<IsoDateTimeParts> {
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b't') {
        return None;
    }
    if b[13] != b':' || b[16] != b':' {
        return None;
    }
    let parts = IsoDateTimeParts {
        year: parse_four_digits(b, 0)?,
        month: parse_two_digits(b, 5)?,
        day: parse_two_digits(b, 8)?,
        hour: parse_two_digits(b, 11)?,
        minute: parse_two_digits(b, 14)?,
        second: parse_two_digits(b, 17)?,
    };
    if !(1..=12).contains(&parts.month)
        || !(0..=23).contains(&parts.hour)
        || !(0..=59).contains(&parts.minute)
        || !(0..=59).contains(&parts.second)
    {
        return None;
    }
    let max_day = match parts.month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(parts.year) => 29,
        2 => 28,
        _ => return None,
    };
    (1..=max_day).contains(&parts.day).then_some(parts)
}

fn parse_iso_tz_offset(b: &[u8], mut pos: usize) -> Option<i64> {
    if pos < b.len() && b[pos] == b'.' {
        pos += 1;
        let frac_start = pos;
        while pos < b.len() && b[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == frac_start {
            return None;
        }
    }
    let &tz = b.get(pos)?;
    if tz == b'Z' || tz == b'z' {
        return (pos + 1 == b.len()).then_some(0);
    }
    if tz != b'+' && tz != b'-' {
        return None;
    }
    let sign = if tz == b'+' { 1i64 } else { -1i64 };
    let tz_h = parse_two_digits(b, pos + 1)?;
    if *b.get(pos + 3)? != b':' {
        return None;
    }
    let tz_m = parse_two_digits(b, pos + 4)?;
    (pos + 6 == b.len() && tz_h <= 23 && tz_m <= 59).then_some(sign * (tz_h * 3600 + tz_m * 60))
}

/// Parses an ISO-8601 / RFC 3339 timestamp string (e.g. `2026-11-27T12:00:00.123Z` or `+00:00`)
/// into Unix seconds.
#[must_use]
pub fn parse_iso_timestamp_unix_sec(text: &str) -> Option<i64> {
    let b = text.trim().as_bytes();
    let p = parse_iso_date_time(b)?;
    let tz_offset_sec = parse_iso_tz_offset(b, 19)?;
    let days = days_from_civil(p.year, p.month, p.day);
    Some(days * 86_400 + p.hour * 3600 + p.minute * 60 + p.second - tz_offset_sec)
}

/// Parses a `claude.json` file payload and checks its `observed_at` freshness at `now_unix_sec`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on malformed JSON or `VnCoreError::LimitExceeded` if `> 8 KiB`.
pub fn parse_claude_sample_json(
    bytes: &[u8],
    now_unix_sec: i64,
) -> Result<AiAccountUsage, VnCoreError> {
    if bytes.len() > 8192 {
        return Err(VnCoreError::LimitExceeded("claude.json exceeds 8 KiB"));
    }
    let root: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|_| VnCoreError::InvalidArg("invalid claude.json"))?;
    let Some(observed_str) = root.get("observed_at").and_then(serde_json::Value::as_str) else {
        return Ok(AiAccountUsage::with_state("Claude", AiUsageState::Waiting));
    };
    let Some(observed_sec) = parse_iso_timestamp_unix_sec(observed_str) else {
        return Ok(AiAccountUsage::with_state("Claude", AiUsageState::Waiting));
    };
    if observed_sec > now_unix_sec.saturating_add(60) {
        return Ok(AiAccountUsage::with_state("Claude", AiUsageState::Waiting));
    }
    Ok(parse_claude_usage(&root, observed_sec))
}

/// Outcome of inspecting a single Codex stdio JSON-RPC response line.
#[derive(Debug, Clone, PartialEq)]
pub enum CodexRpcLineAction {
    /// Server notification or mismatched ID; continue reading.
    Ignore,
    /// Server-initiated RPC request requiring `-32601` error reply with `id_json`.
    ReplyMethodNotFound(String),
    /// Expected response `result` object for the pending `id`.
    ResponseResult(serde_json::Value),
}

#[derive(Deserialize)]
struct CodexRpcEnvelope<'a> {
    id: Option<serde_json::Value>,
    method: Option<&'a str>,
    error: Option<serde_json::Value>,
    result: Option<serde_json::Value>,
}

/// Inspects a single UTF-8 JSON-RPC line from `codex app-server` for `expected_id`.
///
/// # Errors
/// Returns `VnCoreError::Failure` if the line is invalid JSON, carries an RPC error, or omits `result`.
pub fn inspect_codex_rpc_line(
    line: &str,
    expected_id: i32,
) -> Result<CodexRpcLineAction, VnCoreError> {
    let env: CodexRpcEnvelope<'_> = serde_json::from_str(line)
        .map_err(|_| VnCoreError::Failure("invalid Codex JSON-RPC line".to_owned()))?;
    let Some(id_val) = env.id else {
        return Ok(CodexRpcLineAction::Ignore);
    };
    if env.method.is_some() {
        let id_json = serde_json::to_string(&id_val)
            .map_err(|_| VnCoreError::Failure("invalid Codex JSON-RPC id".to_owned()))?;
        return Ok(CodexRpcLineAction::ReplyMethodNotFound(id_json));
    }
    let Some(actual_id) = id_val.as_i64().and_then(|v| i32::try_from(v).ok()) else {
        return Ok(CodexRpcLineAction::Ignore);
    };
    if actual_id != expected_id {
        return Ok(CodexRpcLineAction::Ignore);
    }
    if env.error.is_some() {
        return Err(VnCoreError::Failure(
            "Codex usage RPC unavailable".to_owned(),
        ));
    }
    let Some(result) = env.result.filter(serde_json::Value::is_object) else {
        return Err(VnCoreError::Failure(
            "invalid Codex usage response".to_owned(),
        ));
    };
    Ok(CodexRpcLineAction::ResponseResult(result))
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
    fn codex_rpc_session_lines_and_claude_sample_work() {
        let l1 = r#"{"id":1,"result":{"userAgent":"codex"}}"#;
        assert!(matches!(
            inspect_codex_rpc_line(l1, 1).unwrap(),
            CodexRpcLineAction::ResponseResult(_)
        ));
        let ping = r#"{"id":99,"method":"server/ping","params":{}}"#;
        assert_eq!(
            inspect_codex_rpc_line(ping, 2).unwrap(),
            CodexRpcLineAction::ReplyMethodNotFound("99".to_owned())
        );

        let now = 1_800_000_000i64;
        assert_eq!(
            parse_iso_timestamp_unix_sec("2027-01-15T08:00:00+00:00"),
            Some(1_800_000_000)
        );
        let sample = br#"{"observed_at":"2027-01-15T08:00:00Z","rate_limits":{"five_hour":{"used_percentage":33.5,"resets_at":1800010000}}}"#;
        let parsed = parse_claude_sample_json(sample, now).unwrap();
        assert_eq!(parsed.state, AiUsageState::Ready);
        assert_eq!(parsed.windows.len(), 1);
        assert_eq!(parsed.windows[0].used_percent, 33.5);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn iso_timestamp_parser_never_panics(s in "\\PC*") {
            let _ = parse_iso_timestamp_unix_sec(&s);
        }

        #[test]
        fn codex_rpc_line_parser_never_panics(s in "\\PC*") {
            let _ = inspect_codex_rpc_line(&s, 1);
        }
    }
}
