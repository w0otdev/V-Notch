//! Priority-preemptive compact pill slot arbitration.

/// Compact pill priority slot (`None = 0 < Clipboard < Volume < Bluetooth < Charging < Greeting`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum CompactPillSlot {
    /// No active transient pill.
    #[default]
    None = 0,
    /// Clipboard copy feedback pill.
    Clipboard = 1,
    /// Volume change pill.
    Volume = 2,
    /// Bluetooth device connection pill.
    Bluetooth = 3,
    /// Battery charging status pill.
    Charging = 4,
    /// Startup greeting pill.
    Greeting = 5,
}

impl CompactPillSlot {
    /// Converts a raw integer slot into [`CompactPillSlot`], returning `None` if out of range.
    #[must_use]
    pub const fn from_i32(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::None),
            1 => Some(Self::Clipboard),
            2 => Some(Self::Volume),
            3 => Some(Self::Bluetooth),
            4 => Some(Self::Charging),
            5 => Some(Self::Greeting),
            _ => None,
        }
    }
}

/// Outcome of an acquisition attempt on [`CompactPillArbiter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactPillAcquireResult {
    /// Whether the requested slot acquired ownership.
    pub won: bool,
    /// Slot that was preempted (or blocked the request when `won == false`).
    pub preempted: CompactPillSlot,
    /// Monotonic lease token assigned on win, or `0` on loss.
    pub token: i32,
}

/// Raw ABI-compatible state bundle for stateless `vn_compact_pill_try_acquire` shims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactPillRawState {
    /// Current active slot integer.
    pub active_slot: i32,
    /// Current active token.
    pub active_token: i32,
    /// Next token counter.
    pub next_token: i32,
    /// Monotonic revision counter.
    pub revision: i64,
}

/// Raw acquisition outcome matching `CompactPillArbiter.cpp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactPillRawOutcome {
    /// Whether acquisition succeeded (`1` or `0`).
    pub won: bool,
    /// Preempted or blocking slot integer.
    pub preempted: i32,
    /// Issued token (`0` if rejected).
    pub token: i32,
}

/// Stateless C++-compatible raw slot arbitration transition.
#[must_use]
pub fn compact_pill_try_acquire_raw(
    requested_slot: i32,
    state: &mut CompactPillRawState,
) -> CompactPillRawOutcome {
    if requested_slot == 0 {
        return CompactPillRawOutcome {
            won: false,
            preempted: 0,
            token: 0,
        };
    }
    let active = state.active_slot;
    if active != 0 && requested_slot < active {
        return CompactPillRawOutcome {
            won: false,
            preempted: active,
            token: 0,
        };
    }
    let preempted = if active != 0 && active != requested_slot {
        active
    } else {
        0
    };
    state.active_slot = requested_slot;
    let tok = state.next_token;
    state.next_token = state.next_token.wrapping_add(1);
    state.active_token = tok;
    state.revision = state.revision.wrapping_add(1);
    CompactPillRawOutcome {
        won: true,
        preempted,
        token: tok,
    }
}

/// Stateful priority arbiter managing compact pill slot ownership and revision tokens.
#[derive(Debug, Clone)]
pub struct CompactPillArbiter {
    active_slot: CompactPillSlot,
    active_token: i32,
    next_token: i32,
    revision: i64,
}

impl Default for CompactPillArbiter {
    fn default() -> Self {
        Self::new()
    }
}

impl CompactPillArbiter {
    /// Creates an idle arbiter with `next_token = 1` and `revision = 0`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active_slot: CompactPillSlot::None,
            active_token: 0,
            next_token: 1,
            revision: 0,
        }
    }

    /// Current monotonic revision number.
    #[must_use]
    pub const fn revision(&self) -> i64 {
        self.revision
    }

    /// Current active slot (`None` if idle).
    #[must_use]
    pub const fn active_slot(&self) -> CompactPillSlot {
        self.active_slot
    }

    /// Current active lease token (`0` if idle).
    #[must_use]
    pub const fn active_token(&self) -> i32 {
        self.active_token
    }

    /// Returns whether `slot` is currently active.
    #[must_use]
    pub const fn is_active(&self, slot: CompactPillSlot) -> bool {
        self.active_slot as i32 == slot as i32
    }

    /// Returns whether `token` matches the currently active non-zero lease token.
    #[must_use]
    pub const fn is_token_current(&self, token: i32) -> bool {
        token != 0 && token == self.active_token
    }

    /// Returns whether `revision` matches the current revision and no pill is active.
    #[must_use]
    pub const fn can_restore_media(&self, revision: i64) -> bool {
        revision == self.revision && matches!(self.active_slot, CompactPillSlot::None)
    }

    /// Returns whether `slot` could currently preempt or acquire ownership.
    #[must_use]
    pub const fn can_acquire(&self, slot: CompactPillSlot) -> bool {
        if matches!(slot, CompactPillSlot::None) {
            return false;
        }
        matches!(self.active_slot, CompactPillSlot::None)
            || (slot as i32) >= (self.active_slot as i32)
    }

    /// Attempts to acquire `slot`, preempting equal or lower-priority active slots.
    pub fn try_acquire(&mut self, slot: CompactPillSlot) -> CompactPillAcquireResult {
        let mut raw = CompactPillRawState {
            active_slot: self.active_slot as i32,
            active_token: self.active_token,
            next_token: self.next_token,
            revision: self.revision,
        };
        let outcome = compact_pill_try_acquire_raw(slot as i32, &mut raw);
        self.active_slot =
            CompactPillSlot::from_i32(raw.active_slot).unwrap_or(CompactPillSlot::None);
        self.active_token = raw.active_token;
        self.next_token = raw.next_token;
        self.revision = raw.revision;
        CompactPillAcquireResult {
            won: outcome.won,
            preempted: CompactPillSlot::from_i32(outcome.preempted)
                .unwrap_or(CompactPillSlot::None),
            token: outcome.token,
        }
    }

    /// Releases active ownership if `token` is non-zero and matches `active_token`.
    pub fn release(&mut self, token: i32) {
        if token == 0 || token != self.active_token {
            return;
        }
        self.active_slot = CompactPillSlot::None;
        self.active_token = 0;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Unconditionally clears active ownership and bumps the revision.
    pub fn force_clear(&mut self) {
        self.active_slot = CompactPillSlot::None;
        self.active_token = 0;
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn arbiter_respects_priority_and_tokens() {
        let mut arb = CompactPillArbiter::new();
        assert!(!arb.can_acquire(CompactPillSlot::None));
        assert!(arb.can_restore_media(0));
        let r1 = arb.try_acquire(CompactPillSlot::Volume);
        assert!(r1.won);
        assert_eq!(r1.token, 1);
        let r2 = arb.try_acquire(CompactPillSlot::Clipboard);
        assert!(!r2.won);
        assert_eq!(r2.preempted, CompactPillSlot::Volume);
        arb.release(r1.token);
        assert_eq!(arb.active_slot(), CompactPillSlot::None);
        assert!(arb.can_restore_media(2));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]

        #[test]
        fn arbiter_revision_monotonically_increases_on_mutations(ops in prop::collection::vec(0u8..7, 1..64)) {
            let mut arb = CompactPillArbiter::new();
            let mut prev_rev = arb.revision();
            let mut last_token = 0;
            for op in ops {
                match op {
                    0..=5 => {
                        let slot = CompactPillSlot::from_i32(i32::from(op)).unwrap_or(CompactPillSlot::None);
                        let res = arb.try_acquire(slot);
                        if res.won {
                            last_token = res.token;
                            prop_assert!(arb.revision() > prev_rev);
                        } else {
                            prop_assert_eq!(arb.revision(), prev_rev);
                        }
                    }
                    _ => {
                        arb.release(last_token);
                    }
                }
                prop_assert!(arb.revision() >= prev_rev);
                prev_rev = arb.revision();
            }
        }
    }
}
