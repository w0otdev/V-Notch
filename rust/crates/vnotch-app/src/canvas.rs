use super::Result;
use super::clock::Clip;
use super::render::byte;
use super::text::Font;
use image::RgbaImage;
use vnotch_core::glass::{DEFAULT_GLOW_FALLOFF, UiBatchBuilder, UiBatchStats, srgb_u8_to_f32};

pub type Color = [u8; 3];
pub type Rect = [f64; 4];
pub const WHITE: Color = [255; 3];
pub(crate) const DARK_INK: Color = [34, 37, 45];
pub(crate) const MUTED_TEXT: Color = [153; 3];
pub(crate) const HISTORY_SECONDARY: Color = [212, 215, 222];
pub(crate) const HISTORY_SURFACE: Color = [24, 26, 30];

#[inline]
pub fn pixel_bound(value: f64) -> u32 {
    vnotch_core::platform::round_to_i32_ties_even(value.trunc())
        .max(0)
        .unsigned_abs()
}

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

pub(crate) fn private_line(
    surface: &mut Canvas<'_>,
    value: &str,
    (x, cy, width): (f64, f64, f64),
    (size, color): (f32, Color),
) -> Result<()> {
    if value.is_empty() {
        return Ok(());
    }
    let scale = surface.target.scale;
    let label = fitted_private_label(surface, value, width, size)?;
    surface
        .target
        .draw_label(&label, (x + label.advance / (2. * scale), cy), color)
}

pub(crate) fn fitted_private_label(
    surface: &mut Canvas<'_>,
    value: &str,
    width: f64,
    size: f32,
) -> Result<super::text::Label> {
    let scale = surface.target.scale;
    let font = &mut *surface.font;
    let mut label = font.private_label(value, size)?;
    if label.advance > width * scale {
        let available = width - font.private_label("…", size)?.advance / scale;
        let units = font
            .clusters(value, size)?
            .into_iter()
            .take_while(|(_, advance)| *advance <= available)
            .last()
            .map_or(0, |(end, _)| end);
        let mut prefix = zeroize::Zeroizing::new(String::new());
        let mut remaining = units;
        for ch in value.chars() {
            if ch.len_utf16() > remaining {
                break;
            }
            prefix.push(ch);
            remaining -= ch.len_utf16();
        }
        prefix.push('…');
        label = font.private_label(&prefix, size)?;
    }
    Ok(label)
}

pub(crate) fn draw_history_card(
    surface: &mut Canvas<'_>,
    rect: [f64; 4],
    current: bool,
    (accent, glass): (Color, bool),
) {
    if current {
        let [x, y, w, h] = rect;
        if glass {
            surface.glass_control(rect, 10., (HISTORY_SURFACE, [0x45, 0x49, 0x52]));
        } else {
            surface.fill(rect, 10., [0x45, 0x49, 0x52]);
            surface.fill([x + 1., y + 1., w - 2., h - 2.], 9., HISTORY_SURFACE);
        }
        surface.fill([x + 4., y + 9., 2., (h - 18.).max(4.)], 1., accent);
    } else {
        surface.control_fill(rect, 10., (HISTORY_SURFACE, glass));
    }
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
    fn glass_control_keeps_backdrop_and_parent_opacity_during_hover() -> Result<()> {
        let mut font = Font::new(120)?;
        for opacity in [0.0, 0.43, 1.0] {
            for fill in [[34, 34, 40], [58, 62, 72]] {
                let base = image::Rgba([18, 32, 90, 255]);
                let mut image = RgbaImage::from_pixel(80, 40, base);
                let mut canvas = Canvas {
                    target: Target {
                        clip: Clip {
                            left: 0,
                            top: 0,
                            right: 80,
                            bottom: 40,
                        },
                        image: &mut image,
                        origin: (0., 0.),
                        scale: 1.25,
                        opacity,
                    },
                    font: &mut font,
                };
                canvas.control_fill([4., 4., 52., 24.], 6., (fill, true));
                assert_eq!(canvas.target.opacity.to_bits(), opacity.to_bits());
                let center = image.get_pixel(40, 20);
                assert_eq!(image.get_pixel(0, 0), &base);
                if opacity == 0.0 {
                    assert_eq!(center, &base);
                } else {
                    assert!(center[2] > base[2] && center[2] > fill[2]);
                }
            }
        }
        Ok(())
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
    fn lens_interpolates_a_subpixel_edge() -> Result<()> {
        let mut font = Font::new(96)?;
        let mut image = RgbaImage::from_fn(60, 34, |x, _| {
            image::Rgba([if x < 54 { 0 } else { 255 }, 0, 0, 255])
        });
        let mut canvas = Canvas {
            target: Target {
                clip: Clip {
                    left: 0,
                    top: 0,
                    right: 60,
                    bottom: 34,
                },
                image: &mut image,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity: 1.0,
            },
            font: &mut font,
        };
        canvas.lens([0.0, 0.0, 60.0, 34.0], 1.0, |_| Ok(()))?;
        assert!((48..56).any(|x| (1..255).contains(&image.get_pixel(x, 16)[0])));
        Ok(())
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
            canvas.lens(rect, 1.0, |surface| {
                surface.fill(rect, 0.0, WHITE);
                Ok(())
            })?;
            assert_eq!(canvas.target.clip.left, clip.left);
            assert_eq!(canvas.target.clip.right, clip.right);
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
        for zoom in [1.0, 0.8] {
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
            if zoom == 1.0 {
                canvas.icon((&atlas, 1), (20.3, 18.7), (1.6, 0.0, WHITE));
            } else {
                canvas.morph_icon(1.6, (&atlas, 1), (20.3, 18.7), (zoom, 0.0, WHITE));
            }
            let mut ref_target = Target {
                clip: target_cfg.0,
                image: &mut reference,
                origin: target_cfg.1,
                scale: target_cfg.2,
                opacity: target_cfg.3,
            };
            let (sx, sy) = crate::motion::liquid_axes(zoom);
            let geom = (
                (5.25 + 20.3) * 1.25,
                (3.75 + 18.7) * 1.25,
                (4.0 / (1.6 * 1.25 * sx), 4.0 / (1.6 * 1.25 * sy)),
            );
            icon_rotated(&mut ref_target, (&atlas, 1), clip, (geom, 0.0, WHITE));
            assert_eq!(fast, reference);
        }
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

    #[test]
    fn glass_overlay_retains_coverage_for_dark_ink_and_translucent_controls() {
        let mut glyph = [[0; 4]; 3];
        let mut icon = [0; 4];
        {
            let _overlay = GlassOverlay::begin();
            blit_int_row(&mut glyph, &[0, 128, 255], (0, opacity_q24(1.), [153; 3]));
            assert_eq!(glyph, [[0; 4], [77, 77, 77, 128], [153, 153, 153, 255]]);
            blend_pixel_unchecked(&mut icon, [0; 3], 0.5);
            assert_eq!(icon, [0, 0, 0, 128]);
            blend_rgb_q16(&mut icon, [255; 3], 32_768);
            assert_eq!(icon, [128, 128, 128, 192]);
        }
        blend_pixel_unchecked(&mut icon, [0; 3], 1.);
        assert_eq!(icon, [0, 0, 0, 192]);
    }

    #[test]
    fn swar_blend_rgb_q16_and_blit_rows_match_scalar_bit_for_bit() {
        for ink in [[255, 255, 255], [0, 0, 0], [215, 117, 72], [38, 190, 240]] {
            for w in [0_u32, 1, 255, 1024, 32_768, 65_535, 65_536, 70_000] {
                for base in [[0, 0, 0, 0], [18, 32, 50, 255], [255, 128, 64, 200]] {
                    let mut swar = base;
                    blend_rgb_q16(&mut swar, ink, w);
                    let mut scalar = base;
                    let clamped = w.min(65_536);
                    let inv = 65_536 - clamped;
                    for c in 0..3 {
                        scalar[c] = u8::try_from(
                            (u32::from(scalar[c]) * inv + u32::from(ink[c]) * clamped + 32_768)
                                >> 16,
                        )
                        .unwrap_or(255);
                    }
                    assert_eq!(swar, scalar, "ink={ink:?} w={w} base={base:?}");
                }
            }
        }
        let mask: Vec<u8> = (0_u8..=255).collect();
        for opacity in [0.0, 0.35, 0.72, 1.0] {
            let op_q24 = opacity_q24(opacity);
            let mut fast = vec![[18_u8, 32, 50, 255]; mask.len()];
            let mut reference = fast.clone();
            blit_int_row(&mut fast, &mask, (0, op_q24, [215, 117, 72]));
            for (dst, &cov) in reference.iter_mut().zip(&mask) {
                if cov > 0 {
                    let weight = u32::try_from((u64::from(cov) * op_q24 + 128) >> 8).unwrap_or(0);
                    blend_rgb_q16(dst, [215, 117, 72], weight);
                }
            }
            assert_eq!(fast, reference, "opacity={opacity}");
        }
    }

    #[test]
    fn group_swar_and_radial_glow_match_scalar_reference_bit_for_bit() -> Result<()> {
        let mut font = Font::new(120)?;
        let clip = Clip {
            left: 0,
            top: 0,
            right: 96,
            bottom: 96,
        };
        for opacity in [0.25, 0.5, 0.83] {
            let mut fast = RgbaImage::from_fn(96, 96, |x, y| {
                image::Rgba([
                    u8::try_from((x * 3) % 256).unwrap_or(0),
                    u8::try_from((y * 5) % 256).unwrap_or(0),
                    42,
                    255,
                ])
            });
            let before = fast.clone();
            let mut drawn = before.clone();
            Canvas {
                target: Target {
                    clip,
                    image: &mut drawn,
                    origin: (0.0, 0.0),
                    scale: 1.25,
                    opacity: 1.0,
                },
                font: &mut font,
            }
            .fill([8.0, 8.0, 48.0, 40.0], 10.0, [215, 117, 72]);
            Canvas {
                target: Target {
                    clip,
                    image: &mut fast,
                    origin: (0.0, 0.0),
                    scale: 1.25,
                    opacity,
                },
                font: &mut font,
            }
            .group([8.0, 8.0, 48.0, 40.0], |c| {
                c.fill([8.0, 8.0, 48.0, 40.0], 10.0, [215, 117, 72]);
            });
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "Opacity in 0..=1 maps cleanly to 0..=256"
            )]
            let w = (opacity * 256.0).round() as u16;
            for (x, y, px) in fast.enumerate_pixels() {
                let old = before.get_pixel(x, y).0;
                let cur = drawn.get_pixel(x, y).0;
                let expected = std::array::from_fn(|c| {
                    u8::try_from((u16::from(cur[c]) * w + u16::from(old[c]) * (256 - w) + 128) >> 8)
                        .unwrap_or(0)
                });
                assert_eq!(px.0, expected, "group mismatch at ({x},{y}) op={opacity}");
            }
        }
        let mut glow_fast = RgbaImage::from_pixel(96, 96, image::Rgba([14, 18, 24, 255]));
        let mut glow_ref = glow_fast.clone();
        Canvas {
            target: Target {
                clip,
                image: &mut glow_fast,
                origin: (2.5, 3.5),
                scale: 1.25,
                opacity: 0.77,
            },
            font: &mut font,
        }
        .radial_glow((36.0, 32.0), 22.0, [240, 120, 40]);
        let (center_x, center_y, r) = ((36.0 + 2.5) * 1.25, (32.0 + 3.5) * 1.25, 22.0 * 1.25);
        for row in 0..96_u32 {
            let dy = f64::from(row) + 0.5 - center_y;
            for col in 0..96_u32 {
                let d = (f64::from(col) + 0.5 - center_x).hypot(dy) / r;
                if d < 1.0 {
                    let edge = 1.0 - d * d;
                    let factor = (-2.6 * d * d).exp() * edge * edge * 0.77;
                    blend_pixel_unchecked(
                        &mut glow_ref.get_pixel_mut(col, row).0,
                        [240, 120, 40],
                        factor,
                    );
                }
            }
        }
        assert_eq!(glow_fast, glow_ref);
        let reused = take_group_scratch(64);
        assert!(reused.capacity() >= 64);
        let ptr = reused.as_ptr();
        return_group_scratch(reused);
        let reused_again = take_group_scratch(64);
        assert_eq!(reused_again.as_ptr(), ptr);
        return_group_scratch(reused_again);
        Ok(())
    }

    fn noisy_rgba(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let r = u8::try_from((x * 17 + y * 31) % 256).unwrap_or(0);
            let g = u8::try_from((x * 43 + y * 13 + 7) % 256).unwrap_or(0);
            let b = u8::try_from((x * 29 + y * 53 + 19) % 256).unwrap_or(0);
            let a = u8::try_from(128 + ((x * 7 + y * 11) % 128)).unwrap_or(255);
            image::Rgba([r, g, b, a])
        })
    }

    #[test]
    fn lut_fill_matches_scalar_bit_for_bit() {
        let base = noisy_rgba(320, 48);
        for (color, weight) in [([255, 255, 255], 0.37), ([40, 140, 230], 0.62)] {
            let mut fast = base.clone();
            let mut scalar = base.clone();
            BlendLut::new(color, weight).apply(fast.as_mut().as_chunks_mut::<4>().0);
            for px in scalar.as_mut().as_chunks_mut::<4>().0 {
                blend_pixel_unchecked(px, color, weight);
            }
            assert_eq!(fast, scalar, "BlendLut mismatch for {color:?} @ {weight}");
        }
    }
}

const ICON_SUBPIXELS: [f64; 4] = [0.125, 0.375, 0.625, 0.875];
const GROUP_SCRATCH_CAP: usize = 256 * 1024;

thread_local! {
    static GROUP_SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static GLASS_OVERLAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[must_use]
pub(crate) struct GlassOverlay(bool);

impl GlassOverlay {
    pub(crate) fn active() -> bool {
        GLASS_OVERLAY.get()
    }

    pub(crate) fn begin() -> Self {
        Self(GLASS_OVERLAY.replace(true))
    }
}

impl Drop for GlassOverlay {
    fn drop(&mut self) {
        GLASS_OVERLAY.set(self.0);
    }
}

#[inline]
fn overlay_coverage(pixel: &mut [u8; 4], weight: f64) {
    if pixel[3] != 255 && GLASS_OVERLAY.get() {
        pixel[3] = byte(f64::from(pixel[3]) + f64::from(255 - pixel[3]) * weight);
    }
}

#[inline]
fn blend_pixel_unchecked(pixel: &mut [u8; 4], ink: Color, factor: f64) {
    let b0 = f64::from(pixel[0]);
    let b1 = f64::from(pixel[1]);
    let b2 = f64::from(pixel[2]);
    pixel[0] = byte(b0 + (f64::from(ink[0]) - b0) * factor);
    pixel[1] = byte(b1 + (f64::from(ink[1]) - b1) * factor);
    pixel[2] = byte(b2 + (f64::from(ink[2]) - b2) * factor);
    overlay_coverage(pixel, factor);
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

type IconAxisSample = ([usize; 4], usize);

fn icon_unrotated_row(
    line: &mut [[u8; 4]],
    (raw, stride, atlas_x): (&[u8], usize, usize),
    (bounds_x, v_coords, col_cache): ((u32, u32), &[usize], Option<&[IconAxisSample]>),
    (cx, inv_unit, ink, opacity): (f64, f64, Color, f64),
) {
    for (i, col) in (bounds_x.0..bounds_x.1).enumerate() {
        let (u_coords, u_count) =
            col_cache.map_or_else(|| icon_axis_samples(col, cx, inv_unit), |c| c[i]);
        if u_count == 0 {
            continue;
        }
        let sum = sum_icon_samples(raw, (stride, atlas_x), v_coords, &u_coords[..u_count]);
        if sum > 0 {
            blend_pixel_unchecked(
                &mut line[col as usize],
                ink,
                f64::from(sum) / (16.0 * 255.0) * opacity,
            );
        }
    }
}

fn icon_unrotated(
    target: &mut Target<'_>,
    (icons, index): (&image::GrayImage, u32),
    bounds: Clip,
    (cx, cy, inv, ink): (f64, f64, (f64, f64), Color),
) {
    let stride = icons.width() as usize;
    let atlas_x = index as usize * 80;
    let raw = icons.as_raw();
    let opacity = target.opacity;
    let dst_stride = target.image.width() as usize;
    let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    let span = (bounds.right - bounds.left) as usize;
    let mut col_buf = [([0usize; 4], 0usize); 64];
    let col_cache = (span <= col_buf.len()).then(|| {
        for (i, col) in (bounds.left..bounds.right).enumerate() {
            col_buf[i] = icon_axis_samples(col, cx, inv.0);
        }
        &col_buf[..span]
    });
    for row in bounds.top..bounds.bottom {
        let (v_coords, v_count) = icon_axis_samples(row, cy, inv.1);
        if v_count == 0 {
            continue;
        }
        let line = &mut pixels[row as usize * dst_stride..][..dst_stride];
        icon_unrotated_row(
            line,
            (raw, stride, atlas_x),
            ((bounds.left, bounds.right), &v_coords[..v_count], col_cache),
            (cx, inv.0, ink, opacity),
        );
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
    (cx, cy, inv): (f64, f64, (f64, f64)),
    (sin, cos): (f64, f64),
) -> u32 {
    let mut sum = 0;
    for sy in ICON_SUBPIXELS {
        let dy = (f64::from(row) + sy - cy) * inv.1;
        let (dy_sin, dy_cos) = (dy * sin, dy * cos);
        for sx in ICON_SUBPIXELS {
            let dx = (f64::from(col) + sx - cx) * inv.0;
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
    (geom, angle, ink): ((f64, f64, (f64, f64)), f64, Color),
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
        let Some([x0, y0, x1, y1]) = group_bounds(&self.target, rect, opacity) else {
            return;
        };
        let stride = self.target.image.width() as usize * 4;
        let row_bytes = (x1 - x0) as usize * 4;
        let mut background = take_group_scratch(row_bytes * (y1 - y0) as usize);
        for i in y0..y1 {
            let start = i as usize * stride + x0 as usize * 4;
            background.extend_from_slice(&self.target.image.as_raw()[start..start + row_bytes]);
        }
        self.target.opacity = 1.0;
        draw(self);
        self.target.opacity = opacity;
        let weight = u32::from((opacity * 256.0).round() as u16);
        blend_group_rows(self.target.image, &background, [x0, y0, x1, y1], weight);
        return_group_scratch(background);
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
        if value.len() <= 256 {
            let label = self.font.label(value, style.0)?;
            if label.advance <= width * scale + 0.001 {
                let center = x + label.advance * 0.5 / scale;
                return self.target.draw_label(label, (center, y), style.1);
            }
        }
        self.left(value, (x, y, width), style)
    }

    pub fn left(
        &mut self,
        value: &str,
        (x, y, width): (f64, f64, f64),
        style: (f32, Color),
    ) -> Result<()> {
        let scale = self.target.scale;
        let Some(label) = self.font.trimmed_label(value, width * scale, style.0)? else {
            return Ok(());
        };
        let half = label.advance / (2.0 * scale);
        self.target.draw_label(label, (x + half, y), style.1)
    }

    pub fn trimmed(&mut self, value: &str, width: f64, size: f32) -> Result<String> {
        self.font
            .trimmed_string(value, width * self.target.scale, size)
    }

    pub fn icon(
        &mut self,
        atlas: (&image::GrayImage, u32),
        (x, y): (f64, f64),
        (size, angle, ink): (f64, f64, Color),
    ) {
        self.morph_icon(size, atlas, (x, y), (1.0, angle, ink));
    }

    pub fn morph_icon(
        &mut self,
        size: f64,
        atlas: (&image::GrayImage, u32),
        (x, y): (f64, f64),
        (zoom, angle, ink): (f64, f64, Color),
    ) {
        let target = &mut self.target;
        let unit = size * target.scale;
        if target.opacity <= 0.0 || unit <= 0.0 || zoom <= 0.0 {
            return;
        }
        let cx = (target.origin.0 + x) * target.scale;
        let cy = (target.origin.1 + y) * target.scale;
        let (sx, sy) = crate::motion::liquid_axes(zoom);
        let (half_x, half_y) = (10.0 * unit * sx, 10.0 * unit * sy);
        let bounds = Clip {
            left: pixel_bound(cx - half_x).max(target.clip.left),
            top: pixel_bound(cy - half_y).max(target.clip.top),
            right: pixel_bound((cx + half_x).ceil())
                .min(target.clip.right)
                .min(target.image.width()),
            bottom: pixel_bound((cy + half_y).ceil())
                .min(target.clip.bottom)
                .min(target.image.height()),
        };
        if bounds.left >= bounds.right || bounds.top >= bounds.bottom {
            return;
        }
        let inv_unit = (4.0 / (unit * sx), 4.0 / (unit * sy));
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
        let solid = colors.0 == colors.1 && colors.1 == colors.2;
        let opacity = target.opacity;
        let area = (last - first) as usize * rows.len();
        let solid_lut = (solid && opacity < 1.0 && area >= 256 && !GLASS_OVERLAY.get())
            .then(|| BlendLut::new(colors.0, opacity));
        let stride = target.image.width() as usize;
        for row in rows {
            let py = f64::from(row) + 0.5;
            let dy = (top + r - py).max(py - bottom + r);
            let color = if solid {
                colors.0
            } else {
                let fraction = ((py - top) / (bottom - top)).clamp(0.0, 1.0);
                if fraction < 0.5 {
                    tint(colors.0, colors.1, fraction * 2.0)
                } else {
                    tint(colors.1, colors.2, fraction * 2.0 - 1.0)
                }
            };
            let inset = if dy <= 0.0 { 0.5 } else { r.max(0.5) };
            let start = ((left + inset).ceil() as u32).clamp(first, last);
            let end = ((right - inset) as u32).clamp(start, last);
            let span_cov = (r + 0.5 - dy).clamp(0.0, 1.0);
            if span_cov >= 1.0
                && let Some(lut) = &solid_lut
            {
                let offset = row as usize * stride;
                let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
                lut.apply(&mut pixels[offset + start as usize..offset + end as usize]);
            } else {
                target.fill_span(row, start..end, (color, span_cov));
            }
            let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
            let line = &mut pixels[row as usize * stride..][..stride];
            for col in (first..start).chain(end..last) {
                let px = f64::from(col) + 0.5;
                let dx = (left + r - px).max(px - right + r);
                let distance = if dx > 0.0 && dy > 0.0 {
                    (dx * dx + dy * dy).sqrt()
                } else {
                    dx.max(dy)
                };
                let cov = (r + 0.5 - distance).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_pixel_unchecked(&mut line[col as usize], color, cov * opacity);
                }
            }
        }
    }

    pub(crate) fn lens(
        &mut self,
        rect: Rect,
        lift: f64,
        draw: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let (edges, [left, top, right, bottom]) = pixel_edges(&self.target, rect);
        if left >= right || top >= bottom || self.target.opacity <= 0.0 {
            return Ok(());
        }
        let clip = self.target.clip;
        let snapshot = |image: &RgbaImage| {
            image::imageops::crop_imm(image, left, top, right - left, bottom - top).to_image()
        };
        let behind = snapshot(self.target.image);
        self.target.clip.left = left;
        self.target.clip.right = right;
        self.target.clip.top = top;
        self.target.clip.bottom = bottom;
        let result = draw(self);
        self.target.clip = clip;
        result?;
        let lift = lift.clamp(0.0, 1.0);
        let face = (lift > 0.0).then(|| snapshot(self.target.image));
        let radius = rect[3].min(rect[2]) * self.target.scale * 0.5;
        let axis_start = edges[0] + radius;
        let axis_end = (edges[2] - radius).max(axis_start);
        let cy = (edges[1] + edges[3]) * 0.5;
        for y in top..bottom {
            for x in left..right {
                let px = f64::from(x) + 0.5;
                let py = f64::from(y) + 0.5;
                let distance = rounded_sdf((px, py), edges, radius);
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if coverage >= 1.0 && face.is_none() {
                    continue;
                }
                let pixel = self.target.image.get_pixel_mut(x, y);
                if let Some(layer) = &face
                    && coverage > 0.0
                    && distance > -radius * 0.55
                {
                    let edge = (1.0 + distance / (radius * 0.55)).clamp(0.0, 1.0);
                    let bend = lift * 0.24 * edge * edge * (3.0 - 2.0 * edge);
                    let dx = (px.clamp(axis_start, axis_end) - px) * bend;
                    let dy = (cy - py) * bend;
                    let u = (px - f64::from(left) + dx) / f64::from(layer.width());
                    let v = (py - f64::from(top) + dy) / f64::from(layer.height());
                    let ([r, g, b], alpha) =
                        crate::shell_icon_cache::sample_rgba_bilinear(layer, u, v);
                    *pixel = image::Rgba([r, g, b, byte(alpha * 255.0)]);
                }
                if coverage < 1.0 {
                    let old = behind.get_pixel(x - left, y - top);
                    for channel in 0..4 {
                        pixel[channel] = byte(
                            f64::from(old[channel]) * (1.0 - coverage)
                                + f64::from(pixel[channel]) * coverage,
                        );
                    }
                }
            }
        }
        self.glass_outline(rect, rect[3] * 0.5, [80; 3]);
        Ok(())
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

    pub fn control_fill(&mut self, rect: Rect, radius: f64, (color, glass): (Color, bool)) {
        if !glass {
            self.fill(rect, radius, color);
            return;
        }
        let peak = color[0].max(color[1]).max(color[2]);
        if peak == 0 {
            return;
        }
        let alpha = f64::from(peak) / 255.0;
        let ink = color.map(|channel| byte(f64::from(channel) / alpha));
        let saved = self.target.opacity;
        self.target.opacity *= alpha;
        self.fill(rect, radius, ink);
        self.target.opacity = saved;
    }

    pub fn neutral_fill(&mut self, rect: Rect, radius: f64, (gray, glass): (u8, bool)) {
        if glass {
            let saved = self.target.opacity;
            self.target.opacity *= f64::from(gray) / 255.0;
            self.fill(rect, radius, WHITE);
            self.target.opacity = saved;
        } else {
            self.fill(rect, radius, [gray; 3]);
        }
    }

    pub fn glass_control(&mut self, rect: Rect, radius: f64, (fill, border): (Color, Color)) {
        self.control_fill(rect, radius, (fill, true));
        let rim = border[0].max(border[1]).max(border[2]);
        self.glass_box(rect, radius, (0., f64::from(rim) / 255.));
    }

    pub fn glass_outline(&mut self, rect: Rect, radius: f64, border: Color) {
        if border[0] == border[1] && border[1] == border[2] {
            self.glass_box(rect, radius, (0.0, f64::from(border[0]) / 255.0));
        } else {
            self.rounded_ring(rect, radius, (1.0, border));
        }
    }

    pub fn glass_box(&mut self, rect: Rect, radius: f64, (shade_alpha, rim_alpha): (f64, f64)) {
        self.glass_box_rows(rect, radius, rim_alpha, |_| shade_alpha);
    }

    pub fn glass_box_rows(
        &mut self,
        rect: Rect,
        radius: f64,
        rim_alpha: f64,
        shade_at: impl Fn(f64) -> f64,
    ) {
        let target = &mut self.target;
        let (edges, [first, y0, last, y1]) = pixel_edges(target, rect);
        if first >= last || y0 >= y1 || target.opacity <= 0.0 || rect[2] <= 0.0 || rect[3] <= 0.0 {
            return;
        }
        let r = target.scale * radius.min(rect[2] * 0.5).min(rect[3] * 0.5);
        let rim = (rim_alpha * target.opacity).clamp(0.0, 1.0);
        for row in y0..y1 {
            let y = (f64::from(row) + 0.5) / target.scale - target.origin.1;
            let shade = (shade_at(y) * target.opacity).clamp(0.0, 1.0);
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
        let mut stack_pts = [[0.0; 2]; 32];
        let mut heap_pts = Vec::new();
        let (device, bounds) =
            transform_points_buf(target, points, 0.0, (&mut stack_pts, &mut heap_pts));
        if bounds[0] >= bounds[2] || bounds[1] >= bounds[3] {
            return;
        }
        let span = (bounds[2] - bounds[0]) as usize;
        let mut stack_alpha = [0.0_f64; 256];
        let mut heap_alpha = Vec::new();
        let alpha: &mut [f64] = if span <= stack_alpha.len() {
            &mut stack_alpha[..span]
        } else {
            heap_alpha.resize(span, 0.0);
            &mut heap_alpha
        };
        rasterize_polygon_rows(target, device, bounds, (alpha, color));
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
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let opacity = target.opacity;
        let stride = target.image.width() as usize;
        let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
        for row in y0..y1 {
            let line = &mut pixels[row as usize * stride..][..stride];
            paint_radial_glow_row(line, row, (px, py, r * r, x0, x1), (color, opacity));
        }
    }

    pub fn stroke_polyline(&mut self, points: &[[f64; 2]], width: f64, color: Color) {
        let target = &mut self.target;
        if points.len() < 2 || width <= 0.0 || target.opacity <= 0.0 {
            return;
        }
        let half = width * 0.5 * target.scale;
        let mut stack_pts = [[0.0; 2]; 32];
        let mut heap_pts = Vec::new();
        let (device, [x0, y0, x1, y1]) =
            transform_points_buf(target, points, half + 1.0, (&mut stack_pts, &mut heap_pts));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let opacity = target.opacity;
        let stride = target.image.width() as usize;
        let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
        for row in y0..y1 {
            let py = f64::from(row) + 0.5;
            let line = &mut pixels[row as usize * stride..][..stride];
            for col in x0..x1 {
                let px = f64::from(col) + 0.5;
                let mut dist = f64::INFINITY;
                for seg in device.windows(2) {
                    dist = dist.min(segment_distance([px, py], seg[0], seg[1]));
                }
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    blend_pixel_unchecked(&mut line[col as usize], color, cov * opacity);
                }
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "All ranges intersect the current surface clip before indexing"
)]
fn group_bounds(
    target: &Target<'_>,
    [x, y, width, height]: Rect,
    opacity: f64,
) -> Option<[u32; 4]> {
    let left = (target.origin.0 + x) * target.scale;
    let top = (target.origin.1 + y) * target.scale;
    let x0 = (left as u32).max(target.clip.left);
    let x1 = (((left + width * target.scale).ceil()) as u32).min(target.clip.right);
    let y0 = (top as u32).max(target.clip.top);
    let y1 = (((top + height * target.scale).ceil()) as u32).min(target.clip.bottom);
    (x0 < x1 && y0 < y1 && opacity > 0.0).then_some([x0, y0, x1, y1])
}

fn take_group_scratch(needed: usize) -> Vec<u8> {
    let mut buf = GROUP_SCRATCH.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
    buf.clear();
    buf.reserve(needed);
    buf
}

fn return_group_scratch(mut buf: Vec<u8>) {
    buf.clear();
    if buf.capacity() <= GROUP_SCRATCH_CAP {
        GROUP_SCRATCH.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.capacity() < buf.capacity() {
                *slot = buf;
            }
        });
    }
}

fn blend_group_rows(
    image: &mut RgbaImage,
    background: &[u8],
    [x0, y0, x1, y1]: [u32; 4],
    weight: u32,
) {
    let stride = image.width() as usize * 4;
    let row_bytes = (x1 - x0) as usize * 4;
    let inv = 256 - weight;
    for (i, base) in (y0..y1).zip(background.chunks_exact(row_bytes)) {
        let start = i as usize * stride + x0 as usize * 4;
        let dst_slice = &mut image.as_mut()[start..start + row_bytes];
        for (dst, src) in dst_slice
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(base.as_chunks::<4>().0)
        {
            let cur = u32::from_le_bytes(*dst);
            let old = u32::from_le_bytes(*src);
            let rb = (((cur & 0x00FF_00FF) * weight + (old & 0x00FF_00FF) * inv + 0x0080_0080)
                >> 8)
                & 0x00FF_00FF;
            let ga = (((cur >> 8) & 0x00FF_00FF) * weight
                + ((old >> 8) & 0x00FF_00FF) * inv
                + 0x0080_0080)
                & 0xFF00_FF00;
            *dst = (rb | ga).to_le_bytes();
        }
    }
}

fn rasterize_polygon_rows(
    target: &mut Target<'_>,
    device: &[[f64; 2]],
    [x0, y0, x1, y1]: [u32; 4],
    (alpha, color): (&mut [f64], Color),
) {
    let mut crossings = Vec::new();
    let mut stack_cross = [(0.0_f64, 0_i32); 32];
    let use_stack = device.len() <= stack_cross.len();
    if !use_stack {
        crossings.reserve(device.len());
    }
    let opacity = target.opacity;
    let stride = target.image.width() as usize;
    let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    for row in y0..y1 {
        alpha.fill(0.0);
        for sub in [0.125, 0.375, 0.625, 0.875] {
            if use_stack {
                let count = polygon_crossings_stack(device, f64::from(row) + sub, &mut stack_cross);
                cover_polygon_row(alpha, (x0, x1), &stack_cross[..count]);
            } else {
                polygon_crossings(device, f64::from(row) + sub, &mut crossings);
                cover_polygon_row(alpha, (x0, x1), &crossings);
            }
        }
        let line =
            &mut pixels[row as usize * stride + x0 as usize..row as usize * stride + x1 as usize];
        for (pixel, &cov) in line.iter_mut().zip(alpha.iter()) {
            if cov > 0.0 {
                blend_pixel_unchecked(pixel, color, cov.clamp(0.0, 1.0) * opacity);
            }
        }
    }
}

fn paint_radial_glow_row(
    line: &mut [[u8; 4]],
    row: u32,
    (px, py, r2, x0, x1): (f64, f64, f64, u32, u32),
    (color, opacity): (Color, f64),
) {
    let dy = f64::from(row) + 0.5 - py;
    let dy2 = dy * dy;
    if dy2 >= r2 {
        return;
    }
    let chord = (r2 - dy2).sqrt();
    let col_start = pixel_bound((px - chord - 0.5).floor()).max(x0);
    let col_end = pixel_bound((px + chord + 0.5).ceil()).min(x1);
    let inv_r2 = 1.0 / r2;
    for col in col_start..col_end {
        let dx = f64::from(col) + 0.5 - px;
        let d2 = (dx * dx + dy2) * inv_r2;
        if d2 < 1.0 {
            let edge = 1.0 - d2;
            blend_pixel_unchecked(
                &mut line[col as usize],
                color,
                (-2.6 * d2).exp() * edge * edge * opacity,
            );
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

fn paint_glass_box_interior(line: &mut [[u8; 4]], keep: f64, rim_ink: f64) {
    let mut last_in: Option<[u8; 4]> = None;
    let mut last_out = [0_u8; 4];
    for pixel in line {
        let cur = *pixel;
        if last_in == Some(cur) {
            *pixel = last_out;
        } else {
            let out = [
                byte(f64::from(cur[0]) * keep + rim_ink),
                byte(f64::from(cur[1]) * keep + rim_ink),
                byte(f64::from(cur[2]) * keep + rim_ink),
                byte(255.0 - f64::from(255 - cur[3]) * keep),
            ];
            last_in = Some(cur);
            last_out = out;
            *pixel = out;
        }
    }
}

fn paint_glass_span(line: &mut [[u8; 4]], span_sdf: f64, scale: f64, (shade, rim): (f64, f64)) {
    let span_outer = (0.5 - span_sdf).clamp(0.0, 1.0);
    if span_outer > 0.0 {
        let span_inner = (0.5 - (span_sdf + scale)).clamp(0.0, 1.0);
        let dark = (span_outer * shade).clamp(0.0, 1.0);
        let ring = ((span_outer - span_inner).max(0.0) * rim).clamp(0.0, 1.0);
        if dark > 0.0 || ring > 0.0 {
            paint_glass_box_interior(line, (1.0 - dark) * (1.0 - ring), 255.0 * ring);
        }
    }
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
    paint_glass_span(
        &mut line[start as usize..end as usize],
        dy - r,
        scale,
        (shade, rim),
    );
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
    let surface = surface_light(base, t);
    let rim_row = rim_light_alpha(t) * rim;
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
        let color = glass_pill_color_row(surface, rim_row, (span_outer, span_inner));
        target.fill_span(row, start..end, (color, span_outer));
    }
    let opacity = target.opacity;
    let stride = target.image.width() as usize;
    let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    let line = &mut pixels[row as usize * stride..][..stride];
    for col in (first..start).chain(end..last) {
        let sdf = rounded_sdf((f64::from(col) + 0.5, py), edges, r);
        let outer = (0.5 - sdf).clamp(0.0, 1.0);
        if outer > 0.0 {
            let inner = (0.5 - (sdf + scale)).clamp(0.0, 1.0);
            let color = glass_pill_color_row(surface, rim_row, (outer, inner));
            blend_pixel_unchecked(&mut line[col as usize], color, outer * opacity);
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
    let opacity = target.opacity;
    let stride = target.image.width() as usize;
    let (pixels, _) = target.image.as_mut().as_chunks_mut::<4>();
    let line = &mut pixels[row as usize * stride..][..stride];
    for col in (first..start).chain(end..last) {
        let sdf = rounded_sdf((f64::from(col) + 0.5, py), edges, r);
        let ring = ((0.5 - sdf).clamp(0.0, 1.0) - (0.5 - (sdf + stroke)).clamp(0.0, 1.0)).max(0.0);
        if ring > 0.0 {
            blend_pixel_unchecked(&mut line[col as usize], color, ring * opacity);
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

#[inline]
fn glass_pill_color_row(surface: Color, rim_row: f64, (outer, inner): (f64, f64)) -> Color {
    let ring = (outer - inner).max(0.0);
    if ring <= 0.0 || rim_row <= 0.0 {
        return surface;
    }
    let frac = (ring / outer).clamp(0.0, 1.0);
    tint(surface, WHITE, rim_row * frac)
}

fn transform_points_buf<'a>(
    target: &Target<'_>,
    points: &[[f64; 2]],
    pad: f64,
    (stack, heap): (&'a mut [[f64; 2]; 32], &'a mut Vec<[f64; 2]>),
) -> (&'a [[f64; 2]], [u32; 4]) {
    let scale = target.scale;
    let (ox, oy) = target.origin;
    let out: &mut [[f64; 2]] = if points.len() <= stack.len() {
        &mut stack[..points.len()]
    } else {
        heap.resize(points.len(), [0.0; 2]);
        heap.as_mut_slice()
    };
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    for (dst, &[px, py]) in out.iter_mut().zip(points) {
        let (dx, dy) = ((px + ox) * scale, (py + oy) * scale);
        min_x = min_x.min(dx);
        min_y = min_y.min(dy);
        max_x = max_x.max(dx);
        max_y = max_y.max(dy);
        *dst = [dx, dy];
    }
    let x0 = pixel_bound((min_x - pad).floor()).max(target.clip.left);
    let x1 = pixel_bound((max_x + pad).ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 = pixel_bound((min_y - pad).floor()).max(target.clip.top);
    let y1 = pixel_bound((max_y + pad).ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    (out, [x0, y0, x1, y1])
}

fn polygon_crossings_stack(points: &[[f64; 2]], y: f64, out: &mut [(f64, i32); 32]) -> usize {
    let mut count = 0;
    let Some(&[mut ax, mut ay]) = points.last() else {
        return 0;
    };
    for &[bx, by] in points {
        if (ay > y) != (by > y) {
            let x = ax + (bx - ax) * (y - ay) / (by - ay);
            out[count] = (x, if by > ay { 1 } else { -1 });
            count += 1;
        }
        (ax, ay) = (bx, by);
    }
    out[..count].sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    count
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

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Weighted channel sum divided by 65536 fits strictly in 0..=255"
)]
fn blend_rgb_q16(pixel: &mut [u8; 4], ink: Color, weight: u32) {
    let w = weight.min(65_536);
    let inv = 65_536 - w;
    let rb_px = u64::from(pixel[0]) | (u64::from(pixel[2]) << 32);
    let rb_ink = u64::from(ink[0]) | (u64::from(ink[2]) << 32);
    let rb = rb_px * u64::from(inv) + rb_ink * u64::from(w) + 0x0000_8000_0000_8000;
    pixel[0] = (rb >> 16) as u8;
    pixel[1] = ((u32::from(pixel[1]) * inv + u32::from(ink[1]) * w + 32_768) >> 16) as u8;
    pixel[2] = (rb >> 48) as u8;
    if pixel[3] != 255 && GLASS_OVERLAY.get() {
        pixel[3] = ((u32::from(pixel[3]) * inv + 255 * w + 32_768) >> 16) as u8;
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Clamped opacity in 0..=1 maps to 0..=65793"
)]
fn opacity_q24(opacity: f64) -> u64 {
    (opacity.clamp(0.0, 1.0) * (65_536.0 * 256.0 / 255.0)).round() as u64
}

#[inline]
fn alpha_at(alpha: &[u8], (width, height): (usize, usize), (col, row): (i32, i32)) -> u32 {
    if col < 0 || row < 0 {
        return 0;
    }
    let (c, r) = (col.cast_unsigned() as usize, row.cast_unsigned() as usize);
    if c < width && r < height {
        u32::from(alpha[r * width + c])
    } else {
        0
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Fixed-point coordinates and weights stay within bounded image dimensions"
)]
fn draw_scaled_label_row(
    line: &mut [[u8; 4]],
    label: &super::text::Label,
    (height, y_fixed, x_start, x_step): (usize, i64, i64, i64),
    (op_q24, ink): (u64, Color),
) {
    let width = label.width;
    let y0 = (y_fixed >> 16) as i32;
    let wy = ((y_fixed & 0xFFFF) >> 8) as u32;
    let keep_y = 256 - wy;
    let mut x_fixed = x_start;
    for pixel in line {
        let x0 = (x_fixed >> 16) as i32;
        let wx = ((x_fixed & 0xFFFF) >> 8) as u32;
        x_fixed += x_step;
        let keep_x = 256 - wx;
        let top = alpha_at(&label.alpha, (width, height), (x0, y0)) * keep_x
            + alpha_at(&label.alpha, (width, height), (x0 + 1, y0)) * wx;
        let bot = alpha_at(&label.alpha, (width, height), (x0, y0 + 1)) * keep_x
            + alpha_at(&label.alpha, (width, height), (x0 + 1, y0 + 1)) * wx;
        let sample_q16 = top * keep_y + bot * wy;
        if sample_q16 > 0 {
            let weight = ((u64::from(sample_q16) * op_q24 + 8_388_608) >> 24) as u32;
            if weight > 0 {
                blend_rgb_q16(pixel, ink, weight);
            }
        }
    }
}

fn clip_label_columns(
    left: i32,
    count: usize,
    (clip_left, clip_right): (u32, u32),
) -> Option<(usize, usize, usize)> {
    let start_x = i64::from(clip_left).max(i64::from(left));
    let end_x = i64::from(clip_right).min(i64::from(left) + i64::try_from(count).ok()?);
    if start_x >= end_x {
        return None;
    }
    let col_start = usize::try_from(start_x - i64::from(left)).ok()?;
    let len = usize::try_from(end_x - start_x).ok()?;
    let dst_x = usize::try_from(start_x).ok()?;
    Some((col_start, len, dst_x))
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Clamped weight in 0..=1 maps to 0..=65536"
)]
fn blend_faded_pixel(
    dst: &mut [u8; 4],
    (x, clip, scale): (u32, Clip, f64),
    (fade, ink, opacity): ((f64, f64), Color, f64),
    sample_255: f64,
) {
    let edge = edge_fade_factor(x, clip, scale, fade);
    if edge <= 0.0 {
        return;
    }
    let w = ((edge * sample_255 / 255.0 * opacity).clamp(0.0, 1.0) * 65_536.0).round() as u32;
    if w > 0 {
        blend_rgb_q16(dst, ink, w);
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point weight fits in 0..=65536"
)]
fn blit_int_row(line: &mut [[u8; 4]], mask: &[u8], (col_start, op_q24, ink): (usize, u64, Color)) {
    let scale_q24 = op_q24 as u32;
    let full_opaque = scale_q24 == 65_793;
    let overlay = GLASS_OVERLAY.get();
    let rb_ink = u64::from(ink[0]) | (u64::from(ink[2]) << 32);
    let g_ink = u32::from(ink[1]);
    for (dst, &cov) in line.iter_mut().zip(&mask[col_start..]) {
        if cov == 0 {
            continue;
        }
        if cov == 255 && full_opaque {
            dst[0] = ink[0];
            dst[1] = ink[1];
            dst[2] = ink[2];
            if overlay {
                dst[3] = 255;
            }
            continue;
        }
        let w = ((u32::from(cov) * scale_q24 + 128) >> 8).min(65_536);
        let inv = 65_536 - w;
        let rb_px = u64::from(dst[0]) | (u64::from(dst[2]) << 32);
        let rb = rb_px * u64::from(inv) + rb_ink * u64::from(w) + 0x0000_8000_0000_8000;
        dst[0] = (rb >> 16) as u8;
        dst[1] = ((u32::from(dst[1]) * inv + g_ink * w + 32_768) >> 16) as u8;
        dst[2] = (rb >> 48) as u8;
        if overlay {
            dst[3] = ((u32::from(dst[3]) * inv + 255 * w + 32_768) >> 16) as u8;
        }
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point weight fits in 0..=65536"
)]
fn blit_subx_row(
    line: &mut [[u8; 4]],
    mask: &[u8],
    (col_start, wx): (usize, u32),
    (op_q24, ink): (u64, Color),
) {
    let keep_x = 256 - wx;
    let mut prev = if col_start == 0 {
        0
    } else {
        u32::from(mask[col_start - 1])
    };
    for (i, dst) in line.iter_mut().enumerate() {
        let col = col_start + i;
        let cur = if col < mask.len() {
            u32::from(mask[col])
        } else {
            0
        };
        let sample_q8 = cur * keep_x + prev * wx;
        prev = cur;
        if sample_q8 > 64 {
            let weight = ((u64::from(sample_q8) * op_q24 + 32_768) >> 16) as u32;
            blend_rgb_q16(dst, ink, weight);
        }
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point weight fits in 0..=65536"
)]
fn blit_suby_row(
    line: &mut [[u8; 4]],
    (cur, prev): (Option<&[u8]>, Option<&[u8]>),
    (col_start, wy): (usize, u32),
    (op_q24, ink): (u64, Color),
) {
    let keep_y = 256 - wy;
    match (cur, prev) {
        (Some(c), Some(p)) => {
            for (dst, (&a, &b)) in line
                .iter_mut()
                .zip(c[col_start..].iter().zip(&p[col_start..]))
            {
                let sample_q8 = u32::from(a) * keep_y + u32::from(b) * wy;
                if sample_q8 > 64 {
                    let weight = ((u64::from(sample_q8) * op_q24 + 32_768) >> 16) as u32;
                    blend_rgb_q16(dst, ink, weight);
                }
            }
        }
        (Some(c), None) => {
            for (dst, &a) in line.iter_mut().zip(&c[col_start..]) {
                let sample_q8 = u32::from(a) * keep_y;
                if sample_q8 > 64 {
                    let weight = ((u64::from(sample_q8) * op_q24 + 32_768) >> 16) as u32;
                    blend_rgb_q16(dst, ink, weight);
                }
            }
        }
        (None, Some(p)) => {
            for (dst, &b) in line.iter_mut().zip(&p[col_start..]) {
                let sample_q8 = u32::from(b) * wy;
                if sample_q8 > 64 {
                    let weight = ((u64::from(sample_q8) * op_q24 + 32_768) >> 16) as u32;
                    blend_rgb_q16(dst, ink, weight);
                }
            }
        }
        (None, None) => {}
    }
}

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Fixed-point weight fits in 0..=65536"
)]
fn blit_subxy_row(
    line: &mut [[u8; 4]],
    (cur, prev): (Option<&[u8]>, Option<&[u8]>),
    (col_start, wx, wy): (usize, u32, u32),
    (op_q24, ink): (u64, Color),
) {
    let (keep_x, keep_y) = (256 - wx, 256 - wy);
    let mut prev_c = col_start
        .checked_sub(1)
        .and_then(|idx| cur.and_then(|s| s.get(idx)))
        .copied()
        .map_or(0, u32::from);
    let mut prev_p = col_start
        .checked_sub(1)
        .and_then(|idx| prev.and_then(|s| s.get(idx)))
        .copied()
        .map_or(0, u32::from);
    let cur_tail = cur.map_or(&[][..], |s| s.get(col_start..).unwrap_or(&[]));
    let prev_tail = prev.map_or(&[][..], |s| s.get(col_start..).unwrap_or(&[]));
    for (i, dst) in line.iter_mut().enumerate() {
        let c = cur_tail.get(i).copied().map_or(0, u32::from);
        let p = prev_tail.get(i).copied().map_or(0, u32::from);
        let cur_h = c * keep_x + prev_c * wx;
        let prev_h = p * keep_x + prev_p * wx;
        prev_c = c;
        prev_p = p;
        let sample_q16 = cur_h * keep_y + prev_h * wy;
        if sample_q16 > 16_384 {
            let weight = ((u64::from(sample_q16) * op_q24 + 8_388_608) >> 24) as u32;
            blend_rgb_q16(dst, ink, weight);
        }
    }
}

fn blit_faded_row(
    line: &mut [[u8; 4]],
    (cur, prev): (Option<&[u8]>, Option<&[u8]>),
    (col_start, dst_x, clip, scale): (usize, u32, Clip, f64),
    (fx, fy, fade, ink, opacity): (f64, f64, (f64, f64), Color, f64),
) {
    let (keep_x, keep_y) = (1.0 - fx, 1.0 - fy);
    let at = |row: Option<&[u8]>, idx: usize| -> f64 {
        row.and_then(|s| s.get(idx)).copied().map_or(0.0, f64::from)
    };
    for (i, dst) in line.iter_mut().enumerate() {
        let col = col_start + i;
        let pcol = col.checked_sub(1);
        let cur_h = at(cur, col) * keep_x + pcol.map_or(0.0, |idx| at(cur, idx)) * fx;
        let prev_h = at(prev, col) * keep_x + pcol.map_or(0.0, |idx| at(prev, idx)) * fx;
        let sample = cur_h * keep_y + prev_h * fy;
        if sample > 0.25 {
            let x = dst_x + u32::try_from(i).unwrap_or(0);
            blend_faded_pixel(dst, (x, clip, scale), (fade, ink, opacity), sample);
        }
    }
}

#[derive(Clone, Copy)]
struct LabelBlitStyle {
    x_int: bool,
    fx: f64,
    fy: f64,
    wx: u32,
    wy: u32,
    op_q24: u64,
    fade: (f64, f64),
    ink: Color,
    opacity: f64,
    has_fade: bool,
}

impl LabelBlitStyle {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "Subpixel fractions in 0..=1 map cleanly to 0..=256"
    )]
    fn new(
        (x_int, fx, fy): (bool, f64, f64),
        (fade, ink, has_fade): ((f64, f64), Color, bool),
        opacity: f64,
    ) -> Self {
        Self {
            x_int,
            fx,
            fy,
            wx: (fx * 256.0).round() as u32,
            wy: (fy * 256.0).round() as u32,
            op_q24: opacity_q24(opacity),
            fade,
            ink,
            opacity,
            has_fade,
        }
    }
}

#[inline]
fn blit_y_int_dispatch(
    line: &mut [[u8; 4]],
    mask: &[u8],
    geom: (usize, u32, Clip, f64),
    style: LabelBlitStyle,
) {
    if style.has_fade {
        let fx_eff = if style.x_int { 0.0 } else { style.fx };
        blit_faded_row(
            line,
            (Some(mask), None),
            geom,
            (fx_eff, 0.0, style.fade, style.ink, style.opacity),
        );
    } else if style.x_int {
        blit_int_row(line, mask, (geom.0, style.op_q24, style.ink));
    } else {
        blit_subx_row(line, mask, (geom.0, style.wx), (style.op_q24, style.ink));
    }
}

#[inline]
fn blit_suby_dispatch(
    line: &mut [[u8; 4]],
    pair: (Option<&[u8]>, Option<&[u8]>),
    geom: (usize, u32, Clip, f64),
    style: LabelBlitStyle,
) {
    if style.has_fade {
        let fx_eff = if style.x_int { 0.0 } else { style.fx };
        blit_faded_row(
            line,
            pair,
            geom,
            (fx_eff, style.fy, style.fade, style.ink, style.opacity),
        );
    } else if style.x_int {
        blit_suby_row(line, pair, (geom.0, style.wy), (style.op_q24, style.ink));
    } else {
        blit_subxy_row(
            line,
            pair,
            (geom.0, style.wx, style.wy),
            (style.op_q24, style.ink),
        );
    }
}

struct BlendLut {
    channels: [[u8; 256]; 3],
    mono: bool,
}

impl BlendLut {
    fn channel_table(target: u8, weight: f64) -> [u8; 256] {
        let c = f64::from(target);
        std::array::from_fn(|v| {
            let base = f64::from(u8::try_from(v).unwrap_or(255));
            byte(base + (c - base) * weight)
        })
    }

    fn new(color: Color, weight: f64) -> Self {
        let mono = color[0] == color[1] && color[1] == color[2];
        let red = Self::channel_table(color[0], weight);
        let channels = if mono {
            [red, [0; 256], [0; 256]]
        } else {
            [
                red,
                Self::channel_table(color[1], weight),
                Self::channel_table(color[2], weight),
            ]
        };
        Self { channels, mono }
    }

    fn apply(&self, line: &mut [[u8; 4]]) {
        if self.mono {
            let lut = &self.channels[0];
            for pixel in line {
                pixel[0] = lut[usize::from(pixel[0])];
                pixel[1] = lut[usize::from(pixel[1])];
                pixel[2] = lut[usize::from(pixel[2])];
            }
        } else {
            let [r, g, b] = &self.channels;
            for pixel in line {
                pixel[0] = r[usize::from(pixel[0])];
                pixel[1] = g[usize::from(pixel[1])];
                pixel[2] = b[usize::from(pixel[2])];
            }
        }
    }
}

fn fill_span_blended(line: &mut [[u8; 4]], color: Color, weight: f64) {
    let mono = color[0] == color[1] && color[1] == color[2];
    if (mono && line.len() >= 128) || (!mono && line.len() >= 256) {
        BlendLut::new(color, weight).apply(line);
        return;
    }
    let flat = color.map(|v| byte(f64::from(v) * weight));
    let [c0, c1, c2] = color.map(f64::from);
    let mut last_in = [0_u8; 3];
    let mut last_out = flat;
    for pixel in line {
        let cur = [pixel[0], pixel[1], pixel[2]];
        let out = if cur == last_in {
            last_out
        } else {
            let computed = [
                byte(f64::from(cur[0]) + (c0 - f64::from(cur[0])) * weight),
                byte(f64::from(cur[1]) + (c1 - f64::from(cur[1])) * weight),
                byte(f64::from(cur[2]) + (c2 - f64::from(cur[2])) * weight),
            ];
            last_in = cur;
            last_out = computed;
            computed
        };
        pixel[0] = out[0];
        pixel[1] = out[1];
        pixel[2] = out[2];
    }
}

impl Target<'_> {
    pub(crate) fn fill_span(
        &mut self,
        row: u32,
        span: std::ops::Range<u32>,
        (color, coverage): (Color, f64),
    ) {
        let weight = coverage * self.opacity;
        if span.is_empty() || weight <= 0.0 {
            return;
        }
        let offset = row as usize * self.image.width() as usize;
        let (pixels, _) = self.image.as_mut().as_chunks_mut::<4>();
        let line = &mut pixels[offset + span.start as usize..offset + span.end as usize];
        if GLASS_OVERLAY.get() {
            if weight >= 1.0 {
                line.fill([color[0], color[1], color[2], 255]);
            } else {
                for pixel in line {
                    blend_pixel_unchecked(pixel, color, weight);
                }
            }
            return;
        }
        if weight >= 1.0 {
            for pixel in line {
                pixel[0] = color[0];
                pixel[1] = color[1];
                pixel[2] = color[2];
            }
        } else {
            fill_span_blended(line, color, weight);
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "Scaled glyph masks fit well within i64 16.16 fixed-point coordinates"
    )]
    pub fn draw_label_scaled(
        &mut self,
        label: &super::text::Label,
        center: (f64, f64),
        (zoom, ink): (f64, Color),
    ) -> Result<()> {
        if label.width == 0 || zoom <= 1e-4 || self.opacity <= 0.0 {
            return Ok(());
        }
        if (zoom - 1.0).abs() <= 1e-4 {
            return self.draw_label(label, center, ink);
        }
        let (height, pad) = (label.alpha.len() / label.width, (0.5 * zoom + 0.5).max(1.0));
        let [cx, cy] = [self.origin.0 + center.0, self.origin.1 + center.1].map(|v| v * self.scale);
        let x0 = pixel_bound((cx + label.left * zoom - pad).floor()).max(self.clip.left);
        let x1 = pixel_bound((cx + (label.left + label.width as f64) * zoom + pad).ceil())
            .min(self.clip.right.min(self.image.width()));
        let y0 = pixel_bound((cy + label.top * zoom - pad).floor()).max(self.clip.top);
        let y1 = pixel_bound((cy + (label.top + height as f64) * zoom + pad).ceil())
            .min(self.clip.bottom.min(self.image.height()));
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        let step = (65_536.0 / zoom).round() as i64;
        let x_start =
            (((f64::from(x0) + 0.5 - cx) / zoom - label.left - 0.5) * 65_536.0).round() as i64;
        let mut y_fixed =
            (((f64::from(y0) + 0.5 - cy) / zoom - label.top - 0.5) * 65_536.0).round() as i64;
        let op_q24 = opacity_q24(self.opacity);
        let stride = self.image.width() as usize;
        let (pixels, _) = self.image.as_mut().as_chunks_mut::<4>();
        for row in y0..y1 {
            let start = row as usize * stride;
            let line = &mut pixels[start + x0 as usize..start + x1 as usize];
            draw_scaled_label_row(line, label, (height, y_fixed, x_start, step), (op_q24, ink));
            y_fixed += step;
        }
        Ok(())
    }

    pub fn draw_label(
        &mut self,
        label: &super::text::Label,
        center: (f64, f64),
        ink: Color,
    ) -> Result<()> {
        self.draw_label_faded(label, (center, (0.0, 0.0)), ink)
    }

    fn draw_label_rows_y_int(
        &mut self,
        label: &super::text::Label,
        (left, top, x_int, fx): (i32, i32, bool, f64),
        (fade, ink, has_fade): ((f64, f64), Color, bool),
    ) -> Result<()> {
        let clip_r = self.clip.right.min(self.image.width());
        let span = label.width + usize::from(!x_int);
        let Some((col_start, len, dst_x)) =
            clip_label_columns(left, span, (self.clip.left, clip_r))
        else {
            return Ok(());
        };
        let style = LabelBlitStyle::new((x_int, fx, 0.0), (fade, ink, has_fade), self.opacity);
        let (clip, scale, x0) = (self.clip, self.scale, u32::try_from(dst_x)?);
        let (clip_b, stride) = (
            clip.bottom.min(self.image.height()),
            self.image.width() as usize,
        );
        let (pixels, _) = self.image.as_mut().as_chunks_mut::<4>();
        for (row, mask) in label.alpha.chunks_exact(label.width).enumerate() {
            let Ok(y) = u32::try_from(top + i32::try_from(row)?) else {
                continue;
            };
            if y >= clip.top && y < clip_b {
                let line =
                    &mut pixels[y as usize * stride + dst_x..y as usize * stride + dst_x + len];
                blit_y_int_dispatch(line, mask, (col_start, x0, clip, scale), style);
            }
        }
        Ok(())
    }

    fn draw_label_rows_subpixel_y(
        &mut self,
        label: &super::text::Label,
        (left, top, x_int, (fx, fy)): (i32, i32, bool, (f64, f64)),
        (fade, ink, has_fade): ((f64, f64), Color, bool),
    ) -> Result<()> {
        let (width, height) = (label.width, label.alpha.len() / label.width);
        let clip_r = self.clip.right.min(self.image.width());
        let span = width + usize::from(!x_int);
        let Some((col_start, len, dst_x)) =
            clip_label_columns(left, span, (self.clip.left, clip_r))
        else {
            return Ok(());
        };
        let style = LabelBlitStyle::new((x_int, fx, fy), (fade, ink, has_fade), self.opacity);
        let (clip, scale, x0) = (self.clip, self.scale, u32::try_from(dst_x)?);
        let (clip_b, stride) = (
            clip.bottom.min(self.image.height()),
            self.image.width() as usize,
        );
        let (pixels, _) = self.image.as_mut().as_chunks_mut::<4>();
        let slice =
            |idx: usize| (idx < height).then(|| &label.alpha[idx * width..(idx + 1) * width]);
        for row in 0..=height {
            let Ok(y) = u32::try_from(top + i32::try_from(row)?) else {
                continue;
            };
            if y >= clip.top && y < clip_b {
                let pair = (slice(row), row.checked_sub(1).and_then(slice));
                let line =
                    &mut pixels[y as usize * stride + dst_x..y as usize * stride + dst_x + len];
                blit_suby_dispatch(line, pair, (col_start, x0, clip, scale), style);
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
        if label.width == 0 || self.opacity <= 0.0 {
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
            overlay_coverage(&mut pixel.0, coverage * self.opacity);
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

#[derive(Clone, Copy)]
#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
pub struct BatchTransform {
    pub clip: Clip,
    pub surface_width: u32,
    pub surface_height: u32,
    pub origin: (f64, f64),
    pub scale: f64,
    pub opacity: f64,
}

#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
impl BatchTransform {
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

    #[must_use]
    pub fn pixel_clip(&self) -> [f32; 4] {
        [
            u32_f32(self.clip.left),
            u32_f32(self.clip.top),
            u32_f32(self.clip.right.min(self.surface_width)),
            u32_f32(self.clip.bottom.min(self.surface_height)),
        ]
    }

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

#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
pub struct BatchedCanvas<'a, 'b> {
    pub canvas: &'a mut Canvas<'b>,
    pub batch: &'a mut UiBatchBuilder,
    mirror_cpu: bool,
}

#[allow(
    dead_code,
    reason = "Additive GPU batching surface for render.rs callers and GPU pipeline tests"
)]
impl<'a> Canvas<'a> {
    pub fn with_batch<'b>(&'b mut self, batch: &'b mut UiBatchBuilder) -> BatchedCanvas<'b, 'a> {
        BatchedCanvas {
            canvas: self,
            batch,
            mirror_cpu: false,
        }
    }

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
    pub fn fill(&mut self, rect: Rect, radius: f64, color: Color) {
        self.canvas
            .target
            .batch_transform()
            .record_fill(self.batch, (rect, radius), color);
        if self.mirror_cpu {
            self.canvas.fill(rect, radius, color);
        }
    }

    pub fn gradient(&mut self, rect: Rect, radius: f64, colors: (Color, Color, Color)) {
        self.canvas
            .target
            .batch_transform()
            .record_gradient(self.batch, (rect, radius), colors);
        if self.mirror_cpu {
            self.canvas.gradient(rect, radius, colors);
        }
    }

    pub fn glass_pill(&mut self, rect: Rect, radius: f64, style: (Color, f64)) {
        self.canvas
            .target
            .batch_transform()
            .record_glass_pill(self.batch, (rect, radius), style);
        if self.mirror_cpu {
            self.canvas.glass_pill(rect, radius, style);
        }
    }

    pub fn glass_box(&mut self, rect: Rect, radius: f64, alpha: (f64, f64)) {
        self.canvas
            .target
            .batch_transform()
            .record_glass_box(self.batch, (rect, radius), alpha);
        if self.mirror_cpu {
            self.canvas.glass_box(rect, radius, alpha);
        }
    }

    pub fn rounded_ring(&mut self, rect: Rect, radius: f64, style: (f64, Color)) {
        self.canvas
            .target
            .batch_transform()
            .record_rounded_ring(self.batch, (rect, radius), style);
        if self.mirror_cpu {
            self.canvas.rounded_ring(rect, radius, style);
        }
    }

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

    #[must_use]
    pub fn stats(&self) -> UiBatchStats {
        self.batch.stats()
    }

    #[must_use]
    pub fn draw_calls(&self) -> usize {
        self.batch.draw_call_count()
    }

    #[must_use]
    pub fn instance_count(&self) -> usize {
        self.batch.instance_count()
    }
}
