//! Native D3D11 lens. The same shader registers are packed in
//! LiquidGlassController.ProcessDesktopGpuFrame for the WPF presenter.
use super::interaction::LensInput;
use super::{BUFFER_SHRINK_FLOOR_BYTES, Plan, PlateBufferPool, blur_sigma, trim_oversized_vec};
use crate::Result;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};
use vnotch_core::glass::{UiBatchBuilder, UiBatchStats, compute_rim_width};
use vnotch_core::settings::LiquidGlassConfig;
use vnotch_rust::sys::m04::win32_misc::{
    cancel_waitable_timer, create_high_res_timer, set_waitable_timer, wait_for_any_of_two,
};
use vnotch_rust::sys::m12::gpu_glass::{GpuFrame, GpuGlass};
use vnotch_rust::sys::m12::gpu_ui_batch::{GpuDriverKind, GpuUiBatchRenderer, GpuUiDrawReport};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading::WaitForSingleObject;

#[allow(
    clippy::cast_possible_truncation,
    reason = "D3D11 constant buffers use finite float32 values"
)]
pub(super) fn scalar(value: f64) -> f32 {
    let value = value as f32;
    if value.is_finite() { value } else { 0.0 }
}

pub(crate) fn shader_frame(plan: &Plan, config: &LiquidGlassConfig, input: LensInput) -> GpuFrame {
    let (x, y, width, height) = plan.source;
    let map = &plan.map;
    let scale = map.out_scale;
    let half = f64::from(map.notch_w.min(map.notch_h)) * 0.5;
    let glow = config.specular * 1.15 + config.edge_highlight * 0.65 + config.glow_weight * 0.12;
    let bias = config.fresnel * 1.15 + config.edge_highlight * 0.40 + config.glow_bias.max(0.0);
    let bend = if config.refraction > 1e-4 {
        config.edge_bend.max(0.0) * (0.25 + 0.95 * config.refraction.clamp(0.0, 3.0))
    } else {
        0.0
    };
    // One line per four consecutive scalar registers, matching c0..c31 in the shader.
    #[rustfmt::skip]
    let constants = [
        f64::from(width), f64::from(height), plan.extent.0, plan.extent.1,
        plan.origin.0 - f64::from(x), plan.origin.1 - f64::from(y),
        map.bottom_corner_radius * scale, map.top_corner_radius * scale,
        config.power_factor, map.refraction_a, map.refraction_b, map.refraction_c,
        map.refraction_d, map.f_power, config.noise, glow.clamp(0.0, 2.5),
        bias.clamp(0.0, 2.5), map.distortion.clamp(0.0, 2.0), 0.0, map.chromatic_aberration.clamp(0.0, 2.0),
        1.0 + config.saturation, config.brightness, input.pointer.0, input.pointer.1,
        input.active, input.press, config.touch_light, 1.1,
        input.light.0, input.light.1, bend, f64::from(u8::from(config.bevel_mode >= 1)),
    ];
    let mut lens = constants.map(|v| [scalar(v), 0.0, 0.0, 0.0]);
    lens[2][1] = scalar(f64::from(plan.bleed));
    lens[3][1] = scalar(compute_rim_width(config.z_radius, scale, half));
    GpuFrame {
        x,
        y,
        width,
        height,
        blur: scalar(blur_sigma(config.blur_amount, scale)),
        // The worker already deduplicated the request, including material-only changes.
        refract: 1 | 2,
        lens,
    }
}

pub(super) fn source_as_le_bytes(source: &[u32]) -> &[u8] {
    const { assert!(cfg!(target_endian = "little")) };
    let byte_len = source.len().saturating_mul(std::mem::size_of::<u32>());
    // SAFETY: `source` is a valid slice of `u32` on little-endian Windows, `u8` has
    // alignment 1, and every `u32` bit pattern matches `u32::to_le_bytes()` in memory.
    unsafe { std::slice::from_raw_parts(source.as_ptr().cast::<u8>(), byte_len) }
}

const E_PENDING_HR: i32 = -2_147_483_638;
const FAST_READBACK_WAIT: Duration = Duration::from_micros(400);
const READBACK_RETRY_WAIT: Duration = Duration::from_micros(300);

pub(super) enum RetryTimer {
    Uninit,
    Ready(OwnedHandle),
    Unavailable,
}

impl RetryTimer {
    fn ensure_handle(&mut self) -> Option<HANDLE> {
        if matches!(self, Self::Uninit) {
            *self = match create_high_res_timer() {
                Ok(raw) => {
                    // SAFETY: M04 returns a newly created, valid waitable timer handle with
                    // ownership transferred to this `OwnedHandle`.
                    Self::Ready(unsafe { OwnedHandle::from_raw_handle(raw as _) })
                }
                Err(_) => Self::Unavailable,
            };
        }
        match self {
            Self::Ready(handle) => Some(handle.as_raw_handle()),
            Self::Uninit | Self::Unavailable => None,
        }
    }

    pub(super) fn wait(&mut self, duration: Duration) {
        self.wait_for_capture(duration, None);
    }

    pub(super) fn wait_for_capture(&mut self, duration: Duration, lens: Option<&GpuLens>) {
        if duration.is_zero() {
            return;
        }
        if let Some(raw) = self.ensure_handle() {
            let ticks = i64::try_from(duration.as_nanos().div_ceil(100))
                .unwrap_or(1)
                .max(1);
            if set_waitable_timer(raw as isize, -ticks) {
                let guard_ms = u32::try_from(duration.as_millis().saturating_add(5)).unwrap_or(5);
                if let Some(gpu) = lens {
                    let wake = gpu.device.window_wake_handle();
                    if wake != 0 {
                        match wait_for_any_of_two(wake, raw as isize, guard_ms) {
                            Ok(0) => {
                                let _ = cancel_waitable_timer(raw as isize);
                                return;
                            }
                            Ok(_) => return,
                            Err(error) => {
                                crate::media::report(format_args!("Glass capture wait: {error}"))
                            }
                        }
                    }
                }
                // SAFETY: `raw` is owned by `self` for the entire wait and was just armed above.
                let _ = unsafe { WaitForSingleObject(raw, guard_ms) };
                return;
            }
        }
        if duration <= Duration::from_millis(2) {
            std::thread::yield_now();
        } else {
            std::thread::sleep(duration);
        }
    }
}

pub(super) enum WindowGpuOutcome {
    Ready(Vec<u8>),
    Unchanged,
    Unsupported,
}

fn validate_glass_readback(bgra: &[u8]) -> Result<()> {
    // The shader writes coverage before material opacity is applied. A valid
    // lens has an interior even when the desktop behind it is solid black.
    if bgra.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0) {
        Ok(())
    } else {
        Err("D3D11 glass readback has no lens coverage".into())
    }
}

pub(super) struct GpuLens {
    device: GpuGlass,
    uploaded_len: usize,
    retry_timer: RetryTimer,
}

impl GpuLens {
    pub(super) fn new(hwnd: isize) -> Result<Self> {
        let device = GpuGlass::for_layered_window(hwnd)?;
        Ok(Self {
            device,
            uploaded_len: 0,
            retry_timer: RetryTimer::Uninit,
        })
    }

    pub(super) fn pause(&mut self) {
        self.device.reset();
        self.uploaded_len = 0;
    }

    pub(super) fn render_desktop(
        &mut self,
        request: &super::worker::Request,
        force: bool,
        pool: &PlateBufferPool,
    ) -> Result<Option<Vec<u8>>> {
        let plan = &request.plan;
        let mut frame = shader_frame(plan, &request.config, request.input);
        if !force {
            frame.refract &= !2;
        }
        self.device.set_interval(request.interval_ms);
        let (w, h) = plan.output_size();
        self.device.set_output_crop(Some((w, h)));
        self.uploaded_len = 0;
        match self.device.render_desktop(&frame) {
            0 => self.read_frame_pooled((w, h), pool).map(Some),
            1 => Ok(None),
            result => Err(format!("D3D11 desktop glass failed ({result:#010x})").into()),
        }
    }

    pub(super) fn render_windows(
        &mut self,
        request: &super::worker::Request,
        force: bool,
        pool: &PlateBufferPool,
    ) -> Result<WindowGpuOutcome> {
        let plan = &request.plan;
        let mut frame = shader_frame(plan, &request.config, request.input);
        if !force {
            frame.refract &= !2;
        }
        self.device.set_interval(request.interval_ms);
        let (w, h) = plan.output_size();
        self.device.set_output_crop(Some((w, h)));
        self.uploaded_len = 0;
        match self.device.render_windows(&frame) {
            0 => self
                .read_frame_pooled((w, h), pool)
                .map(WindowGpuOutcome::Ready),
            1 => Ok(WindowGpuOutcome::Unchanged),
            E_PENDING_HR => Ok(WindowGpuOutcome::Unsupported),
            result => Err(format!("D3D11 window glass failed ({result:#010x})").into()),
        }
    }

    pub(super) fn render(
        &mut self,
        request: &super::worker::Request,
        (source, same_pixels): (&[u32], bool),
        pool: &PlateBufferPool,
    ) -> Result<Option<Vec<u8>>> {
        let plan = &request.plan;
        if source.len() != plan.source_pixels()? {
            return Err("glass GPU input size does not match capture".into());
        }
        let mut frame = shader_frame(plan, &request.config, request.input);
        let (w, h) = plan.output_size();
        self.device.set_output_crop(Some((w, h)));
        if same_pixels && self.uploaded_len == source.len() {
            // The light can move while the desktop stays still. D3D verifies
            // the uploaded texture still matches the last submitted frame.
            frame.refract |= 4;
        }
        let stride = usize::try_from(frame.width)? * 4;
        match self
            .device
            .render_pixels(&frame, source_as_le_bytes(source), stride)
        {
            0 => {}
            1 => return Ok(None),
            result => {
                self.uploaded_len = 0;
                return Err(format!("D3D11 glass submission failed ({result:#010x})").into());
            }
        }
        self.uploaded_len = source.len();
        self.read_frame_pooled((w, h), pool).map(Some)
    }

    pub(super) fn has_oversized_staging(&self, w: i32, h: i32) -> bool {
        self.device.has_oversized_staging(w, h)
    }

    pub(super) fn trim_staging_for_crop(&mut self, w: i32, h: i32) {
        self.device.trim_staging_for_crop(w, h);
    }

    fn read_frame_pooled(&mut self, (w, h): (i32, i32), pool: &PlateBufferPool) -> Result<Vec<u8>> {
        let needed = usize::try_from(w)?
            .checked_mul(usize::try_from(h)?)
            .and_then(|n| n.checked_mul(4))
            .ok_or("D3D11 glass output buffer overflow")?;
        let mut output = pool.take_pixels(needed);
        match self.read_frame_into((w, h), &mut output) {
            Ok(()) => Ok(output),
            Err(err) => {
                pool.recycle_pixels(output);
                Err(err)
            }
        }
    }

    fn wait_readback_retry(&mut self, started: Instant, deadline: Instant) -> Result<()> {
        let now = Instant::now();
        if now >= deadline {
            self.device.reset();
            self.uploaded_len = 0;
            return Err("D3D11 glass readback timed out".into());
        }
        if now.saturating_duration_since(started) < FAST_READBACK_WAIT {
            std::hint::spin_loop();
            std::thread::yield_now();
        } else {
            let rem = deadline.saturating_duration_since(now);
            self.retry_timer.wait(rem.min(READBACK_RETRY_WAIT));
        }
        Ok(())
    }

    pub(super) fn read_frame_into(
        &mut self,
        (w, h): (i32, i32),
        output: &mut Vec<u8>,
    ) -> Result<()> {
        let needed = usize::try_from(w)?
            .checked_mul(usize::try_from(h)?)
            .and_then(|n| n.checked_mul(4))
            .ok_or("D3D11 glass output buffer overflow")?;
        if output.len() != needed {
            output.resize(needed, 0);
            trim_oversized_vec(output, BUFFER_SHRINK_FLOOR_BYTES);
        }
        let started = Instant::now();
        let deadline = started + Duration::from_millis(100);
        loop {
            let wait = self.device.wait_ready(2);
            if wait < 0 {
                return Err(format!("D3D11 glass fence failed ({wait:#010x})").into());
            }
            match self.device.read_bgra(w, h, output) {
                0 => return validate_glass_readback(output),
                1 => self.wait_readback_retry(started, deadline)?,
                hr => return Err(format!("D3D11 glass readback failed ({hr:#010x})").into()),
            }
        }
    }
}

/// Hardware-accelerated D3D11 UI batch executor paired with a reusable [`UiBatchBuilder`].
#[allow(
    dead_code,
    reason = "Additive GPU UI batch surface exposed for glass.rs/render.rs integration and tests"
)]
pub(crate) struct GpuUiSurface {
    renderer: GpuUiBatchRenderer,
    batch: UiBatchBuilder,
}

#[allow(
    dead_code,
    reason = "Additive GPU UI batch surface exposed for glass.rs/render.rs integration and tests"
)]
impl GpuUiSurface {
    /// Initializes a standalone D3D11 instanced SDF renderer (Hardware with WARP fallback).
    pub(crate) fn new() -> Result<Self> {
        let renderer = GpuUiBatchRenderer::new()?;
        Ok(Self {
            renderer,
            batch: UiBatchBuilder::with_capacity(512, 4),
        })
    }

    /// Resets the internal [`UiBatchBuilder`] for the next frame with zero heap reallocations.
    pub(crate) fn begin_frame(&mut self) {
        self.batch.clear();
    }

    /// Returns a shared reference to the internal frame batch builder.
    #[must_use]
    pub(crate) const fn batch(&self) -> &UiBatchBuilder {
        &self.batch
    }

    /// Returns a mutable reference to the internal frame batch builder.
    pub(crate) const fn batch_mut(&mut self) -> &mut UiBatchBuilder {
        &mut self.batch
    }

    /// Returns the active D3D11 driver kind (`Hardware`, `Warp`, or `External`).
    #[must_use]
    pub(crate) const fn driver_kind(&self) -> GpuDriverKind {
        self.renderer.driver_kind()
    }

    /// Returns current frame batching metrics (`draw_calls`, `instance_count`, `culled_count`).
    #[must_use]
    pub(crate) fn stats(&self) -> UiBatchStats {
        self.batch.stats()
    }

    /// Uploads a premultiplied RGBA8 texture atlas under `atlas_id`.
    pub(crate) fn upload_atlas_rgba8(
        &mut self,
        atlas_id: u32,
        size: (u32, u32),
        premultiplied_rgba: &[u8],
    ) -> Result<()> {
        self.renderer
            .upload_atlas_rgba8(atlas_id, size, premultiplied_rgba)?;
        Ok(())
    }

    /// Uploads a single-channel R8 alpha-mask atlas (icons/glyphs) under `atlas_id`.
    pub(crate) fn upload_atlas_r8(
        &mut self,
        atlas_id: u32,
        size: (u32, u32),
        alpha: &[u8],
    ) -> Result<()> {
        self.renderer.upload_atlas_r8(atlas_id, size, alpha)?;
        Ok(())
    }

    /// Submits the internal [`UiBatchBuilder`] onto the GPU target in 1–2 `DrawInstanced` calls.
    pub(crate) fn render(
        &mut self,
        viewport: (u32, u32),
        clear_rgba: Option<[f32; 4]>,
    ) -> Result<GpuUiDrawReport> {
        let report = self
            .renderer
            .render_to_internal_target(viewport, clear_rgba, &self.batch)?;
        Ok(report)
    }

    /// Submits an externally recorded [`UiBatchBuilder`] (for example from `Canvas::with_batch`).
    pub(crate) fn render_batch(
        &mut self,
        viewport: (u32, u32),
        clear_rgba: Option<[f32; 4]>,
        batch: &UiBatchBuilder,
    ) -> Result<GpuUiDrawReport> {
        let report = self
            .renderer
            .render_to_internal_target(viewport, clear_rgba, batch)?;
        Ok(report)
    }

    /// Reads tightly packed BGRA8 pixels back from the GPU render target into `out`.
    pub(crate) fn readback_bgra(&mut self, out: &mut Vec<u8>) -> Result<(u32, u32)> {
        let size = self.renderer.readback_bgra(out)?;
        Ok(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glass::Placement;
    use crate::motion::MainView;

    #[test]
    fn glass_readback_rejects_missing_alpha_but_accepts_a_black_desktop() {
        assert!(validate_glass_readback(&[0; 16]).is_err());
        assert!(validate_glass_readback(&[0, 0, 0, 0, 0, 0, 0, 255]).is_ok());
    }

    #[test]
    fn physical_lens_offsets_follow_negative_monitor_origins() -> Result<()> {
        let mut view = MainView::new(crate::Layout {
            island: true,
            widget: false,
        })?;
        let config = LiquidGlassConfig {
            use_gpu_refraction: true,
            blur_amount: 1.0,
            ..Default::default()
        };
        let mut frame = view.frame(0.0);
        frame.width = 221.0;
        frame.radius = 19.315;
        let plan = Plan::new(
            &frame,
            &config,
            Placement {
                scale: 1.25,
                center: (-960, -1080),
                desktop: (-1920, -1080, 3840, 2160),
                island: true,
            },
        )?;
        let gpu = shader_frame(&plan, &config, LensInput::SHADER_DEFAULTS);
        assert_eq!(gpu.lens[2][0].to_bits(), 276.25_f32.to_bits());
        assert_eq!(gpu.lens[5][0].to_bits(), 10.0_f32.to_bits());
        assert_eq!(
            gpu.lens[4][0].to_bits(),
            scalar(-1098.125 - f64::from(gpu.x)).to_bits()
        );
        assert_eq!(
            gpu.lens[6][0].to_bits(),
            scalar(frame.radius * 1.25).to_bits()
        );
        assert_eq!(gpu.lens[2][1].to_bits(), 0.0_f32.to_bits());
        assert_eq!(gpu.blur.to_bits(), 35.0_f32.to_bits());
        assert!(gpu.lens[3][1] > 0.0);
        assert_eq!(gpu.refract & 1, 1);
        Ok(())
    }

    #[test]
    fn gpu_ui_surface_renders_canvas_batched_sdf_and_shadow_in_two_draw_calls() -> Result<()> {
        let mut surface = GpuUiSurface::new()?;
        let atlas = [255_u8; 64];
        surface.upload_atlas_r8(1, (8, 8), &atlas)?;

        let mut font = crate::text::Font::new(96)?;
        let mut dummy_img = image::RgbaImage::new(256, 128);
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: 256,
            bottom: 128,
        };
        let mut canvas = crate::canvas::Canvas {
            target: crate::canvas::Target {
                clip,
                image: &mut dummy_img,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            },
            font: &mut font,
        };

        surface.begin_frame();
        {
            let mut batched = canvas.with_batch(surface.batch_mut());
            batched.radial_glow((64.0, 64.0), 40.0, [220, 100, 30]);
            batched.fill([128.0, 24.0, 96.0, 80.0], 16.0, [50, 150, 240]);
            batched.textured_quad(
                [156.0, 48.0, 40.0, 32.0],
                [0.0, 0.0, 1.0, 1.0],
                (1, crate::canvas::WHITE, true),
            );
        }

        let report = surface.render((256, 128), Some([0.0; 4]))?;
        assert_eq!(report.instance_count, 3);
        assert!(report.draw_calls <= 2);

        let mut bgra = Vec::new();
        let (w, h) = surface.readback_bgra(&mut bgra)?;
        assert_eq!((w, h), (256, 128));
        let px = |x: u32, y: u32| -> [u8; 4] {
            let idx = ((y * w + x) * 4) as usize;
            [bgra[idx], bgra[idx + 1], bgra[idx + 2], bgra[idx + 3]]
        };
        // Shadow glow center is visibly non-zero.
        assert!(px(64, 64)[3] > 180);
        // Rounded rect interior is solid RGB(50, 150, 240) -> BGRA(240, 150, 50, 255).
        let rect_px = px(140, 64);
        assert!(rect_px[0] >= 235 && rect_px[1] >= 145 && rect_px[2] <= 55 && rect_px[3] == 255);
        // Rounded rect outside corner arc is carved transparent.
        assert_eq!(px(129, 25), [0, 0, 0, 0]);
        // Atlas textured quad renders solid white on top.
        assert_eq!(px(176, 64), [255, 255, 255, 255]);
        Ok(())
    }

    #[test]
    fn retry_timer_waits_sub_millisecond_without_quantum_stall() {
        let mut timer = RetryTimer::Uninit;
        // Warm up once, then verify 3 consecutive sub-ms waits stay far below 15.6 ms quantum.
        timer.wait(READBACK_RETRY_WAIT);
        let started = Instant::now();
        for _ in 0..3 {
            timer.wait(READBACK_RETRY_WAIT);
        }
        assert!(
            started.elapsed() < Duration::from_millis(12),
            "3x 300us readback retry waits took {:?} (expected sub-12ms)",
            started.elapsed()
        );
    }
}
