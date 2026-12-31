use super::{
    Frame, GLASS_FRAME, MainView, NotchSettings, RELEASE, Renderer, Result, Surface, frame_clock,
    outside_shell, visibility,
};
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::{GetSystemMetrics, MSG, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE},
};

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
        let mut config = data.liquid_glass.clone();
        let reduced = view.reduced();
        if !config.use_gpu_refraction {
            self.pointer.hide();
        }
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
        (frame, view): (&Frame, &MainView),
    ) -> Result<()> {
        if self.worker.is_none() {
            self.worker = Some(crate::glass::worker::Worker::start(
                hwnd as isize,
                GLASS_FRAME,
            )?);
        }
        if let Some(worker) = &self.worker {
            if worker.update(Some(request.clone())) {
                renderer.set_glass(None);
            } else if !frame.morphing || !view.switching_page() {
                renderer.align_glass(request);
            }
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
                    self.pointer.press(point, now);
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
