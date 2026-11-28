//! Shared Tokio + `reqwest` pipelines for `MediaEngine`, `LyricsSession`, and `SpotifyCanvas`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::lyrics::{
    BoundedLruCache, LyricFormatKind, LyricsProvider, ParsedLyrics, generate_search_candidates,
    parse_lrc_mux_response, parse_lyrics, parse_provider_order,
};
use vnotch_core::media::platform::{MediaPlatform, is_junk_title};
use vnotch_core::media::progress::{ProgressEngine, ProgressSnapshot, UiProgressFrame};
use vnotch_core::media::session::{SessionScoreInputs, score_session};
use vnotch_core::media::spotify::{
    MediaProtocolConfiguration, SpotifyCanvasConsent, build_canvas_request, is_valid_canvas_url,
    normalize_track_uri, parse_canvas_response, select_best_search_track,
};
use vnotch_core::media::youtube::{
    YoutubeParseKind, YoutubeSubtitleTrack, parse_youtube_payload, select_best_subtitle_track,
};

use super::smtc::{SmtcDirtyFlags, SmtcRawSession, TransportAction};
use super::uia_winevent::{BrowserTabAction, StaUiaWorker};
use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::handles::HandleRegistry;

const MEDIA_EVENT_QUEUE_CAP: usize = 256;
const PROVIDER_COOLDOWN: Duration = Duration::from_secs(120);

static MEDIA_RUNTIME: OnceLock<Runtime> = OnceLock::new();
static MEDIA_HTTP_CLIENT: OnceLock<Client> = OnceLock::new();
static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);
static MEDIA_EVENT_QUEUES: HandleRegistry<EventQueue<MediaEvent>> = HandleRegistry::new();

fn runtime() -> Result<&'static Runtime, VnCoreError> {
    if let Some(rt) = MEDIA_RUNTIME.get() {
        return Ok(rt);
    }
    let created = Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("vnotch-media-rt")
        .build()
        .map_err(|e| VnCoreError::Failure(format!("failed to create Tokio runtime: {e}")))?;
    Ok(MEDIA_RUNTIME.get_or_init(|| created))
}

fn http_client() -> Result<&'static Client, VnCoreError> {
    if let Some(c) = MEDIA_HTTP_CLIENT.get() {
        return Ok(c);
    }
    let cfg = MediaProtocolConfiguration::default();
    let client = Client::builder()
        .user_agent(cfg.user_agent)
        .timeout(Duration::from_millis(cfg.metadata_timeout_ms))
        .build()
        .map_err(|e| VnCoreError::Failure(format!("failed to build reqwest client: {e}")))?;
    Ok(MEDIA_HTTP_CLIENT.get_or_init(|| client))
}

/// Asynchronous M10 media / lyrics / canvas event queued for C# UI drain.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MediaEvent {
    /// Active SMTC/media metadata snapshot updated.
    SnapshotChanged {
        /// Serialized [`MediaSnapshot`] payload.
        snapshot: MediaSnapshot,
    },
    /// Async lyrics lookup completed.
    LyricsCompleted {
        /// Job ID returned by `vn_lyrics_fetch_async`.
        job_id: u64,
        /// Matched provider name (empty on miss).
        provider: String,
        /// Serialized parsed lyrics payload when found.
        lyrics: Option<ParsedLyrics>,
    },
    /// Async `YouTube` subtitle lookup completed.
    SubtitlesCompleted {
        /// Job ID returned by `vn_lyrics_fetch_subtitles_async`.
        job_id: u64,
        /// `YouTube` video ID.
        video_id: String,
        /// Language code of matched caption track.
        language: String,
        /// Whether matched track is auto-generated.
        is_auto_generated: bool,
        /// Parsed subtitle cues when available.
        lyrics: Option<ParsedLyrics>,
    },
    /// Async Spotify Canvas lookup completed.
    CanvasCompleted {
        /// Job ID returned by `vn_spotify_canvas_fetch_async`.
        job_id: u64,
        /// Track key or URI.
        track_key: String,
        /// Validated `.mp4` Canvas URL if found.
        canvas_url: Option<String>,
    },
}

/// Registers an M10 [`EventQueue<MediaEvent>`] session bound to `target_hwnd`.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if registry slots are exhausted.
pub fn create_media_event_session(target_hwnd: isize) -> Result<i64, VnCoreError> {
    MEDIA_EVENT_QUEUES.insert(EventQueue::new(
        MEDIA_EVENT_QUEUE_CAP,
        target_hwnd,
        WM_VNOTCH_WAKE,
    ))
}

/// Destroys a registered M10 event session.
#[must_use]
pub fn destroy_media_event_session(session: i64) -> bool {
    MEDIA_EVENT_QUEUES.remove(session)
}

/// Acquires an existing [`EventQueue<MediaEvent>`] for draining.
#[must_use]
pub fn acquire_media_event_session(session: i64) -> Option<Arc<EventQueue<MediaEvent>>> {
    MEDIA_EVENT_QUEUES.acquire(session)
}

fn resolve_media_queue(session_handle: i64) -> Arc<EventQueue<MediaEvent>> {
    if session_handle > 0
        && let Some(q) = MEDIA_EVENT_QUEUES.acquire(session_handle)
    {
        return q;
    }
    Arc::new(EventQueue::new(MEDIA_EVENT_QUEUE_CAP, 0, WM_VNOTCH_WAKE))
}

/// Configuration JSON accepted by `vn_media_engine_create`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaEngineConfig {
    /// Target HWND for Win32 wakeups when creating an inline queue.
    pub target_hwnd: isize,
    /// Optional `YouTube` Data API v3 key.
    pub youtube_api_key: String,
    /// Preferred browser process hints.
    pub preferred_browsers: Vec<String>,
}

/// Current media snapshot serialized by `vn_media_engine_snapshot`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSnapshot {
    /// Active session key.
    pub session_key: String,
    /// Source app AUMID.
    pub source_app_id: String,
    /// Classified source label (`Spotify`, `YouTube`, etc.).
    pub media_source: String,
    /// Track title.
    pub track: String,
    /// Artist string.
    pub artist: String,
    /// Album title.
    pub album: String,
    /// Whether media is currently playing.
    pub is_playing: bool,
    /// Whether seek control is supported.
    pub is_seek_enabled: bool,
    /// Current duration in `.NET` ticks.
    pub duration_ticks: i64,
    /// Current position in `.NET` ticks.
    pub position_ticks: i64,
    /// Whether active session is pinned.
    pub is_pinned: bool,
}

#[derive(Debug, Default)]
struct PinState {
    pinned_key: Option<String>,
    keep_on_change: bool,
}

/// Native coordinator owning `ProgressEngine`, WinRT SMTC adapter, and STA UIA worker.
pub struct MediaEngineHost {
    config: MediaEngineConfig,
    progress: Mutex<ProgressEngine>,
    snapshot: RwLock<MediaSnapshot>,
    pin: Mutex<PinState>,
    dirty: Arc<SmtcDirtyFlags>,
    uia: Arc<StaUiaWorker>,
    queue: Arc<EventQueue<MediaEvent>>,
    running: AtomicBool,
    shutdown: Mutex<Option<watch::Sender<bool>>>,
}

impl MediaEngineHost {
    /// Creates an idle [`MediaEngineHost`] (no OS threads spawned until [`Self::start`]).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if non-empty `config_json` is invalid JSON.
    pub fn new(session_handle: i64, config_json: &[u8]) -> Result<Self, VnCoreError> {
        let config = if config_json.is_empty() {
            MediaEngineConfig::default()
        } else {
            serde_json::from_slice(config_json)
                .map_err(|_| VnCoreError::InvalidArg("invalid MediaEngine config JSON"))?
        };
        let queue = resolve_media_queue(session_handle);
        if config.target_hwnd != 0 {
            queue.set_target_hwnd(config.target_hwnd);
        }
        Ok(Self {
            config,
            progress: Mutex::new(ProgressEngine::new()),
            snapshot: RwLock::new(MediaSnapshot::default()),
            pin: Mutex::new(PinState::default()),
            dirty: Arc::new(SmtcDirtyFlags::new()),
            uia: Arc::new(StaUiaWorker::new()),
            queue,
            running: AtomicBool::new(false),
            shutdown: Mutex::new(None),
        })
    }

    /// Starts WinRT SMTC event monitoring and the dedicated STA UIA/WinEvent worker.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the Tokio runtime fails to initialize.
    pub fn start(self: &Arc<Self>) -> Result<(), VnCoreError> {
        if self.running.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let _ = runtime()?;
        let (tx, rx) = watch::channel(false);
        *self.shutdown.lock() = Some(tx);

        let dirty_cb = Arc::clone(&self.dirty);
        self.uia.start(Arc::new(move |_pid, _title| {
            dirty_cb.mark(super::smtc::DIRTY_MEDIA_PROPS);
        }));

        let this = Arc::clone(self);
        std::thread::Builder::new()
            .name("vn-smtc".to_owned())
            .spawn(move || {
                let Ok(local_rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let local = tokio::task::LocalSet::new();
                local.block_on(&local_rt, this.run_event_loop(rx));
            })
            .map_err(|e| VnCoreError::Failure(format!("failed to spawn vn-smtc thread: {e}")))?;
        Ok(())
    }

    /// Stops SMTC and STA UIA monitoring cleanly.
    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        if let Some(tx) = self.shutdown.lock().take() {
            let _ = tx.send(true);
        }
        self.dirty.mark(super::smtc::DIRTY_SESSIONS);
        self.uia.stop();
    }

    /// Serializes the latest published [`MediaSnapshot`] into JSON bytes.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if serialization fails.
    pub fn snapshot_json(&self) -> Result<Vec<u8>, VnCoreError> {
        let guard = self.snapshot.read();
        serde_json::to_vec(&*guard)
            .map_err(|e| VnCoreError::Failure(format!("snapshot JSON encode failed: {e}")))
    }

    /// Advances `ProgressEngine` at `now_utc_ticks` (`60 Hz` UI frame poll).
    #[must_use]
    pub fn progress_tick(&self, now_utc_ticks: i64) -> UiProgressFrame {
        self.progress.lock().ui_frame(now_utc_ticks)
    }

    /// Notifies `ProgressEngine` of an explicit user seek.
    pub fn seek_notify(&self, target_ticks: i64, now_utc_ticks: i64) {
        self.progress
            .lock()
            .notify_user_seek(target_ticks, None, now_utc_ticks);
    }

    /// Toggles pinning for `session_key` (`keep_on_change` preserves pin across track switches).
    #[must_use]
    pub fn toggle_pin(&self, session_key: &str, keep_on_change: bool) -> bool {
        let mut pin = self.pin.lock();
        let new_pinned = if session_key.is_empty() || pin.pinned_key.as_deref() == Some(session_key)
        {
            pin.pinned_key = None;
            false
        } else {
            pin.pinned_key = Some(session_key.to_owned());
            pin.keep_on_change = keep_on_change;
            true
        };
        drop(pin);
        self.snapshot.write().is_pinned = new_pinned;
        new_pinned
    }

    /// Executes a browser tab activate or navigate-back action via the STA UIA worker.
    #[must_use]
    pub fn browser_tab_action(&self, action: BrowserTabAction) -> bool {
        self.uia.perform_browser_action(action)
    }

    /// Dispatches a WinRT SMTC transport command if the OS adapter is active.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] on WinRT command failure.
    pub fn transport(&self, action: TransportAction, pos_ticks: i64) -> Result<bool, VnCoreError> {
        if let TransportAction::Seek = action {
            self.seek_notify(pos_ticks, current_utc_dotnet_ticks());
        }
        #[cfg(all(windows, not(miri)))]
        {
            let rt = runtime()?;
            let app_id = self.snapshot.read().source_app_id.clone();
            let dirty = Arc::clone(&self.dirty);
            let ok = rt.block_on(async move {
                let adapter = super::smtc::WinRtSmtcAdapter::connect(dirty).await?;
                let pref = (!app_id.is_empty()).then_some(app_id.as_str());
                adapter.dispatch_transport(pref, action, pos_ticks).await
            })?;
            Ok(ok)
        }
        #[cfg(not(all(windows, not(miri))))]
        {
            let _ = action;
            Ok(false)
        }
    }

    async fn run_event_loop(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        #[cfg(all(windows, not(miri)))]
        {
            let Ok(adapter) = super::smtc::WinRtSmtcAdapter::connect(Arc::clone(&self.dirty)).await
            else {
                return;
            };
            self.dirty.mark(super::smtc::DIRTY_SESSIONS);
            loop {
                if *shutdown.borrow() {
                    break;
                }
                let mask = self.dirty.take_all();
                if mask != 0
                    && let Ok(sessions) = adapter.collect_sessions().await
                {
                    self.reconcile_sessions(&sessions);
                }
                tokio::select! {
                    () = self.dirty.notified() => {}
                    _ = shutdown.changed() => break,
                }
            }
        }
        #[cfg(not(all(windows, not(miri))))]
        {
            let _ = shutdown.changed().await;
        }
    }

    #[cfg(all(windows, not(miri)))]
    fn reconcile_sessions(&self, sessions: &[SmtcRawSession]) {
        let now_ticks = current_utc_dotnet_ticks();
        let windows = self.uia.scan_visible_windows();
        let pids: Vec<u32> = windows.iter().take(4).map(|w| w.pid).collect();
        self.uia.set_watched_pids(&pids);
        if let Some(first) = windows.first() {
            self.uia.set_last_media_hwnd(first.hwnd);
        }
        let best = sessions.iter().max_by_key(|s| score_raw_session(s));
        if let Some(winner) = best {
            self.apply_winner_snapshot(winner, now_ticks);
        } else {
            self.progress.lock().reset();
            let mut snap = self.snapshot.write();
            if !snap.track.is_empty() {
                *snap = MediaSnapshot::default();
                let _ = self.queue.push(MediaEvent::SnapshotChanged {
                    snapshot: snap.clone(),
                });
            }
        }
    }

    #[cfg(all(windows, not(miri)))]
    fn apply_winner_snapshot(&self, winner: &SmtcRawSession, now_ticks: i64) {
        let _ = &self.config.youtube_api_key;
        let plat = vnotch_core::media::platform::detect_from_app_id(&winner.source_app_id);
        let clean_title = winner.title.trim().to_owned();
        let clean_artist = winner.artist.trim().to_owned();
        if is_junk_title(&clean_title, &clean_artist) {
            return;
        }
        self.progress
            .lock()
            .on_media_snapshot(build_progress_snapshot(winner, plat), now_ticks);
        let is_pinned = self
            .pin
            .lock()
            .pinned_key
            .as_deref()
            .is_some_and(|k| k == winner.session_key);
        let snap = build_winner_snapshot(winner, plat, (clean_title, clean_artist), is_pinned);
        *self.snapshot.write() = snap.clone();
        let _ = self
            .queue
            .push(MediaEvent::SnapshotChanged { snapshot: snap });
    }
}

#[cfg(all(windows, not(miri)))]
fn build_progress_snapshot(winner: &SmtcRawSession, plat: MediaPlatform) -> ProgressSnapshot {
    ProgressSnapshot {
        position_ticks: winner.position_ticks,
        duration_ticks: winner.duration_ticks,
        is_playing: winner.is_playing,
        is_youtube: matches!(plat, MediaPlatform::YouTube | MediaPlatform::Browser),
        playback_rate: winner.playback_rate,
        is_seek_enabled: winner.is_seek_enabled,
        is_indeterminate: winner.duration_ticks <= 0,
        timestamp_utc_ticks: winner.last_updated_utc_ticks,
        sequence_number: 0,
    }
}

#[cfg(all(windows, not(miri)))]
fn build_winner_snapshot(
    winner: &SmtcRawSession,
    plat: MediaPlatform,
    clean_meta: (String, String),
    is_pinned: bool,
) -> MediaSnapshot {
    MediaSnapshot {
        session_key: winner.session_key.clone(),
        source_app_id: winner.source_app_id.clone(),
        media_source: plat.to_display_string().to_owned(),
        track: clean_meta.0,
        artist: clean_meta.1,
        album: winner.album.clone(),
        is_playing: winner.is_playing,
        is_seek_enabled: winner.is_seek_enabled,
        duration_ticks: winner.duration_ticks,
        position_ticks: winner.position_ticks,
        is_pinned,
    }
}

impl Drop for MediaEngineHost {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(windows, not(miri)))]
fn score_raw_session(s: &SmtcRawSession) -> i32 {
    let plat = vnotch_core::media::platform::detect_from_app_id(&s.source_app_id);
    score_session(&SessionScoreInputs {
        has_title: !s.title.trim().is_empty(),
        has_artist: !s.artist.trim().is_empty(),
        has_thumbnail: false,
        artist_is_non_generic: !s.artist.trim().is_empty(),
        is_spotify: plat == MediaPlatform::Spotify,
        is_music: plat == MediaPlatform::AppleMusic,
        is_youtube: plat == MediaPlatform::YouTube,
        is_browser: plat == MediaPlatform::Browser,
        is_os_current: s.is_os_current,
        dedicated_music_app_playing: s.is_playing
            && matches!(plat, MediaPlatform::Spotify | MediaPlatform::AppleMusic),
        is_active: s.is_playing,
        play_start_age_seconds: None,
        latest_playing_age_seconds: None,
        last_playing_idle_seconds: None,
        timeline_age_seconds: None,
        timeline_boost: false,
        timeline_penalty: false,
    })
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
    /// Duration in seconds.
    #[serde(default)]
    pub duration_seconds: i64,
    /// Optional provider preference list string.
    #[serde(default)]
    pub provider_order: String,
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

#[derive(Debug, Clone)]
struct LyricsCacheEntry {
    provider: String,
    lyrics: Option<ParsedLyrics>,
}

/// Native async lyrics + `YouTube` subtitle coordinator (`LyricsService`).
pub struct LyricsSessionHost {
    cache: Mutex<BoundedLruCache<String, LyricsCacheEntry>>,
    in_flight: Mutex<HashMap<String, Vec<u64>>>,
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
        let job_id = NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed);
        let key = format!(
            "{}|{}|{}",
            req.title.trim(),
            req.artist.trim(),
            req.duration_seconds
        );
        if let Some(hit) = self.cache.lock().get(&key).cloned() {
            let _ = self.queue.push(MediaEvent::LyricsCompleted {
                job_id,
                provider: hit.provider,
                lyrics: hit.lyrics,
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

    /// Schedules an asynchronous `YouTube` subtitle fetch, returning a monotonic `job_id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `video_id` is empty.
    pub fn fetch_subtitles_async(
        self: &Arc<Self>,
        video_id: &str,
        _force: bool,
    ) -> Result<u64, VnCoreError> {
        let trimmed = video_id.trim();
        if trimmed.is_empty() {
            return Err(VnCoreError::InvalidArg("video_id must not be empty"));
        }
        let job_id = NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed);
        let rt = runtime()?;
        let this = Arc::clone(self);
        let vid = trimmed.to_owned();
        rt.spawn(async move {
            let cfg = this.subtitle_cfg.lock().clone();
            let result = fetch_youtube_subtitles(&vid, &cfg).await;
            let (language, is_auto_generated, lyrics) = result.unwrap_or_default();
            let _ = this.queue.push(MediaEvent::SubtitlesCompleted {
                job_id,
                video_id: vid,
                language,
                is_auto_generated,
                lyrics,
            });
        });
        Ok(job_id)
    }

    async fn execute_lyrics_fetch(self: Arc<Self>, key: String, req: LyricsFetchRequestJson) {
        let order = parse_provider_order(
            (!req.provider_order.is_empty()).then_some(req.provider_order.as_str()),
        );
        let mut resolved = LyricsCacheEntry {
            provider: String::new(),
            lyrics: None,
        };
        for provider_idx in order {
            if self.is_in_cooldown(provider_idx) {
                continue;
            }
            if let Some(found) = try_fetch_from_provider(provider_idx, &req).await {
                resolved = found;
                break;
            }
            self.mark_cooldown(provider_idx);
        }
        self.cache.lock().insert(key.clone(), resolved.clone());
        let waiters = self.in_flight.lock().remove(&key).unwrap_or_default();
        for job_id in waiters {
            let _ = self.queue.push(MediaEvent::LyricsCompleted {
                job_id,
                provider: resolved.provider.clone(),
                lyrics: resolved.lyrics.clone(),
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

async fn try_fetch_from_provider(
    provider_idx: u8,
    req: &LyricsFetchRequestJson,
) -> Option<LyricsCacheEntry> {
    let client = http_client().ok()?;
    let candidates = generate_search_candidates(&req.title, &req.artist);
    let (q_title, q_artist) = candidates.first()?;
    if provider_idx == LyricsProvider::Lrclib as u8 {
        return fetch_lrclib(client, (q_title, q_artist), req).await;
    }
    if provider_idx == LyricsProvider::LrcMux as u8 {
        return fetch_lrcmux(client, q_title, q_artist).await;
    }
    None
}

async fn fetch_lrclib(
    client: &Client,
    title_artist: (&str, &str),
    req: &LyricsFetchRequestJson,
) -> Option<LyricsCacheEntry> {
    let (title, artist) = title_artist;
    let dur = req.duration_seconds.to_string();
    let url = reqwest::Url::parse_with_params(
        "https://lrclib.net/api/get",
        &[
            ("track_name", title),
            ("artist_name", artist),
            ("album_name", req.album.as_str()),
            ("duration", dur.as_str()),
        ],
    )
    .ok()?;
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: serde_json::Value = resp.json().await.ok()?;
    let synced = body
        .get("syncedLyrics")
        .and_then(serde_json::Value::as_str)?;
    let parsed = parse_lyrics(synced.as_bytes(), false, LyricFormatKind::Lrc).ok()?;
    (!parsed.lines.is_empty()).then(|| LyricsCacheEntry {
        provider: "LRCLIB".to_owned(),
        lyrics: Some(parsed),
    })
}

async fn fetch_lrcmux(client: &Client, title: &str, artist: &str) -> Option<LyricsCacheEntry> {
    let url = reqwest::Url::parse_with_params(
        "https://lrclib.net/api/search",
        &[("track_name", title), ("artist_name", artist)],
    )
    .ok()?;
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if let Some((provider, parsed)) = parse_lrc_mux_response(&bytes) {
        return Some(LyricsCacheEntry {
            provider,
            lyrics: Some(parsed),
        });
    }
    None
}

async fn fetch_youtube_subtitles(
    video_id: &str,
    cfg: &SubtitleConfigJson,
) -> Option<(String, bool, Option<ParsedLyrics>)> {
    let client = http_client().ok()?;
    let payload = serde_json::json!({
        "videoId": video_id,
        "context": { "client": { "clientName": "ANDROID", "clientVersion": "19.09.37" } }
    });
    let resp = client
        .post("https://www.youtube.com/youtubei/v1/player")
        .json(&payload)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    let parsed_yt = parse_youtube_payload(YoutubeParseKind::InnerTubePlayer, &text).ok()?;
    let eligible: Vec<YoutubeSubtitleTrack> = parsed_yt
        .subtitle_tracks
        .into_iter()
        .filter(|t| cfg.allow_auto_generated || !t.is_auto_generated)
        .collect();
    let best = select_best_subtitle_track(&eligible, &cfg.preferred_language)?;
    let xml_resp = client.get(&best.base_url).send().await.ok()?;
    let xml_bytes = xml_resp.bytes().await.ok()?;
    let cues = parse_lyrics(&xml_bytes, false, LyricFormatKind::YouTubeXml).ok()?;
    Some((
        best.language_code.clone(),
        best.is_auto_generated,
        Some(cues),
    ))
}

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
    /// Optional bearer token supplied by token provider.
    #[serde(default)]
    pub bearer_token: String,
}

/// Native Spotify Canvas resolver with 128-entry LRU + disk cache.
pub struct SpotifyCanvasHost {
    lru: Mutex<BoundedLruCache<String, Option<String>>>,
    cache_dir: PathBuf,
    queue: Arc<EventQueue<MediaEvent>>,
}

impl SpotifyCanvasHost {
    /// Creates a [`SpotifyCanvasHost`] rooted at `cache_dir`.
    #[must_use]
    pub fn new(session_handle: i64, cache_dir: &str) -> Self {
        Self {
            lru: Mutex::new(BoundedLruCache::new(128)),
            cache_dir: PathBuf::from(cache_dir),
            queue: resolve_media_queue(session_handle),
        }
    }

    /// Clears the in-memory 128-entry LRU and cached `.mp4`/metadata files on disk.
    pub fn clear_cache(&self) {
        self.lru.lock().clear();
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

    /// Schedules an asynchronous Canvas protobuf lookup, returning a monotonic `job_id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if request JSON is malformed or missing identifiers.
    pub fn fetch_async(self: &Arc<Self>, req_json: &[u8]) -> Result<u64, VnCoreError> {
        let req: SpotifyCanvasFetchRequestJson = serde_json::from_slice(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid Canvas fetch request JSON"))?;
        let key = if req.track_id_or_uri.trim().is_empty() {
            format!("{}|{}", req.title.trim(), req.artist.trim())
        } else {
            req.track_id_or_uri.trim().to_owned()
        };
        if key.is_empty() || key == "|" {
            return Err(VnCoreError::InvalidArg("empty Spotify Canvas track key"));
        }
        let job_id = NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed);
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
            let resolved = resolve_canvas_url(&req).await;
            this.lru.lock().insert(key.clone(), resolved.clone());
            this.push_canvas_event(job_id, key, resolved);
        });
        Ok(job_id)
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

async fn resolve_canvas_track_uri(
    client: &Client,
    req: &SpotifyCanvasFetchRequestJson,
) -> Option<String> {
    if !req.track_id_or_uri.trim().is_empty() {
        return normalize_track_uri(&req.track_id_or_uri).ok();
    }
    let query = format!("track:{} artist:{}", req.title, req.artist);
    let search_url = reqwest::Url::parse_with_params(
        "https://api.spotify.com/v1/search",
        &[("q", query.as_str()), ("type", "track"), ("limit", "5")],
    )
    .ok()?;
    let search_resp = client
        .get(search_url)
        .bearer_auth(&req.bearer_token)
        .send()
        .await
        .ok()?;
    let json = search_resp.text().await.ok()?;
    let cand = select_best_search_track(&json, &req.title, &req.artist, req.duration_ms)?;
    normalize_track_uri(&cand.track_id).ok()
}

async fn resolve_canvas_url(req: &SpotifyCanvasFetchRequestJson) -> Option<String> {
    if req.bearer_token.trim().is_empty() {
        return None;
    }
    let client = http_client().ok()?;
    let track_uri = resolve_canvas_track_uri(client, req).await?;
    let proto_req = build_canvas_request(&track_uri).ok()?;
    let resp = client
        .post("https://spclient.wg.spotify.com/canvaz-cache/v0/canvases")
        .bearer_auth(&req.bearer_token)
        .header("Content-Type", "application/x-protobuf")
        .body(proto_req)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    let entries = parse_canvas_response(&bytes).ok()?;
    entries
        .into_iter()
        .map(|e| e.canvas_url)
        .find(|u| is_valid_canvas_url(u))
}

#[cfg(all(windows, not(miri)))]
fn current_utc_dotnet_ticks() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    const UNIX_TO_DOTNET_TICKS: i64 = 621_355_968_000_000_000;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let ticks = i64::try_from(nanos / 100).unwrap_or(0);
    UNIX_TO_DOTNET_TICKS.saturating_add(ticks)
}

#[cfg(not(all(windows, not(miri))))]
fn current_utc_dotnet_ticks() -> i64 {
    638_700_000_000_000_000
}
