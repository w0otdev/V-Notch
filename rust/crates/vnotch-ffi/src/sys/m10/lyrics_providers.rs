//! Multi-provider async lyrics and `YouTube` subtitle coordinator (`LyricsService`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use vnotch_core::VnCoreError;
use vnotch_core::foundation::catalog::{CatalogKind, CatalogQuery, catalog_select};
use vnotch_core::foundation::catalog_match::{
    lyrics_normalize_for_matching, spotify_extract_track_id,
};
use vnotch_core::lyrics::{
    BoundedLruCache, LyricFormatKind, LyricsProvider, ParsedLyricLine, ParsedLyrics,
    decode_html_entities, decode_krc_to_utf8, generate_search_candidates, is_credit_header_line,
    normalize_provider_order, parse_lrc_mux_response, parse_lyrics, parse_provider_order,
    strip_title_extras,
};
use vnotch_core::media::youtube::{
    YoutubeParseKind, YoutubeSubtitleTrack, is_allowed_caption_base_url, order_subtitle_tracks,
    parse_youtube_payload,
};

use super::http_shared::{
    MAX_TEXT_RESPONSE_BYTES, MediaEvent, decode_base64, http_client, next_job_id,
    read_limited_bytes, resolve_media_queue, runtime,
};
use crate::events::EventQueue;

const PROVIDER_COOLDOWN: Duration = Duration::from_secs(120);
const TIMEOUT_AMLL_KUGOU_LRCMUX: Duration = Duration::from_millis(2000);
const TIMEOUT_NETEASE_QQ: Duration = Duration::from_millis(2200);
const TIMEOUT_LRCLIB_YT: Duration = Duration::from_millis(2500);

/// Request JSON accepted by `vn_lyrics_fetch_async`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsFetchRequestJson {
    /// Track title.
    pub title: String,
    /// Artist string.
    #[serde(default)]
    pub artist: String,
    /// Album title.
    #[serde(default)]
    pub album: String,
    /// Duration in seconds.
    #[serde(default)]
    pub duration_seconds: i64,
    /// Optional provider preference list string.
    #[serde(default)]
    pub provider_order: String,
    /// Optional Spotify track ID or URI used for AMLL TTML DB lookup.
    #[serde(default)]
    pub spotify_track_id: String,
    /// When `true`, continue searching remaining providers until word-timed lines are found.
    #[serde(default)]
    pub find_word_timing: bool,
}

/// Configuration JSON accepted by `vn_lyrics_configure_subtitles`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleConfigJson {
    /// Preferred BCP-47 subtitle language code.
    pub preferred_language: String,
    /// Allow auto-generated (ASR) caption tracks as fallback.
    pub allow_auto_generated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LyricsCacheKey {
    track: String,
    artist: String,
    duration_seconds: i64,
    providers: String,
    spotify_track_id: String,
    find_word_timing: bool,
}

#[derive(Debug, Clone)]
struct LyricsCacheEntry {
    provider: String,
    lyrics: ParsedLyrics,
}

#[derive(Debug, Clone)]
struct SubtitleCacheEntry {
    language: String,
    is_auto_generated: bool,
    lyrics: ParsedLyrics,
}

enum ProviderOutcome {
    Hit(LyricsCacheEntry),
    Miss,
    Cooldown,
}

/// Native async lyrics + `YouTube` subtitle coordinator (`LyricsService`).
pub struct LyricsSessionHost {
    cache: Mutex<BoundedLruCache<LyricsCacheKey, LyricsCacheEntry>>,
    in_flight: Mutex<HashMap<LyricsCacheKey, Vec<u64>>>,
    sub_cache: Mutex<BoundedLruCache<String, SubtitleCacheEntry>>,
    sub_in_flight: Mutex<HashMap<String, Vec<u64>>>,
    cooldowns: Mutex<HashMap<u8, Instant>>,
    subtitle_cfg: Mutex<SubtitleConfigJson>,
    queue: Arc<EventQueue<MediaEvent>>,
}

impl LyricsSessionHost {
    /// Creates a new [`LyricsSessionHost`] bound to `session_handle` and `cache_capacity`.
    #[must_use]
    pub fn new(session_handle: i64, cache_capacity: u32) -> Self {
        let cap = usize::try_from(cache_capacity.clamp(1, 256)).unwrap_or(64);
        Self {
            cache: Mutex::new(BoundedLruCache::new(cap)),
            in_flight: Mutex::new(HashMap::new()),
            sub_cache: Mutex::new(BoundedLruCache::new(cap)),
            sub_in_flight: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
            subtitle_cfg: Mutex::new(SubtitleConfigJson::default()),
            queue: resolve_media_queue(session_handle),
        }
    }

    /// Updates subtitle language preference configuration.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `config_json` is malformed UTF-8/JSON.
    pub fn configure_subtitles(&self, config_json: &[u8]) -> Result<(), VnCoreError> {
        let cfg: SubtitleConfigJson = serde_json::from_slice(config_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid subtitle config JSON"))?;
        *self.subtitle_cfg.lock() = cfg;
        Ok(())
    }

    /// Schedules an asynchronous lyrics fetch, returning a monotonic `job_id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `req_json` is invalid or `title` is empty.
    pub fn fetch_lyrics_async(self: &Arc<Self>, req_json: &[u8]) -> Result<u64, VnCoreError> {
        let req: LyricsFetchRequestJson = serde_json::from_slice(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid lyrics fetch request JSON"))?;
        if req.title.trim().is_empty() {
            return Err(VnCoreError::InvalidArg("lyrics title must not be empty"));
        }
        let job_id = next_job_id();
        let key = build_cache_key(&req);
        if let Some(hit) = self.cache.lock().get(&key).cloned() {
            let _ = self.queue.push(MediaEvent::LyricsCompleted {
                job_id,
                provider: hit.provider,
                lyrics: Some(hit.lyrics),
            });
            return Ok(job_id);
        }
        {
            let mut flight = self.in_flight.lock();
            if let Some(waiters) = flight.get_mut(&key) {
                waiters.push(job_id);
                return Ok(job_id);
            }
            flight.insert(key.clone(), vec![job_id]);
        }
        let rt = runtime()?;
        let this = Arc::clone(self);
        rt.spawn(async move {
            this.execute_lyrics_fetch(key, req).await;
        });
        Ok(job_id)
    }

    /// Schedules an asynchronous `YouTube` subtitle fetch with single-flight coalescing.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `video_id` is empty.
    pub fn fetch_subtitles_async(
        self: &Arc<Self>,
        video_id: &str,
        force: bool,
    ) -> Result<u64, VnCoreError> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(VnCoreError::InvalidArg("video_id must not be empty"));
        }
        let job_id = next_job_id();
        let vid = trimmed.to_owned();
        let cfg = self.subtitle_cfg.lock().clone();
        let cache_key = format!(
            "{}|{}|{}",
            vid, cfg.preferred_language, cfg.allow_auto_generated
        );
        if self.try_serve_or_coalesce_subtitles((&cache_key, &vid), job_id, force) {
            return Ok(job_id);
        }
        let rt = runtime()?;
        let this = Arc::clone(self);
        rt.spawn(async move {
            this.execute_subtitles_fetch(cache_key, vid, cfg).await;
        });
        Ok(job_id)
    }

    fn try_serve_or_coalesce_subtitles(
        &self,
        keys: (&str, &str),
        job_id: u64,
        force: bool,
    ) -> bool {
        let (cache_key, vid) = keys;
        let key_owned = cache_key.to_owned();
        if force {
            self.sub_cache.lock().remove(&key_owned);
            let mut flight = self.sub_in_flight.lock();
            if let Some(waiters) = flight.get_mut(&key_owned) {
                waiters.push(job_id);
                return true;
            }
            flight.insert(key_owned, vec![job_id]);
            return false;
        }
        if let Some(hit) = self.sub_cache.lock().get(&key_owned).cloned() {
            let _ = self.queue.push(MediaEvent::SubtitlesCompleted {
                job_id,
                video_id: vid.to_owned(),
                language: hit.language,
                is_auto_generated: hit.is_auto_generated,
                lyrics: Some(hit.lyrics),
            });
            return true;
        }
        let mut flight = self.sub_in_flight.lock();
        if let Some(waiters) = flight.get_mut(&key_owned) {
            waiters.push(job_id);
            return true;
        }
        flight.insert(key_owned, vec![job_id]);
        false
    }

    async fn execute_lyrics_fetch(
        self: Arc<Self>,
        key: LyricsCacheKey,
        req: LyricsFetchRequestJson,
    ) {
        let order: Vec<u8> = parse_provider_order(
            (!req.provider_order.is_empty()).then_some(req.provider_order.as_str()),
        )
        .into_iter()
        .filter(|&idx| !self.is_in_cooldown(idx))
        .collect();
        let resolved = run_hedged_lyrics_providers(&self, &order, req, &key.spotify_track_id).await;
        if let Some(ref hit) = resolved {
            self.cache.lock().insert(key.clone(), hit.clone());
        }
        self.notify_lyrics_waiters(&key, resolved.as_ref());
    }

    fn notify_lyrics_waiters(&self, key: &LyricsCacheKey, resolved: Option<&LyricsCacheEntry>) {
        let waiters = self.in_flight.lock().remove(key).unwrap_or_default();
        for job_id in waiters {
            let (provider, lyrics) = resolved.map_or_else(
                || (String::new(), None),
                |e| (e.provider.clone(), Some(e.lyrics.clone())),
            );
            let _ = self.queue.push(MediaEvent::LyricsCompleted {
                job_id,
                provider,
                lyrics,
            });
        }
    }

    async fn execute_subtitles_fetch(
        self: Arc<Self>,
        cache_key: String,
        vid: String,
        cfg: SubtitleConfigJson,
    ) {
        let result = fetch_youtube_subtitles(&vid, &cfg).await;
        if let Some((ref lang, is_auto, Some(ref parsed))) = result
            && !parsed.lines.is_empty()
        {
            self.sub_cache.lock().insert(
                cache_key.clone(),
                SubtitleCacheEntry {
                    language: lang.clone(),
                    is_auto_generated: is_auto,
                    lyrics: parsed.clone(),
                },
            );
        }
        let waiters = self
            .sub_in_flight
            .lock()
            .remove(&cache_key)
            .unwrap_or_default();
        let (language, is_auto_generated, lyrics) = result.unwrap_or_default();
        for job_id in waiters {
            let _ = self.queue.push(MediaEvent::SubtitlesCompleted {
                job_id,
                video_id: vid.clone(),
                language: language.clone(),
                is_auto_generated,
                lyrics: lyrics.clone(),
            });
        }
    }

    fn is_in_cooldown(&self, provider_idx: u8) -> bool {
        let now = Instant::now();
        self.cooldowns
            .lock()
            .get(&provider_idx)
            .is_some_and(|&until| now < until)
    }

    fn mark_cooldown(&self, provider_idx: u8) {
        self.cooldowns
            .lock()
            .insert(provider_idx, Instant::now() + PROVIDER_COOLDOWN);
    }
}

struct HedgedLyricsState<'a> {
    host: &'a LyricsSessionHost,
    word_timing: bool,
    fallback: Option<LyricsCacheEntry>,
    final_hit: Option<LyricsCacheEntry>,
}

impl HedgedLyricsState<'_> {
    fn accept(&mut self, provider_idx: u8, outcome: ProviderOutcome) -> bool {
        match outcome {
            ProviderOutcome::Hit(entry) if !entry.lyrics.lines.is_empty() => {
                let has_words = entry.lyrics.lines.iter().any(|l| l.word_count > 0);
                if !self.word_timing || has_words {
                    self.final_hit = Some(entry);
                    return true;
                }
                if self.fallback.is_none() {
                    self.fallback = Some(entry);
                }
            }
            ProviderOutcome::Cooldown => self.host.mark_cooldown(provider_idx),
            _ => {}
        }
        false
    }
}

fn spawn_lyrics_provider(
    set: &mut tokio::task::JoinSet<(u8, ProviderOutcome)>,
    provider_idx: u8,
    req: &Arc<LyricsFetchRequestJson>,
    spotify_id: &Arc<str>,
) {
    let req_c = Arc::clone(req);
    let sid_c = Arc::clone(spotify_id);
    set.spawn(async move {
        let out = try_fetch_from_provider(provider_idx, &req_c, &sid_c).await;
        (provider_idx, out)
    });
}

async fn run_hedged_lyrics_providers(
    host: &LyricsSessionHost,
    order: &[u8],
    req: LyricsFetchRequestJson,
    spotify_id: &str,
) -> Option<LyricsCacheEntry> {
    const HEDGE_STAGGER: Duration = Duration::from_millis(300);
    let mut state = HedgedLyricsState {
        host,
        word_timing: req.find_word_timing,
        fallback: None,
        final_hit: None,
    };
    let req_arc = Arc::new(req);
    let sid_arc: Arc<str> = Arc::from(spotify_id);
    let mut set = tokio::task::JoinSet::new();
    let mut next_idx = 0usize;
    if let Some(&first) = order.first() {
        spawn_lyrics_provider(&mut set, first, &req_arc, &sid_arc);
        next_idx = 1;
    }
    while !set.is_empty() {
        let sleep = tokio::time::sleep(HEDGE_STAGGER);
        tokio::select! {
            res = set.join_next() => {
                if let Some(Ok((p, out))) = res && state.accept(p, out) {
                    set.abort_all();
                    break;
                }
            }
            () = sleep, if next_idx < order.len() => {
                spawn_lyrics_provider(&mut set, order[next_idx], &req_arc, &sid_arc);
                next_idx += 1;
            }
        }
    }
    state.final_hit.or(state.fallback)
}

fn build_cache_key(req: &LyricsFetchRequestJson) -> LyricsCacheKey {
    let raw_order = (!req.provider_order.trim().is_empty()).then_some(req.provider_order.as_str());
    let normalized = normalize_provider_order(raw_order).join(",");
    let spotify_id = spotify_extract_track_id(req.spotify_track_id.trim())
        .unwrap_or("")
        .to_owned();
    LyricsCacheKey {
        track: req.title.trim().to_owned(),
        artist: req.artist.trim().to_owned(),
        duration_seconds: req.duration_seconds,
        providers: normalized,
        spotify_track_id: spotify_id,
        find_word_timing: req.find_word_timing,
    }
}

async fn try_fetch_from_provider(
    provider_idx: u8,
    req: &LyricsFetchRequestJson,
    spotify_id: &str,
) -> ProviderOutcome {
    let Ok(client) = http_client() else {
        return ProviderOutcome::Miss;
    };
    if provider_idx == LyricsProvider::AmllTtmlDb as u8 {
        return fetch_amll(client, spotify_id).await;
    }
    if provider_idx == LyricsProvider::NetEase as u8 {
        return fetch_netease(client, req).await;
    }
    if provider_idx == LyricsProvider::Kugou as u8 {
        return fetch_kugou(client, req).await;
    }
    if provider_idx == LyricsProvider::QqMusic as u8 {
        return fetch_qq_music(client, req).await;
    }
    fetch_candidate_providers(client, provider_idx, req).await
}

async fn fetch_candidate_providers(
    client: &Client,
    provider_idx: u8,
    req: &LyricsFetchRequestJson,
) -> ProviderOutcome {
    for (q_title, q_artist) in generate_search_candidates(&req.title, &req.artist) {
        let outcome = if provider_idx == LyricsProvider::Lrclib as u8 {
            fetch_lrclib(client, (&q_title, &q_artist), req).await
        } else if provider_idx == LyricsProvider::LrcMux as u8 {
            fetch_lrcmux(client, &q_title, &q_artist, req.duration_seconds).await
        } else {
            return ProviderOutcome::Miss;
        };
        if !matches!(outcome, ProviderOutcome::Miss) {
            return outcome;
        }
    }
    ProviderOutcome::Miss
}

fn should_cooldown_status(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

async fn fetch_amll(client: &Client, spotify_id: &str) -> ProviderOutcome {
    if spotify_id.is_empty() {
        return ProviderOutcome::Miss;
    }
    let url = format!(
        "https://raw.githubusercontent.com/amll-dev/amll-ttml-db/main/spotify-lyrics/{spotify_id}.ttml"
    );
    let Ok(resp) = client
        .get(url)
        .timeout(TIMEOUT_AMLL_KUGOU_LRCMUX)
        .send()
        .await
    else {
        return ProviderOutcome::Cooldown;
    };
    if should_cooldown_status(resp.status()) {
        return ProviderOutcome::Cooldown;
    }
    if !resp.status().is_success() {
        return ProviderOutcome::Miss;
    }
    let Some(bytes) = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await else {
        return ProviderOutcome::Miss;
    };
    let Ok(parsed) = parse_lyrics(&bytes, false, LyricFormatKind::Ttml) else {
        return ProviderOutcome::Miss;
    };
    wrap_hit("AMLL TTML DB", parsed)
}

async fn fetch_netease(client: &Client, req: &LyricsFetchRequestJson) -> ProviderOutcome {
    let q = clean_query(&req.title, &req.artist, " ");
    let Ok(search_url) = reqwest::Url::parse_with_params(
        "https://music.163.com/api/cloudsearch/pc",
        &[
            ("s", q.as_str()),
            ("type", "1"),
            ("offset", "0"),
            ("limit", "8"),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Some(search_bytes) = get_with_referer(
        client,
        search_url,
        "https://music.163.com/",
        TIMEOUT_NETEASE_QQ,
    )
    .await
    else {
        return ProviderOutcome::Cooldown;
    };
    let Ok(sel) = catalog_select(&search_bytes, CatalogKind::NetEaseId, &catalog_query(req)) else {
        return ProviderOutcome::Miss;
    };
    if sel.api_code == -460 {
        return ProviderOutcome::Cooldown;
    }
    if sel.id <= 0 {
        return ProviderOutcome::Miss;
    }
    fetch_netease_lyric_by_id(client, sel.id).await
}

async fn fetch_netease_lyric_by_id(client: &Client, id: i64) -> ProviderOutcome {
    let lyric_url = format!("https://music.163.com/api/song/lyric?id={id}&lv=-1&yv=-1&tv=-1");
    let Ok(parsed_url) = reqwest::Url::parse(&lyric_url) else {
        return ProviderOutcome::Miss;
    };
    let Some(lyric_bytes) = get_with_referer(
        client,
        parsed_url,
        "https://music.163.com/",
        TIMEOUT_NETEASE_QQ,
    )
    .await
    else {
        return ProviderOutcome::Cooldown;
    };
    let Ok(parsed) = parse_lyrics(&lyric_bytes, false, LyricFormatKind::NetEaseJson) else {
        return ProviderOutcome::Miss;
    };
    wrap_hit("NetEase", parsed)
}

async fn fetch_bytes_with_cooldown(
    client: &Client,
    url: reqwest::Url,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, ()> {
    let Ok(resp) = client.get(url).timeout(timeout).send().await else {
        return Err(());
    };
    if should_cooldown_status(resp.status()) {
        return Err(());
    }
    if !resp.status().is_success() {
        return Ok(None);
    }
    Ok(read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await)
}

async fn fetch_kugou(client: &Client, req: &LyricsFetchRequestJson) -> ProviderOutcome {
    let kw = clean_query(&req.title, &req.artist, " - ");
    let dur_ms = (req.duration_seconds.max(0) * 1000).to_string();
    let Ok(search_url) = reqwest::Url::parse_with_params(
        "https://lyrics.kugou.com/search",
        &[
            ("ver", "1"),
            ("man", "yes"),
            ("client", "pc"),
            ("keyword", kw.as_str()),
            ("duration", dur_ms.as_str()),
            ("hash", ""),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe_bytes) =
        fetch_bytes_with_cooldown(client, search_url, TIMEOUT_AMLL_KUGOU_LRCMUX).await
    else {
        return ProviderOutcome::Cooldown;
    };
    let Some(bytes) = maybe_bytes else {
        return ProviderOutcome::Miss;
    };
    let Ok(sel) = catalog_select(&bytes, CatalogKind::KugouKey, &catalog_query(req)) else {
        return ProviderOutcome::Miss;
    };
    fetch_kugou_download(client, &sel.text, &sel.key).await
}

async fn fetch_kugou_download(client: &Client, id: &str, accesskey: &str) -> ProviderOutcome {
    if id.is_empty() || accesskey.is_empty() {
        return ProviderOutcome::Miss;
    }
    let Ok(dl_url) = reqwest::Url::parse_with_params(
        "https://lyrics.kugou.com/download",
        &[
            ("ver", "1"),
            ("client", "pc"),
            ("id", id),
            ("accesskey", accesskey),
            ("fmt", "krc"),
            ("charset", "utf8"),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe_bytes) =
        fetch_bytes_with_cooldown(client, dl_url, TIMEOUT_AMLL_KUGOU_LRCMUX).await
    else {
        return ProviderOutcome::Cooldown;
    };
    maybe_bytes.map_or(ProviderOutcome::Miss, |bytes| parse_kugou_krc_bytes(&bytes))
}

fn parse_kugou_krc_bytes(dl_bytes: &[u8]) -> ProviderOutcome {
    let Ok(dl_str) = std::str::from_utf8(dl_bytes) else {
        return ProviderOutcome::Miss;
    };
    let Ok(parsed_dl) = parse_youtube_payload(YoutubeParseKind::CatalogKugouDownload, dl_str)
    else {
        return ProviderOutcome::Miss;
    };
    let Some(content_b64) = parsed_dl.rows.first().map(|r| r.fields[0].as_str()) else {
        return ProviderOutcome::Miss;
    };
    let Some(raw) = decode_base64(content_b64) else {
        return ProviderOutcome::Miss;
    };
    let Ok(plain) = decode_krc_to_utf8(&raw, MAX_TEXT_RESPONSE_BYTES) else {
        return ProviderOutcome::Miss;
    };
    let Ok(parsed) = parse_lyrics(plain.as_bytes(), false, LyricFormatKind::KugouKrc) else {
        return ProviderOutcome::Miss;
    };
    wrap_hit("Kugou", parsed)
}

async fn fetch_qq_music(client: &Client, req: &LyricsFetchRequestJson) -> ProviderOutcome {
    let q = clean_query(&req.title, &req.artist, " ");
    let Ok(search_url) = reqwest::Url::parse_with_params(
        "https://c.y.qq.com/soso/fcgi-bin/client_search_cp",
        &[
            ("w", q.as_str()),
            ("p", "1"),
            ("n", "8"),
            ("format", "json"),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Some(search_bytes) =
        get_with_referer(client, search_url, "https://y.qq.com/", TIMEOUT_NETEASE_QQ).await
    else {
        return ProviderOutcome::Cooldown;
    };
    let Ok(sel) = catalog_select(&search_bytes, CatalogKind::QqSongMid, &catalog_query(req)) else {
        return ProviderOutcome::Miss;
    };
    fetch_qq_lyric_by_mid(client, &sel.text).await
}

async fn fetch_qq_lyric_by_mid(client: &Client, song_mid: &str) -> ProviderOutcome {
    if song_mid.is_empty() {
        return ProviderOutcome::Miss;
    }
    let Ok(lyric_url) = reqwest::Url::parse_with_params(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg",
        &[
            ("songmid", song_mid),
            ("g_tk", "5381"),
            ("format", "json"),
            ("inCharset", "utf8"),
            ("outCharset", "utf-8"),
            ("nobase64", "1"),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Some(lyric_bytes) =
        get_with_referer(client, lyric_url, "https://y.qq.com/", TIMEOUT_NETEASE_QQ).await
    else {
        return ProviderOutcome::Cooldown;
    };
    parse_qq_response(&lyric_bytes)
}

fn parse_qq_response(lyric_bytes: &[u8]) -> ProviderOutcome {
    let Ok(json_str) = std::str::from_utf8(lyric_bytes) else {
        return ProviderOutcome::Miss;
    };
    let Ok(parsed_qq) = parse_youtube_payload(YoutubeParseKind::CatalogQqLyric, json_str) else {
        return ProviderOutcome::Miss;
    };
    let Some(raw) = parsed_qq.rows.first().map(|r| r.fields[0].as_str()) else {
        return ProviderOutcome::Miss;
    };
    let decoded = decode_html_entities(raw);
    let Ok(mut parsed) = parse_lyrics(decoded.as_bytes(), false, LyricFormatKind::Lrc) else {
        return ProviderOutcome::Miss;
    };
    filter_credit_lines(&mut parsed);
    wrap_hit("QQ Music", parsed)
}

fn filter_credit_lines(parsed: &mut ParsedLyrics) {
    let text_buf = &parsed.text;
    parsed.lines.retain(|line| {
        let start = line.utf8_offset as usize;
        let end = start.saturating_add(line.utf8_len as usize);
        let txt = text_buf.get(start..end).unwrap_or("");
        !is_credit_header_line(txt, line.start_ticks)
    });
}

async fn get_with_referer(
    client: &Client,
    url: reqwest::Url,
    referer: &str,
    timeout: Duration,
) -> Option<Vec<u8>> {
    let resp = client
        .get(url)
        .header("Referer", referer)
        .timeout(timeout)
        .send()
        .await
        .ok()?;
    if should_cooldown_status(resp.status()) {
        return None;
    }
    if !resp.status().is_success() {
        return Some(Vec::new());
    }
    read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await
}

async fn fetch_lrclib(
    client: &Client,
    title_artist: (&str, &str),
    req: &LyricsFetchRequestJson,
) -> ProviderOutcome {
    let (title, artist) = title_artist;
    if !artist.trim().is_empty() {
        let hit = fetch_lrclib_exact(client, title, artist, req).await;
        if !matches!(hit, ProviderOutcome::Miss) {
            return hit;
        }
    }
    fetch_lrclib_search(client, title, artist, req.duration_seconds).await
}

async fn fetch_lrclib_exact(
    client: &Client,
    title: &str,
    artist: &str,
    req: &LyricsFetchRequestJson,
) -> ProviderOutcome {
    let dur = req.duration_seconds.to_string();
    let Ok(url) = reqwest::Url::parse_with_params(
        "https://lrclib.net/api/get",
        &[
            ("track_name", title),
            ("artist_name", artist),
            ("album_name", req.album.as_str()),
            ("duration", dur.as_str()),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(resp) = client.get(url).timeout(TIMEOUT_LRCLIB_YT).send().await else {
        return ProviderOutcome::Cooldown;
    };
    if should_cooldown_status(resp.status()) {
        return ProviderOutcome::Cooldown;
    }
    if !resp.status().is_success() {
        return ProviderOutcome::Miss;
    }
    let Some(bytes) = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await else {
        return ProviderOutcome::Miss;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return ProviderOutcome::Miss;
    };
    extract_lrclib_synced(&body)
}

async fn fetch_lrclib_search(
    client: &Client,
    title: &str,
    artist: &str,
    duration_seconds: i64,
) -> ProviderOutcome {
    let Ok(url) = reqwest::Url::parse_with_params(
        "https://lrclib.net/api/search",
        &[("track_name", title), ("artist_name", artist)],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(resp) = client.get(url).timeout(TIMEOUT_LRCLIB_YT).send().await else {
        return ProviderOutcome::Cooldown;
    };
    if should_cooldown_status(resp.status()) {
        return ProviderOutcome::Cooldown;
    }
    if !resp.status().is_success() {
        return ProviderOutcome::Miss;
    }
    let Some(bytes) = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await else {
        return ProviderOutcome::Miss;
    };
    let Ok(arr) = serde_json::from_slice::<Vec<serde_json::Value>>(&bytes) else {
        return ProviderOutcome::Miss;
    };
    pick_best_lrclib_item(&arr, duration_seconds)
}

fn pick_best_lrclib_item(items: &[serde_json::Value], duration_seconds: i64) -> ProviderOutcome {
    let mut best: Option<(i64, &serde_json::Value)> = None;
    for item in items {
        if item
            .get("syncedLyrics")
            .and_then(serde_json::Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
        {
            continue;
        }
        let cand_dur = item
            .get("duration")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        let diff = if duration_seconds > 0 && cand_dur > 0.0 {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "Duration diff in seconds fits cleanly in f64/i64"
            )]
            {
                (cand_dur - (duration_seconds as f64)).abs() as i64
            }
        } else {
            0
        };
        if diff > 15 && duration_seconds > 0 && cand_dur > 0.0 {
            continue;
        }
        if best.is_none_or(|(b_diff, _)| diff < b_diff) {
            best = Some((diff, item));
        }
    }
    best.map_or(ProviderOutcome::Miss, |(_, item)| {
        extract_lrclib_synced(item)
    })
}

fn extract_lrclib_synced(body: &serde_json::Value) -> ProviderOutcome {
    let Some(synced) = body.get("syncedLyrics").and_then(serde_json::Value::as_str) else {
        return ProviderOutcome::Miss;
    };
    let Ok(parsed) = parse_lyrics(synced.as_bytes(), false, LyricFormatKind::Lrc) else {
        return ProviderOutcome::Miss;
    };
    wrap_hit("LRCLIB", parsed)
}

async fn fetch_lrcmux(
    client: &Client,
    title: &str,
    artist: &str,
    duration_seconds: i64,
) -> ProviderOutcome {
    let dur = duration_seconds.to_string();
    let Ok(url) = reqwest::Url::parse_with_params(
        "https://api.lrcmux.dev/get",
        &[
            ("title", title),
            ("artist", artist),
            ("duration", dur.as_str()),
            ("level", "word"),
            ("format", "json"),
            ("sources", "!lrclib"),
        ],
    ) else {
        return ProviderOutcome::Miss;
    };
    let Ok(maybe_bytes) = fetch_bytes_with_cooldown(client, url, TIMEOUT_AMLL_KUGOU_LRCMUX).await
    else {
        return ProviderOutcome::Cooldown;
    };
    let Some(bytes) = maybe_bytes else {
        return ProviderOutcome::Miss;
    };
    if let Some((provider, parsed)) = parse_lrc_mux_response(&bytes)
        && !parsed.lines.is_empty()
    {
        return ProviderOutcome::Hit(LyricsCacheEntry {
            provider,
            lyrics: parsed,
        });
    }
    ProviderOutcome::Miss
}

async fn fetch_youtube_subtitles(
    video_id: &str,
    cfg: &SubtitleConfigJson,
) -> Option<(String, bool, Option<ParsedLyrics>)> {
    let client = http_client().ok()?;
    let candidates = fetch_ordered_youtube_tracks(client, video_id, cfg).await;
    for track in candidates {
        if let Some(cues) = try_fetch_caption_track(client, &track).await {
            return Some((track.language_code, track.is_auto_generated, Some(cues)));
        }
    }
    None
}

async fn try_fetch_caption_track(
    client: &Client,
    track: &YoutubeSubtitleTrack,
) -> Option<ParsedLyrics> {
    if !is_allowed_caption_base_url(&track.base_url) {
        return None;
    }
    let clean_url = strip_fmt_srv3(&track.base_url);
    if !is_allowed_caption_base_url(&clean_url) {
        return None;
    }
    let resp = client
        .get(&clean_url)
        .timeout(TIMEOUT_LRCLIB_YT)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await?;
    let cues = parse_youtube_caption_bytes(&bytes)?;
    (!cues.lines.is_empty()).then_some(cues)
}

fn parse_youtube_caption_bytes(bytes: &[u8]) -> Option<ParsedLyrics> {
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if !is_json3_caption_bytes(trimmed) {
        return parse_lyrics(trimmed, false, LyricFormatKind::YouTubeXml).ok();
    }
    let text = std::str::from_utf8(trimmed).ok()?;
    let payload = parse_youtube_payload(YoutubeParseKind::Json3Cues, text).ok()?;
    let mut out = ParsedLyrics::default();
    for row in payload.rows {
        let off = u32::try_from(out.text.len()).ok()?;
        let len = u32::try_from(row.fields[0].len()).ok()?;
        out.text.push_str(&row.fields[0]);
        out.lines.push(ParsedLyricLine {
            start_ticks: row.ticks,
            utf8_offset: off,
            utf8_len: len,
            word_offset: 0,
            word_count: 0,
        });
    }
    Some(out)
}

async fn fetch_ordered_youtube_tracks(
    client: &Client,
    video_id: &str,
    cfg: &SubtitleConfigJson,
) -> Vec<YoutubeSubtitleTrack> {
    let payload = serde_json::json!({
        "videoId": video_id,
        "context": { "client": { "clientName": "ANDROID", "clientVersion": "20.10.38" } }
    });
    let Ok(resp) = client
        .post("https://www.youtube.com/youtubei/v1/player")
        .timeout(TIMEOUT_LRCLIB_YT)
        .json(&payload)
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Some(bytes) = read_limited_bytes(resp, MAX_TEXT_RESPONSE_BYTES).await else {
        return Vec::new();
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Vec::new();
    };
    filter_and_order_tracks(text, cfg)
}

fn filter_and_order_tracks(text: &str, cfg: &SubtitleConfigJson) -> Vec<YoutubeSubtitleTrack> {
    let Ok(parsed_yt) = parse_youtube_payload(YoutubeParseKind::InnerTubePlayer, text) else {
        return Vec::new();
    };
    let eligible: Vec<YoutubeSubtitleTrack> = parsed_yt
        .subtitle_tracks
        .into_iter()
        .filter(|t| cfg.allow_auto_generated || !t.is_auto_generated)
        .collect();
    order_subtitle_tracks(&eligible, &cfg.preferred_language)
        .into_iter()
        .cloned()
        .collect()
}

fn strip_fmt_srv3(url: &str) -> String {
    let mut out = url.to_owned();
    while let Some(pos) = out.to_ascii_lowercase().find("&fmt=srv3") {
        out.replace_range(pos..pos + 9, "");
    }
    out
}

fn is_json3_caption_bytes(bytes: &[u8]) -> bool {
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let first = trimmed.iter().copied().find(|b| !b.is_ascii_whitespace());
    matches!(first, Some(b'{' | b'['))
}

fn wrap_hit(provider: &str, parsed: ParsedLyrics) -> ProviderOutcome {
    if parsed.lines.is_empty() {
        ProviderOutcome::Miss
    } else {
        ProviderOutcome::Hit(LyricsCacheEntry {
            provider: provider.to_owned(),
            lyrics: parsed,
        })
    }
}

fn clean_query(title: &str, artist: &str, sep: &str) -> String {
    let t = strip_title_extras(title, false);
    let a = lyrics_normalize_for_matching(artist);
    if a.is_empty() {
        t
    } else {
        format!("{a}{sep}{t}")
    }
}

fn catalog_query(req: &LyricsFetchRequestJson) -> CatalogQuery<'_> {
    CatalogQuery {
        title: req.title.trim(),
        artist: req.artist.trim(),
        album: req.album.trim(),
        target_ms: req.duration_seconds.max(0) * 1000,
        context_bytes: &[],
        context_id: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_fmt_srv3_and_detects_json3_or_xml() {
        assert_eq!(
            strip_fmt_srv3("https://www.youtube.com/api/timedtext?v=1&FMT=SRV3&lang=en"),
            "https://www.youtube.com/api/timedtext?v=1&lang=en"
        );
        let json3 = br#"{"events":[{"tStartMs":1000,"dDurationMs":2000,"segs":[{"utf8":"Hi"}]}]}"#;
        assert!(is_json3_caption_bytes(json3));
        assert_eq!(
            parse_youtube_caption_bytes(json3)
                .as_ref()
                .map(|p| p.lines.len()),
            Some(1)
        );
        let bom_json3 =
            b"\xEF\xBB\xBF {\"events\":[{\"tStartMs\":1000,\"dDurationMs\":2000,\"segs\":[{\"utf8\":\"Bom\"}]}]}";
        assert!(is_json3_caption_bytes(bom_json3));
        let bom_parsed = parse_youtube_caption_bytes(bom_json3);
        assert_eq!(bom_parsed.as_ref().map(|p| p.text.as_str()), Some("Bom"));
        assert!(!is_json3_caption_bytes(
            b"<transcript><text start=\"1\">hi</text></transcript>"
        ));
    }

    #[test]
    fn coalesces_concurrent_forced_subtitle_fetches() {
        let host = LyricsSessionHost::new(0, 16);
        assert!(!host.try_serve_or_coalesce_subtitles(("v1|en|true", "v1"), 1, true));
        assert!(host.try_serve_or_coalesce_subtitles(("v1|en|true", "v1"), 2, true));
        let waiters = host.sub_in_flight.lock().remove("v1|en|true");
        assert_eq!(waiters, Some(vec![1, 2]));
    }
}
