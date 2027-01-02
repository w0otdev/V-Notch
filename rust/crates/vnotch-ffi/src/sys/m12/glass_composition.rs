use liquid_rust::{Glass, Material, Rect, Renderer, Scene, Shape};
use std::sync::Arc;
use vnotch_core::settings::LiquidGlassConfig;
use wgpu::{TextureFormat as Format, TextureUsages as Usage};
use windows::Win32::Foundation::{E_FAIL, HWND};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::{Error, Interface, Result};

#[path = "glass_shared.rs"]
mod shared;
pub(super) use shared::SharedCapture;

/// Maps visible plate pixels to the full-resolution lens, including the animation border.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensSampling {
    /// Physical origin of the rendered lens in the fitted plate.
    pub offset: [f32; 2],
    /// Source texels per destination pixel.
    pub step: [f32; 2],
    /// Premultiplied material opacity.
    pub opacity: f32,
    /// Maximum dimming for bright media.
    pub dimming: f32,
}

/// Live shell geometry and lighting in window-local physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompositionLayout {
    /// Center of the live shell.
    pub center: [f32; 2],
    /// Half width and height of the live shell.
    pub half_size: [f32; 2],
    /// Upper and lower corner radii.
    pub radii: [f32; 2],
    /// Superellipse exponent.
    pub power: f32,
    /// Physical pixels per DIP.
    pub scale: f32,
    /// Snapped left, top, width, and height of the lens.
    pub plate: [f32; 4],
    /// Horizontal limits of the shadow.
    pub columns: [f32; 2],
    /// Fitted texture mapping.
    pub sampling: LensSampling,
    /// Spotlight uses a separate edge and shadow response.
    pub spotlight: bool,
    /// Opacity of the exterior shadow.
    pub shadow: f32,
    /// Shadow profile scale relative to 20 DIPs.
    pub normalization: f32,
    /// Notch pointer glow.
    pub glow: f32,
    /// Strength of the backdrop protection for Spotlight and popup labels.
    pub readability: f32,
    /// Origin, spacing and dimensions of the adaptive luminance samples.
    pub light_grid: ([u32; 4], (u32, u32)),
    /// Spotlight transition opacity.
    pub fade: f32,
    /// Flip the entire visual for RTL presentation.
    pub mirrored: bool,
    /// Trigger bounds, fusion spacing, content opacity and white-backdrop dispersion.
    pub menu: Option<([f32; 4], f32, f32, f32)>,
}

/// Physical coordinates of one lens within the captured desktop.
#[derive(Clone, Copy)]
pub struct LensGeometry {
    /// Captured BGRA dimensions.
    pub source: (u32, u32),
    /// Physical top left and extent relative to the capture.
    pub rect: [f32; 4],
    /// Width and height of the fitted frame including motion margins.
    pub output: (u32, u32),
    /// Animation border in pixels.
    pub bleed: f32,
    /// Pixels per point.
    pub scale: f32,
    /// Upper and lower radii in points.
    pub radii: [f32; 2],
    /// Direction of incident light in degrees.
    pub angle: f32,
    /// Normalized contact while a pointer is pressed.
    pub contact: Option<[f32; 2]>,
    /// Search bar material.
    pub spotlight: bool,
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "WGSL material parameters are f32"
)]
fn scalar(value: f64) -> f32 {
    value as f32
}

fn percent(value: i32) -> f32 {
    scalar(f64::from(value.clamp(0, 100)) / 100.)
}

fn failure(err: impl std::fmt::Display) -> Error {
    Error::new(E_FAIL, format!("Liquid Glass DX12: {err}"))
}

struct Context {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    submission: std::sync::Mutex<()>,
    renderers: std::sync::Mutex<Vec<Arc<std::sync::Mutex<StreamRenderer>>>>,
    foreground: std::sync::OnceLock<(Format, wgpu::RenderPipeline)>,
}

impl Context {
    fn new(display: Option<windows::Win32::Foundation::LUID>) -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = if let Some(luid) = display {
            pollster::block_on(instance.enumerate_adapters(wgpu::Backends::DX12))
                .into_iter()
                .find(|adapter| shared::matches(adapter, luid))
                .ok_or(E_FAIL)?
        } else {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            }))
            .map_err(failure)?
        };
        let descriptor = wgpu::DeviceDescriptor {
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            #[cfg(test)]
            required_features: adapter.features()
                & (wgpu::Features::TIMESTAMP_QUERY
                    | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
            ..Default::default()
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&descriptor)).map_err(failure)?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            submission: std::sync::Mutex::new(()),
            renderers: std::sync::Mutex::new(Vec::new()),
            foreground: std::sync::OnceLock::new(),
        })
    }

    fn renderer(&self) -> Result<Arc<std::sync::Mutex<StreamRenderer>>> {
        let idle = self
            .renderers
            .lock()
            .map_err(failure)?
            .iter()
            .find(|entry| Arc::strong_count(entry) == 1)
            .cloned();
        if let Some(renderer) = idle {
            return Ok(renderer);
        }
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let renderer = Renderer::new(&self.device, Format::Rgba8UnormSrgb);
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(failure(error));
        }
        let stream = Arc::new(std::sync::Mutex::new(StreamRenderer {
            renderer,
            content: None,
        }));
        let mut cache = self.renderers.lock().map_err(failure)?;
        if cache.len() < 3 {
            cache.push(Arc::clone(&stream));
        }
        Ok(stream)
    }

    fn submit(&self, command: wgpu::CommandBuffer) -> Result<()> {
        let _guard = self.submission.lock().map_err(failure)?;
        self.queue.submit([command]);
        Ok(())
    }

    fn texture(&self, size: (u32, u32), format: Format, usage: Usage) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("V-Notch glass"),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: if format == Format::Rgba8UnormSrgb {
                &[Format::Rgba8Unorm]
            } else {
                &[]
            },
        })
    }

    fn upload(&self, tex: &wgpu::Texture, data: &[u8], rows: std::ops::Range<u32>) -> Result<()> {
        let pitch = tex.width() * 4;
        if rows.end > tex.height()
            || rows.start > rows.end
            || data.len() < (rows.end as usize * pitch as usize)
        {
            return Err(failure("invalid upload bounds"));
        }
        if !rows.is_empty() {
            let mut dst = tex.as_image_copy();
            dst.origin.y = rows.start;
            self.queue.write_texture(
                dst,
                &data[rows.start as usize * pitch as usize..rows.end as usize * pitch as usize],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
                extent((tex.width(), rows.end - rows.start)),
            );
        }
        Ok(())
    }
}

fn surface_height((width, rows): (u32, u32), bytes: usize, limit: u32) -> u32 {
    let backing_rows = u32::try_from(bytes / (width as usize * 4)).unwrap_or(limit);
    backing_rows
        .max(rows)
        .min(limit)
        .next_multiple_of(128)
        .min(limit)
}

fn extent((width, height): (u32, u32)) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

struct StreamRenderer {
    renderer: Renderer,
    content: Option<wgpu::TextureView>,
}

impl StreamRenderer {
    fn render_plate(
        &mut self,
        ctx: &Context,
        encoder: &mut wgpu::CommandEncoder,
        (content, target): (&wgpu::TextureView, &wgpu::Texture),
        (g, changed, scene): (LensGeometry, bool, &Scene),
    ) {
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        self.render(
            ctx,
            encoder,
            (
                liquid_rust::Frame {
                    content,
                    target: &view,
                    size: g.source,
                    scale: g.scale,
                    content_changed: changed,
                },
                scene,
            ),
        );
    }

    fn render(
        &mut self,
        ctx: &Context,
        encoder: &mut wgpu::CommandEncoder,
        (mut frame, scene): (liquid_rust::Frame<'_>, &Scene),
    ) {
        frame.content_changed |= self.content.as_ref() != Some(frame.content);
        self.renderer
            .render(&ctx.device, &ctx.queue, encoder, &frame, scene);
        self.content = Some(frame.content.clone());
    }
}

/// One capture stream, with its own content pyramid and retained output textures.
pub struct LiquidLens {
    menu_composition: bool,
    context: Arc<Context>,
    renderer: Arc<std::sync::Mutex<StreamRenderer>>,
    optics: Optics,
    uploads: wgpu::util::StagingBelt,
    input: Option<Arc<wgpu::TextureView>>,
    captures: Vec<Arc<wgpu::TextureView>>,
    pool: Vec<Arc<wgpu::Texture>>,
}

/// A complete submission retained until presentation or software handoff.
#[derive(Clone)]
pub struct CompositionFrame {
    deferred: Option<Arc<std::sync::atomic::AtomicBool>>,
    context: Arc<Context>,
    renderer: Arc<std::sync::Mutex<StreamRenderer>>,
    target: Arc<wgpu::Texture>,
    geometry: LensGeometry,
    expansion: f32,
    capture: Arc<wgpu::TextureView>,
    material: Material,
    appearance: liquid_rust::Appearance,
}

struct Optics {
    scene: Scene,
    id: liquid_rust::GlassId,
    trigger: Option<liquid_rust::GlassId>,
    last: Option<std::time::Instant>,
    pressed: bool,
    moving: bool,
}

impl Optics {
    fn new() -> Self {
        Self::with_trigger(None)
    }

    fn with_trigger(spacing: Option<f32>) -> Self {
        let mut scene = Scene::new();
        scene.physics = false;
        let mut panel = Glass::new(Rect::new(0., 0., 1., 1.)).interactive();
        let trigger = spacing.map(|spacing| {
            let group = scene.add_container(spacing, 1);
            panel.container = Some(group);
            scene.add(Glass::new(panel.frame).container(group))
        });
        let id = scene.add(panel);
        scene.update(0.);
        scene.physics = true;
        Self {
            scene,
            id,
            trigger,
            last: None,
            pressed: false,
            moving: false,
        }
    }

    fn expansion(&self, g: LensGeometry) -> f32 {
        let extra = (g.radii[1] - g.radii[0]).max(0.);
        let budget = (g.rect[2] / g.scale).min(g.rect[3] / g.scale + extra) * 0.5;
        let (base, _) = liquid_rust::smooth_corner(g.radii[1], liquid_rust::IOS_SMOOTHING, budget);
        self.scene
            .current_corner(self.id)
            .filter(|_| base > 0.)
            .map_or(1., |(radius, _)| radius / base)
    }

    fn update(&mut self, geometry: LensGeometry, material: Material) {
        let [left, top, width, height] = geometry.rect.map(|v| v / geometry.scale);
        let radius = geometry.radii[1];
        let above = (radius - geometry.radii[0]).max(0.);
        self.scene
            .place(self.id, Rect::new(left, top - above, width, height + above));
        self.scene.set_shape(self.id, Shape::Rounded(radius));
        self.scene.set_material(self.id, material);
        self.scene.set_light_angle(geometry.angle);
        if let Some([x, y]) = geometry.contact {
            let point = liquid_rust::Vec2::new(left + width * x, top + height * y);
            if self.pressed {
                self.scene.pointer_move(point);
            } else {
                self.pressed = self.scene.pointer_down(point).is_some();
            }
        } else if self.pressed {
            self.scene.pointer_up();
            self.pressed = false;
        }
        let now = std::time::Instant::now();
        let elapsed = self
            .last
            .replace(now)
            .map_or(0., |last| now.duration_since(last).as_secs_f32());
        self.moving = self.scene.update(elapsed);
    }
}

impl LiquidLens {
    /// Creates the crate renderer on a DX12-only adapter.
    ///
    /// # Errors
    /// Returns an error if adapter, device or shader initialization fails.
    pub fn new() -> Result<Self> {
        Self::with_context(Self::context_for(None)?)
    }

    /// Pairs a layered capture with its display GPU when shared fences are supported.
    ///
    /// # Errors
    /// Returns an error if the renderer cannot be created or a capture is in flight.
    pub fn for_capture(capture: &mut super::GpuGlass) -> Result<Self> {
        if capture.presentation_device.is_some()
            || capture.state.has(super::FrameRenderState::PENDING)
        {
            return Err(E_FAIL.into());
        }
        // SAFETY: the capture owns its DXGI adapter for this call.
        let luid = unsafe { capture.adapter.GetDesc1()? }.AdapterLuid;
        let context = Self::context_for(Some(luid)).or_else(|_| Self::context_for(None))?;
        let lens = Self::with_context(context)?;
        capture.shared_capture = match SharedCapture::new(&lens.context, capture) {
            Ok(bridge) => Some(bridge),
            Err(error) => {
                super::report_glass_error("shared capture unavailable, using staging", &error);
                None
            }
        };
        Ok(lens)
    }

    fn context_for(display: Option<windows::Win32::Foundation::LUID>) -> Result<Arc<Context>> {
        static SHARED: std::sync::Mutex<Vec<std::sync::Weak<Context>>> =
            std::sync::Mutex::new(Vec::new());
        let mut shared = SHARED.lock().map_err(failure)?;
        shared.retain(|entry| entry.strong_count() != 0);
        if let Some(context) = shared
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .find(|ctx| display.is_none_or(|luid| shared::matches(&ctx.adapter, luid)))
        {
            return Ok(context);
        }
        let context = Arc::new(Context::new(display)?);
        shared.push(Arc::downgrade(&context));
        Ok(context)
    }

    fn with_context(context: Arc<Context>) -> Result<Self> {
        let renderer = context.renderer()?;
        Ok(Self {
            menu_composition: false,
            uploads: wgpu::util::StagingBelt::new(context.device.clone(), 512 * 1024),
            context,
            renderer,
            optics: Optics::new(),
            input: None,
            captures: Vec::new(),
            pool: Vec::new(),
        })
    }

    /// Lets a morphing menu render the captured texture at its final viewport.
    pub const fn set_menu_composition(&mut self, enabled: bool) {
        self.menu_composition = enabled;
    }

    /// Invalidates content after a capture interruption.
    pub fn reset(&mut self) {
        self.optics = Optics::new();
        self.input = None;
        self.captures.clear();
    }

    /// Whether the light or press springs need another frame.
    #[must_use]
    pub const fn is_animating(&self) -> bool {
        self.optics.moving
    }

    /// Advances the optics over the last completed desktop capture.
    ///
    /// # Errors
    /// Returns an error if the retained texture belongs to a different source.
    pub fn animate_capture(
        &mut self,
        geometry: LensGeometry,
        config: &LiquidGlassConfig,
    ) -> Result<CompositionFrame> {
        let content = self.input.as_ref().ok_or(E_FAIL)?.texture();
        if content.size() != extent(geometry.source) || content.format() != Format::Rgba8UnormSrgb {
            return Err(failure("invalid retained desktop capture"));
        }
        let encoder = self
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.submit(geometry, config, (encoder, false, None))
    }

    /// Renders dirty rows of a tightly packed BGRA capture.
    ///
    /// # Errors
    /// Returns an error for invalid texture dimensions, row ranges or staging failures.
    pub fn render(
        &mut self,
        geometry: LensGeometry,
        config: &LiquidGlassConfig,
        (pixels, dirty): (&[u8], std::ops::Range<u32>),
    ) -> Result<CompositionFrame> {
        let size = geometry.source;
        if pixels.len() as u64 != (u64::from(size.0) * u64::from(size.1)).saturating_mul(4)
            || dirty.end > size.1
            || dirty.start > dirty.end
        {
            return Err(failure("invalid BGRA capture"));
        }
        let replaced = self.prepare(geometry, Format::Bgra8UnormSrgb)?;
        let rows = if replaced { 0..size.1 } else { dirty };
        let width = size.0 as usize * 4;
        let source = &pixels[rows.start as usize * width..rows.end as usize * width];
        let mut encoder = self
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if !rows.is_empty() {
            self.upload(&mut encoder, rows.clone(), |mapped, pitch| {
                if width == pitch {
                    mapped.copy_from_slice(source);
                } else {
                    for (i, row) in source.chunks_exact(width).enumerate() {
                        let start = i * pitch;
                        mapped.slice(start..start + width).copy_from_slice(row);
                    }
                }
                Ok(())
            })?;
        }
        self.submit(geometry, config, (encoder, !rows.is_empty(), None))
    }

    /// Publishes full BGRA frames through the paired texture and uploads partial changes by row.
    ///
    /// # Errors
    /// Returns an error if the supplied frame or device is invalid.
    pub fn render_backdrop(
        &mut self,
        geometry: LensGeometry,
        config: &LiquidGlassConfig,
        (capture, pixels, dirty): (&mut super::GpuGlass, &[u8], std::ops::Range<u32>),
    ) -> Result<CompositionFrame> {
        if dirty != (0..geometry.source.1) || capture.shared_capture.is_none() {
            return self.render(geometry, config, (pixels, dirty));
        }
        self.validate(geometry)?;
        if capture.state.has(super::FrameRenderState::PENDING) {
            return Err(E_FAIL.into());
        }
        let bridge = capture.shared_capture.as_mut().ok_or(E_FAIL)?;
        let uploaded = bridge.upload_bgra(geometry.source, pixels);
        if let Err(error) = uploaded {
            super::report_glass_error("shared upload unavailable, using staging", &error);
            capture.shared_capture = None;
            return self.render(geometry, config, (pixels, dirty));
        }
        self.submit_shared(geometry, config, bridge)
    }

    fn submit_shared(
        &mut self,
        geometry: LensGeometry,
        config: &LiquidGlassConfig,
        bridge: &mut SharedCapture,
    ) -> Result<CompositionFrame> {
        self.validate(geometry)?;
        let source = bridge.source(&self.context)?;
        if self
            .input
            .as_ref()
            .is_none_or(|view| view.texture().size() != extent(geometry.source))
        {
            self.pool.clear();
        }
        self.captures.clear();
        self.input = Some(source);
        let encoder = self
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.submit(geometry, config, (encoder, true, Some(bridge)))
    }

    /// Consumes a fenced GPU capture or a completed staging transfer.
    ///
    /// # Errors
    /// Returns an error for an incomplete capture, incompatible dimensions or failed mapping.
    pub fn render_capture(
        &mut self,
        geometry: LensGeometry,
        config: &LiquidGlassConfig,
        capture: &mut super::GpuGlass,
    ) -> Result<CompositionFrame> {
        let (width, height) = geometry.source;
        if capture.presentation_device.is_some()
            || capture.track.pending_w != width.cast_signed()
            || capture.track.pending_h != height.cast_signed()
            || (!capture.has_shared_frame() && capture.completion_ready() != super::S_OK.0)
        {
            return Err(failure("incomplete or mismatched RGBA capture"));
        }
        if let Some(bridge) = &mut capture.shared_capture
            && bridge.pending()
        {
            let frame = self.submit_shared(geometry, config, bridge)?;
            capture.state.set(super::FrameRenderState::PENDING, false);
            return Ok(frame);
        }
        self.prepare(geometry, Format::Rgba8UnormSrgb)?;
        let encoder = self.stage_capture(capture, geometry.source)?;
        capture.state.set(super::FrameRenderState::PENDING, false);
        self.submit(geometry, config, (encoder, true, None))
    }

    fn stage_capture(
        &mut self,
        capture: &super::GpuGlass,
        (width, height): (u32, u32),
    ) -> Result<wgpu::CommandEncoder> {
        let mut encoder = self
            .context
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.upload(&mut encoder, 0..height, |mapped, pitch| {
            let _guard = capture.shared_device.commands.lock();
            let result = capture
                .cross_adapter
                .with_readback(&capture.context, 0, |source| {
                    // SAFETY: the completed rectangle matches the upload and remains mapped during the copy.
                    unsafe {
                        super::visit_mapped_rows(
                            source,
                            width as usize * 4,
                            height as usize,
                            |i, row| {
                                let start = i * pitch;
                                mapped.slice(start..start + row.len()).copy_from_slice(row);
                            },
                        )
                    }
                });
            result.ok()
        })?;
        Ok(encoder)
    }

    fn validate(&self, g: LensGeometry) -> Result<()> {
        let ctx = &self.context;
        let size = g.source;
        let limit = ctx.device.limits().max_texture_dimension_2d;
        if ![size.0, size.1, g.output.0, g.output.1]
            .iter()
            .all(|v| (1..=limit).contains(v))
            || !g.scale.is_finite()
            || g.scale <= 0.
        {
            return Err(failure("invalid lens size"));
        }
        Ok(())
    }

    fn prepare(&mut self, g: LensGeometry, format: Format) -> Result<bool> {
        self.validate(g)?;
        let ctx = &self.context;
        let size = g.source;
        if self
            .input
            .as_ref()
            .is_none_or(|v| v.texture().size() != extent(size) || v.texture().format() != format)
        {
            self.captures.clear();
            self.input = Some(Self::capture_texture(ctx, &mut self.captures, size, format));
            self.pool.clear();
            return Ok(true);
        }
        Ok(false)
    }

    fn capture_texture(
        ctx: &Context,
        captures: &mut Vec<Arc<wgpu::TextureView>>,
        size: (u32, u32),
        format: Format,
    ) -> Arc<wgpu::TextureView> {
        if let Some(free) = captures.iter().find(|v| Arc::strong_count(v) == 1) {
            return Arc::clone(free);
        }
        let texture = ctx.texture(
            size,
            format,
            Usage::TEXTURE_BINDING | Usage::COPY_DST | Usage::COPY_SRC,
        );
        let view = Arc::new(texture.create_view(&wgpu::TextureViewDescriptor::default()));
        captures.push(Arc::clone(&view));
        view
    }

    fn fork_capture(
        (ctx, captures): (&Context, &mut Vec<Arc<wgpu::TextureView>>),
        previous: &mut Arc<wgpu::TextureView>,
        encoder: &mut wgpu::CommandEncoder,
        height: u32,
    ) {
        if !captures.is_empty() && Arc::strong_count(previous) <= 2 {
            return;
        }
        let size = previous.texture().size();
        let next = Self::capture_texture(
            ctx,
            captures,
            (size.width, size.height),
            previous.texture().format(),
        );
        if height != size.height {
            encoder.copy_texture_to_texture(
                previous.texture().as_image_copy(),
                next.texture().as_image_copy(),
                size,
            );
        }
        *previous = next;
    }

    fn upload(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        dirty: std::ops::Range<u32>,
        write: impl FnOnce(&mut wgpu::BufferViewMut, usize) -> Result<()>,
    ) -> Result<()> {
        let content = self.input.as_ref().ok_or(E_FAIL)?;
        let size = content.texture().size();
        let width = size.width * 4;
        let pitch = width.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let height = dirty.end - dirty.start;
        let bytes = wgpu::BufferSize::new(u64::from(pitch) * u64::from(height)).ok_or(E_FAIL)?;
        let alignment = wgpu::BufferSize::new(512).ok_or(E_FAIL)?;
        let upload = self.uploads.allocate(bytes, alignment);
        {
            let mut mapped = upload.get_mapped_range_mut().map_err(failure)?;
            write(&mut mapped, pitch as usize)?;
        }
        let input = self.input.as_mut().ok_or(E_FAIL)?;
        Self::fork_capture((&self.context, &mut self.captures), input, encoder, height);
        let mut destination = input.texture().as_image_copy();
        destination.origin.y = dirty.start;
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: upload.buffer(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: upload.offset(),
                    bytes_per_row: Some(pitch),
                    rows_per_image: None,
                },
            },
            destination,
            extent((size.width, height)),
        );
        self.uploads.finish_and_recall_on_submit(encoder);
        Ok(())
    }

    fn target(&mut self, size: (u32, u32)) -> Arc<wgpu::Texture> {
        if let Some(free) = self.pool.iter().find(|t| Arc::strong_count(t) == 1) {
            Arc::clone(free)
        } else {
            let tex = Arc::new(self.context.texture(
                size,
                Format::Rgba8UnormSrgb,
                Usage::TEXTURE_BINDING | Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
            ));
            self.pool.push(Arc::clone(&tex));
            tex
        }
    }

    fn appearance(config: &LiquidGlassConfig) -> liquid_rust::Appearance {
        liquid_rust::Appearance {
            dark: config.advanced.dark_face.unwrap_or(config.dark_glass),
            transparency: scalar(config.glass_tint.clamp(0., 1.)),
            reduce_transparency: config.advanced.reduce_transparency.unwrap_or(false),
            increase_contrast: config.advanced.increase_contrast.unwrap_or(false),
            reduce_motion: config.advanced.reduce_motion.unwrap_or(false),
            adapt_to_content: config.advanced.adapt_to_content.unwrap_or(true),
        }
    }

    fn material(spotlight: bool, config: &LiquidGlassConfig) -> Material {
        let mut material = if config.variant == 1 || spotlight {
            Material::clear()
        } else {
            Material::regular()
        };
        let defaults = vnotch_core::settings::LiquidGlassConfig::default();
        material.frost *= scalar(config.blur_amount / defaults.blur_amount);
        let advanced = &config.advanced;
        material.dim = percent(config.dim_percent(config.dark_glass));
        material.adaptive = advanced.adaptive.unwrap_or(material.adaptive);
        material.refraction *= scalar(config.refraction);
        material.dispersion *= scalar(config.chromatic_aberration / defaults.chromatic_aberration);
        material.depth *= scalar(config.z_radius / defaults.z_radius);
        material.splay *= scalar((config.edge_bend / defaults.edge_bend).clamp(0., 5.));
        material.rim *= scalar(config.edge_highlight / defaults.edge_highlight);
        material.edge += scalar(config.fresnel * 0.25);
        material.specular = (material.specular + scalar(config.specular)).min(1.);
        material.shadow.opacity = 0.;
        material.shadow.offset_y = scalar(f64::from(advanced.shadow_offset.unwrap_or(0)));
        if let Some(strength) = advanced.tint_strength.filter(|value| *value > 0) {
            let channel =
                |value: Option<i32>| scalar(f64::from(value.unwrap_or(255).clamp(0, 255)) / 255.);
            material.tint = Some(liquid_rust::Color {
                r: channel(advanced.tint_red),
                g: channel(advanced.tint_green),
                b: channel(advanced.tint_blue),
                a: percent(strength),
            });
        }
        Self::apply_tones(&mut material, config);
        material
    }

    fn apply_tones(material: &mut Material, config: &LiquidGlassConfig) {
        let advanced = &config.advanced;
        if let Some(value) = advanced.rim_shade {
            material.rim_shade = percent(value);
        }
        if let Some(value) = advanced.hairline {
            material.hairline = percent(value);
        }
        if let Some(value) = advanced.outer_edge {
            material.edge = percent(value);
        }
        if let Some(value) = advanced.light_power {
            material.specular = percent(value);
        }
        if let Some(value) = advanced.light_lift {
            material.light_tone.lift = percent(value);
        }
        if let Some(value) = advanced.light_luminance {
            material.light_tone.luminance = percent(value);
        }
        if let Some(value) = advanced.light_luminance_mix {
            material.light_tone.luminance_mix = percent(value);
        }
        if let Some(value) = advanced.light_lighten {
            material.light_tone.lighten = percent(value);
        }
        if let Some(value) = advanced.light_darken_to {
            material.light_tone.darken_to = percent(value);
        }
        if let Some(value) = advanced.light_darken {
            material.light_tone.darken = percent(value);
        }
        if let Some(value) = advanced.dark_lift {
            material.dark_tone.lift = percent(value);
        }
        if let Some(value) = advanced.dark_luminance {
            material.dark_tone.luminance = percent(value);
        }
        if let Some(value) = advanced.dark_luminance_mix {
            material.dark_tone.luminance_mix = percent(value);
        }
        if let Some(value) = advanced.dark_lighten {
            material.dark_tone.lighten = percent(value);
        }
        if let Some(value) = advanced.dark_darken_to {
            material.dark_tone.darken_to = percent(value);
        }
        if let Some(value) = advanced.dark_darken {
            material.dark_tone.darken = percent(value);
        }
    }

    fn configure_optics(&mut self, g: LensGeometry, config: &LiquidGlassConfig) -> Material {
        let material = Self::material(g.spotlight, config);
        self.optics.scene.appearance = Self::appearance(config);
        self.optics.update(g, material);
        material
    }

    fn submit(
        &mut self,
        g: LensGeometry,
        config: &LiquidGlassConfig,
        (mut encoder, changed, bridge): (wgpu::CommandEncoder, bool, Option<&mut SharedCapture>),
    ) -> Result<CompositionFrame> {
        let target = self.target(g.source);
        #[cfg(test)]
        tests::mark(&mut encoder, 0);
        let material = self.configure_optics(g, config);
        let ctx = &self.context;
        let content = self.input.as_ref().ok_or(E_FAIL)?;
        let mut renderer = self.renderer.lock().map_err(failure)?;
        let defer = self.menu_composition && g.contact.is_none() && !self.optics.moving;
        if defer {
            if changed {
                renderer.content = None;
            }
        } else {
            renderer.render_plate(
                ctx,
                &mut encoder,
                (content, &target),
                (g, changed, &self.optics.scene),
            );
        }
        #[cfg(test)]
        tests::mark(&mut encoder, 1);
        match bridge {
            Some(bridge) => bridge.submit(encoder.finish())?,
            None => ctx.submit(encoder.finish())?,
        }
        Ok(CompositionFrame {
            deferred: defer.then(|| Arc::new(std::sync::atomic::AtomicBool::new(true))),
            context: Arc::clone(ctx),
            renderer: Arc::clone(&self.renderer),
            target,
            geometry: g,
            expansion: self.optics.expansion(g),
            capture: Arc::clone(content),
            appearance: self.optics.scene.appearance,
            material,
        })
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded physical texture coordinates"
)]
fn index(origin: f32, offset: u32, limit: u32) -> u32 {
    (origin.round() as i64 + i64::from(offset)).clamp(0, i64::from(limit - 1)) as u32
}

impl CompositionFrame {
    fn ensure_plate(&self, renderer: &mut StreamRenderer) -> Result<()> {
        use std::sync::atomic::Ordering;
        let Some(pending) = &self.deferred else {
            return Ok(());
        };
        if !pending.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut optics = Optics::new();
        optics.scene.appearance = self.appearance;
        optics.scene.physics = false;
        optics.update(self.geometry, self.material);
        let ctx = &self.context;
        let mut encoder = ctx.device.create_command_encoder(&Default::default());
        renderer.render_plate(
            ctx,
            &mut encoder,
            (&self.capture, &self.target),
            (self.geometry, false, &optics.scene),
        );
        ctx.submit(encoder.finish())?;
        pending.store(false, Ordering::Release);
        Ok(())
    }

    fn prepare_readback(&self) -> Result<()> {
        if self.deferred.is_some() {
            let mut renderer = self.renderer.lock().map_err(failure)?;
            self.ensure_plate(&mut renderer)?;
        }
        Ok(())
    }

    /// Samples the rendered glass at the same points as the software handoff.
    ///
    /// # Errors
    /// Returns an error for an invalid grid or failed GPU readback.
    pub fn sample_light(&self, grid: [u32; 4], size: (u32, u32), pixels: &mut [u8]) -> Result<()> {
        let [left, top, dx, dy] = grid;
        let (cols, rows) = size;
        if !(1..=64).contains(&cols)
            || !(1..=24).contains(&rows)
            || pixels.len() != (cols * rows * 4) as usize
        {
            return Err(failure("invalid sample size"));
        }
        let (stride, data) = self.read_rows(top, dy, rows)?;
        for (row, line) in pixels.chunks_exact_mut(cols as usize * 4).enumerate() {
            for (col, dst) in (0u32..).zip(line.as_chunks_mut::<4>().0.iter_mut()) {
                let x = index(
                    self.geometry.rect[0],
                    left.saturating_add(col.saturating_mul(dx)),
                    self.geometry.source.0,
                );
                let i = row * stride as usize + x as usize * 4;
                dst.copy_from_slice(&data[i..i + 4]);
                dst[3] = 255;
            }
        }
        Ok(())
    }

    fn read_rows(&self, top: u32, dy: u32, rows: u32) -> Result<(u32, wgpu::BufferView)> {
        self.prepare_readback()?;
        let g = self.geometry;
        let (w, h) = g.source;
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let ctx = &self.context;
        let buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Glass luminance rows"),
            size: u64::from(stride) * u64::from(rows),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        for row in 0..rows {
            let mut src = self.target.as_image_copy();
            src.origin.y = index(g.rect[1], top.saturating_add(row.saturating_mul(dy)), h);
            encoder.copy_texture_to_buffer(
                src,
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: u64::from(row) * u64::from(stride),
                        bytes_per_row: Some(stride),
                        rows_per_image: None,
                    },
                },
                extent((w, 1)),
            );
        }
        Ok((stride, self.map_copy(encoder, &buffer)?))
    }

    fn map_copy(
        &self,
        encoder: wgpu::CommandEncoder,
        buffer: &wgpu::Buffer,
    ) -> Result<wgpu::BufferView> {
        let ctx = &self.context;
        ctx.submit(encoder.finish())?;
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = tx.send(result);
        });
        ctx.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(failure)?;
        rx.recv().map_err(failure)?.map_err(failure)?;
        buffer.get_mapped_range(..).map_err(failure)
    }

    /// Returns the same fitted RGBA capture for a software presentation handoff.
    ///
    /// # Errors
    /// Returns an error if the GPU copy or mapping fails.
    pub fn read_rgba(&self) -> Result<Vec<u8>> {
        let (stride, data) = self.read_texture()?;
        let geometry = self.geometry;
        let (source_width, source_height) = geometry.source;
        let (width, height) = geometry.output;
        let mut result = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let y = index(geometry.rect[1] - geometry.bleed, row, source_height);
            for col in 0..width {
                let x = index(geometry.rect[0] - geometry.bleed, col, source_width);
                let i = y as usize * stride as usize + x as usize * 4;
                result.extend_from_slice(&[data[i], data[i + 1], data[i + 2], 255]);
            }
        }
        Ok(result)
    }

    fn read_texture(&self) -> Result<(u32, wgpu::BufferView)> {
        self.prepare_readback()?;
        let ctx = &self.context;
        let g = self.geometry;
        let (w, h) = g.source;
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Glass handoff"),
            size: u64::from(stride) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            extent(g.source),
        );
        Ok((stride, self.map_copy(encoder, &buffer)?))
    }
}

struct SurfaceBinding {
    plate: wgpu::Texture,
    backdrop: wgpu::TextureView,
    group: wgpu::BindGroup,
}

/// Per-window DX12 swap chain and premultiplied foreground.
pub struct CompositionPresenter {
    context: Arc<Context>,
    surface: wgpu::Surface<'static>,
    composition: IDCompositionDevice,
    target: IDCompositionTarget,
    visual: IDCompositionVisual,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniforms: wgpu::Buffer,
    uploaded: std::cell::Cell<Option<[[f32; 4]; 10]>>,
    bindings: std::cell::RefCell<std::collections::VecDeque<SurfaceBinding>>,
    controls: Option<wgpu::Texture>,
    viewport: std::cell::RefCell<Option<ViewportLens>>,
    format: Format,
    attached: bool,
    size: (u32, u32),
}

fn menu_corner(reach: f32, power: f32) -> (f32, f32) {
    let smoothing = (((0.95 * 0.95 + 2.4 * (power - 2.)).sqrt() - 0.95) / 1.2)
        .clamp(0., liquid_rust::IOS_SMOOTHING);
    let (factor, _) = liquid_rust::smooth_corner(1., smoothing, 2.);
    (reach / factor, smoothing)
}

struct ViewportLens {
    optics: Optics,
    target: wgpu::Texture,
}

impl ViewportLens {
    fn target(ctx: &Context, size: (u32, u32)) -> wgpu::Texture {
        ctx.texture(
            size,
            Format::Rgba8UnormSrgb,
            Usage::RENDER_ATTACHMENT | Usage::TEXTURE_BINDING,
        )
    }

    fn render(
        &mut self,
        frame: &CompositionFrame,
        geometry: LensGeometry,
        smoothing: Option<f32>,
        (encoder, renderer): (&mut wgpu::CommandEncoder, &mut StreamRenderer),
    ) {
        let ctx = &frame.context;
        let size = geometry.source;
        if self.target.size() != extent(size) {
            self.target = Self::target(ctx, size);
        }
        self.optics.scene.appearance = frame.appearance;
        self.optics.update(geometry, frame.material);
        if let Some(smoothing) = smoothing {
            self.optics.scene.set_shape(
                self.optics.id,
                Shape::Smooth {
                    radius: geometry.radii[1],
                    smoothing,
                },
            );
        }
        renderer.render(
            ctx,
            encoder,
            (
                liquid_rust::Frame {
                    content: &frame.capture,
                    target: &self
                        .target
                        .create_view(&wgpu::TextureViewDescriptor::default()),
                    size,
                    scale: geometry.scale,
                    content_changed: false,
                },
                &self.optics.scene,
            ),
        );
    }
}

impl CompositionPresenter {
    /// Attaches a composition visual to a process-owned window.
    ///
    /// # Errors
    /// Returns an error if the visual, swap chain or shader cannot be created.
    pub fn new(hwnd: isize, frame: &CompositionFrame) -> Result<Self> {
        let ctx = &frame.context;
        // SAFETY: DirectComposition validates the HWND and wgpu retains the visual.
        let (composition, target, visual, surface) = unsafe {
            let composition: IDCompositionDevice = DCompositionCreateDevice(None::<&IDXGIDevice>)?;
            let target = composition.CreateTargetForHwnd(HWND(hwnd as *mut _), false)?;
            let visual = composition.CreateVisual()?;
            let surface = ctx
                .instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(
                    visual.as_raw(),
                ))
                .map_err(failure)?;
            (composition, target, visual, surface)
        };
        let format = Self::surface_format(&surface, ctx)?;
        let device = &ctx.device;
        let pipeline = if let Some((cached, pipeline)) = ctx.foreground.get()
            && *cached == format
        {
            pipeline.clone()
        } else {
            let fresh = Self::pipeline(device, format)?;
            ctx.foreground.get_or_init(|| (format, fresh.clone()));
            fresh
        };
        Ok(Self {
            context: Arc::clone(ctx),
            surface,
            composition,
            target,
            visual,
            pipeline,
            sampler: Self::sampler(device),
            uniforms: Self::uniforms(device),
            uploaded: std::cell::Cell::new(None),
            bindings: std::cell::RefCell::default(),
            controls: None,
            viewport: std::cell::RefCell::new(None),
            format,
            attached: false,
            size: (0, 0),
        })
    }

    fn surface_format(surface: &wgpu::Surface<'_>, ctx: &Context) -> Result<Format> {
        let caps = surface.get_capabilities(&ctx.adapter);
        if !caps
            .alpha_modes
            .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
        {
            return Err(failure("surface lacks premultiplied alpha"));
        }
        caps.formats
            .into_iter()
            .find(|f| matches!(f, Format::Bgra8Unorm | Format::Rgba8Unorm))
            .ok_or_else(|| E_FAIL.into())
    }

    fn pipeline(device: &wgpu::Device, format: Format) -> Result<wgpu::RenderPipeline> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::include_wgsl!("glass_composition.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Glass foreground"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("compose"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        if let Some(err) = pollster::block_on(scope.pop()) {
            return Err(failure(err));
        }
        Ok(pipeline)
    }

    fn sampler(device: &wgpu::Device) -> wgpu::Sampler {
        device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        })
    }

    fn uniforms(device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Shell layout"),
            size: 160,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Checks device compatibility before sharing a texture.
    #[must_use]
    pub fn accepts(&self, frame: &CompositionFrame) -> bool {
        Arc::ptr_eq(&self.context, &frame.context)
    }

    /// Composes the latest lens with the retained control layer.
    ///
    /// # Errors
    /// Returns an error for invalid layout, unavailable surface or failed presentation.
    pub fn present(
        &mut self,
        (frame, layout): (&CompositionFrame, &CompositionLayout),
        size: (u32, u32),
        controls: Option<(&[u8], u32)>,
    ) -> Result<()> {
        if !self.accepts(frame) {
            return Err(failure("incompatible frame"));
        }
        self.update_controls(size, controls)?;
        let surface = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            other => {
                self.controls = None;
                return Err(failure(format!("swap chain: {other:?}")));
            }
        };
        let view = surface
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.draw((frame, layout), size, &view)?;
        self.context.queue.present(surface);
        if !self.attached {
            // SAFETY: both objects are retained until the visual is detached.
            unsafe {
                self.target.SetRoot(&self.visual)?;
                self.composition.Commit()?;
            }
            self.attached = true;
        }
        self.size = size;
        Ok(())
    }

    fn update_controls(&mut self, size: (u32, u32), controls: Option<(&[u8], u32)>) -> Result<()> {
        let limit = self.context.device.limits().max_texture_dimension_2d;
        if size.0.min(size.1) == 0 || size.0.max(size.1) > limit {
            return Err(failure("incompatible frame"));
        }
        let replace = self
            .controls
            .as_ref()
            .is_none_or(|t| t.width() != size.0 || t.height() < size.1);
        let full = replace || !self.attached || self.size != size;
        if full && controls.is_none() {
            return Err(failure("missing foreground"));
        }
        if replace {
            let (rgba, _) = controls.ok_or(E_FAIL)?;
            self.resize(size.0, surface_height(size, rgba.len(), limit))?;
        }
        let texture = self.controls.as_ref().ok_or(E_FAIL)?;
        if let Some((rgba, rows)) = controls {
            self.context.upload(
                texture,
                rgba,
                0..if full { size.1 } else { rows.min(size.1) },
            )?;
        }
        Ok(())
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let ctx = &self.context;
        let mut config = self
            .surface
            .get_default_config(&ctx.adapter, width, height)
            .ok_or(E_FAIL)?;
        config.format = self.format;
        config.present_mode = wgpu::PresentMode::AutoNoVsync;
        config.alpha_mode = wgpu::CompositeAlphaMode::PreMultiplied;
        {
            let _guard = ctx.submission.lock().map_err(failure)?;
            let scope = ctx.device.push_error_scope(wgpu::ErrorFilter::Validation);
            self.surface.configure(&ctx.device, &config);
            if let Some(error) = pollster::block_on(scope.pop()) {
                return Err(failure(error));
            }
        }
        self.bindings.get_mut().clear();
        self.controls = Some(ctx.texture(
            (width, height),
            Format::Rgba8Unorm,
            Usage::COPY_DST | Usage::TEXTURE_BINDING,
        ));
        self.attached = false;
        Ok(())
    }

    fn layout_data(
        frame: &CompositionFrame,
        layout: &CompositionLayout,
        width: u32,
    ) -> [[f32; 4]; 10] {
        let g = frame.geometry;
        let s = layout.sampling;
        let mut data = [[0_f32; 4]; 10];
        let scale = frame.expansion;
        let half = layout.half_size.map(|value| value * scale);
        let center_y = layout.center[1]
            - (g.radii[1] - g.radii[0]).max(0.) * layout.scale * (scale - 1.) * 0.5;
        data[0] = [layout.center[0], center_y, half[0], half[1]];
        let budget = layout.half_size[0].min(layout.half_size[1]);
        let [(top, top_power), (bottom, bottom_power)] = layout
            .radii
            .map(|radius| liquid_rust::smooth_corner(radius, liquid_rust::IOS_SMOOTHING, budget));
        data[1] = [top * scale, bottom * scale, top_power, layout.scale];
        data[2] = [s.offset[0], s.offset[1], s.step[0], s.step[1]];
        data[3] = [s.opacity, s.dimming, layout.readability, layout.fade];
        data[4] = layout.plate;
        data[5] = [
            f32::from(layout.spotlight),
            layout.shadow,
            layout.normalization,
            bottom_power,
        ];
        data[6] = [
            super::u32_f32(width),
            f32::from(layout.mirrored),
            layout.columns[0],
            layout.columns[1],
        ];
        data[7] = [
            g.rect[0] - g.bleed,
            g.rect[1] - g.bleed,
            super::u32_f32(g.output.0),
            super::u32_f32(g.output.1),
        ];
        if let Some((button, spacing, opacity, dispersion)) = layout.menu {
            data[1] = [layout.radii[0], layout.radii[1], layout.power, layout.scale];
            data[5][3] = layout.power;
            data[8] = button;
            data[9] = [spacing, opacity, 0., dispersion.clamp(0., 1.)];
        } else {
            data[9] = [0., 1., 0., -1.];
        }
        data[9][2] = frame.material.shadow.offset_y * layout.scale;
        data
    }

    fn bindings(
        &self,
        plate: &wgpu::Texture,
        backdrop: &wgpu::TextureView,
    ) -> Result<wgpu::BindGroup> {
        let mut cached = self.bindings.borrow_mut();
        if let Some(binding) = cached
            .iter()
            .find(|b| b.plate == *plate && b.backdrop == *backdrop)
        {
            return Ok(binding.group.clone());
        }
        let group = self.create_bindings(plate, backdrop)?;
        if cached.len() == 3 {
            cached.pop_front();
        }
        cached.push_back(SurfaceBinding {
            plate: plate.clone(),
            backdrop: backdrop.clone(),
            group: group.clone(),
        });
        Ok(group)
    }

    fn create_bindings(
        &self,
        plate: &wgpu::Texture,
        backdrop: &wgpu::TextureView,
    ) -> Result<wgpu::BindGroup> {
        let ctx = &self.context;
        let texture = self.controls.as_ref().ok_or(E_FAIL)?;
        let lens = plate.create_view(&wgpu::TextureViewDescriptor {
            format: Some(Format::Rgba8Unorm),
            ..Default::default()
        });
        let ui = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bindings = ctx.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&lens),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&ui),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(backdrop),
                },
            ],
        });
        Ok(bindings)
    }

    fn viewport_bindings(
        &self,
        (frame, layout): (&CompositionFrame, &CompositionLayout),
        data: &[[f32; 4]; 10],
        commands: (&mut wgpu::CommandEncoder, &mut StreamRenderer),
    ) -> Result<wgpu::BindGroup> {
        let ctx = &self.context;
        let mut geometry = frame.geometry;
        let [half_w, half_h] = layout.half_size;
        let rect = [
            data[7][0] - data[2][0] + layout.center[0] - half_w - layout.plate[0],
            data[7][1] - data[2][1] + layout.center[1] - half_h - layout.plate[1],
            half_w * 2.,
            half_h * 2.,
        ];
        let mut radii = layout.radii.map(|r| r / layout.scale);
        let smoothing = layout.menu.map(|_| {
            let (radius, smoothing) = menu_corner(radii[1], layout.power);
            radii = [radius; 2];
            smoothing
        });
        let trigger = layout.menu.and_then(|([x, y, w, h], spacing, _, _)| {
            let dx = x - layout.center[0] + half_w;
            let dy = y - layout.center[1] + half_h;
            if w <= 0.
                || h <= 0.
                || dx >= rect[2] + spacing
                || dx + w <= -spacing
                || dy >= rect[3] + spacing
                || dy + h <= -spacing
            {
                return None;
            }
            let [left, top, width, height] =
                [rect[0] + dx, rect[1] + dy, w, h].map(|v| v / layout.scale);
            Some((Rect::new(left, top, width, height), spacing / layout.scale))
        });
        let changed = rect
            .iter()
            .zip(geometry.rect)
            .any(|(a, b)| (a - b).abs() > 0.5)
            || radii
                .iter()
                .zip(geometry.radii)
                .any(|(a, b)| (a - b).abs() > 0.01)
            || (geometry.scale - layout.scale).abs() > f32::EPSILON;
        if !changed && trigger.is_none() {
            frame.ensure_plate(commands.1)?;
            return self.bindings(&frame.target, &frame.capture);
        }
        geometry.rect = rect;
        geometry.radii = radii;
        geometry.scale = layout.scale;
        let mut viewport = self.viewport.borrow_mut();
        let spacing = trigger.map(|(_, spacing)| spacing);
        let lens = viewport.get_or_insert_with(|| ViewportLens {
            optics: Optics::with_trigger(spacing),
            target: ViewportLens::target(ctx, geometry.source),
        });
        if lens.optics.trigger.is_some() != trigger.is_some() {
            lens.optics = Optics::with_trigger(spacing);
        }
        if let (Some(id), Some((button, spacing))) = (lens.optics.trigger, trigger) {
            if let Some(group) = lens.optics.scene.glass(id).and_then(|g| g.container) {
                lens.optics.scene.set_container_spacing(group, spacing);
            }
            lens.optics.scene.place(id, button);
            lens.optics.scene.set_material(id, frame.material);
        }
        lens.render(frame, geometry, smoothing, commands);
        self.bindings(&lens.target, &frame.capture)
    }

    fn draw(
        &self,
        (frame, layout): (&CompositionFrame, &CompositionLayout),
        size: (u32, u32),
        view: &wgpu::TextureView,
    ) -> Result<()> {
        let ctx = &self.context;
        let data = Self::layout_data(frame, layout, size.0);
        let mut renderer = frame.renderer.lock().map_err(failure)?;
        if self.uploaded.get().as_ref().map(bytemuck::bytes_of) != Some(bytemuck::bytes_of(&data)) {
            ctx.queue
                .write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&data));
            self.uploaded.set(Some(data));
        }

        let mut encoder = ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            #[cfg(test)]
            tests::mark(&mut encoder, 2);
            let bindings =
                self.viewport_bindings((frame, layout), &data, (&mut encoder, &mut renderer))?;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_scissor_rect(0, 0, size.0, size.1);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        #[cfg(test)]
        tests::mark(&mut encoder, 3);
        ctx.submit(encoder.finish())
    }

    /// Releases the visual before resuming software presentation on the same HWND.
    ///
    /// # Errors
    /// Returns an error when `DirectComposition` cannot remove or commit the visual.
    pub fn detach(&mut self) -> Result<()> {
        if self.attached {
            // SAFETY: null is a documented root that removes the previous tree.
            unsafe {
                self.target.SetRoot(None)?;
                self.composition.Commit()?;
            }
            self.attached = false;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_POPUP,
    };
    use windows::core::w;

    thread_local! {
        static TIMING: std::cell::RefCell<Option<(wgpu::QuerySet, u32)>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn mark(encoder: &mut wgpu::CommandEncoder, phase: u32) {
        TIMING.with_borrow(|active| {
            if let Some((queries, start)) = active {
                encoder.write_timestamp(queries, start + phase);
            }
        });
    }

    fn report_gpu(frame: &CompositionFrame, queries: &wgpu::QuerySet) -> Result<()> {
        let ctx = &frame.context;
        let mut encoder = ctx.device.create_command_encoder(&Default::default());
        let buffer = |usage| {
            ctx.device.create_buffer(&wgpu::BufferDescriptor {
                size: 3200,
                usage,
                mapped_at_creation: false,
                label: None,
            })
        };
        let results = buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC);
        let mapped = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        encoder.resolve_query_set(queries, 0..400, &results, 0);
        encoder.copy_buffer_to_buffer(&results, 0, &mapped, 0, 3200);
        let bytes = frame.map_copy(encoder, &mapped)?;
        let mut timings = Vec::new();
        for timestamps in bytemuck::cast_slice::<u8, u64>(&bytes).chunks_exact(4) {
            let ticks = (timestamps[1] - timestamps[0]) + (timestamps[3] - timestamps[2]);
            let nanos = f64::from(u32::try_from(ticks).map_err(failure)?)
                * f64::from(ctx.queue.get_timestamp_period());
            timings.push(std::time::Duration::from_secs_f64(nanos * 1e-9));
        }
        timings.sort_unstable();
        eprintln!(
            "DX12 GPU lens + composition p50 {:?} p95 {:?} max {:?}",
            timings[49], timings[94], timings[99]
        );
        Ok(())
    }

    #[test]
    fn menu_optics_match_the_live_outline_and_share_the_button_container() {
        let optics = Optics::with_trigger(Some(18.));
        let menu = optics.scene.glass(optics.id).unwrap();
        let button = optics.scene.glass(optics.trigger.unwrap()).unwrap();
        assert!(menu.container.is_some());
        assert_eq!(menu.container, button.container);
        for smoothing in [0., 0.3, liquid_rust::IOS_SMOOTHING] {
            let (reach, power) = liquid_rust::smooth_corner(28., smoothing, 80.);
            let (radius, actual) = menu_corner(reach, power);
            assert!((radius - 28.).abs() < 0.001);
            assert!((actual - smoothing).abs() < 0.001);
        }
    }

    #[test]
    fn native_controls_keep_framework_tones_and_transparency() {
        let mut config = LiquidGlassConfig::default();
        for (variant, expected) in [(0, Material::regular()), (1, Material::clear())] {
            config.variant = variant;
            for tint in [0., 0.5, 1.] {
                config.glass_tint = tint;
                let material = LiquidLens::material(false, &config);
                assert_eq!(material.light_tone, expected.light_tone);
                assert_eq!(material.dark_tone, expected.dark_tone);
                assert_eq!(material.adaptive, expected.adaptive);
                assert_eq!(material.frost, expected.frost);
                assert_eq!(LiquidLens::appearance(&config).transparency, scalar(tint));
            }
        }
        config.dark_glass = true;
        assert!(LiquidLens::appearance(&config).dark);
        assert_eq!(LiquidLens::material(false, &config).dim, 0.35);
        config.blur_amount = 0.;
        assert_eq!(LiquidLens::material(true, &config).frost, 0.);
    }

    #[test]
    fn native_controls_respect_zero_dim_and_explicit_tones() {
        let mut config = LiquidGlassConfig {
            variant: 1,
            dark_glass: true,
            ..Default::default()
        };
        config.advanced.dim = Some(0);
        config.advanced.hairline = Some(42);
        config.advanced.light_lift = Some(20);
        config.advanced.adaptive = Some(true);
        config.advanced.tint_strength = Some(50);
        let material = LiquidLens::material(false, &config);
        assert_eq!(material.dim, 0.);
        assert_eq!(material.hairline, 0.42);
        assert_eq!(material.light_tone.lift, 0.2);
        assert!(material.adaptive);
        assert_eq!(material.tint.unwrap().a, 0.5);
        config.advanced.dim = Some(100);
        assert_eq!(LiquidLens::material(true, &config).dim, 1.);
    }

    #[test]
    fn native_controls_start_at_showcase_values_and_scale_the_bevel() {
        let mut config = LiquidGlassConfig::default();
        let regular = LiquidLens::material(false, &config);
        assert_eq!(regular.depth, Material::regular().depth);
        assert_eq!(regular.frost, Material::regular().frost);
        config.variant = 1;
        let clear = LiquidLens::material(false, &config);
        assert_eq!(clear.frost, Material::clear().frost);
        config.z_radius *= 0.5;
        config.edge_highlight *= 0.5;
        config.edge_bend *= 0.5;
        let reduced = LiquidLens::material(false, &config);
        assert_eq!(reduced.depth, clear.depth * 0.5);
        assert_eq!(reduced.rim, clear.rim * 0.5);
        assert_eq!(reduced.splay, clear.splay * 0.5);
    }

    #[test]
    fn morph_reserves_the_full_control_height_before_the_first_present() {
        let size = (640, 52);
        let bytes = 640 * 480 * 4;
        assert_eq!(surface_height(size, bytes, 8192), 512);
        assert_eq!(surface_height((640, 410), bytes, 8192), 512);
        assert_eq!(surface_height((640, 510), bytes, 512), 512);
        assert_eq!(surface_height((640, 570), bytes, 600), 600);
    }

    fn check_capture_transfer(lens: &mut LiquidLens, geometry: LensGeometry) -> Result<()> {
        use super::super::{CreateDXGIFactory1, GpuGlass, IDXGIFactory4, S_OK, zero_gpu_frame};
        // SAFETY: DXGI returns an owned WARP adapter for this isolated capture.
        let adapter = unsafe { CreateDXGIFactory1::<IDXGIFactory4>()?.EnumWarpAdapter()? };
        let mut capture = GpuGlass::on_adapter(adapter, None, (128, 96), true)?;
        let mut frame = zero_gpu_frame();
        frame.width = 117;
        frame.height = 81;
        let geometry = LensGeometry {
            source: (117, 81),
            output: (117, 81),
            rect: [0., 0., 117., 81.],
            ..geometry
        };
        let config = vnotch_core::settings::LiquidGlassConfig::default();
        let pixels: Vec<_> = (0..81)
            .flat_map(|row| {
                if row < 40 {
                    [0, 0, 255, 255].repeat(117)
                } else {
                    [255, 0, 0, 255].repeat(117)
                }
            })
            .collect();
        let expected = lens
            .render(geometry, &config, (&pixels, 0..81))?
            .read_rgba()?;
        assert_eq!(capture.render_pixels(&frame, &pixels, 117 * 4), S_OK.0);
        let start = std::time::Instant::now();
        while capture.completion_ready() == super::super::S_FALSE.0 {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::yield_now();
        }
        let actual = lens
            .render_capture(geometry, &config, &mut capture)?
            .read_rgba()?;
        assert!(expected == actual, "capture pitch or color order changed");
        Ok(())
    }

    fn compare_showcase(
        lens: &mut LiquidLens,
        presenter: &CompositionPresenter,
        mut layout: CompositionLayout,
        mut capture: Option<&mut super::super::GpuGlass>,
    ) -> Result<()> {
        let Some(directory) = std::env::var_os("VNOTCH_SHOWCASE_FIXTURE") else {
            return Ok(());
        };
        let directory = std::path::PathBuf::from(directory);
        let mut pixels = std::fs::read(directory.join("back.rgba")).map_err(failure)?;
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let size = (960, 320);
        let ctx = &presenter.context;
        let target = ctx.texture(
            size,
            presenter.format,
            Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
        );
        let view = target.create_view(&Default::default());
        let tint = directory.join("knob.rgba").exists();
        let cases = if tint {
            &[
                ("clear", 78, 25, 370, 159, 79.5),
                ("round", 465, 25, 159, 159, 79.5),
                ("knob", 695, 101, 195, 195, 97.5),
                ("notch", 78, 25, 804, 159, 24.),
            ][..]
        } else {
            &[
                ("clear", 30, 90, 900, 140, 32.),
                ("pressed", 30, 90, 900, 140, 32.),
                ("regular", 30, 90, 900, 140, 32.),
            ][..]
        };
        layout.scale = if tint { 1.5 } else { 1. };
        layout.columns = [0., 960.];
        for &(name, x, y, width, height, radius) in cases {
            lens.reset();
            let [left, top, w, h] = [x, y, width, height].map(super::super::u32_f32);
            layout.center = [left + w * 0.5, top + h * 0.5];
            layout.half_size = [w * 0.5, h * 0.5];
            layout.plate = [left, top, w, h];
            layout.radii = [radius; 2];
            layout.spotlight = !matches!(name, "regular" | "notch");
            layout.readability = f32::from(layout.spotlight);
            let geometry = LensGeometry {
                source: size,
                rect: layout.plate,
                output: (width, height),
                bleed: 0.,
                scale: layout.scale,
                radii: [radius / layout.scale; 2],
                angle: if name == "pressed" { 18. } else { 0. },
                contact: (name == "pressed").then_some([400. / 900., 0.5]),
                spotlight: layout.spotlight,
            };
            if name == "pressed" {
                lens.optics.update(
                    geometry,
                    LiquidLens::material(geometry.spotlight, &LiquidGlassConfig::default()),
                );
                for _ in 0..20 {
                    lens.optics.scene.update(1. / 60.);
                }
                lens.optics.last = None;
            }
            let config = LiquidGlassConfig {
                variant: i32::from(name == "notch"),
                ..LiquidGlassConfig::default()
            };
            let mut render = |lens: &mut LiquidLens, source: &[u8]| {
                if let Some(gpu) = capture.as_deref_mut() {
                    let frame = lens.render_backdrop(geometry, &config, (gpu, source, 0..320))?;
                    assert!(gpu.shared_capture.is_some());
                    Ok::<_, Error>(frame)
                } else {
                    lens.render(geometry, &config, (source, 0..320))
                }
            };
            let frame = render(lens, &pixels)?;
            let displayed = if name == "notch" {
                let small = LensGeometry {
                    rect: [330., 25., 300., 60.],
                    output: (300, 60),
                    ..geometry
                };
                let retained = lens.render(small, &config, (&pixels, 0..0))?;
                let other = vec![0; pixels.len()];
                render(lens, &other)?;
                layout.sampling.offset = [252., 0.];
                retained
            } else {
                frame.clone()
            };
            presenter.draw((&displayed, &layout), size, &view)?;
            layout.sampling.offset = [0.; 2];
            let buffer = ctx.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 960 * 320 * 4,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = ctx.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(960 * 4),
                        rows_per_image: None,
                    },
                },
                extent(size),
            );
            let mut native = frame.map_copy(encoder, &buffer)?.to_vec();
            if presenter.format == Format::Bgra8Unorm {
                for pixel in native.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
            }
            std::fs::write(directory.join(format!("native-{name}.rgba")), &native)
                .map_err(failure)?;
            let reference =
                std::fs::read(directory.join(format!("{name}.rgba"))).map_err(failure)?;
            assert_eq!(reference.len(), native.len());
            if tint {
                let mut flat = config.clone();
                flat.refraction = 0.;
                let baseline = lens
                    .render(geometry, &flat, (&pixels, 0..320))?
                    .read_rgba()?;
                let mut peak = 0;
                for row in 0..height {
                    for col in 0..width {
                        let dst = (((y + row) * 960 + x + col) * 4) as usize;
                        if native[dst + 3] != 255 {
                            continue;
                        }
                        let src = ((row * width + col) * 4) as usize;
                        for channel in 0..3 {
                            peak =
                                peak.max(native[dst + channel].abs_diff(baseline[src + channel]));
                        }
                    }
                }
                eprintln!("DX12 {name} peak refraction delta {peak}");
                assert!(peak > 20, "lens only blurred the backdrop");
            }
            let mut error = 0u64;
            let mut channels = 0u64;
            let mut edge_error = 0u64;
            let mut edge_channels = 0u64;
            for (index, (actual, expected)) in native
                .chunks_exact(4)
                .zip(reference.chunks_exact(4))
                .enumerate()
            {
                if actual[3] != 255 {
                    continue;
                }
                let row = u32::try_from(index / 960).map_err(failure)?;
                let edge = row < y + 8 || row >= y + height - 8;
                for channel in 0..3 {
                    let delta = u64::from(actual[channel].abs_diff(expected[channel]));
                    error += delta;
                    channels += 1;
                    if edge {
                        edge_error += delta;
                        edge_channels += 1;
                    }
                }
            }
            eprintln!("DX12 {name} error {error}/{channels}, rim {edge_error}/{edge_channels}");
            if name == "pressed" {
                assert!(channels > 415000, "press growth clipped");
            }
            assert!(channels > u64::from(width * height) * 2 && error < channels * 2);
            assert!(edge_channels > 0 && edge_error < edge_channels * 2);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a display adapter with D3D11 and DX12 shared fences"]
    fn shared_capture_matches_staging() -> Result<()> {
        use super::super::{GpuGlass, S_OK, zero_gpu_frame};
        let mut capture = GpuGlass::for_layered_window(0)?;
        let mut lens = LiquidLens::for_capture(&mut capture)?;
        let mut reference = LiquidLens::with_context(Arc::clone(&lens.context))?;
        let mut staged = GpuGlass::on_adapter(capture.adapter.clone(), None, (1440, 1172), true)?;
        let config = LiquidGlassConfig::default();
        let mut retained = Vec::new();
        for (index, (width, height)) in [
            (117, 81),
            (1440, 368),
            (1440, 1172),
            (1440, 1172),
            (1440, 1172),
            (1440, 1172),
            (117, 81),
        ]
        .into_iter()
        .enumerate()
        {
            let source = (width, height);
            let g = LensGeometry {
                source,
                output: source,
                rect: [
                    0.,
                    0.,
                    super::super::u32_f32(width),
                    super::super::u32_f32(height),
                ],
                bleed: 0.,
                scale: 2.,
                radii: [14., 14.],
                angle: 0.,
                contact: None,
                spotlight: height != 368,
            };
            let seed = u8::try_from(index).unwrap() * 31;
            let pixels: Vec<_> = (0..width * height)
                .flat_map(|i| {
                    let x = (i % width).to_le_bytes()[0];
                    let y = (i / width).to_le_bytes()[0];
                    [x ^ seed, y ^ seed, x.wrapping_add(y), 255]
                })
                .collect();
            let mut request = zero_gpu_frame();
            request.width = width.cast_signed();
            request.height = height.cast_signed();
            request.refract = 2;
            assert_eq!(
                capture.render_pixels(&request, &pixels, width as usize * 4),
                S_OK.0
            );
            assert!(capture.has_shared_frame());
            let frame = lens.render_capture(g, &config, &mut capture)?;
            assert_eq!(
                staged.render_pixels(&request, &pixels, width as usize * 4),
                S_OK.0
            );
            assert_eq!(staged.wait_ready(1000), S_OK.0);
            let expected = reference.render_capture(g, &config, &mut staged)?;
            if index == 0 {
                let original = reference
                    .render(g, &config, (&pixels, 0..height))?
                    .read_rgba()?;
                let actual = frame.read_rgba()?;
                let bad = original.iter().zip(&actual).filter(|(a, b)| a != b).count();
                assert_eq!(bad, 0, "midtones differ from the BGRA source");
            }
            retained.push((frame, expected));
        }
        for (i, (actual, expected)) in retained.into_iter().enumerate() {
            let a = actual.read_rgba()?;
            let b = expected.read_rgba()?;
            let mismatch = a.iter().zip(&b).filter(|(x, y)| x != y).count();
            assert_eq!(a.len(), b.len());
            eprintln!("frame {i} mismatches: {mismatch}");
            assert_eq!(mismatch, 0, "capture {i} differs from the reference");
        }
        let mut pixels = vec![0u8; 1440 * 368 * 4];
        let geometry = LensGeometry {
            source: (1440, 368),
            output: (1440, 368),
            rect: [0., 0., 1440., 368.],
            bleed: 0.,
            scale: 2.,
            radii: [0., 18.],
            angle: 0.,
            contact: None,
            spotlight: false,
        };
        let mut old_frame = None;
        for (i, rows) in [
            0..368,
            0..368,
            0..368,
            0..368,
            0..368,
            0..0,
            70..320,
            0..0,
            0..368,
        ]
        .into_iter()
        .enumerate()
        {
            for px in
                pixels[rows.start as usize * 5760..rows.end as usize * 5760].chunks_exact_mut(4)
            {
                px.copy_from_slice(&[248, u8::try_from(i * 27).unwrap(), 75, 255]);
            }
            let prior = rows
                .is_empty()
                .then(|| Arc::clone(lens.input.as_ref().unwrap()));
            let frame =
                lens.render_backdrop(geometry, &config, (&mut capture, &pixels, rows.clone()))?;
            assert!(capture.shared_capture.is_some());
            if let Some(view) = prior {
                assert!(Arc::ptr_eq(&frame.capture, &view));
            }
            let expected = reference.render(geometry, &config, (&pixels, rows))?;
            assert!(
                frame.read_rgba()? == expected.read_rgba()?,
                "BGRA frame {i} changed"
            );
            if i == 0 {
                old_frame = Some((frame, expected));
            }
        }
        let (actual, expected) = old_frame.unwrap();
        assert!(actual.read_rgba()? == expected.read_rgba()?);
        Ok(())
    }

    #[test]
    #[ignore = "requires DX12"]
    fn deferred_menu_matches_the_original_lens_at_handoff() -> Result<()> {
        let mut lens = LiquidLens::new()?;
        let g = LensGeometry {
            source: (416, 256),
            output: (416, 256),
            rect: [10., 8., 380., 232.],
            bleed: 0.,
            scale: 2.,
            radii: [14.; 2],
            angle: 0.,
            contact: None,
            spotlight: false,
        };
        let pixels: Vec<_> = (0..416u32 * 256)
            .flat_map(|i| {
                let [x, y, z, _] = i.to_le_bytes();
                [x, y, z, 255]
            })
            .collect();
        let config = LiquidGlassConfig::default();
        let expected = lens.render(g, &config, (&pixels, 0..256))?.read_rgba()?;
        lens.set_menu_composition(true);
        let retained = lens.render(g, &config, (&pixels, 0..256))?;
        assert!(retained.deferred.is_some());
        let other = vec![80; pixels.len()];
        let next = lens.render(g, &config, (&other, 0..256))?;
        assert!(next.read_rgba()? != expected);
        assert!(retained.read_rgba()? == expected);
        assert!(retained.read_rgba()? == expected);
        Ok(())
    }

    #[test]
    #[ignore = "requires DX12"]
    fn closed_menus_reuse_the_renderer_only_after_the_last_frame_drops() -> Result<()> {
        let context = LiquidLens::context_for(None)?;
        let lens = LiquidLens::with_context(Arc::clone(&context))?;
        let renderer = Arc::downgrade(&lens.renderer);
        let other = LiquidLens::with_context(Arc::clone(&context))?;
        assert!(!Arc::ptr_eq(&other.renderer, &lens.renderer));
        drop(lens);
        let reopened = LiquidLens::with_context(context)?;
        assert!(Arc::ptr_eq(
            &reopened.renderer,
            &renderer.upgrade().ok_or(E_FAIL)?
        ));
        Ok(())
    }

    #[test]
    #[ignore = "requires D3D11, DX12 shared fences and DirectComposition"]
    fn shared_glass_hidden_window() -> Result<()> {
        run_hidden_window(true)
    }

    fn check_menu_dispersion(
        presenter: &CompositionPresenter,
        lens: &mut LiquidLens,
        mut layout: CompositionLayout,
        output: &CompositionFrame,
    ) -> Result<()> {
        let geometry = output.geometry;
        let (width, height) = geometry.source;
        let view = output.target.create_view(&Default::default());
        let config = LiquidGlassConfig {
            chromatic_aberration: 0.,
            ..Default::default()
        };
        let mut pixels = vec![255; (width * height * 4) as usize];
        for background in [32, 254, 255] {
            pixels.fill(background);
            for row in pixels.chunks_exact_mut(width as usize * 4) {
                row[36 * 4..46 * 4].fill(255);
            }
            let frame = lens.render(geometry, &config, (&pixels, 0..height))?;
            let mut edge = |strength| -> Result<Vec<u8>> {
                layout.menu = Some(([0.; 4], 0., 1., strength));
                presenter.draw((&frame, &layout), geometry.source, &view)?;
                let (stride, data) = output.read_texture()?;
                let start = (height / 2 * stride + 40 * 4) as usize;
                Ok(data[start..start + 16].to_vec())
            };
            assert_eq!(edge(0.)? != edge(0.5)?, background == 255);
        }
        Ok(())
    }

    fn check_detached_menu(
        presenter: &CompositionPresenter,
        lens: &mut LiquidLens,
        frame: &CompositionFrame,
        mut layout: CompositionLayout,
    ) -> Result<()> {
        let size = frame.geometry.source;
        let output = CompositionFrame {
            target: Arc::new(presenter.context.texture(
                size,
                presenter.format,
                Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
            )),
            ..frame.clone()
        };
        layout.spotlight = false;
        layout.menu = Some(([0.; 4], 0., 1., 0.));
        layout.half_size = layout.center.map(|v| v - 40.);
        layout.sampling.opacity = 0.5;
        layout.readability = 0.67;
        layout.shadow = 0.35;
        let view = output.target.create_view(&Default::default());
        presenter.draw((frame, &layout), size, &view)?;
        let (stride, pixels) = output.read_texture()?;
        let row = (size.1 / 2 * stride) as usize;
        let side = pixels[row + 36 * 4 + 3];
        assert!(side > 0 && side < 255);
        for x in [size.0 / 4, size.0 * 3 / 4] {
            let i = row + (x * 4) as usize;
            let alpha = pixels[i + 3];
            assert!(pixels[i..i + 3].iter().all(|&v| v + (255 - alpha) <= 90));
        }
        drop(pixels);
        check_menu_dispersion(presenter, lens, layout, &output)
    }

    #[test]
    #[ignore = "requires DX12 and DirectComposition"]
    fn dx12_glass_hidden_window() -> Result<()> {
        run_hidden_window(false)
    }

    fn check_pipeline(
        presenter: &mut CompositionPresenter,
        panel: &CompositionLayout,
        inputs: [&[u8]; 2],
        ui: &[u8],
        mut produce: impl FnMut(usize, &[u8]) -> Result<CompositionFrame> + Send,
    ) -> Result<()> {
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::sync_channel(0);
            let worker = scope.spawn(move || -> Result<()> {
                for i in 0..110 {
                    let start = std::time::Instant::now();
                    let frame = produce(i, inputs[i % 2])?;
                    tx.send((frame, start)).map_err(failure)?;
                }
                Ok(())
            });
            let mut begin = std::time::Instant::now();
            let mut times = Vec::new();
            for i in 0..110 {
                let (frame, start) = rx.recv().map_err(failure)?;
                let (w, h) = frame.geometry.output;
                if i == 10 {
                    begin = start;
                }
                presenter.present((&frame, panel), (w, h), (i == 0).then_some((ui, h)))?;
                if i == 109 {
                    frame
                        .context
                        .device
                        .poll(wgpu::PollType::wait_indefinitely())
                        .map_err(failure)?;
                }
                if i >= 10 {
                    times.push(start.elapsed());
                }
                if i == 109 {
                    let mean = begin.elapsed() / 100;
                    times.sort_unstable();
                    eprintln!(
                        "{w}x{h} throughput {mean:?}/frame, worker to present p50 {:?} p95 {:?}",
                        times[49], times[94]
                    );
                    let mut colors = [0u8; 8];
                    frame.sample_light([w / 4, h / 2, w / 2, 0], (2, 1), &mut colors)?;
                    assert!(colors[0] < colors[2] && colors[4] > colors[6]);
                }
            }
            worker
                .join()
                .map_err(|_| failure("frame producer panicked"))?
        })
    }

    fn run_hidden_window(shared: bool) -> Result<()> {
        let start = std::time::Instant::now();
        let mut capture = shared
            .then(|| super::super::GpuGlass::for_layered_window(0))
            .transpose()?;
        let mut lens = match &mut capture {
            Some(gpu) => LiquidLens::for_capture(gpu)?,
            None => LiquidLens::new()?,
        };
        eprintln!("DX12 adapter: {}", lens.context.adapter.get_info().name);
        assert_eq!(lens.context.adapter.get_info().backend, wgpu::Backend::Dx12);
        let (w, h) = (1440u32, 1172u32);
        let mut g = LensGeometry {
            source: (w, h),
            rect: [0., 0., 1440., 1172.],
            output: (w, h),
            bleed: 0.,
            scale: 2.,
            radii: [14., 14.],
            angle: 0.,
            contact: None,
            spotlight: true,
        };
        let config = vnotch_core::settings::LiquidGlassConfig::default();
        let image = |reverse: bool| -> Vec<u8> {
            (0..w * h)
                .flat_map(|i| {
                    if (i % w < w / 2) ^ reverse {
                        [0, 0, 255, 255]
                    } else {
                        [255, 0, 0, 255]
                    }
                })
                .collect()
        };
        let dark: Vec<u8> = (0..w * 368)
            .flat_map(|i| {
                if i % w < w / 2 {
                    [24, 17, 2, 255]
                } else {
                    [68, 48, 3, 255]
                }
            })
            .collect();
        let notch = LensGeometry {
            source: (w, 368),
            output: (w, 368),
            rect: [0., 0., 1440., 368.],
            radii: [0., 20.],
            spotlight: false,
            ..g
        };
        let dark_config = LiquidGlassConfig {
            dark_glass: true,
            ..config.clone()
        };
        let output = lens
            .render(notch, &dark_config, (&dark, 0..368))?
            .read_rgba()?;
        let sample = |x: usize| {
            let i = (184 * 1440 + x) * 4;
            &output[i..i + 3]
        };
        eprintln!("DX12 dark notch {:?} {:?}", sample(360), sample(1080));
        assert!(sample(360)[0] < 40 && sample(1080)[2] > sample(360)[2] + 20);
        check_capture_transfer(&mut lens, g)?;
        let a = image(false);
        let b = image(true);
        let first = lens.render(g, &config, (&a, 0..h))?;
        let check = |frame: &CompositionFrame, reverse: bool| -> Result<()> {
            let rgba = frame.read_rgba()?;
            let left = ((h / 2 * w + w / 4) * 4) as usize;
            let right = left + (w * 2) as usize;
            assert_eq!(rgba[left] > rgba[left + 2], !reverse);
            assert_eq!(rgba[right] > rgba[right + 2], reverse);
            let boundary = (left + right) / 2;
            assert!(rgba[boundary] > 0 && rgba[boundary + 2] > 0);
            assert_ne!(
                &rgba[left..left + 3],
                if reverse { &[0, 0, 255] } else { &[255, 0, 0] }
            );
            Ok(())
        };
        let second = lens.render(g, &config, (&b, 0..h))?;
        check(&first, false)?;
        check(&second, true)?;
        let mut patch = b.clone();
        patch[500 * 5760..700 * 5760].copy_from_slice(&a[500 * 5760..700 * 5760]);
        let changed = lens.render(g, &config, (&patch, 500..700))?;
        check(&changed, false)?;
        assert!(changed.read_rgba()? == lens.render(g, &config, (&patch, 0..h))?.read_rgba()?);
        // SAFETY: the hidden window is owned and destroyed by this test thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1440,
                1172,
                None,
                None,
                None,
                None,
            )?
        };
        let result = (|| -> Result<()> {
            let mut presenter = CompositionPresenter::new(hwnd.0 as isize, &first)?;
            let ui = vec![0u8; a.len()];
            let mut layout = CompositionLayout {
                center: [720., 586.],
                half_size: [720., 586.],
                radii: [28., 28.],
                power: 2.,
                scale: 2.,
                plate: g.rect,
                columns: [0., 1440.],
                sampling: LensSampling {
                    offset: [0., 0.],
                    step: [1., 1.],
                    opacity: 1.,
                    dimming: 0.,
                },
                spotlight: true,
                shadow: 0.,
                normalization: 1.,
                glow: 0.,
                readability: 1.,
                light_grid: ([16, 16, 8, 8], (16, 8)),
                fade: 1.,
                mirrored: false,
                menu: None,
            };
            std::thread::scope(|scope| -> Result<()> {
                let ctx = &lens.context;
                let worker = scope.spawn(move || -> Result<()> {
                    for _ in 0..64 {
                        let encoder = ctx
                            .device
                            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                        ctx.submit(encoder.finish())?;
                    }
                    Ok(())
                });
                presenter.present((&first, &layout), (w, 132), Some((&ui, 132)))?;
                worker
                    .join()
                    .map_err(|_| failure("concurrent submission failed"))??;
                Ok(())
            })?;
            let allocation = presenter.controls.as_ref().ok_or(E_FAIL)?.clone();
            presenter.present((&first, &layout), (w, h), Some((&ui, h)))?;
            assert_eq!(presenter.controls.as_ref(), Some(&allocation));
            check_detached_menu(&presenter, &mut lens, &first, layout)?;
            compare_showcase(&mut lens, &presenter, layout, capture.as_mut())?;
            eprintln!("first setup including validation {:?}", start.elapsed());
            for height in [132, 1172, 368, 132] {
                g.spotlight = height != 368;
                g.source = (w, height);
                g.output = g.source;
                g.rect[3] = super::super::u32_f32(height);
                layout.plate = g.rect;
                layout.spotlight = g.spotlight;
                layout.center[1] = g.rect[3] * 0.5;
                layout.half_size = layout.center;
                let mut request = super::super::zero_gpu_frame();
                request.width = w.cast_signed();
                request.height = height.cast_signed();
                request.refract = 2;
                let mut sources = Vec::new();
                if let Some(gpu) = &capture {
                    let _guard = gpu.shared_device.commands.lock();
                    for pixels in [&a, &b] {
                        let target = gpu.shared_device.make_texture(
                            g.source,
                            super::super::DXGI_FORMAT_B8G8R8A8_UNORM,
                            true,
                        )?;
                        assert!(gpu.shared_device.upload_subresource(
                            &target,
                            g.source,
                            pixels,
                            (w * 4) as usize
                        ));
                        sources.push(target);
                    }
                }
                let context = Arc::clone(&lens.context);
                let upload = std::env::var_os("GLASS_UPLOAD").is_some();
                lens.set_menu_composition(std::env::var_os("GLASS_MENU").is_some());
                let mut produce = |i: usize, pixels: &[u8]| -> Result<CompositionFrame> {
                    if let Some(gpu) = &mut capture {
                        if upload {
                            let frame =
                                lens.render_backdrop(g, &config, (gpu, pixels, 0..height))?;
                            assert!(gpu.shared_capture.is_some());
                            Ok(frame)
                        } else {
                            let device = Arc::clone(&gpu.shared_device);
                            let _guard = device.commands.lock();
                            let source = sources[i % 2].clone();
                            assert_eq!(
                                gpu.finish_uploaded_frame_locked(&request, (source, true), true),
                                0
                            );
                            drop(_guard);
                            assert!(gpu.has_shared_frame());
                            lens.render_capture(g, &config, gpu)
                        }
                    } else {
                        lens.render(g, &config, (pixels, 0..height))
                    }
                };
                if std::env::var_os("GLASS_PIPELINE").is_some() {
                    let bytes = (w * height * 4) as usize;
                    let inputs = [&a[..bytes], &b[..bytes]];
                    let mut panel = layout;
                    if std::env::var_os("GLASS_MENU").is_some() {
                        panel.spotlight = false;
                        panel.menu = Some(([0.; 4], 0., 1., 0.));
                        panel.half_size = panel.center.map(|v| v - 20.);
                        panel.power = 4.;
                    }
                    check_pipeline(&mut presenter, &panel, inputs, &ui, produce)?;
                    presenter.detach()?;
                    continue;
                }
                let mut times = Vec::new();
                let mut stages = [Vec::new(), Vec::new(), Vec::new()];
                let queries = (shared
                    && context
                        .device
                        .features()
                        .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS))
                .then(|| {
                    context.device.create_query_set(&wgpu::QuerySetDescriptor {
                        label: None,
                        count: 400,
                        ty: wgpu::QueryType::Timestamp,
                    })
                });
                let streaming = std::env::var_os("GLASS_STREAM").is_some();
                let mut stream_start = std::time::Instant::now();
                for i in 0..110 {
                    if i == 10 {
                        stream_start = std::time::Instant::now();
                    }
                    if i >= 10
                        && let Some(q) = &queries
                    {
                        TIMING.set(Some((q.clone(), u32::try_from(i - 10).unwrap() * 4)));
                    }
                    let pixels = if i % 2 == 0 { &a } else { &b };
                    let t = std::time::Instant::now();
                    let pixels = &pixels[..(w * height * 4) as usize];
                    let frame = produce(i, pixels)?;
                    let submitted = t.elapsed();
                    presenter.present(
                        (&frame, &layout),
                        g.output,
                        (i == 0).then_some((&ui[..], height)),
                    )?;
                    let presented = t.elapsed();
                    if !streaming || i <= 9 || i == 109 {
                        context
                            .device
                            .poll(wgpu::PollType::wait_indefinitely())
                            .map_err(failure)?;
                    }
                    if i >= 10 {
                        let elapsed = t.elapsed();
                        times.push(elapsed);
                        stages[0].push(submitted);
                        stages[1].push(presented - submitted);
                        stages[2].push(elapsed - presented);
                    }
                    if i == 109 {
                        let mode = if streaming {
                            "continuous"
                        } else {
                            "synchronized"
                        };
                        eprintln!("{mode} mean {:?}", stream_start.elapsed() / 100);
                    }
                    if i == 109 || i == 9 {
                        let mut samples = [0u8; 8];
                        frame.sample_light([w / 4, height / 2, w / 2, 0], (2, 1), &mut samples)?;
                        assert!(samples[0] < samples[2]);
                        assert!(samples[4] > samples[6]);
                    }
                }
                times.sort_unstable();
                TIMING.set(None);
                if let Some(q) = queries {
                    report_gpu(&first, &q)?;
                }
                for stage in &mut stages {
                    stage.sort_unstable();
                }
                eprintln!(
                    "submit/present/finish p50 {:?} p95 {:?}",
                    stages.each_ref().map(|s| s[49]),
                    stages.each_ref().map(|s| s[94])
                );
                eprintln!(
                    "DX12 {w}x{height} p50 {:?} p95 {:?} max {:?}",
                    times[49], times[94], times[99]
                );
                presenter.detach()?;
            }
            Ok(())
        })();
        // SAFETY: presentation objects have dropped and this thread owns hwnd.
        unsafe {
            DestroyWindow(hwnd)?;
        }
        result
    }
}
