use super::{Result, Surface, apply_visibility, power_win32};
use std::ptr::{self, null_mut};
use vnotch_core::platform::round_to_i32_ties_even;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_sys::core::w;

const TOOLTIP_DELAY_MS: f64 = 400.0;
const TOOLTIP_FADE_IN_MS: f64 = 120.0;
const TOOLTIP_FADE_OUT_MS: f64 = 150.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TooltipFade {
    #[default]
    Idle,
    PendingOut,
    FadingOut,
}

#[derive(Default)]
pub(super) struct Tooltip {
    hwnd: Option<HWND>,
    surface: Option<(Surface<()>, POINT)>,
    font: Option<(u32, crate::text::Font)>,
    target_id: u32,
    text: String,
    anchor: POINT,
    due: Option<f64>,
    alpha: crate::motion::ValueTween,
    last_now: f64,
    last_alpha: u8,
    shown: bool,
    fade: TooltipFade,
    reduced: bool,
    invisible: bool,
}

impl Drop for Tooltip {
    fn drop(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            // SAFETY: Tooltip owns this UI-thread popup HWND.
            unsafe { DestroyWindow(hwnd) };
        }
    }
}

fn clamp_tooltip_origin(anchor: POINT, size: SIZE, scale: f64, work: RECT) -> POINT {
    let margin = round_to_i32_ties_even(6.0 * scale);
    let gap = round_to_i32_ties_even(10.0 * scale);
    let min_x = work.left + margin;
    let max_x = (work.right - margin - size.cx).max(min_x);
    let x = (anchor.x - size.cx / 2).clamp(min_x, max_x);
    let below = anchor.y + gap;
    let min_y = work.top + margin;
    let max_y = (work.bottom - margin - size.cy).max(min_y);
    let y = if below + size.cy > work.bottom - margin {
        (anchor.y - gap - size.cy).clamp(min_y, max_y)
    } else {
        below.clamp(min_y, max_y)
    };
    POINT { x, y }
}

fn paint_pill_fg(
    text: &str,
    font: &mut crate::text::Font,
    (image, clip): (&mut image::RgbaImage, crate::clock::Clip),
    (w_dip, h_dip, scale): (f64, f64, f64),
) -> Result<()> {
    let target = crate::canvas::Target {
        image,
        clip,
        origin: (0.0, 0.0),
        scale,
        opacity: 1.0,
    };
    let mut canvas = crate::canvas::Canvas { target, font };
    crate::menu_motion::draw_curved_rim(
        &mut canvas,
        [0.5, 0.5, w_dip - 1.0, h_dip - 1.0],
        (7.0, 1.0),
        (crate::canvas::WHITE, 0.18),
    );
    canvas.label(text, (w_dip * 0.5, h_dip * 0.5), (11.5, [255; 3]))
}

fn composite_pill_aa(fg: &mut image::RgbaImage, (w_dip, h_dip): (f64, f64), scale: f64) {
    let edges = [0.5, 0.5, w_dip - 0.5, h_dip - 0.5];
    let radius = 7.0_f64.min((w_dip - 1.0) * 0.5).min((h_dip - 1.0) * 0.5);
    for (x, y, px) in fg.enumerate_pixels_mut() {
        let pt = ((f64::from(x) + 0.5) / scale, (f64::from(y) + 0.5) / scale);
        let bg_cov = (0.5 - crate::canvas::rounded_sdf(pt, edges, radius) * scale).clamp(0.0, 1.0);
        let bg_a = 0.92 * bg_cov;
        let fg_a = f64::from(px[0].max(px[1]).max(px[2])) / 255.0;
        let out_a = (fg_a + bg_a * (1.0 - fg_a)).clamp(0.0, 1.0);
        let bg_w = bg_a * (1.0 - fg_a);
        px[0] = crate::render::byte(fg_a * 255.0 + bg_w * 24.0);
        px[1] = crate::render::byte(fg_a * 255.0 + bg_w * 24.0);
        px[2] = crate::render::byte(fg_a * 255.0 + bg_w * 26.0);
        px[3] = crate::render::byte(out_a * 255.0);
    }
}

impl Tooltip {
    pub(super) fn trim_idle(&mut self) {
        if !self.shown && self.due.is_none() {
            self.hide_now();
        }
    }

    pub(super) fn hide_target(&mut self, id: u32) {
        if self.target_id == id {
            self.hide();
        }
    }

    fn reset_visible(&mut self) {
        self.due = None;
        self.target_id = 0;
        self.fade = TooltipFade::Idle;
        self.last_alpha = 0;
        self.alpha = crate::motion::ValueTween::snap(0.0, crate::motion::Curve::CubicOut);
        self.surface = None;
        if self.shown {
            self.shown = false;
            if let Some(hwnd) = self.hwnd {
                // SAFETY: Tooltip owns this UI-thread popup HWND.
                unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        }
    }

    pub(super) fn hide_now(&mut self) {
        self.reset_visible();
        self.font = None;
    }

    pub(super) fn hide(&mut self) {
        self.due = None;
        self.target_id = 0;
        if !self.shown || self.reduced || self.surface.is_none() {
            self.hide_now();
            return;
        }
        if self.fade == TooltipFade::Idle {
            self.fade = TooltipFade::PendingOut;
        }
    }

    pub(super) fn hover(&mut self, target: Option<(u32, String, POINT)>, now: f64) {
        self.last_now = now;
        let Some((id, text, anchor)) = target else {
            self.hide();
            return;
        };
        if id == self.target_id && text == self.text && self.fade == TooltipFade::Idle {
            self.anchor = anchor;
            return;
        }
        self.reset_visible();
        self.target_id = id;
        self.text = text;
        self.anchor = anchor;
        self.due = Some(now + TOOLTIP_DELAY_MS);
    }

    pub(super) fn deadline(&self) -> Option<f64> {
        (!self.shown).then_some(self.due).flatten()
    }

    pub(super) fn due_now(&self, now: f64) -> bool {
        !self.shown && self.due.is_some_and(|at| now >= at)
    }

    pub(super) fn animating(&self, now: f64) -> bool {
        self.shown
            && (self.alpha.animating(now)
                || self.fade != TooltipFade::Idle
                || self.last_alpha < 255)
    }

    pub(super) fn apply_invisible(&mut self, enabled: bool) {
        if self.invisible == enabled {
            return;
        }
        self.invisible = enabled;
        if let Some(hwnd) = self.hwnd {
            apply_visibility(hwnd, enabled);
        }
    }

    fn ensure_hwnd(&mut self) -> Option<HWND> {
        if let Some(hwnd) = self.hwnd {
            return Some(hwnd);
        }
        // SAFETY: Predefined STATIC class popup on this UI thread, transparent to input.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        if self.invisible {
            apply_visibility(hwnd, true);
        }
        self.hwnd = Some(hwnd);
        Some(hwnd)
    }

    fn open_pill(&mut self, now: f64, (dpi, scale, reduced): (u32, f64, bool)) {
        self.due = None;
        let Some(hwnd) = self.ensure_hwnd() else {
            return;
        };
        let Ok((surface, pos)) = self.build_surface(dpi, scale) else {
            return;
        };
        self.fade = TooltipFade::Idle;
        let start = if reduced {
            self.alpha = crate::motion::ValueTween::snap(1.0, crate::motion::Curve::CubicOut);
            1.0
        } else {
            self.alpha = crate::motion::ValueTween::snap(0.0, crate::motion::Curve::CubicOut);
            self.alpha.set(1.0, now, TOOLTIP_FADE_IN_MS);
            0.0
        };
        let byte_alpha = crate::render::byte(start * 255.0);
        if surface.show_at(hwnd, pos, byte_alpha).is_ok() {
            // SAFETY: UI-thread tooltip popup revealed without activating.
            unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
            self.surface = Some((surface, pos));
            self.last_alpha = byte_alpha;
            self.shown = true;
        }
    }

    fn apply_alpha(&mut self, byte_alpha: u8) {
        if byte_alpha != self.last_alpha
            && let (Some(hwnd), Some((surface, pos))) = (self.hwnd, &self.surface)
            && surface.show_at(hwnd, *pos, byte_alpha).is_ok()
        {
            self.last_alpha = byte_alpha;
        }
    }

    pub(super) fn tick(&mut self, now: f64, (dpi, scale, reduced): (u32, f64, bool)) {
        self.last_now = now;
        self.reduced = reduced;
        if self.due_now(now) && !self.text.is_empty() {
            self.open_pill(now, (dpi, scale, reduced));
            return;
        }
        if !self.shown {
            return;
        }
        if reduced && self.fade != TooltipFade::Idle {
            self.hide_now();
            return;
        }
        if self.fade == TooltipFade::PendingOut {
            self.fade = TooltipFade::FadingOut;
            self.alpha.set(0.0, now, TOOLTIP_FADE_OUT_MS);
        }
        let alpha = if reduced { 1.0 } else { self.alpha.value(now) };
        let byte_alpha = crate::render::byte(alpha * 255.0);
        if self.fade == TooltipFade::FadingOut && byte_alpha == 0 {
            self.hide_now();
            return;
        }
        self.apply_alpha(byte_alpha);
    }

    fn font_mut(&mut self, dpi: u32) -> Result<&mut crate::text::Font> {
        if !matches!(self.font, Some((cached, _)) if cached == dpi) {
            self.font = Some((dpi, crate::text::Font::new(dpi)?));
        }
        self.font
            .as_mut()
            .map(|(_, font)| font)
            .ok_or_else(|| "Tooltip font unavailable".into())
    }

    fn render_pill(
        &mut self,
        dpi: u32,
        scale: f64,
    ) -> Result<(image::RgbaImage, crate::clock::Clip)> {
        let text = self.text.clone();
        let font = self.font_mut(dpi)?;
        let advance = font.label(&text, 11.5)?.advance / scale;
        let (w_dip, h_dip) = ((advance + 18.0).ceil().clamp(40.0, 260.0), 26.0);
        let w = u32::try_from(round_to_i32_ties_even(w_dip * scale).max(8))?;
        let h = u32::try_from(round_to_i32_ties_even(h_dip * scale).max(8))?;
        let mut image = image::RgbaImage::new(w, h);
        let clip = crate::clock::Clip {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        paint_pill_fg(&text, font, (&mut image, clip), (w_dip, h_dip, scale))?;
        composite_pill_aa(&mut image, (w_dip, h_dip), scale);
        Ok((image, clip))
    }

    fn clamped_origin(&self, size: SIZE, scale: f64) -> POINT {
        if let Ok(work) = power_win32::work_area(self.anchor) {
            clamp_tooltip_origin(self.anchor, size, scale, work)
        } else {
            POINT {
                x: self.anchor.x - size.cx / 2,
                y: self.anchor.y + round_to_i32_ties_even(10.0 * scale),
            }
        }
    }

    fn build_surface(&mut self, dpi: u32, scale: f64) -> Result<(Surface<()>, POINT)> {
        let (image, clip) = self.render_pill(dpi, scale)?;
        let size = SIZE {
            cx: i32::try_from(image.width())?,
            cy: i32::try_from(image.height())?,
        };
        let surface = Surface::allocate_surface((), size, dpi)?;
        surface.upload_pixels(&image, clip)?;
        Ok((surface, self.clamped_origin(size, scale)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_delay_fade_clamp_and_antialiased_alpha_match_spec() -> Result<()> {
        let mut tip = Tooltip::default();
        tip.hover(
            Some((1, "Brightness unavailable".into(), POINT { x: 400, y: 120 })),
            100.0,
        );
        assert_eq!(tip.deadline(), Some(500.0));
        assert!(!tip.due_now(499.0) && tip.due_now(500.0));
        let work = RECT {
            left: 0,
            top: 0,
            right: 500,
            bottom: 300,
        };
        let clamped = clamp_tooltip_origin(
            POINT { x: 495, y: 290 },
            SIZE { cx: 120, cy: 26 },
            1.0,
            work,
        );
        assert_eq!(clamped.x, 374);
        assert_eq!(clamped.y, 254);
        let (image, _) = tip.render_pill(96, 1.0)?;
        assert_eq!(image.get_pixel(0, 0)[3], 0);
        let mut has_aa_corner = false;
        let mut has_text_alpha = false;
        for px in image.pixels() {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
            has_aa_corner |= px[3] > 0 && px[3] < 235;
            has_text_alpha |= px[3] > 235;
        }
        assert!(has_aa_corner && has_text_alpha);
        assert!(tip.font.is_some());
        tip.hover(
            Some((2, "Other tooltip".into(), POINT { x: 410, y: 120 })),
            200.0,
        );
        assert!(tip.font.is_some());
        tip.hide_now();
        assert!(tip.font.is_none());
        Ok(())
    }

    #[test]
    fn tooltip_hide_after_idle_gap_fades_out_smoothly() {
        let mut tip = Tooltip::default();
        tip.hover(
            Some((1, "Copy value".into(), POINT { x: 200, y: 100 })),
            0.0,
        );
        tip.tick(400.0, (96, 1.0, false));
        assert!(tip.shown);
        tip.tick(620.0, (96, 1.0, false));
        assert_eq!(tip.last_alpha, 255);
        assert!(!tip.animating(620.0));
        tip.hide();
        assert!(tip.animating(5620.0));
        tip.tick(5620.0, (96, 1.0, false));
        assert!(tip.shown && tip.last_alpha == 255);
        tip.tick(5695.0, (96, 1.0, false));
        assert!(tip.shown && tip.last_alpha > 0 && tip.last_alpha < 255);
        tip.tick(5775.0, (96, 1.0, false));
        assert!(!tip.shown && tip.last_alpha == 0);
    }
}
