use super::animation::cubic_out;
use super::{
    CategoryReorder, CategorySlotGeom, MotionMode, Overlay, Scroll, TrayDialogs,
    category_reject_reason,
};
use crate::motion::{mix, progress};
use crate::tray_store::{Command, Snapshot};
use vnotch_core::clipboard::tray_ui::category_drop_speed;
use vnotch_core::foundation::math::{
    CategoryPillMotion, CategoryPillMotionInput, MotionMode as CoreMotionMode, category_pill_motion,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CategoryPillPose {
    pub x: f64,
    pub width: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub pulse_opacity: f64,
    pub content_scale: f64,
    pub visible: bool,
}

impl Default for CategoryPillPose {
    fn default() -> Self {
        Self {
            x: 0.0,
            width: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            pulse_opacity: 0.0,
            content_scale: 1.0,
            visible: false,
        }
    }
}

#[derive(Default)]
pub(super) struct CategoryPillState {
    active_id: String,
    from_x: f64,
    target_x: f64,
    width: f64,
    start: f64,
    pub(super) motion: Option<CategoryPillMotion>,
    last_now: f64,
    initialized: bool,
}

impl CategoryPillState {
    fn sync(
        &mut self,
        active_id: &str,
        (content_x, width): (f64, f64),
        (now, mode): (f64, MotionMode),
    ) {
        self.last_now = now;
        if width <= 0.0 {
            return;
        }
        if !self.initialized || mode == MotionMode::Reduced {
            active_id.clone_into(&mut self.active_id);
            (self.from_x, self.target_x, self.width) = (content_x, content_x, width);
            self.motion = None;
            self.initialized = true;
            return;
        }
        if self.active_id == active_id && (self.target_x - content_x).abs() < 0.5 {
            self.width = width;
            return;
        }
        let cur = self.pose();
        self.motion = category_pill_motion(&CategoryPillMotionInput {
            current_x: cur.x,
            current_width: (cur.width * cur.scale_x).max(1.0),
            target_x: content_x,
            target_width: width,
            motion_mode: CoreMotionMode::Normal,
        })
        .ok();
        active_id.clone_into(&mut self.active_id);
        (self.from_x, self.target_x, self.width, self.start) = (cur.x, content_x, width, now);
    }

    fn active(&self) -> bool {
        self.motion.is_some()
    }

    pub(super) fn step(&mut self, now: f64) -> bool {
        self.last_now = now;
        let Some(m) = self.motion else {
            return false;
        };
        let dur = f64::from(m.duration_ms.max(1));
        if now - self.start >= dur {
            self.motion = None;
            self.from_x = self.target_x;
        }
        true
    }

    fn pose(&self) -> CategoryPillPose {
        if !self.initialized {
            return CategoryPillPose::default();
        }
        let Some(motion) = self.motion else {
            return CategoryPillPose {
                x: self.target_x,
                width: self.width,
                visible: true,
                ..CategoryPillPose::default()
            };
        };
        let elapsed = (self.last_now - self.start).max(0.0);
        let dur = f64::from(motion.duration_ms.max(1));
        let peak = f64::from(motion.peak_time_ms.max(1));
        let settle = f64::from(motion.settle_overshoot_time_ms.max(motion.peak_time_ms + 1));
        let (scale_x, scale_y) = eval_pill_scales(elapsed, motion, (peak, settle, dur));
        let (pulse_opacity, content_scale) = eval_pill_pulse(elapsed, motion, dur);
        CategoryPillPose {
            x: mix(
                self.from_x,
                self.target_x,
                cubic_out(progress(elapsed, dur)),
            ),
            width: self.width,
            scale_x,
            scale_y,
            pulse_opacity,
            content_scale,
            visible: true,
        }
    }
}

fn eval_pill_pulse(elapsed: f64, motion: CategoryPillMotion, dur: f64) -> (f64, f64) {
    let pulse = if elapsed < 70.0 {
        mix(
            0.0,
            motion.glow_peak_opacity,
            cubic_out(progress(elapsed, 70.0)),
        )
    } else {
        let tail = (dur - 70.0).max(1.0);
        mix(
            motion.glow_peak_opacity,
            0.0,
            cubic_out(progress(elapsed - 70.0, tail)),
        )
    };
    let content = if elapsed < 115.0 {
        mix(
            0.92,
            motion.content_pop_scale,
            cubic_out(progress(elapsed, 115.0)),
        )
    } else {
        mix(
            motion.content_pop_scale,
            1.0,
            cubic_out(progress(elapsed - 115.0, 130.0)),
        )
    };
    (pulse.clamp(0.0, 1.0), content)
}

fn eval_pill_scales(
    elapsed: f64,
    m: CategoryPillMotion,
    (peak, settle, dur): (f64, f64, f64),
) -> (f64, f64) {
    if elapsed < peak {
        let t = cubic_out(progress(elapsed, peak));
        (
            mix(m.start_scale_x, m.peak_scale_x, t),
            mix(1.0, m.dip_scale_y, t),
        )
    } else if elapsed < settle {
        let t = cubic_out(progress(elapsed - peak, settle - peak));
        (
            mix(m.peak_scale_x, m.settle_overshoot_scale_x, t),
            mix(m.dip_scale_y, m.rebound_scale_y, t),
        )
    } else {
        let t = cubic_out(progress(elapsed - settle, (dur - settle).max(1.0)));
        (
            mix(m.settle_overshoot_scale_x, 1.0, t),
            mix(m.rebound_scale_y, 1.0, t),
        )
    }
}

#[derive(Default)]
pub(super) struct DropHoverState {
    pub(super) category: Option<String>,
    last_reject: Option<String>,
    scroll_speed: f64,
    scroll_last: f64,
}

impl DropHoverState {
    pub(super) fn update(
        &mut self,
        (category, supported): (Option<&str>, bool),
        dialogs: &mut TrayDialogs,
        (now, mode): (f64, MotionMode),
    ) -> bool {
        let was_rejected = self.last_reject.is_some();
        let changed = self.set_category(category, supported);
        if let Some(name) = self.last_reject.as_deref() {
            dialogs.message(category_reject_reason(name), now, mode);
        } else if was_rejected {
            dialogs.status = None;
        }
        changed
    }

    fn set_category(&mut self, category: Option<&str>, supported: bool) -> bool {
        if let Some(name) = category
            && !supported
        {
            self.category = None;
            self.last_reject = Some(name.to_owned());
            return true;
        }
        let changed = self.category.as_deref() != category;
        self.category = category.map(str::to_owned);
        self.last_reject.take().is_some() || changed
    }

    fn set_scroll(
        &mut self,
        (viewport_x, width): (Option<f64>, f64),
        categories: &mut Scroll,
        now: f64,
    ) {
        let width = (width - 40.0).max(0.0);
        let speed = viewport_x.map_or(0.0, |x| category_drop_speed(x, width));
        self.scroll_speed = speed;
        self.scroll_last = now;
        if speed.abs() > f64::EPSILON {
            categories.running = false;
        }
    }

    fn step_scroll(
        &mut self,
        now: f64,
        (category_width, width): (f64, f64),
        categories: &mut Scroll,
    ) -> bool {
        if self.scroll_speed.abs() <= f64::EPSILON {
            return false;
        }
        if now - self.scroll_last > 250.0 {
            self.scroll_speed = 0.0;
            return true;
        }
        let limit = (category_width - width + 40.0).max(0.0);
        let next = (categories.offset + self.scroll_speed * 0.5).clamp(0.0, limit);
        categories.offset = next;
        categories.target = next;
        true
    }

    pub(super) fn clear(&mut self) {
        self.category = None;
        self.last_reject = None;
        self.scroll_speed = 0.0;
    }
}

pub(crate) struct CategoryStrip {
    pub(crate) category: String,
    pub(crate) scroll: Scroll,
    pub(crate) reorder: CategoryReorder,
    pub(super) pill: CategoryPillState,
    pub(super) drop_hover: DropHoverState,
}

impl Default for CategoryStrip {
    fn default() -> Self {
        Self {
            category: "All".into(),
            scroll: Scroll::default(),
            reorder: CategoryReorder::default(),
            pill: CategoryPillState::default(),
            drop_hover: DropHoverState::default(),
        }
    }
}

impl CategoryStrip {
    pub(crate) fn reorder_by(
        &mut self,
        data: &mut Snapshot,
        overlay: &Overlay,
        delta: i32,
    ) -> Option<Command> {
        if self.reorder.active.is_some() || !matches!(overlay, Overlay::None) {
            return None;
        }
        self.reorder.move_by(data, &self.category, delta)
    }

    pub(super) fn active(&self) -> bool {
        self.scroll.running
            || self.reorder.animating()
            || self.drop_hover.scroll_speed.abs() > f64::EPSILON
            || self.pill.active()
    }

    pub(super) fn step_drag(&mut self, now: f64, category_width: f64, width: f64) -> bool {
        let mut changed = self.reorder.step_tweens(now);
        changed |= self
            .drop_hover
            .step_scroll(now, (category_width, width), &mut self.scroll);
        changed
    }

    pub(crate) fn pill_pose(&self) -> CategoryPillPose {
        self.pill.pose()
    }

    pub(crate) fn pill_active(&self) -> bool {
        self.pill.active()
    }

    pub(crate) fn sync_pill(&mut self, slots: &[CategorySlotGeom], now: f64, mode: MotionMode) {
        if let Some(slot) = slots.iter().find(|slot| slot.id == self.category) {
            let content_x = slot.x + self.scroll.offset;
            let mode = if self.reorder.animating() {
                MotionMode::Reduced
            } else {
                mode
            };
            self.pill
                .sync(&self.category, (content_x, slot.width), (now, mode));
        }
    }

    pub(crate) fn ensure_visible(
        &mut self,
        slots: &[CategorySlotGeom],
        (width, category_width): (f64, f64),
        (now, mode): (f64, MotionMode),
    ) {
        let Some(slot) = slots.iter().find(|slot| slot.id == self.category) else {
            return;
        };
        self.scroll.ensure_category_visible(
            slot,
            (width, category_width),
            (now, mode == MotionMode::Reduced),
        );
    }

    pub(crate) fn set_drop_scroll(&mut self, viewport_x: Option<f64>, width: f64, now: f64) {
        self.drop_hover
            .set_scroll((viewport_x, width), &mut self.scroll, now);
    }

    pub(crate) fn step_reorder_scroll(
        &mut self,
        slots: &[CategorySlotGeom],
        (width, category_width): (f64, f64),
        (now, mode): (f64, MotionMode),
    ) -> bool {
        self.reorder.step_scroll(
            (slots, category_width),
            (now, width),
            (&mut self.scroll, mode),
        )
    }
}
