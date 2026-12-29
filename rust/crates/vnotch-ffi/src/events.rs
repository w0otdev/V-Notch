//! Bounded `crossbeam-channel` event queue with coalesced `PostMessageW` UI wakeups.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering, fence};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{
    Receiver, RecvError, RecvTimeoutError, Sender, TryRecvError, TrySendError, bounded,
};
use serde::Serialize;
use vnotch_core::VnCoreError;

use crate::handles::HandleRegistry;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Zero-copy string payload backed by either a static slice or an owned heap allocation.
pub type SharedText = Cow<'static, str>;

/// Immutable reference-counted UTF-8 string slice shared across worker and UI snapshots.
pub type SharedStr = Arc<str>;

/// Immutable reference-counted contiguous slice shared across worker and UI snapshots.
pub type SharedSlice<T> = Arc<[T]>;

/// Converts an owned `Vec<T>` into an immutable zero-copy [`SharedSlice`].
#[must_use]
pub fn share_slice<T>(items: Vec<T>) -> SharedSlice<T> {
    Arc::from(items)
}

/// Converts a string into an immutable zero-copy [`SharedStr`].
#[must_use]
pub fn share_str(text: impl Into<Arc<str>>) -> SharedStr {
    text.into()
}

/// Wraps a static string literal into a zero-allocation [`SharedText`].
#[must_use]
pub const fn static_text(text: &'static str) -> SharedText {
    Cow::Borrowed(text)
}

/// Non-blockingly drains all queued items from a lock-free `crossbeam_channel::Receiver`
/// and returns the most recently sent item, discarding superseded intermediate values.
#[must_use]
pub fn drain_latest<T>(receiver: &Receiver<T>) -> Option<T> {
    let mut latest = None;
    while let Ok(item) = receiver.try_recv() {
        latest = Some(item);
    }
    latest
}

/// Lock-free single-slot latest-value mailbox backed by `crossbeam_channel::bounded(1)`.
///
/// Publishing never blocks: when the slot already holds an unread value, the stale value
/// is evicted and replaced by the newest value.
#[derive(Debug)]
pub struct LatestSlot<T> {
    sender: Sender<T>,
    receiver: Receiver<T>,
}

impl<T> Default for LatestSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> LatestSlot<T> {
    /// Creates an empty single-slot coalescing mailbox.
    #[must_use]
    pub fn new() -> Self {
        let (sender, receiver) = bounded(1);
        Self { sender, receiver }
    }

    /// Publishes `value` without blocking, evicting any unread stale value currently in the slot.
    pub fn publish(&self, mut value: T) -> bool {
        for _ in 0..8 {
            match self.sender.try_send(value) {
                Ok(()) => return true,
                Err(TrySendError::Full(returned)) => {
                    let _ = self.receiver.try_recv();
                    value = returned;
                }
                Err(TrySendError::Disconnected(_)) => return false,
            }
        }
        let _ = self.receiver.try_recv();
        self.sender.try_send(value).is_ok()
    }

    /// Non-blockingly takes the latest published value if present.
    #[must_use]
    pub fn take(&self) -> Option<T> {
        self.receiver.try_recv().ok()
    }

    /// Blocks until a value is published into the slot.
    ///
    /// # Errors
    /// Returns [`RecvError`] if all senders are disconnected (unreachable while `self` is live).
    pub fn recv(&self) -> Result<T, RecvError> {
        self.receiver.recv()
    }

    /// Blocks up to `timeout` waiting for a value to be published into the slot.
    ///
    /// # Errors
    /// Returns [`RecvTimeoutError::Timeout`] if `timeout` elapses with no published value.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }

    /// Returns whether no unread value is currently buffered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.receiver.is_empty()
    }
}

/// Producer handle for a split lock-free latest-value coalescing channel created by [`latest_channel`].
#[derive(Debug)]
pub struct LatestSender<T> {
    sender: Sender<T>,
    evictor: Receiver<T>,
    closed: Arc<AtomicBool>,
}

impl<T> Clone for LatestSender<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            evictor: self.evictor.clone(),
            closed: Arc::clone(&self.closed),
        }
    }
}

impl<T> LatestSender<T> {
    /// Publishes `value` without blocking, evicting any older unread value in the slot.
    ///
    /// # Errors
    /// Returns `Err(value)` if the paired [`LatestReceiver`] has been dropped.
    pub fn publish(&self, mut value: T) -> Result<(), T> {
        if self.closed.load(Ordering::Acquire) {
            return Err(value);
        }
        for _ in 0..8 {
            match self.sender.try_send(value) {
                Ok(()) => {
                    if self.closed.load(Ordering::Acquire)
                        && let Ok(returned) = self.evictor.try_recv()
                    {
                        return Err(returned);
                    }
                    return Ok(());
                }
                Err(TrySendError::Full(returned)) => {
                    if self.closed.load(Ordering::Acquire) {
                        return Err(returned);
                    }
                    let _ = self.evictor.try_recv();
                    value = returned;
                }
                Err(TrySendError::Disconnected(returned)) => return Err(returned),
            }
        }
        let _ = self.evictor.try_recv();
        match self.sender.try_send(value) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(returned) | TrySendError::Disconnected(returned)) => {
                Err(returned)
            }
        }
    }

    /// Discards any currently buffered unread value without blocking.
    pub fn clear(&self) {
        let _ = self.evictor.try_recv();
    }

    /// Returns `true` if the paired [`LatestReceiver`] has already been dropped.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

/// Consumer handle for a split lock-free latest-value coalescing channel created by [`latest_channel`].
#[derive(Debug)]
pub struct LatestReceiver<T> {
    receiver: Receiver<T>,
    closed: Arc<AtomicBool>,
}

impl<T> Drop for LatestReceiver<T> {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.receiver.try_recv();
    }
}

impl<T> LatestReceiver<T> {
    /// Non-blockingly takes the latest unread value if available.
    ///
    /// # Errors
    /// Returns [`TryRecvError::Empty`] if no value is buffered, or [`TryRecvError::Disconnected`]
    /// if all [`LatestSender`] handles have been dropped and the slot is empty.
    pub fn try_take(&self) -> Result<T, TryRecvError> {
        self.receiver.try_recv()
    }

    /// Blocks until a value arrives or all [`LatestSender`] handles are dropped.
    ///
    /// # Errors
    /// Returns [`RecvError`] when all [`LatestSender`] handles have been dropped.
    pub fn recv(&self) -> Result<T, RecvError> {
        self.receiver.recv()
    }

    /// Blocks up to `timeout` waiting for a value or sender disconnection.
    ///
    /// # Errors
    /// Returns [`RecvTimeoutError::Timeout`] on timeout or [`RecvTimeoutError::Disconnected`]
    /// when all [`LatestSender`] handles have been dropped.
    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }
}

/// Creates a split lock-free single-slot coalescing channel pair backed by `crossbeam_channel::bounded(1)`.
#[must_use]
pub fn latest_channel<T>() -> (LatestSender<T>, LatestReceiver<T>) {
    let (sender, receiver) = bounded(1);
    let closed = Arc::new(AtomicBool::new(false));
    let tx = LatestSender {
        sender,
        evictor: receiver.clone(),
        closed: Arc::clone(&closed),
    };
    let rx = LatestReceiver { receiver, closed };
    (tx, rx)
}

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

    /// Pushes an event without blocking, evicting the oldest queued item if full so the newest
    /// state is always retained, and posts a coalesced wakeup if one is not already pending.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the queue is disconnected or
    /// [`VnCoreError::LimitExceeded`] if concurrent producers fill the queue on every retry.
    pub fn push_latest(&self, mut event: E) -> Result<(), VnCoreError> {
        for _ in 0..8 {
            match self.sender.try_send(event) {
                Ok(()) => {
                    fence(Ordering::SeqCst);
                    self.notify_wake();
                    return Ok(());
                }
                Err(TrySendError::Full(returned)) => {
                    let _ = self.receiver.try_recv();
                    event = returned;
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err(VnCoreError::Failure("event queue disconnected".to_owned()));
                }
            }
        }
        let _ = self.receiver.try_recv();
        self.push(event)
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

    /// Non-blockingly drains all queued events without heap allocation and returns only the newest.
    #[must_use]
    pub fn drain_latest(&self) -> Option<E> {
        self.wake_pending.swap(false, Ordering::SeqCst);
        let latest = drain_latest(&self.receiver);
        fence(Ordering::SeqCst);
        if !self.receiver.is_empty() {
            self.notify_wake();
        }
        latest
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
    /// Another top-level window moved above the topmost notch without changing foreground.
    TopmostObscured {
        /// External top-level window HWND currently above the notch.
        hwnd: i64,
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
    let removed = SHELL_SESSIONS.remove(session);
    #[cfg(feature = "ffi-exports")]
    if removed {
        crate::sys::m05::release_m05_session(session);
    }
    removed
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

    #[test]
    fn latest_slot_coalesces_bursts_without_blocking() {
        let slot = LatestSlot::new();
        assert!(slot.is_empty());
        for value in 0..1_000_u32 {
            assert!(slot.publish(value));
        }
        assert!(!slot.is_empty());
        assert_eq!(slot.take(), Some(999));
        assert!(slot.is_empty());
        assert_eq!(slot.take(), None);
    }

    #[test]
    fn latest_channel_coalesces_full_slot_and_propagates_disconnect() {
        let (tx, rx) = latest_channel::<u32>();
        assert!(!tx.is_closed());
        for value in 1..=64 {
            assert!(tx.publish(value).is_ok());
        }
        assert_eq!(rx.try_take(), Ok(64));
        assert_eq!(rx.try_take(), Err(TryRecvError::Empty));
        assert!(tx.publish(77).is_ok());
        tx.clear();
        assert_eq!(rx.try_take(), Err(TryRecvError::Empty));

        // Dropping consumer makes subsequent publishes fail non-blockingly.
        drop(rx);
        assert!(tx.is_closed());
        assert_eq!(tx.publish(99), Err(99));

        // Dropping producer wakes consumer with Disconnected.
        let (tx2, rx2) = latest_channel::<u32>();
        assert!(tx2.publish(7).is_ok());
        drop(tx2);
        assert_eq!(rx2.try_take(), Ok(7));
        assert_eq!(rx2.try_take(), Err(TryRecvError::Disconnected));
    }

    #[test]
    fn drain_latest_and_push_latest_coalesce_without_blocking() {
        let (tx, rx) = bounded(8);
        for v in 1..=8_u32 {
            assert!(tx.try_send(v).is_ok());
        }
        assert_eq!(drain_latest(&rx), Some(8));
        assert_eq!(drain_latest(&rx), None);

        let queue = EventQueue::new(2, 0, WM_VNOTCH_WAKE);
        for v in 1..=10_u32 {
            assert!(queue.push_latest(v).is_ok());
        }
        assert_eq!(queue.drain_latest(), Some(10));
        assert_eq!(queue.drain_latest(), None);
    }

    #[test]
    fn zero_copy_helpers_preserve_pointer_identity() {
        let slice: SharedSlice<u32> = share_slice(vec![10, 20, 30]);
        let slice_clone = Arc::clone(&slice);
        assert_eq!(slice.as_ptr(), slice_clone.as_ptr());

        let text: SharedStr = share_str("zero-copy-payload");
        let text_clone = Arc::clone(&text);
        assert_eq!(text.as_ptr(), text_clone.as_ptr());

        let borrowed: SharedText = static_text("static-label");
        assert!(matches!(borrowed, Cow::Borrowed(_)));
        assert_eq!(borrowed.as_ptr(), "static-label".as_ptr());
    }
}
