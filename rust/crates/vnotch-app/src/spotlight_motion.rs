//! All time is monotonic milliseconds and geometry stays in DIPs across monitor changes.
use crate::canvas::{layout_count, pixel_bound};
use crate::motion::{exponential, mix, progress, spline};
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    pub width: f64,
    pub height: f64,
    pub radius: f64,
    pub top_radius: f64,
    pub x: f64,
    pub y: f64,
    pub opacity: f64,
    pub content: f64,
    pub offset: f64,
}
impl Default for Pose {
    fn default() -> Self {
        Self {
            width: 720.,
            height: 66.,
            radius: 14.,
            top_radius: 14.,
            x: 0.,
            y: 0.,
            opacity: 1.,
            content: 1.,
            offset: 0.,
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Rest,
    Enter,
    Reverse,
    Exit,
    Fade,
    Resize,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct EarAnim {
    from: f64,
    to: f64,
    start: f64,
    delay: f64,
    duration: f64,
}
impl EarAnim {
    pub fn show(&mut self, now: f64) {
        *self = Self {
            from: 0.,
            to: 1.,
            start: now,
            delay: 260.,
            duration: 260.,
        };
    }
    pub fn hide(&mut self, now: f64) {
        let cur = self.value(now);
        *self = Self {
            from: cur,
            to: 0.,
            start: now,
            delay: 0.,
            duration: if cur > 1e-4 { 200. } else { 0. },
        };
    }
    pub fn value(&self, now: f64) -> f64 {
        if self.duration <= 0. {
            return self.to;
        }
        let elapsed = now - self.start - self.delay;
        if elapsed <= 0. {
            return self.from;
        }
        mix(
            self.from,
            self.to,
            cubic_in_out(progress(elapsed, self.duration)),
        )
    }
    pub fn moving(&self, now: f64) -> bool {
        self.duration > 0. && now < self.start + self.delay + self.duration
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AiGlowAnim {
    from: f64,
    to: f64,
    start: f64,
    duration: f64,
    ease_in: bool,
}
impl AiGlowAnim {
    pub fn set(&mut self, (active, reduced): (bool, bool), now: f64) {
        let target = if active { 0.5 } else { 0. };
        if reduced {
            *self = Self {
                from: target,
                to: target,
                start: now,
                duration: 0.,
                ease_in: false,
            };
            return;
        }
        let cur = self.value(now);
        if (self.to - target).abs() <= 1e-4 && !self.moving(now) {
            return;
        }
        *self = Self {
            from: cur,
            to: target,
            start: now,
            duration: if active { 380. } else { 220. },
            ease_in: !active,
        };
    }
    pub fn value(&self, now: f64) -> f64 {
        if self.duration <= 0. || now >= self.start + self.duration {
            return self.to;
        }
        let p = progress(now - self.start, self.duration);
        let eased = if self.ease_in {
            p.powi(4)
        } else {
            1. - (1. - p).powi(4)
        };
        mix(self.from, self.to, eased)
    }
    pub fn moving(&self, now: f64) -> bool {
        self.duration > 0. && now < self.start + self.duration
    }
}

pub fn cubic_in_out(p: f64) -> f64 {
    let t = p.clamp(0., 1.);
    if t < 0.5 {
        4. * t * t * t
    } else {
        1. - (-2. * t + 2.).powi(3) * 0.5
    }
}

pub fn back_out_022(p: f64) -> f64 {
    let r = 1. - p.clamp(0., 1.);
    1. - (r * r * r - r * 0.22 * (std::f64::consts::PI * r).sin())
}

#[derive(Default)]
pub struct Motion {
    pub phase: Phase,
    pub from: Pose,
    pub to: Pose,
    pub start: f64,
    pub duration: f64,
    pub delay: f64,
    pub ears: EarAnim,
}
impl Motion {
    pub fn open(now: f64, height: f64, notch: Option<Pose>, snapshot: bool) -> Self {
        let to = Pose {
            height,
            ..Pose::default()
        };
        let from = Pose {
            content: 0.,
            offset: 8.,
            ..notch.unwrap_or(Pose {
                width: to.width * 0.97,
                height: to.height * 0.82,
                radius: 10.,
                top_radius: 10.,
                ..to
            })
        };
        Self {
            phase: Phase::Enter,
            from,
            to,
            start: now,
            duration: 560.,
            delay: if notch.is_some() && !snapshot {
                0.
            } else {
                60.
            },
            ears: EarAnim::default(),
        }
    }
    pub fn resize_content(&mut self, now: f64, height: f64, _chat: bool) {
        self.resize(now, height);
    }
    pub fn resize(&mut self, now: f64, height: f64) {
        if (self.to.height - height).abs() <= f64::EPSILON {
            return;
        }
        let from = self.sample(now);
        *self = Self {
            phase: Phase::Resize,
            from,
            to: Pose {
                height,
                ..Default::default()
            },
            start: now,
            duration: if (height - 66.).abs() <= f64::EPSILON {
                240.
            } else if height > from.height {
                310.
            } else {
                280.
            },
            delay: 0.,
            ears: EarAnim::default(),
        }
    }
    #[cfg(test)]
    pub fn close(&mut self, now: f64, notch: Option<Pose>) {
        self.close_with_ears(now, notch, false);
    }
    pub fn close_with_ears(&mut self, now: f64, notch: Option<Pose>, liquid_glass: bool) {
        let from = self.sample(now);
        let mut ears = EarAnim::default();
        *self = if let Some(pose) = notch {
            if !liquid_glass && pose.top_radius <= f64::EPSILON {
                ears.show(now);
            }
            Self {
                phase: Phase::Exit,
                from,
                to: Pose {
                    content: 0.,
                    offset: 0.,
                    ..pose
                },
                start: now,
                duration: 560.,
                delay: 0.,
                ears,
            }
        } else {
            Self {
                phase: Phase::Fade,
                from,
                to: Pose {
                    opacity: 0.,
                    ..from
                },
                start: now,
                duration: 120.,
                delay: 0.,
                ears,
            }
        }
    }
    pub fn reverse(&mut self, now: f64, height: f64) {
        let mut ears = self.ears;
        ears.hide(now);
        *self = Self {
            phase: Phase::Reverse,
            from: self.sample(now),
            to: Pose {
                height,
                ..Default::default()
            },
            start: now,
            duration: 560.,
            delay: 0.,
            ears,
        }
    }
    pub fn moving(&self, now: f64) -> bool {
        now < self.start + self.duration || self.ears.moving(now)
    }
    fn easing(&self, p: f64) -> f64 {
        match self.phase {
            Phase::Fade => p * p,
            Phase::Resize if self.from.height > self.to.height => {
                spline(p, (0.26, 0.82), (0.28, 1.))
            }
            Phase::Resize => reveal(p),
            _ => spline(p, (0.16, 1.), (0.3, 1.)),
        }
    }

    pub fn sample(&self, now: f64) -> Pose {
        if self.duration == 0. || now >= self.start + self.duration {
            return self.to;
        }
        let t = now - self.start;
        let p = progress(t, self.duration);
        let start_pose = self.from;
        let end_pose = self.to;
        let eased = self.easing(p);
        let content = |open, reverse, close| match self.phase {
            Phase::Enter => exponential(progress(t - self.delay, open), 6.),
            Phase::Reverse => exponential(progress(t, reverse), 6.),
            Phase::Exit => 1. - (1. - progress(t, close)).powi(3),
            _ => eased,
        };
        let bounds = |pose: Pose, radius| (pose.width, pose.height, radius);
        let shape =
            |a, b| crate::motion::liquid_bounds(bounds(start_pose, a), bounds(end_pose, b), eased);
        let (width, height, radius) = shape(start_pose.radius, end_pose.radius);
        Pose {
            width,
            height,
            radius,
            top_radius: shape(start_pose.top_radius, end_pose.top_radius).2,
            x: mix(start_pose.x, end_pose.x, eased),
            y: mix(start_pose.y, end_pose.y, eased),
            opacity: mix(start_pose.opacity, end_pose.opacity, eased),
            content: mix(
                start_pose.content,
                end_pose.content,
                content(300., 240., 170.),
            ),
            offset: mix(
                start_pose.offset,
                end_pose.offset,
                content(340., 280., 210.),
            ),
        }
    }
}
pub fn reveal(t: f64) -> f64 {
    spline(t, (0.22, 0.88), (0.28, 1.))
}
pub fn caret(blink_ms: f64, typing_ms: Option<f64>, reduced: bool) -> (f64, f64) {
    if reduced {
        return (1., 0.95);
    }
    let opacity = 0.575 + 0.425 * (blink_ms * std::f64::consts::PI / 520.).cos();
    let glow = match typing_ms {
        None => 0.95,
        Some(t) if t < 35. => 1. - 0.35 * (1. - progress(t, 35.)).powi(3),
        Some(t) => 0.65 + 0.35 * (1. - progress(t - 35., 105.)).powi(2),
    };
    (opacity, glow)
}
pub fn shake(ms: f64) -> f64 {
    const X: [f64; 6] = [0., -10., 8., -5., 2., 0.];
    let t = progress(ms, 320.) * 5.;
    let i = (pixel_bound(t) as usize).min(4);
    mix(X[i], X[i + 1], t - layout_count(i))
}
pub fn mode_pop(ms: f64) -> f64 {
    if ms <= 0. || ms >= 380. {
        return 1.;
    }
    if ms < 75. {
        mix(1., 0.85, progress(ms, 75.).powi(3))
    } else if ms < 210. {
        let p = 1. - (1. - progress(ms - 75., 135.)).powi(3);
        mix(0.85, 1.14, p)
    } else {
        let p = 1. - (1. - progress(ms - 210., 170.)).powi(4);
        mix(1.14, 1., p)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scalar {
    from: f64,
    target: f64,
    start: f64,
    duration: f64,
}
impl Scalar {
    pub const fn new(value: f64) -> Self {
        Self {
            from: value,
            target: value,
            start: 0.,
            duration: 0.,
        }
    }
    pub fn target(self) -> f64 {
        self.target
    }
    pub fn moving(self, now: f64) -> bool {
        self.duration > 0. && now < self.start + self.duration
    }
    pub fn value(self, now: f64) -> f64 {
        if !self.moving(now) {
            return self.target;
        }
        let p = progress(now - self.start, self.duration);
        mix(self.from, self.target, spline(p, (0.23, 1.), (0.32, 1.)))
    }
    pub fn value_quad(self, now: f64) -> f64 {
        if !self.moving(now) {
            return self.target;
        }
        let p = progress(now - self.start, self.duration);
        mix(self.from, self.target, 1. - (1. - p).powi(2))
    }
    pub fn value_cubic_in_out(self, now: f64) -> f64 {
        if !self.moving(now) {
            return self.target;
        }
        let p = progress(now - self.start, self.duration);
        mix(self.from, self.target, cubic_in_out(p))
    }
    pub fn set_cubic_in_out(&mut self, target: f64, now: f64, duration: f64) {
        if (self.target - target).abs() <= 1e-4 {
            return;
        }
        let current = self.value_cubic_in_out(now);
        self.from = current;
        self.target = target;
        self.start = now;
        self.duration = if duration > 0. && (current - target).abs() > 1e-4 {
            duration
        } else {
            0.
        };
    }
    pub fn set(&mut self, target: f64, now: f64, duration: f64) {
        if (self.target - target).abs() <= 1e-4 {
            return;
        }
        let current = self.value(now);
        self.from = current;
        self.target = target;
        self.start = now;
        self.duration = if duration > 0. && (current - target).abs() > 1e-4 {
            duration
        } else {
            0.
        };
    }
    pub fn set_quad(&mut self, target: f64, now: f64, duration: f64) {
        if (self.target - target).abs() <= 1e-4 {
            return;
        }
        let current = self.value_quad(now);
        self.from = current;
        self.target = target;
        self.start = now;
        self.duration = if duration > 0. && (current - target).abs() > 1e-4 {
            duration
        } else {
            0.
        };
    }
    pub fn snap(&mut self, value: f64) {
        *self = Self::new(value);
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Glide {
    pub y: Scalar,
    trailing_y: Scalar,
    pub height: Scalar,
    pub alpha: Scalar,
    pub pressed: Scalar,
}
impl Glide {
    pub fn snap_to(&mut self, rect: Option<(f64, f64)>) {
        if let Some((y, height)) = rect {
            self.y.snap(y);
            self.trailing_y.snap(y);
            self.height.snap(height);
            self.alpha.snap(1.);
        } else {
            self.alpha.snap(0.);
        }
        self.pressed.snap(0.);
    }
    pub fn track(&mut self, rect: Option<(f64, f64)>, now: f64, reduced: bool) {
        if reduced {
            self.snap_to(rect);
            return;
        }
        if let Some((y, height)) = rect {
            if self.alpha.value(now) > 0.01 {
                self.y.set(y, now, 145.);
                self.trailing_y.set_quad(y, now, 145.);
                self.height.set(height, now, 145.);
            } else {
                self.y.snap(y);
                self.trailing_y.snap(y);
                self.height.snap(height);
            }
            self.alpha.set(1., now, 100.);
        } else {
            self.alpha.set(0., now, 160.);
            self.pressed.set(0., now, 120.);
        }
    }
    pub fn span(&self, now: f64, radius: f64) -> (f64, f64, f64) {
        let y = self.y.value(now);
        let height = self.height.value(now);
        let lag = self.trailing_y.value_quad(now) - y;
        let stretch = crate::motion::rubber_band(lag, height.max(1.) * 0.25);
        (
            y + stretch.min(0.),
            height + stretch.abs(),
            radius + 0.25 * stretch.abs(),
        )
    }
    pub fn press(&mut self, down: bool, now: f64, duration: f64) {
        self.pressed.set(if down { 1. } else { 0. }, now, duration);
    }
    pub fn moving(&self, now: f64) -> bool {
        self.y.moving(now)
            || self.trailing_y.moving(now)
            || self.height.moving(now)
            || self.alpha.moving(now)
            || self.pressed.moving(now)
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Debug)]
struct ButtonState {
    id: usize,
    spring: crate::motion::ButtonSpring,
    hover: Scalar,
    press: Scalar,
}
#[derive(Default)]
pub struct ButtonPool {
    items: Vec<ButtonState>,
}
impl ButtonPool {
    pub fn update(
        &mut self,
        (hovered, pressed): (Option<usize>, Option<usize>),
        now: f64,
        reduced: bool,
    ) {
        for item in &mut self.items {
            Self::retarget(item, (hovered, pressed), now, reduced);
        }
        for id in [hovered, pressed].into_iter().flatten() {
            if !self.items.iter().any(|item| item.id == id) {
                let mut state = ButtonState {
                    id,
                    spring: crate::motion::ButtonSpring::default(),
                    hover: Scalar::default(),
                    press: Scalar::default(),
                };
                Self::retarget(&mut state, (hovered, pressed), now, reduced);
                self.items.push(state);
            }
        }
        self.prune(now);
    }
    fn retarget(
        item: &mut ButtonState,
        (hovered, pressed): (Option<usize>, Option<usize>),
        now: f64,
        reduced: bool,
    ) {
        let th = if hovered == Some(item.id) { 1. } else { 0. };
        let tp = if pressed == Some(item.id) { 1. } else { 0. };
        let h_ms = if reduced {
            0.
        } else if th > 0.5 {
            130.
        } else {
            160.
        };
        item.spring.set(th > 0., tp > 0., (now, reduced));
        item.hover.set(th, now, h_ms);
        item.press.set(tp, now, if reduced { 0. } else { 120. });
    }
    pub fn drag(&mut self, point: (f64, f64)) {
        for item in &mut self.items {
            item.spring.drag(point);
        }
    }

    pub fn transform(&self, id: usize, now: f64) -> crate::motion::ButtonTransform {
        self.items
            .iter()
            .find(|item| item.id == id)
            .map_or_else(Default::default, |item| item.spring.transform(now, 0.955))
    }

    pub fn sample(&self, id: usize, now: f64) -> (f64, f64) {
        self.items
            .iter()
            .find(|item| item.id == id)
            .map_or((0., 0.), |s| (s.hover.value(now), s.press.value(now)))
    }
    pub fn moving(&self, now: f64) -> bool {
        self.items.iter().any(|item| {
            item.spring.animating(now) || item.hover.moving(now) || item.press.moving(now)
        })
    }
    pub fn prune(&mut self, now: f64) {
        self.items.retain(|item| {
            item.spring.animating(now)
                || item.hover.moving(now)
                || item.press.moving(now)
                || item.hover.target() > 0.
                || item.press.target() > 0.
        });
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NavAnim {
    pub hover: Scalar,
    pub press: Scalar,
    pub spring: crate::motion::ButtonSpring,
    pub mark_w: Scalar,
    pub mark_a: Scalar,
}
impl Default for NavAnim {
    fn default() -> Self {
        Self {
            hover: Scalar::new(0.),
            press: Scalar::new(0.),
            spring: crate::motion::ButtonSpring::default(),
            mark_w: Scalar::new(4.),
            mark_a: Scalar::new(0.2),
        }
    }
}
impl NavAnim {
    pub fn update(&mut self, (selected, hover, pressed): (bool, bool, bool), now: f64, ms: f64) {
        let mark_w = if pressed {
            8.
        } else if selected {
            22.
        } else if hover {
            14.
        } else {
            4.
        };
        let mark_a = if selected {
            1.
        } else if hover {
            0.65
        } else {
            0.2
        };
        self.hover.set_quad(if hover { 1. } else { 0. }, now, ms);
        self.press.set_quad(if pressed { 1. } else { 0. }, now, ms);
        self.spring.set(hover, pressed, (now, ms <= 0.));
        self.mark_w.set_quad(mark_w, now, ms);
        self.mark_a.set_quad(mark_a, now, ms);
    }
    pub fn moving(&self, now: f64) -> bool {
        self.hover.moving(now)
            || self.press.moving(now)
            || self.spring.animating(now)
            || self.mark_w.moving(now)
            || self.mark_a.moving(now)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ChipAnim {
    pub hover: Scalar,
    pub press: Scalar,
    pub spring: crate::motion::ButtonSpring,
    pub lift: Scalar,
}
impl Default for ChipAnim {
    fn default() -> Self {
        Self {
            hover: Scalar::new(0.),
            press: Scalar::new(0.),
            spring: crate::motion::ButtonSpring::default(),
            lift: Scalar::new(0.),
        }
    }
}
impl ChipAnim {
    pub fn update(&mut self, (hover, pressed): (bool, bool), now: f64, reduced: bool) {
        let ms = if reduced { 0. } else { 180. };
        self.spring.set(hover, pressed, (now, reduced));
        let lift = if !reduced && hover && !pressed {
            -2.
        } else {
            0.
        };
        self.hover
            .set(if hover && !pressed { 1. } else { 0. }, now, ms);
        self.press.set(if pressed { 1. } else { 0. }, now, ms);
        self.lift.set(lift, now, ms);
    }
    pub fn moving(&self, now: f64) -> bool {
        self.hover.moving(now)
            || self.press.moving(now)
            || self.spring.animating(now)
            || self.lift.moving(now)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct StopAnim {
    pub hover: Scalar,
    pub press: Scalar,
    pub spring: crate::motion::ButtonSpring,
}
impl Default for StopAnim {
    fn default() -> Self {
        Self {
            hover: Scalar::new(0.),
            press: Scalar::new(0.),
            spring: crate::motion::ButtonSpring::default(),
        }
    }
}
impl StopAnim {
    pub fn update(&mut self, (hover, pressed): (bool, bool), now: f64, reduced: bool) {
        let ms = if reduced { 0. } else { 160. };
        self.spring.set(hover, pressed, (now, reduced));
        self.hover
            .set(if hover && !pressed { 1. } else { 0. }, now, ms);
        self.press.set(if pressed { 1. } else { 0. }, now, ms);
    }
    pub fn moving(&self, now: f64) -> bool {
        self.hover.moving(now) || self.press.moving(now) || self.spring.animating(now)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transcript_animates_grow_and_shrink_smoothly_in_live_mode() {
        let mut motion = Motion::open(0., 66., None, false);
        motion.resize_content(600., 368., true);
        assert!(motion.moving(620.) && (motion.duration - 310.).abs() < 1e-9);
        let resizing = motion.sample(650.);
        assert!(resizing.radius > motion.to.radius);
        assert_eq!(resizing.top_radius, resizing.radius);
        motion.resize_content(1200., 426., true);
        assert!(motion.moving(1250.) && (motion.duration - 310.).abs() < 1e-9);
        assert_eq!(motion.sample(1510.).height, 426.);
        motion.resize_content(1600., 300., true);
        assert!(motion.moving(1650.) && (motion.duration - 280.).abs() < 1e-9);
        motion.resize_content(2000., 66., false);
        assert!(motion.moving(2020.) && (motion.duration - 240.).abs() < 1e-9);
    }

    #[test]
    fn ears_and_ai_glow_follow_wpf_delays_and_easings() {
        let notch = Pose {
            width: 206.,
            height: 32.,
            top_radius: 0.,
            radius: 10.,
            ..Default::default()
        };
        let mut m = Motion::open(0., 66., Some(notch), false);
        m.close_with_ears(600., Some(notch), false);
        assert_eq!(m.ears.value(860.), 0.);
        assert!(m.ears.value(990.) > 0.4 && m.ears.value(990.) < 0.6);
        assert_eq!(m.ears.value(1120.), 1.);
        m.reverse(990., 66.);
        assert!(m.ears.value(1090.) > 0. && m.ears.value(1090.) < 0.5);
        assert_eq!(m.ears.value(1190.), 0.);
        let mut glow = AiGlowAnim::default();
        glow.set((true, false), 100.);
        assert!(glow.value(290.) > 0.4 && glow.value(290.) < 0.5);
        assert_eq!(glow.value(480.), 0.5);
        glow.set((false, false), 500.);
        assert!(glow.value(610.) > 0.4 && glow.value(610.) < 0.5);
        assert_eq!(glow.value(720.), 0.);
        assert!(back_out_022(0.75) > 1.0 && (back_out_022(1.0) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn caret_burst_and_blink_have_independent_clocks() {
        assert_eq!(caret(0., None, false), (1., 0.95));
        assert_eq!(caret(0., Some(35.), false), (1., 1.));
        assert_eq!(caret(0., Some(140.), false), (1., 0.65));
        assert!((caret(520., None, false).0 - 0.15).abs() < 1e-10);
        assert_eq!(caret(520., Some(35.), true), (1., 0.95));
    }
    #[test]
    fn continuous_reversal_at_every_frame() {
        let notch = Pose {
            width: 206.,
            height: 32.,
            y: -102.,
            ..Default::default()
        };
        for frame in 0..35 {
            let mut m = Motion::open(0., 66., Some(notch), true);
            m.close(600., Some(notch));
            let t = 600. + frame as f64 * 1000. / 60.;
            let last = m.sample(t);
            m.reverse(t, 66.);
            let next = m.sample(t);
            assert_eq!(
                (last.width, last.y, last.content),
                (next.width, next.y, next.content)
            );
            assert_eq!(m.sample(t + 560.).width, 720.);
        }
    }

    #[test]
    fn glide_reversal_keeps_both_edges_continuous_and_reduced_motion_snaps() {
        let mut glide = Glide::default();
        glide.snap_to(Some((0., 54.)));
        glide.track(Some((116., 54.)), 0., false);
        let before = glide.span(45., 8.);
        glide.track(Some((0., 54.)), 45., false);
        assert_eq!(glide.span(45., 8.), before);
        glide.track(Some((0., 54.)), 55., true);
        assert_eq!(glide.span(55., 8.), (0., 54., 8.));
        assert!(!glide.moving(55.));
    }

    #[test]
    fn scalar_and_glide_progress_smoothly_and_settle_to_idle() {
        let mut glide = Glide::default();
        assert!(!glide.moving(0.) && glide.alpha.value(0.) == 0.);
        glide.track(Some((0., 54.)), 10., false);
        assert!(glide.moving(50.) && glide.alpha.value(50.) > 0. && glide.alpha.value(50.) < 1.);
        assert!(!glide.moving(110.) && (glide.alpha.value(110.) - 1.).abs() < 1e-9);
        glide.track(Some((116., 54.)), 120., false);
        let mid = glide.y.value(180.);
        assert!(glide.moving(180.) && mid > 0. && mid < 116.);
        let (top, height, radius) = glide.span(180., 8.);
        assert!(top < mid && height > 54. && radius > 8.);
        assert_eq!(glide.span(270., 8.), (116., 54., 8.));
        assert!(!glide.moving(270.) && (glide.y.value(270.) - 116.).abs() < 1e-9);
        glide.track(None, 300., false);
        assert!(glide.moving(380.) && glide.alpha.value(380.) > 0.);
        assert!(!glide.moving(470.) && glide.alpha.value(470.) == 0.);
    }

    #[test]
    fn nav_chip_stop_and_pool_match_wpf_targets_and_settle() {
        let mut nav = NavAnim::default();
        nav.update((false, true, false), 0., 130.);
        assert!(nav.moving(65.) && nav.mark_w.value_quad(65.) > 4.);
        assert!(!nav.moving(170.) && (nav.mark_w.value_quad(130.) - 14.).abs() < 1e-9);
        nav.update((true, false, true), 130., 130.);
        assert!(!nav.moving(350.) && (nav.mark_w.value_quad(260.) - 8.).abs() < 1e-9);
        let mut chip = ChipAnim::default();
        chip.update((true, false), 0., false);
        assert!(chip.moving(90.) && chip.lift.value(90.) < 0.);
        assert!(
            !chip.moving(180.)
                && (chip.spring.scale_with_lift(180., 0.985, 0.015) - 1.015).abs() < 1e-9
        );
        let mut stop = StopAnim::default();
        stop.update((true, true), 0., false);
        assert!(!stop.moving(220.) && (stop.spring.scale(220., 0.97) - 0.97).abs() < 1e-9);
        let mut pool = ButtonPool::default();
        pool.update((Some(3), None), 0., false);
        assert!(pool.moving(60.) && pool.sample(3, 60.).0 > 0.);
        pool.update((None, None), 130., false);
        assert!(!pool.moving(300.));
        pool.prune(300.);
        assert_eq!(pool.sample(3, 300.), (0., 0.));
        pool.update((Some(3), Some(3)), 310., false);
        pool.drag((0., 0.));
        pool.drag((20., 0.));
        assert!(pool.transform(3, 400.).offset.0 > 0.);
        pool.update((None, None), 400., false);
        assert!(pool.moving(580.));
        pool.prune(620.);
        assert_eq!(pool.transform(3, 620.), Default::default());
        assert!(mode_pop(75.) < 0.9 && mode_pop(210.) > 1.1 && mode_pop(380.) == 1.);
    }
}
