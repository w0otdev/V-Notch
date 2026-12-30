use super::byte;
use super::layers::{blur_rgba_layer, composite_over, fill_layer_alpha};
use super::scratch::RenderScratch;
use super::tiles::TilePainter;
use super::viewport::Viewport;
use crate::media::{MediaPalette, TRACK_WIDTH};
use image::{Rgba, RgbaImage};

pub(super) struct TransportPainter<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    scratch: &'a mut RenderScratch,
    glass: bool,
}

impl<'a> TransportPainter<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            glass: renderer.style.glass_enabled(renderer.glass.as_ref()),
            surface: &mut renderer.surface,
            scratch: &mut renderer.scratch,
        }
    }

    pub(super) fn progress_bar(
        &mut self,
        (start, bar_y): (f64, f64),
        (opacity, fraction): (f64, f64),
        pose: &crate::media::TransportPose,
    ) {
        let radius = 2.0 + 3.0 * pose.seek_hover;
        let pad = TRACK_WIDTH * 0.02 * pose.seek_hover;
        let bar_start = start - pad;
        let bar_end = start + TRACK_WIDTH + pad;
        let length = (bar_end - bar_start) * fraction;
        let scale = self.viewport.scale;
        let glass = self.glass;
        for row in self
            .viewport
            .rows(bar_y - radius - 1.0, bar_y + radius + 1.0)
        {
            let dy = (f64::from(row) + 0.5) / scale - bar_y;
            for column in self.viewport.columns(bar_start - 1.0, bar_end + 1.0) {
                let x = (f64::from(column) + 0.5) / scale;
                let dx = x - x.clamp(bar_start + radius, bar_end - radius);
                let cov = (0.5 + (radius - (dx * dx + dy * dy).sqrt()) * scale).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                paint_progress_sample(
                    self.surface.get_pixel_mut(column, row),
                    (x - bar_start, length, scale),
                    (cov * opacity, glass),
                    pose,
                );
            }
        }
    }

    pub(super) fn controls(
        &mut self,
        (start, y): (f64, f64),
        (opacity, playing, blur_effects): (f64, bool, bool),
        pose: &crate::media::TransportPose,
    ) {
        let alpha = opacity * (1.0 - 0.55 * pose.seek_hover);
        if alpha <= 0.0 {
            return;
        }
        if blur_effects && pose.seek_hover > 0.01 {
            let mut radii = [0; 3];
            let sigma = (4.0 * pose.seek_hover * self.viewport.scale) / 3.0;
            if vnotch_core::glass::gaussian_box_radii(sigma, 3, &mut radii).is_ok()
                && radii.iter().any(|&r| r > 0)
            {
                self.draw_blurred_transport((start, y), (alpha, playing, radii), pose);
                return;
            }
        }
        TilePainter::new(
            self.viewport,
            self.glass,
            self.surface,
            &mut self.scratch.sample_columns,
        )
        .draw_transport_icons((start, y), (alpha, playing, true), pose);
    }

    fn draw_blurred_transport(
        &mut self,
        (start, y): (f64, f64),
        (alpha, playing, radii): (f64, bool, [i32; 3]),
        pose: &crate::media::TransportPose,
    ) {
        let scale = self.viewport.scale;
        let mut dst_x = crate::canvas::pixel_bound(((start - 12.0) * scale).floor());
        let mut dst_y = crate::canvas::pixel_bound(((y - 17.0) * scale).floor());
        let mut right =
            crate::canvas::pixel_bound(((start + 192.0) * scale).ceil()).min(self.surface.width());
        let mut bottom =
            crate::canvas::pixel_bound(((y + 17.0) * scale).ceil()).min(self.surface.height());
        if let Some(clip) = self.viewport.active_clip {
            dst_x = dst_x.max(clip.left);
            dst_y = dst_y.max(clip.top);
            right = right.min(clip.right);
            bottom = bottom.min(clip.bottom);
        }
        let (width, height) = (right.saturating_sub(dst_x), bottom.saturating_sub(dst_y));
        if width == 0 || height == 0 {
            return;
        }
        let mut layer = self.scratch.take_patch((width, height));
        let origin = (
            start - f64::from(dst_x) / scale,
            y - f64::from(dst_y) / scale,
        );
        TilePainter::new(
            self.viewport.for_patch(&layer),
            self.glass,
            &mut layer,
            &mut self.scratch.sample_columns,
        )
        .draw_transport_icons(origin, (alpha, playing, false), pose);
        fill_layer_alpha(&mut layer, pose.palette.title_ink);
        blur_rgba_layer(&mut layer, &mut self.scratch.blur_scratch, radii);
        composite_over(self.surface, &layer, (dst_x, dst_y), self.glass);
        self.scratch.patch_scratch = layer;
    }
}

pub(super) fn glass_progress(
    pixel: &mut Rgba<u8>,
    coverage: f64,
    fill: Option<f64>,
    palette: MediaPalette,
) {
    let alpha = coverage * fill.map_or(89.0 / 255.0, |_| 1.0);
    let keep = 1.0 - alpha.clamp(0.0, 1.0);
    for i in 0..3 {
        let ink = fill.map_or(255.0, |grad| {
            crate::motion::mix(
                f64::from(palette.progress_start[i]),
                f64::from(palette.progress_end[i]),
                grad,
            )
        });
        pixel[i] = byte(f64::from(pixel[i]) * keep + ink * alpha);
    }
    pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
}

pub(super) fn paint_progress_sample(
    pixel: &mut Rgba<u8>,
    (x_rel, length, scale): (f64, f64, f64),
    (alpha, glass): (f64, bool),
    pose: &crate::media::TransportPose,
) {
    if let Some(shimmer) = pose.indeterminate_alpha {
        let base = if glass { 255.0 } else { 38.0 };
        let track_alpha = if glass { alpha * (89.0 / 255.0) } else { alpha };
        let fill_alpha = alpha * shimmer.clamp(0.0, 1.0);
        for i in 0..3 {
            let bg = f64::from(pixel[i]);
            let tracked = bg + (base - bg) * track_alpha;
            let ink = f64::from(pose.palette.progress_start[i]);
            pixel[i] = byte(tracked + (ink - tracked) * fill_alpha);
        }
        if glass {
            let keep = (1.0 - track_alpha) * (1.0 - fill_alpha);
            pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
        }
        return;
    }
    if glass {
        paint_glass_progress_sample(pixel, (x_rel, length, scale), alpha, pose.palette);
    } else {
        paint_progress_pixel(pixel, (x_rel, length, scale), alpha, pose.palette);
    }
}

pub(super) fn progress_fill_coverage(x_rel: f64, length: f64, scale: f64) -> f64 {
    if length <= 0.0 {
        return 0.0;
    }
    let half = 0.5 / scale;
    let overlap = (x_rel + half).min(length) - (x_rel - half).max(0.0);
    (overlap * scale).clamp(0.0, 1.0)
}

fn paint_glass_progress_sample(
    pixel: &mut Rgba<u8>,
    (x_rel, length, scale): (f64, f64, f64),
    alpha: f64,
    palette: MediaPalette,
) {
    let fill_cov = progress_fill_coverage(x_rel, length, scale);
    if fill_cov <= 0.0 {
        glass_progress(pixel, alpha, None, palette);
        return;
    }
    let grad = (x_rel / length.max(1.0)).clamp(0.0, 1.0);
    if fill_cov >= 1.0 {
        glass_progress(pixel, alpha, Some(grad), palette);
        return;
    }
    let mut track = *pixel;
    let mut filled = *pixel;
    glass_progress(&mut track, alpha, None, palette);
    glass_progress(&mut filled, alpha, Some(grad), palette);
    for i in 0..4 {
        pixel[i] = byte(crate::motion::mix(
            f64::from(track[i]),
            f64::from(filled[i]),
            fill_cov,
        ));
    }
}

fn paint_progress_pixel(
    pixel: &mut Rgba<u8>,
    (x_rel, length, scale): (f64, f64, f64),
    alpha: f64,
    palette: MediaPalette,
) {
    let fill_cov = progress_fill_coverage(x_rel, length, scale);
    let grad = (x_rel / length.max(1.0)).clamp(0.0, 1.0);
    for i in 0..3 {
        let fill = crate::motion::mix(
            f64::from(palette.progress_start[i]),
            f64::from(palette.progress_end[i]),
            grad,
        );
        let ink = 38.0 + (fill - 38.0) * fill_cov;
        let bg = f64::from(pixel[i]);
        pixel[i] = byte(bg + (ink - bg) * alpha);
    }
}
