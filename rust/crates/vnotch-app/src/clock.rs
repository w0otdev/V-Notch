//! Geometry and paint order from Controls/AnalogClock.cs.

use image::RgbaImage;
use vnotch_core::VnCoreError;
use vnotch_core::foundation::controls::{
    ClockTickSegment, analog_clock_calculate_face_radius, analog_clock_compute_hand_angles,
    analog_clock_compute_ticks,
};
use windows_sys::Win32::Foundation::SYSTEMTIME;

use super::canvas::pixel_bound;
use super::render::byte;

pub const ACCENT: [u8; 3] = [0xe0, 0x23, 0x1f];
const WHITE: [u8; 3] = [255; 3];
const MINOR: [u8; 3] = [0x6e, 0x6e, 0x73];

type Point = (f64, f64);
type Pen = (f64, [u8; 3]);

pub struct ClockFace {
    pub radius: f64,
    show_date: bool,
    ticks: [ClockTickSegment; 60],
}

impl ClockFace {
    pub fn new(size: f64, show_date: bool) -> Result<Self, VnCoreError> {
        let radius = analog_clock_calculate_face_radius(size, size, 4.0);
        let mut ticks = [ClockTickSegment::default(); 60];
        analog_clock_compute_ticks(0.0, 0.0, radius, &mut ticks)?;
        Ok(Self {
            radius,
            show_date,
            ticks,
        })
    }

    pub fn paint(&self, canvas: &mut ClockCanvas<'_>, time: &SYSTEMTIME) {
        self.dial(canvas);
        self.hands(canvas, time);
    }

    pub fn dial(&self, canvas: &mut ClockCanvas<'_>) {
        for tick in &self.ticks {
            let pen = if tick.is_major {
                (1.4, WHITE)
            } else {
                (1.0, MINOR)
            };
            canvas.stroke((tick.x1, tick.y1), (tick.x2, tick.y2), pen);
        }
        let r = self.radius;
        for hour in 0..12 {
            if !self.show_date || hour != 3 {
                canvas.marker(
                    f64::from(hour) * 30.0,
                    (r * 0.61, r * 0.79),
                    (r * 0.075, WHITE),
                );
            }
        }
    }

    pub fn hands(&self, canvas: &mut ClockCanvas<'_>, time: &SYSTEMTIME) {
        let r = self.radius;
        let (hour, minute, second) = analog_clock_compute_hand_angles(
            time.wHour.into(),
            time.wMinute.into(),
            time.wSecond.into(),
            time.wMilliseconds.into(),
        );
        canvas.marker(hour, (-r * 0.11, r * 0.52), (r * 0.085, WHITE));
        canvas.marker(minute, (-r * 0.13, r * 0.74), (r * 0.065, WHITE));
        canvas.marker(
            second,
            (-r * 0.22, r * 0.82),
            ((r * 0.022).max(1.2), ACCENT),
        );
        let diameter = 2.0 * (r * 0.06).max(2.5);
        canvas.stroke((0.0, 0.0), (0.0, 0.0), (diameter, ACCENT));
        canvas.stroke((0.0, 0.0), (0.0, 0.0), (diameter * 0.42, [10; 3]));
    }
}

#[derive(Clone, Copy, Default)]
pub struct Clip {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Clip {
    pub fn contains(self, x: u32, y: u32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }
}

pub struct ClockCanvas<'a> {
    pub image: &'a mut RgbaImage,
    pub clip: Clip,
    pub center: Point,
    pub scale: f64,
    pub opacity: f64,
}

impl ClockCanvas<'_> {
    // WPF rounded rectangles include their end caps within the requested length.
    fn marker(&mut self, degrees: f64, (start, end): (f64, f64), pen: Pen) {
        let width = pen.0;
        let (sin, cos) = degrees.to_radians().sin_cos();
        let point = |r: f64| (r * sin, -r * cos);
        self.stroke(point(start + width / 2.0), point(end - width / 2.0), pen);
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Saturating casts clip the lower pixel limits to zero, upper limits are bounded by image size"
    )]
    pub fn stroke(&mut self, start: Point, end: Point, (width, ink): Pen) {
        let x = self.center.0 + start.0 * self.scale;
        let y = self.center.1 + start.1 * self.scale;
        let dx = (end.0 - start.0) * self.scale;
        let dy = (end.1 - start.1) * self.scale;
        let length_sq = dx * dx + dy * dy;
        let extent = f64::midpoint(width * self.scale, 1.0);
        let x_min = (x.min(x + dx) - extent) as u32;
        let x_max = ((x.max(x + dx) + extent).ceil() as u32).min(self.image.width());
        let y_min = (y.min(y + dy) - extent) as u32;
        let y_max = ((y.max(y + dy) + extent).ceil() as u32).min(self.image.height());
        for row in y_min.max(self.clip.top)..y_max.min(self.clip.bottom) {
            let py = f64::from(row) + 0.5 - y;
            for col in x_min.max(self.clip.left)..x_max.min(self.clip.right) {
                let px = f64::from(col) + 0.5 - x;
                let t = ((px * dx + py * dy) / length_sq.max(f64::EPSILON)).clamp(0.0, 1.0);
                let distance = ((px - t * dx).powi(2) + (py - t * dy).powi(2)).sqrt();
                let coverage = (extent - distance).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend_over((col, row), ink, coverage);
                }
            }
        }
    }

    fn blend_over(&mut self, (col, row): (u32, u32), ink: [u8; 3], coverage: f64) {
        let alpha = (coverage * self.opacity).clamp(0.0, 1.0);
        if alpha <= 0.0 || !self.clip.contains(col, row) {
            return;
        }
        let pixel = self.image.get_pixel_mut(col, row);
        for (channel, color) in ink.into_iter().enumerate() {
            let background = f64::from(pixel[channel]);
            pixel[channel] = byte(background + (f64::from(color) - background) * alpha);
        }
    }

    fn pixel_ranges(&self, min: Point, max: Point) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
        let x0 = pixel_bound((self.center.0 + min.0 * self.scale).floor());
        let x1 = pixel_bound((self.center.0 + max.0 * self.scale).ceil()).min(self.image.width());
        let y0 = pixel_bound((self.center.1 + min.1 * self.scale).floor());
        let y1 = pixel_bound((self.center.1 + max.1 * self.scale).ceil()).min(self.image.height());
        (
            x0.max(self.clip.left)..x1.min(self.clip.right),
            y0.max(self.clip.top)..y1.min(self.clip.bottom),
        )
    }

    pub fn stroke_over(&mut self, start: Point, end: Point, (width, ink): Pen) {
        let pad = width * 0.5 + 1.0 / self.scale.max(f64::EPSILON);
        let min = (start.0.min(end.0) - pad, start.1.min(end.1) - pad);
        let max = (start.0.max(end.0) + pad, start.1.max(end.1) + pad);
        let (cols, rows) = self.pixel_ranges(min, max);
        for row in rows {
            let py = (f64::from(row) + 0.5 - self.center.1) / self.scale;
            for col in cols.clone() {
                let px = (f64::from(col) + 0.5 - self.center.0) / self.scale;
                let dist = segment_distance((px, py), start, end);
                let cov = (0.5 + (width * 0.5 - dist) * self.scale).clamp(0.0, 1.0);
                self.blend_over((col, row), ink, cov);
            }
        }
    }

    pub fn fill_rounded_polygon(&mut self, points: &[Point], radius: f64, ink: [u8; 3]) {
        if points.len() < 3 || self.opacity <= 0.0 {
            return;
        }
        let pad = radius.max(0.0) + 1.0 / self.scale.max(f64::EPSILON);
        let (min, max) = polygon_bounds(points, pad);
        let (cols, rows) = self.pixel_ranges(min, max);
        for row in rows {
            let py = (f64::from(row) + 0.5 - self.center.1) / self.scale;
            for col in cols.clone() {
                let px = (f64::from(col) + 0.5 - self.center.0) / self.scale;
                let dist = polygon_signed_distance(points, (px, py)) - radius;
                let cov = (0.5 - dist * self.scale).clamp(0.0, 1.0);
                self.blend_over((col, row), ink, cov);
            }
        }
    }

    pub fn stroke_arc(&mut self, radius: f64, angles_deg: (f64, f64), pen: Pen) {
        self.stroke_arc_scaled((radius, (1.0, 1.0)), angles_deg, pen);
    }

    pub fn stroke_arc_scaled(
        &mut self,
        (radius, (sx, sy)): (f64, (f64, f64)),
        (start_deg, sweep_deg): (f64, f64),
        (width, ink): Pen,
    ) {
        if self.opacity <= 0.0 || sx.abs() <= f64::EPSILON || sy.abs() <= f64::EPSILON {
            return;
        }
        let pad = radius + width * 0.5 + 1.0 / self.scale.max(f64::EPSILON);
        let (rx, ry) = (pad * sx.abs(), pad * sy.abs());
        let (cols, rows) = self.pixel_ranges((-rx, -ry), (rx, ry));
        let angles = (start_deg.to_radians(), sweep_deg.to_radians());
        let metric = self.scale * sx.abs().min(sy.abs());
        for row in rows {
            let py = (f64::from(row) + 0.5 - self.center.1) / (self.scale * sy);
            for col in cols.clone() {
                let px = (f64::from(col) + 0.5 - self.center.0) / (self.scale * sx);
                let dist = arc_distance((px, py), radius, angles);
                let cov = (0.5 + (width * 0.5 - dist) * metric).clamp(0.0, 1.0);
                self.blend_over((col, row), ink, cov);
            }
        }
    }

    pub fn fill_circle_glow(&mut self, center: Point, (inner, outer): (f64, f64), ink: [u8; 3]) {
        if self.opacity <= 0.0 || outer <= inner {
            return;
        }
        let min = (center.0 - outer, center.1 - outer);
        let max = (center.0 + outer, center.1 + outer);
        let (cols, rows) = self.pixel_ranges(min, max);
        let span = (outer - inner).max(f64::EPSILON);
        for row in rows {
            let py = (f64::from(row) + 0.5 - self.center.1) / self.scale - center.1;
            for col in cols.clone() {
                let px = (f64::from(col) + 0.5 - self.center.0) / self.scale - center.0;
                let dist = px.hypot(py);
                if dist < outer {
                    let t = (1.0 - ((dist - inner).max(0.0) / span)).clamp(0.0, 1.0);
                    self.blend_over((col, row), ink, t * t);
                }
            }
        }
    }
}

fn segment_distance((px, py): Point, a: Point, b: Point) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq <= f64::EPSILON {
        0.0
    } else {
        (((px - a.0) * dx + (py - a.1) * dy) / len_sq).clamp(0.0, 1.0)
    };
    (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
}

fn polygon_bounds(points: &[Point], pad: f64) -> (Point, Point) {
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for &(x, y) in points {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    ((min_x - pad, min_y - pad), (max_x + pad, max_y + pad))
}

fn polygon_signed_distance(points: &[Point], (px, py): Point) -> f64 {
    let mut min_d = f64::INFINITY;
    let mut inside = false;
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        min_d = min_d.min(segment_distance((px, py), a, b));
        if (a.1 > py) != (b.1 > py) && px < a.0 + (py - a.1) * (b.0 - a.0) / (b.1 - a.1) {
            inside = !inside;
        }
    }
    if inside { -min_d } else { min_d }
}

fn arc_distance((px, py): Point, radius: f64, (start, sweep): (f64, f64)) -> f64 {
    let (s, span) = if sweep < 0.0 {
        (start + sweep, -sweep)
    } else {
        (start, sweep)
    };
    let angle = (py.atan2(px) - s).rem_euclid(std::f64::consts::TAU);
    if angle <= span {
        (px.hypot(py) - radius).abs()
    } else {
        let p0 = (radius * s.cos(), radius * s.sin());
        let p1 = (radius * (s + span).cos(), radius * (s + span).sin());
        (px - p0.0)
            .hypot(py - p0.1)
            .min((px - p1.0).hypot(py - p1.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdf_polygon_and_arc_produce_smooth_antialiased_edges() {
        let mut image = RgbaImage::from_pixel(48, 48, image::Rgba([0, 0, 0, 255]));
        let mut canvas = ClockCanvas {
            image: &mut image,
            clip: Clip {
                left: 0,
                top: 0,
                right: 48,
                bottom: 48,
            },
            center: (24.0, 24.0),
            scale: 1.5,
            opacity: 1.0,
        };
        let horn = [
            (-6.0, -2.5),
            (-2.5, -2.5),
            (2.5, -6.5),
            (2.5, 6.5),
            (-2.5, 2.5),
            (-6.0, 2.5),
        ];
        canvas.fill_rounded_polygon(&horn, 0.7, WHITE);
        canvas.stroke_arc_scaled((5.0, (1.0, 1.0)), (-45.0, 90.0), (1.8, WHITE));
        let solid = image.pixels().filter(|p| p[0] == 255).count();
        let edges = image.pixels().filter(|p| (1..255).contains(&p[0])).count();
        assert!(solid > 80 && edges > 20);
    }

    #[test]
    fn stroke_with_zero_opacity_leaves_non_black_backdrop_untouched() {
        let backdrop = image::Rgba([90, 130, 170, 255]);
        let mut image = RgbaImage::from_pixel(24, 24, backdrop);
        let mut canvas = ClockCanvas {
            image: &mut image,
            clip: Clip {
                left: 0,
                top: 0,
                right: 24,
                bottom: 24,
            },
            center: (12.0, 12.0),
            scale: 1.0,
            opacity: 0.0,
        };
        canvas.stroke((-6.0, 0.0), (6.0, 0.0), (3.0, WHITE));
        assert!(canvas.image.pixels().all(|&p| p == backdrop));
        canvas.opacity = 0.5;
        canvas.stroke((-6.0, 0.0), (6.0, 0.0), (3.0, WHITE));
        let mid = image.get_pixel(12, 12).0;
        assert!(mid[0] > backdrop[0] && mid[1] > backdrop[1] && mid[2] > backdrop[2]);
    }
}
