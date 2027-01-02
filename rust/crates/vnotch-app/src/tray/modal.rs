use super::animation::{Ease, cubic_in, cubic_out, eval_shake, tray_ease_out};
use super::{MotionMode, Overlay, Tween};
use crate::motion::{mix, progress, spline};
use crate::tray_store::DetailsData;
use vnotch_core::clipboard::EntryId;

#[derive(Clone, Copy, Debug)]
pub struct ModalPose {
    pub dim: f64,
    pub rim_pulse: f64,
    pub confirm_opacity: f64,
    pub confirm_y: f64,
    pub label_opacity: f64,
    pub label_scale: f64,
    pub label_y: f64,
    pub label_shake_x: f64,
    pub reset_opacity: f64,
    pub reset_y: f64,
    pub approve_opacity: f64,
    pub approve_y: f64,
    pub status_opacity: f64,
    pub status_y: f64,
    pub empty_opacity: f64,
    pub empty_y: f64,
    pub details_opacity: f64,
    pub details_y: f64,
}

struct LabelExit {
    start: f64,
    name: String,
    error: Option<&'static str>,
}

struct ConfirmExit {
    start: f64,
    count: usize,
    all: bool,
}

struct ResetExit {
    start: f64,
    text: String,
    error: Option<&'static str>,
}

pub(crate) struct ModalMotion {
    pub(crate) morph: crate::menu_motion::DialogMorph,
    confirm_dim: Tween,
    confirm_pulse_start: Option<f64>,
    confirm_open: Option<f64>,
    confirm_exit: Option<ConfirmExit>,
    label_start: Option<f64>,
    label_exit: Option<LabelExit>,
    label_shake: Option<f64>,
    reset_open: Option<f64>,
    reset_exit: Option<ResetExit>,
    pub label_error: Option<&'static str>,
    pub details: Option<(EntryId, Box<DetailsData>)>,
    pub details_scroll: f64,
    details_start: Option<f64>,
    details_exit: Option<(f64, Box<DetailsData>)>,
    status_start: f64,
    status_end: f64,
    empty_opacity: Tween,
    pub(super) approve_start: Option<f64>,
    last_now: f64,
}

impl Default for ModalMotion {
    fn default() -> Self {
        Self {
            morph: Default::default(),
            confirm_dim: Tween::default(),
            confirm_pulse_start: None,
            confirm_open: None,
            confirm_exit: None,
            label_start: None,
            label_exit: None,
            label_shake: None,
            reset_open: None,
            reset_exit: None,
            label_error: None,
            details: None,
            details_scroll: 0.0,
            details_start: None,
            details_exit: None,
            status_start: 0.0,
            status_end: 0.0,
            empty_opacity: Tween::settled(1.0),
            approve_start: None,
            last_now: 0.0,
        }
    }
}

impl ModalMotion {
    pub(super) fn show_status(
        &mut self,
        previous: Option<(&'static str, f64)>,
        key: &'static str,
        (now, mode): (f64, MotionMode),
    ) -> f64 {
        if let Some((prev, end)) = previous
            && prev == key
            && now < end
        {
            self.status_end = now + 2180.0;
        } else {
            let hold = if mode == MotionMode::Reduced {
                2000.0
            } else {
                2560.0
            };
            self.status_start = now;
            self.status_end = now + hold;
        }
        self.status_end
    }

    pub(super) fn apply_details(
        &mut self,
        overlay: &Overlay,
        id: EntryId,
        details: Box<DetailsData>,
    ) {
        if matches!(overlay, Overlay::Details(cur) if *cur == id) {
            self.details = Some((id, details));
            self.details_scroll = 0.0;
        }
    }

    pub(crate) fn label_error(&self) -> Option<&'static str> {
        self.label_error
    }

    pub(crate) fn label_exiting(&self) -> Option<(&str, Option<&'static str>)> {
        self.label_exit
            .as_ref()
            .map(|exit| (exit.name.as_str(), exit.error))
    }

    pub(crate) fn confirm_exiting(&self) -> Option<(usize, bool)> {
        self.confirm_exit
            .as_ref()
            .map(|exit| (exit.count, exit.all))
    }

    pub(crate) fn reset_exiting(&self) -> Option<(&str, Option<&'static str>)> {
        self.reset_exit
            .as_ref()
            .map(|exit| (exit.text.as_str(), exit.error))
    }

    pub(crate) fn backdrop_dim_exiting(&self) -> bool {
        self.confirm_dim.running || self.confirm_dim.value > 0.001
    }

    pub(crate) fn details_data(&self) -> Option<(EntryId, &DetailsData)> {
        self.details.as_ref().map(|(id, data)| (*id, data.as_ref()))
    }

    pub(crate) fn details_exiting(&self) -> Option<&DetailsData> {
        self.details_exit.as_ref().map(|(_, d)| d.as_ref())
    }

    pub(crate) fn details_scroll(&self) -> f64 {
        self.details_scroll
    }

    pub(super) fn scroll_details(&mut self, delta: f64) {
        self.details_scroll = (self.details_scroll + delta).max(0.0);
    }

    pub(super) fn sync_empty_opacity(&mut self, empty: bool, now: f64, mode: MotionMode) {
        let target = if empty { 1.0 } else { 0.0 };
        let dur = if empty { 380.0 } else { 180.0 };
        self.empty_opacity.retarget_mode(target, (now, dur), mode);
    }

    fn retarget_dim(&mut self, target: f64, now: f64, mode: MotionMode) {
        let dur = if mode == MotionMode::Reduced {
            80.0
        } else {
            220.0
        };
        self.confirm_dim
            .retarget_ease(target, (now, dur), Ease::Quad);
    }

    pub(super) fn open_confirm(&mut self, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.morph.open(now);
        self.confirm_exit = None;
        self.confirm_open = Some(now);
        self.confirm_pulse_start = (mode != MotionMode::Reduced).then_some(now);
        self.retarget_dim(1.0, now, mode);
    }

    pub(super) fn close_confirm(
        &mut self,
        (count, all): (usize, bool),
        now: f64,
        mode: MotionMode,
    ) {
        self.last_now = now;
        self.morph.close(now);
        self.confirm_open = None;
        self.confirm_pulse_start = None;
        self.confirm_exit = Some(ConfirmExit {
            start: now,
            count,
            all,
        });
        if !self.confirm_dim.running && self.confirm_dim.value <= f64::EPSILON {
            self.confirm_dim.snap(1.0);
        }
        self.retarget_dim(0.0, now, mode);
    }

    pub(super) fn open_label(&mut self, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.morph.open(now);
        self.label_error = None;
        self.label_exit = None;
        self.label_shake = None;
        self.label_start = Some(now);
        self.retarget_dim(1.0, now, mode);
    }

    pub(super) fn close_label(&mut self, name: String, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.morph.close(now);
        self.label_start = None;
        self.label_shake = None;
        self.label_exit = Some(LabelExit {
            start: now,
            name,
            error: self.label_error.take(),
        });
        if !self.confirm_dim.running && self.confirm_dim.value <= f64::EPSILON {
            self.confirm_dim.snap(1.0);
        }
        self.retarget_dim(0.0, now, mode);
    }

    pub(super) fn open_reset(&mut self, now: f64) {
        self.last_now = now;
        self.morph.open(now);
        self.label_error = None;
        self.label_shake = None;
        self.reset_exit = None;
        self.reset_open = Some(now);
    }

    pub(super) fn close_reset(&mut self, text: String, now: f64) {
        self.last_now = now;
        self.morph.close(now);
        self.reset_open = None;
        self.label_shake = None;
        self.reset_exit = Some(ResetExit {
            start: now,
            text,
            error: self.label_error.take(),
        });
    }

    pub(super) fn open_details(&mut self, now: f64) {
        self.last_now = now;
        self.details = None;
        self.details_scroll = 0.0;
        self.details_exit = None;
        self.details_start = Some(now);
    }

    pub(super) fn shake_label(&mut self, key: &'static str, now: f64, mode: MotionMode) {
        self.last_now = now;
        self.label_error = Some(key);
        self.label_shake = (mode != MotionMode::Reduced).then_some(now);
    }

    pub(super) fn close_details(&mut self, now: f64) {
        self.last_now = now;
        self.details_start = None;
        if let Some((_, data)) = self.details.take() {
            self.details_exit = Some((now, data));
        }
        self.details_scroll = 0.0;
    }

    pub(super) fn active(&self) -> bool {
        self.confirm_dim.running
            || self.confirm_pulse_start.is_some()
            || self.confirm_open.is_some()
            || self.confirm_exit.is_some()
            || self.label_start.is_some()
            || self.label_exit.is_some()
            || self.label_shake.is_some()
            || self.reset_open.is_some()
            || self.reset_exit.is_some()
            || self.details_start.is_some()
            || self.details_exit.is_some()
            || self.approve_start.is_some()
            || self.empty_opacity.running
            || (self.status_end > self.status_start && self.last_now < self.status_end)
    }

    pub(super) fn step(&mut self, now: f64, reduced: bool) -> bool {
        self.last_now = now;
        let open_dur = if reduced { 80.0 } else { 380.0 };
        let exit_dur = if reduced { 80.0 } else { 180.0 };
        let mut changed = self.confirm_dim.step(now) | self.empty_opacity.step(now);
        changed |= expire_timer(&mut self.confirm_pulse_start, now, 520.0, reduced);
        changed |= expire_timer(&mut self.label_shake, now, 260.0, reduced);
        changed |= expire_timer(&mut self.approve_start, now, 380.0, reduced);
        changed |= expire_fade_timer(&mut self.confirm_open, now, open_dur);
        changed |= expire_fade_timer(&mut self.label_start, now, open_dur);
        changed |= expire_fade_timer(&mut self.reset_open, now, open_dur);
        changed |= expire_fade_timer(&mut self.details_start, now, open_dur);
        changed |= expire_exit(&mut self.confirm_exit, |e| e.start, (now, exit_dur));
        changed |= expire_exit(&mut self.label_exit, |e| e.start, (now, exit_dur));
        changed |= expire_exit(&mut self.reset_exit, |e| e.start, (now, exit_dur));
        changed |= expire_exit(&mut self.details_exit, |(s, _)| *s, (now, exit_dur));
        if self.status_end > self.status_start && now < self.status_end {
            changed = true;
        }
        changed
    }

    fn eval_dim(&self, has_backdrop_overlay: bool) -> f64 {
        if self.confirm_dim.running || self.confirm_dim.value > 0.0 {
            self.confirm_dim.value.clamp(0.0, 1.0)
        } else if has_backdrop_overlay {
            1.0
        } else {
            0.0
        }
    }

    fn eval_sheet_fades(&self, now: f64, reduced: bool) -> ((f64, f64), (f64, f64), (f64, f64)) {
        let confirm = eval_fade_slide(
            self.confirm_open,
            self.confirm_exit.as_ref().map(|e| e.start),
            now,
            reduced,
        );
        let reset = eval_fade_slide(
            self.reset_open,
            self.reset_exit.as_ref().map(|e| e.start),
            now,
            reduced,
        );
        let details = eval_fade_slide(
            self.details_start,
            self.details_exit.as_ref().map(|(s, _)| *s),
            now,
            reduced,
        );
        (confirm, reset, details)
    }

    pub(super) fn pose(&self, has_backdrop_overlay: bool, mode: MotionMode) -> ModalPose {
        let (now, reduced) = (self.last_now, mode == MotionMode::Reduced);
        let ((confirm_opacity, confirm_y), (reset_opacity, reset_y), (details_opacity, details_y)) =
            self.eval_sheet_fades(now, reduced);
        let (label_opacity, label_scale, label_y) = self.eval_label(now, reduced);
        let (approve_opacity, approve_y) = self.eval_approve(now);
        let (status_opacity, status_y) = self.eval_status(now, reduced);
        let empty_opacity = self.empty_opacity.value.clamp(0.0, 1.0);
        ModalPose {
            dim: self.eval_dim(has_backdrop_overlay),
            rim_pulse: self.eval_rim_pulse(now),
            confirm_opacity,
            confirm_y,
            label_opacity,
            label_scale,
            label_y,
            label_shake_x: self.eval_label_shake(now),
            reset_opacity,
            reset_y,
            approve_opacity,
            approve_y,
            status_opacity,
            status_y,
            empty_opacity,
            empty_y: mix(6.0, 0.0, empty_opacity),
            details_opacity,
            details_y,
        }
    }

    fn eval_rim_pulse(&self, now: f64) -> f64 {
        self.confirm_pulse_start.map_or(0.0, |start| {
            let elapsed = (now - start).max(0.0);
            if elapsed < 260.0 {
                cubic_out(progress(elapsed, 260.0))
            } else {
                1.0 - cubic_out(progress(elapsed - 260.0, 260.0))
            }
        })
    }

    fn eval_label_shake(&self, now: f64) -> f64 {
        self.label_shake.map_or(0.0, |start| {
            eval_shake(
                (now - start).max(0.0),
                &[
                    (55.0, -7.0),
                    (110.0, 6.0),
                    (165.0, -4.0),
                    (215.0, 2.0),
                    (260.0, 0.0),
                ],
            )
        })
    }

    fn eval_approve(&self, now: f64) -> (f64, f64) {
        self.approve_start.map_or((1.0, 0.0), |start| {
            let frac = cubic_out(progress(now - start, 380.0));
            (frac, mix(6.0, 0.0, frac))
        })
    }

    fn eval_label(&self, now: f64, reduced: bool) -> (f64, f64, f64) {
        if let Some(start) = self.label_start {
            return eval_label_open((now - start).max(0.0), reduced);
        }
        if let Some(exit) = &self.label_exit {
            let e = (now - exit.start).max(0.0);
            if reduced {
                return (1.0 - cubic_out(progress(e, 80.0)), 1.0, 0.0);
            }
            let geom = tray_ease_out(progress(e, 160.0));
            let opacity = 1.0 - cubic_out(progress(e, 180.0));
            return (opacity, mix(1.0, 0.95, geom), mix(0.0, 6.0, geom));
        }
        (1.0, 1.0, 0.0)
    }

    fn eval_status(&self, now: f64, reduced: bool) -> (f64, f64) {
        if reduced || self.status_end <= self.status_start {
            return (1.0, 0.0);
        }
        let elapsed = (now - self.status_start).max(0.0);
        let total = (self.status_end - self.status_start).max(1.0);
        if elapsed < 380.0 {
            let t = cubic_out(progress(elapsed, 380.0));
            (t, mix(6.0, 0.0, t))
        } else if total - elapsed < 180.0 {
            let t = cubic_in(progress(180.0 - (total - elapsed), 180.0));
            (1.0 - t, mix(0.0, 6.0, t))
        } else {
            (1.0, 0.0)
        }
    }
}

fn eval_label_open(elapsed: f64, reduced: bool) -> (f64, f64, f64) {
    if reduced {
        return (cubic_out(progress(elapsed, 80.0)), 1.0, 0.0);
    }
    let scale = if elapsed < 150.0 {
        let t = spline(progress(elapsed, 150.0), (0.2, 0.85), (0.35, 1.0));
        mix(0.92, 1.02, t)
    } else {
        let t = spline(progress(elapsed - 150.0, 90.0), (0.4, 0.0), (0.2, 1.0));
        mix(1.02, 1.0, t)
    };
    let y = mix(10.0, 0.0, tray_ease_out(progress(elapsed, 220.0)));
    (cubic_out(progress(elapsed, 380.0)), scale, y)
}

fn eval_fade_slide(open: Option<f64>, exit: Option<f64>, now: f64, reduced: bool) -> (f64, f64) {
    if let Some(start) = open {
        let dur = if reduced { 80.0 } else { 380.0 };
        let frac = cubic_out(progress(now - start, dur));
        return (frac, if reduced { 0.0 } else { mix(6.0, 0.0, frac) });
    }
    if let Some(start) = exit {
        let dur = if reduced { 80.0 } else { 180.0 };
        let frac = cubic_out(progress(now - start, dur));
        return (1.0 - frac, if reduced { 0.0 } else { mix(0.0, 6.0, frac) });
    }
    (1.0, 0.0)
}

fn expire_timer(slot: &mut Option<f64>, now: f64, duration: f64, reduced: bool) -> bool {
    let Some(start) = *slot else {
        return false;
    };
    if reduced || now - start >= duration {
        *slot = None;
    }
    true
}

fn expire_fade_timer(slot: &mut Option<f64>, now: f64, duration: f64) -> bool {
    let Some(start) = *slot else {
        return false;
    };
    if now - start >= duration {
        *slot = None;
    }
    true
}

fn expire_exit<T>(
    slot: &mut Option<T>,
    start: impl FnOnce(&T) -> f64,
    (now, duration): (f64, f64),
) -> bool {
    let Some(item) = slot.as_ref() else {
        return false;
    };
    if now - start(item) >= duration {
        *slot = None;
    }
    true
}
