use super::CategorySlotGeom;
use crate::canvas::layout_count;
use vnotch_core::clipboard::tray_ui::{
    ScrollStepInput, category_overscroll, step_cards_frame, step_category_frame,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollAxis {
    Cards,
    Category,
}

#[derive(Default)]
pub struct Scroll {
    pub offset: f64,
    pub elastic_x: f64,
    pub(super) target: f64,
    last: f64,
    pub(super) running: bool,
}

impl Scroll {
    pub(super) fn card_limit(count: usize, width: f64) -> f64 {
        let count = f64::from(u32::try_from(count).unwrap_or_default());
        222.0 * count - width + 32.0
    }

    pub(crate) fn running(&self) -> bool {
        self.running
    }

    pub(super) fn ensure_card_visible(
        &mut self,
        idx: usize,
        (width, limit): (f64, f64),
        (now, reduced): (f64, bool),
    ) {
        let card_x = 21.0 + layout_count(idx) * 222.0;
        let limit = limit.max(0.0);
        let mut target = self.offset;
        if card_x - 14.0 < target {
            target = (card_x - 14.0).max(0.0);
        } else if card_x + 210.0 + 14.0 > target + width {
            target = (card_x + 224.0 - width).min(limit);
        }
        if (target - self.offset).abs() > 0.5 {
            self.scroll_to(target, now, reduced);
        }
    }

    pub(super) fn ensure_category_visible(
        &mut self,
        slot: &CategorySlotGeom,
        (width, category_width): (f64, f64),
        (now, reduced): (f64, bool),
    ) {
        let viewport_w = (width - 40.0).max(0.0);
        let limit = (category_width - viewport_w).max(0.0);
        let content_x = slot.x + self.offset;
        let pad = 24.0;
        let mut target = self.offset;
        if content_x - pad < target {
            target = (content_x - pad).max(0.0);
        } else if content_x + slot.width + pad > target + viewport_w {
            target = (content_x + slot.width + pad - viewport_w).min(limit);
        }
        if (target - self.offset).abs() > 0.5 {
            self.scroll_to(target, now, reduced);
        }
    }

    pub(super) fn constrain(&mut self, limit: f64) {
        let end = limit.max(0.0);
        self.offset = self.offset.clamp(0.0, end);
        self.target = self.target.clamp(0.0, end);
        if (self.offset - self.target).abs() < f64::EPSILON && self.elastic_x.abs() < 0.05 {
            self.elastic_x = 0.0;
            self.running = false;
        }
    }

    #[cfg(test)]
    pub(super) fn by(&mut self, delta: f64, now: f64) {
        self.target += delta;
        self.last = now;
        self.running = true;
    }

    pub(super) fn by_clamped(
        &mut self,
        (delta, limit): (f64, f64),
        (axis, now): (ScrollAxis, f64),
        reduced: bool,
    ) {
        let end = limit.max(0.0);
        if self.running {
            if now > self.last {
                self.step_axis((now, end), axis, reduced);
            }
        } else {
            self.target = self.offset;
            self.last = now;
        }
        let next = (self.target + delta).clamp(0.0, end);
        if !self.running && (next - self.offset).abs() < 0.5 && self.elastic_x.abs() < 0.1 {
            return;
        }
        self.target = next;
        if reduced {
            self.offset = next;
            self.elastic_x = 0.0;
            self.running = false;
        } else {
            self.running = true;
        }
    }

    pub fn scroll_to(&mut self, target: f64, now: f64, reduced: bool) {
        self.target = target.max(0.0);
        if !self.running {
            self.last = now;
        }
        if reduced {
            self.offset = self.target;
            self.elastic_x = 0.0;
            self.running = false;
        } else {
            self.running = true;
        }
    }

    pub fn set_overscroll(&mut self, excess: f64, reduced: bool) {
        self.elastic_x = category_overscroll(excess, reduced);
    }

    pub fn release_overscroll(&mut self, now: f64, reduced: bool) {
        if reduced || self.elastic_x.abs() <= 0.1 {
            self.elastic_x = 0.0;
            return;
        }
        self.target = self.offset;
        self.last = now;
        self.running = true;
    }

    #[cfg(test)]
    pub(super) fn step(&mut self, now: f64, limit: f64, category: bool) {
        let axis = if category {
            ScrollAxis::Category
        } else {
            ScrollAxis::Cards
        };
        self.step_axis((now, limit), axis, false);
    }

    pub(super) fn step_axis(&mut self, (now, limit): (f64, f64), axis: ScrollAxis, reduced: bool) {
        let input = ScrollStepInput {
            scroll_target: self.target,
            scrollable_width: limit,
            current_offset: self.offset,
            current_elastic_x: self.elastic_x,
            seconds: ((now - self.last) / 1000.0).max(0.0),
            reduce_motion: reduced,
        };
        let step = match axis {
            ScrollAxis::Category => step_category_frame(input),
            ScrollAxis::Cards => step_cards_frame(input),
        };
        self.last = now;
        self.target = step.clamped_target;
        self.offset = step.next_offset;
        self.elastic_x = step.next_elastic_x;
        self.running = !step.stop;
    }
}
