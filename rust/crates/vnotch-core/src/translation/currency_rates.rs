//! Daily exchange-rate decisions, validation and retry state.
use super::currency::{
    RateWindowInput, convert_amount, is_supported_currency, validate_rate_window,
};
use super::currency_decimal::in_bounds;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::HashMap;

/// Persisted format also accepts provider field casing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Rate {
    /// Source ISO currency.
    #[serde(alias = "base")]
    pub base: String,
    /// Destination ISO currency.
    #[serde(alias = "quote")]
    pub quote: String,
    /// Exact JSON decimal, never rounded through a float.
    #[serde(alias = "rate")]
    pub rate: Box<RawValue>,
    /// Provider publication date.
    #[serde(alias = "date")]
    pub date: String,
    /// Date last checked against the provider.
    #[serde(default, alias = "checked")]
    pub checked: String,
}

/// One conversion request, with explicit clock and consent snapshots.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateRequest {
    /// Exact amount represented as a decimal string.
    pub amount: String,
    /// Source ISO code.
    pub source: String,
    /// Destination ISO code.
    pub target: String,
    /// Current local ISO date.
    pub today: String,
    /// Current Unix time in seconds, used only for error backoff.
    pub now: i64,
    /// Current feature consent.
    pub allowed: bool,
    /// Set for a completed HTTP attempt, including transport errors.
    #[serde(default)]
    pub completed: bool,
    /// Provider payload, absent on transport error.
    pub body: Option<String>,
}

/// Either a result, a fetch request, or a localized error key for presentation.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateReply {
    /// URL for the transport adapter; no selected amount is sent to the provider.
    pub url: Option<String>,
    /// Exact rounded converted amount.
    pub amount: Option<String>,
    /// Rate metadata, absent for a same-currency result.
    pub rate: Option<Rate>,
    /// True when serving a stale but valid offline result.
    pub cached: bool,
    /// Localization key on failure.
    pub error: Option<&'static str>,
}

/// In-memory rates and failed-refresh deadlines, owned exclusively by Rust.
#[derive(Default)]
pub struct RateState {
    rates: HashMap<String, Rate>,
    retry_after: HashMap<String, i64>,
}

impl RateRequest {
    /// Validates currencies before any path or URL is constructed.
    #[must_use]
    pub fn valid(&self) -> bool {
        is_supported_currency(&self.source)
            && is_supported_currency(&self.target)
            && in_bounds(&self.amount, 1_000_000_000_000_000, true)
            && iso_day(&self.today).is_some()
    }
    /// Safe cache key, usable only after `valid` succeeds.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}-{}", self.source, self.target)
    }
}

impl Rate {
    /// Reads both the managed cache and the older native Unix-day cache without floating point conversion.
    #[must_use]
    pub fn from_cache(bytes: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Legacy {
            base: String,
            quote: String,
            rate: Box<RawValue>,
            date_day: i32,
            checked_day: i32,
        }
        if let Ok(rate) = serde_json::from_slice(bytes) {
            return Some(rate);
        }
        let legacy: Legacy = serde_json::from_slice(bytes).ok()?;
        Some(Self {
            base: legacy.base,
            quote: legacy.quote,
            rate: legacy.rate,
            date: date_from_day(legacy.date_day)?,
            checked: date_from_day(legacy.checked_day)?,
        })
    }
    /// Verifies pair identity, decimal bounds and freshness against the request.
    #[must_use]
    pub fn valid(&self, request: &RateRequest) -> bool {
        let (Some(date), Some(checked), Some(today)) = (
            iso_day(&self.date),
            iso_day(&self.checked),
            iso_day(&request.today),
        ) else {
            return false;
        };
        validate_rate_window(&RateWindowInput {
            rate_base: &self.base,
            rate_quote: &self.quote,
            source: &request.source,
            target: &request.target,
            rate_in_bounds: in_bounds(self.rate.get(), 1_000_000_000, false),
            rate_date_day_number: date,
            rate_checked_day_number: checked,
            today_day_number: today,
        })
    }
}

fn date_from_day(day: i32) -> Option<String> {
    if !(-719_162..=2_932_896).contains(&day) {
        return None;
    }
    let ticks = (i64::from(day) + 719_162) * 864_000_000_000;
    Some(crate::clipboard::model::UtcTicks(ticks).to_iso_string()[..10].to_owned())
}

impl RateState {
    /// True when a pair has already been loaded into native memory.
    #[must_use]
    pub fn has_rate(&self, request: &RateRequest) -> bool {
        self.rates.contains_key(&request.key())
    }
    /// Resolves a result or asks the transport adapter for a single bounded request.
    pub fn resolve(&mut self, request: &RateRequest, disk: Option<Rate>) -> RateReply {
        if !request.valid() {
            return failure("translation.currencyChoose");
        }
        if request.source == request.target {
            return RateReply {
                amount: Some(request.amount.clone()),
                ..RateReply::default()
            };
        }
        let key = request.key();
        let cached = self
            .rates
            .get(&key)
            .cloned()
            .or(disk)
            .filter(|rate| rate.valid(request));
        if let Some(rate) = &cached {
            self.rates.insert(key.clone(), rate.clone());
        } else {
            self.rates.remove(&key);
        }
        self.resolve_cached(request, cached)
    }

    fn resolve_cached(&mut self, request: &RateRequest, cached: Option<Rate>) -> RateReply {
        let key = request.key();
        if request.completed {
            if let Some(fresh) = fresh_rate(request) {
                self.retry_after.remove(&key);
                self.rates.insert(key, fresh.clone());
                return conversion(request, fresh, false);
            }
            self.retry_after
                .insert(key.clone(), request.now.saturating_add(300));
        } else if let Some(rate) = &cached
            && rate.checked == request.today
        {
            return conversion(request, rate.clone(), false);
        }
        if !request.completed
            && request.allowed
            && self
                .retry_after
                .get(&key)
                .is_none_or(|until| *until <= request.now)
        {
            return RateReply {
                url: Some(format!(
                    "https://api.frankfurter.dev/v2/rate/{}/{}",
                    request.source, request.target
                )),
                ..RateReply::default()
            };
        }
        cached.map_or_else(
            || failure("translation.currencyUnavailable"),
            |rate| conversion(request, rate, true),
        )
    }
}

fn fresh_rate(request: &RateRequest) -> Option<Rate> {
    if !request.allowed {
        return None;
    }
    let body = request.body.as_ref().filter(|body| body.len() <= 16384)?;
    let mut fresh: Rate = serde_json::from_str(body).ok()?;
    fresh.checked.clone_from(&request.today);
    fresh.valid(request).then_some(fresh)
}

fn conversion(request: &RateRequest, rate: Rate, cached: bool) -> RateReply {
    let Some(amount) = convert_amount(&request.amount, rate.rate.get(), &request.target) else {
        return failure("translation.currencyUnavailable");
    };
    RateReply {
        amount: Some(amount),
        rate: Some(rate),
        cached,
        ..RateReply::default()
    }
}
fn failure(error: &'static str) -> RateReply {
    RateReply {
        error: Some(error),
        ..RateReply::default()
    }
}

/// Parses an exact Gregorian ISO date into a Unix day number.
#[must_use]
pub fn iso_day(date: &str) -> Option<i32> {
    if date.len() != 10 || date.as_bytes()[4] != b'-' || date.as_bytes()[7] != b'-' {
        return None;
    }
    if !date
        .bytes()
        .enumerate()
        .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return None;
    }
    let year: i32 = date.get(..4)?.parse().ok()?;
    let month: i32 = date.get(5..7)?.parse().ok()?;
    let day: i32 = date.get(8..)?.parse().ok()?;
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    if !(1..=month_days(year, month)).contains(&day) {
        return None;
    }
    let y = year - i32::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    Some(era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}

fn month_days(year: i32, month: i32) -> i32 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_legacy_native_cache_without_losing_decimal_digits() {
        let rate = Rate::from_cache(br#"{"base":"USD","quote":"EUR","rate":0.1234567890123456789012345678,"dateDay":0,"checkedDay":20454}"#).unwrap();
        assert_eq!(rate.date, "1970-01-01");
        assert_eq!(rate.checked, "2026-01-01");
        assert_eq!(rate.rate.get(), "0.1234567890123456789012345678");
        assert!(date_from_day(i32::MAX).is_none());
    }
    #[test]
    fn rejects_calendar_rollover_and_non_iso_dates() {
        assert_eq!(iso_day("1970-01-01"), Some(0));
        assert!(iso_day("2024-02-29").is_some());
        for date in [
            "2026-02-29",
            "2026-04-31",
            "2026-1-01",
            "2026-10-11junk",
            "0000-01-01",
        ] {
            assert!(iso_day(date).is_none());
        }
    }
}
