use super::atlas::Tile;
use super::layers::{blur_rgba_layer, blur_shadow, composite_over, glass_ink};
use super::scratch::RenderScratch;
use super::shadow::apply_shadow_mask;
use super::tiles::TilePainter;
use super::viewport::{CoverBounds, Viewport, clip_from_ranges};
use super::{WIDTH, byte};
use crate::canvas::Target;
use crate::clock::Clip;
use crate::motion::Frame;
use image::RgbaImage;

#[derive(PartialEq, Eq)]
struct BlurredCoverKey {
    fingerprint: u64,
    width: u32,
    height: u32,
    dst_width: u32,
    dst_height: u32,
    display_bucket: i32,
    radius: i32,
}

pub(super) struct BlurredCover {
    key: BlurredCoverKey,
    pub(super) image: RgbaImage,
}

const PIN_POINTS: [(f64, f64); 25] = [
    (6.0, 3.0),
    (5.25, 3.25),
    (5.0, 4.0),
    (5.25, 4.75),
    (6.0, 5.0),
    (7.0, 5.0),
    (7.0, 9.0),
    (4.5, 11.5),
    (4.125, 12.125),
    (4.0, 13.0),
    (9.0, 13.0),
    (9.0, 17.0),
    (10.0, 19.0),
    (11.0, 17.0),
    (11.0, 13.0),
    (16.0, 13.0),
    (15.875, 12.125),
    (15.5, 11.5),
    (13.0, 9.0),
    (13.0, 5.0),
    (14.0, 5.0),
    (14.75, 4.75),
    (15.0, 4.0),
    (14.75, 3.25),
    (14.0, 3.0),
];

pub(super) struct CoverPainter<'a> {
    viewport: Viewport,
    surface: &'a mut RgbaImage,
    scratch: &'a mut RenderScratch,
    blurred_covers: &'a mut [Option<BlurredCover>; 2],
    glass: bool,
    enable_shadow: bool,
}

impl<'a> CoverPainter<'a> {
    pub(super) fn bind(renderer: &'a mut super::Renderer) -> Self {
        Self {
            viewport: Viewport::from_renderer(renderer),
            glass: renderer.style.glass_enabled(renderer.glass.as_ref()),
            enable_shadow: renderer.style.enable_shadow,
            surface: &mut renderer.surface,
            scratch: &mut renderer.scratch,
            blurred_covers: &mut renderer.cache.blurred_covers,
        }
    }

    fn pin_coordinates(reveal: f64) -> [f64; PIN_POINTS.len() * 2] {
        let (sin, cos) = (23.0 + 12.0 * reveal).to_radians().sin_cos();
        let mut coords = [0.0; PIN_POINTS.len() * 2];
        for (dst, (x, y)) in coords.as_chunks_mut::<2>().0.iter_mut().zip(PIN_POINTS) {
            let (x, y) = (x - 10.0, y - 10.0);
            dst[0] = 12.0 + x * cos - y * sin;
            dst[1] = 12.0 + x * sin + y * cos;
        }
        coords
    }

    fn paint_pin(
        &mut self,
        bounds: CoverBounds,
        reveal: f64,
        (opacity, zoom, base_size): (f64, f64, f64),
    ) {
        if reveal <= 0.0 || opacity <= 0.0 || base_size <= 0.0 {
            return;
        }
        let t = ((bounds.half - 11.0) / 40.0).clamp(0.0, 1.0);
        let offset = bounds.half - 2.0 - t;
        let (sx, sy) = crate::motion::liquid_axes(zoom);
        let center = (
            bounds.center.0 + offset * bounds.axes.0 * sx,
            bounds.center.1 + offset * bounds.axes.1 * sy,
        );
        let pin = crate::motion::ButtonTransform::scaled((0.8 + 0.2 * reveal) * zoom);
        let rect = pin.rect([
            center.0 - base_size * 0.5,
            center.1 - base_size * 0.5,
            base_size,
            base_size,
        ]);
        let coords = Self::pin_coordinates(reveal);
        let clip = self
            .viewport
            .clip(center.0 - 14.0, center.1 - 14.0, (28.0, 28.0));
        let shape = &mut self.scratch.pin_shape[0];
        shape.clear();
        shape.extend_from_slice(&coords);
        let mut target = Target {
            clip,
            image: self.surface,
            opacity: opacity * reveal,
            origin: (0.0, 0.0),
            scale: self.viewport.scale,
        };
        crate::settings_view::paint_media_pin(&mut target, &self.scratch.pin_shape, rect);
    }

    pub(super) fn ensure_blurred_cover(
        &mut self,
        image: &RgbaImage,
        dip_radius: f64,
        display_size: f64,
    ) -> Option<usize> {
        let key = blur_cover_key(image, dip_radius, display_size, self.viewport.scale)?;
        if self.blurred_covers[0]
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            return Some(0);
        }
        if self.blurred_covers[1]
            .as_ref()
            .is_some_and(|c| c.key == key)
        {
            self.blurred_covers.swap(0, 1);
            return Some(0);
        }
        let mut copy = prepare_blurred_cover_source(
            self.blurred_covers[1].take().map(|old| old.image),
            image,
            (key.dst_width, key.dst_height),
        )?;
        blur_cover_into(&mut copy, &mut self.scratch.blur_scratch, key.radius)?;
        self.blurred_covers[1] = Some(BlurredCover { key, image: copy });
        self.blurred_covers.swap(0, 1);
        Some(0)
    }

    pub(super) fn cover(
        &mut self,
        image: &RgbaImage,
        bounds: CoverBounds,
        (scale, opacity, zoom): (f64, f64, f64),
    ) {
        let bounds = bounds.morphed(scale);
        let ((cx, cy), (sx, sy)) = (bounds.center, bounds.axes);
        if opacity <= 0.0 || scale <= 0.0 || sx <= 0.0 || sy <= 0.0 || zoom <= 0.0 {
            return;
        }
        let (half, radius) = (bounds.half, bounds.radius);
        let factor = half * 2.0 * zoom / f64::from(image.width().max(image.height()));
        let (w, h) = (
            f64::from(image.width()) * factor,
            f64::from(image.height()) * factor,
        );
        let pad = 0.5 / self.viewport.scale;
        let cols = self
            .viewport
            .columns(cx - half * sx - pad, cx + half * sx + pad);
        self.scratch.cover_columns(
            (self.viewport.scale, cols.clone()),
            (cx, sx, half, radius),
            (w, image.width()),
        );
        let rows = self
            .viewport
            .rows(cy - half * sy - pad, cy + half * sy + pad);
        let target = Target {
            image: self.surface,
            clip: clip_from_ranges(cols, rows),
            origin: bounds.center,
            scale: self.viewport.scale,
            opacity,
        };
        bounds.paint_rows(target, (image, w, h), &self.scratch.artwork_columns);
    }

    fn draw_cover_blurred(
        &mut self,
        (image, dip_radius, display_size): (&RgbaImage, f64, f64),
        bounds: CoverBounds,
        pose: (f64, f64, f64),
    ) {
        if let Some(slot) = self.ensure_blurred_cover(image, dip_radius, display_size)
            && let Some(cached) = self.blurred_covers[slot].take()
        {
            self.cover(&cached.image, bounds, pose);
            self.blurred_covers[slot] = Some(cached);
        } else {
            self.cover(image, bounds, pose);
        }
    }

    pub(super) fn compact_cover(
        &mut self,
        frame: &Frame,
        (artwork, live_blur): (&crate::artwork::Artwork, bool),
        (bounds, volume_blur): (CoverBounds, f64),
    ) {
        if frame.flying_cover.is_some() {
            return;
        }
        let Some(pose) = frame.music else { return };
        if pose.hide_cover {
            return;
        }
        let opacity = pose.cover_alpha * frame.peek.map_or(1.0, |peek| peek.cover_alpha);
        if opacity <= 0.0 {
            return;
        }
        let cover_scale = pose.cover_scale;
        let (out_blur, in_blur) = compact_cover_blurs(frame, artwork, volume_blur, live_blur);
        let (outgoing, incoming) = crate::artwork::transition(frame.cover_elapsed);
        for (image, (alpha, zoom), radius) in [
            (&artwork.previous, outgoing, out_blur),
            (&artwork.current, incoming, in_blur),
        ] {
            if let Some(image) = image {
                self.draw_cover_blurred(
                    (image, radius, 22.0),
                    bounds,
                    (cover_scale, alpha * opacity, zoom),
                );
            }
        }
        if self.glass && (artwork.current.is_some() || artwork.previous.is_some()) {
            self.cover_rim(bounds, (cover_scale, opacity));
        }
    }

    fn empty_thumbnail(
        &mut self,
        frame: &Frame,
        (artwork, blur): (&crate::artwork::Artwork, bool),
        (bounds, alpha): (CoverBounds, f64),
    ) {
        if let Some((old, exit_alpha, exit_scale, blur_r)) = artwork.exit_pose(frame.now) {
            self.draw_cover_blurred(
                (old, if blur { blur_r } else { 0.0 }, 102.0),
                bounds,
                (frame.cover_scale, exit_alpha * alpha, exit_scale),
            );
        }
        let fallback_alpha = alpha * artwork.fallback_alpha(frame.now);
        if fallback_alpha > 0.001 {
            TilePainter::new(
                self.viewport,
                self.glass,
                self.surface,
                &mut self.scratch.sample_columns,
            )
            .tile(
                Tile::icon(7).transform(frame.cover_scale, 0.0),
                bounds.center,
                fallback_alpha,
            );
        }
    }

    pub(super) fn thumbnail_images(
        &mut self,
        frame: &Frame,
        (artwork, blur): (&crate::artwork::Artwork, bool),
        (bounds, alpha): (CoverBounds, f64),
    ) {
        let Some(image) = &artwork.current else {
            self.empty_thumbnail(frame, (artwork, blur), (bounds, alpha));
            return;
        };
        let art_blur = if blur {
            artwork.out_blur_radius(frame.now, false)
        } else {
            0.0
        };
        let (outgoing, incoming) = crate::artwork::transition(frame.cover_elapsed);
        if let Some(old) = &artwork.previous {
            self.draw_cover_blurred(
                (old, art_blur, 102.0),
                bounds,
                (frame.cover_scale, outgoing.0 * alpha, outgoing.1),
            );
        }
        let current_blur = if artwork.previous.is_none() && artwork.pending_blur_active() {
            art_blur
        } else {
            0.0
        };
        self.draw_cover_blurred(
            (image, current_blur, 102.0),
            bounds,
            (frame.cover_scale, incoming.0 * alpha, incoming.1),
        );
    }

    pub(super) fn cover_rim(&mut self, bounds: CoverBounds, (zoom, opacity): (f64, f64)) {
        let bounds = bounds.morphed(zoom);
        let (cx, cy) = bounds.center;
        let (sx, sy) = bounds.axes;
        if opacity <= 0.0 || zoom <= 0.0 || sx <= 0.0 || sy <= 0.0 {
            return;
        }
        let (half, radius) = (bounds.half, bounds.radius);
        let columns = self
            .viewport
            .columns(cx - half * sx - 1.0, cx + half * sx + 1.0);
        for row in self
            .viewport
            .rows(cy - half * sy - 1.0, cy + half * sy + 1.0)
        {
            let dy =
                (((f64::from(row) + 0.5) / self.viewport.scale - cy) / sy).abs() - half + radius;
            for col in columns.clone() {
                let dx = (((f64::from(col) + 0.5) / self.viewport.scale - cx) / sx).abs() - half
                    + radius;
                if dx.min(dy) <= 0.0 && dx.max(dy) < radius - zoom * 0.5 - 0.5 / self.viewport.scale
                {
                    continue;
                }
                let distance = dx.max(dy).min(0.0) + dx.max(0.0).hypot(dy.max(0.0));
                let outer = 0.5 + (radius - distance) * self.viewport.scale;
                let inner = outer - 0.5 * zoom * self.viewport.scale;
                let coverage = outer.clamp(0.0, 1.0) - inner.clamp(0.0, 1.0);
                let alpha = (38.0 / 255.0) * opacity * coverage;
                glass_ink(self.surface.get_pixel_mut(col, row), [255; 3], alpha, alpha);
            }
        }
    }

    pub(super) fn thumbnail_rim(&mut self, center: (f64, f64), zoom: f64, opacity: f64) {
        self.cover_rim(
            CoverBounds {
                center,
                half: 51.0,
                radius: 14.0,
                axes: (1.0, 1.0),
            },
            (zoom, opacity),
        );
    }

    pub(super) fn media_pin(
        &mut self,
        bounds: CoverBounds,
        reveal: f64,
        (opacity, zoom): (f64, f64),
    ) {
        let t = ((bounds.half - 11.0) / 40.0).clamp(0.0, 1.0);
        self.paint_pin(bounds, reveal, (opacity, zoom, 12.0 + 6.0 * t));
    }

    pub(super) fn compact_layer(
        &mut self,
        frame: &Frame,
        source: (&crate::artwork::Artwork, bool),
        (bounds, left, top): (CoverBounds, f64, f64),
    ) {
        let Some(pose) = frame.music else { return };
        let cover_alpha = pose.cover_alpha * frame.peek.map_or(1.0, |p| p.cover_alpha);
        if frame.flying_cover.is_none() && !pose.hide_cover && cover_alpha > 0.0 {
            let blur = volume_cover_blur(frame, pose.cover_alpha, source.1);
            if let Some(radii) = volume_blur_radii(blur, self.viewport.scale) {
                let shell_clip = self.viewport.clip(left, top, (frame.width, frame.height));
                self.draw_blurred_compact_cover(frame, source, (bounds, shell_clip, radii));
            } else {
                self.compact_cover(frame, source, (bounds, blur));
            }
            let pin_scale = pose.cover_scale * frame.transport.pin_scale;
            self.paint_pin(
                bounds,
                frame.pin,
                (
                    cover_alpha,
                    pin_scale,
                    12.0 * frame.compact_hover.cover_scale,
                ),
            );
        }
    }

    fn draw_blurred_compact_cover(
        &mut self,
        frame: &Frame,
        source: (&crate::artwork::Artwork, bool),
        (bounds, shell_clip, radii): (CoverBounds, Clip, [i32; 3]),
    ) {
        let clip = self
            .viewport
            .blurred_cover_clip(frame, (bounds, shell_clip), radii);
        let (cw, ch) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if cw == 0 || ch == 0 {
            return;
        }
        let local = CoverBounds {
            center: (
                bounds.center.0 - f64::from(clip.left) / self.viewport.scale,
                bounds.center.1 - f64::from(clip.top) / self.viewport.scale,
            ),
            ..bounds
        };
        let mut patch = self.scratch.take_patch((cw, ch));
        let saved_viewport = self.viewport;
        self.viewport = self.viewport.for_patch(&patch);
        std::mem::swap(self.surface, &mut patch);
        self.compact_cover(frame, source, (local, 0.0));
        std::mem::swap(self.surface, &mut patch);
        self.viewport = saved_viewport;
        blur_rgba_layer(&mut patch, &mut self.scratch.blur_scratch, radii);
        composite_over(self.surface, &patch, (clip.left, clip.top), true);
        self.scratch.patch_scratch = patch;
    }

    pub(super) fn flying_cover_shadow(&mut self, bounds: CoverBounds, opacity: f64) {
        let scale = self.viewport.scale;
        let extent = (bounds.half + 10.0) * 2.0;
        let clip = self.viewport.clip(
            bounds.center.0 - bounds.half - 10.0,
            bounds.center.1 - bounds.half - 10.0,
            (extent, extent + 2.0),
        );
        let (w, h) = (
            clip.right.saturating_sub(clip.left),
            clip.bottom.saturating_sub(clip.top),
        );
        if w == 0 || h == 0 {
            return;
        }
        fill_rounded_rect_mask(&mut self.scratch.mask_scratch, bounds, clip, scale);
        let radius = 8.0 * scale;
        if blur_shadow(
            &mut self.scratch.mask_scratch,
            &mut self.scratch.blur_scratch,
            (w, h),
            radius,
        )
        .is_err()
        {
            return;
        }
        let depth = vnotch_core::platform::round_to_i32_ties_even(1.2 * scale)
            .max(0)
            .cast_unsigned();
        apply_shadow_mask(
            self.surface,
            &self.scratch.mask_scratch,
            clip,
            (depth, opacity),
        );
    }

    pub(super) fn draw_flying_cover(
        &mut self,
        flying: crate::motion::FlyingCover,
        (top, pin, pin_scale): (f64, f64, f64),
        current: Option<&RgbaImage>,
    ) {
        if flying.alpha <= 0.0 {
            return;
        }
        let Some(image) = current else {
            return;
        };
        let bounds = CoverBounds {
            center: (
                f64::from(WIDTH) * 0.5 + flying.center.0,
                top + flying.center.1,
            ),
            half: flying.size * 0.5,
            radius: flying.radius,
            axes: (1.0, 1.0),
        };
        if self.glass && self.enable_shadow && flying.shadow_opacity > 0.001 {
            self.flying_cover_shadow(bounds, flying.shadow_opacity * flying.alpha);
        }
        self.cover(image, bounds, (1.0, flying.alpha, 1.0));
        if self.glass {
            self.cover_rim(bounds, (1.0, flying.alpha));
        }
        self.paint_pin(bounds, pin, (flying.alpha, pin_scale, flying.pin_size));
    }
}

fn cover_fingerprint(image: &RgbaImage) -> u64 {
    let raw = image.as_raw();
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut mix = |value: u64| {
        hash ^= value;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    };
    mix(u64::from(image.width()));
    mix(u64::from(image.height()));
    let (chunks, tail) = raw.as_chunks::<8>();
    let step = (chunks.len() / 64).max(1);
    for chunk in chunks.iter().step_by(step) {
        mix(u64::from_le_bytes(*chunk));
    }
    if let Some(last) = chunks.last() {
        mix(u64::from_le_bytes(*last));
    }
    for &byte_val in tail {
        mix(u64::from(byte_val));
    }
    hash
}

fn blurred_cover_target_dims(
    (src_w, src_h): (u32, u32),
    display_size: f64,
    scale: f64,
) -> (u32, u32) {
    let max_edge = src_w.max(src_h);
    let target = vnotch_core::platform::round_to_i32_ties_even(
        (display_size * scale * 1.5).ceil().clamp(64.0, 256.0),
    )
    .max(64)
    .cast_unsigned();
    if max_edge <= target {
        return (src_w, src_h);
    }
    let ratio = f64::from(target) / f64::from(max_edge);
    let dst_w = vnotch_core::platform::round_to_i32_ties_even(f64::from(src_w) * ratio)
        .clamp(1, i32::try_from(target).unwrap_or(256))
        .cast_unsigned();
    let dst_h = vnotch_core::platform::round_to_i32_ties_even(f64::from(src_h) * ratio)
        .clamp(1, i32::try_from(target).unwrap_or(256))
        .cast_unsigned();
    (dst_w, dst_h)
}

fn prepare_blurred_cover_source(
    old: Option<RgbaImage>,
    image: &RgbaImage,
    (dst_w, dst_h): (u32, u32),
) -> Option<RgbaImage> {
    let needed = (dst_w as usize)
        .checked_mul(dst_h as usize)?
        .checked_mul(4)?;
    let mut raw = old.map_or_else(Vec::new, RgbaImage::into_raw);
    if dst_w == image.width() && dst_h == image.height() {
        raw.clear();
        raw.extend_from_slice(image.as_raw());
    } else {
        raw.clear();
        raw.resize(needed, 0);
        let sw = i32::try_from(image.width()).ok()?;
        let sh = i32::try_from(image.height()).ok()?;
        let dw = i32::try_from(dst_w).ok()?;
        let dh = i32::try_from(dst_h).ok()?;
        vnotch_core::imaging::pipeline::downscale_bgra32_box(
            image.as_raw(),
            [sw, sh, sw * 4],
            &mut raw[..needed],
            [dw, dh],
        )
        .ok()?;
    }
    RgbaImage::from_raw(dst_w, dst_h, raw)
}

fn blur_cover_key(
    image: &RgbaImage,
    dip_radius: f64,
    display_size: f64,
    scale: f64,
) -> Option<BlurredCoverKey> {
    if dip_radius <= 0.25 || image.width() == 0 || image.height() == 0 {
        return None;
    }
    let (dst_width, dst_height) =
        blurred_cover_target_dims(image.dimensions(), display_size, scale);
    let edge = f64::from(dst_width.max(dst_height));
    let radius = vnotch_core::platform::round_to_i32_ties_even(
        dip_radius * edge / (display_size.max(1.0) * 3.0),
    )
    .clamp(1, vnotch_core::imaging::blur::MAX_BLUR_RADIUS);
    Some(BlurredCoverKey {
        fingerprint: cover_fingerprint(image),
        width: image.width(),
        height: image.height(),
        dst_width,
        dst_height,
        display_bucket: vnotch_core::platform::round_to_i32_ties_even(display_size),
        radius,
    })
}

fn blur_cover_into(copy: &mut RgbaImage, scratch: &mut Vec<u8>, radius: i32) -> Option<()> {
    let width = i32::try_from(copy.width()).ok()?;
    let height = i32::try_from(copy.height()).ok()?;
    let len = copy.as_raw().len();
    scratch.resize(len, 0);
    let params = vnotch_core::imaging::blur::FastBlurParams {
        width,
        height,
        radius,
        passes: 3,
        darken_factor: 1.0,
    };
    vnotch_core::imaging::blur::fast_blur_bgra32(copy.as_mut(), &mut scratch[..len], params).ok()
}

fn fill_rounded_rect_mask(mask: &mut Vec<u8>, bounds: CoverBounds, clip: Clip, scale: f64) {
    let w = clip.right.saturating_sub(clip.left);
    let h = clip.bottom.saturating_sub(clip.top);
    let (cx, cy) = bounds.center;
    mask.clear();
    mask.resize((w as usize) * (h as usize), 0);
    for row in 0..h {
        let dy =
            ((f64::from(clip.top + row) + 0.5) / scale - cy).abs() - bounds.half + bounds.radius;
        let row_off = (row as usize) * (w as usize);
        for col in 0..w {
            let dx = ((f64::from(clip.left + col) + 0.5) / scale - cx).abs() - bounds.half
                + bounds.radius;
            let dist = dx.max(dy).min(0.0) + dx.max(0.0).hypot(dy.max(0.0));
            let cov = (0.5 + (bounds.radius - dist) * scale).clamp(0.0, 1.0);
            mask[row_off + (col as usize)] = byte(cov * 255.0);
        }
    }
}

fn volume_blur_radii(blur: f64, scale: f64) -> Option<[i32; 3]> {
    if blur <= 0.0 {
        return None;
    }
    let mut radii = [0; 3];
    let sigma = (blur * scale) / 3.0;
    (vnotch_core::glass::gaussian_box_radii(sigma, 3, &mut radii).is_ok()
        && radii.iter().any(|&r| r > 0))
    .then_some(radii)
}

fn compact_cover_blurs(
    frame: &Frame,
    artwork: &crate::artwork::Artwork,
    volume_blur: f64,
    live_blur: bool,
) -> (f64, f64) {
    let art_blur = if live_blur {
        artwork.out_blur_radius(frame.now, true)
    } else {
        0.0
    };
    let out_blur = if artwork.previous.is_some() {
        art_blur.max(volume_blur)
    } else {
        volume_blur
    };
    let in_blur = if artwork.previous.is_none() && artwork.pending_blur_active() {
        art_blur.max(volume_blur)
    } else {
        volume_blur
    };
    (out_blur, in_blur)
}

pub(super) fn volume_cover_blur(frame: &Frame, alpha: f64, live_blur: bool) -> f64 {
    let Some(hud) = frame.volume else {
        return 0.0;
    };
    if hud.media_blur > 0.0 {
        return hud.media_blur;
    }
    if live_blur && (0.01..0.99).contains(&alpha) {
        6.0 * (1.0 - alpha)
    } else {
        0.0
    }
}
