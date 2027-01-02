//! `UniformToFill` camera panel from `MainWindow.xaml`. Source buffers are BGRA, the
//! layered window's working surface uses RGB with alpha applied by the shell.
use super::Result;
use super::camera::Pose;
use super::canvas::{Canvas, Target, WHITE};
use super::motion::blend_rgb;
use super::render::byte;
use super::text::{Font, Weight};
use image::GrayImage;
use vnotch_core::i18n::LocaleService;
use vnotch_core::imaging::blur::{box_blur_horizontal, box_blur_vertical};

#[derive(Default)]
struct CameraBuffers {
    blur_scratch: Vec<u8>,
    blur_out: Vec<u8>,
    columns: Vec<Column>,
}

impl CameraBuffers {
    fn release(&mut self) {
        if self.blur_scratch.capacity() > 0 {
            self.blur_scratch.clear();
            self.blur_scratch.shrink_to_fit();
        }
        if self.blur_out.capacity() > 0 {
            self.blur_out.clear();
            self.blur_out.shrink_to_fit();
        }
        if self.columns.capacity() > 0 {
            self.columns.clear();
            self.columns.shrink_to_fit();
        }
    }
}

static CAMERA_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

fn camera_icons() -> Result<&'static GrayImage> {
    if let Some(icons) = CAMERA_ICONS.get() {
        return Ok(icons);
    }
    let rgba = image::load_from_memory(include_bytes!("camera-icons.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        image::Luma([rgba.get_pixel(x, y)[3]])
    });
    Ok(CAMERA_ICONS.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    CAMERA_ICONS.get().is_some()
}

pub struct CameraView {
    font: Font,
    error: String,
    retry: String,
    buffers: CameraBuffers,
}

impl CameraView {
    pub fn new(dpi: u32, locale: &LocaleService) -> Result<Self> {
        Ok(Self {
            font: Font::display(dpi, Weight::Medium)?,
            error: locale.get("notch.camera.error"),
            retry: locale.get("notch.camera.retry"),
            buffers: CameraBuffers::default(),
        })
    }

    pub fn draw(
        &mut self,
        target: Target<'_>,
        view: &super::motion::MainView,
        frame: &super::motion::Frame,
    ) -> Result<()> {
        let height = frame.height - 52.0;
        if height <= 0.0 {
            return Ok(());
        }
        let mut canvas = Canvas {
            target,
            font: &mut self.font,
        };
        let camera = &view.camera;
        let mut pose = camera.pose(frame.camera_time);
        let feedback = camera.feedback(frame.camera_time);
        let button = camera.overlay_transform(frame.camera_time);
        if !view.settings.enable_blur_effects {
            pose.blur = 0.0;
        }
        let glass = view
            .settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass");
        paint_surface(
            &mut canvas,
            &mut self.buffers,
            (camera, height, pose),
            (feedback.0, feedback.1, glass, button.radius(16.0)),
        )?;
        paint_overlay(
            &mut canvas,
            (&self.error, &self.retry),
            (camera.failed, height * 0.5, pose.overlay),
            (feedback.0, button),
        )
    }
}

fn paint_overlay(
    canvas: &mut Canvas<'_>,
    (error, retry): (&str, &str),
    (failed, mid, overlay): (bool, f64, f64),
    (hover, transform): (f64, crate::motion::ButtonTransform),
) -> Result<()> {
    if failed {
        let icons = camera_icons()?;
        let icon_scale = transform.scale;
        let ink = blend_rgb([190; 3], WHITE, hover);
        canvas.morph_icon(
            1.0,
            (icons, 1),
            transform.point((244.0, mid - 15.0)),
            (icon_scale, 0.0, ink),
        );
        canvas.label(error, (244.0, mid + 4.0), (11.0, WHITE))?;
        canvas.label(retry, (244.0, mid + 18.0), (10.5, [153; 3]))?;
    } else if overlay > 0.0 {
        let icons = camera_icons()?;
        canvas.target.opacity *= overlay;
        let icon_scale = transform.scale;
        let ink = blend_rgb([85; 3], [155; 3], hover);
        canvas.morph_icon(
            1.4,
            (icons, 0),
            transform.point((244.0, mid - 1.0)),
            (icon_scale, 0.0, ink),
        );
    }
    Ok(())
}

fn paint_surface(
    canvas: &mut Canvas<'_>,
    buffers: &mut CameraBuffers,
    (camera, height, mut pose): (&super::camera::Camera, f64, Pose),
    (hover, press_scale, glass, radius): (f64, f64, bool, f64),
) -> Result<()> {
    if pose.alpha > 0.0
        && let Some(image) = camera.image()
    {
        pose.zoom *= 1.0 + (1.0 - press_scale) * 0.6;
        return paint_image(&mut canvas.target, buffers, image, (height, pose, radius));
    }
    buffers.release();
    if glass {
        canvas.glass_box(
            [0.0, 0.0, 488.0, height],
            radius,
            (0.20 + 0.06 * hover, 0.15 + 0.12 * hover),
        );
        return Ok(());
    }
    let idle = if camera.failed { [16; 3] } else { [26; 3] };
    let fill = blend_rgb(idle, if camera.failed { [24; 3] } else { [34; 3] }, hover);
    if hover > 0.0 {
        canvas.fill(
            [0.0, 0.0, 488.0, height],
            radius,
            blend_rgb(idle, [68; 3], hover),
        );
        canvas.fill(
            [1.0, 1.0, 486.0, (height - 2.0).max(0.0)],
            radius - 1.0,
            fill,
        );
    } else {
        canvas.fill([0.0, 0.0, 488.0, height], radius, fill);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Sample {
    a: usize,
    b: usize,
    weight: u32,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Coordinates clamp to validated capture dimensions and 8-bit weights"
)]
fn sample(pos: f64, count: u32, stride: usize) -> Sample {
    let last = count - 1;
    let v = pos.clamp(0.0, f64::from(last));
    let a = v as u32;
    Sample {
        a: a as usize * stride,
        b: (a + 1).min(last) as usize * stride,
        weight: (v.fract() * 256.0).round() as u32,
    }
}

#[cfg(test)]
fn interpolate(src: &[u8], col: Sample, row: Sample, channel: usize) -> u32 {
    let line = |base: usize| {
        u32::from(src[base + col.a + channel]) * (256 - col.weight)
            + u32::from(src[base + col.b + channel]) * col.weight
    };
    (line(row.a) * (256 - row.weight) + line(row.b) * row.weight + 32768) >> 16
}

// Reuse the two horizontal samples as the zoomed image crosses scanlines.
// Keep eight fractional bits through both passes so only the final RGB rounds.
struct Column {
    sample: Sample,
    edge: f64,
    upper: [u32; 3],
    lower: [u32; 3],
}

impl Column {
    fn horizontal(&self, pixels: &[[u8; 4]]) -> [u32; 3] {
        let Sample { a, b, weight } = self.sample;
        let first = pixels[a];
        let second = pixels[b];
        let channel =
            |i: usize| u32::from(first[i]) * (256 - weight) + u32::from(second[i]) * weight;
        [channel(2), channel(1), channel(0)]
    }

    fn color(&self, weight: u32, fade: &[u8; 256]) -> [u8; 3] {
        let channel = |i: usize| {
            let sum = self.upper[i] * (256 - weight) + self.lower[i] * weight;
            fade[((sum + 32768) >> 16) as usize]
        };
        [channel(0), channel(1), channel(2)]
    }
}

fn refresh_rows(columns: &mut [Column], src: &[[u8; 4]], row: Sample, previous: Option<Sample>) {
    if previous.is_some_and(|last| last.a == row.a) {
        return;
    }
    let reuse = previous.is_some_and(|last| last.b == row.a);
    let upper = &src[row.a..];
    let lower = &src[row.b..];
    for col in columns {
        col.upper = if reuse {
            col.lower
        } else {
            col.horizontal(upper)
        };
        col.lower = col.horizontal(lower);
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Sigma is bounded by the 16 DIP starting radius and target scale"
)]
fn blur_in_place((w, h): (u32, u32), sigma: f64, buffers: &mut CameraBuffers) -> Result<()> {
    // Match the variance of WPF's Gaussian with a sliding box of radius r:
    // sigma² = r(r+1)/3.
    let radius = ((3.0 * sigma * sigma + 0.25).sqrt() - 0.5).round() as i32;
    let dims = [i32::try_from(w)?, i32::try_from(h)?, radius];
    let len = w as usize * h as usize * 4;
    buffers.blur_scratch.resize(len, 0);
    box_blur_horizontal(
        &buffers.blur_out[..len],
        &mut buffers.blur_scratch[..len],
        dims,
    )?;
    box_blur_vertical(
        &buffers.blur_scratch[..len],
        &mut buffers.blur_out[..len],
        dims,
    )?;
    Ok(())
}

#[cfg(test)]
fn blur(bgra: &[u8], size: (u32, u32), sigma: f64) -> Result<Vec<u8>> {
    let mut buffers = CameraBuffers::default();
    buffers.blur_out.extend_from_slice(bgra);
    blur_in_place(size, sigma, &mut buffers)?;
    Ok(buffers.blur_out)
}

fn paint_image(
    target: &mut Target<'_>,
    buffers: &mut CameraBuffers,
    (bgra, (w, h)): (&[u8], (u32, u32)),
    (height, pose, radius): (f64, Pose, f64),
) -> Result<()> {
    let factor = (488.0 / f64::from(w)).max(height / f64::from(h)) * pose.zoom;
    let sigma = pose.blur * target.scale / 3.0;
    if sigma >= 0.5 {
        return paint_blurred_panel(
            target,
            buffers,
            (bgra, (w, h)),
            (height, factor, pose, sigma, radius),
        );
    }
    sample_rows(
        target,
        (bgra, (w, h)),
        (height, factor, pose, radius),
        &mut buffers.columns,
    );
    Ok(())
}

fn corner_distance(edge_x: f64, edge_y: f64) -> f64 {
    if edge_x > 0.0 && edge_y > 0.0 {
        (edge_x * edge_x + edge_y * edge_y).sqrt()
    } else {
        edge_x.max(edge_y)
    }
}

fn fade_table(alpha: f64) -> [u8; 256] {
    let mut table = [0; 256];
    for value in 0..=255u8 {
        table[usize::from(value)] = byte(26.0 + (f64::from(value) - 26.0) * alpha);
    }
    table
}

fn put_sample(target: &mut Target<'_>, point: (u32, u32), color: [u8; 3], coverage: f64) {
    if coverage >= 1.0 && target.opacity >= 1.0 {
        target.image.get_pixel_mut(point.0, point.1).0[..3].copy_from_slice(&color);
    } else {
        target.blend(point, color, coverage);
    }
}

fn clipped_rect(target: &Target<'_>) -> super::clock::Clip {
    super::clock::Clip {
        left: target.clip.left,
        top: target.clip.top,
        right: target.clip.right.min(target.image.width()),
        bottom: target.clip.bottom.min(target.image.height()),
    }
}

fn sample_columns_into(
    target: &Target<'_>,
    clip: super::clock::Clip,
    (w, factor, offset_x, r): (u32, f64, f64, f64),
    columns: &mut Vec<Column>,
) {
    columns.clear();
    columns.extend((clip.left..clip.right).map(|x| {
        let dx = (f64::from(x) + 0.5) / target.scale - target.origin.0 - 244.0;
        Column {
            sample: sample((dx - offset_x) / factor + f64::from(w) * 0.5 - 0.5, w, 1),
            edge: dx.abs() - 244.0 + r,
            upper: [0; 3],
            lower: [0; 3],
        }
    }));
}

fn downsample_panel(
    target: &Target<'_>,
    (src, (w, h)): (&[u8], (u32, u32)),
    (height, factor, pose, radius): (f64, f64, Pose, f64),
    buffers: &mut CameraBuffers,
) -> (u32, u32) {
    let clip = clipped_rect(target);
    let cw = clip.right.saturating_sub(clip.left);
    let ch = clip.bottom.saturating_sub(clip.top);
    if cw == 0 || ch == 0 {
        return (0, 0);
    }
    let pixels = src.as_chunks::<4>().0;
    let r = radius.min(height * 0.5);
    let offset_x = (f64::from(w) * factor / pose.zoom - 488.0) * 0.5;
    let offset_y = (f64::from(h) * factor / pose.zoom - height) * 0.5;
    let color_map = fade_table(pose.alpha);
    sample_columns_into(target, clip, (w, factor, offset_x, r), &mut buffers.columns);
    buffers.blur_out.resize(cw as usize * ch as usize * 4, 0);
    let mut previous = None;
    for (row_idx, y) in (clip.top..clip.bottom).enumerate() {
        let dy = (f64::from(y) + 0.5) / target.scale - target.origin.1 - height * 0.5;
        let row = sample(
            (dy - offset_y) / factor + f64::from(h) * 0.5 - 0.5,
            h,
            w as usize,
        );
        refresh_rows(&mut buffers.columns, pixels, row, previous);
        previous = Some(row);
        let dst = &mut buffers.blur_out[row_idx * cw as usize * 4..(row_idx + 1) * cw as usize * 4];
        for (px, col) in dst.as_chunks_mut::<4>().0.iter_mut().zip(&buffers.columns) {
            let rgb = col.color(row.weight, &color_map);
            px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    (cw, ch)
}

fn composite_panel(
    target: &mut Target<'_>,
    (panel, cw): (&[u8], usize),
    columns: &[Column],
    (height, r): (f64, f64),
) {
    let clip = clipped_rect(target);
    let scale = target.scale;
    for (row_idx, y) in (clip.top..clip.bottom).enumerate() {
        let dy = (f64::from(y) + 0.5) / scale - target.origin.1 - height * 0.5;
        let edge_y = dy.abs() - height * 0.5 + r;
        let row_bytes = &panel[row_idx * cw * 4..(row_idx + 1) * cw * 4];
        for ((x, col), px) in (clip.left..clip.right)
            .zip(columns)
            .zip(row_bytes.as_chunks::<4>().0)
        {
            let dist = corner_distance(col.edge, edge_y);
            let coverage = (0.5 + (r - dist) * scale).clamp(0.0, 1.0);
            if coverage > 0.0 {
                put_sample(target, (x, y), [px[0], px[1], px[2]], coverage);
            }
        }
    }
}

fn paint_blurred_panel(
    target: &mut Target<'_>,
    buffers: &mut CameraBuffers,
    source: (&[u8], (u32, u32)),
    (height, factor, pose, sigma, radius): (f64, f64, Pose, f64, f64),
) -> Result<()> {
    let (cw, ch) = downsample_panel(target, source, (height, factor, pose, radius), buffers);
    if cw == 0 || ch == 0 {
        return Ok(());
    }
    blur_in_place((cw, ch), sigma, buffers)?;
    let r = radius.min(height * 0.5);
    composite_panel(
        target,
        (&buffers.blur_out, cw as usize),
        &buffers.columns,
        (height, r),
    );
    Ok(())
}

fn sample_rows(
    target: &mut Target<'_>,
    (src, (w, h)): (&[u8], (u32, u32)),
    (height, factor, pose, radius): (f64, f64, Pose, f64),
    columns: &mut Vec<Column>,
) {
    let pixels = src.as_chunks::<4>().0;
    let mut previous = None;
    let scale = target.scale;
    let clip = clipped_rect(target);
    let r = radius.min(height * 0.5);
    // WPF arranges the oversized Image at the leading edge of its Grid.
    // Zoom is around the image centre, while clipping is in the parent panel.
    let offset_x = (f64::from(w) * factor / pose.zoom - 488.0) * 0.5;
    let offset_y = (f64::from(h) * factor / pose.zoom - height) * 0.5;
    let color_map = fade_table(pose.alpha);
    sample_columns_into(target, clip, (w, factor, offset_x, r), columns);
    for y in clip.top..clip.bottom {
        let dy = (f64::from(y) + 0.5) / scale - target.origin.1 - height * 0.5;
        let row = sample(
            (dy - offset_y) / factor + f64::from(h) * 0.5 - 0.5,
            h,
            w as usize,
        );
        refresh_rows(columns, pixels, row, previous);
        previous = Some(row);
        let edge_y = dy.abs() - height * 0.5 + r;
        for (x, col) in (clip.left..clip.right).zip(columns.iter()) {
            let dist = corner_distance(col.edge, edge_y);
            let coverage = (0.5 + (r - dist) * scale).clamp(0.0, 1.0);
            if coverage > 0.0 {
                put_sample(target, (x, y), col.color(row.weight, &color_map), coverage);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use image::RgbaImage;

    #[test]
    fn camera_scanlines_match_bilinear_sampling_during_zoom_and_fade() {
        let input: Vec<u8> = (0u8..=255).cycle().take(19 * 11 * 4).collect();
        for (scale, zoom, alpha, opacity) in [
            (1.0, 1.0, 1.0, 1.0),
            (1.25, 1.032, 0.38, 1.0),
            (1.5, 1.06, 0.75, 0.46),
        ] {
            let mut actual = RgbaImage::from_pixel(750, 112, image::Rgba([19, 53, 72, 89]));
            let mut expected = actual.clone();
            let clip = super::super::clock::Clip {
                left: 4,
                top: 5,
                right: 742,
                bottom: 108,
            };
            let mut target = Target {
                clip,
                image: &mut actual,
                origin: (7.25, 5.5),
                scale,
                opacity,
            };
            let pose = Pose {
                alpha,
                zoom,
                overlay: 0.0,
                blur: 0.0,
            };
            let height = 64.5;
            let factor = 488.0 * zoom / 19.0;
            let mut columns = Vec::new();
            let radius = crate::motion::ButtonTransform::scaled(zoom).radius(16.0);
            sample_rows(
                &mut target,
                (&input, (19, 11)),
                (height, factor, pose, radius),
                &mut columns,
            );

            target.image = &mut expected;
            let table = fade_table(alpha);
            let offset = (11.0 * factor / zoom - height) * 0.5;
            for y in clip.top..clip.bottom {
                let dy = (f64::from(y) + 0.5) / scale - target.origin.1 - height * 0.5;
                let row = sample((dy - offset) / factor + 5.0, 11, 19 * 4);
                for x in clip.left..clip.right {
                    let dx = (f64::from(x) + 0.5) / scale - target.origin.0 - 244.0;
                    let col = sample(dx / factor + 9.0, 19, 4);
                    let dist = corner_distance(
                        dx.abs() - 244.0 + radius,
                        dy.abs() - height * 0.5 + radius,
                    );
                    let coverage = (0.5 + (radius - dist) * scale).clamp(0.0, 1.0);
                    let color = [2, 1, 0]
                        .map(|channel| table[interpolate(&input, col, row, channel) as usize]);
                    target.blend((x, y), color, coverage);
                }
            }
            assert!(
                actual == expected,
                "camera sampling at scale {scale}, zoom {zoom}"
            );
        }
    }

    #[test]
    fn blur_preserves_solid_color_and_the_original_capture() -> Result<()> {
        let bytes = [5, 19, 225, 255].repeat(320 * 240);
        let pixels = blur(&bytes, (320, 240), 3.4)?;
        assert_eq!(pixels, bytes);
        let mut edge = vec![0; 320 * 240 * 4];
        edge[320 * 120 * 4..].fill(255);
        let soft = blur(&edge, (320, 240), 3.4)?;
        assert!((1..255).contains(&soft[320 * 120 * 4]));
        assert_eq!(edge[320 * 120 * 4], 255);
        Ok(())
    }

    #[test]
    fn leading_crop_and_channel_order_preserve_round_corners() -> Result<()> {
        let mut image = RgbaImage::new(488, 276);
        let mut target = Target {
            clip: super::super::clock::Clip {
                left: 0,
                top: 0,
                right: 488,
                bottom: 276,
            },
            image: &mut image,
            origin: (0.0, 0.0),
            scale: 1.0,
            opacity: 1.0,
        };
        let bgra = [
            [0, 0, 0, 255],
            [1, 8, 200, 255],
            [1, 8, 200, 255],
            [0, 0, 0, 255],
        ]
        .concat();
        let pose = Pose {
            alpha: 1.0,
            zoom: 1.0,
            overlay: 0.0,
            blur: 0.0,
        };
        let mut buffers = CameraBuffers::default();
        paint_image(
            &mut target,
            &mut buffers,
            (&bgra, (4, 1)),
            (276.0, pose, 16.0),
        )?;
        assert_eq!(&image.get_pixel(422, 138).0[..3], &[200, 8, 1]);
        assert_eq!(image.get_pixel(0, 0).0, [0; 4]);
        assert_eq!(image.get_pixel(12, 138).0, [0; 4]);
        Ok(())
    }

    fn test_target(image: &mut RgbaImage) -> Target<'_> {
        let clip = super::super::clock::Clip {
            left: 0,
            top: 0,
            right: image.width(),
            bottom: image.height(),
        };
        Target {
            clip,
            image,
            origin: (0.0, 0.0),
            scale: 1.0,
            opacity: 1.0,
        }
    }

    #[test]
    fn blurred_panel_reuses_buffers_and_preserves_round_corners() -> Result<()> {
        let mut image = RgbaImage::new(488, 276);
        let mut target = test_target(&mut image);
        let bgra = [5, 19, 225, 255].repeat(32 * 18);
        let pose = Pose {
            alpha: 1.0,
            zoom: 1.0,
            overlay: 0.0,
            blur: 9.0,
        };
        let caps = |b: &CameraBuffers| {
            (
                b.blur_scratch.capacity(),
                b.blur_out.capacity(),
                b.columns.capacity(),
            )
        };
        let mut buffers = CameraBuffers::default();
        paint_image(
            &mut target,
            &mut buffers,
            (&bgra, (32, 18)),
            (276.0, pose, 16.0),
        )?;
        let first = caps(&buffers);
        assert!(first.0 > 0 && first.1 > 0 && first.2 > 0);
        paint_image(
            &mut target,
            &mut buffers,
            (&bgra, (32, 18)),
            (276.0, pose, 16.0),
        )?;
        assert_eq!(caps(&buffers), first);
        assert_eq!(image.get_pixel(0, 0).0, [0; 4]);
        assert_eq!(&image.get_pixel(244, 138).0[..3], &[225, 19, 5]);
        buffers.release();
        assert_eq!(caps(&buffers), (0, 0, 0));
        Ok(())
    }
}
