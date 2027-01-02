use super::animation::{cubic_in, cubic_out, eval_shake, tray_ease_out};
use super::{Hit, MotionMode, Overlay, Tween};
use crate::motion::{mix, progress};
use vnotch_core::clipboard::model::{ClipboardUnlockResult, ClipboardUnlockStatus};
use vnotch_core::clipboard::vault::PASSCODE_LENGTH;

pub(super) fn now_utc_ticks() -> i64 {
    const UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    const TICKS_PER_SEC: i64 = 10_000_000;
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = i64::try_from(dur.as_secs()).unwrap_or(i64::MAX / TICKS_PER_SEC);
    let sub = i64::from(dur.subsec_nanos() / 100);
    UNIX_EPOCH_TICKS
        .saturating_add(secs.saturating_mul(TICKS_PER_SEC))
        .saturating_add(sub)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinDotPose {
    pub opacity: f64,
    pub scale: f64,
}

impl Default for PinDotPose {
    fn default() -> Self {
        Self {
            opacity: 0.0,
            scale: 0.2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LockPose {
    pub panel_opacity: f64,
    pub panel_y: f64,
    pub shake_x: f64,
    pub caret_x: f64,
    pub caret_opacity: f64,
    pub forgot_hover: f64,
    pub dots: [PinDotPose; PASSCODE_LENGTH],
    pub exiting: bool,
}

#[derive(Clone, Copy, Default)]
struct PinDotTrack {
    start: f64,
    state: u8,
}

impl PinDotTrack {
    fn pose(&self, now: f64, reduced: bool) -> PinDotPose {
        match self.state {
            1 if reduced => PinDotPose {
                opacity: 1.0,
                scale: 1.0,
            },
            1 => {
                let elapsed = (now - self.start).max(0.0);
                let opacity = cubic_out(progress(elapsed, 160.0));
                let scale = if elapsed < 110.0 {
                    mix(0.2, 1.22, cubic_out(progress(elapsed, 110.0)))
                } else {
                    mix(1.22, 1.0, cubic_out(progress(elapsed - 110.0, 80.0)))
                };
                PinDotPose { opacity, scale }
            }
            2 => PinDotPose {
                opacity: 1.0,
                scale: 1.0,
            },
            3 if !reduced => {
                let t = cubic_in(progress(now - self.start, 140.0));
                PinDotPose {
                    opacity: 1.0 - t,
                    scale: mix(1.0, 0.15, t),
                }
            }
            _ => PinDotPose::default(),
        }
    }
}

#[derive(Default)]
pub(super) struct LockMotion {
    dots: [PinDotTrack; PASSCODE_LENGTH],
    prev_len: usize,
    caret_x: Tween,
    pub(super) panel_start: Option<f64>,
    pub(super) panel_state: u8,
    pub(super) exiting_confirm_step: bool,
    shake_start: Option<f64>,
    caret_blink_start: f64,
    forgot_hover: Tween,
    pub(super) hint_key: Option<&'static str>,
    pub(super) retry_until_ms: Option<f64>,
    last_now: f64,
}

fn pin_caret_target_x(len: usize) -> f64 {
    if len == 0 {
        return 0.0;
    }
    let clamped = i32::try_from(len.min(PASSCODE_LENGTH)).unwrap_or(6);
    f64::from(clamped - 3) * 19.0
}

impl LockMotion {
    pub(super) fn sync_forgot_hover(&mut self, hit: &Hit, now: f64, mode: MotionMode) {
        let forgot_target = if *hit == Hit::ForgotPin { 1.0 } else { 0.0 };
        let forgot_dur = if *hit == Hit::ForgotPin { 180.0 } else { 220.0 };
        self.forgot_hover
            .retarget_mode(forgot_target, (now, forgot_dur), mode);
    }

    pub(super) fn edit_pin(&mut self, pin: &mut String, ch: char, (now, mode): (f64, MotionMode)) {
        self.hint_key = None;
        if ch == '\u{8}' {
            pin.pop();
        } else if !ch.is_control() && pin.chars().count() < PASSCODE_LENGTH {
            pin.push(ch);
        }
        self.sync_len(pin.len(), now, mode);
    }

    pub(super) fn hint(&self, now: f64) -> Option<(&'static str, Option<u32>)> {
        let retry = self.retry_seconds(now);
        if retry.is_some() {
            return Some(("clipboard.pinRetryAfter", retry));
        }
        self.hint_key.map(|key| (key, None))
    }

    pub(super) fn enter(&mut self, now: f64) {
        self.dots = [PinDotTrack::default(); PASSCODE_LENGTH];
        self.prev_len = 0;
        self.caret_x = Tween::settled(pin_caret_target_x(0));
        self.caret_blink_start = now;
        self.last_now = now;
        self.hint_key = None;
        self.exiting_confirm_step = false;
        self.panel_state = 1;
        self.panel_start = Some(now);
    }

    pub(super) fn exit(&mut self, confirm_step: bool, now: f64) {
        self.last_now = now;
        self.shake_start = None;
        self.exiting_confirm_step = confirm_step;
        self.panel_state = 2;
        self.panel_start = Some(now);
    }

    pub(super) fn reset_dots(&mut self, now: f64, mode: MotionMode) {
        self.sync_len(0, now, mode);
    }

    fn sync_len(&mut self, len: usize, now: f64, mode: MotionMode) {
        let clamped = len.min(PASSCODE_LENGTH);
        if clamped != self.prev_len {
            for (idx, dot) in self.dots.iter_mut().enumerate() {
                if idx < clamped && (dot.state == 0 || dot.state == 3) {
                    dot.state = if mode == MotionMode::Reduced { 2 } else { 1 };
                    dot.start = now;
                } else if idx >= clamped && (dot.state == 1 || dot.state == 2) {
                    dot.state = if mode == MotionMode::Reduced { 0 } else { 3 };
                    dot.start = now;
                }
            }
            self.prev_len = clamped;
            self.caret_x
                .retarget_mode(pin_caret_target_x(clamped), (now, 120.0), mode);
            self.caret_blink_start = now;
        }
        self.last_now = now;
    }

    pub(super) fn trigger_shake(&mut self, key: &'static str, now: f64, mode: MotionMode) {
        self.hint_key = Some(key);
        self.last_now = now;
        self.shake_start = (mode != MotionMode::Reduced).then_some(now);
    }

    pub(super) fn apply_unlock_failure(
        &mut self,
        overlay: &mut Overlay,
        res: ClipboardUnlockResult,
        (now, mode): (f64, MotionMode),
    ) {
        if let Overlay::Private(pin, _) = overlay {
            pin.clear();
        }
        let key = match res.status {
            ClipboardUnlockStatus::RateLimited => "clipboard.pinRetryAfter",
            _ => "clipboard.wrongPin",
        };
        if res.retry_after_utc.0 > 0 {
            let rem_ticks = res.retry_after_utc.0.saturating_sub(now_utc_ticks()).max(0);
            let rem_ms = u32::try_from((rem_ticks / 10_000).min(i64::from(u32::MAX))).unwrap_or(0);
            self.retry_until_ms = (rem_ms > 0).then(|| now + f64::from(rem_ms));
        } else {
            self.retry_until_ms = None;
        }
        self.reset_dots(now, mode);
        self.trigger_shake(key, now, mode);
    }

    fn retry_seconds(&self, now: f64) -> Option<u32> {
        let until = self.retry_until_ms?;
        let rem_secs = ((until - now) / 1000.0).ceil();
        if rem_secs <= 0.0 {
            return None;
        }
        u32::try_from(format!("{rem_secs:.0}").parse::<i64>().unwrap_or(1).max(1)).ok()
    }

    pub(super) fn active(&self) -> bool {
        self.panel_start.is_some()
            || self.shake_start.is_some()
            || self.caret_x.running
            || self.forgot_hover.running
            || self.retry_until_ms.is_some()
            || self.dots.iter().any(|d| d.state == 1 || d.state == 3)
    }

    pub(super) fn step(&mut self, now: f64, mode: MotionMode) -> bool {
        self.last_now = now;
        let mut changed = self.caret_x.step(now) | self.forgot_hover.step(now);
        let reduced = mode == MotionMode::Reduced;
        for dot in &mut self.dots {
            if dot.state == 1 {
                changed = true;
                if reduced || now - dot.start >= 190.0 {
                    dot.state = 2;
                }
            } else if dot.state == 3 {
                changed = true;
                if reduced || now - dot.start >= 140.0 {
                    dot.state = 0;
                }
            }
        }
        changed |= self.step_panel_and_shake(now, reduced);
        if let Some(until) = self.retry_until_ms {
            changed = true;
            if now >= until {
                self.retry_until_ms = None;
                self.hint_key = None;
            }
        }
        changed
    }

    fn step_panel_and_shake(&mut self, now: f64, reduced: bool) -> bool {
        let mut changed = false;
        if let Some(start) = self.panel_start {
            let dur = if reduced {
                80.0
            } else if self.panel_state == 2 {
                280.0
            } else {
                380.0
            };
            changed = true;
            if now - start >= dur {
                self.panel_start = None;
                self.panel_state = 0;
            }
        }
        if let Some(start) = self.shake_start {
            changed = true;
            if reduced || now - start >= 290.0 {
                self.shake_start = None;
            }
        }
        changed
    }

    pub(super) fn pose(&self, pin_len: usize, mode: MotionMode) -> LockPose {
        let now = self.last_now;
        let reduced = mode == MotionMode::Reduced;
        let (panel_opacity, panel_y) = self.panel_pose(now, reduced);
        let shake_x = self.shake_start.map_or(0.0, |start| {
            eval_shake(
                (now - start).max(0.0),
                &[
                    (55.0, -7.0),
                    (115.0, 6.0),
                    (175.0, -4.0),
                    (230.0, 2.5),
                    (290.0, 0.0),
                ],
            )
        });
        let caret_opacity = self.caret_opacity(pin_len, now, reduced);
        let dots = self.dot_poses(pin_len, now, reduced);
        LockPose {
            panel_opacity,
            panel_y,
            shake_x,
            caret_x: if self.prev_len == pin_len {
                self.caret_x.value
            } else {
                pin_caret_target_x(pin_len)
            },
            caret_opacity,
            forgot_hover: self.forgot_hover.value.clamp(0.0, 1.0),
            dots,
            exiting: self.panel_state == 2 && self.panel_start.is_some(),
        }
    }

    fn panel_pose(&self, now: f64, reduced: bool) -> (f64, f64) {
        match (self.panel_state, self.panel_start) {
            (1, Some(start)) => {
                let dur = if reduced { 80.0 } else { 380.0 };
                let frac = tray_ease_out(progress(now - start, dur));
                (frac, if reduced { 0.0 } else { mix(6.0, 0.0, frac) })
            }
            (2, Some(start)) => {
                let dur = if reduced { 80.0 } else { 280.0 };
                let frac = tray_ease_out(progress(now - start, dur));
                (1.0 - frac, if reduced { 0.0 } else { mix(0.0, 6.0, frac) })
            }
            _ => (1.0, 0.0),
        }
    }

    fn caret_opacity(&self, pin_len: usize, now: f64, reduced: bool) -> f64 {
        if pin_len >= PASSCODE_LENGTH {
            return 0.0;
        }
        if reduced {
            return 1.0;
        }
        let phase = ((now - self.caret_blink_start).max(0.0) / 520.0) * std::f64::consts::PI;
        0.15 + 0.85 * (0.5 + 0.5 * phase.cos())
    }

    fn dot_poses(&self, pin_len: usize, now: f64, reduced: bool) -> [PinDotPose; PASSCODE_LENGTH] {
        let mut dots = [PinDotPose::default(); PASSCODE_LENGTH];
        for (idx, dst) in dots.iter_mut().enumerate() {
            *dst = if self.dots[idx].state == 0 && idx < pin_len {
                PinDotPose {
                    opacity: 1.0,
                    scale: 1.0,
                }
            } else {
                self.dots[idx].pose(now, reduced)
            };
        }
        dots
    }
}
