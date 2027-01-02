use super::atlas::{ATLAS_SCALE, LABEL, PLAY_ICON, Tile, atlas_samples, main_atlas_or_report};
use super::fonts::media_title_top;
use super::viewport::{Viewport, clip_from_ranges};
use super::{MainAtlas, nav_icon};
use crate::canvas::Target;
use crate::media::TRACK_WIDTH;
use crate::motion::Frame;
use image::RgbaImage;

pub(super) struct TilePainter<'a> {
    pub(super) viewport: Viewport,
    pub(super) surface: &'a mut RgbaImage,
    samples: &'a mut Vec<[usize; 4]>,
    glass: bool,
}

impl<'a> TilePainter<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self::new(
            Viewport::from_renderer(renderer),
            renderer.style.glass_enabled(renderer.glass.as_ref()),
            &mut renderer.surface,
            &mut renderer.scratch.sample_columns,
        )
    }

    pub(super) fn new(
        viewport: Viewport,
        glass: bool,
        surface: &'a mut RgbaImage,
        samples: &'a mut Vec<[usize; 4]>,
    ) -> Self {
        Self {
            viewport,
            surface,
            samples,
            glass,
        }
    }

    pub(super) fn tile(&mut self, tile: Tile, center: (f64, f64), opacity: f64) {
        if opacity <= 0.0 {
            return;
        }
        let Some(glyphs) = main_atlas_or_report() else {
            return;
        };
        if tile.angle.abs() < f64::EPSILON {
            self.aligned_tile((glyphs, tile), center, (opacity, None));
        } else {
            self.rotated_tile((glyphs, tile), center, opacity);
        }
    }

    fn fill_columns(&mut self, columns: std::ops::Range<u32>, tile: Tile, (cx, step): (f64, f64)) {
        self.samples.clear();
        for col in columns {
            let x = (f64::from(col) / self.viewport.scale - cx) / tile.axes.0;
            self.samples
                .push(atlas_samples(x, step, tile.width, tile.source_x));
        }
    }

    pub(super) fn aligned_tile(
        &mut self,
        (glyphs, tile): (&MainAtlas, Tile),
        (cx, cy): (f64, f64),
        (opacity, shimmer): (f64, Option<f64>),
    ) {
        let (columns, scanlines) = self.tile_ranges(glyphs, tile, (cx, cy));
        let step_x = 1.0 / (self.viewport.scale * tile.axes.0);
        let step_y = 1.0 / (self.viewport.scale * tile.axes.1);
        let glass = self.glass;
        self.fill_columns(columns.clone(), tile, (cx, step_x));
        let samples = self.samples.as_slice();
        let mut target = Target {
            image: self.surface,
            clip: clip_from_ranges(columns, scanlines),
            origin: (cx, cy),
            scale: self.viewport.scale,
            opacity,
        };
        if let Some(phase) = shimmer {
            tile.paint_shimmer(&mut target, (glyphs, glass), (samples, step_y, phase));
        } else {
            tile.paint_aligned(&mut target, (glyphs, glass), (samples, step_y));
        }
    }

    pub(super) fn rotated_tile(
        &mut self,
        (glyphs, tile): (&MainAtlas, Tile),
        (cx, cy): (f64, f64),
        opacity: f64,
    ) {
        let (sin, cos) = tile.angle.sin_cos();
        let half_w = (tile.width * cos.abs() + tile.height * sin.abs()) * tile.axes.0 * 0.5;
        let half_h = (tile.width * sin.abs() + tile.height * cos.abs()) * tile.axes.1 * 0.5;
        let clip = clip_from_ranges(
            self.viewport.columns(cx - half_w, cx + half_w),
            self.viewport.rows(cy - half_h, cy + half_h),
        );
        let glass = self.glass;
        let mut target = Target {
            image: self.surface,
            clip,
            origin: (cx, cy),
            scale: self.viewport.scale,
            opacity,
        };
        tile.paint_rotated(&mut target, glyphs, glass);
    }

    fn tile_ranges(
        &self,
        glyphs: &MainAtlas,
        tile: Tile,
        (cx, cy): (f64, f64),
    ) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
        let half_w = tile.width / 2.0;
        let half_h = tile.height / 2.0;
        let scaled_w = half_w * tile.axes.0;
        let scaled_h = half_h * tile.axes.1;
        let mut columns = self.viewport.columns(cx - scaled_w, cx + scaled_w);
        let mut scanlines = self.viewport.rows(cy - scaled_h, cy + scaled_h);
        if let Some((min_x, max_x)) = tile.clip_x {
            let clip = self.viewport.columns(min_x, max_x);
            columns = columns.start.max(clip.start)..columns.end.min(clip.end);
        }
        if (self.glass || tile.shadowed) && tile.source_y == 0.0 {
            return (columns, scanlines);
        }
        if let Some(bounds) = tile.bounds(&glyphs.glyph_bounds) {
            let x = |u| cx + (f64::from(u) / ATLAS_SCALE - tile.source_x - half_w) * tile.axes.0;
            let y = |v| cy + (f64::from(v) / ATLAS_SCALE - tile.source_y - half_h) * tile.axes.1;
            let ink_x = self.viewport.columns(x(bounds.left), x(bounds.right));
            let ink_y = self.viewport.rows(y(bounds.top), y(bounds.bottom));
            columns = columns.start.max(ink_x.start)..columns.end.min(ink_x.end);
            scanlines = scanlines.start.max(ink_y.start)..scanlines.end.min(ink_y.end);
        }
        (columns, scanlines)
    }

    pub(super) fn empty_labels(
        &mut self,
        (start, text_y): (f64, f64),
        (opacity, seek_hover): (f64, f64),
        shimmer: Option<f64>,
    ) {
        let end = start + TRACK_WIDTH;
        let time_y = text_y + 66.0 + 3.0 * seek_hover;
        let title_top = media_title_top(text_y, self.viewport.scale);
        let title_center = (start + LABEL / 2.0 - 2.0, title_top + 12.0);
        if let Some(phase) = shimmer {
            if let Some(glyphs) = main_atlas_or_report() {
                self.aligned_tile(
                    (glyphs, Tile::label(0)),
                    title_center,
                    (opacity, Some(phase)),
                );
            }
        } else {
            self.tile(Tile::label(0), title_center, opacity);
        }
        for (index, x, top) in [
            (1, start, text_y + 24.0),
            (2, start, time_y),
            (2, end - 22.906_667, time_y),
        ] {
            self.tile(
                Tile::label(index),
                (x + LABEL / 2.0 - 2.0, top + 12.0),
                opacity,
            );
        }
    }

    pub(super) fn draw_transport_icons(
        &mut self,
        (start, y): (f64, f64),
        (alpha, playing, shadowed): (f64, bool, bool),
        pose: &crate::media::TransportPose,
    ) {
        let ink = pose.palette.title_ink;
        let morph = if pose.play_morph_animating {
            pose.play_morph
        } else {
            f64::from(playing)
        };
        let center = |index: usize, x: f64| {
            let (dx, dy) = pose.offsets[index];
            (start + x + dx, y + dy)
        };
        self.draw_skip_button(
            (8, ink, shadowed),
            center(0, 16.0),
            (pose.scales[0], alpha, -pose.skip[0]),
        );
        self.draw_play_pause(
            center(1, 89.5),
            (pose.scales[1], ink, shadowed),
            (alpha, morph),
        );
        self.draw_skip_button(
            (10, ink, shadowed),
            center(2, 163.0),
            (pose.scales[2], alpha, pose.skip[1]),
        );
    }

    fn draw_skip_button(
        &mut self,
        (icon, ink, shadowed): (u32, [u8; 3], bool),
        (x, y): (f64, f64),
        (scale, opacity, signed_skip): (f64, f64, f64),
    ) {
        const SKIP_SLIDE: f64 = 220.0 * 16.0 / 512.0;
        let t = signed_skip.abs();
        if t <= 0.001 || t >= 0.999 {
            self.tile(
                Tile::icon(icon)
                    .tinted(ink)
                    .with_shadow(shadowed)
                    .transform(scale, 0.0),
                (x, y),
                opacity,
            );
            return;
        }
        let dir = signed_skip.signum();
        let half = 8.0 * crate::motion::liquid_axes(scale).0;
        let base = Tile::icon(icon)
            .tinted(ink)
            .with_shadow(shadowed)
            .clipped_x(x - half, x + half)
            .transform(scale, 0.0);
        self.tile(base, (x + dir * SKIP_SLIDE * t, y), opacity * (1.0 - t));
        self.tile(base, (x - dir * SKIP_SLIDE * (1.0 - t), y), opacity * t);
    }

    pub(super) fn draw_play_pause(
        &mut self,
        (x, y): (f64, f64),
        (scale, ink, shadowed): (f64, [u8; 3], bool),
        (opacity, morph): (f64, f64),
    ) {
        if morph < 0.999 {
            let play = 1.0 - morph;
            let zoom = scale * (0.3 + 0.7 * play);
            self.tile(
                Tile::icon(PLAY_ICON)
                    .tinted(ink)
                    .with_shadow(shadowed)
                    .transform(zoom, 0.0),
                (x, y),
                opacity * play,
            );
        }
        if morph > 0.001 {
            let zoom = scale * (0.3 + 0.7 * morph);
            self.tile(
                Tile::icon(9)
                    .tinted(ink)
                    .with_shadow(shadowed)
                    .transform(zoom, 0.0),
                (x, y),
                opacity * morph,
            );
        }
    }

    pub(super) fn draw_nav_tab(
        &mut self,
        frame: &Frame,
        (index, icon, active): (u32, crate::navigation::Icon, u32),
        (left, top): (f64, f64),
    ) {
        let x = left + 25.0 + icon.offset;
        let source = if index == 0 { 1.0 } else { 0.45 };
        let desired = if icon.opacity > 0.0 {
            icon.opacity
        } else if index == active {
            1.0
        } else {
            0.45
        };
        let scale = 1.0 + 0.14 * icon.lift + icon.press;
        self.tile(
            Tile::icon(nav_icon(index)).transform(scale, 0.0),
            (x, top + 14.0 + frame.nav_y - 2.5 * icon.lift),
            frame.nav_alpha * desired / source,
        );
    }
}
