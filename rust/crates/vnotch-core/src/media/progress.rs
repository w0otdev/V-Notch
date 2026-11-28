//! Timeline position solver, progress prediction engine, and transport seek helpers.

use core::time::Duration;

/// Windows `TimeSpan` / `.NET` ticks per millisecond (`10_000`).
pub const TICKS_PER_MILLISECOND: i64 = 10_000;
/// Windows `TimeSpan` / `.NET` ticks per second (`10_000_000`).
pub const TICKS_PER_SECOND: i64 = 10_000_000;
/// Maximum reasonable track duration treated as finite (24 hours in ticks).
pub const MAX_FINITE_DURATION_TICKS: i64 = 24 * 3600 * TICKS_PER_SECOND;
/// Maximum snapshot age compensated forward for SMTC staleness (10 seconds).
const MAX_COMPENSATION_TICKS: i64 = 10 * TICKS_PER_SECOND;
/// Default rewind-to-start threshold on previous-track command (3 seconds).
pub const DEFAULT_REWIND_THRESHOLD_MS: i64 = 3_000;

const SNAPSHOT_OUT_OF_ORDER_TICKS: i64 = 50 * TICKS_PER_MILLISECOND;
const PAUSE_BACKSTEP_TOLERANCE_TICKS: i64 = 450 * TICKS_PER_MILLISECOND;
const RESUME_BACKSTEP_TOLERANCE_TICKS: i64 = 350 * TICKS_PER_MILLISECOND;
const IGNORE_CORRECTION_TICKS: i64 = 60 * TICKS_PER_MILLISECOND;
const SMOOTH_CORRECTION_TICKS: i64 = 2 * TICKS_PER_SECOND;
const DURATION_CHANGE_SEEK_TICKS: i64 = 650 * TICKS_PER_MILLISECOND;
const USER_SEEK_DEBOUNCE_TICKS: i64 = 2_500 * TICKS_PER_MILLISECOND;
const USER_SEEK_PAUSE_GRACE_TICKS: i64 = 3_200 * TICKS_PER_MILLISECOND;
const PAUSE_CONFIRMATION_TICKS: i64 = 700 * TICKS_PER_MILLISECOND;
const PREVIOUS_TRACK_REQUEST_TICKS: i64 = 5 * TICKS_PER_SECOND;
const LARGE_SNAP_DEBOUNCE_TICKS: i64 = 600 * TICKS_PER_MILLISECOND;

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

/// Normalizes a reported playback rate according to source reliability.
#[must_use]
pub fn normalize_playback_rate(reported_rate: f64, is_youtube: bool) -> f64 {
    if !reported_rate.is_finite() || reported_rate <= 0.0 {
        return 1.0;
    }
    if is_youtube && !(0.25..=4.0).contains(&reported_rate) {
        return 1.0;
    }
    reported_rate.clamp(0.1, 16.0)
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

/// Compensates a reported SMTC snapshot position forward to `now_utc_ticks` when playing.
#[must_use]
pub fn effective_snapshot_position(params: EffectiveSnapshotParams) -> i64 {
    let clamped_raw = clamp_position(params.position_ticks, params.duration_ticks);
    if !params.is_playing || params.is_indeterminate_effective || params.snapshot_ts_ticks <= 0 {
        return clamped_raw;
    }
    let elapsed_ticks = params
        .now_utc_ticks
        .saturating_sub(params.snapshot_ts_ticks);
    if elapsed_ticks <= 0 {
        return clamped_raw;
    }
    let capped_elapsed = elapsed_ticks.min(MAX_COMPENSATION_TICKS);
    let rate = normalize_playback_rate(params.playback_rate, params.is_youtube);
    let advanced = scale_ticks(capped_elapsed, rate);
    clamp_position(clamped_raw.saturating_add(advanced), params.duration_ticks)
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

/// Predicts current playback position in ticks from the last anchor state.
#[must_use]
pub fn predict_position(params: PredictPositionParams) -> i64 {
    if params.is_indeterminate || params.base_time_ticks <= 0 {
        return params.base_pos_ticks.max(0);
    }
    let actively_advancing = params.is_playing
        && matches!(
            params.state,
            ProgressState::Playing | ProgressState::Seeking
        );
    if !actively_advancing {
        return params.base_pos_ticks.max(0);
    }
    let elapsed = params.now_utc_ticks.saturating_sub(params.base_time_ticks);
    if elapsed <= 0 {
        return params.base_pos_ticks.max(0);
    }
    let rate = if params.playback_rate.is_finite() && params.playback_rate > 0.0 {
        params.playback_rate.clamp(0.1, 16.0)
    } else {
        1.0
    };
    params
        .base_pos_ticks
        .max(0)
        .saturating_add(scale_ticks(elapsed, rate))
}

/// Clamps `pos_ticks` into `[0, dur_ticks]` when `dur_ticks > 0`, otherwise `[0, i64::MAX]`.
#[must_use]
pub const fn clamp_position(pos_ticks: i64, dur_ticks: i64) -> i64 {
    if pos_ticks <= 0 {
        return 0;
    }
    if dur_ticks > 0 && pos_ticks > dur_ticks {
        dur_ticks
    } else {
        pos_ticks
    }
}

/// Returns `true` when duration changed meaningfully beyond source jitter tolerance.
#[must_use]
pub const fn did_duration_change(prev_ticks: i64, curr_ticks: i64, is_youtube: bool) -> bool {
    if prev_ticks == curr_ticks {
        return false;
    }
    if prev_ticks <= 0 || curr_ticks <= 0 {
        return true;
    }
    let diff = prev_ticks.abs_diff(curr_ticks);
    let tolerance = if is_youtube {
        1_500 * TICKS_PER_MILLISECOND as u64
    } else {
        500 * TICKS_PER_MILLISECOND as u64
    };
    diff > tolerance
}

/// Applies damped drift correction (`25%` `YouTube`, `40%` native) inside `[0, dur_ticks]`.
#[must_use]
pub fn smooth_correction(
    diff_ticks: i64,
    predicted_now_ticks: i64,
    dur_ticks: i64,
    is_youtube: bool,
) -> i64 {
    let gain = if is_youtube { 0.25 } else { 0.40 };
    let delta = scale_ticks(diff_ticks, gain);
    clamp_position(predicted_now_ticks.saturating_add(delta), dur_ticks)
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Tick differences <= 24h (8.64e11) stay exact within f64 53-bit mantissa (~9e15)"
)]
fn scale_ticks(ticks: i64, factor: f64) -> i64 {
    if !factor.is_finite() {
        return ticks;
    }
    let scaled = (ticks as f64) * factor;
    scaled.clamp(i64::MIN as f64, i64::MAX as f64).round() as i64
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

impl TimelinePositionSolver {
    /// Solves seconds-based SMTC bounds and latency compensation (`TimelinePositionSolver.cpp`).
    #[must_use]
    pub fn solve_bounds(input: TimelineBoundsSolveInput) -> TimelineBoundsSolveResult {
        let effective_end = if input.end_seconds > input.start_seconds {
            input.end_seconds
        } else {
            input.max_seek_seconds.max(input.end_seconds)
        };
        let raw_duration = (effective_end - input.start_seconds).max(0.0);
        let rel = (input.position_seconds - input.start_seconds).max(0.0);
        if input.is_live_timeline || raw_duration <= 0.0 || raw_duration > 86_400.0 {
            return TimelineBoundsSolveResult {
                position_seconds: rel,
                duration_seconds: 0.0,
                is_indeterminate: true,
            };
        }
        let stale = input.is_new_track
            && ((!input.is_browser_timeline_track
                && rel >= (raw_duration - 5.0).max(raw_duration * 0.85))
                || (input.is_browser_timeline_track && rel > 10.0 && input.latency_ms >= 1_000.0));
        let solved = if stale {
            0.0
        } else {
            let rate =
                normalize_playback_rate(input.playback_rate, input.is_browser_timeline_track);
            let comp = if input.is_playing && input.latency_ms > 0.0 {
                (input.latency_ms.clamp(0.0, 10_000.0) / 1_000.0) * rate
            } else {
                0.0
            };
            (rel + comp).clamp(0.0, raw_duration)
        };
        TimelineBoundsSolveResult {
            position_seconds: solved,
            duration_seconds: raw_duration,
            is_indeterminate: false,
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
#[derive(Debug, Clone)]
pub struct ProgressEngine {
    state: ProgressState,
    base_position_ticks: i64,
    base_time_utc_ticks: i64,
    duration_ticks: i64,
    is_playing: bool,
    playback_rate: f64,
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

    /// Returns `true` when 60Hz tick updates should be emitted to UI.
    #[must_use]
    pub const fn requires_position_updates(&self) -> bool {
        !self.is_indeterminate
            && ((self.is_playing && matches!(self.state, ProgressState::Playing))
                || matches!(self.state, ProgressState::Seeking))
    }

    /// Processes a new SMTC/browser progress snapshot at `now_utc_ticks`.
    pub fn on_media_snapshot(&mut self, snapshot: ProgressSnapshot, now_utc_ticks: i64) {
        let snap_ts = snapshot.timestamp_utc_ticks;
        let effective_pos = Self::effective_snapshot_pos(snapshot, snap_ts, now_utc_ticks);
        if self.is_snapshot_stale_or_duplicate(snapshot, snap_ts)
            || self.is_anomalous_backward_jump(snapshot, effective_pos, now_utc_ticks)
        {
            return;
        }
        let prev_duration = self.duration_ticks;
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
            self.handle_paused_snapshot(snapshot, now_utc_ticks);
        } else if !self.handle_resume_snapshot(snapshot, effective_pos, now_utc_ticks)
            && now_utc_ticks >= self.seek_debounce_end_utc_ticks
        {
            if self.state == ProgressState::Seeking {
                self.state = ProgressState::Playing;
                self.seek_pause_grace_until_utc_ticks = 0;
            }
            self.apply_drift_correction(effective_pos, now_utc_ticks);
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
        self.seek_debounce_end_utc_ticks = now_utc_ticks.saturating_add(USER_SEEK_DEBOUNCE_TICKS);
        self.seek_pause_grace_until_utc_ticks =
            now_utc_ticks.saturating_add(USER_SEEK_PAUSE_GRACE_TICKS);
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
    }

    /// Arms acceptance of a backward/zero jump after a user previous-track action.
    pub fn notify_previous_track_requested(&mut self, now_utc_ticks: i64) {
        self.previous_track_request_until_utc_ticks =
            now_utc_ticks.saturating_add(PREVIOUS_TRACK_REQUEST_TICKS);
    }

    /// Updates optimistic play/pause state from user control commands.
    pub fn notify_user_play_pause(&mut self, is_playing: bool, now_utc_ticks: i64) {
        if !is_playing && self.is_playing {
            self.base_position_ticks = self.clamp_pos(self.predict_pos(now_utc_ticks));
            self.base_time_utc_ticks = now_utc_ticks;
            self.is_playing = false;
            self.state = ProgressState::Paused;
        } else if is_playing && !self.is_playing {
            self.base_time_utc_ticks = now_utc_ticks;
            self.is_playing = true;
            self.state = ProgressState::Playing;
        } else {
            return;
        }
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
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

    fn effective_snapshot_pos(snapshot: ProgressSnapshot, snap_ts: i64, now_utc_ticks: i64) -> i64 {
        let indet = MediaTimelinePolicy::is_indeterminate(
            snapshot.duration_ticks,
            snapshot.is_indeterminate,
        );
        effective_snapshot_position(EffectiveSnapshotParams {
            position_ticks: snapshot.position_ticks,
            duration_ticks: snapshot.duration_ticks,
            is_playing: snapshot.is_playing,
            is_youtube: snapshot.is_youtube,
            is_indeterminate_effective: indet,
            playback_rate: snapshot.playback_rate,
            snapshot_ts_ticks: snap_ts,
            now_utc_ticks,
        })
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

    fn is_anomalous_backward_jump(
        &self,
        snapshot: ProgressSnapshot,
        effective_pos: i64,
        now_utc_ticks: i64,
    ) -> bool {
        if self.has_timeline_mode_changed(snapshot)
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
        let is_false_zero = effective_pos < TICKS_PER_SECOND && predicted > 15 * TICKS_PER_SECOND;
        let near_end = predicted >= self.duration_ticks - 2 * TICKS_PER_SECOND;
        if is_false_zero && !near_end && !expected_prev && self.state != ProgressState::Seeking {
            return true;
        }
        let dur_delta = snapshot.duration_ticks.abs_diff(self.duration_ticks);
        let min_switch_ticks = u64::try_from(5 * TICKS_PER_SECOND).unwrap_or(50_000_000);
        let scaled_switch_ticks = u64::try_from((self.duration_ticks.max(0)) / 10).unwrap_or(0);
        let session_switch_threshold = scaled_switch_ticks.max(min_switch_ticks);
        let likely_switch = snapshot.duration_ticks > 0 && dur_delta > session_switch_threshold;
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
        self.playback_rate = normalize_playback_rate(snapshot.playback_rate, snapshot.is_youtube);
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
            self.is_playing = true;
            self.state = ProgressState::Playing;
            self.seek_debounce_end_utc_ticks =
                now_utc_ticks.saturating_add(DURATION_CHANGE_SEEK_TICKS);
            return true;
        }
        false
    }

    fn handle_paused_snapshot(&mut self, snapshot: ProgressSnapshot, now_utc_ticks: i64) {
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
        if !self.is_indeterminate && self.process_pending_pause(&mut paused_pos, now_utc_ticks) {
            return;
        }
        self.is_playing = false;
        self.state = ProgressState::Paused;
        self.base_position_ticks = paused_pos;
        self.base_time_utc_ticks = now_utc_ticks;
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
        let mut start_pos = self.clamp_pos(effective_pos);
        if matches!(self.state, ProgressState::Paused | ProgressState::Seeking)
            && start_pos
                < self
                    .base_position_ticks
                    .saturating_sub(RESUME_BACKSTEP_TOLERANCE_TICKS)
        {
            start_pos = self.base_position_ticks;
        }
        if self.duration_ticks > 0
            && snapshot.position_ticks < 5 * TICKS_PER_SECOND
            && start_pos > (self.duration_ticks * 8) / 10
        {
            start_pos = self.clamp_pos(snapshot.position_ticks);
        }
        self.is_playing = true;
        self.state = if self.state == ProgressState::Seeking
            && now_utc_ticks < self.seek_debounce_end_utc_ticks
        {
            ProgressState::Seeking
        } else {
            ProgressState::Playing
        };
        self.base_position_ticks = start_pos;
        self.base_time_utc_ticks = now_utc_ticks;
        self.seek_pause_grace_until_utc_ticks = 0;
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
        true
    }

    fn apply_drift_correction(&mut self, effective_pos: i64, now_utc_ticks: i64) {
        let observed = self.clamp_pos(effective_pos);
        let predicted = self.clamp_pos(self.predict_pos(now_utc_ticks));
        let diff = observed - predicted;
        let abs_diff = diff.unsigned_abs();
        if abs_diff < IGNORE_CORRECTION_TICKS as u64 {
            return;
        }
        if abs_diff < SMOOTH_CORRECTION_TICKS as u64 {
            self.base_position_ticks =
                smooth_correction(diff, predicted, self.duration_ticks, self.is_youtube);
            self.base_time_utc_ticks = now_utc_ticks;
            return;
        }
        self.base_position_ticks = observed;
        self.base_time_utc_ticks = now_utc_ticks;
        self.state = ProgressState::Playing;
        self.seek_debounce_end_utc_ticks = now_utc_ticks.saturating_add(LARGE_SNAP_DEBOUNCE_TICKS);
        self.seek_pause_grace_until_utc_ticks = 0;
        self.pending_pause_confirmation = false;
        self.pending_pause_started_utc_ticks = 0;
    }

    fn has_timeline_mode_changed(&self, snapshot: ProgressSnapshot) -> bool {
        self.base_time_utc_ticks > 0
            && self.is_indeterminate
                != MediaTimelinePolicy::is_indeterminate(
                    snapshot.duration_ticks,
                    snapshot.is_indeterminate,
                )
    }

    fn predict_pos(&self, now_utc_ticks: i64) -> i64 {
        predict_position(PredictPositionParams {
            base_pos_ticks: self.base_position_ticks,
            base_time_ticks: self.base_time_utc_ticks,
            now_utc_ticks,
            playback_rate: self.playback_rate,
            is_indeterminate: self.is_indeterminate,
            is_playing: self.is_playing,
            state: self.state,
        })
    }

    const fn clamp_pos(&self, pos_ticks: i64) -> i64 {
        clamp_position(pos_ticks, self.duration_ticks)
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
        if input.same_session && input.elapsed_since_rewind_seconds < 2.0 {
            return false;
        }
        let rel = input.position_seconds - input.start_seconds;
        let dur = (input.end_seconds - input.start_seconds).max(0.0);
        rel >= 3.0 && (dur <= 0.0 || rel <= dur + 1.0)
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

    /// Converts a [`Duration`] to `.NET` ticks saturating at `i64::MAX`.
    #[must_use]
    pub fn duration_to_ticks(duration: Duration) -> i64 {
        i64::try_from(duration.as_nanos() / 100).unwrap_or(i64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_rate_guards_bad_youtube_and_invalid_values() {
        assert!((normalize_playback_rate(f64::NAN, false) - 1.0).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(-1.0, false) - 1.0).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(8.0, true) - 1.0).abs() < f64::EPSILON);
        assert!((normalize_playback_rate(1.5, true) - 1.5).abs() < f64::EPSILON);
    }

    #[test]
    fn rewind_and_seek_clamping_match_expectations() {
        assert!(!MediaTransportLogic::should_rewind_track(2_999, 0));
        assert!(MediaTransportLogic::should_rewind_track(3_000, 0));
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
}
