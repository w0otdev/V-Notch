use super::{
    Frame, GLASS_FRAME, MainView, NotchSettings, RELEASE, Renderer, Result, Surface, frame_clock,
    outside_shell, visibility,
};
use crate::canvas::Rect;
use crate::glass::{GlassShape, GlassSurface, Plan, Plate, worker};
use crate::menu_motion::{
    LiquidFrame, LiquidMorph, StatusMenuHandoff, handoff_labels, mix_menu_controls, popup_labels,
};
use image::{GenericImage, RgbaImage};
use std::time::Instant;
use vnotch_core::platform::round_to_i32_ties_even as round;
use vnotch_core::settings::LiquidGlassConfig;
use windows_sys::Win32::Foundation::{RECT, SIZE};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::{GetSystemMetrics, MSG, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE},
};

pub(super) const MENU_GLASS_FRAME: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 28;

#[derive(Default)]
pub(super) struct MenuGlass(Option<Box<MenuLens>>);

struct MenuLens {
    worker: worker::Worker,
    plate: Option<Plate>,
    config: LiquidGlassConfig,
    scale: f64,
    interval_ms: f64,
    invisible: bool,
    shadow: bool,
    reduced: bool,
    button: Rect,
    target: Rect,
    previous: Option<Rect>,
    outgoing: Option<RgbaImage>,
    started: f64,
    opacity: f64,
    dirty: bool,
    motion: Option<LiquidMorph>,
    moving: bool,
    closing: bool,
    submenu: bool,
    last: f64,
    now: f64,
    origin: (f64, f64),
    fallback: RgbaImage,
    padded: RgbaImage,
}

impl MenuGlass {
    pub(super) fn enabled(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn set_submenu(&mut self) {
        if let Some(lens) = &mut self.0 {
            lens.submenu = true;
        }
    }

    pub(super) fn handoff_controls<'a>(
        &'a self,
        controls: &'a RgbaImage,
    ) -> (&'a RgbaImage, Option<f64>) {
        let Some(lens) = &self.0 else {
            return (controls, None);
        };
        let visible = if lens.outgoing.is_some() {
            &lens.padded
        } else {
            controls
        };
        (visible, Some(lens.opacity))
    }

    pub(super) fn moving(&self) -> bool {
        self.0.as_ref().is_some_and(|lens| lens.moving)
    }

    pub(super) fn sync(
        &mut self,
        (hwnd, scale, now): (HWND, f64, f64),
        (settings, reduced, live): (&NotchSettings, bool, bool),
        button: Rect,
        handoff: &mut Option<StatusMenuHandoff>,
    ) -> Result<bool> {
        if !live || !settings.notch_style.eq_ignore_ascii_case("liquidglass") {
            return Ok(self.0.take().is_some());
        }
        let mut config = crate::glass::shell_config(settings);
        config
            .advanced
            .shadow_offset
            .get_or_insert(crate::power_view::SHADOW_OFFSET);
        if settings.liquid_glass_preset == "custom" && settings.liquid_glass_custom.is_none() {
            config.variant = settings.liquid_glass.variant;
        }
        if reduced {
            config.distortion = 0.;
        }
        if let Some(lens) = &mut self.0 {
            if lens.config != config
                || lens.invisible != settings.invisible_mode
                || lens.scale.to_bits() != scale.to_bits()
            {
                lens.plate = None;
                lens.dirty = true;
            }
            lens.dirty |= lens.shadow != settings.enable_shadow
                || lens.reduced != reduced
                || lens.button != button;
            lens.scale = scale;
            lens.config = config;
            lens.invisible = settings.invisible_mode;
            lens.shadow = settings.enable_shadow;
            lens.reduced = reduced;
            lens.now = now;
            lens.button = button;
            if let Some(previous) = handoff.take() {
                lens.previous = Some(previous.rect);
                lens.outgoing = Some(previous.outgoing_snapshot);
                lens.started = now;
                lens.last = now;
                lens.motion = None;
                lens.moving = true;
                lens.dirty = true;
                return Ok(true);
            }
            return Ok(false);
        }
        let worker =
            worker::Worker::start(hwnd as isize, MENU_GLASS_FRAME, worker::CaptureTarget::Menu)?;
        let previous = handoff.take();
        self.0 = Some(Box::new(MenuLens {
            worker,
            plate: None,
            config,
            scale,
            interval_ms: 1000. / f64::from(frame_clock::dialog_fps(settings, None)),
            invisible: settings.invisible_mode,
            shadow: settings.enable_shadow,
            reduced,
            button,
            target: button,
            previous: previous.as_ref().map(|h| h.rect),
            outgoing: previous.map(|h| h.outgoing_snapshot),
            started: now,
            opacity: 0.,
            dirty: true,
            motion: None,
            moving: true,
            closing: false,
            submenu: false,
            last: now,
            now,
            origin: (crate::power_view::LEFT, crate::power_view::TOP),
            fallback: RgbaImage::default(),
            padded: RgbaImage::default(),
        }));
        Ok(true)
    }

    pub(super) fn present(
        &mut self,
        window: (HWND, &mut Option<Surface<()>>),
        (controls, changed): (&RgbaImage, bool),
        (target, origin): (RECT, (f64, f64)),
    ) -> Result<RECT> {
        let lens = self.0.as_mut().ok_or("Missing liquid menu")?;
        let rect = super::power_win32::rect_dips(target, lens.scale);
        lens.dirty |= changed || lens.origin != origin || lens.target != rect;
        lens.origin = origin;
        lens.target = rect;
        if let Some(motion) = &mut lens.motion {
            motion.retarget(lens.button, rect);
        } else {
            lens.motion = Some(LiquidMorph::popup(lens.button, rect, lens.previous));
        }
        lens.draw(window, controls)?
            .ok_or_else(|| "Missing menu frame".into())
    }

    pub(super) fn close(
        &mut self,
        window: (HWND, &mut Option<Surface<()>>),
        controls: &RgbaImage,
        now: f64,
    ) -> Result<bool> {
        let Some(lens) = &mut self.0 else {
            return Ok(true);
        };
        if !lens.closing {
            if let Some(motion) = &mut lens.motion {
                if lens.submenu && lens.previous.is_some() {
                    lens.previous = motion.frame().map(|frame| frame.rect);
                }
                motion.close();
            }
            lens.closing = true;
            lens.moving = true;
            lens.started = now;
            lens.last = now;
        }
        lens.now = now;
        Ok(lens.draw(window, controls)?.is_none())
    }
}

impl MenuLens {
    fn label_fade(switching: bool, elapsed: f64) -> f64 {
        if switching {
            handoff_labels(elapsed)
        } else {
            popup_labels(elapsed, 1., false)
        }
    }

    fn advance(&mut self) -> Option<(LiquidFrame, f64, f64, f64)> {
        let motion = self.motion.as_mut()?;
        let speed = if self.submenu {
            LiquidMorph::SUBMENU_SPEED
        } else {
            1.
        };
        let elapsed = (self.now - self.started).max(0.) * 0.001 * speed;
        self.moving = motion.advance((self.now - self.last) * 0.001 * speed, self.reduced);
        self.moving |= !self.reduced
            && !self.closing
            && Self::label_fade(self.previous.is_some(), elapsed) < 1.;
        self.last = self.now;
        let mut frame = motion.frame()?;
        let (fade, spacing) = if self.submenu {
            if self.reduced || (self.previous.is_some() && !self.closing) {
                (1., 0.)
            } else {
                frame.submenu(self.button, self.previous.unwrap_or(self.target))
            }
        } else {
            let fade = if self.closing {
                LiquidMorph::close_opacity(elapsed)
            } else {
                1.
            };
            (fade, f64::from(LiquidMorph::SPACING))
        };
        Some((frame, elapsed, fade, spacing))
    }

    fn local_trigger(&self, position: POINT, spacing: f64) -> Rect {
        let [bx, by, bw, bh] = self.button;
        let [tx, ty, tw, th] = self.target;
        if spacing <= 0. || (bx < tx + tw && bx + bw > tx && by < ty + th && by + bh > ty) {
            return [0.; 4];
        }
        [
            bx * self.scale - f64::from(position.x),
            by * self.scale - f64::from(position.y),
            bw * self.scale,
            bh * self.scale,
        ]
    }

    fn draw(
        &mut self,
        (hwnd, buffer): (HWND, &mut Option<Surface<()>>),
        controls: &RgbaImage,
    ) -> Result<Option<RECT>> {
        let was_moving = self.moving;
        let Some((frame, elapsed, fade, spacing)) = self.advance() else {
            return Ok(None);
        };
        let alpha = crate::render::byte(255. * fade);
        if self.closing && alpha == 0 {
            self.moving = false;
            return Ok(None);
        }
        let [x, y, width, height] = frame.rect;
        let scale = self.scale;
        let left = round(x * scale);
        let top = round(y * scale);
        let bounds = RECT {
            left,
            top,
            right: left + round(width * scale),
            bottom: top + round(height * scale),
        };
        let position = POINT {
            x: left - round(self.origin.0 * scale),
            y: top - round(self.origin.1 * scale),
        };
        let (shape, fresh) = self.capture(frame, (left, top))?;
        if !self.dirty && !was_moving && !self.moving && !fresh && buffer.is_some() {
            return Ok(Some(bounds));
        }
        let size = self.prepare_surface(buffer, controls, frame)?;
        let surface = buffer.as_mut().ok_or("Missing menu layer")?;
        let upload = self.prepare_controls(controls, size, height, elapsed)?;
        let overlay = if self.outgoing.is_some() || controls.dimensions() != size {
            &self.padded
        } else {
            controls
        };
        let opacity = self.opacity;
        let button = self.local_trigger(position, spacing);
        let spacing = spacing * scale;
        if let Some(plate) = &mut self.plate
            && let Some(mut glass) = plate.compose(
                shape,
                GlassSurface::Notch {
                    glow: 0.,
                    mirrored: false,
                },
                self.shadow,
            )
        {
            use crate::glass::gpu::scalar;
            glass.layout.columns = [0., scalar(f64::from(size.0))];
            glass.layout.readability = scalar(crate::tray_view::GLASS_READING_SHADE);
            glass.layout.shadow =
                scalar(crate::glass::menu_shadow_opacity(&self.config, self.shadow));
            glass.layout.fade = scalar(fade);
            let dispersion =
                self.config.chromatic_aberration * self.config.refraction.clamp(0., 1.);
            glass.layout.menu = Some((
                button.map(scalar),
                scalar(spacing),
                scalar(opacity),
                scalar(dispersion),
            ));
            glass.rows = size.1;
            match surface.present_glass((hwnd, position, 255), &glass, |_| {
                Some((overlay, if upload { size.1 } else { 0 }))
            }) {
                Ok(()) => return Ok(Some(bounds)),
                Err(error) => {
                    crate::media::report(format_args!("Present menu glass: {error}"));
                    if let Err(error) = plate.materialize() {
                        crate::media::report(format_args!(
                            "Read menu glass for CPU fallback: {error}"
                        ));
                        self.plate = None;
                    }
                }
            }
        }
        surface.reset_composition();
        crate::glass::paint_menu(
            &mut self.fallback,
            overlay,
            (self.plate.as_ref(), &self.config, self.shadow),
            (frame, self.origin, scale),
            (button, spacing, opacity),
        );
        surface.upload_subrect(&self.fallback)?;
        surface.show_at(hwnd, position, alpha)?;
        Ok(Some(bounds))
    }

    fn prepare_controls(
        &mut self,
        controls: &RgbaImage,
        size: (u32, u32),
        height: f64,
        elapsed: f64,
    ) -> Result<bool> {
        let growth = (height - self.button[3]) / (self.target[3] - self.button[3]);
        let growth = if growth.is_finite() { growth } else { 1. };
        let fade = Self::label_fade(self.previous.is_some(), elapsed);
        let mut upload = std::mem::take(&mut self.dirty);
        if self.reduced || fade >= 1. && !self.closing {
            upload |= self.outgoing.take().is_some();
        }
        self.opacity = if self.reduced {
            1.
        } else if self.closing {
            self.opacity.min(popup_labels(elapsed, growth, true))
        } else if self.previous.is_some() {
            1.
        } else {
            popup_labels(elapsed, growth, false)
        };
        if self.outgoing.is_none() && controls.dimensions() == size {
            return Ok(upload);
        }
        if self.padded.dimensions() != size {
            self.padded = RgbaImage::new(size.0, size.1);
            upload = true;
        }
        if let Some(previous) = &self.outgoing {
            if !self.closing && (upload || fade > 0.) {
                let origin = (
                    round(self.origin.0 * self.scale).cast_unsigned(),
                    round(self.origin.1 * self.scale).cast_unsigned(),
                );
                mix_menu_controls(
                    &mut self.padded,
                    controls,
                    previous,
                    origin,
                    crate::render::byte(255. * fade),
                );
                upload = true;
            }
        } else if upload {
            self.padded.as_mut().fill(0);
            self.padded.copy_from(controls, 0, 0)?;
        }
        Ok(upload)
    }

    fn prepare_surface(
        &self,
        buffer: &mut Option<Surface<()>>,
        controls: &RgbaImage,
        frame: LiquidFrame,
    ) -> Result<(u32, u32)> {
        let scale = self.scale;
        let mut start = self.previous.unwrap_or(self.button);
        if self.submenu && self.previous.is_none() {
            start[2] = 0.;
        }
        let extent = |axis: usize, padding: f64| {
            let peak = LiquidMorph::popup_extent(start[axis], self.target[axis]);
            crate::canvas::pixel_bound(((frame.rect[axis].max(peak) + padding * 2.) * scale).ceil())
        };
        let width = controls.width().max(extent(2, self.origin.0));
        let height = controls.height().max(extent(3, self.origin.1));
        if buffer.as_ref().is_none_or(|s| {
            s.size.cx.cast_unsigned() < width
                || s.size.cy.cast_unsigned() < height
                || s.scale.to_bits() != scale.to_bits()
        }) {
            let size = SIZE {
                cx: i32::try_from(width)?,
                cy: i32::try_from(height)?,
            };
            let dpi = u32::try_from(round(scale * 96.))?;
            if self.submenu
                && let Some(surface) = buffer
                    .as_mut()
                    .filter(|s| s.scale.to_bits() == scale.to_bits())
            {
                surface.grow_menu(size, dpi)?;
            } else {
                *buffer = Some(Surface::allocate_surface((), size, dpi)?);
            }
        }
        let surface = buffer.as_ref().ok_or("Missing menu layer")?;
        Ok((
            surface.size.cx.cast_unsigned(),
            surface.size.cy.cast_unsigned(),
        ))
    }

    fn capture(
        &mut self,
        frame: LiquidFrame,
        (left, top): (i32, i32),
    ) -> Result<(GlassShape, bool)> {
        let [_, _, width, height] = frame.rect;
        let radius = frame.radius;
        let pose = Frame {
            width,
            height,
            radius,
            morphing: self.moving,
            ..Default::default()
        };
        let placement = GlassSession::placement(POINT::default(), self.scale, true);
        let live = worker::Request {
            plan: Plan::at_origin(
                &pose,
                &self.config,
                placement,
                (f64::from(left), f64::from(top)),
            )?,
            config: self.config.clone(),
            input: crate::glass::interaction::Interaction::default().sample(0., self.reduced),
            interval_ms: self.interval_ms,
            expansion: 0.,
            invisible_mode: self.invisible,
        };
        let mut capture = live.clone();
        if self.config.use_gpu_refraction {
            capture.plan = Plan::menu(
                &self.config,
                placement,
                self.target,
                [self.button, self.previous.unwrap_or(self.button)],
            )?;
        } else {
            capture.plan.menu = true;
        }
        let reset = self.worker.update(Some(capture)) && !self.moving;
        if reset {
            self.plate = None;
        }
        let received = self.worker.receive();
        let fresh = reset || received.is_some();
        if let Some((plate, _)) = received {
            self.plate = Some(plate);
        }
        if let Some(plate) = &mut self.plate {
            plate.align(&live);
        }
        Ok((
            GlassShape {
                size: (width, height),
                center_x: self.origin.0 + width * 0.5,
                top: self.origin.1,
                scale: self.scale,
                radii: (radius, radius),
                power: frame.exponent,
            },
            fresh,
        ))
    }
}

#[derive(Default)]
pub(super) struct GlassSession {
    worker: Option<crate::glass::worker::Worker>,
    pointer: crate::glass::interaction::Interaction,
    dirty: bool,
}

impl GlassSession {
    pub(super) fn request(
        &mut self,
        (view, clock): (&MainView, &frame_clock::FrameClock),
        (scale, frame): (f64, &Frame),
        (center, now): (POINT, f64),
    ) -> Result<crate::glass::worker::Request> {
        let data = &view.settings;
        let mut config = crate::glass::shell_config(data);
        if config.use_gpu_refraction {
            config.dark_glass = config.advanced.dark_face.unwrap_or(true);
        }
        let reduced = view.reduced();
        let expansion = if reduced {
            config.distortion = 0.0;
            0.0
        } else {
            crate::glass::expansion(frame, view)
        };
        Ok(crate::glass::worker::Request {
            plan: crate::glass::Plan::new(
                frame,
                &config,
                Self::placement(center, scale, view.island),
            )?,
            config,
            interval_ms: clock.glass_interval_ms(data),
            expansion,
            input: self.pointer.sample(now, reduced),
            invisible_mode: data.invisible_mode,
        })
    }

    fn placement(center: POINT, scale: f64, island: bool) -> crate::glass::Placement {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        };
        // SAFETY: these system metric queries take constant IDs and return physical pixels.
        let desktop = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        crate::glass::Placement {
            scale,
            center: (center.x, center.y),
            desktop,
            island,
        }
    }

    pub(super) fn pause(&mut self, renderer: &mut Renderer) {
        self.pointer.hide();
        self.dirty = false;
        if let Some(worker) = &self.worker {
            worker.update(None);
        }
        renderer.set_glass(None);
    }

    pub(super) fn update(
        &mut self,
        (hwnd, renderer): (HWND, &mut Renderer),
        request: &crate::glass::worker::Request,
        returning: Option<crate::glass::Plate>,
    ) -> Result<()> {
        if self.worker.is_none() {
            self.worker = Some(crate::glass::worker::Worker::start(
                hwnd as isize,
                GLASS_FRAME,
                crate::glass::worker::CaptureTarget::Notch,
            )?);
        }
        if let Some(worker) = &self.worker {
            if worker.update(Some(request.clone())) {
                renderer.set_glass(returning);
            }
            renderer.align_glass(request);
        }
        Ok(())
    }

    pub(super) fn receive(
        &mut self,
        visibility: &visibility::Visibility,
        settings: &NotchSettings,
        renderer: &mut Renderer,
    ) -> Option<Instant> {
        if let Some((plate, started)) = self
            .worker
            .as_ref()
            .and_then(crate::glass::worker::Worker::receive)
            && !visibility.hidden()
            && renderer.live_glass()
            && settings.notch_style.eq_ignore_ascii_case("liquidglass")
        {
            renderer.set_glass(Some(plate));
            self.dirty = true;
            return Some(started);
        }
        None
    }

    pub(super) fn refresh_backdrop(&self) {
        if let Some(worker) = &self.worker {
            worker.refresh_backdrop();
        }
    }

    pub(super) fn release_worker(&mut self) {
        self.worker = None;
    }

    pub(super) fn stop(&mut self) {
        self.release_worker();
        self.pointer.hide();
    }

    pub(super) fn animating(&self) -> bool {
        self.pointer.animating()
    }

    pub(super) fn dirty(&self) -> bool {
        self.dirty
    }

    pub(super) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub(super) fn presented(&mut self) {
        self.dirty = false;
    }

    pub(super) fn input(
        &mut self,
        (view, surface): (&mut MainView, &Surface),
        msg: &MSG,
        now: f64,
    ) -> bool {
        let running = self.pointer.animating();
        match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN => {
                let frame = view.frame(now);
                let (x, y) = surface.notch_point(msg.lParam, frame.width, view.island);
                let point = (x / frame.width.max(1.0), y / frame.height.max(1.0));
                if msg.message == WM_LBUTTONDOWN {
                    let compact = frame.page == vnotch_core::platform::NotchView::Compact
                        && !view.running()
                        && !frame.morphing;
                    self.pointer.notch_press(point, compact, now);
                } else {
                    self.pointer.move_to(point, msg.wParam & 1 != 0, now);
                }
            }
            WM_LBUTTONUP | RELEASE => self.pointer.release(!outside_shell(), now),
            super::WM_MOUSELEAVE => self.pointer.release(false, now),
            _ => return false,
        }
        !running
    }
}
