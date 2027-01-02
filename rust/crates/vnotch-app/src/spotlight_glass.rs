use super::super::Surface;
use super::PanelRender;
use super::motion::{Phase, Pose, Scalar};
use super::view;
use super::view::View;
use super::win32::GLASS_FRAME;
use crate::Result;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

#[derive(Default)]
pub(super) struct GlassState {
    pub(super) worker: Option<crate::glass::worker::Worker>,
    pub(super) worker_gpu: bool,
    pub(super) readability: Scalar,
    pub(super) open_snapshot: Option<image::RgbaImage>,
}

impl GlassState {
    pub(super) fn park(&mut self) {
        self.clear(None);
        self.open_snapshot = None;
        self.readability.snap(0.);
    }

    pub(super) fn clear(&self, surface: Option<&mut Surface<View>>) {
        if let Some(w) = &self.worker {
            w.update(None);
        }
        if let Some(surface) = surface {
            surface.renderer.set_glass(None);
        }
    }

    pub(super) fn receive(&self, surface: Option<&mut Surface<View>>) -> bool {
        if let (Some(worker), Some(surface)) = (&self.worker, surface)
            && let Some((plate, _)) = worker.receive()
        {
            surface.renderer.set_glass(Some(plate));
            return true;
        }
        false
    }

    pub(super) fn ensure_worker(&mut self, hwnd: HWND, gpu: bool) -> Result<()> {
        if self.worker.is_none() || self.worker_gpu != gpu {
            self.worker = Some(crate::glass::worker::Worker::start(
                hwnd as isize,
                GLASS_FRAME,
                crate::glass::worker::CaptureTarget::Spotlight { gpu },
            )?);
            self.worker_gpu = gpu;
        }
        Ok(())
    }

    fn submit(
        &self,
        surface: &mut Surface<View>,
        req: &crate::glass::worker::Request,
        phase: Phase,
    ) {
        let Some(worker) = &self.worker else {
            return;
        };
        let reset = worker.update(Some(req.clone()));
        let received = self.receive(Some(surface));
        surface.renderer.align_glass(req, phase, reset && !received);
    }

    fn virtual_desktop_rect() -> (i32, i32, i32, i32) {
        // SAFETY: Read-only virtual desktop metrics on the UI thread.
        unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        }
    }

    fn request(
        (pose, position): (Pose, POINT),
        (dpi, morphing): (u32, bool),
        (settings, animation_fps): (&NotchSettings, u32),
        reduced: bool,
    ) -> Result<crate::glass::worker::Request> {
        let scale = f64::from(dpi) / 96.;
        let center = round_to_i32_ties_even(view::WIDTH * 0.5 * scale);
        let top = round_to_i32_ties_even(view::SHELL_TOP * scale);
        let sx = f64::from(position.x + center) - pose.width * 0.5 * scale;
        let sy = f64::from(position.y + top);
        let frame = crate::motion::Frame {
            width: pose.width,
            height: pose.height,
            radius: pose.radius,
            island_morph: Some((pose.top_radius / pose.radius.max(f64::EPSILON)).clamp(0., 1.)),
            content_alpha: 0.,
            morphing,
            ..Default::default()
        };
        let placement = crate::glass::Placement {
            scale,
            center: (0, 0),
            desktop: Self::virtual_desktop_rect(),
            island: pose.top_radius > 0.,
        };
        let mut config = crate::glass::shell_config(settings);
        let expansion = if reduced {
            config.distortion = 0.;
            0.
        } else {
            ((pose.height - 66.) / 420.).clamp(0., 1.)
        };
        let plan = crate::glass::Plan::spotlight(&frame, &config, placement, (sx, sy))?;
        Ok(crate::glass::worker::Request {
            plan,
            config,
            input: crate::glass::interaction::Interaction::default().sample(0., reduced),
            interval_ms: 1000. / f64::from(animation_fps.max(1)),
            expansion,
            invisible_mode: settings.invisible_mode,
        })
    }
}

impl PanelRender<'_> {
    pub(super) fn sync_glass(&mut self, pose: Pose, position: POINT, now: f64) -> Result<()> {
        let glass_on = self.liquid_glass;
        self.model.set_liquid_glass(glass_on);
        self.model.glass_dark = self.glass.readability.value_cubic_in_out(now);
        let Some(surface) = self.frame.surface.as_mut() else {
            return Ok(());
        };
        if !glass_on
            || !self.settings.enable_spotlight
            || !self.visibility.open
            || self.visibility.handoff.is_some()
            || surface.renderer.glass_access.for_liquid_glass() != crate::glass::GlassAccess::Live
        {
            self.glass.clear(Some(surface));
            return Ok(());
        }
        self.glass.ensure_worker(
            self.host.hwnd,
            self.settings.liquid_glass.use_gpu_refraction,
        )?;
        let motion = &self.frame.motion;
        let request = GlassState::request(
            (pose, position),
            (
                self.frame.dpi,
                motion.phase != Phase::Exit && motion.moving(now),
            ),
            (self.settings, self.frame.animation_fps),
            self.model.reduced,
        )?;
        self.glass.submit(surface, &request, motion.phase);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parking_spotlight_keeps_the_worker_for_the_next_open() -> Result<()> {
        let mut glass = GlassState::default();
        for _ in 0..4 {
            glass.ensure_worker(std::ptr::null_mut(), false)?;
            glass.park();
            assert!(glass.worker.is_some());
        }
        Ok(())
    }

    #[test]
    fn exit_keeps_the_whole_lens_across_fast_motion_until_the_next_capture() -> Result<()> {
        let mut settings = NotchSettings::default();
        settings.liquid_glass.use_gpu_refraction = true;
        settings.liquid_glass.opacity = 1.;
        let request = |width, y| {
            GlassState::request(
                (
                    Pose {
                        width,
                        ..Pose::default()
                    },
                    POINT { x: 0, y },
                ),
                (96, false),
                (&settings, 60),
                false,
            )
        };
        let panel = request(240., 150)?;
        let notch = request(200., 0)?;
        let mut view = View::new(96, "en")?;
        view.glass_access = crate::glass::GlassAccess::Live;
        view.set_glass(Some(crate::glass::Plate::synthetic_for_test(
            &panel.plan,
            &panel.config,
            true,
        )?));
        view.align_glass(&notch, Phase::Exit, true);
        view.align_glass(&notch, Phase::Exit, false);
        let lens = view.take_glass().ok_or("missing returning glass")?;
        let mut image = image::RgbaImage::new(200, 66);
        lens.paint_at(&mut image, (200., 66.), (1., 100., 0.));
        assert_eq!(image.get_pixel(199, 33)[0], 239);
        view.set_glass(Some(lens));
        view.align_glass(&notch, Phase::Enter, true);
        assert!(view.take_glass().is_none());
        Ok(())
    }

    #[test]
    fn moving_spotlight_samples_the_same_pixels_as_its_presented_position() -> Result<()> {
        let settings = NotchSettings::default();
        let mut frame = super::super::frame::SpotlightFrame::new();
        frame.dpi = 120;
        frame.origin = POINT { x: 300, y: 120 };
        frame.shake = 0.;
        let pose = Pose {
            x: 2.25,
            y: 3.5,
            ..Pose::default()
        };
        let position = frame.position(pose, 64.);
        assert_eq!((position.x, position.y), (290, 124));
        let request = |pose, position| {
            GlassState::request((pose, position), (frame.dpi, false), (&settings, 60), false)
        };
        let moving = request(pose, position)?;
        let settled = request(Pose::default(), POINT { x: 290, y: 124 })?;
        assert_eq!(moving.plan, settled.plan);
        Ok(())
    }

    #[test]
    fn spotlight_uses_the_host_capture_mode_and_skips_media_dimming() -> Result<()> {
        let mut settings = NotchSettings::default();
        settings.liquid_glass.variant = 1;
        for invisible in [true, false] {
            settings.invisible_mode = invisible;
            let pose = Pose {
                top_radius: 7.,
                ..Pose::default()
            };
            let request = GlassState::request(
                (pose, POINT::default()),
                (120, false),
                (&settings, 60),
                false,
            )?;
            assert_eq!(request.invisible_mode, invisible);
            assert_eq!(request.input.light, (0.5, -0.08));
            assert_eq!(request.plan.map.top_corner_radius, pose.top_radius);
            let plate =
                crate::glass::Plate::synthetic_for_test(&request.plan, &request.config, true)?;
            let mut image = image::RgbaImage::new(900, 83);
            plate.paint_at(&mut image, (720., 66.), (1.25, 360., 0.));
            assert_eq!(image.get_pixel(240, 60)[0], 240);
        }
        Ok(())
    }
}
