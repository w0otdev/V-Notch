//! At most one pending request and one rendered backdrop. All capture and lens work stays off the UI thread.
use crate::Result;
use crate::glass::gpu::{GpuLens, WindowGpuOutcome};
use crate::glass::{CpuLens, Plan, Plate};
use crate::media::report;
use parking_lot::{Condvar, Mutex};
use std::sync::Arc;
use std::time::{Duration, Instant};
use vnotch_core::glass::{
    CaptureRect, FrameIntervalInput, choose_frame_interval_ms, choose_processing_interval_ms,
};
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
        let base = choose_frame_interval_ms(FrameIntervalInput {
            active_interval_ms: self.interval_ms,
            unchanged_ms,
            can_back_off: true,
        });
        let tiered = if unchanged_ms >= 5_000 {
            base.max(250.0)
        } else if unchanged_ms >= 1_500 {
            base.max(100.0)
        } else {
            base
        };
        let ms = choose_processing_interval_ms(tiered, work.as_secs_f64() * 1000.0, false);
        Duration::from_secs_f64(ms * 0.001)
    }
}

#[derive(Default)]
pub(crate) struct Pipeline {
    cpu: CpuLens,
    gpu: Option<Box<GpuLens>>,
    hwnd: isize,
    last: Option<Request>,
    previous_fingerprint: Option<(usize, (u64, u64))>,
}

fn trim_oversized_vec<T>(buf: &mut Vec<T>, min_elements: usize) {
    let target = buf.len().max(min_elements);
    if buf.capacity() > target.saturating_mul(4) {
        buf.shrink_to(target.saturating_mul(2));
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
        let Some(pixels) = self.gpu.as_mut().ok_or("missing GPU renderer")?.render(
            request,
            source,
            same_pixels,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(Plate::from_bgra(
            &request.plan,
            &request.lighting(),
            pixels,
            true,
        )?))
    }

    fn render_cpu_plate(&mut self, request: &Request, source: &[u32]) -> Result<Plate> {
        self.gpu = None;
        let lighting = request.lighting();
        let cpu = &mut self.cpu;
        let plate = vnotch_rust::sys::runtime::with_glass_pool(
            || -> std::result::Result<Plate, String> {
                let bgra = cpu
                    .render_bgra(&request.plan, &request.config, source)
                    .map_err(|e| e.to_string())?;
                Plate::from_bgra_slice(&request.plan, &lighting, bgra).map_err(|e| e.to_string())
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
        self.0.state.lock().latest.take()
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
        if let Some(mag) = self.source.take() {
            let _ = mag.stop();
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
        trim_oversized_vec(out, 65_536);
        let captured = self.source.as_ref().is_some_and(|mag| {
            mag.capture_into(rect, u32_slice_as_le_bytes_mut(&mut out[..pixel_count]))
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
    publication: u64,
    retry_gpu: Option<Instant>,
    retry_gpu_secs: u64,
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
            publication: 0,
            retry_gpu: None,
            retry_gpu_secs: 5,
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
    ) -> Result<Option<Plate>> {
        let plate = Plate::from_bgra(&request.plan, &request.lighting(), pixels, true)?;
        self.note_gpu_success();
        self.publication = 0;
        self.pipeline.previous_fingerprint = None;
        self.pipeline.last = Some(request.clone());
        Ok(Some(plate))
    }

    fn unchanged_gpu_frame(&mut self) -> Option<Result<Option<Plate>>> {
        // A pending first capture and an unchanged desktop both return S_FALSE.
        // Without a plate to reuse, fall through to the backdrop compositor.
        self.pipeline.last.as_ref()?;
        self.note_gpu_success();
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
        match self
            .ensure_gpu()
            .and_then(|gpu| gpu.render_desktop(request, force))
        {
            Ok(Some(pixels)) => Some(self.finish_gpu_direct_plate(request, pixels)),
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
        match self
            .ensure_gpu()
            .and_then(|gpu| gpu.render_windows(request, force))
        {
            Ok(WindowGpuOutcome::Ready(pixels)) => {
                Some(self.finish_gpu_direct_plate(request, pixels))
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

    fn render(&mut self, request: &Request) -> Result<Option<Plate>> {
        if let Some(result) = self.try_gpu_direct(request) {
            return result;
        }
        let expected = request.plan.source_pixels()?;
        if !request.invisible_mode
            && self
                .mag
                .capture_into(self.pipeline.hwnd, request.plan.source, &mut self.pixels)
        {
            self.captured_source = Some(request.plan.source);
            self.publication = 0;
            return self.process(request);
        }
        self.pixels.resize(expected, 0);
        trim_oversized_vec(&mut self.pixels, 65_536);
        let wait_ms = if self.publication == 0 { 16 } else { 2 };
        match backdrop_composite::composite_frame(
            request.plan.source,
            &mut self.pixels,
            Some(&mut self.publication),
            wait_ms,
        ) {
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
        self.mag.stop();
        let mut users = CAPTURE_USERS.lock();
        *users -= 1;
        if *users == 0 {
            backdrop_composite::shutdown();
        }
    }
}

struct Cadence {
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
            Ok(None) => {}
            Err(error) => {
                if !self.failed {
                    report(format_args!("Render glass: {error}"));
                }
                self.failed = true;
            }
        }
    }

    fn wait(&self, shared: &Shared, request: &Request, start: Instant) {
        let unchanged = i64::try_from(self.last_change.elapsed().as_millis()).unwrap_or(i64::MAX);
        let period = if self.failed {
            Duration::from_millis(250)
        } else {
            request.period(unchanged, start.elapsed())
        };
        let mut state = shared.state.lock();
        if !state.closing && state.request.as_ref() == Some(request) {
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

fn run(shared: &Shared, hwnd: isize) {
    let mut capture: Option<Capture> = None;
    let mut active_generation = 0;
    let mut cadence = Cadence {
        last_change: Instant::now(),
        failed: false,
    };
    loop {
        let mut state = shared.state.lock();
        if state.closing {
            return;
        }
        if active_generation != state.generation {
            active_generation = state.generation;
            let paused = state.request.is_none();
            drop(state);
            reset_capture(&mut capture, paused);
            continue;
        }
        let Some(request) = state.request.clone() else {
            shared.changed.wait(&mut state);
            continue;
        };
        drop(state);
        let start = Instant::now();
        let result = capture
            .get_or_insert_with(|| Capture::new(hwnd))
            .render(&request);
        cadence.rendered(shared, (active_generation, start), result);
        cadence.wait(shared, &request, start);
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
    fn unchanged_glass_reduces_work_and_processing_never_spins() -> Result<()> {
        let req = request()?;
        assert!(req.period(400, Duration::ZERO) >= Duration::from_millis(33));
        assert!(req.period(1_500, Duration::ZERO) >= Duration::from_millis(100));
        assert!(req.period(5_000, Duration::ZERO) >= Duration::from_millis(250));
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
}
