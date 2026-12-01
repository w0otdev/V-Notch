//! Event-driven WinRT SMTC (`GlobalSystemMediaTransportControls`) adapter.

use std::sync::atomic::{AtomicU32, Ordering};

use tokio::sync::Notify;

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
    /// True when the OS SMTC session advertises album artwork/thumbnail.
    pub has_thumbnail: bool,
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

#[cfg(all(windows, not(miri)))]
mod winrt_impl {
    use super::{
        DIRTY_CURRENT, DIRTY_MEDIA_PROPS, DIRTY_PLAYBACK, DIRTY_SESSIONS, DIRTY_TIMELINE,
        FILETIME_TO_DOTNET_TICKS, SmtcDirtyFlags, SmtcRawSession, TransportAction,
    };
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;
    use vnotch_core::VnCoreError;
    use windows::Foundation::TypedEventHandler;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as SmtcSession,
        GlobalSystemMediaTransportControlsSessionManager as SmtcManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
    };
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::Interface;

    struct BoundSession {
        session: SmtcSession,
        media_tok: Option<i64>,
        playback_tok: Option<i64>,
        timeline_tok: Option<i64>,
    }

    impl BoundSession {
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
        current_tok: i64,
        bound: HashMap<usize, BoundSession>,
    }

    impl WinRtSmtcAdapter {
        /// Initializes WinRT MTA on the calling worker thread (tolerating already-initialized COM)
        /// and awaits `GlobalSystemMediaTransportControlsSessionManager::RequestAsync()`.
        ///
        /// # Errors
        /// Returns [`VnCoreError::Failure`] if SMTC manager acquisition or handler binding fails.
        pub async fn connect(dirty: Arc<SmtcDirtyFlags>) -> Result<Self, VnCoreError> {
            // SAFETY: Initializing MTA on this Tokio worker thread is idempotent; RPC_E_CHANGED_MODE
            // is harmless because WinRT agile proxies marshal safely across apartments.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            let manager = SmtcManager::RequestAsync()
                .map_err(|e| VnCoreError::Failure(format!("SMTC RequestAsync failed: {e}")))?
                .await
                .map_err(|e| {
                    VnCoreError::Failure(format!("SMTC RequestAsync await failed: {e}"))
                })?;

            let d1 = Arc::clone(&dirty);
            let sessions_tok = manager
                .SessionsChanged(&TypedEventHandler::new(move |_, _| {
                    d1.mark(DIRTY_SESSIONS);
                    Ok(())
                }))
                .map_err(|e| VnCoreError::Failure(format!("SMTC SessionsChanged failed: {e}")))?;

            let d2 = Arc::clone(&dirty);
            let current_tok = manager
                .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                    d2.mark(DIRTY_CURRENT);
                    Ok(())
                }))
                .map_err(|e| {
                    VnCoreError::Failure(format!("SMTC CurrentSessionChanged failed: {e}"))
                })?;

            Ok(Self {
                manager,
                dirty,
                sessions_tok,
                current_tok,
                bound: HashMap::new(),
            })
        }

        /// Reads all active SMTC sessions asynchronously, binding new sessions once and revoking stale hooks.
        ///
        /// # Errors
        /// Returns [`VnCoreError::Failure`] if WinRT enumeration fails.
        pub async fn collect_sessions(&mut self) -> Result<Vec<SmtcRawSession>, VnCoreError> {
            let current_aumid = self
                .manager
                .GetCurrentSession()
                .ok()
                .and_then(|s| s.SourceAppUserModelId().ok())
                .map(|h| h.to_string_lossy());
            let list = self
                .manager
                .GetSessions()
                .map_err(|e| VnCoreError::Failure(format!("SMTC GetSessions failed: {e}")))?;
            let count = list.Size().unwrap_or(0);
            let mut active_ids = HashSet::with_capacity(usize::try_from(count).unwrap_or(0));
            let mut out = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
            for idx in 0..count {
                let Ok(session) = list.GetAt(idx) else {
                    continue;
                };
                let identity = session.as_raw() as usize;
                active_ids.insert(identity);
                self.bind_session_once(identity, &session);
                if let Some(raw) =
                    read_single_session(&session, identity, current_aumid.as_deref()).await
                {
                    out.push(raw);
                }
            }
            self.unbind_stale_sessions(&active_ids);
            Ok(out)
        }

        /// Dispatches a transport command to the matching or current SMTC session.
        ///
        /// # Errors
        /// Returns [`VnCoreError::Failure`] if no session matches or WinRT command fails.
        pub async fn dispatch_transport(
            &self,
            preferred_app_id: Option<&str>,
            action: TransportAction,
            position_ticks: i64,
        ) -> Result<bool, VnCoreError> {
            let target = self.pick_session(preferred_app_id)?;
            let op = match action {
                TransportAction::TogglePlayPause => target.TryTogglePlayPauseAsync(),
                TransportAction::Next => target.TrySkipNextAsync(),
                TransportAction::Previous => target.TrySkipPreviousAsync(),
                TransportAction::Seek => {
                    target.TryChangePlaybackPositionAsync(position_ticks.max(0))
                }
            }
            .map_err(|e| VnCoreError::Failure(format!("SMTC transport failed: {e}")))?;
            op.await
                .map_err(|e| VnCoreError::Failure(format!("SMTC transport await failed: {e}")))
        }

        fn pick_session(&self, preferred_app_id: Option<&str>) -> Result<SmtcSession, VnCoreError> {
            if let Some(pref) = preferred_app_id.filter(|s| !s.is_empty())
                && let Ok(list) = self.manager.GetSessions()
            {
                let count = list.Size().unwrap_or(0);
                for idx in 0..count {
                    if let Ok(sess) = list.GetAt(idx)
                        && sess
                            .SourceAppUserModelId()
                            .is_ok_and(|id| id.to_string_lossy().eq_ignore_ascii_case(pref))
                    {
                        return Ok(sess);
                    }
                }
            }
            self.manager
                .GetCurrentSession()
                .map_err(|e| VnCoreError::Failure(format!("SMTC GetCurrentSession failed: {e}")))
        }

        fn bind_session_once(&mut self, identity: usize, session: &SmtcSession) {
            if self.bound.contains_key(&identity) {
                return;
            }
            let d1 = Arc::clone(&self.dirty);
            let media_tok = session
                .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    d1.mark(DIRTY_MEDIA_PROPS);
                    Ok(())
                }))
                .ok();
            let d2 = Arc::clone(&self.dirty);
            let playback_tok = session
                .PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                    d2.mark(DIRTY_PLAYBACK);
                    Ok(())
                }))
                .ok();
            let d3 = Arc::clone(&self.dirty);
            let timeline_tok = session
                .TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
                    d3.mark(DIRTY_TIMELINE);
                    Ok(())
                }))
                .ok();
            self.bound.insert(
                identity,
                BoundSession {
                    session: session.clone(),
                    media_tok,
                    playback_tok,
                    timeline_tok,
                },
            );
        }

        fn unbind_stale_sessions(&mut self, active_ids: &HashSet<usize>) {
            let stale: Vec<usize> = self
                .bound
                .keys()
                .copied()
                .filter(|id| !active_ids.contains(id))
                .collect();
            for id in stale {
                if let Some(bound) = self.bound.remove(&id) {
                    bound.revoke();
                }
            }
        }
    }

    impl Drop for WinRtSmtcAdapter {
        fn drop(&mut self) {
            for (_, bound) in self.bound.drain() {
                bound.revoke();
            }
            let _ = self.manager.RemoveSessionsChanged(self.sessions_tok);
            let _ = self.manager.RemoveCurrentSessionChanged(self.current_tok);
        }
    }

    async fn read_single_session(
        session: &SmtcSession,
        identity: usize,
        current_aumid: Option<&str>,
    ) -> Option<SmtcRawSession> {
        let source_app_id = session.SourceAppUserModelId().ok()?.to_string_lossy();
        let is_os_current = current_aumid.is_some_and(|cur| cur == source_app_id);
        let (is_playing, playback_rate, is_seek_enabled) = read_playback_info(session);
        let (position_ticks, duration_ticks, seek_start_ticks, last_updated_utc_ticks) =
            read_timeline_fields(session);
        let (title, artist, album, has_thumbnail) = read_media_properties(session).await;

        Some(SmtcRawSession {
            session_key: format!("{source_app_id}|{identity:#x}"),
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
            last_updated_utc_ticks,
        })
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
        let updated = tl.LastUpdatedTime().map_or(0, |dt| {
            dt.UniversalTime.saturating_add(FILETIME_TO_DOTNET_TICKS)
        });
        (
            (pos - start).max(0),
            (end - start).max(0),
            start.max(0),
            updated,
        )
    }

    async fn read_media_properties(session: &SmtcSession) -> (String, String, String, bool) {
        let Ok(op) = session.TryGetMediaPropertiesAsync() else {
            return (String::new(), String::new(), String::new(), false);
        };
        let Ok(props) = op.await else {
            return (String::new(), String::new(), String::new(), false);
        };
        (
            props.Title().map_or_default(|s| s.to_string_lossy()),
            props.Artist().map_or_default(|s| s.to_string_lossy()),
            props.AlbumTitle().map_or_default(|s| s.to_string_lossy()),
            props.Thumbnail().is_ok(),
        )
    }
}

#[cfg(all(windows, not(miri)))]
pub use winrt_impl::WinRtSmtcAdapter;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_flags_coalesce_and_clear_atomically() {
        let flags = SmtcDirtyFlags::new();
        flags.mark(DIRTY_MEDIA_PROPS);
        flags.mark(DIRTY_TIMELINE);
        assert_eq!(flags.take_all(), DIRTY_MEDIA_PROPS | DIRTY_TIMELINE);
        assert_eq!(flags.take_all(), 0);
    }
}
