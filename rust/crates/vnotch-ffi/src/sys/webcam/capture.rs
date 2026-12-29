//! WinRT `MediaCapture` + `MediaFrameReader` lifecycle, throttled frame arrival, and UI wakeup.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use vnotch_core::VnCoreError;
use vnotch_core::webcam::{
    CpuPublishRequest, DEFAULT_PREVIEW_MAX_HEIGHT, DEFAULT_PREVIEW_MAX_WIDTH, DEFAULT_TARGET_FPS,
    FrameSlotState, PlaneCopyParams, PlaneDesc, StartOutcome, WebcamFrameKind, WebcamFrameSlot,
    WebcamLifecycleSnapshot, WebcamPixelFormat, compute_preview_dimensions,
};
use windows::Foundation::{IClosable, TypedEventHandler};
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, BitmapSize, SoftwareBitmap,
};
use windows::Media::Capture::Frames::{
    MediaFrameArrivedEventArgs, MediaFrameReader, MediaFrameReaderStartStatus, MediaFrameReference,
    MediaFrameSource, MediaFrameSourceGroup, MediaFrameSourceKind,
};
use windows::Media::Capture::{
    MediaCapture, MediaCaptureFailedEventArgs, MediaCaptureFailedEventHandler,
    MediaCaptureInitializationSettings, MediaCaptureMemoryPreference, StreamingCaptureMode,
};
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;
use windows::core::{IInspectable, Interface};

use crate::events::{EventQueue, ShellEvent, WM_VNOTCH_WAKE};
use crate::handles::ImmortalRegistry;
use crate::simd::webcam::copy_validated_plane_fast;
use crate::sys::webcam::devices::WinRtMtaGuard;
use crate::sys::webcam::gpu::{SurfaceCopy, probe_surface_dimensions};
use crate::sys::webcam::presenter_seam::{WebcamPresenterSeam, resolve_presenter};

static WEBCAM_CAPTURES: ImmortalRegistry<WebcamCaptureEngine> = ImmortalRegistry::new();
static EPOCH: OnceLock<Instant> = OnceLock::new();

fn monotonic_ns() -> u64 {
    let origin = EPOCH.get_or_init(Instant::now);
    u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// Coalesced webcam session event pushed onto an attached [`EventQueue`].
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WebcamSessionEvent {
    /// A new CPU or GPU frame is ready to be acquired on the UI dispatcher.
    FrameReady {
        /// Capture generation token (`fade_token`).
        generation: u64,
    },
    /// Capture device failed or disconnected (`MediaCapture::Failed` or initialization error).
    Failed {
        /// Capture generation token (`fade_token`).
        generation: u64,
        /// Diagnostic error message.
        message: String,
    },
}

/// Configuration for [`WebcamCaptureEngine::start`].
#[derive(Debug, Clone)]
pub struct CaptureStartConfig {
    /// Optional `MediaFrameSourceGroup::Id` (`None` picks the first `Color` camera).
    pub device_id: Option<String>,
    /// Maximum negotiated preview width (`640` default).
    pub max_preview_width: u32,
    /// Maximum negotiated preview height (`480` default).
    pub max_preview_height: u32,
    /// Target frame-rate cap (`30` default; `0` disables throttling).
    pub target_fps: u32,
}

impl Default for CaptureStartConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            max_preview_width: DEFAULT_PREVIEW_MAX_WIDTH,
            max_preview_height: DEFAULT_PREVIEW_MAX_HEIGHT,
            target_fps: DEFAULT_TARGET_FPS,
        }
    }
}

/// Result returned by [`WebcamCaptureEngine::acquire_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcquiredFrame {
    /// Generation token of the acquired frame (or current generation when `None`/`Pending`).
    pub generation: u64,
    /// Borrowed persistent `IDirect3DSurface9*` from `D3D9Presenter`, or `0` if CPU-only.
    pub surface9_ptr: isize,
    /// Frame width in pixels.
    pub width: i32,
    /// Frame height in pixels.
    pub height: i32,
    /// Stride in bytes for CPU path.
    pub stride: i32,
    /// Frame outcome kind.
    pub kind: WebcamFrameKind,
    /// Diagnostic `HRESULT` (`0` on success).
    pub last_hresult: i32,
}

// Permits follow the actual COM resources from open through final Close,
// even if a toggle creates a replacement engine on another thread.
static CAMERA_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
type CameraPermit = tokio::sync::SemaphorePermit<'static>;
const CAMERA_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

fn wait_camera_operation<T>(
    operation: impl std::future::IntoFuture<Output = windows::core::Result<T>>,
    cancel: impl FnOnce(),
    timeout: std::time::Duration,
    stopped: Option<tokio::sync::watch::Receiver<()>>,
) -> windows::core::Result<T> {
    use windows::Win32::Foundation::{E_ABORT, E_FAIL, ERROR_TIMEOUT};
    if tokio::runtime::Handle::try_current().is_ok() {
        cancel();
        return Err(windows::core::Error::new(E_ABORT, "Nested camera wait"));
    }
    let Ok(runtime) = crate::sys::runtime::shared_tokio_runtime() else {
        cancel();
        return Err(windows::core::Error::new(
            E_FAIL,
            "Webcam runtime unavailable",
        ));
    };
    runtime.block_on(async {
        let stop = async move {
            match stopped {
                Some(mut signal) => { let _ = signal.changed().await; }
                None => std::future::pending::<()>().await,
            }
        };
        let error = tokio::select! {
            biased;
            () = stop => windows::core::Error::new(E_ABORT, "Camera stopped"),
            result = tokio::time::timeout(timeout, operation) => match result {
                Ok(value) => return value,
                Err(_) => windows::core::Error::new(
                    windows::core::HRESULT::from_win32(ERROR_TIMEOUT.0), "Webcam operation timed out"
                ),
            },
        };
        cancel();
        Err(error)
    })
}

struct ActiveCaptureHandles {
    capture: MediaCapture,
    reader: MediaFrameReader,
    arrived_token: i64,
    failed_token: i64,
    _permit: CameraPermit,
}

// SAFETY: WinRT agile objects (`MediaCapture`, `MediaFrameReader`) are safely moved between MTA threads.
unsafe impl Send for ActiveCaptureHandles {}

struct TeardownTask {
    generation: u64,
    is_graceful: bool,
    active: Option<ActiveCaptureHandles>,
}

/// Event routing target for [`WebcamCaptureEngine`] session notifications.
#[derive(Clone)]
pub enum WebcamEventSink {
    /// Forwards `WebcamFrameReady` / `WebcamFailed` into an M04 [`ShellEvent`] session queue.
    Shell(Arc<EventQueue<ShellEvent>>),
    /// Records [`WebcamSessionEvent`] items locally for polling via `vn_webcam_capture_poll_events`.
    Local(Arc<EventQueue<WebcamSessionEvent>>),
}

impl WebcamEventSink {
    /// Allocates a detached local event queue for standalone capture sessions (`session == 0`).
    #[must_use]
    pub fn new_local() -> Self {
        Self::Local(Arc::new(EventQueue::new(64, 0, WM_VNOTCH_WAKE)))
    }

    fn push_frame_ready(&self, generation: u64) {
        match self {
            Self::Shell(q) => {
                let _ = q.push(ShellEvent::WebcamFrameReady { generation });
            }
            Self::Local(q) => {
                let _ = q.push(WebcamSessionEvent::FrameReady { generation });
            }
        }
    }

    fn push_failed(&self, generation: u64, message: String) {
        match self {
            Self::Shell(q) => {
                let _ = q.push(ShellEvent::WebcamFailed {
                    generation,
                    message,
                });
            }
            Self::Local(q) => {
                let _ = q.push(WebcamSessionEvent::Failed {
                    generation,
                    message,
                });
            }
        }
    }

    fn drain_local(&self, max_events: usize) -> Vec<WebcamSessionEvent> {
        let mut out = Vec::with_capacity(max_events.min(64));
        if let Self::Local(q) = self {
            let _ = q.drain_into(&mut out, max_events);
        }
        out
    }
}

struct OpenParams<'a> {
    stopped: tokio::sync::watch::Receiver<()>,
    deadline: Instant,
    generation: u64,
    device_id: Option<&'a str>,
    max_w: u32,
    max_h: u32,
}

impl OpenParams<'_> {
    fn wait<T>(
        &self,
        operation: impl std::future::IntoFuture<Output = windows::core::Result<T>>,
        cancel: impl FnOnce(),
    ) -> windows::core::Result<T> {
        wait_camera_operation(
            operation,
            cancel,
            self.deadline.saturating_duration_since(Instant::now()),
            Some(self.stopped.clone()),
        )
    }
}

struct TeardownState {
    enqueued_seq: u64,
    completed_seq: u64,
    queue: VecDeque<(u64, TeardownTask)>,
    worker_running: bool,
}

struct TeardownLane {
    state: Mutex<TeardownState>,
    cv: Condvar,
}

impl TeardownLane {
    fn new() -> Self {
        Self {
            state: Mutex::new(TeardownState {
                enqueued_seq: 0,
                completed_seq: 0,
                queue: VecDeque::new(),
                worker_running: false,
            }),
            cv: Condvar::new(),
        }
    }

    fn current_seq(&self) -> u64 {
        self.state.lock().enqueued_seq
    }

    fn wait_until(&self, target_seq: u64) -> bool {
        let mut guard = self.state.lock();
        self.cv.wait_while_for(
            &mut guard,
            |state| state.completed_seq < target_seq,
            CAMERA_TIMEOUT,
        );
        guard.completed_seq >= target_seq
    }

    fn complete_seq(&self, seq: u64) {
        let mut guard = self.state.lock();
        guard.completed_seq = guard.completed_seq.max(seq);
        self.cv.notify_all();
    }
}

/// Thread-safe webcam capture engine managing WinRT capture, GPU `SurfaceCopy`, and CPU ping-pong.
pub struct WebcamCaptureEngine {
    slot: Mutex<WebcamFrameSlot>,
    cpu_upload_scratch: Mutex<Vec<u8>>,
    stop_cv: Condvar,
    stop_signal: tokio::sync::watch::Sender<()>,
    gpu_device9_ptr: AtomicIsize,
    surface_copy: Mutex<Option<(isize, i32, i32, SurfaceCopy)>>,
    active: Mutex<Option<ActiveCaptureHandles>>,
    teardown: TeardownLane,
    surface_busy: AtomicBool,
    events: WebcamEventSink,
}

impl WebcamCaptureEngine {
    /// Creates a new webcam capture engine wired to `events`.
    #[must_use]
    pub fn new(events: WebcamEventSink) -> Self {
        Self {
            slot: Mutex::new(WebcamFrameSlot::default()),
            cpu_upload_scratch: Mutex::new(Vec::new()),
            stop_cv: Condvar::new(),
            stop_signal: tokio::sync::watch::Sender::new(()),
            gpu_device9_ptr: AtomicIsize::new(0),
            surface_copy: Mutex::new(None),
            active: Mutex::new(None),
            teardown: TeardownLane::new(),
            surface_busy: AtomicBool::new(false),
            events,
        }
    }

    /// Returns the current lifecycle state snapshot.
    #[must_use]
    pub fn state_snapshot(&self) -> WebcamLifecycleSnapshot {
        self.slot.lock().snapshot()
    }

    /// Advances and returns the monotonic fade/generation token.
    pub fn next_generation(&self) -> u64 {
        self.slot.lock().next_generation()
    }

    /// Starts asynchronous WinRT webcam capture, waiting for any active graceful stop first.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if the background capture initialization thread cannot spawn.
    #[expect(
        clippy::too_many_lines,
        reason = "Pair generation setup with startup failure handling"
    )]
    pub fn start(self: &Arc<Self>, cfg: CaptureStartConfig) -> Result<u64, VnCoreError> {
        let max_w = if cfg.max_preview_width == 0 {
            DEFAULT_PREVIEW_MAX_WIDTH
        } else {
            cfg.max_preview_width
        };
        let max_h = if cfg.max_preview_height == 0 {
            DEFAULT_PREVIEW_MAX_HEIGHT
        } else {
            cfg.max_preview_height
        };
        let Some(generation) = self.enter_start_state(cfg.target_fps) else {
            let current = self.slot.lock().snapshot();
            if current.is_stopping() {
                return Err(VnCoreError::Failure("Webcam stop timed out".into()));
            }
            return Ok(current.generation);
        };
        let Ok(permit) = CAMERA_SLOTS.try_acquire() else {
            self.finish_attempt(generation, StartOutcome::FailedInactive);
            return Err(VnCoreError::Failure("Webcam is still closing".into()));
        };
        let stopped = self.stop_signal.subscribe();
        let wait_for_seq = self.teardown.current_seq();
        let engine = Arc::clone(self);
        let device_id = cfg.device_id;
        std::thread::Builder::new()
            .name("vnotch-webcam-open".to_owned())
            .spawn(move || {
                if !engine.teardown.wait_until(wait_for_seq) {
                    engine.finish_open_error(generation, "Webcam teardown timed out".into());
                    return;
                }
                engine.open_capture_worker(
                    &OpenParams {
                        stopped,
                        deadline: Instant::now() + CAMERA_TIMEOUT,
                        generation,
                        device_id: device_id.as_deref(),
                        max_w,
                        max_h,
                    },
                    permit,
                );
            })
            .map_err(|err| {
                self.slot
                    .lock()
                    .finish_start_attempt(generation, StartOutcome::FailedInactive);
                VnCoreError::Failure(format!("spawn webcam open thread failed: {err}"))
            })?;
        Ok(generation)
    }

    /// Drains up to `max_events` queued [`WebcamSessionEvent`] items for local (`session == 0`) engines.
    #[must_use]
    pub fn drain_local_events(&self, max_events: usize) -> Vec<WebcamSessionEvent> {
        self.events.drain_local(max_events)
    }

    fn enter_start_state(&self, target_fps: u32) -> Option<u64> {
        let mut slot = self.slot.lock();
        self.stop_cv
            .wait_while_for(&mut slot, |s| s.snapshot().is_stopping(), CAMERA_TIMEOUT);
        slot.set_target_fps(target_fps);
        slot.try_begin_start()
    }

    /// Stops capture either immediately (`stop_mode == 0`) or gracefully (`stop_mode == 1`).
    pub fn stop(self: &Arc<Self>, stop_mode: u32) -> u64 {
        let mut attached = self.active.lock();
        let (generation, is_graceful) = self.begin_stop_state(stop_mode);
        if is_graceful && generation == 0 {
            return self.slot.lock().snapshot().generation;
        }
        self.stop_signal.send_replace(());
        let active = attached.take();
        drop(attached);
        {
            let mut copy_guard = self.surface_copy.lock();
            self.gpu_device9_ptr.store(0, Ordering::Release);
            *copy_guard = None;
        }
        *self.cpu_upload_scratch.lock() = Vec::new();
        if active.is_none() {
            if is_graceful {
                let mut slot = self.slot.lock();
                let _ = slot.end_graceful_stop(generation);
                slot.discard_stopped_buffers();
                self.stop_cv.notify_all();
            }
            crate::sys::memory::trim_working_set_debounced();
            return generation;
        }
        self.enqueue_teardown_task(TeardownTask {
            generation,
            is_graceful,
            active,
        });
        generation
    }

    fn begin_stop_state(&self, stop_mode: u32) -> (u64, bool) {
        let mut slot = self.slot.lock();
        if stop_mode == 1 {
            let (started, gen_tok) = slot.try_begin_graceful_stop();
            if started { (gen_tok, true) } else { (0, true) }
        } else {
            let gen_tok = slot.detach_for_stop();
            self.stop_cv.notify_all();
            (gen_tok, false)
        }
    }

    fn enqueue_teardown_task(self: &Arc<Self>, task: TeardownTask) {
        let should_spawn = {
            let mut state = self.teardown.state.lock();
            state.enqueued_seq += 1;
            let seq = state.enqueued_seq;
            state.queue.push_back((seq, task));
            if state.worker_running {
                false
            } else {
                state.worker_running = true;
                true
            }
        };
        if !should_spawn {
            return;
        }
        let engine = Arc::clone(self);
        if std::thread::Builder::new()
            .name("vnotch-webcam-teardown".to_owned())
            .spawn(move || engine.run_teardown_loop())
            .is_err()
        {
            self.run_teardown_loop();
        }
    }

    fn run_teardown_loop(&self) {
        let _mta = WinRtMtaGuard::enter();
        loop {
            let next = {
                let mut state = self.teardown.state.lock();
                if let Some(item) = state.queue.pop_front() {
                    item
                } else {
                    state.worker_running = false;
                    return;
                }
            };
            self.execute_teardown_task(next.0, next.1);
        }
    }

    fn execute_teardown_task(&self, seq: u64, task: TeardownTask) {
        if let Some(handles) = task.active {
            let _ = handles.reader.RemoveFrameArrived(handles.arrived_token);
            let _ = handles.capture.RemoveFailed(handles.failed_token);
            if let Ok(op) = handles.reader.StopAsync() {
                let _ = wait_camera_operation(
                    op.clone(),
                    || {
                        let _ = op.Cancel();
                    },
                    CAMERA_TIMEOUT,
                    None,
                );
            }
            let _ = handles.reader.Close();
            let _ = handles.capture.Close();
        }
        if task.is_graceful {
            let mut slot = self.slot.lock();
            let _ = slot.end_graceful_stop(task.generation);
            slot.discard_stopped_buffers();
            self.stop_cv.notify_all();
        }
        *self.cpu_upload_scratch.lock() = Vec::new();
        self.teardown.complete_seq(seq);
        crate::sys::memory::trim_working_set_debounced();
    }

    /// Polls GPU readiness or acquires the front CPU frame into `presenter_handle` or `cpu_dst`.
    ///
    /// # Errors
    /// Returns `VnCoreError::BufferTooSmall { required }` when `presenter_handle == 0` and
    /// `cpu_dst` is smaller than the frame's `BGRA8` byte size.
    pub fn acquire_frame(
        &self,
        presenter_handle: i64,
        cpu_dst: Option<&mut [u8]>,
    ) -> Result<AcquiredFrame, VnCoreError> {
        let presenter = resolve_presenter(presenter_handle);
        if let Some(p) = presenter.as_deref() {
            self.bind_presenter_device9(p);
        }
        let (state, snapshot) = {
            let slot = self.slot.lock();
            (slot.slot_state(), slot.snapshot())
        };
        match state {
            FrameSlotState::Idle => Ok(idle_frame(snapshot.generation)),
            FrameSlotState::GpuPending => {
                Ok(self.acquire_gpu_frame(snapshot.generation, presenter.as_deref()))
            }
            FrameSlotState::CpuReady => self.acquire_cpu_frame(presenter.as_deref(), cpu_dst),
        }
    }

    fn bind_presenter_device9(&self, presenter: &dyn WebcamPresenterSeam) {
        let mut should_clear_slot = false;
        presenter.with_locked_device9(&mut |dev9, dims| {
            should_clear_slot = self.bind_copy_locked(dev9, dims);
        });
        if should_clear_slot {
            self.slot.lock().clear_gpu_pending(false);
        }
    }

    fn bind_copy_locked(&self, dev9: isize, (max_w, max_h): (i32, i32)) -> bool {
        let mut copy_guard = self.surface_copy.lock();
        let stale = dev9 == 0
            || self.gpu_device9_ptr.load(Ordering::Acquire) != dev9
            || copy_guard
                .as_ref()
                .is_some_and(|(cached_dev, _, _, _)| *cached_dev != dev9);
        if stale {
            self.gpu_device9_ptr.store(0, Ordering::Release);
            *copy_guard = None;
        }
        if dev9 != 0 && copy_guard.is_none() {
            let bound = (max_w > 0 && max_h > 0)
                // SAFETY: `dev9` is borrowed while `Mutex<D3D9Presenter>` is locked by caller.
                .then(|| unsafe { SurfaceCopy::from_raw_device9(dev9, max_w, max_h) }.ok())
                .flatten();
            if let Some(copy) = bound {
                *copy_guard = Some((dev9, max_w, max_h, copy));
                self.gpu_device9_ptr.store(dev9, Ordering::Release);
            } else {
                self.gpu_device9_ptr.store(0, Ordering::Release);
            }
        }
        stale
    }

    fn acquire_gpu_frame(
        &self,
        generation: u64,
        presenter: Option<&dyn WebcamPresenterSeam>,
    ) -> AcquiredFrame {
        let Some(p) = presenter else {
            return self.gpu_fallback(generation, (0, 0), E_INVALIDARG.0);
        };
        let (hr, w, h, surface9_ptr) =
            p.present_gpu_upload(&mut |upload_ptr| self.poll_surface_copy(upload_ptr));
        if hr == 1 {
            return frame_status(generation, (w, h), WebcamFrameKind::Pending, hr);
        }
        if hr < 0 {
            return self.gpu_fallback(generation, (w, h), hr);
        }
        self.slot.lock().clear_gpu_pending(false);
        AcquiredFrame {
            generation,
            surface9_ptr,
            width: w,
            height: h,
            stride: w * 4,
            kind: WebcamFrameKind::GpuReady,
            last_hresult: 0,
        }
    }

    fn poll_surface_copy(&self, upload_ptr: isize) -> (i32, i32, i32) {
        let copy_guard = self.surface_copy.lock();
        let Some((_, w, h, ref copy)) = *copy_guard else {
            return (E_INVALIDARG.0, 0, 0);
        };
        // SAFETY: `upload_ptr` is borrowed under `Mutex<D3D9Presenter>` lock from `present_gpu_upload`.
        let hr = unsafe { copy.present(upload_ptr) };
        (hr, w, h)
    }

    fn gpu_fallback(&self, generation: u64, dims: (i32, i32), hr: i32) -> AcquiredFrame {
        self.slot.lock().clear_gpu_pending(true);
        frame_status(generation, dims, WebcamFrameKind::Fallback, hr)
    }

    fn acquire_cpu_frame(
        &self,
        presenter: Option<&dyn WebcamPresenterSeam>,
        cpu_dst: Option<&mut [u8]>,
    ) -> Result<AcquiredFrame, VnCoreError> {
        if let Some(p) = presenter {
            return Ok(self.acquire_cpu_to_presenter(p));
        }
        let mut slot = self.slot.lock();
        let Some((meta, pixels)) = slot.peek_cpu_front() else {
            return Ok(idle_frame(slot.snapshot().generation));
        };
        validate_cpu_dst(meta.byte_len, cpu_dst.as_deref())?;
        if let Some(dst) = cpu_dst {
            dst[..meta.byte_len].copy_from_slice(pixels);
        }
        let _ = slot.take_cpu_front();
        slot.release_cpu_lease();
        Ok(AcquiredFrame {
            generation: meta.generation,
            surface9_ptr: 0,
            width: meta.width,
            height: meta.height,
            stride: meta.width * 4,
            kind: WebcamFrameKind::CpuReady,
            last_hresult: 0,
        })
    }

    fn acquire_cpu_to_presenter(&self, p: &dyn WebcamPresenterSeam) -> AcquiredFrame {
        let mut scratch = self.cpu_upload_scratch.lock();
        let meta = {
            let mut slot = self.slot.lock();
            let Some((meta, pixels)) = slot.take_cpu_front() else {
                return idle_frame(slot.snapshot().generation);
            };
            scratch.clear();
            scratch.extend_from_slice(pixels);
            slot.release_cpu_lease();
            meta
        };
        let res = p.upload_cpu_bgra8(meta.width, meta.height, &scratch);
        drop(scratch);
        cpu_presenter_result(p, meta, res)
    }

    fn is_current(&self, generation: u64) -> bool {
        let snap = self.slot.lock().snapshot();
        snap.is_active() && snap.generation == generation
    }

    fn push_frame_ready(&self, generation: u64) {
        self.events.push_frame_ready(generation);
    }

    fn push_failed(&self, generation: u64, message: String) {
        self.events.push_failed(generation, message);
    }

    fn open_capture_worker(self: &Arc<Self>, params: &OpenParams<'_>, permit: CameraPermit) {
        if !self.is_current(params.generation) {
            self.slot
                .lock()
                .finish_start_attempt(params.generation, StartOutcome::AbortedKeepActive);
            return;
        }
        let Ok(_mta) = WinRtMtaGuard::enter() else {
            self.finish_open_error(params.generation, "WinRT MTA init failed".to_owned());
            return;
        };
        match self.open_winrt_capture(params) {
            Ok(Some((capture, reader))) => self.attach_reader(params, &capture, &reader, permit),
            Ok(None) => self.finish_attempt(params.generation, StartOutcome::AbortedKeepActive),
            Err(msg) => self.finish_open_error(params.generation, msg),
        }
    }

    fn finish_open_error(&self, generation: u64, message: String) {
        let was_current = {
            let mut slot = self.slot.lock();
            let snap = slot.snapshot();
            let active = snap.is_active() && snap.generation == generation;
            let outcome = if active {
                StartOutcome::FailedInactive
            } else {
                StartOutcome::AbortedKeepActive
            };
            slot.finish_start_attempt(generation, outcome);
            active
        };
        if was_current {
            self.push_failed(generation, message);
        }
    }

    fn open_winrt_capture(
        &self,
        params: &OpenParams<'_>,
    ) -> Result<Option<(MediaCapture, MediaFrameReader)>, String> {
        let groups: Vec<MediaFrameSourceGroup> = MediaFrameSourceGroup::FindAllAsync()
            .and_then(|op| {
                params.wait(op.clone(), || {
                    let _ = op.Cancel();
                })
            })
            .map_err(|e| e.message())?
            .into_iter()
            .collect();
        let selected = pick_color_group(&groups, params.device_id)
            .ok_or_else(|| "Cannot detect camera device".to_owned())?;
        let capture = MediaCapture::new().map_err(|e| e.message())?;
        if !self.is_current(params.generation) {
            let _ = capture.Close();
            return Ok(None);
        }
        let res = self.init_and_create_reader(&capture, &selected, params);
        match res {
            Ok(Some(reader)) => Ok(Some((capture, reader))),
            Ok(None) => {
                let _ = capture.Close();
                Ok(None)
            }
            Err(msg) => {
                let _ = capture.Close();
                Err(msg)
            }
        }
    }

    fn init_and_create_reader(
        &self,
        capture: &MediaCapture,
        selected: &MediaFrameSourceGroup,
        params: &OpenParams<'_>,
    ) -> Result<Option<MediaFrameReader>, String> {
        let settings = MediaCaptureInitializationSettings::new().map_err(|e| e.message())?;
        let _ = settings.SetSourceGroup(selected);
        let _ = settings.SetMemoryPreference(MediaCaptureMemoryPreference::Auto);
        let _ = settings.SetStreamingCaptureMode(StreamingCaptureMode::Video);
        capture
            .InitializeWithSettingsAsync(&settings)
            .and_then(|op| {
                params.wait(op.clone(), || {
                    let _ = op.Cancel();
                })
            })
            .map_err(|e| e.message())?;
        if !self.is_current(params.generation) {
            return Ok(None);
        }
        let color_source =
            find_color_source(capture).ok_or_else(|| "Cannot detect color source".to_owned())?;
        let reader = create_preview_reader(capture, &color_source, params)?;
        Ok(Some(reader))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Transfer the permit alongside borrowed capture resources"
    )]
    fn attach_reader(
        self: &Arc<Self>,
        params: &OpenParams<'_>,
        capture: &MediaCapture,
        reader: &MediaFrameReader,
        permit: CameraPermit,
    ) {
        let generation = params.generation;
        let Some((arrived_token, failed_token)) =
            self.subscribe_reader_events(generation, capture, reader)
        else {
            cleanup_capture_pair(capture, reader, 0, 0);
            self.finish_open_error(
                generation,
                "Failed to subscribe to camera events".to_owned(),
            );
            return;
        };
        if !self.is_current(generation) {
            cleanup_capture_pair(capture, reader, arrived_token, failed_token);
            self.finish_attempt(generation, StartOutcome::AbortedKeepActive);
            return;
        }
        if let Err(msg) = start_reader_blocking(reader, params) {
            cleanup_capture_pair(capture, reader, arrived_token, failed_token);
            self.finish_open_error(generation, msg);
            return;
        }
        // Serialize the final generation check and publication with stop's take.
        let mut attached = self.active.lock();
        if !self.is_current(generation) {
            drop(attached);
            cleanup_capture_pair(capture, reader, arrived_token, failed_token);
            return;
        }
        *attached = Some(ActiveCaptureHandles {
            capture: capture.clone(),
            reader: reader.clone(),
            arrived_token,
            failed_token,
            _permit: permit,
        });
        self.finish_attempt(generation, StartOutcome::AttachedReader);
    }

    fn finish_attempt(&self, generation: u64, outcome: StartOutcome) {
        self.slot.lock().finish_start_attempt(generation, outcome);
    }

    fn subscribe_reader_events(
        self: &Arc<Self>,
        generation: u64,
        capture: &MediaCapture,
        reader: &MediaFrameReader,
    ) -> Option<(i64, i64)> {
        let engine_for_frame = Arc::downgrade(self);
        let frame_handler = TypedEventHandler::new(
            move |sender: windows::core::Ref<'_, MediaFrameReader>,
                  _args: windows::core::Ref<'_, MediaFrameArrivedEventArgs>| {
                if let (Some(eng), Ok(rdr)) = (engine_for_frame.upgrade(), sender.ok()) {
                    eng.on_frame_arrived(rdr, generation);
                }
                Ok(())
            },
        );
        let arrived_token = reader.FrameArrived(&frame_handler).ok()?;
        let engine_for_fail = Arc::downgrade(self);
        let fail_handler = MediaCaptureFailedEventHandler::new(
            move |_sender: windows::core::Ref<'_, MediaCapture>,
                  args: windows::core::Ref<'_, MediaCaptureFailedEventArgs>| {
                if let Some(eng) = engine_for_fail.upgrade() {
                    let msg = args.ok().ok().and_then(|a| a.Message().ok()).map_or_else(
                        || "Camera capture failed".to_owned(),
                        |s| s.to_string_lossy(),
                    );
                    eng.push_failed(generation, msg);
                }
                Ok(())
            },
        );
        let failed_token = capture.Failed(&fail_handler).unwrap_or(0);
        Some((arrived_token, failed_token))
    }

    fn on_frame_arrived(&self, sender: &MediaFrameReader, generation: u64) {
        let now_ns = monotonic_ns();
        if !self.slot.lock().can_accept_frame(generation, now_ns) {
            return;
        }
        if self.surface_busy.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Ok(frame) = sender.TryAcquireLatestFrame() {
            self.process_acquired_frame(&frame, generation, now_ns);
        }
        self.surface_busy.store(false, Ordering::Release);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Keep GPU and CPU fallback under one frame lifetime"
    )]
    fn process_acquired_frame(&self, frame: &MediaFrameReference, generation: u64, now_ns: u64) {
        static COPY_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        let Ok(video) = frame.VideoMediaFrame() else {
            return;
        };
        if let Ok(bitmap) = video.SoftwareBitmap() {
            if self.publish_software_bitmap(&bitmap, generation, now_ns) {
                self.push_frame_ready(generation);
            }
            let _ = bitmap.Close();
            return;
        }
        let Ok(surface) = video.Direct3DSurface() else {
            return;
        };
        if self.slot.lock().snapshot().gpu_enabled {
            match self.try_submit_gpu_frame(&surface, frame, (generation, now_ns)) {
                GpuSubmitOutcome::Submitted => {
                    self.push_frame_ready(generation);
                    return;
                }
                GpuSubmitOutcome::BusyDrop => return,
                GpuSubmitOutcome::FallbackCpu => {}
            }
        }
        let Ok(_copy) = COPY_SLOTS.try_acquire() else {
            return;
        };
        let stopped = self.stop_signal.subscribe();
        if self.is_current(generation)
            && let Ok(op) = SoftwareBitmap::CreateCopyFromSurfaceAsync(&surface)
            && let Ok(fallback) = wait_camera_operation(
                op.clone(),
                || {
                    let _ = op.Cancel();
                },
                std::time::Duration::from_millis(250),
                Some(stopped),
            )
        {
            if self.publish_software_bitmap(&fallback, generation, now_ns) {
                self.push_frame_ready(generation);
            }
            let _ = fallback.Close();
        }
    }

    fn try_submit_gpu_frame(
        &self,
        surface: &IDirect3DSurface,
        frame: &MediaFrameReference,
        stamp: (u64, u64),
    ) -> GpuSubmitOutcome {
        let expected_dev9 = self.gpu_device9_ptr.load(Ordering::Acquire);
        if expected_dev9 == 0 {
            return GpuSubmitOutcome::FallbackCpu;
        }
        let surface_ptr = surface.as_raw() as isize;
        let Ok(owner) = frame.cast::<IClosable>() else {
            return GpuSubmitOutcome::FallbackCpu;
        };
        let owner_ptr = owner.as_raw() as isize;
        // SAFETY: `surface_ptr` is a valid borrowed WinRT `IDirect3DSurface`.
        let Some((frame_w, frame_h)) = (unsafe { probe_surface_dimensions(surface_ptr) }) else {
            return GpuSubmitOutcome::FallbackCpu;
        };
        self.submit_locked_gpu_frame(expected_dev9, stamp, |copy_guard, dev9| {
            submit_with_bound_copy(
                copy_guard,
                dev9,
                (frame_w, frame_h),
                (surface_ptr, owner_ptr),
            )
        })
    }

    fn submit_locked_gpu_frame<F>(
        &self,
        expected_dev9: isize,
        stamp: (u64, u64),
        submit_op: F,
    ) -> GpuSubmitOutcome
    where
        F: FnOnce(&mut Option<(isize, i32, i32, SurfaceCopy)>, isize) -> Option<i32>,
    {
        let (generation, now_ns) = stamp;
        let mut copy_guard = self.surface_copy.lock();
        let dev9 = self.gpu_device9_ptr.load(Ordering::Acquire);
        if dev9 == 0 || dev9 != expected_dev9 {
            return GpuSubmitOutcome::FallbackCpu;
        }
        if !self.slot.lock().can_accept_frame(generation, now_ns) {
            return GpuSubmitOutcome::BusyDrop;
        }
        let Some(hr) = submit_op(&mut copy_guard, dev9) else {
            return GpuSubmitOutcome::FallbackCpu;
        };
        match classify_gpu_submit_hr(hr) {
            GpuSubmitOutcome::Submitted => {
                if self.slot.lock().mark_gpu_pending(generation, now_ns) {
                    GpuSubmitOutcome::Submitted
                } else {
                    GpuSubmitOutcome::BusyDrop
                }
            }
            GpuSubmitOutcome::BusyDrop => GpuSubmitOutcome::BusyDrop,
            GpuSubmitOutcome::FallbackCpu => {
                if hr < 0 {
                    self.slot.lock().clear_gpu_pending(true);
                }
                GpuSubmitOutcome::FallbackCpu
            }
        }
    }

    fn publish_software_bitmap(
        &self,
        bitmap: &SoftwareBitmap,
        generation: u64,
        now_ns: u64,
    ) -> bool {
        let (Ok(width), Ok(height), Ok(raw_fmt)) = (
            bitmap.PixelWidth(),
            bitmap.PixelHeight(),
            bitmap.BitmapPixelFormat(),
        ) else {
            return false;
        };
        let req = CpuPublishRequest {
            generation,
            width,
            height,
            now_ns,
        };
        if self.lock_and_publish_bitmap(bitmap, req) {
            return true;
        }
        let Some(conv) = normalize_bitmap_for_slot(bitmap, raw_fmt) else {
            return false;
        };
        let published = self.lock_and_publish_bitmap(&conv, req);
        let _ = conv.Close();
        published
    }

    fn lock_and_publish_bitmap(&self, bitmap: &SoftwareBitmap, req: CpuPublishRequest) -> bool {
        let Some((core_fmt, alpha)) = read_bitmap_format_and_alpha(bitmap) else {
            return false;
        };
        let Ok(locked) = bitmap.LockBuffer(BitmapBufferAccessMode::Read) else {
            return false;
        };
        let (Ok(plane), Ok(reference)) = (locked.GetPlaneDescription(0), locked.CreateReference())
        else {
            return false;
        };
        let Ok(access) = reference.cast::<IMemoryBufferByteAccess>() else {
            return false;
        };
        let mut ptr: *mut u8 = core::ptr::null_mut();
        let mut cap: u32 = 0;
        // SAFETY: `access` is a valid `IMemoryBufferByteAccess` locking `reference`.
        if unsafe { access.GetBuffer(&raw mut ptr, &raw mut cap) }.is_err() || ptr.is_null() {
            return false;
        }
        // SAFETY: `ptr` points to `cap` readable bytes pinned by `reference`.
        let src = unsafe { core::slice::from_raw_parts(ptr, cap as usize) };
        let params = PlaneCopyParams {
            desc: PlaneDesc {
                width: req.width,
                height: req.height,
                start_index: plane.StartIndex,
                stride: plane.Stride,
                buffer_capacity: cap,
            },
            format: core_fmt,
            alpha_mode: alpha,
            dst_pitch: req.width * 4,
        };
        self.slot
            .lock()
            .publish_cpu_frame(req, |dst| copy_validated_plane_fast(src, &params, dst))
            .unwrap_or(false)
    }
}

fn read_bitmap_format_and_alpha(bitmap: &SoftwareBitmap) -> Option<(WebcamPixelFormat, i32)> {
    let fmt = bitmap.BitmapPixelFormat().ok()?;
    let core_fmt = match fmt {
        BitmapPixelFormat::Bgra8 => WebcamPixelFormat::Bgra8,
        BitmapPixelFormat::Rgba8 => WebcamPixelFormat::Rgba8,
        BitmapPixelFormat::Gray8 => WebcamPixelFormat::Gray8,
        BitmapPixelFormat::Nv12 => WebcamPixelFormat::Nv12,
        BitmapPixelFormat::Yuy2 => WebcamPixelFormat::Yuy2,
        _ => return None,
    };
    let alpha = bitmap.BitmapAlphaMode().map_or(0, |a| a.0);
    Some((core_fmt, alpha))
}

fn idle_frame(generation: u64) -> AcquiredFrame {
    frame_status(generation, (0, 0), WebcamFrameKind::None, 0)
}

const fn frame_status(
    generation: u64,
    dims: (i32, i32),
    kind: WebcamFrameKind,
    last_hresult: i32,
) -> AcquiredFrame {
    AcquiredFrame {
        generation,
        surface9_ptr: 0,
        width: dims.0,
        height: dims.1,
        stride: 0,
        kind,
        last_hresult,
    }
}

fn cpu_presenter_result(
    presenter: &dyn WebcamPresenterSeam,
    meta: vnotch_core::webcam::CpuFrameMeta,
    upload_res: Result<(), i32>,
) -> AcquiredFrame {
    match upload_res {
        Ok(()) => AcquiredFrame {
            generation: meta.generation,
            surface9_ptr: presenter.surface9_ptr(),
            width: meta.width,
            height: meta.height,
            stride: meta.width * 4,
            kind: WebcamFrameKind::CpuReady,
            last_hresult: 0,
        },
        Err(hr) => AcquiredFrame {
            generation: meta.generation,
            surface9_ptr: 0,
            width: meta.width,
            height: meta.height,
            stride: meta.width * 4,
            kind: WebcamFrameKind::Fallback,
            last_hresult: hr,
        },
    }
}

fn validate_cpu_dst(byte_len: usize, cpu_dst: Option<&[u8]>) -> Result<(), VnCoreError> {
    let Some(dst) = cpu_dst else {
        return Err(VnCoreError::InvalidArg(
            "cpu_dst required when presenter_handle is 0",
        ));
    };
    if dst.len() < byte_len {
        let required = u32::try_from(byte_len).unwrap_or(u32::MAX);
        return Err(VnCoreError::BufferTooSmall { required });
    }
    Ok(())
}

fn normalize_bitmap_for_slot(
    bitmap: &SoftwareBitmap,
    raw_fmt: BitmapPixelFormat,
) -> Option<SoftwareBitmap> {
    if raw_fmt == BitmapPixelFormat::Bgra8
        || raw_fmt == BitmapPixelFormat::Rgba8
        || raw_fmt == BitmapPixelFormat::Gray8
    {
        return None;
    }
    SoftwareBitmap::ConvertWithAlpha(
        bitmap,
        BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Premultiplied,
    )
    .ok()
}

fn submit_with_bound_copy(
    copy_guard: &mut Option<(isize, i32, i32, SurfaceCopy)>,
    dev9: isize,
    dims: (i32, i32),
    ptrs: (isize, isize),
) -> Option<i32> {
    let (frame_w, frame_h) = dims;
    let (surface_ptr, owner_ptr) = ptrs;
    let (cached_dev, cw, ch, ref existing_copy) = *copy_guard.as_ref()?;
    if cached_dev != dev9 {
        return None;
    }
    if (cw, ch) != (frame_w, frame_h) {
        let rebound = existing_copy.clone_for_dimensions(frame_w, frame_h).ok()?;
        *copy_guard = Some((dev9, frame_w, frame_h, rebound));
    }
    let (_, _, _, ref copy) = *copy_guard.as_ref()?;
    // SAFETY: `surface_ptr` and `owner_ptr` are valid live WinRT interfaces borrowed for this call.
    Some(unsafe { copy.submit(surface_ptr, owner_ptr) })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GpuSubmitOutcome {
    Submitted,
    BusyDrop,
    FallbackCpu,
}

const fn classify_gpu_submit_hr(hr: i32) -> GpuSubmitOutcome {
    if hr == 0 {
        GpuSubmitOutcome::Submitted
    } else if hr == 1 {
        GpuSubmitOutcome::BusyDrop
    } else {
        GpuSubmitOutcome::FallbackCpu
    }
}

fn start_reader_blocking(reader: &MediaFrameReader, params: &OpenParams<'_>) -> Result<(), String> {
    let status = reader
        .StartAsync()
        .and_then(|op| {
            params.wait(op.clone(), || {
                let _ = op.Cancel();
            })
        })
        .map_err(|e| e.message())?;
    if status != MediaFrameReaderStartStatus::Success {
        return Err(format!("MediaFrameReader start failed: {}", status.0));
    }
    Ok(())
}

fn cleanup_capture_pair(
    capture: &MediaCapture,
    reader: &MediaFrameReader,
    arrived_token: i64,
    failed_token: i64,
) {
    let _ = reader.RemoveFrameArrived(arrived_token);
    let _ = capture.RemoveFailed(failed_token);
    let _ = reader.Close();
    let _ = capture.Close();
}

fn pick_color_group(
    groups: &[MediaFrameSourceGroup],
    device_id: Option<&str>,
) -> Option<MediaFrameSourceGroup> {
    let has_color = |g: &MediaFrameSourceGroup| {
        g.SourceInfos().is_ok_and(|infos| {
            infos.into_iter().any(|s| {
                s.SourceKind()
                    .is_ok_and(|k| k == MediaFrameSourceKind::Color)
            })
        })
    };
    if let Some(id) = device_id.filter(|s| !s.is_empty())
        && let Some(matched) = groups
            .iter()
            .find(|g| g.Id().is_ok_and(|gid| gid.to_string_lossy() == id) && has_color(g))
    {
        return Some(matched.clone());
    }
    groups.iter().find(|g| has_color(g)).cloned()
}

fn find_color_source(capture: &MediaCapture) -> Option<MediaFrameSource> {
    let sources = capture.FrameSources().ok()?;
    sources
        .into_iter()
        .map(|pair| pair.Value())
        .filter_map(Result::ok)
        .find(|src| {
            src.Info()
                .and_then(|info| info.SourceKind())
                .is_ok_and(|kind| kind == MediaFrameSourceKind::Color)
        })
}

#[expect(
    clippy::too_many_lines,
    reason = "Select format and reader for the same capture"
)]
fn create_preview_reader(
    capture: &MediaCapture,
    color_source: &MediaFrameSource,
    params: &OpenParams<'_>,
) -> Result<MediaFrameReader, String> {
    let (max_w, max_h) = (params.max_w, params.max_h);
    let subtype = MediaEncodingSubtypes::Bgra8().map_err(|e| e.message())?;
    let scaled = color_source
        .CurrentFormat()
        .ok()
        .and_then(|fmt| fmt.VideoFormat().ok())
        .and_then(|vf| Some((vf.Width().ok()?, vf.Height().ok()?)))
        .and_then(|(w, h)| {
            compute_preview_dimensions(w, h, max_w, max_h)
                .ok()
                .flatten()
        });
    if let Some((target_w, target_h)) = scaled {
        let size = BitmapSize {
            Width: target_w,
            Height: target_h,
        };
        if let Ok(reader) = capture
            .CreateFrameReaderWithSubtypeAndSizeAsync(color_source, &subtype, size)
            .and_then(|op| {
                params.wait(op.clone(), || {
                    let _ = op.Cancel();
                })
            })
        {
            return Ok(reader);
        }
    }
    if params.stopped.has_changed().unwrap_or(true) || Instant::now() >= params.deadline {
        return Err("Camera open interrupted".into());
    }
    capture
        .CreateFrameReaderWithSubtypeAsync(color_source, &subtype)
        .and_then(|op| {
            params.wait(op.clone(), || {
                let _ = op.Cancel();
            })
        })
        .map_err(|e| e.message())
}

/// Creates a [`WebcamCaptureEngine`] in `WEBCAM_CAPTURES` and returns its generational handle.
///
/// # Errors
/// Returns `VnCoreError::LimitExceeded` if the handle registry is full.
pub fn capture_create(events: WebcamEventSink) -> Result<i64, VnCoreError> {
    WEBCAM_CAPTURES.insert(WebcamCaptureEngine::new(events))
}

/// Acquires an `Arc<WebcamCaptureEngine>` lease for `handle` if live.
#[must_use]
pub fn capture_acquire(handle: i64) -> Option<Arc<WebcamCaptureEngine>> {
    WEBCAM_CAPTURES.acquire(handle)
}

/// Unpublishes `handle` and triggers immediate teardown; returns `true` if live handle existed.
pub fn capture_destroy(handle: i64) -> bool {
    if let Some(engine) = WEBCAM_CAPTURES.acquire(handle) {
        let _ = engine.stop(0);
    }
    WEBCAM_CAPTURES.remove(handle)
}

const _: fn(&IInspectable) -> *mut c_void = |x| x.as_raw();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_a_camera_wakes_an_unfinished_open() {
        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        let stopped = engine.stop_signal.subscribe();
        engine.stop(0);
        let mut cancelled = false;
        let result = wait_camera_operation(
            std::future::pending::<windows::core::Result<()>>(),
            || cancelled = true,
            CAMERA_TIMEOUT,
            Some(stopped),
        );
        assert_eq!(
            result.unwrap_err().code(),
            windows::Win32::Foundation::E_ABORT
        );
        assert!(cancelled);
    }

    #[test]
    fn stalled_camera_operation_is_cancelled_at_deadline() {
        let mut cancelled = false;
        let result = wait_camera_operation(
            std::future::pending::<windows::core::Result<()>>(),
            || cancelled = true,
            std::time::Duration::ZERO,
            None,
        );
        assert!(result.is_err());
        assert!(cancelled);
    }

    #[test]
    fn buffer_too_small_preserves_cpu_frame_for_retry() {
        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        let generation = engine.enter_start_state(30).unwrap();
        let published = engine
            .slot
            .lock()
            .publish_cpu_frame(
                CpuPublishRequest {
                    generation,
                    width: 2,
                    height: 1,
                    now_ns: 50_000_000,
                },
                |dst| {
                    dst.copy_from_slice(&[10, 20, 30, 40, 50, 60, 70, 80]);
                    Ok(())
                },
            )
            .unwrap();
        assert!(published);

        let mut tiny = [0u8; 4];
        let err = engine.acquire_frame(0, Some(&mut tiny)).unwrap_err();
        assert_eq!(err, VnCoreError::BufferTooSmall { required: 8 });
        assert_eq!(engine.slot.lock().slot_state(), FrameSlotState::CpuReady);

        let mut full = [0u8; 8];
        let frame = engine.acquire_frame(0, Some(&mut full)).unwrap();
        assert_eq!(frame.kind, WebcamFrameKind::CpuReady);
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 1);
        assert_eq!(full, [10, 20, 30, 40, 50, 60, 70, 80]);
        assert_eq!(engine.slot.lock().slot_state(), FrameSlotState::Idle);
    }

    #[test]
    fn fifo_teardown_lane_executes_tasks_in_order_and_unblocks_waiters() {
        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        let seq0 = engine.teardown.current_seq();
        assert_eq!(seq0, 0);
        engine.enqueue_teardown_task(TeardownTask {
            generation: 1,
            is_graceful: false,
            active: None,
        });
        engine.enqueue_teardown_task(TeardownTask {
            generation: 2,
            is_graceful: false,
            active: None,
        });
        let seq = engine.teardown.current_seq();
        assert_eq!(seq, 2);
        assert!(engine.teardown.wait_until(seq));
        assert!(engine.teardown.state.lock().completed_seq >= 2);
    }

    #[test]
    fn local_and_shell_event_sinks_emit_frame_ready_and_failed() {
        let local_sink = WebcamEventSink::new_local();
        let engine = WebcamCaptureEngine::new(local_sink);
        engine.push_frame_ready(7);
        engine.push_failed(8, "cam lost".to_owned());
        let drained = engine.drain_local_events(8);
        assert_eq!(drained.len(), 2);
        assert!(matches!(
            drained[0],
            WebcamSessionEvent::FrameReady { generation: 7 }
        ));
        assert!(matches!(
            &drained[1],
            WebcamSessionEvent::Failed { generation: 8, message } if message == "cam lost"
        ));

        let shell_q = Arc::new(EventQueue::new(16, 0, WM_VNOTCH_WAKE));
        let shell_engine = WebcamCaptureEngine::new(WebcamEventSink::Shell(Arc::clone(&shell_q)));
        shell_engine.push_frame_ready(9);
        shell_engine.push_failed(10, "open fail".to_owned());
        let mut shell_events = Vec::new();
        let _ = shell_q.drain_into(&mut shell_events, 8);
        assert_eq!(shell_events.len(), 2);
        assert!(matches!(
            shell_events[0],
            ShellEvent::WebcamFrameReady { generation: 9 }
        ));
        assert!(matches!(
            &shell_events[1],
            ShellEvent::WebcamFailed { generation: 10, message } if message == "open fail"
        ));
    }

    struct MockPresenter(AtomicIsize);

    impl WebcamPresenterSeam for MockPresenter {
        fn surface9_ptr(&self) -> isize {
            0
        }
        fn upload_surface9_ptr(&self) -> isize {
            0
        }
        fn device9_ptr(&self) -> isize {
            self.0.load(Ordering::Acquire)
        }
        fn max_dimensions(&self) -> (i32, i32) {
            (0, 0)
        }
        fn upload_cpu_bgra8(&self, _w: i32, _h: i32, _px: &[u8]) -> Result<(), i32> {
            Ok(())
        }
        fn present_upload_to_render_target(&self) -> Result<(), i32> {
            Ok(())
        }
        fn with_locked_device9(&self, f: &mut dyn FnMut(isize, (i32, i32))) {
            f(self.0.load(Ordering::Acquire), (0, 0));
        }
        fn present_gpu_upload(
            &self,
            copy_fn: &mut dyn FnMut(isize) -> (i32, i32, i32),
        ) -> (i32, i32, i32, isize) {
            let (hr, w, h) = copy_fn(0);
            (hr, w, h, 0)
        }
    }

    #[test]
    fn bind_presenter_device9_clears_orphaned_gpu_pending_on_recreate_or_zero() {
        let engine = WebcamCaptureEngine::new(WebcamEventSink::new_local());
        let generation = engine.enter_start_state(30).unwrap();
        let presenter = MockPresenter(AtomicIsize::new(0x1000));
        engine.bind_presenter_device9(&presenter);
        assert!(engine.slot.lock().mark_gpu_pending(generation, 50_000_000));
        assert_eq!(engine.slot.lock().slot_state(), FrameSlotState::GpuPending);

        presenter.0.store(0x2000, Ordering::Release);
        engine.bind_presenter_device9(&presenter);
        assert_eq!(engine.slot.lock().slot_state(), FrameSlotState::Idle);
        assert!(engine.slot.lock().can_accept_frame(generation, 100_000_000));

        assert!(engine.slot.lock().mark_gpu_pending(generation, 100_000_000));
        presenter.0.store(0, Ordering::Release);
        engine.bind_presenter_device9(&presenter);
        assert_eq!(engine.slot.lock().slot_state(), FrameSlotState::Idle);
    }

    #[test]
    fn submit_outcome_and_stop_error_suppression_match_contract() {
        assert_eq!(classify_gpu_submit_hr(0), GpuSubmitOutcome::Submitted);
        assert_eq!(classify_gpu_submit_hr(1), GpuSubmitOutcome::BusyDrop);
        assert_eq!(
            classify_gpu_submit_hr(E_INVALIDARG.0),
            GpuSubmitOutcome::FallbackCpu
        );

        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        let generation = engine.enter_start_state(30).unwrap();
        let _ = engine.stop(0);
        engine.finish_open_error(generation, "cancelled".to_owned());
        assert!(engine.drain_local_events(8).is_empty());

        let gen2 = engine.enter_start_state(30).unwrap();
        engine.finish_open_error(gen2, "device missing".to_owned());
        let events = engine.drain_local_events(8);
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            WebcamSessionEvent::Failed { generation, message } if *generation == gen2 && message == "device missing"
        ));
    }

    #[test]
    fn concurrent_bind_presenter_recreate_never_wedges_gpu_pending() {
        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        let generation = engine.enter_start_state(30).unwrap();
        let presenter = Arc::new(MockPresenter(AtomicIsize::new(0x1000)));
        engine.bind_presenter_device9(&*presenter);
        engine.gpu_device9_ptr.store(0x1000, Ordering::Release);

        let b1 = Arc::new(std::sync::Barrier::new(2));
        let b2 = Arc::new(std::sync::Barrier::new(2));
        let (eng_t, pres_t, b1_t, b2_t) = (
            Arc::clone(&engine),
            Arc::clone(&presenter),
            Arc::clone(&b1),
            Arc::clone(&b2),
        );
        let ui = std::thread::spawn(move || {
            b1_t.wait();
            pres_t.0.store(0x2000, Ordering::Release);
            eng_t.bind_presenter_device9(&*pres_t);
            b2_t.wait();
        });
        let outcome =
            engine.submit_locked_gpu_frame(0x1000, (generation, 50_000_000), |_, dev9| {
                assert_eq!(dev9, 0x1000);
                b1.wait();
                Some(0)
            });
        b2.wait();
        ui.join().unwrap();

        assert_eq!(outcome, GpuSubmitOutcome::Submitted);
        assert_eq!(engine.slot.lock().slot_state(), FrameSlotState::Idle);
        assert!(engine.slot.lock().can_accept_frame(generation, 100_000_000));
    }

    #[test]
    fn concurrent_bind_presenter_zero_aborts_stale_expected_dev9_submit() {
        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        let generation = engine.enter_start_state(30).unwrap();
        let presenter = Arc::new(MockPresenter(AtomicIsize::new(0x1000)));
        engine.bind_presenter_device9(&*presenter);
        engine.gpu_device9_ptr.store(0x1000, Ordering::Release);

        let b1 = Arc::new(std::sync::Barrier::new(2));
        let b2 = Arc::new(std::sync::Barrier::new(2));
        let (eng_t, pres_t, b1_t, b2_t) = (
            Arc::clone(&engine),
            Arc::clone(&presenter),
            Arc::clone(&b1),
            Arc::clone(&b2),
        );
        let ui = std::thread::spawn(move || {
            b1_t.wait();
            pres_t.0.store(0, Ordering::Release);
            eng_t.bind_presenter_device9(&*pres_t);
            b2_t.wait();
        });
        b1.wait();
        b2.wait();
        let invoked = AtomicBool::new(false);
        let outcome = engine.submit_locked_gpu_frame(0x1000, (generation, 50_000_000), |_, _| {
            invoked.store(true, Ordering::Release);
            Some(0)
        });
        ui.join().unwrap();

        assert!(!invoked.load(Ordering::Acquire));
        assert_eq!(outcome, GpuSubmitOutcome::FallbackCpu);
        assert_eq!(engine.slot.lock().slot_state(), FrameSlotState::Idle);
    }

    #[test]
    fn stop_clears_gpu_device9_ptr_and_rebind_skips_when_surface_copy_none() {
        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        engine.gpu_device9_ptr.store(0x1000, Ordering::Release);
        assert_eq!(engine.stop(0), 1);
        assert_eq!(engine.gpu_device9_ptr.load(Ordering::Acquire), 0);

        let mut guard: Option<(isize, i32, i32, SurfaceCopy)> = None;
        assert_eq!(
            submit_with_bound_copy(&mut guard, 0x1000, (1280, 720), (0, 0)),
            None
        );

        let presenter = MockPresenter(AtomicIsize::new(0x1000));
        engine.bind_presenter_device9(&presenter);
        assert_eq!(engine.gpu_device9_ptr.load(Ordering::Acquire), 0);
    }
}
