//! `MediaEngineHost` coordinator and re-exported async M10 pipelines (`WinRT` SMTC, lyrics, Canvas).

#[cfg(all(windows, not(miri)))]
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
#[cfg(all(windows, not(miri)))]
use tokio::sync::mpsc;
use tokio::sync::watch;
use vnotch_core::VnCoreError;
#[cfg(all(windows, not(miri)))]
use vnotch_core::foundation::catalog_match::{is_generic_platform_name, normalize_for_loose_match};
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::heuristics::{is_track_compatible_with_window_title, unique_media_tab};
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::platform::{
    MediaPlatform, WindowTitleDetectInput, classify_app_id, detect_from_window_title,
    detect_platform_from_metadata, is_browser_app, is_junk_title, is_pip_title,
    is_tidal_preview_duration, matches_tidal_page,
};
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::policy::{
    MediaPublishInputs, SessionGapEvalInput, YouTubeAdEvalInputs, eval_likely_youtube_ad,
    eval_transient_session_gap, evaluate_should_publish, get_awaiting_metadata_poll_interval_ticks,
};
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::progress::{
    MediaTimelineClassifier, MediaTimelinePolicy, ProgressSnapshot, TICKS_PER_SECOND,
    normalize_playback_rate,
};
use vnotch_core::media::progress::{ProgressEngine, UiProgressFrame};
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::session::{
    MediaSessionStateStore, SessionScoreInputs, SessionSwitchInputs, TimelineAdvanceResult,
    score_session, should_hold_current_session,
};

pub use super::http_shared::{
    MediaEvent, acquire_media_event_session, create_media_event_session,
    destroy_media_event_session,
};
use super::http_shared::{current_utc_dotnet_ticks, resolve_media_queue};
pub use super::lyrics_providers::{LyricsFetchRequestJson, LyricsSessionHost, SubtitleConfigJson};
#[cfg(all(windows, not(miri)))]
use super::smtc::{SessionHint, SmtcRawSession, TransportOutcome};
use super::smtc::{SmtcDirtyFlags, TransportAction};
pub use super::spotify_canvas::{SpotifyCanvasFetchRequestJson, SpotifyCanvasHost};
#[cfg(all(windows, not(miri)))]
use super::uia_winevent::VisibleWindowInfo;
use super::uia_winevent::{BrowserTabAction, StaUiaWorker};
#[cfg(all(windows, not(miri)))]
use super::window_scan::{
    caption_rank, find_youtube_link, matches_source_process, youtube_link_for, youtube_video_link,
};
#[cfg(all(windows, not(miri)))]
use crate::events::EventQueue;

/// Configuration JSON accepted by `vn_media_engine_create`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaEngineConfig {
    /// Target HWND for Win32 wakeups when creating an inline queue.
    pub target_hwnd: isize,
    /// Enables UIA browser address bar / tab URL inspection (`enableBrowserUrlInspection`).
    pub enable_browser_url_inspection: bool,
}

/// Current media snapshot serialized by `vn_media_engine_snapshot`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Snapshot mirrors independent playback, seek, pin, PiP, indeterminate, and pending flags"
)]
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
    /// Extracted `YouTube` video ID when available.
    pub youtube_video_id: String,
    /// Normalized playback speed multiplier (`1.0` default).
    pub playback_rate: f64,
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
    /// Whether active media is displayed in a Picture-in-Picture window.
    pub is_picture_in_picture: bool,
    /// Whether track duration is live/indeterminate.
    pub is_indeterminate: bool,
    /// Whether track timeline duration is still pending/unavailable (non-live).
    pub is_timeline_pending: bool,
    /// Whether track metadata is still settling/pending.
    pub is_metadata_pending: bool,
    /// Native artwork source for this exact snapshot. Never included in JSON.
    #[cfg(all(windows, not(miri)))]
    #[serde(skip)]
    pub properties:
        Option<windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties>,
    /// Whether the OS SMTC session currently reports a non-null thumbnail stream.
    pub has_thumbnail: bool,
    /// Whether the active session originates from a web browser.
    pub is_browser_session: bool,
    /// Per-session counter incremented on OS `MediaPropertiesChanged` events.
    pub media_props_seq: u64,
}

impl MediaSnapshot {
    /// Detect a different recording without treating incomplete metadata as a track change.
    #[must_use]
    pub fn recording_changed(&self, album: &str, video_id: &str) -> bool {
        (!self.album.trim().is_empty()
            && !album.trim().is_empty()
            && self.album.trim() != album.trim())
            || (!self.youtube_video_id.is_empty()
                && !video_id.is_empty()
                && self.youtube_video_id != video_id)
    }
}

#[derive(Debug, Default)]
struct PinState {
    pinned_key: Option<String>,
    keep_on_change: bool,
}

#[cfg(all(windows, not(miri)))]
struct SmtcCommand {
    preferred_session_key: Option<String>,
    preferred_app_id: Option<String>,
    preferred_track: Option<String>,
    action: TransportAction,
    position_ticks: i64,
    deadline: std::time::Instant,
    reply: std::sync::mpsc::SyncSender<Result<TransportOutcome, VnCoreError>>,
}

#[cfg(all(windows, not(miri)))]
fn next_smtc_delay(seconds: u64) -> u64 {
    seconds.saturating_mul(2).min(30)
}

#[cfg(all(windows, not(miri)))]
fn wait_transport(
    rx: &std::sync::mpsc::Receiver<Result<TransportOutcome, VnCoreError>>,
    timeout: std::time::Duration,
) -> Result<TransportOutcome, VnCoreError> {
    rx.recv_timeout(timeout).map_err(|error| match error {
        std::sync::mpsc::RecvTimeoutError::Timeout => VnCoreError::TimedOut("SMTC command"),
        std::sync::mpsc::RecvTimeoutError::Disconnected => VnCoreError::Cancelled,
    })?
}

#[cfg(all(windows, not(miri)))]
#[derive(Debug, Default, Clone, Copy)]
struct SessionTiming {
    was_playing: bool,
    play_started_utc: i64,
    last_playing_utc: i64,
}

#[cfg(all(windows, not(miri)))]
#[derive(Default)]
struct ReconcileState {
    store: MediaSessionStateStore,
    classifier: MediaTimelineClassifier,
    timings: HashMap<String, SessionTiming>,
    current_session_key: String,
    latest_playing_session_key: String,
    latest_playing_started_utc: i64,
    pending_best_key: String,
    pending_started_utc: i64,
    pending_hold_ticks: i64,
    ad_transition_started_utc: i64,
    gap_started_utc: i64,
    missing_duration_since_utc: Option<i64>,
    timeline_pending_poll_utc: i64,
    last_winner_stamp: i64,
    last_winner_position: i64,
    spotify_sync_since: Option<i64>,
    spotify_provisional_start: Option<i64>,
    tidal_page: String,
    tidal_stamp: i64,
    track_clock_wait_since: Option<i64>,
    edge_seek_poll_utc: i64,
    last_stable_track: String,
    last_stable_source: String,
    last_stable_session_key: String,
    startup_sync_until_utc: i64,
    last_url_key: String,
    last_url_title: String,
    last_url_artist: String,
    last_url_album: String,
    last_url_revision: u64,
    last_youtube_id: String,
    last_url_is_music: bool,
}

#[cfg(all(windows, not(miri)))]
impl ReconcileState {
    fn cached_video_id(&self, key: &str, title: &str, artist: &str) -> Option<&str> {
        (!self.last_youtube_id.is_empty()
            && self.last_url_key == key
            && self.last_url_title == title
            && self.last_url_artist == artist)
            .then_some(self.last_youtube_id.as_str())
    }

    fn clear_pending_switch(&mut self) {
        self.pending_best_key.clear();
        self.pending_started_utc = 0;
        self.pending_hold_ticks = 0;
    }

    fn clear_transient_timers(&mut self) {
        self.gap_started_utc = 0;
        self.ad_transition_started_utc = 0;
        self.timeline_pending_poll_utc = 0;
        self.edge_seek_poll_utc = 0;
        self.clear_pending_switch();
    }
}

/// Native coordinator owning `ProgressEngine`, lock-free UI progress mirror, WinRT SMTC adapter, and STA UIA worker.
pub struct MediaEngineHost {
    progress: Mutex<ProgressEngine>,
    progress_mirror: RwLock<ProgressEngine>,
    #[cfg(all(windows, not(miri)))]
    reconcile: Mutex<ReconcileState>,
    snapshot: RwLock<MediaSnapshot>,
    pin: Mutex<PinState>,
    dirty: Arc<SmtcDirtyFlags>,
    uia: Arc<StaUiaWorker>,
    #[cfg(all(windows, not(miri)))]
    queue: Arc<EventQueue<MediaEvent>>,
    enable_browser_url_inspection: AtomicBool,
    running: AtomicBool,
    destroyed: Mutex<bool>,
    shutdown: Mutex<Option<watch::Sender<bool>>>,
    smtc_task: Mutex<Option<tokio::task::AbortHandle>>,
    smtc_done: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    #[cfg(all(windows, not(miri)))]
    cmd_tx: Mutex<Option<mpsc::UnboundedSender<SmtcCommand>>>,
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
            progress: Mutex::new(ProgressEngine::new()),
            progress_mirror: RwLock::new(ProgressEngine::new()),
            #[cfg(all(windows, not(miri)))]
            reconcile: Mutex::new(ReconcileState::default()),
            snapshot: RwLock::new(MediaSnapshot::default()),
            pin: Mutex::new(PinState::default()),
            dirty: Arc::new(SmtcDirtyFlags::new()),
            uia: Arc::new(StaUiaWorker::new()),
            #[cfg(all(windows, not(miri)))]
            queue,
            enable_browser_url_inspection: AtomicBool::new(config.enable_browser_url_inspection),
            running: AtomicBool::new(false),
            destroyed: Mutex::new(false),
            shutdown: Mutex::new(None),
            smtc_task: Mutex::new(None),
            smtc_done: Mutex::new(None),
            #[cfg(all(windows, not(miri)))]
            cmd_tx: Mutex::new(None),
        })
    }

    /// Starts WinRT SMTC event monitoring on the shared Tokio runtime and the dedicated STA UIA/WinEvent worker.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the shared Tokio runtime fails to initialize.
    pub fn start(self: &Arc<Self>) -> Result<(), VnCoreError> {
        let destroyed = self.destroyed.lock();
        if *destroyed {
            return Err(VnCoreError::InvalidArg("media engine destroyed"));
        }
        let rt = crate::sys::runtime::shared_tokio_runtime()?;
        if self.running.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let (tx, rx) = watch::channel(false);
        *self.shutdown.lock() = Some(tx);

        let dirty_cb = Arc::clone(&self.dirty);
        self.uia.start(Arc::new(move |_pid, _title| {
            dirty_cb.mark(super::smtc::DIRTY_MEDIA_PROPS);
        }));

        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
        let this = Arc::clone(self);
        let handle = rt.spawn(async move {
            this.run_event_loop(rx).await;
            let _ = done_tx.send(());
        });
        *self.smtc_task.lock() = Some(handle.abort_handle());
        *self.smtc_done.lock() = Some(done_rx);
        Ok(())
    }

    /// Stops SMTC and STA UIA monitoring cleanly and awaits the shared Tokio SMTC task shutdown.
    pub fn stop(&self) {
        let _lifecycle = self.destroyed.lock();
        self.stop_locked();
    }

    pub(crate) fn destroy(&self) {
        let mut destroyed = self.destroyed.lock();
        *destroyed = true;
        self.stop_locked();
    }

    fn stop_locked(&self) {
        self.running.store(false, Ordering::Release);
        if let Some(tx) = self.shutdown.lock().take() {
            let _ = tx.send(true);
        }
        #[cfg(all(windows, not(miri)))]
        {
            *self.cmd_tx.lock() = None;
        }
        self.dirty.mark(super::smtc::DIRTY_SESSIONS);
        let abort = self.smtc_task.lock().take();
        let done_rx = self.smtc_done.lock().take();
        let in_tokio = tokio::runtime::Handle::try_current().is_ok();
        let finished = !in_tokio
            && done_rx.is_some_and(|rx| {
                rx.recv_timeout(std::time::Duration::from_millis(500))
                    .is_ok()
            });
        if !finished && let Some(handle) = abort {
            handle.abort();
        }
        self.uia.stop();
    }

    /// Enables or disables UIA browser URL inspection at runtime (`vn_media_engine_set_browser_url_inspection`).
    pub fn set_browser_url_inspection(&self, enabled: bool) {
        self.enable_browser_url_inspection
            .store(enabled, Ordering::Release);
    }

    /// Returns whether UIA browser URL inspection is currently enabled.
    #[must_use]
    pub fn browser_url_inspection_enabled(&self) -> bool {
        self.enable_browser_url_inspection.load(Ordering::Acquire)
    }

    /// Resolves a fallback HTTPS artwork URL (`YouTube` or `SoundCloud` oEmbed) from UTF-8 JSON request.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `req_json` is malformed JSON.
    pub fn resolve_fallback_artwork_url(&self, req_json: &[u8]) -> Result<String, VnCoreError> {
        let req: super::artwork_fallback::ArtworkResolveRequest = serde_json::from_slice(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid artwork resolve request JSON"))?;
        Ok(super::artwork_fallback::resolve_fallback_url_blocking(
            &self.uia,
            self.browser_url_inspection_enabled(),
            &req,
        ))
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

    fn mutate_progress<R>(&self, f: impl FnOnce(&mut ProgressEngine) -> R) -> R {
        let mut guard = self.progress.lock();
        let out = f(&mut guard);
        let mirror_copy = *guard;
        drop(guard);
        *self.progress_mirror.write() = mirror_copy;
        out
    }

    /// Advances `ProgressEngine` at `now_utc_ticks` (`60-120 Hz` UI frame poll) without blocking on SMTC reconcile locks.
    /// Passing `now_utc_ticks <= 0` performs a lock-free non-mutating peek without consuming `duration_just_changed`.
    #[must_use]
    pub fn progress_tick(&self, now_utc_ticks: i64) -> UiProgressFrame {
        if now_utc_ticks <= 0 {
            let eval_ticks = if now_utc_ticks == 0 {
                current_utc_dotnet_ticks()
            } else {
                now_utc_ticks.saturating_neg()
            };
            return self.progress_mirror.read().peek_ui_frame(eval_ticks);
        }
        if let Some(mut guard) = self.progress.try_lock() {
            let frame = guard.ui_frame(now_utc_ticks);
            let mirror_copy = *guard;
            drop(guard);
            if let Some(mut mirror) = self.progress_mirror.try_write() {
                *mirror = mirror_copy;
            }
            return frame;
        }
        self.progress_mirror.read().peek_ui_frame(now_utc_ticks)
    }

    /// Notifies `ProgressEngine` of an explicit user seek.
    pub fn seek_notify(&self, target_ticks: i64, now_utc_ticks: i64) {
        self.mutate_progress(|prog| {
            prog.notify_user_seek(target_ticks, None, now_utc_ticks);
        });
    }

    /// Changes the current pin policy without altering the selected source.
    pub fn set_keep_pinned(&self, enabled: bool) {
        self.pin.lock().keep_on_change = enabled;
    }

    /// Toggles pinning for `session_key` (`keep_on_change` preserves pin across track switches).
    #[must_use]
    pub fn toggle_pin(&self, session_key: &str, keep_on_change: bool) -> bool {
        let mut pin = self.pin.lock();
        let mut snapshot = self.snapshot.write();
        if !session_key.is_empty()
            && !snapshot.session_key.is_empty()
            && snapshot.session_key != session_key
        {
            return false;
        }
        let new_pinned = if session_key.is_empty() || pin.pinned_key.as_deref() == Some(session_key)
        {
            pin.pinned_key = None;
            false
        } else {
            pin.pinned_key = Some(session_key.to_owned());
            pin.keep_on_change = keep_on_change;
            true
        };
        snapshot.is_pinned = new_pinned;
        drop(snapshot);
        drop(pin);
        if !new_pinned {
            self.dirty.mark(super::smtc::DIRTY_SESSIONS);
        }
        new_pinned
    }

    /// Whether the transport worker should still dispatch queued user actions.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Activates the published media source, or navigates back on the tracked window.
    #[must_use]
    pub fn browser_tab_action(&self, action: BrowserTabAction) -> bool {
        #[cfg(all(windows, not(miri)))]
        if action == BrowserTabAction::Activate {
            let snapshot = self.snapshot.read().clone();
            return super::uia_com::activate_media_source(&snapshot);
        }
        self.uia.perform_browser_action(action)
    }

    /// Dispatches a WinRT SMTC transport command through the active SMTC worker channel.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the SMTC worker is stopped or the WinRT command fails.
    pub fn transport(&self, action: TransportAction, pos_ticks: i64) -> Result<bool, VnCoreError> {
        let key = self.snapshot.read().session_key.clone();
        self.transport_for(&key, action, pos_ticks)
    }

    /// Reject delayed actions when the displayed session has already changed.
    #[must_use]
    pub fn is_current_session(&self, key: &str) -> bool {
        self.snapshot.read().session_key == key
    }

    /// Dispatches a command for the session displayed when the user clicked.
    ///
    /// # Errors
    /// Returns the worker error if SMTC fails or times out.
    pub fn transport_for(
        &self,
        key: &str,
        action: TransportAction,
        pos_ticks: i64,
    ) -> Result<bool, VnCoreError> {
        if !self.is_current_session(key) {
            return Ok(false);
        }
        #[cfg(all(windows, not(miri)))]
        {
            match self.dispatch_smtc_command(key, action, pos_ticks)? {
                TransportOutcome::Handled(ok) => Ok(ok),
                TransportOutcome::SeekedToTimelineEdge { .. } => Ok(true),
                TransportOutcome::BrowserNavigateBack => self.handle_browser_navigate_back(key),
            }
        }
        #[cfg(not(all(windows, not(miri))))]
        {
            let _ = (action, pos_ticks);
            Ok(false)
        }
    }

    #[cfg(all(windows, not(miri)))]
    fn handle_browser_navigate_back(&self, key: &str) -> Result<bool, VnCoreError> {
        let snapshot = self.snapshot.read().clone();
        if snapshot.session_key != key {
            return Ok(false);
        }
        if super::uia_com::navigate_media_source_back(&snapshot, &self.uia) {
            return Ok(true);
        }
        let rewound = matches!(
            self.dispatch_smtc_command(key, TransportAction::Seek, 0)?,
            TransportOutcome::Handled(true)
        );
        if rewound && self.is_current_session(key) {
            self.commit_timeline_edge_seek(0, false);
        }
        Ok(rewound)
    }

    #[cfg(all(windows, not(miri)))]
    fn commit_timeline_edge_seek(&self, position_ticks: i64, to_end: bool) {
        let now_ticks = current_utc_dotnet_ticks();
        if to_end {
            let is_browser = self.snapshot.read().is_browser_session;
            if is_browser {
                // Re-poll after the 0.2s end-edge lead finishes so autoplay track transitions settle.
                self.reconcile.lock().edge_seek_poll_utc =
                    now_ticks.saturating_add(450 * (TICKS_PER_SECOND / 1000));
            }
            self.dirty.mark(
                super::smtc::DIRTY_MEDIA_PROPS
                    | super::smtc::DIRTY_PLAYBACK
                    | super::smtc::DIRTY_TIMELINE,
            );
            if is_browser {
                return;
            }
        }
        let effective_pos = if to_end {
            position_ticks.max(self.snapshot.read().duration_ticks)
        } else {
            0
        };
        self.mutate_progress(|prog| {
            prog.notify_user_seek(effective_pos, to_end.then_some(false), now_ticks);
        });
        let mut snap = self.snapshot.write();
        snap.position_ticks = effective_pos;
        if to_end {
            snap.is_playing = false;
        }
        let _ = self.queue.push(MediaEvent::SnapshotChanged {
            snapshot: snap.clone(),
        });
    }

    #[cfg(all(windows, not(miri)))]
    fn dispatch_smtc_command(
        &self,
        key: &str,
        action: TransportAction,
        pos_ticks: i64,
    ) -> Result<TransportOutcome, VnCoreError> {
        let tx = self
            .cmd_tx
            .lock()
            .as_ref()
            .cloned()
            .ok_or_else(|| VnCoreError::Failure("SMTC worker is not active".to_owned()))?;
        let (session_key, app_id, track) = {
            let guard = self.snapshot.read();
            if guard.session_key != key {
                return Ok(TransportOutcome::Handled(false));
            }
            (
                guard.session_key.clone(),
                guard.source_app_id.clone(),
                guard.track.clone(),
            )
        };
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        tx.send(SmtcCommand {
            preferred_session_key: (!session_key.is_empty()).then_some(session_key),
            preferred_app_id: (!app_id.is_empty()).then_some(app_id),
            preferred_track: (!track.is_empty()).then_some(track),
            action,
            position_ticks: pos_ticks,
            deadline,
            reply: reply_tx,
        })
        .map_err(|_| VnCoreError::Failure("SMTC worker channel closed".to_owned()))?;
        wait_transport(
            &reply_rx,
            deadline.saturating_duration_since(std::time::Instant::now()),
        )
    }

    #[cfg(all(windows, not(miri)))]
    async fn connect_smtc(&self) -> super::smtc::WinRtSmtcAdapter {
        let mut delay = 1;
        loop {
            let connect = super::smtc::WinRtSmtcAdapter::connect(Arc::clone(&self.dirty));
            if let Ok(Ok(adapter)) =
                tokio::time::timeout(std::time::Duration::from_secs(10), connect).await
            {
                return adapter;
            }
            if delay == 1 {
                use std::io::Write as _;
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "SMTC unavailable, retrying connection"
                );
            }
            tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
            delay = next_smtc_delay(delay);
        }
    }

    async fn run_event_loop(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) {
        #[cfg(all(windows, not(miri)))]
        {
            let mut adapter = tokio::select! {
                biased;
                _ = shutdown.changed() => return,
                adapter = self.connect_smtc() => adapter,
            };
            let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SmtcCommand>();
            {
                let mut commands = self.cmd_tx.lock();
                if *shutdown.borrow() {
                    return;
                }
                *commands = Some(cmd_tx.clone());
            }
            self.dirty.mark(super::smtc::DIRTY_SESSIONS);
            // Also interrupt a pending WinRT call inside session collection or dispatch.
            tokio::select! {
                biased;
                _ = shutdown.changed() => {}
                () = self.pump_smtc_loop(&mut adapter, &mut cmd_rx) => {}
            }
            let mut commands = self.cmd_tx.lock();
            if commands.as_ref().is_some_and(|tx| tx.same_channel(&cmd_tx)) {
                *commands = None;
            }
        }
        #[cfg(not(all(windows, not(miri))))]
        {
            let _ = shutdown.changed().await;
        }
    }

    #[cfg(all(windows, not(miri)))]
    fn clear_expired_poll_timers(&self, now_ticks: i64) {
        let mut rec = self.reconcile.lock();
        if rec.edge_seek_poll_utc > 0 && rec.edge_seek_poll_utc <= now_ticks {
            rec.edge_seek_poll_utc = 0;
        }
        if rec.timeline_pending_poll_utc > 0 && rec.timeline_pending_poll_utc <= now_ticks {
            rec.timeline_pending_poll_utc = 0;
        }
    }

    #[cfg(all(windows, not(miri)))]
    async fn pump_smtc_loop(
        &self,
        adapter: &mut super::smtc::WinRtSmtcAdapter,
        cmd_rx: &mut mpsc::UnboundedReceiver<SmtcCommand>,
    ) {
        loop {
            let dirty = self.dirty.take_all();
            if dirty != 0 {
                self.collect_and_reconcile(adapter, dirty & super::smtc::DIRTY_SESSIONS != 0)
                    .await;
            }
            let deadline = self.next_reconcile_deadline();
            tokio::select! {
                () = self.dirty.notified() => {}
                () = sleep_until_opt(deadline) => {
                    self.clear_expired_poll_timers(current_utc_dotnet_ticks());
                    self.collect_and_reconcile(adapter, false).await;
                }
                Some(cmd) = cmd_rx.recv() => {
                    self.handle_smtc_command(adapter, cmd).await;
                }
            }
        }
    }

    #[cfg(all(windows, not(miri)))]
    #[expect(
        clippy::too_many_lines,
        reason = "Keep command routing with its reconciliation decision"
    )]
    async fn handle_smtc_command(
        &self,
        adapter: &mut super::smtc::WinRtSmtcAdapter,
        cmd: SmtcCommand,
    ) {
        let hint = SessionHint {
            session_key: cmd.preferred_session_key.as_deref(),
            app_id: cmd.preferred_app_id.as_deref(),
            track: cmd.preferred_track.as_deref(),
        };
        if !self.is_current_session(hint.session_key.unwrap_or_default()) {
            let _ = cmd.reply.send(Ok(TransportOutcome::Handled(false)));
            return;
        }
        if std::time::Instant::now() >= cmd.deadline {
            let _ = cmd
                .reply
                .send(Err(VnCoreError::TimedOut("stale SMTC command")));
            return;
        }
        if cmd.action == TransportAction::Seek {
            self.seek_notify(cmd.position_ticks, current_utc_dotnet_ticks());
        }
        let outcome = tokio::time::timeout_at(
            cmd.deadline.into(),
            adapter.dispatch_transport(hint, cmd.action, cmd.position_ticks),
        )
        .await
        .map_err(|_| VnCoreError::TimedOut("SMTC command"));
        // Commit the optimistic edge on the same worker before another session can win.
        if let Ok(TransportOutcome::SeekedToTimelineEdge {
            position_ticks,
            to_end,
        }) = &outcome
        {
            self.commit_timeline_edge_seek(*position_ticks, *to_end);
        }
        self.dirty.mark(
            super::smtc::DIRTY_PLAYBACK
                | super::smtc::DIRTY_TIMELINE
                | super::smtc::DIRTY_MEDIA_PROPS,
        );
        let _ = cmd.reply.send(outcome);
    }

    #[cfg(all(windows, not(miri)))]
    fn next_reconcile_deadline(&self) -> Option<tokio::time::Instant> {
        let delay = compute_reconcile_delay(&self.reconcile.lock(), current_utc_dotnet_ticks())?;
        Some(tokio::time::Instant::now() + delay)
    }

    #[cfg(all(windows, not(miri)))]
    #[expect(
        clippy::too_many_lines,
        reason = "Use one session snapshot through scoring and selection"
    )]
    async fn collect_and_reconcile(
        &self,
        adapter: &mut super::smtc::WinRtSmtcAdapter,
        rebind: bool,
    ) {
        let Ok(sessions) = adapter.collect_sessions(rebind).await else {
            self.reconcile.lock().timeline_pending_poll_utc =
                current_utc_dotnet_ticks() + TICKS_PER_SECOND;
            return;
        };
        {
            let mut pin = self.pin.lock();
            if let Some(key) = &pin.pinned_key {
                if !adapter.has_binding(key) {
                    pin.pinned_key = None;
                    let mut snapshot = self.snapshot.write();
                    if snapshot.is_pinned {
                        snapshot.is_pinned = false;
                        let _ = self.queue.push(MediaEvent::SnapshotChanged {
                            snapshot: snapshot.clone(),
                        });
                    }
                } else if !sessions.iter().any(|s| &s.session_key == key) {
                    // A slow properties read must not transfer a pin to a different player.
                    self.reconcile.lock().timeline_pending_poll_utc =
                        current_utc_dotnet_ticks() + TICKS_PER_SECOND;
                    return;
                }
            }
        }
        let now_ticks = current_utc_dotnet_ticks();
        if sessions.is_empty() {
            self.uia.set_last_media_hwnd(0);
            self.handle_empty_sessions(now_ticks);
            return;
        }
        let mut windows = self.uia.scan_visible_windows();
        let mut sources = resolve_sources(&sessions, &windows);
        {
            let prev = self.snapshot.read();
            for (session, source) in sessions.iter().zip(&mut sources) {
                source.retain_platform(session, &prev);
            }
        }
        let Some(idx) = self.select_winning_session(&sessions, &sources, now_ticks) else {
            return;
        };
        let winner = &sessions[idx];
        let source = sources.swap_remove(idx);
        let shared = sessions.iter().any(|s| {
            s.session_key != winner.session_key
                && s.source_app_id.eq_ignore_ascii_case(&winner.source_app_id)
        });
        windows.retain(|w| {
            matches_source_process(&winner.source_app_id, &w.process_name)
                && (!shared || w.hwnd == source.hwnd && source.hwnd != 0)
        });
        let pids: Vec<_> = windows.iter().take(4).map(|w| w.pid).collect();
        self.uia.set_watched_pids(&pids);
        self.uia.set_last_media_hwnd(source.hwnd);
        self.publish_winner(winner, source, &windows, now_ticks);
    }

    #[cfg(all(windows, not(miri)))]
    fn select_winning_session(
        &self,
        sessions: &[SmtcRawSession],
        sources: &[ResolvedSource],
        now_ticks: i64,
    ) -> Option<usize> {
        let pinned_key = self.pin.lock().pinned_key.clone();
        let mut rec = self.reconcile.lock();
        if let Some(pk) = pinned_key {
            let index = sessions.iter().position(|s| s.session_key == pk)?;
            update_session_timings(&mut rec, sessions, now_ticks);
            rec.current_session_key = pk;
            rec.clear_transient_timers();
            return Some(index);
        }
        select_winning_idx(&mut rec, sessions, sources, now_ticks)
    }

    #[cfg(all(windows, not(miri)))]
    fn handle_empty_sessions(&self, now_ticks: i64) {
        let mut rec = self.reconcile.lock();
        let (hold, started) = eval_transient_session_gap(&SessionGapEvalInput {
            has_resolved_session: false,
            has_stable_track: !rec.last_stable_track.is_empty(),
            last_source: &rec.last_stable_source,
            gap_started_utc_ticks: rec.gap_started_utc,
            now_utc_ticks: now_ticks,
        });
        rec.gap_started_utc = started;
        if hold {
            return;
        }
        rec.clear_transient_timers();
        rec.current_session_key.clear();
        rec.spotify_sync_since = None;
        rec.spotify_provisional_start = None;
        rec.track_clock_wait_since = None;
        rec.last_stable_track.clear();
        rec.missing_duration_since_utc = None;
        drop(rec);
        self.mutate_progress(ProgressEngine::reset);
        let mut snap = self.snapshot.write();
        if !snap.track.is_empty() {
            *snap = MediaSnapshot::default();
            let _ = self.queue.push(MediaEvent::SnapshotChanged {
                snapshot: snap.clone(),
            });
        }
    }

    #[cfg(all(test, windows, not(miri)))]
    fn apply_winner_snapshot(
        &self,
        winner: &SmtcRawSession,
        windows: &[VisibleWindowInfo],
        now_ticks: i64,
    ) {
        let mut source = resolve_source(winner, &[], windows);
        source.retain_platform(winner, &self.snapshot.read());
        self.publish_winner(winner, source, windows, now_ticks);
    }

    #[cfg(all(windows, not(miri)))]
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Publish all fields from one winner and window snapshot"
    )]
    fn publish_winner(
        &self,
        winner: &SmtcRawSession,
        source: ResolvedSource,
        windows: &[VisibleWindowInfo],
        now_ticks: i64,
    ) {
        let ResolvedSource {
            platform: mut plat,
            title: clean_title,
            ambiguous,
            hwnd,
        } = source;
        let clean_artist = winner.artist.trim().to_owned();
        if is_junk_title(&clean_title, &clean_artist) {
            self.reconcile.lock().clear_transient_timers();
            return;
        }
        // Autoplay can advance to a different artist on the original artist page.
        if plat == MediaPlatform::Browser {
            let same_page = {
                let rec = self.reconcile.lock();
                !rec.tidal_page.is_empty() && windows.iter().any(|w| w.title == rec.tidal_page)
            };
            let prev = self.snapshot.read();
            if prev.session_key == winner.session_key
                && MediaPlatform::parse(&prev.media_source) == MediaPlatform::Tidal
                && same_page
                && !ambiguous
                && is_tidal_preview_duration(prev.duration_ticks)
                && is_tidal_preview_duration(winner.duration_ticks)
            {
                plat = MediaPlatform::Tidal;
            }
        }
        let (yt_id, music_url) =
            self.resolve_youtube_video_id(winner, (plat, &clean_title), windows, ambiguous);
        if music_url {
            plat = MediaPlatform::YouTubeMusic;
        }
        let ad_ref = AdWinnerRef {
            raw: winner,
            plat,
            clean_title: &clean_title,
        };
        if self.should_quarantine_youtube_ad(&ad_ref, windows, now_ticks) {
            return;
        }
        let (track_changed, same_session_switch) =
            self.session_transition_flags(winner, &clean_title, &clean_artist, &yt_id);
        let mut reset_stale_clock = same_session_switch;
        let provisional_start;
        {
            let mut rec = self.reconcile.lock();
            let tidal_preview =
                plat == MediaPlatform::Tidal && is_tidal_preview_duration(winner.duration_ticks);
            let old_tidal_clock = tidal_preview
                && rec.tidal_stamp > 0
                && winner.last_updated_utc_ticks == rec.tidal_stamp;
            let spotify = is_playing_spotify_desktop(winner, plat);
            let early_spotify_clock = spotify
                && !track_changed
                && winner.last_updated_utc_ticks > rec.last_winner_stamp
                && winner.position_ticks < rec.last_winner_position
                && rec.spotify_provisional_start.is_none()
                && {
                    let progress = self.progress_mirror.read();
                    progress.seeking_position_ticks().is_none()
                        && winner.duration_ticks != progress.peek_ui_frame(now_ticks).duration_ticks
                };
            let repeated_spotify_clock = spotify
                && rec.last_winner_stamp > 0
                && winner.last_updated_utc_ticks == rec.last_winner_stamp
                && winner.position_ticks > 5 * TICKS_PER_SECOND
                && winner.position_ticks == rec.last_winner_position;
            if track_changed || !repeated_spotify_clock {
                rec.spotify_provisional_start = None;
            }
            if (same_session_switch && (old_tidal_clock || repeated_spotify_clock))
                || early_spotify_clock
            {
                let since = *rec.track_clock_wait_since.get_or_insert(now_ticks);
                let retry = TICKS_PER_SECOND / 10;
                let wait = if repeated_spotify_clock {
                    retry
                } else {
                    TICKS_PER_SECOND
                };
                if now_ticks.saturating_sub(since) < wait {
                    rec.timeline_pending_poll_utc = now_ticks.saturating_add(retry);
                    return;
                }
                if repeated_spotify_clock {
                    rec.spotify_provisional_start = Some(since);
                }
            }
            provisional_start = rec.spotify_provisional_start;
            if tidal_preview {
                if !same_session_switch || !old_tidal_clock {
                    // A new clip stamp can predate the metadata notification by several seconds.
                    reset_stale_clock = false;
                }
                if track_changed && !same_session_switch {
                    rec.tidal_page.clear();
                }
                if let Some(page) = windows.iter().find(|w| {
                    !ambiguous
                        && w.hwnd == hwnd
                        && matches_tidal_page(&w.title, &winner.artist, &winner.album)
                }) {
                    rec.tidal_page.clone_from(&page.title);
                }
                rec.tidal_stamp = winner.last_updated_utc_ticks;
            } else {
                rec.tidal_page.clear();
                rec.tidal_stamp = 0;
            }
            rec.track_clock_wait_since = None;
            // Chromium can publish the new playback clock seconds before the song metadata.
            if plat == MediaPlatform::YouTubeMusic
                && rec.last_winner_stamp > 0
                && winner.last_updated_utc_ticks > rec.last_winner_stamp
            {
                reset_stale_clock = false;
            }
        }
        let (is_indeterminate, is_timeline_pending) =
            self.classify_and_init_sync(winner, (plat, &clean_title, track_changed), now_ticks);
        let mut progress = build_progress_snapshot(winner, plat, is_indeterminate);
        if let Some(start) = provisional_start {
            progress.position_ticks = now_ticks.saturating_sub(start);
            progress.timestamp_utc_ticks = 0;
        }
        let solved_pos = self.sync_progress_for_winner(
            progress,
            (plat, track_changed, reset_stale_clock),
            now_ticks,
        );
        let is_pinned = self.update_pin_on_winner(winner, same_session_switch);
        let is_pip = source_has_pip(&winner.source_app_id, windows);
        let mut snap = build_winner_snapshot(
            winner,
            plat,
            (clean_title, clean_artist, yt_id),
            ((is_pinned, is_pip), (is_indeterminate, is_timeline_pending)),
        );
        snap.position_ticks = solved_pos;
        self.publish_snapshot_if_changed(snap, now_ticks);
    }

    #[cfg(all(windows, not(miri)))]
    #[expect(
        clippy::too_many_arguments,
        reason = "Compare identity fields against one snapshot lock"
    )]
    fn session_transition_flags(
        &self,
        winner: &SmtcRawSession,
        clean_title: &str,
        clean_artist: &str,
        video_id: &str,
    ) -> (bool, bool) {
        let prev = self.snapshot.read();
        let same_session = prev.session_key == winner.session_key;
        let track_changed = !prev.session_key.is_empty()
            && (!same_session
                || prev.track != clean_title
                || prev.artist != clean_artist
                || prev.recording_changed(&winner.album, video_id));
        (track_changed, track_changed && same_session)
    }

    #[cfg(all(windows, not(miri)))]
    fn sync_progress_for_winner(
        &self,
        mut ps: ProgressSnapshot,
        (plat, track_changed, reset_stale_clock): (MediaPlatform, bool, bool),
        now_ticks: i64,
    ) -> i64 {
        if reset_stale_clock
            && ps.is_youtube
            && ps.timestamp_utc_ticks > 0
            && ps.timestamp_utc_ticks < now_ticks.saturating_sub(2 * TICKS_PER_SECOND)
        {
            ps.position_ticks = 0;
            ps.timestamp_utc_ticks = now_ticks;
        }
        self.mutate_progress(|prog| {
            if track_changed {
                prog.reset();
            }
            prog.on_platform_snapshot(ps, now_ticks, plat);
            (!track_changed)
                .then(|| prog.seeking_position_ticks())
                .flatten()
                .filter(|&pos| pos > ps.position_ticks)
                .unwrap_or_else(|| prog.current_position_ticks(now_ticks))
        })
    }

    #[cfg(all(windows, not(miri)))]
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep ambiguity separate from window and track context"
    )]
    fn resolve_youtube_video_id(
        &self,
        winner: &SmtcRawSession,
        (plat, clean_title): (MediaPlatform, &str),
        windows: &[VisibleWindowInfo],
        ambiguous: bool,
    ) -> (String, bool) {
        if !plat.is_youtube() && plat != MediaPlatform::Browser {
            return (String::new(), false);
        }
        if let Some(link) =
            youtube_link_for(plat, &winner.album).or_else(|| youtube_link_for(plat, &winner.title))
        {
            return link;
        }
        if ambiguous || !self.browser_url_inspection_enabled() {
            return (String::new(), false);
        }
        let artist = winner.artist.trim();
        {
            let rec = self.reconcile.lock();
            if let Some(id) = rec.cached_video_id(&winner.session_key, clean_title, artist)
                && winner.album == rec.last_url_album
                && winner.media_props_seq == rec.last_url_revision
                && (plat == MediaPlatform::Browser
                    || rec.last_url_is_music == (plat == MediaPlatform::YouTubeMusic))
            {
                return (id.to_owned(), rec.last_url_is_music);
            }
        }
        let found = find_youtube_link(windows, clean_title, artist, plat).unwrap_or_default();
        let mut rec = self.reconcile.lock();
        rec.last_url_key.clone_from(&winner.session_key);
        clean_title.clone_into(&mut rec.last_url_title);
        artist.clone_into(&mut rec.last_url_artist);
        rec.last_url_album.clone_from(&winner.album);
        rec.last_url_revision = winner.media_props_seq;
        rec.last_youtube_id.clone_from(&found.0);
        rec.last_url_is_music = found.1;
        found
    }

    #[cfg(all(windows, not(miri)))]
    fn classify_missing_duration(
        rec: &mut ReconcileState,
        plat: MediaPlatform,
        now_ticks: i64,
    ) -> (bool, bool) {
        const TIMELINE_PENDING_WINDOW_TICKS: i64 = 6 * TICKS_PER_SECOND;
        const NON_LIVE_PENDING_MAX_TICKS: i64 = 15 * TICKS_PER_SECOND;
        rec.classifier.reset();
        // SMTC can drop the duration before it publishes the next video's title.
        let since = *rec.missing_duration_since_utc.get_or_insert(now_ticks);
        let can_be_live = can_platform_be_live(plat);
        let window = if can_be_live {
            TIMELINE_PENDING_WINDOW_TICKS
        } else {
            NON_LIVE_PENDING_MAX_TICKS
        };
        rec.timeline_pending_poll_utc = next_timeline_pending_poll_utc(now_ticks, since, window);
        (true, !can_be_live || rec.timeline_pending_poll_utc > 0)
    }

    #[cfg(all(windows, not(miri)))]
    fn classify_and_init_sync(
        &self,
        winner: &SmtcRawSession,
        (plat, clean_title, track_changed): (MediaPlatform, &str, bool),
        now_ticks: i64,
    ) -> (bool, bool) {
        let mut rec = self.reconcile.lock();
        let spotify = is_playing_spotify_desktop(winner, plat);
        let spotify_switch = track_changed && spotify;
        if rec.startup_sync_until_utc == 0 || spotify_switch {
            rec.startup_sync_until_utc = now_ticks.saturating_add(5 * TICKS_PER_SECOND);
        }
        if track_changed {
            rec.missing_duration_since_utc = None;
            rec.edge_seek_poll_utc = 0;
            rec.spotify_sync_since = spotify_switch.then_some(now_ticks);
        } else if !spotify
            || now_ticks >= rec.startup_sync_until_utc
            || (winner.last_updated_utc_ticks > rec.last_winner_stamp
                && winner.position_ticks > rec.last_winner_position)
        {
            rec.spotify_sync_since = None;
        }
        rec.last_winner_stamp = winner.last_updated_utc_ticks;
        rec.last_winner_position = winner.position_ticks;
        if !MediaTimelinePolicy::has_finite_duration(winner.duration_ticks) {
            return Self::classify_missing_duration(&mut rec, plat, now_ticks);
        }
        rec.missing_duration_since_utc = None;
        rec.timeline_pending_poll_utc = rec.spotify_sync_since.map_or(0, |since| {
            next_timeline_pending_poll_utc(now_ticks, since, 5 * TICKS_PER_SECOND)
        });
        if !can_platform_be_live(plat) {
            rec.classifier.reset();
            return (false, false);
        }
        let identity = format!("{}|{}", winner.session_key, clean_title);
        let classified_live = rec.classifier.classify(
            &identity,
            (
                ticks_to_secs(winner.duration_ticks),
                ticks_to_secs(winner.seek_start_ticks),
                ticks_to_secs(now_ticks),
                winner.is_playing,
            ),
        );
        (classified_live, false)
    }

    #[cfg(all(windows, not(miri)))]
    fn publish_snapshot_if_changed(&self, snap: MediaSnapshot, now_ticks: i64) {
        let sync_until = self.reconcile.lock().startup_sync_until_utc;
        let prev = self.snapshot.read();
        let should_pub = evaluate_should_publish(&MediaPublishInputs {
            force_refresh: prev.track.is_empty() && !snap.track.is_empty(),
            metadata_changed: snapshot_metadata_changed(&prev, &snap),
            thumbnail_changed: (prev.has_thumbnail, prev.media_props_seq)
                != (snap.has_thumbnail, snap.media_props_seq),
            playback_changed: prev.is_playing != snap.is_playing,
            timeline_changed: prev.duration_ticks != snap.duration_ticks,
            source_changed: prev.media_source != snap.media_source,
            seek_capability_changed: prev.is_seek_enabled != snap.is_seek_enabled,
            pip_changed: prev.is_picture_in_picture != snap.is_picture_in_picture,
            throttle_changed: false,
            is_throttled: false,
            is_playing: snap.is_playing,
            position_ticks: snap.position_ticks,
            last_position_ticks: prev.position_ticks,
            duration_ticks: snap.duration_ticks,
            now_utc_ticks: now_ticks,
            startup_sync_until_utc_ticks: sync_until,
        });
        drop(prev);
        if should_pub {
            *self.snapshot.write() = snap.clone();
            let _ = self
                .queue
                .push(MediaEvent::SnapshotChanged { snapshot: snap });
        }
    }

    #[cfg(all(windows, not(miri)))]
    fn should_quarantine_youtube_ad(
        &self,
        target: &AdWinnerRef<'_>,
        windows: &[VisibleWindowInfo],
        now_ticks: i64,
    ) -> bool {
        let is_browser = matches!(target.plat, MediaPlatform::Browser | MediaPlatform::YouTube);
        let (has_yt_win, matches_yt) = detect_yt_windows(windows, target.clean_title);
        let mut rec = self.reconcile.lock();
        rec.gap_started_utc = 0;
        let decision = eval_likely_youtube_ad(&YouTubeAdEvalInputs {
            is_browser_session: is_browser,
            has_stable_track: !rec.last_stable_track.is_empty(),
            last_source: &rec.last_stable_source,
            last_session_key: &rec.last_stable_session_key,
            current_session_key: &target.raw.session_key,
            current_track: target.clean_title,
            current_duration_ticks: target.raw.duration_ticks,
            has_youtube_window: has_yt_win,
            current_track_matches_youtube_window: matches_yt,
            transition_started_utc_ticks: rec.ad_transition_started_utc,
            now_utc_ticks: now_ticks,
        });
        if decision.should_hold {
            rec.ad_transition_started_utc = decision.transition_started_utc_ticks;
            return true;
        }
        rec.ad_transition_started_utc = 0;
        rec.last_stable_track.clear();
        rec.last_stable_track.push_str(target.clean_title);
        rec.last_stable_source.clear();
        rec.last_stable_source
            .push_str(target.plat.to_display_string());
        rec.last_stable_session_key
            .clone_from(&target.raw.session_key);
        false
    }

    #[cfg(all(windows, not(miri)))]
    fn update_pin_on_winner(&self, winner: &SmtcRawSession, same_session_switch: bool) -> bool {
        let mut pin = self.pin.lock();
        if pin.pinned_key.as_deref() == Some(winner.session_key.as_str())
            && !pin.keep_on_change
            && same_session_switch
        {
            pin.pinned_key = None;
        }
        pin.pinned_key.as_deref() == Some(winner.session_key.as_str())
    }
}

#[cfg(all(windows, not(miri)))]
fn next_timeline_pending_poll_utc(
    now_ticks: i64,
    missing_since_utc: i64,
    max_window_ticks: i64,
) -> i64 {
    let deadline = missing_since_utc.saturating_add(max_window_ticks);
    if now_ticks >= deadline {
        return 0;
    }
    let elapsed = now_ticks.saturating_sub(missing_since_utc).max(0);
    let interval = get_awaiting_metadata_poll_interval_ticks(elapsed);
    now_ticks.saturating_add(interval).min(deadline)
}

#[cfg(all(windows, not(miri)))]
fn compute_reconcile_delay(rec: &ReconcileState, now_utc: i64) -> Option<std::time::Duration> {
    const MIN_EXPIRED_BACKOFF: std::time::Duration = std::time::Duration::from_millis(100);
    let mut earliest_utc: Option<i64> = None;
    let mut consider = |utc: i64| {
        earliest_utc = Some(earliest_utc.map_or(utc, |cur| cur.min(utc)));
    };
    if rec.gap_started_utc > 0 {
        consider(rec.gap_started_utc.saturating_add(2 * TICKS_PER_SECOND));
    }
    if rec.ad_transition_started_utc > 0 {
        consider(
            rec.ad_transition_started_utc
                .saturating_add(45 * TICKS_PER_SECOND),
        );
    }
    if !rec.pending_best_key.is_empty() && rec.pending_started_utc > 0 && rec.pending_hold_ticks > 0
    {
        consider(
            rec.pending_started_utc
                .saturating_add(rec.pending_hold_ticks),
        );
    }
    if rec.timeline_pending_poll_utc > 0 {
        consider(rec.timeline_pending_poll_utc);
    }
    if rec.edge_seek_poll_utc > 0 {
        consider(rec.edge_seek_poll_utc);
    }
    let due_utc = earliest_utc?;
    if due_utc <= now_utc {
        return Some(MIN_EXPIRED_BACKOFF);
    }
    let rem_ms = u64::try_from((due_utc - now_utc) / 10_000).unwrap_or(0);
    Some(std::time::Duration::from_millis(rem_ms.saturating_add(25)))
}

#[cfg(all(windows, not(miri)))]
async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(all(windows, not(miri)))]
struct ResolvedSource {
    platform: MediaPlatform,
    title: String,
    hwnd: isize,
    ambiguous: bool,
}

#[cfg(all(windows, not(miri)))]
impl ResolvedSource {
    fn retain_platform(&mut self, session: &SmtcRawSession, prev: &MediaSnapshot) {
        let previous = MediaPlatform::parse(&prev.media_source);
        if self.platform == MediaPlatform::Browser
            && prev.session_key == session.session_key
            && prev.track == self.title
            && prev.artist == session.artist.trim()
            && !prev.recording_changed(&session.album, "")
            && matches!(previous, MediaPlatform::Tidal | MediaPlatform::YouTubeMusic)
        {
            self.platform = previous;
        }
    }
}

#[cfg(all(windows, not(miri)))]
fn resolve_sources(
    sessions: &[SmtcRawSession],
    windows: &[VisibleWindowInfo],
) -> Vec<ResolvedSource> {
    sessions
        .iter()
        .map(|s| resolve_source(s, sessions, windows))
        .collect()
}

#[cfg(all(windows, not(miri)))]
fn window_rank(session: &SmtcRawSession, caption: &str) -> u8 {
    let rank = caption_rank(&session.title, &session.artist, caption);
    if rank > 0 {
        return rank + 1;
    }
    u8::from(matches_tidal_page(caption, &session.artist, &session.album))
}

#[cfg(all(windows, not(miri)))]
#[expect(
    clippy::too_many_lines,
    reason = "Keep source precedence visible in one decision tree"
)]
fn resolve_source(
    session: &SmtcRawSession,
    sessions: &[SmtcRawSession],
    windows: &[VisibleWindowInfo],
) -> ResolvedSource {
    let mut title = session.title.trim().to_owned();
    let mut platform = classify_app_id(&session.source_app_id).platform;
    let generic = matches!(platform, MediaPlatform::Browser | MediaPlatform::Unknown);
    if generic {
        let metadata =
            detect_platform_from_metadata(&title, session.artist.trim(), session.album.trim());
        if let Some((_, music)) =
            youtube_video_link(&session.album).or_else(|| youtube_video_link(&title))
        {
            platform = if music {
                MediaPlatform::YouTubeMusic
            } else {
                MediaPlatform::YouTube
            };
        } else if metadata != MediaPlatform::Unknown {
            platform = metadata;
        }
    }
    let peers: Vec<_> = sessions
        .iter()
        .filter(|s| {
            s.session_key != session.session_key
                && s.source_app_id.eq_ignore_ascii_case(&session.source_app_id)
        })
        .collect();
    let lower = title.to_lowercase();
    let norm = normalize_for_loose_match(&lower);
    let mut ambiguous = peers
        .iter()
        .any(|s| normalize_for_loose_match(&s.title) == norm);
    let mut candidates = Vec::new();
    for window in windows {
        if !matches_source_process(&session.source_app_id, &window.process_name) {
            continue;
        }
        let rank = window_rank(session, &window.title);
        if rank == 0 {
            continue;
        }
        if peers
            .iter()
            .any(|peer| window_rank(peer, &window.title) >= rank)
        {
            ambiguous = true;
            continue;
        }
        let detected = detect_from_window_title(&WindowTitleDetectInput {
            win_title: &window.title,
            track_lower: &lower,
            track_norm: &norm,
            has_track: !title.is_empty(),
            cur_track: &title,
        });
        let (candidate, better) = if rank == 1 {
            (MediaPlatform::Tidal, None)
        } else if let Some(found) = detected {
            found
        } else if generic {
            continue;
        } else {
            (platform, None)
        };
        if !matches!(platform, MediaPlatform::Browser | MediaPlatform::Unknown)
            && platform != candidate
        {
            continue;
        }
        candidates.push((rank, window.hwnd, candidate, better));
    }
    let mut hwnd = 0;
    if let Some(index) = unique_media_tab(candidates.iter().map(|c| c.0)) {
        let (_, handle, candidate, better) = candidates.swap_remove(index);
        hwnd = handle;
        platform = candidate;
        if generic
            && platform != MediaPlatform::YouTubeMusic
            && let Some(better) = better
        {
            title = better;
        }
    } else if !candidates.is_empty() {
        ambiguous = true;
    }
    if platform == MediaPlatform::YouTubeMusic {
        for suffix in [" | YouTube Music", " - YouTube Music", " – YouTube Music"] {
            if let Some(song) = title.strip_suffix(suffix) {
                title.truncate(song.len());
                break;
            }
        }
    }
    ResolvedSource {
        platform,
        title,
        hwnd,
        ambiguous,
    }
}

#[cfg(all(windows, not(miri)))]
const fn can_platform_be_live(plat: MediaPlatform) -> bool {
    plat.is_youtube() || matches!(plat, MediaPlatform::Browser | MediaPlatform::Twitch)
}

#[cfg(all(windows, not(miri)))]
fn select_winning_idx(
    rec: &mut ReconcileState,
    sessions: &[SmtcRawSession],
    sources: &[ResolvedSource],
    now_ticks: i64,
) -> Option<usize> {
    let advances = update_session_timings(rec, sessions, now_ticks);
    let has_playing = sessions.iter().any(|s| s.is_playing);
    let dedicated_playing = sessions
        .iter()
        .zip(sources)
        .any(|(s, source)| s.is_playing && source.platform.is_dedicated_music());
    let best_idx = (0..sessions.len())
        .filter(|&i| !has_playing || sessions[i].is_playing)
        .max_by_key(|&i| {
            let session = &sessions[i];
            let score = score_with_state(
                rec,
                session,
                sources[i].platform,
                advances[i],
                (dedicated_playing, now_ticks),
            );
            (
                score,
                session.session_key == rec.current_session_key,
                session.is_os_current,
                &session.session_key,
            )
        })?;
    Some(apply_switch_hysteresis_idx(
        rec, sessions, sources, best_idx, now_ticks,
    ))
}

#[cfg(all(windows, not(miri)))]
#[expect(
    clippy::too_many_lines,
    reason = "Update timings under one record borrow"
)]
fn update_session_timings(
    rec: &mut ReconcileState,
    sessions: &[SmtcRawSession],
    now_ticks: i64,
) -> Vec<(TimelineAdvanceResult, bool)> {
    let mut advances = Vec::with_capacity(sessions.len());
    let mut started = None;
    let mut simultaneous = false;
    for s in sessions {
        rec.store.set_playing_state(&s.session_key, s.is_playing);
        let (adv, recently) = if s.is_playing && s.duration_ticks > 0 {
            let res =
                rec.store
                    .record_timeline_position(&s.session_key, s.position_ticks, now_ticks);
            let rec_ok = res == TimelineAdvanceResult::Advanced
                || rec
                    .store
                    .is_recently_advancing(&s.session_key, now_ticks, 6 * TICKS_PER_SECOND);
            (res, rec_ok)
        } else {
            (TimelineAdvanceResult::Indeterminate, false)
        };
        advances.push((adv, recently));
        let entry = rec.timings.entry(s.session_key.clone()).or_default();
        if s.is_playing {
            if !entry.was_playing {
                entry.play_started_utc = now_ticks;
                simultaneous |= started.is_some();
                started = Some(&s.session_key);
            }
            entry.last_playing_utc = now_ticks;
        }
        entry.was_playing = s.is_playing;
    }
    if let Some(key) = started {
        if simultaneous {
            rec.latest_playing_session_key.clear();
            rec.latest_playing_started_utc = 0;
        } else {
            rec.latest_playing_session_key.clone_from(key);
            rec.latest_playing_started_utc = now_ticks;
        }
    }
    rec.timings
        .retain(|key, _| sessions.iter().any(|s| s.session_key == *key));
    advances
}

#[cfg(all(windows, not(miri)))]
struct AdWinnerRef<'a> {
    raw: &'a SmtcRawSession,
    plat: MediaPlatform,
    clean_title: &'a str,
}

#[cfg(all(windows, not(miri)))]
#[allow(
    clippy::cast_precision_loss,
    reason = "Track tick intervals fit cleanly inside f64 53-bit mantissa"
)]
fn ticks_to_secs(ticks: i64) -> f64 {
    (ticks as f64) / (TICKS_PER_SECOND as f64)
}

#[cfg(all(windows, not(miri)))]
fn age_ticks_secs(now_ticks: i64, then_ticks: i64) -> Option<f64> {
    (then_ticks > 0 && now_ticks >= then_ticks).then(|| ticks_to_secs(now_ticks - then_ticks))
}

#[cfg(all(windows, not(miri)))]
#[expect(
    clippy::too_many_arguments,
    reason = "Keep timeline evidence separate from platform and session"
)]
fn score_with_state(
    rec: &ReconcileState,
    s: &SmtcRawSession,
    plat: MediaPlatform,
    (adv, recent_adv): (TimelineAdvanceResult, bool),
    flags: (bool, i64),
) -> i32 {
    let (dedicated_playing, now_ticks) = flags;
    let timing = rec.timings.get(&s.session_key).copied().unwrap_or_default();
    let artist_trimmed = s.artist.trim();
    let latest_age = (rec.latest_playing_session_key == s.session_key)
        .then(|| age_ticks_secs(now_ticks, rec.latest_playing_started_utc))
        .flatten();
    let has_valid_tl = s.is_playing && s.duration_ticks > 0;
    let timeline_boost = has_valid_tl && (adv == TimelineAdvanceResult::Advanced || recent_adv);
    let timeline_penalty = has_valid_tl && adv == TimelineAdvanceResult::Stalled && !timeline_boost;
    score_session(&SessionScoreInputs {
        has_title: !s.title.trim().is_empty(),
        has_artist: !artist_trimmed.is_empty(),
        has_thumbnail: s.has_thumbnail,
        artist_is_non_generic: !artist_trimmed.is_empty()
            && !is_generic_platform_name(artist_trimmed),
        is_spotify: plat == MediaPlatform::Spotify,
        is_music: plat.is_dedicated_music(),
        is_youtube: plat == MediaPlatform::YouTube,
        is_browser: plat == MediaPlatform::Browser,
        is_os_current: s.is_os_current,
        dedicated_music_app_playing: dedicated_playing,
        is_active: s.is_playing,
        play_start_age_seconds: age_ticks_secs(now_ticks, timing.play_started_utc),
        latest_playing_age_seconds: latest_age,
        last_playing_idle_seconds: (!s.is_playing)
            .then(|| age_ticks_secs(now_ticks, timing.last_playing_utc))
            .flatten(),
        timeline_age_seconds: age_ticks_secs(now_ticks, s.last_updated_utc_ticks),
        timeline_boost,
        timeline_penalty,
    })
}

#[cfg(all(windows, not(miri)))]
#[expect(
    clippy::too_many_arguments,
    reason = "Borrow parallel session and source slices without copying"
)]
fn apply_switch_hysteresis_idx(
    rec: &mut ReconcileState,
    sessions: &[SmtcRawSession],
    sources: &[ResolvedSource],
    best_idx: usize,
    now_ticks: i64,
) -> usize {
    let best = &sessions[best_idx];
    if rec.current_session_key.is_empty() || rec.current_session_key == best.session_key {
        rec.current_session_key.clone_from(&best.session_key);
        rec.clear_pending_switch();
        return best_idx;
    }
    let Some((curr_idx, curr)) = sessions
        .iter()
        .enumerate()
        .find(|(_, s)| s.session_key == rec.current_session_key)
    else {
        rec.current_session_key.clone_from(&best.session_key);
        rec.clear_pending_switch();
        return best_idx;
    };
    if eval_switch_hold(rec, curr, sources[curr_idx].platform, best, now_ticks) {
        return curr_idx;
    }
    rec.current_session_key.clone_from(&best.session_key);
    rec.clear_pending_switch();
    best_idx
}

#[cfg(all(windows, not(miri)))]
fn source_has_pip(source_app_id: &str, windows: &[VisibleWindowInfo]) -> bool {
    windows.iter().any(|window| {
        is_pip_title(&window.title) && matches_source_process(source_app_id, &window.process_name)
    })
}

#[cfg(all(windows, not(miri)))]
fn detect_yt_windows(windows: &[VisibleWindowInfo], clean_title: &str) -> (bool, bool) {
    let has_yt = windows
        .iter()
        .any(|w| w.title.to_ascii_lowercase().contains("youtube"));
    let matches_yt = windows.iter().any(|w| {
        w.title.to_ascii_lowercase().contains("youtube")
            && is_track_compatible_with_window_title(clean_title, &w.title)
    });
    (has_yt, matches_yt)
}

#[cfg(all(windows, not(miri)))]
#[expect(
    clippy::too_many_arguments,
    reason = "Compare both candidates against one timestamp"
)]
fn eval_switch_hold(
    rec: &mut ReconcileState,
    curr: &SmtcRawSession,
    curr_plat: MediaPlatform,
    best: &SmtcRawSession,
    now_ticks: i64,
) -> bool {
    let current_is_premium = curr_plat.is_dedicated_music();
    if rec.pending_best_key != best.session_key {
        rec.pending_best_key.clone_from(&best.session_key);
        rec.pending_started_utc = now_ticks;
    }
    rec.pending_hold_ticks = if current_is_premium { 40 } else { 15 } * (TICKS_PER_SECOND / 10);
    let elapsed_secs = ticks_to_secs((now_ticks - rec.pending_started_utc).max(0));
    let best_recent_play = rec.latest_playing_session_key == best.session_key
        && rec.latest_playing_started_utc > 0
        && (now_ticks - rec.latest_playing_started_utc) < 8 * TICKS_PER_SECOND;
    let best_tl_age = age_ticks_secs(now_ticks, best.last_updated_utc_ticks);
    let curr_tl_age = age_ticks_secs(now_ticks, curr.last_updated_utc_ticks);
    let fresh_tl = best.duration_ticks > 0
        && best_tl_age.is_some_and(|b| {
            b < 2.0 && (!curr.is_playing || curr_tl_age.is_some_and(|c| c - b > 3.0))
        });
    should_hold_current_session(&SessionSwitchInputs {
        current_is_premium,
        best_is_os_current: best.is_os_current,
        best_is_recent_latest_playback: best_recent_play,
        current_still_playing: curr.is_playing,
        best_has_fresh_timeline: fresh_tl,
        pending_elapsed_seconds: elapsed_secs,
    })
}

#[cfg(all(windows, not(miri)))]
fn is_playing_spotify_desktop(winner: &SmtcRawSession, plat: MediaPlatform) -> bool {
    plat == MediaPlatform::Spotify && winner.is_playing && !is_browser_app(&winner.source_app_id)
}

#[cfg(all(windows, not(miri)))]
fn build_progress_snapshot(
    winner: &SmtcRawSession,
    plat: MediaPlatform,
    is_live: bool,
) -> ProgressSnapshot {
    let is_web_timeline = is_browser_app(&winner.source_app_id) || plat.uses_web_timeline();
    ProgressSnapshot {
        position_ticks: winner.position_ticks,
        duration_ticks: winner.duration_ticks,
        is_playing: winner.is_playing,
        is_youtube: is_web_timeline,
        playback_rate: winner.playback_rate,
        is_seek_enabled: winner.is_seek_enabled,
        is_indeterminate: winner.duration_ticks <= 0 || is_live,
        timestamp_utc_ticks: winner.last_updated_utc_ticks,
        sequence_number: 0,
    }
}

#[cfg(all(windows, not(miri)))]
fn build_winner_snapshot(
    winner: &SmtcRawSession,
    plat: MediaPlatform,
    (track, artist, youtube_video_id): (String, String, String),
    ((is_pinned, is_picture_in_picture), (is_indeterminate, is_timeline_pending)): (
        (bool, bool),
        (bool, bool),
    ),
) -> MediaSnapshot {
    let is_yt_or_browser = plat.is_youtube() || plat == MediaPlatform::Browser;
    let is_browser_session =
        is_browser_app(&winner.source_app_id) || plat == MediaPlatform::Browser;
    let playback_rate = normalize_playback_rate(winner.playback_rate, is_yt_or_browser);
    let is_metadata_pending = track.trim().is_empty() && artist.trim().is_empty();
    MediaSnapshot {
        session_key: winner.session_key.clone(),
        source_app_id: winner.source_app_id.clone(),
        media_source: plat.to_display_string().to_owned(),
        track,
        artist,
        album: winner.album.clone(),
        youtube_video_id,
        playback_rate,
        is_playing: winner.is_playing,
        is_seek_enabled: winner.is_seek_enabled,
        duration_ticks: winner.duration_ticks,
        position_ticks: winner.position_ticks,
        is_pinned,
        is_picture_in_picture,
        is_indeterminate,
        is_timeline_pending,
        is_metadata_pending,
        has_thumbnail: winner.has_thumbnail,
        properties: winner.properties.clone(),
        is_browser_session,
        media_props_seq: winner.media_props_seq,
    }
}

impl Drop for MediaEngineHost {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(all(test, windows, not(miri)))]
mod tests {
    use super::*;

    #[test]
    fn stale_media_lease_cannot_restart_a_destroyed_engine() {
        let host = Arc::new(MediaEngineHost::new(0, b"").unwrap());
        let stale = Arc::clone(&host);
        host.destroy();
        assert!(stale.start().is_err());
        assert!(host.shutdown.lock().is_none());
    }

    #[test]
    fn smtc_backoff_is_bounded_and_unanswered_commands_expire() {
        assert_eq!(next_smtc_delay(1), 2);
        assert_eq!(next_smtc_delay(30), 30);
        let (_sender, receiver) = std::sync::mpsc::sync_channel(1);
        assert!(matches!(
            wait_transport(&receiver, std::time::Duration::ZERO),
            Err(VnCoreError::TimedOut(_))
        ));
    }

    fn refine_winner_platform(
        song: &SmtcRawSession,
        windows: &[VisibleWindowInfo],
    ) -> (MediaPlatform, String) {
        let source = resolve_source(song, &[], windows);
        (source.platform, source.title)
    }

    fn mk_raw(key: &str, pos_s: i64, dur_s: i64, seek_start_s: i64) -> SmtcRawSession {
        SmtcRawSession {
            source_app_id: "Spotify.exe".into(),
            session_key: key.into(),
            title: "Track".into(),
            artist: "Artist".into(),
            is_playing: true,
            position_ticks: pos_s * TICKS_PER_SECOND,
            duration_ticks: dur_s * TICKS_PER_SECOND,
            seek_start_ticks: seek_start_s * TICKS_PER_SECOND,
            playback_rate: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn queued_commands_and_pins_do_not_transfer_after_session_change() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let active = mk_raw("chrome.exe|2", 0, 200, 0);
        host.apply_winner_snapshot(&active, &[], 638_700_000_000_000_000);
        assert!(!host.transport_for("chrome.exe|1", TransportAction::Next, 0)?);
        assert!(!host.toggle_pin("chrome.exe|1", true));
        assert!(!host.snapshot.read().is_pinned);
        Ok(())
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Keep both orderings on the same session fixtures"
    )]
    fn competing_captions_and_music_scores_are_order_independent() {
        let mut song = mk_raw("chrome.exe|3", 0, 200, 0);
        song.source_app_id = "chrome.exe".into();
        let window = |caption: &str| VisibleWindowInfo {
            title: caption.into(),
            process_name: "chrome".into(),
            ..Default::default()
        };
        let mut windows = [
            window("Track Remix - YouTube"),
            window("Track | YouTube Music"),
        ];
        for _ in 0..2 {
            assert_eq!(
                refine_winner_platform(&song, &windows).0,
                MediaPlatform::YouTubeMusic
            );
            windows.reverse();
        }
        windows[0] = window("Track - YouTube");
        assert_eq!(
            refine_winner_platform(&song, &windows).0,
            MediaPlatform::Browser
        );
        windows[1] = window("Artist - Track | YouTube Music");
        assert_eq!(
            refine_winner_platform(&song, &windows).0,
            MediaPlatform::YouTubeMusic
        );

        let mut other = song.clone();
        other.session_key = "chrome.exe|4".into();
        assert!(
            resolve_sources(&[song.clone(), other], &windows)
                .iter()
                .all(|source| source.platform == MediaPlatform::Browser)
        );
        let mut spotify = mk_raw("Spotify.exe|1", 0, 200, 0);
        spotify.is_os_current = true;
        let mut sessions = [spotify, song];
        for _ in 0..2 {
            let mut rec = ReconcileState::default();
            let sources = resolve_sources(&sessions, &windows);
            let winner = select_winning_idx(&mut rec, &sessions, &sources, 100);
            assert_eq!(
                winner.map(|i| sessions[i].source_app_id.as_str()),
                Some("Spotify.exe")
            );
            assert_eq!(rec.latest_playing_session_key, "");
            sessions.reverse();
        }
        for platform in [MediaPlatform::Tidal, MediaPlatform::YouTubeMusic] {
            assert!(platform.is_dedicated_music());
        }
    }

    #[test]
    fn changing_pin_policy_applies_to_same_title_by_another_artist() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let mut track = mk_raw("Spotify.exe|1", 0, 200, 0);
        let now = 638_700_000_000_000_000_i64;
        host.apply_winner_snapshot(&track, &[], now);
        assert!(host.toggle_pin(&track.session_key, true));
        host.set_keep_pinned(false);
        track.artist = "Different artist".into();
        host.apply_winner_snapshot(&track, &[], now + TICKS_PER_SECOND);
        assert!(!host.snapshot.read().is_pinned);
        assert!(host.toggle_pin(&track.session_key, false));
        host.set_keep_pinned(true);
        track.title = "Another song".into();
        host.apply_winner_snapshot(&track, &[], now + 2 * TICKS_PER_SECOND);
        assert!(host.snapshot.read().is_pinned);
        Ok(())
    }

    #[test]
    fn unrelated_pip_and_bare_metadata_do_not_identify_the_winner() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let mut track = mk_raw("Spotify.exe|1", 0, 200, 0);
        track.album = "Thunderbird".into();
        let other = VisibleWindowInfo {
            title: "Picture-in-Picture".into(),
            process_name: "chrome".into(),
            hwnd: 0,
            pid: 42,
        };
        host.apply_winner_snapshot(&track, &[other], 638_700_000_000_000_000);
        let snap = host.snapshot.read();
        assert!(!snap.is_picture_in_picture);
        assert_eq!(snap.youtube_video_id, "");
        Ok(())
    }

    #[test]
    fn missing_browser_metadata_does_not_become_a_cache_hit() {
        let mut state = ReconcileState {
            last_url_key: "browser|1".into(),
            last_url_title: "Song".into(),
            last_url_artist: "Artist".into(),
            ..Default::default()
        };
        assert_eq!(state.cached_video_id("browser|1", "Song", "Artist"), None);
        state.last_youtube_id = "dQw4w9WgXcQ".into();
        assert_eq!(
            state.cached_video_id("browser|1", "Song", "Artist"),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(state.cached_video_id("browser|1", "Song", "Other"), None);
    }

    #[test]
    fn vod_playback_with_zero_seek_start_is_not_classified_live() {
        let host = MediaEngineHost::new(0, &[]).ok();
        assert!(host.is_some());
        if let Some(h) = host {
            let mut vod = mk_raw("s1", 30, 180, 0);
            vod.source_app_id = "chrome.exe".into();
            let mut live = mk_raw("s2", 30, 180, 10);
            live.source_app_id = "chrome.exe".into();
            let now = 638_700_000_000_000_000_i64;
            assert_eq!(
                h.classify_and_init_sync(&vod, (MediaPlatform::Browser, &vod.title, true), now),
                (false, false)
            );
            assert_eq!(
                h.classify_and_init_sync(&live, (MediaPlatform::Browser, &live.title, true), now),
                (true, false)
            );

            let spotify_no_dur = mk_raw("Spotify.exe|1", 0, 0, 0);
            assert_eq!(
                h.classify_and_init_sync(
                    &spotify_no_dur,
                    (MediaPlatform::Spotify, &spotify_no_dur.title, true),
                    now
                ),
                (true, true)
            );
        }
    }

    #[test]
    fn boot_near_track_end_preserves_browser_timeline_and_track_skip() -> Result<(), VnCoreError> {
        let now = 638_700_000_000_000_000_i64;
        for (position, age, rate, playing, next_position) in [
            (0, 260, 1.0, true, 261),
            (2, 129, 2.0, true, 262),
            (260, 260, 1.0, false, 260),
        ] {
            let host = MediaEngineHost::new(0, &[])?;
            let mut track = mk_raw("chrome.exe|1", position, 272, 0);
            track.source_app_id = "chrome.exe".into();
            track.playback_rate = rate;
            track.is_playing = playing;
            track.last_updated_utc_ticks = now - age * TICKS_PER_SECOND;

            host.apply_winner_snapshot(&track, &[], now);
            assert_eq!(host.snapshot.read().position_ticks, 260 * TICKS_PER_SECOND);
            assert_eq!(
                host.progress_tick(now).position_ticks,
                260 * TICKS_PER_SECOND
            );

            // Re-reading the unchanged SMTC snapshot must not restart progress at zero.
            let later = now + TICKS_PER_SECOND;
            host.apply_winner_snapshot(&track, &[], later);
            assert_eq!(
                host.progress_tick(later).position_ticks,
                next_position * TICKS_PER_SECOND
            );

            // A real track change still discards the previous track's stale timestamp.
            track.title = "Next track".into();
            track.position_ticks = 0;
            track.is_playing = true;
            host.apply_winner_snapshot(&track, &[], later);
            assert_eq!(host.snapshot.read().position_ticks, 0);
            assert_eq!(host.progress_tick(later).position_ticks, 0);
        }
        Ok(())
    }

    #[test]
    fn track_skip_and_boot_compensation_avoid_false_live_and_stale_jumps() {
        let Ok(host) = MediaEngineHost::new(0, &[]) else {
            return;
        };
        let t0 = 638_700_000_000_000_000_i64;

        // Booting 80s into an active browser/SoundCloud track must publish the compensated 90s
        // position immediately so UI snapshot and ProgressTick match on frame 0.
        let mut sc = mk_raw("Helium|1", 10, 180, 0);
        sc.source_app_id = "Helium".into();
        sc.title = "Track 1".into();
        sc.last_updated_utc_ticks = t0 - 80 * TICKS_PER_SECOND;
        host.apply_winner_snapshot(&sc, &[], t0);
        assert_eq!(host.snapshot.read().position_ticks, 90 * TICKS_PER_SECOND);
        assert!(!host.snapshot.read().is_indeterminate);

        // Skipping to a new track that briefly reports duration=0 and stale LastUpdatedTime
        // must stay pending (--:--) rather than locking into LIVE or jumping to 90s.
        let t1 = t0 + 5 * TICKS_PER_SECOND;
        let mut skip_pending = mk_raw("Helium|1", 0, 0, 0);
        skip_pending.source_app_id = "Helium".into();
        skip_pending.title = "Track 2".into();
        skip_pending.last_updated_utc_ticks = sc.last_updated_utc_ticks;
        host.apply_winner_snapshot(&skip_pending, &[], t1);
        assert!(host.snapshot.read().is_indeterminate);
        assert!(host.snapshot.read().is_timeline_pending);
        assert_eq!(host.snapshot.read().position_ticks, 0);

        // Once finite duration arrives (even longer than Track 1, twice in a row), it must exit indeterminate.
        let mut track2_ready = mk_raw("Helium|1", 0, 240, 0);
        track2_ready.source_app_id = "Helium".into();
        track2_ready.title = "Track 2".into();
        track2_ready.last_updated_utc_ticks = t1;
        host.apply_winner_snapshot(&track2_ready, &[], t1 + TICKS_PER_SECOND);
        assert!(!host.snapshot.read().is_indeterminate);
        assert!(!host.snapshot.read().is_timeline_pending);

        let mut track3_longer = mk_raw("Helium|1", 0, 320, 0);
        track3_longer.source_app_id = "Helium".into();
        track3_longer.title = "Track 3".into();
        track3_longer.last_updated_utc_ticks = t1 + 10 * TICKS_PER_SECOND;
        host.apply_winner_snapshot(&track3_longer, &[], t1 + 10 * TICKS_PER_SECOND);
        assert!(!host.snapshot.read().is_indeterminate);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Verify a sequence of transitions on one media host"
    )]
    fn switching_winner_sessions_resets_progress_and_stabilizes_selection() {
        let host = MediaEngineHost::new(0, &[]);
        assert!(host.is_ok());
        let Ok(host) = host else { return };
        let t0 = 638_700_000_000_000_000_i64;

        let mut yt = mk_raw("chrome.exe|1", 90, 180, 0);
        yt.source_app_id = "chrome.exe".into();
        yt.title = "YouTube Video".into();
        host.apply_winner_snapshot(&yt, &[], t0);
        assert_eq!(host.snapshot.read().position_ticks, 90 * TICKS_PER_SECOND);

        let mut sp = mk_raw("Spotify.exe|2", 2, 190, 0);
        sp.title = "Suit & Tie".into();
        host.apply_winner_snapshot(&sp, &[], t0 + TICKS_PER_SECOND);
        let snap_after = host.snapshot.read().clone();
        assert_eq!(snap_after.session_key, "Spotify.exe|2");
        assert_eq!(snap_after.position_ticks, 2 * TICKS_PER_SECOND);

        // Two simultaneously playing sources must not flip-flop on alternate timeline ticks,
        // and a paused session must never beat an active one.
        let mut rec = ReconcileState::default();
        sp.last_updated_utc_ticks = t0;
        yt.last_updated_utc_ticks = t0;
        let sessions = [sp.clone(), yt.clone()];
        let _ = select_winning_idx(&mut rec, &sessions, &resolve_sources(&sessions, &[]), t0);
        let first_key = rec.current_session_key.clone();
        yt.last_updated_utc_ticks = t0 + TICKS_PER_SECOND;
        let sessions2 = [sp.clone(), yt.clone()];
        let second_idx = select_winning_idx(
            &mut rec,
            &sessions2,
            &resolve_sources(&sessions2, &[]),
            t0 + TICKS_PER_SECOND,
        );
        assert_eq!(
            second_idx.map(|i| sessions2[i].session_key.as_str()),
            Some(first_key.as_str())
        );

        let mut paused_sp = sp;
        paused_sp.is_playing = false;
        let active = [paused_sp, yt];
        let active_idx = select_winning_idx(
            &mut rec,
            &active,
            &resolve_sources(&active, &[]),
            t0 + 2 * TICKS_PER_SECOND,
        );
        assert_eq!(active_idx, Some(1));
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Reuse one timing record across timeline updates"
    )]
    fn single_record_timeline_position_produces_real_advance_and_stall_scores() {
        let mut rec = ReconcileState::default();
        let t0 = 638_700_000_000_000_000_i64;
        let s_adv_0 = mk_raw("adv", 10, 180, 0);
        let s_stall_0 = mk_raw("stall", 10, 180, 0);
        let first_adv = update_session_timings(&mut rec, &[s_adv_0, s_stall_0], t0);
        assert_eq!(
            first_adv,
            vec![
                (TimelineAdvanceResult::Indeterminate, false),
                (TimelineAdvanceResult::Indeterminate, false)
            ]
        );

        let t1 = t0 + 5 * TICKS_PER_SECOND;
        let s_adv_1 = mk_raw("adv", 15, 180, 0);
        let s_stall_1 = mk_raw("stall", 10, 180, 0);
        let next_adv = update_session_timings(&mut rec, &[s_adv_1.clone(), s_stall_1.clone()], t1);
        assert_eq!(
            next_adv,
            vec![
                (TimelineAdvanceResult::Advanced, true),
                (TimelineAdvanceResult::Stalled, false)
            ]
        );

        let adv_score = score_with_state(
            &rec,
            &s_adv_1,
            MediaPlatform::Spotify,
            next_adv[0],
            (false, t1),
        );
        let stall_score = score_with_state(
            &rec,
            &s_stall_1,
            MediaPlatform::Spotify,
            next_adv[1],
            (false, t1),
        );
        assert!(adv_score > stall_score);
    }

    #[test]
    fn missing_duration_before_new_title_gets_its_own_pending_window() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let start = 638_700_000_000_000_000_i64;
        let switch = start + 90 * TICKS_PER_SECOND;
        let mut video = mk_raw("chrome.exe|1", 0, 180, 0);
        video.source_app_id = "chrome.exe".into();
        host.apply_winner_snapshot(&video, &[], start);
        for duration in [0, i64::MAX] {
            video.duration_ticks = duration;
            host.apply_winner_snapshot(&video, &[], switch);
            assert!(host.snapshot.read().is_timeline_pending);
            assert!(compute_reconcile_delay(&host.reconcile.lock(), switch).is_some());
        }

        video.title = "Next video".into();
        host.apply_winner_snapshot(&video, &[], switch + TICKS_PER_SECOND);
        assert!(host.snapshot.read().is_timeline_pending);
        video.duration_ticks = 240 * TICKS_PER_SECOND;
        host.apply_winner_snapshot(&video, &[], switch + 2 * TICKS_PER_SECOND);
        assert!(!host.snapshot.read().is_timeline_pending);
        assert!(!host.snapshot.read().is_indeterminate);
        Ok(())
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Verify pending state through the entire reconciliation"
    )]
    fn timeline_pending_schedules_reconcile_and_clears_once_duration_or_live_settles()
    -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, b"")?;
        let t0 = 638_700_000_000_000_000_i64;
        let check = |raw: &SmtcRawSession, changed: bool, now: i64| {
            let state = host.classify_and_init_sync(
                raw,
                (MediaPlatform::YouTube, &raw.title, changed),
                now,
            );
            (state, compute_reconcile_delay(&host.reconcile.lock(), now))
        };
        let mut pending = mk_raw("chrome.exe|0", 0, 0, 0);
        (pending.source_app_id, pending.title, pending.is_playing) =
            ("chrome.exe".into(), "New Video".into(), false);
        assert_eq!(
            check(&pending, true, t0),
            ((true, true), Some(std::time::Duration::from_millis(375)))
        );
        assert_eq!(
            check(&pending, false, t0 + 5 * TICKS_PER_SECOND).0,
            (true, true)
        );
        assert_eq!(
            check(&pending, false, t0 + 6 * TICKS_PER_SECOND),
            ((true, false), None)
        );
        let mut ready = mk_raw("chrome.exe|0", 1, 180, 0);
        (ready.source_app_id, ready.title) = ("chrome.exe".into(), "New Video".into());
        assert_eq!(
            check(&ready, false, t0 + 7 * TICKS_PER_SECOND),
            ((false, false), None)
        );
        assert_eq!(
            check(&pending, false, t0 + 8 * TICKS_PER_SECOND).0,
            (true, true)
        );
        Ok(())
    }

    #[test]
    fn next_reconcile_deadline_handles_4s_premium_45s_ad_and_zero_spin_guard() {
        let t0 = 638_700_000_000_000_000_i64;
        let mut rec = ReconcileState {
            current_session_key: "Spotify.exe|1".into(),
            ..Default::default()
        };
        let curr = mk_raw("Spotify.exe|1", 10, 180, 0);
        let best = mk_raw("chrome.exe|2", 10, 180, 0);
        assert!(eval_switch_hold(
            &mut rec,
            &curr,
            MediaPlatform::Spotify,
            &best,
            t0
        ));
        assert_eq!(rec.pending_hold_ticks, 4 * TICKS_PER_SECOND);
        assert_eq!(
            compute_reconcile_delay(&rec, t0 + 3 * TICKS_PER_SECOND),
            Some(std::time::Duration::from_millis(1025))
        );
        assert_eq!(
            compute_reconcile_delay(&rec, t0 + 5 * TICKS_PER_SECOND),
            Some(std::time::Duration::from_millis(100))
        );
        rec.clear_pending_switch();
        rec.ad_transition_started_utc = t0;
        assert_eq!(
            compute_reconcile_delay(&rec, t0 + 10 * TICKS_PER_SECOND),
            Some(std::time::Duration::from_millis(35_025))
        );
        rec.clear_transient_timers();
        assert_eq!(compute_reconcile_delay(&rec, t0), None);
    }

    #[test]
    fn early_returns_clear_transient_timers_on_empty_pinned_and_junk() {
        let host = MediaEngineHost::new(0, &[]);
        assert!(host.is_ok());
        let Ok(host) = host else { return };
        let t0 = 638_700_000_000_000_000_i64;
        let arm = |rec: &mut ReconcileState| {
            rec.gap_started_utc = t0;
            rec.ad_transition_started_utc = t0;
            rec.pending_best_key = "x".into();
            rec.pending_started_utc = t0;
            rec.pending_hold_ticks = 4 * TICKS_PER_SECOND;
        };
        arm(&mut host.reconcile.lock());
        host.handle_empty_sessions(t0);
        assert_eq!(compute_reconcile_delay(&host.reconcile.lock(), t0), None);

        let pinned = mk_raw("Spotify.exe|1", 10, 180, 0);
        *host.pin.lock() = PinState {
            pinned_key: Some("Spotify.exe|1".into()),
            keep_on_change: true,
        };
        arm(&mut host.reconcile.lock());
        assert!(host.select_winning_session(&[pinned], &[], t0).is_some());
        assert_eq!(compute_reconcile_delay(&host.reconcile.lock(), t0), None);

        arm(&mut host.reconcile.lock());
        let mut junk = mk_raw("chrome.exe|2", 0, 10, 0);
        junk.title = "Advertisement".into();
        host.apply_winner_snapshot(&junk, &[], t0);
        assert_eq!(compute_reconcile_delay(&host.reconcile.lock(), t0), None);
    }

    #[test]
    fn spotify_track_switch_rechecks_and_uses_the_first_advancing_clock() -> Result<(), VnCoreError>
    {
        let host = MediaEngineHost::new(0, &[])?;
        let start = 638_700_000_000_000_000;
        let mut song = mk_raw("Spotify.exe|1", 160, 180, 0);
        song.last_updated_utc_ticks = start;
        host.apply_winner_snapshot(&song, &[], start);

        let switch = start + 15 * TICKS_PER_SECOND;
        song.title = "Next song".into();
        song.position_ticks = 0;
        song.last_updated_utc_ticks = switch;
        host.apply_winner_snapshot(&song, &[], switch);
        assert!(compute_reconcile_delay(&host.reconcile.lock(), switch).is_some());

        let elapsed = TICKS_PER_SECOND / 5;
        song.position_ticks = TICKS_PER_SECOND + elapsed;
        song.last_updated_utc_ticks = switch + elapsed;
        host.apply_winner_snapshot(&song, &[], switch + elapsed);
        assert_eq!(host.snapshot.read().position_ticks, song.position_ticks);
        let later = switch + 2 * TICKS_PER_SECOND;
        host.clear_expired_poll_timers(later);
        host.apply_winner_snapshot(&song, &[], later);
        assert_eq!(
            host.progress_tick(-later).position_ticks,
            3 * TICKS_PER_SECOND
        );
        assert_eq!(compute_reconcile_delay(&host.reconcile.lock(), later), None);
        Ok(())
    }

    #[test]
    fn spotify_crossfade_rechecks_a_repeated_clock_until_the_next_update() -> Result<(), VnCoreError>
    {
        let start = 638_700_000_000_000_000;
        for correction in [-1, 1] {
            let host = MediaEngineHost::new(0, &[])?;
            let mut song = mk_raw("Spotify.exe|1", 330, 339, 0);
            song.last_updated_utc_ticks = start;
            host.apply_winner_snapshot(&song, &[], start);

            let switch = start + 3 * TICKS_PER_SECOND;
            song.title = "Next song".into();
            song.duration_ticks = 240 * TICKS_PER_SECOND;
            song.position_ticks = 6 * TICKS_PER_SECOND;
            song.last_updated_utc_ticks = switch;
            host.apply_winner_snapshot(&song, &[], switch);

            let poll = switch + TICKS_PER_SECOND;
            host.clear_expired_poll_timers(poll);
            host.apply_winner_snapshot(&song, &[], poll);
            assert_eq!(
                host.progress_tick(-poll).position_ticks,
                7 * TICKS_PER_SECOND
            );
            assert!(compute_reconcile_delay(&host.reconcile.lock(), poll).is_some());

            let elapsed = 9 * TICKS_PER_SECOND / 2;
            song.last_updated_utc_ticks += elapsed;
            song.position_ticks += elapsed + correction * TICKS_PER_SECOND;
            let now = switch + elapsed;
            host.clear_expired_poll_timers(now);
            host.apply_winner_snapshot(&song, &[], now);
            assert_eq!(host.progress_tick(-now).position_ticks, song.position_ticks);
            assert_eq!(compute_reconcile_delay(&host.reconcile.lock(), now), None);
        }
        Ok(())
    }

    #[test]
    fn spotify_title_arriving_before_the_clock_does_not_inherit_the_previous_track()
    -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let start = 638_700_000_000_000_000;
        let mut song = mk_raw("Spotify.exe|1", 175, 180, 0);
        song.last_updated_utc_ticks = start;
        host.apply_winner_snapshot(&song, &[], start);
        song.title = "Next song".into();
        let switch = start + 2 * TICKS_PER_SECOND;
        host.apply_winner_snapshot(&song, &[], switch);
        assert!(compute_reconcile_delay(&host.reconcile.lock(), switch).is_some());

        song.position_ticks = 0;
        song.last_updated_utc_ticks = switch - TICKS_PER_SECOND;
        let now = switch + TICKS_PER_SECOND / 5;
        host.apply_winner_snapshot(&song, &[], now);
        assert_eq!(host.snapshot.read().track, song.title);
        assert_eq!(
            host.progress_tick(-now).position_ticks,
            now - song.last_updated_utc_ticks
        );
        Ok(())
    }

    #[test]
    fn spotify_stale_clock_timeout_never_publishes_the_old_position_for_the_new_title()
    -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let start = 638_700_000_000_000_000;
        let mut song = mk_raw("Spotify.exe|1", 175, 180, 0);
        song.last_updated_utc_ticks = start;
        host.apply_winner_snapshot(&song, &[], start);

        let switch = start + TICKS_PER_SECOND;
        song.title = "Next song".into();
        host.apply_winner_snapshot(&song, &[], switch);
        for elapsed in [TICKS_PER_SECOND / 5, TICKS_PER_SECOND, 2 * TICKS_PER_SECOND] {
            let now = switch + elapsed;
            host.clear_expired_poll_timers(now);
            host.apply_winner_snapshot(&song, &[], now);
            assert_eq!(host.snapshot.read().track, song.title);
            assert_eq!(host.progress_tick(-now).position_ticks, now - switch);
        }

        song.last_updated_utc_ticks = switch + 3 * TICKS_PER_SECOND;
        song.position_ticks = 4 * TICKS_PER_SECOND;
        host.apply_winner_snapshot(&song, &[], song.last_updated_utc_ticks);
        assert_eq!(
            host.progress_tick(-song.last_updated_utc_ticks)
                .position_ticks,
            song.position_ticks
        );
        Ok(())
    }

    #[test]
    fn spotify_title_accepts_a_new_clock_already_six_seconds_into_the_song()
    -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let start = 638_700_000_000_000_000;
        let mut song = mk_raw("Spotify.exe|1", 330, 339, 0);
        song.last_updated_utc_ticks = start;
        host.apply_winner_snapshot(&song, &[], start);

        let switch = start + 3 * TICKS_PER_SECOND;
        song.duration_ticks = 240 * TICKS_PER_SECOND;
        song.position_ticks = 6 * TICKS_PER_SECOND;
        song.last_updated_utc_ticks = switch;
        host.apply_winner_snapshot(&song, &[], switch);
        assert_eq!(
            host.progress_tick(-switch).position_ticks,
            333 * TICKS_PER_SECOND
        );

        let now = switch + TICKS_PER_SECOND / 5;
        song.title = "Next song".into();
        host.apply_winner_snapshot(&song, &[], now);
        assert_eq!(host.snapshot.read().track, song.title);
        assert_eq!(
            host.progress_tick(-now).position_ticks,
            song.position_ticks + (now - switch)
        );
        Ok(())
    }

    #[test]
    fn spotify_crossfade_clock_can_precede_the_new_title() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let start = 638_700_000_000_000_000;
        let mut song = mk_raw("Spotify.exe|1", 175, 180, 0);
        song.last_updated_utc_ticks = start;
        host.apply_winner_snapshot(&song, &[], start);

        let switch = start + 2 * TICKS_PER_SECOND;
        song.position_ticks = TICKS_PER_SECOND;
        song.last_updated_utc_ticks = switch;
        host.apply_winner_snapshot(&song, &[], switch);
        song.title = "Next song".into();
        let now = switch + TICKS_PER_SECOND;
        host.apply_winner_snapshot(&song, &[], now);
        assert_eq!(host.snapshot.read().track, song.title);
        assert_eq!(
            host.progress_tick(-now).position_ticks,
            2 * TICKS_PER_SECOND
        );

        let elapsed = TICKS_PER_SECOND / 5;
        let updated = now + elapsed;
        song.position_ticks = TICKS_PER_SECOND + elapsed;
        song.last_updated_utc_ticks = updated;
        host.apply_winner_snapshot(&song, &[], updated);
        assert_eq!(host.snapshot.read().position_ticks, song.position_ticks);
        assert_eq!(
            host.progress_tick(-updated).position_ticks,
            song.position_ticks
        );

        let later = updated + 3 * TICKS_PER_SECOND;
        host.apply_winner_snapshot(&song, &[], later);
        assert_eq!(
            host.progress_tick(-later).position_ticks,
            song.position_ticks + 3 * TICKS_PER_SECOND
        );
        Ok(())
    }

    #[test]
    fn youtube_music_delayed_metadata_uses_only_the_new_track_clock() -> Result<(), VnCoreError> {
        let now = 638_700_000_000_000_000;
        for (stamp_delta, expected_seconds) in [(0, 0), (10, 4)] {
            let host = MediaEngineHost::new(0, &[])?;
            let mut song = mk_raw("chrome.exe|1", 0, 270, 0);
            song.source_app_id = "chrome.exe".into();
            song.album = "https://music.youtube.com/watch?v=abcdefghijk".into();
            song.last_updated_utc_ticks = now;
            host.apply_winner_snapshot(&song, &[], now);

            song.title = "Next song".into();
            song.album = "https://music.youtube.com/watch?v=lmnopqrstuv".into();
            song.last_updated_utc_ticks = now + stamp_delta * TICKS_PER_SECOND;
            let received = now + 14 * TICKS_PER_SECOND;
            host.apply_winner_snapshot(&song, &[], received);
            let expected = expected_seconds * TICKS_PER_SECOND;
            assert_eq!(host.snapshot.read().media_source, "YouTube Music");
            assert_eq!(host.snapshot.read().position_ticks, expected);
            assert_eq!(host.progress_tick(received).position_ticks, expected);
        }
        Ok(())
    }

    #[test]
    fn youtube_music_keeps_smtc_title_and_cover_when_switching_tabs() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let mut song = mk_raw("chrome.exe|1", 10, 270, 0);
        song.source_app_id = "chrome.exe".into();
        song.title = "Anh Chưa Thương Em Đến Vậy Đâu".into();
        song.artist = "The Masked Singer".into();
        song.has_thumbnail = true;
        let page = VisibleWindowInfo {
            title: format!(
                "{} (cùng với Myra Trần) | YouTube Music - Helium",
                song.title
            ),
            process_name: "chrome".into(),
            ..Default::default()
        };
        let now = 638_700_000_000_000_000;
        host.apply_winner_snapshot(&song, &[page], now);
        {
            let snap = host.snapshot.read();
            assert_eq!(snap.media_source, "YouTube Music");
            assert_eq!(snap.track, song.title);
            assert!(snap.has_thumbnail);
        }
        host.apply_winner_snapshot(&song, &[], now + TICKS_PER_SECOND);
        assert_eq!(host.snapshot.read().media_source, "YouTube Music");
        song.title = "Another song".into();
        host.apply_winner_snapshot(&song, &[], now + 2 * TICKS_PER_SECOND);
        assert_eq!(host.snapshot.read().media_source, "Browser");
        song.album = "https://music.youtube.com/watch?v=abcdefghijk".into();
        host.apply_winner_snapshot(&song, &[], now + 3 * TICKS_PER_SECOND);
        let snap = host.snapshot.read();
        assert_eq!(snap.media_source, "YouTube Music");
        assert_eq!(snap.youtube_video_id, "abcdefghijk");
        Ok(())
    }

    #[test]
    fn tidal_preview_switch_waits_for_new_clock_and_keeps_artist_page() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let mut track = mk_raw("chrome.exe|1", 13, 30, 0);
        track.source_app_id = "chrome.exe".into();
        track.artist = "RPT MCK".into();
        track.title = "Chìm Sâu".into();
        let windows = [VisibleWindowInfo {
            title: "RPT MCK - TIDAL - Helium".into(),
            process_name: "chrome".into(),
            ..Default::default()
        }];
        let now = 638_700_000_000_000_000;
        track.last_updated_utc_ticks = now;
        host.apply_winner_snapshot(&track, &windows, now);
        track.artist = "Amee".into();
        track.title = "MỘNG YU".into();
        let next = now + 17 * TICKS_PER_SECOND;
        host.apply_winner_snapshot(&track, &windows, next);
        assert_eq!(host.snapshot.read().track, "Chìm Sâu");
        track.last_updated_utc_ticks = next;
        track.duration_ticks = 60 * TICKS_PER_SECOND;
        track.position_ticks = 0;
        host.apply_winner_snapshot(&track, &windows, next + 4 * TICKS_PER_SECOND);
        let snap = host.snapshot.read();
        assert_eq!(snap.track, track.title);
        assert_eq!(snap.media_source, "TIDAL");
        assert_eq!(snap.duration_ticks, track.duration_ticks);
        assert_eq!(snap.position_ticks, 4 * TICKS_PER_SECOND);
        Ok(())
    }

    #[test]
    fn tidal_artist_page_keeps_the_same_song_across_tab_changes() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        let mut track = mk_raw("chrome.exe|1", 9, 59, 0);
        track.source_app_id = "chrome.exe".into();
        track.title = "Anh Đã Ổn Hơn".into();
        track.artist = "RPT MCK".into();
        track.album = "99%".into();
        let artist_page = VisibleWindowInfo {
            title: "RPT MCK - TIDAL - Helium".into(),
            process_name: "chrome".into(),
            ..Default::default()
        };
        let now = 638_700_000_000_000_000;
        host.apply_winner_snapshot(&track, &[artist_page], now);
        {
            let snap = host.snapshot.read();
            assert_eq!(snap.media_source, "TIDAL");
            assert_eq!(snap.track, track.title);
            assert!(snap.is_browser_session);
        }
        host.apply_winner_snapshot(&track, &[], now + TICKS_PER_SECOND);
        assert_eq!(host.snapshot.read().media_source, "TIDAL");
        track.title = "Another song".into();
        host.apply_winner_snapshot(&track, &[], now + 2 * TICKS_PER_SECOND);
        assert_eq!(host.snapshot.read().media_source, "Browser");
        Ok(())
    }

    #[test]
    fn tidal_page_match_requires_related_metadata_and_yields_to_a_track_match() {
        let mut track = mk_raw("chrome.exe|1", 9, 59, 0);
        track.source_app_id = "chrome.exe".into();
        track.album = "99%".into();
        let mut windows = vec![VisibleWindowInfo {
            title: "Other Artist - TIDAL - Helium".into(),
            process_name: "chrome".into(),
            ..Default::default()
        }];
        assert_eq!(
            refine_winner_platform(&track, &windows).0,
            MediaPlatform::Browser
        );
        windows[0].title = "99% – TIDAL - Google Chrome".into();
        assert_eq!(
            refine_winner_platform(&track, &windows).0,
            MediaPlatform::Tidal
        );
        windows.push(VisibleWindowInfo {
            title: "Track - YouTube - Helium".into(),
            process_name: "chrome".into(),
            ..Default::default()
        });
        assert_eq!(
            refine_winner_platform(&track, &windows).0,
            MediaPlatform::YouTube
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Compare browser and native classifications together"
    )]
    fn classify_app_id_handles_generic_browser_audio_and_apple_music() {
        let mut chrome = mk_raw("chrome.exe|1", 20, 200, 0);
        chrome.source_app_id = "chrome.exe".into();
        chrome.title = "Chill Beats".into();
        chrome.artist = "Indie Band".into();
        let (plat, _) = refine_winner_platform(&chrome, &[]);
        assert_eq!(plat, MediaPlatform::Browser);

        let mut apple = mk_raw("AppleMusic.exe|2", 20, 200, 0);
        apple.source_app_id = "AppleMusic.exe".into();
        let (ap_plat, _) = refine_winner_platform(&apple, &[]);
        assert_eq!(ap_plat, MediaPlatform::AppleMusic);

        let mut rec = ReconcileState {
            current_session_key: apple.session_key.clone(),
            ..Default::default()
        };
        assert!(eval_switch_hold(
            &mut rec,
            &apple,
            MediaPlatform::AppleMusic,
            &chrome,
            638_700_000_000_000_000
        ));
        assert_eq!(rec.pending_hold_ticks, 4 * TICKS_PER_SECOND);
        assert!(
            score_with_state(
                &rec,
                &apple,
                MediaPlatform::AppleMusic,
                (TimelineAdvanceResult::Indeterminate, false),
                (true, 638_700_000_000_000_000)
            ) > score_with_state(
                &rec,
                &chrome,
                MediaPlatform::Browser,
                (TimelineAdvanceResult::Indeterminate, false),
                (true, 638_700_000_000_000_000)
            )
        );
    }

    #[test]
    fn timeline_edge_seek_to_end_preserves_full_position_across_stale_pause() {
        let host = MediaEngineHost::new(0, &[]);
        assert!(host.is_ok());
        let Ok(host) = host else { return };
        let t0 = 638_700_000_000_000_000_i64;
        let dur = 1_479 * TICKS_PER_SECOND;
        let mut initial = mk_raw("chrome.exe|1", 10, 1_479, 0);
        initial.title = "Cosplay".into();
        host.apply_winner_snapshot(&initial, &[], t0);

        host.commit_timeline_edge_seek(dur, true);
        let snap_after_edge = host.snapshot.read().clone();
        assert_eq!(snap_after_edge.position_ticks, dur);
        assert!(!snap_after_edge.is_playing);

        let mut in_flight_play = mk_raw("chrome.exe|1", 1, 1_479, 0);
        in_flight_play.title = "Cosplay".into();
        in_flight_play.is_playing = true;
        host.apply_winner_snapshot(&in_flight_play, &[], t0 + 100_000);
        assert_eq!(host.snapshot.read().position_ticks, dur);

        let mut stale_pause = mk_raw("chrome.exe|1", 1, 1_479, 0);
        stale_pause.title = "Cosplay".into();
        stale_pause.is_playing = false;
        host.apply_winner_snapshot(&stale_pause, &[], t0 + TICKS_PER_SECOND);
        assert_eq!(host.snapshot.read().position_ticks, dur);
        let frame = host.progress_tick(t0 + TICKS_PER_SECOND);
        assert_eq!(frame.position_ticks, dur);
    }

    #[test]
    fn unpinning_marks_smtc_sessions_dirty_for_reconcile() -> Result<(), VnCoreError> {
        let host = MediaEngineHost::new(0, &[])?;
        assert!(host.toggle_pin("Spotify.exe|0", true));
        assert_eq!(host.dirty.take_all(), 0);
        assert!(!host.toggle_pin("Spotify.exe|0", true));
        assert_ne!(
            host.dirty.take_all() & crate::sys::m10::smtc::DIRTY_SESSIONS,
            0
        );
        Ok(())
    }
}

#[cfg(all(windows, not(miri)))]
fn snapshot_metadata_changed(prev: &MediaSnapshot, snap: &MediaSnapshot) -> bool {
    prev.track != snap.track
        || prev.artist != snap.artist
        || prev.album != snap.album
        || prev.session_key != snap.session_key
        || prev.youtube_video_id != snap.youtube_video_id
        || prev.is_indeterminate != snap.is_indeterminate
        || prev.is_timeline_pending != snap.is_timeline_pending
        || prev.is_metadata_pending != snap.is_metadata_pending
        || (prev.playback_rate - snap.playback_rate).abs() > 1e-6
}
