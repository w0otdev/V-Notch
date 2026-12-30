use super::WIDTH;
use super::sampling::{ArtworkColumn, ArtworkRow};
use crate::canvas::Target;
use crate::clock::Clip;
use crate::motion::Frame;
use image::RgbaImage;
use vnotch_core::platform::NotchView;

pub(super) fn clip_from_ranges(columns: std::ops::Range<u32>, rows: std::ops::Range<u32>) -> Clip {
    Clip {
        left: columns.start,
        top: rows.start,
        right: columns.end,
        bottom: rows.end,
    }
}

pub(super) fn intersect_clip(a: Clip, b: Clip) -> Clip {
    Clip {
        left: a.left.max(b.left),
        right: a.right.min(b.right),
        top: a.top.max(b.top),
        bottom: a.bottom.min(b.bottom),
    }
}

pub(super) fn union_dirty(a: Clip, b: Clip) -> Clip {
    if a.left >= a.right || a.top >= a.bottom {
        return b;
    }
    if b.left >= b.right || b.top >= b.bottom {
        return a;
    }
    Clip {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

impl Frame {
    pub(super) fn status_transform(&self) -> (f64, f64, f64) {
        if self.page == NotchView::AiUsage {
            (self.usage_alpha, self.usage_x - 1.0, 1.0)
        } else {
            (1.0 - self.tray_alpha, 0.0, 0.0)
        }
    }

    pub(super) fn status_items(&self) -> [(u32, f64, f64); 4] {
        let mut items = [
            (11, self.status_y, self.nav_alpha),
            (12, self.status_y, self.nav_alpha),
            (13, self.network_y, self.network_alpha),
            (14, self.status_y, self.display_alpha),
        ];
        if let Some(raised) = self.controls.raised.filter(|&i| i < 4) {
            items[raised..].rotate_left(1);
        }
        items
    }

    pub(super) fn transform_media(
        &mut self,
        mut top: f64,
        mut scale: f64,
        island: bool,
    ) -> (f64, f64) {
        self.content_y += self.media_y;
        if self.media_scale_delta != 0.0 {
            let zoom = 1.0 + self.media_scale_delta;
            let center = f64::from(WIDTH) * 0.5;
            self.media_x = (center + self.media_x) / zoom - center;
            let pivot = top + if island { 74.0 } else { 70.5 };
            top += pivot * (1.0 / zoom - 1.0);
            scale *= zoom;
        }
        (top, scale)
    }

    pub(super) fn is_settled_compact(&self) -> bool {
        self.page == NotchView::Compact
            && !self.morphing
            && self.completion_ms.is_none()
            && self.content_alpha <= 0.0
            && self.timer_alpha <= 0.0
            && self.notes_alpha <= 0.0
            && self.mixer_alpha <= 0.0
            && self.tray_alpha <= 0.0
            && self.camera_alpha <= 0.0
            && self.usage_alpha <= 0.0
            && self.aux_collapse_delta.abs() <= 1e-6
            && self.aux_collapse_y.abs() <= 1e-6
    }

    pub(super) fn bounce_axes(&self) -> Option<(f64, f64)> {
        let base = self
            .device
            .map(|pose| (pose.sx, pose.sy))
            .or_else(|| self.peek.map(|pose| pose.axes))
            .or_else(|| {
                self.volume
                    .map(|pose| pose.shell_scale)
                    .filter(|&(sx, sy)| (sx - 1.0).abs() > 1e-6 || (sy - 1.0).abs() > 1e-6)
            })
            .or_else(|| {
                (self.compact_hover_dx.abs() > 1e-6).then_some((1.0 + self.compact_hover_dx, 1.0))
            });
        if self.shell_bounce_delta.abs() > 1e-6 {
            let s = 1.0 + self.shell_bounce_delta;
            let (bx, by) = base.unwrap_or((1.0, 1.0));
            Some((bx * s, by * s))
        } else {
            base
        }
    }

    pub(super) fn shadow_offset(&self, scale: f64) -> f64 {
        if self
            .music
            .is_some_and(crate::compact_music::Pose::transformed)
            || self
                .bounce_axes()
                .is_some_and(|(_, sy)| (sy - 1.0).abs() > f64::EPSILON)
        {
            1.0 / scale
        } else {
            0.0
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct CoverBounds {
    pub(super) center: (f64, f64),
    pub(super) half: f64,
    pub(super) radius: f64,
    pub(super) axes: (f64, f64),
}

impl CoverBounds {
    pub(super) fn compact(
        frame: &Frame,
        top: f64,
        geom: crate::compact_music::CompactGeometry,
    ) -> Self {
        let left = (f64::from(WIDTH) - frame.width) * 0.5;
        Self {
            center: (left + geom.cover_center.0, top + geom.cover_center.1),
            half: 11.0,
            radius: frame.compact_hover.cover_radius,
            axes: geom.axes,
        }
    }

    pub(super) fn paint_rows(
        self,
        mut target: Target<'_>,
        (image, w, h): (&RgbaImage, f64, f64),
        samples: &[ArtworkColumn],
    ) {
        let (sx, sy) = self.axes;
        let cy = target.origin.1;
        for row in target.clip.top..target.clip.bottom {
            let dy = ((f64::from(row) + 0.5) / target.scale - cy) / sy;
            let img_y = (0.5 + (h * 0.5 - dy.abs()) * sy * target.scale).clamp(0.0, 1.0);
            let Some(line) = (img_y > 0.0)
                .then(|| ArtworkRow::clamped(image, 0.5 + dy / h))
                .flatten()
            else {
                continue;
            };
            let y2 = (dy.abs() - self.half + self.radius).max(0.0).powi(2);
            line.paint_cover(
                (&mut target, samples),
                (sx, w, self.radius),
                (row, y2, img_y),
            );
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Viewport {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) scale: f64,
    pub(super) active_clip: Option<Clip>,
    pub(super) island: bool,
}

impl Viewport {
    pub(super) fn from_renderer(renderer: &super::Renderer) -> Self {
        Self {
            width: renderer.surface.width(),
            height: renderer.surface.height(),
            scale: renderer.scale,
            active_clip: renderer.active_clip,
            island: renderer.island,
        }
    }

    pub(super) fn for_patch(self, patch: &RgbaImage) -> Self {
        Self {
            width: patch.width(),
            height: patch.height(),
            active_clip: None,
            ..self
        }
    }

    pub(super) fn island_t(&self, frame: &Frame) -> f64 {
        frame.island_morph.unwrap_or_else(|| f64::from(self.island))
    }

    pub(super) fn shell_top(&self, frame: &Frame) -> f64 {
        8.0 * self.island_t(frame)
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Float-to-u32 saturates negative bounds and the upper bound is clipped to the bitmap"
    )]
    pub(super) fn rows(&self, from: f64, to: f64) -> std::ops::Range<u32> {
        let mut start = (from * self.scale) as u32;
        let mut end = ((to * self.scale).ceil() as u32).min(self.height);
        if let Some(clip) = self.active_clip {
            start = start.max(clip.top);
            end = end.min(clip.bottom);
        }
        start.min(end)..end
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Float-to-u32 saturates negative bounds and the upper bound is clipped to the bitmap"
    )]
    pub(super) fn columns(&self, from: f64, to: f64) -> std::ops::Range<u32> {
        let mut start = (from * self.scale) as u32;
        let mut end = ((to * self.scale).ceil() as u32).min(self.width);
        if let Some(clip) = self.active_clip {
            start = start.max(clip.left);
            end = end.min(clip.right);
        }
        start.min(end)..end
    }

    pub(super) fn clip(&self, x: f64, y: f64, (w, h): (f64, f64)) -> Clip {
        let columns = self.columns(x, x + w);
        let rows = self.rows(y, y + h);
        clip_from_ranges(columns, rows)
    }

    pub(super) fn shell_clip_bounds(&self, frame: &Frame, top: f64) -> Clip {
        let center = f64::from(WIDTH) * 0.5;
        let (half, bottom_pad) = (frame.width * 0.5 + 31.0, 24.0);
        let columns = self.columns(center - half, center + half);
        let rows = self.rows(0.0, top + frame.height + bottom_pad);
        clip_from_ranges(columns, rows)
    }

    pub(super) fn scaled_panels_clip(&self, frame: &Frame, top: f64) -> Clip {
        let mut min_dx = 0.0_f64;
        let mut max_dx = 0.0_f64;
        for (active, dx) in [
            (
                frame.timer_alpha > 0.0 || frame.completion_ms.is_some(),
                frame.timer_x,
            ),
            (frame.notes_alpha > 0.0, frame.notes_x),
            (frame.mixer_alpha > 0.0, frame.mixer_x),
            (frame.tray_alpha > 0.0, frame.tray_x),
            (frame.camera_alpha > 0.0, frame.camera_x),
            (frame.usage_alpha > 0.0, frame.usage_x),
        ] {
            if active {
                min_dx = min_dx.min(dx);
                max_dx = max_dx.max(dx);
            }
        }
        let max_w = frame.width.max(488.0);
        let half = max_w * 0.5 + 2.0;
        let center = f64::from(WIDTH) * 0.5;
        let cols = self.columns(center - half + min_dx, center + half + max_dx);
        let rows = self.rows(0.0, top.max(8.0) + frame.height + 2.0);
        clip_from_ranges(cols, rows)
    }

    pub(super) fn media_clip(&self, frame: &Frame, top: f64) -> Clip {
        let margin = if self.island { 1.0 } else { 11.0 };
        let width = frame.width + margin * 2.0;
        let columns = self.columns(
            (f64::from(WIDTH) - width) * 0.5,
            f64::midpoint(f64::from(WIDTH), width),
        );
        let rows = self.rows(top - 1.0, top + frame.height + 2.0);
        clip_from_ranges(columns, rows)
    }

    pub(super) fn blurred_cover_clip(
        &self,
        frame: &Frame,
        (bounds, shell_clip): (CoverBounds, Clip),
        radii: [i32; 3],
    ) -> Clip {
        let pad = f64::from(radii[0] + radii[1] + radii[2]) / self.scale + 2.0;
        let scale = frame.music.map_or(1.0, |p| p.cover_scale) * frame.compact_hover.cover_scale;
        let (hw, hh) = (
            bounds.half * scale * bounds.axes.0 + pad,
            bounds.half * scale * bounds.axes.1 + pad,
        );
        let area = self.clip(
            bounds.center.0 - hw,
            bounds.center.1 - hh,
            (hw * 2.0, hh * 2.0),
        );
        intersect_clip(area, shell_clip)
    }
}

pub(super) struct BackdropMask {
    pub(super) rect: [f64; 4],
    pub(super) center: (f64, f64),
    pub(super) radius: f64,
    pub(super) stops: [f64; 3],
}

impl BackdropMask {
    pub(super) fn media(frame: &Frame, top: f64, content_width: f64, island: bool) -> [Self; 2] {
        let left = (f64::from(WIDTH) - content_width) * 0.5 + frame.media_x + 8.0;
        let middle = top + frame.content_y + if island { 82.0 } else { 78.5 };
        let width = frame.width.max(480.0) * (2.0 / 3.0);
        let height = (frame.height * 1.24).clamp(140.0, 220.0);
        [
            Self {
                rect: [left - 40.0, middle - 11.0, width, height],
                center: (0.30, 0.56),
                radius: 0.52,
                stops: [255.0, 153.0, 68.0],
            },
            Self {
                rect: [left - 16.0, middle - 2.0, width * 0.84, height * 0.82],
                center: (0.22, 0.36),
                radius: 0.46,
                stops: [221.0, 119.0, 51.0],
            },
        ]
    }

    pub(super) fn opacity(&self, distance: f64) -> f64 {
        Self::gradient(self.stops, distance)
    }

    pub(super) fn gradient([inner, middle, outer]: [f64; 3], distance: f64) -> f64 {
        if distance <= 0.35 {
            inner + (middle - inner) * distance / 0.35
        } else if distance <= 0.65 {
            middle + (outer - middle) * (distance - 0.35) / 0.30
        } else {
            outer * (0.95 - distance) / 0.30
        }
    }
}
