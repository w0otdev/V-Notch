//! `ChangelogPage` occupies the Settings viewport, leaving its header, notice and footer live.
use super::{CONTENT_END, Editor, Rect, Result, SettingsView, contains};
use crate::changelog::{History, HistoryView, Hit};
use crate::dialogs::pixels;
use image::{RgbaImage, imageops};
use std::time::{Duration, Instant};
use vnotch_core::platform::round_to_i32_ties_even;

pub(super) struct Pane {
    pub(super) history: History,
    view: HistoryView,
    bounds: Rect,
    scale: f64,
    start: Instant,
    elapsed: f64,
}

impl Pane {
    fn local(&self, point: (f64, f64), rtl: bool) -> Option<(f64, f64)> {
        if !self.history.open || !contains(self.bounds, point) {
            return None;
        }
        let [left, top, width, _] = self.bounds;
        let x = point.0 - left;
        Some((if rtl { width - x } else { x }, point.1 - top))
    }

    fn snapshot(&self, image: &RgbaImage, rtl: bool) -> RgbaImage {
        let (w, h) = self.view.image.dimensions();
        let mut pane = imageops::crop_imm(
            image,
            pixels(self.bounds[0], self.scale),
            pixels(self.bounds[1], self.scale),
            w,
            h,
        )
        .to_image();
        if rtl {
            imageops::flip_horizontal_in_place(&mut pane);
        }
        pane
    }

    fn present(&self, target: &mut RgbaImage, rtl: bool) {
        // The embedded view shapes text independently. Compensate for the
        // outer HWND's mirrored upload and map pointer coordinates the same way.
        let flipped;
        let image = if rtl {
            flipped = imageops::flip_horizontal(&self.view.image);
            &flipped
        } else {
            &self.view.image
        };
        imageops::replace(
            target,
            image,
            i64::from(pixels(self.bounds[0], self.scale)),
            i64::from(pixels(self.bounds[1], self.scale)),
        );
    }

    pub(super) fn moving(&self) -> bool {
        self.history.scrolling() || self.view.moving()
    }

    pub(super) fn advance(&mut self, seconds: f64) {
        self.elapsed += seconds;
    }
}

impl SettingsView {
    // SettingsPane starts 10 DIP above the scroll content. ChangelogPage has
    // its own 20,8,14,16 margin inside the same grid row.
    fn history_bounds(&self, editor: &Editor) -> Rect {
        let top = self.content_top(editor) - 2.0;
        [229.0, top, 618.0, CONTENT_END - 2.0 - top]
    }

    fn history_view(&self, bounds: Rect) -> Result<HistoryView> {
        let dpi = u32::try_from(round_to_i32_ties_even(96.0 * self.scale))?;
        HistoryView::new(dpi, bounds[2], bounds[3])
    }

    pub fn show_history(&mut self, editor: &mut Editor, online: bool) -> Result<()> {
        let bounds = self.history_bounds(editor);
        let mut pane = Pane {
            history: History::default(),
            view: self.history_view(bounds)?,
            bounds,
            scale: self.scale,
            start: Instant::now(),
            elapsed: 0.0,
        };
        pane.history.show(
            env!("CARGO_PKG_VERSION"),
            online && !editor.data.enable_local_only_mode,
        );
        let animate = !self.reduced_motion;
        let source = if animate {
            pane.snapshot(&self.image, self.rtl)
        } else {
            RgbaImage::default()
        };
        pane.view.enter(&source, Duration::ZERO, animate);
        editor.stop_scroll();
        editor.input.keyboard_focus = None;
        editor.input.search = false;
        self.turn = None;
        self.header_icon.finish();
        self.history = Some(pane);
        Ok(())
    }

    pub fn history_open(&self) -> bool {
        self.history.as_ref().is_some_and(|pane| pane.history.open)
    }

    pub fn history_contains(&self, point: (f64, f64)) -> bool {
        self.history
            .as_ref()
            .is_some_and(|pane| pane.history.open && contains(pane.bounds, point))
    }

    pub fn history_loading(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(|pane| pane.history.open && pane.history.loading())
    }

    pub fn history_scrolling(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(|pane| pane.history.open && pane.history.scrolling())
    }

    pub fn poll_history(&mut self, online: bool) -> bool {
        self.history
            .as_mut()
            .is_some_and(|pane| pane.history.poll(&self.locale, online))
    }

    pub fn history_hit(&self, point: (f64, f64)) -> Option<Hit> {
        let pane = self.history.as_ref()?;
        pane.view.hit(pane.local(point, self.rtl)?)
    }

    pub fn history_pointer(&mut self, point: Option<(f64, f64)>, pressed: Option<&Hit>) -> bool {
        let rtl = self.rtl;
        let Some(pane) = &mut self.history else {
            return false;
        };
        if !pane.history.open {
            return false;
        }
        let local = point.and_then(|p| pane.local(p, rtl));
        let bar_changed = pane.view.hover_scrollbar(&pane.history, local);
        let link_changed = pane.view.hover_link(local);
        let hover = local.and_then(|pt| pane.view.hit(pt));
        let next_pressed = pressed.filter(|hit| hover.as_ref() == Some(*hit)).cloned();
        let dragged = next_pressed
            .as_ref()
            .zip(local)
            .is_some_and(|(hit, point)| pane.view.drag_button(hit, point, self.reduced_motion));
        let changed = bar_changed
            || dragged
            || link_changed
            || pane.history.hover != hover
            || pane.history.pressed != next_pressed;
        pane.history.hover = hover;
        pane.history.pressed = next_pressed;
        changed
    }

    pub fn history_scrollbar_press(&mut self, point: (f64, f64)) -> bool {
        let rtl = self.rtl;
        let Some(pane) = &mut self.history else {
            return false;
        };
        let Some(local) = pane.local(point, rtl) else {
            return false;
        };
        pane.view.scrollbar_press(&mut pane.history, local)
    }

    pub fn history_scrollbar_drag(&mut self, point: (f64, f64)) -> bool {
        let Some(pane) = &mut self.history else {
            return false;
        };
        if !pane.history.open {
            return false;
        }
        pane.view
            .scrollbar_drag(&mut pane.history, point.1 - pane.bounds[1])
    }

    pub fn history_scrollbar_release(&mut self) -> bool {
        self.history
            .as_mut()
            .is_some_and(|pane| pane.view.scrollbar_release())
    }

    pub fn history_dragging_scrollbar(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(|pane| pane.history.open && pane.view.dragging_scrollbar())
    }

    pub fn history_over_scrollbar(&self, point: (f64, f64)) -> bool {
        let Some(pane) = &self.history else {
            return false;
        };
        pane.local(point, self.rtl)
            .is_some_and(|local| pane.view.over_scrollbar(&pane.history, local))
    }

    pub fn history_focused_hit(&self) -> Option<Hit> {
        let pane = self.history.as_ref()?;
        pane.view.focused_hit(&pane.history)
    }

    pub fn clear_history_focus(&mut self) {
        if let Some(pane) = &mut self.history {
            pane.history.clear_focus();
        }
    }

    pub(super) fn focus_history(&mut self, reverse: bool) -> bool {
        self.history
            .as_mut()
            .is_some_and(|pane| pane.view.focus_next(&mut pane.history, reverse))
    }

    pub fn history_announcement(&self) -> Option<String> {
        let pane = self.history.as_ref()?;
        pane.view.announcement(&pane.history, &self.locale)
    }

    pub fn history_key(&mut self, key: u16) -> bool {
        self.history
            .as_mut()
            .is_some_and(|pane| pane.history.open && pane.history.key(key))
    }

    pub fn history_scroll(&mut self, point: (f64, f64), wheel: i16) -> bool {
        let animate = !self.reduced_motion;
        let rtl = self.rtl;
        let Some(pane) = &mut self.history else {
            return false;
        };
        let Some((x, y)) = pane.local(point, rtl) else {
            return false;
        };
        if y < 44.0 {
            return false;
        }
        pane.view.wheel(&mut pane.history, (x, wheel), animate)
    }

    pub fn activate_history(&mut self, hit: Hit, editor: &Editor) -> Option<String> {
        let pane = self.history.as_mut().filter(|pane| pane.history.open)?;
        match hit {
            Hit::Back => self.back_from_history(editor),
            Hit::Version(index) => {
                if index != pane.history.selected {
                    pane.history.select(index);
                }
            }
            Hit::Older => pane.history.older(),
            Hit::Link(url) => return Some(url),
        }
        None
    }

    pub fn back_from_history(&mut self, _editor: &Editor) {
        if let Some(pane) = &mut self.history
            && pane.history.open
        {
            pane.view.back(
                &mut pane.history,
                pane.start.elapsed(),
                !self.reduced_motion,
            );
            self.reveal_after_history();
        }
    }

    fn history_resize(&self, editor: &Editor, pane: &Pane) -> (Rect, bool) {
        let bounds = self.history_bounds(editor);
        let resized = (pane.bounds[1] - bounds[1]).abs() > f64::EPSILON
            || (pane.scale - self.scale).abs() > f64::EPSILON;
        (bounds, resized)
    }

    pub(super) fn draw_history(&mut self, editor: &Editor) -> Result<()> {
        let Some(mut pane) = self.history.take() else {
            return Ok(());
        };
        let (bounds, resized) = self.history_resize(editor, &pane);
        let dt = std::mem::take(&mut pane.elapsed);
        if pane.history.open {
            if resized {
                pane.view = self.history_view(bounds)?;
                pane.bounds = bounds;
                pane.scale = self.scale;
            }
            pane.view.set_waves_enabled(!self.reduced_motion);
            let (accent, _) = self.current_accent(editor);
            pane.view.draw(
                &mut pane.history,
                (&self.locale, accent),
                (pane.start.elapsed(), dt, !self.reduced_motion),
            )?;
        } else {
            if resized || self.reduced_motion || !pane.moving() {
                return Ok(());
            }
            let mut frame = pane.snapshot(&self.image, self.rtl);
            pane.view.paint_back(&mut frame, dt);
            if !pane.moving() {
                return Ok(());
            }
            pane.view.image = frame;
        }
        pane.present(&mut self.image, self.rtl);
        self.history = Some(pane);
        Ok(())
    }
}

#[cfg(test)]
impl SettingsView {
    pub(crate) fn seed_history_entries(
        &mut self,
        json: &[u8],
        (has_more, online): (bool, bool),
    ) -> Result<()> {
        let pane = self.history.as_mut().ok_or("missing history")?;
        let releases = vnotch_core::updater::parse_github_releases_json(json)?;
        pane.history.merge(releases, (1, has_more), &self.locale);
        if online {
            let _ = pane.history.poll(&self.locale, true);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_editor::Section;
    use vnotch_core::settings::NotchSettings;

    #[test]
    fn changelog_waves_stay_enabled_when_blur_effects_are_off() -> Result<()> {
        let data = NotchSettings {
            has_seen_cpp26_notice: true,
            enable_blur_effects: false,
            ..Default::default()
        };
        let mut editor = Editor::new(&data, Section::Updates);
        let mut view = SettingsView::new(96)?;
        view.draw(&editor)?;
        view.show_history(&mut editor, false)?;
        assert!(view.turning_page());
        assert!(view.history_contains((300.0, 200.0)));
        assert!(!view.history_contains((100.0, 54.0)));
        view.draw(&editor)?;
        view.advance_page(&editor, 2.0)?;
        view.back_from_history(&editor);
        assert!(view.turning_page());
        Ok(())
    }
}
