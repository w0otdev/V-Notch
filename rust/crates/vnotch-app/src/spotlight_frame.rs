use super::super::Surface;
use super::WindowSession;
use super::motion::{Motion, Phase, Pose};
use super::view::{Model, View};
use super::win32::monitor;
use super::{Notch, motion};
use crate::Result;
use crate::clock::Clip;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::NotchSettings;
use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};

pub(super) struct SpotlightFrame {
    pub(super) surface: Option<Surface<View>>,
    pub(super) origin: POINT,
    pub(super) dpi: u32,
    pub(super) animation_fps: u32,
    pub(super) notch: Option<Notch>,
    pub(super) motion: Motion,
    pub(super) shake: f64,
    pub(super) expires: f64,
}

impl Motion {
    pub(super) fn sync_height(&mut self, model: &mut Model, closing: bool, now: f64) {
        let height = model.height(now);
        let entering = matches!(self.phase, Phase::Enter | Phase::Reverse) && self.moving(now);
        if !closing && !entering && (height - self.to.height).abs() > f64::EPSILON {
            if (self.to.height - 66.).abs() <= f64::EPSILON {
                model.reveal_at = Some(now);
            }
            self.resize_content(now, height, model.ai);
            if model.reduced {
                self.duration = 0.;
            }
        }
    }
}

impl Surface<View> {
    fn new_spotlight(dpi: u32, settings: &NotchSettings) -> Result<Self> {
        let mut view = View::new(dpi, &settings.language)?;
        view.set_accent(&settings.accent_color);
        let size = SIZE {
            cx: i32::try_from(view.image.width())?,
            cy: i32::try_from(view.image.height())?,
        };
        Self::allocate_surface(view, size, dpi)
    }

    pub(super) fn present_spotlight(
        &mut self,
        (hwnd, position): (HWND, POINT),
        (model, pose): (&Model, Pose),
        now: f64,
    ) -> Result<()> {
        self.renderer.draw(model, pose, now)?;
        if let Some(glass) = self.renderer.composition(model, pose) {
            match self.present_glass((hwnd, position, 255), &glass, |v| Some((&v.image, v.damage_bottom))) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    crate::media::report(format_args!("Present Spotlight glass: {error}"));
                    self.renderer.materialize_glass()?;
                    self.renderer.draw(model, pose, now)?;
                }
            }
        }
        self.reset_composition();
        self.upload(|v| {
            (
                &v.image,
                Clip {
                    left: 0,
                    top: 0,
                    right: v.image.width(),
                    bottom: v.damage_bottom,
                },
            )
        })?;
        self.show_at(hwnd, position, 255)?;
        Ok(())
    }
}

impl SpotlightFrame {
    pub(super) fn new() -> Self {
        Self {
            surface: None,
            origin: POINT::default(),
            dpi: 96,
            animation_fps: 60,
            notch: None,
            motion: Motion::default(),
            shake: -1000.,
            expires: 0.,
        }
    }

    pub(super) fn position(&self, pose: Pose, now: f64) -> POINT {
        let scale = f64::from(self.dpi) / 96.;
        let x = pose.x + motion::shake(now - self.shake);
        POINT {
            x: self.origin.x + round_to_i32_ties_even((x * scale).round()),
            y: self.origin.y + round_to_i32_ties_even((pose.y * scale).round()),
        }
    }

    pub(super) fn pose(&self) -> Option<Pose> {
        let n = self.notch?;
        let b = n.bounds;
        let scale = f64::from(self.dpi) / 96.;
        // SAFETY: MonitorFromRect only borrows the two live screen rectangles.
        unsafe {
            use windows_sys::Win32::Graphics::Gdi::{
                MONITOR_DEFAULTTONEAREST, MonitorFromPoint, MonitorFromRect,
            };
            if MonitorFromRect(&raw const b, MONITOR_DEFAULTTONEAREST)
                != MonitorFromPoint(
                    POINT {
                        x: self.origin.x + round_to_i32_ties_even((484. * scale).trunc()),
                        y: self.origin.y + round_to_i32_ties_even((32. * scale).trunc()),
                    },
                    MONITOR_DEFAULTTONEAREST,
                )
            {
                return None;
            }
        }
        Some(Pose {
            width: f64::from(b.right - b.left) / scale,
            height: f64::from(b.bottom - b.top) / scale,
            x: f64::from(i32::midpoint(b.right, b.left) - self.origin.x) / scale - 484.,
            y: f64::from(b.top - self.origin.y) / scale - 16.,
            top_radius: n.top,
            radius: n.bottom,
            ..Default::default()
        })
    }

    pub(super) fn sync_surface(&mut self, settings: &NotchSettings) -> Result<()> {
        let (origin, dpi) = monitor()?;
        if self.surface.is_none() || self.dpi != dpi {
            self.surface = Some(Surface::new_spotlight(dpi, settings)?);
            self.dpi = dpi;
        } else if let Some(surface) = &mut self.surface {
            surface.renderer.glass_access = crate::glass::GlassAccess::system();
        }
        self.animation_fps = super::super::frame_clock::dialog_fps(settings, None);
        self.origin = origin;
        Ok(())
    }

    pub(super) fn trigger_shake(&mut self, now: f64, reduced: bool) {
        if !reduced && now - self.shake >= 350. {
            self.shake = now;
        }
    }
}

impl WindowSession<'_> {
    pub(super) fn sync_surface(&mut self) -> Result<()> {
        self.scene.frame.sync_surface(self.settings)
    }
}
