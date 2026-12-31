use super::super::Surface;
use super::PanelRender;
use super::motion::{Pose, Scalar};
use super::view;
use super::view::View;
use super::win32::GLASS_FRAME;
use crate::Result;
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

#[derive(Default)]
pub(super) struct GlassState {
    pub(super) worker: Option<crate::glass::worker::Worker>,
    pub(super) readability: Scalar,
    pub(super) open_snapshot: Option<image::RgbaImage>,
}

impl GlassState {
    pub(super) fn park(&mut self) {
        self.worker = None;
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

    pub(super) fn receive(&self, surface: Option<&mut Surface<View>>) {
        if let (Some(worker), Some(surface)) = (&self.worker, surface)
            && let Some((plate, _)) = worker.receive()
        {
            surface.renderer.set_glass(Some(plate));
        }
    }

    pub(super) fn ensure_worker(&mut self, hwnd: HWND) -> Result<()> {
        if self.worker.is_none() {
            self.worker = Some(crate::glass::worker::Worker::start(
                hwnd as isize,
                GLASS_FRAME,
            )?);
        }
        Ok(())
    }

    fn submit(&self, surface: &mut Surface<View>, req: &crate::glass::worker::Request) {
        let Some(worker) = &self.worker else {
            return;
        };
        if worker.update(Some(req.clone())) {
            surface.renderer.set_glass(None);
        } else {
            surface.renderer.align_glass(req);
        }
        self.receive(Some(surface));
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
        (pose, origin): (Pose, POINT),
        (dpi, morphing): (u32, bool),
        (settings, animation_fps): (&NotchSettings, u32),
        reduced: bool,
    ) -> Result<crate::glass::worker::Request> {
        let scale = f64::from(dpi) / 96.;
        let sx = f64::from(origin.x) + ((view::WIDTH - pose.width) * 0.5 + pose.x) * scale;
        let sy = f64::from(origin.y) + (16. + pose.y) * scale;
        let frame = crate::motion::Frame {
            width: pose.width,
            height: pose.height,
            radius: pose.radius,
            content_alpha: pose.content,
            morphing,
            ..Default::default()
        };
        let placement = crate::glass::Placement {
            scale,
            center: (0, 0),
            desktop: Self::virtual_desktop_rect(),
            island: pose.top_radius > 0.,
        };
        let mut config = settings.liquid_glass.clone();
        let expansion = if reduced {
            config.distortion = 0.;
            0.
        } else {
            ((pose.height - 66.) / 420.).clamp(0., 1.)
        };
        let plan = crate::glass::Plan::at_origin(&frame, &config, placement, (sx, sy))?;
        Ok(crate::glass::worker::Request {
            plan,
            config,
            input: crate::glass::interaction::LensInput::SHADER_DEFAULTS,
            interval_ms: 1000. / f64::from(animation_fps.max(1)),
            expansion,
            invisible_mode: false,
        })
    }
}

impl PanelRender<'_> {
    pub(super) fn sync_glass(&mut self, pose: Pose, now: f64) -> Result<()> {
        let glass_on = self.liquid_glass;
        self.model.set_liquid_glass(glass_on);
        self.model.glass_dark = self.glass.readability.value_cubic_in_out(now);
        self.model
            .set_hide_glass_rims(glass_on && self.visibility.closing && pose.top_radius > 0.);
        let Some(surface) = self.frame.surface.as_mut() else {
            return Ok(());
        };
        if !glass_on
            || !self.visibility.open
            || surface.renderer.glass_access != crate::glass::GlassAccess::Live
        {
            self.glass.clear(Some(surface));
            return Ok(());
        }
        self.glass.ensure_worker(self.host.hwnd)?;
        let request = GlassState::request(
            (pose, self.frame.origin),
            (self.frame.dpi, self.frame.motion.moving(now)),
            (self.settings, self.frame.animation_fps),
            self.model.reduced,
        )?;
        self.glass.submit(surface, &request);
        Ok(())
    }
}
