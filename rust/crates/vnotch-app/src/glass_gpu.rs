//! DXGI and WGC capture feeding liquid-rust on DX12.
use super::interaction::LensInput;
use super::{Plan, Plate, blur_sigma};
use crate::Result;
use parking_lot::Mutex;
#[cfg(test)]
use std::sync::Arc;
use std::sync::Weak;
use std::time::{Duration, Instant};
use vnotch_core::glass::{UiBatchBuilder, UiBatchStats, compute_rim_width};
use vnotch_core::settings::LiquidGlassConfig;
use vnotch_rust::sys::m12::gpu_glass::{
    CompositionFrame, GpuFrame, GpuGlass, LensGeometry, LiquidLens, WindowFrameWake,
};
use vnotch_rust::sys::m12::gpu_ui_batch::{GpuDriverKind, GpuUiBatchRenderer, GpuUiDrawReport};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED;

#[allow(
    clippy::cast_possible_truncation,
    reason = "D3D11 constant buffers use finite float32 values"
)]
pub(crate) fn scalar(value: f64) -> f32 {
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
        input.active, input.press, config.touch_light, input.flex,
        input.light.0, input.light.1, bend, f64::from(u8::from(config.bevel_mode >= 1)),
    ];
    let mut lens = constants.map(|v| [scalar(v), 0.0, 0.0, 0.0]);
    lens[2][1] = scalar(f64::from(plan.bleed));
    lens[3][1] = scalar(compute_rim_width(config.z_radius, scale, half));
    lens[15][3] = scalar(config.glow_weight.clamp(-1.0, 1.0));
    lens[17][1] = scalar(config.glow_edge0);
    lens[17][2] = scalar(1.0 / (config.glow_edge0 - config.glow_edge1).max(0.001));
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

pub(super) enum CaptureOutcome {
    Ready(Readback),
    Unchanged(Option<WindowFrameWake>),
    Pending,
    DesktopUnsupported,
}

pub(super) struct Readback {
    composition: Option<CompositionFrame>,
    pub(super) pixels: Vec<u8>,
    spare: Weak<Mutex<Vec<u8>>>,
}

impl Readback {
    #[cfg(test)]
    pub(super) fn new(spare: &Arc<Mutex<Vec<u8>>>, w: i32, h: i32) -> Result<Self> {
        let len = usize::try_from(w)?
            .checked_mul(usize::try_from(h)?)
            .and_then(|count| count.checked_mul(4))
            .ok_or("invalid glass readback size")?;
        let mut pixels = std::mem::take(&mut *spare.lock());
        pixels.resize(len, 0);
        Ok(Self {
            composition: None,
            pixels,
            spare: Arc::downgrade(spare),
        })
    }

    pub(super) fn into_plate(self, request: &super::worker::Request) -> Result<Plate> {
        if let Some(frame) = self.composition {
            return Plate::from_composition(&request.plan, &request.lighting(), frame);
        }
        let mut plate =
            Plate::from_rgba_bytes(&request.plan, &request.lighting(), self.pixels, true)?;
        if let Some(backdrop) = &mut plate.gpu {
            backdrop.spare = self.spare;
        }
        Ok(plate)
    }
}

fn validate_glass_readback(rgba: &[u8]) -> Result<()> {
    // Shader alpha is lens coverage, before the user's material opacity is applied.
    if rgba.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
        Ok(())
    } else {
        Err("DX12 glass readback has no lens coverage".into())
    }
}

pub(super) struct GpuLens {
    capture: GpuGlass,
    renderer: LiquidLens,
    composition: bool,
}

fn geometry(request: &super::worker::Request) -> Result<LensGeometry> {
    let plan = &request.plan;
    let (x, y, w, h) = plan.source;
    let (width, height) = plan.output_size();
    let pointer = request.input.pointer;
    Ok(LensGeometry {
        source: (u32::try_from(w)?, u32::try_from(h)?),
        rect: [
            scalar(plan.origin.0 - f64::from(x)),
            scalar(plan.origin.1 - f64::from(y)),
            scalar(plan.extent.0),
            scalar(plan.extent.1),
        ],
        output: (u32::try_from(width)?, u32::try_from(height)?),
        bleed: scalar(f64::from(plan.bleed)),
        scale: scalar(plan.map.out_scale),
        radii: [
            scalar(plan.map.top_corner_radius),
            scalar(plan.map.bottom_corner_radius),
        ],
        angle: scalar(
            f64::from(request.config.advanced.light_angle.unwrap_or(0))
                + (pointer.0 * 2. - 1.)
                    * f64::from(request.config.advanced.light_travel.unwrap_or(18))
                    * request.input.active,
        ),
        contact: (request.input.press > 0.01).then(|| [scalar(pointer.0), scalar(pointer.1)]),
        spotlight: plan.spotlight,
    })
}

impl GpuLens {
    pub(super) fn new(hwnd: isize) -> Result<Self> {
        let mut capture = GpuGlass::for_layered_window(hwnd)?;
        let renderer = LiquidLens::for_capture(&mut capture)?;
        Ok(Self {
            capture,
            renderer,
            composition: hwnd != 0,
        })
    }

    #[cfg(test)]
    pub(super) fn enable_composition(&mut self) {
        self.composition = true;
    }

    pub(super) fn reset(&mut self) {
        self.capture.reset();
        self.renderer.reset();
    }

    pub(super) const fn is_animating(&self) -> bool {
        self.renderer.is_animating()
    }

    pub(super) fn animate_capture(&mut self, request: &super::worker::Request) -> Result<Readback> {
        let frame = self
            .renderer
            .animate_capture(geometry(request)?, &request.lighting())?;
        self.read_frame(frame)
    }

    pub(super) fn render_desktop(
        &mut self,
        request: &super::worker::Request,
        force: bool,
    ) -> Result<CaptureOutcome> {
        let frame = self.capture_frame(request, force);
        let status = self.capture.render_desktop(&frame);
        self.render_capture(request, status, false)
    }

    pub(super) fn render_windows(
        &mut self,
        request: &super::worker::Request,
        force: bool,
    ) -> Result<CaptureOutcome> {
        let frame = self.capture_frame(request, force);
        let status = self.capture.render_windows(&frame);
        self.render_capture(request, status, true)
    }

    fn capture_frame(&mut self, request: &super::worker::Request, force: bool) -> GpuFrame {
        self.renderer.set_menu_composition(self.composition && request.plan.menu);
        let mut frame = shader_frame(&request.plan, &request.lighting(), request.input);
        frame.blur = 0.;
        frame.refract = if force { 2 } else { 0 };
        self.capture.set_interval(request.interval_ms);
        frame
    }

    fn render_capture(
        &mut self,
        request: &super::worker::Request,
        status: i32,
        windows: bool,
    ) -> Result<CaptureOutcome> {
        match status {
            0 => {}
            1 => {
                return Ok(CaptureOutcome::Unchanged(if windows {
                    self.capture.window_frame_signal()
                } else {
                    None
                }));
            }
            E_PENDING_HR => return Ok(CaptureOutcome::Pending),
            hr if !windows
                && hr == DXGI_ERROR_UNSUPPORTED.0
                && self.capture.capture_backend() == 0 =>
            {
                return Ok(CaptureOutcome::DesktopUnsupported);
            }
            hr => return Err(format!("Desktop capture failed ({hr:#010x})").into()),
        }
        if !self.capture.has_shared_frame() {
            self.wait_for_capture()?;
        }
        let frame = self.renderer.render_capture(
            geometry(request)?,
            &request.lighting(),
            &mut self.capture,
        )?;
        self.read_frame(frame).map(CaptureOutcome::Ready)
    }

    fn wait_for_capture(&mut self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_millis(100);
        loop {
            let wait = self.capture.wait_ready(4);
            if wait < 0 {
                return Err(format!("Capture fence failed ({wait:#010x})").into());
            }
            match self.capture.completion_ready() {
                0 => return Ok(()),
                1 if Instant::now() < deadline => std::thread::yield_now(),
                hr => {
                    self.reset();
                    return Err(format!("Backdrop readback failed ({hr:#010x})").into());
                }
            }
        }
    }

    pub(super) fn submit(
        &mut self,
        request: &super::worker::Request,
        source: &[u32],
        dirty: std::ops::Range<u32>,
    ) -> Result<Readback> {
        let g = geometry(request)?;
        self.renderer.set_menu_composition(self.composition && request.plan.menu);
        let frame = self.renderer.render_backdrop(
            g,
            &request.lighting(),
            (&mut self.capture, source_as_le_bytes(source), dirty),
        )?;
        self.read_frame(frame)
    }

    fn read_frame(&self, frame: CompositionFrame) -> Result<Readback> {
        if self.composition {
            return Ok(Readback {
                composition: Some(frame),
                pixels: Vec::new(),
                spare: Weak::new(),
            });
        }
        let pixels = frame.read_rgba()?;
        validate_glass_readback(&pixels)?;
        Ok(Readback {
            composition: None,
            pixels,
            spare: Weak::new(),
        })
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
    fn glass_readback_rejects_empty_coverage_but_accepts_black_pixels() {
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
}
