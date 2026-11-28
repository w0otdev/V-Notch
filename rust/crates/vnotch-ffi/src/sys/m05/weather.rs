//! Bounded `reqwest` SChannel HTTPS client (`8s` timeout, `512 KiB` body cap) for `ipwho.is` + Open-Meteo.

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
    parse_ipwhois_json, weather_can_refresh,
};

use super::{ActorCancel, M05Event, acquire_m05_session_queue, shared_runtime};
use crate::events::EventQueue;

const WEATHER_HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const WEATHER_ACTOR_INTERVAL: Duration = Duration::from_mins(15);
const IPWHOIS_HOST: &str = "ipwho.is";
const OPEN_METEO_GEOCODE_HOST: &str = "geocoding-api.open-meteo.com";
const OPEN_METEO_FORECAST_HOST: &str = "api.open-meteo.com";
const IPWHOIS_URL: &str = "https://ipwho.is/";
const OPEN_METEO_GEOCODE_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
const OPEN_METEO_FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";

#[derive(Debug, Default)]
struct WeatherStateTracker {
    is_running: bool,
    is_fetching: bool,
}

struct FetchingGuard<'a>(&'a Mutex<WeatherStateTracker>);

impl Drop for FetchingGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().is_fetching = false;
    }
}

struct WeatherFetchError {
    err: VnCoreError,
    host: &'static str,
    retry_after_ms: Option<i64>,
}

/// Weather configuration passed to [`WeatherEngineHost::apply_settings`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherHostSettings {
    /// Master enable switch.
    pub enable_weather: bool,
    /// Suppress remote HTTP calls when `true`.
    pub local_only: bool,
    /// Allow online HTTP requests when `true`.
    pub allow_online: bool,
    /// Configured city string (`""` resolves location via `ipwho.is`).
    pub city: String,
    /// Last user-initiated refresh monotonic/UTC milliseconds.
    pub last_refresh_ms: i64,
    /// Current wall-clock milliseconds (`0` falls back to `SystemTime`).
    pub now_ms: i64,
}

struct WeatherInner {
    client: reqwest::Client,
    settings: Mutex<WeatherHostSettings>,
    cache: Mutex<WeatherForecastCache>,
    cooldowns: Mutex<WeatherCooldownTracker>,
    tracker: Mutex<WeatherStateTracker>,
    latest: Mutex<Option<WeatherForecast>>,
    events: Arc<EventQueue<M05Event>>,
}

/// Host behind `WeatherEngineHandle`.
pub struct WeatherEngineHost {
    inner: Arc<WeatherInner>,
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
    /// Creates an idle weather host without a shared session.
    #[must_use]
    pub fn new() -> Self {
        Self::for_session(0)
    }

    /// Creates an idle weather host bound to `session`'s event queue.
    #[must_use]
    pub fn for_session(session: i64) -> Self {
        let client = reqwest::Client::builder()
            .timeout(WEATHER_HTTP_TIMEOUT)
            .user_agent("V-Notch/2.4.2")
            .build()
            .unwrap_or_default();
        Self {
            inner: Arc::new(WeatherInner {
                client,
                settings: Mutex::new(WeatherHostSettings::default()),
                cache: Mutex::new(WeatherForecastCache::default()),
                cooldowns: Mutex::new(WeatherCooldownTracker::default()),
                tracker: Mutex::new(WeatherStateTracker::default()),
                latest: Mutex::new(None),
                events: acquire_m05_session_queue(session),
            }),
            cancel: Arc::new(ActorCancel::new()),
            worker_abort: Mutex::new(None),
        }
    }

    /// Returns the shared session event queue.
    #[must_use]
    pub fn events(&self) -> &Arc<EventQueue<M05Event>> {
        &self.inner.events
    }

    /// Updates settings and evaluates [`decide_weather_settings_change`].
    pub fn apply_settings(&self, next: WeatherHostSettings) -> WeatherAction {
        let prev = self.inner.settings.lock().clone();
        let mut tracker = self.inner.tracker.lock();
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
            *self.inner.latest.lock() = None;
            self.inner.cache.lock().clear();
            let _ = self.inner.events.push(M05Event::WeatherUpdated(None));
        }
        match action {
            WeatherAction::Start | WeatherAction::Refresh => tracker.is_running = true,
            WeatherAction::Disable => {
                tracker.is_running = false;
                tracker.is_fetching = false;
            }
            WeatherAction::None => {}
        }
        *self.inner.settings.lock() = next;
        action
    }

    /// Updates `city` when non-empty under a single lock and evaluates settings transitions.
    pub fn update_manual_city(&self, city: &str) {
        if city.is_empty() {
            return;
        }
        let mut next = {
            let guard = self.inner.settings.lock();
            if guard.city == city {
                return;
            }
            guard.clone()
        };
        city.clone_into(&mut next.city);
        let _ = self.apply_settings(next);
    }

    /// Schedules a cancel-safe background `15 min` weather refresh actor loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.worker_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let inner = Arc::clone(&self.inner);
        let handle = rt.spawn(async move {
            let notifier = cancel.notifier();
            let mut interval = tokio::time::interval(WEATHER_ACTOR_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = notifier.notified() => break,
                    _ = interval.tick() => {
                        let _ = inner.refresh_async(false, &cancel).await;
                    }
                }
            }
        });
        *guard = Some(handle.abort_handle());
    }

    /// Returns the latest cached [`WeatherForecast`], if any.
    #[must_use]
    pub fn snapshot(&self) -> Option<WeatherForecast> {
        self.inner.latest.lock().clone()
    }

    /// Refreshes weather via cache or bounded HTTPS lookup (`ipwho.is` + Open-Meteo, `8s` timeout, `512 KiB` cap).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] or [`VnCoreError::Cancelled`] on network/runtime failure.
    pub fn refresh(&self, force: bool) -> Result<Option<WeatherForecast>, VnCoreError> {
        let rt = shared_runtime()?;
        let inner = Arc::clone(&self.inner);
        let cancel = Arc::clone(&self.cancel);
        rt.block_on(async move { inner.refresh_async(force, &cancel).await })
    }
}

impl WeatherInner {
    async fn refresh_async(
        &self,
        force: bool,
        cancel: &Arc<ActorCancel>,
    ) -> Result<Option<WeatherForecast>, VnCoreError> {
        let cfg = self.settings.lock().clone();
        let now_ms = if cfg.now_ms > 0 {
            cfg.now_ms
        } else {
            unix_now_ms()
        };
        let manual_city = clean_city(&cfg.city);
        if let Some(cached) = self
            .cache
            .lock()
            .get_forecast(manual_city.as_deref(), now_ms)
            .cloned()
        {
            *self.latest.lock() = Some(cached.clone());
            return Ok(Some(cached));
        }
        let Some(_fetching_guard) = self.acquire_fetch_guard(&cfg, now_ms, force) else {
            return Ok(self.latest.lock().clone());
        };
        let cached_ip = manual_city
            .is_none()
            .then(|| self.cache.lock().get_ip_location(now_ms).cloned())
            .flatten();
        let ctx = RemoteWeatherCtx {
            client: &self.client,
            manual_city: manual_city.as_deref(),
            cached_ip,
            cooldowns: &self.cooldowns,
            now_ms,
        };
        let fetched = run_cancellable_weather_fetch(&ctx, cancel).await;
        self.finish_refresh(manual_city.as_deref(), now_ms, fetched)
    }

    fn acquire_fetch_guard(
        &self,
        cfg: &WeatherHostSettings,
        now_ms: i64,
        force: bool,
    ) -> Option<FetchingGuard<'_>> {
        let mut tracker = self.tracker.lock();
        if !force && !weather_can_refresh(to_flags(cfg), tracker.is_fetching) {
            return None;
        }
        if !to_flags(cfg).is_active() || tracker.is_fetching {
            return None;
        }
        if !force
            && self
                .cooldowns
                .lock()
                .is_cooling_down(OPEN_METEO_FORECAST_HOST, now_ms)
        {
            return None;
        }
        tracker.is_fetching = true;
        Some(FetchingGuard(&self.tracker))
    }

    fn finish_refresh(
        &self,
        manual_city: Option<&str>,
        now_ms: i64,
        fetched: Result<(WeatherForecast, Option<ResolvedLocation>), WeatherFetchError>,
    ) -> Result<Option<WeatherForecast>, VnCoreError> {
        match fetched {
            Ok((info, fresh_ip_loc)) => {
                {
                    let mut cd = self.cooldowns.lock();
                    cd.record_success(IPWHOIS_HOST);
                    cd.record_success(OPEN_METEO_GEOCODE_HOST);
                    cd.record_success(OPEN_METEO_FORECAST_HOST);
                }
                {
                    let mut cache = self.cache.lock();
                    if let Some(ip_loc) = fresh_ip_loc {
                        cache.set_ip_location(ip_loc, now_ms);
                    }
                    cache.insert_forecast(manual_city, info.clone(), now_ms);
                }
                *self.latest.lock() = Some(info.clone());
                let _ = self
                    .events
                    .push(M05Event::WeatherUpdated(Some(info.clone())));
                Ok(Some(info))
            }
            Err(fail) => {
                self.cooldowns
                    .lock()
                    .record_failure(fail.host, now_ms, fail.retry_after_ms);
                Err(fail.err)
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

fn parse_retry_after_ms(resp: &reqwest::Response) -> Option<i64> {
    let raw = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?;
    let secs = raw.trim().parse::<i64>().ok()?;
    (secs > 0).then(|| secs.saturating_mul(1_000))
}

async fn send_bounded_get(
    client: &reqwest::Client,
    url: &str,
    host: &'static str,
) -> Result<Vec<u8>, WeatherFetchError> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| WeatherFetchError {
            err: VnCoreError::Failure(e.to_string()),
            host,
            retry_after_ms: None,
        })?;
    if !resp.status().is_success() {
        let retry_after_ms = parse_retry_after_ms(&resp);
        return Err(WeatherFetchError {
            err: VnCoreError::Failure(format!("{host} HTTP {}", resp.status().as_u16())),
            host,
            retry_after_ms,
        });
    }
    read_bounded_body(resp, host).await
}

async fn read_bounded_body(
    mut resp: reqwest::Response,
    host: &'static str,
) -> Result<Vec<u8>, WeatherFetchError> {
    if let Some(len) = resp.content_length()
        && len > u64::try_from(MAX_WEATHER_RESPONSE_BYTES).unwrap_or(u64::MAX)
    {
        return Err(WeatherFetchError {
            err: VnCoreError::LimitExceeded("weather response exceeds 512 KiB"),
            host,
            retry_after_ms: None,
        });
    }
    let mut buf = Vec::with_capacity(8 * 1024);
    while let Some(chunk) = resp.chunk().await.map_err(|e| WeatherFetchError {
        err: VnCoreError::Failure(e.to_string()),
        host,
        retry_after_ms: None,
    })? {
        if buf.len().saturating_add(chunk.len()) > MAX_WEATHER_RESPONSE_BYTES {
            return Err(WeatherFetchError {
                err: VnCoreError::LimitExceeded("weather response exceeds 512 KiB"),
                host,
                retry_after_ms: None,
            });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

struct RemoteWeatherCtx<'a> {
    client: &'a reqwest::Client,
    manual_city: Option<&'a str>,
    cached_ip: Option<ResolvedLocation>,
    cooldowns: &'a Mutex<WeatherCooldownTracker>,
    now_ms: i64,
}

async fn run_cancellable_weather_fetch(
    ctx: &RemoteWeatherCtx<'_>,
    cancel: &Arc<ActorCancel>,
) -> Result<(WeatherForecast, Option<ResolvedLocation>), WeatherFetchError> {
    let notifier = cancel.notifier();
    tokio::select! {
        () = notifier.notified() => Err(WeatherFetchError {
            err: VnCoreError::Cancelled,
            host: OPEN_METEO_FORECAST_HOST,
            retry_after_ms: None,
        }),
        res = fetch_weather_remote(ctx) => res,
    }
}

async fn geocode_city_remote(
    ctx: &RemoteWeatherCtx<'_>,
    city: &str,
) -> Result<ResolvedLocation, WeatherFetchError> {
    if ctx
        .cooldowns
        .lock()
        .is_cooling_down(OPEN_METEO_GEOCODE_HOST, ctx.now_ms)
    {
        return Err(WeatherFetchError {
            err: VnCoreError::TimedOut("geocoding host in cooldown"),
            host: OPEN_METEO_GEOCODE_HOST,
            retry_after_ms: None,
        });
    }
    let url = format!(
        "{OPEN_METEO_GEOCODE_URL}?name={}&count=1&language=en&format=json",
        encode_query_component(city)
    );
    let body = send_bounded_get(ctx.client, &url, OPEN_METEO_GEOCODE_HOST).await?;
    parse_geocoding_json(&body, city)
        .map_err(|err| WeatherFetchError {
            err,
            host: OPEN_METEO_GEOCODE_HOST,
            retry_after_ms: None,
        })?
        .ok_or_else(|| WeatherFetchError {
            err: VnCoreError::Failure("geocoding location not found".to_owned()),
            host: OPEN_METEO_GEOCODE_HOST,
            retry_after_ms: None,
        })
}

async fn lookup_ip_location_remote(
    ctx: &RemoteWeatherCtx<'_>,
) -> Result<ResolvedLocation, WeatherFetchError> {
    if ctx
        .cooldowns
        .lock()
        .is_cooling_down(IPWHOIS_HOST, ctx.now_ms)
    {
        return Err(WeatherFetchError {
            err: VnCoreError::TimedOut("ipwho.is host in cooldown"),
            host: IPWHOIS_HOST,
            retry_after_ms: None,
        });
    }
    let body = send_bounded_get(ctx.client, IPWHOIS_URL, IPWHOIS_HOST).await?;
    parse_ipwhois_json(&body)
        .map_err(|err| WeatherFetchError {
            err,
            host: IPWHOIS_HOST,
            retry_after_ms: None,
        })?
        .ok_or_else(|| WeatherFetchError {
            err: VnCoreError::Failure("ipwho.is location unavailable".to_owned()),
            host: IPWHOIS_HOST,
            retry_after_ms: None,
        })
}

async fn resolve_location_remote(
    ctx: &RemoteWeatherCtx<'_>,
) -> Result<(ResolvedLocation, Option<ResolvedLocation>), WeatherFetchError> {
    if let Some(city) = ctx.manual_city {
        return Ok((geocode_city_remote(ctx, city).await?, None));
    }
    if let Some(ref loc) = ctx.cached_ip {
        return Ok((loc.clone(), None));
    }
    let loc = lookup_ip_location_remote(ctx).await?;
    Ok((loc.clone(), Some(loc)))
}

async fn fetch_weather_remote(
    ctx: &RemoteWeatherCtx<'_>,
) -> Result<(WeatherForecast, Option<ResolvedLocation>), WeatherFetchError> {
    let (geo, fresh_ip) = resolve_location_remote(ctx).await?;
    let url = format!(
        "{OPEN_METEO_FORECAST_URL}?latitude={:.4}&longitude={:.4}&current=temperature_2m,weather_code,is_day&daily=temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=1",
        geo.lat, geo.lon
    );
    let body = send_bounded_get(ctx.client, &url, OPEN_METEO_FORECAST_HOST).await?;
    let forecast = parse_forecast_json(&body, &geo.city).map_err(|err| WeatherFetchError {
        err,
        host: OPEN_METEO_FORECAST_HOST,
        retry_after_ms: None,
    })?;
    Ok((forecast, fresh_ip))
}
