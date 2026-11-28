//! Tokio 100ms countdown timer + 30s calendar day-rollover ticker host.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::task::AbortHandle;
use vnotch_core::power::{CalendarDayTicker, CountdownEngine, CountdownTickPod, TICKS_PER_SECOND};

use super::{ActorCancel, shared_runtime};

/// Countdown command codes passed to `vn_countdown_command`.
pub const COUNTDOWN_OP_SNAPSHOT: u32 = 0;
/// Start countdown.
pub const COUNTDOWN_OP_START: u32 = 1;
/// Pause countdown.
pub const COUNTDOWN_OP_PAUSE: u32 = 2;
/// Resume countdown.
pub const COUNTDOWN_OP_RESUME: u32 = 3;
/// Reset countdown.
pub const COUNTDOWN_OP_RESET: u32 = 4;
/// Step duration by `param` (`+1` or `-1`).
pub const COUNTDOWN_OP_ADJUST_DURATION: u32 = 5;
/// Set custom duration in ticks (`param`).
pub const COUNTDOWN_OP_SET_CUSTOM_TICKS: u32 = 6;
/// Advance running timer to current wall tick (`param == 0` uses elapsed monotonic ticks).
pub const COUNTDOWN_OP_TICK: u32 = 7;

/// Host behind `CountdownHandle`.
pub struct CountdownHost {
    epoch: Instant,
    engine: Mutex<CountdownEngine>,
    calendar_day_tick_enabled: AtomicBool,
    day_ticker: Mutex<CalendarDayTicker>,
    cancel: Arc<ActorCancel>,
    tick_abort: Mutex<Option<AbortHandle>>,
}

impl Default for CountdownHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for CountdownHost {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.tick_abort.lock().take() {
            abort.abort();
        }
    }
}

impl CountdownHost {
    /// Creates an idle `25:00` countdown host.
    #[must_use]
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            engine: Mutex::new(CountdownEngine::new()),
            calendar_day_tick_enabled: AtomicBool::new(false),
            day_ticker: Mutex::new(CalendarDayTicker::default()),
            cancel: Arc::new(ActorCancel::new()),
            tick_abort: Mutex::new(None),
        }
    }

    fn now_ticks(&self) -> i64 {
        let elapsed_ns = self.epoch.elapsed().as_nanos();
        i64::try_from(elapsed_ns / 100).unwrap_or(i64::MAX)
    }

    /// Executes one state-machine operation and returns the resulting [`CountdownTickPod`].
    pub fn command(&self, op: u32, param: i64) -> CountdownTickPod {
        let now = if op == COUNTDOWN_OP_TICK && param > 0 {
            param
        } else {
            self.now_ticks()
        };
        let mut eng = self.engine.lock();
        match op {
            COUNTDOWN_OP_START => {
                let _ = eng.start(now);
                eng.tick_pod(false)
            }
            COUNTDOWN_OP_PAUSE => {
                let snap = eng.pause(now);
                eng.tick_pod(snap.completed_edge)
            }
            COUNTDOWN_OP_RESUME => {
                let _ = eng.resume(now);
                eng.tick_pod(false)
            }
            COUNTDOWN_OP_RESET => {
                let _ = eng.reset(now);
                eng.tick_pod(false)
            }
            COUNTDOWN_OP_ADJUST_DURATION => {
                let dir = i32::try_from(param.clamp(-1, 1)).unwrap_or(0);
                let _ = eng.adjust_duration(dir, now);
                eng.tick_pod(false)
            }
            COUNTDOWN_OP_SET_CUSTOM_TICKS => {
                let _ = eng.set_custom_duration(param, now);
                eng.tick_pod(false)
            }
            COUNTDOWN_OP_TICK => eng.advance_pod(now),
            _ => eng.tick_pod(false),
        }
    }

    /// Enables or disables the 30s calendar day-rollover tick flag.
    pub fn set_day_tick_enabled(&self, enabled: bool) {
        self.calendar_day_tick_enabled
            .store(enabled, Ordering::Release);
    }

    /// Evaluates one local date key rollover (`yyyymmdd`) on the shared [`CalendarDayTicker`].
    pub fn check_day_rollover(&self, date_key: i32) -> bool {
        if !self.calendar_day_tick_enabled.load(Ordering::Acquire) || date_key <= 0 {
            return false;
        }
        let year = date_key / 10_000;
        let month = u8::try_from((date_key / 100) % 100).unwrap_or(1);
        let day = u8::try_from(date_key % 100).unwrap_or(1);
        self.day_ticker.lock().tick(year, month, day)
    }

    /// Schedules a cancel-safe 100 ms / 30 s background ticker loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.tick_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let handle = rt.spawn(async move {
            let notifier = cancel.notifier();
            tokio::select! {
                () = notifier.notified() => {}
                () = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        });
        *guard = Some(handle.abort_handle());
    }
}

/// Converts whole seconds to 100ns ticks.
#[must_use]
pub const fn seconds_to_ticks(secs: i64) -> i64 {
    secs.saturating_mul(TICKS_PER_SECOND)
}
