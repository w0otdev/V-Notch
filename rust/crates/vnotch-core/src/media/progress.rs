//! Timeline position solver, progress prediction engine, and transport seek helpers.

use super::platform::MediaPlatform;

/// Windows `TimeSpan` / `.NET` ticks per millisecond (`10_000`).
pub const TICKS_PER_MILLISECOND: i64 = 10_000;
/// Windows `TimeSpan` / `.NET` ticks per second (`10_000_000`).
pub const TICKS_PER_SECOND: i64 = 10_000_000;
/// Windows `TimeSpan` / `.NET` ticks per minute.
pub const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
/// Windows `TimeSpan` / `.NET` ticks per hour.
pub const TICKS_PER_HOUR: i64 = 60 * TICKS_PER_MINUTE;
/// Windows `TimeSpan` / `.NET` ticks per day.
pub const TICKS_PER_DAY: i64 = 24 * TICKS_PER_HOUR;
/// Maximum track duration treated as finite (`30` days in ticks, matching `TimelinePositionSolver.cpp`).
pub const MAX_FINITE_DURATION_TICKS: i64 = 30 * TICKS_PER_DAY;
/// Default rewind-to-start threshold on previous-track command (3 seconds).
pub const DEFAULT_REWIND_THRESHOLD_MS: i64 = 3_000;
/// Window after a previous-track rewind during which a second press skips to the previous track.
pub const DEFAULT_CONSECUTIVE_REWIND_MS: i64 = 3_000;

const SNAPSHOT_OUT_OF_ORDER_TICKS: i64 = 50 * TICKS_PER_MILLISECOND;
const PAUSE_BACKSTEP_TOLERANCE_TICKS: i64 = 450 * TICKS_PER_MILLISECOND;
const RESUME_BACKSTEP_TOLERANCE_TICKS: i64 = 350 * TICKS_PER_MILLISECOND;
const IGNORE_CORRECTION_TICKS: i64 = 60 * TICKS_PER_MILLISECOND;
const SMOOTH_CORRECTION_TICKS: i64 = 2 * TICKS_PER_SECOND;
const SPOTIFY_SYNC_TICKS: i64 = 500 * TICKS_PER_MILLISECOND;
const SPOTIFY_TRACK_START_TICKS: i64 = 15 * TICKS_PER_SECOND;
const DURATION_CHANGE_SEEK_TICKS: i64 = 650 * TICKS_PER_MILLISECOND;
const USER_SEEK_DEBOUNCE_TICKS: i64 = 2_500 * TICKS_PER_MILLISECOND;
const USER_SEEK_PAUSE_GRACE_TICKS: i64 = 3_200 * TICKS_PER_MILLISECOND;
const PAUSE_CONFIRMATION_TICKS: i64 = 700 * TICKS_PER_MILLISECOND;
const LARGE_SNAP_DEBOUNCE_TICKS: i64 = 600 * TICKS_PER_MILLISECOND;
const BUFFER_STALL_MIN_AGE_TICKS: i64 = 250 * TICKS_PER_MILLISECOND;
const BUFFER_STALL_POS_EPSILON_TICKS: u64 = 40 * (TICKS_PER_MILLISECOND as u64);
const BUFFER_STALL_LEAD_TICKS: i64 = 250 * TICKS_PER_MILLISECOND;
const BUFFER_HOLD_WINDOW_TICKS: i64 = 900 * TICKS_PER_MILLISECOND;
const END_SEEK_SAFETY_MARGIN_TICKS: i64 = 1_500 * TICKS_PER_MILLISECOND;
const ANOMALY_CONFIRM_TICKS: i64 = 450 * TICKS_PER_MILLISECOND;
const EXTERNAL_SEEK_SUPPRESS_TICKS: i64 = 800 * TICKS_PER_MILLISECOND;
const SOURCE_SMOOTH_SECONDS: f64 = 2.0;

/// Render-frame decision returned by [`eval_render_progress_step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum RenderProgressAction {
    /// Apply `next_display_ratio` directly to the progress bar and refresh time text.
    ApplyDirect = 0,
    /// Hold current visual ratio while awaiting anomaly confirmation.
    HoldAnomaly = 1,
    /// Animate an external seek or end-of-track snap toward `next_display_ratio`.
    AnimateExternalSeek = 2,
}

/// Bitflag bit `0`: view is currently visible.
pub const RENDER_FLAG_IS_VISIBLE: u32 = 1 << 0;
/// Bitflag bit `1`: catch-up animation is active.
pub const RENDER_FLAG_IS_CATCH_UP: u32 = 1 << 1;
/// Bitflag bit `2`: source uses browser/web progress tolerances.
pub const RENDER_FLAG_IS_BROWSER_SOURCE: u32 = 1 << 2;
/// Bitflag bit `3`: platform uses browser playback backward tolerance (`0.5s` vs `0.08s`).
pub const RENDER_FLAG_IS_BROWSER_PLAYBACK: u32 = 1 << 3;

/// Per-frame UI progress evaluation inputs for [`eval_render_progress_step`].
#[derive(Debug, Clone, Copy)]
pub struct RenderProgressEvalInput {
    /// Current rendered bar ratio `[0.0, 1.0]`.
    pub display_ratio: f64,
    /// Raw engine target ratio `[0.0, 1.0]`.
    pub raw_target_ratio: f64,
    /// Track duration in `.NET` ticks.
    pub duration_ticks: i64,
    /// Current wall-clock UTC ticks.
    pub render_now_ticks: i64,
    /// External-seek suppression deadline in UTC ticks (`<= 0` when inactive).
    pub suppress_seek_until_ticks: i64,
    /// User-seek backward-allowance deadline in UTC ticks (`<= 0` when inactive).
    pub allow_backward_until_ticks: i64,
    /// Post-seek stabilization backward-block deadline in UTC ticks (`<= 0` when inactive).
    pub block_backward_until_ticks: i64,
    /// Timestamp when an unconfirmed jump anomaly began (`<= 0` when none).
    pub pending_anomaly_since_ticks: i64,
    /// Current engine [`ProgressState`].
    pub state: ProgressState,
    /// Packed `RENDER_FLAG_*` bits.
    pub flags: u32,
}

/// Output produced by [`eval_render_progress_step`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderProgressEvalOutput {
    /// Next visual display ratio `[0.0, 1.0]` (or external-seek animation target).
    pub next_display_ratio: f64,
    /// Updated `pending_anomaly_since_ticks` state (`0` when cleared).
    pub next_pending_anomaly_ticks: i64,
    /// Updated `suppress_seek_until_ticks` deadline.
    pub next_suppress_seek_until_ticks: i64,
    /// Selected [`RenderProgressAction`].
    pub action: RenderProgressAction,
}

/// Playback timeline state matching `VNotch.Services.ProgressState` and `VnProgressState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ProgressState {
    /// No active media session.
    Idle = 0,
    /// Media is buffering or initializing.
    Loading = 1,
    /// Media is actively playing.
    Playing = 2,
    /// Media is paused.
    Paused = 3,
    /// User or external seek stabilization window is active.
    Seeking = 4,
    /// Media playback stopped.
    Stopped = 5,
    /// Timeline state could not be determined.
    Unknown = 6,
}

impl ProgressState {
    /// Converts a raw ABI `i32` state into [`ProgressState`], defaulting unknown values to `Unknown`.
    #[must_use]
    pub const fn from_raw(raw: i32) -> Self {
        match raw {
            0 => Self::Idle,
            1 => Self::Loading,
            2 => Self::Playing,
            3 => Self::Paused,
            4 => Self::Seeking,
            5 => Self::Stopped,
            _ => Self::Unknown,
        }
    }
}

/// Classification of timeline validity for UI progress rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum TimelineAvailability {
    /// Duration and position are not yet known.
    Unknown = 0,
    /// Finite deterministic timeline is available.
    Available = 1,
    /// Live/stream/indeterminate timeline where bounded scrubbing is unavailable.
    Unavailable = 2,
}

/// Pure policy helpers for finite vs. indeterminate timelines.
pub struct MediaTimelinePolicy;

impl MediaTimelinePolicy {
    /// Returns `true` when `duration_ticks` represents a positive finite track duration (`<= 24h`).
    #[must_use]
    pub const fn has_finite_duration(duration_ticks: i64) -> bool {
        duration_ticks > 0 && duration_ticks <= MAX_FINITE_DURATION_TICKS
    }

    /// Returns `true` if either the source reports indeterminate mode or duration is non-finite.
    #[must_use]
    pub const fn is_indeterminate(duration_ticks: i64, reported_indeterminate: bool) -> bool {
        reported_indeterminate || !Self::has_finite_duration(duration_ticks)
    }

    /// Classifies availability of a progress timeline.
    #[must_use]
    pub const fn classify(
        duration_ticks: i64,
        reported_indeterminate: bool,
    ) -> TimelineAvailability {
        if Self::is_indeterminate(duration_ticks, reported_indeterminate) {
            TimelineAvailability::Unavailable
        } else {
            TimelineAvailability::Available
        }
    }
}

fn normalize_playback_rate_raw(reported_rate: f64) -> f64 {
    if !reported_rate.is_finite() || reported_rate <= 0.0 {
        return 1.0;
    }
    reported_rate.clamp(0.5, 2.5)
}

/// Normalizes a reported playback rate matching `ProgressEngine.cpp` (`[0.5, 2.5]` with YT/non-YT deadbands).
#[must_use]
pub fn normalize_playback_rate(reported_rate: f64, is_youtube: bool) -> f64 {
    let mut r = normalize_playback_rate_raw(reported_rate);
    if is_youtube && (r - 1.0).abs() <= 0.12 {
        r = 1.0;
    }
    if (r - 1.0).abs() <= 0.035 { 1.0 } else { r }
}

/// Computes maximum snapshot staleness compensation window matching `ProgressEngine.cpp`.
#[must_use]
pub const fn calculate_max_compensation_window_ticks(is_youtube: bool, duration_ticks: i64) -> i64 {
    if !is_youtube {
        return 10 * TICKS_PER_SECOND;
    }
    if duration_ticks > 0 {
        let dur_win = duration_ticks.saturating_add(5 * TICKS_PER_SECOND);
        let four_hours = 4 * TICKS_PER_HOUR;
        if dur_win < four_hours {
            dur_win
        } else {
            four_hours
        }
    } else {
        2 * TICKS_PER_MINUTE
    }
}

/// Parameters for [`effective_snapshot_position`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Parameter POD mirrors discrete SMTC snapshot boolean flags"
)]
#[derive(Debug, Clone, Copy)]
pub struct EffectiveSnapshotParams {
    /// Reported position in `.NET` ticks.
    pub position_ticks: i64,
    /// Reported duration in `.NET` ticks.
    pub duration_ticks: i64,
    /// Whether playback is currently running.
    pub is_playing: bool,
    /// Whether the source is `YouTube`/browser SMTC.
    pub is_youtube: bool,
    /// Effective indeterminate flag computed by [`MediaTimelinePolicy`].
    pub is_indeterminate_effective: bool,
    /// Normalized playback rate.
    pub playback_rate: f64,
    /// Snapshot timestamp in UTC ticks (`0` when absent).
    pub snapshot_ts_ticks: i64,
    /// Current evaluation UTC ticks.
    pub now_utc_ticks: i64,
}

/// Compensates a reported SMTC snapshot position forward to `now_utc_ticks` (`ProgressEngine.cpp`).
#[must_use]
pub fn effective_snapshot_position(params: EffectiveSnapshotParams) -> i64 {
    compensate_snapshot_age(params, 100 * TICKS_PER_MILLISECOND)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Tick spans <= 30d stay exact within f64 53-bit mantissa"
)]
fn compensate_snapshot_age(params: EffectiveSnapshotParams, min_age: i64) -> i64 {
    let future_limit = params
        .now_utc_ticks
        .saturating_add(250 * TICKS_PER_MILLISECOND);
    if params.is_indeterminate_effective
        || !params.is_playing
        || params.snapshot_ts_ticks <= 0
        || params.snapshot_ts_ticks > future_limit
    {
        return params.position_ticks;
    }
    let age_ticks = params.now_utc_ticks - params.snapshot_ts_ticks;
    if age_ticks <= min_age {
        return params.position_ticks;
    }
    let max_win = calculate_max_compensation_window_ticks(params.is_youtube, params.duration_ticks);
    if age_ticks > max_win {
        return params.position_ticks;
    }
    let norm_rate = normalize_playback_rate_raw(params.playback_rate);
    let age_sec = (age_ticks as f64) / (TICKS_PER_SECOND as f64);
    let delta_ticks = nearbyint_i64(age_sec * norm_rate * (TICKS_PER_SECOND as f64));
    let mut effective = params.position_ticks.saturating_add(delta_ticks);
    if params.duration_ticks > 0 && effective > params.duration_ticks {
        effective = params.duration_ticks;
    }
    effective
}

/// Parameters for [`predict_position`].
#[derive(Debug, Clone, Copy)]
pub struct PredictPositionParams {
    /// Base position in ticks at `base_time_ticks`.
    pub base_pos_ticks: i64,
    /// Base timestamp in UTC ticks (`0` when unset).
    pub base_time_ticks: i64,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
    /// Current playback rate.
    pub playback_rate: f64,
    /// Whether timeline is indeterminate.
    pub is_indeterminate: bool,
    /// Whether playback is active.
    pub is_playing: bool,
    /// Current [`ProgressState`].
    pub state: ProgressState,
}

/// Predicts current playback position in ticks matching `ProgressEngine.cpp`.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    reason = "Tick spans <= 30d stay exact within f64 53-bit mantissa"
)]
pub fn predict_position(params: PredictPositionParams) -> i64 {
    let advancing = !params.is_indeterminate
        && params.is_playing
        && matches!(
            params.state,
            ProgressState::Playing | ProgressState::Seeking
        )
        && params.base_time_ticks > 0;
    if !advancing {
        return params.base_pos_ticks;
    }
    let elapsed_ticks = (params.now_utc_ticks - params.base_time_ticks).max(0);
    let elapsed_sec = (elapsed_ticks as f64) / (TICKS_PER_SECOND as f64);
    let add_ticks = nearbyint_i64(elapsed_sec * params.playback_rate * (TICKS_PER_SECOND as f64));
    params.base_pos_ticks.saturating_add(add_ticks)
}

/// Clamps `pos_ticks` into `[0, dur_ticks]` when `dur_ticks > 0`, otherwise `[0, i64::MAX]`.
#[must_use]
pub const fn clamp_position(pos_ticks: i64, dur_ticks: i64) -> i64 {
    if pos_ticks < 0 {
        return 0;
    }
    if dur_ticks > 0 && pos_ticks > dur_ticks {
        dur_ticks
    } else {
        pos_ticks
    }
}

/// Returns `true` when duration changed beyond proportional jitter tolerance (`ProgressEngine.cpp`).
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    reason = "Track durations fit cleanly in f64 53-bit mantissa"
)]
pub fn did_duration_change(prev_ticks: i64, curr_ticks: i64, is_youtube: bool) -> bool {
    if prev_ticks <= 0 || curr_ticks <= 0 {
        return (prev_ticks > 0) != (curr_ticks > 0);
    }
    let prev_sec = (prev_ticks as f64) / (TICKS_PER_SECOND as f64);
    let curr_sec = (curr_ticks as f64) / (TICKS_PER_SECOND as f64);
    let diff_sec = (curr_sec - prev_sec).abs();
    let pct_threshold: f64 = if is_youtube { 0.05 } else { 0.02 };
    let abs_threshold: f64 = if is_youtube { 3.0 } else { 1.0 };
    diff_sec >= abs_threshold.max(prev_sec * pct_threshold)
}

/// Applies asymmetric drift smoothing (`0.15` / `0.9` with backstep caps) matching `ProgressEngine.cpp`.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    reason = "Tick spans <= 30d stay exact within f64 53-bit mantissa"
)]
pub fn smooth_correction(
    diff_ticks: i64,
    predicted_now_ticks: i64,
    dur_ticks: i64,
    is_youtube: bool,
) -> i64 {
    let diff_sec = (diff_ticks as f64) / (TICKS_PER_SECOND as f64);
    let pred_sec = (predicted_now_ticks as f64) / (TICKS_PER_SECOND as f64);
    if !is_youtube && diff_ticks < 0 {
        let corrected_sec = (pred_sec + diff_sec * 0.15).max(pred_sec - 0.05);
        return clamp_position(
            nearbyint_i64(corrected_sec * (TICKS_PER_SECOND as f64)),
            dur_ticks,
        );
    }
    let mut corrected_sec2 = pred_sec + diff_sec * 0.9;
    if diff_ticks < 0 {
        corrected_sec2 = corrected_sec2.max(pred_sec - 0.4);
    }
    clamp_position(
        nearbyint_i64(corrected_sec2 * (TICKS_PER_SECOND as f64)),
        dur_ticks,
    )
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Rounds finite double into clamped i64 ticks matching std::nearbyint"
)]
fn nearbyint_i64(value: f64) -> i64 {
    if !value.is_finite() {
        return 0;
    }
    value
        .round_ties_even()
        .clamp(i64::MIN as f64, i64::MAX as f64) as i64
}

/// Input parameters for [`TimelinePositionSolver::solve`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Solver input mirrors discrete media timeline flags"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TimelineSolveInput {
    /// Reported position in milliseconds (`< 0` if unknown).
    pub reported_position_ms: i64,
    /// Reported duration in milliseconds (`<= 0` if unknown/live).
    pub reported_duration_ms: i64,
    /// Elapsed milliseconds since the snapshot was captured.
    pub snapshot_age_ms: i64,
    /// Playback speed multiplier (`<= 0` treated as `1.0`).
    pub playback_rate: f64,
    /// Whether playback is currently running.
    pub is_playing: bool,
    /// Whether the media source is live / indeterminate.
    pub is_live: bool,
    /// Whether the source is a browser / `YouTube` tab.
    pub is_browser: bool,
    /// Previous solved position in milliseconds (`< 0` if none).
    pub previous_position_ms: i64,
}

/// Solved timeline position returned by [`TimelinePositionSolver::solve`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineSolveResult {
    /// Clamped solved position in milliseconds.
    pub position_ms: i64,
    /// Normalized duration in milliseconds (`0` when indeterminate).
    pub duration_ms: i64,
    /// Whether timeline should be shown as indeterminate.
    pub is_indeterminate: bool,
    /// Normalized playback rate scaled by `1000` (e.g. `1000` == `1.0x`).
    pub rate_milli: i32,
}

/// Stateless timeline position solver matching `TimelinePositionSolver.cpp`.
pub struct TimelinePositionSolver;

/// Bounds-aware timeline solver input (`TimelinePositionSolver.cpp`).
#[allow(
    clippy::struct_excessive_bools,
    reason = "Matches TimelinePositionSolver.cpp input fields verbatim"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TimelineBoundsSolveInput {
    /// Timeline start bound in seconds.
    pub start_seconds: f64,
    /// Timeline end bound in seconds.
    pub end_seconds: f64,
    /// Max seek bound in seconds.
    pub max_seek_seconds: f64,
    /// Reported position in seconds.
    pub position_seconds: f64,
    /// Snapshot latency in milliseconds.
    pub latency_ms: f64,
    /// Whether this is an initial snapshot or large jump.
    pub is_initial_or_big_change: bool,
    /// Whether this is a newly switched track.
    pub is_new_track: bool,
    /// Whether this comes from a browser timeline track.
    pub is_browser_timeline_track: bool,
    /// Whether live timeline classification flagged indeterminate.
    pub is_live_timeline: bool,
    /// Whether playback is currently active.
    pub is_playing: bool,
    /// Reported playback rate.
    pub playback_rate: f64,
}

/// Solved timeline result in seconds matching `TimelinePositionSolver.cpp`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineBoundsSolveResult {
    /// Solved position in seconds.
    pub position_seconds: f64,
    /// Solved finite duration in seconds (`0.0` when indeterminate).
    pub duration_seconds: f64,
    /// True when timeline is indeterminate / live.
    pub is_indeterminate: bool,
}

/// Stateful live-stream vs VOD timeline classifier (`MediaTimelineClassifier.cpp`).
#[derive(Debug, Clone, Default)]
pub struct MediaTimelineClassifier {
    last_identity: String,
    last_end_seconds: f64,
    last_seek_start_seconds: f64,
    last_growth_offset_seconds: f64,
    offset_count: u32,
    is_live: bool,
}

impl MediaTimelineClassifier {
    /// Creates an empty [`MediaTimelineClassifier`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets cached identity and live growth counters.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Evaluates the next timeline observation and returns `true` when classified live.
    pub fn classify(&mut self, identity: &str, step_and_playing: (f64, f64, f64, bool)) -> bool {
        let (end_seconds, seek_start, offset_seconds, is_playing) = step_and_playing;
        if self.last_identity != identity {
            identity.clone_into(&mut self.last_identity);
            self.last_end_seconds = end_seconds;
            self.last_seek_start_seconds = seek_start;
            self.last_growth_offset_seconds = offset_seconds;
            self.offset_count = 0;
            self.is_live = end_seconds <= 0.0 || end_seconds > 86_400.0 || seek_start > 0.5;
            return self.is_live;
        }
        if end_seconds <= 0.0 || end_seconds > 86_400.0 || seek_start > 0.5 {
            self.is_live = true;
            return true;
        }
        if is_playing
            && (seek_start - self.last_seek_start_seconds > 0.5
                || (end_seconds - self.last_end_seconds > 0.5 && self.last_end_seconds > 0.0))
        {
            self.offset_count = self.offset_count.saturating_add(1);
            self.last_growth_offset_seconds = offset_seconds;
            if self.offset_count >= 2 {
                self.is_live = true;
            }
        } else if self.is_live && (offset_seconds - self.last_growth_offset_seconds) > 12.0 {
            self.is_live = false;
            self.offset_count = 0;
        }
        self.last_end_seconds = end_seconds;
        self.last_seek_start_seconds = seek_start;
        self.is_live
    }
}

/// Bounds-aware rewind evaluation input (`MediaTransportControlService`).
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors MediaTransportControlService rewind cooldown guard parameters"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct RewindDecisionInput {
    /// Current playback position in seconds.
    pub position_seconds: f64,
    /// Timeline start bound in seconds.
    pub start_seconds: f64,
    /// Timeline end bound in seconds.
    pub end_seconds: f64,
    /// Whether timeline properties are available.
    pub has_timeline: bool,
    /// Seconds elapsed since the previous rewind request.
    pub elapsed_since_rewind_seconds: f64,
    /// Whether the active SMTC session matches the previous rewind session.
    pub same_session: bool,
}

/// Tick-accurate input parameters matching `VnTimelineSolveInputs` (`TimelinePositionSolver.cpp`).
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors VnTimelineSolveInputs ABI struct fields verbatim"
)]
#[derive(Debug, Clone, Copy, Default)]
pub struct TimelineSolveTicksInput {
    /// Reported position in `.NET` ticks.
    pub position_ticks: i64,
    /// Timeline start bound in `.NET` ticks.
    pub start_time_ticks: i64,
    /// Timeline end bound in `.NET` ticks.
    pub end_time_ticks: i64,
    /// Max seek time in `.NET` ticks.
    pub max_seek_time_ticks: i64,
    /// SMTC `LastUpdatedTime` converted to `.NET` UTC ticks.
    pub last_updated_utc_ticks: i64,
    /// SMTC `LastUpdatedTime` offset ticks.
    pub last_updated_offset_ticks: i64,
    /// Current evaluation UTC ticks.
    pub now_utc_ticks: i64,
    /// Current evaluation local offset ticks.
    pub now_offset_ticks: i64,
    /// Reported playback rate.
    pub playback_rate: f64,
    /// Live timeline classification flag.
    pub is_live_timeline: bool,
    /// Browser timeline track flag.
    pub is_browser_timeline_track: bool,
    /// Initial snapshot or large track jump flag.
    pub is_initial_or_big_change: bool,
    /// Newly switched track flag.
    pub is_new_track: bool,
    /// Currently playing flag.
    pub is_playing: bool,
}

/// Tick-accurate solved result matching `VnTimelineSolveResult` (`TimelinePositionSolver.cpp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimelineSolveTicksResult {
    /// Solved clamped position in `.NET` ticks.
    pub position_ticks: i64,
    /// Finite duration in `.NET` ticks (`0` when indeterminate).
    pub duration_ticks: i64,
    /// Preserved or updated UTC timestamp ticks.
    pub last_updated_utc_ticks: i64,
    /// Preserved or updated offset ticks.
    pub last_updated_offset_ticks: i64,
    /// Whether the timeline is indeterminate.
    pub is_indeterminate: bool,
}

const fn duration_compensation_window_ticks(duration_ticks: i64) -> i64 {
    let window = if duration_ticks > 0 {
        duration_ticks.saturating_add(5 * TICKS_PER_SECOND)
    } else {
        10 * TICKS_PER_MINUTE
    };
    let four_hours = 4 * TICKS_PER_HOUR;
    if window < four_hours {
        window
    } else {
        four_hours
    }
}

impl TimelinePositionSolver {
    /// Tick-exact `TimelinePositionSolver.cpp` implementation (`vn_timeline_solver_solve`).
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "Track durations <= 30d stay exact inside f64 53-bit mantissa"
    )]
    pub fn solve_ticks(x: &TimelineSolveTicksInput) -> TimelineSolveTicksResult {
        let mut duration = x.end_time_ticks.saturating_sub(x.start_time_ticks);
        if duration <= 0 {
            duration = x.max_seek_time_ticks;
        }
        let indeterminate = MediaTimelinePolicy::is_indeterminate(duration, x.is_live_timeline);
        if !MediaTimelinePolicy::has_finite_duration(duration) {
            duration = 0;
        }
        let (mut chosen_pos, force_start) = resolve_initial_position(x, duration, indeterminate);
        let mut updated_utc = if force_start {
            x.now_utc_ticks
        } else {
            x.last_updated_utc_ticks
        };
        let mut updated_off = if force_start {
            x.now_offset_ticks
        } else {
            x.last_updated_offset_ticks
        };
        if !indeterminate && !force_start && x.is_playing {
            (chosen_pos, updated_utc, updated_off) =
                compensate_solve_latency(x, duration, chosen_pos, (updated_utc, updated_off));
        }
        chosen_pos = clamp_position(chosen_pos, duration);
        TimelineSolveTicksResult {
            position_ticks: chosen_pos,
            duration_ticks: duration,
            last_updated_utc_ticks: updated_utc,
            last_updated_offset_ticks: updated_off,
            is_indeterminate: indeterminate,
        }
    }

    /// Solves seconds-based SMTC bounds by delegating directly to [`Self::solve_ticks`].
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "Tick-to-second division stays well within f64 precision"
    )]
    pub fn solve_bounds(input: TimelineBoundsSolveInput) -> TimelineBoundsSolveResult {
        const REF_NOW_TICKS: i64 = 10_000_000_000;
        let to_ticks = |s: f64| -> i64 { nearbyint_i64(s * (TICKS_PER_SECOND as f64)) };
        let latency_ticks =
            nearbyint_i64(input.latency_ms.max(0.0) * (TICKS_PER_MILLISECOND as f64));
        let solved = Self::solve_ticks(&TimelineSolveTicksInput {
            position_ticks: to_ticks(input.position_seconds),
            start_time_ticks: to_ticks(input.start_seconds),
            end_time_ticks: to_ticks(input.end_seconds),
            max_seek_time_ticks: to_ticks(input.max_seek_seconds),
            last_updated_utc_ticks: REF_NOW_TICKS.saturating_sub(latency_ticks),
            last_updated_offset_ticks: 0,
            now_utc_ticks: REF_NOW_TICKS,
            now_offset_ticks: 0,
            playback_rate: input.playback_rate,
            is_live_timeline: input.is_live_timeline,
            is_browser_timeline_track: input.is_browser_timeline_track,
            is_initial_or_big_change: input.is_initial_or_big_change,
            is_new_track: input.is_new_track,
            is_playing: input.is_playing,
        });
        TimelineBoundsSolveResult {
            position_seconds: (solved.position_ticks as f64) / (TICKS_PER_SECOND as f64),
            duration_seconds: (solved.duration_ticks as f64) / (TICKS_PER_SECOND as f64),
            is_indeterminate: solved.is_indeterminate,
        }
    }

    /// Solves the current display position and duration from raw timeline inputs.
    #[must_use]
    pub fn solve(input: TimelineSolveInput) -> TimelineSolveResult {
        let dur_ticks = input
            .reported_duration_ms
            .saturating_mul(TICKS_PER_MILLISECOND);
        let indeterminate = MediaTimelinePolicy::is_indeterminate(dur_ticks, input.is_live);
        let rate = normalize_playback_rate(input.playback_rate, input.is_browser);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Normalized rate is clamped to [0.1, 16.0], so rate * 1000 fits easily in i32"
        )]
        let rate_milli = (rate * 1_000.0).round() as i32;
        if indeterminate {
            return TimelineSolveResult {
                position_ms: input.reported_position_ms.max(0),
                duration_ms: 0,
                is_indeterminate: true,
                rate_milli,
            };
        }
        Self::solve_finite(input, dur_ticks, rate, rate_milli)
    }

    fn solve_finite(
        input: TimelineSolveInput,
        dur_ticks: i64,
        rate: f64,
        rate_milli: i32,
    ) -> TimelineSolveResult {
        let duration_ms = input.reported_duration_ms.max(0);
        let pos_ticks = input
            .reported_position_ms
            .max(0)
            .saturating_mul(TICKS_PER_MILLISECOND);
        let age_ticks = input
            .snapshot_age_ms
            .max(0)
            .saturating_mul(TICKS_PER_MILLISECOND);
        let solved_ticks = effective_snapshot_position(EffectiveSnapshotParams {
            position_ticks: pos_ticks,
            duration_ticks: dur_ticks,
            is_playing: input.is_playing,
            is_youtube: input.is_browser,
            is_indeterminate_effective: false,
            playback_rate: rate,
            snapshot_ts_ticks: i64::from(age_ticks > 0),
            now_utc_ticks: age_ticks.saturating_add(i64::from(age_ticks > 0)),
        });
        let mut position_ms = solved_ticks / TICKS_PER_MILLISECOND;
        if input.is_playing
            && input.previous_position_ms > position_ms
            && input.previous_position_ms - position_ms < 500
            && input.previous_position_ms <= duration_ms
        {
            position_ms = input.previous_position_ms;
        }
        TimelineSolveResult {
            position_ms,
            duration_ms,
            is_indeterminate: false,
            rate_milli,
        }
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Track durations <= 30d stay exact inside f64 53-bit mantissa"
)]
fn resolve_initial_position(
    x: &TimelineSolveTicksInput,
    duration: i64,
    indeterminate: bool,
) -> (i64, bool) {
    let duration_sec = (duration as f64) / (TICKS_PER_SECOND as f64);
    let rem_ms = ((duration - x.position_ticks) as f64) / (TICKS_PER_MILLISECOND as f64);
    let is_nearly_end = duration_sec > 0.0 && rem_ms < 800.0;
    let is_browser_live_edge = x.is_browser_timeline_track
        && duration > 0
        && (duration - x.position_ticks) <= (5 * TICKS_PER_SECOND);
    let mut chosen = x.position_ticks;
    let mut force_start = false;
    if !indeterminate && !x.is_browser_timeline_track && x.is_new_track && is_nearly_end {
        chosen = 0;
        force_start = true;
    }
    if !indeterminate
        && !is_browser_live_edge
        && x.is_browser_timeline_track
        && x.is_new_track
        && x.is_playing
    {
        let timeline_age = (x.now_utc_ticks - x.last_updated_utc_ticks).max(0);
        let chosen_sec = (chosen as f64) / (TICKS_PER_SECOND as f64);
        let suspicious =
            chosen_sec > 20.0 && (duration_sec <= 0.0 || chosen_sec > duration_sec * 0.2);
        if suspicious && timeline_age > (900 * TICKS_PER_MILLISECOND) {
            chosen = 0;
            force_start = true;
        }
    }
    (chosen, force_start)
}

fn solve_latency_max_window(x: &TimelineSolveTicksInput, duration: i64) -> i64 {
    if x.is_initial_or_big_change {
        duration_compensation_window_ticks(duration)
    } else if x.is_browser_timeline_track {
        2 * TICKS_PER_MINUTE
    } else {
        15 * TICKS_PER_SECOND
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Tick latencies <= 4h stay exact inside f64 53-bit mantissa"
)]
fn compensate_solve_latency(
    x: &TimelineSolveTicksInput,
    duration: i64,
    chosen_pos: i64,
    updated: (i64, i64),
) -> (i64, i64, i64) {
    let (raw_utc, now_utc) = (x.last_updated_utc_ticks, x.now_utc_ticks);
    let latency = now_utc - raw_utc;
    let valid_ts = raw_utc > 0
        && raw_utc <= now_utc.saturating_add(250 * TICKS_PER_MILLISECOND)
        && (0..=solve_latency_max_window(x, duration)).contains(&latency);
    let latency_ms = (latency as f64) / (TICKS_PER_MILLISECOND as f64);
    if !(valid_ts && latency_ms > 100.0) {
        return (chosen_pos, updated.0, updated.1);
    }
    let rate = if x.playback_rate > 0.0 && x.playback_rate.is_finite() {
        x.playback_rate
    } else {
        1.0
    };
    let delta_ticks = nearbyint_i64(
        ((latency as f64) / (TICKS_PER_SECOND as f64)) * rate * (TICKS_PER_SECOND as f64),
    );
    let mut compensated = chosen_pos.saturating_add(delta_ticks);
    if duration > 0 && compensated > duration {
        compensated = duration;
    }
    if compensated > chosen_pos {
        (compensated, now_utc, x.now_offset_ticks)
    } else {
        (chosen_pos, updated.0, updated.1)
    }
}

/// Input snapshot fed into [`ProgressEngine::on_media_snapshot`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Snapshot POD mirrors SMTC media timeline boolean attributes"
)]
#[derive(Debug, Clone, Copy)]
pub struct ProgressSnapshot {
    /// Reported position in `.NET` ticks.
    pub position_ticks: i64,
    /// Reported duration in `.NET` ticks.
    pub duration_ticks: i64,
    /// Whether media is playing.
    pub is_playing: bool,
    /// Whether source is `YouTube`/browser SMTC.
    pub is_youtube: bool,
    /// Reported playback rate.
    pub playback_rate: f64,
    /// Whether seek capability is enabled.
    pub is_seek_enabled: bool,
    /// Whether source explicitly marked timeline indeterminate.
    pub is_indeterminate: bool,
    /// Snapshot timestamp in UTC ticks (`0` when unavailable).
    pub timestamp_utc_ticks: i64,
    /// Monotonic sequence number (`<= 0` when unsequenced).
    pub sequence_number: i64,
}

/// UI frame produced by [`ProgressEngine::ui_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiProgressFrame {
    /// Current clamped position in ticks.
    pub position_ticks: i64,
    /// Track duration in ticks (`0` when indeterminate).
    pub duration_ticks: i64,
    /// Whether UI should show an indeterminate indicator.
    pub show_indeterminate: bool,
    /// Effective UI [`ProgressState`].
    pub state: ProgressState,
    /// Edge-triggered flag set when duration changed since the prior frame.
    pub duration_just_changed: bool,
}

/// Stateful playback progress prediction and smoothing engine (`Services/ProgressEngine.cs`).
#[allow(
    clippy::struct_excessive_bools,
    reason = "State machine preserves independent boolean flags matching Services/ProgressEngine.cs"
)]
#[derive(Debug, Clone, Copy)]
pub struct ProgressEngine {
    state: ProgressState,
    base_position_ticks: i64,
    base_time_utc_ticks: i64,
    duration_ticks: i64,
    is_playing: bool,
    playback_rate: f64,
    rate_multiplier: f64,
    rate_converge_until_utc_ticks: i64,
    is_indeterminate: bool,
    is_seek_enabled: bool,
    duration_just_changed: bool,
    is_youtube: bool,
    last_snapshot_ts_utc_ticks: i64,
    last_snapshot_sequence: i64,
    last_snapshot_position_ticks: i64,
    last_snapshot_is_playing: bool,
    seek_debounce_end_utc_ticks: i64,
    previous_track_request_until_utc_ticks: i64,
    seek_pause_grace_until_utc_ticks: i64,
    pending_pause_confirmation: bool,
    pending_pause_started_utc_ticks: i64,
    pending_pause_position_ticks: i64,
}

impl Default for ProgressEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgressEngine {
    /// Creates an idle [`ProgressEngine`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: ProgressState::Idle,
            base_position_ticks: 0,
            base_time_utc_ticks: 0,
            duration_ticks: 0,
            is_playing: false,
            playback_rate: 1.0,
            rate_multiplier: 1.0,
            rate_converge_until_utc_ticks: 0,
            is_indeterminate: false,
            is_seek_enabled: false,
            duration_just_changed: false,
            is_youtube: false,
            last_snapshot_ts_utc_ticks: 0,
            last_snapshot_sequence: -1,
            last_snapshot_position_ticks: 0,
            last_snapshot_is_playing: false,
            seek_debounce_end_utc_ticks: 0,
            previous_track_request_until_utc_ticks: 0,
            seek_pause_grace_until_utc_ticks: 0,
            pending_pause_confirmation: false,
            pending_pause_started_utc_ticks: 0,
            pending_pause_position_ticks: 0,
        }
    }

    /// Resets the engine to its initial idle state.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Processes a new SMTC/browser progress snapshot at `now_utc_ticks`.
    pub fn on_media_snapshot(&mut self, snapshot: ProgressSnapshot, now_utc_ticks: i64) {
        self.on_platform_snapshot(snapshot, now_utc_ticks, MediaPlatform::Unknown);
    }

    /// Reconciles a timeline update using the selected player's clock behavior.
    pub fn on_platform_snapshot(
        &mut self,
        snapshot: ProgressSnapshot,
        now_utc_ticks: i64,
        platform: MediaPlatform,
    ) {
        let snap_ts = snapshot.timestamp_utc_ticks;
        if self.is_snapshot_stale_or_duplicate(snapshot, snap_ts) {
            return;
        }
        let spotify = platform == MediaPlatform::Spotify && !snapshot.is_youtube;
        let effective_pos = self.effective_snapshot_pos(snapshot, spotify, now_utc_ticks);
        let sync_spotify =
            spotify && self.should_sync_spotify_clock(snapshot, effective_pos, now_utc_ticks);
        if !sync_spotify && self.is_anomalous_backward_jump(snapshot, effective_pos, now_utc_ticks)
        {
            return;
        }
        let prev_duration = self.duration_ticks;
        let prev_snap = (
            self.last_snapshot_ts_utc_ticks,
            self.last_snapshot_position_ticks,
        );
        let mode_changed = self.has_timeline_mode_changed(snapshot);
        self.update_snapshot_metadata(snapshot, snap_ts);

        if mode_changed {
            self.rebase_on_mode_change(snapshot, effective_pos, now_utc_ticks);
        } else if self.handle_duration_change(
            (prev_duration, snapshot.is_playing),
            effective_pos,
            now_utc_ticks,
        ) {
        } else if !snapshot.is_playing {
            self.handle_paused_snapshot(snapshot, prev_snap.0, now_utc_ticks);
        } else if sync_spotify {
            self.set_clock_position(self.clamp_pos(effective_pos), now_utc_ticks);
        } else if !self.handle_resume_snapshot(snapshot, effective_pos, now_utc_ticks) {
            self.apply_drift_correction(
                (effective_pos, now_utc_ticks),
                (snapshot, spotify),
                prev_snap,
            );
        }
    }

    fn finish_seek_debounce(&mut self) {
        if self.state == ProgressState::Seeking {
            self.state = ProgressState::Playing;
            self.seek_pause_grace_until_utc_ticks = 0;
        }
    }

    /// Records a user-initiated seek to `position_ticks`.
    pub fn notify_user_seek(
        &mut self,
        position_ticks: i64,
        is_playing: Option<bool>,
        now_utc_ticks: i64,
    ) {
        let clamped = self.clamp_pos(position_ticks);
        let fallback_play = self.is_playing
            && !matches!(self.state, ProgressState::Paused | ProgressState::Stopped);
        let should_play = is_playing.unwrap_or(fallback_play);
        self.state = ProgressState::Seeking;
        self.is_playing = should_play;
        self.base_position_ticks = clamped;
        self.base_time_utc_ticks = now_utc_ticks;
        self.rate_multiplier = 1.0;
        self.rate_converge_until_utc_ticks = 0;
        self.seek_debounce_end_utc_ticks = now_utc_ticks.saturating_add(USER_SEEK_DEBOUNCE_TICKS);
        self.seek_pause_grace_until_utc_ticks =
            now_utc_ticks.saturating_add(USER_SEEK_PAUSE_GRACE_TICKS);
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
    }

    /// Returns the active seeking position when `self.state == ProgressState::Seeking`.
    #[must_use]
    pub const fn seeking_position_ticks(&self) -> Option<i64> {
        if matches!(self.state, ProgressState::Seeking) {
            Some(self.base_position_ticks)
        } else {
            None
        }
    }

    /// Evaluates the current clamped playback position at `now_utc_ticks` without consuming edge flags.
    #[must_use]
    pub fn current_position_ticks(&self, now_utc_ticks: i64) -> i64 {
        self.clamp_pos(self.predict_pos(now_utc_ticks))
    }

    /// Returns `true` when active playback/seek animation requires continuous frame ticks.
    #[must_use]
    pub const fn requires_updates(&self) -> bool {
        !self.is_indeterminate
            && self.is_playing
            && matches!(self.state, ProgressState::Playing | ProgressState::Seeking)
    }

    /// Evaluates a lock-free [`UiProgressFrame`] snapshot without mutating state or consuming edge flags.
    #[must_use]
    pub fn peek_ui_frame(&self, now_utc_ticks: i64) -> UiProgressFrame {
        let mut settled_state = self.state;
        if self.pending_pause_confirmation
            && now_utc_ticks.saturating_sub(self.pending_pause_started_utc_ticks)
                >= PAUSE_CONFIRMATION_TICKS
        {
            settled_state = ProgressState::Paused;
        }
        if settled_state == ProgressState::Seeking
            && !self.is_playing
            && now_utc_ticks >= self.seek_debounce_end_utc_ticks
            && now_utc_ticks >= self.seek_pause_grace_until_utc_ticks
        {
            settled_state = ProgressState::Paused;
        }
        let ui_state = if matches!(
            settled_state,
            ProgressState::Seeking | ProgressState::Playing
        ) && !self.is_playing
        {
            ProgressState::Paused
        } else {
            settled_state
        };
        UiProgressFrame {
            position_ticks: self.clamp_pos(self.predict_pos(now_utc_ticks)),
            duration_ticks: self.duration_ticks,
            show_indeterminate: self.is_indeterminate,
            state: ui_state,
            duration_just_changed: false,
        }
    }

    /// Computes the current [`UiProgressFrame`] and clears the edge-triggered duration flag.
    pub fn ui_frame(&mut self, now_utc_ticks: i64) -> UiProgressFrame {
        if self.pending_pause_confirmation
            && now_utc_ticks.saturating_sub(self.pending_pause_started_utc_ticks)
                >= PAUSE_CONFIRMATION_TICKS
        {
            self.pending_pause_confirmation = false;
            self.state = ProgressState::Paused;
        }
        if self.state == ProgressState::Seeking
            && !self.is_playing
            && now_utc_ticks >= self.seek_debounce_end_utc_ticks
            && now_utc_ticks >= self.seek_pause_grace_until_utc_ticks
        {
            self.state = ProgressState::Paused;
        }
        let pos = self.clamp_pos(self.predict_pos(now_utc_ticks));
        let dur_changed = self.duration_just_changed;
        self.duration_just_changed = false;
        let ui_state = if matches!(self.state, ProgressState::Seeking | ProgressState::Playing)
            && !self.is_playing
        {
            ProgressState::Paused
        } else {
            self.state
        };
        UiProgressFrame {
            position_ticks: pos,
            duration_ticks: self.duration_ticks,
            show_indeterminate: self.is_indeterminate,
            state: ui_state,
            duration_just_changed: dur_changed,
        }
    }

    fn effective_snapshot_pos(
        &self,
        snapshot: ProgressSnapshot,
        spotify: bool,
        now_utc_ticks: i64,
    ) -> i64 {
        let snap_ts = snapshot.timestamp_utc_ticks;
        let indet = MediaTimelinePolicy::is_indeterminate(
            snapshot.duration_ticks,
            snapshot.is_indeterminate,
        );
        let params = EffectiveSnapshotParams {
            position_ticks: snapshot.position_ticks,
            duration_ticks: snapshot.duration_ticks,
            is_playing: snapshot.is_playing
                && (self.is_playing || snap_ts > self.base_time_utc_ticks),
            is_youtube: snapshot.is_youtube,
            is_indeterminate_effective: indet,
            playback_rate: snapshot.playback_rate,
            snapshot_ts_ticks: snap_ts,
            now_utc_ticks,
        };
        if spotify {
            compensate_snapshot_age(params, 0)
        } else {
            effective_snapshot_position(params)
        }
    }

    fn is_snapshot_stale_or_duplicate(&self, snapshot: ProgressSnapshot, snap_ts: i64) -> bool {
        if snapshot.sequence_number > 0 && snapshot.sequence_number <= self.last_snapshot_sequence {
            return true;
        }
        let play_changed = snapshot.is_playing != self.last_snapshot_is_playing;
        let mode_changed = self.has_timeline_mode_changed(snapshot);
        let stopping =
            !snapshot.is_playing && (self.is_playing || self.state == ProgressState::Seeking);
        if self.last_snapshot_ts_utc_ticks <= 0 || play_changed || mode_changed || stopping {
            return false;
        }
        if snap_ts < self.last_snapshot_ts_utc_ticks - SNAPSHOT_OUT_OF_ORDER_TICKS {
            return true;
        }
        snapshot.duration_ticks == self.duration_ticks
            && snapshot.is_seek_enabled == self.is_seek_enabled
            && snap_ts == self.last_snapshot_ts_utc_ticks
            && snapshot
                .position_ticks
                .abs_diff(self.last_snapshot_position_ticks)
                < 100 * TICKS_PER_MILLISECOND as u64
    }

    fn is_fresh_player_stamp(&self, snap_ts: i64, now_utc_ticks: i64) -> bool {
        snap_ts
            > self
                .last_snapshot_ts_utc_ticks
                .saturating_add(TICKS_PER_SECOND)
            && now_utc_ticks.saturating_sub(snap_ts).abs() <= 2 * TICKS_PER_SECOND
    }

    fn is_likely_duration_switch(&self, new_duration_ticks: i64) -> bool {
        let dur_delta = new_duration_ticks.abs_diff(self.duration_ticks);
        let min_switch_ticks = u64::try_from(5 * TICKS_PER_SECOND).unwrap_or(50_000_000);
        let scaled_switch_ticks = u64::try_from((self.duration_ticks.max(0)) / 10).unwrap_or(0);
        new_duration_ticks > 0 && dur_delta > scaled_switch_ticks.max(min_switch_ticks)
    }

    fn is_anomalous_backward_jump(
        &self,
        snapshot: ProgressSnapshot,
        effective_pos: i64,
        now_utc_ticks: i64,
    ) -> bool {
        if !snapshot.is_playing
            || self.has_timeline_mode_changed(snapshot)
            || self.is_indeterminate
            || self.base_time_utc_ticks <= 0
            || !self.is_playing
            || self.duration_ticks <= 0
        {
            return false;
        }
        let predicted = self.predict_pos(now_utc_ticks);
        let backward_diff = predicted - effective_pos;
        let expected_prev = now_utc_ticks < self.previous_track_request_until_utc_ticks;
        let is_false_zero = !self
            .is_fresh_player_stamp(snapshot.timestamp_utc_ticks, now_utc_ticks)
            && effective_pos < TICKS_PER_SECOND
            && predicted > 15 * TICKS_PER_SECOND;
        let near_end = predicted >= self.duration_ticks - 2 * TICKS_PER_SECOND;
        if is_false_zero && !near_end && !expected_prev && self.state != ProgressState::Seeking {
            return true;
        }
        let likely_switch = self.is_likely_duration_switch(snapshot.duration_ticks);
        let likely_seek_back =
            backward_diff > 5 * TICKS_PER_SECOND || self.state == ProgressState::Seeking;
        let threshold = if snapshot.is_youtube {
            2 * TICKS_PER_SECOND
        } else {
            500 * TICKS_PER_MILLISECOND
        };
        backward_diff > threshold && !likely_switch && !likely_seek_back && !expected_prev
    }

    fn update_snapshot_metadata(&mut self, snapshot: ProgressSnapshot, snap_ts: i64) {
        if snap_ts > self.last_snapshot_ts_utc_ticks
            || (!snapshot.is_playing && self.last_snapshot_is_playing)
        {
            self.last_snapshot_ts_utc_ticks = snap_ts;
        }
        if snapshot.sequence_number > self.last_snapshot_sequence {
            self.last_snapshot_sequence = snapshot.sequence_number;
        }
        self.last_snapshot_position_ticks = snapshot.position_ticks;
        self.last_snapshot_is_playing = snapshot.is_playing;
        self.duration_ticks = if MediaTimelinePolicy::has_finite_duration(snapshot.duration_ticks) {
            snapshot.duration_ticks
        } else {
            0
        };
        self.is_indeterminate = MediaTimelinePolicy::is_indeterminate(
            snapshot.duration_ticks,
            snapshot.is_indeterminate,
        );
        self.is_seek_enabled = snapshot.is_seek_enabled;
        self.is_youtube = snapshot.is_youtube;
        if snapshot.is_playing {
            self.playback_rate =
                normalize_playback_rate(snapshot.playback_rate, snapshot.is_youtube);
        }
        if snapshot.is_playing && self.pending_pause_confirmation {
            self.pending_pause_confirmation = false;
            self.pending_pause_started_utc_ticks = 0;
        }
    }

    fn rebase_on_mode_change(
        &mut self,
        snapshot: ProgressSnapshot,
        effective_pos: i64,
        now_utc_ticks: i64,
    ) {
        self.duration_just_changed = true;
        self.last_snapshot_ts_utc_ticks = snapshot.timestamp_utc_ticks;
        self.base_position_ticks = self.clamp_pos(effective_pos);
        self.base_time_utc_ticks = now_utc_ticks;
        self.rate_multiplier = 1.0;
        self.rate_converge_until_utc_ticks = 0;
        self.is_playing = snapshot.is_playing;
        self.state = if snapshot.is_playing {
            ProgressState::Playing
        } else {
            ProgressState::Paused
        };
        self.seek_debounce_end_utc_ticks = 0;
        self.seek_pause_grace_until_utc_ticks = 0;
        self.previous_track_request_until_utc_ticks = 0;
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
        self.pending_pause_position_ticks = 0;
    }

    fn handle_duration_change(
        &mut self,
        prev_and_playing: (i64, bool),
        effective_pos: i64,
        now_utc_ticks: i64,
    ) -> bool {
        let (prev_duration, snapshot_is_playing) = prev_and_playing;
        let changed = !self.is_indeterminate
            && did_duration_change(prev_duration, self.duration_ticks, self.is_youtube);
        self.duration_just_changed |= changed;
        if !(changed && snapshot_is_playing) {
            return false;
        }
        let predicted = self.clamp_pos(self.predict_pos(now_utc_ticks));
        let restart_limit = if self.duration_ticks > 0 {
            ((self.duration_ticks * 15) / 100).min(5 * TICKS_PER_SECOND)
        } else {
            5 * TICKS_PER_SECOND
        };
        let likely_restart = effective_pos <= restart_limit;
        let outside_new =
            self.duration_ticks > 0 && predicted > self.duration_ticks + TICKS_PER_SECOND;
        if likely_restart || outside_new {
            self.base_position_ticks = self.clamp_pos(effective_pos);
            self.base_time_utc_ticks = now_utc_ticks;
            self.rate_multiplier = 1.0;
            self.rate_converge_until_utc_ticks = 0;
            self.is_playing = true;
            self.state = ProgressState::Playing;
            self.seek_debounce_end_utc_ticks =
                now_utc_ticks.saturating_add(DURATION_CHANGE_SEEK_TICKS);
            return true;
        }
        false
    }

    fn handle_paused_snapshot(
        &mut self,
        snapshot: ProgressSnapshot,
        previous_ts: i64,
        now_utc_ticks: i64,
    ) {
        let in_seek = now_utc_ticks < self.seek_debounce_end_utc_ticks
            || now_utc_ticks < self.seek_pause_grace_until_utc_ticks;
        if in_seek && self.state == ProgressState::Seeking {
            let observed = self.clamp_pos(snapshot.position_ticks);
            if observed > self.base_position_ticks {
                self.base_position_ticks = observed;
            }
            self.is_playing = false;
            self.base_time_utc_ticks = now_utc_ticks;
            return;
        }
        let mut paused_pos = self.clamp_pos(snapshot.position_ticks);
        if !self.is_indeterminate
            && snapshot.timestamp_utc_ticks <= previous_ts
            && self.process_pending_pause(&mut paused_pos, now_utc_ticks)
        {
            return;
        }
        self.is_playing = false;
        self.state = ProgressState::Paused;
        self.base_position_ticks = paused_pos;
        self.base_time_utc_ticks = now_utc_ticks;
        self.rate_multiplier = 1.0;
        self.rate_converge_until_utc_ticks = 0;
        self.seek_debounce_end_utc_ticks = 0;
        self.seek_pause_grace_until_utc_ticks = 0;
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
    }

    fn process_pending_pause(&mut self, paused_pos: &mut i64, now_utc_ticks: i64) -> bool {
        if !self.is_playing
            && !matches!(self.state, ProgressState::Playing | ProgressState::Seeking)
        {
            self.pending_pause_confirmation = false;
            self.pending_pause_started_utc_ticks = 0;
            return false;
        }
        let predicted = self.clamp_pos(self.predict_pos(now_utc_ticks));
        if *paused_pos < predicted.saturating_sub(PAUSE_BACKSTEP_TOLERANCE_TICKS) {
            *paused_pos = predicted;
        }
        if !self.pending_pause_confirmation {
            self.pending_pause_confirmation = true;
            self.pending_pause_started_utc_ticks = now_utc_ticks;
        }
        self.pending_pause_position_ticks = *paused_pos;
        self.is_playing = false;
        self.base_position_ticks = *paused_pos;
        self.base_time_utc_ticks = now_utc_ticks;
        self.rate_multiplier = 1.0;
        self.rate_converge_until_utc_ticks = 0;
        if now_utc_ticks.saturating_sub(self.pending_pause_started_utc_ticks)
            < PAUSE_CONFIRMATION_TICKS
        {
            return true;
        }
        *paused_pos = self.pending_pause_position_ticks;
        false
    }

    fn handle_resume_snapshot(
        &mut self,
        snapshot: ProgressSnapshot,
        effective_pos: i64,
        now_utc_ticks: i64,
    ) -> bool {
        if self.is_playing && matches!(self.state, ProgressState::Playing | ProgressState::Seeking)
        {
            return false;
        }
        let in_seek_debounce = self.state == ProgressState::Seeking
            && now_utc_ticks < self.seek_debounce_end_utc_ticks;
        let start_pos = self.resolve_resume_start_pos(snapshot, effective_pos, in_seek_debounce);
        self.is_playing = true;
        self.state = if in_seek_debounce {
            ProgressState::Seeking
        } else {
            ProgressState::Playing
        };
        self.base_position_ticks = start_pos;
        self.base_time_utc_ticks = now_utc_ticks;
        self.rate_multiplier = 1.0;
        self.rate_converge_until_utc_ticks = 0;
        if !in_seek_debounce {
            self.seek_pause_grace_until_utc_ticks = 0;
        }
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
        true
    }

    fn resolve_resume_start_pos(
        &self,
        snapshot: ProgressSnapshot,
        effective_pos: i64,
        in_seek_debounce: bool,
    ) -> i64 {
        let mut start_pos = self.clamp_pos(effective_pos);
        if self.base_time_utc_ticks > 0
            && start_pos
                < self
                    .base_position_ticks
                    .saturating_sub(RESUME_BACKSTEP_TOLERANCE_TICKS)
        {
            start_pos = self.base_position_ticks;
        }
        // The first snapshot has no previous playback state to resume from.
        if self.base_time_utc_ticks > 0
            && !in_seek_debounce
            && self.duration_ticks > 0
            && snapshot.position_ticks < 5 * TICKS_PER_SECOND
            && effective_pos > (self.duration_ticks * 8) / 10
        {
            return self.clamp_pos(snapshot.position_ticks);
        }
        start_pos
    }

    fn should_sync_spotify_clock(
        &self,
        snapshot: ProgressSnapshot,
        effective_pos: i64,
        now_utc_ticks: i64,
    ) -> bool {
        if !self.is_playing
            || !snapshot.is_playing
            || self.state != ProgressState::Playing
            || self.is_indeterminate
            || snapshot.timestamp_utc_ticks <= self.last_snapshot_ts_utc_ticks
            || (self.last_snapshot_ts_utc_ticks > 0
                && snapshot.position_ticks <= self.last_snapshot_position_ticks)
        {
            return false;
        }
        let observed = self.clamp_pos(effective_pos);
        let drift = observed - self.current_position_ticks(now_utc_ticks);
        if self.last_snapshot_position_ticks <= SPOTIFY_TRACK_START_TICKS
            && snapshot.timestamp_utc_ticks.abs_diff(now_utc_ticks)
                <= SMOOTH_CORRECTION_TICKS as u64
        {
            return drift.abs() >= IGNORE_CORRECTION_TICKS;
        }
        (SPOTIFY_SYNC_TICKS..SMOOTH_CORRECTION_TICKS).contains(&drift)
    }

    fn apply_drift_correction(
        &mut self,
        (effective_pos, now_utc_ticks): (i64, i64),
        (snapshot, spotify): (ProgressSnapshot, bool),
        prev_snap: (i64, i64),
    ) {
        if now_utc_ticks < self.seek_debounce_end_utc_ticks {
            return;
        }
        self.finish_seek_debounce();
        let observed = self.clamp_pos(effective_pos);
        let predicted = self.current_position_ticks(now_utc_ticks);
        let raw_snap = (snapshot.position_ticks, snapshot.timestamp_utc_ticks);
        if is_video_buffering_stall(predicted, raw_snap, prev_snap) {
            if !spotify {
                self.base_position_ticks = predicted;
                self.base_time_utc_ticks = now_utc_ticks;
                self.rate_multiplier = 0.0;
                self.rate_converge_until_utc_ticks =
                    now_utc_ticks.saturating_add(BUFFER_HOLD_WINDOW_TICKS);
            }
            return;
        }
        self.correct_clock_drift(observed, predicted, now_utc_ticks);
    }

    fn set_clock_position(&mut self, position: i64, now_utc_ticks: i64) {
        self.base_position_ticks = position;
        self.base_time_utc_ticks = now_utc_ticks;
        self.rate_multiplier = 1.0;
        self.rate_converge_until_utc_ticks = 0;
    }

    fn correct_clock_drift(&mut self, observed: i64, predicted: i64, now_utc_ticks: i64) {
        let diff = observed - predicted;
        let abs_diff = diff.unsigned_abs();
        if abs_diff < IGNORE_CORRECTION_TICKS as u64 {
            if self.rate_multiplier < 0.01 {
                self.set_clock_position(predicted, now_utc_ticks);
            }
            return;
        }
        if abs_diff < SMOOTH_CORRECTION_TICKS as u64 {
            self.apply_pll_velocity_convergence(predicted, diff, now_utc_ticks);
            return;
        }
        self.set_clock_position(observed, now_utc_ticks);
        self.state = ProgressState::Playing;
        self.seek_debounce_end_utc_ticks = now_utc_ticks.saturating_add(LARGE_SNAP_DEBOUNCE_TICKS);
        self.seek_pause_grace_until_utc_ticks = 0;
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Sub-2s drift ticks fit exact f64 mantissa"
    )]
    fn apply_pll_velocity_convergence(
        &mut self,
        predicted_ticks: i64,
        diff_ticks: i64,
        now_utc_ticks: i64,
    ) {
        self.base_position_ticks = predicted_ticks;
        self.base_time_utc_ticks = now_utc_ticks;
        let raw_diff_sec = (diff_ticks as f64) / (TICKS_PER_SECOND as f64);
        let target_corr_sec = if !self.is_youtube && diff_ticks < 0 {
            (raw_diff_sec * 0.25).max(-0.08)
        } else {
            raw_diff_sec
        };
        let horizon_sec = (target_corr_sec.abs() / 0.28).clamp(0.85, 2.4);
        let rate_delta = target_corr_sec / (horizon_sec * self.playback_rate.max(0.5));
        self.rate_multiplier = (1.0 + rate_delta).clamp(0.68, 1.35);
        self.rate_converge_until_utc_ticks =
            now_utc_ticks.saturating_add(nearbyint_i64(horizon_sec * (TICKS_PER_SECOND as f64)));
    }

    fn has_timeline_mode_changed(&self, snapshot: ProgressSnapshot) -> bool {
        self.base_time_utc_ticks > 0
            && self.is_indeterminate
                != MediaTimelinePolicy::is_indeterminate(
                    snapshot.duration_ticks,
                    snapshot.is_indeterminate,
                )
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "Elapsed playback tick spans <= 30d stay exact within f64 53-bit mantissa"
    )]
    fn predict_pos(&self, now_utc_ticks: i64) -> i64 {
        if self.rate_converge_until_utc_ticks <= self.base_time_utc_ticks
            || (self.rate_multiplier - 1.0).abs() < 1e-6
        {
            return predict_position(PredictPositionParams {
                base_pos_ticks: self.base_position_ticks,
                base_time_ticks: self.base_time_utc_ticks,
                now_utc_ticks,
                playback_rate: self.playback_rate,
                is_indeterminate: self.is_indeterminate,
                is_playing: self.is_playing,
                state: self.state,
            });
        }
        if !self.requires_updates() || self.base_time_utc_ticks <= 0 {
            return self.base_position_ticks;
        }
        let conv_end = self.rate_converge_until_utc_ticks;
        let conv_ticks = (now_utc_ticks.min(conv_end) - self.base_time_utc_ticks).max(0);
        let norm_ticks = (now_utc_ticks - conv_end).max(0);
        let weighted_ticks = (conv_ticks as f64).mul_add(self.rate_multiplier, norm_ticks as f64);
        let add_ticks = nearbyint_i64(weighted_ticks * self.playback_rate);
        self.base_position_ticks.saturating_add(add_ticks)
    }

    const fn clamp_pos(&self, pos_ticks: i64) -> i64 {
        clamp_position(pos_ticks, self.duration_ticks)
    }
}

const fn is_video_buffering_stall(
    predicted_ticks: i64,
    (raw_pos, snap_ts): (i64, i64),
    (prev_ts, prev_pos): (i64, i64),
) -> bool {
    prev_ts > 0
        && snap_ts.saturating_sub(prev_ts) >= BUFFER_STALL_MIN_AGE_TICKS
        && raw_pos.abs_diff(prev_pos) <= BUFFER_STALL_POS_EPSILON_TICKS
        && predicted_ticks.saturating_sub(raw_pos) >= BUFFER_STALL_LEAD_TICKS
}

/// Evaluates one UI render-frame step (anomaly hold, external seek animation, or monotonic clamped ratio).
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    reason = "Duration ticks <= 30d convert cleanly to f64 seconds"
)]
pub fn eval_render_progress_step(input: &RenderProgressEvalInput) -> RenderProgressEvalOutput {
    let display = clamp_unit_ratio(input.display_ratio);
    let target = clamp_unit_ratio(input.raw_target_ratio);
    let dur_sec = (input.duration_ticks.max(0) as f64) / (TICKS_PER_SECOND as f64);
    let diff_ratio = (target - display).abs();
    let diff_sec = diff_ratio * dur_sec;
    let is_catch_up = (input.flags & RENDER_FLAG_IS_CATCH_UP) != 0;
    let is_visible = (input.flags & RENDER_FLAG_IS_VISIBLE) != 0;
    let progressing = matches!(input.state, ProgressState::Playing | ProgressState::Seeking);

    if input.render_now_ticks >= input.suppress_seek_until_ticks
        && !is_catch_up
        && dur_sec > 0.0
        && display > 0.005
        && let Some(out) =
            eval_external_seek_or_anomaly(input, (display, target, diff_sec), progressing)
    {
        return out;
    }
    if !is_catch_up && is_visible && dur_sec > 0.0 && target >= 0.995 && diff_ratio > 0.02 {
        return build_seek_eval_out(input, 1.0, RenderProgressAction::AnimateExternalSeek);
    }
    let resolved = if diff_sec >= SOURCE_SMOOTH_SECONDS {
        target
    } else {
        resolve_clamped_display_ratio(input, (display, target, dur_sec), progressing)
    };
    RenderProgressEvalOutput {
        next_display_ratio: clamp_unit_ratio(resolved),
        next_pending_anomaly_ticks: 0,
        next_suppress_seek_until_ticks: input.suppress_seek_until_ticks,
        action: RenderProgressAction::ApplyDirect,
    }
}

const fn build_seek_eval_out(
    input: &RenderProgressEvalInput,
    target_ratio: f64,
    action: RenderProgressAction,
) -> RenderProgressEvalOutput {
    RenderProgressEvalOutput {
        next_display_ratio: target_ratio,
        next_pending_anomaly_ticks: 0,
        next_suppress_seek_until_ticks: input
            .render_now_ticks
            .saturating_add(EXTERNAL_SEEK_SUPPRESS_TICKS),
        action,
    }
}

fn eval_external_seek_or_anomaly(
    input: &RenderProgressEvalInput,
    (display, target, diff_sec): (f64, f64, f64),
    playing: bool,
) -> Option<RenderProgressEvalOutput> {
    let forward_jump = target > display && diff_sec >= 1.2;
    let backward_jump = target < display && diff_sec >= 0.6;
    let likely_skip = display > 0.92 && target < 0.05;
    let false_zero = target < 0.001 && display > 0.05 && playing;
    let suspicious_back = backward_jump && playing && diff_sec > 30.0 && display > 0.10;
    if false_zero || suspicious_back {
        let since = if input.pending_anomaly_since_ticks > 0 {
            input.pending_anomaly_since_ticks
        } else {
            input.render_now_ticks
        };
        if input.render_now_ticks.saturating_sub(since) < ANOMALY_CONFIRM_TICKS {
            return Some(RenderProgressEvalOutput {
                next_display_ratio: display,
                next_pending_anomaly_ticks: since,
                next_suppress_seek_until_ticks: input.suppress_seek_until_ticks,
                action: RenderProgressAction::HoldAnomaly,
            });
        }
        let act = if (input.flags & RENDER_FLAG_IS_VISIBLE) != 0 {
            RenderProgressAction::AnimateExternalSeek
        } else {
            RenderProgressAction::ApplyDirect
        };
        return Some(build_seek_eval_out(input, target, act));
    }
    (playing && (forward_jump || backward_jump) && !likely_skip)
        .then(|| build_seek_eval_out(input, target, RenderProgressAction::AnimateExternalSeek))
}

fn resolve_clamped_display_ratio(
    input: &RenderProgressEvalInput,
    (display, target, dur_sec): (f64, f64, f64),
    progressing: bool,
) -> f64 {
    if target >= display || dur_sec <= 0.0 {
        return target;
    }
    if input.state == ProgressState::Seeking
        || input.render_now_ticks < input.allow_backward_until_ticks
    {
        return target;
    }
    if input.render_now_ticks < input.block_backward_until_ticks {
        return display;
    }
    let back_sec = (display - target) * dur_sec;
    if progressing {
        let allowed = if (input.flags & RENDER_FLAG_IS_BROWSER_PLAYBACK) != 0 {
            0.5
        } else {
            0.08
        };
        return if back_sec > allowed { display } else { target };
    }
    let threshold = if (input.flags & RENDER_FLAG_IS_BROWSER_SOURCE) != 0 {
        1.5
    } else {
        0.5
    };
    if back_sec > threshold {
        let max_step = 0.22 / dur_sec;
        target.max(display - max_step)
    } else {
        target
    }
}

fn clamp_unit_ratio(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Transport control pure decision helpers.
pub struct MediaTransportLogic;

impl MediaTransportLogic {
    /// Returns `true` when pressing Previous should rewind current track rather than skip previous.
    #[must_use]
    pub fn should_rewind_with_bounds(input: RewindDecisionInput) -> bool {
        if !input.has_timeline {
            return false;
        }
        #[allow(
            clippy::cast_precision_loss,
            reason = "Small millisecond constant (3000) fits f64 exactly"
        )]
        let consecutive_secs = DEFAULT_CONSECUTIVE_REWIND_MS as f64 / 1_000.0;
        if input.same_session && input.elapsed_since_rewind_seconds < consecutive_secs {
            return false;
        }
        let rel = input.position_seconds - input.start_seconds;
        let dur = (input.end_seconds - input.start_seconds).max(0.0);
        #[allow(
            clippy::cast_precision_loss,
            reason = "Small millisecond constant (3000) fits f64 exactly"
        )]
        let threshold_secs = DEFAULT_REWIND_THRESHOLD_MS as f64 / 1_000.0;
        rel >= threshold_secs && (dur <= 0.0 || rel <= dur + 1.0)
    }

    /// Returns `true` when pressing Previous should restart the current track (`position >= threshold`).
    #[must_use]
    pub const fn should_rewind_track(position_ms: i64, threshold_ms: i64) -> bool {
        let effective_threshold = if threshold_ms > 0 {
            threshold_ms
        } else {
            DEFAULT_REWIND_THRESHOLD_MS
        };
        position_ms >= effective_threshold
    }

    /// Clamps a requested seek target inside `[0, duration_ticks]` when finite duration is known.
    #[must_use]
    pub const fn clamp_seek_target(target_ticks: i64, duration_ticks: i64) -> i64 {
        clamp_position(target_ticks, duration_ticks)
    }

    /// Clamps user UI seek requests to `[0, max(0, duration_ticks - 1.5s)]` to avoid premature track-end triggers.
    #[must_use]
    pub const fn clamp_user_seek_target(target_ticks: i64, duration_ticks: i64) -> i64 {
        if duration_ticks <= 0 {
            return if target_ticks < 0 { 0 } else { target_ticks };
        }
        let max_seek = duration_ticks.saturating_sub(END_SEEK_SAFETY_MARGIN_TICKS);
        let upper = if max_seek < 0 { 0 } else { max_seek };
        if target_ticks < 0 {
            0
        } else if target_ticks > upper {
            upper
        } else {
            target_ticks
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_rate_guards_bad_youtube_and_invalid_values() {
        assert!((normalize_playback_rate(f64::NAN, false) - 1.0).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(-1.0, false) - 1.0).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(5.0, false) - 2.5).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(1.10, true) - 1.0).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(1.03, false) - 1.0).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(1.5, true) - 1.5).abs() < f64::EPSILON);
        assert!(MediaTimelinePolicy::has_finite_duration(30 * TICKS_PER_DAY));
        assert!(!MediaTimelinePolicy::has_finite_duration(
            30 * TICKS_PER_DAY + 1
        ));
    }

    #[test]
    fn rewind_and_seek_clamping_match_expectations() {
        assert!(!MediaTransportLogic::should_rewind_track(2_999, 0));
        assert!(MediaTransportLogic::should_rewind_track(3_000, 0));
        assert!(!MediaTransportLogic::should_rewind_with_bounds(
            RewindDecisionInput {
                position_seconds: 10.0,
                start_seconds: 0.0,
                end_seconds: 120.0,
                has_timeline: true,
                elapsed_since_rewind_seconds: 2.5,
                same_session: true,
            }
        ));
        assert!(MediaTransportLogic::should_rewind_with_bounds(
            RewindDecisionInput {
                position_seconds: 10.0,
                start_seconds: 0.0,
                end_seconds: 120.0,
                has_timeline: true,
                elapsed_since_rewind_seconds: 3.0,
                same_session: true,
            }
        ));
        assert_eq!(MediaTransportLogic::clamp_seek_target(-50, 1000), 0);
        assert_eq!(MediaTransportLogic::clamp_seek_target(1200, 1000), 1000);
        assert_eq!(MediaTransportLogic::clamp_seek_target(500, 0), 500);
    }

    #[test]
    fn progress_engine_blocks_false_zero_and_stabilizes_pause() {
        let mut engine = ProgressEngine::new();
        let t0 = 1_000_000_000;
        engine.on_media_snapshot(
            ProgressSnapshot {
                position_ticks: 30 * TICKS_PER_SECOND,
                duration_ticks: 180 * TICKS_PER_SECOND,
                is_playing: true,
                is_youtube: false,
                playback_rate: 1.0,
                is_seek_enabled: true,
                is_indeterminate: false,
                timestamp_utc_ticks: t0,
                sequence_number: 1,
            },
            t0,
        );
        // False zero glitch rejected
        engine.on_media_snapshot(
            ProgressSnapshot {
                position_ticks: 0,
                duration_ticks: 180 * TICKS_PER_SECOND,
                is_playing: true,
                is_youtube: false,
                playback_rate: 1.0,
                is_seek_enabled: true,
                is_indeterminate: false,
                timestamp_utc_ticks: t0 + TICKS_PER_SECOND,
                sequence_number: 2,
            },
            t0 + TICKS_PER_SECOND,
        );
        let frame = engine.ui_frame(t0 + TICKS_PER_SECOND);
        assert!(frame.position_ticks >= 30 * TICKS_PER_SECOND);
        assert_eq!(frame.state, ProgressState::Playing);
    }

    fn playing_snapshot(timestamp_utc_ticks: i64) -> ProgressSnapshot {
        ProgressSnapshot {
            position_ticks: 30 * TICKS_PER_SECOND,
            duration_ticks: 180 * TICKS_PER_SECOND,
            is_playing: true,
            is_youtube: true,
            playback_rate: 1.0,
            is_seek_enabled: true,
            is_indeterminate: false,
            timestamp_utc_ticks,
            sequence_number: 0,
        }
    }

    #[test]
    fn repeated_spotify_position_does_not_hold_the_lyrics_clock_for_video_buffering() {
        let mut engine = ProgressEngine::new();
        let start = 100 * TICKS_PER_SECOND;
        let mut snapshot = playing_snapshot(start);
        snapshot.is_youtube = false;
        engine.on_platform_snapshot(snapshot, start, MediaPlatform::Spotify);

        snapshot.timestamp_utc_ticks += 400 * TICKS_PER_MILLISECOND;
        engine.on_platform_snapshot(
            snapshot,
            snapshot.timestamp_utc_ticks,
            MediaPlatform::Spotify,
        );
        let later = start + 2 * TICKS_PER_SECOND;
        assert_eq!(
            engine.peek_ui_frame(later).position_ticks,
            32 * TICKS_PER_SECOND
        );
    }

    #[test]
    fn spotify_crossfade_uses_the_player_timestamp_for_each_fresh_sample() {
        let start = 100 * TICKS_PER_SECOND;
        let mut engine = ProgressEngine::new();
        let mut snapshot = playing_snapshot(start);
        snapshot.is_youtube = false;
        for (stamp_ms, position_ms, age_ms) in [
            (0, 16, 337),
            (3_135, 3_151, 47),
            (7_646, 7_662, 46),
            (12_160, 12_176, 47),
        ] {
            snapshot.timestamp_utc_ticks = start + stamp_ms * TICKS_PER_MILLISECOND;
            snapshot.position_ticks = position_ms * TICKS_PER_MILLISECOND;
            let now = snapshot.timestamp_utc_ticks + age_ms * TICKS_PER_MILLISECOND;
            engine.on_platform_snapshot(snapshot, now, MediaPlatform::Spotify);
            assert_eq!(
                engine.peek_ui_frame(now).position_ticks,
                (position_ms + age_ms) * TICKS_PER_MILLISECOND
            );
        }
    }

    #[test]
    fn spotify_crossfade_follows_a_late_first_update_and_respects_a_user_seek() {
        let start = 100 * TICKS_PER_SECOND;
        let mut engine = ProgressEngine::new();
        let mut snapshot = playing_snapshot(start);
        snapshot.is_youtube = false;
        snapshot.position_ticks = 6 * TICKS_PER_SECOND;
        engine.on_platform_snapshot(snapshot, start, MediaPlatform::Spotify);

        let updated = start + 4_510 * TICKS_PER_MILLISECOND;
        snapshot.timestamp_utc_ticks = updated;
        snapshot.position_ticks = 11_510 * TICKS_PER_MILLISECOND;
        let now = updated + 80 * TICKS_PER_MILLISECOND;
        engine.on_platform_snapshot(snapshot, now, MediaPlatform::Spotify);
        assert_eq!(
            engine.peek_ui_frame(now).position_ticks,
            11_590 * TICKS_PER_MILLISECOND
        );

        engine.notify_user_seek(10 * TICKS_PER_SECOND, Some(true), now);
        let after_seek = now + 200 * TICKS_PER_MILLISECOND;
        snapshot.timestamp_utc_ticks = after_seek;
        snapshot.position_ticks += 280 * TICKS_PER_MILLISECOND;
        engine.on_platform_snapshot(snapshot, after_seek, MediaPlatform::Spotify);
        assert_eq!(
            engine.peek_ui_frame(after_seek).position_ticks,
            10_200 * TICKS_PER_MILLISECOND
        );
    }

    #[test]
    fn spotify_crossfade_correction_requires_an_advancing_desktop_clock() {
        let start = 100 * TICKS_PER_SECOND;
        let updated = start + TICKS_PER_SECOND / 5;
        for (is_web, initial_seconds, advance) in [
            (true, 1, TICKS_PER_SECOND / 5),
            (false, 1, 0),
            (false, 30, TICKS_PER_SECOND / 5),
        ] {
            let mut engine = ProgressEngine::new();
            let mut snapshot = playing_snapshot(start - TICKS_PER_SECOND);
            snapshot.is_youtube = is_web;
            snapshot.position_ticks = initial_seconds * TICKS_PER_SECOND;
            engine.on_platform_snapshot(snapshot, start, MediaPlatform::Spotify);

            let predicted = engine.current_position_ticks(updated);
            snapshot.timestamp_utc_ticks = updated;
            snapshot.position_ticks += advance;
            engine.on_platform_snapshot(snapshot, updated, MediaPlatform::Spotify);
            assert_eq!(engine.peek_ui_frame(updated).position_ticks, predicted);
        }
    }

    #[test]
    fn fresh_spotify_position_corrects_a_late_clock_even_during_track_startup() {
        let start = 100 * TICKS_PER_SECOND;
        for initial_seconds in [0, 30] {
            let mut engine = ProgressEngine::new();
            let mut snapshot = playing_snapshot(start);
            snapshot.is_youtube = false;
            snapshot.position_ticks = initial_seconds * TICKS_PER_SECOND;
            engine.on_platform_snapshot(snapshot, start, MediaPlatform::Spotify);

            let elapsed = 200 * TICKS_PER_MILLISECOND;
            snapshot.timestamp_utc_ticks += elapsed;
            snapshot.position_ticks += elapsed + TICKS_PER_SECOND;
            engine.on_platform_snapshot(
                snapshot,
                snapshot.timestamp_utc_ticks,
                MediaPlatform::Spotify,
            );
            assert_eq!(
                engine
                    .peek_ui_frame(snapshot.timestamp_utc_ticks)
                    .position_ticks,
                snapshot.position_ticks
            );

            let later = snapshot.timestamp_utc_ticks + 3 * TICKS_PER_SECOND;
            engine.on_platform_snapshot(snapshot, later, MediaPlatform::Spotify);
            assert_eq!(
                engine.current_position_ticks(later),
                snapshot.position_ticks + 3 * TICKS_PER_SECOND
            );
        }
    }

    #[test]
    fn pause_with_a_stale_timeline_freezes_the_playing_clock_until_resume() {
        let start = 100 * TICKS_PER_SECOND;
        let pause_at = start + 3 * TICKS_PER_SECOND;
        for is_youtube in [false, true] {
            let mut engine = ProgressEngine::new();
            let mut snapshot = playing_snapshot(start);
            snapshot.is_youtube = is_youtube;
            snapshot.playback_rate = 1.5;
            engine.on_media_snapshot(snapshot, start);
            let frozen = engine.current_position_ticks(pause_at);
            snapshot.is_playing = false;
            snapshot.playback_rate = 0.0;
            engine.on_media_snapshot(snapshot, pause_at);
            assert!(!engine.requires_updates());
            assert_eq!(engine.peek_ui_frame(pause_at).state, ProgressState::Paused);
            let resume_at = pause_at + 4 * TICKS_PER_SECOND;
            assert_eq!(engine.peek_ui_frame(resume_at).position_ticks, frozen);
            snapshot.is_playing = true;
            snapshot.playback_rate = 1.5;
            engine.on_media_snapshot(snapshot, resume_at);
            assert_eq!(engine.ui_frame(resume_at).position_ticks, frozen);
            assert_eq!(
                engine.current_position_ticks(resume_at + 2 * TICKS_PER_SECOND),
                frozen + 3 * TICKS_PER_SECOND
            );
        }
    }

    #[test]
    fn stale_zero_at_pause_does_not_restart_a_browser_track_on_resume() {
        let mut engine = ProgressEngine::new();
        let start = 200 * TICKS_PER_SECOND;
        let mut snapshot = playing_snapshot(start - 150 * TICKS_PER_SECOND);
        snapshot.position_ticks = 0;
        engine.on_media_snapshot(snapshot, start);
        snapshot.is_playing = false;
        engine.on_media_snapshot(snapshot, start + TICKS_PER_SECOND);
        let resume_at = start + 5 * TICKS_PER_SECOND;
        assert_eq!(
            engine.ui_frame(resume_at).position_ticks,
            151 * TICKS_PER_SECOND
        );
        snapshot.is_playing = true;
        engine.on_media_snapshot(snapshot, resume_at);
        assert_eq!(
            engine.current_position_ticks(resume_at),
            151 * TICKS_PER_SECOND
        );
    }

    #[test]
    fn delayed_pause_uses_the_new_player_position_and_excludes_paused_time_on_resume() {
        let mut engine = ProgressEngine::new();
        let start = 100 * TICKS_PER_SECOND;
        let mut playing = playing_snapshot(start);
        playing.playback_rate = 1.5;
        engine.on_media_snapshot(playing, start);
        let paused = ProgressSnapshot {
            position_ticks: 33 * TICKS_PER_SECOND,
            timestamp_utc_ticks: start + 2 * TICKS_PER_SECOND,
            is_playing: false,
            ..playing
        };
        engine.on_media_snapshot(paused, start + 3 * TICKS_PER_SECOND);
        let resume_at = start + 8 * TICKS_PER_SECOND;
        let frame = engine.ui_frame(resume_at);
        assert_eq!(frame.state, ProgressState::Paused);
        assert_eq!(frame.position_ticks, paused.position_ticks);
        engine.on_media_snapshot(
            ProgressSnapshot {
                is_playing: true,
                ..paused
            },
            resume_at,
        );
        assert_eq!(
            engine.current_position_ticks(resume_at + 2 * TICKS_PER_SECOND),
            36 * TICKS_PER_SECOND
        );
    }

    #[test]
    fn initial_browser_snapshot_preserves_near_end_compensation() {
        let now = 638_700_000_000_000_000_i64;
        for (position, age, rate, playing, next_position) in [
            (0, 260, 1.0, true, 261),
            (2, 129, 2.0, true, 262),
            (260, 260, 1.0, false, 260),
        ] {
            let mut engine = ProgressEngine::new();
            let snapshot = ProgressSnapshot {
                position_ticks: position * TICKS_PER_SECOND,
                duration_ticks: 272 * TICKS_PER_SECOND,
                is_playing: playing,
                is_youtube: true,
                playback_rate: rate,
                is_seek_enabled: true,
                is_indeterminate: false,
                timestamp_utc_ticks: now - age * TICKS_PER_SECOND,
                sequence_number: 0,
            };
            engine.on_media_snapshot(snapshot, now);
            assert_eq!(engine.ui_frame(now).position_ticks, 260 * TICKS_PER_SECOND);

            let later = now + TICKS_PER_SECOND;
            engine.on_media_snapshot(snapshot, later);
            assert_eq!(
                engine.ui_frame(later).position_ticks,
                next_position * TICKS_PER_SECOND
            );
        }
    }

    #[test]
    fn resumed_browser_snapshot_rejects_stale_near_end_compensation() {
        let mut engine = ProgressEngine::new();
        let now = 638_700_000_000_000_000_i64;
        let paused = ProgressSnapshot {
            position_ticks: 0,
            duration_ticks: 272 * TICKS_PER_SECOND,
            is_playing: false,
            is_youtube: true,
            playback_rate: 1.0,
            is_seek_enabled: true,
            is_indeterminate: false,
            timestamp_utc_ticks: now - 260 * TICKS_PER_SECOND,
            sequence_number: 0,
        };
        engine.on_media_snapshot(paused, now);
        let resumed_at = now + TICKS_PER_SECOND;
        engine.on_media_snapshot(
            ProgressSnapshot {
                is_playing: true,
                ..paused
            },
            resumed_at,
        );
        assert_eq!(engine.ui_frame(resumed_at).position_ticks, 0);
        assert_eq!(
            engine
                .ui_frame(resumed_at + TICKS_PER_SECOND)
                .position_ticks,
            TICKS_PER_SECOND
        );
    }

    #[test]
    fn stale_resume_during_seek_debounce_preserves_end_position() {
        let mut engine = ProgressEngine::new();
        let t0 = 1_000_000_000;
        let dur = 1_727 * TICKS_PER_SECOND;
        let mk = |pos_ticks: i64, is_playing: bool, ts: i64, seq: i64| ProgressSnapshot {
            position_ticks: pos_ticks,
            duration_ticks: dur,
            is_playing,
            is_youtube: true,
            playback_rate: 1.0,
            is_seek_enabled: true,
            is_indeterminate: false,
            timestamp_utc_ticks: ts,
            sequence_number: seq,
        };
        engine.on_media_snapshot(mk(2 * TICKS_PER_SECOND, true, t0, 1), t0);
        engine.notify_user_seek(dur, Some(false), t0 + 100 * TICKS_PER_MILLISECOND);
        let resumed_at = t0 + 113 * TICKS_PER_MILLISECOND;
        let paused_at = t0 + 150 * TICKS_PER_MILLISECOND;
        engine.on_media_snapshot(mk(2 * TICKS_PER_SECOND, true, resumed_at, 2), resumed_at);
        engine.on_media_snapshot(mk(2 * TICKS_PER_SECOND, false, paused_at, 3), paused_at);
        assert_eq!(
            engine
                .ui_frame(t0 + 200 * TICKS_PER_MILLISECOND)
                .position_ticks,
            dur
        );
    }

    #[test]
    fn pll_velocity_convergence_is_c0_continuous_and_buffering_holds() {
        let mut engine = ProgressEngine::new();
        let t0 = 2_000_000_000;
        let dur = 200 * TICKS_PER_SECOND;
        let mk = |pos: i64, ts: i64, seq: i64| ProgressSnapshot {
            position_ticks: pos,
            duration_ticks: dur,
            is_playing: true,
            is_youtube: true,
            playback_rate: 1.0,
            is_seek_enabled: true,
            is_indeterminate: false,
            timestamp_utc_ticks: ts,
            sequence_number: seq,
        };
        engine.on_media_snapshot(mk(30 * TICKS_PER_SECOND, t0, 1), t0);
        let t1 = t0 + TICKS_PER_SECOND;
        let before = engine.current_position_ticks(t1);
        engine.on_media_snapshot(mk(31_400 * TICKS_PER_MILLISECOND, t1, 2), t1);
        assert_eq!(engine.current_position_ticks(t1), before);
        let t2 = t1 + 1_500 * TICKS_PER_MILLISECOND;
        assert!(engine.current_position_ticks(t2) > before + 1_800 * TICKS_PER_MILLISECOND);

        let t3 = t2 + 500 * TICKS_PER_MILLISECOND;
        engine.on_media_snapshot(mk(31_400 * TICKS_PER_MILLISECOND, t3, 3), t3);
        let held = engine.current_position_ticks(t3);
        assert_eq!(
            engine.current_position_ticks(t3 + 400 * TICKS_PER_MILLISECOND),
            held
        );
    }

    #[test]
    fn render_evaluator_handles_external_seek_anomaly_and_backward_clamp() {
        let dur = 100 * TICKS_PER_SECOND;
        let now = 5_000_000_000;
        let seek = eval_render_progress_step(&RenderProgressEvalInput {
            display_ratio: 0.30,
            raw_target_ratio: 0.50,
            duration_ticks: dur,
            render_now_ticks: now,
            suppress_seek_until_ticks: 0,
            allow_backward_until_ticks: 0,
            block_backward_until_ticks: 0,
            pending_anomaly_since_ticks: 0,
            state: ProgressState::Playing,
            flags: RENDER_FLAG_IS_VISIBLE,
        });
        assert_eq!(seek.action, RenderProgressAction::AnimateExternalSeek);

        let hold = eval_render_progress_step(&RenderProgressEvalInput {
            display_ratio: 0.60,
            raw_target_ratio: 0.0,
            duration_ticks: dur,
            render_now_ticks: now,
            suppress_seek_until_ticks: 0,
            allow_backward_until_ticks: 0,
            block_backward_until_ticks: 0,
            pending_anomaly_since_ticks: 0,
            state: ProgressState::Playing,
            flags: RENDER_FLAG_IS_VISIBLE,
        });
        assert_eq!(hold.action, RenderProgressAction::HoldAnomaly);
        assert_eq!(
            MediaTransportLogic::clamp_user_seek_target(dur, dur),
            98_500 * TICKS_PER_MILLISECOND
        );
    }
}
