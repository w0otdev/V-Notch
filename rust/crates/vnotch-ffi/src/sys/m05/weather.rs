//! Bounded `reqwest` SChannel HTTPS client (`8s` timeout, `512 KiB` body cap) for `ipwho.is` + Open-Meteo.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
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
    fetch_pending: bool,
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
    record_cooldown: bool,
}

impl WeatherFetchError {
    const fn no_cooldown(err: VnCoreError, host: &'static str) -> Self {
        Self {
            err,
            host,
            retry_after_ms: None,
            record_cooldown: false,
        }
    }
}

/// Weather configuration passed to [`WeatherEngineHost::apply_settings`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Flat JSON host settings DTO matching C# WeatherSettingsDto"
)]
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
    /// When `true`, suppresses spawning the internal 15m Tokio actor loop.
    #[serde(default)]
    pub disable_background_actor: bool,
}

struct WeatherInner {
    client: Option<reqwest::Client>,
    settings: Mutex<WeatherHostSettings>,
    cache: Mutex<WeatherForecastCache>,
    cooldowns: Mutex<WeatherCooldownTracker>,
    tracker: Mutex<WeatherStateTracker>,
    latest: Mutex<Option<WeatherForecast>>,
    events: Arc<EventQueue<M05Event>>,
    wake: Arc<Notify>,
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
            .no_proxy()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(Arc::new(crate::sys::m08::http::SsrfSafeDnsResolver))
            .timeout(WEATHER_HTTP_TIMEOUT)
            .user_agent(concat!("V-Notch/", env!("CARGO_PKG_VERSION")))
            .build()
            .ok();
        Self {
            inner: Arc::new(WeatherInner {
                client,
                settings: Mutex::new(WeatherHostSettings::default()),
                cache: Mutex::new(WeatherForecastCache::default()),
                cooldowns: Mutex::new(WeatherCooldownTracker::default()),
                tracker: Mutex::new(WeatherStateTracker::default()),
                latest: Mutex::new(None),
                events: acquire_m05_session_queue(session),
                wake: Arc::new(Notify::new()),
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

    /// Updates settings and evaluates [`decide_weather_settings_change`] atomically.
    pub fn apply_settings(&self, next: WeatherHostSettings) -> WeatherAction {
        let spawn_actor = !next.disable_background_actor;
        let action = {
            let mut settings = self.inner.settings.lock();
            let action = self.inner.apply_settings_locked(&settings, &next);
            *settings = next;
            action
        };
        self.apply_worker_action(action, spawn_actor);
        action
    }

    /// Updates `city` when non-empty under a single `settings` lock RMW.
    pub fn update_manual_city(&self, city: &str) {
        if city.is_empty() {
            return;
        }
        let (action, spawn_actor) = {
            let mut settings = self.inner.settings.lock();
            if settings.city == city {
                return;
            }
            let mut next = settings.clone();
            city.clone_into(&mut next.city);
            let spawn = !next.disable_background_actor;
            let action = self.inner.apply_settings_locked(&settings, &next);
            *settings = next;
            (action, spawn)
        };
        self.apply_worker_action(action, spawn_actor);
    }

    fn apply_worker_action(&self, action: WeatherAction, spawn_actor: bool) {
        match action {
            WeatherAction::Start | WeatherAction::Refresh if spawn_actor => {
                self.inner.tracker.lock().fetch_pending = true;
                self.try_schedule_restart();
                self.inner.wake.notify_one();
            }
            WeatherAction::Disable => self.stop_worker(),
            _ => {}
        }
    }

    fn stop_worker(&self) {
        if let Some(abort) = self.worker_abort.lock().take() {
            abort.abort();
        }
    }

    /// Wake the existing actor so a widget retry respects its privacy and backoff checks.
    pub fn request_refresh(&self) {
        let cfg = self.inner.settings.lock().clone();
        if to_flags(&cfg).is_active() {
            let now_ms = if cfg.now_ms > 0 {
                cfg.now_ms
            } else {
                unix_now_ms()
            };
            if !self
                .inner
                .cooldowns
                .lock()
                .is_cooling_down(OPEN_METEO_FORECAST_HOST, now_ms)
            {
                self.inner.tracker.lock().fetch_pending = true;
            }
        }
        self.inner.wake.notify_one();
    }

    /// Returns whether a background weather fetch is currently queued or in flight.
    #[must_use]
    pub fn is_fetching(&self) -> bool {
        let tracker = self.inner.tracker.lock();
        tracker.is_fetching || tracker.fetch_pending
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
            let wake = Arc::clone(&inner.wake);
            let mut interval = tokio::time::interval(WEATHER_ACTOR_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = notifier.notified() => break,
                    () = wake.notified() => {
                        let _ = inner.refresh_async(false, &cancel).await;
                    }
                    _ = interval.tick() => {
                        let _ = inner.refresh_async(false, &cancel).await;
                    }
                }
            }
        });
        *guard = Some(handle.abort_handle());
    }

    #[cfg(all(test, not(miri)))]
    pub(crate) fn seed_cached_forecast_for_test(
        &self,
        city: Option<&str>,
        forecast: WeatherForecast,
        now_ms: i64,
    ) {
        self.inner
            .cache
            .lock()
            .insert_forecast(city, forecast, now_ms);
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
    fn apply_settings_locked(
        &self,
        prev: &WeatherHostSettings,
        next: &WeatherHostSettings,
    ) -> WeatherAction {
        let mut tracker = self.tracker.lock();
        let (action, should_clear) = decide_weather_settings_change(
            WeatherSettingsInput {
                previous: to_flags(prev),
                current: to_flags(next),
                is_running: tracker.is_running,
                is_fetching: tracker.is_fetching,
            },
            &prev.city,
            &next.city,
        );
        if should_clear {
            *self.latest.lock() = None;
            self.cache.lock().clear();
            let _ = self.events.push(M05Event::WeatherUpdated(None));
        }
        match action {
            WeatherAction::Start | WeatherAction::Refresh => tracker.is_running = true,
            WeatherAction::Disable => {
                tracker.is_running = false;
                tracker.is_fetching = false;
                tracker.fetch_pending = false;
            }
            WeatherAction::None => {}
        }
        action
    }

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
        if let Some(cached) = self.cached_forecast(manual_city.as_deref(), now_ms) {
            self.tracker.lock().fetch_pending = false;
            return Ok(Some(cached));
        }
        let Some(fetching_guard) = self.acquire_fetch_guard(&cfg, now_ms, force) else {
            return Ok(self.latest.lock().clone());
        };
        let Some(client) = self.client.as_ref() else {
            return Err(VnCoreError::Failure(
                "weather HTTP client unavailable".to_owned(),
            ));
        };
        let cached_ip = manual_city
            .is_none()
            .then(|| self.cache.lock().get_ip_location(now_ms).cloned())
            .flatten();
        let ctx = RemoteWeatherCtx {
            client,
            manual_city: manual_city.as_deref(),
            cached_ip,
            cooldowns: &self.cooldowns,
            now_ms,
        };
        let fetched = run_cancellable_weather_fetch(&ctx, cancel).await;
        drop(fetching_guard);
        self.finish_refresh(manual_city.as_deref(), now_ms, fetched)
    }

    fn cached_forecast(&self, manual_city: Option<&str>, now_ms: i64) -> Option<WeatherForecast> {
        let cached = self
            .cache
            .lock()
            .get_forecast(manual_city, now_ms)
            .cloned()?;
        *self.latest.lock() = Some(cached.clone());
        Some(cached)
    }

    fn acquire_fetch_guard(
        &self,
        cfg: &WeatherHostSettings,
        now_ms: i64,
        force: bool,
    ) -> Option<FetchingGuard<'_>> {
        let mut tracker = self.tracker.lock();
        tracker.fetch_pending = false;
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
                if fail.record_cooldown {
                    self.cooldowns
                        .lock()
                        .record_failure(fail.host, now_ms, fail.retry_after_ms);
                }
                let _ = self
                    .events
                    .push(M05Event::WeatherUpdated(self.latest.lock().clone()));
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

/// Parses an HTTP `Retry-After` header value (delta seconds or RFC 1123 IMF-fixdate) into milliseconds.
#[must_use]
pub fn parse_retry_after_header_ms(raw: &str, now_ms: i64) -> Option<i64> {
    let trimmed = raw.trim();
    if let Ok(secs) = trimmed.parse::<i64>() {
        return (secs > 0).then(|| secs.saturating_mul(1_000));
    }
    let target_ms = parse_http_date_unix_ms(trimmed)?;
    let delta = target_ms.saturating_sub(now_ms);
    (delta > 0).then(|| delta.max(1_000))
}

fn parse_http_month(name: &str) -> Option<u8> {
    match name {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

fn parse_http_date_unix_ms(raw: &str) -> Option<i64> {
    // Supports IMF-fixdate: "Wed, 21 Oct 2015 07:28:00 GMT"
    let (_, rest) = raw.split_once(',')?;
    let mut parts = rest.split_whitespace();
    let day = parts.next()?.parse::<u8>().ok()?;
    let mon = parse_http_month(parts.next()?)?;
    let year = parts.next()?.parse::<i64>().ok()?;
    let time = parts.next()?;
    if !parts.next()?.eq_ignore_ascii_case("GMT") {
        return None;
    }
    let mut hms = time.split(':');
    let h = hms.next()?.parse::<u8>().ok()?;
    let m = hms.next()?.parse::<u8>().ok()?;
    let s = hms.next()?.parse::<u8>().ok()?;
    if !(1970..=9999).contains(&year) || day == 0 || day > 31 || h > 23 || m > 59 || s > 60 {
        return None;
    }
    let days = civil_days_from_epoch(year, mon, day)?;
    let secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(h) * 3_600)?
        .checked_add(i64::from(m) * 60)?
        .checked_add(i64::from(s))?;
    secs.checked_mul(1_000)
}

fn civil_days_from_epoch(year: i64, month: u8, day: u8) -> Option<i64> {
    let y = year.checked_sub(i64::from(month <= 2))?;
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era.checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)
}

fn parse_retry_after_ms(resp: &reqwest::Response, now_ms: i64) -> Option<i64> {
    let raw = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?;
    parse_retry_after_header_ms(raw, now_ms)
}

async fn send_bounded_get(
    ctx: &RemoteWeatherCtx<'_>,
    url: &str,
    host: &'static str,
) -> Result<Vec<u8>, WeatherFetchError> {
    let resp = ctx
        .client
        .get(url)
        .send()
        .await
        .map_err(|e| WeatherFetchError {
            err: VnCoreError::Failure(e.to_string()),
            host,
            retry_after_ms: None,
            record_cooldown: true,
        })?;
    let status = resp.status().as_u16();
    if !resp.status().is_success() {
        let should_backoff = status == 429 || status >= 500;
        let retry_after_ms = should_backoff
            .then(|| parse_retry_after_ms(&resp, ctx.now_ms))
            .flatten();
        return Err(WeatherFetchError {
            err: VnCoreError::Failure(format!("{host} HTTP {status}")),
            host,
            retry_after_ms,
            record_cooldown: should_backoff,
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
        return Err(WeatherFetchError::no_cooldown(
            VnCoreError::LimitExceeded("weather response exceeds 512 KiB"),
            host,
        ));
    }
    let mut buf = Vec::with_capacity(8 * 1024);
    while let Some(chunk) = resp.chunk().await.map_err(|e| WeatherFetchError {
        err: VnCoreError::Failure(e.to_string()),
        host,
        retry_after_ms: None,
        record_cooldown: true,
    })? {
        if buf.len().saturating_add(chunk.len()) > MAX_WEATHER_RESPONSE_BYTES {
            return Err(WeatherFetchError::no_cooldown(
                VnCoreError::LimitExceeded("weather response exceeds 512 KiB"),
                host,
            ));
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
        () = notifier.notified() => Err(WeatherFetchError::no_cooldown(
            VnCoreError::Cancelled,
            OPEN_METEO_FORECAST_HOST,
        )),
        timed = tokio::time::timeout(WEATHER_HTTP_TIMEOUT, fetch_weather_remote(ctx)) => {
            timed.unwrap_or(Err(WeatherFetchError {
                err: VnCoreError::TimedOut("weather HTTP request timed out after 8s"),
                host: OPEN_METEO_FORECAST_HOST,
                retry_after_ms: None,
                record_cooldown: true,
            }))
        }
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
        return Err(WeatherFetchError::no_cooldown(
            VnCoreError::TimedOut("geocoding host in cooldown"),
            OPEN_METEO_GEOCODE_HOST,
        ));
    }
    let url = format!(
        "{OPEN_METEO_GEOCODE_URL}?name={}&count=1&language=en&format=json",
        encode_query_component(city)
    );
    let body = send_bounded_get(ctx, &url, OPEN_METEO_GEOCODE_HOST).await?;
    parse_geocoding_json(&body, city)
        .map_err(|err| WeatherFetchError::no_cooldown(err, OPEN_METEO_GEOCODE_HOST))?
        .ok_or_else(|| {
            WeatherFetchError::no_cooldown(
                VnCoreError::Failure("geocoding location not found".to_owned()),
                OPEN_METEO_GEOCODE_HOST,
            )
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
        return Err(WeatherFetchError::no_cooldown(
            VnCoreError::TimedOut("ipwho.is host in cooldown"),
            IPWHOIS_HOST,
        ));
    }
    let body = send_bounded_get(ctx, IPWHOIS_URL, IPWHOIS_HOST).await?;
    parse_ipwhois_json(&body)
        .map_err(|err| WeatherFetchError::no_cooldown(err, IPWHOIS_HOST))?
        .ok_or_else(|| {
            WeatherFetchError::no_cooldown(
                VnCoreError::Failure("ipwho.is location unavailable".to_owned()),
                IPWHOIS_HOST,
            )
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
    let body = send_bounded_get(ctx, &url, OPEN_METEO_FORECAST_HOST).await?;
    let forecast = parse_forecast_json(&body, &geo.city)
        .map_err(|err| WeatherFetchError::no_cooldown(err, OPEN_METEO_FORECAST_HOST))?;
    Ok((forecast, fresh_ip))
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    #[test]
    fn disable_aborts_and_clears_background_worker_and_reenable_restarts() {
        let host = WeatherEngineHost::new();
        let enable = WeatherHostSettings {
            enable_weather: true,
            allow_online: true,
            ..WeatherHostSettings::default()
        };
        assert_eq!(host.apply_settings(enable.clone()), WeatherAction::Start);
        assert!(host.worker_abort.lock().is_some());

        let disable = WeatherHostSettings {
            enable_weather: false,
            ..enable.clone()
        };
        assert_eq!(host.apply_settings(disable), WeatherAction::Disable);
        assert!(host.worker_abort.lock().is_none());

        assert_eq!(host.apply_settings(enable), WeatherAction::Start);
        assert!(host.worker_abort.lock().is_some());
    }

    #[test]
    fn is_fetching_tracks_pending_disable_and_cached_refresh() {
        let host = WeatherEngineHost::new();
        assert!(!host.is_fetching());

        let cfg = WeatherHostSettings {
            enable_weather: true,
            allow_online: true,
            city: "Hanoi".to_owned(),
            now_ms: 1_000,
            disable_background_actor: true,
            ..WeatherHostSettings::default()
        };
        assert_eq!(host.apply_settings(cfg.clone()), WeatherAction::Start);
        assert!(!host.is_fetching());

        host.request_refresh();
        assert!(host.is_fetching());

        let forecast = WeatherForecast {
            city: "Hanoi".to_owned(),
            temperature: 25,
            high: 29,
            low: 21,
            weather_code: 0,
            condition: "Clear".to_owned(),
            localization_key: "weather.condition.clear".to_owned(),
            is_day: true,
        };
        host.seed_cached_forecast_for_test(Some("Hanoi"), forecast, 1_000);
        assert!(host.refresh(false).is_ok() && !host.is_fetching());

        host.request_refresh();
        assert!(host.is_fetching());
        let off = WeatherHostSettings {
            enable_weather: false,
            ..cfg
        };
        assert_eq!(host.apply_settings(off), WeatherAction::Disable);
        assert!(!host.is_fetching());
    }
}
