//! Tokio 100ms countdown timer + 30s calendar day-rollover ticker host.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::Notify;
use tokio::task::AbortHandle;
use vnotch_core::power::{CalendarDayTicker, CountdownEngine, CountdownTickPod};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use super::{ActorCancel, M05Event, acquire_m05_session_queue, shared_runtime};
use crate::events::EventQueue;

/// Countdown command codes passed to `vn_countdown_command`.
pub const COUNTDOWN_OP_TICK: u32 = 0;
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
/// Read current countdown snapshot without advancing.
pub const COUNTDOWN_OP_SNAPSHOT: u32 = 7;

struct CountdownInner {
    epoch: Instant,
    engine: Mutex<CountdownEngine>,
    calendar_day_tick_enabled: AtomicBool,
    day_ticker: Mutex<CalendarDayTicker>,
    events: Arc<EventQueue<M05Event>>,
    run_wake: Notify,
}

impl CountdownInner {
    fn now_ticks(&self) -> i64 {
        let elapsed_ns = self.epoch.elapsed().as_nanos();
        i64::try_from(elapsed_ns / 100).unwrap_or(i64::MAX)
    }

    fn command(&self, op: u32, param: i64) -> CountdownTickPod {
        let uses_timestamp = matches!(
            op,
            COUNTDOWN_OP_TICK
                | COUNTDOWN_OP_START
                | COUNTDOWN_OP_PAUSE
                | COUNTDOWN_OP_RESUME
                | COUNTDOWN_OP_RESET
        );
        let now = if uses_timestamp && param > 0 {
            param
        } else {
            self.now_ticks()
        };
        let pod = {
            let mut eng = self.engine.lock();
            apply_countdown_op(&mut eng, op, param, now)
        };
        if pod.completed_edge {
            let _ = self.events.push(M05Event::CountdownTick(pod));
        }
        pod
    }
}

fn apply_countdown_op(
    eng: &mut CountdownEngine,
    op: u32,
    param: i64,
    now: i64,
) -> CountdownTickPod {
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

impl CountdownInner {
    fn is_running(&self) -> bool {
        self.engine.lock().tick_pod(false).is_running
    }

    fn tick_local_calendar(&self, force_emit: bool) {
        if !self.calendar_day_tick_enabled.load(Ordering::Acquire) {
            return;
        }
        let mut st = SYSTEMTIME {
            wYear: 0,
            wMonth: 0,
            wDayOfWeek: 0,
            wDay: 0,
            wHour: 0,
            wMinute: 0,
            wSecond: 0,
            wMilliseconds: 0,
        };
        // SAFETY: `st` is a stack `SYSTEMTIME` written by `GetLocalTime`.
        unsafe { GetLocalTime(&raw mut st) };
        let year = i32::from(st.wYear);
        let month = u8::try_from(st.wMonth).unwrap_or(1);
        let day = u8::try_from(st.wDay).unwrap_or(1);
        let rollover = self.day_ticker.lock().tick(year, month, day);
        if force_emit || rollover {
            let _ = self.events.push(M05Event::CalendarTick {
                local_year: year,
                local_month: month,
                local_day: day,
                day_rollover: rollover,
            });
        }
    }
}

/// Host behind `CountdownHandle`.
pub struct CountdownHost {
    inner: Arc<CountdownInner>,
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
    /// Creates an idle `25:00` countdown host without a shared session.
    #[must_use]
    pub fn new() -> Self {
        Self::for_session(0)
    }

    /// Creates an idle `25:00` countdown host bound to `session`'s event queue.
    #[must_use]
    pub fn for_session(session: i64) -> Self {
        Self {
            inner: Arc::new(CountdownInner {
                epoch: Instant::now(),
                engine: Mutex::new(CountdownEngine::new()),
                calendar_day_tick_enabled: AtomicBool::new(false),
                day_ticker: Mutex::new(CalendarDayTicker::default()),
                events: acquire_m05_session_queue(session),
                run_wake: Notify::new(),
            }),
            cancel: Arc::new(ActorCancel::new()),
            tick_abort: Mutex::new(None),
        }
    }

    /// Returns the shared session event queue.
    #[must_use]
    pub fn events(&self) -> &Arc<EventQueue<M05Event>> {
        &self.inner.events
    }

    /// Executes one state-machine operation and returns the resulting [`CountdownTickPod`].
    pub fn command(&self, op: u32, param: i64) -> CountdownTickPod {
        let pod = self.inner.command(op, param);
        if matches!(op, COUNTDOWN_OP_START | COUNTDOWN_OP_RESUME) && param <= 0 {
            self.try_schedule_restart();
            self.inner.run_wake.notify_one();
        }
        pod
    }

    /// Enables or disables the 30s calendar day-rollover tick flag.
    pub fn set_day_tick_enabled(&self, enabled: bool) {
        self.inner
            .calendar_day_tick_enabled
            .store(enabled, Ordering::Release);
        if enabled {
            self.inner.tick_local_calendar(true);
            self.try_schedule_restart();
            self.inner.run_wake.notify_one();
        }
    }

    /// Schedules a cancel-safe 100 ms countdown + 30 s calendar day-rollover actor loop.
    pub fn try_schedule_restart(&self) {
        let mut guard = self.tick_abort.lock();
        if guard.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let Ok(rt) = shared_runtime() else {
            return;
        };
        let cancel = Arc::clone(&self.cancel);
        let inner = Arc::clone(&self.inner);
        let handle = rt.spawn(async move {
            run_countdown_actor(inner, cancel).await;
        });
        *guard = Some(handle.abort_handle());
    }
}

async fn run_countdown_actor(inner: Arc<CountdownInner>, cancel: Arc<ActorCancel>) {
    let notifier = cancel.notifier();
    let mut tick_100ms = tokio::time::interval(Duration::from_millis(100));
    let mut cal_30s = tokio::time::interval(Duration::from_secs(30));
    tick_100ms.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    cal_30s.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut running = inner.is_running();
    loop {
        if running {
            if !step_running_countdown(&inner, &notifier, &mut tick_100ms, &mut cal_30s).await {
                break;
            }
            running = inner.is_running();
        } else {
            if !wait_idle_countdown(&inner, &notifier, &mut cal_30s).await {
                break;
            }
            running = inner.is_running();
            if running {
                tick_100ms.reset();
            }
        }
    }
}

async fn step_running_countdown(
    inner: &CountdownInner,
    notifier: &Notify,
    tick_100ms: &mut tokio::time::Interval,
    cal_30s: &mut tokio::time::Interval,
) -> bool {
    tokio::select! {
        () = notifier.notified() => false,
        _ = tick_100ms.tick() => {
            let pod = inner.command(COUNTDOWN_OP_TICK, 0);
            if pod.is_running && !pod.completed_edge {
                let _ = inner.events.push(M05Event::CountdownTick(pod));
            }
            true
        }
        _ = cal_30s.tick() => {
            inner.tick_local_calendar(false);
            true
        }
    }
}

async fn wait_idle_countdown(
    inner: &CountdownInner,
    notifier: &Notify,
    cal_30s: &mut tokio::time::Interval,
) -> bool {
    if inner.calendar_day_tick_enabled.load(Ordering::Acquire) {
        tokio::select! {
            () = notifier.notified() => false,
            () = inner.run_wake.notified() => true,
            _ = cal_30s.tick() => {
                inner.tick_local_calendar(false);
                true
            }
        }
    } else {
        tokio::select! {
            () = notifier.notified() => false,
            () = inner.run_wake.notified() => true,
        }
    }
}
