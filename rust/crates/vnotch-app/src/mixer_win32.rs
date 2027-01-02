use super::{MainView, NotchView, Result, Surface, coalesce_wheel_delta};
use crate::mixer_worker::Worker;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
    WindowsAndMessaging::{MSG, WM_MOUSEMOVE, WM_MOUSEWHEEL},
};

#[derive(Default)]
pub(super) struct Session {
    worker: Option<Worker>,
}

impl Session {
    pub(super) fn active(&self) -> bool {
        self.worker.is_some()
    }

    pub(super) fn sync(&mut self, view: &MainView) -> Result<()> {
        if view.target() != NotchView::AudioMixer {
            self.worker = None;
        } else if self.worker.is_none() {
            self.worker = Some(Worker::start()?);
        }
        Ok(())
    }

    pub(super) fn press(
        &self,
        hwnd: HWND,
        view: &mut MainView,
        (point, now): ((f64, f64), f64),
    ) -> bool {
        if view.running() {
            return false;
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        if view.mixer.menu.is_none() && !(point.1 >= 40.0 && (19.0..701.0).contains(&point.0)) {
            return false;
        }
        if let Some(write) = view.mixer.press(point, now) {
            worker.send(write);
        }
        if view.mixer.dragging() || view.mixer.holding_button() {
            // SAFETY: Capture belongs to this window's input thread.
            unsafe { SetCapture(hwnd) };
        }
        true
    }

    pub(super) fn pointer(
        &self,
        hwnd: HWND,
        (view, surface): (&mut MainView, &Surface),
        (msg, now): (&MSG, f64),
    ) -> Result<bool> {
        match msg.message {
            super::WM_MOUSELEAVE => return Ok(view.mixer.point(None, now)),
            WM_MOUSEWHEEL => {
                let delta = coalesce_wheel_delta(hwnd, msg);
                return Ok(view.mixer.scroll_by(-f64::from(delta) / 120.0 * 48.0, now));
            }
            WM_MOUSEMOVE => {
                let width = view.frame(now).width;
                let point = surface.notch_point(msg.lParam, width, view.island);
                if view.mixer.pointer.is_none() {
                    super::WindowInput::track_window_leave(hwnd)?;
                }
                let changed = view.mixer.point(Some(point), now);
                if let Some(write) = view.mixer.drag(point.0)
                    && let Some(worker) = &self.worker
                {
                    worker.send(write);
                } else {
                    return Ok(changed);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn poll(&self, hwnd: HWND, view: &mut MainView, now: f64) -> Option<bool> {
        if let Some(worker) = &self.worker
            && view.target() == NotchView::AudioMixer
        {
            let dragging = view.mixer.dragging();
            let changed = worker
                .receive()
                .is_some_and(|snapshot| view.mixer.update(snapshot, now));
            if dragging && !view.mixer.dragging() {
                // SAFETY: The polled endpoint disappeared while this window owned its slider.
                unsafe {
                    if GetCapture() == hwnd {
                        ReleaseCapture();
                    }
                }
            }
            return Some(changed);
        }
        None
    }
}
