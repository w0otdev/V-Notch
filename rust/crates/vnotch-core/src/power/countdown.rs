//! Countdown timer state machine and calendar day-rollover tracker reusing `foundation::controls`.

use serde::Serialize;

use crate::foundation::controls::{
    CALENDAR_CELL_WIDTH, CALENDAR_HIGHLIGHT_DIAMETER, CALENDAR_TOTAL_DAYS, CalendarScrollStep,
    calendar_compute_scroll_step, timer_compute_adjust_ticks, timer_compute_progress,
    timer_format_remaining, timer_parse_custom_time,
};

/// 100-nanosecond ticks per second (`.NET TimeSpan.TicksPerSecond`).
pub const TICKS_PER_SECOND: i64 = 10_000_000;

/// Ticks per minute.
pub const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;

/// Ticks per hour.
pub const TICKS_PER_HOUR: i64 = 60 * TICKS_PER_MINUTE;

/// Ticks per day.
pub const TICKS_PER_DAY: i64 = 24 * TICKS_PER_HOUR;

/// Minimum configurable countdown duration (`5 s`).
pub const MIN_CUSTOM_DURATION_TICKS: i64 = 5 * TICKS_PER_SECOND;

/// Minimum stepped adjustment duration (`1 min`).
pub const MIN_ADJUST_DURATION_TICKS: i64 = TICKS_PER_MINUTE;

/// Maximum countdown duration (`7 days`).
pub const MAX_DURATION_TICKS: i64 = 7 * TICKS_PER_DAY;

/// Default countdown duration (`25 min`).
pub const DEFAULT_DURATION_TICKS: i64 = 25 * TICKS_PER_MINUTE;

/// Parses custom countdown text (`"90"`, `"1:30"`, `"1:01:01"`, `"1h 30m"`, `"45s"`).
#[must_use]
pub fn parse_custom_duration_ticks(input: &str) -> Option<i64> {
    timer_parse_custom_time(input)
}

/// Formats remaining countdown ticks (`7d 00h`, `01:01:01`, or `01:30`).
#[must_use]
pub fn format_remaining_ticks(remaining_ticks: i64) -> String {
    timer_format_remaining(remaining_ticks)
}

/// Computes the next stepped duration in ticks and whether it changed.
#[must_use]
pub fn compute_adjust_ticks(current_duration_ticks: i64, direction: i32) -> (i64, bool) {
    timer_compute_adjust_ticks(current_duration_ticks, direction)
}

/// Computes normalized countdown completion progress in `[0.0, 1.0]`.
#[must_use]
pub fn compute_progress(duration_ticks: i64, remaining_ticks: i64) -> f64 {
    timer_compute_progress(duration_ticks, remaining_ticks)
}

/// Allocation-free copyable snapshot emitted on each countdown tick.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CountdownTickPod {
    /// Configured duration in 100ns ticks.
    pub duration_ticks: i64,
    /// Remaining time in 100ns ticks.
    pub remaining_ticks: i64,
    /// Completion progress in `[0.0, 1.0]`.
    pub progress: f64,
    /// Whether the countdown is actively running.
    pub is_running: bool,
    /// `true` on the transition that completes the active run.
    pub completed_edge: bool,
    /// Monotonic run identifier (`1`-based once started).
    pub active_run_id: i64,
}

/// Immutable snapshot emitted by [`CountdownEngine`].
#[derive(Debug, Clone, PartialEq)]
pub struct CountdownSnapshot {
    /// Configured duration in 100ns ticks.
    pub duration_ticks: i64,
    /// Remaining time in 100ns ticks.
    pub remaining_ticks: i64,
    /// Completion progress in `[0.0, 1.0]`.
    pub progress: f64,
    /// Whether the countdown is actively running.
    pub is_running: bool,
    /// `true` on the transition that completes the active run.
    pub completed_edge: bool,
    /// Monotonic run identifier (`1`-based once started).
    pub active_run_id: i64,
    /// Formatted display text (`MM:SS`, `HH:MM:SS`, or `Xd YYh`).
    pub display_text: String,
}

/// Pure countdown timer and tracker state machine replacing `TimerViewModel`, `CountdownTracker`,
/// and `CountdownController`.
#[derive(Debug, Clone)]
pub struct CountdownEngine {
    duration_ticks: i64,
    inv_duration: f64,
    remaining_ticks: i64,
    is_running: bool,
    active_run_id: i64,
    has_fired_completed_for_run: bool,
    last_timestamp_ticks: Option<i64>,
}

impl Default for CountdownEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Matches timer_compute_progress f64 division precision"
)]
const fn inv_ticks(duration_ticks: i64) -> f64 {
    if duration_ticks > 0 {
        1.0 / (duration_ticks as f64)
    } else {
        0.0
    }
}

impl CountdownEngine {
    /// Creates a new countdown engine initialized to `25:00` paused.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            duration_ticks: DEFAULT_DURATION_TICKS,
            inv_duration: inv_ticks(DEFAULT_DURATION_TICKS),
            remaining_ticks: DEFAULT_DURATION_TICKS,
            is_running: false,
            active_run_id: 0,
            has_fired_completed_for_run: false,
            last_timestamp_ticks: None,
        }
    }

    /// Returns an allocation-free [`CountdownTickPod`] of the current timer state.
    #[inline]
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        reason = "Matches timer_compute_progress f64 ratio computation"
    )]
    pub fn tick_pod(&self, completed_edge: bool) -> CountdownTickPod {
        let progress = if self.duration_ticks <= 0 {
            0.0
        } else {
            let ratio = (self.remaining_ticks as f64) * self.inv_duration;
            1.0 - ratio.clamp(0.0, 1.0)
        };
        CountdownTickPod {
            duration_ticks: self.duration_ticks,
            remaining_ticks: self.remaining_ticks,
            progress,
            is_running: self.is_running,
            completed_edge,
            active_run_id: self.active_run_id,
        }
    }

    /// Returns a snapshot of the current timer state.
    #[must_use]
    pub fn snapshot(&self, completed_edge: bool) -> CountdownSnapshot {
        let pod = self.tick_pod(completed_edge);
        CountdownSnapshot {
            duration_ticks: pod.duration_ticks,
            remaining_ticks: pod.remaining_ticks,
            progress: pod.progress,
            is_running: pod.is_running,
            completed_edge: pod.completed_edge,
            active_run_id: pod.active_run_id,
            display_text: format_remaining_ticks(pod.remaining_ticks),
        }
    }

    /// Starts a new countdown run at `now_ticks`, resetting remaining if `<= 0`.
    pub fn start(&mut self, now_ticks: i64) -> CountdownSnapshot {
        self.active_run_id += 1;
        self.has_fired_completed_for_run = false;
        if self.remaining_ticks <= 0 {
            self.remaining_ticks = self.duration_ticks;
        }
        self.is_running = true;
        self.last_timestamp_ticks = Some(now_ticks);
        self.snapshot(false)
    }

    /// Advances the running timer to `now_ticks`, returning an allocation-free [`CountdownTickPod`].
    #[inline]
    pub fn advance_pod(&mut self, now_ticks: i64) -> CountdownTickPod {
        if !self.is_running {
            return self.tick_pod(false);
        }
        let Some(prev) = self.last_timestamp_ticks else {
            self.last_timestamp_ticks = Some(now_ticks);
            return self.tick_pod(false);
        };
        self.last_timestamp_ticks = Some(now_ticks);
        let elapsed = now_ticks.saturating_sub(prev);
        if elapsed <= 0 {
            return self.tick_pod(false);
        }
        self.remaining_ticks -= elapsed;
        let completed_now = if self.remaining_ticks <= 0 {
            self.remaining_ticks = 0;
            self.is_running = false;
            !self.has_fired_completed_for_run
        } else {
            false
        };
        if completed_now {
            self.has_fired_completed_for_run = true;
        }
        self.tick_pod(completed_now)
    }

    /// Advances the running timer to `now_ticks`, firing `completed_edge` at most once per run.
    pub fn advance(&mut self, now_ticks: i64) -> CountdownSnapshot {
        let pod = self.advance_pod(now_ticks);
        CountdownSnapshot {
            duration_ticks: pod.duration_ticks,
            remaining_ticks: pod.remaining_ticks,
            progress: pod.progress,
            is_running: pod.is_running,
            completed_edge: pod.completed_edge,
            active_run_id: pod.active_run_id,
            display_text: format_remaining_ticks(pod.remaining_ticks),
        }
    }

    /// Pauses the running timer at `now_ticks`, advancing elapsed time first.
    pub fn pause(&mut self, now_ticks: i64) -> CountdownSnapshot {
        if !self.is_running {
            return self.snapshot(false);
        }
        let snap = self.advance(now_ticks);
        self.is_running = false;
        self.snapshot(snap.completed_edge)
    }

    /// Resumes a paused timer with remaining time `> 0` at `now_ticks`.
    pub fn resume(&mut self, now_ticks: i64) -> CountdownSnapshot {
        if self.is_running || self.remaining_ticks <= 0 {
            return self.snapshot(false);
        }
        self.is_running = true;
        self.last_timestamp_ticks = Some(now_ticks);
        self.snapshot(false)
    }

    /// Stops and resets remaining time back to the configured duration.
    pub fn reset(&mut self, now_ticks: i64) -> CountdownSnapshot {
        self.active_run_id += 1;
        self.has_fired_completed_for_run = false;
        self.is_running = false;
        self.remaining_ticks = self.duration_ticks;
        self.last_timestamp_ticks = Some(now_ticks);
        self.snapshot(false)
    }

    /// Steps duration up/down when paused; returns `(snapshot, changed)`.
    pub fn adjust_duration(&mut self, direction: i32, now_ticks: i64) -> (CountdownSnapshot, bool) {
        if self.is_running || direction == 0 {
            return (self.snapshot(false), false);
        }
        let (next, changed) = compute_adjust_ticks(self.duration_ticks, direction);
        if changed {
            self.duration_ticks = next;
            self.inv_duration = inv_ticks(next);
            self.remaining_ticks = next;
            self.last_timestamp_ticks = Some(now_ticks);
        }
        (self.snapshot(false), changed)
    }

    /// Sets a custom duration clamped to `[5 s, 7 d]`, stopping any active run.
    pub fn set_custom_duration(&mut self, ticks: i64, now_ticks: i64) -> CountdownSnapshot {
        let clamped = ticks.clamp(MIN_CUSTOM_DURATION_TICKS, MAX_DURATION_TICKS);
        self.is_running = false;
        self.duration_ticks = clamped;
        self.inv_duration = inv_ticks(clamped);
        self.remaining_ticks = clamped;
        self.last_timestamp_ticks = Some(now_ticks);
        self.snapshot(false)
    }
}

/// Static calendar strip layout metrics returned by `vn_calendar_get_geometry_v2`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CalendarGeometry {
    /// Width of a single day column in DIPs.
    pub cell_width: f64,
    /// Diameter of the active day highlight circle in DIPs.
    pub highlight_diameter: f64,
    /// Number of visible days in the strip (`11`).
    pub total_days: i32,
}

/// Returns the canonical calendar strip geometry.
#[must_use]
pub const fn calendar_geometry() -> CalendarGeometry {
    CalendarGeometry {
        cell_width: CALENDAR_CELL_WIDTH,
        highlight_diameter: CALENDAR_HIGHLIGHT_DIAMETER,
        total_days: CALENDAR_TOTAL_DAYS,
    }
}

/// Computes a calendar wheel scroll step using [`calendar_compute_scroll_step`].
#[must_use]
pub fn calendar_scroll_step(
    accumulator: f64,
    delta: i32,
    current_center_idx: i32,
) -> CalendarScrollStep {
    calendar_compute_scroll_step(accumulator, delta, current_center_idx)
}

/// Tracks local calendar date keys across 30-second ticks to signal day rollovers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CalendarDayTicker {
    last_date_key: Option<i32>,
}

impl CalendarDayTicker {
    /// Records `(year, month, day)` and returns `true` if the local date changed since last tick.
    pub fn tick(&mut self, year: i32, month: u8, day: u8) -> bool {
        let key = year * 10_000 + i32::from(month) * 100 + i32::from(day);
        let rollover = self.last_date_key.is_some_and(|prev| prev != key);
        self.last_date_key = Some(key);
        rollover
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn custom_duration_parse_and_format_match_golden() {
        assert_eq!(parse_custom_duration_ticks("  "), None);
        assert_eq!(
            parse_custom_duration_ticks("1:30"),
            Some(90 * TICKS_PER_SECOND)
        );
        assert_eq!(
            parse_custom_duration_ticks("1:01:01"),
            Some(3661 * TICKS_PER_SECOND)
        );
        assert_eq!(
            parse_custom_duration_ticks("1.5h 30s"),
            Some((5400 + 30) * TICKS_PER_SECOND)
        );
        assert_eq!(parse_custom_duration_ticks("+5"), None);
        assert_eq!(format_remaining_ticks(90 * TICKS_PER_SECOND), "01:30");
        assert_eq!(format_remaining_ticks(3661 * TICKS_PER_SECOND), "01:01:01");
        assert_eq!(format_remaining_ticks(7 * TICKS_PER_DAY), "7d 00h");
    }

    #[test]
    fn countdown_engine_completion_fires_once_per_run() {
        let mut engine = CountdownEngine::new();
        engine.set_custom_duration(20 * TICKS_PER_SECOND, 0);
        let s0 = engine.start(100 * TICKS_PER_SECOND);
        assert!(s0.is_running);
        assert_eq!(s0.active_run_id, 1);

        let s1 = engine.advance(110 * TICKS_PER_SECOND);
        assert!(!s1.completed_edge);
        assert_eq!(s1.remaining_ticks, 10 * TICKS_PER_SECOND);

        let s2 = engine.advance(120 * TICKS_PER_SECOND);
        assert!(s2.completed_edge);
        assert!(!s2.is_running);
        assert_eq!(s2.remaining_ticks, 0);

        let s3 = engine.advance(130 * TICKS_PER_SECOND);
        assert!(!s3.completed_edge);
    }

    #[test]
    fn calendar_day_ticker_detects_rollover() {
        let mut ticker = CalendarDayTicker::default();
        assert!(!ticker.tick(2026, 11, 27));
        assert!(!ticker.tick(2026, 11, 27));
        assert!(ticker.tick(2026, 11, 28));
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn progress_is_always_unit_interval(dur in any::<i64>(), rem in any::<i64>()) {
            let p = compute_progress(dur, rem);
            prop_assert!((0.0..=1.0).contains(&p));
        }

        #[test]
        fn adjust_ticks_always_bounded(cur in any::<i64>(), dir in -2i32..=2i32) {
            let (next, changed) = compute_adjust_ticks(cur, dir);
            if dir == 0 {
                prop_assert!(!changed);
                prop_assert_eq!(next, cur);
            } else {
                prop_assert!((MIN_ADJUST_DURATION_TICKS..=MAX_DURATION_TICKS).contains(&next));
            }
        }
    }
}
