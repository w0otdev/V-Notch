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
pub(crate) struct SpringState {
    pub(crate) value: f64,
    pub(crate) velocity: f64,
}

impl SpringState {
    const INTERACTIVE_RESPONSE: f64 = 0.15;
    const INTERACTIVE_DAMPING: f64 = 0.86;
    const INTERACTIVE_OMEGA: f64 = std::f64::consts::TAU / Self::INTERACTIVE_RESPONSE;
    const REBOUND_DAMPING: f64 = 0.70;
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

    fn settling_phase(ratio: f64) -> f64 {
        let damped = (1.0 - ratio * ratio).sqrt();
        -(Self::SETTLING_EPSILON * damped).ln() / ratio
    }

    fn press_duration_ms() -> f64 {
        1000.0 * Self::settling_phase(Self::INTERACTIVE_DAMPING) / Self::INTERACTIVE_OMEGA
    }

    fn press(self, elapsed_ms: f64) -> Self {
        if elapsed_ms >= Self::press_duration_ms() {
            return Self::rest(1.0);
        }
        self.advance(
            1.0,
            elapsed_ms / 1000.0,
            Self::INTERACTIVE_OMEGA,
            Self::INTERACTIVE_DAMPING,
        )
    }

    fn rebound(self, target: f64, elapsed_ms: f64, settling_ms: f64) -> Self {
        if settling_ms <= 0.0 || elapsed_ms >= settling_ms {
            return Self::rest(target);
        }
        let omega = Self::settling_phase(Self::REBOUND_DAMPING) * 1000.0 / settling_ms;
        self.advance(target, elapsed_ms / 1000.0, omega, Self::REBOUND_DAMPING)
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

pub fn button_ease(t: f64) -> f64 {
    SpringState::default()
        .rebound(1.0, t * 1000.0, 1000.0)
        .value
}

pub fn rubber_band(distance: f64, limit: f64) -> f64 {
    distance * limit / (limit + distance.abs())
}

pub fn liquid_progress(t: f64) -> (f64, f64) {
    let t = t.clamp(0.0, 1.0);
    let lead = 0.24 * t * (1.0 - t);
    (t + lead, t - lead)
}

pub fn liquid_bounds(from: (f64, f64, f64), to: (f64, f64, f64), t: f64) -> (f64, f64, f64) {
    if t <= 0.0 || from == to {
        return from;
    }
    if t >= 1.0 {
        return to;
    }
    let (tx, ty) = liquid_progress(t);
    let width = mix(from.0, to.0, tx);
    let height = mix(from.1, to.1, ty);
    let radius = mix(from.2, to.2, t * t * (3.0 - 2.0 * t));
    let travel = (from.0 - to.0).abs().max((from.1 - to.1).abs());
    let swell = (0.22 * radius - 0.5 * (from.2 - to.2).abs()).clamp(0.0, travel * 0.06);
    let corner = radius + swell * (4.0 * t * (1.0 - t)).powi(2);
    (width, height, corner.min(width.min(height) * 0.5))
}

pub fn liquid_thumb([x, y, w, h]: crate::canvas::Rect, t: f64) -> crate::canvas::Rect {
    let (front, back) = liquid_progress(t);
    let stretch = w * (front - back);
    let squash = h * (front - back) * 0.5;
    [x - stretch * 0.5, y + squash * 0.5, w + stretch, h - squash]
}

pub fn liquid_axes(scale: f64) -> (f64, f64) {
    let strain = 0.72 * rubber_band(1.0 - scale, 0.16);
    (scale * (1.0 + strain), scale * (1.0 - strain))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PressBounce {
    start: Option<f64>,
    release_at: Option<f64>,
    from: SpringState,
    min_scale: f64,
    anchor: Option<(f64, f64)>,
    pull: (f64, f64),
}

impl PressBounce {
    const PULL_LIMIT: f64 = 4.0;
    const PULL_RESISTANCE: f64 = 16.0;
    const MIN_TAP_MS: f64 = 70.0;
    const RELEASE_MS: f64 = 220.0;

    pub fn trigger(&mut self, now: f64, min_scale: f64, reduced: bool) {
        if !reduced && self.held() {
            self.release(now);
            return;
        }
        self.hold(now, min_scale, reduced);
        self.release(now + 80.0);
    }

    pub fn hold(&mut self, now: f64, min_scale: f64, reduced: bool) {
        if reduced {
            *self = Self::default();
            return;
        }
        self.from = self.state(now);
        self.start = Some(now);
        self.release_at = None;
        self.min_scale = min_scale.clamp(0.5, 1.0);
        self.anchor = None;
        self.pull = (0.0, 0.0);
    }

    pub fn release(&mut self, now: f64) -> bool {
        if let Some(start) = self.start
            && self.release_at.is_none()
        {
            self.release_at = Some(now.max(start + Self::MIN_TAP_MS));
            return true;
        }
        false
    }

    pub fn held(&self) -> bool {
        self.start.is_some() && self.release_at.is_none()
    }

    pub fn drag(&mut self, point: (f64, f64)) -> bool {
        if !self.held() {
            return false;
        }
        let anchor = self.anchor.get_or_insert(point);
        let (dx, dy) = (point.0 - anchor.0, point.1 - anchor.1);
        let tension = Self::PULL_LIMIT / (Self::PULL_RESISTANCE + dx.hypot(dy));
        let pull = (dx * tension, dy * tension);
        let changed = self.pull != pull;
        self.pull = pull;
        changed
    }

    fn state(&self, now: f64) -> SpringState {
        let Some(start) = self.start else {
            return SpringState::default();
        };
        if let Some(at) = self.release_at
            && now >= at
        {
            if now >= at + Self::RELEASE_MS {
                return SpringState::default();
            }
            return self
                .from
                .press(at - start)
                .rebound(0.0, now - at, Self::RELEASE_MS);
        }
        self.from.press(now - start)
    }

    pub fn weight(&self, now: f64) -> f64 {
        self.state(now).value
    }

    pub fn offset(&self, now: f64) -> (f64, f64) {
        let weight = self.weight(now).clamp(-1.0, 1.0);
        (self.pull.0 * weight, self.pull.1 * weight)
    }

    pub fn scale(&self, now: f64, rest: f64) -> f64 {
        mix(rest, self.min_scale, self.weight(now))
    }

    pub fn animating(&self, now: f64) -> bool {
        if let Some(at) = self.release_at {
            return now < at + Self::RELEASE_MS;
        }
        self.start
            .is_some_and(|start| now < start + SpringState::press_duration_ms())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonTransform {
    pub scale: f64,
    pub offset: (f64, f64),
}

impl Default for ButtonTransform {
    fn default() -> Self {
        Self {
            scale: 1.0,
            offset: (0.0, 0.0),
        }
    }
}

impl ButtonTransform {
    pub fn scaled(scale: f64) -> Self {
        Self {
            scale,
            ..Self::default()
        }
    }

    pub fn point(self, (x, y): (f64, f64)) -> (f64, f64) {
        (x + self.offset.0, y + self.offset.1)
    }

    pub fn rect(self, [x, y, w, h]: crate::canvas::Rect) -> crate::canvas::Rect {
        let (x, y) = self.point((x, y));
        let (sx, sy) = liquid_axes(self.scale);
        let width = w * sx + self.offset.0.abs().min(w * 0.15);
        let height = h * sy + self.offset.1.abs().min(h * 0.15);
        [x + (w - width) * 0.5, y + (h - height) * 0.5, width, height]
    }

    pub fn child_rect(
        self,
        parent: crate::canvas::Rect,
        [x, y, width, height]: crate::canvas::Rect,
    ) -> crate::canvas::Rect {
        let [left, top, w, h] = self.rect(parent);
        let sx = w / parent[2].max(f64::EPSILON);
        let sy = h / parent[3].max(f64::EPSILON);
        [
            left + (x - parent[0]) * sx,
            top + (y - parent[1]) * sy,
            width * sx,
            height * sy,
        ]
    }

    pub fn radius(self, radius: f64) -> f64 {
        let pull = self.offset.0.hypot(self.offset.1);
        let pressure = (1.0 - self.scale).abs() + 0.02 * pull;
        radius * self.scale * (1.0 + rubber_band(3.0 * pressure, 0.35))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ButtonSpring {
    hover: ValueTween,
    press: PressBounce,
}

impl ButtonSpring {
    pub fn set(&mut self, hovered: bool, pressed: bool, (now, reduced): (f64, bool)) {
        if reduced {
            *self = Self::default();
            return;
        }
        self.hover.set_button(f64::from(hovered), now, 170.0);
        if pressed {
            if !self.press.held() {
                self.press.hold(now, 1.0, false);
            }
        } else {
            self.press.release(now);
        }
    }

    pub fn drag(&mut self, point: (f64, f64)) -> bool {
        self.press.drag(point)
    }

    pub fn offset(&self, now: f64) -> (f64, f64) {
        self.press.offset(now)
    }

    pub fn scale(&self, now: f64, down: f64) -> f64 {
        self.scale_with_lift(now, down, (1.0 - down) * 0.5)
    }

    pub fn scale_with_lift(&self, now: f64, down: f64, lift: f64) -> f64 {
        mix(
            1.0 + lift * self.hover.value(now),
            down,
            self.press.weight(now),
        )
    }

    pub fn transform(&self, now: f64, down: f64) -> ButtonTransform {
        ButtonTransform {
            scale: self.scale(now, down),
            offset: self.offset(now),
        }
    }

    pub fn animating(&self, now: f64) -> bool {
        self.hover.animating(now) || self.press.animating(now)
    }
}

pub struct ButtonSprings<K> {
    items: Vec<(K, ButtonSpring)>,
    now: f64,
}

impl<K> Default for ButtonSprings<K> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            now: 0.0,
        }
    }
}

impl<K: Clone + PartialEq> ButtonSprings<K> {
    pub fn sync(&mut self, hover: Option<&K>, pressed: Option<&K>, reduced: bool) {
        if reduced {
            self.items.clear();
            return;
        }
        for key in [hover, pressed].into_iter().flatten() {
            if !self.items.iter().any(|(id, _)| id == key) {
                self.items.push((key.clone(), ButtonSpring::default()));
            }
        }
        for (id, spring) in &mut self.items {
            spring.set(hover == Some(id), pressed == Some(id), (self.now, false));
        }
    }

    pub fn drag(&mut self, point: (f64, f64)) -> bool {
        self.items.iter_mut().any(|(_, spring)| spring.drag(point))
    }

    pub fn transform(&self, key: &K, down: f64) -> ButtonTransform {
        self.transform_with_lift(key, down, (1.0 - down) * 0.5)
    }

    pub fn transform_with_lift(&self, key: &K, down: f64, lift: f64) -> ButtonTransform {
        self.at(key, self.now, down, lift)
    }

    pub fn at(&self, key: &K, now: f64, down: f64, lift: f64) -> ButtonTransform {
        let Some((_, spring)) = self.items.iter().find(|(id, _)| id == key) else {
            return ButtonTransform::default();
        };
        ButtonTransform {
            scale: spring.scale_with_lift(now, down, lift),
            offset: spring.offset(now),
        }
    }

    pub fn moving(&self) -> bool {
        self.moving_at(self.now)
    }

    pub fn moving_at(&self, now: f64) -> bool {
        self.items.iter().any(|(_, spring)| spring.animating(now))
    }

    pub fn step(&mut self, now: f64, reduced: bool) {
        self.now = now;
        self.items.retain(|(_, spring)| {
            !reduced && (spring.animating(now) || spring.hover.to > 0.0 || spring.press.held())
        });
    }

    pub fn advance(&mut self, seconds: f64, reduced: bool) {
        self.step(self.now + seconds.max(0.0) * 1000.0, reduced);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HoverFade {
    start: f64,
    from: f64,
    spring_from: SpringState,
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
        self.spring_from = self.spring_state(now);
        self.active = active;
        self.start = now;
        self.duration = duration.max(0.0);
        true
    }

    fn spring_state(self, now: f64) -> SpringState {
        if self.duration <= 0.0 {
            return SpringState::default();
        }
        self.spring_from
            .rebound(f64::from(self.active), now - self.start, self.duration)
    }

    pub fn spring(self, now: f64) -> f64 {
        self.spring_state(now).value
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
    Button,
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
            Self::Button => button_ease(t),
            Self::QuadInOut => quad_in_out(t),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ValueTween {
    from: SpringState,
    to: f64,
    start: f64,
    duration: f64,
    curve: Curve,
}

impl ValueTween {
    pub fn snap(value: f64, curve: Curve) -> Self {
        Self {
            from: SpringState::rest(value),
            to: value,
            start: 0.0,
            duration: 0.0,
            curve,
        }
    }

    pub fn set_button(&mut self, target: f64, now: f64, duration: f64) -> bool {
        if duration <= 0.0 && self.animating(now) {
            *self = Self::snap(target, Curve::Button);
            return true;
        }
        let changed = self.set(target, now, duration);
        self.curve = Curve::Button;
        changed
    }

    pub fn set(&mut self, target: f64, now: f64, duration: f64) -> bool {
        if (self.to - target).abs() <= f64::EPSILON {
            return false;
        }
        self.from = self.state(now);
        self.to = target;
        self.start = now;
        self.duration = duration.max(0.0);
        true
    }

    fn state(self, now: f64) -> SpringState {
        if self.duration <= 0.0 || now >= self.start + self.duration {
            return SpringState::rest(self.to);
        }
        if self.curve == Curve::Button {
            return self.from.rebound(self.to, now - self.start, self.duration);
        }
        let t = progress(now - self.start, self.duration);
        SpringState::rest(mix(self.from.value, self.to, self.curve.sample(t)))
    }

    pub fn value(self, now: f64) -> f64 {
        self.state(now).value
    }

    pub fn animating(self, now: f64) -> bool {
        self.duration > 0.0 && now < self.start + self.duration
    }
}
