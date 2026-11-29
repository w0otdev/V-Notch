//! Spotify Canvas async pipeline: `sp_dc` TOTP auth, Pathfinder + hash refresh, Musixmatch fallback, and bounded `.mp4` disk cache.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use parking_lot::Mutex;
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use vnotch_core::VnCoreError;
use vnotch_core::foundation::catalog::{
    CatalogKind, CatalogQuery, catalog_select, contains_persisted_query_not_found,
};
use vnotch_core::lyrics::BoundedLruCache;
use vnotch_core::media::spotify::{
    DEFAULT_TOTP_DIGITS, DEFAULT_TOTP_PERIOD_SECS, SpotifyCanvasConsent, build_canvas_request,
    generate_totp, is_valid_canvas_url, normalize_track_uri, parse_canvas_response,
    parse_musixmatch_track_response, score_musixmatch_candidate,
};

use super::http_shared::{
    MAX_CANVAS_VIDEO_BYTES, MAX_TEXT_RESPONSE_BYTES, MediaEvent, decode_base64, http_client,
    next_job_id, read_limited_bytes, resolve_media_queue, runtime,
};
use crate::events::EventQueue;

const TOTAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const STEP_HTTP_TIMEOUT: Duration = Duration::from_millis(8000);
const MAX_SCRIPT_BYTES: usize = 8 * 1024 * 1024;
const MAX_CACHED_MP4_FILES: usize = 8;
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const CACHE_TTL: Duration = Duration::from_hours(12);

const DEFAULT_TOTP_VER: &str = "61";
const DEFAULT_TOTP_SECRET_B64: &str =
    "Mzc2MTM2Mzg3NTM4NDU5ODkzODgzMzEyMzEwOTExOTkyODQ3MTEyNDQ4ODk0NDEwMjEwNTExMjk3MTA4";
const DEFAULT_FIND_TRACKS_HASH: &str =
    "903df2a65d8121e27d73a2be03c01e88ebe6021bb6d4eb82a389e35d87e51d27";
const DEFAULT_CANVAS_HASH: &str =
    "575138ab27cd5c1b3e54da54d0a7cc8d85485402de26340c2145f0f6bb5e7a9f";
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
    /// Optional bearer token supplied by caller.
    #[serde(default)]
    pub bearer_token: String,
    /// Optional `sp_dc` session cookie used to mint a Spotify Web Player token via TOTP.
    #[serde(default)]
    pub session_cookie: String,
}

#[derive(Default)]
struct TokenState {
    session_cookie: String,
    access_token: String,
    expires_at: Option<Instant>,
    mxm_token: String,
    mxm_expires_at: Option<Instant>,
    find_tracks_hash: String,
    canvas_hash: String,
}

impl TokenState {
    fn new() -> Self {
        Self {
            find_tracks_hash: DEFAULT_FIND_TRACKS_HASH.to_owned(),
            canvas_hash: DEFAULT_CANVAS_HASH.to_owned(),
            ..Default::default()
        }
    }
}

/// Native Spotify Canvas resolver with 128-entry LRU + bounded `.mp4` disk cache.
pub struct SpotifyCanvasHost {
    lru: Mutex<BoundedLruCache<String, Option<String>>>,
    tokens: Arc<tokio::sync::Mutex<TokenState>>,
    cache_dir: PathBuf,
    queue: Arc<EventQueue<MediaEvent>>,
}

impl SpotifyCanvasHost {
    /// Creates a [`SpotifyCanvasHost`] rooted at `cache_dir`.
    #[must_use]
    pub fn new(session_handle: i64, cache_dir: &str) -> Self {
        Self {
            lru: Mutex::new(BoundedLruCache::new(128)),
            tokens: Arc::new(tokio::sync::Mutex::new(TokenState::new())),
            cache_dir: PathBuf::from(cache_dir),
            queue: resolve_media_queue(session_handle),
        }
    }

    /// Clears the in-memory 128-entry LRU, token cache, and cached `.mp4`/metadata files on disk.
    pub fn clear_cache(&self) {
        self.lru.lock().clear();
        if let Ok(mut tok) = self.tokens.try_lock() {
            tok.access_token.clear();
            tok.expires_at = None;
        }
        if !self.cache_dir.as_os_str().is_empty()
            && self.cache_dir.exists()
            && let Ok(entries) = std::fs::read_dir(&self.cache_dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .is_some_and(|e| e == "canvas" || e == "mp4")
                {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }

    /// Schedules an asynchronous Canvas lookup bounded to 30 seconds, returning a `job_id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if request JSON is malformed or missing identifiers.
    pub fn fetch_async(self: &Arc<Self>, req_json: &[u8]) -> Result<u64, VnCoreError> {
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
        if let Some(hit) = self.lru.lock().get(&key).cloned() {
            return Ok(self.push_canvas_event(job_id, key, hit));
        }
        let rt = runtime()?;
        let this = Arc::clone(self);
        rt.spawn(async move {
            let resolved = tokio::time::timeout(TOTAL_REQUEST_TIMEOUT, this.resolve_pipeline(&req))
                .await
                .ok()
                .flatten();
            this.lru.lock().insert(key.clone(), resolved.clone());
            this.push_canvas_event(job_id, key, resolved);
        });
        Ok(job_id)
    }

    async fn resolve_pipeline(&self, req: &SpotifyCanvasFetchRequestJson) -> Option<String> {
        let client = http_client().ok()?;
        let access_token = self.resolve_access_token(client, req).await?;
        let track_uri = self.resolve_track_uri(client, req, &access_token).await?;
        let remote_url = self
            .fetch_canvas_url(client, &track_uri, &access_token)
            .await?;
        if self.cache_dir.as_os_str().is_empty() {
            return Some(remote_url);
        }
        cache_canvas_mp4(client, &self.cache_dir, &remote_url)
            .await
            .or(Some(remote_url))
    }

    async fn resolve_access_token(
        &self,
        client: &Client,
        req: &SpotifyCanvasFetchRequestJson,
    ) -> Option<String> {
        if !req.bearer_token.trim().is_empty() {
            return Some(req.bearer_token.trim().to_owned());
        }
        let cookie = normalize_sp_dc(&req.session_cookie).unwrap_or("");
        let mut state = self.tokens.lock().await;
        let fresh = state.session_cookie == cookie
            && !state.access_token.is_empty()
            && state
                .expires_at
                .is_some_and(|t| t > Instant::now() + Duration::from_secs(60));
        if fresh {
            return Some(state.access_token.clone());
        }
        let (token, ttl) = fetch_spotify_web_token(client, cookie).await?;
        cookie.clone_into(&mut state.session_cookie);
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
        if let Some(id) = self.query_pathfinder_track_id(client, req, token).await {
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
        let mut hash = self.tokens.lock().await.find_tracks_hash.clone();
        let (bytes, rejected) = query_find_tracks(client, req, token, &hash).await;
        let not_found = bytes
            .as_deref()
            .is_some_and(contains_persisted_query_not_found);
        let bytes = if rejected || not_found {
            if let Some(new_hash) = self.refresh_query_hash(client, true, &hash).await {
                hash = new_hash;
                query_find_tracks(client, req, token, &hash).await.0
            } else {
                bytes
            }
        } else {
            bytes
        }?;
        let sel = catalog_select(
            &bytes,
            CatalogKind::SpotifyPathfinderId,
            &CatalogQuery {
                title: req.title.trim(),
                artist: req.artist.trim(),
                target_ms: req.duration_ms.max(0),
                ..Default::default()
            },
        )
        .ok()?;
        (!sel.text.is_empty()).then_some(sel.text)
    }

    async fn refresh_query_hash(
        &self,
        client: &Client,
        is_find_tracks: bool,
        failed_hash: &str,
    ) -> Option<String> {
        let mut state = self.tokens.lock().await;
        let current = if is_find_tracks {
            &state.find_tracks_hash
        } else {
            &state.canvas_hash
        };
        if current != failed_hash {
            return Some(current.clone());
        }
        let ua = if is_find_tracks {
            MOBILE_UA
        } else {
            DESKTOP_UA
        };
        let html = get_text_with_ua(client, "https://open.spotify.com/", ua).await?;
        let script_url = find_spotify_script_url(&html, is_find_tracks)?;
        let script = get_limited_text(client, &script_url, ua, MAX_SCRIPT_BYTES).await?;
        if let Some(h) = find_operation_hash(&script, "findTracks") {
            state.find_tracks_hash = h;
        }
        if let Some(h) = find_operation_hash(&script, "canvas") {
            state.canvas_hash = h;
        }
        Some(if is_find_tracks {
            state.find_tracks_hash.clone()
        } else {
            state.canvas_hash.clone()
        })
    }

    async fn resolve_track_via_musixmatch(
        &self,
        client: &Client,
        req: &SpotifyCanvasFetchRequestJson,
    ) -> Option<String> {
        let mxm_tok = self.get_musixmatch_token(client).await?;
        let dur = ((req.duration_ms.max(0) + 500) / 1000).max(1);
        let dur_str = dur.to_string();
        let url = reqwest::Url::parse_with_params(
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
                ("q_duration", dur_str.as_str()),
                ("f_subtitle_length", dur_str.as_str()),
            ],
        )
        .ok()?;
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

    async fn fetch_canvas_url(
        &self,
        client: &Client,
        track_uri: &str,
        token: &str,
    ) -> Option<String> {
        let mut hash = self.tokens.lock().await.canvas_hash.clone();
        let (json, rejected, ok) = query_canvas_pathfinder(client, track_uri, token, &hash).await;
        let not_found = json
            .as_deref()
            .is_some_and(|s| contains_persisted_query_not_found(s.as_bytes()));
        let (json, ok) = if rejected || not_found {
            if let Some(refreshed) = self.refresh_query_hash(client, false, &hash).await {
                hash = refreshed;
                let res = query_canvas_pathfinder(client, track_uri, token, &hash).await;
                (res.0, res.2)
            } else {
                (json, ok)
            }
        } else {
            (json, ok)
        };
        if ok && let Some(ref body) = json {
            match parse_pathfinder_canvas(body) {
                PathfinderCanvas::Found(url) => return Some(url),
                PathfinderCanvas::ConfirmedEmpty => return None,
                PathfinderCanvas::Unresolved => {}
            }
        }
        fetch_legacy_canvas(client, track_uri, token).await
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
        album: "",
        target_ms: dur * 1000,
        context_bytes: &[],
        context_id: 0,
    };
    let sel = catalog_select(body.as_bytes(), CatalogKind::SpotifyGeneric, &q).ok()?;
    (!sel.text.is_empty())
        .then(|| normalize_track_uri(&sel.text).ok())
        .flatten()
}

fn normalize_sp_dc(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.contains([';', '\r', '\n']) {
        return None;
    }
    Some(trimmed)
}

async fn fetch_spotify_web_token(client: &Client, cookie: &str) -> Option<(String, Duration)> {
    let local_ms = current_unix_ms();
    let server_ms = fetch_server_time_ms(client, cookie, local_ms).await;
    let url = build_spotify_token_url(local_ms, server_ms)?;
    let resp = add_spotify_headers(client.get(url), cookie)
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

async fn fetch_server_time_ms(client: &Client, cookie: &str, fallback_ms: i64) -> i64 {
    let req = add_spotify_headers(
        client.get("https://open.spotify.com/api/server-time"),
        cookie,
    )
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

fn add_spotify_headers(mut req: RequestBuilder, cookie: &str) -> RequestBuilder {
    req = req
        .header("User-Agent", DESKTOP_UA)
        .header("Origin", "https://open.spotify.com")
        .header("Referer", "https://open.spotify.com/");
    if !cookie.is_empty() {
        req = req.header("Cookie", format!("sp_dc={cookie}"));
    }
    req
}

async fn query_find_tracks(
    client: &Client,
    req: &SpotifyCanvasFetchRequestJson,
    token: &str,
    hash: &str,
) -> (Option<Vec<u8>>, bool) {
    let q = format!("{} {}", req.title.trim(), req.artist.trim());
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
        "",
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

async fn query_canvas_pathfinder(
    client: &Client,
    track_uri: &str,
    token: &str,
    hash: &str,
) -> (Option<String>, bool, bool) {
    let vars = serde_json::json!({ "trackUri": track_uri }).to_string();
    let ext =
        serde_json::json!({ "persistedQuery": { "version": 1, "sha256Hash": hash } }).to_string();
    let Ok(url) = reqwest::Url::parse_with_params(
        "https://api-partner.spotify.com/pathfinder/v1/query",
        &[
            ("operationName", "canvas"),
            ("variables", vars.as_str()),
            ("extensions", ext.as_str()),
        ],
    ) else {
        return (None, false, false);
    };
    let Ok(resp) = client
        .get(url)
        .bearer_auth(token)
        .header("app-platform", "WebPlayer")
        .header("Accept", "application/json")
        .timeout(STEP_HTTP_TIMEOUT)
        .send()
        .await
    else {
        return (None, false, false);
    };
    let rejected = matches!(
        resp.status(),
        StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::PRECONDITION_FAILED
    );
    let ok = resp.status().is_success();
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await;
    let json = bytes.and_then(|b| String::from_utf8(b).ok());
    (json, rejected, ok)
}

enum PathfinderCanvas {
    Found(String),
    ConfirmedEmpty,
    Unresolved,
}

fn parse_pathfinder_canvas(json: &str) -> PathfinderCanvas {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(json) else {
        return PathfinderCanvas::Unresolved;
    };
    if root
        .get("errors")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|a| !a.is_empty())
    {
        return PathfinderCanvas::Unresolved;
    }
    let Some(canvas) = root
        .get("data")
        .and_then(|d| d.get("trackUnion"))
        .and_then(|t| t.get("canvas"))
    else {
        return PathfinderCanvas::Unresolved;
    };
    if canvas.is_null() {
        return PathfinderCanvas::ConfirmedEmpty;
    }
    match canvas.get("url").and_then(serde_json::Value::as_str) {
        Some(url) if is_valid_canvas_url(url) => PathfinderCanvas::Found(url.to_owned()),
        _ => PathfinderCanvas::ConfirmedEmpty,
    }
}

async fn fetch_legacy_canvas(client: &Client, track_uri: &str, token: &str) -> Option<String> {
    let proto_req = build_canvas_request(track_uri).ok()?;
    let resp = client
        .post("https://spclient.wg.spotify.com/canvaz-cache/v0/canvases")
        .bearer_auth(token)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/protobuf")
        .header("User-Agent", "Spotify/9.0.34.593 iOS/18.4 (iPhone15,3)")
        .body(proto_req)
        .timeout(STEP_HTTP_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await?;
    let entries = parse_canvas_response(&bytes).ok()?;
    entries
        .into_iter()
        .map(|e| e.canvas_url)
        .find(|u| is_valid_canvas_url(u))
}

fn canvas_cache_file_name(remote_url: &str) -> String {
    let digest = Sha256::digest(remote_url.as_bytes());
    let mut name = String::with_capacity(68);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut name, "{b:02X}");
    }
    name.push_str(".mp4");
    name
}

async fn cache_canvas_mp4(client: &Client, root: &Path, remote_url: &str) -> Option<String> {
    let path = root.join(canvas_cache_file_name(remote_url));
    let tmp = path.with_extension("mp4.tmp");
    let _ = std::fs::create_dir_all(root);
    evict_expired_canvas_files(root);
    if path.exists() && path.metadata().is_ok_and(|m| m.len() > 0) {
        return Some(path.to_string_lossy().into_owned());
    }
    let resp = client
        .get(remote_url)
        .timeout(STEP_HTTP_TIMEOUT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, MAX_CANVAS_VIDEO_BYTES).await?;
    if bytes.is_empty() || std::fs::write(&tmp, &bytes).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    trim_canvas_cache(root, &path);
    Some(path.to_string_lossy().into_owned())
}

fn evict_expired_canvas_files(root: &Path) {
    let Ok(now) = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|e| e == "mp4" || e == "canvas")
            && let Ok(meta) = entry.metadata()
            && let Ok(mtime) = meta.modified()
            && let Ok(mt) = mtime.duration_since(SystemTime::UNIX_EPOCH)
            && now.saturating_sub(mt) > CACHE_TTL
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn trim_canvas_cache(root: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut retained = keep.metadata().map_or(0, |m| m.len());
    let mut files: Vec<(SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p == keep || p.extension().is_none_or(|ext| ext != "mp4") {
                return None;
            }
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), p))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (idx, (_, len, path)) in files.into_iter().enumerate() {
        retained = retained.saturating_add(len);
        if idx + 2 > MAX_CACHED_MP4_FILES || retained > MAX_CACHE_BYTES {
            let _ = std::fs::remove_file(path);
        }
    }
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
        .header("Cookie", "AWSELBCORS=0; AWSELB=0")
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
        use std::time::UNIX_EPOCH;
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        1_735_000_000_000
    }
}
