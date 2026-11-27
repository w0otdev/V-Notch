//! Lock-free 32-entries-per-second diagnostic log rate limiter.

use std::sync::atomic::{AtomicI64, Ordering};

/// Maximum diagnostic log entries captured per 1000 ms window.
pub const MAX_ENTRIES_PER_SECOND: u32 = 32;

const MAX_CAS_ATTEMPTS: usize = 4;

/// Lock-free atomic rate limiter packing `(window_sec << 32) | count` into an `i64`.
#[derive(Debug)]
pub struct DiagnosticLogCapturePolicy {
    state_window_and_count: AtomicI64,
}

impl DiagnosticLogCapturePolicy {
    /// Creates a new capture policy initialized to `-1`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state_window_and_count: AtomicI64::new(-1),
        }
    }

    /// Attempts to reserve a diagnostic capture slot for `tick_count_ms`.
    pub fn try_capture(&self, tick_count_ms: i64) -> bool {
        try_capture_packed(&self.state_window_and_count, tick_count_ms)
    }
}

impl Default for DiagnosticLogCapturePolicy {
    fn default() -> Self {
        Self::new()
    }
}

/// Executes the packed 4-attempt CAS rate-limiter update on `state_window_and_count`.
#[inline]
pub fn try_capture_packed(state_window_and_count: &AtomicI64, tick_count_ms: i64) -> bool {
    let window = (tick_count_ms / 1000).wrapping_shl(32);
    let mut previous = state_window_and_count.load(Ordering::Acquire);
    for _ in 0..MAX_CAS_ATTEMPTS {
        let count = if (previous & !0xFFFF_FFFF_i64) == window {
            u32::try_from(previous.cast_unsigned() & 0xFFFF_FFFF).unwrap_or(0)
        } else {
            0
        };
        if count >= MAX_ENTRIES_PER_SECOND {
            return false;
        }
        let next = window | i64::from(count + 1);
        match state_window_and_count.compare_exchange_weak(
            previous,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(actual) => previous = actual,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_32_per_second_cap_and_resets_next_window() {
        let policy = DiagnosticLogCapturePolicy::new();
        for i in 0..i64::from(MAX_ENTRIES_PER_SECOND) {
            assert!(policy.try_capture(10_000 + i));
        }
        assert!(!policy.try_capture(10_999));
        assert!(policy.try_capture(11_000));
    }
}
