use crate::motion::{mix, progress, spline};

pub(super) fn cubic_out(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

pub(super) fn cubic_in(t: f64) -> f64 {
    let clamped = t.clamp(0.0, 1.0);
    clamped * clamped * clamped
}

fn quad_out(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv
}

pub(super) fn tray_ease_out(t: f64) -> f64 {
    spline(t, (0.23, 1.0), (0.32, 1.0))
}

pub(super) fn eval_shake(elapsed: f64, keys: &[(f64, f64)]) -> f64 {
    let mut prev = (0.0, 0.0);
    for &(time, pos) in keys {
        if elapsed <= time {
            let span = (time - prev.0).max(1.0);
            return mix(prev.1, pos, ((elapsed - prev.0) / span).clamp(0.0, 1.0));
        }
        prev = (time, pos);
    }
    0.0
}

pub(super) fn back_out_amp(t: f64, amplitude: f64) -> f64 {
    let rev = 1.0 - t.clamp(0.0, 1.0);
    1.0 - rev * (rev * rev - amplitude * (rev * std::f64::consts::PI).sin())
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) enum Ease {
    #[default]
    Tray,
    Quad,
    Cubic,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Tween {
    pub value: f64,
    pub(super) from: f64,
    pub(super) target: f64,
    pub(super) start: f64,
    pub(super) duration: f64,
    pub(super) ease: Ease,
    pub(super) running: bool,
}

impl Tween {
    pub(super) fn settled(value: f64) -> Self {
        Self {
            value,
            from: value,
            target: value,
            start: 0.0,
            duration: 0.0,
            ease: Ease::Tray,
            running: false,
        }
    }

    pub(super) fn snap(&mut self, value: f64) {
        *self = Self::settled(value);
    }

    pub(super) fn retarget(&mut self, target: f64, now: f64, duration: f64) {
        self.retarget_ease(target, (now, duration), Ease::Tray);
    }

    pub(super) fn retarget_ease(&mut self, target: f64, (now, duration): (f64, f64), ease: Ease) {
        self.step(now);
        if (self.target - target).abs() <= f64::EPSILON && !self.running {
            return;
        }
        if duration <= 0.0 || (self.value - target).abs() <= 0.0005 {
            self.snap(target);
            return;
        }
        self.from = self.value;
        self.target = target;
        self.start = now;
        self.duration = duration;
        self.ease = ease;
        self.running = true;
    }

    pub(super) fn retarget_mode(
        &mut self,
        target: f64,
        (now, duration): (f64, f64),
        mode: MotionMode,
    ) {
        let dur = if mode == MotionMode::Reduced {
            0.0
        } else {
            duration
        };
        self.retarget(target, now, dur);
    }

    pub(super) fn step(&mut self, now: f64) -> bool {
        if !self.running {
            return false;
        }
        let elapsed = progress(now - self.start, self.duration);
        let eased = match self.ease {
            Ease::Tray => tray_ease_out(elapsed),
            Ease::Quad => quad_out(elapsed),
            Ease::Cubic => cubic_out(elapsed),
        };
        self.value = mix(self.from, self.target, eased);
        if elapsed >= 1.0 {
            self.value = self.target;
            self.running = false;
        }
        true
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum MotionMode {
    #[default]
    Full,
    Reduced,
}
