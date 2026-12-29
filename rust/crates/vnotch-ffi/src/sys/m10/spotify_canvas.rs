//! Spotify Canvas URL lookup: public HTML scraper, anonymous track lookup, and in-memory URL cache.

use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use vnotch_core::VnCoreError;
use vnotch_core::foundation::catalog::{
    CatalogKind, CatalogQuery, catalog_select, contains_persisted_query_not_found,
};
use vnotch_core::lyrics::BoundedLruCache;
use vnotch_core::media::spotify::{
    DEFAULT_TOTP_DIGITS, DEFAULT_TOTP_PERIOD_SECS, SpotifyCanvasConsent, generate_totp,
    is_valid_canvas_url, normalize_track_uri, parse_musixmatch_track_response,
    score_musixmatch_candidate,
};

use super::http_shared::{
    MAX_TEXT_RESPONSE_BYTES, MediaEvent, decode_base64, http_client, next_job_id,
    read_limited_bytes, resolve_media_queue, runtime, track_lookup_url,
    try_acquire_media_fetch_slot,
};
use crate::events::EventQueue;

const TOTAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const STEP_HTTP_TIMEOUT: Duration = Duration::from_millis(8000);
const MAX_SCRIPT_BYTES: usize = 8 * 1024 * 1024;
const MAX_CANVAS_REQUEST_BYTES: usize = 32 * 1024;

const DEFAULT_TOTP_VER: &str = "61";
const DEFAULT_TOTP_SECRET_B64: &str =
    "Mzc2MTM2Mzg3NTM4NDU5ODkzODgzMzEyMzEwOTExOTkyODQ3MTEyNDQ4ODk0NDEwMjEwNTExMjk3MTA4";
const DEFAULT_FIND_TRACKS_HASH: &str =
    "903df2a65d8121e27d73a2be03c01e88ebe6021bb6d4eb82a389e35d87e51d27";
const DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/127.0.0.0 Safari/537.36";
const MOBILE_UA: &str = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/127.0.0.0 Mobile Safari/537.36";

/// Request JSON accepted by `vn_spotify_canvas_fetch_async`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyCanvasFetchRequestJson {
    /// Track title.
    #[serde(default)]
    pub title: String,
    /// Artist name.
    #[serde(default)]
    pub artist: String,
    /// Album and source disambiguate recordings with identical display names.
    #[serde(default)]
    pub album: String,
    /// Originating player.
    #[serde(default)]
    pub media_source: String,
    /// Video identity when supplied by the player.
    #[serde(default)]
    pub youtube_video_id: String,
    /// Clip length for cache isolation only. The provider needs the full song duration.
    #[serde(default)]
    pub preview_ms: i64,
    /// Optional Spotify track ID or URI.
    #[serde(default)]
    pub track_id_or_uri: String,
    /// Optional duration in milliseconds.
    #[serde(default)]
    pub duration_ms: i64,
    /// Privacy consent flag.
    #[serde(default)]
    pub consent_granted: bool,
    /// Feature toggle flag.
    #[serde(default)]
    pub feature_enabled: bool,
}

#[derive(Default)]
struct TokenState {
    access_token: String,
    expires_at: Option<Instant>,
    mxm_token: String,
    mxm_expires_at: Option<Instant>,
    find_tracks_hash: String,
}

impl TokenState {
    fn new() -> Self {
        Self {
            find_tracks_hash: DEFAULT_FIND_TRACKS_HASH.to_owned(),
            ..Default::default()
        }
    }
}

struct InFlightCanvasJob {
    job_id: u64,
    abort: tokio::task::AbortHandle,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum CanvasCacheKey {
    Track(String),
    Recording {
        title: String,
        artist: String,
        album: String,
        source: String,
        video_id: String,
        duration_ms: i64,
        preview_ms: i64,
    },
}

fn canvas_cache_key(req: &SpotifyCanvasFetchRequestJson) -> CanvasCacheKey {
    if !req.track_id_or_uri.trim().is_empty() {
        return CanvasCacheKey::Track(req.track_id_or_uri.trim().to_owned());
    }
    CanvasCacheKey::Recording {
        title: req.title.trim().to_owned(),
        artist: req.artist.trim().to_owned(),
        album: req.album.trim().to_owned(),
        source: req.media_source.trim().to_owned(),
        video_id: req.youtube_video_id.trim().to_owned(),
        duration_ms: req.duration_ms,
        preview_ms: req.preview_ms,
    }
}

/// Native Spotify Canvas resolver with a 128-entry in-memory URL cache.
pub struct SpotifyCanvasHost {
    lru: Mutex<BoundedLruCache<CanvasCacheKey, String>>,
    tokens: Arc<tokio::sync::Mutex<TokenState>>,
    queue: Arc<EventQueue<MediaEvent>>,
    in_flight: Mutex<Option<InFlightCanvasJob>>,
}

impl Drop for SpotifyCanvasHost {
    fn drop(&mut self) {
        self.cancel_in_flight();
    }
}

impl SpotifyCanvasHost {
    /// Creates a [`SpotifyCanvasHost`]. The legacy cache directory is ignored for ABI compatibility.
    #[must_use]
    pub fn new(session_handle: i64, _cache_dir: &str) -> Self {
        Self {
            lru: Mutex::new(BoundedLruCache::new(128)),
            tokens: Arc::new(tokio::sync::Mutex::new(TokenState::new())),
            queue: resolve_media_queue(session_handle),
            in_flight: Mutex::new(None),
        }
    }

    /// Cancels any active lookup and synchronously releases its fetch-gate permit.
    pub fn cancel_in_flight(&self) {
        if let Some(job) = self.in_flight.lock().take() {
            job.abort.abort();
        }
    }

    fn clear_in_flight_if_matches(&self, job_id: u64) {
        let mut guard = self.in_flight.lock();
        if guard.as_ref().is_some_and(|job| job.job_id == job_id) {
            drop(guard.take());
        }
    }

    /// Clears the in-memory URL and token caches without touching the filesystem.
    pub fn clear_cache(&self) {
        self.lru.lock().clear();
        if let Ok(mut tok) = self.tokens.try_lock() {
            tok.access_token.clear();
            tok.expires_at = None;
        }
    }

    /// Schedules an asynchronous Canvas lookup bounded to 30 seconds, returning a `job_id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if request JSON is malformed or missing identifiers.
    pub fn fetch_async(self: &Arc<Self>, req_json: &[u8]) -> Result<u64, VnCoreError> {
        if req_json.len() > MAX_CANVAS_REQUEST_BYTES {
            return Err(VnCoreError::LimitExceeded("Canvas request exceeds 32 KiB"));
        }
        let req: SpotifyCanvasFetchRequestJson = serde_json::from_slice(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid Canvas fetch request JSON"))?;
        let key = build_canvas_key(&req)?;
        let job_id = next_job_id();
        let consent = if req.consent_granted {
            SpotifyCanvasConsent::Granted
        } else {
            SpotifyCanvasConsent::Denied
        };
        if !consent.can_fetch(req.feature_enabled) {
            return Ok(self.push_canvas_event(job_id, key, None));
        }
        if let Some(hit) = self.lru.lock().get(&canvas_cache_key(&req)).cloned() {
            return Ok(self.push_canvas_event(job_id, key, Some(hit)));
        }
        self.spawn_canvas_lookup(job_id, key, req)?;
        Ok(job_id)
    }

    fn spawn_canvas_lookup(
        self: &Arc<Self>,
        job_id: u64,
        key: String,
        req: SpotifyCanvasFetchRequestJson,
    ) -> Result<(), VnCoreError> {
        self.cancel_in_flight();
        let rt = runtime()?;
        let Some(fetch_slot) = try_acquire_media_fetch_slot() else {
            let _ = self.push_canvas_event(job_id, key, None);
            return Ok(());
        };
        let this = Arc::clone(self);
        let task_key = key.clone();
        let mut guard = self.in_flight.lock();
        let join = rt.spawn(async move {
            let resolved = tokio::time::timeout(TOTAL_REQUEST_TIMEOUT, this.resolve_pipeline(&req))
                .await
                .ok()
                .flatten();
            if let Some(ref url) = resolved {
                this.lru.lock().insert(canvas_cache_key(&req), url.clone());
            }
            this.clear_in_flight_if_matches(job_id);
            this.push_canvas_event(job_id, task_key, resolved);
        });
        *guard = Some(InFlightCanvasJob {
            job_id,
            abort: join.abort_handle(),
            _permit: fetch_slot,
        });
        Ok(())
    }

    async fn resolve_pipeline(&self, req: &SpotifyCanvasFetchRequestJson) -> Option<String> {
        let client = http_client().ok()?;
        let track_uri = if req.track_id_or_uri.trim().is_empty() {
            let access_token = self.resolve_access_token(client).await.unwrap_or_default();
            self.resolve_track_uri(client, req, &access_token).await?
        } else {
            normalize_track_uri(&req.track_id_or_uri).ok()?
        };
        fetch_public_canvas(client, &track_uri).await
    }

    async fn resolve_access_token(&self, client: &Client) -> Option<String> {
        let mut state = self.tokens.lock().await;
        let fresh = !state.access_token.is_empty()
            && state
                .expires_at
                .is_some_and(|t| t > Instant::now() + Duration::from_secs(60));
        if fresh {
            return Some(state.access_token.clone());
        }
        let (token, ttl) = fetch_spotify_web_token(client).await?;
        state.access_token.clone_from(&token);
        state.expires_at = Some(Instant::now() + ttl);
        Some(token)
    }

    async fn resolve_track_uri(
        &self,
        client: &Client,
        req: &SpotifyCanvasFetchRequestJson,
        token: &str,
    ) -> Option<String> {
        if !req.track_id_or_uri.trim().is_empty() {
            return normalize_track_uri(&req.track_id_or_uri).ok();
        }
        if !token.is_empty()
            && let Some(id) = self.query_pathfinder_track_id(client, req, token).await
        {
            return normalize_track_uri(&id).ok();
        }
        self.resolve_track_via_musixmatch(client, req).await
    }

    async fn query_pathfinder_track_id(
        &self,
        client: &Client,
        req: &SpotifyCanvasFetchRequestJson,
        token: &str,
    ) -> Option<String> {
        let bytes = self
            .find_tracks(client, &req.title, &req.artist, token)
            .await?;
        let sel = catalog_select(
            &bytes,
            CatalogKind::SpotifyPathfinderId,
            &CatalogQuery {
                title: req.title.trim(),
                artist: req.artist.trim(),
                album: req.album.trim(),
                target_ms: req.duration_ms.max(0),
                ..Default::default()
            },
        )
        .ok()?;
        (!sel.text.is_empty()).then_some(sel.text)
    }

    async fn find_tracks(
        &self,
        client: &Client,
        title: &str,
        artist: &str,
        token: &str,
    ) -> Option<Vec<u8>> {
        let mut hash = self.tokens.lock().await.find_tracks_hash.clone();
        let (bytes, rejected) = query_find_tracks(client, title, artist, token, &hash).await;
        let not_found = bytes
            .as_deref()
            .is_some_and(contains_persisted_query_not_found);
        if rejected || not_found {
            if let Some(new_hash) = self.refresh_query_hash(client, &hash).await {
                hash = new_hash;
                query_find_tracks(client, title, artist, token, &hash)
                    .await
                    .0
            } else {
                bytes
            }
        } else {
            bytes
        }
    }

    async fn refresh_query_hash(&self, client: &Client, failed_hash: &str) -> Option<String> {
        let mut state = self.tokens.lock().await;
        let current = &state.find_tracks_hash;
        if current != failed_hash {
            return Some(current.clone());
        }
        let html = get_text_with_ua(client, "https://open.spotify.com/", MOBILE_UA).await?;
        let script_url = find_spotify_script_url(&html, true)?;
        let script = get_limited_text(client, &script_url, MOBILE_UA, MAX_SCRIPT_BYTES).await?;
        if let Some(h) = find_operation_hash(&script, "findTracks") {
            state.find_tracks_hash = h;
        }
        Some(state.find_tracks_hash.clone())
    }

    async fn resolve_track_via_musixmatch(
        &self,
        client: &Client,
        req: &SpotifyCanvasFetchRequestJson,
    ) -> Option<String> {
        let mxm_tok = self.get_musixmatch_token(client).await?;
        let dur = req.duration_ms.max(0).saturating_add(500) / 1000;
        let url = track_lookup_url(
            "https://apic-desktop.musixmatch.com/ws/1.1/macro.subtitles.get",
            &[
                ("format", "json"),
                ("namespace", "lyrics_richsynched"),
                ("subtitle_format", "mxm"),
                ("app_id", "web-desktop-app-v1.0"),
                ("usertoken", mxm_tok.as_str()),
                ("q_artist", req.artist.trim()),
                ("q_artists", req.artist.trim()),
                ("q_track", req.title.trim()),
            ],
            dur,
            &["q_duration", "f_subtitle_length"],
        )?;
        let body = send_mxm(client, url).await?;
        pick_mxm_spotify_uri(&body, req, dur)
    }

    async fn get_musixmatch_token(&self, client: &Client) -> Option<String> {
        let mut state = self.tokens.lock().await;
        if !state.mxm_token.is_empty()
            && state
                .mxm_expires_at
                .is_some_and(|t| t > Instant::now() + Duration::from_secs(60))
        {
            return Some(state.mxm_token.clone());
        }
        let url = reqwest::Url::parse(
            "https://apic-desktop.musixmatch.com/ws/1.1/token.get?app_id=web-desktop-app-v1.0",
        )
        .ok()?;
        let json = send_mxm(client, url).await?;
        let v: serde_json::Value = serde_json::from_str(&json).ok()?;
        let tok = find_json_str(&v, "user_token")?;
        if tok.trim().is_empty() {
            return None;
        }
        state.mxm_token.clone_from(&tok);
        state.mxm_expires_at = Some(Instant::now() + Duration::from_secs(540));
        Some(tok)
    }

    fn push_canvas_event(&self, job_id: u64, track_key: String, canvas_url: Option<String>) -> u64 {
        let _ = self.queue.push(MediaEvent::CanvasCompleted {
            job_id,
            track_key,
            canvas_url,
        });
        job_id
    }
}

fn build_canvas_key(req: &SpotifyCanvasFetchRequestJson) -> Result<String, VnCoreError> {
    let key = if req.track_id_or_uri.trim().is_empty() {
        format!("{}|{}", req.title.trim(), req.artist.trim())
    } else {
        req.track_id_or_uri.trim().to_owned()
    };
    if key.is_empty() || key == "|" {
        return Err(VnCoreError::InvalidArg("empty Spotify Canvas track key"));
    }
    Ok(key)
}

fn pick_mxm_spotify_uri(
    body: &str,
    req: &SpotifyCanvasFetchRequestJson,
    dur: i64,
) -> Option<String> {
    let list = parse_musixmatch_track_response(body);
    if let Some(best) = list
        .into_iter()
        .filter(|c| !c.track_spotify_id.is_empty())
        .max_by_key(|c| score_musixmatch_candidate(c, req.title.trim(), req.artist.trim(), dur))
        && let Ok(uri) = normalize_track_uri(&best.track_spotify_id)
    {
        return Some(uri);
    }
    let q = CatalogQuery {
        title: req.title.trim(),
        artist: req.artist.trim(),
        album: req.album.trim(),
        target_ms: dur.saturating_mul(1000),
        context_bytes: &[],
        context_id: 0,
    };
    let sel = catalog_select(body.as_bytes(), CatalogKind::SpotifyGeneric, &q).ok()?;
    (!sel.text.is_empty())
        .then(|| normalize_track_uri(&sel.text).ok())
        .flatten()
}

async fn fetch_spotify_web_token(client: &Client) -> Option<(String, Duration)> {
    let local_ms = current_unix_ms();
    let server_ms = fetch_server_time_ms(client, local_ms).await;
    let url = build_spotify_token_url(local_ms, server_ms)?;
    let resp = add_spotify_headers(client.get(url))
        .timeout(STEP_HTTP_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await?;
    parse_spotify_token_json(&bytes, local_ms)
}

fn build_spotify_token_url(local_ms: i64, server_ms: i64) -> Option<reqwest::Url> {
    let secret = decode_base64(DEFAULT_TOTP_SECRET_B64)?;
    let totp = generate_totp(
        &secret,
        local_ms,
        DEFAULT_TOTP_PERIOD_SECS,
        DEFAULT_TOTP_DIGITS,
    )
    .ok()?;
    let srv_totp = generate_totp(
        &secret,
        server_ms,
        DEFAULT_TOTP_PERIOD_SECS,
        DEFAULT_TOTP_DIGITS,
    )
    .ok()?;
    reqwest::Url::parse_with_params(
        "https://open.spotify.com/api/token",
        &[
            ("reason", "init"),
            ("productType", "mobile-web-player"),
            ("totp", totp.as_str()),
            ("totpVer", DEFAULT_TOTP_VER),
            ("totpServer", srv_totp.as_str()),
        ],
    )
    .ok()
}

fn parse_spotify_token_json(bytes: &[u8], local_ms: i64) -> Option<(String, Duration)> {
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let tok = v
        .get("accessToken")
        .or_else(|| v.get("access_token"))
        .and_then(serde_json::Value::as_str)?
        .trim()
        .to_owned();
    if tok.is_empty() {
        return None;
    }
    let exp_ms = v
        .get("accessTokenExpirationTimestampMs")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(local_ms + 1_800_000);
    let ttl_secs = u64::try_from(((exp_ms - local_ms) / 1000).clamp(60, 3600)).unwrap_or(1800);
    Some((tok, Duration::from_secs(ttl_secs)))
}

async fn fetch_server_time_ms(client: &Client, fallback_ms: i64) -> i64 {
    let req = add_spotify_headers(client.get("https://open.spotify.com/api/server-time"))
        .timeout(STEP_HTTP_TIMEOUT);
    let Ok(resp) = req.send().await else {
        return fallback_ms;
    };
    let Some(bytes) = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await else {
        return fallback_ms;
    };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return fallback_ms;
    };
    v.get("serverTime")
        .and_then(serde_json::Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
        .map_or(fallback_ms, |s| {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "Unix epoch seconds*1000 fits cleanly inside i64"
            )]
            {
                (s * 1000.0) as i64
            }
        })
}

fn add_spotify_headers(req: RequestBuilder) -> RequestBuilder {
    req.header("User-Agent", DESKTOP_UA)
        .header("Origin", "https://open.spotify.com")
        .header("Referer", "https://open.spotify.com/")
}

pub(super) async fn find_artwork_tracks(
    client: &Client,
    title: &str,
    artist: &str,
) -> Option<Vec<u8>> {
    static LOOKUP: std::sync::LazyLock<SpotifyCanvasHost> =
        std::sync::LazyLock::new(|| SpotifyCanvasHost::new(0, ""));
    let token = LOOKUP.resolve_access_token(client).await?;
    LOOKUP.find_tracks(client, title, artist, &token).await
}

async fn query_find_tracks(
    client: &Client,
    title: &str,
    artist: &str,
    token: &str,
    hash: &str,
) -> (Option<Vec<u8>>, bool) {
    let q = format!("{} {}", title.trim(), artist.trim());
    let payload = serde_json::json!({
        "variables": { "query": q.trim(), "limit": 5, "offset": 0 },
        "operationName": "findTracks",
        "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash } }
    });
    let Ok(resp) = add_spotify_headers(
        client
            .post("https://api-partner.spotify.com/pathfinder/v2/query")
            .bearer_auth(token)
            .header("Accept", "application/json")
            .json(&payload)
            .timeout(STEP_HTTP_TIMEOUT),
    )
    .send()
    .await
    else {
        return (None, false);
    };
    let rejected = matches!(
        resp.status(),
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::PRECONDITION_FAILED
    );
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await;
    (bytes, rejected)
}

async fn fetch_public_canvas(client: &Client, track_uri: &str) -> Option<String> {
    let canonical = normalize_track_uri(track_uri).ok()?;
    let track_id = canonical.strip_prefix("spotify:track:")?;
    let spotify_link = format!("https://open.spotify.com/track/{track_id}");
    let url = reqwest::Url::parse_with_params(
        "https://www.canvasdownloader.com/canvas",
        &[("link", spotify_link.as_str())],
    )
    .ok()?;
    let html = get_text_with_ua(client, url.as_str(), DESKTOP_UA).await?;
    parse_download_page(&html)
}

fn parse_download_page(html: &str) -> Option<String> {
    let video = html
        .split("<video")
        .skip(1)
        .filter_map(|part| part.split_once("</video>"))
        .map(|(video, _)| video)
        .find(|video| video.contains("id=\"canvas_vid\""))?;
    let (_, source) = video.split_once("<source")?;
    let (source, _) = source.split_once('>')?;
    let (_, src) = source.split_once("src=\"")?;
    let (src, _) = src.split_once('"')?;
    let url = src.replace("&amp;", "&");
    // Only the requested video's Spotify CDN source may reach the media player.
    (url.starts_with("https://canvaz.scdn.co/") && is_valid_canvas_url(&url)).then_some(url)
}

async fn get_text_with_ua(client: &Client, url: &str, ua: &str) -> Option<String> {
    get_limited_text(client, url, ua, MAX_TEXT_RESPONSE_BYTES).await
}

async fn get_limited_text(
    client: &Client,
    url: &str,
    ua: &str,
    max_bytes: usize,
) -> Option<String> {
    let resp = client
        .get(url)
        .header("User-Agent", ua)
        .timeout(STEP_HTTP_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, max_bytes).await?;
    String::from_utf8(bytes).ok()
}

async fn send_mxm(client: &Client, url: reqwest::Url) -> Option<String> {
    let resp = client
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .header("Accept", "application/json")
        .timeout(STEP_HTTP_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await?;
    String::from_utf8(bytes).ok()
}

fn find_json_str(val: &serde_json::Value, key: &str) -> Option<String> {
    match val {
        serde_json::Value::Object(map) => {
            if let Some(s) = map.get(key).and_then(serde_json::Value::as_str) {
                return Some(s.to_owned());
            }
            map.values().find_map(|v| find_json_str(v, key))
        }
        serde_json::Value::Array(arr) => arr.iter().find_map(|v| find_json_str(v, key)),
        _ => None,
    }
}

fn find_spotify_script_url(html: &str, prefer_mobile: bool) -> Option<String> {
    let mobile = "https://open.spotifycdn.com/cdn/build/mobile-web-player/mobile-web-player.";
    let desktop = "https://open.spotifycdn.com/cdn/build/web-player/web-player.";
    let (first, second) = if prefer_mobile {
        (mobile, desktop)
    } else {
        (desktop, mobile)
    };
    match_script_prefix(html, first).or_else(|| match_script_prefix(html, second))
}

fn match_script_prefix(html: &str, prefix: &str) -> Option<String> {
    let mut from = 0usize;
    while from < html.len() {
        let rel = html[from..].find(prefix)?;
        let start = from + rel;
        let rest = &html[start + prefix.len()..];
        let hex_len = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        if hex_len > 0 {
            let tail = &rest[hex_len..];
            if tail.starts_with(".mjs") {
                return Some(html[start..start + prefix.len() + hex_len + 4].to_owned());
            }
            if tail.starts_with(".js") {
                return Some(html[start..start + prefix.len() + hex_len + 3].to_owned());
            }
        }
        from = start + 1;
    }
    None
}

fn find_operation_hash(script: &str, op: &str) -> Option<String> {
    let needle = format!("\"{op}\"");
    for (idx, _) in script.match_indices(&needle) {
        let after_op = script[idx + needle.len()..].trim_start();
        let Some(after_comma1) = after_op.strip_prefix(',').map(str::trim_start) else {
            continue;
        };
        let Some(after_query) = after_comma1.strip_prefix("\"query\"") else {
            continue;
        };
        let Some(after_comma2) = after_query
            .trim_start()
            .strip_prefix(',')
            .map(str::trim_start)
        else {
            continue;
        };
        if let Some(quoted) = after_comma2.strip_prefix('"')
            && quoted.len() >= 65
            && quoted.as_bytes()[64] == b'"'
            && quoted[..64].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(quoted[..64].to_owned());
        }
    }
    None
}

fn current_unix_ms() -> i64 {
    #[cfg(all(windows, not(miri)))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        1_735_000_000_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_lookups_separate_recordings_and_sources() {
        let req: SpotifyCanvasFetchRequestJson =
            serde_json::from_str(r#"{"title":"Song","artist":"Artist"}"#).unwrap();
        let key = canvas_cache_key(&req);
        for variant in [
            SpotifyCanvasFetchRequestJson {
                album: "Live".into(),
                ..req.clone()
            },
            SpotifyCanvasFetchRequestJson {
                media_source: "TIDAL".into(),
                ..req.clone()
            },
            SpotifyCanvasFetchRequestJson {
                youtube_video_id: "abcdefghijk".into(),
                ..req.clone()
            },
            SpotifyCanvasFetchRequestJson {
                duration_ms: 180_000,
                ..req.clone()
            },
            SpotifyCanvasFetchRequestJson {
                preview_ms: 60_000,
                ..req.clone()
            },
        ] {
            assert_ne!(key, canvas_cache_key(&variant));
        }
    }

    #[test]
    fn download_page_extracts_only_the_requested_canvas_video() {
        let url = "https://canvaz.scdn.co/upload/artist/example/video/loop.cnvs.mp4";
        let html = format!(
            r#"<script>["https://canvaz.scdn.co/featured.mp4"]</script>
            <video id="canvas_vid"><source src="{url}" type="video/mp4" /></video>"#
        );
        assert_eq!(parse_download_page(&html).as_deref(), Some(url));
        assert_eq!(
            parse_download_page(r#"<script>["https://canvaz.scdn.co/featured.mp4"]</script>"#),
            None
        );
        assert_eq!(parse_download_page("<h1>Canvas not found</h1>"), None);
    }

    #[test]
    fn download_page_rejects_untrusted_or_non_video_sources() {
        for url in [
            "http://canvaz.scdn.co/loop.mp4",
            "https://canvaz.scdn.co.evil.example/loop.mp4",
            "https://canvaz.scdn.co:444/loop.mp4",
            "https://canvaz.scdn.co@evil.example/loop.mp4",
            "https://canvaz.scdn.co/../loop.mp4",
            "https://canvaz.scdn.co/loop.html",
            "file:///C:/CanvasMedia/loop.mp4",
        ] {
            let html = format!(r#"<video id="canvas_vid"><source src="{url}" /></video>"#);
            assert_eq!(parse_download_page(&html), None, "accepted {url}");
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn cancel_in_flight_releases_fetch_permit_synchronously() {
        let rt = runtime().unwrap();
        let permit = try_acquire_media_fetch_slot().unwrap();
        let join = rt.spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let host = SpotifyCanvasHost::new(0, "");
        *host.in_flight.lock() = Some(InFlightCanvasJob {
            job_id: 99,
            abort: join.abort_handle(),
            _permit: permit,
        });
        host.cancel_in_flight();
        assert!(host.in_flight.lock().is_none());
        let reacquired = try_acquire_media_fetch_slot();
        assert!(reacquired.is_some());
    }
}
