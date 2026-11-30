//! High-resolution stopwatch deadline and wake-up delay math for UI scheduled timers.

use crate::VnCoreError;

/// Largest IEEE-754 binary64 value strictly less than `i64::MAX`.
const MAX_SAFE_INT64_DOUBLE: f64 = 9_223_372_036_854_774_784.0;

/// Input parameters for [`smooth_scroll_step`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmoothScrollInput {
    /// Current scroll offset in DIPs.
    pub current_offset: f64,
    /// Target scroll offset in DIPs.
    pub target_offset: f64,
    /// Current inertial velocity in DIPs/frame.
    pub velocity: f64,
    /// Maximum scrollable extent in DIPs.
    pub max_scroll: f64,
    /// Per-frame velocity damping factor `[0.0, 0.999]`.
    pub friction: f64,
    /// Settle threshold for offset delta and velocity.
    pub min_velocity: f64,
    /// Elapsed time in seconds.
    pub dt_seconds: f64,
}

/// Output of [`smooth_scroll_step`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmoothScrollOutput {
    /// Next clamped scroll offset in DIPs.
    pub next_offset: f64,
    /// Next decayed velocity.
    pub next_velocity: f64,
    /// True when scrolling has settled at `target_offset`.
    pub settled: bool,
}

/// Input parameters for [`compute_progressive_blur_cascade`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressiveBlurCascadeInput {
    /// Requested item count (`>= 0`).
    pub item_count: i32,
    /// Base delay in milliseconds.
    pub base_delay_ms: i32,
    /// Scroll/entry direction (`< 0` slides from top, `>= 0` slides from bottom).
    pub direction: i32,
    /// Whether the target is a popup menu list (`true`) or settings card (`false`).
    pub is_menu_list: bool,
}

/// Per-item progressive blur reveal parameters (`vn_ui_compute_progressive_blur_cascade`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressiveBlurStep {
    /// Stagger delay in milliseconds.
    pub delay_ms: i32,
    /// Opacity fade duration in milliseconds.
    pub fade_duration_ms: i32,
    /// Blur radius decay duration in milliseconds.
    pub blur_duration_ms: i32,
    /// Vertical slide duration in milliseconds.
    pub slide_duration_ms: i32,
    /// Initial blur radius in DIPs.
    pub start_blur_radius: f64,
    /// Initial opacity (`0.0`).
    pub start_opacity: f64,
    /// Initial vertical translation offset in DIPs.
    pub start_translate_y: f64,
}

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

#[inline]
fn settled_scroll(target: f64) -> SmoothScrollOutput {
    SmoothScrollOutput {
        next_offset: target,
        next_velocity: 0.0,
        settled: true,
    }
}

#[inline]
fn sanitize_pos_f64(value: f64, fallback: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// Advances smooth inertial scroll by `dt_seconds` (`vn_ui_smooth_scroll_step`).
#[must_use]
pub fn smooth_scroll_step(input: SmoothScrollInput) -> SmoothScrollOutput {
    let safe_max = sanitize_pos_f64(input.max_scroll, 0.0);
    let clamped_target = if input.target_offset.is_finite() {
        input.target_offset.clamp(0.0, safe_max)
    } else {
        0.0
    };
    if !input.current_offset.is_finite()
        || !input.target_offset.is_finite()
        || !input.velocity.is_finite()
    {
        return settled_scroll(clamped_target);
    }
    let frames = (sanitize_pos_f64(input.dt_seconds, 1.0 / 60.0) * 60.0).clamp(0.25, 3.0);
    let safe_friction = if input.friction.is_finite() {
        input.friction.clamp(0.0, 0.999)
    } else {
        0.0
    };
    let safe_min_vel = sanitize_pos_f64(input.min_velocity, 0.05);
    let next_vel = input.velocity * safe_friction.powf(frames);
    let alpha = 1.0 - (1.0 - 0.18_f64).powf(frames);
    let step = (clamped_target - input.current_offset) * alpha + next_vel * (0.4 * frames);
    if !step.is_finite() || !next_vel.is_finite() {
        return settled_scroll(clamped_target);
    }
    let next_off = (input.current_offset + step).clamp(0.0, safe_max);
    if (clamped_target - next_off).abs() < safe_min_vel && next_vel.abs() < safe_min_vel {
        return settled_scroll(clamped_target);
    }
    SmoothScrollOutput {
        next_offset: next_off,
        next_velocity: next_vel,
        settled: false,
    }
}

/// Computes progressive blur reveal timings for up to `min(item_count, out_steps.len())` items.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `item_count < 0`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Item counts and rounded durations in ms fit cleanly within f64 mantissa and i32"
)]
pub fn compute_progressive_blur_cascade(
    input: ProgressiveBlurCascadeInput,
    out_steps: &mut [ProgressiveBlurStep],
) -> Result<usize, VnCoreError> {
    let Ok(requested) = usize::try_from(input.item_count) else {
        return Err(VnCoreError::InvalidArg("item_count must be non-negative"));
    };
    let count = requested.min(out_steps.len());
    if count == 0 {
        return Ok(0);
    }

    let dir_sign = if input.direction < 0 { -1.0 } else { 1.0 };
    let clamped_base_delay = i64::from(input.base_delay_ms.max(0));
    let denom = (count - 1).max(1) as f64;
    let (step_stagger_ms, min_blur, max_blur, base_slide) = if input.is_menu_list {
        (38.0, 12.0, 26.0, 10.0)
    } else {
        (50.0, 14.0, 24.0, 14.0)
    };

    for (idx, step) in out_steps[..count].iter_mut().enumerate() {
        let t = if count > 1 { (idx as f64) / denom } else { 0.0 };
        let damped_index = (idx as f64) * (1.0 - 0.14 * t);
        let raw_stagger = (damped_index * step_stagger_ms).clamp(0.0, f64::from(i32::MAX));
        *step = ProgressiveBlurStep {
            delay_ms: (clamped_base_delay + raw_stagger.round() as i64).min(i64::from(i32::MAX))
                as i32,
            fade_duration_ms: (380.0 + t * 160.0).round() as i32,
            blur_duration_ms: (500.0 + t * 220.0).round() as i32,
            slide_duration_ms: (500.0 + t * 160.0).round() as i32,
            start_blur_radius: min_blur + (max_blur - min_blur) * t,
            start_opacity: 0.0,
            start_translate_y: dir_sign * (base_slide + t * 6.0),
        };
    }

    Ok(count)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{
        ProgressiveBlurCascadeInput, ProgressiveBlurStep, SmoothScrollInput, compute_due_timestamp,
        compute_progressive_blur_cascade, compute_wakeup_delay_ms, smooth_scroll_step,
    };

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

        #[test]
        fn smooth_scroll_step_always_clamps_finite_output(
            current in -1e4f64..1e4f64,
            target in -1e4f64..1e4f64,
            velocity in -1e4f64..1e4f64,
            max_scroll in -100.0f64..1e4f64,
            friction in -1.0f64..2.0f64,
            dt in -0.1f64..0.5f64,
        ) {
            let out = smooth_scroll_step(SmoothScrollInput {
                current_offset: current,
                target_offset: target,
                velocity,
                max_scroll,
                friction,
                min_velocity: 0.05,
                dt_seconds: dt,
            });
            let safe_max = max_scroll.max(0.0);
            prop_assert!(out.next_offset.is_finite() && out.next_velocity.is_finite());
            prop_assert!((0.0..=safe_max).contains(&out.next_offset));
        }
    }

    fn zero_blur_step() -> ProgressiveBlurStep {
        ProgressiveBlurStep {
            delay_ms: 0,
            fade_duration_ms: 0,
            blur_duration_ms: 0,
            slide_duration_ms: 0,
            start_blur_radius: 0.0,
            start_opacity: 0.0,
            start_translate_y: 0.0,
        }
    }

    #[test]
    fn progressive_blur_cascade_matches_menu_curve() {
        let mut steps = [zero_blur_step(); 3];
        let req = ProgressiveBlurCascadeInput {
            item_count: 5,
            base_delay_ms: 20,
            direction: -1,
            is_menu_list: true,
        };
        assert_eq!(
            compute_progressive_blur_cascade(req, &mut steps).unwrap(),
            3
        );
        assert_eq!(
            (
                steps[0].delay_ms,
                steps[0].fade_duration_ms,
                steps[2].fade_duration_ms
            ),
            (20, 380, 540)
        );
        assert!(
            (steps[0].start_blur_radius - 12.0).abs() < 1e-12
                && (steps[2].start_blur_radius - 26.0).abs() < 1e-12
        );
        assert!((steps[0].start_translate_y + 10.0).abs() < 1e-12);
    }

    #[test]
    fn progressive_blur_cascade_rejects_negative_count() {
        let mut steps = [zero_blur_step(); 3];
        let bad = ProgressiveBlurCascadeInput {
            item_count: -1,
            base_delay_ms: 0,
            direction: 1,
            is_menu_list: false,
        };
        assert!(compute_progressive_blur_cascade(bad, &mut steps).is_err());
    }
}
