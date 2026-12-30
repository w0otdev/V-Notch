use super::super::Surface;
use super::win32::work_area;
use crate::Result;
use crate::translation_models::view::{Pose, View, dropdown_rows};
use std::time::Instant;
use std::{io, ptr};
use vnotch_core::platform;
use vnotch_core::platform::{TranslationClampRequest, round_to_i32_ties_even};
use vnotch_rust::sys::m04::win32_misc as win;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWLP_USERDATA, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
};

pub(super) struct PopupFrame {
    pub(super) surface: Option<Surface<()>>,
    pub(super) frame_size: SIZE,
    pub(super) work: RECT,
    pub(super) position: POINT,
    pub(super) placement: Option<(POINT, POINT, Instant)>,
    pub(super) anchor: [f64; 4],
    pub(super) dpi: u32,
}

impl PopupFrame {
    pub(super) fn visible_menu_rows(&self, total: usize) -> usize {
        let max_h = self.layout_limits().map_or(900.0, |(_, height)| height);
        dropdown_rows(total, max_h)
    }

    pub(super) fn create_view(&mut self, anchor: [f64; 4]) -> Result<View> {
        let x = round_to_i32_ties_even((anchor[0] + (anchor[2] - 1.).max(0.)).trunc());
        let y = round_to_i32_ties_even((anchor[1] + (anchor[3] - 1.).max(0.)).trunc());
        let monitor = win::monitor_from_point(x, y, 2);
        self.work = work_area(monitor)?;
        self.dpi = win::get_dpi_for_monitor(monitor, 0)?.0;
        View::new(self.dpi)
    }

    pub(super) fn update_monitor(&mut self, view: &mut Option<View>) -> Result<()> {
        if self.surface.is_none() || self.frame_size.cx <= 0 || self.frame_size.cy <= 0 {
            return Ok(());
        }
        let monitor = win::monitor_from_point(
            self.position.x + self.frame_size.cx / 2,
            self.position.y + self.frame_size.cy / 2,
            2,
        );
        self.work = work_area(monitor)?;
        let dpi = win::get_dpi_for_monitor(monitor, 0)?.0;
        if dpi != self.dpi {
            if let Some(view) = view.as_mut() {
                view.clear_private_cache();
            }
            *view = Some(View::new(dpi)?);
            self.dpi = dpi;
        }
        Ok(())
    }

    pub(super) fn new() -> Self {
        Self {
            surface: None,
            frame_size: SIZE::default(),
            work: RECT::default(),
            position: POINT::default(),
            placement: None,
            anchor: [0.; 4],
            dpi: 96,
        }
    }

    pub(super) fn release(&mut self) {
        self.surface = None;
        self.frame_size = SIZE::default();
    }

    pub(super) fn layout_limits(&self) -> Result<(f64, f64)> {
        let scale = f64::from(self.dpi) / 96.;
        let work = self.work;
        let max_height =
            platform::compute_translation_popup_limits(f64::from(work.bottom - work.top), scale)?.0;
        Ok((
            (f64::from(work.right - work.left) / scale - 16.).max(100.),
            max_height,
        ))
    }

    pub(super) fn ensure_surface(
        &mut self,
        size: SIZE,
        target_height: i32,
        scale: f64,
    ) -> Result<bool> {
        let fits = self.surface.as_ref().is_some_and(|s| {
            s.size.cx >= size.cx && s.size.cy >= size.cy && (s.scale - scale).abs() <= f64::EPSILON
        });
        if fits {
            return Ok(false);
        }
        let (prev_width, prev_height) = self
            .surface
            .as_ref()
            .filter(|s| (s.scale - scale).abs() <= f64::EPSILON)
            .map_or((0, 0), |s| (s.size.cx, s.size.cy));
        let alloc = SIZE {
            cx: size.cx.max(prev_width).max(1),
            cy: size.cy.max(target_height).max(prev_height).max(1),
        };
        self.surface = Some(Surface::allocate_surface((), alloc, self.dpi)?);
        Ok(true)
    }

    pub(super) fn upload(&mut self, hwnd: HWND, view: Option<&mut View>, pose: Pose) -> Result<()> {
        let view = view.ok_or("translation.failed")?;
        let scale = f64::from(self.dpi) / 96.;
        let surface = self.surface.as_mut().ok_or("translation.failed")?;
        let image = view.presented_ref(pose);
        let frame_size = surface.upload_frame_region(image)?;
        self.frame_size = frame_size;
        // SAFETY: This class reserves GWLP_USERDATA for a signed slide offset, never a pointer.
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                isize::try_from(round_to_i32_ties_even((pose.offset * scale).round()))?,
            );
        }
        surface.show_frame_at(hwnd, (self.position, frame_size), 255)
    }

    pub(super) fn reposition_window(&self, hwnd: HWND) -> Result<()> {
        // SAFETY: This class reserves GWLP_USERDATA for a signed slide offset, never a pointer.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if SetWindowPos(
                hwnd,
                ptr::null_mut(),
                self.position.x,
                self.position.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            ) == 0
            {
                return Err(io::Error::last_os_error().into());
            }
        }
        Ok(())
    }

    pub(super) fn place(
        &mut self,
        (width, height): (u32, u32),
        target_height: i32,
        (initial, can_slide, reduced): (bool, bool, bool),
    ) {
        let work = self.work;
        if initial {
            let (x, y) = platform::clamp_translation_placement(TranslationClampRequest {
                sel_left: self.anchor[0],
                sel_top: self.anchor[1],
                sel_bottom: self.anchor[1] + self.anchor[3],
                work_left: work.left.into(),
                work_top: work.top.into(),
                work_right: work.right.into(),
                work_bottom: work.bottom.into(),
                width: width.into(),
                height: height.into(),
            });
            self.position = POINT {
                x: round_to_i32_ties_even(x.round()),
                y: round_to_i32_ties_even(y.round()),
            };
        }
        if can_slide {
            let target = POINT {
                x: self.position.x.clamp(
                    work.left,
                    (work.right - i32::try_from(width).unwrap_or(i32::MAX)).max(work.left),
                ),
                y: self
                    .position
                    .y
                    .clamp(work.top, (work.bottom - target_height).max(work.top)),
            };
            self.slide(target, (initial, reduced));
        }
    }

    fn slide(&mut self, target: POINT, (initial, reduced): (bool, bool)) {
        if initial || reduced {
            self.position = target;
            self.placement = None;
        } else if (target.x, target.y) == (self.position.x, self.position.y) {
            self.placement = None;
        } else {
            let now = Instant::now();
            if self
                .placement
                .is_none_or(|(_, end, _)| (end.x, end.y) != (target.x, target.y))
            {
                self.placement = Some((self.position, target, now));
            }
            if let Some((from, end, start)) = self.placement {
                let remaining = (1. - now.duration_since(start).as_secs_f64() / 0.22)
                    .max(0.)
                    .powi(3);
                self.position.x =
                    end.x + round_to_i32_ties_even((f64::from(from.x - end.x) * remaining).round());
                self.position.y =
                    end.y + round_to_i32_ties_even((f64::from(from.y - end.y) * remaining).round());
                if remaining == 0. {
                    self.placement = None;
                }
            }
        }
    }
}
