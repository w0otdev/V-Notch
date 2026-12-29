//! Event-driven WinRT SMTC (`GlobalSystemMediaTransportControls`) adapter.

use std::sync::atomic::{AtomicU32, Ordering};

use tokio::sync::Notify;
use vnotch_core::media::progress::{MediaTransportLogic, RewindDecisionInput};

/// Bitmask flags signalled by WinRT `TypedEventHandler` callbacks without spin-polling.
pub const DIRTY_SESSIONS: u32 = 1 << 0;
/// Active/current OS session changed.
pub const DIRTY_CURRENT: u32 = 1 << 1;
/// Track metadata properties changed.
pub const DIRTY_MEDIA_PROPS: u32 = 1 << 2;
/// Playback state or playback rate changed.
pub const DIRTY_PLAYBACK: u32 = 1 << 3;
/// Timeline bounds or position changed.
pub const DIRTY_TIMELINE: u32 = 1 << 4;

/// Windows FILETIME epoch (`1601-01-01`) offset to `.NET` `DateTime` epoch (`0001-01-01`) in ticks.
pub const FILETIME_TO_DOTNET_TICKS: i64 = 504_911_232_000_000_000;

/// Coalesced atomic dirty-bit + `Notify` wakeup shared between WinRT COM callbacks and Tokio.
#[derive(Debug, Default)]
pub struct SmtcDirtyFlags {
    bits: AtomicU32,
    notify: Notify,
}

impl SmtcDirtyFlags {
    /// Creates an empty dirty-flag notifier.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `mask` bits atomically and wakes the consumer task if previously clean or newly marked.
    pub fn mark(&self, mask: u32) {
        self.bits.fetch_or(mask, Ordering::Release);
        self.notify.notify_one();
    }

    /// Atomically reads and clears all pending dirty bits.
    #[must_use]
    pub fn take_all(&self) -> u32 {
        self.bits.swap(0, Ordering::AcqRel)
    }

    /// Suspends until a WinRT callback marks any dirty bit.
    pub async fn notified(&self) {
        self.notify.notified().await;
    }
}

/// Normalized snapshot of one OS SMTC session.
#[derive(Debug, Clone, Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors independent SMTC playback, focus, seek, and thumbnail flags"
)]
pub struct SmtcRawSession {
    /// Windows AUMID or process identifier.
    pub source_app_id: String,
    /// Stable per-session key (`source_app_id|idx`).
    pub session_key: String,
    /// Track title.
    pub title: String,
    /// Artist string.
    pub artist: String,
    /// Album title.
    pub album: String,
    /// True when playback status is `Playing` (`4`).
    pub is_playing: bool,
    /// True when this session matches `GetCurrentSession()`.
    pub is_os_current: bool,
    /// Position in `.NET` ticks (`pos - start`).
    pub position_ticks: i64,
    /// Duration in `.NET` ticks (`end - start`).
    pub duration_ticks: i64,
    /// Timeline `StartTime` in `.NET` ticks (`0` for VOD, `> 0` for live sliding windows).
    pub seek_start_ticks: i64,
    /// Playback speed multiplier (`1.0` default).
    pub playback_rate: f64,
    /// Whether seek control is enabled.
    pub is_seek_enabled: bool,
    /// Properties captured together with the title, including the exact session's thumbnail.
    #[cfg(all(windows, not(miri)))]
    pub properties:
        Option<windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties>,
    /// True when the OS SMTC session advertises album artwork/thumbnail.
    pub has_thumbnail: bool,
    /// Per-session property revision used to refresh the correct artwork.
    pub media_props_seq: u64,
    /// Timeline `LastUpdatedTime` converted to `.NET` UTC ticks.
    pub last_updated_utc_ticks: i64,
}

/// Transport control action discriminant matching `vn_media_engine_transport`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum TransportAction {
    /// Toggle play / pause (`0`).
    TogglePlayPause = 0,
    /// Skip to next track (`1`).
    Next = 1,
    /// Skip to previous track (`2`).
    Previous = 2,
    /// Seek to `position_ticks` (`3`).
    Seek = 3,
}

impl TransportAction {
    /// Parses a raw ABI `i32` transport action code.
    #[must_use]
    pub const fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::TogglePlayPause),
            1 => Some(Self::Next),
            2 => Some(Self::Previous),
            3 => Some(Self::Seek),
            _ => None,
        }
    }
}

/// Session lookup hint resolved from the active snapshot.
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionHint<'a> {
    /// Exact `source_app_id|ordinal` session identity key when available.
    pub session_key: Option<&'a str>,
    /// Fallback source application AUMID.
    pub app_id: Option<&'a str>,
    /// Active track title hint for disambiguating multi-session apps.
    pub track: Option<&'a str>,
}

/// Result of dispatching an SMTC transport command on the WinRT worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportOutcome {
    /// Command completed directly or via media-key fallback.
    Handled(bool),
    /// Seeked to timeline start/end edge and requires updating progress snapshot to `position_ticks`.
    SeekedToTimelineEdge {
        /// New relative playback position in `.NET` ticks.
        position_ticks: i64,
        /// True when seeking to timeline end (`Next`), false when rewinding to start (`Previous`).
        to_end: bool,
    },
    /// Previous-track fallback requires navigating back in the tracked browser tab via STA UIA.
    BrowserNavigateBack,
}

/// Virtual key code for `VK_MEDIA_NEXT_TRACK`.
#[cfg(all(windows, not(miri)))]
const VK_MEDIA_NEXT_TRACK: u8 = 0xB0;
/// Virtual key code for `VK_MEDIA_PREV_TRACK`.
#[cfg(all(windows, not(miri)))]
const VK_MEDIA_PREV_TRACK: u8 = 0xB1;
/// Virtual key code for `VK_MEDIA_PLAY_PAUSE`.
#[cfg(all(windows, not(miri)))]
const VK_MEDIA_PLAY_PAUSE: u8 = 0xB3;
/// `.NET` ticks per second (`10_000_000`).
const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// Lead before timeline end (`0.2s`) so HTML5 players play through and emit `ended`.
const END_EDGE_LEAD_TICKS: i64 = 2_000_000;

fn compute_end_edge_seek_target(start_ticks: i64, end_ticks: i64) -> Option<i64> {
    (end_ticks > start_ticks).then(|| (end_ticks - END_EDGE_LEAD_TICKS).max(start_ticks))
}

fn should_try_skip(control_enabled: Option<bool>) -> bool {
    control_enabled.unwrap_or(true)
}

#[derive(Debug, Default, Clone)]
pub(crate) struct RewindTracker {
    last_at: Option<std::time::Instant>,
    last_session: String,
}

impl RewindTracker {
    pub(crate) fn reset(&mut self) {
        self.last_at = None;
        self.last_session.clear();
    }

    pub(crate) fn should_rewind(
        &self,
        session_id: &str,
        (has_timeline, pos_ticks, start_ticks, end_ticks): (bool, i64, i64, i64),
        now: std::time::Instant,
    ) -> bool {
        let elapsed = self.last_at.map_or(f64::INFINITY, |prev| {
            now.saturating_duration_since(prev).as_secs_f64()
        });
        let same_session =
            !session_id.is_empty() && session_id.eq_ignore_ascii_case(&self.last_session);
        #[allow(
            clippy::cast_precision_loss,
            reason = "Timeline seconds fit within 53-bit f64 mantissa for >28 years of 100ns ticks"
        )]
        let input = RewindDecisionInput {
            position_seconds: pos_ticks as f64 / TICKS_PER_SECOND,
            start_seconds: start_ticks as f64 / TICKS_PER_SECOND,
            end_seconds: end_ticks as f64 / TICKS_PER_SECOND,
            has_timeline,
            elapsed_since_rewind_seconds: elapsed,
            same_session,
        };
        MediaTransportLogic::should_rewind_with_bounds(input)
    }

    pub(crate) fn record(&mut self, session_id: &str, now: std::time::Instant) {
        self.last_at = Some(now);
        session_id.clone_into(&mut self.last_session);
    }
}

fn compute_seek_target(position_ticks: i64, start_ticks: i64, end_ticks: i64) -> i64 {
    let dur = end_ticks.saturating_sub(start_ticks).max(0);
    let clamped = MediaTransportLogic::clamp_seek_target(position_ticks.max(0), dur);
    start_ticks.max(0).saturating_add(clamped)
}

#[cfg(any(test, all(windows, not(miri))))]
fn stable_session_key(aumid: &str, ordinal: usize) -> String {
    format!("{aumid}|{ordinal}")
}

#[cfg(any(test, all(windows, not(miri))))]
fn extrapolate_live_position(
    (pos, start, end): (i64, i64, i64),
    (updated_utc_ticks, now_utc_ticks): (i64, i64),
    (is_playing, rate): (bool, f64),
) -> i64 {
    if !is_playing || updated_utc_ticks <= 0 || now_utc_ticks <= updated_utc_ticks {
        return pos;
    }
    let elapsed = (now_utc_ticks - updated_utc_ticks).clamp(0, 3_600 * 10_000_000);
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Bounded 1-hour elapsed tick delta fits f64/i64 cleanly"
    )]
    let delta = (elapsed as f64 * rate.clamp(0.0, 8.0)).round() as i64;
    let live = pos.saturating_add(delta);
    if end > start {
        live.clamp(start, end)
    } else {
        live
    }
}

#[cfg(any(test, all(windows, not(miri))))]
fn title_matches_hint(session_title: &str, hint_track: &str) -> bool {
    let a = session_title.trim();
    let b = hint_track.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a.eq_ignore_ascii_case(b)
}

#[cfg(any(test, all(windows, not(miri))))]
#[derive(Debug, Clone, Copy)]
struct SessionCandidate<'a> {
    session_key: &'a str,
    app_id: &'a str,
    title: &'a str,
    is_playing: bool,
}

#[cfg(any(test, all(windows, not(miri))))]
fn select_session_candidate(
    candidates: &[SessionCandidate<'_>],
    hint: SessionHint<'_>,
) -> Option<usize> {
    let key = hint.session_key.filter(|s| !s.is_empty());
    let app = hint.app_id.filter(|s| !s.is_empty());
    let track = hint.track.filter(|s| !s.is_empty());
    if let Some(key) = key {
        return candidates.iter().position(|c| c.session_key == key);
    }
    let app = app?;
    let mut matches = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.app_id.eq_ignore_ascii_case(app));
    let (first, _) = matches.next()?;
    if matches.next().is_none() {
        return Some(first);
    }
    let mut preferred = candidates.iter().enumerate().filter(|(_, c)| {
        c.app_id.eq_ignore_ascii_case(app)
            && track.map_or(c.is_playing, |t| title_matches_hint(c.title, t))
    });
    let (index, _) = preferred.next()?;
    preferred.next().is_none().then_some(index)
}

#[cfg(all(windows, not(miri)))]
fn current_utc_dotnet_ticks() -> i64 {
    const UNIX_EPOCH_DOTNET_TICKS: i64 = 621_355_968_000_000_000;
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = i64::try_from(elapsed.as_nanos() / 100).unwrap_or(0);
    UNIX_EPOCH_DOTNET_TICKS.saturating_add(ticks)
}

#[cfg(all(windows, not(miri)))]
mod winrt_impl {
    use super::{
        DIRTY_CURRENT, DIRTY_MEDIA_PROPS, DIRTY_PLAYBACK, DIRTY_SESSIONS, DIRTY_TIMELINE,
        FILETIME_TO_DOTNET_TICKS, RewindTracker, SessionCandidate, SessionHint, SmtcDirtyFlags,
        SmtcRawSession, TransportAction, TransportOutcome, VK_MEDIA_NEXT_TRACK,
        VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, compute_end_edge_seek_target,
        compute_seek_target, current_utc_dotnet_ticks, extrapolate_live_position,
        select_session_candidate, should_try_skip, stable_session_key,
    };
    use crate::sys::m04::win32_misc::send_extended_key_tap;
    use crate::sys::webcam::devices::WinRtMtaGuard;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use vnotch_core::VnCoreError;
    use vnotch_core::media::platform::is_browser_app;
    use windows::Foundation::TypedEventHandler;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as SmtcSession,
        GlobalSystemMediaTransportControlsSessionManager as SmtcManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
    };

    // A delayed callback or failed revocation must not retain the old engine state.
    pub(super) fn weak_marker(
        dirty: &Arc<SmtcDirtyFlags>,
        mask: u32,
    ) -> impl Fn() + Send + Sync + use<> {
        let weak = Arc::downgrade(dirty);
        move || {
            if let Some(flags) = weak.upgrade() {
                flags.mark(mask);
            }
        }
    }

    struct BoundSession {
        session: SmtcSession,
        source_app_id: String,
        session_key: String,
        media_props_seq: Arc<AtomicU64>,
        media_tok: Option<i64>,
        playback_tok: Option<i64>,
        timeline_tok: Option<i64>,
    }

    impl BoundSession {
        fn bind(
            dirty: &Arc<SmtcDirtyFlags>,
            session: SmtcSession,
            source_app_id: String,
            session_key: String,
        ) -> Self {
            let media_props_seq = Arc::new(AtomicU64::new(0));
            let revision = Arc::clone(&media_props_seq);
            let d1 = weak_marker(dirty, DIRTY_MEDIA_PROPS);
            let media_tok = session
                .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    revision.fetch_add(1, Ordering::Relaxed);
                    d1();
                    Ok(())
                }))
                .ok();
            let d2 = weak_marker(dirty, DIRTY_PLAYBACK);
            let playback_tok = session
                .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                    d2();
                    Ok(())
                }))
                .ok();
            let d3 = weak_marker(dirty, DIRTY_TIMELINE);
            let timeline_tok = session
                .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    d3();
                    Ok(())
                }))
                .ok();
            Self {
                session,
                source_app_id,
                session_key,
                media_props_seq,
                media_tok,
                playback_tok,
                timeline_tok,
            }
        }

        fn revoke(self) {
            if let Some(tok) = self.media_tok {
                let _ = self.session.RemoveMediaPropertiesChanged(tok);
            }
            if let Some(tok) = self.playback_tok {
                let _ = self.session.RemovePlaybackInfoChanged(tok);
            }
            if let Some(tok) = self.timeline_tok {
                let _ = self.session.RemoveTimelinePropertiesChanged(tok);
            }
        }
    }

    /// Live WinRT SMTC session manager handle.
    pub struct WinRtSmtcAdapter {
        manager: SmtcManager,
        dirty: Arc<SmtcDirtyFlags>,
        sessions_tok: i64,
        current_tok: Option<i64>,
        bound: Vec<BoundSession>,
        rebind_pending: bool,
        rewind: RewindTracker,
    }

    impl WinRtSmtcAdapter {
        /// Initializes WinRT MTA on the calling worker thread (tolerating already-initialized COM)
        /// and awaits `GlobalSystemMediaTransportControlsSessionManager::RequestAsync()`.
        ///
        /// # Errors
        /// Returns [`VnCoreError::Failure`] if SMTC manager acquisition or handler binding fails.
        #[expect(
            clippy::too_many_lines,
            reason = "Bind handlers in the manager creation scope"
        )]
        pub async fn connect(dirty: Arc<SmtcDirtyFlags>) -> Result<Self, VnCoreError> {
            WinRtMtaGuard::ensure_thread()?;
            let manager = SmtcManager::RequestAsync()
                .map_err(|e| VnCoreError::Failure(format!("SMTC RequestAsync failed: {e}")))?
                .await
                .map_err(|e| {
                    VnCoreError::Failure(format!("SMTC RequestAsync await failed: {e}"))
                })?;

            let d1 = weak_marker(&dirty, DIRTY_SESSIONS);
            let sessions_tok = manager
                .SessionsChanged(&TypedEventHandler::new(move |_, _| {
                    d1();
                    Ok(())
                }))
                .map_err(|e| VnCoreError::Failure(format!("SMTC SessionsChanged failed: {e}")))?;

            let d2 = weak_marker(&dirty, DIRTY_CURRENT);
            // Arm Drop immediately so a partial subscription is rolled back.
            let mut adapter = Self {
                manager,
                dirty,
                sessions_tok,
                current_tok: None,
                bound: Vec::new(),
                rebind_pending: false,
                rewind: RewindTracker::default(),
            };
            let current_tok = adapter
                .manager
                .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                    d2();
                    Ok(())
                }))
                .map_err(|e| {
                    VnCoreError::Failure(format!("SMTC CurrentSessionChanged failed: {e}"))
                })?;

            adapter.current_tok = Some(current_tok);
            Ok(adapter)
        }

        fn rebind_sessions(&mut self) -> Result<(), VnCoreError> {
            static NEXT_ID: AtomicUsize = AtomicUsize::new(1);
            self.rebind_pending = true;
            let list = self
                .manager
                .GetSessions()
                .map_err(|e| VnCoreError::Failure(format!("SMTC GetSessions failed: {e}")))?;
            let count = list
                .Size()
                .map_err(|e| VnCoreError::Failure(format!("SMTC session count: {e}")))?;
            // Finish enumeration before changing subscriptions. A failed read is not a tab closure.
            let mut live = Vec::new();
            for idx in 0..count {
                let session = list
                    .GetAt(idx)
                    .map_err(|e| VnCoreError::Failure(format!("SMTC session {idx}: {e}")))?;
                let app = session
                    .SourceAppUserModelId()
                    .map_err(|e| VnCoreError::Failure(format!("SMTC source {idx}: {e}")))?;
                live.push((session, app.to_string_lossy()));
            }
            let mut old = std::mem::take(&mut self.bound);
            for (session, app) in live {
                // windows-rs compares COM identity through IUnknown, independent of list order.
                if let Some(index) = old.iter().position(|b| b.session == session) {
                    self.bound.push(old.swap_remove(index));
                } else {
                    let key = stable_session_key(&app, NEXT_ID.fetch_add(1, Ordering::Relaxed));
                    self.bound
                        .push(BoundSession::bind(&self.dirty, session, app, key));
                }
            }
            for obsolete in old {
                obsolete.revoke();
            }
            self.rebind_pending = false;
            Ok(())
        }

        pub(crate) fn has_binding(&self, key: &str) -> bool {
            self.bound.iter().any(|b| b.session_key == key)
        }

        fn current_key(&self) -> Option<&str> {
            let current = self.manager.GetCurrentSession().ok()?;
            if let Some(entry) = self.bound.iter().find(|b| b.session == current) {
                return Some(&entry.session_key);
            }
            let app = current.SourceAppUserModelId().ok()?.to_string_lossy();
            let mut matches = self.bound.iter().filter(|b| b.source_app_id == app);
            let only = matches.next()?;
            matches
                .next()
                .is_none()
                .then_some(only.session_key.as_str())
        }

        /// Reads all active SMTC sessions asynchronously, rebinding handlers only when sessions change.
        ///
        /// # Errors
        /// Returns [`VnCoreError::Failure`] if WinRT enumeration fails.
        pub async fn collect_sessions(
            &mut self,
            force_rebind: bool,
        ) -> Result<Vec<SmtcRawSession>, VnCoreError> {
            if force_rebind || self.rebind_pending || self.bound.is_empty() {
                self.rebind_sessions()?;
            }
            let (out, stale) = read_bound_sessions(&self.bound, self.current_key()).await;
            if stale && !force_rebind {
                self.rebind_sessions()?;
                let (refreshed, _) = read_bound_sessions(&self.bound, self.current_key()).await;
                return Ok(refreshed);
            }
            Ok(out)
        }

        /// Dispatches a transport command to the matching or current SMTC session with smart fallbacks.
        #[expect(
            clippy::too_many_lines,
            reason = "Keep transport fallback order explicit"
        )]
        pub async fn dispatch_transport(
            &mut self,
            hint: SessionHint<'_>,
            action: TransportAction,
            position_ticks: i64,
        ) -> TransportOutcome {
            let target = self.pick_session(hint).await;
            let targeted =
                hint.session_key.is_some() || hint.app_id.is_some() || hint.track.is_some();
            if targeted && target.is_none() {
                return TransportOutcome::Handled(false);
            }
            let session = target.as_ref();
            let outcome = match action {
                TransportAction::TogglePlayPause => TransportOutcome::Handled(match session {
                    Some(sess) => try_toggle_session(sess).await,
                    None => false,
                }),
                TransportAction::Next => self.dispatch_next(session).await,
                TransportAction::Previous => {
                    self.dispatch_previous(session, hint.session_key).await
                }
                TransportAction::Seek => return Self::dispatch_seek(session, position_ticks).await,
            };
            if !matches!(
                outcome,
                TransportOutcome::Handled(false) | TransportOutcome::BrowserNavigateBack
            ) {
                return outcome;
            }
            // Global keys and browser history cannot target a particular SMTC session.
            if targeted
                && (self.rebind_sessions().is_err()
                    || self.bound.len() != 1
                    || session != self.bound.first().map(|entry| &entry.session)
                    || self.current_key()
                        != self.bound.first().map(|entry| entry.session_key.as_str()))
            {
                return TransportOutcome::Handled(false);
            }
            if outcome == TransportOutcome::BrowserNavigateBack {
                return outcome;
            }
            send_extended_key_tap(match action {
                TransportAction::TogglePlayPause => VK_MEDIA_PLAY_PAUSE,
                TransportAction::Next => VK_MEDIA_NEXT_TRACK,
                TransportAction::Previous => VK_MEDIA_PREV_TRACK,
                TransportAction::Seek => return TransportOutcome::Handled(false),
            });
            TransportOutcome::Handled(true)
        }

        async fn dispatch_next(&mut self, target: Option<&SmtcSession>) -> TransportOutcome {
            self.rewind.reset();
            if let Some(sess) = target {
                let (can_next, _) = read_skip_controls(sess);
                // Some browser sessions accept TrySkipNextAsync even when IsNextEnabled is false.
                if should_try_skip(can_next)
                    && let Ok(op) = sess.TrySkipNextAsync()
                    && op.await.is_ok_and(|ok| ok)
                {
                    return TransportOutcome::Handled(true);
                }
                if let Some(pos_ticks) = try_seek_timeline_edge(sess, true).await {
                    return TransportOutcome::SeekedToTimelineEdge {
                        position_ticks: pos_ticks,
                        to_end: true,
                    };
                }
            }
            TransportOutcome::Handled(false)
        }

        async fn dispatch_previous(
            &mut self,
            target: Option<&SmtcSession>,
            key: Option<&str>,
        ) -> TransportOutcome {
            if let Some(sess) = target {
                let aumid = sess
                    .SourceAppUserModelId()
                    .map_or_default(|s| s.to_string_lossy());
                let live_tl = read_live_timeline(sess);
                let (_, _, is_seek_enabled) = read_playback_info(sess);
                let now = std::time::Instant::now();
                if is_seek_enabled
                    && self
                        .rewind
                        .should_rewind(key.unwrap_or(&aumid), live_tl, now)
                    && (try_change_position(sess, live_tl.2.max(0)).await
                        || try_seek_timeline_edge(sess, false).await.is_some())
                {
                    self.rewind.record(key.unwrap_or(&aumid), now);
                    return TransportOutcome::SeekedToTimelineEdge {
                        position_ticks: 0,
                        to_end: false,
                    };
                }
                self.rewind.reset();
                let (_, can_prev) = read_skip_controls(sess);
                if should_try_skip(can_prev)
                    && let Ok(op) = sess.TrySkipPreviousAsync()
                    && op.await.is_ok_and(|ok| ok)
                {
                    return TransportOutcome::Handled(true);
                }
                if is_browser_app(&aumid) {
                    return TransportOutcome::BrowserNavigateBack;
                }
            }
            TransportOutcome::Handled(false)
        }

        async fn dispatch_seek(
            target: Option<&SmtcSession>,
            position_ticks: i64,
        ) -> TransportOutcome {
            let Some(sess) = target else {
                return TransportOutcome::Handled(false);
            };
            let (_, _, start, end) = read_raw_timeline(sess);
            let clamped = compute_seek_target(position_ticks, start, end);
            TransportOutcome::Handled(try_change_position(sess, clamped).await)
        }

        async fn pick_session(&mut self, hint: SessionHint<'_>) -> Option<SmtcSession> {
            if self.bound.is_empty() {
                let _ = self.rebind_sessions();
            }
            if let Some(sess) = select_bound_session(&self.bound, hint).await {
                return Some(sess);
            }
            if self.rebind_sessions().is_ok()
                && let Some(sess) = select_bound_session(&self.bound, hint).await
            {
                return Some(sess);
            }
            if hint.session_key.is_some() || hint.app_id.is_some() || hint.track.is_some() {
                return None;
            }
            self.manager.GetCurrentSession().ok()
        }
    }

    impl Drop for WinRtSmtcAdapter {
        fn drop(&mut self) {
            for bound in self.bound.drain(..) {
                bound.revoke();
            }
            let _ = self.manager.RemoveSessionsChanged(self.sessions_tok);
            if let Some(token) = self.current_tok {
                let _ = self.manager.RemoveCurrentSessionChanged(token);
            }
        }
    }

    async fn read_bound_sessions(
        bound: &[BoundSession],
        current_key: Option<&str>,
    ) -> (Vec<SmtcRawSession>, bool) {
        let mut out = Vec::with_capacity(bound.len());
        let mut stale = false;
        for entry in bound {
            if entry.session.SourceAppUserModelId().is_err() {
                stale = true;
                continue;
            }
            if let Ok(Some(raw)) = tokio::time::timeout(
                std::time::Duration::from_millis(500),
                read_single_session(entry, current_key),
            )
            .await
            {
                out.push(raw);
            }
        }
        (out, stale)
    }

    async fn collect_candidate_titles(
        bound: &[BoundSession],
        hint: SessionHint<'_>,
    ) -> Vec<String> {
        let multi_same_app = hint.app_id.is_some_and(|app| {
            bound
                .iter()
                .filter(|b| b.source_app_id.eq_ignore_ascii_case(app))
                .count()
                > 1
        });
        let need_titles = multi_same_app && hint.track.is_some_and(|t| !t.is_empty());
        let mut titles = Vec::with_capacity(bound.len());
        for entry in bound {
            let title = if need_titles
                && hint
                    .app_id
                    .is_some_and(|a| entry.source_app_id.eq_ignore_ascii_case(a))
            {
                read_session_title(&entry.session).await
            } else {
                String::new()
            };
            titles.push(title);
        }
        titles
    }

    async fn select_bound_session(
        bound: &[BoundSession],
        hint: SessionHint<'_>,
    ) -> Option<SmtcSession> {
        if bound.is_empty() {
            return None;
        }
        if let Some(key) = hint.session_key.filter(|key| !key.is_empty()) {
            return bound
                .iter()
                .find(|b| b.session_key == key)
                .map(|b| b.session.clone());
        }
        let titles = collect_candidate_titles(bound, hint).await;
        let candidates: Vec<SessionCandidate<'_>> = bound
            .iter()
            .zip(&titles)
            .map(|(entry, title)| SessionCandidate {
                session_key: &entry.session_key,
                app_id: &entry.source_app_id,
                title,
                is_playing: read_playback_info(&entry.session).0,
            })
            .collect();
        select_session_candidate(&candidates, hint).map(|idx| bound[idx].session.clone())
    }

    async fn read_session_title(session: &SmtcSession) -> String {
        let Ok(op) = session.TryGetMediaPropertiesAsync() else {
            return String::new();
        };
        tokio::time::timeout(std::time::Duration::from_millis(200), op)
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|p| p.Title().ok())
            .map_or_default(|s| s.to_string_lossy())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Read timing and metadata from one bound session"
    )]
    async fn read_single_session(
        bound: &BoundSession,
        current_key: Option<&str>,
    ) -> Option<SmtcRawSession> {
        let source_app_id = bound.source_app_id.clone();
        let is_os_current = current_key == Some(bound.session_key.as_str());
        let (is_playing, playback_rate, is_seek_enabled) = read_playback_info(&bound.session);
        let (position_ticks, duration_ticks, seek_start_ticks, last_updated_utc_ticks) =
            read_timeline_fields(&bound.session);
        let media_props_seq = bound.media_props_seq.load(Ordering::Relaxed);
        let properties = bound
            .session
            .TryGetMediaPropertiesAsync()
            .ok()?
            .await
            .ok()?;
        let title = properties.Title().map_or_default(|s| s.to_string_lossy());
        let artist = properties.Artist().map_or_default(|s| s.to_string_lossy());
        let album = properties
            .AlbumTitle()
            .map_or_default(|s| s.to_string_lossy());
        let has_thumbnail = properties.Thumbnail().is_ok();

        Some(SmtcRawSession {
            session_key: bound.session_key.clone(),
            source_app_id,
            title,
            artist,
            album,
            is_playing,
            is_os_current,
            position_ticks,
            duration_ticks,
            seek_start_ticks,
            playback_rate,
            is_seek_enabled,
            has_thumbnail,
            properties: has_thumbnail.then_some(properties),
            media_props_seq,
            last_updated_utc_ticks,
        })
    }

    async fn try_play(session: &SmtcSession) -> bool {
        let Ok(op) = session.TryPlayAsync() else {
            return false;
        };
        op.await.is_ok_and(|ok| ok)
    }

    async fn try_pause(session: &SmtcSession) -> bool {
        let Ok(op) = session.TryPauseAsync() else {
            return false;
        };
        op.await.is_ok_and(|ok| ok)
    }

    async fn try_toggle_session(session: &SmtcSession) -> bool {
        let playback = session.GetPlaybackInfo().ok();
        let playing = playback
            .as_ref()
            .and_then(|p| p.PlaybackStatus().ok())
            .is_some_and(|st| st == PlaybackStatus::Playing);
        let controls = playback.as_ref().and_then(|p| p.Controls().ok());
        let can_pause = controls
            .as_ref()
            .and_then(|c| c.IsPauseEnabled().ok())
            .unwrap_or(false);
        let can_play = controls
            .as_ref()
            .and_then(|c| c.IsPlayEnabled().ok())
            .unwrap_or(false);
        if playing && can_pause && try_pause(session).await {
            return true;
        }
        if !playing && can_play && try_play(session).await {
            return true;
        }
        if let Ok(op) = session.TryTogglePlayPauseAsync()
            && op.await.is_ok_and(|ok| ok)
        {
            return true;
        }
        if playing {
            try_pause(session).await
        } else {
            try_play(session).await
        }
    }

    fn read_raw_timeline(session: &SmtcSession) -> (bool, i64, i64, i64) {
        let Ok(tl) = session.GetTimelineProperties() else {
            return (false, 0, 0, 0);
        };
        let pos = tl.Position().map_or(0, |t| t.Duration);
        let start = tl.StartTime().map_or(0, |t| t.Duration);
        let end = tl.EndTime().map_or(0, |t| t.Duration);
        (true, pos, start, end)
    }

    fn read_live_timeline(session: &SmtcSession) -> (bool, i64, i64, i64) {
        let Ok(tl) = session.GetTimelineProperties() else {
            return (false, 0, 0, 0);
        };
        let pos = tl.Position().map_or(0, |t| t.Duration);
        let start = tl.StartTime().map_or(0, |t| t.Duration);
        let end = tl.EndTime().map_or(0, |t| t.Duration);
        let updated = tl.LastUpdatedTime().map_or(0, |dt| {
            dt.UniversalTime.saturating_add(FILETIME_TO_DOTNET_TICKS)
        });
        let (is_playing, rate, _) = read_playback_info(session);
        let live_pos = extrapolate_live_position(
            (pos, start, end),
            (updated, current_utc_dotnet_ticks()),
            (is_playing, rate),
        );
        (true, live_pos, start, end)
    }

    async fn try_change_position(session: &SmtcSession, target_ticks: i64) -> bool {
        let Ok(op) = session.TryChangePlaybackPositionAsync(target_ticks.max(0)) else {
            return false;
        };
        op.await.unwrap_or(false)
    }

    fn read_skip_controls(session: &SmtcSession) -> (Option<bool>, Option<bool>) {
        let controls = session
            .GetPlaybackInfo()
            .ok()
            .and_then(|p| p.Controls().ok());
        let can_next = controls.as_ref().and_then(|c| c.IsNextEnabled().ok());
        let can_prev = controls.as_ref().and_then(|c| c.IsPreviousEnabled().ok());
        (can_next, can_prev)
    }

    async fn try_seek_timeline_edge(session: &SmtcSession, to_end: bool) -> Option<i64> {
        let (has_tl, _, start, end) = read_raw_timeline(session);
        let (is_playing, _, is_seek_enabled) = read_playback_info(session);
        if !has_tl || !is_seek_enabled {
            return None;
        }
        if to_end {
            let target = compute_end_edge_seek_target(start, end)?;
            if !try_change_position(session, target).await
                && (target == end || !try_change_position(session, end).await)
            {
                return None;
            }
            if !is_playing {
                let _ = try_play(session).await;
            }
            Some((end - start).max(0))
        } else if try_change_position(session, start.max(0)).await {
            Some(0)
        } else {
            None
        }
    }

    fn read_playback_info(session: &SmtcSession) -> (bool, f64, bool) {
        let playback = session.GetPlaybackInfo().ok();
        let is_playing = playback
            .as_ref()
            .and_then(|p| p.PlaybackStatus().ok())
            .is_some_and(|st| st == PlaybackStatus::Playing);
        let rate = playback
            .as_ref()
            .and_then(|p| p.PlaybackRate().ok())
            .and_then(|r| r.Value().ok())
            .unwrap_or(1.0);
        let seek_ok = playback
            .as_ref()
            .and_then(|p| p.Controls().ok())
            .and_then(|c| c.IsPlaybackPositionEnabled().ok())
            .unwrap_or(false);
        (is_playing, rate, seek_ok)
    }

    fn read_timeline_fields(session: &SmtcSession) -> (i64, i64, i64, i64) {
        let Ok(tl) = session.GetTimelineProperties() else {
            return (0, 0, 0, 0);
        };
        let pos = tl.Position().map_or(0, |t| t.Duration);
        let start = tl.StartTime().map_or(0, |t| t.Duration);
        let end = tl.EndTime().map_or(0, |t| t.Duration);
        let min_seek = tl.MinSeekTime().map_or(0, |t| t.Duration);
        let max_seek = tl.MaxSeekTime().map_or(0, |t| t.Duration);
        let duration = if end > start {
            end - start
        } else {
            max_seek.max(0)
        };
        let seek_window_start = (min_seek - start).max(0);
        let updated = tl.LastUpdatedTime().map_or(0, |dt| {
            dt.UniversalTime.saturating_add(FILETIME_TO_DOTNET_TICKS)
        });
        ((pos - start).max(0), duration, seek_window_start, updated)
    }
}

#[cfg(all(windows, not(miri)))]
pub use winrt_impl::WinRtSmtcAdapter;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, not(miri)))]
    #[cfg(all(windows, not(miri)))]
    #[test]
    fn residual_smtc_callback_does_not_retain_dirty_state() {
        let dirty = std::sync::Arc::new(SmtcDirtyFlags::new());
        let callback = winrt_impl::weak_marker(&dirty, DIRTY_CURRENT);
        callback();
        assert_ne!(dirty.take_all() & DIRTY_CURRENT, 0);
        assert_eq!(std::sync::Arc::strong_count(&dirty), 1);
        drop(dirty);
        callback();
    }

    #[test]
    fn repeated_smtc_connects_share_one_thread_apartment() {
        use crate::sys::webcam::devices::WinRtMtaGuard;
        WinRtMtaGuard::ensure_thread().unwrap();
        WinRtMtaGuard::ensure_thread().unwrap();
    }

    #[test]
    fn dirty_flags_coalesce_and_clear_atomically() {
        let flags = SmtcDirtyFlags::new();
        flags.mark(DIRTY_MEDIA_PROPS);
        flags.mark(DIRTY_TIMELINE);
        assert_eq!(flags.take_all(), DIRTY_MEDIA_PROPS | DIRTY_TIMELINE);
        assert_eq!(flags.take_all(), 0);
    }

    #[test]
    fn rewind_tracker_rewinds_once_and_skips_consecutive_clicks() {
        let mut tracker = RewindTracker::default();
        let t0 = std::time::Instant::now();
        let tl = (true, 100 * 10_000_000, 0, 200 * 10_000_000);
        assert!(tracker.should_rewind("msedge.exe", tl, t0));
        tracker.record("msedge.exe", t0);

        let t1 = t0 + std::time::Duration::from_millis(500);
        assert!(!tracker.should_rewind("msedge.exe", tl, t1));
        assert!(tracker.should_rewind("Spotify.exe", tl, t1));

        tracker.reset();
        assert!(tracker.should_rewind("msedge.exe", tl, t1));
    }

    #[test]
    fn end_edge_seek_target_and_skip_control_gate_handle_boundaries() {
        assert_eq!(compute_end_edge_seek_target(0, 0), None);
        assert_eq!(compute_end_edge_seek_target(500, 500), None);
        assert_eq!(
            compute_end_edge_seek_target(0, 10 * 10_000_000),
            Some(98_000_000)
        );
        assert_eq!(compute_end_edge_seek_target(1_000, 1_500), Some(1_000));
        assert!(should_try_skip(Some(true)));
        assert!(should_try_skip(None));
        assert!(!should_try_skip(Some(false)));
    }

    #[test]
    fn seek_target_clamps_and_offsets_non_zero_start() {
        assert_eq!(compute_seek_target(-500, 0, 1000), 0);
        assert_eq!(compute_seek_target(1500, 0, 1000), 1000);
        assert_eq!(compute_seek_target(250, 10_000, 11_000), 10_250);
        assert_eq!(compute_seek_target(2_500, 10_000, 11_000), 11_000);
    }

    fn sample_candidates() -> [SessionCandidate<'static>; 3] {
        [
            SessionCandidate {
                session_key: "chrome.exe|0",
                app_id: "chrome.exe",
                title: "Idle Tab Video",
                is_playing: false,
            },
            SessionCandidate {
                session_key: "chrome.exe|1",
                app_id: "chrome.exe",
                title: "Active Song - YouTube",
                is_playing: true,
            },
            SessionCandidate {
                session_key: "Spotify.exe|0",
                app_id: "Spotify.exe",
                title: "Spotify Track",
                is_playing: false,
            },
        ]
    }

    #[test]
    fn stable_session_key_and_candidate_selection_prefer_key_and_title() {
        assert_eq!(stable_session_key("chrome.exe", 0), "chrome.exe|0");
        assert_eq!(stable_session_key("chrome.exe", 1), "chrome.exe|1");
        let list = sample_candidates();
        let pick = |k, app, track| {
            let hint = SessionHint {
                session_key: k,
                app_id: app,
                track,
            };
            select_session_candidate(&list, hint)
        };
        let song = Some("Active Song");
        assert_eq!(
            pick(Some("chrome.exe|1"), Some("chrome.exe"), song),
            Some(1)
        );
        assert_eq!(
            pick(Some("chrome.exe|0"), Some("chrome.exe"), song),
            Some(0)
        );
        assert_eq!(pick(Some("chrome.exe|9"), Some("chrome.exe"), None), None);
        assert_eq!(
            pick(Some("Spotify.exe|0"), Some("Spotify.exe"), Some("Other")),
            Some(2)
        );
    }

    #[test]
    fn extrapolate_live_position_advances_only_while_playing_and_clamps() {
        let t0 = 639_000_000_000_000_000_i64;
        let ten_sec = 10 * 10_000_000_i64;
        let dur = 60 * 10_000_000_i64;
        // Paused session keeps raw position.
        assert_eq!(
            extrapolate_live_position((0, 0, dur), (t0, t0 + ten_sec), (false, 1.0)),
            0
        );
        // Playing session advances by elapsed * rate.
        assert_eq!(
            extrapolate_live_position((0, 0, dur), (t0, t0 + ten_sec), (true, 1.5)),
            15 * 10_000_000
        );
        // Clamps to end bound.
        assert_eq!(
            extrapolate_live_position((0, 0, dur), (t0, t0 + 100 * 10_000_000), (true, 1.0)),
            dur
        );
    }
}
