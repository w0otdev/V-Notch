use super::animation::Ease;
use super::{MotionMode, Scroll, Tween};
use crate::motion::{mix, progress, spline};
use crate::tray_store::{Command, Snapshot};
use std::collections::HashMap;
use vnotch_core::clipboard::tray_ui::{
    CategoryGapInput, CategoryGhostInput, category_drop_speed, compute_category_gap_x,
    compute_category_preview_shift, eval_category_ghost, resolve_category_move,
};

#[derive(Clone, Debug)]
pub struct CategorySlotGeom {
    pub id: String,
    pub x: f64,
    pub width: f64,
}

#[derive(Clone, Debug)]
pub struct CategoryPress {
    pub id: String,
    pub start: (f64, f64),
    pub grip_x: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug)]
pub struct ActiveReorder {
    pub id: String,
    pub source_index: usize,
    pub width: f64,
    pub height: f64,
    pub grip_x: f64,
    pub ghost_x: f64,
    pub ghost_y: f64,
    pub ghost_opacity: f64,
    pub valid: bool,
    pub before_id: Option<String>,
    pub pointer: (f64, f64),
}

#[derive(Clone, Debug)]
pub struct CategoryLanding {
    pub id: String,
    pub from_x: f64,
    pub to_x: f64,
    pub width: f64,
    pub start: f64,
    pub x: f64,
    pub scale: f64,
}

#[derive(Default)]
pub struct CategoryReorder {
    pub pressed: Option<CategoryPress>,
    pub active: Option<ActiveReorder>,
    shifts: HashMap<String, Tween>,
    pub gap_x: Tween,
    gap_placed: bool,
    pub ghost_scale: Tween,
    pub landing: Option<CategoryLanding>,
    last_scroll: f64,
}

impl CategoryReorder {
    pub(super) fn begin_press(&mut self, press: CategoryPress) {
        self.cancel();
        self.pressed = Some(press);
    }

    pub(super) fn try_activate(
        &mut self,
        (pointer, threshold): ((f64, f64), (f64, f64)),
        (data, categories): (&Snapshot, &mut Scroll),
        (now, mode): (f64, MotionMode),
    ) -> bool {
        let Some(press) = &self.pressed else {
            return false;
        };
        if (pointer.0 - press.start.0).abs() < threshold.0
            && (pointer.1 - press.start.1).abs() < threshold.1
        {
            return false;
        }
        let Some(press) = self.pressed.take() else {
            return false;
        };
        let Some(source_index) = data.category_order().iter().position(|n| n == &press.id) else {
            return false;
        };
        categories.running = false;
        self.activate((press, pointer), (source_index, now), mode);
        true
    }

    pub(super) fn move_by(
        &mut self,
        data: &mut Snapshot,
        category: &str,
        delta: i32,
    ) -> Option<Command> {
        let order = data.category_order();
        let idx = order.iter().position(|item| item == category)?;
        let target = i32::try_from(idx).ok()?.checked_add(delta)?;
        let dest = usize::try_from(target).ok()?;
        if dest >= order.len() {
            return None;
        }
        let before_id = if delta < 0 {
            order.get(dest).cloned()
        } else {
            order.get(dest + 1).cloned()
        };
        let id = category.to_owned();
        self.cancel();
        data.apply_optimistic_category_order(&id, before_id.as_deref())
            .then_some(Command::ReorderCategory { id, before_id })
    }

    pub(super) fn update_drag(
        &mut self,
        (pointer, slots): ((f64, f64), &[CategorySlotGeom]),
        (now, width, mode): (f64, f64, MotionMode),
    ) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        let vx = pointer.0 - 20.0;
        let vy = pointer.1 - 40.0;
        let scroll_width = (width - 40.0).max(0.0);
        let eval = eval_category_ghost(CategoryGhostInput {
            point_x: vx,
            point_y: vy,
            grip_x: active.grip_x,
            scroll_width,
            scroll_height: 28.0,
            source_height: active.height,
            state_valid: true,
        });
        active.ghost_x = eval.ghost_left;
        active.ghost_y = eval.ghost_top;
        active.ghost_opacity = eval.ghost_opacity;
        active.valid = eval.reorder_valid;
        active.pointer = pointer;
        if !active.valid {
            return true;
        }
        active.before_id = slots
            .iter()
            .find(|slot| slot.id != active.id && vx < slot.x + slot.width * 0.5)
            .map(|slot| slot.id.clone());
        self.apply_reorder_preview(slots, now, mode);
        true
    }

    pub(super) fn step_scroll(
        &mut self,
        (slots, category_width): (&[CategorySlotGeom], f64),
        (now, width): (f64, f64),
        (categories, mode): (&mut Scroll, MotionMode),
    ) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        let pointer = active.pointer;
        let valid = active.valid;
        let elapsed = ((now - self.last_scroll) * 0.001).clamp(0.0, 0.05);
        self.last_scroll = now;
        let scroll_width = (width - 40.0).max(0.0);
        let speed = if valid {
            category_drop_speed(pointer.0 - 20.0, scroll_width)
        } else {
            0.0
        };
        let limit = (category_width - scroll_width).max(0.0);
        let prev = categories.offset;
        let next = (prev + speed * 50.0 * elapsed).clamp(0.0, limit);
        if (next - prev).abs() <= f64::EPSILON {
            return false;
        }
        categories.offset = next;
        categories.target = next;
        let delta = next - prev;
        let shifted: Vec<CategorySlotGeom> = slots
            .iter()
            .map(|s| CategorySlotGeom {
                id: s.id.clone(),
                x: s.x - delta,
                width: s.width,
            })
            .collect();
        self.update_drag((pointer, &shifted), (now, width, mode))
    }

    pub(crate) fn complete(
        &mut self,
        (slots, now): (&[CategorySlotGeom], f64),
        data: &mut Snapshot,
        mode: MotionMode,
    ) -> Option<Command> {
        let Some(active) = self.active.take() else {
            self.pressed = None;
            return None;
        };
        let to_x = self.gap_x.target;
        self.shifts.clear();
        self.gap_placed = false;
        if !active.valid {
            self.start_landing(&active, slot_x_or(&active, slots), (now, mode));
            return None;
        }
        let changed = data.apply_optimistic_category_order(&active.id, active.before_id.as_deref());
        let dest_x = if changed {
            to_x
        } else {
            slot_x_or(&active, slots)
        };
        self.start_landing(&active, dest_x, (now, mode));
        changed.then_some(Command::ReorderCategory {
            id: active.id,
            before_id: active.before_id,
        })
    }

    pub(crate) fn cancel_animated(
        &mut self,
        slots: &[CategorySlotGeom],
        now: f64,
        mode: MotionMode,
    ) {
        let active = self.active.take();
        self.pressed = None;
        self.shifts.clear();
        self.gap_placed = false;
        if let Some(drag) = active {
            self.start_landing(&drag, slot_x_or(&drag, slots), (now, mode));
        }
    }

    fn activate(
        &mut self,
        (press, pointer): (CategoryPress, (f64, f64)),
        (source_index, now): (usize, f64),
        mode: MotionMode,
    ) {
        self.landing = None;
        self.gap_placed = false;
        self.shifts.clear();
        self.last_scroll = now;
        self.ghost_scale = Tween {
            value: 1.0,
            from: 1.0,
            target: 1.0,
            start: now,
            duration: 0.0,
            ease: Ease::Tray,
            running: false,
        };
        if mode != MotionMode::Reduced {
            self.ghost_scale.retarget(1.04, now, 130.0);
        }
        self.active = Some(ActiveReorder {
            id: press.id,
            source_index,
            width: press.width,
            height: press.height,
            grip_x: press.grip_x,
            ghost_x: (pointer.0 - 20.0) - press.grip_x,
            ghost_y: 0.0,
            ghost_opacity: 1.0,
            valid: true,
            before_id: None,
            pointer,
        });
    }

    fn start_landing(&mut self, drag: &ActiveReorder, to_x: f64, (now, mode): (f64, MotionMode)) {
        if mode == MotionMode::Reduced {
            self.landing = None;
            return;
        }
        self.landing = Some(CategoryLanding {
            id: drag.id.clone(),
            from_x: drag.ghost_x,
            to_x,
            width: drag.width,
            start: now,
            x: drag.ghost_x,
            scale: 1.04,
        });
    }

    fn update_neighbor_shifts(
        &mut self,
        slots: &[CategorySlotGeom],
        (source_i, dest_i): (i32, i32),
        (span, dur, now): (f64, f64, f64),
    ) {
        let active_id = self.active.as_ref().map_or("", |drag| drag.id.as_str());
        for (idx, slot) in slots.iter().enumerate() {
            if slot.id == active_id {
                continue;
            }
            let item_i = i32::try_from(idx).unwrap_or(-1);
            let shift = compute_category_preview_shift(item_i, source_i, dest_i, span);
            self.shifts
                .entry(slot.id.clone())
                .or_default()
                .retarget(shift, now, dur);
        }
    }

    fn apply_reorder_preview(&mut self, slots: &[CategorySlotGeom], now: f64, mode: MotionMode) {
        let Some(active) = &self.active else {
            return;
        };
        let count = i32::try_from(slots.len()).unwrap_or(i32::MAX);
        let source_i = i32::try_from(active.source_index).unwrap_or(-1);
        let before_i = active.before_id.as_deref().map_or(-1, |target| {
            slots
                .iter()
                .position(|slot| slot.id == target)
                .and_then(|idx| i32::try_from(idx).ok())
                .unwrap_or(count)
        });
        let (dest_i, _) = resolve_category_move(count, source_i, before_i);
        let span = active.width + 6.0;
        let dur = if mode == MotionMode::Reduced {
            0.0
        } else {
            170.0
        };
        self.update_neighbor_shifts(slots, (source_i, dest_i), (span, dur, now));
        let gap_x = category_gap_target(slots, (source_i, before_i), span);
        let gap_dur = if self.gap_placed { dur } else { 0.0 };
        self.gap_x.retarget(gap_x, now, gap_dur);
        self.gap_placed = true;
    }

    pub fn animating(&self) -> bool {
        self.active.is_some()
            || self.landing.is_some()
            || self.gap_x.running
            || self.ghost_scale.running
            || self.shifts.values().any(|t| t.running)
    }

    pub fn shift_for(&self, id: &str) -> f64 {
        self.shifts.get(id).map_or(0.0, |tween| tween.value)
    }

    pub fn ghost_scale_value(&self) -> f64 {
        if self.active.is_some() {
            self.ghost_scale.value.max(1.0)
        } else {
            1.0
        }
    }

    pub(super) fn cancel(&mut self) {
        self.pressed = None;
        self.active = None;
        self.shifts.clear();
        self.gap_x = Tween::default();
        self.gap_placed = false;
        self.ghost_scale = Tween::default();
        self.landing = None;
    }

    pub(super) fn step_tweens(&mut self, now: f64) -> bool {
        let mut changed = self.gap_x.step(now) | self.ghost_scale.step(now);
        for tween in self.shifts.values_mut() {
            changed |= tween.step(now);
        }
        if let Some(land) = &mut self.landing {
            let t = progress(now - land.start, 150.0);
            let eased = spline(t, (0.23, 1.0), (0.32, 1.0));
            land.x = mix(land.from_x, land.to_x, eased);
            land.scale = mix(1.04, 1.0, eased);
            changed = true;
            if t >= 1.0 {
                self.landing = None;
            }
        }
        changed
    }
}

fn category_gap_target(
    slots: &[CategorySlotGeom],
    (source_i, before_i): (i32, i32),
    span: f64,
) -> f64 {
    let before_origin_x = usize::try_from(before_i)
        .ok()
        .and_then(|idx| slots.get(idx))
        .map_or(0.0, |slot| slot.x);
    let (last_origin_x, last_width) = slots.last().map_or((0.0, 0.0), |slot| (slot.x, slot.width));
    let before_index = if usize::try_from(before_i).is_ok_and(|idx| idx < slots.len()) {
        before_i
    } else {
        -1
    };
    compute_category_gap_x(CategoryGapInput {
        source_index: source_i,
        before_index,
        before_origin_x,
        last_origin_x,
        last_width,
        last_margin_right: 6.0,
        span,
    })
}

fn slot_x_or(drag: &ActiveReorder, slots: &[CategorySlotGeom]) -> f64 {
    slots
        .iter()
        .find(|slot| slot.id == drag.id)
        .map_or(drag.ghost_x, |slot| slot.x)
}
