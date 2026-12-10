//! Active lyric-line binary search and adaptive UI wakeup scheduling (`M10`).

const TICKS_PER_MS: i64 = 10_000;
const PAUSED_WAKEUP_MS: i32 = 250;
const LINE_CRUISE_WAKEUP_MS: i64 = 240;
const WORD_CRUISE_WAKEUP_MS: i64 = 100;
const ARRIVAL_WINDOW_MS: i64 = 260;
const ARRIVAL_LEAD_MS: i64 = 60;
const MIN_WAKEUP_MS: i64 = 12;
const FRAME_WAKEUP_MS: i64 = 33;

/// Flag indicating media playback is currently advancing.
pub const LYRIC_TIMELINE_FLAG_PLAYING: u32 = 1 << 0;
/// Flag indicating the active lyric line carries word-level karaoke timings.
pub const LYRIC_TIMELINE_FLAG_WORD_KARAOKE: u32 = 1 << 1;

/// Result of evaluating a sorted lyric timestamp table at a playback position (`8` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LyricTimelineEval {
    /// Active line index (`-1` when `timestamps_ticks` is empty or `position_ticks` precedes line `0`).
    pub active_index: i32,
    /// Recommended delay in milliseconds until the next UI timer check (`[12, 250]`).
    pub next_wakeup_ms: i32,
}

const _: () = assert!(size_of::<LyricTimelineEval>() == 8);

/// Finds the last lyric line whose timestamp is `<= position_ticks`, or `-1` before the first line.
#[must_use]
pub fn find_active_lyric_index(timestamps_ticks: &[i64], position_ticks: i64) -> i32 {
    if timestamps_ticks.is_empty() || position_ticks < timestamps_ticks[0] {
        return -1;
    }
    let upper = timestamps_ticks.partition_point(|&t| t <= position_ticks);
    i32::try_from(upper.saturating_sub(1)).unwrap_or(i32::MAX)
}

fn compute_next_wakeup_ms(
    timestamps_ticks: &[i64],
    active_index: i32,
    position_ticks: i64,
    flags: u32,
) -> i32 {
    let playing = (flags & LYRIC_TIMELINE_FLAG_PLAYING) != 0;
    if !playing || timestamps_ticks.is_empty() {
        return PAUSED_WAKEUP_MS;
    }
    let has_words = (flags & LYRIC_TIMELINE_FLAG_WORD_KARAOKE) != 0;
    let cruise_ms = if has_words {
        WORD_CRUISE_WAKEUP_MS
    } else {
        LINE_CRUISE_WAKEUP_MS
    };
    let next_idx = usize::try_from(active_index.saturating_add(1)).unwrap_or(usize::MAX);
    let Some(&next_ticks) = timestamps_ticks.get(next_idx) else {
        #[allow(clippy::cast_possible_truncation, reason = "cruise_ms is <= 240")]
        return cruise_ms as i32;
    };
    let rem_ms = next_ticks.saturating_sub(position_ticks).max(0) / TICKS_PER_MS;
    let clamped = if rem_ms <= ARRIVAL_WINDOW_MS {
        rem_ms.clamp(MIN_WAKEUP_MS, FRAME_WAKEUP_MS)
    } else {
        (rem_ms - ARRIVAL_LEAD_MS)
            .min(cruise_ms)
            .max(FRAME_WAKEUP_MS)
    };
    #[allow(clippy::cast_possible_truncation, reason = "clamped is in [12, 240]")]
    {
        clamped as i32
    }
}

/// Evaluates the active lyric line index and adaptive next timer interval in milliseconds.
#[must_use]
pub fn eval_lyric_timeline(
    timestamps_ticks: &[i64],
    position_ticks: i64,
    flags: u32,
) -> LyricTimelineEval {
    let active_index = find_active_lyric_index(timestamps_ticks, position_ticks);
    let next_wakeup_ms =
        compute_next_wakeup_ms(timestamps_ticks, active_index, position_ticks, flags);
    LyricTimelineEval {
        active_index,
        next_wakeup_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_search_handles_intro_duplicates_and_end_of_track() {
        let lines = [10_000_000_i64, 25_000_000, 25_000_000, 50_000_000];
        assert_eq!(find_active_lyric_index(&[], 0), -1);
        assert_eq!(find_active_lyric_index(&lines, 9_999_999), -1);
        assert_eq!(find_active_lyric_index(&lines, 10_000_000), 0);
        assert_eq!(find_active_lyric_index(&lines, 25_000_000), 2);
        assert_eq!(find_active_lyric_index(&lines, 90_000_000), 3);
    }

    #[test]
    fn adaptive_wakeup_cruises_mid_line_and_tightens_near_transition() {
        let lines = [10_000_000_i64, 50_000_000];
        let mid = eval_lyric_timeline(&lines, 15_000_000, LYRIC_TIMELINE_FLAG_PLAYING);
        assert_eq!(mid.active_index, 0);
        assert_eq!(mid.next_wakeup_ms, 240);

        let near = eval_lyric_timeline(&lines, 49_820_000, LYRIC_TIMELINE_FLAG_PLAYING);
        assert_eq!(near.active_index, 0);
        assert_eq!(near.next_wakeup_ms, 18);

        let paused = eval_lyric_timeline(&lines, 49_820_000, 0);
        assert_eq!(paused.next_wakeup_ms, 250);
    }
}
