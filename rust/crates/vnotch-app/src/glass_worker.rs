//! At most one pending request and one rendered backdrop. All capture and lens work stays off the UI thread.
use crate::Result;
use crate::glass::gpu::{GpuLens, RetryTimer, WindowGpuOutcome};
use crate::glass::{
    BUFFER_SHRINK_FLOOR_BYTES, CpuLens, Plan, Plate, PlateBufferPool, is_capacity_oversized,
    trim_oversized_vec_tight,
};
use crate::media::report;
use parking_lot::{Condvar, Mutex};
use std::sync::Arc;
use std::time::{Duration, Instant};
use vnotch_core::glass::{CaptureRect, choose_processing_interval_ms};
use vnotch_core::settings::LiquidGlassConfig;
use vnotch_rust::events::EventQueue;
use vnotch_rust::sys::m12::backdrop_composite;
use vnotch_rust::sys::m12::magcap::MagnifierSource;

#[derive(Clone, PartialEq)]
pub struct Request {
    pub plan: Plan,
    pub config: LiquidGlassConfig,
    pub input: super::interaction::LensInput,
    pub interval_ms: f64,
    pub expansion: f64,
    pub invisible_mode: bool,
}

impl Request {
    pub(crate) fn same_render_inputs(&self, other: &Self) -> bool {
        self.plan == other.plan
            && self.config == other.config
            && self.input == other.input
            && self.expansion.to_bits() == other.expansion.to_bits()
            && self.invisible_mode == other.invisible_mode
    }

    // Expansion modulates the light, but must not invalidate every in-flight
    // frame like applying a different material would.
    pub(super) fn lighting(&self) -> LiquidGlassConfig {
        let mut config = self.config.clone();
        let factor = self.expansion;
        config.shadow_opacity += (1.0 - config.shadow_opacity) * factor * 0.35;
        config.specular += (1.0 - config.specular) * factor * 0.15;
        config.fresnel += (1.0 - config.fresnel) * factor * 0.2;
        config.edge_highlight = (config.edge_highlight * (1.0 + factor * 0.5)).clamp(0.0, 1.0);
        config
    }

    fn period(&self, unchanged_ms: i64, work: Duration) -> Duration {
        // Even a static window can start moving without producing a new texture.
        let interval = if unchanged_ms >= 250 {
            self.interval_ms.max(1000.0 / 120.0)
        } else {
            self.interval_ms
        };
        let ms = choose_processing_interval_ms(
            interval,
            work.as_secs_f64() * 1000.0,
            self.config.use_gpu_refraction,
        );
        Duration::from_secs_f64(ms * 0.001)
    }
}

const GLASS_WORKER_STACK_BYTES: usize = 384 * 1024;
const COMPACT_SHRINK_DELAY: Duration = Duration::from_secs(2);
const BACKDROP_FIRST_FRAME_WAIT_MS: i32 = 3;
const BACKDROP_SUBSEQUENT_WAIT_MS: i32 = 1;

const fn backdrop_composite_wait_ms(publication: u64) -> i32 {
    if publication == 0 {
        BACKDROP_FIRST_FRAME_WAIT_MS
    } else {
        BACKDROP_SUBSEQUENT_WAIT_MS
    }
}

pub(crate) struct Pipeline {
    cpu: CpuLens,
    gpu: Option<Box<GpuLens>>,
    pool: Arc<PlateBufferPool>,
    hwnd: isize,
    last: Option<Request>,
    previous_fingerprint: Option<(usize, (u64, u64))>,
}

impl Default for Pipeline {
    fn default() -> Self {
        Self {
            cpu: CpuLens::default(),
            gpu: None,
            pool: Arc::new(PlateBufferPool::default()),
            hwnd: 0,
            last: None,
            previous_fingerprint: None,
        }
    }
}

impl Pipeline {
    fn record_processed(&mut self, request: &Request, fingerprint: (usize, (u64, u64))) {
        self.previous_fingerprint = Some(fingerprint);
        self.last = Some(request.clone());
    }

    fn render_gpu_plate(
        &mut self,
        request: &Request,
        (source, same_pixels): (&[u32], bool),
    ) -> Result<Option<Plate>> {
        if self.gpu.is_none() {
            self.gpu = Some(Box::new(GpuLens::new(self.hwnd)?));
            self.cpu = CpuLens::default();
        }
        let pool = Arc::clone(&self.pool);
        let Some(pixels) = self.gpu.as_mut().ok_or("missing GPU renderer")?.render(
            request,
            (source, same_pixels),
            &pool,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(Plate::from_bgra_pooled(
            (&request.plan, &request.lighting()),
            pixels,
            true,
            Some(pool),
        )?))
    }

    fn render_cpu_plate(&mut self, request: &Request, source: &[u32]) -> Result<Plate> {
        self.gpu = None;
        let lighting = request.lighting();
        let pool = Arc::clone(&self.pool);
        let cpu = &mut self.cpu;
        let plate = vnotch_rust::sys::runtime::with_glass_pool(
            || -> std::result::Result<Plate, String> {
                let bgra = cpu
                    .render_bgra(&request.plan, &request.config, source)
                    .map_err(|e| e.to_string())?;
                Plate::from_bgra_slice_pooled((&request.plan, &lighting), bgra, Some(pool))
                    .map_err(|e| e.to_string())
            },
        )?;
        Ok(plate)
    }

    pub(crate) fn process(&mut self, request: &Request, source: &[u32]) -> Result<Option<Plate>> {
        let fingerprint = (
            source.len(),
            vnotch_rust::simd::glass::frame_hash_128_fast(super::gpu::source_as_le_bytes(source)),
        );
        let same_pixels = self.previous_fingerprint == Some(fingerprint);
        if same_pixels
            && self
                .last
                .as_ref()
                .is_some_and(|p| p.same_render_inputs(request))
        {
            return Ok(None);
        }
        let plate = if request.config.use_gpu_refraction {
            let Some(plate) = self.render_gpu_plate(request, (source, same_pixels))? else {
                if self.last.is_none() {
                    return Err("D3D11 glass submission produced no initial frame".into());
                }
                return Ok(None);
            };
            plate
        } else {
            self.render_cpu_plate(request, source)?
        };
        self.record_processed(request, fingerprint);
        Ok(Some(plate))
    }
}

#[derive(Default)]
struct State {
    request: Option<Request>,
    latest: Option<(Plate, Instant)>,
    generation: u64,
    closing: bool,
}

impl State {
    fn waiting_for_present(&self) -> bool {
        self.latest.is_some() && self.request.as_ref().is_some_and(|req| req.plan.bleed > 0)
    }

    fn same_viewport(&self, next: Option<&Request>) -> bool {
        self.request
            .as_ref()
            .zip(next)
            .is_some_and(|(old, new)| old.plan.same_viewport(&new.plan))
    }

    fn update(&mut self, request: Option<Request>) -> bool {
        if self.request == request {
            return false;
        }
        let same_material =
            self.request
                .as_ref()
                .zip(request.as_ref())
                .is_some_and(|(old, new)| {
                    old.config == new.config && old.plan.same_viewport(&new.plan)
                });
        if !same_material {
            self.generation = self.generation.wrapping_add(1);
            self.latest = None;
        }
        self.request = request;
        true
    }

    fn publish(&mut self, generation: u64, plate: Plate, started: Instant) -> bool {
        if generation != self.generation || self.request.is_none() || self.closing {
            return false;
        }
        self.latest.replace((plate, started)).is_none()
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    events: EventQueue<()>,
}

pub struct Worker(Arc<Shared>);

impl Worker {
    pub fn start(hwnd: isize, wake: u32) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            events: EventQueue::new(1, hwnd, wake),
        });
        let thread = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("preview-glass".into())
            .stack_size(GLASS_WORKER_STACK_BYTES)
            .spawn(move || run(&thread, hwnd))?;
        Ok(Self(shared))
    }

    // Only a viewport/display change or pause invalidates a plate already on screen.
    pub fn update(&self, request: Option<Request>) -> bool {
        let mut state = self.0.state.lock();
        let keep_plate = state.same_viewport(request.as_ref());
        if state.update(request) {
            self.0.changed.notify_one();
        }
        !keep_plate
    }

    pub fn receive(&self) -> Option<(Plate, Instant)> {
        self.0.events.drain_into(&mut Vec::new(), 1);
        let mut state = self.0.state.lock();
        if state.waiting_for_present() {
            self.0.changed.notify_one();
        }
        state.latest.take()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.events.set_target_hwnd(0);
        self.0.state.lock().closing = true;
        self.0.changed.notify_one();
    }
}

// The compositor owns a single process-wide worker. A previous window can
// finish dropping on its background thread while its replacement is starting.
static CAPTURE_USERS: Mutex<usize> = Mutex::new(0);

const MAG_MAX_FAIL_STREAK: u32 = 15;
const MAG_RETRY_SECS: u64 = 3;

#[cfg(test)]
fn bgra_bytes_to_opaque_u32(src: &[u8], out: &mut Vec<u32>) {
    out.clear();
    out.extend(
        src.as_chunks::<4>()
            .0
            .iter()
            .map(|&[b, g, r, _]| u32::from_le_bytes([b, g, r, 0xFF])),
    );
}

fn u32_slice_as_le_bytes_mut(pixels: &mut [u32]) -> &mut [u8] {
    const { assert!(cfg!(target_endian = "little")) };
    let byte_len = pixels.len().saturating_mul(std::mem::size_of::<u32>());
    // SAFETY: `pixels` is an exclusively borrowed `[u32]` on little-endian Windows, `u8` has
    // alignment 1, and every written byte pattern forms valid `u32` values.
    unsafe { std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), byte_len) }
}

fn set_opaque_alpha_in_place(pixels: &mut [u32]) {
    for px in pixels {
        *px |= 0xFF00_0000;
    }
}

#[derive(Default)]
struct MagnifierCapture {
    source: Option<Arc<MagnifierSource>>,
    ready: bool,
    fail_streak: u32,
    retry_at: Option<Instant>,
}

impl MagnifierCapture {
    fn stop(&mut self) {
        self.ready = false;
        if let Some(mag) = self.source.take()
            && !mag.stop()
        {
            report(format_args!("Liquid Glass magnifier is still stopping"));
        }
    }

    fn record_miss(&mut self) {
        self.fail_streak = self.fail_streak.saturating_add(1);
        if self.fail_streak >= MAG_MAX_FAIL_STREAK {
            self.ready = false;
            self.retry_at = Some(Instant::now() + Duration::from_secs(MAG_RETRY_SECS));
        }
    }

    fn ensure_ready(&mut self, hwnd: isize, rect: CaptureRect) -> bool {
        if self.ready {
            return true;
        }
        if hwnd == 0
            || self
                .retry_at
                .is_some_and(|deadline| Instant::now() < deadline)
        {
            return false;
        }
        if let Some(mag) = &self.source {
            if mag.has_usable_frame_for(rect) {
                self.ready = true;
                self.fail_streak = 0;
                self.retry_at = None;
                return true;
            }
            self.retry_at = Some(Instant::now() + Duration::from_secs(MAG_RETRY_SECS));
            return false;
        }
        let mag = Arc::new(MagnifierSource::new());
        if mag.start(hwnd).0 {
            self.source = Some(mag);
            self.ready = true;
            self.fail_streak = 0;
            self.retry_at = None;
            true
        } else {
            self.retry_at = Some(Instant::now() + Duration::from_secs(MAG_RETRY_SECS));
            false
        }
    }

    fn capture_into(
        &mut self,
        hwnd: isize,
        (x, y, w, h): (i32, i32, i32, i32),
        out: &mut Vec<u32>,
        wait: bool,
    ) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let rect = CaptureRect {
            left: x,
            top: y,
            right: x.saturating_add(w),
            bottom: y.saturating_add(h),
        };
        if !self.ensure_ready(hwnd, rect) {
            return false;
        }
        let Ok(pixel_count) = usize::try_from(i64::from(w) * i64::from(h)) else {
            return false;
        };
        out.resize(pixel_count, 0);
        let captured = self.source.as_ref().is_some_and(|mag| {
            let dst = u32_slice_as_le_bytes_mut(&mut out[..pixel_count]);
            if wait {
                mag.capture_into(rect, dst)
            } else {
                mag.try_capture_into(rect, dst)
            }
        });
        if captured {
            set_opaque_alpha_in_place(&mut out[..pixel_count]);
            self.fail_streak = 0;
            true
        } else {
            self.record_miss();
            false
        }
    }
}

struct Capture {
    pipeline: Pipeline,
    mag: MagnifierCapture,
    pixels: Vec<u32>,
    captured_source: Option<(i32, i32, i32, i32)>,
    backdrop_misses: u8,
    compositor_retry: Option<Instant>,
    publication: u64,
    retry_gpu: Option<Instant>,
    retry_gpu_secs: u64,
    cpu_source_active: bool,
    compact_shrink_since: Option<Instant>,
}

fn next_gpu_retry_secs(current: u64) -> u64 {
    current.max(5).saturating_mul(2).min(60)
}

impl Capture {
    fn new(hwnd: isize) -> Self {
        *CAPTURE_USERS.lock() += 1;
        Self {
            pipeline: Pipeline {
                hwnd,
                ..Pipeline::default()
            },
            mag: MagnifierCapture::default(),
            pixels: Vec::new(),
            captured_source: None,
            backdrop_misses: 0,
            compositor_retry: None,
            publication: 0,
            retry_gpu: None,
            retry_gpu_secs: 5,
            cpu_source_active: false,
            compact_shrink_since: None,
        }
    }

    fn gpu_backed_off(&self) -> bool {
        self.retry_gpu
            .is_some_and(|deadline| Instant::now() < deadline)
    }

    fn note_gpu_success(&mut self) {
        self.retry_gpu = None;
        self.retry_gpu_secs = 5;
    }

    fn note_gpu_failure(&mut self, error: &dyn std::fmt::Display) {
        report(format_args!(
            "Liquid Glass GPU unavailable, using CPU: {error}"
        ));
        self.pipeline.gpu = None;
        self.pipeline.last = None;
        let delay = self.retry_gpu_secs.clamp(5, 60);
        self.retry_gpu = Some(Instant::now() + Duration::from_secs(delay));
        self.retry_gpu_secs = next_gpu_retry_secs(delay);
    }

    fn ensure_gpu(&mut self) -> Result<&mut GpuLens> {
        if self.pipeline.gpu.is_none() {
            self.pipeline.gpu = Some(Box::new(GpuLens::new(self.pipeline.hwnd)?));
            self.pipeline.cpu = CpuLens::default();
        }
        self.pipeline
            .gpu
            .as_deref_mut()
            .ok_or_else(|| "missing GPU renderer".into())
    }

    fn finish_gpu_direct_plate(
        &mut self,
        request: &Request,
        pixels: Vec<u8>,
        pool: Arc<PlateBufferPool>,
    ) -> Result<Option<Plate>> {
        let plate = Plate::from_bgra_pooled(
            (&request.plan, &request.lighting()),
            pixels,
            true,
            Some(pool),
        )?;
        self.note_gpu_success();
        self.cpu_source_active = false;
        self.publication = 0;
        self.pipeline.previous_fingerprint = None;
        self.pipeline.last = Some(request.clone());
        Ok(Some(plate))
    }

    fn unchanged_gpu_frame(&mut self) -> Option<Result<Option<Plate>>> {
        // A pending first capture and an unchanged desktop both return S_FALSE.
        // A plate uploaded from fallback pixels cannot confirm direct capture is ready.
        if self.pipeline.previous_fingerprint.is_some() {
            return None;
        }
        self.pipeline.last.as_ref()?;
        self.note_gpu_success();
        self.cpu_source_active = false;
        self.publication = 0;
        Some(Ok(None))
    }

    fn try_gpu_desktop(&mut self, request: &Request) -> Option<Result<Option<Plate>>> {
        if self.gpu_backed_off() {
            return None;
        }
        let force = !self
            .pipeline
            .last
            .as_ref()
            .is_some_and(|prev| prev.same_render_inputs(request));
        let pool = Arc::clone(&self.pipeline.pool);
        match self
            .ensure_gpu()
            .and_then(|gpu| gpu.render_desktop(request, force, &pool))
        {
            Ok(Some(pixels)) => Some(self.finish_gpu_direct_plate(request, pixels, pool)),
            Ok(None) => self.unchanged_gpu_frame(),
            Err(error) => {
                self.note_gpu_failure(&error);
                None
            }
        }
    }

    fn try_gpu_windows(&mut self, request: &Request) -> Option<Result<Option<Plate>>> {
        if self.gpu_backed_off() {
            return None;
        }
        let force = !self
            .pipeline
            .last
            .as_ref()
            .is_some_and(|prev| prev.same_render_inputs(request));
        let pool = Arc::clone(&self.pipeline.pool);
        match self
            .ensure_gpu()
            .and_then(|gpu| gpu.render_windows(request, force, &pool))
        {
            Ok(WindowGpuOutcome::Ready(pixels)) => {
                Some(self.finish_gpu_direct_plate(request, pixels, pool))
            }
            Ok(WindowGpuOutcome::Unchanged) => self.unchanged_gpu_frame(),
            Ok(WindowGpuOutcome::Unsupported) => None,
            Err(error) => {
                self.note_gpu_failure(&error);
                None
            }
        }
    }

    fn try_gpu(&mut self, request: &Request) -> Option<Result<Option<Plate>>> {
        if self.gpu_backed_off() {
            return None;
        }
        match self.pipeline.process(request, &self.pixels) {
            Ok(result) => {
                self.note_gpu_success();
                Some(Ok(result))
            }
            Err(error) => {
                self.note_gpu_failure(&error);
                None
            }
        }
    }

    fn process(&mut self, request: &Request) -> Result<Option<Plate>> {
        if !request.config.use_gpu_refraction {
            self.note_gpu_success();
            return self.pipeline.process(request, &self.pixels);
        }
        if let Some(result) = self.try_gpu(request) {
            return result;
        }
        // Both lenses sample the same physical coordinates. GPU capture includes
        // an extra sampling margin, so this frame can be reused on device loss.
        let mut fallback = request.clone();
        fallback.config.use_gpu_refraction = false;
        // CPU gather returns only the visible crop even when the original
        // GPU request reserved an animation border in the same capture.
        fallback.plan.bleed = 0;
        fallback.input = super::interaction::LensInput::SHADER_DEFAULTS;
        self.pipeline.process(&fallback, &self.pixels)
    }

    fn can_reuse_static(&self, request: &Request, expected: usize) -> bool {
        self.publication != 0
            && self.captured_source == Some(request.plan.source)
            && self.pixels.len() == expected
            && !self
                .pipeline
                .last
                .as_ref()
                .is_some_and(|prev| prev.same_render_inputs(request))
    }

    fn try_gpu_direct(&mut self, request: &Request) -> Option<Result<Option<Plate>>> {
        if !request.config.use_gpu_refraction {
            return None;
        }
        if request.invisible_mode {
            self.try_gpu_desktop(request)
        } else {
            self.try_gpu_windows(request)
        }
    }

    fn has_oversized_buffers(&self, request: &Request) -> bool {
        let (out_w, out_h) = request.plan.output_size();
        let out_bytes = usize::try_from(out_w.max(0))
            .unwrap_or(0)
            .saturating_mul(usize::try_from(out_h.max(0)).unwrap_or(0))
            .saturating_mul(4);
        let src_pixels = if self.cpu_source_active {
            request.plan.source_pixels().unwrap_or(0)
        } else {
            0
        };
        let capture_oversized = if self.cpu_source_active {
            is_capacity_oversized::<u32>(
                self.pixels.capacity(),
                src_pixels,
                BUFFER_SHRINK_FLOOR_BYTES,
            )
        } else {
            self.pixels.capacity() > 0
        };
        capture_oversized
            || self.pipeline.cpu.has_oversized_buffers()
            || self.pipeline.pool.has_oversized_buffers(out_bytes)
            || self
                .pipeline
                .gpu
                .as_ref()
                .is_some_and(|gpu| gpu.has_oversized_staging(out_w, out_h))
    }

    fn shrink_oversized_buffers(&mut self, request: &Request) {
        let (out_w, out_h) = request.plan.output_size();
        let out_bytes = usize::try_from(out_w.max(0))
            .unwrap_or(0)
            .saturating_mul(usize::try_from(out_h.max(0)).unwrap_or(0))
            .saturating_mul(4);
        if self.cpu_source_active {
            if let Ok(src_pixels) = request.plan.source_pixels() {
                self.pixels.truncate(src_pixels);
            }
            trim_oversized_vec_tight(&mut self.pixels, BUFFER_SHRINK_FLOOR_BYTES);
        } else if self.pixels.capacity() > 0 {
            self.pixels.clear();
            self.pixels.shrink_to_fit();
            self.captured_source = None;
        }
        self.pipeline.cpu.shrink_oversized();
        self.pipeline.pool.shrink_oversized(out_bytes);
        if let Some(gpu) = self.pipeline.gpu.as_deref_mut() {
            gpu.trim_staging_for_crop(out_w, out_h);
        }
    }

    fn maybe_shrink_compact(&mut self, request: &Request, now: Instant) {
        if self.has_oversized_buffers(request) {
            let since = *self.compact_shrink_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= COMPACT_SHRINK_DELAY {
                self.shrink_oversized_buffers(request);
                self.compact_shrink_since = None;
            }
        } else {
            self.compact_shrink_since = None;
        }
    }

    fn render(&mut self, request: &Request) -> Result<Option<Plate>> {
        let result = self.render_inner(request);
        self.maybe_shrink_compact(request, Instant::now());
        result
    }

    fn allow_magnifier_capture(&self, request: &Request) -> bool {
        !request.invisible_mode
            && (!request.config.use_gpu_refraction
                || self.gpu_backed_off()
                || self.backdrop_misses >= 3)
    }

    fn record_backdrop_result(&mut self, ready: bool) {
        self.backdrop_misses = if ready {
            self.compositor_retry = None;
            0
        } else {
            self.backdrop_misses.saturating_add(1)
        };
    }

    fn defer_compositor(&mut self, now: Instant) {
        self.compositor_retry = Some(now + Duration::from_millis(16));
    }

    fn prefer_magnifier(&self, request: &Request, now: Instant) -> bool {
        !request.invisible_mode
            && (!request.config.use_gpu_refraction
                || self.gpu_backed_off()
                || self.compositor_retry.is_some_and(|deadline| now < deadline))
    }

    fn render_inner(&mut self, request: &Request) -> Result<Option<Plate>> {
        if let Some(result) = self.try_gpu_direct(request) {
            if result.is_ok() {
                self.record_backdrop_result(true);
            }
            return result;
        }
        let expected = request.plan.source_pixels()?;
        self.cpu_source_active = true;
        if self.pixels.len() != expected {
            self.captured_source = None;
            self.pixels.resize(expected, 0);
        }
        let prefer_mag = self.prefer_magnifier(request, Instant::now());
        let wait_for_mag = !request.config.use_gpu_refraction || self.gpu_backed_off();
        if prefer_mag
            && self.mag.capture_into(
                self.pipeline.hwnd,
                request.plan.source,
                &mut self.pixels,
                wait_for_mag,
            )
        {
            self.captured_source = None;
            if wait_for_mag {
                self.publication = 0;
            }
            return self.process(request);
        }
        let previous = self.publication;
        let cached = previous != 0 && self.captured_source == Some(request.plan.source);
        let backdrop = backdrop_composite::refresh_frame(
            request.plan.source,
            &mut self.pixels,
            &mut self.publication,
            backdrop_composite_wait_ms(previous),
            cached,
        );
        self.record_backdrop_result(backdrop == Some(true));
        if cached
            && backdrop == Some(true)
            && self.publication == previous
            && !self.can_reuse_static(request, expected)
        {
            return Ok(None);
        }
        // Recheck the compositor periodically while Magnifier supplies usable frames.
        if !prefer_mag
            && self.allow_magnifier_capture(request)
            && self.mag.capture_into(
                self.pipeline.hwnd,
                request.plan.source,
                &mut self.pixels,
                false,
            )
        {
            self.defer_compositor(Instant::now());
            self.captured_source = None;
            return self.process(request);
        }
        match backdrop {
            Some(true) => {
                self.captured_source = Some(request.plan.source);
                self.process(request)
            }
            Some(false) if self.can_reuse_static(request, expected) => self.process(request),
            Some(false) => Ok(None),
            None => Err("glass backdrop compositor unavailable".into()),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.pipeline.pool.clear();
        self.mag.stop();
        let last = {
            let mut users = CAPTURE_USERS.lock();
            *users -= 1;
            *users == 0
        };
        if last {
            backdrop_composite::shutdown_if(|| *CAPTURE_USERS.lock() == 0);
        }
    }
}

struct Cadence {
    timer: RetryTimer,
    deadline: Option<Instant>,
    last_change: Instant,
    failed: bool,
}

impl Cadence {
    fn rendered(
        &mut self,
        shared: &Shared,
        (generation, started): (u64, Instant),
        result: Result<Option<Plate>>,
    ) {
        match result {
            Ok(Some(plate)) => {
                self.last_change = Instant::now();
                self.failed = false;
                if shared.state.lock().publish(generation, plate, started)
                    && let Err(error) = shared.events.push(())
                {
                    report(format_args!("Glass wake: {error}"));
                }
            }
            Ok(None) => self.failed = false,
            Err(error) => {
                if !self.failed {
                    report(format_args!("Render glass: {error}"));
                }
                self.failed = true;
            }
        }
    }

    fn wait(&mut self, shared: &Shared, request: &Request, start: Instant, gpu: Option<&GpuLens>) {
        let unchanged = i64::try_from(self.last_change.elapsed().as_millis()).unwrap_or(i64::MAX);
        let period = if self.failed {
            Duration::from_millis(250)
        } else {
            request.period(unchanged, start.elapsed())
        };
        let mut state = shared.state.lock();
        if state.closing || state.request.as_ref() != Some(request) {
            self.deadline = None;
            return;
        }
        if gpu.is_some() && period <= Duration::from_secs_f64(1.0 / 120.0) {
            // Carry wake-up jitter forward without accumulating missed frames.
            let due = self.deadline.unwrap_or(start).min(start) + period;
            drop(state);
            let now = Instant::now();
            self.deadline = Some(due.max(now));
            // Only the idle extension is interruptible. Continuous WGC callbacks
            // must not bypass a user's configured frame limit.
            let active = Duration::from_secs_f64(request.interval_ms / 1000.0);
            if period > active && !request.invisible_mode {
                self.timer
                    .wait((start + active).saturating_duration_since(now));
                self.timer
                    .wait_for_capture(due.saturating_duration_since(Instant::now()), gpu);
            } else {
                self.timer.wait(due.saturating_duration_since(now));
            }
        } else {
            self.deadline = None;
            shared
                .changed
                .wait_for(&mut state, period.saturating_sub(start.elapsed()));
        }
    }
}

fn reset_capture(capture: &mut Option<Capture>, paused: bool) {
    if paused {
        drop(capture.take());
    } else if let Some(current) = capture {
        current.pipeline.last = None;
    }
}

const BACKEND_GRACE: Duration = Duration::from_secs(2);

// Initializing the native runtimes per toggle accumulates driver handles.
// Keep at most one of each per worker, with capture stopped and frames released.
#[derive(Default)]
struct IdleBackends {
    parked_at: Option<Instant>,
    gpu: Option<Box<GpuLens>>,
    mag: Option<Arc<MagnifierSource>>,
}

impl IdleBackends {
    fn wait_for_resume(&mut self, shared: &Shared, mut state: parking_lot::MutexGuard<'_, State>) {
        if self.mag.is_none() && self.gpu.is_none() {
            shared.changed.wait(&mut state);
        } else if shared
            .changed
            .wait_for(&mut state, BACKEND_GRACE)
            .timed_out()
        {
            // Stop the STA pump outside the state lock so UI updates never wait for it.
            drop(state);
            *self = Self::default();
        }
    }

    fn park(&mut self, capture: &mut Capture) {
        self.parked_at = Some(Instant::now());
        if let Some(mut gpu) = capture.pipeline.gpu.take() {
            gpu.pause();
            self.gpu = Some(gpu);
        }
        if let Some(mag) = capture.mag.source.take() {
            mag.set_capture_enabled(false);
            self.mag = Some(mag);
        }
    }

    fn resume(&mut self, capture: &mut Capture, request: &Request) {
        if self
            .parked_at
            .is_some_and(|at| at.elapsed() >= BACKEND_GRACE)
        {
            *self = Self::default();
        }
        if !request.config.use_gpu_refraction
            && let Some(mut gpu) = capture.pipeline.gpu.take()
        {
            gpu.pause();
            self.gpu = Some(gpu);
            self.parked_at = Some(Instant::now());
        }
        if !capture.allow_magnifier_capture(request)
            && let Some(mag) = capture.mag.source.take()
        {
            mag.set_capture_enabled(false);
            capture.mag = MagnifierCapture::default();
            self.mag = Some(mag);
            self.parked_at = Some(Instant::now());
        }
        if request.config.use_gpu_refraction && capture.pipeline.gpu.is_none() {
            capture.pipeline.gpu = self.gpu.take();
        }
        if capture.allow_magnifier_capture(request)
            && capture.mag.source.is_none()
            && let Some(mag) = self.mag.take()
        {
            mag.set_capture_enabled(true);
            capture.mag.ready = true;
            capture.mag.source = Some(mag);
        }
    }
}

impl Drop for IdleBackends {
    fn drop(&mut self) {
        if let Some(mag) = self.mag.take()
            && !mag.stop()
        {
            report(format_args!("Liquid Glass magnifier is still stopping"));
        }
    }
}

fn run(shared: &Shared, hwnd: isize) {
    let mut idle = IdleBackends::default();
    let mut capture: Option<Capture> = None;
    let mut active_generation = 0;
    let mut cadence = Cadence {
        timer: RetryTimer::Uninit,
        deadline: None,
        last_change: Instant::now(),
        failed: false,
    };
    loop {
        let mut state = shared.state.lock();
        while !state.closing && state.waiting_for_present() {
            shared.changed.wait(&mut state);
        }
        if state.closing {
            return;
        }
        if active_generation != state.generation {
            active_generation = state.generation;
            let paused = state.request.is_none();
            drop(state);
            if paused && let Some(current) = &mut capture {
                idle.park(current);
            }
            reset_capture(&mut capture, paused);
            continue;
        }
        let Some(request) = state.request.clone() else {
            idle.wait_for_resume(shared, state);
            continue;
        };
        drop(state);
        let start = Instant::now();
        let current = capture.get_or_insert_with(|| Capture::new(hwnd));
        idle.resume(current, &request);
        let result = current.render(&request);
        cadence.rendered(shared, (active_generation, start), result);
        cadence.wait(shared, &request, start, current.pipeline.gpu.as_deref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layout;
    use crate::motion::MainView;

    fn request() -> Result<Request> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: false,
        })?;
        let frame = view.frame(0.0);
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            ..Default::default()
        };
        let plan = Plan::new(
            &frame,
            &config,
            crate::glass::Placement {
                scale: 1.0,
                center: (960, 0),
                desktop: (0, 0, 1920, 1080),
                island: false,
            },
        )?;
        Ok(Request {
            plan,
            config,
            interval_ms: 1000.0 / 60.0,
            expansion: 0.0,
            input: super::super::interaction::LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        })
    }

    mod live {
        use super::*;
        use std::io::Write;
        use windows_sys::Win32::System::Threading::{
            GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
            WS_POPUP,
        };
        pub(super) fn sample(phase: &str, cycle: usize) -> Result<(i32, u32, i32)> {
            // SAFETY: current-process pseudo handle, counters have no output pointers.
            let (process, gdi, user) = unsafe {
                let process = GetCurrentProcess();
                (
                    process,
                    GetGuiResources(process, GR_GDIOBJECTS),
                    GetGuiResources(process, GR_USEROBJECTS),
                )
            };
            let memory =
                vnotch_rust::sys::m04::win32_misc::get_process_memory_info(process as i64)?;
            let (threads, handles) =
                vnotch_rust::sys::m03::perf::sample_thread_and_handle_counts(1, &mut 0, &mut 0, 1)?;
            writeln!(
                std::io::stdout().lock(),
                "GLASS {phase} {cycle} {} {} {gdi} {user} {threads} {handles}",
                memory.WorkingSetSize / 1024,
                memory.PrivateUsage / 1024
            )?;
            Ok((handles, gdi, threads))
        }
        fn pump() {
            let mut msg = MSG::default();
            // SAFETY: Dispatch messages on the test window's owning thread.
            unsafe {
                while PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&raw const msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        pub(super) struct Window(pub(super) isize);
        impl Drop for Window {
            fn drop(&mut self) {
                // SAFETY: Owned hidden test window on its creation thread.
                unsafe {
                    DestroyWindow(self.0 as _);
                }
            }
        }

        pub(super) fn window() -> Result<Window> {
            let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
            // SAFETY: NUL-terminated system class and no borrowed user data.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    64,
                    32,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            if hwnd.is_null() {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(Window(hwnd as isize))
        }

        pub(super) fn toggle(
            worker: &Worker,
            req: &Request,
            phase: &str,
            cycle: usize,
        ) -> Result<()> {
            worker.update(Some(req.clone()));
            let start = Instant::now();
            while worker.receive().is_none() {
                assert!(
                    start.elapsed() < Duration::from_secs(6),
                    "{phase} cycle {cycle} failed to render"
                );
                pump();
            }
            sample(phase, cycle)?;
            worker.update(None);
            while *CAPTURE_USERS.lock() != 0 {
                assert!(
                    start.elapsed() < Duration::from_secs(9),
                    "capture retained after pause"
                );
                pump();
            }
            Ok(())
        }
    }

    // Requires an unlocked Windows desktop and exclusive use of the process counters.
    #[test]
    #[ignore = "live DWM capture; run in isolation with --ignored --nocapture"]
    fn live_glass_toggle_resources() -> Result<()> {
        let window = live::window()?;
        let worker = Worker::start(window.0, 0x8001)?;
        let mut req = request()?;
        live::sample("start", 0)?;
        for (phase, gpu, invisible) in [
            ("gpu", true, false),
            ("cpu", false, false),
            ("composite", false, true),
        ] {
            req.config.use_gpu_refraction = gpu;
            req.invisible_mode = invisible;
            let mut baseline = (0, 0, 0);
            for cycle in 1..=40 {
                live::toggle(&worker, &req, phase, cycle)?;
                if cycle % 10 == 0 {
                    std::thread::sleep(Duration::from_millis(900));
                }
                let counts = live::sample("off", cycle)?;
                if cycle == 10 {
                    baseline = counts;
                }
                if cycle == 40 {
                    assert!(
                        counts.0 <= baseline.0 + 24
                            && counts.1 <= baseline.1 + 4
                            && counts.2 <= baseline.2 + 6,
                        "{phase} (handles, GDI, threads) grew from {baseline:?} to {counts:?}"
                    );
                }
            }
            std::thread::sleep(Duration::from_secs(4));
            live::sample("idle", 40)?;
        }
        drop(worker);
        drop(window);
        std::thread::sleep(Duration::from_secs(4));
        live::sample("end", 120)?;
        Ok(())
    }

    #[test]
    fn switching_displays_drops_in_flight_frames_but_resizing_keeps_them() -> Result<()> {
        let mut request = request()?;
        let mut state = State::default();
        state.update(Some(request.clone()));
        let generation = state.generation;
        request.plan.extent.0 += 240.0;
        request.plan.origin.0 -= 120.0;
        state.update(Some(request.clone()));
        assert_eq!(state.generation, generation);
        request.plan.origin.0 -= 1920.0;
        state.update(Some(request));
        assert_ne!(state.generation, generation);
        Ok(())
    }

    #[test]
    fn pending_gpu_capture_needs_a_backdrop_until_the_first_plate() -> Result<()> {
        let request = request()?;
        let mut capture = Capture::new(0);
        assert!(capture.unchanged_gpu_frame().is_none());
        capture.pixels = vec![0xff44_6688; request.plan.source_pixels()?];
        assert!(capture.process(&request)?.is_some());
        assert!(capture.unchanged_gpu_frame().is_none());
        capture.pipeline.previous_fingerprint = None;
        assert!(matches!(capture.unchanged_gpu_frame(), Some(Ok(None))));
        let mut active = Some(capture);
        reset_capture(&mut active, false);
        let capture = active.as_mut().ok_or("capture lost after material reset")?;
        assert!(capture.unchanged_gpu_frame().is_none());
        Ok(())
    }

    #[test]
    fn device_loss_during_morph_uses_the_visible_cpu_crop() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: true,
            widget: false,
        })?;
        let mut frame = view.frame(0.0);
        frame.morphing = true;
        let mut request = request()?;
        request.config.use_gpu_refraction = true;
        request.plan = Plan::new(
            &frame,
            &request.config,
            crate::glass::Placement {
                scale: 1.25,
                center: (-960, -120),
                desktop: (-1920, -120, 3840, 1200),
                island: true,
            },
        )?;
        assert!(request.plan.bleed > 0);
        let mut capture = Capture::new(0);
        capture.retry_gpu = Some(Instant::now() + Duration::from_secs(5));
        capture.pixels = vec![0xff44_6688; request.plan.source_pixels()?];
        let plate = capture.process(&request)?.ok_or("missing fallback plate")?;
        assert_eq!(
            plate.pixels.dimensions(),
            super::super::pixel_bounds(request.plan.extent)
        );
        assert!(capture.process(&request)?.is_none());
        assert!(request.config.use_gpu_refraction);
        assert!(request.plan.bleed > 0);
        Ok(())
    }

    #[test]
    fn source_dedupe_includes_geometry_and_material_settings() -> Result<()> {
        let mut request = request()?;
        let mut pipeline = Pipeline::default();
        let mut source = vec![0xffac_1d02; request.plan.source_pixels()?];
        assert!(pipeline.process(&request, &source)?.is_some());
        assert!(pipeline.process(&request, &source)?.is_none());
        request.config.blur_amount = 0.7;
        assert!(pipeline.process(&request, &source)?.is_some());
        request.plan.source.0 += 1;
        assert!(pipeline.process(&request, &source)?.is_some());
        source[0] ^= 1;
        assert!(pipeline.process(&request, &source)?.is_some());
        assert!(pipeline.process(&request, &source)?.is_none());
        Ok(())
    }

    #[test]
    fn morph_waits_for_the_ui_to_consume_the_pending_plate() -> Result<()> {
        let mut req = request()?;
        let source = vec![0xff44_6688; req.plan.source_pixels()?];
        let plate = Pipeline::default()
            .process(&req, &source)?
            .ok_or("missing plate")?;
        req.plan.bleed = 1;
        let mut state = State::default();
        state.update(Some(req.clone()));
        assert!(!state.waiting_for_present());
        assert!(state.publish(state.generation, plate, Instant::now()));
        req.plan.extent.1 += 1.0;
        state.update(Some(req.clone()));
        assert!(state.waiting_for_present());
        req.plan.bleed = 0;
        state.update(Some(req));
        assert!(!state.waiting_for_present());
        Ok(())
    }

    #[test]
    fn late_frames_cannot_reappear_on_resume() -> Result<()> {
        let mut pipeline = Pipeline::default();
        let request = request()?;
        let source = vec![0xffac_1d02; request.plan.source_pixels()?];
        let plate = pipeline
            .process(&request, &source)?
            .ok_or("first glass frame")?;
        let mut state = State::default();
        state.update(Some(request.clone()));
        let generation = state.generation;
        state.update(None);
        state.update(Some(request));
        assert!(!state.publish(generation, plate, Instant::now()));
        assert!(state.latest.is_none());
        Ok(())
    }

    #[test]
    fn expansion_changes_lighting_without_starving_the_presenter() -> Result<()> {
        let mut request = request()?;
        let mut state = State::default();
        state.update(Some(request.clone()));
        let generation = state.generation;
        request.expansion = 0.5;
        assert!(request.lighting().shadow_opacity > request.config.shadow_opacity);
        assert!(state.update(Some(request)));
        assert_eq!(state.generation, generation);
        Ok(())
    }

    #[test]
    fn changing_pointer_state_preserves_in_flight_frames_and_coalesces_moves() -> Result<()> {
        let mut request = request()?;
        request.config.use_gpu_refraction = true;
        let mut state = State::default();
        state.update(Some(request.clone()));
        let generation = state.generation;
        request.input.active = 0.25;
        assert!(state.update(Some(request.clone())));
        request.input.press = 0.7;
        assert!(state.update(Some(request.clone())));
        assert!(!state.update(Some(request)));
        assert_eq!(state.generation, generation);
        Ok(())
    }

    #[test]
    fn changing_a_preset_rejects_results_from_the_cancelled_material() -> Result<()> {
        let mut pipeline = Pipeline::default();
        let mut request = request()?;
        let source = vec![0xff44_6688; request.plan.source_pixels()?];
        let mut state = State::default();
        state.update(Some(request.clone()));
        let generation = state.generation;
        let old = pipeline.process(&request, &source)?.ok_or("first plate")?;
        request.config.blur_amount = 0.5;
        state.update(Some(request));
        assert!(!state.publish(generation, old, Instant::now()));
        assert!(state.latest.is_none());
        Ok(())
    }

    #[test]
    fn active_gpu_uses_the_high_refresh_period_without_cpu_padding() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        for fps in [240.0, 360.0, 550.0] {
            req.interval_ms = 1000.0 / fps;
            let period = Duration::from_secs_f64(1.0 / fps);
            assert_eq!(req.period(0, period), period);
            assert!(req.period(400, period) <= Duration::from_millis(9));
        }
        Ok(())
    }

    #[test]
    fn idle_capture_detects_motion_within_one_poll_even_after_long_pauses() -> Result<()> {
        let req = request()?;
        for idle_ms in [400, 1500, 5000, 60_000] {
            assert_eq!(
                req.period(idle_ms, Duration::ZERO),
                Duration::from_nanos(16_666_667)
            );
        }
        assert!(req.period(0, Duration::from_millis(32)) >= Duration::from_millis(40));
        Ok(())
    }

    #[test]
    fn static_desktop_reprocesses_when_request_changes() -> Result<()> {
        let mut req = request()?;
        let expected = req.plan.source_pixels()?;
        let mut capture = Capture::new(0);
        capture.publication = 1;
        capture.captured_source = Some(req.plan.source);
        capture.pixels = vec![0xff44_6688; expected];
        assert!(capture.can_reuse_static(&req, expected));
        assert!(capture.process(&req)?.is_some());
        assert!(!capture.can_reuse_static(&req, expected));
        req.expansion = 0.5;
        assert!(capture.can_reuse_static(&req, expected));
        assert!(capture.process(&req)?.is_some());
        Ok(())
    }

    #[test]
    fn gpu_retry_backoff_doubles_up_to_sixty_seconds() {
        let mut secs = 5;
        let mut schedule = Vec::new();
        for _ in 0..6 {
            schedule.push(secs);
            secs = next_gpu_retry_secs(secs);
        }
        assert_eq!(schedule, [5, 10, 20, 40, 60, 60]);
    }

    #[test]
    fn worker_update_keeps_plate_across_material_edits_on_same_viewport() -> Result<()> {
        let mut req = request()?;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            events: EventQueue::new(1, 0, 0),
        });
        let worker = Worker(shared);
        assert!(worker.update(Some(req.clone())));
        req.config.blur_amount = 0.65;
        assert!(!worker.update(Some(req.clone())));
        req.plan.origin.0 -= 1920.0;
        assert!(worker.update(Some(req)));
        assert!(worker.update(None));
        Ok(())
    }

    #[test]
    fn magnifier_bytes_pack_opaque_u32_and_backoff_after_repeated_misses() {
        let bytes = [0x11_u8, 0x22, 0x33, 0x00, 0xAA, 0xBB, 0xCC, 0x40];
        let mut out = Vec::new();
        bgra_bytes_to_opaque_u32(&bytes, &mut out);
        assert_eq!(out, [0xFF33_2211, 0xFFCC_BBAA]);
        let mut inplace = vec![0u32; 2];
        u32_slice_as_le_bytes_mut(&mut inplace).copy_from_slice(&bytes);
        set_opaque_alpha_in_place(&mut inplace);
        assert_eq!(inplace, out);

        let mut mag = MagnifierCapture {
            ready: true,
            ..MagnifierCapture::default()
        };
        for _ in 0..MAG_MAX_FAIL_STREAK - 1 {
            mag.record_miss();
            assert!(mag.ready);
        }
        mag.record_miss();
        assert!(!mag.ready);
        assert!(mag.retry_at.is_some());
    }

    #[test]
    fn same_render_inputs_ignores_interval_but_detects_material_and_expansion() -> Result<()> {
        let base = request()?;
        let mut same = base.clone();
        same.interval_ms = 1000.0 / 144.0;
        assert!(base.same_render_inputs(&same));

        let mut expanded = base.clone();
        expanded.expansion = 0.25;
        assert!(!base.same_render_inputs(&expanded));

        let mut opacity = base.clone();
        opacity.config.opacity = 0.6;
        assert!(!base.same_render_inputs(&opacity));

        let mut invisible = base.clone();
        invisible.invisible_mode = true;
        assert!(!base.same_render_inputs(&invisible));
        Ok(())
    }

    #[test]
    fn pipeline_recycles_plate_buffers_and_capture_shrinks_after_sustained_compact() -> Result<()> {
        let mut view = MainView::new(Layout {
            island: false,
            widget: false,
        })?;
        let config = LiquidGlassConfig {
            use_gpu_refraction: false,
            ..Default::default()
        };
        let placement = crate::glass::Placement {
            scale: 1.5,
            center: (960, 0),
            desktop: (0, 0, 2560, 1440),
            island: false,
        };
        let mut expanded_frame = view.frame(0.0);
        (expanded_frame.width, expanded_frame.height) = (640.0, 360.0);
        let expanded_req = Request {
            plan: Plan::new(&expanded_frame, &config, placement)?,
            config: config.clone(),
            interval_ms: 1000.0 / 60.0,
            expansion: 1.0,
            input: super::super::interaction::LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        };
        let compact_req = Request {
            plan: Plan::new(&view.frame(0.0), &config, placement)?,
            config,
            interval_ms: 1000.0 / 60.0,
            expansion: 0.0,
            input: super::super::interaction::LensInput::SHADER_DEFAULTS,
            invisible_mode: false,
        };

        let mut capture = Capture::new(0);
        capture.cpu_source_active = true;
        capture.pixels = vec![0xFF55_7799; expanded_req.plan.source_pixels()?];
        let expanded_plate = capture
            .pipeline
            .process(&expanded_req, &capture.pixels)?
            .ok_or("missing expanded plate")?;
        drop(expanded_plate);

        let peak_capture_cap = capture.pixels.capacity();
        capture
            .pixels
            .resize(compact_req.plan.source_pixels()?, 0xFF33_4455);
        let compact_plate = capture
            .pipeline
            .process(&compact_req, &capture.pixels)?
            .ok_or("missing compact plate")?;
        drop(compact_plate);

        assert!(capture.has_oversized_buffers(&compact_req));
        let t0 = Instant::now();
        capture.maybe_shrink_compact(&compact_req, t0);
        assert_eq!(capture.pixels.capacity(), peak_capture_cap);
        capture.maybe_shrink_compact(&compact_req, t0 + Duration::from_millis(1900));
        assert_eq!(capture.pixels.capacity(), peak_capture_cap);

        // Sustained >2s compact triggers shrink across Capture::pixels, CpuLens, and Plate pool.
        capture.maybe_shrink_compact(&compact_req, t0 + Duration::from_millis(2050));
        assert!(!capture.has_oversized_buffers(&compact_req));
        assert!(capture.pixels.capacity() < peak_capture_cap / 2);

        // Pause clears the recycle pool cleanly.
        let pool = Arc::clone(&capture.pipeline.pool);
        let mut opt = Some(capture);
        reset_capture(&mut opt, true);
        assert!(opt.is_none());
        assert!(!pool.has_oversized_buffers(0));
        Ok(())
    }

    #[test]
    fn fallback_holds_until_recheck_and_yields_to_direct_capture() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        let mut capture = Capture::new(0);
        let now = Instant::now();
        for _ in 0..3 {
            capture.record_backdrop_result(false);
        }
        capture.defer_compositor(now);
        assert!(capture.prefer_magnifier(&req, now));
        assert!(!capture.prefer_magnifier(&req, now + Duration::from_millis(20)));
        capture.record_backdrop_result(true);
        assert!(!capture.prefer_magnifier(&req, now));
        Ok(())
    }

    #[test]
    fn stalled_gpu_backdrop_allows_visible_capture_until_recovery() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        let mut capture = Capture::new(0);
        for _ in 0..3 {
            capture.record_backdrop_result(false);
        }
        assert!(capture.allow_magnifier_capture(&req));
        req.invisible_mode = true;
        assert!(!capture.allow_magnifier_capture(&req));
        req.invisible_mode = false;
        capture.record_backdrop_result(true);
        assert!(!capture.allow_magnifier_capture(&req));
        Ok(())
    }

    #[test]
    fn gpu_active_mode_skips_magnifier_and_uses_short_composite_wait() -> Result<()> {
        assert_eq!(backdrop_composite_wait_ms(0), 3);
        assert_eq!(backdrop_composite_wait_ms(1), 1);
        assert_eq!(backdrop_composite_wait_ms(42), 1);

        let mut req = request()?;
        let mut capture = Capture::new(0);

        // CPU refraction allows Magnifier fallback when visible.
        req.config.use_gpu_refraction = false;
        req.invisible_mode = false;
        assert!(capture.allow_magnifier_capture(&req));

        // Active GPU refraction skips deprecated Magnifier capture to avoid 12 ms stalls.
        req.config.use_gpu_refraction = true;
        assert!(!capture.allow_magnifier_capture(&req));

        // Invisible mode always skips Magnifier capture.
        req.invisible_mode = true;
        assert!(!capture.allow_magnifier_capture(&req));

        // When GPU is backed off in visible mode, Magnifier fallback is permitted again.
        req.invisible_mode = false;
        capture.retry_gpu = Some(Instant::now() + Duration::from_secs(5));
        assert!(capture.allow_magnifier_capture(&req));
        Ok(())
    }
}
