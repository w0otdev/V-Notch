//! Bounded `crossbeam-channel` event queue with coalesced `PostMessageW` UI wakeups.

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering, fence};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TryRecvError, TrySendError, bounded};
use serde::Serialize;
use vnotch_core::VnCoreError;

use crate::handles::HandleRegistry;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Default custom Win32 wakeup message posted to the WPF message window.
pub const WM_VNOTCH_WAKE: u32 = WM_APP + 0x101;

#[cfg(test)]
type WakeHook = Arc<dyn Fn(isize, u32) -> bool + Send + Sync>;

/// Bounded MPMC event queue that coalesces Win32 wakeups without holding locks across `PostMessageW`.
pub struct EventQueue<E> {
    sender: Sender<E>,
    receiver: Receiver<E>,
    wake_pending: AtomicBool,
    target_hwnd: AtomicIsize,
    wake_msg: u32,
    wake_event: AtomicIsize,
    waiters: AtomicUsize,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
    #[cfg(test)]
    wake_hook: Option<WakeHook>,
}

impl<E> Drop for EventQueue<E> {
    fn drop(&mut self) {
        let handle = self.wake_event.swap(0, Ordering::AcqRel);
        if handle != 0 {
            // SAFETY: `wake_event` was created via `CreateEventW` and is owned exclusively by this `EventQueue`.
            // Signal before closing so any waiter wakes cleanly during teardown.
            unsafe {
                let _ = SetEvent(handle as HANDLE);
                CloseHandle(handle as HANDLE);
            }
        }
    }
}

impl<E> EventQueue<E> {
    /// Creates a bounded event queue with `capacity` slots and optional Win32 `target_hwnd` (`0` = disabled).
    #[must_use]
    pub fn new(capacity: usize, target_hwnd: isize, wake_msg: u32) -> Self {
        let (sender, receiver) = bounded(capacity.max(1));
        Self {
            sender,
            receiver,
            wake_pending: AtomicBool::new(false),
            target_hwnd: AtomicIsize::new(target_hwnd),
            wake_msg,
            wake_event: AtomicIsize::new(0),
            waiters: AtomicUsize::new(0),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            #[cfg(test)]
            wake_hook: None,
        }
    }

    #[cfg(test)]
    #[must_use]
    fn with_wake_hook(capacity: usize, target_hwnd: isize, wake_msg: u32, hook: WakeHook) -> Self {
        let (sender, receiver) = bounded(capacity.max(1));
        Self {
            sender,
            receiver,
            wake_pending: AtomicBool::new(false),
            target_hwnd: AtomicIsize::new(target_hwnd),
            wake_msg,
            wake_event: AtomicIsize::new(0),
            waiters: AtomicUsize::new(0),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            wake_hook: Some(hook),
        }
    }

    /// Updates the target HWND used for coalesced `PostMessageW` notifications (`0` disables wakeup).
    pub fn set_target_hwnd(&self, hwnd: isize) {
        self.target_hwnd.store(hwnd, Ordering::Release);
    }

    /// Returns the currently configured Win32 wakeup target `HWND` (`0` = disabled).
    #[must_use]
    pub fn target_hwnd(&self) -> isize {
        self.target_hwnd.load(Ordering::Acquire)
    }

    /// Pushes an event without blocking and posts a coalesced wakeup if one is not already pending.
    ///
    /// # Errors
    /// Returns `VnCoreError::LimitExceeded` when the bounded queue is full.
    pub fn push(&self, event: E) -> Result<(), VnCoreError> {
        self.try_push(event).map_err(|err| match err {
            TrySendError::Full(_) => VnCoreError::LimitExceeded("event queue full"),
            TrySendError::Disconnected(_) => {
                VnCoreError::Failure("event queue disconnected".to_owned())
            }
        })
    }

    /// Keeps ownership of an undelivered event for callers that can retry asynchronously.
    pub(crate) fn try_push(&self, event: E) -> Result<(), TrySendError<E>> {
        self.sender.try_send(event)?;
        // Order the channel write before the wakeup CAS so a concurrent drain cannot miss it.
        fence(Ordering::SeqCst);
        self.notify_wake();
        Ok(())
    }

    /// Waits asynchronously for capacity so a terminal job event cannot be discarded.
    #[cfg(feature = "ffi-exports")]
    pub(crate) async fn push_when_available(&self, mut event: E) {
        // This queue owns both ends, so the receiver cannot disconnect while `self` is borrowed.
        while let Err(err) = self.sender.try_send(event) {
            event = err.into_inner();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        fence(Ordering::SeqCst);
        self.notify_wake();
    }

    /// Drains up to `max_items` queued events into `out`, returning the count appended.
    pub fn drain_into(&self, out: &mut Vec<E>, max_items: usize) -> usize {
        // Clear `wake_pending` with `SeqCst` before draining so any producer pushing concurrently
        // observes `false -> true` and posts a fresh wakeup rather than stranding work.
        self.wake_pending.swap(false, Ordering::SeqCst);
        let mut count = 0usize;
        while count < max_items {
            match self.receiver.try_recv() {
                Ok(item) => {
                    out.push(item);
                    count += 1;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        // Pair with the `SeqCst` fence in `push()` before re-checking `is_empty()` so neither
        // partial drains (`count == max_items`) nor concurrent StoreLoad windows strand items.
        fence(Ordering::SeqCst);
        if !self.receiver.is_empty() {
            self.notify_wake();
        }
        count
    }

    /// Returns whether a Win32 wakeup notification is currently marked pending.
    #[must_use]
    pub fn is_wake_pending(&self) -> bool {
        self.wake_pending.load(Ordering::Acquire)
    }

    /// Blocks up to `timeout` until at least one event is queued (`true`) or timed out (`false`).
    #[must_use]
    pub fn wait_non_empty(&self, timeout: Duration) -> bool {
        if !self.receiver.is_empty() {
            return true;
        }
        if timeout.is_zero() {
            return false;
        }
        let _waiter = WaiterGuard::enter(&self.waiters);
        let deadline = Instant::now() + timeout;
        let mut guard = self
            .wake_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while self.receiver.is_empty() {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return !self.receiver.is_empty();
            };
            let (next, res) = self
                .wake_cv
                .wait_timeout(guard, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = next;
            if res.timed_out() {
                return !self.receiver.is_empty();
            }
        }
        true
    }

    /// Lazily creates and returns an auto-reset Win32 `HANDLE` signalled on event pushes.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if `CreateEventW` fails.
    pub fn ensure_wake_handle(&self) -> Result<isize, VnCoreError> {
        let existing = self.wake_event.load(Ordering::Acquire);
        if existing != 0 {
            return Ok(existing);
        }
        // SAFETY: Anonymous auto-reset non-signalled Win32 event; owned and closed on `Drop`.
        let created = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) } as isize;
        if created == 0 {
            return Err(VnCoreError::Failure("CreateEventW failed".to_owned()));
        }
        let handle =
            match self
                .wake_event
                .compare_exchange(0, created, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => created,
                Err(winner) => {
                    // SAFETY: Lost CAS race; close our redundant event handle immediately.
                    unsafe {
                        CloseHandle(created as HANDLE);
                    }
                    winner
                }
            };
        if !self.receiver.is_empty() {
            // SAFETY: `handle` is an active Win32 event owned by this `EventQueue`.
            unsafe {
                SetEvent(handle as HANDLE);
            }
        }
        Ok(handle)
    }

    fn notify_wake(&self) {
        if self.waiters.load(Ordering::SeqCst) > 0 {
            let guard = self
                .wake_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.wake_cv.notify_all();
            drop(guard);
        }

        let event_handle = self.wake_event.load(Ordering::Acquire);
        if event_handle != 0 {
            // SAFETY: `event_handle` is a valid Win32 event owned by this queue.
            unsafe {
                SetEvent(event_handle as HANDLE);
            }
        }

        let hwnd = self.target_hwnd.load(Ordering::Acquire);
        if hwnd == 0 {
            return;
        }
        if self
            .wake_pending
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        if self.post_wake_message(hwnd) == 0 {
            self.wake_pending.store(false, Ordering::Release);
        }
    }

    #[cfg(test)]
    fn post_wake_message(&self, hwnd: isize) -> i32 {
        if let Some(hook) = &self.wake_hook {
            i32::from(hook(hwnd, self.wake_msg))
        } else {
            // SAFETY: `PostMessageW` is thread-safe for non-zero Win32 HWNDs; no Rust locks are
            // held across this call, and if the HWND is invalid/closed `PostMessageW` returns 0.
            unsafe {
                PostMessageW(
                    hwnd as HWND,
                    self.wake_msg,
                    WPARAM::default(),
                    LPARAM::default(),
                )
            }
        }
    }

    #[cfg(not(test))]
    fn post_wake_message(&self, hwnd: isize) -> i32 {
        // SAFETY: `PostMessageW` is thread-safe for non-zero Win32 HWNDs; no Rust locks are held
        // across this call, and if the HWND is invalid/closed `PostMessageW` returns 0 cleanly.
        unsafe {
            PostMessageW(
                hwnd as HWND,
                self.wake_msg,
                WPARAM::default(),
                LPARAM::default(),
            )
        }
    }
}

struct WaiterGuard<'a>(&'a AtomicUsize);

impl<'a> WaiterGuard<'a> {
    fn enter(counter: &'a AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for WaiterGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Platform shell event emitted from dedicated Win32 hook/watch threads and coordinator commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ShellEvent {
    /// Spotlight low-level keyboard hook action (`2 = Toggle`, `3 = Escape`).
    SpotlightKeyAction {
        /// `SpotlightKeyboardAction` discriminant.
        action: i32,
    },
    /// Raw mouse left-button down click captured outside the WPF window.
    RawLeftClick {
        /// Screen cursor X coordinate.
        x: i32,
        /// Screen cursor Y coordinate.
        y: i32,
        /// Win32 message timestamp (`GetMessageTime` / tick).
        msg_time: u32,
    },
    /// Foreground window change evaluated against fullscreen policy.
    ForegroundChanged {
        /// Foreground window HWND.
        hwnd: i64,
        /// Classified `FullscreenType` (`0=None, 1=Exclusive, 2=Windowed`).
        fullscreen_type: i32,
        /// Whether notch should auto-hide under the configured flags.
        should_hide: bool,
    },
    /// Registry watch key modification observed.
    RegistryChanged {
        /// Caller-supplied `watch_tag`.
        watch_tag: u64,
    },
    /// Asynchronous settings save requested by `InvisibleMode` toggle.
    InvisibleSaveRequested {
        /// New `InvisibleMode` state to persist.
        invisible_mode: bool,
    },
    /// Audio loopback capture device switched or disconnected.
    AudioLoopbackDeviceChanged {
        /// New active WASAPI device ID (`""` if unknown/unavailable).
        device_id: String,
    },
    /// `CoreAudio` endpoint state or default device changed (`0 = render, 1 = capture, 2 = all`).
    AudioVolumeEndpointsChanged {
        /// Endpoint flow filter (`0 = render`, `1 = capture`, `2 = all`).
        flow: i32,
    },
    /// Procedural white noise playback failed during `waveOutOpen` or streaming.
    AudioNoisePlaybackFailed {
        /// Human-readable `WinMM` failure reason.
        reason: String,
    },
    /// Audio mixer endpoint or session state changed.
    AudioMixerChanged,
    /// Webcam capture produced a new CPU or GPU frame ready for UI acquisition.
    WebcamFrameReady {
        /// Capture generation token (`fade_token`).
        generation: u64,
    },
    /// Webcam capture failed or device disconnected.
    WebcamFailed {
        /// Capture generation token (`fade_token`).
        generation: u64,
        /// Diagnostic error message.
        message: String,
    },
}

static SHELL_SESSIONS: HandleRegistry<EventQueue<ShellEvent>> = HandleRegistry::new();

/// Creates a bounded [`ShellEvent`] queue registered as an opaque session handle.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if handle registry capacity is exhausted.
pub fn create_shell_event_session(target_hwnd: isize) -> Result<i64, VnCoreError> {
    SHELL_SESSIONS.insert(EventQueue::new(256, target_hwnd, WM_VNOTCH_WAKE))
}

/// Resolves a live [`ShellEvent`] queue for `session` (`0` or unknown session allocates a local detached queue).
#[must_use]
pub fn resolve_shell_event_queue(session: i64) -> Arc<EventQueue<ShellEvent>> {
    if session > 0
        && let Some(lease) = SHELL_SESSIONS.acquire(session)
    {
        return lease;
    }
    Arc::new(EventQueue::new(256, 0, WM_VNOTCH_WAKE))
}

/// Acquires an existing [`ShellEvent`] session queue without fallback allocation.
#[must_use]
pub fn acquire_shell_event_session(session: i64) -> Option<Arc<EventQueue<ShellEvent>>> {
    SHELL_SESSIONS.acquire(session)
}

/// Destroys a [`ShellEvent`] session handle.
#[must_use]
pub fn destroy_shell_event_session(session: i64) -> bool {
    SHELL_SESSIONS.remove(session)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[test]
    fn bounded_queue_enforces_capacity_and_drains_fifo() {
        let queue = EventQueue::new(2, 0, WM_VNOTCH_WAKE);
        assert!(queue.push(10).is_ok());
        assert!(queue.push(20).is_ok());
        assert_eq!(
            queue.push(30),
            Err(VnCoreError::LimitExceeded("event queue full"))
        );

        let mut drained = Vec::new();
        assert_eq!(queue.drain_into(&mut drained, 8), 2);
        assert_eq!(drained, vec![10, 20]);
        assert!(!queue.is_wake_pending());
    }

    #[test]
    fn partial_drain_rearms_wake_pending_until_empty() {
        let wake_count = Arc::new(AtomicUsize::new(0));
        let hook_count = Arc::clone(&wake_count);
        let queue = EventQueue::with_wake_hook(
            8,
            1,
            WM_VNOTCH_WAKE,
            Arc::new(move |_, _| {
                hook_count.fetch_add(1, Ordering::SeqCst);
                true
            }),
        );

        for i in 1..=5 {
            assert!(queue.push(i).is_ok());
        }
        assert!(queue.is_wake_pending());
        assert_eq!(wake_count.load(Ordering::SeqCst), 1);

        let mut drained = Vec::new();
        assert_eq!(queue.drain_into(&mut drained, 2), 2);
        assert_eq!(drained, vec![1, 2]);
        assert!(queue.is_wake_pending());
        assert_eq!(wake_count.load(Ordering::SeqCst), 2);

        assert_eq!(queue.drain_into(&mut drained, 3), 3);
        assert_eq!(drained, vec![1, 2, 3, 4, 5]);
        assert!(!queue.is_wake_pending());
        assert_eq!(wake_count.load(Ordering::SeqCst), 2);
    }

    fn push_range_with_retry(queue: &EventQueue<usize>, total_items: usize) {
        for i in 0..total_items {
            loop {
                match queue.push(i) {
                    Ok(()) => break,
                    Err(VnCoreError::LimitExceeded(_)) => std::thread::yield_now(),
                    Err(other) => unreachable!("unexpected push error: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn concurrent_push_and_drain_never_loses_wakeup() {
        let total_items = if cfg!(miri) { 80 } else { 2_000 };
        let wake_count = Arc::new(AtomicUsize::new(0));
        let signalled = Arc::new(AtomicBool::new(false));
        let consumer_thread = std::thread::current();
        let hook_wakes = Arc::clone(&wake_count);
        let hook_signalled = Arc::clone(&signalled);
        let queue = Arc::new(EventQueue::with_wake_hook(
            4,
            1,
            WM_VNOTCH_WAKE,
            Arc::new(move |_, _| {
                hook_wakes.fetch_add(1, Ordering::SeqCst);
                hook_signalled.store(true, Ordering::Release);
                consumer_thread.unpark();
                true
            }),
        ));

        let producer_queue = Arc::clone(&queue);
        let producer =
            std::thread::spawn(move || push_range_with_retry(&producer_queue, total_items));

        let mut drained = Vec::with_capacity(total_items);
        while drained.len() < total_items {
            let count = queue.drain_into(&mut drained, 3);
            if count == 0 && drained.len() < total_items && !signalled.swap(false, Ordering::AcqRel)
            {
                std::thread::park();
            }
        }

        assert!(producer.join().is_ok());
        assert_eq!(queue.drain_into(&mut drained, 3), 0);
        assert_eq!(drained, (0..total_items).collect::<Vec<_>>());
        assert!(!queue.is_wake_pending());
        assert!(wake_count.load(Ordering::SeqCst) > 0);
    }

    #[test]
    fn wait_non_empty_wakes_on_push() {
        let queue = Arc::new(EventQueue::new(4, 0, WM_VNOTCH_WAKE));
        assert!(!queue.wait_non_empty(Duration::ZERO));

        let sender_q = Arc::clone(&queue);
        let thread = std::thread::spawn(move || {
            let _ = sender_q.push(42_u32);
        });
        assert!(queue.wait_non_empty(Duration::from_secs(2)));
        assert!(thread.join().is_ok());
        let mut out = Vec::new();
        assert_eq!(queue.drain_into(&mut out, 4), 1);
        assert_eq!(out, vec![42]);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn wake_handle_signals_on_push() {
        use windows_sys::Win32::System::Threading::WaitForSingleObject;

        let queue = EventQueue::new(4, 0, WM_VNOTCH_WAKE);
        let handle = queue.ensure_wake_handle().unwrap();
        assert_ne!(handle, 0);
        assert!(queue.push(7_u32).is_ok());
        // SAFETY: `handle` is an active Win32 auto-reset event owned by `queue`.
        let wait_rc = unsafe { WaitForSingleObject(handle as HANDLE, 1000) };
        assert_eq!(wait_rc, 0);
    }

    #[test]
    fn push_and_drain_without_waiters_keeps_waiters_zero() {
        let queue = EventQueue::new(4, 0, WM_VNOTCH_WAKE);
        assert_eq!(queue.waiters.load(Ordering::Relaxed), 0);
        assert!(queue.push(11_u32).is_ok());
        assert_eq!(queue.waiters.load(Ordering::Relaxed), 0);
        let mut out = Vec::new();
        assert_eq!(queue.drain_into(&mut out, 4), 1);
        assert_eq!(out, vec![11]);
    }
}
