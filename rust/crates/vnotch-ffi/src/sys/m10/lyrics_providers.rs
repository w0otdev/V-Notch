//! Multi-provider parallel async lyrics and `YouTube` subtitle coordinator (`LyricsService`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use reqwest::Client;
use serde::Deserialize;
use vnotch_core::VnCoreError;
use vnotch_core::foundation::catalog_match::spotify_extract_track_id;
use vnotch_core::lyrics::{
    BoundedLruCache, LyricFormatKind, LyricsProvider, LyricsRaceArbiter, LyricsSyncTier,
    ParsedLyricLine, ParsedLyrics, classify_sync_tier, normalize_provider_order, parse_lyrics,
    parse_provider_order,
};
use vnotch_core::media::platform::MediaPlatform;
use vnotch_core::media::progress::TICKS_PER_SECOND;
use vnotch_core::media::youtube::{
    YoutubeParseKind, YoutubeSubtitleTrack, is_allowed_caption_base_url, is_valid_video_id,
    order_subtitle_tracks_with_priority, parse_youtube_payload,
};

use super::http_shared::{
    MAX_TEXT_RESPONSE_BYTES, MediaEvent, http_client, next_job_id, read_limited_bytes,
    resolve_media_queue, runtime, try_acquire_media_fetch_slot,
};
use super::lyrics_upstreams::{
    ProviderHit, ProviderOutcome, SharedLookupContext, fetch_musixmatch_token,
    try_fetch_from_provider,
};
use crate::events::EventQueue;

const PROVIDER_COOLDOWN: Duration = Duration::from_secs(120);
const TIMEOUT_YT_SUBTITLES: Duration = Duration::from_millis(2500);
const MAX_LYRICS_REQUEST_BYTES: usize = 64 * 1024;
const MAX_SUBTITLE_CONFIG_BYTES: usize = 8 * 1024;
const MAX_SUBTITLE_VIDEO_ID_BYTES: usize = 256;
const WAVE_1_CONCURRENCY: usize = 10;
const WAVE_2_DELAY: Duration = Duration::from_millis(120);
const WORD_TIEBREAK_GRACE: Duration = Duration::from_millis(60);

const fn default_true() -> bool {
    true
}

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
    /// Player identity for cache and pending-request isolation.
    #[serde(default)]
    pub media_source: String,
    /// Duration in seconds.
    #[serde(default)]
    pub duration_seconds: i64,
    /// Optional provider preference list string.
    #[serde(default)]
    pub provider_order: String,
    /// Optional Spotify track ID or URI.
    #[serde(default)]
    pub spotify_track_id: String,
    /// Optional `YouTube` video ID when known from browser/media metadata.
    #[serde(default)]
    pub youtube_video_id: String,
    /// Prioritize syllable timing, then word timing, before falling back to line-synced sources.
    #[serde(default = "default_true")]
    pub find_word_timing: bool,
}

/// Configuration JSON accepted by `vn_lyrics_configure_subtitles`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleConfigJson {
    /// Preferred BCP-47 subtitle language code.
    pub preferred_language: String,
    /// Ordered CSV subtitle preference (`native,english,auto`).
    pub subtitle_priority: String,
    /// Allow auto-generated (ASR) caption tracks as fallback.
    pub allow_auto_generated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct LyricsCacheKey {
    track: String,
    album: String,
    media_source: String,
    artist: String,
    duration_seconds: i64,
    providers: String,
    spotify_track_id: String,
    youtube_video_id: String,
    find_word_timing: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct LyricsCacheEntry {
    pub(crate) provider: String,
    pub(crate) lyrics: ParsedLyrics,
}

#[derive(Debug, Clone)]
struct SubtitleCacheEntry {
    language: String,
    is_auto_generated: bool,
    lyrics: ParsedLyrics,
}

/// Native async lyrics + `YouTube` subtitle coordinator (`LyricsService`).
pub struct LyricsSessionHost {
    closed: tokio::sync::watch::Sender<bool>,
    cache: Mutex<BoundedLruCache<LyricsCacheKey, LyricsCacheEntry>>,
    in_flight: Mutex<HashMap<LyricsCacheKey, Vec<u64>>>,
    sub_cache: Mutex<BoundedLruCache<String, SubtitleCacheEntry>>,
    sub_in_flight: Mutex<HashMap<String, Vec<u64>>>,
    cooldowns: Mutex<HashMap<u8, Instant>>,
    subtitle_cfg: Mutex<SubtitleConfigJson>,
    mxm_token: tokio::sync::Mutex<(String, Option<Instant>)>,
    queue: Arc<EventQueue<MediaEvent>>,
}

impl LyricsSessionHost {
    /// Creates a new [`LyricsSessionHost`] bound to `session_handle` and `cache_capacity`.
    #[must_use]
    pub fn new(session_handle: i64, cache_capacity: u32) -> Self {
        let cap = usize::try_from(cache_capacity.clamp(1, 256)).unwrap_or(64);
        Self {
            closed: tokio::sync::watch::channel(false).0,
            cache: Mutex::new(BoundedLruCache::new(cap)),
            in_flight: Mutex::new(HashMap::new()),
            sub_cache: Mutex::new(BoundedLruCache::new(cap)),
            sub_in_flight: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
            subtitle_cfg: Mutex::new(SubtitleConfigJson::default()),
            mxm_token: tokio::sync::Mutex::new((String::new(), None)),
            queue: resolve_media_queue(session_handle),
        }
    }

    /// Permanently revokes outstanding searches on a retired media session.
    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    fn cancellation(&self) -> Result<tokio::sync::watch::Receiver<bool>, VnCoreError> {
        let rx = self.closed.subscribe();
        if *rx.borrow() {
            return Err(VnCoreError::Cancelled);
        }
        Ok(rx)
    }

    /// Updates subtitle language preference configuration.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `config_json` is malformed UTF-8/JSON.
    pub fn configure_subtitles(&self, config_json: &[u8]) -> Result<(), VnCoreError> {
        if config_json.len() > MAX_SUBTITLE_CONFIG_BYTES {
            return Err(VnCoreError::LimitExceeded("subtitle config exceeds 8 KiB"));
        }
        let cfg: SubtitleConfigJson = serde_json::from_slice(config_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid subtitle config JSON"))?;
        *self.subtitle_cfg.lock() = cfg;
        Ok(())
    }

    fn publish_completion(&self, event: MediaEvent) {
        let Err(error) = self.queue.try_push(event) else {
            return;
        };
        let queue = Arc::clone(&self.queue);
        if let Ok(rt) = runtime() {
            rt.spawn(async move {
                // A closed session may never drain again. Bound the lifetime of the retained payload.
                let delivery = queue.push_when_available(error.into_inner());
                let _ = tokio::time::timeout(Duration::from_secs(30), delivery).await;
            });
        }
    }

    /// Schedules an asynchronous lyrics fetch, returning a monotonic `job_id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `req_json` is invalid or `title` is empty.
    pub fn fetch_lyrics_async(self: &Arc<Self>, req_json: &[u8]) -> Result<u64, VnCoreError> {
        let mut closed = self.cancellation()?;
        let req = Self::parse_request(req_json)?;
        let rt = runtime()?;
        let job_id = next_job_id();
        let key = build_cache_key(&req);
        if let Some(hit) = self.cache.lock().get(&key).cloned() {
            self.publish_completion(MediaEvent::LyricsCompleted {
                job_id,
                provider: hit.provider,
                lyrics: Some(hit.lyrics),
            });
            return Ok(job_id);
        }
        if self.try_coalesce_lyrics(&key, job_id) {
            return Ok(job_id);
        }
        let Some(fetch_slot) = try_acquire_media_fetch_slot() else {
            self.notify_lyrics_waiters(&key, None);
            return Ok(job_id);
        };
        let this = Arc::clone(self);
        rt.spawn(async move {
            let _fetch_slot = fetch_slot;
            tokio::select! {
                biased;
                _ = closed.changed() => this.notify_lyrics_waiters(&key, None),
                () = tokio::time::sleep(Duration::from_secs(30)) => this.notify_lyrics_waiters(&key, None),
                () = Arc::clone(&this).execute_lyrics_fetch(key.clone(), req) => {}
            }
        });
        Ok(job_id)
    }

    fn parse_request(req_json: &[u8]) -> Result<LyricsFetchRequestJson, VnCoreError> {
        if req_json.len() > MAX_LYRICS_REQUEST_BYTES {
            return Err(VnCoreError::LimitExceeded("lyrics request exceeds 64 KiB"));
        }
        let req: LyricsFetchRequestJson = serde_json::from_slice(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid lyrics fetch request JSON"))?;
        if req.title.trim().is_empty() {
            return Err(VnCoreError::InvalidArg("lyrics title must not be empty"));
        }
        Ok(req)
    }

    fn try_coalesce_lyrics(&self, key: &LyricsCacheKey, job_id: u64) -> bool {
        let mut flight = self.in_flight.lock();
        if let Some(waiters) = flight.get_mut(key) {
            waiters.push(job_id);
            return true;
        }
        flight.insert(key.clone(), vec![job_id]);
        false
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
        let mut closed = self.cancellation()?;
        let trimmed = video_id.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_SUBTITLE_VIDEO_ID_BYTES {
            return Err(VnCoreError::InvalidArg("video_id must not be empty"));
        }
        let rt = runtime()?;
        let job_id = next_job_id();
        let vid = trimmed.to_owned();
        let cfg = self.subtitle_cfg.lock().clone();
        let cache_key = format!(
            "{}|{}|{}|{}",
            vid, cfg.preferred_language, cfg.subtitle_priority, cfg.allow_auto_generated
        );
        if self.try_serve_or_coalesce_subtitles((&cache_key, &vid), job_id, force) {
            return Ok(job_id);
        }
        let Some(fetch_slot) = try_acquire_media_fetch_slot() else {
            self.notify_subtitle_waiters(&cache_key, &vid, None);
            return Ok(job_id);
        };
        let this = Arc::clone(self);
        rt.spawn(async move {
            let _fetch_slot = fetch_slot;
            tokio::select! {
                biased;
                _ = closed.changed() => this.notify_subtitle_waiters(&cache_key, &vid, None),
                () = tokio::time::sleep(Duration::from_secs(30)) => this.notify_subtitle_waiters(&cache_key, &vid, None),
                () = Arc::clone(&this).execute_subtitles_fetch(cache_key.clone(), vid.clone(), cfg) => {}
            }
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
            return self.enqueue_sub_waiter(key_owned, job_id);
        }
        if let Some(hit) = self.sub_cache.lock().get(&key_owned).cloned() {
            self.publish_completion(MediaEvent::SubtitlesCompleted {
                job_id,
                video_id: vid.to_owned(),
                language: hit.language,
                is_auto_generated: hit.is_auto_generated,
                lyrics: Some(hit.lyrics),
            });
            return true;
        }
        self.enqueue_sub_waiter(key_owned, job_id)
    }

    fn enqueue_sub_waiter(&self, key_owned: String, job_id: u64) -> bool {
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
        let mut order: Vec<u8> = parse_provider_order(
            (!req.provider_order.is_empty()).then_some(req.provider_order.as_str()),
        )
        .into_iter()
        .filter(|&idx| !self.is_in_cooldown(idx))
        .collect();
        let sub_cfg = self.subtitle_cfg.lock().clone();
        let ctx = Arc::new(SharedLookupContext::new(
            Arc::clone(&self),
            req,
            key.spotify_track_id.clone(),
            sub_cfg,
        ));
        let resolved = if needs_video_verification(&key).await {
            fetch_verified_video_lyrics(&key, &mut order, &ctx).await
        } else {
            run_parallel_lyrics_race(&key, &order, &ctx, true)
                .await
                .map(|(_, entry)| entry)
        };
        if let Some(ref hit) = resolved {
            self.cache.lock().insert(key.clone(), hit.clone());
        }
        self.notify_lyrics_waiters(&key, resolved.as_ref());
    }

    pub(crate) fn notify_lyrics_preview(&self, key: &LyricsCacheKey, entry: &LyricsCacheEntry) {
        let waiters = self.in_flight.lock().get(key).cloned().unwrap_or_default();
        for job_id in waiters {
            let _ = self.queue.push(MediaEvent::LyricsPreview {
                job_id,
                provider: entry.provider.clone(),
                lyrics: entry.lyrics.clone(),
            });
        }
    }

    fn notify_lyrics_waiters(&self, key: &LyricsCacheKey, resolved: Option<&LyricsCacheEntry>) {
        let waiters = self.in_flight.lock().remove(key).unwrap_or_default();
        for job_id in waiters {
            let (provider, lyrics) = resolved.map_or_else(
                || (String::new(), None),
                |e| (e.provider.clone(), Some(e.lyrics.clone())),
            );
            self.publish_completion(MediaEvent::LyricsCompleted {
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
        self.notify_subtitle_waiters(&cache_key, &vid, result);
    }

    fn notify_subtitle_waiters(
        &self,
        cache_key: &str,
        vid: &str,
        result: Option<(String, bool, Option<ParsedLyrics>)>,
    ) {
        let waiters = self
            .sub_in_flight
            .lock()
            .remove(cache_key)
            .unwrap_or_default();
        let (language, is_auto_generated, lyrics) = result.unwrap_or_default();
        for job_id in waiters {
            self.publish_completion(MediaEvent::SubtitlesCompleted {
                job_id,
                video_id: vid.to_owned(),
                language: language.clone(),
                is_auto_generated,
                lyrics: lyrics.clone(),
            });
        }
    }

    pub(crate) async fn get_or_fetch_mxm_token(&self, client: &Client) -> Option<String> {
        let mut guard = self.mxm_token.lock().await;
        if !guard.0.is_empty()
            && guard
                .1
                .is_some_and(|exp| exp > Instant::now() + Duration::from_secs(60))
        {
            return Some(guard.0.clone());
        }
        let tok = fetch_musixmatch_token(client).await?;
        guard.0.clone_from(&tok);
        guard.1 = Some(Instant::now() + Duration::from_secs(540));
        Some(tok)
    }

    fn is_in_cooldown(&self, provider_idx: u8) -> bool {
        let now = Instant::now();
        self.cooldowns
            .lock()
            .get(&provider_idx)
            .is_some_and(|&until| now < until)
    }

    pub(crate) fn mark_cooldown(&self, provider_idx: u8) {
        self.cooldowns
            .lock()
            .insert(provider_idx, Instant::now() + PROVIDER_COOLDOWN);
    }
}

struct ParallelRaceCoordinator<'a> {
    host: &'a LyricsSessionHost,
    key: &'a LyricsCacheKey,
    arb: LyricsRaceArbiter<LyricsCacheEntry>,
    word_timing: bool,
    preview_tier: Option<LyricsSyncTier>,
    allow_preview: bool,
    word_deadline: Option<tokio::time::Instant>,
}

impl<'a> ParallelRaceCoordinator<'a> {
    fn new(
        host: &'a LyricsSessionHost,
        key: &'a LyricsCacheKey,
        order: &[u8],
        word_timing: bool,
    ) -> Self {
        Self {
            host,
            key,
            arb: LyricsRaceArbiter::new(order),
            word_timing,
            preview_tier: None,
            allow_preview: true,
            word_deadline: None,
        }
    }

    fn handle_task_done(
        &mut self,
        rank_pos: usize,
        provider_idx: u8,
        out: ProviderOutcome,
    ) -> bool {
        let hit = match out {
            ProviderOutcome::Hit(ProviderHit { mut tier, entry }) => {
                tier = classify_sync_tier(&entry.lyrics, tier == LyricsSyncTier::Plain)
                    .map_or(tier, |detected| tier.max(detected));
                if !self.word_timing && tier >= LyricsSyncTier::Line {
                    tier = LyricsSyncTier::Syllable;
                }
                Some((tier, entry))
            }
            ProviderOutcome::Cooldown => {
                self.host.mark_cooldown(provider_idx);
                None
            }
            ProviderOutcome::Miss => None,
        };
        let upgraded = self.arb.record_outcome(rank_pos, hit);
        self.maybe_emit_preview(upgraded);
        if self.arb.should_arm_word_grace() && self.word_deadline.is_none() {
            self.word_deadline = Some(tokio::time::Instant::now() + WORD_TIEBREAK_GRACE);
        }
        let grace_done = self
            .word_deadline
            .is_some_and(|dl| tokio::time::Instant::now() >= dl);
        self.arb.can_finalize_now(grace_done)
    }

    fn maybe_emit_preview(&mut self, upgraded: bool) {
        if !self.allow_preview || !self.word_timing || !upgraded {
            return;
        }
        if let Some((tier, entry)) = self.arb.best_ref()
            && tier >= LyricsSyncTier::Line
            && self.preview_tier.is_none_or(|prev| tier > prev)
            && !self.arb.can_finalize_now(false)
        {
            self.preview_tier = Some(tier);
            self.host.notify_lyrics_preview(self.key, entry);
        }
    }
}

fn unique_cues(lyrics: &ParsedLyrics) -> HashMap<String, Option<i64>> {
    let mut cues = HashMap::new();
    for line in &lyrics.lines {
        let text: String = lyrics
            .line_text(line)
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        // Repeated chorus lines cannot identify a specific point in the video.
        if text.chars().count() >= 6 {
            cues.entry(text)
                .and_modify(|time| *time = None)
                .or_insert(Some(line.start_ticks));
        }
    }
    cues
}

fn is_music_audio(player: &serde_json::Value, video_id: &str) -> bool {
    let details = &player["videoDetails"];
    details["videoId"].as_str() == Some(video_id)
        && matches!(
            details["musicVideoType"].as_str(),
            Some("MUSIC_VIDEO_TYPE_ATV" | "MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK")
        )
}

fn video_cues_match(song: &ParsedLyrics, captions: &ParsedLyrics) -> bool {
    let video = unique_cues(captions);
    let lyrics = unique_cues(song);
    let mut matched = 0;
    for (text, time) in &lyrics {
        if let (Some(start), Some(Some(cue))) = (time, video.get(text)) {
            matched += 1;
            if start.abs_diff(*cue) > TICKS_PER_SECOND.unsigned_abs() {
                return false;
            }
        }
    }
    matched >= 3 && matched * 3 >= lyrics.len().max(video.len()) * 2
}

async fn needs_video_verification(key: &LyricsCacheKey) -> bool {
    if MediaPlatform::parse(&key.media_source) != MediaPlatform::YouTubeMusic
        || !is_valid_video_id(&key.youtube_video_id)
    {
        return false;
    }
    let player = super::lyrics_upstreams::music_player_details(&key.youtube_video_id).await;
    !player
        .as_ref()
        .is_some_and(|data| is_music_audio(data, &key.youtube_video_id))
}

async fn fetch_verified_video_lyrics(
    key: &LyricsCacheKey,
    order: &mut Vec<u8>,
    ctx: &Arc<SharedLookupContext>,
) -> Option<LyricsCacheEntry> {
    // Captions must be independent of the lyrics being checked.
    let captions = LyricsProvider::YouTubeCaptions as u8;
    order.retain(|&id| id != captions);
    let (song, video) = tokio::join!(
        run_parallel_lyrics_race(key, order, ctx, false),
        tokio::time::timeout(TIMEOUT_YT_SUBTITLES, try_fetch_from_provider(captions, ctx))
    );
    match (song, video) {
        (Some((tier, entry)), Ok(ProviderOutcome::Hit(hit)))
            if tier >= LyricsSyncTier::Line
                && video_cues_match(&entry.lyrics, &hit.entry.lyrics) =>
        {
            Some(entry)
        }
        _ => None,
    }
}

async fn run_parallel_lyrics_race(
    key: &LyricsCacheKey,
    order: &[u8],
    ctx: &Arc<SharedLookupContext>,
    allow_preview: bool,
) -> Option<(LyricsSyncTier, LyricsCacheEntry)> {
    if order.is_empty() {
        return None;
    }
    let mut coord = ParallelRaceCoordinator::new(&ctx.host, key, order, ctx.req.find_word_timing);
    coord.allow_preview = allow_preview;
    let mut set = tokio::task::JoinSet::new();
    let wave1_end = order.len().min(WAVE_1_CONCURRENCY);
    spawn_provider_range(&mut set, order, 0..wave1_end, ctx);
    let mut wave2_spawned = wave1_end >= order.len();
    let wave2_at = tokio::time::Instant::now() + WAVE_2_DELAY;

    while !set.is_empty() || !wave2_spawned {
        if step_parallel_race(
            &mut set,
            &mut coord,
            (order, wave1_end, ctx, wave2_at),
            &mut wave2_spawned,
        )
        .await
        {
            set.abort_all();
            break;
        }
    }
    coord.arb.into_best()
}

async fn step_parallel_race(
    set: &mut tokio::task::JoinSet<(usize, u8, ProviderOutcome)>,
    coord: &mut ParallelRaceCoordinator<'_>,
    wave_cfg: (
        &[u8],
        usize,
        &Arc<SharedLookupContext>,
        tokio::time::Instant,
    ),
    wave2_spawned: &mut bool,
) -> bool {
    let (order, wave1_end, ctx, wave2_at) = wave_cfg;
    let grace_at = coord.word_deadline;
    tokio::select! {
        res = set.join_next(), if !set.is_empty() => {
            if let Some(Ok((pos, p_idx, out))) = res {
                return coord.handle_task_done(pos, p_idx, out);
            }
            false
        }
        () = sleep_until_some(grace_at), if grace_at.is_some() => {
            coord.arb.can_finalize_now(true)
        }
        () = tokio::time::sleep_until(wave2_at), if !*wave2_spawned => {
            *wave2_spawned = true;
            if !coord.arb.has_syllable_hit() {
                spawn_provider_range(set, order, wave1_end..order.len(), ctx);
            }
            false
        }
    }
}

async fn sleep_until_some(deadline: Option<tokio::time::Instant>) {
    if let Some(dl) = deadline {
        tokio::time::sleep_until(dl).await;
    }
}

fn spawn_provider_range(
    set: &mut tokio::task::JoinSet<(usize, u8, ProviderOutcome)>,
    order: &[u8],
    range: std::ops::Range<usize>,
    ctx: &Arc<SharedLookupContext>,
) {
    for rank_pos in range {
        let provider_idx = order[rank_pos];
        let ctx_c = Arc::clone(ctx);
        set.spawn(async move {
            let out = try_fetch_from_provider(provider_idx, &ctx_c).await;
            (rank_pos, provider_idx, out)
        });
    }
}

fn build_cache_key(req: &LyricsFetchRequestJson) -> LyricsCacheKey {
    let raw_order = (!req.provider_order.trim().is_empty()).then_some(req.provider_order.as_str());
    let normalized = normalize_provider_order(raw_order).join(",");
    let spotify_id = spotify_extract_track_id(req.spotify_track_id.trim())
        .unwrap_or("")
        .to_owned();
    LyricsCacheKey {
        track: req.title.trim().to_owned(),
        album: req.album.trim().to_owned(),
        media_source: req.media_source.trim().to_owned(),
        artist: req.artist.trim().to_owned(),
        duration_seconds: req.duration_seconds,
        providers: normalized,
        spotify_track_id: spotify_id,
        youtube_video_id: req.youtube_video_id.trim().to_owned(),
        find_word_timing: req.find_word_timing,
    }
}

pub(crate) async fn fetch_youtube_subtitles(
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
        .timeout(TIMEOUT_YT_SUBTITLES)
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
        .timeout(TIMEOUT_YT_SUBTITLES)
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
    order_subtitle_tracks_with_priority(&eligible, &cfg.preferred_language, &cfg.subtitle_priority)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_lyrics_session_rejects_both_providers_before_network_access() {
        let host = Arc::new(LyricsSessionHost::new(0, 1));
        let mut signal = host.closed.subscribe();
        host.close();
        assert!(signal.has_changed().unwrap());
        assert!(*signal.borrow_and_update());
        assert!(matches!(
            host.fetch_lyrics_async(br#"{"title":"test"}"#),
            Err(VnCoreError::Cancelled)
        ));
        assert!(matches!(
            host.fetch_subtitles_async("test", false),
            Err(VnCoreError::Cancelled)
        ));
    }

    #[test]
    fn youtube_music_audio_bypasses_video_timing_checks() {
        for kind in [
            "MUSIC_VIDEO_TYPE_ATV",
            "MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK",
        ] {
            let data =
                serde_json::json!({"videoDetails":{"videoId":"abcdefghijk","musicVideoType":kind}});
            assert!(is_music_audio(&data, "abcdefghijk"));
            assert!(!is_music_audio(&data, "lmnopqrstuv"));
        }
        let mv = serde_json::json!({"videoDetails":{"videoId":"abcdefghijk","musicVideoType":"MUSIC_VIDEO_TYPE_OMV"}});
        assert!(!is_music_audio(&mv, "abcdefghijk"));
        assert!(!is_music_audio(&serde_json::Value::Null, "abcdefghijk"));
    }

    #[test]
    fn music_video_requires_matching_cues_before_showing_lyrics() {
        let song = parse_lyrics(
            b"[00:05.00]First phrase\n[00:10.00]Second phrase\n[00:16.00]Third phrase",
            false,
            LyricFormatKind::Lrc,
        )
        .unwrap();
        let mut video = song.clone();
        video.lines[0].start_ticks += TICKS_PER_SECOND / 4;
        assert!(video_cues_match(&song, &video));
        video.lines[2].start_ticks += 8 * TICKS_PER_SECOND;
        assert!(!video_cues_match(&song, &video));
        assert!(!video_cues_match(&song, &ParsedLyrics::default()));
    }

    fn test_race_request() -> LyricsFetchRequestJson {
        LyricsFetchRequestJson {
            title: "Song".to_owned(),
            artist: String::new(),
            album: String::new(),
            media_source: String::new(),
            duration_seconds: 3,
            provider_order: String::new(),
            spotify_track_id: String::new(),
            youtube_video_id: String::new(),
            find_word_timing: true,
        }
    }

    #[test]
    fn separate_albums_do_not_share_in_flight_lyrics() {
        let mut req = test_race_request();
        let original = build_cache_key(&req);
        req.album = "Live".into();
        assert_ne!(original, build_cache_key(&req));
        req.album.clear();
        req.media_source = "TIDAL".into();
        assert_ne!(original, build_cache_key(&req));
    }

    #[test]
    fn karaoke_race_upgrades_words_to_syllables_but_respects_line_only_mode() {
        let req = test_race_request();
        let host = LyricsSessionHost::new(0, 4);
        let key = build_cache_key(&req);
        let [line, word, syllable] = race_lyric_fixture();
        for word_timing in [true, false] {
            let mut coordinator = ParallelRaceCoordinator::new(&host, &key, &[0, 16], word_timing);
            let completed = coordinator.handle_task_done(
                0,
                0,
                word_hit(
                    "word",
                    if word_timing {
                        word.clone()
                    } else {
                        line.clone()
                    },
                ),
            );
            assert_eq!(completed, !word_timing);
            if word_timing {
                assert_syllable_upgrade(&mut coordinator, &syllable);
            }
        }
    }

    fn race_lyric_fixture() -> [ParsedLyrics; 3] {
        let line = parse_lyrics(b"[00:01.00]sun shine", false, LyricFormatKind::Lrc).unwrap();
        let word = parse_lyrics(
            b"[00:01.00]<00:01.00>sun <00:01.50>shine",
            false,
            LyricFormatKind::Lrc,
        )
        .unwrap();
        let syllable = parse_lyrics(
            b"[00:01.00]<00:01.00>sun<00:01.50>shine",
            false,
            LyricFormatKind::Lrc,
        )
        .unwrap();
        [line, word, syllable]
    }

    fn word_hit(provider: &str, lyrics: ParsedLyrics) -> ProviderOutcome {
        ProviderOutcome::Hit(ProviderHit {
            tier: LyricsSyncTier::Word,
            entry: LyricsCacheEntry {
                provider: provider.to_owned(),
                lyrics,
            },
        })
    }

    fn assert_syllable_upgrade(
        coordinator: &mut ParallelRaceCoordinator<'_>,
        syllable: &ParsedLyrics,
    ) {
        assert!(coordinator.word_deadline.is_none());
        assert!(coordinator.handle_task_done(1, 16, word_hit("syllable", syllable.clone())));
        assert_eq!(
            coordinator
                .arb
                .best_ref()
                .map(|(tier, entry)| (tier, entry.provider.as_str())),
            Some((LyricsSyncTier::Syllable, "syllable"))
        );
    }

    fn tier_hit(tier: LyricsSyncTier, provider: &str, lyrics: ParsedLyrics) -> ProviderOutcome {
        ProviderOutcome::Hit(ProviderHit {
            tier,
            entry: LyricsCacheEntry {
                provider: provider.to_owned(),
                lyrics,
            },
        })
    }

    #[test]
    fn karaoke_race_upgrades_preview_from_line_to_word_and_syllable() {
        let host = LyricsSessionHost::new(0, 8);
        let key = build_cache_key(&test_race_request());
        host.in_flight.lock().insert(key.clone(), vec![42]);
        let [line, word, syllable] = race_lyric_fixture();
        let mut coord = ParallelRaceCoordinator::new(&host, &key, &[0, 6, 13, 16], true);
        assert!(!coord.handle_task_done(2, 13, tier_hit(LyricsSyncTier::Line, "lrclib", line)));
        assert_eq!(
            (coord.preview_tier, coord.word_deadline.is_some()),
            (Some(LyricsSyncTier::Line), false)
        );
        assert!(!coord.handle_task_done(1, 6, word_hit("lyricsplus", word)));
        assert_eq!(
            (coord.preview_tier, coord.word_deadline.is_some()),
            (Some(LyricsSyncTier::Word), false)
        );
        assert!(!coord.handle_task_done(3, 16, word_hit("qobuzify", syllable)));
        assert_eq!(coord.preview_tier, Some(LyricsSyncTier::Syllable));

        let mut events = Vec::new();
        assert_eq!(host.queue.drain_into(&mut events, 8), 3);
        let providers: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                MediaEvent::LyricsPreview { provider, .. } => Some(provider.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(providers, ["lrclib", "lyricsplus", "qobuzify"]);
    }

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

    #[cfg(not(miri))]
    #[test]
    fn completion_survives_a_full_queue_until_the_reader_drains() -> Result<(), VnCoreError> {
        let mut host = LyricsSessionHost::new(0, 16);
        host.queue = Arc::new(EventQueue::new(1, 0, 0));
        let completion = |job_id| MediaEvent::LyricsCompleted {
            job_id,
            provider: String::new(),
            lyrics: None,
        };
        host.queue.push(completion(1))?;
        host.publish_completion(completion(2));
        let mut out = Vec::new();
        assert_eq!(host.queue.drain_into(&mut out, 1), 1);
        let deadline = Instant::now() + Duration::from_secs(2);
        while host.queue.drain_into(&mut out, 1) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(
            out.last(),
            Some(MediaEvent::LyricsCompleted { job_id: 2, .. })
        ));
        Ok(())
    }

    #[test]
    fn coalesces_concurrent_forced_subtitle_fetches() {
        let host = LyricsSessionHost::new(0, 16);
        assert!(!host.try_serve_or_coalesce_subtitles(("v1|en|true", "v1"), 1, true));
        assert!(host.try_serve_or_coalesce_subtitles(("v1|en|true", "v1"), 2, true));
        let waiters = host.sub_in_flight.lock().remove("v1|en|true");
        assert_eq!(waiters, Some(vec![1, 2]));
    }

    #[test]
    fn filter_and_order_tracks_honors_subtitle_priority_and_language() {
        let player = r#"{"captions":{"playerCaptionsTracklistRenderer":{"captionTracks":[{"baseUrl":"https://www.youtube.com/api/timedtext?v=abc&lang=en","languageCode":"en","vssId":".en","name":{"runs":[{"text":"English"}]}},{"baseUrl":"https://www.youtube.com/api/timedtext?v=abc&lang=vi","languageCode":"vi","vssId":".vi","name":{"runs":[{"text":"Vietnamese"}]}},{"baseUrl":"https://www.youtube.com/api/timedtext?v=abc&lang=vi&kind=asr","languageCode":"vi","vssId":"a.vi","kind":"asr","name":{"runs":[{"text":"Vietnamese (auto)"}]}}]}}}"#;
        let native_cfg = SubtitleConfigJson {
            preferred_language: "vi".into(),
            subtitle_priority: "native,english,auto".into(),
            allow_auto_generated: true,
        };
        let ordered = filter_and_order_tracks(player, &native_cfg);
        assert_eq!(ordered[0].language_code, "vi");
        assert!(!ordered[0].is_auto_generated);
        assert_eq!(ordered[1].language_code, "en");

        let english_cfg = SubtitleConfigJson {
            preferred_language: "vi".into(),
            subtitle_priority: "english,native,auto".into(),
            allow_auto_generated: true,
        };
        let ordered = filter_and_order_tracks(player, &english_cfg);
        assert_eq!(ordered[0].language_code, "en");
        assert_eq!(ordered[1].language_code, "vi");

        let auto_cfg = SubtitleConfigJson {
            preferred_language: "vi".into(),
            subtitle_priority: "auto,native,english".into(),
            allow_auto_generated: true,
        };
        let ordered = filter_and_order_tracks(player, &auto_cfg);
        assert!(ordered[0].is_auto_generated);
    }
}
