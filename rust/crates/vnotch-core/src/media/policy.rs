//! Browser media ad/junk transition policy, metadata recovery, timing, and publishing policies.

use super::platform::MediaPlatform;

const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
const TICKS_PER_MS: i64 = 10_000;

/// Detection polling cadence mode (`MediaMetadataRecoveryPolicy.SelectDetectionMode`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectionMode {
    /// No active playback (`5000 ms` heartbeat).
    Idle = 0,
    /// Playing or recovering with missing track metadata (`350..3000 ms` poll).
    AwaitingMetadata = 1,
    /// Active event-driven SMTC session (`3000 ms` heartbeat).
    EventDriven = 2,
    /// Throttled browser timeline fallback (`1500 ms` heartbeat).
    ThrottledMedia = 3,
}

/// Inputs for `eval_likely_youtube_ad`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Ad heuristic input aggregates independent browser/session flags"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YouTubeAdEvalInputs<'a> {
    /// Whether active session is a browser session.
    pub is_browser_session: bool,
    /// Whether a stable track was previously published.
    pub has_stable_track: bool,
    /// Last published media source string.
    pub last_source: &'a str,
    /// Last published session instance key.
    pub last_session_key: &'a str,
    /// Current candidate session instance key.
    pub current_session_key: &'a str,
    /// Current candidate track title.
    pub current_track: &'a str,
    /// Current candidate track duration in 100-ns ticks.
    pub current_duration_ticks: i64,
    /// Whether a visible `YouTube` browser window exists.
    pub has_youtube_window: bool,
    /// Whether the candidate track matches the visible `YouTube` window title.
    pub current_track_matches_youtube_window: bool,
    /// UTC ticks when ad transition quarantine started (`0` if inactive).
    pub transition_started_utc_ticks: i64,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
}

/// Result of browser ad or junk metadata transition evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrowserAdTransitionDecision {
    /// Whether to hold the previous stable media info instead of publishing the transient state.
    pub should_hold: bool,
    /// Updated transition start timestamp in UTC ticks (`0` when cleared).
    pub transition_started_utc_ticks: i64,
    /// Whether a transition was already active prior to this call.
    pub was_transition_active: bool,
}

/// Evaluates whether a browser session switch looks like a `YouTube` pre-roll/mid-roll ad.
#[must_use]
pub fn eval_likely_youtube_ad(input: &YouTubeAdEvalInputs<'_>) -> BrowserAdTransitionDecision {
    let was_active = input.transition_started_utc_ticks != 0;
    let last_plat = MediaPlatform::parse(input.last_source);
    let recoverable = matches!(last_plat, MediaPlatform::Browser | MediaPlatform::YouTube);
    let session_changed = !input.last_session_key.trim().is_empty()
        && !input.current_session_key.trim().is_empty()
        && input.last_session_key != input.current_session_key;
    let ad_sized =
        input.current_duration_ticks <= 0 || input.current_duration_ticks <= 2 * TICKS_PER_MINUTE;

    let is_candidate = input.is_browser_session
        && input.has_stable_track
        && recoverable
        && session_changed
        && !input.current_track.trim().is_empty()
        && input.has_youtube_window
        && !input.current_track_matches_youtube_window
        && ad_sized;

    if !is_candidate {
        return BrowserAdTransitionDecision {
            should_hold: false,
            transition_started_utc_ticks: 0,
            was_transition_active: was_active,
        };
    }
    let mut started = input.transition_started_utc_ticks;
    if started == 0 || input.now_utc_ticks < started {
        started = input.now_utc_ticks;
    }
    let should_hold = (input.now_utc_ticks - started) < 45 * TICKS_PER_SECOND;
    BrowserAdTransitionDecision {
        should_hold,
        transition_started_utc_ticks: started,
        was_transition_active: was_active,
    }
}

/// Inputs for [`eval_youtube_junk_metadata`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Junk metadata guard evaluates independent browser/session state flags"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct YouTubeJunkEvalInput<'a> {
    /// Whether active session is a browser session.
    pub is_browser_session: bool,
    /// Whether a stable track was previously published.
    pub has_stable_track: bool,
    /// Last published media source string.
    pub last_source: &'a str,
    /// Whether a visible `YouTube` browser window exists.
    pub has_youtube_window: bool,
    /// UTC ticks when ad transition quarantine started (`0` if inactive).
    pub transition_started_utc_ticks: i64,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
}

/// Evaluates whether transient junk metadata on a browser `YouTube` session should be quarantined.
#[must_use]
pub fn eval_youtube_junk_metadata(input: &YouTubeJunkEvalInput<'_>) -> BrowserAdTransitionDecision {
    let was_active = input.transition_started_utc_ticks != 0;
    let last_plat = MediaPlatform::parse(input.last_source);
    let recoverable = matches!(last_plat, MediaPlatform::Browser | MediaPlatform::YouTube);
    if !(input.is_browser_session
        && input.has_stable_track
        && recoverable
        && input.has_youtube_window)
    {
        return BrowserAdTransitionDecision {
            should_hold: false,
            transition_started_utc_ticks: 0,
            was_transition_active: was_active,
        };
    }
    let mut started = input.transition_started_utc_ticks;
    if started == 0 || input.now_utc_ticks < started {
        started = input.now_utc_ticks;
    }
    let should_hold = (input.now_utc_ticks - started) < 45 * TICKS_PER_SECOND;
    BrowserAdTransitionDecision {
        should_hold,
        transition_started_utc_ticks: started,
        was_transition_active: was_active,
    }
}

/// Inputs for [`should_carry_youtube_source`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CarryYouTubeSourceInput<'a> {
    /// Whether active session is a browser session.
    pub is_browser_session: bool,
    /// Current detected source hint.
    pub hint: &'a str,
    /// Last detected source string.
    pub last_source: &'a str,
    /// Last stable source string.
    pub stable_source: &'a str,
    /// Whether completing an ad transition quarantine window.
    pub is_completing_ad_transition: bool,
}

/// Returns `true` when `YouTube` source label should be preserved across browser transitions.
#[must_use]
pub fn should_carry_youtube_source(input: &CarryYouTubeSourceInput<'_>) -> bool {
    if !input.is_browser_session || !input.hint.eq_ignore_ascii_case("YouTube") {
        return false;
    }
    input.is_completing_ad_transition
        || MediaPlatform::parse(input.last_source) == MediaPlatform::YouTube
        || MediaPlatform::parse(input.stable_source) == MediaPlatform::YouTube
}

/// Inputs for [`select_detection_mode`].
#[derive(Debug, Clone, Copy, Default)]
pub struct DetectionModeInput<'a> {
    /// Whether any media session reports playing state.
    pub is_any_playing: bool,
    /// Current track title.
    pub cur_track: &'a str,
    /// Whether source timeline is throttled.
    pub is_throttled: bool,
    /// Whether a transient session gap recovery is active.
    pub is_session_gap_recovery: bool,
}

/// Computes awaiting-metadata recovery poll interval in 100-ns ticks (`350ms -> 1s -> 3s`).
#[must_use]
pub fn get_awaiting_metadata_poll_interval_ticks(elapsed_ticks: i64) -> i64 {
    let e = elapsed_ticks.max(0);
    if e < 2 * TICKS_PER_SECOND {
        350 * TICKS_PER_MS
    } else if e < 8 * TICKS_PER_SECOND {
        TICKS_PER_SECOND
    } else {
        3 * TICKS_PER_SECOND
    }
}

/// Inputs for [`eval_transient_session_gap`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SessionGapEvalInput<'a> {
    /// Whether a resolved SMTC session exists.
    pub has_resolved_session: bool,
    /// Whether a stable track was previously published.
    pub has_stable_track: bool,
    /// Last published media source string.
    pub last_source: &'a str,
    /// UTC ticks when the empty-session gap began (`0` when unset).
    pub gap_started_utc_ticks: i64,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
}

/// Evaluates whether a transient empty session gap (`<= 2s`) on browser media should hold previous track.
#[must_use]
pub fn eval_transient_session_gap(input: &SessionGapEvalInput<'_>) -> (bool, i64) {
    let plat = MediaPlatform::parse(input.last_source);
    let recoverable = matches!(
        plat,
        MediaPlatform::Browser
            | MediaPlatform::YouTube
            | MediaPlatform::YouTubeMusic
            | MediaPlatform::SoundCloud
    );
    if input.has_resolved_session || !input.has_stable_track || !recoverable {
        return (false, 0);
    }
    let mut started = input.gap_started_utc_ticks;
    if started == 0 || input.now_utc_ticks < started {
        started = input.now_utc_ticks;
    }
    let should_hold = (input.now_utc_ticks - started) < 2 * TICKS_PER_SECOND;
    (should_hold, started)
}

/// Returns `true` if `last_source` receives the extended 4-second empty-metadata hold.
#[must_use]
pub fn is_long_hold_source(last_source: &str) -> bool {
    matches!(last_source, "YouTube" | "SoundCloud" | "Browser")
}

/// Parameters for `evaluate_should_publish`.
#[allow(
    clippy::struct_excessive_bools,
    reason = "Publish decision aggregates independent change-detection flags"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaPublishInputs {
    /// Force publish regardless of delta.
    pub force_refresh: bool,
    /// Metadata changed.
    pub metadata_changed: bool,
    /// Thumbnail changed.
    pub thumbnail_changed: bool,
    /// Play/pause state changed.
    pub playback_changed: bool,
    /// Timeline duration/bounds changed.
    pub timeline_changed: bool,
    /// Media source changed.
    pub source_changed: bool,
    /// Seek capability changed.
    pub seek_capability_changed: bool,
    /// `PiP` window state changed.
    pub pip_changed: bool,
    /// Timeline throttle state changed.
    pub throttle_changed: bool,
    /// Currently throttled.
    pub is_throttled: bool,
    /// Currently playing.
    pub is_playing: bool,
    /// Current position ticks.
    pub position_ticks: i64,
    /// Previously published position ticks.
    pub last_position_ticks: i64,
    /// Current duration ticks.
    pub duration_ticks: i64,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
    /// Startup sync deadline UTC ticks.
    pub startup_sync_until_utc_ticks: i64,
}

/// Evaluates whether the current media state should emit a snapshot to the WPF shell.
#[must_use]
pub fn evaluate_should_publish(p: &MediaPublishInputs) -> bool {
    #[allow(
        clippy::cast_precision_loss,
        reason = "Position delta in ticks matches C++ double math"
    )]
    let pos_diff_sec =
        p.position_ticks.abs_diff(p.last_position_ticks) as f64 / TICKS_PER_SECOND as f64;
    let jump_threshold_sec = if p.is_throttled { 5.0 } else { 1.5 };
    let significant_jump = pos_diff_sec >= jump_threshold_sec;
    let in_startup_sync = p.now_utc_ticks <= p.startup_sync_until_utc_ticks;
    let startup_timeline_sync = in_startup_sync
        && p.is_playing
        && (p.duration_ticks > 0 || p.position_ticks > 0)
        && pos_diff_sec >= 0.2;

    p.force_refresh
        || p.metadata_changed
        || p.thumbnail_changed
        || p.playback_changed
        || p.timeline_changed
        || p.source_changed
        || p.pip_changed
        || significant_jump
        || p.seek_capability_changed
        || p.throttle_changed
        || startup_timeline_sync
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ad_quarantine_and_recovery_policies_match_expected() {
        let dec = eval_likely_youtube_ad(&YouTubeAdEvalInputs {
            is_browser_session: true,
            has_stable_track: true,
            last_source: "YouTube",
            last_session_key: "chrome.exe|track-1",
            current_session_key: "chrome.exe|ad-1",
            current_track: "Sponsored Ad",
            current_duration_ticks: 15 * TICKS_PER_SECOND,
            has_youtube_window: true,
            current_track_matches_youtube_window: false,
            transition_started_utc_ticks: 0,
            now_utc_ticks: 1_000_000_000,
        });
        assert!(dec.should_hold);
        assert!(!dec.was_transition_active);
        assert_eq!(dec.transition_started_utc_ticks, 1_000_000_000);

        assert_eq!(
            get_awaiting_metadata_poll_interval_ticks(1_999 * TICKS_PER_MS),
            350 * TICKS_PER_MS
        );
        assert_eq!(
            get_awaiting_metadata_poll_interval_ticks(2_000 * TICKS_PER_MS),
            TICKS_PER_SECOND
        );
        assert_eq!(
            get_awaiting_metadata_poll_interval_ticks(8_000 * TICKS_PER_MS),
            3 * TICKS_PER_SECOND
        );
    }

    #[test]
    fn evaluate_should_publish_applies_throttled_threshold_without_overflow() {
        let base = MediaPublishInputs {
            force_refresh: false,
            metadata_changed: false,
            thumbnail_changed: false,
            playback_changed: false,
            timeline_changed: false,
            source_changed: false,
            pip_changed: false,
            throttle_changed: false,
            seek_capability_changed: false,
            is_throttled: true,
            is_playing: true,
            position_ticks: 2 * TICKS_PER_SECOND,
            last_position_ticks: 0,
            duration_ticks: 60 * TICKS_PER_SECOND,
            now_utc_ticks: 100,
            startup_sync_until_utc_ticks: 0,
        };
        assert!(!evaluate_should_publish(&base));
        assert!(evaluate_should_publish(&MediaPublishInputs {
            position_ticks: 6 * TICKS_PER_SECOND,
            ..base
        }));
        assert!(evaluate_should_publish(&MediaPublishInputs {
            is_throttled: false,
            ..base
        }));
        assert!(evaluate_should_publish(&MediaPublishInputs {
            position_ticks: 10,
            last_position_ticks: i64::MIN,
            ..base
        }));
    }
}
