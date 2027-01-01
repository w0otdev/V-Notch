use vnotch_core::VnCoreError;

pub fn spring_scale_ease(t: f64) -> f64 {
    static SPRING: std::sync::OnceLock<Option<SoftSpring>> = std::sync::OnceLock::new();
    match SPRING.get_or_init(|| SoftSpring::new().ok()) {
        Some(spring) => spring.ease_out(t),
        None => exponential(t, 6.0),
    }
}

pub struct SoftSpring(Vec<f64>);

impl SoftSpring {
    pub fn new() -> Result<Self, VnCoreError> {
        Self::with_damping(0.82)
    }

    pub fn with_damping(damping: f64) -> Result<Self, VnCoreError> {
        let mut coefficients = vec![0.0; 256 * 4];
        vnotch_core::foundation::math::damped_spring_build_segments(damping, &mut coefficients)?;
        Ok(Self(coefficients))
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Clamped to the 256 core spring segments"
    )]
    pub fn ease_out(&self, fraction: f64) -> f64 {
        let position = (1.0 - fraction.clamp(0.0, 1.0)) * 256.0;
        let index = (position as usize).min(255);
        let t = position - f64::from(index as u8);
        let c = &self.0[index * 4..];
        1.0 - (((c[3] * t + c[2]) * t + c[1]) * t + c[0])
    }
}

#[inline]
pub fn mix(from: f64, to: f64, progress: f64) -> f64 {
    if progress >= 1.0 {
        to
    } else {
        from + (to - from) * progress
    }
}

pub fn progress(elapsed: f64, duration: f64) -> f64 {
    (elapsed / duration).clamp(0.0, 1.0)
}

pub fn exponential(t: f64, exponent: f64) -> f64 {
    (-exponent * t).exp_m1() / (-exponent).exp_m1()
}

pub fn spline(t: f64, a: (f64, f64), b: (f64, f64)) -> f64 {
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let cubic = |x: f64, p: f64, q: f64| {
        let r = 1.0 - x;
        3.0 * x * r * (p * r + q * x) + x * x * x
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..18 {
        let mid = f64::midpoint(hi, lo);
        if cubic(mid, a.0, b.0) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    cubic(f64::midpoint(hi, lo), a.1, b.1)
}

pub fn back_out_amp(t: f64, amplitude: f64) -> f64 {
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    let remaining = 1.0 - t;
    1.0 - remaining.powi(3) + amplitude * remaining * (std::f64::consts::PI * remaining).sin()
}

pub(super) fn back_out(t: f64) -> f64 {
    back_out_amp(t, 0.22)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SpringState {
    pub(crate) value: f64,
    pub(crate) velocity: f64,
}

impl SpringState {
    const SETTLING_EPSILON: f64 = 0.001;

    pub(crate) fn step(&mut self, target: f64, response: f64, damping: f64, dt: f64) {
        *self = self.advance(target, dt, std::f64::consts::TAU / response, damping);
        if (self.value - target).abs() < Self::SETTLING_EPSILON && self.velocity.abs() < 0.01 {
            *self = Self::rest(target);
        }
    }

    pub(crate) fn rest(value: f64) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    fn advance(self, target: f64, seconds: f64, omega: f64, ratio: f64) -> Self {
        if seconds <= 0.0 {
            return self;
        }
        let displacement = self.value - target;
        let decay = ratio * omega;
        let frequency = omega * (1.0 - ratio * ratio).sqrt();
        let (sin, cos) = (frequency * seconds).sin_cos();
        let envelope = (-decay * seconds).exp();
        let position_sine = (self.velocity + decay * displacement) / frequency;
        let velocity_sine = (omega * omega * displacement + decay * self.velocity) / frequency;
        Self {
            value: target + envelope * (displacement * cos + position_sine * sin),
            velocity: envelope * (self.velocity * cos - velocity_sine * sin),
        }
    }
}

pub fn rubber_band(distance: f64, limit: f64) -> f64 {
    distance * limit / (limit + distance.abs())
}

pub fn haptic_bounce(t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    1.0 - (-4.2 * t).exp() * (std::f64::consts::PI * 1.5 * t).cos()
}

pub fn quad_in_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - 2.0 * (1.0 - t).powi(2)
    }
}

pub fn blend_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|i| crate::render::byte(mix(f64::from(a[i]), f64::from(b[i]), t)))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PressBounce {
    start: Option<f64>,
    min_scale: f64,
}

impl PressBounce {
    pub fn trigger(&mut self, now: f64, min_scale: f64, reduced: bool) {
        self.start = (!reduced).then_some(now);
        self.min_scale = min_scale.clamp(0.5, 1.0);
    }

    pub fn scale(self, now: f64, rest: f64) -> f64 {
        let Some(start) = self.start else {
            return rest;
        };
        let elapsed = now - start;
        if elapsed <= 0.0 || elapsed >= 330.0 {
            return rest;
        }
        let low = self.min_scale;
        if elapsed < 80.0 {
            let t = progress(elapsed, 80.0);
            mix(rest, low, t * t)
        } else {
            low + (rest - low) * haptic_bounce(progress(elapsed - 80.0, 250.0))
        }
    }

    pub fn animating(self, now: f64) -> bool {
        self.start.is_some_and(|start| now < start + 330.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HoverFade {
    start: f64,
    from: f64,
    duration: f64,
    active: bool,
}

impl HoverFade {
    pub fn set(&mut self, active: bool, (now, reduced): (f64, bool)) -> bool {
        let duration = if reduced {
            0.0
        } else if active {
            150.0
        } else {
            200.0
        };
        self.set_timed(active, now, duration)
    }

    pub fn set_timed(&mut self, active: bool, now: f64, duration: f64) -> bool {
        if self.active == active {
            return false;
        }
        self.from = self.value(now);
        self.active = active;
        self.start = now;
        self.duration = duration.max(0.0);
        true
    }

    pub fn value(self, now: f64) -> f64 {
        let to = f64::from(self.active);
        if self.duration <= 0.0 || now >= self.start + self.duration {
            return to;
        }
        let t = progress(now - self.start, self.duration);
        mix(self.from, to, 1.0 - (1.0 - t).powi(2))
    }

    pub fn animating(self, now: f64) -> bool {
        self.duration > 0.0 && now < self.start + self.duration
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Curve {
    #[default]
    CubicOut,
    ExpOut6,
    AppleOut,
    Snappy,
    QuadInOut,
}

impl Curve {
    pub fn sample(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::CubicOut => 1.0 - (1.0 - t).powi(3),
            Self::ExpOut6 => exponential(t, 6.0),
            Self::AppleOut => spline(t, (0.32, 0.72), (0.0, 1.0)),
            Self::Snappy => spline(t, (0.16, 1.0), (0.30, 1.0)),
            Self::QuadInOut => quad_in_out(t),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ValueTween {
    from: f64,
    to: f64,
    start: f64,
    duration: f64,
    curve: Curve,
}

impl ValueTween {
    pub fn snap(value: f64, curve: Curve) -> Self {
        Self {
            from: value,
            to: value,
            start: 0.0,
            duration: 0.0,
            curve,
        }
    }

    pub fn set(&mut self, target: f64, now: f64, duration: f64) -> bool {
        if (self.to - target).abs() <= f64::EPSILON {
            return false;
        }
        self.from = self.value(now);
        self.to = target;
        self.start = now;
        self.duration = duration.max(0.0);
        true
    }

    pub fn value(self, now: f64) -> f64 {
        if self.duration <= 0.0 || now >= self.start + self.duration {
            return self.to;
        }
        let t = progress(now - self.start, self.duration);
        mix(self.from, self.to, self.curve.sample(t))
    }

    pub fn animating(self, now: f64) -> bool {
        self.duration > 0.0 && now < self.start + self.duration
    }
}
