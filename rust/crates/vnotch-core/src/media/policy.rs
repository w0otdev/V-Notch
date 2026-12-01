//! Browser media ad/junk transition policy, metadata recovery, timing, and publishing policies.

use super::platform::{MediaPlatform, contains_icase, is_browser_app};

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

/// Selects the active [`DetectionMode`] from playback and track state.
#[must_use]
pub fn select_detection_mode(input: &DetectionModeInput<'_>) -> DetectionMode {
    let empty_track = input.cur_track.trim().is_empty();
    if input.is_session_gap_recovery || (input.is_any_playing && empty_track) {
        return DetectionMode::AwaitingMetadata;
    }
    if !input.is_any_playing || empty_track {
        return DetectionMode::Idle;
    }
    if input.is_throttled {
        DetectionMode::ThrottledMedia
    } else {
        DetectionMode::EventDriven
    }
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

/// Returns `true` when browser window-title fallback metadata lookup is permitted.
#[must_use]
pub fn can_use_browser_window_title_fallback(is_spotify_playing: bool, media_source: &str) -> bool {
    !is_spotify_playing
        && (media_source.trim().is_empty()
            || MediaPlatform::parse(media_source) == MediaPlatform::Browser)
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
        MediaPlatform::Browser | MediaPlatform::YouTube | MediaPlatform::SoundCloud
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

/// Inputs for [`evaluate_empty_metadata_hold`].
#[derive(Debug, Clone, Copy, Default)]
pub struct EmptyMetadataHoldInput<'a> {
    /// Newly observed track title.
    pub new_track: &'a str,
    /// Whether a previously published track exists.
    pub has_last_published: bool,
    /// Previously published track title.
    pub last_published_track: &'a str,
    /// Previously published source string.
    pub last_published_source: &'a str,
    /// UTC ticks when empty-metadata hold began (`0` when unset).
    pub empty_hold_start_utc_ticks: i64,
    /// Previously recorded hold signature.
    pub empty_hold_signature: &'a str,
    /// Current session signature.
    pub candidate_signature: &'a str,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
}

/// Evaluates empty-metadata hold policy (`MediaTimingDecisions.EvaluateEmptyMetadataHold`).
#[must_use]
pub fn evaluate_empty_metadata_hold(input: &EmptyMetadataHoldInput<'_>) -> (bool, i64, String) {
    if !input.new_track.trim().is_empty()
        || !input.has_last_published
        || input.last_published_track.trim().is_empty()
    {
        return (false, 0, String::new());
    }
    let mut started = input.empty_hold_start_utc_ticks;
    let mut sig = input.empty_hold_signature.to_owned();
    if started == 0 || sig != input.candidate_signature || input.now_utc_ticks < started {
        started = input.now_utc_ticks;
        input.candidate_signature.clone_into(&mut sig);
    }
    let hold_limit = if is_long_hold_source(input.last_published_source) {
        4 * TICKS_PER_SECOND
    } else {
        15 * TICKS_PER_SECOND / 10
    };
    let should_hold = (input.now_utc_ticks - started) < hold_limit;
    (should_hold, started, sig)
}

/// Inputs for `should_preserve_soundcloud`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SoundCloudPreserveInputs<'a> {
    /// Current media source string.
    pub media_source: &'a str,
    /// Current track title.
    pub current_track: &'a str,
    /// Current artist name.
    pub current_artist: &'a str,
    /// Source app AUMID.
    pub source_app_id: &'a str,
    /// Current session instance key.
    pub session_key: &'a str,
    /// Previously published media source.
    pub last_source: &'a str,
    /// Previously published session instance key.
    pub last_session_key: &'a str,
    /// Last metadata change timestamp in UTC ticks.
    pub last_meta_change_ticks: i64,
    /// Current timestamp in UTC ticks.
    pub now_ticks: i64,
    /// Whether a per-session source override exists.
    pub has_session_override: bool,
    /// Session source override label.
    pub session_override: &'a str,
    /// Freshness window in seconds.
    pub freshness_seconds: f64,
}

/// Returns `true` when `SoundCloud` classification should be preserved across transient generic `"Browser"` SMTC updates.
#[must_use]
pub fn should_preserve_soundcloud(p: &SoundCloudPreserveInputs<'_>) -> bool {
    if !p.media_source.eq_ignore_ascii_case("Browser")
        || !p.last_source.eq_ignore_ascii_case("SoundCloud")
    {
        return false;
    }
    if p.current_track.trim().is_empty()
        || p.source_app_id.trim().is_empty()
        || !is_browser_app(p.source_app_id)
        || p.session_key.trim().is_empty()
        || p.last_session_key != p.session_key
    {
        return false;
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "Tick delta matches C++ double math"
    )]
    let elapsed_sec = (p.now_ticks - p.last_meta_change_ticks) as f64 / TICKS_PER_SECOND as f64;
    if elapsed_sec > p.freshness_seconds {
        return false;
    }
    if contains_icase(p.current_track, "youtube") || contains_icase(p.current_artist, "youtube") {
        return false;
    }
    if p.has_session_override
        && !p.session_override.is_empty()
        && !p.session_override.eq_ignore_ascii_case("SoundCloud")
    {
        return false;
    }
    true
}

/// Resolves adaptive SMTC heartbeat interval in milliseconds for `mode`.
#[must_use]
pub const fn resolve_heartbeat_interval_ms(mode: DetectionMode) -> i32 {
    match mode {
        DetectionMode::Idle => 5000,
        DetectionMode::AwaitingMetadata | DetectionMode::EventDriven => 3000,
        DetectionMode::ThrottledMedia => 1500,
    }
}

/// Returns `true` when a periodic heartbeat check can be skipped (`AwaitingMetadata` or idle > 10s).
#[must_use]
pub fn should_skip_heartbeat(
    mode: DetectionMode,
    last_event_ticks: i64,
    now_utc_ticks: i64,
) -> bool {
    if mode == DetectionMode::AwaitingMetadata {
        return true;
    }
    if mode == DetectionMode::Idle && last_event_ticks > 0 {
        #[allow(
            clippy::cast_precision_loss,
            reason = "Tick delta matches C++ double math"
        )]
        let elapsed_sec = (now_utc_ticks - last_event_ticks) as f64 / TICKS_PER_SECOND as f64;
        if elapsed_sec > 10.0 {
            return true;
        }
    }
    false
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
        ((p.position_ticks - p.last_position_ticks) as f64 / TICKS_PER_SECOND as f64).abs();
    let significant_jump = pos_diff_sec >= if p.is_throttled { 5.0 } else { 1.5 };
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
        || (significant_jump && !p.is_throttled)
        || p.seek_capability_changed
        || p.throttle_changed
        || startup_timeline_sync
}

/// Extracts `<name>` before `.exe` in `source_app`, if present.
#[must_use]
pub fn extract_process_name(source_app: &str) -> &str {
    let bytes = source_app.as_bytes();
    if bytes.len() < 5 {
        return "";
    }
    for i in 0..=(bytes.len() - 4) {
        if bytes[i..i + 4].eq_ignore_ascii_case(b".exe") {
            let mut start = i;
            while start > 0 && is_proc_name_byte(bytes[start - 1]) {
                start -= 1;
            }
            if start < i {
                return &source_app[start..i];
            }
        }
    }
    ""
}

const fn is_proc_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// Checks whether a Spotify Desktop window caption corrects truncated/swapped SMTC track/artist metadata.
#[must_use]
pub fn evaluate_spotify_secondary_correction<'a>(
    ground_truth: &'a str,
    current_track: &str,
    current_artist: &'a str,
) -> Option<(&'a str, &'a str)> {
    if ground_truth.is_empty() || current_artist.is_empty() {
        return None;
    }
    let artist_has_sep = current_artist.contains(" - ");
    let gt_starts_with_artist_prefix = ground_truth.len() >= current_artist.len() + 3
        && ground_truth.is_char_boundary(current_artist.len())
        && ground_truth[..current_artist.len()].eq_ignore_ascii_case(current_artist)
        && ground_truth[current_artist.len()..].starts_with(" - ");

    if artist_has_sep
        && !gt_starts_with_artist_prefix
        && let Some(first_sep) = ground_truth.find(" - ")
        && first_sep > 0
    {
        let wt_artist = ground_truth[..first_sep].trim();
        let wt_track = ground_truth[first_sep + 3..].trim();
        if !wt_artist.contains(" - ") && !wt_track.is_empty() {
            return Some((wt_track, wt_artist));
        }
    }

    if !current_track.is_empty() && gt_starts_with_artist_prefix {
        let real_track = ground_truth[current_artist.len() + 3..].trim();
        if !real_track.is_empty()
            && !real_track.eq_ignore_ascii_case(current_track)
            && contains_icase(real_track, current_track)
            && real_track.encode_utf16().count() > current_track.encode_utf16().count() + 3
        {
            return Some((real_track, current_artist));
        }
    }
    None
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
}
