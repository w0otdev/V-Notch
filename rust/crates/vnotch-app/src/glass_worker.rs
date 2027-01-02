//! At most one pending request and one rendered backdrop. All capture and lens work stays off the UI thread.
use crate::Result;
use crate::glass::gpu::{CaptureOutcome, GpuLens, Readback};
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
use vnotch_rust::sys::m04::win32_misc::{time_begin_period, time_end_period};
use vnotch_rust::sys::m12::backdrop_composite;
use vnotch_rust::sys::m12::gpu_glass::WindowFrameWake;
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
    fn cpu_fallback(&self) -> Self {
        let mut fallback = self.clone();
        fallback.config.use_gpu_refraction = false;
        fallback.plan.bleed = 0;
        fallback
    }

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
        if config.use_gpu_refraction {
            if self.plan.menu {
                config.chromatic_aberration = 0.;
            }
            return config;
        }
        let lift = vnotch_core::glass::smoother01(self.expansion);
        config.z_radius = (config.z_radius * (1. + 0.20 * lift)).min(0.95);
        config.noise = config.noise.clamp(0., 1.).powf(1.5);
        config.opacity += (1.0 - config.opacity) * self.plan.density * 0.65;
        config.shadow_opacity += (1.0 - config.shadow_opacity) * lift * 0.15;
        config.specular += (1.0 - config.specular) * lift * 0.08;
        config.fresnel += (1.0 - config.fresnel) * lift * 0.12;
        config.edge_highlight = (config.edge_highlight * (1.0 + lift * 0.25)).clamp(0.0, 1.0);
        config
    }

    fn period(&self, unchanged_ms: i64, work: Duration, gpu: bool) -> Duration {
        let base = choose_frame_interval_ms(FrameIntervalInput {
            active_interval_ms: self.interval_ms,
            unchanged_ms,
            can_back_off: true,
        });
        let ms = choose_processing_interval_ms(base, work.as_secs_f64() * 1000.0, gpu);
        Duration::from_secs_f64(ms * 0.001)
    }
}

#[derive(Default)]
pub(crate) struct Pipeline {
    cpu: CpuLens,
    gpu: Option<Box<GpuLens>>,
    hwnd: isize,
    last: Option<Request>,
    previous: Vec<u32>,
}

fn trim_oversized_vec<T>(buf: &mut Vec<T>, min_elements: usize) {
    let target = buf.len().max(min_elements);
    if buf.capacity() > target.saturating_mul(4) {
        buf.shrink_to(target.saturating_mul(2));
    }
}

fn changed_rows(previous: &[u32], source: &[u32], width: usize) -> std::ops::Range<usize> {
    if previous.len() != source.len() {
        return 0..source.len().div_ceil(width);
    }
    let rows = previous.chunks(width).zip(source.chunks(width));
    let Some(first) = rows.clone().position(|(old, new)| old != new) else {
        return 0..0;
    };
    let end = rows.skip(first + 1).rposition(|(old, new)| old != new)
        .map_or(first + 1, |index| first + 2 + index);
    first..end
}

impl Pipeline {
    fn ensure_gpu(&mut self) -> Result<&mut GpuLens> {
        if self.gpu.is_none() {
            self.gpu = Some(Box::new(GpuLens::new(self.hwnd)?));
            self.cpu = CpuLens::default();
        }
        self.gpu
            .as_deref_mut()
            .ok_or_else(|| "missing GPU renderer".into())
    }

    pub(crate) fn process(&mut self, request: &Request, source: &[u32]) -> Result<Option<Plate>> {
        let plate = self.render(request, source)?;
        if plate.is_some() {
            self.previous.clear();
            self.previous.extend_from_slice(source);
            trim_oversized_vec(&mut self.previous, 65_536);
        }
        Ok(plate)
    }

    pub(crate) fn process_captured(&mut self, request: &Request, source: &mut Vec<u32>) -> Result<Option<Plate>> {
        let plate = self.render(request, source)?;
        if plate.is_some() {
            std::mem::swap(&mut self.previous, source);
        }
        Ok(plate)
    }

    fn render(&mut self, request: &Request, source: &[u32]) -> Result<Option<Plate>> {
        let width = usize::try_from(request.plan.source.2)?.max(1);
        let dirty = changed_rows(&self.previous, source, width);
        if dirty.is_empty()
            && !self.gpu.as_deref().is_some_and(GpuLens::is_animating)
            && self
                .last
                .as_ref()
                .is_some_and(|prev| prev.same_render_inputs(request))
        {
            return Ok(None);
        }
        let plan = &request.plan;
        let plate = if request.config.use_gpu_refraction {
            let dirty = u32::try_from(dirty.start)?..u32::try_from(dirty.end)?;
            self.ensure_gpu()?.submit(request, source, dirty)?.into_plate(request)?
        } else {
            self.gpu = None;
            let lighting = request.lighting();
            let bgra = self
                .cpu
                .render_bgra(plan, &lighting, source, request.input)?;
            Plate::from_bgra_slice(plan, &lighting, bgra)?
        };
        self.last = Some(request.clone());
        Ok(Some(plate))
    }
}

#[derive(Default)]
struct State {
    request: Option<Request>,
    latest: Option<(Plate, Instant)>,
    frame_wait: Option<WindowFrameWake>,
    generation: u64,
    refresh: bool,
    closing: bool,
}

impl State {
    fn can_wait(&self, request: &Request) -> bool {
        !self.closing && !self.refresh && self.request.as_ref() == Some(request)
    }

    fn same_viewport(&self, next: Option<&Request>) -> bool {
        self.request.as_ref().zip(next).is_some_and(|(old, new)| {
            old.invisible_mode == new.invisible_mode && old.plan.same_viewport(&new.plan)
        })
    }

    fn update(&mut self, request: Option<Request>) -> bool {
        if self.request == request {
            return false;
        }
        let same_material = self.same_viewport(request.as_ref())
            && self
                .request
                .as_ref()
                .zip(request.as_ref())
                .is_some_and(|(old, new)| old.config == new.config);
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

impl Shared {
    fn wake(&self, state: &State) {
        if let Some(signal) = &state.frame_wait {
            if let Err(error) = signal.notify() {
                report(format_args!("Glass capture interrupt: {error}"));
            }
        } else {
            self.changed.notify_one();
        }
    }
}

pub struct Worker(Arc<Shared>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureTarget {
    Notch,
    Menu,
    Spotlight { gpu: bool },
}

impl CaptureTarget {
    fn prepare_gpu(self, hwnd: isize) -> Option<Box<GpuLens>> {
        if !matches!(self, Self::Spotlight { gpu: true }) {
            return None;
        }
        match GpuLens::new(hwnd) {
            Ok(gpu) => Some(Box::new(gpu)),
            Err(error) => {
                report(format_args!("Prepare Spotlight glass GPU: {error}"));
                None
            }
        }
    }

    fn magnifier_before_composite(self, invisible_mode: bool) -> bool {
        self == Self::Notch && !invisible_mode
    }
}

impl Worker {
    pub(crate) fn start(hwnd: isize, wake: u32, target: CaptureTarget) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            events: EventQueue::new(1, hwnd, wake),
        });
        let thread = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("preview-glass".into())
            .spawn(move || run(&thread, hwnd, target))?;
        Ok(Self(shared))
    }

    // Only a viewport/display change or pause invalidates a plate already on screen.
    pub fn update(&self, request: Option<Request>) -> bool {
        let mut state = self.0.state.lock();
        let keep_plate = state.same_viewport(request.as_ref());
        let generation = state.generation;
        if state.update(request) {
            if generation != state.generation {
                let _ = self.0.events.drain_latest();
            }
            self.0.wake(&state);
        }
        !keep_plate
    }

    pub(crate) fn refresh_backdrop(&self) {
        let mut state = self.0.state.lock();
        if state.request.is_some() && !state.refresh {
            state.refresh = true;
            self.0.wake(&state);
        }
    }

    pub fn receive(&self) -> Option<(Plate, Instant)> {
        self.0.events.drain_latest()?;
        self.0.state.lock().latest.take()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.events.set_target_hwnd(0);
        let mut state = self.0.state.lock();
        state.closing = true;
        self.0.wake(&state);
    }
}

// The compositor owns a single process-wide worker. A previous window can
// finish dropping on its background thread while its replacement is starting.
static CAPTURE_USERS: Mutex<usize> = Mutex::new(0);

const MAG_MAX_FAIL_STREAK: u32 = 15;
const MAG_RETRY_SECS: u64 = 3;

fn bgra_bytes_to_opaque_u32(src: &[u8], out: &mut Vec<u32>) {
    out.clear();
    out.extend(
        src.as_chunks::<4>()
            .0
            .iter()
            .map(|&[b, g, r, _]| u32::from_le_bytes([b, g, r, 0xFF])),
    );
}

#[derive(Default)]
struct MagnifierCapture {
    source: Option<Arc<MagnifierSource>>,
    ready: bool,
    fail_streak: u32,
    retry_at: Option<Instant>,
    bytes: Vec<u8>,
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

    fn ensure_ready(&mut self, hwnd: isize) -> bool {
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
        if self.source.is_none() {
            let mag = Arc::new(MagnifierSource::new());
            if !mag.start(hwnd).0 {
                self.retry_at = Some(Instant::now() + Duration::from_secs(MAG_RETRY_SECS));
                return false;
            }
            self.source = Some(mag);
        }
        self.ready = true;
        self.fail_streak = 0;
        self.retry_at = None;
        true
    }

    fn capture_into(&mut self, hwnd: isize, request: &Request, out: &mut Vec<u32>) -> bool {
        let (x, y, w, h) = request.plan.source;
        if w <= 0 || h <= 0 {
            return false;
        }
        let rect = CaptureRect {
            left: x,
            top: y,
            right: x.saturating_add(w),
            bottom: y.saturating_add(h),
        };
        if !self.ensure_ready(hwnd) {
            return false;
        }
        let Ok(byte_len) = usize::try_from(i64::from(w) * i64::from(h) * 4) else {
            return false;
        };
        self.bytes.resize(byte_len, 0);
        trim_oversized_vec(&mut self.bytes, 262_144);
        let budget = Duration::from_secs_f64(request.interval_ms * 0.001);
        let budget_ms = u32::try_from(budget.as_millis()).unwrap_or(u32::MAX);
        if self
            .source
            .as_ref()
            .is_some_and(|mag| mag.capture_into_with_budget(rect, &mut self.bytes, budget_ms))
        {
            bgra_bytes_to_opaque_u32(&self.bytes, out);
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
    window_wake: Option<WindowFrameWake>,
    composite_wake: Option<WindowFrameWake>,
    pixels: Vec<u32>,
    captured_source: Option<(i32, i32, i32, i32)>,
    publication: u64,
    composite_pending: Option<Instant>,
    precise_timer: bool,
    retry_desktop: Option<(Instant, u64)>,
    retry_gpu: Option<Instant>,
    retry_gpu_secs: u64,
}

fn next_gpu_retry_secs(current: u64) -> u64 {
    current.max(5).saturating_mul(2).min(60)
}

impl Capture {
    fn resume(hwnd: isize, gpu: Option<Box<GpuLens>>) -> Self {
        let mut capture = Self::new(hwnd);
        capture.pipeline.gpu = gpu;
        capture
    }

    fn park_gpu(mut self) -> Option<Box<GpuLens>> {
        let mut gpu = self.pipeline.gpu.take()?;
        gpu.reset();
        Some(gpu)
    }

    fn new(hwnd: isize) -> Self {
        *CAPTURE_USERS.lock() += 1;
        Self {
            pipeline: Pipeline {
                hwnd,
                ..Pipeline::default()
            },
            mag: MagnifierCapture::default(),
            window_wake: None,
            composite_wake: None,
            pixels: Vec::new(),
            captured_source: None,
            publication: 0,
            composite_pending: None,
            precise_timer: false,
            retry_desktop: None,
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

    fn finish_gpu_direct_plate(
        &mut self,
        request: &Request,
        pixels: Readback,
    ) -> Result<Option<Plate>> {
        let plate = pixels.into_plate(request)?;
        self.note_gpu_success();
        self.retry_desktop = None;
        self.publication = 0;
        self.captured_source = None;
        self.pipeline.previous.clear();
        self.pipeline.last = Some(request.clone());
        Ok(Some(plate))
    }

    fn has_direct_frame(&self, request: &Request) -> bool {
        self.pipeline.previous.is_empty()
            && self
                .pipeline
                .last
                .as_ref()
                .is_some_and(|last| last.same_render_inputs(request))
    }

    fn unchanged_gpu_frame(&mut self, request: &Request) -> Option<Result<Option<Plate>>> {
        if !self.has_direct_frame(request) {
            return None;
        }
        if let Some(gpu) = self.pipeline.gpu.as_deref_mut().filter(|gpu| gpu.is_animating()) {
            let pixels = gpu.animate_capture(request);
            return Some(pixels.and_then(|frame| self.finish_gpu_direct_plate(request, frame)));
        }
        self.note_gpu_success();
        self.retry_desktop = None;
        Some(Ok(None))
    }

    fn defer_desktop(&mut self, now: Instant) {
        let delay = self
            .retry_desktop
            .map_or(5, |(_, previous)| next_gpu_retry_secs(previous));
        self.retry_desktop = Some((now + Duration::from_secs(delay), delay));
    }

    fn try_gpu_direct(&mut self, request: &Request) -> Option<Result<Option<Plate>>> {
        if !request.config.use_gpu_refraction || self.gpu_backed_off() {
            return None;
        }
        let deferred = self
            .retry_desktop
            .is_some_and(|(until, _)| Instant::now() < until);
        if request.invisible_mode && deferred {
            return None;
        }
        let force = !self.has_direct_frame(request);
        match self.pipeline.ensure_gpu().and_then(|gpu| {
            if request.invisible_mode {
                gpu.render_desktop(request, force)
            } else {
                gpu.render_windows(request, force)
            }
        }) {
            Ok(CaptureOutcome::Ready(pixels)) => {
                Some(self.finish_gpu_direct_plate(request, pixels))
            }
            Ok(CaptureOutcome::Unchanged(signal)) => {
                let result = self.unchanged_gpu_frame(request)?;
                self.window_wake = signal;
                Some(result)
            }
            Ok(CaptureOutcome::Pending) => None,
            Ok(CaptureOutcome::DesktopUnsupported) => {
                self.defer_desktop(Instant::now());
                None
            }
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
        match self.pipeline.process_captured(request, &mut self.pixels) {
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
        self.pipeline.process(&request.cpu_fallback(), &self.pixels)
    }

    fn can_reuse_static(&self, request: &Request, expected: usize) -> bool {
        self.publication != 0
            && self.captured_source == Some(request.plan.source)
            && (self.pipeline.previous.len() == expected || self.pixels.len() == expected)
            && (self.pipeline.gpu.as_deref().is_some_and(GpuLens::is_animating)
                || !self.pipeline.last.as_ref().is_some_and(|prev| prev.same_render_inputs(request)))
    }

    fn render(&mut self, request: &Request, target: CaptureTarget) -> Result<Option<Plate>> {
        if let Some(result) = self.try_gpu_direct(request) {
            self.composite_pending = None;
            return result;
        }
        if target.magnifier_before_composite(request.invisible_mode)
            && self
                .mag
                .capture_into(self.pipeline.hwnd, request, &mut self.pixels)
        {
            self.captured_source = None;
            self.publication = 0;
            return self.process(request);
        }
        self.render_composite(request, target)
    }

    fn compositor_late(&mut self, now: Instant) -> bool {
        let since = self.composite_pending.get_or_insert(now);
        now.saturating_duration_since(*since) >= Duration::from_millis(150)
    }

    fn composite_wait(&mut self, target: CaptureTarget, initial: bool) -> i32 {
        if target == CaptureTarget::Notch {
            return 2;
        }
        if initial && !self.precise_timer {
            self.precise_timer = time_begin_period(1).1;
        }
        if initial { 16 } else { 0 }
    }

    fn render_composite(
        &mut self,
        request: &Request,
        target: CaptureTarget,
    ) -> Result<Option<Plate>> {
        let expected = request.plan.source_pixels()?;
        if self.captured_source != Some(request.plan.source) {
            self.captured_source = None;
        }
        self.pixels.resize(expected, 0);
        trim_oversized_vec(&mut self.pixels, 65_536);
        let initial = target != CaptureTarget::Notch && self.captured_source.is_none();
        let wait_ms = self.composite_wait(target, initial);
        let capture = if target == CaptureTarget::Notch {
            backdrop_composite::composite_frame(
                request.plan.source, &mut self.pixels, Some(&mut self.publication), wait_ms,
            )
        } else {
            backdrop_composite::spotlight_frame(
                request.plan.source, &mut self.pixels, &mut self.publication, wait_ms, !initial,
            )
        };
        match capture {
            Some(true) => {
                self.composite_pending = None;
                self.captured_source = Some(request.plan.source);
                self.process(request)
            }
            Some(false) if self.can_reuse_static(request, expected) => {
                if self.pipeline.previous.len() == expected {
                    self.pixels.clone_from(&self.pipeline.previous);
                }
                self.process(request)
            }
            Some(false) if initial && !self.compositor_late(Instant::now()) => Ok(None),
            _ if matches!(
                target,
                CaptureTarget::Spotlight { .. } | CaptureTarget::Menu
            ) && !request.invisible_mode
                && self.captured_source.is_none()
                && !self.has_direct_frame(request)
                && self
                    .mag
                    .capture_into(self.pipeline.hwnd, request, &mut self.pixels) =>
            {
                self.process(request)
            }
            Some(false) if !initial && target != CaptureTarget::Notch => {
                if self.composite_wake.is_none() {
                    self.composite_wake = Some(WindowFrameWake::new()?);
                }
                if let Some(event) = &self.composite_wake
                    && backdrop_composite::on_spotlight_frame(request.plan.source, self.publication, event)?
                {
                    self.window_wake = Some(event.clone());
                }
                Ok(None)
            }
            Some(false) => Ok(None),
            None => Err("glass backdrop compositor unavailable".into()),
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if self.precise_timer && !time_end_period(1) {
            report(format_args!("Release Spotlight timer resolution failed"));
        }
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
    next_frame: Instant,
    failed: bool,
}

impl Cadence {
    const fn new(last_change: Instant) -> Self {
        Self {
            last_change,
            next_frame: last_change,
            failed: false,
        }
    }

    fn frame_budget(&mut self, start: Instant, period: Duration) -> Duration {
        let late = start.saturating_duration_since(self.next_frame);
        let budget = if late < period {
            period.saturating_sub(late)
        } else {
            period
        };
        self.next_frame = start + budget;
        budget
    }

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
                let mut state = shared.state.lock();
                if state.publish(generation, plate, started)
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

    fn wait(&mut self, shared: &Shared, request: &Request, frame: (Instant, &mut Capture)) {
        let (start, capture) = frame;
        let signal = capture.window_wake.take();
        let unchanged = i64::try_from(self.last_change.elapsed().as_millis()).unwrap_or(i64::MAX);
        let period = if self.failed {
            Duration::from_millis(250)
        } else if capture.pipeline.gpu.is_some() && capture.captured_source.is_some() {
            self.frame_budget(start, request.period(unchanged, start.elapsed(), true))
        } else {
            request.period(unchanged, start.elapsed(), capture.pipeline.gpu.is_some())
        };
        let mut state = shared.state.lock();
        if !state.can_wait(request) {
            return;
        }
        let Some(remaining) = period.checked_sub(start.elapsed()) else {
            return;
        };
        if let Some(signal) = signal {
            state.frame_wait = Some(signal.clone());
            drop(state);
            let result = signal.wait(remaining);
            state = shared.state.lock();
            state.frame_wait = None;
            let Err(error) = result else {
                return;
            };
            report(format_args!("Glass frame wait: {error}"));
            if !state.can_wait(request) {
                return;
            }
        }
        shared
            .changed
            .wait_for(&mut state, period.saturating_sub(start.elapsed()));
    }
}

fn reset_capture(capture: &mut Option<Capture>, paused: bool) {
    if paused {
        drop(capture.take());
    } else if let Some(current) = capture {
        current.publication = 0;
        current.composite_pending = None;
        current.captured_source = None;
        current.pipeline.last = None;
        current.retry_desktop = None;
    }
}

fn run(shared: &Shared, hwnd: isize, target: CaptureTarget) {
    let mut gpu = target.prepare_gpu(hwnd);
    let mut capture: Option<Capture> = None;
    let mut active_generation = 0;
    let mut cadence = Cadence::new(Instant::now());
    loop {
        let mut state = shared.state.lock();
        if state.closing {
            return;
        }
        if active_generation != state.generation {
            active_generation = state.generation;
            state.refresh = true;
            let paused = state.request.is_none();
            drop(state);
            if paused && matches!(target, CaptureTarget::Spotlight { gpu: true }) {
                gpu = capture.take().and_then(Capture::park_gpu).or(gpu);
            }
            reset_capture(&mut capture, paused);
            continue;
        }
        let Some(request) = state.request.clone() else {
            shared.changed.wait(&mut state);
            continue;
        };
        let refresh = std::mem::take(&mut state.refresh);
        drop(state);
        let start = Instant::now();
        let active = capture.get_or_insert_with(|| Capture::resume(hwnd, gpu.take()));
        if refresh {
            cadence.last_change = start;
        }
        let result = active.render(&request, target);
        cadence.rendered(shared, (active_generation, start), result);
        cadence.wait(shared, &request, (start, active));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layout;
    use crate::motion::{Frame, MainView};

    const PLACEMENT: crate::glass::Placement = crate::glass::Placement {
        scale: 1.0,
        center: (960, 0),
        desktop: (0, 0, 1920, 1080),
        island: false,
    };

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
        let plan = Plan::new(&frame, &config, PLACEMENT)?;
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
    #[ignore = "requires the desktop D3D11 adapter"]
    fn static_spotlight_continues_animating_on_press_and_release() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        let frame = Frame { width: 720., height: 66., radius: 14., ..Default::default() };
        req.plan = Plan::spotlight(&frame, &req.config, PLACEMENT, (600., 200.))?;
        let mut gpu = GpuLens::new(0)?;
        gpu.enable_composition();
        let mut pipeline = Pipeline { gpu: Some(Box::new(gpu)), ..Default::default() };
        let pixels = vec![0xff32_4278; req.plan.source_pixels()?];
        req.input.pointer = (0.5, 0.5);
        for press in [1., 0.] {
            req.input.press = press;
            assert!(pipeline.process(&req, &pixels)?.is_some());
            assert!(pipeline.process(&req, &pixels)?.is_some());
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the desktop D3D11 adapter"]
    fn spotlight_keeps_adaptive_light_on_gpu_until_notch_handoff() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        let frame = Frame { width: 720., height: 66., radius: 14., ..Default::default() };
        req.plan = Plan::spotlight(&frame, &req.config, PLACEMENT, (600., 200.))?;
        let mut gpu = GpuLens::new(0)?;
        gpu.enable_composition();
        let mut pipeline = Pipeline { gpu: Some(Box::new(gpu)), ..Default::default() };
        let pixels = vec![0xffff_ffff; req.plan.source_pixels()?];
        let mut plate = pipeline.process(&req, &pixels)?.ok_or("missing Spotlight frame")?;
        assert!(plate.light.is_none());
        plate.prepare_notch()?;
        assert!(plate.composition_frame().is_some());
        assert!(plate.reading_shade() > 0.3);
        let shade = plate.reading_shade();
        plate.materialize()?;
        assert!((shade - plate.reading_shade()).abs() < 0.001);
        Ok(())
    }

    #[test]
    #[ignore = "requires the desktop D3D11 adapter"]
    fn composed_lens_keeps_light_and_software_handoff_pixels() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        req.config.opacity = 0.8;
        let mut gpu = GpuLens::new(0)?;
        gpu.enable_composition();
        let mut direct = Pipeline { gpu: Some(Box::new(gpu)), ..Default::default() };
        let mut reference = Pipeline::default();
        for (scale, morphing) in [(1.25, true), (2., false)] {
            let frame = Frame {width: 720., height: 66., radius: 14., morphing, ..Default::default()};
            req.plan = Plan::new(&frame, &req.config, crate::glass::Placement { scale, ..PLACEMENT })?;
            let pixels = (0..req.plan.source_pixels()?)
                .map(|i| 0xff00_0000 | u32::try_from(i).unwrap_or_default().wrapping_mul(1234567))
                .collect::<Vec<_>>();
            let mut native = direct.process(&req, &pixels)?.ok_or("no composition frame")?;
            let original = reference.process(&req, &pixels)?.ok_or("no reference pixels")?;
            assert!(native.composition_frame().is_some());
            assert!(native.pixels.is_empty());
            assert_eq!(native.light, original.light);
            assert!((native.reading_shade() - original.reading_shade()).abs() < 0.001);
            native.materialize()?;
            assert!(native.composition_frame().is_none());
            assert!(native.pixels == original.pixels);
        }
        Ok(())
    }

    #[test]
    fn gpu_readback_becomes_reusable_only_after_the_plate_is_released() -> Result<()> {
        let request = request()?;
        let (w, h) = request.plan.output_size();
        let spare = Arc::new(Mutex::new(Vec::new()));
        let mut readback = Readback::new(&spare, w, h)?;
        readback.pixels.fill(255);
        let address = readback.pixels.as_ptr();
        let plate = readback.into_plate(&request)?;
        assert!(spare.lock().is_empty());
        let other = Readback::new(&spare, w, h)?;
        assert_ne!(other.pixels.as_ptr(), address);
        drop(plate);
        let reused = Readback::new(&spare, w, h)?;
        assert_eq!(reused.pixels.as_ptr(), address);
        assert_eq!(reused.pixels.len(), other.pixels.len());
        Ok(())
    }

    #[test]
    fn expanded_glass_reuses_the_readback_until_the_lens_changes() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        req.expansion = 1.0;
        let mut frame = Frame {
            width: 920.0,
            height: 268.0,
            radius: 24.0,
            ..Default::default()
        };
        req.plan = Plan::new(&frame, &req.config, PLACEMENT)?;
        let spare = Arc::new(Mutex::new(Vec::new()));
        let mut readback = Readback::new(&spare, 920, 268)?;
        for px in readback.pixels.as_chunks_mut::<4>().0 {
            *px = [67, 45, 23, 255];
        }
        let address = readback.pixels.as_ptr();
        let mut plate = readback.into_plate(&req)?;
        plate.align(&req);
        assert_eq!(plate.pixels.as_raw().as_ptr(), address);
        assert_eq!(plate.pixels.get_pixel(460, 134).0, [67, 45, 23, 255]);

        (frame.width, frame.height) = (520.0, 328.0);
        req.plan = Plan::new(&frame, &req.config, PLACEMENT)?;
        req.config.opacity = 0.5;
        let expected = crate::render::byte(req.lighting().opacity * 255.);
        plate.align(&req);
        assert_eq!(plate.pixels.dimensions(), (520, 328));
        assert_eq!(plate.pixels.get_pixel(260, 164)[3], expected);
        req.config.opacity = 1.0;
        plate.align(&req);
        assert_eq!(plate.pixels.get_pixel(260, 164).0, [67, 45, 23, 255]);
        assert!(spare.lock().is_empty());
        drop(plate);
        assert_eq!(spare.lock().as_ptr(), address);
        Ok(())
    }

    #[test]
    fn pending_gpu_capture_cannot_confirm_an_uploaded_spotlight_frame() -> Result<()> {
        let mut request = request()?;
        let mut capture = Capture::new(0);
        assert!(capture.unchanged_gpu_frame(&request).is_none());
        capture.pixels = vec![0xff1f_1f1f; request.plan.source_pixels()?];
        assert!(capture.process(&request)?.is_some());
        assert!(capture.unchanged_gpu_frame(&request).is_none());
        let (w, h) = request.plan.output_size();
        let spare = Arc::new(Mutex::new(Vec::new()));
        let mut readback = Readback::new(&spare, w, h)?;
        readback.pixels.fill(255);
        assert!(
            capture
                .finish_gpu_direct_plate(&request, readback)?
                .is_some()
        );
        assert!(matches!(
            capture.unchanged_gpu_frame(&request),
            Some(Ok(None))
        ));
        request.expansion = 1.0;
        assert!(capture.unchanged_gpu_frame(&request).is_none());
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
    #[ignore = "requires DX12 and the Showcase lens fixture"]
    fn native_showcase_bevel() -> Result<()> {
        use vnotch_rust::sys::m12::gpu_glass::{LensGeometry, LiquidLens};
        let Some(path) = std::env::var_os("VNOTCH_BEVEL_FIXTURE") else {
            return Ok(());
        };
        let directory = std::path::PathBuf::from(path);
        let mut pixels = std::fs::read(directory.join("back.rgba"))?;
        let reference = std::fs::read(directory.join("notch.rgba"))?;
        assert_eq!(pixels.len(), 960 * 320 * 4);
        assert_eq!(reference.len(), pixels.len());
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        req.config.variant = 1;
        let mut lens = LiquidLens::new()?;
        let mut geometry = LensGeometry {
            source: (960, 320),
            rect: [337., 28., 264., 264.],
            output: (264, 264),
            bleed: 0.,
            scale: 1.5,
            radii: [88.; 2],
            angle: 0.,
            contact: None,
            spotlight: false,
        };
        let before = req.config.clone();
        req.config.z_radius *= 40. / 30.;
        for (name, config) in [("before", before), ("native", req.lighting())] {
            let frame = lens.render(geometry, &config, (&pixels, 0..320))?;
            let image = frame.read_rgba()?;
            std::fs::write(directory.join(format!("{name}.rgba")), &image)?;
            let mut error = 0_u64;
            let mut count = 0_u64;
            for y in 0..264_i32 {
                for x in 0..264_i32 {
                    let r2 = (2 * x - 263).pow(2) + (2 * y - 263).pow(2);
                    if !(144 * 144..260 * 260).contains(&r2) {
                        continue;
                    }
                    let src = usize::try_from((y * 264 + x) * 4)?;
                    let dst = usize::try_from(((y + 28) * 960 + x + 337) * 4)?;
                    for channel in 0..3 {
                        error += u64::from(image[src + channel].abs_diff(reference[dst + channel]));
                        count += 1;
                    }
                }
            }
            eprintln!("{name} bevel error {error}/{count}");
            if name == "native" {
                assert!(error < count * 2);
            }
        }
        geometry.rect = [180., 68., 600., 184.];
        geometry.scale = 1.;
        geometry.output = (600, 184);
        geometry.radii = [0., 24.];
        req.config.refraction = 1.09;
        req.config.z_radius = 0.25;
        req.config.chromatic_aberration = 0.66;
        req.config.blur_amount = 0.1;
        req.config.edge_highlight = 0.1;
        req.config.edge_bend = 3.4;
        req.config.fresnel = 0.32;
        req.expansion = 1.;
        let image = lens.render(geometry, &req.lighting(), (&pixels, 0..320))?.read_rgba()?;
        std::fs::write(directory.join("media.rgba"), image)?;
        Ok(())
    }

    #[test]
    fn native_notch_leaves_optics_to_the_framework_during_expansion() -> Result<()> {
        let mut request = request()?;
        request.config.use_gpu_refraction = true;
        request.config.refraction = 1.09;
        request.config.z_radius = 0.25;
        request.config.chromatic_aberration = 0.66;
        for expansion in [0., 0.5, 1.] {
            request.expansion = expansion;
            assert_eq!(request.lighting(), request.config);
        }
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
        assert!(request.lighting().z_radius > request.config.z_radius);
        assert_eq!(request.lighting().blur_amount, request.config.blur_amount);
        assert!(state.update(Some(request)));
        assert_eq!(state.generation, generation);
        Ok(())
    }

    #[test]
    fn saved_custom_optics_keep_the_plate_stable_during_expansion() -> Result<()> {
        let mut request = request()?;
        request.config.noise = 0.08;
        request.config.blur_amount = 0.15;
        request.config.brightness = -0.05;
        request.config.z_radius = 0.23;
        let closed = request.lighting();
        request.expansion = 1.;
        let open = request.lighting();
        assert!(closed.noise > 0. && closed.noise < 0.03);
        assert_eq!(closed.noise, open.noise);
        assert_eq!(open.blur_amount, request.config.blur_amount);
        assert_eq!(open.brightness, request.config.brightness);
        assert!(open.z_radius > closed.z_radius && open.z_radius <= 0.29);
        assert_eq!(request.config.noise, 0.08);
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
    fn long_idle_keeps_the_same_capture_interval_as_short_idle() -> Result<()> {
        let mut req = request()?;
        let idle = Duration::from_secs_f64(1. / 30.);
        for elapsed in [250, 1_500, 5_000, 60_000] {
            assert_eq!(req.period(elapsed, Duration::ZERO, false), idle);
            assert_eq!(req.period(elapsed, Duration::ZERO, true), idle);
        }
        req.interval_ms = 50.;
        assert_eq!(
            req.period(60_000, Duration::ZERO, true),
            Duration::from_millis(50)
        );
        Ok(())
    }

    #[test]
    fn gpu_overrun_can_capture_immediately_but_cpu_fallback_still_backs_off() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        let work = Duration::from_millis(32);
        assert_eq!(req.period(0, work, true), Duration::from_secs_f64(1. / 60.));
        assert_eq!(req.period(0, work, false), Duration::from_millis(40));
        Ok(())
    }

    #[test]
    fn only_gpu_menus_defer_dispersion_until_composition() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        req.config.chromatic_aberration = 0.5;
        assert_eq!(req.lighting().chromatic_aberration, 0.5);
        req.plan.menu = true;
        assert_eq!(req.lighting().chromatic_aberration, 0.);
        assert_eq!(req.cpu_fallback().lighting().chromatic_aberration, 0.5);
        Ok(())
    }

    #[test]
    fn fallback_uses_the_same_capture_viewport() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        req.plan.bleed = 12;
        let mut state = State::default();
        state.update(Some(req.clone()));
        let preview = req.cpu_fallback();
        assert!(!preview.config.use_gpu_refraction);
        assert_eq!(preview.plan.bleed, 0);
        assert_eq!(preview.plan.source, req.plan.source);
        assert!(state.can_wait(&req));
        Ok(())
    }

    #[test]
    fn glass_frame_deadlines_compensate_for_late_timer_wakes() {
        let start = Instant::now();
        let period = Duration::from_millis(16);
        let mut cadence = Cadence::new(start);
        assert_eq!(cadence.frame_budget(start, period), period);
        let late = start + Duration::from_millis(25);
        assert_eq!(cadence.frame_budget(late, period), Duration::from_millis(7));
        assert_eq!(
            cadence.frame_budget(late + Duration::from_secs(1), period),
            period
        );
    }

    #[test]
    fn spotlight_waits_for_its_composited_backdrop_before_starting_magnifier() {
        let now = Instant::now();
        let mut capture = Capture::new(0);
        assert!(!capture.compositor_late(now));
        assert!(!capture.compositor_late(now + Duration::from_millis(32)));
        assert!(capture.compositor_late(now + Duration::from_millis(250)));
    }

    #[test]
    fn visible_spotlight_prefers_composited_windows_to_magnifier_pixels() {
        let spotlight = CaptureTarget::Spotlight { gpu: true };
        assert!(!spotlight.magnifier_before_composite(false));
        assert!(CaptureTarget::Notch.magnifier_before_composite(false));
        assert!(!spotlight.magnifier_before_composite(true));
        assert!(!CaptureTarget::Notch.magnifier_before_composite(true));
    }

    #[test]
    fn settled_spotlight_replaces_a_flat_frame_when_the_window_pixels_arrive() -> Result<()> {
        let mut req = request()?;
        req.config.blur_amount = 0.25;
        req.config.noise = 0.;
        req.config.opacity = 1.;
        let frame = Frame {
            width: 720.,
            height: 66.,
            radius: 14.,
            ..Default::default()
        };
        req.plan = Plan::new(
            &frame,
            &req.config,
            crate::glass::Placement {
                scale: 1.25,
                center: (960, 192),
                island: true,
                ..PLACEMENT
            },
        )?;
        let mut capture = Capture::new(0);
        capture.pixels = vec![0xff1f_1f1f; req.plan.source_pixels()?];
        assert!(capture.process(&req)?.is_some());
        assert!(!capture.has_direct_frame(&req));
        let (left, _, width, _) = req.plan.source;
        let col = usize::try_from(960 - left)?;
        for row in capture.pixels.chunks_exact_mut(usize::try_from(width)?) {
            row[col..col + 2].fill(0xffff_0000);
        }
        let plate = capture
            .process(&req)?
            .ok_or("missing new Spotlight pixels")?;
        let center = plate.pixels.get_pixel(450, 41);
        assert!(center[0] > center[1] && center[0] > center[2]);
        assert!(capture.process(&req)?.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "Requires a D3D11 display adapter"]
    fn reopening_spotlight_reuses_the_gpu_but_requires_fresh_pixels() -> Result<()> {
        let mut req = request()?;
        req.config.use_gpu_refraction = true;
        let gpu = CaptureTarget::Spotlight { gpu: true }.prepare_gpu(0);
        assert!(gpu.is_some());
        let mut previous = Capture::resume(0, gpu);
        previous.pixels = vec![0xffff_0000; req.plan.source_pixels()?];
        previous.captured_source = Some(req.plan.source);
        previous.publication = 1;
        let first = previous.pipeline.process(&req, &previous.pixels)?;
        assert!(first.is_some());
        let mut next = Capture::resume(0, previous.park_gpu());
        assert!(next.pipeline.gpu.is_some());
        assert!(next.pipeline.last.is_none());
        assert!(next.captured_source.is_none());
        assert_eq!(next.publication, 0);
        assert!(next.pixels.is_empty());
        next.pixels = vec![0xff00_ff00; req.plan.source_pixels()?];
        let plate = next
            .pipeline
            .process(&req, &next.pixels)?
            .ok_or("missing frame")?;
        let (width, height) = plate.pixels.dimensions();
        let center = plate.pixels.get_pixel(width / 2, height / 2);
        assert!(center[1] > center[0]);
        Ok(())
    }

    #[test]
    fn reopening_before_the_worker_observes_pause_requires_a_new_backdrop() -> Result<()> {
        let req = request()?;
        let expected = req.plan.source_pixels()?;
        let mut capture = Capture::new(0);
        capture.publication = 1;
        capture.captured_source = Some(req.plan.source);
        capture.pixels.resize(expected, 0xff44_6688);
        capture.pipeline.last = Some(req.clone());
        let mut active = Some(capture);
        reset_capture(&mut active, false);
        let capture = active.as_mut().ok_or("capture was dropped")?;
        assert_eq!(capture.publication, 0);
        capture.publication = 2;
        assert!(!capture.can_reuse_static(&req, expected));
        Ok(())
    }

    #[test]
    fn glass_source_damage_includes_every_changed_row_and_resets_on_resize() {
        let mut next = vec![0xff55_7799; 8 * 16];
        let previous = next.clone();
        assert_eq!(changed_rows(&previous, &next, 8), 0..0);
        next[8 * 3] ^= 1;
        assert_eq!(changed_rows(&previous, &next, 8), 3..4);
        next[8 * 12 + 7] ^= 1;
        assert_eq!(changed_rows(&previous, &next, 8), 3..13);
        assert_eq!(changed_rows(&previous[..64], &next, 8), 0..16);
        next[0] ^= 1;
        next[127] ^= 1;
        assert_eq!(changed_rows(&previous, &next, 8), 0..16);
    }

    #[test]
    fn captured_frame_returns_the_old_buffer_without_losing_a_static_backdrop() -> Result<()> {
        let mut request = request()?;
        let count = request.plan.source_pixels()?;
        let mut pipeline = Pipeline::default();
        let mut first = vec![0xff12_3456; count];
        let address = first.as_ptr();
        assert!(pipeline.process_captured(&request, &mut first)?.is_some());
        assert_eq!(address, pipeline.previous.as_ptr());
        let mut second = vec![0xff65_4321; count];
        assert!(pipeline.process_captured(&request, &mut second)?.is_some());
        assert_eq!(address, second.as_ptr());
        assert_eq!(second[0], 0xff12_3456);
        second.fill(0xff65_4321);
        assert!(pipeline.process_captured(&request, &mut second)?.is_none());
        request.expansion = 0.8;
        assert!(pipeline.process_captured(&request, &mut second)?.is_some());
        assert!(pipeline.previous.iter().all(|&pixel| pixel == 0xff65_4321));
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
    fn ghost_capture_backoff_survives_a_successful_pixel_upload() {
        let mut capture = Capture::new(0);
        let now = Instant::now();
        capture.defer_desktop(now);
        capture.note_gpu_success();
        assert_eq!(
            capture.retry_desktop,
            Some((now + Duration::from_secs(5), 5))
        );
        capture.defer_desktop(now + Duration::from_secs(5));
        assert_eq!(
            capture.retry_desktop,
            Some((now + Duration::from_secs(15), 10))
        );
        assert!(!capture.gpu_backed_off());
    }

    #[test]
    fn ghost_switch_rejects_the_previous_capture_generation() -> Result<()> {
        let mut req = request()?;
        let mut state = State::default();
        state.update(Some(req.clone()));
        let generation = state.generation;
        req.invisible_mode = true;
        assert!(!state.same_viewport(Some(&req)));
        state.update(Some(req));
        assert_ne!(generation, state.generation);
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
    fn unchanged_capture_after_recovery_clears_the_error_delay() {
        let shared = Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            events: EventQueue::new(1, 0, 0),
        };
        let now = Instant::now();
        let mut cadence = Cadence {
            failed: true,
            ..Cadence::new(now)
        };
        cadence.rendered(&shared, (0, now), Ok(None));
        assert!(!cadence.failed);
        assert_eq!(cadence.last_change, now);
    }

    #[test]
    fn glass_wake_delivers_only_the_latest_plate_at_paint_time() -> Result<()> {
        let req = request()?;
        let worker = Worker(Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            events: EventQueue::new(1, 0, 0),
        }));
        worker.update(Some(req.clone()));
        let first = Instant::now();
        let last = first + Duration::from_millis(8);
        let mut cadence = Cadence::new(first);
        let generation = worker.0.state.lock().generation;
        for started in [first, last] {
            let plate = Plate::synthetic_for_test(&req.plan, &req.config, false)?;
            cadence.rendered(&worker.0, (generation, started), Ok(Some(plate)));
        }
        assert_eq!(worker.receive().map(|(_, started)| started), Some(last));
        assert!(worker.receive().is_none());
        let stale = Plate::synthetic_for_test(&req.plan, &req.config, false)?;
        cadence.rendered(&worker.0, (generation, last), Ok(Some(stale)));
        worker.update(None);
        assert!(worker.0.events.drain_latest().is_none());
        worker.update(Some(req.clone()));
        let resumed = worker.0.state.lock().generation;
        let fresh = Plate::synthetic_for_test(&req.plan, &req.config, false)?;
        cadence.rendered(&worker.0, (resumed, last), Ok(Some(fresh)));
        assert!(worker.receive().is_some());
        Ok(())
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
        worker.refresh_backdrop();
        assert!(!worker.0.state.lock().refresh);
        assert!(worker.update(Some(req.clone())));
        worker.refresh_backdrop();
        assert!(worker.0.state.lock().refresh);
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
        mag.source = Some(Arc::new(MagnifierSource::new()));
        mag.retry_at = Some(Instant::now());
        assert!(mag.ensure_ready(1));
        assert_eq!(mag.fail_streak, 0);
        assert!(mag.retry_at.is_none());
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
