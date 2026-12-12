//! Weather formatting, settings decisions, JSON parsing, cooldowns, and forecast cache.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;

/// Maximum forecast response body size accepted from Open-Meteo or `ipwho.is` (`512 KiB`).
pub const MAX_WEATHER_RESPONSE_BYTES: usize = 512 * 1024;

/// Maximum cached city forecasts.
pub const MAX_FORECAST_CACHE_ENTRIES: usize = 8;

/// Forecast cache TTL in milliseconds (`15 min`).
pub const FORECAST_CACHE_TTL_MS: i64 = 15 * 60 * 1000;

/// IP-geolocation cache TTL in milliseconds (`30 min`).
pub const IP_LOCATION_CACHE_TTL_MS: i64 = 30 * 60 * 1000;

const fn is_unicode_whitespace_bmp(ch: char) -> bool {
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

fn trim_unicode_ws(s: &str) -> &str {
    s.trim_matches(is_unicode_whitespace_bmp)
}

const fn is_control_char(ch: char) -> bool {
    let code = ch as u32;
    code <= 0x001F || matches!(code, 0x007F..=0x009F) || ch.is_control()
}

/// Strips control characters and trims surrounding whitespace from a city name.
///
/// Returns `None` if the trimmed input is empty.
#[must_use]
pub fn clean_city(city: &str) -> Option<String> {
    if trim_unicode_ws(city).is_empty() {
        return None;
    }
    let filtered: String = city.chars().filter(|&ch| !is_control_char(ch)).collect();
    Some(trim_unicode_ws(&filtered).to_owned())
}

/// Maps a WMO weather code to its English description (`"—"` if unknown).
#[must_use]
pub const fn describe_weather_code(code: i32) -> &'static str {
    match code {
        0 => "Clear",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Cloudy",
        45 | 48 => "Fog",
        51 | 53 | 55 => "Drizzle",
        56 | 57 => "Freezing drizzle",
        61 | 63 | 65 => "Rain",
        66 | 67 => "Freezing rain",
        71 | 73 | 75 => "Snow",
        77 => "Snow grains",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95 | 96 | 99 => "Thunderstorm",
        _ => "—",
    }
}

/// Compact monochrome symbols supported by the shell's icon font fallbacks.
#[must_use]
pub const fn weather_icon(code: i32, is_day: bool) -> &'static str {
    match code {
        0 | 1 if is_day => "☀",
        0 | 1 => "☾",
        2 if is_day => "⛅",
        45 | 48 => "🌫",
        51..=67 | 80..=82 => "☂",
        71..=77 | 85 | 86 => "❄",
        95 | 96 | 99 => "⛈",
        _ => "☁",
    }
}

/// Maps a WMO weather code to its localization resource key.
#[must_use]
pub const fn weather_localization_key(code: i32) -> &'static str {
    match code {
        0 => "weather.condition.clear",
        1 => "weather.condition.mainlyClear",
        2 => "weather.condition.partlyCloudy",
        3 => "weather.condition.cloudy",
        45 | 48 => "weather.condition.fog",
        51 | 53 | 55 => "weather.condition.drizzle",
        56 | 57 => "weather.condition.freezingDrizzle",
        61 | 63 | 65 => "weather.condition.rain",
        66 | 67 => "weather.condition.freezingRain",
        71 | 73 | 75 => "weather.condition.snow",
        77 => "weather.condition.snowGrains",
        80..=82 => "weather.condition.rainShowers",
        85 | 86 => "weather.condition.snowShowers",
        95 | 96 | 99 => "weather.condition.thunderstorm",
        _ => "weather.condition.unknown",
    }
}

/// Rounds a Celsius temperature half-away-from-zero and clamps to `[-1000, 1000]`.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Result is clamped to [-1000.0, 1000.0] before casting to i32"
)]
pub fn round_temperature(value: f64) -> i32 {
    if !value.is_finite() {
        return 0;
    }
    value.round().clamp(-1000.0, 1000.0) as i32
}

/// Settings-change decision action returned by [`decide_weather_settings_change`].
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WeatherAction {
    /// No lifecycle change needed.
    None = 0,
    /// Stop module, cancel in-flight requests, and clear cached data if `should_clear`.
    Disable = 1,
    /// Start the weather module and perform initial tick.
    Start = 2,
    /// Cancel any pending request and trigger an immediate refresh.
    Refresh = 3,
}

/// Feature flags controlling whether weather network requests are permitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeatherActiveFlags {
    /// Whether weather display is enabled.
    pub enable_weather: bool,
    /// Whether local-only mode is enabled (blocks network).
    pub local_only: bool,
    /// Whether online weather requests are allowed.
    pub allow_online: bool,
}

impl WeatherActiveFlags {
    /// Returns `true` when weather network access is permitted.
    #[must_use]
    pub const fn is_active(self) -> bool {
        self.enable_weather && !self.local_only && self.allow_online
    }
}

/// Inputs for evaluating weather settings transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeatherSettingsInput {
    /// Prior active flags.
    pub previous: WeatherActiveFlags,
    /// Current active flags.
    pub current: WeatherActiveFlags,
    /// Whether the weather module is currently running.
    pub is_running: bool,
    /// Whether a fetch is currently in flight.
    pub is_fetching: bool,
}

/// Returns whether weather refreshes are permitted for the given flags.
#[must_use]
pub const fn weather_can_refresh(flags: WeatherActiveFlags, is_fetching: bool) -> bool {
    flags.is_active() && !is_fetching
}

/// Decides what lifecycle action the weather module must take on settings changes.
#[must_use]
pub fn decide_weather_settings_change(
    input: WeatherSettingsInput,
    previous_city: &str,
    new_city: &str,
) -> (WeatherAction, bool) {
    let was_active = input.previous.is_active();
    let now_active = input.current.is_active();

    if !now_active {
        let should_clear = was_active || input.is_running || input.is_fetching;
        return (WeatherAction::Disable, should_clear);
    }
    if !input.is_running {
        return (WeatherAction::Start, false);
    }
    let same_city = trim_unicode_ws(previous_city).eq_ignore_ascii_case(trim_unicode_ws(new_city));
    let action = if !was_active || !same_city {
        WeatherAction::Refresh
    } else {
        WeatherAction::None
    };
    (action, false)
}

/// Parsed current weather forecast matching C# `WeatherInfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherForecast {
    /// Resolved city name.
    pub city: String,
    /// Rounded current temperature (Celsius).
    pub temperature: i32,
    /// Rounded daily high (Celsius).
    pub high: i32,
    /// Rounded daily low (Celsius).
    pub low: i32,
    /// WMO weather code.
    pub weather_code: i32,
    /// English condition string.
    pub condition: String,
    /// Localization key for the condition.
    pub localization_key: String,
    /// Whether it is currently daytime at the location.
    pub is_day: bool,
}

/// Resolved geographic coordinates and display city name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedLocation {
    /// Latitude in degrees.
    pub lat: f64,
    /// Longitude in degrees.
    pub lon: f64,
    /// Resolved city name.
    pub city: String,
}

#[derive(Deserialize)]
struct OpenMeteoForecastDoc {
    current: Option<OpenMeteoCurrent>,
    daily: Option<OpenMeteoDaily>,
}

#[derive(Deserialize)]
struct OpenMeteoCurrent {
    temperature_2m: Option<f64>,
    weather_code: Option<i32>,
    is_day: Option<i32>,
}

#[derive(Deserialize)]
struct OpenMeteoDaily {
    #[serde(default)]
    temperature_2m_max: Vec<serde_json::Value>,
    #[serde(default)]
    temperature_2m_min: Vec<serde_json::Value>,
}

fn first_finite_f64(values: &[serde_json::Value], fallback: f64) -> f64 {
    values
        .first()
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(fallback)
}

/// Parses an Open-Meteo `/v1/forecast` JSON response into a [`WeatherForecast`].
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on malformed JSON or missing `current` fields.
pub fn parse_forecast_json(bytes: &[u8], city: &str) -> Result<WeatherForecast, VnCoreError> {
    if bytes.len() > MAX_WEATHER_RESPONSE_BYTES {
        return Err(VnCoreError::LimitExceeded(
            "weather response exceeds 512 KiB cap",
        ));
    }
    let doc: OpenMeteoForecastDoc = serde_json::from_slice(bytes)
        .map_err(|_| VnCoreError::InvalidArg("invalid forecast JSON"))?;
    let current = doc
        .current
        .ok_or(VnCoreError::InvalidArg("forecast missing 'current'"))?;
    let temp = current
        .temperature_2m
        .filter(|v| v.is_finite())
        .ok_or(VnCoreError::InvalidArg("forecast missing 'temperature_2m'"))?;
    let weather_code = current
        .weather_code
        .ok_or(VnCoreError::InvalidArg("forecast missing 'weather_code'"))?;
    let is_day = current.is_day == Some(1);

    let (high, low) = match doc.daily {
        Some(daily) => (
            first_finite_f64(&daily.temperature_2m_max, temp),
            first_finite_f64(&daily.temperature_2m_min, temp),
        ),
        None => (temp, temp),
    };

    Ok(WeatherForecast {
        city: city.to_owned(),
        temperature: round_temperature(temp),
        high: round_temperature(high),
        low: round_temperature(low),
        weather_code,
        condition: describe_weather_code(weather_code).to_owned(),
        localization_key: weather_localization_key(weather_code).to_owned(),
        is_day,
    })
}

#[derive(Deserialize)]
struct GeocodingDoc {
    #[serde(default)]
    results: Vec<GeocodingEntry>,
}

#[derive(Deserialize)]
struct GeocodingEntry {
    latitude: f64,
    longitude: f64,
    name: Option<String>,
}

/// Parses an Open-Meteo geocoding JSON payload, returning `None` if `results` is empty.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if the payload is not valid JSON.
pub fn parse_geocoding_json(
    bytes: &[u8],
    fallback_city: &str,
) -> Result<Option<ResolvedLocation>, VnCoreError> {
    if bytes.len() > MAX_WEATHER_RESPONSE_BYTES {
        return Err(VnCoreError::LimitExceeded(
            "geocoding response exceeds 512 KiB cap",
        ));
    }
    let doc: GeocodingDoc = serde_json::from_slice(bytes)
        .map_err(|_| VnCoreError::InvalidArg("invalid geocoding JSON"))?;
    let Some(first) = doc.results.into_iter().next() else {
        return Ok(None);
    };
    if !first.latitude.is_finite() || !first.longitude.is_finite() {
        return Ok(None);
    }
    Ok(Some(ResolvedLocation {
        lat: first.latitude,
        lon: first.longitude,
        city: first.name.unwrap_or_else(|| fallback_city.to_owned()),
    }))
}

#[derive(Deserialize)]
struct IpWhoIsDoc {
    success: Option<bool>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    city: Option<String>,
}

/// Parses an `ipwho.is` JSON payload, returning `None` if `success == false` or coordinates are missing.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if the payload is not valid JSON.
pub fn parse_ipwhois_json(bytes: &[u8]) -> Result<Option<ResolvedLocation>, VnCoreError> {
    if bytes.len() > MAX_WEATHER_RESPONSE_BYTES {
        return Err(VnCoreError::LimitExceeded(
            "ipwho.is response exceeds 512 KiB cap",
        ));
    }
    let doc: IpWhoIsDoc = serde_json::from_slice(bytes)
        .map_err(|_| VnCoreError::InvalidArg("invalid ipwho.is JSON"))?;
    if doc.success == Some(false) {
        return Ok(None);
    }
    let (Some(lat), Some(lon)) = (doc.latitude, doc.longitude) else {
        return Ok(None);
    };
    if !lat.is_finite() || !lon.is_finite() {
        return Ok(None);
    }
    Ok(Some(ResolvedLocation {
        lat,
        lon,
        city: doc.city.unwrap_or_default(),
    }))
}

/// Per-host rate-limit / backoff cooldown state.
#[derive(Debug, Default)]
pub struct WeatherCooldownTracker {
    cooldowns: HashMap<String, (i64, u32)>,
}

impl WeatherCooldownTracker {
    /// Returns `true` if `host` is currently in cooldown at `now_ms`.
    #[must_use]
    pub fn is_cooling_down(&self, host: &str, now_ms: i64) -> bool {
        let key = host.to_ascii_lowercase();
        self.cooldowns
            .get(&key)
            .is_some_and(|&(until, _)| now_ms < until)
    }

    /// Clears cooldown state for `host` after a successful body read.
    pub fn record_success(&mut self, host: &str) {
        self.cooldowns.remove(&host.to_ascii_lowercase());
    }

    /// Records a failure or rate limit for `host`, honoring an optional `retry_after_ms`.
    pub fn record_failure(&mut self, host: &str, now_ms: i64, retry_after_ms: Option<i64>) {
        let key = host.to_ascii_lowercase();
        let prev_failures = self.cooldowns.get(&key).map_or(0, |&(_, f)| f);
        let failures = (prev_failures + 1).min(10);
        let exp_minutes = (1i64 << failures.saturating_sub(1).min(6)).min(60);
        let delay_ms = retry_after_ms.unwrap_or(exp_minutes * 60_000).max(1_000);
        let until = now_ms.saturating_add(delay_ms);
        self.cooldowns.insert(key, (until, failures));
    }
}

/// Forecast and IP-location cache matching `WeatherService.cs` (`cap = 8`, `15 min` / `30 min` TTL).
#[derive(Debug, Default)]
pub struct WeatherForecastCache {
    forecasts: HashMap<String, (WeatherForecast, i64)>,
    ip_location: Option<(ResolvedLocation, i64)>,
}

impl WeatherForecastCache {
    /// Looks up a fresh cached forecast for `manual_city` at `now_ms`.
    #[must_use]
    pub fn get_forecast(&self, manual_city: Option<&str>, now_ms: i64) -> Option<&WeatherForecast> {
        let key = manual_city
            .and_then(clean_city)
            .unwrap_or_default()
            .to_ascii_lowercase();
        self.forecasts
            .get(&key)
            .filter(|&(_, exp)| now_ms < *exp)
            .map(|(w, _)| w)
    }

    /// Stores a forecast under normalized `manual_city`, evicting the oldest entry if full.
    pub fn insert_forecast(
        &mut self,
        manual_city: Option<&str>,
        forecast: WeatherForecast,
        now_ms: i64,
    ) {
        let key = manual_city
            .and_then(clean_city)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !self.forecasts.contains_key(&key)
            && self.forecasts.len() >= MAX_FORECAST_CACHE_ENTRIES
            && let Some(oldest_key) = self
                .forecasts
                .iter()
                .min_by_key(|&(_, &(_, exp))| exp)
                .map(|(k, _)| k.clone())
        {
            self.forecasts.remove(&oldest_key);
        }
        self.forecasts.insert(
            key,
            (forecast, now_ms.saturating_add(FORECAST_CACHE_TTL_MS)),
        );
    }

    /// Returns the cached IP location if valid at `now_ms`.
    #[must_use]
    pub fn get_ip_location(&self, now_ms: i64) -> Option<&ResolvedLocation> {
        self.ip_location
            .as_ref()
            .filter(|(_, exp)| now_ms < *exp)
            .map(|(loc, _)| loc)
    }

    /// Caches an IP-resolved location for `30 min`.
    pub fn set_ip_location(&mut self, loc: ResolvedLocation, now_ms: i64) {
        self.ip_location = Some((loc, now_ms.saturating_add(IP_LOCATION_CACHE_TTL_MS)));
    }

    /// Clears all cached forecasts and IP location.
    pub fn clear(&mut self) {
        self.forecasts.clear();
        self.ip_location = None;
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
    fn compact_icons_follow_local_daylight_and_precipitation() {
        assert_ne!(weather_icon(0, true), weather_icon(0, false));
        assert_eq!(weather_icon(61, true), weather_icon(82, false));
        assert_ne!(weather_icon(61, true), weather_icon(75, true));
        assert_ne!(weather_icon(95, true), weather_icon(3, true));
        assert!(!weather_icon(-1, false).is_empty());
    }

    #[test]
    fn forecast_and_geocoding_roundtrip_and_cache_eviction() {
        let geo = br#"{"results":[{"latitude":21.0285,"longitude":105.8542,"name":"Hanoi"}]}"#;
        let loc = parse_geocoding_json(geo, "Hanoi").unwrap().unwrap();
        assert_eq!(loc.city, "Hanoi");

        let fc = br#"{"current":{"temperature_2m":29.6,"weather_code":1,"is_day":1},"daily":{"temperature_2m_max":[33.4],"temperature_2m_min":[24.5]}}"#;
        let weather = parse_forecast_json(fc, &loc.city).unwrap();
        assert_eq!(weather.temperature, 30);
        assert_eq!(weather.high, 33);
        assert_eq!(weather.low, 25);
        assert_eq!(weather.condition, "Mainly clear");
        assert!(weather.is_day);

        let mut cache = WeatherForecastCache::default();
        for i in 0..10 {
            let mut w = weather.clone();
            let city_key = format!("City{i}");
            w.city = city_key.clone();
            cache.insert_forecast(Some(&city_key), w, i64::from(i) * 1000);
        }
        assert!(cache.get_forecast(Some("City0"), 10_000).is_none());
        assert!(cache.get_forecast(Some("  city9 "), 10_000).is_some());
    }

    #[test]
    fn cooldown_exponential_backoff_caps_at_60_minutes() {
        let mut tracker = WeatherCooldownTracker::default();
        tracker.record_failure("api.open-meteo.com", 0, None);
        assert!(tracker.is_cooling_down("api.open-meteo.com", 59_000));
        assert!(!tracker.is_cooling_down("api.open-meteo.com", 60_000));

        for _ in 0..10 {
            tracker.record_failure("api.open-meteo.com", 100_000, None);
        }
        assert!(tracker.is_cooling_down("api.open-meteo.com", 100_000 + 3_599_000));
        assert!(!tracker.is_cooling_down("api.open-meteo.com", 100_000 + 3_600_000));
        tracker.record_success("api.open-meteo.com");
        assert!(!tracker.is_cooling_down("api.open-meteo.com", 100_000));
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn round_temperature_always_in_range(v in any::<f64>()) {
            let r = round_temperature(v);
            prop_assert!((-1000..=1000).contains(&r));
        }

        #[test]
        fn clean_city_strips_all_control_chars(s in "\\PC*") {
            if let Some(cleaned) = clean_city(&s) {
                prop_assert!(!cleaned.chars().any(is_control_char));
            }
        }
    }
}
