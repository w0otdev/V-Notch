use super::{Frame, Preview, RELEASE, Result, WM_MOUSELEAVE};
use crate::devices::{Placement, displays};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MSG, SM_CXSCREEN, WM_CANCELMODE, WM_LBUTTONUP, WM_MOUSEMOVE,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_physical_pixels_are_still_a_click_and_crossing_back_keeps_dragging() {
        let origin = POINT { x: 350, y: -480 };
        let mut drag = Drag::start(POINT { x: 360, y: -455 }, origin);
        assert!(!drag.update(POINT { x: 357, y: -452 }));
        assert!(!drag.moved);
        assert!(drag.update(POINT { x: 356, y: -452 }));
        assert_eq!((drag.anchor.x, drag.anchor.y), (346, -477));
        assert!(drag.update(POINT { x: -800, y: 100 }));
        assert_eq!((drag.anchor.x, drag.anchor.y), (-810, 75));
        assert!(drag.update(POINT { x: 360, y: -455 }));
        assert!(drag.moved);
        assert_eq!((drag.anchor.x, drag.anchor.y), (350, -480));
    }

    #[test]
    fn dragging_intercepts_background_clicks_but_leaves_the_clock_interactive() -> Result<()> {
        use vnotch_core::platform::NotchView;
        let mut view = crate::motion::MainView::new(crate::Layout {
            island: true,
            widget: true,
        })?;
        view.settings.allow_notch_dragging = true;
        assert!(view.press((80.0, 12.0), 0.0, 0)?);
        assert_eq!(view.target(), NotchView::Compact);
        view.toggle(10.0);
        view.frame(1200.0);
        assert!(!view.press((380.0, 100.0), 1250.0, 0)?);
        assert_eq!(view.target(), NotchView::Timer);
        Ok(())
    }
}

struct Drag {
    start: POINT,
    origin: POINT,
    anchor: POINT,
    moved: bool,
}

impl Drag {
    fn start(start: POINT, origin: POINT) -> Self {
        Self {
            start,
            origin,
            anchor: origin,
            moved: false,
        }
    }

    fn update(&mut self, point: POINT) -> bool {
        let dx = point.x.saturating_sub(self.start.x);
        let dy = point.y.saturating_sub(self.start.y);
        if !self.moved && dx.unsigned_abs() <= 3 && dy.unsigned_abs() <= 3 {
            return false;
        }
        self.moved = true;
        self.anchor = POINT {
            x: self.origin.x.saturating_add(dx),
            y: self.origin.y.saturating_add(dy),
        };
        true
    }
}

enum DragEvent {
    Handled(bool),
    Released(Drag),
}

#[derive(Default)]
pub(super) struct State {
    pub(super) center: POINT,
    pub(super) display: Option<crate::devices::Display>,
    drag: Option<Drag>,
}

impl State {
    pub(super) fn select(
        &mut self,
        data: &super::NotchSettings,
    ) -> Option<&crate::devices::Display> {
        let screens = displays();
        self.display = crate::devices::resolve(&screens, data).cloned();
        if let Some(screen) = &self.display {
            self.center = screen.anchor();
        } else {
            self.center = POINT {
                // SAFETY: The primary display metric is available without an HWND.
                x: unsafe { GetSystemMetrics(SM_CXSCREEN) } / 2,
                y: 0,
            };
        }
        self.display.as_ref()
    }

    pub(super) fn monitor_top(&self) -> i32 {
        self.display
            .as_ref()
            .map_or(self.center.y, |screen| screen.anchor().y)
    }

    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn notification_area(&self, scale: f64, island: bool) -> (f64, f64) {
        self.display
            .as_ref()
            .map_or((f64::INFINITY, f64::INFINITY), |screen| {
                screen.notification_area(self.center.y, scale, island)
            })
    }

    pub(super) fn fit_anchor(
        &mut self,
        frame: &Frame,
        view: &super::MainView,
        scale: f64,
    ) -> Result<()> {
        if let Some(drag) = &self.drag {
            self.center = drag.anchor;
        } else if let Some(screen) = &self.display {
            let top = if view.island { 8.0 } else { 0.0 };
            self.center = screen.place(&view.settings, (frame.width, frame.height + top), scale)?;
        }
        Ok(())
    }

    pub(super) fn begin_drag(&mut self, hwnd: HWND, point: POINT) {
        // SAFETY: The event runs on the UI thread that owns this live capture window.
        unsafe {
            SetCapture(hwnd);
            if GetCapture() == hwnd {
                self.drag = Some(Drag::start(point, self.center));
            }
        }
    }

    fn drag_event(&mut self, hwnd: HWND, msg: &MSG) -> Option<DragEvent> {
        let drag = self.drag.as_mut()?;
        match msg.message {
            WM_MOUSEMOVE => return Some(DragEvent::Handled(drag.update(msg.pt))),
            WM_MOUSELEAVE => return Some(DragEvent::Handled(false)),
            WM_LBUTTONUP | RELEASE | WM_CANCELMODE => {}
            _ => return None,
        }
        // SAFETY: The UI thread checks the capture owner before changing mouse capture.
        unsafe {
            if GetCapture() == hwnd {
                if msg.message == RELEASE {
                    return Some(DragEvent::Handled(false));
                }
                ReleaseCapture();
            }
        }
        let drag = self.drag.take()?;
        Some(DragEvent::Released(drag))
    }

    pub(super) fn cancel_drag(&mut self, hwnd: HWND) {
        if self.drag.take().is_some() {
            // SAFETY: The UI thread checks the capture owner before changing mouse capture.
            unsafe {
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
            }
        }
    }
}

impl Preview {
    pub(super) fn drag_event(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        let drag = match self.placement.drag_event(self.hwnd, msg) {
            None => return Ok(None),
            Some(DragEvent::Handled(changed)) => return Ok(Some(changed)),
            Some(DragEvent::Released(drag)) => drag,
        };
        if msg.message == WM_LBUTTONUP {
            if !drag.moved {
                self.view.background_click(
                    now,
                    (self.panels.inspector_locked(), self.page_input.double_click),
                );
            } else if self.view.settings.allow_notch_dragging || self.panels.inspector_drag() {
                self.store_position(drag.anchor)?;
            }
        }
        Ok(Some(true))
    }

    fn store_position(&mut self, anchor: POINT) -> Result<()> {
        let screens = displays();
        let Some(position) = Placement::capture(&screens, anchor) else {
            crate::media::report(format_args!("Missing monitor for dropped notch"));
            return Ok(());
        };
        self.apply_placement(Some(&position))
    }

    pub(super) fn apply_placement(&mut self, position: Option<&Placement>) -> Result<()> {
        if let Some(dialog) = &mut self.panels.settings_window {
            if !dialog.preview_placement(position)? {
                return Ok(());
            }
        } else {
            self.preferences.save_placement(position.cloned())?;
        }
        Placement::apply(position, &mut self.view.settings);
        self.select_display(&self.view.settings.clone_clean(), false)
    }
}
