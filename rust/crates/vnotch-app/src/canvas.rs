//! Shared drawing primitives for the layered window, in device independent pixels.
use super::Result;
use super::clock::Clip;
use super::render::byte;
use super::text::Font;
use image::RgbaImage;
use vnotch_core::glass::{DEFAULT_GLOW_FALLOFF, UiBatchBuilder, UiBatchStats, srgb_u8_to_f32};

pub type Color = [u8; 3];
pub type Rect = [f64; 4];
pub const WHITE: Color = [255; 3];

// Callers choose floor, ceil or round per edge. Negative coordinates fall
// outside the drawable surface and clip to its first pixel.
pub fn pixel_bound(value: f64) -> u32 {
    vnotch_core::platform::round_to_i32_ties_even(value.trunc())
        .max(0)
        .unsigned_abs()
}

// Native surfaces and lists use 32-bit dimensions even on x64.
pub fn layout_count(value: usize) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

pub fn same_rect(left: Rect, right: Rect) -> bool {
    left.into_iter()
        .zip(right)
        .all(|(a, b)| (a - b).abs() <= f64::EPSILON)
}

pub struct Target<'a> {
    pub clip: Clip,
    pub image: &'a mut RgbaImage,
    pub origin: (f64, f64),
    pub scale: f64,
    pub opacity: f64,
}

pub struct Canvas<'a> {
    pub target: Target<'a>,
    pub font: &'a mut Font,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_bounds_keep_the_edge_rounding_selected_by_the_caller() {
        assert_eq!(pixel_bound(-12.5), 0);
        assert_eq!(pixel_bound(3.9), 3);
        assert_eq!(pixel_bound(2.5_f64.round()), 3);
        assert_eq!(pixel_bound(2.5_f64.round_ties_even()), 2);
        assert_eq!(pixel_bound(f64::NAN), 0);
        assert_eq!(layout_count(1234), 1234.);
        assert!(same_rect([0.; 4], [-0.; 4]));
        assert!(!same_rect([0.; 4], [0.125; 4]));
    }

    #[test]
    fn filled_spans_preserve_rounded_edges_opacity_and_clipping() -> Result<()> {
        let mut font = Font::new(120)?;
        for opacity in [0.0, 0.43, 1.0] {
            let mut image = RgbaImage::from_pixel(120, 100, image::Rgba([18, 32, 50, 200]));
            let clip = Clip {
                left: 4,
                right: 111,
                top: 3,
                bottom: 97,
            };
            let mut canvas = Canvas {
                target: Target {
                    clip,
                    image: &mut image,
                    origin: (0.0, 0.0),
                    scale: 1.25,
                    opacity,
                },
                font: &mut font,
            };
            canvas.fill([-2.0, 1.6, 92.0, 72.0], 16.0, [26; 3]);
            for (x, y, pixel) in image.enumerate_pixels() {
                let dx = (f64::from(x) + 0.5 - 55.0).abs() - 37.5;
                let dy = (f64::from(y) + 0.5 - 47.0).abs() - 25.0;
                let distance = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
                let weight = if clip.contains(x, y) {
                    (20.5 - distance).clamp(0.0, 1.0) * opacity
                } else {
                    0.0
                };
                let mut expected = [18, 32, 50, 200];
                for channel in &mut expected[..3] {
                    *channel = byte(f64::from(*channel) + (26.0 - f64::from(*channel)) * weight);
                }
                assert_eq!(pixel.0, expected, "{x}/{y}");
            }
        }
        Ok(())
    }

    #[test]
    fn transparent_incoming_controls_preserve_outgoing_media() {
        let mut image = RgbaImage::from_pixel(1, 1, image::Rgba([128, 64, 32, 0]));
        let mut target = Target {
            clip: Clip {
                left: 0,
                top: 0,
                right: 1,
                bottom: 1,
            },
            image: &mut image,
            scale: 1.0,
            origin: (0.0, 0.0),
            opacity: 0.0,
        };
        target.blend((0, 0), WHITE, 1.0);
        assert_eq!(target.image.get_pixel(0, 0)[0], 128);
        target.opacity = 0.5;
        target.blend((0, 0), [0; 3], 1.0);
        assert_eq!(target.image.get_pixel(0, 0)[0], 64);
    }

    #[test]
    fn glass_pill_never_modifies_pixels_outside_its_sdf_at_any_dpi() -> Result<()> {
        let rect = [24.0, 18.0, 110.0, 36.0];
        let bg = [12, 14, 18, 255];
        for dpi in [96_u32, 120, 144, 192] {
            let mut font = Font::new(dpi)?;
            let scale = f64::from(dpi) / 96.0;
            let mut image = RgbaImage::from_pixel(320, 140, image::Rgba(bg));
            let clip = Clip {
                left: 0,
                top: 0,
                right: 320,
                bottom: 140,
            };
            let mut canvas = Canvas {
                target: Target {
                    clip,
                    image: &mut image,
                    origin: (0.0, 0.0),
                    scale,
                    opacity: 1.0,
                },
                font: &mut font,
            };
            canvas.glass_pill(rect, rect[3] * 0.5, ([20; 3], 1.0));
            let edges = [
                rect[0] * scale,
                rect[1] * scale,
                (rect[0] + rect[2]) * scale,
                (rect[1] + rect[3]) * scale,
            ];
            let r = rect[3] * 0.5 * scale;
            for (x, y, px) in image.enumerate_pixels() {
                if rounded_sdf((f64::from(x) + 0.5, f64::from(y) + 0.5), edges, r) >= 0.5 {
                    assert_eq!(px.0, bg, "bleed at dpi={dpi} ({x},{y})");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn fill_polygon_star_has_smooth_monotonic_interior_without_zebra_banding() -> Result<()> {
        let star = [
            [12.0, 2.0],
            [15.09, 8.26],
            [22.0, 9.27],
            [17.0, 14.14],
            [18.18, 21.02],
            [12.0, 17.77],
            [5.82, 21.02],
            [7.0, 14.14],
            [2.0, 9.27],
            [8.91, 8.26],
        ];
        for dpi in [96_u32, 120, 144, 192] {
            let mut font = Font::new(dpi)?;
            let scale = f64::from(dpi) / 96.0;
            let pts = star.map(|[x, y]| [30.0 + (x - 12.0) * 2.2, 30.0 + (y - 11.51) * 2.2]);
            let mut image = RgbaImage::from_pixel(160, 160, image::Rgba([8, 8, 8, 255]));
            let clip = Clip {
                left: 0,
                top: 0,
                right: 160,
                bottom: 160,
            };
            let mut canvas = Canvas {
                target: Target {
                    clip,
                    image: &mut image,
                    origin: (0.0, 0.0),
                    scale,
                    opacity: 1.0,
                },
                font: &mut font,
            };
            canvas.fill_polygon(&pts, [255, 200, 61]);
            let cx = pixel_bound((30.0 * scale).round());
            let (y0, y1) = (
                pixel_bound((26.0 * scale).round()),
                pixel_bound((35.0 * scale).round()),
            );
            for row in y0..=y1 {
                assert_eq!(
                    image.get_pixel(cx, row).0,
                    [255, 200, 61, 255],
                    "dpi={dpi} row={row}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn draw_label_faded_softens_clip_edges_and_matches_draw_label_when_zero() -> Result<()> {
        fn target(image: &mut RgbaImage, clip: Clip) -> Target<'_> {
            Target {
                clip,
                image,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            }
        }
        let mut font = Font::new(96)?;
        let label = font.label("WWWWWWWWWWWWWWWW", 14.0)?;
        let clip = Clip {
            left: 10,
            top: 0,
            right: 90,
            bottom: 40,
        };
        let mut plain = RgbaImage::from_pixel(100, 40, image::Rgba([0, 0, 0, 255]));
        let (mut zero, mut faded) = (plain.clone(), plain.clone());
        let center = (10.0 + label.advance * 0.5, 20.0);
        target(&mut plain, clip).draw_label(label, center, WHITE)?;
        target(&mut zero, clip).draw_label_faded(label, (center, (0.0, 0.0)), WHITE)?;
        assert_eq!(plain, zero);
        target(&mut faded, clip).draw_label_faded(label, (center, (14.0, 18.0)), WHITE)?;
        let sum = |img: &RgbaImage, xs: std::ops::Range<u32>| -> u64 {
            xs.flat_map(|x| (0..40).map(move |y| u64::from(img.get_pixel(x, y)[0])))
                .sum()
        };
        assert!(sum(&faded, 80..90) < sum(&plain, 80..90));
        assert!(sum(&faded, 10..20) < sum(&plain, 10..20));
        assert_eq!(sum(&faded, 35..65), sum(&plain, 35..65));
        Ok(())
    }

    #[test]
    fn subpixel_faded_label_glides_monotonically_at_every_fractional_step() -> Result<()> {
        let mut font = Font::new(96)?;
        let label = font.label("Sóng Gió", 14.0)?;
        let clip = Clip {
            left: 4,
            top: 0,
            right: 120,
            bottom: 40,
        };
        let mut prev_centroid = f64::INFINITY;
        let mut prev_img = None;
        for step in 0..8 {
            let mut img = RgbaImage::from_pixel(124, 40, image::Rgba([0, 0, 0, 255]));
            let shift = -f64::from(step) * 0.125;
            let center = (20.0 + label.advance * 0.5 + shift, 20.0);
            Target {
                clip,
                image: &mut img,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            }
            .draw_label_faded(label, (center, (0.0, 18.0)), WHITE)?;
            if let Some(prev) = &prev_img {
                assert_ne!(img, *prev, "step {step} stalled without subpixel change");
            }
            let (mut weighted, mut total) = (0.0, 0.0);
            for (x, _, px) in img.enumerate_pixels() {
                let v = f64::from(px[0]);
                weighted += f64::from(x) * v;
                total += v;
            }
            let centroid = weighted / total;
            assert!(centroid < prev_centroid, "centroid did not move at {step}");
            prev_centroid = centroid;
            prev_img = Some(img);
        }
        let f0 = edge_fade_factor(4, clip, 1.0, (0.0, 18.0));
        let f1 = edge_fade_factor(4, clip, 1.0, (0.25, 18.0));
        let f2 = edge_fade_factor(4, clip, 1.0, (0.55, 18.0));
        assert!(f0 > f1 && f1 > f2 && (f0 - f2) < 0.12);
        Ok(())
    }

    #[test]
    fn unrotated_icon_matches_rotated_path_and_clips_bounds() -> Result<()> {
        let mut atlas = image::GrayImage::new(160, 80);
        for y in 16..64 {
            for x in 16..64 {
                let sample = u8::try_from((x * 3 + y * 5) % 256)?;
                atlas.put_pixel(80 + x, y, image::Luma([sample]));
            }
        }
        let mut font = Font::new(96)?;
        let clip = Clip {
            left: 12,
            top: 8,
            right: 48,
            bottom: 44,
        };
        let mut fast = RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 255]));
        let mut reference = fast.clone();
        let target_cfg = (clip, (5.25, 3.75), 1.25, 0.8);
        let mut canvas = Canvas {
            target: Target {
                clip: target_cfg.0,
                image: &mut fast,
                origin: target_cfg.1,
                scale: target_cfg.2,
                opacity: target_cfg.3,
            },
            font: &mut font,
        };
        canvas.icon((&atlas, 1), (20.3, 18.7), (1.6, 0.0, WHITE));
        let mut ref_target = Target {
            clip: target_cfg.0,
            image: &mut reference,
            origin: target_cfg.1,
            scale: target_cfg.2,
            opacity: target_cfg.3,
        };
        let geom = (
            (5.25 + 20.3) * 1.25,
            (3.75 + 18.7) * 1.25,
            4.0 / (1.6 * 1.25),
        );
        icon_rotated(&mut ref_target, (&atlas, 1), clip, (geom, 0.0, WHITE));
        assert_eq!(fast, reference);
        Ok(())
    }

    #[test]
    fn trimmed_fast_paths_fitting_text_and_ellipsizes_overflow() -> Result<()> {
        let mut font = Font::new(96)?;
        let mut image = RgbaImage::new(1, 1);
        let mut canvas = Canvas {
            target: Target {
                clip: Clip::default(),
                image: &mut image,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            },
            font: &mut font,
        };
        assert_eq!(canvas.trimmed("", 40.0, 12.0)?, "");
        assert_eq!(canvas.trimmed("Short", 200.0, 12.0)?, "Short");
        let clipped =
            canvas.trimmed("A very long label that overflows narrow width", 40.0, 12.0)?;
        assert!(clipped.ends_with('…'));
        Ok(())
    }

    #[test]
    fn batched_canvas_collapses_two_thousand_mixed_primitives_into_two_draw_calls() -> Result<()> {
        let mut font = Font::new(96)?;
        let mut image = RgbaImage::new(512, 256);
        let clip = Clip {
            left: 0,
            top: 0,
            right: 512,
            bottom: 256,
        };
        let mut batch = UiBatchBuilder::with_capacity(2048, 4);
        let mut canvas = Canvas {
            target: Target {
                clip,
                image: &mut image,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            },
            font: &mut font,
        };

        let emit = |c: &mut Canvas<'_>, b: &mut UiBatchBuilder| {
            let mut batched = c.with_batch(b);
            for i in 0_u16..400 {
                let x = f64::from(i % 20) * 24.0 + 4.0;
                let y = f64::from(i / 20) * 12.0 + 4.0;
                let rect = [x, y, 20.0, 10.0];
                batched.radial_glow((x + 10.0, y + 5.0), 8.0, [0, 0, 0]);
                batched.glass_pill(rect, 5.0, ([24, 28, 36], 0.9));
                batched.fill([x + 2.0, y + 2.0, 16.0, 6.0], 3.0, [60, 120, 220]);
                batched.rounded_ring(rect, 5.0, (1.0, WHITE));
                batched.icon_quad(
                    (1, 16, u32::from(i % 16)),
                    (x + 10.0, y + 5.0),
                    (0.8, WHITE),
                );
            }
            batched.stats()
        };

        let first = emit(&mut canvas, &mut batch);
        assert_eq!(first.instance_count, 2000);
        assert!(
            first.draw_calls <= 2,
            "expected <= 2 draw calls, got {}",
            first.draw_calls
        );

        let inst_ptr = batch.instances().as_ptr();
        let inst_cap = batch.instance_capacity();
        let batch_ptr = batch.batches().as_ptr();
        let batch_cap = batch.batch_capacity();

        for _ in 0..4 {
            batch.clear();
            let stats = emit(&mut canvas, &mut batch);
            assert_eq!(stats.instance_count, 2000);
            assert!(stats.draw_calls <= 2);
            assert_eq!(batch.instances().as_ptr(), inst_ptr);
            assert_eq!(batch.instance_capacity(), inst_cap);
            assert_eq!(batch.batches().as_ptr(), batch_ptr);
            assert_eq!(batch.batch_capacity(), batch_cap);
        }
        Ok(())
    }

    #[test]
    fn batched_canvas_cpu_mirror_matches_plain_canvas_bit_for_bit() -> Result<()> {
        let mut font = Font::new(96)?;
        let clip = Clip {
            left: 0,
            top: 0,
            right: 160,
            bottom: 100,
        };
        let mut plain_img = RgbaImage::from_pixel(160, 100, image::Rgba([14, 18, 24, 255]));
        let mut mirrored_img = plain_img.clone();

        {
            let mut plain = Canvas {
                target: Target {
                    clip,
                    image: &mut plain_img,
                    origin: (4.0, 6.0),
                    scale: 1.25,
                    opacity: 0.9,
                },
                font: &mut font,
            };
            plain.radial_glow((40.0, 32.0), 22.0, [240, 120, 40]);
            plain.glass_pill([10.0, 10.0, 80.0, 28.0], 14.0, ([24, 28, 36], 0.85));
            plain.gradient(
                [14.0, 44.0, 72.0, 24.0],
                8.0,
                ([40, 90, 200], [30, 70, 170], [20, 40, 110]),
            );
            plain.glass_box([92.0, 10.0, 28.0, 58.0], 6.0, (0.35, 0.25));
            plain.rounded_ring([10.0, 10.0, 80.0, 28.0], 14.0, (1.0, WHITE));
        }

        let mut batch = UiBatchBuilder::new();
        {
            let mut canvas = Canvas {
                target: Target {
                    clip,
                    image: &mut mirrored_img,
                    origin: (4.0, 6.0),
                    scale: 1.25,
                    opacity: 0.9,
                },
                font: &mut font,
            };
            let mut batched = canvas.with_batch_and_cpu(&mut batch);
            batched.radial_glow((40.0, 32.0), 22.0, [240, 120, 40]);
            batched.glass_pill([10.0, 10.0, 80.0, 28.0], 14.0, ([24, 28, 36], 0.85));
            batched.gradient(
                [14.0, 44.0, 72.0, 24.0],
                8.0,
                ([40, 90, 200], [30, 70, 170], [20, 40, 110]),
            );
            batched.glass_box([92.0, 10.0, 28.0, 58.0], 6.0, (0.35, 0.25));
            batched.rounded_ring([10.0, 10.0, 80.0, 28.0], 14.0, (1.0, WHITE));
        }

        assert_eq!(plain_img, mirrored_img);
        assert_eq!(batch.instance_count(), 5);
        assert_eq!(batch.draw_call_count(), 1);
        Ok(())
    }

    fn label_centroid(img: &RgbaImage) -> (f64, f64) {
        let (mut sum_w, mut sum_x, mut sum_y) = (0.0, 0.0, 0.0);
        for (x, y, px) in img.enumerate_pixels() {
            let w = f64::from(px[0]);
            sum_w += w;
            sum_x += f64::from(x) * w;
            sum_y += f64::from(y) * w;
        }
        assert!(sum_w > 0.0, "expected rendered label ink");
        (sum_x / sum_w, sum_y / sum_w)
    }

    #[test]
    fn draw_label_glides_smoothly_in_both_x_and_y_subpixel_steps() -> Result<()> {
        let mut font = Font::new(96)?;
        let label = font.label("Ag 12:34", 13.0)?.clone();
        let clip = Clip {
            left: 0,
            top: 0,
            right: 140,
            bottom: 64,
        };
        let mut centers = Vec::new();
        for step in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let mut img = RgbaImage::from_pixel(140, 64, image::Rgba([0, 0, 0, 255]));
            let mut target = Target {
                clip,
                image: &mut img,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            };
            target.draw_label(&label, (60.0 + step, 30.0 + step), WHITE)?;
            centers.push(label_centroid(&img));
        }
        for pair in centers.windows(2) {
            let dx = pair[1].0 - pair[0].0;
            let dy = pair[1].1 - pair[0].1;
            assert!(dx > 0.15 && dx < 0.35, "expected smooth X step, got {dx}");
            assert!(dy > 0.15 && dy < 0.35, "expected smooth Y step, got {dy}");
        }
        assert!(((centers[4].0 - centers[0].0) - 1.0).abs() < 0.05);
        assert!(((centers[4].1 - centers[0].1) - 1.0).abs() < 0.05);
        Ok(())
    }

    #[test]
    fn menu_text_is_continuous_across_negative_x_boundary() -> Result<()> {
        let mut font = Font::menu(120, crate::text::Weight::Medium)?;
        let clip = Clip {
            left: 0,
            top: 0,
            right: 160,
            bottom: 48,
        };
        let mut xs = Vec::new();
        for x in [-0.25, 0.0, 0.25] {
            let mut img = RgbaImage::from_pixel(160, 48, image::Rgba([0, 0, 0, 255]));
            let mut canvas = Canvas {
                target: Target {
                    clip,
                    image: &mut img,
                    origin: (0.0, 0.0),
                    scale: 1.25,
                    opacity: 1.0,
                },
                font: &mut font,
            };
            canvas.menu_text("  Settings", (x, 20.0, 120.0), (13.0, WHITE))?;
            xs.push(label_centroid(&img).0);
        }
        let d0 = xs[1] - xs[0];
        let d1 = xs[2] - xs[1];
        assert!(d0 > 0.20 && d0 < 0.45, "negative x jump: d0={d0}");
        assert!(d1 > 0.20 && d1 < 0.45, "positive x jump: d1={d1}");
        assert!(
            (d0 - d1).abs() < 0.08,
            "asymmetric step across 0: {d0} vs {d1}"
        );
        Ok(())
    }
}

const ICON_SUBPIXELS: [f64; 4] = [0.125, 0.375, 0.625, 0.875];

fn trimmed_prefix(value: &str) -> &str {
    if value.len() <= 96 {
        return value;
    }
    value
        .char_indices()
        .nth(96)
        .map_or(value, |(end, _)| &value[..end])
}

fn prefix_cuts(prefix: &str) -> ([usize; 97], usize) {
    let mut cuts = [0usize; 97];
    let mut count = 0;
    for (idx, ch) in prefix.char_indices() {
        count += 1;
        cuts[count] = idx + ch.len_utf8();
    }
    (cuts, count)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Icon samples are bounded by their 80px atlas cell"
)]
fn icon_axis_samples(pixel: u32, center: f64, inv_unit: f64) -> ([usize; 4], usize) {
    let mut out = [0usize; 4];
    let mut count = 0;
    for sub in ICON_SUBPIXELS {
        let coord = 40.0 + (f64::from(pixel) + sub - center) * inv_unit;
        if (0.0..80.0).contains(&coord) {
            out[count] = coord as usize;
            count += 1;
        }
    }
    (out, count)
}

fn sum_icon_samples(
    raw: &[u8],
    (stride, atlas_x): (usize, usize),
    v_coords: &[usize],
    u_coords: &[usize],
) -> u32 {
    let mut sum = 0;
    for &v in v_coords {
        let base = v * stride + atlas_x;
        for &u in u_coords {
            sum += u32::from(raw[base + u]);
        }
    }
    sum
}

fn icon_unrotated(
    target: &mut Target<'_>,
    (icons, index): (&image::GrayImage, u32),
    bounds: Clip,
    (cx, cy, inv_unit, ink): (f64, f64, f64, Color),
) {
    let stride = icons.width() as usize;
    let atlas_x = index as usize * 80;
    let raw = icons.as_raw();
    for row in bounds.top..bounds.bottom {
        let (v_coords, v_count) = icon_axis_samples(row, cy, inv_unit);
        if v_count == 0 {
            continue;
        }
        for col in bounds.left..bounds.right {
            let (u_coords, u_count) = icon_axis_samples(col, cx, inv_unit);
            let sum = sum_icon_samples(
                raw,
                (stride, atlas_x),
                &v_coords[..v_count],
                &u_coords[..u_count],
            );
            if sum > 0 {
                target.blend((col, row), ink, f64::from(sum) / (16.0 * 255.0));
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Icon samples are bounded by their 80px atlas cell"
)]
fn sample_icon_rotated(
    (icons, index): (&image::GrayImage, u32),
    (col, row): (u32, u32),
    (cx, cy, inv_unit): (f64, f64, f64),
    (sin, cos): (f64, f64),
) -> u32 {
    let mut sum = 0;
    for sy in ICON_SUBPIXELS {
        let dy = (f64::from(row) + sy - cy) * inv_unit;
        let (dy_sin, dy_cos) = (dy * sin, dy * cos);
        for sx in ICON_SUBPIXELS {
            let dx = (f64::from(col) + sx - cx) * inv_unit;
            let u = 40.0 + dx * cos + dy_sin;
            let v = 40.0 + dy_cos - dx * sin;
            if (0.0..80.0).contains(&u) && (0.0..80.0).contains(&v) {
                sum += u32::from(icons.get_pixel(index * 80 + u as u32, v as u32)[0]);
            }
        }
    }
    sum
}

fn icon_rotated(
    target: &mut Target<'_>,
    atlas: (&image::GrayImage, u32),
    bounds: Clip,
    (geom, angle, ink): ((f64, f64, f64), f64, Color),
) {
    let trig = angle.sin_cos();
    for row in bounds.top..bounds.bottom {
        for col in bounds.left..bounds.right {
            let sum = sample_icon_rotated(atlas, (col, row), geom, trig);
            if sum > 0 {
                target.blend((col, row), ink, f64::from(sum) / (16.0 * 255.0));
            }
        }
    }
}

impl Canvas<'_> {
    pub fn with_font<'a>(&'a mut self, font: &'a mut Font) -> Canvas<'a> {
        Canvas {
            target: Target {
                image: self.target.image,
                clip: self.target.clip,
                origin: self.target.origin,
                scale: self.target.scale,
                opacity: self.target.opacity,
            },
            font,
        }
    }

    // WPF animates each control's opacity after composing its background,
    // border and content. Blend once against the original pixels in that area.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "All ranges intersect the current surface clip before indexing"
    )]
    pub fn group(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        let opacity = self.target.opacity;
        if opacity >= 1.0 {
            draw(self);
            return;
        }
        let target = &self.target;
        let [x, y, width, height] = rect;
        let left = (target.origin.0 + x) * target.scale;
        let top = (target.origin.1 + y) * target.scale;
        let x0 = (left as u32).max(target.clip.left);
        let x1 = (((left + width * target.scale).ceil()) as u32).min(target.clip.right);
        let y0 = (top as u32).max(target.clip.top);
        let y1 = (((top + height * target.scale).ceil()) as u32).min(target.clip.bottom);
        if x0 >= x1 || y0 >= y1 || opacity <= 0.0 {
            return;
        }
        let stride = target.image.width() as usize * 4;
        let row = |i: u32| {
            let start = i as usize * stride;
            start + x0 as usize * 4..start + x1 as usize * 4
        };
        let mut background = Vec::with_capacity(row(y0).len() * (y1 - y0) as usize);
        for i in y0..y1 {
            background.extend_from_slice(&target.image.as_raw()[row(i)]);
        }
        self.target.opacity = 1.0;
        draw(self);
        self.target.opacity = opacity;
        let weight = (opacity * 256.0).round() as u16;
        for (i, base) in (y0..y1).zip(background.chunks_exact(row(y0).len())) {
            for (channel, &old) in self.target.image.as_mut()[row(i)].iter_mut().zip(base) {
                let value = u16::from(*channel) * weight + u16::from(old) * (256 - weight);
                *channel = ((value + 128) >> 8) as u8;
            }
        }
    }

    pub fn menu_text(
        &mut self,
        value: &str,
        (x, y, width): (f64, f64, f64),
        style: (f32, Color),
    ) -> Result<()> {
        if value.is_empty() {
            return Ok(());
        }
        let scale = self.target.scale;
        if value.len() > 256 || self.font.label(value, style.0)?.advance > width * scale + 0.001 {
            return self.left(value, (x, y, width), style);
        }
        let label = self.font.label(value, style.0)?;
        let center = x + label.advance * 0.5 / scale;
        self.target.draw_label(label, (center, y), style.1)
    }

    pub fn left(
        &mut self,
        value: &str,
        (x, y, width): (f64, f64, f64),
        style: (f32, Color),
    ) -> Result<()> {
        let text = self.trimmed(value, width, style.0)?;
        if text.is_empty() {
            return Ok(());
        }
        let half = self.font.label(&text, style.0)?.advance / (2.0 * self.target.scale);
        self.label(&text, (x + half, y), style)
    }

    pub fn trimmed(&mut self, value: &str, width: f64, size: f32) -> Result<String> {
        let prefix = trimmed_prefix(value);
        if prefix.is_empty() {
            return Ok(String::new());
        }
        let limit = width * self.target.scale;
        if self.font.label(prefix, size)?.advance <= limit {
            return Ok(prefix.to_owned());
        }
        let (cuts, count) = prefix_cuts(prefix);
        let (mut lo, mut hi) = (0, count);
        let mut sample = String::with_capacity(prefix.len() + '…'.len_utf8());
        while hi > lo + 1 {
            let mid = usize::midpoint(lo, hi);
            sample.clear();
            sample.push_str(&prefix[..cuts[mid]]);
            sample.push('…');
            if self.font.label(&sample, size)?.advance > limit {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        sample.clear();
        sample.push_str(&prefix[..cuts[lo]]);
        sample.push('…');
        Ok(sample)
    }

    pub fn icon(
        &mut self,
        atlas: (&image::GrayImage, u32),
        (x, y): (f64, f64),
        (size, angle, ink): (f64, f64, Color),
    ) {
        let target = &mut self.target;
        let unit = size * target.scale;
        if target.opacity <= 0.0 || unit <= 0.0 {
            return;
        }
        let cx = (target.origin.0 + x) * target.scale;
        let cy = (target.origin.1 + y) * target.scale;
        let half = 10.0 * unit;
        let bounds = Clip {
            left: pixel_bound(cx - half).max(target.clip.left),
            top: pixel_bound(cy - half).max(target.clip.top),
            right: pixel_bound((cx + half).ceil())
                .min(target.clip.right)
                .min(target.image.width()),
            bottom: pixel_bound((cy + half).ceil())
                .min(target.clip.bottom)
                .min(target.image.height()),
        };
        if bounds.left >= bounds.right || bounds.top >= bounds.bottom {
            return;
        }
        let inv_unit = 4.0 / unit;
        if angle.abs() < 1e-6 {
            icon_unrotated(target, atlas, bounds, (cx, cy, inv_unit, ink));
        } else {
            icon_rotated(target, atlas, bounds, ((cx, cy, inv_unit), angle, ink));
        }
    }

    pub fn label(&mut self, text: &str, center: (f64, f64), style: (f32, Color)) -> Result<()> {
        let label = self.font.label(text, style.0)?;
        self.target.draw_label(label, center, style.1)
    }

    pub fn fill(&mut self, rect: Rect, radius: f64, color: Color) {
        self.gradient(rect, radius, (color, color, color));
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::too_many_lines,
        reason = "Pixel coordinates saturate at zero and clip to the surface"
    )]
    pub fn gradient(&mut self, rect: Rect, radius: f64, colors: (Color, Color, Color)) {
        let target = &mut self.target;
        let scale = target.scale;
        let [x, y, width, height] = rect;
        let left = (x + target.origin.0) * scale;
        let top = (y + target.origin.1) * scale;
        let right = left + width * scale;
        let bottom = top + height * scale;
        let r = scale * radius.min(width * 0.5).min(height * 0.5);
        let first = (left as u32).max(target.clip.left);
        let last = (right.ceil() as u32)
            .min(target.clip.right)
            .min(target.image.width());
        if first >= last || target.opacity <= 0.0 {
            return;
        }
        let rows = (top as u32).max(target.clip.top)
            ..(bottom.ceil() as u32)
                .min(target.clip.bottom)
                .min(target.image.height());
        for row in rows {
            let py = f64::from(row) + 0.5;
            let dy = (top + r - py).max(py - bottom + r);
            let fraction = ((py - top) / (bottom - top)).clamp(0.0, 1.0);
            let color = if fraction < 0.5 {
                tint(colors.0, colors.1, fraction * 2.0)
            } else {
                tint(colors.1, colors.2, fraction * 2.0 - 1.0)
            };
            // The full straight edge has uniform coverage between the corner arcs.
            let inset = if dy <= 0.0 { 0.5 } else { r.max(0.5) };
            let start = ((left + inset).ceil() as u32).clamp(first, last);
            let end = ((right - inset) as u32).clamp(start, last);
            target.fill_span(row, start..end, (color, (r + 0.5 - dy).clamp(0.0, 1.0)));
            for col in (first..start).chain(end..last) {
                let px = f64::from(col) + 0.5;
                let dx = (left + r - px).max(px - right + r);
                let distance = if dx > 0.0 && dy > 0.0 {
                    (dx * dx + dy * dy).sqrt()
                } else {
                    dx.max(dy)
                };
                target.blend((col, row), color, (r + 0.5 - distance).clamp(0.0, 1.0));
            }
        }
    }

    pub fn glass_pill(&mut self, rect: Rect, radius: f64, (base, rim_opacity): (Color, f64)) {
        let target = &mut self.target;
        let (edges, [first, y0, last, y1]) = pixel_edges(target, rect);
        if first >= last || y0 >= y1 || target.opacity <= 0.0 || rect[2] <= 0.0 || rect[3] <= 0.0 {
            return;
        }
        let r = target.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        let rim = rim_opacity.clamp(0.0, 1.0);
        for row in y0..y1 {
            paint_glass_row(target, row, (edges, [first, last], r), (base, rim));
        }
    }

    pub fn glass_box(&mut self, rect: Rect, radius: f64, (shade_alpha, rim_alpha): (f64, f64)) {
        let target = &mut self.target;
        let (edges, [first, y0, last, y1]) = pixel_edges(target, rect);
        if first >= last || y0 >= y1 || target.opacity <= 0.0 || rect[2] <= 0.0 || rect[3] <= 0.0 {
            return;
        }
        let r = target.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        let shade = (shade_alpha * target.opacity).clamp(0.0, 1.0);
        let rim = (rim_alpha * target.opacity).clamp(0.0, 1.0);
        for row in y0..y1 {
            paint_glass_box_row(target, row, (edges, [first, last], r), (shade, rim));
        }
    }

    pub fn rounded_ring(&mut self, rect: Rect, radius: f64, (thickness, color): (f64, Color)) {
        let target = &mut self.target;
        let (edges, [first, y0, last, y1]) = pixel_edges(target, rect);
        if first >= last || y0 >= y1 || target.opacity <= 0.0 || thickness <= 0.0 {
            return;
        }
        let r = target.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        let stroke = thickness * target.scale;
        for row in y0..y1 {
            paint_ring_row(target, row, (edges, [first, last], r), (stroke, color));
        }
    }

    pub fn fill_polygon(&mut self, points: &[[f64; 2]], color: Color) {
        let target = &mut self.target;
        if points.len() < 3 || target.opacity <= 0.0 {
            return;
        }
        let (device, [x0, y0, x1, y1]) = transform_points(target, points, 0.0);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let mut alpha = vec![0.0; (x1 - x0) as usize];
        let mut crossings = Vec::with_capacity(points.len());
        for row in y0..y1 {
            alpha.fill(0.0);
            for sub in [0.125, 0.375, 0.625, 0.875] {
                polygon_crossings(&device, f64::from(row) + sub, &mut crossings);
                cover_polygon_row(&mut alpha, (x0, x1), &crossings);
            }
            for (x, &cov) in (x0..x1).zip(&alpha) {
                if cov > 0.0 {
                    target.blend((x, row), color, cov.clamp(0.0, 1.0));
                }
            }
        }
    }

    pub fn radial_glow(&mut self, (cx, cy): (f64, f64), radius: f64, color: Color) {
        let target = &mut self.target;
        if radius <= 0.0 || target.opacity <= 0.0 {
            return;
        }
        let scale = target.scale;
        let (px, py) = (
            (cx + target.origin.0) * scale,
            (cy + target.origin.1) * scale,
        );
        let r = radius * scale;
        let x0 = pixel_bound((px - r).floor()).max(target.clip.left);
        let x1 = pixel_bound((px + r).ceil())
            .min(target.clip.right)
            .min(target.image.width());
        let y0 = pixel_bound((py - r).floor()).max(target.clip.top);
        let y1 = pixel_bound((py + r).ceil())
            .min(target.clip.bottom)
            .min(target.image.height());
        for row in y0..y1 {
            let dy = f64::from(row) + 0.5 - py;
            for col in x0..x1 {
                let d = (f64::from(col) + 0.5 - px).hypot(dy) / r;
                if d < 1.0 {
                    let edge = 1.0 - d * d;
                    target.blend((col, row), color, (-2.6 * d * d).exp() * edge * edge);
                }
            }
        }
    }

    pub fn stroke_polyline(&mut self, points: &[[f64; 2]], width: f64, color: Color) {
        let target = &mut self.target;
        if points.len() < 2 || width <= 0.0 || target.opacity <= 0.0 {
            return;
        }
        let half = width * 0.5 * target.scale;
        let (device, [x0, y0, x1, y1]) = transform_points(target, points, half + 1.0);
        for row in y0..y1 {
            let py = f64::from(row) + 0.5;
            for col in x0..x1 {
                let px = f64::from(col) + 0.5;
                let mut dist = f64::INFINITY;
                for seg in device.windows(2) {
                    dist = dist.min(segment_distance([px, py], seg[0], seg[1]));
                }
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    target.blend((col, row), color, cov);
                }
            }
        }
    }
}

fn pixel_edges(target: &Target<'_>, [x, y, width, height]: Rect) -> ([f64; 4], [u32; 4]) {
    let scale = target.scale;
    let left = (x + target.origin.0) * scale;
    let top = (y + target.origin.1) * scale;
    let right = left + width * scale;
    let bottom = top + height * scale;
    let first = pixel_bound(left.floor()).max(target.clip.left);
    let last = pixel_bound(right.ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 = pixel_bound(top.floor()).max(target.clip.top);
    let y1 = pixel_bound(bottom.ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    ([left, top, right, bottom], [first, y0, last, y1])
}

pub(crate) fn rounded_sdf(
    (px, py): (f64, f64),
    [left, top, right, bottom]: [f64; 4],
    radius: f64,
) -> f64 {
    let dx = (left + radius - px).max(px - right + radius);
    let dy = (top + radius - py).max(py - bottom + radius);
    let box_dist = if dx > 0.0 && dy > 0.0 {
        dx.hypot(dy)
    } else {
        dx.max(dy)
    };
    box_dist - radius
}

fn blend_glass_box_pixel(
    pixel: &mut [u8; 4],
    (outer, inner): (f64, f64),
    (shade_a, rim_a): (f64, f64),
) {
    let dark = (outer * shade_a).clamp(0.0, 1.0);
    let ring = ((outer - inner).max(0.0) * rim_a).clamp(0.0, 1.0);
    let keep = (1.0 - dark) * (1.0 - ring);
    let rim_ink = 255.0 * ring;
    for ch in &mut pixel[..3] {
        *ch = byte(f64::from(*ch) * keep + rim_ink);
    }
    pixel[3] = byte(255.0 - f64::from(255 - pixel[3]) * keep);
}

fn paint_glass_box_row(
    target: &mut Target<'_>,
    row: u32,
    (edges, [first, last], r): ([f64; 4], [u32; 2], f64),
    (shade, rim): (f64, f64),
) {
    let [left, top, right, bottom] = edges;
    let scale = target.scale;
    let py = f64::from(row) + 0.5;
    let dy = (top + r - py).max(py - bottom + r);
    let inset = if dy <= 0.0 {
        scale + 0.5
    } else {
        r.max(scale + 0.5)
    };
    let start = pixel_bound((left + inset).ceil()).clamp(first, last);
    let end = pixel_bound((right - inset).floor()).clamp(start, last);
    let stride = target.image.width() as usize;
    let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    let line = &mut pixels[row as usize * stride..][..stride];
    let span_sdf = dy - r;
    let span_outer = (0.5 - span_sdf).clamp(0.0, 1.0);
    if span_outer > 0.0 {
        let span_inner = (0.5 - (span_sdf + scale)).clamp(0.0, 1.0);
        for pixel in &mut line[start as usize..end as usize] {
            blend_glass_box_pixel(pixel, (span_outer, span_inner), (shade, rim));
        }
    }
    for col in (first..start).chain(end..last) {
        let sdf = rounded_sdf((f64::from(col) + 0.5, py), edges, r);
        let outer = (0.5 - sdf).clamp(0.0, 1.0);
        if outer > 0.0 {
            let inner = (0.5 - (sdf + scale)).clamp(0.0, 1.0);
            blend_glass_box_pixel(&mut line[col as usize], (outer, inner), (shade, rim));
        }
    }
}

fn paint_glass_row(
    target: &mut Target<'_>,
    row: u32,
    (edges, [first, last], r): ([f64; 4], [u32; 2], f64),
    (base, rim): (Color, f64),
) {
    let [left, top, right, bottom] = edges;
    let scale = target.scale;
    let py = f64::from(row) + 0.5;
    let dy = (top + r - py).max(py - bottom + r);
    let t = ((py - top) / (bottom - top)).clamp(0.0, 1.0);
    let inset = if dy <= 0.0 {
        scale + 0.5
    } else {
        r.max(scale + 0.5)
    };
    let start = pixel_bound((left + inset).ceil()).clamp(first, last);
    let end = pixel_bound((right - inset).floor()).clamp(start, last);
    let span_sdf = dy - r;
    let span_outer = (0.5 - span_sdf).clamp(0.0, 1.0);
    if span_outer > 0.0 {
        let span_inner = (0.5 - (span_sdf + scale)).clamp(0.0, 1.0);
        let color = glass_pill_color(base, t, (span_outer, span_inner), rim);
        target.fill_span(row, start..end, (color, span_outer));
    }
    for col in (first..start).chain(end..last) {
        let sdf = rounded_sdf((f64::from(col) + 0.5, py), edges, r);
        let outer = (0.5 - sdf).clamp(0.0, 1.0);
        if outer > 0.0 {
            let inner = (0.5 - (sdf + scale)).clamp(0.0, 1.0);
            let color = glass_pill_color(base, t, (outer, inner), rim);
            target.blend((col, row), color, outer);
        }
    }
}

fn paint_ring_row(
    target: &mut Target<'_>,
    row: u32,
    (edges, [first, last], r): ([f64; 4], [u32; 2], f64),
    (stroke, color): (f64, Color),
) {
    let [left, top, right, bottom] = edges;
    let py = f64::from(row) + 0.5;
    let dy = (top + r - py).max(py - bottom + r);
    let inset = if dy <= 0.0 {
        stroke + 0.5
    } else {
        r.max(stroke + 0.5)
    };
    let start = pixel_bound((left + inset).ceil()).clamp(first, last);
    let end = pixel_bound((right - inset).floor()).clamp(start, last);
    let span_sdf = dy - r;
    let span_ring =
        ((0.5 - span_sdf).clamp(0.0, 1.0) - (0.5 - (span_sdf + stroke)).clamp(0.0, 1.0)).max(0.0);
    if span_ring > 0.0 {
        target.fill_span(row, start..end, (color, span_ring));
    }
    for col in (first..start).chain(end..last) {
        let sdf = rounded_sdf((f64::from(col) + 0.5, py), edges, r);
        let ring = ((0.5 - sdf).clamp(0.0, 1.0) - (0.5 - (sdf + stroke)).clamp(0.0, 1.0)).max(0.0);
        if ring > 0.0 {
            target.blend((col, row), color, ring);
        }
    }
}

fn surface_light(base: Color, t: f64) -> Color {
    if t <= 0.45 {
        let u = t / 0.45;
        let alpha = (12.0 + (4.0 - 12.0) * u) / 255.0;
        tint(base, WHITE, alpha)
    } else {
        let u = (t - 0.45) / 0.55;
        let alpha = (4.0 + (8.0 - 4.0) * u) / 255.0;
        let shade = byte(255.0 * (1.0 - u));
        tint(base, [shade; 3], alpha)
    }
}

fn rim_light_alpha(t: f64) -> f64 {
    let alpha = if t <= 0.35 {
        40.0 + (18.0 - 40.0) * (t / 0.35)
    } else if t <= 0.70 {
        18.0 + (6.0 - 18.0) * ((t - 0.35) / 0.35)
    } else {
        6.0 + (2.0 - 6.0) * ((t - 0.70) / 0.30)
    };
    alpha / 255.0
}

fn glass_pill_color(base: Color, t: f64, (outer, inner): (f64, f64), rim: f64) -> Color {
    let surface = surface_light(base, t);
    let ring = (outer - inner).max(0.0);
    if ring <= 0.0 || rim <= 0.0 {
        return surface;
    }
    let frac = (ring / outer).clamp(0.0, 1.0);
    tint(surface, WHITE, rim_light_alpha(t) * rim * frac)
}

fn transform_points(
    target: &Target<'_>,
    points: &[[f64; 2]],
    pad: f64,
) -> (Vec<[f64; 2]>, [u32; 4]) {
    let scale = target.scale;
    let (ox, oy) = target.origin;
    let mut device = Vec::with_capacity(points.len());
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for &[px, py] in points {
        let (dx, dy) = ((px + ox) * scale, (py + oy) * scale);
        min_x = min_x.min(dx);
        min_y = min_y.min(dy);
        max_x = max_x.max(dx);
        max_y = max_y.max(dy);
        device.push([dx, dy]);
    }
    let x0 = pixel_bound((min_x - pad).floor()).max(target.clip.left);
    let x1 = pixel_bound((max_x + pad).ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 = pixel_bound((min_y - pad).floor()).max(target.clip.top);
    let y1 = pixel_bound((max_y + pad).ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    (device, [x0, y0, x1, y1])
}

fn polygon_crossings(points: &[[f64; 2]], y: f64, crossings: &mut Vec<(f64, i32)>) {
    crossings.clear();
    let Some(&[mut ax, mut ay]) = points.last() else {
        return;
    };
    for &[bx, by] in points {
        if (ay > y) != (by > y) {
            let x = ax + (bx - ax) * (y - ay) / (by - ay);
            crossings.push((x, if by > ay { 1 } else { -1 }));
        }
        (ax, ay) = (bx, by);
    }
    crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
}

fn cover_polygon_row(alpha: &mut [f64], (x0, x1): (u32, u32), crossings: &[(f64, i32)]) {
    let mut winding = 0;
    let mut start = 0.0_f64;
    for &(end, direction) in crossings {
        if winding != 0 {
            for x in pixel_bound(start.floor()).max(x0)..pixel_bound(end.ceil()).min(x1) {
                let edge = f64::from(x);
                alpha[(x - x0) as usize] += (end.min(edge + 1.0) - start.max(edge)).max(0.0) * 0.25;
            }
        }
        winding += direction;
        start = end;
    }
}

fn segment_distance(point: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (vx, vy) = (b[0] - a[0], b[1] - a[1]);
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq <= f64::EPSILON {
        0.0
    } else {
        ((point[0] - a[0]) * vx + (point[1] - a[1]) * vy) / len_sq
    }
    .clamp(0.0, 1.0);
    (point[0] - (a[0] + vx * t)).hypot(point[1] - (a[1] + vy * t))
}

pub(crate) fn tint(from: Color, to: Color, t: f64) -> Color {
    std::array::from_fn(|i| byte(f64::from(from[i]) * (1.0 - t) + f64::from(to[i]) * t))
}

fn side_fade_factor(dist_px: f64, scale: f64, fade_dip: f64) -> f64 {
    if fade_dip <= 0.0 {
        return 1.0;
    }
    let span_dip = fade_dip.max(6.0);
    let strength = (fade_dip / span_dip).clamp(0.0, 1.0);
    let raw = (dist_px / (span_dip * scale)).clamp(0.0, 1.0);
    1.0 - strength * (1.0 - raw)
}

fn edge_fade_factor(col: u32, clip: Clip, scale: f64, (left, right): (f64, f64)) -> f64 {
    let px = f64::from(col) + 0.5;
    let l = side_fade_factor(px - f64::from(clip.left), scale, left);
    let r = side_fade_factor(f64::from(clip.right) - px, scale, right);
    l * r
}

impl Target<'_> {
    fn fill_span(&mut self, row: u32, span: std::ops::Range<u32>, (color, coverage): (Color, f64)) {
        if span.is_empty() {
            return;
        }
        let offset = row as usize * self.image.width() as usize;
        let (pixels, _) = self.image.as_mut().as_chunks_mut::<4>();
        let line = &mut pixels[offset + span.start as usize..offset + span.end as usize];
        let weight = coverage * self.opacity;
        if weight >= 1.0 {
            for pixel in line {
                pixel[..3].copy_from_slice(&color);
            }
        } else {
            let flat = color.map(|v| byte(f64::from(v) * weight));
            for pixel in line {
                if *pixel == [0; 4] {
                    pixel[..3].copy_from_slice(&flat);
                } else {
                    for channel in 0..3 {
                        let base = f64::from(pixel[channel]);
                        pixel[channel] = byte(base + (f64::from(color[channel]) - base) * weight);
                    }
                }
            }
        }
    }

    pub fn draw_label(
        &mut self,
        label: &super::text::Label,
        center: (f64, f64),
        ink: Color,
    ) -> Result<()> {
        self.draw_label_faded(label, (center, (0.0, 0.0)), ink)
    }

    fn blend_label_sample(
        &mut self,
        (x, y): (u32, u32),
        sample: f64,
        (fade, ink, has_fade): ((f64, f64), Color, bool),
    ) {
        let coverage = if has_fade {
            let edge = edge_fade_factor(x, self.clip, self.scale, fade);
            if edge <= 0.0 {
                return;
            }
            edge * sample / 255.0
        } else {
            sample / 255.0
        };
        self.blend((x, y), ink, coverage);
    }

    fn draw_integer_label_row(
        &mut self,
        mask: &[u8],
        (left, y): (i32, u32),
        (fade, ink, has_fade): ((f64, f64), Color, bool),
    ) -> Result<()> {
        for (column, &coverage) in mask.iter().enumerate() {
            if coverage > 0
                && let Ok(x) = u32::try_from(left + i32::try_from(column)?)
            {
                self.blend_label_sample((x, y), f64::from(coverage), (fade, ink, has_fade));
            }
        }
        Ok(())
    }

    fn draw_subpixel_x_row(
        &mut self,
        mask: &[u8],
        (base_left, y, fx): (i32, u32, f64),
        (fade, ink, has_fade): ((f64, f64), Color, bool),
    ) -> Result<()> {
        let keep = 1.0 - fx;
        for column in 0..=mask.len() {
            let a = mask.get(column).copied().map_or(0.0, f64::from);
            let b = column
                .checked_sub(1)
                .and_then(|idx| mask.get(idx))
                .copied()
                .map_or(0.0, f64::from);
            let sample = a * keep + b * fx;
            if sample > 0.25
                && let Ok(x) = u32::try_from(base_left + i32::try_from(column)?)
            {
                self.blend_label_sample((x, y), sample, (fade, ink, has_fade));
            }
        }
        Ok(())
    }

    fn draw_subpixel_y_row(
        &mut self,
        (cur, prev): (Option<&[u8]>, Option<&[u8]>),
        (left, y, width, fy): (i32, u32, usize, f64),
        (fade, ink, has_fade): ((f64, f64), Color, bool),
    ) -> Result<()> {
        let keep = 1.0 - fy;
        for column in 0..width {
            let a = cur.map_or(0.0, |row| f64::from(row[column]));
            let b = prev.map_or(0.0, |row| f64::from(row[column]));
            let sample = a * keep + b * fy;
            if sample > 0.25
                && let Ok(x) = u32::try_from(left + i32::try_from(column)?)
            {
                self.blend_label_sample((x, y), sample, (fade, ink, has_fade));
            }
        }
        Ok(())
    }

    fn draw_subpixel_xy_row(
        &mut self,
        (cur, prev): (Option<&[u8]>, Option<&[u8]>),
        (base_left, y, width, (fx, fy)): (i32, u32, usize, (f64, f64)),
        style: ((f64, f64), Color, bool),
    ) -> Result<()> {
        let (keep_x, keep_y) = (1.0 - fx, 1.0 - fy);
        let at = |row: Option<&[u8]>, idx: usize| -> f64 {
            row.and_then(|slice| slice.get(idx))
                .copied()
                .map_or(0.0, f64::from)
        };
        for column in 0..=width {
            let prev_col = column.checked_sub(1);
            let cur_h = at(cur, column) * keep_x + prev_col.map_or(0.0, |idx| at(cur, idx)) * fx;
            let prev_h = at(prev, column) * keep_x + prev_col.map_or(0.0, |idx| at(prev, idx)) * fx;
            let sample = cur_h * keep_y + prev_h * fy;
            if sample > 0.25
                && let Ok(x) = u32::try_from(base_left + i32::try_from(column)?)
            {
                self.blend_label_sample((x, y), sample, style);
            }
        }
        Ok(())
    }

    fn draw_label_rows_y_int(
        &mut self,
        label: &super::text::Label,
        (left, top, x_int, fx): (i32, i32, bool, f64),
        style: ((f64, f64), Color, bool),
    ) -> Result<()> {
        for (row, mask) in label.alpha.chunks_exact(label.width).enumerate() {
            let Ok(y) = u32::try_from(top + i32::try_from(row)?) else {
                continue;
            };
            if y < self.clip.top || y >= self.clip.bottom {
                continue;
            }
            if x_int {
                self.draw_integer_label_row(mask, (left, y), style)?;
            } else {
                self.draw_subpixel_x_row(mask, (left, y, fx), style)?;
            }
        }
        Ok(())
    }

    fn draw_label_rows_subpixel_y(
        &mut self,
        label: &super::text::Label,
        (left, top, x_int, (fx, fy)): (i32, i32, bool, (f64, f64)),
        style: ((f64, f64), Color, bool),
    ) -> Result<()> {
        let width = label.width;
        let height = label.alpha.len() / width;
        let row_slice = |idx: usize| -> Option<&[u8]> {
            (idx < height).then(|| &label.alpha[idx * width..(idx + 1) * width])
        };
        for row in 0..=height {
            let Ok(y) = u32::try_from(top + i32::try_from(row)?) else {
                continue;
            };
            if y < self.clip.top || y >= self.clip.bottom {
                continue;
            }
            let pair = (row_slice(row), row.checked_sub(1).and_then(row_slice));
            if x_int {
                self.draw_subpixel_y_row(pair, (left, y, width, fy), style)?;
            } else {
                self.draw_subpixel_xy_row(pair, (left, y, width, (fx, fy)), style)?;
            }
        }
        Ok(())
    }

    pub fn draw_label_faded(
        &mut self,
        label: &super::text::Label,
        (center, fade): ((f64, f64), (f64, f64)),
        ink: Color,
    ) -> Result<()> {
        if label.width == 0 {
            return Ok(());
        }
        let round = vnotch_core::platform::round_to_i32_ties_even;
        let raw_left = (self.origin.0 + center.0) * self.scale + label.left;
        let raw_top = (self.origin.1 + center.1) * self.scale + label.top;
        let (floor_left, floor_top) = (raw_left.floor(), raw_top.floor());
        let fx = (raw_left - floor_left).clamp(0.0, 1.0);
        let fy = (raw_top - floor_top).clamp(0.0, 1.0);
        let x_int = fx <= 1e-4 || fx >= 1.0 - 1e-4;
        let y_int = fy <= 1e-4 || fy >= 1.0 - 1e-4;
        let left = round(if x_int { raw_left } else { floor_left });
        let top = round(if y_int { raw_top } else { floor_top });
        let style = (fade, ink, fade.0 > 0.0 || fade.1 > 0.0);
        if y_int {
            self.draw_label_rows_y_int(label, (left, top, x_int, fx), style)
        } else {
            self.draw_label_rows_subpixel_y(label, (left, top, x_int, (fx, fy)), style)
        }
    }

    pub fn blend(&mut self, (x, y): (u32, u32), ink: Color, coverage: f64) {
        if self.clip.contains(x, y)
            && let Some(pixel) = self.image.get_pixel_mut_checked(x, y)
        {
            for (channel, value) in ink.into_iter().enumerate() {
                let base = f64::from(pixel[channel]);
                pixel[channel] = byte(base + (f64::from(value) - base) * coverage * self.opacity);
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "UI DIP and physical pixel coordinates fit losslessly within finite f32"
)]
fn gpu_scalar(value: f64) -> f32 {
    let v = value as f32;
    if v.is_finite() { v } else { 0.0 }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Native surface clip coordinates (<=16384) fit losslessly in f32 mantissa"
)]
const fn u32_f32(value: u32) -> f32 {
    value as f32
}

/// Lightweight physical coordinate transform extracted from [`Target`] for GPU UI batch recording.
#[derive(Clone, Copy)]
#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
pub struct BatchTransform {
    /// Physical clip rectangle in target pixels.
    pub clip: Clip,
    /// Surface width clamp in physical pixels.
    pub surface_width: u32,
    /// Surface height clamp in physical pixels.
    pub surface_height: u32,
    /// Logical origin offset in DIPs.
    pub origin: (f64, f64),
    /// DPI scale factor (`dpi / 96.0`).
    pub scale: f64,
    /// Group opacity multiplier (`0.0..=1.0`).
    pub opacity: f64,
}

#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
impl BatchTransform {
    /// Projects a DIP `[x, y, width, height]` rectangle into physical `[left, top, right, bottom]`.
    #[must_use]
    pub fn pixel_rect(&self, [x, y, width, height]: Rect) -> [f32; 4] {
        let left = (x + self.origin.0) * self.scale;
        let top = (y + self.origin.1) * self.scale;
        [
            gpu_scalar(left),
            gpu_scalar(top),
            gpu_scalar(left + width * self.scale),
            gpu_scalar(top + height * self.scale),
        ]
    }

    /// Returns the active clip intersected with the target surface bounds in physical pixels.
    #[must_use]
    pub fn pixel_clip(&self) -> [f32; 4] {
        [
            u32_f32(self.clip.left),
            u32_f32(self.clip.top),
            u32_f32(self.clip.right.min(self.surface_width)),
            u32_f32(self.clip.bottom.min(self.surface_height)),
        ]
    }

    /// Records a solid rounded rectangle into `batch`.
    pub fn record_fill(
        &self,
        batch: &mut UiBatchBuilder,
        (rect, radius): (Rect, f64),
        color: Color,
    ) -> bool {
        let r = self.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        batch.push_solid_rounded_rect(
            (self.pixel_rect(rect), self.pixel_clip()),
            (gpu_scalar(r), gpu_scalar(self.opacity)),
            srgb_u8_to_f32(color, 1.0),
        )
    }

    /// Records a 3-stop vertical gradient rounded rectangle into `batch`.
    pub fn record_gradient(
        &self,
        batch: &mut UiBatchBuilder,
        (rect, radius): (Rect, f64),
        colors: (Color, Color, Color),
    ) -> bool {
        let r = self.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        batch.push_gradient_rounded_rect(
            (self.pixel_rect(rect), self.pixel_clip()),
            (gpu_scalar(r), gpu_scalar(self.opacity)),
            (
                srgb_u8_to_f32(colors.0, 1.0),
                srgb_u8_to_f32(colors.1, 1.0),
                srgb_u8_to_f32(colors.2, 1.0),
            ),
        )
    }

    /// Records a curved liquid-glass pill into `batch`.
    pub fn record_glass_pill(
        &self,
        batch: &mut UiBatchBuilder,
        (rect, radius): (Rect, f64),
        (base, rim_opacity): (Color, f64),
    ) -> bool {
        let r = self.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        batch.push_glass_pill(
            (self.pixel_rect(rect), self.pixel_clip()),
            (
                gpu_scalar(r),
                gpu_scalar(self.scale),
                gpu_scalar(self.opacity),
            ),
            (srgb_u8_to_f32(base, 1.0), gpu_scalar(rim_opacity)),
        )
    }

    /// Records a translucent glass box into `batch`.
    pub fn record_glass_box(
        &self,
        batch: &mut UiBatchBuilder,
        (rect, radius): (Rect, f64),
        (shade_alpha, rim_alpha): (f64, f64),
    ) -> bool {
        let r = self.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        batch.push_glass_box(
            (self.pixel_rect(rect), self.pixel_clip()),
            (
                gpu_scalar(r),
                gpu_scalar(self.scale),
                gpu_scalar(self.opacity),
            ),
            (gpu_scalar(shade_alpha), gpu_scalar(rim_alpha)),
        )
    }

    /// Records an analytical rounded-rectangle ring outline into `batch`.
    pub fn record_rounded_ring(
        &self,
        batch: &mut UiBatchBuilder,
        (rect, radius): (Rect, f64),
        (thickness, color): (f64, Color),
    ) -> bool {
        let r = self.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        batch.push_rounded_ring(
            (self.pixel_rect(rect), self.pixel_clip()),
            (
                gpu_scalar(r),
                gpu_scalar(thickness * self.scale),
                gpu_scalar(self.opacity),
            ),
            srgb_u8_to_f32(color, 1.0),
        )
    }

    /// Records a smooth radial glow / soft shadow into `batch`.
    pub fn record_radial_glow(
        &self,
        batch: &mut UiBatchBuilder,
        ((cx, cy), radius): ((f64, f64), f64),
        color: Color,
    ) -> bool {
        let center = [
            gpu_scalar((cx + self.origin.0) * self.scale),
            gpu_scalar((cy + self.origin.1) * self.scale),
        ];
        batch.push_radial_glow(
            (center, gpu_scalar(radius * self.scale), self.pixel_clip()),
            srgb_u8_to_f32(color, 1.0),
            (DEFAULT_GLOW_FALLOFF, gpu_scalar(self.opacity)),
        )
    }

    /// Records an atlas-backed textured quad (icon or glyph) into `batch`.
    pub fn record_textured_quad(
        &self,
        batch: &mut UiBatchBuilder,
        (rect, uv_rect): (Rect, [f32; 4]),
        (atlas_id, tint, is_alpha_mask): (u32, Color, bool),
    ) -> bool {
        batch.push_textured_quad(
            (self.pixel_rect(rect), self.pixel_clip(), uv_rect),
            srgb_u8_to_f32(tint, 1.0),
            (atlas_id, is_alpha_mask, gpu_scalar(self.opacity)),
        )
    }

    /// Records a horizontal-strip icon cell (`index` of `atlas_cols`) into `batch`.
    pub fn record_icon_quad(
        &self,
        batch: &mut UiBatchBuilder,
        (atlas_id, atlas_cols, index): (u32, u32, u32),
        ((x, y), size, ink): ((f64, f64), f64, Color),
    ) -> bool {
        if atlas_cols == 0 || index >= atlas_cols || size <= 0.0 {
            return false;
        }
        let half = 10.0 * size;
        let rect = [x - half, y - half, half * 2.0, half * 2.0];
        let inv_cols = 1.0 / u32_f32(atlas_cols);
        let u0 = u32_f32(index) * inv_cols;
        let u1 = u32_f32(index + 1) * inv_cols;
        self.record_textured_quad(batch, (rect, [u0, 0.0, u1, 1.0]), (atlas_id, ink, true))
    }
}

#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
impl Target<'_> {
    /// Extracts the current physical coordinate transform for GPU batch recording.
    #[must_use]
    pub fn batch_transform(&self) -> BatchTransform {
        BatchTransform {
            clip: self.clip,
            surface_width: self.image.width(),
            surface_height: self.image.height(),
            origin: self.origin,
            scale: self.scale,
            opacity: self.opacity,
        }
    }
}

/// Additive GPU batch recorder attached to a [`Canvas`], leaving [`Canvas`] and [`Target`]
/// struct layouts and CPU rasterization untouched.
#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
pub struct BatchedCanvas<'a, 'b> {
    /// Borrowed parent canvas providing transform state (and optional CPU fallback).
    pub canvas: &'a mut Canvas<'b>,
    /// Reusable per-frame GPU batch builder collecting instanced primitives.
    pub batch: &'a mut UiBatchBuilder,
    mirror_cpu: bool,
}

#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
impl<'a> Canvas<'a> {
    /// Attaches a [`UiBatchBuilder`] to record GPU SDF/atlas primitives without CPU rasterization.
    pub fn with_batch<'b>(&'b mut self, batch: &'b mut UiBatchBuilder) -> BatchedCanvas<'b, 'a> {
        BatchedCanvas {
            canvas: self,
            batch,
            mirror_cpu: false,
        }
    }

    /// Attaches a [`UiBatchBuilder`] that records GPU primitives while mirroring exact CPU output.
    pub fn with_batch_and_cpu<'b>(
        &'b mut self,
        batch: &'b mut UiBatchBuilder,
    ) -> BatchedCanvas<'b, 'a> {
        BatchedCanvas {
            canvas: self,
            batch,
            mirror_cpu: true,
        }
    }
}

#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
impl BatchedCanvas<'_, '_> {
    /// Records (and optionally CPU-mirrors) a solid rounded rectangle.
    pub fn fill(&mut self, rect: Rect, radius: f64, color: Color) {
        self.canvas
            .target
            .batch_transform()
            .record_fill(self.batch, (rect, radius), color);
        if self.mirror_cpu {
            self.canvas.fill(rect, radius, color);
        }
    }

    /// Records (and optionally CPU-mirrors) a 3-stop vertical gradient rounded rectangle.
    pub fn gradient(&mut self, rect: Rect, radius: f64, colors: (Color, Color, Color)) {
        self.canvas
            .target
            .batch_transform()
            .record_gradient(self.batch, (rect, radius), colors);
        if self.mirror_cpu {
            self.canvas.gradient(rect, radius, colors);
        }
    }

    /// Records (and optionally CPU-mirrors) a curved liquid-glass pill.
    pub fn glass_pill(&mut self, rect: Rect, radius: f64, style: (Color, f64)) {
        self.canvas
            .target
            .batch_transform()
            .record_glass_pill(self.batch, (rect, radius), style);
        if self.mirror_cpu {
            self.canvas.glass_pill(rect, radius, style);
        }
    }

    /// Records (and optionally CPU-mirrors) a translucent glass box.
    pub fn glass_box(&mut self, rect: Rect, radius: f64, alpha: (f64, f64)) {
        self.canvas
            .target
            .batch_transform()
            .record_glass_box(self.batch, (rect, radius), alpha);
        if self.mirror_cpu {
            self.canvas.glass_box(rect, radius, alpha);
        }
    }

    /// Records (and optionally CPU-mirrors) a rounded ring outline.
    pub fn rounded_ring(&mut self, rect: Rect, radius: f64, style: (f64, Color)) {
        self.canvas
            .target
            .batch_transform()
            .record_rounded_ring(self.batch, (rect, radius), style);
        if self.mirror_cpu {
            self.canvas.rounded_ring(rect, radius, style);
        }
    }

    /// Records (and optionally CPU-mirrors) a radial shadow / ambient glow.
    pub fn radial_glow(&mut self, center: (f64, f64), radius: f64, color: Color) {
        self.canvas.target.batch_transform().record_radial_glow(
            self.batch,
            (center, radius),
            color,
        );
        if self.mirror_cpu {
            self.canvas.radial_glow(center, radius, color);
        }
    }

    /// Records an atlas-backed textured quad (glyph or premultiplied sprite).
    pub fn textured_quad(
        &mut self,
        rect: Rect,
        uv_rect: [f32; 4],
        style: (u32, Color, bool),
    ) -> bool {
        self.canvas.target.batch_transform().record_textured_quad(
            self.batch,
            (rect, uv_rect),
            style,
        )
    }

    /// Records an icon atlas cell quad.
    pub fn icon_quad(
        &mut self,
        atlas: (u32, u32, u32),
        center: (f64, f64),
        (size, ink): (f64, Color),
    ) -> bool {
        self.canvas.target.batch_transform().record_icon_quad(
            self.batch,
            atlas,
            (center, size, ink),
        )
    }

    /// Returns recorded draw-call and instance statistics for the current frame.
    #[must_use]
    pub fn stats(&self) -> UiBatchStats {
        self.batch.stats()
    }

    /// Returns the number of instanced GPU draw calls currently queued.
    #[must_use]
    pub fn draw_calls(&self) -> usize {
        self.batch.draw_call_count()
    }

    /// Returns the number of visible primitives currently queued.
    #[must_use]
    pub fn instance_count(&self) -> usize {
        self.batch.instance_count()
    }
}
