//! Bounded `reqwest` SChannel HTTPS client (`8s` timeout, `512 KiB` body cap) for Open-Meteo weather.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::task::AbortHandle;
use vnotch_core::VnCoreError;
use vnotch_core::power::{
    MAX_WEATHER_RESPONSE_BYTES, ResolvedLocation, WeatherAction, WeatherActiveFlags,
    WeatherCooldownTracker, WeatherForecast, WeatherForecastCache, WeatherSettingsInput,
    clean_city, decide_weather_settings_change, parse_forecast_json, parse_geocoding_json,
    weather_can_refresh,
};

use super::{ActorCancel, shared_runtime};

const WEATHER_HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const DEFAULT_WEATHER_CITY: &str = "Ho Chi Minh City";
const OPEN_METEO_GEOCODE_HOST: &str = "geocoding-api.open-meteo.com";
const OPEN_METEO_FORECAST_HOST: &str = "api.open-meteo.com";
const OPEN_METEO_GEOCODE_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
const OPEN_METEO_FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";

#[derive(Debug, Default)]
struct WeatherStateTracker {
    is_running: bool,
    is_fetching: bool,
}

/// Weather configuration passed to [`WeatherEngineHost::apply_settings`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherHostSettings {
    /// Master enable switch.
    pub enable_weather: bool,
    /// Suppress remote Open-Meteo HTTP calls when `true`.
    pub local_only: bool,
    /// Allow online HTTP requests when `true`.
    pub allow_online: bool,
    /// Configured city string (`""` falls back to default).
    pub city: String,
    /// Last user-initiated refresh monotonic/UTC milliseconds.
    pub last_refresh_ms: i64,
    /// Current wall-clock milliseconds (`0` falls back to `SystemTime`).
    pub now_ms: i64,
}

/// Host behind `WeatherEngineHandle`.
pub struct WeatherEngineHost {
    client: reqwest::Client,
    settings: Mutex<WeatherHostSettings>,
    cache: Mutex<WeatherForecastCache>,
    cooldowns: Mutex<WeatherCooldownTracker>,
    tracker: Mutex<WeatherStateTracker>,
    latest: Mutex<Option<WeatherForecast>>,
    cancel: Arc<ActorCancel>,
    worker_abort: Mutex<Option<AbortHandle>>,
}

impl Default for WeatherEngineHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WeatherEngineHost {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.worker_abort.lock().take() {
            abort.abort();
        }
    }
}

impl WeatherEngineHost {
    /// Creates an idle weather host with an SChannel TLS client (`8s` timeout).
    #[must_use]
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(WEATHER_HTTP_TIMEOUT)
            .user_agent("V-Notch/2.4.2")
            .build()
            .unwrap_or_default();
        Self {
            client,
            settings: Mutex::new(WeatherHostSettings::default()),
            cache: Mutex::new(WeatherForecastCache::default()),
            cooldowns: Mutex::new(WeatherCooldownTracker::default()),
            tracker: Mutex::new(WeatherStateTracker::default()),
            latest: Mutex::new(None),
            cancel: Arc::new(ActorCancel::new()),
            worker_abort: Mutex::new(None),
        }
    }

    /// Updates settings and evaluates [`decide_weather_settings_change`].
    pub fn apply_settings(&self, next: WeatherHostSettings) -> WeatherAction {
        let prev = self.settings.lock().clone();
        let mut tracker = self.tracker.lock();
        let (action, should_clear) = decide_weather_settings_change(
            WeatherSettingsInput {
                previous: to_flags(&prev),
                current: to_flags(&next),
                is_running: tracker.is_running,
                is_fetching: tracker.is_fetching,
            },
            &prev.city,
            &next.city,
        );
        if should_clear {
            *self.latest.lock() = None;
            self.cache.lock().clear();
        }
        match action {
            WeatherAction::Start | WeatherAction::Refresh => tracker.is_running = true,
            WeatherAction::Disable => {
                tracker.is_running = false;
                tracker.is_fetching = false;
            }
            WeatherAction::None => {}
        }
        *self.settings.lock() = next;
        action
    }

    /// Schedules a cancel-safe background poll loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.worker_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let handle = rt.spawn(async move {
            let notifier = cancel.notifier();
            tokio::select! {
                () = notifier.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        });
        *guard = Some(handle.abort_handle());
    }

    /// Returns the latest cached [`WeatherForecast`], if any.
    #[must_use]
    pub fn snapshot(&self) -> Option<WeatherForecast> {
        self.latest.lock().clone()
    }

    /// Refreshes weather via cache or bounded HTTPS Open-Meteo lookup (`8s` timeout, `512 KiB` cap).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] or [`VnCoreError::Cancelled`] on network/runtime failure.
    pub fn refresh(&self, force: bool) -> Result<Option<WeatherForecast>, VnCoreError> {
        let cfg = self.settings.lock().clone();
        let now_ms = if cfg.now_ms > 0 {
            cfg.now_ms
        } else {
            unix_now_ms()
        };
        let city = clean_city(&cfg.city).unwrap_or_else(|| DEFAULT_WEATHER_CITY.to_owned());
        if let Some(cached) = self.cache.lock().get_forecast(Some(&city), now_ms).cloned() {
            *self.latest.lock() = Some(cached.clone());
            return Ok(Some(cached));
        }
        if !self.begin_fetch_if_allowed(&cfg, now_ms, force) {
            return Ok(self.snapshot());
        }
        let res = self.execute_remote_fetch(&city);
        self.tracker.lock().is_fetching = false;
        self.finish_refresh(&city, now_ms, res)
    }

    fn begin_fetch_if_allowed(&self, cfg: &WeatherHostSettings, now_ms: i64, force: bool) -> bool {
        let mut tracker = self.tracker.lock();
        if !force && !weather_can_refresh(to_flags(cfg), tracker.is_fetching) {
            return false;
        }
        if !to_flags(cfg).is_active() || tracker.is_fetching {
            return false;
        }
        if !force
            && self
                .cooldowns
                .lock()
                .is_cooling_down(OPEN_METEO_FORECAST_HOST, now_ms)
        {
            return false;
        }
        tracker.is_fetching = true;
        true
    }

    fn execute_remote_fetch(&self, city: &str) -> Result<WeatherForecast, VnCoreError> {
        let rt = shared_runtime()?;
        let client = self.client.clone();
        let cancel = Arc::clone(&self.cancel);
        let city_owned = city.to_owned();
        rt.block_on(async move {
            let notifier = cancel.notifier();
            tokio::select! {
                () = notifier.notified() => Err(VnCoreError::Cancelled),
                res = fetch_weather_remote(&client, &city_owned) => res,
            }
        })
    }

    fn finish_refresh(
        &self,
        city: &str,
        now_ms: i64,
        fetched: Result<WeatherForecast, VnCoreError>,
    ) -> Result<Option<WeatherForecast>, VnCoreError> {
        match fetched {
            Ok(info) => {
                let mut cd = self.cooldowns.lock();
                cd.record_success(OPEN_METEO_GEOCODE_HOST);
                cd.record_success(OPEN_METEO_FORECAST_HOST);
                drop(cd);
                self.cache
                    .lock()
                    .insert_forecast(Some(city), info.clone(), now_ms);
                *self.latest.lock() = Some(info.clone());
                Ok(Some(info))
            }
            Err(err) => {
                self.cooldowns
                    .lock()
                    .record_failure(OPEN_METEO_FORECAST_HOST, now_ms, None);
                Err(err)
            }
        }
    }
}

const fn to_flags(s: &WeatherHostSettings) -> WeatherActiveFlags {
    WeatherActiveFlags {
        enable_weather: s.enable_weather,
        local_only: s.local_only,
        allow_online: s.allow_online,
    }
}

fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            let hi = char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0');
            let lo = char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0');
            out.push(hi.to_ascii_uppercase());
            out.push(lo.to_ascii_uppercase());
        }
    }
    out
}

async fn read_bounded_body(mut resp: reqwest::Response) -> Result<Vec<u8>, VnCoreError> {
    if let Some(len) = resp.content_length()
        && len > u64::try_from(MAX_WEATHER_RESPONSE_BYTES).unwrap_or(u64::MAX)
    {
        return Err(VnCoreError::LimitExceeded(
            "weather response exceeds 512 KiB",
        ));
    }
    let mut buf = Vec::with_capacity(8 * 1024);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| VnCoreError::Failure(e.to_string()))?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_WEATHER_RESPONSE_BYTES {
            return Err(VnCoreError::LimitExceeded(
                "weather response exceeds 512 KiB",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn fetch_geocode_remote(
    client: &reqwest::Client,
    city: &str,
) -> Result<ResolvedLocation, VnCoreError> {
    let url = format!(
        "{OPEN_METEO_GEOCODE_URL}?name={}&count=1&language=en&format=json",
        encode_query_component(city)
    );
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(VnCoreError::Failure(format!(
            "geocoding HTTP {}",
            resp.status().as_u16()
        )));
    }
    let body = read_bounded_body(resp).await?;
    parse_geocoding_json(&body, city)?
        .ok_or_else(|| VnCoreError::Failure("geocoding location not found".to_owned()))
}

async fn fetch_weather_remote(
    client: &reqwest::Client,
    city: &str,
) -> Result<WeatherForecast, VnCoreError> {
    let geo = fetch_geocode_remote(client, city).await?;
    let url = format!(
        "{OPEN_METEO_FORECAST_URL}?latitude={:.4}&longitude={:.4}&current=temperature_2m,weather_code,is_day&daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1",
        geo.lat, geo.lon
    );
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(VnCoreError::Failure(format!(
            "forecast HTTP {}",
            resp.status().as_u16()
        )));
    }
    let body = read_bounded_body(resp).await?;
    parse_forecast_json(&body, &geo.city)
}
