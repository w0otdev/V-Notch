//! WinRT `MediaCapture` + `MediaFrameReader` lifecycle, throttled frame arrival, and UI wakeup.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use vnotch_core::VnCoreError;
use vnotch_core::webcam::{
    CpuPublishRequest, DEFAULT_PREVIEW_MAX_HEIGHT, DEFAULT_PREVIEW_MAX_WIDTH, DEFAULT_TARGET_FPS,
    FrameSlotState, PlaneCopyParams, PlaneDesc, StartOutcome, WebcamFrameKind, WebcamFrameSlot,
    WebcamLifecycleSnapshot, WebcamPixelFormat, compute_preview_dimensions, copy_validated_plane,
};
use windows::Foundation::{IClosable, TypedEventHandler};
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, BitmapSize, SoftwareBitmap,
};
use windows::Media::Capture::Frames::{
    MediaFrameArrivedEventArgs, MediaFrameReader, MediaFrameReference, MediaFrameSource,
    MediaFrameSourceGroup, MediaFrameSourceKind,
};
use windows::Media::Capture::{
    MediaCapture, MediaCaptureFailedEventArgs, MediaCaptureFailedEventHandler,
    MediaCaptureInitializationSettings, MediaCaptureMemoryPreference, StreamingCaptureMode,
};
use windows::Media::MediaProperties::MediaEncodingSubtypes;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;
use windows::core::{IInspectable, Interface};

use crate::events::EventQueue;
use crate::handles::ImmortalRegistry;
use crate::sys::webcam::devices::WinRtMtaGuard;
use crate::sys::webcam::gpu::SurfaceCopy;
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

struct ActiveCaptureHandles {
    capture: MediaCapture,
    reader: MediaFrameReader,
    arrived_token: i64,
    failed_token: i64,
}

// SAFETY: WinRT agile objects (`MediaCapture`, `MediaFrameReader`) are safely moved between MTA threads.
unsafe impl Send for ActiveCaptureHandles {}

struct InitializingCapture(MediaCapture);

// SAFETY: `MediaCapture` is an agile WinRT object.
unsafe impl Send for InitializingCapture {}

struct TeardownTask {
    generation: u64,
    is_graceful: bool,
    active: Option<ActiveCaptureHandles>,
    init: Option<InitializingCapture>,
}

struct OpenParams<'a> {
    generation: u64,
    device_id: Option<&'a str>,
    max_w: u32,
    max_h: u32,
}

/// Thread-safe webcam capture engine managing WinRT capture, GPU `SurfaceCopy`, and CPU ping-pong.
pub struct WebcamCaptureEngine {
    slot: Mutex<WebcamFrameSlot>,
    stop_cv: Condvar,
    surface_copy: Mutex<Option<(isize, i32, i32, SurfaceCopy)>>,
    active: Mutex<Option<ActiveCaptureHandles>>,
    initializing: Mutex<Option<InitializingCapture>>,
    teardown_gate: Mutex<()>,
    surface_busy: AtomicBool,
    events: Option<Arc<EventQueue<WebcamSessionEvent>>>,
}

impl WebcamCaptureEngine {
    /// Creates a new webcam capture engine optionally wired to a session event queue.
    #[must_use]
    pub fn new(events: Option<Arc<EventQueue<WebcamSessionEvent>>>) -> Self {
        Self {
            slot: Mutex::new(WebcamFrameSlot::default()),
            stop_cv: Condvar::new(),
            surface_copy: Mutex::new(None),
            active: Mutex::new(None),
            initializing: Mutex::new(None),
            teardown_gate: Mutex::new(()),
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
            return Ok(self.slot.lock().snapshot().generation);
        };
        let engine = Arc::clone(self);
        let device_id = cfg.device_id;
        std::thread::Builder::new()
            .name("vnotch-webcam-open".to_owned())
            .spawn(move || {
                engine.open_capture_worker(&OpenParams {
                    generation,
                    device_id: device_id.as_deref(),
                    max_w,
                    max_h,
                });
            })
            .map_err(|err| {
                self.slot
                    .lock()
                    .finish_start_attempt(generation, StartOutcome::FailedInactive);
                VnCoreError::Failure(format!("spawn webcam open thread failed: {err}"))
            })?;
        Ok(generation)
    }

    fn enter_start_state(&self, target_fps: u32) -> Option<u64> {
        let mut slot = self.slot.lock();
        while slot.snapshot().is_stopping() {
            self.stop_cv.wait(&mut slot);
        }
        slot.set_target_fps(target_fps);
        slot.try_begin_start()
    }

    /// Stops capture either immediately (`stop_mode == 0`) or gracefully (`stop_mode == 1`).
    pub fn stop(self: &Arc<Self>, stop_mode: u32) -> u64 {
        let (generation, is_graceful) = self.begin_stop_state(stop_mode);
        if is_graceful && generation == 0 {
            return self.slot.lock().snapshot().generation;
        }
        let active = self.active.lock().take();
        let init = self.initializing.lock().take();
        *self.surface_copy.lock() = None;
        if let Some(ref handles) = active {
            let _ = handles.reader.RemoveFrameArrived(handles.arrived_token);
            let _ = handles.capture.RemoveFailed(handles.failed_token);
        }
        if active.is_none() && init.is_none() {
            if is_graceful {
                let mut slot = self.slot.lock();
                let _ = slot.end_graceful_stop(generation);
                self.stop_cv.notify_all();
            }
            return generation;
        }
        self.spawn_teardown_worker(TeardownTask {
            generation,
            is_graceful,
            active,
            init,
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

    fn spawn_teardown_worker(self: &Arc<Self>, task: TeardownTask) {
        let engine = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("vnotch-webcam-teardown".to_owned())
            .spawn(move || {
                let _guard = engine.teardown_gate.lock();
                let _mta = WinRtMtaGuard::enter();
                if let Some(handles) = task.active {
                    if let Ok(op) = handles.reader.StopAsync() {
                        let _ = op.join();
                    }
                    let _ = handles.reader.Close();
                    let _ = handles.capture.Close();
                }
                if let Some(init_cap) = task.init {
                    let _ = init_cap.0.Close();
                }
                if task.is_graceful {
                    let mut slot = engine.slot.lock();
                    let _ = slot.end_graceful_stop(task.generation);
                    engine.stop_cv.notify_all();
                }
            });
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

    fn acquire_gpu_frame(
        &self,
        generation: u64,
        presenter: Option<&dyn WebcamPresenterSeam>,
    ) -> AcquiredFrame {
        let Some(p) = presenter else {
            return self.gpu_fallback(generation, (0, 0), E_INVALIDARG.0);
        };
        let (hr, w, h) = self.poll_surface_copy(p.upload_surface9_ptr());
        if hr == 1 {
            return frame_status(generation, (w, h), WebcamFrameKind::Pending, hr);
        }
        if hr < 0 {
            return self.gpu_fallback(generation, (w, h), hr);
        }
        if let Err(blit_hr) = p.present_upload_to_render_target() {
            return self.gpu_fallback(generation, (w, h), blit_hr);
        }
        self.slot.lock().clear_gpu_pending(false);
        AcquiredFrame {
            generation,
            surface9_ptr: p.surface9_ptr(),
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
        // SAFETY: `upload_ptr` is borrowed from live `D3D9Presenter`.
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
        let mut slot = self.slot.lock();
        let Some((meta, pixels)) = slot.take_cpu_front() else {
            return Ok(idle_frame(slot.snapshot().generation));
        };
        if let Some(p) = presenter {
            let res = p.upload_cpu_bgra8(meta.width, meta.height, pixels);
            slot.release_cpu_lease();
            return Ok(cpu_presenter_result(p, meta, res));
        }
        let copy_res = copy_cpu_pixels_to_caller(pixels, meta.byte_len, cpu_dst);
        slot.release_cpu_lease();
        copy_res?;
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

    /// Attaches or updates the `D3D9` device for GPU `SurfaceCopy` fast-path.
    pub fn set_gpu_device9(&self, device9_ptr: isize, width: i32, height: i32) -> i32 {
        if device9_ptr == 0 {
            *self.surface_copy.lock() = None;
            return 0;
        }
        // SAFETY: Caller passes borrowed `IDirect3DDevice9Ex*` from `D3D9Presenter`.
        match unsafe { SurfaceCopy::from_raw_device9(device9_ptr, width, height) } {
            Ok(copy) => {
                *self.surface_copy.lock() = Some((device9_ptr, width, height, copy));
                0
            }
            Err(hr) => hr,
        }
    }

    fn is_current(&self, generation: u64) -> bool {
        let snap = self.slot.lock().snapshot();
        snap.is_active() && snap.generation == generation
    }

    fn push_event(&self, event: WebcamSessionEvent) {
        if let Some(ref queue) = self.events {
            let _ = queue.push(event);
        }
    }

    fn open_capture_worker(self: &Arc<Self>, params: &OpenParams<'_>) {
        let _teardown = self.teardown_gate.lock();
        if !self.is_current(params.generation) {
            self.slot
                .lock()
                .finish_start_attempt(params.generation, StartOutcome::AbortedKeepActive);
            return;
        }
        let Ok(_mta) = WinRtMtaGuard::enter() else {
            self.fail_open(params.generation, "WinRT MTA init failed".to_owned());
            return;
        };
        match self.open_winrt_capture(params) {
            Ok(Some((capture, reader))) => self.attach_reader(params.generation, &capture, &reader),
            Ok(None) => self
                .slot
                .lock()
                .finish_start_attempt(params.generation, StartOutcome::AbortedKeepActive),
            Err(msg) => self.fail_open(params.generation, msg),
        }
    }

    fn fail_open(&self, generation: u64, message: String) {
        self.slot
            .lock()
            .finish_start_attempt(generation, StartOutcome::FailedInactive);
        self.push_event(WebcamSessionEvent::Failed {
            generation,
            message,
        });
    }

    fn open_winrt_capture(
        &self,
        params: &OpenParams<'_>,
    ) -> Result<Option<(MediaCapture, MediaFrameReader)>, String> {
        let groups: Vec<MediaFrameSourceGroup> = MediaFrameSourceGroup::FindAllAsync()
            .and_then(|op| op.join())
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
        *self.initializing.lock() = Some(InitializingCapture(capture.clone()));
        let reader = self.init_and_create_reader(&capture, &selected, params)?;
        *self.initializing.lock() = None;
        Ok(reader.map(|r| (capture, r)))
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
        if let Err(err) = capture
            .InitializeWithSettingsAsync(&settings)
            .and_then(|op| op.join())
        {
            *self.initializing.lock() = None;
            let _ = capture.Close();
            return Err(err.message());
        }
        if !self.is_current(params.generation) {
            *self.initializing.lock() = None;
            let _ = capture.Close();
            return Ok(None);
        }
        let color_source =
            find_color_source(capture).ok_or_else(|| "Cannot detect color source".to_owned())?;
        let reader = create_preview_reader(capture, &color_source, params.max_w, params.max_h)
            .inspect_err(|_| {
                *self.initializing.lock() = None;
                let _ = capture.Close();
            })?;
        Ok(Some(reader))
    }

    fn attach_reader(
        self: &Arc<Self>,
        generation: u64,
        capture: &MediaCapture,
        reader: &MediaFrameReader,
    ) {
        let Some((arrived_token, failed_token)) =
            self.subscribe_reader_events(generation, capture, reader)
        else {
            cleanup_capture_pair(capture, reader, 0, 0);
            self.finish_attempt(generation, StartOutcome::FailedInactive);
            return;
        };
        if !self.is_current(generation) {
            cleanup_capture_pair(capture, reader, arrived_token, failed_token);
            self.finish_attempt(generation, StartOutcome::AbortedKeepActive);
            return;
        }
        *self.active.lock() = Some(ActiveCaptureHandles {
            capture: capture.clone(),
            reader: reader.clone(),
            arrived_token,
            failed_token,
        });
        let started = reader.StartAsync().and_then(|op| op.join());
        let outcome = if started.is_err() {
            StartOutcome::FailedInactive
        } else if !self.is_current(generation) {
            StartOutcome::AbortedKeepActive
        } else {
            self.finish_attempt(generation, StartOutcome::AttachedReader);
            return;
        };
        *self.active.lock() = None;
        cleanup_capture_pair(capture, reader, arrived_token, failed_token);
        self.finish_attempt(generation, outcome);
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
                    eng.push_event(WebcamSessionEvent::Failed {
                        generation,
                        message: msg,
                    });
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

    fn process_acquired_frame(&self, frame: &MediaFrameReference, generation: u64, now_ns: u64) {
        let Ok(video) = frame.VideoMediaFrame() else {
            return;
        };
        if let Ok(bitmap) = video.SoftwareBitmap() {
            if self.publish_software_bitmap(&bitmap, generation, now_ns) {
                self.push_event(WebcamSessionEvent::FrameReady { generation });
            }
            let _ = bitmap.Close();
            return;
        }
        let Ok(surface) = video.Direct3DSurface() else {
            return;
        };
        let gpu_enabled = self.slot.lock().snapshot().gpu_enabled;
        if gpu_enabled && self.try_submit_gpu_frame(&surface, frame, (generation, now_ns)) {
            self.push_event(WebcamSessionEvent::FrameReady { generation });
            return;
        }
        if let Ok(op) = SoftwareBitmap::CreateCopyFromSurfaceAsync(&surface)
            && let Ok(fallback) = op.join()
        {
            if self.publish_software_bitmap(&fallback, generation, now_ns) {
                self.push_event(WebcamSessionEvent::FrameReady { generation });
            }
            let _ = fallback.Close();
        }
    }

    fn try_submit_gpu_frame(
        &self,
        surface: &IDirect3DSurface,
        frame: &MediaFrameReference,
        stamp: (u64, u64),
    ) -> bool {
        let (generation, now_ns) = stamp;
        let copy_guard = self.surface_copy.lock();
        let Some((_, _, _, ref copy)) = *copy_guard else {
            return false;
        };
        let surface_ptr = surface.as_raw() as isize;
        let Ok(owner) = frame.cast::<IClosable>() else {
            return false;
        };
        let owner_ptr = owner.as_raw() as isize;
        // SAFETY: `surface_ptr` and `owner_ptr` are valid live WinRT interfaces borrowed for this call.
        let hr = unsafe { copy.submit(surface_ptr, owner_ptr) };
        drop(copy_guard);
        if hr == 0 {
            return self.slot.lock().mark_gpu_pending(generation, now_ns);
        }
        if hr < 0 {
            self.slot.lock().clear_gpu_pending(true);
        }
        false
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
        let converted = normalize_bitmap_for_slot(bitmap, raw_fmt);
        let active_bmp = converted.as_ref().unwrap_or(bitmap);
        let req = CpuPublishRequest {
            generation,
            width,
            height,
            now_ns,
        };
        let published = self.lock_and_publish_bitmap(active_bmp, req);
        if let Some(conv) = converted {
            let _ = conv.Close();
        }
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
            .publish_cpu_frame(req, |dst| copy_validated_plane(src, &params, dst))
            .unwrap_or(false)
    }
}

fn read_bitmap_format_and_alpha(bitmap: &SoftwareBitmap) -> Option<(WebcamPixelFormat, i32)> {
    let fmt = bitmap.BitmapPixelFormat().ok()?;
    let core_fmt = match fmt {
        BitmapPixelFormat::Bgra8 => WebcamPixelFormat::Bgra8,
        BitmapPixelFormat::Rgba8 => WebcamPixelFormat::Rgba8,
        BitmapPixelFormat::Gray8 => WebcamPixelFormat::Gray8,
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

fn copy_cpu_pixels_to_caller(
    pixels: &[u8],
    byte_len: usize,
    cpu_dst: Option<&mut [u8]>,
) -> Result<(), VnCoreError> {
    let Some(dst) = cpu_dst else {
        return Err(VnCoreError::InvalidArg(
            "cpu_dst required when presenter_handle is 0",
        ));
    };
    if dst.len() < byte_len {
        let required = u32::try_from(byte_len).unwrap_or(u32::MAX);
        return Err(VnCoreError::BufferTooSmall { required });
    }
    dst[..byte_len].copy_from_slice(pixels);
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

fn create_preview_reader(
    capture: &MediaCapture,
    color_source: &MediaFrameSource,
    max_w: u32,
    max_h: u32,
) -> Result<MediaFrameReader, String> {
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
            .and_then(|op| op.join())
        {
            return Ok(reader);
        }
    }
    capture
        .CreateFrameReaderWithSubtypeAsync(color_source, &subtype)
        .and_then(|op| op.join())
        .map_err(|e| e.message())
}

/// Creates a [`WebcamCaptureEngine`] in `WEBCAM_CAPTURES` and returns its generational handle.
///
/// # Errors
/// Returns `VnCoreError::LimitExceeded` if the handle registry is full.
pub fn capture_create(
    events: Option<Arc<EventQueue<WebcamSessionEvent>>>,
) -> Result<i64, VnCoreError> {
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
