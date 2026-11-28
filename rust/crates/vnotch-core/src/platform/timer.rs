//! High-resolution stopwatch deadline and wake-up delay math for UI scheduled timers.

/// Largest IEEE-754 binary64 value strictly less than `i64::MAX`.
const MAX_SAFE_INT64_DOUBLE: f64 = 9_223_372_036_854_774_784.0;

/// Computes the next stopwatch due timestamp in ticks, clamped to avoid signed overflow.
#[must_use]
pub fn compute_due_timestamp(
    now_timestamp: i64,
    interval_seconds: f64,
    stopwatch_frequency: i64,
) -> i64 {
    if stopwatch_frequency <= 0 {
        return now_timestamp;
    }
    let safe_seconds = if interval_seconds.is_finite() && interval_seconds > 0.0 {
        interval_seconds
    } else {
        0.0
    };
    let clamped_ms = (safe_seconds * 1000.0).max(1.0);
    #[allow(
        clippy::cast_precision_loss,
        reason = "Stopwatch frequency fits well inside 53-bit f64 significand (~10MHz)"
    )]
    let raw_ticks = (clamped_ms / 1000.0) * (stopwatch_frequency as f64);
    let max_headroom = if now_timestamp > 0 {
        i64::MAX - now_timestamp
    } else {
        i64::MAX
    };
    if !raw_ticks.is_finite() || raw_ticks >= MAX_SAFE_INT64_DOUBLE {
        return now_timestamp.saturating_add(max_headroom);
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "raw_ticks is finite and strictly below MAX_SAFE_INT64_DOUBLE"
    )]
    let delta_ticks = (raw_ticks.max(0.0) as i64).min(max_headroom);
    now_timestamp.saturating_add(delta_ticks)
}

/// Computes the ceiling wake-up delay in milliseconds `[1.0, i32::MAX as f64]`.
#[must_use]
pub fn compute_wakeup_delay_ms(
    next_timestamp: i64,
    now_timestamp: i64,
    stopwatch_frequency: i64,
) -> f64 {
    if stopwatch_frequency <= 0 || next_timestamp <= now_timestamp {
        return 1.0;
    }
    let delta_ticks = next_timestamp.abs_diff(now_timestamp);
    #[allow(
        clippy::cast_precision_loss,
        reason = "Exact C++ parity with static_cast<double>(uint64_t)"
    )]
    let milliseconds = ((delta_ticks as f64) * 1000.0) / (stopwatch_frequency as f64);
    if !milliseconds.is_finite() {
        return f64::from(i32::MAX);
    }
    milliseconds.ceil().clamp(1.0, f64::from(i32::MAX))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{compute_due_timestamp, compute_wakeup_delay_ms};

    #[test]
    fn due_timestamp_handles_normal_clamped_zero_negative_and_overflow() {
        let freq = 10_000_000_i64;
        assert_eq!(compute_due_timestamp(1000, 0.5, freq), 1000 + 5_000_000);
        // Minimum clamp is 1 ms = 10_000 ticks at 10 MHz.
        assert_eq!(compute_due_timestamp(1000, 0.0, freq), 1000 + 10_000);
        assert_eq!(compute_due_timestamp(1000, -2.0, freq), 1000 + 10_000);
        assert_eq!(compute_due_timestamp(1000, f64::NAN, freq), 1000 + 10_000);
        assert_eq!(
            compute_due_timestamp(1000, f64::INFINITY, freq),
            1000 + 10_000
        );
        // Non-positive frequency returns now_timestamp unchanged.
        assert_eq!(compute_due_timestamp(42, 1.0, 0), 42);
        assert_eq!(compute_due_timestamp(42, 1.0, -100), 42);
        // Overflow clamping near i64::MAX and negative now_timestamp.
        assert_eq!(compute_due_timestamp(i64::MAX - 50, 1.0, freq), i64::MAX);
        assert_eq!(compute_due_timestamp(100, 1e20, freq), i64::MAX);
        assert_eq!(compute_due_timestamp(-100, 1e20, freq), i64::MAX - 100);
        assert_eq!(compute_due_timestamp(i64::MIN, 1e20, freq), -1);
    }

    #[test]
    fn wakeup_delay_ms_handles_past_future_overflow_and_invalid_freq() {
        let freq = 10_000_000_i64;
        assert!((compute_wakeup_delay_ms(500, 500, freq) - 1.0).abs() < f64::EPSILON);
        assert!((compute_wakeup_delay_ms(100, 500, freq) - 1.0).abs() < f64::EPSILON);
        assert!((compute_wakeup_delay_ms(500, 100, 0) - 1.0).abs() < f64::EPSILON);
        assert!((compute_wakeup_delay_ms(500, 100, -1) - 1.0).abs() < f64::EPSILON);
        // Sub-millisecond delta rounds up to 1.0 ms; 10_001 ticks = 1.0001 ms -> ceil = 2.0 ms.
        assert!((compute_wakeup_delay_ms(1001, 1000, freq) - 1.0).abs() < f64::EPSILON);
        assert!((compute_wakeup_delay_ms(1000 + 10_001, 1000, freq) - 2.0).abs() < f64::EPSILON);
        // Spanning across zero and huge deltas clamp to i32::MAX.
        assert!(
            (compute_wakeup_delay_ms(5_000_000, -5_000_000, freq) - 1000.0).abs() < f64::EPSILON
        );
        assert!(
            (compute_wakeup_delay_ms(i64::MAX, i64::MIN, 1) - f64::from(i32::MAX)).abs()
                < f64::EPSILON
        );
    }

    proptest! {
        #![proptest_config(crate::platform::miri_safe_proptest_config())]

        #[test]
        fn due_timestamp_never_precedes_now_when_freq_positive(
            now in any::<i64>(),
            interval in -1e6f64..1e6f64,
            freq in 1i64..100_000_000i64,
        ) {
            let due = compute_due_timestamp(now, interval, freq);
            prop_assert!(due >= now);
        }

        #[test]
        fn wakeup_delay_is_always_bounded_in_one_to_i32_max(
            next in any::<i64>(),
            now in any::<i64>(),
            freq in any::<i64>(),
        ) {
            let delay = compute_wakeup_delay_ms(next, now, freq);
            prop_assert!(delay.is_finite());
            prop_assert!((1.0..=f64::from(i32::MAX)).contains(&delay));
        }
    }
}
