//! `MediaEngineHost` coordinator and re-exported async M10 pipelines (`WinRT` SMTC, lyrics, Canvas).

#[cfg(all(windows, not(miri)))]
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
#[cfg(all(windows, not(miri)))]
use tokio::sync::{mpsc, oneshot};
use vnotch_core::VnCoreError;
#[cfg(all(windows, not(miri)))]
use vnotch_core::foundation::catalog_match::is_generic_platform_name;
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::heuristics::is_track_compatible_with_window_title;
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::platform::{MediaPlatform, detect_from_app_id, is_junk_title};
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::policy::{
    SessionGapEvalInput, YouTubeAdEvalInputs, eval_likely_youtube_ad, eval_transient_session_gap,
};
#[cfg(all(windows, not(miri)))]
use vnotch_core::media::progress::{MediaTimelineClassifier, ProgressSnapshot, TICKS_PER_SECOND};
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
use super::http_shared::{current_utc_dotnet_ticks, resolve_media_queue, runtime};
pub use super::lyrics_providers::{LyricsFetchRequestJson, LyricsSessionHost, SubtitleConfigJson};
#[cfg(all(windows, not(miri)))]
use super::smtc::SmtcRawSession;
use super::smtc::{SmtcDirtyFlags, TransportAction};
pub use super::spotify_canvas::{SpotifyCanvasFetchRequestJson, SpotifyCanvasHost};
#[cfg(all(windows, not(miri)))]
use super::uia_winevent::VisibleWindowInfo;
use super::uia_winevent::{BrowserTabAction, StaUiaWorker};
#[cfg(all(windows, not(miri)))]
use crate::events::EventQueue;

/// Configuration JSON accepted by `vn_media_engine_create`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaEngineConfig {
    /// Target HWND for Win32 wakeups when creating an inline queue.
    pub target_hwnd: isize,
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

#[cfg(all(windows, not(miri)))]
struct SmtcCommand {
    preferred_app_id: Option<String>,
    action: TransportAction,
    position_ticks: i64,
    reply: oneshot::Sender<Result<bool, VnCoreError>>,
}

#[cfg(all(windows, not(miri)))]
#[derive(Debug, Default, Clone, Copy)]
struct SessionTiming {
    was_playing: bool,
    play_started_utc: i64,
    latest_playing_utc: i64,
    last_playing_utc: i64,
}

#[cfg(all(windows, not(miri)))]
#[derive(Default)]
struct ReconcileState {
    store: MediaSessionStateStore,
    classifier: MediaTimelineClassifier,
    timings: HashMap<String, SessionTiming>,
    current_session_key: String,
    pending_best_key: String,
    pending_started_utc: i64,
    ad_transition_started_utc: i64,
    gap_started_utc: i64,
    last_stable_track: String,
    last_stable_source: String,
    last_stable_session_key: String,
}

/// Native coordinator owning `ProgressEngine`, WinRT SMTC adapter, and STA UIA worker.
pub struct MediaEngineHost {
    progress: Mutex<ProgressEngine>,
    #[cfg(all(windows, not(miri)))]
    reconcile: Mutex<ReconcileState>,
    snapshot: RwLock<MediaSnapshot>,
    pin: Mutex<PinState>,
    dirty: Arc<SmtcDirtyFlags>,
    uia: Arc<StaUiaWorker>,
    #[cfg(all(windows, not(miri)))]
    queue: Arc<EventQueue<MediaEvent>>,
    running: AtomicBool,
    shutdown: Mutex<Option<watch::Sender<bool>>>,
    smtc_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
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
            #[cfg(all(windows, not(miri)))]
            reconcile: Mutex::new(ReconcileState::default()),
            snapshot: RwLock::new(MediaSnapshot::default()),
            pin: Mutex::new(PinState::default()),
            dirty: Arc::new(SmtcDirtyFlags::new()),
            uia: Arc::new(StaUiaWorker::new()),
            #[cfg(all(windows, not(miri)))]
            queue,
            running: AtomicBool::new(false),
            shutdown: Mutex::new(None),
            smtc_thread: Mutex::new(None),
            #[cfg(all(windows, not(miri)))]
            cmd_tx: Mutex::new(None),
        })
    }

    /// Starts WinRT SMTC event monitoring and the dedicated STA UIA/WinEvent worker.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the Tokio runtime or worker thread fails to initialize.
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
        let jh = std::thread::Builder::new()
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
        *self.smtc_thread.lock() = Some(jh);
        Ok(())
    }

    /// Stops SMTC and STA UIA monitoring cleanly and joins the SMTC worker thread.
    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        #[cfg(all(windows, not(miri)))]
        {
            *self.cmd_tx.lock() = None;
        }
        if let Some(tx) = self.shutdown.lock().take() {
            let _ = tx.send(true);
        }
        self.dirty.mark(super::smtc::DIRTY_SESSIONS);
        if let Some(jh) = self.smtc_thread.lock().take() {
            let _ = jh.join();
        }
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

    /// Dispatches a WinRT SMTC transport command through the active SMTC worker channel.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the SMTC worker is stopped or the WinRT command fails.
    pub fn transport(&self, action: TransportAction, pos_ticks: i64) -> Result<bool, VnCoreError> {
        if let TransportAction::Seek = action {
            self.seek_notify(pos_ticks, current_utc_dotnet_ticks());
        }
        #[cfg(all(windows, not(miri)))]
        {
            let tx = self
                .cmd_tx
                .lock()
                .as_ref()
                .cloned()
                .ok_or_else(|| VnCoreError::Failure("SMTC worker is not active".to_owned()))?;
            let app_id = self.snapshot.read().source_app_id.clone();
            let (reply_tx, reply_rx) = oneshot::channel();
            tx.send(SmtcCommand {
                preferred_app_id: (!app_id.is_empty()).then_some(app_id),
                action,
                position_ticks: pos_ticks,
                reply: reply_tx,
            })
            .map_err(|_| VnCoreError::Failure("SMTC worker channel closed".to_owned()))?;
            reply_rx
                .blocking_recv()
                .map_err(|_| VnCoreError::Failure("SMTC command reply dropped".to_owned()))?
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
            let Ok(mut adapter) =
                super::smtc::WinRtSmtcAdapter::connect(Arc::clone(&self.dirty)).await
            else {
                return;
            };
            let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SmtcCommand>();
            *self.cmd_tx.lock() = Some(cmd_tx);
            self.dirty.mark(super::smtc::DIRTY_SESSIONS);
            self.pump_smtc_loop(&mut adapter, &mut cmd_rx, &mut shutdown)
                .await;
            *self.cmd_tx.lock() = None;
        }
        #[cfg(not(all(windows, not(miri))))]
        {
            let _ = shutdown.changed().await;
        }
    }

    #[cfg(all(windows, not(miri)))]
    async fn pump_smtc_loop(
        &self,
        adapter: &mut super::smtc::WinRtSmtcAdapter,
        cmd_rx: &mut mpsc::UnboundedReceiver<SmtcCommand>,
        shutdown: &mut watch::Receiver<bool>,
    ) {
        loop {
            if *shutdown.borrow() {
                break;
            }
            if self.dirty.take_all() != 0
                && let Ok(sessions) = adapter.collect_sessions().await
            {
                self.reconcile_sessions(&sessions);
            }
            tokio::select! {
                () = self.dirty.notified() => {}
                Some(cmd) = cmd_rx.recv() => {
                    let res = adapter.dispatch_transport(
                        cmd.preferred_app_id.as_deref(),
                        cmd.action,
                        cmd.position_ticks,
                    ).await;
                    let _ = cmd.reply.send(res);
                }
                _ = shutdown.changed() => break,
            }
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
        let chosen = self.select_winning_session(sessions, now_ticks);
        if let Some(winner) = chosen {
            self.apply_winner_snapshot(winner, &windows, now_ticks);
        } else {
            self.handle_empty_sessions(now_ticks);
        }
    }

    #[cfg(all(windows, not(miri)))]
    fn select_winning_session<'a>(
        &self,
        sessions: &'a [SmtcRawSession],
        now_ticks: i64,
    ) -> Option<&'a SmtcRawSession> {
        let pinned_key = self.pin.lock().pinned_key.clone();
        if let Some(ref pk) = pinned_key
            && let Some(pinned) = sessions.iter().find(|s| &s.session_key == pk)
        {
            return Some(pinned);
        }
        let mut rec = self.reconcile.lock();
        update_session_timings(&mut rec, sessions, now_ticks);
        let dedicated_playing = sessions.iter().any(|s| {
            s.is_playing
                && matches!(
                    detect_from_app_id(&s.source_app_id),
                    MediaPlatform::Spotify | MediaPlatform::AppleMusic
                )
        });
        let best = sessions
            .iter()
            .max_by_key(|s| score_with_state(&mut rec, s, dedicated_playing, now_ticks))?;
        Some(apply_switch_hysteresis(&mut rec, sessions, best, now_ticks))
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
        rec.current_session_key.clear();
        rec.last_stable_track.clear();
        drop(rec);
        self.progress.lock().reset();
        let mut snap = self.snapshot.write();
        if !snap.track.is_empty() {
            *snap = MediaSnapshot::default();
            let _ = self.queue.push(MediaEvent::SnapshotChanged {
                snapshot: snap.clone(),
            });
        }
    }

    #[cfg(all(windows, not(miri)))]
    fn apply_winner_snapshot(
        &self,
        winner: &SmtcRawSession,
        windows: &[VisibleWindowInfo],
        now_ticks: i64,
    ) {
        let plat = detect_from_app_id(&winner.source_app_id);
        let clean_title = winner.title.trim().to_owned();
        let clean_artist = winner.artist.trim().to_owned();
        if is_junk_title(&clean_title, &clean_artist) {
            return;
        }
        let ad_ref = AdWinnerRef {
            raw: winner,
            plat,
            clean_title: &clean_title,
        };
        if self.should_quarantine_youtube_ad(&ad_ref, windows, now_ticks) {
            return;
        }
        let (dur_sec, pos_sec) = (
            ticks_to_secs(winner.duration_ticks),
            ticks_to_secs(winner.position_ticks),
        );
        let is_live = self.reconcile.lock().classifier.classify(
            &winner.session_key,
            (dur_sec, pos_sec.min(dur_sec), 0.0, winner.is_playing),
        );
        self.progress
            .lock()
            .on_media_snapshot(build_progress_snapshot(winner, plat, is_live), now_ticks);
        let is_pinned = self.update_pin_on_winner(winner, &clean_title);
        let snap = build_winner_snapshot(winner, plat, (clean_title, clean_artist), is_pinned);
        *self.snapshot.write() = snap.clone();
        let _ = self
            .queue
            .push(MediaEvent::SnapshotChanged { snapshot: snap });
    }

    #[cfg(all(windows, not(miri)))]
    fn should_quarantine_youtube_ad(
        &self,
        target: &AdWinnerRef<'_>,
        windows: &[VisibleWindowInfo],
        now_ticks: i64,
    ) -> bool {
        let is_browser = matches!(target.plat, MediaPlatform::Browser | MediaPlatform::YouTube);
        let has_yt_win = windows
            .iter()
            .any(|w| w.title.to_ascii_lowercase().contains("youtube"));
        let matches_yt = windows.iter().any(|w| {
            w.title.to_ascii_lowercase().contains("youtube")
                && is_track_compatible_with_window_title(target.clean_title, &w.title)
        });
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
        rec.ad_transition_started_utc = decision.transition_started_utc_ticks;
        if decision.should_hold {
            return true;
        }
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
    fn update_pin_on_winner(&self, winner: &SmtcRawSession, clean_title: &str) -> bool {
        let mut pin = self.pin.lock();
        let prev_track = self.snapshot.read().track.clone();
        if pin.pinned_key.as_deref() == Some(winner.session_key.as_str())
            && !pin.keep_on_change
            && !prev_track.is_empty()
            && prev_track != clean_title
        {
            pin.pinned_key = None;
        }
        pin.pinned_key.as_deref() == Some(winner.session_key.as_str())
    }
}

#[cfg(all(windows, not(miri)))]
fn update_session_timings(rec: &mut ReconcileState, sessions: &[SmtcRawSession], now_ticks: i64) {
    for s in sessions {
        rec.store.set_playing_state(&s.session_key, s.is_playing);
        let _ = rec
            .store
            .record_timeline_position(&s.session_key, s.position_ticks, now_ticks);
        let entry = rec.timings.entry(s.session_key.clone()).or_default();
        if s.is_playing {
            if !entry.was_playing {
                entry.play_started_utc = now_ticks;
            }
            entry.latest_playing_utc = now_ticks;
            entry.last_playing_utc = now_ticks;
        }
        entry.was_playing = s.is_playing;
    }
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
fn score_with_state(
    rec: &mut ReconcileState,
    s: &SmtcRawSession,
    dedicated_playing: bool,
    now_ticks: i64,
) -> i32 {
    let plat = detect_from_app_id(&s.source_app_id);
    let timing = rec.timings.get(&s.session_key).copied().unwrap_or_default();
    let adv = rec
        .store
        .record_timeline_position(&s.session_key, s.position_ticks, now_ticks);
    let artist_trimmed = s.artist.trim();
    score_session(&SessionScoreInputs {
        has_title: !s.title.trim().is_empty(),
        has_artist: !artist_trimmed.is_empty(),
        has_thumbnail: s.has_thumbnail,
        artist_is_non_generic: !artist_trimmed.is_empty()
            && !is_generic_platform_name(artist_trimmed),
        is_spotify: plat == MediaPlatform::Spotify,
        is_music: plat == MediaPlatform::AppleMusic,
        is_youtube: plat == MediaPlatform::YouTube,
        is_browser: plat == MediaPlatform::Browser,
        is_os_current: s.is_os_current,
        dedicated_music_app_playing: dedicated_playing,
        is_active: s.is_playing,
        play_start_age_seconds: age_ticks_secs(now_ticks, timing.play_started_utc),
        latest_playing_age_seconds: age_ticks_secs(now_ticks, timing.latest_playing_utc),
        last_playing_idle_seconds: (!s.is_playing)
            .then(|| age_ticks_secs(now_ticks, timing.last_playing_utc))
            .flatten(),
        timeline_age_seconds: age_ticks_secs(now_ticks, s.last_updated_utc_ticks),
        timeline_boost: adv == TimelineAdvanceResult::Advanced,
        timeline_penalty: adv == TimelineAdvanceResult::Stalled,
    })
}

#[cfg(all(windows, not(miri)))]
fn apply_switch_hysteresis<'a>(
    rec: &mut ReconcileState,
    sessions: &'a [SmtcRawSession],
    best: &'a SmtcRawSession,
    now_ticks: i64,
) -> &'a SmtcRawSession {
    if rec.current_session_key.is_empty() || rec.current_session_key == best.session_key {
        rec.current_session_key.clone_from(&best.session_key);
        rec.pending_best_key.clear();
        return best;
    }
    let Some(curr) = sessions
        .iter()
        .find(|s| s.session_key == rec.current_session_key)
    else {
        rec.current_session_key.clone_from(&best.session_key);
        rec.pending_best_key.clear();
        return best;
    };
    if eval_switch_hold(rec, curr, best, now_ticks) {
        return curr;
    }
    rec.current_session_key.clone_from(&best.session_key);
    rec.pending_best_key.clear();
    best
}

#[cfg(all(windows, not(miri)))]
fn eval_switch_hold(
    rec: &mut ReconcileState,
    curr: &SmtcRawSession,
    best: &SmtcRawSession,
    now_ticks: i64,
) -> bool {
    if rec.pending_best_key != best.session_key {
        rec.pending_best_key.clone_from(&best.session_key);
        rec.pending_started_utc = now_ticks;
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Hysteresis elapsed ticks fit cleanly inside f64 53-bit mantissa"
    )]
    let elapsed_secs =
        ((now_ticks - rec.pending_started_utc).max(0) as f64) / (TICKS_PER_SECOND as f64);
    let curr_plat = detect_from_app_id(&curr.source_app_id);
    let best_timing = rec
        .timings
        .get(&best.session_key)
        .copied()
        .unwrap_or_default();
    let best_recent_play = best_timing.latest_playing_utc > 0
        && (now_ticks - best_timing.latest_playing_utc) < 3 * TICKS_PER_SECOND;
    let fresh_tl =
        rec.store
            .is_recently_advancing(&best.session_key, now_ticks, 4 * TICKS_PER_SECOND);
    should_hold_current_session(&SessionSwitchInputs {
        current_is_premium: matches!(
            curr_plat,
            MediaPlatform::Spotify | MediaPlatform::AppleMusic
        ),
        best_is_os_current: best.is_os_current,
        best_is_recent_latest_playback: best_recent_play,
        current_still_playing: curr.is_playing,
        best_has_fresh_timeline: fresh_tl,
        pending_elapsed_seconds: elapsed_secs,
    })
}

#[cfg(all(windows, not(miri)))]
fn build_progress_snapshot(
    winner: &SmtcRawSession,
    plat: MediaPlatform,
    is_live: bool,
) -> ProgressSnapshot {
    ProgressSnapshot {
        position_ticks: winner.position_ticks,
        duration_ticks: winner.duration_ticks,
        is_playing: winner.is_playing,
        is_youtube: matches!(plat, MediaPlatform::YouTube | MediaPlatform::Browser),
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
