//! `SmartCropSession` (Dynamic ORT+DML + non-blocking cancel gate) and `SmartCropEngine` (idle-unloading LRU/FIFO service).

use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::imaging::smartcrop::cache::{
    CropRequestParams, ParentCropInfo, SmartCropCacheState,
};
use vnotch_core::imaging::smartcrop::preprocess::{MODEL_TENSOR_LEN, preprocess_bgra32};
use vnotch_core::imaging::smartcrop::yolox::{YOLOX_ANCHORS, YOLOX_CHANNELS, parse_yolox_and_nms};
use vnotch_core::imaging::{CoreDetection, CoreRect, SubjectBounds};

use crate::ml::ort_api::{
    OrtEnvPtr, OrtMemPtr, OrtRunOptPtr, OrtRuntimeArc, OrtSessionOptsPtr, OrtSessionPtr,
    OrtValuePtr, OrtVtable,
};

const INPUT_SHAPE: [i64; 4] = [1, 3, 416, 416];
const OUTPUT_SHAPE: [i64; 3] = [1, 3549, 85];
const _: () = assert!(YOLOX_ANCHORS == 3549 && YOLOX_CHANNELS == 85);
const OUTPUT_TENSOR_LEN: usize = YOLOX_ANCHORS * YOLOX_CHANNELS;
const MIN_DETECTION_OUT_CAP: usize = YOLOX_ANCHORS;

/// Lockstep generation + tiny gate keeping `RunOptionsSetTerminate` race-free without holding `SessionState`.
pub(crate) struct RunCancelGate {
    active_run_gen: AtomicU64,
    cancel_gen: AtomicU64,
    gate: Mutex<()>,
}

impl RunCancelGate {
    pub(crate) const fn new() -> Self {
        Self {
            active_run_gen: AtomicU64::new(0),
            cancel_gen: AtomicU64::new(0),
            gate: Mutex::new(()),
        }
    }

    pub(crate) fn begin_run<F>(&self, unset_terminate: F) -> RunGuard<'_>
    where
        F: FnOnce(),
    {
        let _guard = self.gate.lock();
        let run_gen = self.active_run_gen.fetch_add(1, Ordering::AcqRel) + 1;
        unset_terminate();
        RunGuard {
            gate: self,
            run_gen,
        }
    }

    pub(crate) fn cancel<F>(&self, set_terminate: F) -> bool
    where
        F: FnOnce(),
    {
        let _guard = self.gate.lock();
        let g = self.active_run_gen.load(Ordering::Acquire);
        if (g & 1) == 1 {
            self.cancel_gen.fetch_max(g, Ordering::Release);
            set_terminate();
            true
        } else {
            false
        }
    }
}

pub(crate) struct RunGuard<'a> {
    gate: &'a RunCancelGate,
    run_gen: u64,
}

impl RunGuard<'_> {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.gate.cancel_gen.load(Ordering::Acquire) >= self.run_gen
    }
}

impl Drop for RunGuard<'_> {
    fn drop(&mut self) {
        let _guard = self.gate.gate.lock();
        self.gate
            .active_run_gen
            .store(self.run_gen + 1, Ordering::Release);
    }
}

struct SessionState {
    // Field declaration order enforces ADR drop sequence: tensors -> session -> _mem_info -> env.
    input_value: OrtValuePtr,
    output_value: OrtValuePtr,
    session: Option<OrtSessionPtr>,
    _mem_info: OrtMemPtr,
    env: OrtEnvPtr,
    input_buf: Box<[f32]>,
    output_buf: Box<[f32]>,
    input_name: CString,
    output_name: CString,
    model_wide: Vec<u16>,
    is_dml: bool,
}

// SAFETY: `SessionState` is exclusively accessed under `parking_lot::Mutex<SessionState>`;
// owned ORT pointers are thread-safe when serialized per session.
unsafe impl Send for SessionState {}

/// Owned ONNX Runtime + optional DirectML YOLOX session with non-blocking cancellation.
pub struct SmartCropSession {
    // Drop order: state -> run_options -> runtime (OrtRuntimeArc outlives all ORT handles).
    cancel_gate: RunCancelGate,
    run_options: OrtRunOptPtr,
    state: Mutex<SessionState>,
    runtime: OrtRuntimeArc,
}

// SAFETY: `SmartCropSession` serializes `OrtSession` mutation via `state` mutex and ORT run
// termination via `cancel_gate`; `OrtRuntimeArc` pins `onnxruntime.dll` for its lifetime.
unsafe impl Send for SmartCropSession {}
// SAFETY: Concurrent callers synchronize through `state` and `cancel_gate`.
unsafe impl Sync for SmartCropSession {}

impl SmartCropSession {
    /// Opens an ONNX Runtime `yolox_nano.onnx` session from `model_path` and `runtime_dir`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on embedded NULs or [`VnCoreError::Failure`] when
    /// `onnxruntime.dll` or the model cannot be opened or validated.
    pub fn create(
        model_path: &Path,
        runtime_dir: Option<&Path>,
        prefer_dml: bool,
    ) -> Result<(Self, bool), VnCoreError> {
        let model_wide = validate_model_wide_path(model_path)?;
        let runtime = OrtRuntimeArc::acquire(runtime_dir)?;
        let api = *runtime.api();
        let run_options = OrtRunOptPtr::new(api)?;
        let env = OrtEnvPtr::new(api)?;
        let mem_info = OrtMemPtr::new(api)?;
        let io = allocate_io_buffers(api, &mem_info)?;
        let (session, input_name, output_name, is_dml) =
            open_session_with_fallback(&runtime, env.as_ptr(), &model_wide, prefer_dml)?;

        let state = SessionState {
            input_value: io.input_value,
            output_value: io.output_value,
            session: Some(session),
            _mem_info: mem_info,
            env,
            input_buf: io.input_buf,
            output_buf: io.output_buf,
            input_name,
            output_name,
            model_wide,
            is_dml,
        };
        Ok((
            Self {
                cancel_gate: RunCancelGate::new(),
                run_options,
                state: Mutex::new(state),
                runtime,
            },
            is_dml,
        ))
    }

    /// Requests cancellation of an in-flight `OrtApi::Run` without locking `SessionState`.
    pub fn cancel(&self) -> bool {
        let api = *self.runtime.api();
        let run_opts_ptr = self.run_options.as_ptr();
        self.cancel_gate.cancel(|| {
            // SAFETY: `run_opts_ptr` stays alive while `&self` exists and `cancel_gate` serializes Set/Unset.
            unsafe { api.run_options_set_terminate(run_opts_ptr) };
        })
    }

    /// Returns whether this session is currently configured for DirectML execution.
    #[must_use]
    pub fn is_dml(&self) -> bool {
        self.state.lock().is_dml
    }

    /// Preprocesses `pixels`, runs YOLOX inference, decodes + applies NMS into `out_detections`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`], [`VnCoreError::BufferTooSmall`], [`VnCoreError::Cancelled`],
    /// or [`VnCoreError::Failure`].
    pub fn infer(
        &self,
        pixels: &[u8],
        dims: [i32; 3],
        out_detections: &mut [CoreDetection],
    ) -> Result<(usize, bool), VnCoreError> {
        if out_detections.len() < MIN_DETECTION_OUT_CAP {
            return Err(VnCoreError::InvalidArg(
                "detection buffer capacity must be >= 3549",
            ));
        }
        let [width, height, _] = dims;
        let mut guard = self.state.lock();
        let scale = preprocess_bgra32(pixels, dims, &mut guard.input_buf)?;
        self.run_with_fallback(&mut guard)?;
        let outcome =
            parse_yolox_and_nms(&guard.output_buf, [width, height], scale, out_detections)?;
        if outcome.written < outcome.nms_count {
            return Err(VnCoreError::BufferTooSmall {
                required: u32::try_from(outcome.nms_count).unwrap_or(u32::MAX),
            });
        }
        Ok((outcome.written, guard.is_dml))
    }

    fn run_with_fallback(&self, state: &mut SessionState) -> Result<(), VnCoreError> {
        let first = self.execute_once(state);
        match first {
            Ok(()) => Ok(()),
            Err(VnCoreError::Cancelled) => Err(VnCoreError::Cancelled),
            Err(err) => {
                if !state.is_dml {
                    return Err(err);
                }
                state.session = None;
                let (cpu_sess, in_name, out_name, is_dml) = open_session_with_fallback(
                    &self.runtime,
                    state.env.as_ptr(),
                    &state.model_wide,
                    false,
                )?;
                state.session = Some(cpu_sess);
                state.input_name = in_name;
                state.output_name = out_name;
                state.is_dml = is_dml;
                self.execute_once(state)
            }
        }
    }

    fn execute_once(&self, state: &mut SessionState) -> Result<(), VnCoreError> {
        let Some(sess) = state.session.as_ref() else {
            return Err(VnCoreError::Failure(
                "smartcrop session not initialized".to_owned(),
            ));
        };
        let api = *self.runtime.api();
        let run_opts_ptr = self.run_options.as_ptr();
        let run_guard = self.cancel_gate.begin_run(|| {
            // SAFETY: `run_opts_ptr` is valid while `&self` lives and `cancel_gate` serializes termination resets.
            unsafe { api.run_options_unset_terminate(run_opts_ptr) };
        });
        if run_guard.is_cancelled() {
            return Err(VnCoreError::Cancelled);
        }
        let io_names = [state.input_name.as_ptr(), state.output_name.as_ptr()];
        // SAFETY: `sess`, `run_opts_ptr`, `io_names`, and pinned tensor `OrtValue`s are valid for the duration of `Run`.
        let status = unsafe {
            api.run_session(
                (sess.as_ptr(), run_opts_ptr),
                io_names,
                (
                    state.input_value.as_ptr(),
                    state.output_value.as_mut_ort_ptr(),
                ),
            )
        };
        if run_guard.is_cancelled() {
            return Err(VnCoreError::Cancelled);
        }
        status
    }
}

struct SessionIoBuffers {
    input_buf: Box<[f32]>,
    output_buf: Box<[f32]>,
    input_value: OrtValuePtr,
    output_value: OrtValuePtr,
}

fn validate_model_wide_path(model_path: &Path) -> Result<Vec<u16>, VnCoreError> {
    let wide = encode_wide_null(model_path)?;
    if !model_path.is_file() {
        return Err(VnCoreError::Failure(
            "smartcrop model file does not exist".to_owned(),
        ));
    }
    Ok(wide)
}

fn allocate_io_buffers(
    api: OrtVtable,
    mem_info: &OrtMemPtr,
) -> Result<SessionIoBuffers, VnCoreError> {
    let mut input_buf = vec![0.0f32; MODEL_TENSOR_LEN].into_boxed_slice();
    let mut output_buf = vec![0.0f32; OUTPUT_TENSOR_LEN].into_boxed_slice();
    // SAFETY: `mem_info` outlives `input_value`/`output_value` and `input_buf`/`output_buf` stay pinned inside `Box<[f32]>`.
    let input_value = OrtValuePtr::from_raw(api, unsafe {
        api.create_f32_tensor(mem_info.as_ptr(), input_buf.as_mut_ptr(), &INPUT_SHAPE)?
    });
    // SAFETY: `output_buf` remains valid until dropped after `output_value` in `SessionState`.
    let output_value = OrtValuePtr::from_raw(api, unsafe {
        api.create_f32_tensor(mem_info.as_ptr(), output_buf.as_mut_ptr(), &OUTPUT_SHAPE)?
    });
    Ok(SessionIoBuffers {
        input_buf,
        output_buf,
        input_value,
        output_value,
    })
}

trait OrtValueMutExt {
    fn as_mut_ort_ptr(&mut self) -> *mut crate::ml::ort_api::OrtValue;
}

impl OrtValueMutExt for OrtValuePtr {
    fn as_mut_ort_ptr(&mut self) -> *mut crate::ml::ort_api::OrtValue {
        self.as_ptr()
    }
}

fn open_session_with_fallback(
    runtime: &OrtRuntimeArc,
    env: *mut crate::ml::ort_api::OrtEnv,
    model_wide: &[u16],
    prefer_dml: bool,
) -> Result<(OrtSessionPtr, CString, CString, bool), VnCoreError> {
    let api = *runtime.api();
    if prefer_dml && api.supports_dml() {
        OrtRuntimeArc::mark_dml_invoked();
        if let Ok(res) = try_open_session(api, env, model_wide, true) {
            return Ok((res.0, res.1, res.2, true));
        }
    }
    let res = try_open_session(api, env, model_wide, false)?;
    Ok((res.0, res.1, res.2, false))
}

fn try_open_session(
    api: OrtVtable,
    env: *mut crate::ml::ort_api::OrtEnv,
    model_wide: &[u16],
    enable_dml: bool,
) -> Result<(OrtSessionPtr, CString, CString), VnCoreError> {
    let opts = OrtSessionOptsPtr::new(api)?;
    // SAFETY: `opts` is an owned `OrtSessionOptions` instance.
    unsafe { api.configure_session_options(opts.as_ptr())? };
    if enable_dml {
        // SAFETY: `opts` is valid and `device_id = 0` selects the primary adapter.
        unsafe { api.append_dml_ep(opts.as_ptr(), 0)? };
    }
    // SAFETY: `env`, NUL-terminated UTF-16 `model_wide`, and `opts` are valid.
    let raw_session = unsafe { api.create_session(env, model_wide.as_ptr(), opts.as_ptr())? };
    let session = OrtSessionPtr::from_raw(api, raw_session);
    // SAFETY: Queries input/output counts, shapes `[1,3,416,416]` / `[1,3549,85]`, and tensor names.
    let (in_name, out_name) =
        unsafe { api.query_io_metadata(session.as_ptr(), &INPUT_SHAPE, &OUTPUT_SHAPE)? };
    Ok((session, in_name, out_name))
}

fn encode_wide_null(path: &Path) -> Result<Vec<u16>, VnCoreError> {
    let text = path
        .to_str()
        .ok_or(VnCoreError::InvalidArg("non-UTF-8 model path"))?;
    if text.is_empty() || text.contains('\0') {
        return Err(VnCoreError::InvalidArg(
            "empty or NUL-containing model path",
        ));
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    Ok(wide)
}

/// Configuration for creating a [`SmartCropEngine`].
#[derive(Debug, Clone)]
pub struct SmartCropEngineConfig {
    /// Path to `yolox_nano.onnx`.
    pub model_path: PathBuf,
    /// Directory containing `onnxruntime.dll`.
    pub runtime_dir: Option<PathBuf>,
    /// Idle session eviction timeout (default 5 seconds).
    pub idle_timeout: Duration,
    /// Maximum FIFO/LRU cache capacity (default 24).
    pub max_cache_entries: usize,
    /// Prefer DirectML GPU execution before CPU fallback.
    pub prefer_dml: bool,
}

struct EngineState {
    cache: SmartCropCacheState,
    session: Option<Arc<SmartCropSession>>,
    model_unavailable: bool,
    last_used: Instant,
    scratch_detections: Vec<CoreDetection>,
}

/// Coarse `SmartCrop` service owning 24-entry caches and a 5s idle-unloading ONNX session.
pub struct SmartCropEngine {
    _session_handle: i64,
    model_path: PathBuf,
    runtime_dir: Option<PathBuf>,
    prefer_dml: bool,
    idle_timeout: Duration,
    state: Arc<Mutex<EngineState>>,
    idle_wake: Arc<tokio::sync::Notify>,
    idle_cancel: tokio::sync::watch::Sender<bool>,
    evictor_spawned: AtomicBool,
}

impl Drop for SmartCropEngine {
    fn drop(&mut self) {
        let _ = self.idle_cancel.send(true);
        self.idle_wake.notify_waiters();
    }
}

impl SmartCropEngine {
    /// Creates a new [`SmartCropEngine`] with zero idle threads or scratch buffers until inference runs.
    #[must_use]
    pub fn new(session_handle: i64, config: SmartCropEngineConfig) -> Self {
        let cap = if config.max_cache_entries == 0 {
            24
        } else {
            config.max_cache_entries
        };
        let idle_timeout = if config.idle_timeout.is_zero() {
            Duration::from_secs(5)
        } else {
            config.idle_timeout
        };
        let state = Arc::new(Mutex::new(EngineState {
            cache: SmartCropCacheState::new(cap),
            session: None,
            model_unavailable: false,
            last_used: Instant::now(),
            scratch_detections: Vec::new(),
        }));
        let (idle_cancel, _) = tokio::sync::watch::channel(false);
        Self {
            _session_handle: session_handle,
            model_path: config.model_path,
            runtime_dir: config.runtime_dir,
            prefer_dml: config.prefer_dml,
            idle_timeout,
            state,
            idle_wake: Arc::new(tokio::sync::Notify::new()),
            idle_cancel,
            evictor_spawned: AtomicBool::new(false),
        }
    }

    /// Drops cached ONNX session, frees detection scratch memory, and optionally clears caches.
    pub fn unload(&self, clear_caches: bool) {
        let had_session = {
            let mut g = self.state.lock();
            let had = g.session.take().is_some();
            g.scratch_detections = Vec::new();
            if clear_caches {
                g.cache.clear();
            }
            had
        };
        if had_session {
            crate::sys::memory::trim_working_set_debounced();
        }
    }

    /// Resolves dominant subject bounds using cached detections or cold `96px` saliency.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if pixel buffer or dimensions are invalid.
    pub fn analyze_bgra32(
        &self,
        pixels: &[u8],
        dims: [i32; 3],
        key: (u64, Option<ParentCropInfo>),
    ) -> Result<Option<SubjectBounds>, VnCoreError> {
        let mut g = self.state.lock();
        g.cache.analyze_subject_bounds(pixels, dims, key)
    }

    /// Computes `SmartCrop` rectangle (`mode 0 = GetSmartCropRect`, `mode 1 = Analyze` frame/saliency).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed pixel geometry or mode.
    pub fn crop_bgra32(
        &self,
        pixels: &[u8],
        params: CropRequestParams,
        cache_ctx: (u64, Option<ParentCropInfo>),
    ) -> Result<Option<CoreRect>, VnCoreError> {
        let (fingerprint, parent) = cache_ctx;
        let dims = [params.width, params.height, params.stride];
        validate_bgra_slice(pixels, dims)?;
        let mut g = self.state.lock();
        if params.mode == 1 {
            return g
                .cache
                .analyze_frame_or_saliency(pixels, dims, params.target_square_size);
        }
        if params.mode != 0 {
            return Err(VnCoreError::InvalidArg("invalid SmartCrop mode"));
        }
        if !is_croppable_geometry(params) {
            return Ok(None);
        }
        let eff_params = CropRequestParams {
            use_object_detection: params.use_object_detection && params.target_square_size >= 64,
            ..params
        };
        let key = (
            fingerprint,
            eff_params.target_square_size,
            eff_params.use_object_detection,
        );
        if let Some(cached) = g.cache.get_cached_crop(key) {
            return Ok(Some(cached));
        }
        let rect =
            self.compute_uncached_crop(&mut g, (pixels, eff_params), (fingerprint, parent))?;
        if fingerprint != 0 {
            g.cache.insert_crop(key, rect);
        }
        Ok(Some(rect))
    }

    fn compute_uncached_crop(
        &self,
        g: &mut EngineState,
        input: (&[u8], CropRequestParams),
        cache_ctx: (u64, Option<ParentCropInfo>),
    ) -> Result<CoreRect, VnCoreError> {
        let (pixels, params) = input;
        let (fingerprint, parent) = cache_ctx;
        let dims = [params.width, params.height, params.stride];
        if !params.use_object_detection {
            return g
                .cache
                .saliency_fallback_crop(pixels, dims, (64.0, params.target_square_size));
        }
        let cached_det = (fingerprint != 0)
            .then(|| {
                g.cache
                    .get_or_translate_cached_detections(fingerprint, parent)
            })
            .flatten();
        if let Some(dets) = cached_det {
            return g.cache.hybrid_crop_from_detections(&dets, pixels, params);
        }
        if let Some(detections) = self.try_infer_cached(g, (pixels, dims), fingerprint) {
            return g
                .cache
                .hybrid_crop_from_detections(&detections, pixels, params);
        }
        g.cache
            .saliency_fallback_crop(pixels, dims, (64.0, params.target_square_size))
    }

    fn try_infer_cached(
        &self,
        g: &mut EngineState,
        frame: (&[u8], [i32; 3]),
        fingerprint: u64,
    ) -> Option<Vec<CoreDetection>> {
        let (pixels, dims) = frame;
        // Only inference needs the session. Repeated cache hits and CPU
        // saliency requests must not keep the DirectML resources alive.
        g.last_used = Instant::now();
        if g.session.is_none() && !g.model_unavailable {
            match SmartCropSession::create(
                &self.model_path,
                self.runtime_dir.as_deref(),
                self.prefer_dml,
            ) {
                Ok((sess, _)) => {
                    g.session = Some(Arc::new(sess));
                    self.notify_session_loaded();
                }
                Err(_) => g.model_unavailable = true,
            }
        }
        let sess = g.session.as_ref().map(Arc::clone)?;
        if g.scratch_detections.len() < MIN_DETECTION_OUT_CAP {
            g.scratch_detections
                .resize(MIN_DETECTION_OUT_CAP, CoreDetection::default());
        }
        let Ok((count, _)) = sess.infer(pixels, dims, &mut g.scratch_detections) else {
            g.session = None;
            g.scratch_detections = Vec::new();
            return None;
        };
        let dets = g.scratch_detections[..count].to_vec();
        if fingerprint != 0 {
            g.cache.insert_inference(fingerprint, dets.clone());
        }
        Some(dets)
    }
    fn notify_session_loaded(&self) {
        #[cfg(not(miri))]
        if !self.evictor_spawned.swap(true, Ordering::AcqRel)
            && let Ok(rt) = crate::sys::runtime::shared_tokio_runtime()
        {
            spawn_idle_evictor(
                rt,
                Arc::downgrade(&self.state),
                (
                    Arc::clone(&self.idle_wake),
                    self.idle_cancel.subscribe(),
                    self.idle_timeout,
                ),
            );
        }
        self.idle_wake.notify_one();
    }
}

const fn is_croppable_geometry(params: CropRequestParams) -> bool {
    params.target_square_size > 0
        && params.width >= 64
        && params.height >= 64
        && (params.width - params.height).abs() >= 10
}

#[cfg(not(miri))]
fn spawn_idle_evictor(
    rt: &tokio::runtime::Runtime,
    state_weak: std::sync::Weak<Mutex<EngineState>>,
    (wake, mut cancel_rx, idle_timeout): (
        Arc<tokio::sync::Notify>,
        tokio::sync::watch::Receiver<bool>,
        Duration,
    ),
) {
    drop(rt.spawn(async move {
        loop {
            if *cancel_rx.borrow() {
                break;
            }
            match next_eviction_delay(&state_weak, idle_timeout) {
                EvictorWait::Dropped => break,
                EvictorWait::Sleep(delay) => tokio::select! {
                    () = tokio::time::sleep(delay) => {}
                    res = cancel_rx.changed() => if res.is_err() || *cancel_rx.borrow() { break; },
                },
                EvictorWait::ParkUntilWake => tokio::select! {
                    () = wake.notified() => {}
                    res = cancel_rx.changed() => if res.is_err() || *cancel_rx.borrow() { break; },
                },
            }
        }
    }));
}

#[cfg(not(miri))]
enum EvictorWait {
    Dropped,
    ParkUntilWake,
    Sleep(Duration),
}

#[cfg(not(miri))]
fn next_eviction_delay(
    state_weak: &std::sync::Weak<Mutex<EngineState>>,
    idle_timeout: Duration,
) -> EvictorWait {
    let Some(shared) = state_weak.upgrade() else {
        return EvictorWait::Dropped;
    };
    let evicted = {
        let mut g = shared.lock();
        if g.session.is_none() {
            return EvictorWait::ParkUntilWake;
        }
        let elapsed = g.last_used.elapsed();
        if elapsed < idle_timeout {
            return EvictorWait::Sleep(
                idle_timeout
                    .saturating_sub(elapsed)
                    .max(Duration::from_millis(50)),
            );
        }
        g.session = None;
        g.scratch_detections = Vec::new();
        true
    };
    if evicted {
        crate::sys::memory::trim_working_set_debounced();
    }
    EvictorWait::ParkUntilWake
}

fn validate_bgra_slice(pixels: &[u8], dims: [i32; 3]) -> Result<(), VnCoreError> {
    let [w, h, stride] = dims;
    if w <= 0 || h <= 0 || w > i32::MAX / 4 || i64::from(stride) < i64::from(w) * 4 {
        return Err(VnCoreError::InvalidArg(
            "invalid image dimensions or stride",
        ));
    }
    let req = usize::try_from(i64::from(stride) * i64::from(h))
        .map_err(|_| VnCoreError::InvalidArg("pixel buffer size overflow"))?;
    if pixels.len() < req {
        return Err(VnCoreError::InvalidArg(
            "pixel slice shorter than stride * height",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_gate_orders_idle_and_active_runs() {
        let gate = RunCancelGate::new();
        let mut terminated = false;
        assert!(!gate.cancel(|| terminated = true));
        assert!(!terminated);

        let mut unset_calls = 0usize;
        {
            let guard = gate.begin_run(|| unset_calls += 1);
            assert_eq!(unset_calls, 1);
            assert!(!guard.is_cancelled());
            assert!(gate.cancel(|| terminated = true));
            assert!(terminated);
            assert!(guard.is_cancelled());
        }

        // Next run clears prior cancel and is not prematurely cancelled.
        let guard2 = gate.begin_run(|| unset_calls += 1);
        assert_eq!(unset_calls, 2);
        assert!(!guard2.is_cancelled());
        drop(guard2);
        assert!(!gate.cancel(|| terminated = false));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn session_create_rejects_missing_and_corrupt_models() {
        let missing = Path::new(r"Z:\__vnotch_missing__\yolox_nano.onnx");
        assert!(matches!(
            SmartCropSession::create(missing, None, false),
            Err(VnCoreError::Failure(_))
        ));

        let temp_dir = std::env::temp_dir().join("vnotch_m06_ort_unit");
        let _ = std::fs::create_dir_all(&temp_dir);
        let corrupt = temp_dir.join("corrupt.onnx");
        let _ = std::fs::write(&corrupt, [1u8, 2, 3, 4]);
        assert!(matches!(
            SmartCropSession::create(&corrupt, Some(&temp_dir), false),
            Err(VnCoreError::Failure(_))
        ));
        let _ = std::fs::remove_file(&corrupt);
    }

    fn test_engine() -> SmartCropEngine {
        SmartCropEngine::new(
            1,
            SmartCropEngineConfig {
                model_path: PathBuf::from(r"Z:\__vnotch_missing__\yolox_nano.onnx"),
                runtime_dir: None,
                idle_timeout: Duration::from_secs(5),
                max_cache_entries: 24,
                prefer_dml: false,
            },
        )
    }

    #[test]
    fn cached_crops_and_saliency_do_not_extend_the_inference_lease() {
        let engine = test_engine();
        let pixels = vec![128u8; 160 * 120 * 4];
        let params = CropRequestParams {
            width: 160,
            height: 120,
            stride: 160 * 4,
            target_square_size: 100,
            use_object_detection: true,
            mode: 0,
        };
        let expected = engine
            .crop_bgra32(&pixels, params, (42, None))
            .unwrap()
            .unwrap();
        let idle_since = Instant::now().checked_sub(Duration::from_secs(2)).unwrap();
        engine.state.lock().last_used = idle_since;
        let cached = engine
            .crop_bgra32(&pixels, params, (42, None))
            .unwrap()
            .unwrap();
        assert_eq!(cached, expected);
        assert_eq!(engine.state.lock().last_used, idle_since);
        let _ = engine
            .analyze_bgra32(&pixels, [160, 120, 640], (42, None))
            .unwrap();
        assert_eq!(engine.state.lock().last_used, idle_since);
        let fallback = CropRequestParams {
            use_object_detection: false,
            ..params
        };
        let _ = engine.crop_bgra32(&pixels, fallback, (43, None)).unwrap();
        assert_eq!(engine.state.lock().last_used, idle_since);
    }

    #[test]
    fn engine_analyze_and_crop_work_without_model() {
        let engine = test_engine();
        let sq_px = vec![128u8; 128 * 128 * 4];
        let bounds = engine
            .analyze_bgra32(&sq_px, [128, 128, 128 * 4], (42, None))
            .unwrap();
        assert!(bounds.is_none());

        let rect_px = vec![128u8; 160 * 120 * 4];
        let rect = engine
            .crop_bgra32(
                &rect_px,
                CropRequestParams {
                    width: 160,
                    height: 120,
                    stride: 160 * 4,
                    target_square_size: 100,
                    use_object_detection: false,
                    mode: 0,
                },
                (42, None),
            )
            .unwrap()
            .unwrap();
        assert_eq!((rect.width, rect.height), (100, 100));
        engine.unload(true);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn engine_object_detection_falls_back_when_model_missing() {
        let engine = test_engine();
        let rect_px = vec![128u8; 160 * 120 * 4];
        let rect = engine
            .crop_bgra32(
                &rect_px,
                CropRequestParams {
                    width: 160,
                    height: 120,
                    stride: 160 * 4,
                    target_square_size: 100,
                    use_object_detection: true,
                    mode: 0,
                },
                (42, None),
            )
            .unwrap()
            .unwrap();
        assert_eq!((rect.width, rect.height), (100, 100));
        engine.unload(true);
    }

    #[test]
    fn engine_crop_returns_none_for_small_near_square_or_non_positive_target() {
        let engine = test_engine();
        let cases = [
            (vec![128u8; 48 * 64 * 4], [48, 64, 48 * 4], 48),
            (vec![128u8; 160 * 120 * 4], [160, 120, 160 * 4], 0),
            (vec![128u8; 160 * 120 * 4], [160, 120, 160 * 4], -4),
            (vec![128u8; 128 * 128 * 4], [128, 128, 128 * 4], 96),
        ];
        for (px, [width, height, stride], target_square_size) in cases {
            let params = CropRequestParams {
                width,
                height,
                stride,
                target_square_size,
                use_object_detection: true,
                mode: 0,
            };
            assert!(
                engine
                    .crop_bgra32(&px, params, (7, None))
                    .unwrap()
                    .is_none()
            );
        }
    }
}
