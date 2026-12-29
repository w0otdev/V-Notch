//! Native grayscale glyph masks for text on a transparent layered window.

use std::borrow::Borrow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::sync::OnceLock;

use vnotch_core::foundation::arena::{FrameArena, SliceSpan, StrSpan, TypedArena};

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_FACE_TYPE_CFF,
    DWRITE_FONT_FACE_TYPE_TRUETYPE, DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_KERNING,
    DWRITE_FONT_METRICS, DWRITE_FONT_SIMULATIONS_NONE, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_GLYPH_METRICS,
    DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE_DISABLED,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_SCRIPT_ANALYSIS,
    DWRITE_SHAPING_GLYPH_PROPERTIES, DWRITE_SHAPING_TEXT_PROPERTIES,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1, DWRITE_TYPOGRAPHIC_FEATURES,
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory2, IDWriteFactory5, IDWriteFontCollection,
    IDWriteFontFace, IDWriteFontFace3, IDWriteFontFallback, IDWriteGlyphRunAnalysis,
    IDWriteInMemoryFontFileLoader, IDWriteTextAnalyzer,
};
use windows::core::{BOOL, Interface, PCWSTR, w};

use super::Result;

#[path = "text_fallback.rs"]
mod fallback;

const ROUNDED_HEAVY: &[u8] = include_bytes!("../../../../Fonts/SF-Pro-Rounded-Heavy.otf");
const ICONS: &[u8] = include_bytes!("../../../../Fonts/segmdl2.ttf");

pub fn word_left(text: &str, caret: usize) -> usize {
    let prefix = text[..caret].trim_end();
    let alnum = prefix.ends_with(char::is_alphanumeric);
    prefix
        .trim_end_matches(|ch: char| !ch.is_whitespace() && ch.is_alphanumeric() == alnum)
        .len()
}

pub fn word_right(text: &str, caret: usize) -> usize {
    let suffix = &text[caret..];
    let alnum = suffix.starts_with(char::is_alphanumeric);
    let tail = suffix
        .trim_start_matches(|ch: char| !ch.is_whitespace() && ch.is_alphanumeric() == alnum)
        .trim_start();
    text.len() - tail.len()
}

pub fn word_range(text: &str, position: usize) -> std::ops::Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let mut pos = text.floor_char_boundary(position.min(text.len()));
    if pos == text.len() {
        pos = text.floor_char_boundary(pos.saturating_sub(1));
    }
    let class = |ch: char| -> u8 {
        if ch.is_alphanumeric() || ch == '_' {
            0
        } else if ch.is_whitespace() {
            1
        } else {
            2
        }
    };
    let target = text[pos..].chars().next().map_or(0, class);
    let start = text[..pos]
        .char_indices()
        .rev()
        .take_while(|&(_, ch)| class(ch) == target)
        .last()
        .map_or(pos, |(i, _)| i);
    let end = text[pos..]
        .char_indices()
        .take_while(|&(_, ch)| class(ch) == target)
        .last()
        .map_or(pos, |(i, ch)| pos + i + ch.len_utf8());
    start..end
}

#[derive(Clone, Copy)]
pub enum Weight {
    Bold,
    Semibold,
    Medium,
    Regular,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bidi_controls_and_cjk_punctuation_use_directwrite_layout() -> Result<()> {
        let mut font = Font::display(120, Weight::Regular)?;
        for sample in [
            "\u{2066}abc\u{2069}",
            "\u{202a}abc\u{202c}",
            "\u{fb50}",
            "\u{fe70}",
        ] {
            assert!(font.needs_layout(sample)?, "{sample:?}");
        }
        let lines = font.wrap_lines("「日本語の句読点テスト」、（全角記号）！", 96.0, 14.0)?;
        assert!(lines.len() >= 2);
        assert_eq!(lines.concat(), "「日本語の句読点テスト」、（全角記号）！");
        Ok(())
    }

    #[test]
    fn mirrored_label_keeps_the_fractional_origin_on_the_same_side() -> Result<()> {
        let mut font = Font::display(120, Weight::Bold)?;
        font.set_rtl(true);
        for half in [false, true] {
            let label = font.label_at("إعدادات Spotlight", 12.0, half)?;
            let expected =
                -label.left - f64::from(u32::try_from(label.width)?) + f64::from(u8::from(half));
            font.set_mirrored_parent(true);
            let mirrored = font.label_at("إعدادات Spotlight", 12.0, half)?;
            assert!((mirrored.left - expected).abs() < 1e-6);
            font.set_mirrored_parent(false);
            font.set_rtl(true);
        }
        Ok(())
    }

    #[test]
    fn wrapping_uses_the_same_advances_as_paint_without_rasterizing_words() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut font = Font::display(dpi, Weight::Bold)?;
            let mut reference = Font::display(dpi, Weight::Bold)?;
            let width = reference.label("AV To", 12.0)?.advance;
            assert_eq!(font.wrap_lines("AV To WA", width, 12.0)?, ["AV To", "WA"]);
            assert!(font.cache.is_empty());

            for size in [12.0, 14.0, 12.0] {
                for word in [
                    "Việt",
                    "Tiếng",
                    "thời",
                    "tiết",
                    "Alphanumerics",
                    "日本語",
                    "العربية",
                ] {
                    let measured = font.word_advance(word, size)?;
                    let drawn = reference.label(word, size)?.advance;
                    assert_eq!(measured.to_bits(), drawn.to_bits(), "{word} {dpi} {size}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn fallback_shapes_distinct_glyphs_in_localized_device_labels() -> Result<()> {
        let mut font = Font::menu(120, Weight::Semibold)?;
        for (first, second) in [
            ("蓝", "牙"),
            ("デ", "ス"),
            ("설", "정"),
            ("से", "टिं"),
            ("متصل", "جهاز"),
        ] {
            let first_mask = font.label(first, 13.0)?.alpha.clone();
            assert!(first_mask.iter().any(|&v| v > 0), "{first}");
            assert!(
                first_mask != font.label(second, 13.0)?.alpha,
                "{first} and {second}"
            );
        }
        Ok(())
    }

    #[test]
    fn private_preview_wraps_unicode_without_retaining_plaintext_in_labels() -> Result<()> {
        let mut font = Font::display(120, Weight::Semibold)?;
        let text = "mẫu 🌙\r\n密碼\nمرحبا";
        let rows = font.private_lines(text, 14.0, 182.0)?;
        assert_eq!(rows, ["mẫu 🌙", "密碼", "مرحبا"]);
        for row in rows {
            assert!(font.private_label(row, 14.0)?.width > 0);
        }
        assert!(font.cache.is_empty());
        Ok(())
    }

    #[test]
    fn tray_labels_match_wpf_ideal_advances() -> Result<()> {
        for (weight, text, size) in [
            (Weight::Bold, "Text", 12.0),
            (Weight::Semibold, "Meeting at noon", 14.0),
            (Weight::Semibold, "Project notes", 14.0),
        ] {
            let mut face = Font::display(96, weight)?;
            let mut reference = Font::display(96, Weight::Regular)?;
            let actual = face.label(text, size)?.advance;
            let unified = reference.label(text, size)?.advance;
            assert!(actual > 0.0 && (actual - unified).abs() < 1e-6);
        }
        Ok(())
    }

    #[test]
    fn shared_directwrite_face_and_fallback_reuse_across_fonts_and_weights() -> Result<()> {
        let bold = Font::display(96, Weight::Bold)?;
        let regular = Font::animated(120, Weight::Regular)?;
        assert!(Rc::ptr_eq(&bold.shared, &regular.shared));
        assert_eq!(bold.shared.metrics.designUnitsPerEm, 2048);
        let a = bold.fallback_family()?;
        let b = regular.fallback_family()?;
        assert!(Rc::ptr_eq(&a, &b));
        Ok(())
    }

    #[test]
    fn directwrite_rasterizes_the_bundled_face_at_device_scale() -> Result<()> {
        let mut font = Font::new(96)?;
        let small = font.label("25:00", 28.0)?;
        assert!(small.alpha.iter().any(|&value| value > 200));
        assert!(small.alpha.iter().any(|&value| (1..255).contains(&value)));
        let width = small.width;
        let mut scaled = Font::new(144)?;
        assert!(scaled.label("25:00", 28.0)?.width > width);
        Ok(())
    }

    #[test]
    fn private_label_enhances_animated_filter_and_preserves_rtl_bold() -> Result<()> {
        let ink = |label: Label| label.alpha.iter().map(|&v| u64::from(v)).sum::<u64>();
        let mut plain = Font::display(96, Weight::Bold)?;
        let mut animated = Font::animated(96, Weight::Bold)?;
        assert!(
            ink(animated.private_label("Hello", 12.5)?) > ink(plain.private_label("Hello", 12.5)?)
        );

        animated.set_rtl(true);
        let mut ltr = Font::animated(96, Weight::Bold)?;
        assert_eq!(
            ink(animated.private_label("Hello", 12.5)?),
            ink(ltr.private_label("Hello", 12.5)?)
        );
        assert!(ink(animated.private_label("مرحبا", 12.5)?) > 0);
        Ok(())
    }

    #[test]
    fn private_label_with_boxes_handles_bidi_and_cluster_splits() -> Result<()> {
        let mut rtl_font = Font::animated(96, Weight::Bold)?;
        rtl_font.set_rtl(true);
        let (_, boxes) =
            rtl_font.private_label_with_boxes("Hello world", 12.5, &[(0, 5), (6, 11)])?;
        assert!(!boxes[0][0].rtl && !boxes[1][0].rtl);
        assert!(boxes[0][0].left < boxes[1][0].left);

        let mut ltr_font = Font::animated(96, Weight::Bold)?;
        let (_, ar) =
            ltr_font.private_label_with_boxes("مرحبا عالم", 12.5, &[(0, 10), (11, 19)])?;
        assert!(ar[0][0].rtl && ar[1][0].rtl);
        assert!(ar[0][0].left > ar[1][0].left);

        let cluster = "لا";
        let split = "ل".len();
        let (_, halves) = ltr_font.private_label_with_boxes(
            cluster,
            12.5,
            &[(0, split), (split, cluster.len())],
        )?;
        assert!(halves[0][0].width > 0.0 && halves[1][0].width > 0.0);
        assert!(halves[0][0].left > halves[1][0].left);
        assert!(((halves[1][0].left + halves[1][0].width) - halves[0][0].left).abs() < 1e-4);
        Ok(())
    }

    #[test]
    fn glyph_cache_evicts_bounded_across_many_sizes() -> Result<()> {
        let mut font = Font::display(96, Weight::Bold)?;
        let _ = font.label("keep", 12.0)?;
        for step in 1..=70_u16 {
            let _ = font.label("scale", 12.0 + f32::from(step) * 0.05)?;
        }
        assert!(font.has_cached_label("keep", 12.0));
        assert_eq!(font.cache.len(), 71);
        for step in 71..=110_u16 {
            let _ = font.label("scale", 12.0 + f32::from(step) * 0.05)?;
        }
        assert_eq!(font.cache.len(), LABEL_SIZE_BUCKETS_CAP);
        assert!(!font.has_cached_label("keep", 12.0));
        assert!(font.has_cached_label("scale", 12.0 + 110.0 * 0.05));
        Ok(())
    }

    #[test]
    fn wrap_lines_and_projected_hit_caches_and_skip_multiword_widths() -> Result<()> {
        let mut font = Font::display(96, Weight::Bold)?;
        let width = font.word_advance("AV To", 12.0)?;
        font.word_widths.clear();
        let latin = font.wrap_lines("AV To WA", width, 12.0)?;
        assert_eq!(latin, ["AV To", "WA"]);
        assert!(font.word_widths.get("AV To").is_none());
        assert_eq!(font.wrap_cache.len(), 1);
        assert_eq!(font.wrap_lines("AV To WA", width, 12.0)?, latin);
        let cjk = font.wrap_lines("「日本語テスト」", 64.0, 14.0)?;
        assert_eq!(font.wrap_cache.len(), 2);
        assert_eq!(font.wrap_lines("「日本語テスト」", 64.0, 14.0)?, cjk);
        font.set_rtl(true);
        assert_eq!(font.wrap_cache.len(), 0);
        font.set_rtl(false);

        let first = font.projected("02:35", 10.5, (0.0, 1.22, 1.22))?;
        let second = font.projected("02:35", 10.5, (0.0, 1.221, 1.221))?;
        assert_eq!(font.projected_cache.len(), 1);
        assert_eq!(first.alpha, second.alpha);
        assert_eq!(first.advance.to_bits(), second.advance.to_bits());
        font.set_mirrored_parent(true);
        assert_eq!(font.projected_cache.len(), 0);
        Ok(())
    }

    #[test]
    fn wrap_lines_into_and_shaping_scratch_hit_zero_steady_state_reallocations() -> Result<()> {
        let mut font = Font::display(96, Weight::Bold)?;
        let mut arena = FrameArena::new();
        let mut reallocs_after_warmup = 0_u64;
        for frame in 0..100_u32 {
            arena.reset();
            let span =
                font.wrap_lines_into("Release v2.7.0 flat arena wrap", (96.0, 13.0), &mut arena)?;
            assert!(!arena.str_spans(span).is_empty());
            let _ = font.measure_advance("Kernel shaping check", 13.0)?;
            if frame == 1 {
                reallocs_after_warmup = arena.reallocations() + font.scratch.arena.reallocations();
            }
        }
        assert_eq!(arena.frames_reset(), 100);
        assert_eq!(
            (arena.reallocations() + font.scratch.arena.reallocations()) - reallocs_after_warmup,
            0
        );
        Ok(())
    }

    #[test]
    fn private_label_with_flat_boxes_matches_nested_boxes_parity() -> Result<()> {
        let mut font = Font::animated(96, Weight::Bold)?;
        let text = "Hello مرحبا عالم";
        let ranges = [(0, 5), (6, 16), (17, 25)];
        let (expected_label, expected_boxes) =
            font.private_label_with_boxes(text, 12.5, &ranges)?;
        let mut flat_boxes = TypedArena::new();
        let mut flat_groups = TypedArena::new();
        let flat_label = font.private_label_with_flat_boxes(
            (text, 12.5, &ranges),
            (&mut flat_boxes, &mut flat_groups),
        )?;
        assert_eq!(flat_label.alpha, expected_label.alpha);
        assert_eq!(flat_groups.len(), expected_boxes.len());
        for (group, expected) in flat_groups.as_slice().iter().zip(&expected_boxes) {
            assert_eq!(flat_boxes.slice(*group), expected.as_slice());
        }
        Ok(())
    }

    fn draw_label_centroid(label: &Label, scale: f64) -> Result<(f64, f64)> {
        let mut img = image::RgbaImage::from_pixel(240, 64, image::Rgba([0, 0, 0, 255]));
        let mut target = crate::canvas::Target {
            clip: crate::clock::Clip {
                left: 0,
                top: 0,
                right: 240,
                bottom: 64,
            },
            image: &mut img,
            origin: (0.0, 0.0),
            scale,
            opacity: 1.0,
        };
        target.draw_label(label, (90.0, 28.0), crate::canvas::WHITE)?;
        let (mut sum_w, mut sum_x, mut sum_y) = (0.0, 0.0, 0.0);
        for (x, y, px) in img.enumerate_pixels() {
            let w = f64::from(px[0]);
            sum_w += w;
            sum_x += f64::from(x) * w;
            sum_y += f64::from(y) * w;
        }
        assert!(sum_w > 0.0, "expected rendered label ink");
        Ok((sum_x / sum_w, sum_y / sum_w))
    }

    #[test]
    fn projected_unity_matches_label_and_snapshot_preserves_filter() -> Result<()> {
        let mut fonts = [
            Font::new(120)?,
            Font::animated(120, Weight::Bold)?,
            Font::menu(120, Weight::Medium)?,
        ];
        for font in &mut fonts {
            let snap = font.snapshot(1.15);
            assert_eq!(
                std::mem::discriminant(&snap.filter),
                std::mem::discriminant(&font.filter)
            );
            let lbl = font.label("Cài đặt 12:34", 13.0)?.clone();
            let proj = font.projected("Cài đặt 12:34", 13.0, (0.0, 1.0, 1.0))?;
            assert!(
                (proj.advance - lbl.advance).abs() < 0.25,
                "advance mismatch: {} vs {}",
                proj.advance,
                lbl.advance
            );
            assert!(
                (proj.baseline - lbl.baseline).abs() < 0.25,
                "baseline mismatch: {} vs {}",
                proj.baseline,
                lbl.baseline
            );
            let (lx, ly) = draw_label_centroid(&lbl, font.scale())?;
            let (px, py) = draw_label_centroid(&proj, font.scale())?;
            assert!(
                (px - lx).abs() < 0.25 && (py - ly).abs() < 0.15,
                "rendered centroid mismatch: proj=({px:.2},{py:.2}) vs label=({lx:.2},{ly:.2})"
            );
            if matches!(font.filter, Filter::Plain) {
                let lbl_sum: u64 = lbl.alpha.iter().map(|&a| u64::from(a)).sum();
                let proj_sum: u64 = proj.alpha.iter().map(|&a| u64::from(a)).sum();
                let diff = lbl_sum.abs_diff(proj_sum) as f64 / lbl_sum.max(1) as f64;
                assert!(diff < 0.05, "Plain projected weight drifted by {diff:.3}");
            }
        }
        Ok(())
    }

    #[test]
    fn enhance_lut_and_row_filter_menu_match_scalar_bit_for_bit() {
        let mut label = Label {
            alpha: (0_u8..=255).collect(),
            width: 16,
            left: 0.0,
            top: 0.0,
            advance: 16.0,
            baseline: 12.0,
        };
        let expected_enhance: Vec<u8> = label
            .alpha
            .iter()
            .map(|&s| {
                let v = f64::from(s);
                crate::render::byte(v + 0.2 * v * (1.0 - v / 255.0))
            })
            .collect();
        label.enhance();
        assert_eq!(label.alpha, expected_enhance);

        let src: Vec<u8> = (0_u8..=255).collect();
        let width = 16;
        let expected_menu: Vec<u8> = src
            .iter()
            .enumerate()
            .map(|(i, sample)| {
                let center = f64::from(*sample);
                let left = if i % width == 0 { 0 } else { src[i - 1] };
                let right = if (i + 1) % width == 0 { 0 } else { src[i + 1] };
                let above = i.checked_sub(width).map_or(0, |j| src[j]);
                let below = src.get(i + width).copied().unwrap_or_default();
                let x = f64::from(left) + f64::from(right);
                let y = f64::from(above) + f64::from(below);
                let coverage = 0.66 * center + 0.10 * x + 0.07 * y;
                crate::render::byte(coverage + 0.37 * coverage * (1.0 - coverage / 255.0))
            })
            .collect();
        label.alpha = src;
        label.filter_menu();
        assert_eq!(label.alpha, expected_menu);
    }

    #[test]
    fn directwrite_factory_and_faces_share_across_kinds_and_threads() -> Result<()> {
        let text = Font::display(96, Weight::Bold)?;
        let icons = Font::icons(96)?;
        assert_eq!(text.shared.factory.as_raw(), icons.shared.factory.as_raw());
        let expected_factory = text.shared.factory.as_raw().addr();
        let expected_face = text.shared.face.as_raw().addr();
        let handle = std::thread::spawn(move || -> std::result::Result<(usize, usize), String> {
            let other = Font::new(120).map_err(|e| e.to_string())?;
            Ok((
                other.shared.factory.as_raw().addr(),
                other.shared.face.as_raw().addr(),
            ))
        });
        let (other_factory, other_face) = handle
            .join()
            .map_err(|_| "DirectWrite sharing worker panicked")??;
        assert_eq!(other_factory, expected_factory);
        assert_eq!(other_face, expected_face);
        Ok(())
    }

    #[test]
    fn trim_idle_releases_wrap_and_projected_caches_while_preserving_compact_widths() -> Result<()>
    {
        let mut font = Font::display(96, Weight::Bold)?;
        let width = font.word_advance("Compact", 12.0)?;
        let _ = font.label("Compact", 12.0)?;
        let _ = font.wrap_lines("Long subtitle line to wrap cleanly", 64.0, 12.0)?;
        let _ = font.projected("02:35", 10.5, (0.0, 1.15, 1.15))?;
        assert!(!font.word_widths.is_empty());
        assert_eq!(font.wrap_cache.len(), 1);
        assert_eq!(font.projected_cache.len(), 1);

        font.trim_idle();
        assert_eq!(font.wrap_cache.len(), 0);
        assert_eq!(font.projected_cache.len(), 0);
        assert_eq!(font.projected_cache.capacity(), 0);
        assert!(font.word_widths.get("Compact").is_some());
        assert_eq!(
            font.word_advance("Compact", 12.0)?.to_bits(),
            width.to_bits()
        );
        assert!(font.has_cached_label("Compact", 12.0));
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextBox {
    pub left: f64,
    pub width: f64,
    pub rtl: bool,
}

#[derive(Clone)]
pub struct Label {
    pub alpha: Vec<u8>,
    pub width: usize,
    pub left: f64,
    pub top: f64,
    pub advance: f64,
    pub baseline: f64,
}

impl Label {
    // A mirrored parent reverses the layout, but text must retain its reading order.
    fn mirror_glyphs(&mut self) -> Result<()> {
        if self.width != 0 {
            self.left = -self.left - f64::from(u32::try_from(self.width)?);
            for row in self.alpha.chunks_exact_mut(self.width) {
                row.reverse();
            }
        }
        Ok(())
    }

    fn enhance(&mut self) {
        // Animated grayscale text in WPF has higher midtone coverage.
        static LUT: OnceLock<[u8; 256]> = OnceLock::new();
        let lut = LUT.get_or_init(|| {
            std::array::from_fn(|i| {
                let value = f64::from(u8::try_from(i).unwrap_or(255));
                crate::render::byte(value + 0.2 * value * (1.0 - value / 255.0))
            })
        });
        for sample in &mut self.alpha {
            *sample = lut[usize::from(*sample)];
        }
    }

    fn filter_menu(&mut self) {
        let width = self.width;
        let source = &self.alpha;
        if width == 0 || source.is_empty() {
            return;
        }
        let rows = source.len() / width;
        let mut mask = Vec::with_capacity(source.len());
        for r in 0..rows {
            let row_start = r * width;
            let row = &source[row_start..row_start + width];
            let prev = r
                .checked_sub(1)
                .map(|pr| &source[pr * width..pr * width + width]);
            let next = (r + 1 < rows).then(|| &source[(r + 1) * width..(r + 2) * width]);
            for col in 0..width {
                let center = f64::from(row[col]);
                let left = if col == 0 { 0 } else { row[col - 1] };
                let right = if col + 1 == width { 0 } else { row[col + 1] };
                let above = prev.map_or(0, |p| p[col]);
                let below = next.map_or(0, |n| n[col]);
                let x = f64::from(left) + f64::from(right);
                let y = f64::from(above) + f64::from(below);
                let coverage = 0.66 * center + 0.10 * x + 0.07 * y;
                mask.push(crate::render::byte(
                    coverage + 0.37 * coverage * (1.0 - coverage / 255.0),
                ));
            }
        }
        self.alpha = mask;
    }
}

#[derive(Clone, Copy)]
enum Filter {
    Plain,
    Animated,
    Menu,
}

#[derive(Default)]
struct ShapingScratch {
    arena: FrameArena,
    clusters: Vec<u16>,
    text_props: Vec<DWRITE_SHAPING_TEXT_PROPERTIES>,
    glyph_indices: Vec<u16>,
    glyph_props: Vec<DWRITE_SHAPING_GLYPH_PROPERTIES>,
    glyph_metrics: Vec<DWRITE_GLYPH_METRICS>,
    advances: Vec<f32>,
    offsets: Vec<DWRITE_GLYPH_OFFSET>,
}

struct SyncCom<T>(T);

// SAFETY: DirectWrite's `IDWriteFactory5`, `IDWriteFactory2`,
// `IDWriteInMemoryFontFileLoader`, `IDWriteTextAnalyzer`, `IDWriteFontFace`,
// `IDWriteFontCollection`, and `IDWriteFontFallback` are documented by
// Microsoft as free-threaded (agile, no STA apartment affinity) and immutable
// once constructed.
unsafe impl<T> Send for SyncCom<T> {}
// SAFETY: Concurrent read/query calls on these immutable DirectWrite COM
// interfaces are thread-safe across worker and UI threads.
unsafe impl<T> Sync for SyncCom<T> {}

pub(super) struct SharedCollection {
    collection: SyncCom<IDWriteFontCollection>,
    name: Vec<u16>,
    weight: DWRITE_FONT_WEIGHT,
}

impl SharedCollection {
    pub(super) fn collection(&self) -> &IDWriteFontCollection {
        &self.collection.0
    }

    pub(super) fn name(&self) -> &[u16] {
        &self.name
    }

    pub(super) const fn weight(&self) -> DWRITE_FONT_WEIGHT {
        self.weight
    }
}

struct EmbeddedFaceData {
    face: SyncCom<IDWriteFontFace>,
    metrics: DWRITE_FONT_METRICS,
    collection: OnceLock<std::result::Result<SharedCollection, String>>,
}

pub(super) struct SharedDWrite {
    factory5: SyncCom<IDWriteFactory5>,
    factory2: SyncCom<IDWriteFactory2>,
    loader: SyncCom<IDWriteInMemoryFontFileLoader>,
    analyzer: SyncCom<IDWriteTextAnalyzer>,
    text_face: OnceLock<std::result::Result<EmbeddedFaceData, String>>,
    icons_face: OnceLock<std::result::Result<EmbeddedFaceData, String>>,
    fallback: OnceLock<windows::core::Result<SyncCom<IDWriteFontFallback>>>,
}

static DWRITE: OnceLock<std::result::Result<SharedDWrite, String>> = OnceLock::new();

impl SharedDWrite {
    fn get() -> Result<&'static Self> {
        let entry = DWRITE.get_or_init(|| Self::new().map_err(|err| err.to_string()));
        entry.as_ref().map_err(|msg| msg.clone().into())
    }

    fn new() -> Result<Self> {
        // SAFETY: DirectWrite's shared factory and in-memory font file loader live
        // in a `'static` OnceLock (never dropped at process exit), so the loader
        // stays registered once for all embedded faces without per-thread factory duplication.
        unsafe {
            let factory5: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .or_else(|_| DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED))?;
            let loader = factory5.CreateInMemoryFontFileLoader()?;
            factory5.RegisterFontFileLoader(&loader)?;
            let factory2: IDWriteFactory2 = factory5.cast()?;
            let analyzer = factory2.CreateTextAnalyzer()?;
            Ok(Self {
                factory5: SyncCom(factory5),
                factory2: SyncCom(factory2),
                loader: SyncCom(loader),
                analyzer: SyncCom(analyzer),
                text_face: OnceLock::new(),
                icons_face: OnceLock::new(),
                fallback: OnceLock::new(),
            })
        }
    }

    fn face_data(&self, kind: FaceKind) -> Result<&EmbeddedFaceData> {
        let entry = match kind {
            FaceKind::Text => self.text_face.get_or_init(|| {
                self.create_embedded_face(ROUNDED_HEAVY)
                    .map_err(|err| err.to_string())
            }),
            FaceKind::Icons => self
                .icons_face
                .get_or_init(|| self.create_icons_face().map_err(|err| err.to_string())),
        };
        entry.as_ref().map_err(|msg| msg.clone().into())
    }

    fn create_icons_face(&self) -> Result<EmbeddedFaceData> {
        if let Some(system_face) = self.try_system_icon_face() {
            return Ok(system_face);
        }
        self.create_embedded_face(ICONS)
    }

    fn try_system_icon_face(&self) -> Option<EmbeddedFaceData> {
        // SAFETY: DirectWrite queries the immutable system font collection and
        // constructs an agile `IDWriteFontFace` backed by the OS font file.
        unsafe {
            let mut sys: Option<IDWriteFontCollection> = None;
            IDWriteFactory::GetSystemFontCollection(&self.factory2.0, &raw mut sys, false).ok()?;
            let sys = sys?;
            for family_name in [w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")] {
                let mut index = 0;
                let mut exists = BOOL(0);
                if sys
                    .FindFamilyName(family_name, &raw mut index, &raw mut exists)
                    .is_ok()
                    && exists.as_bool()
                    && let Ok(family) = sys.GetFontFamily(index)
                    && let Ok(font) = family.GetFirstMatchingFont(
                        DWRITE_FONT_WEIGHT_REGULAR,
                        DWRITE_FONT_STRETCH_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                    )
                    && let Ok(face) = font.CreateFontFace()
                {
                    let mut metrics = DWRITE_FONT_METRICS::default();
                    face.GetMetrics(&raw mut metrics);
                    return Some(EmbeddedFaceData {
                        face: SyncCom(face),
                        metrics,
                        collection: OnceLock::new(),
                    });
                }
            }
            None
        }
    }

    fn create_embedded_face(&self, bytes: &'static [u8]) -> Result<EmbeddedFaceData> {
        let mut metrics = DWRITE_FONT_METRICS::default();
        // SAFETY: `bytes` has `'static` lifetime and `self.loader` stays registered
        // on `self.factory5` for the lifetime of the process.
        unsafe {
            let file = self.loader.0.CreateInMemoryFontFileReference(
                &self.factory5.0,
                bytes.as_ptr().cast(),
                u32::try_from(bytes.len())?,
                None,
            )?;
            let face = self.factory5.0.CreateFontFace(
                match bytes.get(..4) {
                    Some(b"OTTO") => DWRITE_FONT_FACE_TYPE_CFF,
                    _ => DWRITE_FONT_FACE_TYPE_TRUETYPE,
                },
                &[Some(file)],
                0,
                DWRITE_FONT_SIMULATIONS_NONE,
            )?;
            face.GetMetrics(&raw mut metrics);
            Ok(EmbeddedFaceData {
                face: SyncCom(face),
                metrics,
                collection: OnceLock::new(),
            })
        }
    }

    pub(super) fn collection(&self, kind: FaceKind) -> Result<&SharedCollection> {
        let data = self.face_data(kind)?;
        let entry = data.collection.get_or_init(|| {
            Self::create_collection(&self.factory5.0, &data.face.0, kind)
                .map_err(|err| err.to_string())
        });
        entry.as_ref().map_err(|msg| msg.clone().into())
    }

    fn system_icon_collection(factory: &IDWriteFactory5) -> Option<SharedCollection> {
        const FAMILIES: &[&str] = &["Segoe Fluent Icons", "Segoe MDL2 Assets", "Segoe UI Symbol"];
        let mut sys: Option<IDWriteFontCollection> = None;
        // SAFETY: `sys` is a valid output slot for the system font collection.
        unsafe {
            IDWriteFactory::GetSystemFontCollection(factory, &raw mut sys, false).ok()?;
        }
        let collection = sys?;
        for family in FAMILIES {
            let name: Vec<u16> = family.encode_utf16().chain([0]).collect();
            let mut index = 0_u32;
            let mut exists = BOOL::default();
            // SAFETY: `name` is NUL-terminated UTF-16 and output slots are stack locals.
            let ok = unsafe {
                collection
                    .FindFamilyName(PCWSTR(name.as_ptr()), &raw mut index, &raw mut exists)
                    .is_ok()
            };
            if ok && exists.as_bool() {
                return Some(SharedCollection {
                    collection: SyncCom(collection),
                    name,
                    weight: DWRITE_FONT_WEIGHT_REGULAR,
                });
            }
        }
        None
    }

    fn create_collection(
        factory: &IDWriteFactory5,
        face: &IDWriteFontFace,
        kind: FaceKind,
    ) -> Result<SharedCollection> {
        // DirectWrite skips font fallback for PUA codepoints when the base collection
        // only has our 12 KB subset segmdl2.ttf, so bind Icons fallback to the full
        // system Segoe icon family while embedded glyphs still take the fast face path.
        if matches!(kind, FaceKind::Icons)
            && let Some(sys) = Self::system_icon_collection(factory)
        {
            return Ok(sys);
        }
        let face3: IDWriteFontFace3 = face.cast()?;
        // SAFETY: The embedded face has one backing file. The returned COM
        // collection retains it and the family name buffer includes the NUL.
        unsafe {
            let mut file = None;
            let mut count = 1;
            face3.GetFiles(&raw mut count, Some(&raw mut file))?;
            let builder = factory.CreateFontSetBuilder()?;
            builder.AddFontFile(file.as_ref().ok_or("Missing embedded font file")?)?;
            let collection: IDWriteFontCollection = factory
                .CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?
                .cast()?;
            let names = face3.GetFamilyNames()?;
            let mut name = vec![0; usize::try_from(names.GetStringLength(0)?)? + 1];
            names.GetString(0, &mut name)?;
            Ok(SharedCollection {
                collection: SyncCom(collection),
                name,
                weight: face3.GetWeight(),
            })
        }
    }

    pub(super) fn shared_fallback(
        &self,
        build: impl FnOnce(&IDWriteFactory2) -> windows::core::Result<IDWriteFontFallback>,
    ) -> windows::core::Result<IDWriteFontFallback> {
        let entry = self
            .fallback
            .get_or_init(|| build(&self.factory2.0).map(SyncCom));
        match entry {
            Ok(fb) => Ok(fb.0.clone()),
            Err(err) => Err(err.clone()),
        }
    }
}

pub(super) struct SharedFace {
    pub(super) dwrite: &'static SharedDWrite,
    pub(super) kind: FaceKind,
    pub(super) factory: IDWriteFactory2,
    pub(super) face: IDWriteFontFace,
    analyzer: IDWriteTextAnalyzer,
    pub(super) metrics: DWRITE_FONT_METRICS,
    fallback: OnceLock<Rc<fallback::Family>>,
}

struct FacePool {
    text: RefCell<Option<Rc<SharedFace>>>,
    icons: RefCell<Option<Rc<SharedFace>>>,
}

thread_local! {
    static FACES: FacePool = const {
        FacePool {
            text: RefCell::new(None),
            icons: RefCell::new(None),
        }
    };
}

#[derive(Clone, Copy)]
pub(super) enum FaceKind {
    Text,
    Icons,
}

const WORD_WIDTH_CACHE_CAP: usize = 384;
const WRAP_LINES_CACHE_CAP: usize = 64;
const LABEL_SIZE_BUCKETS_CAP: usize = 96;
const LABELS_PER_BUCKET_CAP: usize = 384;
const PROJECTED_CACHE_CAP: usize = 12;
const IDLE_LABEL_BUCKETS_KEEP: usize = 8;

struct BoundedMap<K, V> {
    entries: HashMap<K, usize>,
    values: Vec<Option<V>>,
    free: Vec<usize>,
    order: VecDeque<K>,
    limit: usize,
}

impl<K, V> BoundedMap<K, V>
where
    K: Clone + Eq + Hash,
{
    fn new(limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            values: Vec::new(),
            free: Vec::new(),
            order: VecDeque::new(),
            limit,
        }
    }

    fn index_of<Q>(&self, key: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.entries.get(key).copied()
    }

    fn get_by_index(&self, idx: usize) -> Option<&V> {
        self.values.get(idx).and_then(Option::as_ref)
    }

    fn get_by_index_mut(&mut self, idx: usize) -> Option<&mut V> {
        self.values.get_mut(idx).and_then(Option::as_mut)
    }

    fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.index_of(key).and_then(|idx| self.get_by_index(idx))
    }

    #[cfg(test)]
    fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.entries.contains_key(key)
    }

    fn insert_returning_index(&mut self, key: K, value: V) -> usize {
        if let Some(&idx) = self.entries.get(&key) {
            if let Some(slot) = self.values.get_mut(idx) {
                *slot = Some(value);
            }
            return idx;
        }
        while self.entries.len() >= self.limit {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(old_idx) = self.entries.remove(&oldest) {
                if let Some(slot) = self.values.get_mut(old_idx) {
                    *slot = None;
                }
                self.free.push(old_idx);
            }
        }
        let idx = self.free.pop().unwrap_or_else(|| {
            let next = self.values.len();
            self.values.push(None);
            next
        });
        self.values[idx] = Some(value);
        self.order.push_back(key.clone());
        self.entries.insert(key, idx);
        idx
    }

    fn insert(&mut self, key: K, value: V) {
        let _ = self.insert_returning_index(key, value);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.values.clear();
        self.free.clear();
        self.order.clear();
    }

    fn compact(&mut self) {
        let mut new_entries = HashMap::with_capacity(self.entries.len());
        let mut new_values = Vec::with_capacity(self.entries.len());
        let mut new_order = VecDeque::with_capacity(self.entries.len());
        for key in self.order.drain(..) {
            if let Some(old_idx) = self.entries.remove(&key)
                && let Some(val) = self.values.get_mut(old_idx).and_then(Option::take)
            {
                let idx = new_values.len();
                new_values.push(Some(val));
                new_order.push_back(key.clone());
                new_entries.insert(key, idx);
            }
        }
        self.entries = new_entries;
        self.values = new_values;
        self.free = Vec::new();
        self.order = new_order;
    }

    fn trim_to_recent(&mut self, max_keep: usize) {
        if self.entries.is_empty() {
            if self.entries.capacity() > 0 || self.values.capacity() > 0 {
                *self = Self::new(self.limit);
            }
            return;
        }
        let mut evicted = false;
        while self.entries.len() > max_keep {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(old_idx) = self.entries.remove(&oldest) {
                if let Some(slot) = self.values.get_mut(old_idx) {
                    *slot = None;
                }
                self.free.push(old_idx);
                evicted = true;
            }
        }
        if evicted || !self.free.is_empty() {
            self.compact();
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

type WrapBucketKey = (u32, u64, bool);

struct FlatWrappedLines {
    text: String,
    spans: Vec<StrSpan>,
}

impl FlatWrappedLines {
    fn from_arena(arena: &FrameArena, span: SliceSpan<StrSpan>) -> Self {
        let src_spans = arena.str_spans(span);
        let total_bytes: usize = src_spans.iter().map(|s| s.len as usize).sum();
        let mut text = String::with_capacity(total_bytes);
        let mut spans = Vec::with_capacity(src_spans.len());
        for &entry in src_spans {
            let offset = u32::try_from(text.len()).unwrap_or(u32::MAX);
            let slice = arena.str(entry);
            text.push_str(slice);
            spans.push(StrSpan::new(
                offset,
                u32::try_from(slice.len()).unwrap_or(u32::MAX),
            ));
        }
        Self { text, spans }
    }

    fn write_into(&self, arena: &mut FrameArena) -> Result<SliceSpan<StrSpan>> {
        let list_start = arena.begin_str_span_list().ok_or("FrameArena overflow")?;
        for &span in &self.spans {
            push_arena_line(arena, span.slice(&self.text))?;
        }
        Ok(arena.finish_str_span_list(list_start))
    }

    fn to_strings(&self) -> Vec<String> {
        self.spans
            .iter()
            .map(|&span| span.slice(&self.text).to_owned())
            .collect()
    }
}

struct WrapCache {
    buckets: HashMap<WrapBucketKey, HashMap<String, FlatWrappedLines>>,
    order: VecDeque<(WrapBucketKey, String)>,
    limit: usize,
}

impl WrapCache {
    fn new(limit: usize) -> Self {
        Self {
            buckets: HashMap::new(),
            order: VecDeque::new(),
            limit,
        }
    }

    fn get(&self, bucket: WrapBucketKey, text: &str) -> Option<&FlatWrappedLines> {
        self.buckets.get(&bucket)?.get(text)
    }

    fn insert(&mut self, bucket: WrapBucketKey, text: &str, value: FlatWrappedLines) {
        if let Some(slot) = self.buckets.get_mut(&bucket).and_then(|m| m.get_mut(text)) {
            *slot = value;
            return;
        }
        while self.order.len() >= self.limit {
            let Some((old_bucket, old_text)) = self.order.pop_front() else {
                break;
            };
            if let Some(map) = self.buckets.get_mut(&old_bucket) {
                map.remove(&old_text);
                if map.is_empty() {
                    self.buckets.remove(&old_bucket);
                }
            }
        }
        let owned = text.to_owned();
        self.order.push_back((bucket, owned.clone()));
        self.buckets.entry(bucket).or_default().insert(owned, value);
    }

    fn clear(&mut self) {
        self.buckets.clear();
        self.order.clear();
    }

    fn clear_and_shrink(&mut self) {
        if !self.buckets.is_empty()
            || self.buckets.capacity() > 0
            || !self.order.is_empty()
            || self.order.capacity() > 0
        {
            self.buckets = HashMap::new();
            self.order = VecDeque::new();
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.order.len()
    }
}

struct ProjectedKey {
    size: u32,
    offset: i32,
    sx: i32,
    sy: i32,
    text: String,
}

impl ProjectedKey {
    fn matches(&self, size: u32, quantized: (i32, i32, i32), text: &str) -> bool {
        self.size == size && (self.offset, self.sx, self.sy) == quantized && self.text == text
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "Quantized text offsets and scales are bounded finite DIP factors"
)]
fn quantize_64(value: f64) -> i32 {
    (value.clamp(-1024.0, 1024.0) * 64.0).round() as i32
}

fn has_cjk(value: &str) -> bool {
    value.chars().any(|ch| {
        matches!(
            u32::from(ch),
            0x3000..=0x9fff
                | 0xac00..=0xd7af
                | 0xf900..=0xfaff
                | 0xff00..=0xffef
                | 0x2_0000..=0x2_fa1f
        )
    })
}

pub struct Font {
    pub(super) shared: Rc<SharedFace>,
    scale: f32,
    kerning: bool,
    feature_count: u32,
    filter: Filter,
    rtl: bool,
    mirrored_parent: bool,
    word_widths: BoundedMap<String, (u32, f64)>,
    wrap_cache: WrapCache,
    cache: BoundedMap<(u32, u32), BoundedMap<String, Label>>,
    projected_cache: VecDeque<(ProjectedKey, Label)>,
    scratch: ShapingScratch,
    wrap_line_buf: String,
    wrap_candidate_buf: String,
    trim_buf: String,
}

impl Font {
    pub fn new(dpi: u32) -> Result<Self> {
        Self::load(dpi, FaceKind::Text, false)
    }

    pub fn icons(dpi: u32) -> Result<Self> {
        Self::load(dpi, FaceKind::Icons, false)
    }

    pub fn display(dpi: u32, _weight: Weight) -> Result<Self> {
        Self::load(dpi, FaceKind::Text, true)
    }

    // A RenderTargetBitmap can have a fractional DPI. Share the DirectWrite
    // face while keeping its device-pixel masks separate from the window's.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite uses f32 scales"
    )]
    pub fn snapshot(&self, scale: f64) -> Self {
        Self {
            shared: Rc::clone(&self.shared),
            scale: scale as f32,
            kerning: self.kerning,
            feature_count: self.feature_count,
            filter: self.filter,
            rtl: self.rtl,
            mirrored_parent: self.mirrored_parent,
            word_widths: BoundedMap::new(WORD_WIDTH_CACHE_CAP),
            wrap_cache: WrapCache::new(WRAP_LINES_CACHE_CAP),
            cache: BoundedMap::new(LABEL_SIZE_BUCKETS_CAP),
            projected_cache: VecDeque::new(),
            scratch: ShapingScratch::default(),
            wrap_line_buf: String::new(),
            wrap_candidate_buf: String::new(),
            trim_buf: String::new(),
        }
    }

    pub fn clock_digits(dpi: u32) -> Result<Self> {
        let mut face = Self::menu(dpi, Weight::Medium)?;
        face.feature_count = 2;
        Ok(face)
    }

    pub fn menu(dpi: u32, weight: Weight) -> Result<Self> {
        let mut font = Self::animated(dpi, weight)?;
        // At fractional scale WPF resamples the menu's shadow intermediate surface.
        if (font.scale * 2.0).fract() != 0.0 {
            font.filter = Filter::Menu;
        }
        Ok(font)
    }

    pub fn animated(dpi: u32, weight: Weight) -> Result<Self> {
        let mut font = Self::display(dpi, weight)?;
        font.filter = Filter::Animated;
        Ok(font)
    }

    fn embedded_face(kind: FaceKind) -> Result<Rc<SharedFace>> {
        let dwrite = SharedDWrite::get()?;
        let data = dwrite.face_data(kind)?;
        Ok(Rc::new(SharedFace {
            dwrite,
            kind,
            factory: dwrite.factory2.0.clone(),
            face: data.face.0.clone(),
            analyzer: dwrite.analyzer.0.clone(),
            metrics: data.metrics,
            fallback: OnceLock::new(),
        }))
    }

    fn shared_face(kind: FaceKind) -> Result<Rc<SharedFace>> {
        FACES.with(|pool| {
            let slot = match kind {
                FaceKind::Text => &pool.text,
                FaceKind::Icons => &pool.icons,
            };
            if let Some(existing) = slot.borrow().as_ref() {
                return Ok(Rc::clone(existing));
            }
            let created = Self::embedded_face(kind)?;
            *slot.borrow_mut() = Some(Rc::clone(&created));
            Ok(created)
        })
    }

    fn load(dpi: u32, kind: FaceKind, kerning: bool) -> Result<Self> {
        Ok(Self {
            shared: Self::shared_face(kind)?,
            scale: f32::from(u16::try_from(dpi)?) / 96.0,
            kerning,
            feature_count: 1,
            filter: Filter::Plain,
            rtl: false,
            mirrored_parent: false,
            word_widths: BoundedMap::new(WORD_WIDTH_CACHE_CAP),
            wrap_cache: WrapCache::new(WRAP_LINES_CACHE_CAP),
            cache: BoundedMap::new(LABEL_SIZE_BUCKETS_CAP),
            projected_cache: VecDeque::new(),
            scratch: ShapingScratch::default(),
            wrap_line_buf: String::new(),
            wrap_candidate_buf: String::new(),
            trim_buf: String::new(),
        })
    }

    pub(crate) fn trim_scratch(&mut self) {
        if self.wrap_line_buf.capacity() > 1024 {
            self.wrap_line_buf = String::new();
        }
        if self.wrap_candidate_buf.capacity() > 1024 {
            self.wrap_candidate_buf = String::new();
        }
        if self.trim_buf.capacity() > 512 {
            self.trim_buf = String::new();
        }
        if self.scratch.glyph_indices.capacity() > 512
            || self.scratch.clusters.capacity() > 512
            || self.scratch.glyph_metrics.capacity() > 512
        {
            self.scratch = ShapingScratch::default();
        }
    }

    /// Drops stale wrap/projected caches and oversized shaping scratch while keeping
    /// hot compact glyph widths and recent label size buckets warm.
    pub fn trim_idle(&mut self) {
        self.trim_scratch();
        self.wrap_cache.clear_and_shrink();
        if !self.projected_cache.is_empty() || self.projected_cache.capacity() > 0 {
            self.projected_cache = VecDeque::new();
        }
        self.cache.trim_to_recent(IDLE_LABEL_BUCKETS_KEEP);
        if let Some(family) = self.shared.fallback.get() {
            family.trim_idle();
        }
    }

    fn fallback_family(&self) -> Result<Rc<fallback::Family>> {
        if let Some(existing) = self.shared.fallback.get() {
            return Ok(Rc::clone(existing));
        }
        let created = Rc::new(fallback::Family::new(self)?);
        match self.shared.fallback.set(Rc::clone(&created)) {
            Ok(()) => Ok(created),
            Err(_) => Ok(self.shared.fallback.get().map_or(created, Rc::clone)),
        }
    }

    pub fn wrap_lines_into(
        &mut self,
        value: &str,
        (max, size): (f64, f32),
        arena: &mut FrameArena,
    ) -> Result<SliceSpan<StrSpan>> {
        let bucket = (size.to_bits(), max.to_bits(), self.rtl);
        if let Some(cached) = self.wrap_cache.get(bucket, value) {
            return cached.write_into(arena);
        }
        let span = if has_cjk(value) {
            self.fallback_family()?
                .lines_into(self, (value, size, max), arena)?
        } else {
            self.wrap_words_into(value, (max, size), arena)?
        };
        if value.len() <= 4096 {
            let flat = FlatWrappedLines::from_arena(arena, span);
            self.wrap_cache.insert(bucket, value, flat);
        }
        Ok(span)
    }

    pub fn wrap_lines(&mut self, value: &str, max: f64, size: f32) -> Result<Vec<String>> {
        let bucket = (size.to_bits(), max.to_bits(), self.rtl);
        if let Some(cached) = self.wrap_cache.get(bucket, value) {
            return Ok(cached.to_strings());
        }
        let mut scratch = FrameArena::with_text_capacity(value.len().saturating_add(16));
        let span = self.wrap_lines_into(value, (max, size), &mut scratch)?;
        Ok(scratch
            .str_spans(span)
            .iter()
            .map(|&s| scratch.str(s).to_owned())
            .collect())
    }

    fn measure_advance(&mut self, text: &str, size: f32) -> Result<f64> {
        if self.kerning && !text.is_empty() && (text.is_ascii() || !self.needs_layout(text)?) {
            self.place_glyphs_into(text, size * self.scale)
        } else {
            Ok(self.label(text, size)?.advance)
        }
    }

    // Line breaking only needs advances. Keep word measurements out of the glyph mask cache.
    fn word_advance(&mut self, word: &str, size: f32) -> Result<f64> {
        if let Some(&(cached_size, width)) = self.word_widths.get(word)
            && cached_size == size.to_bits()
        {
            return Ok(width);
        }
        let width = self.measure_advance(word, size)?;
        if word.len() <= 512 {
            self.word_widths
                .insert(word.to_owned(), (size.to_bits(), width));
        }
        Ok(width)
    }

    fn wrap_words_into(
        &mut self,
        value: &str,
        (max, size): (f64, f32),
        arena: &mut FrameArena,
    ) -> Result<SliceSpan<StrSpan>> {
        let mut line = std::mem::take(&mut self.wrap_line_buf);
        let mut candidate = std::mem::take(&mut self.wrap_candidate_buf);
        line.clear();
        candidate.clear();
        let result =
            self.wrap_words_with_bufs((value, max, size), (&mut line, &mut candidate), arena);
        self.wrap_line_buf = line;
        self.wrap_candidate_buf = candidate;
        result
    }

    fn try_join_candidate(
        &mut self,
        (line, candidate): (&mut String, &mut String),
        word: &str,
        (max, size): (f64, f32),
    ) -> Result<Option<f64>> {
        candidate.clear();
        candidate.push_str(line);
        candidate.push(' ');
        candidate.push_str(word);
        let measured = self.measure_advance(candidate, size)?;
        if measured <= max {
            std::mem::swap(line, candidate);
            return Ok(Some(measured));
        }
        Ok(None)
    }

    fn wrap_words_with_bufs(
        &mut self,
        (value, max, size): (&str, f64, f32),
        (line, candidate): (&mut String, &mut String),
        arena: &mut FrameArena,
    ) -> Result<SliceSpan<StrSpan>> {
        let list_start = arena.begin_str_span_list().ok_or("FrameArena overflow")?;
        let mut used = 0.0;
        let space = self.word_advance(" ", size)?;
        for word in value.split_whitespace() {
            let advance = (word.len() <= 512)
                .then(|| self.word_advance(word, size))
                .transpose()?;
            let Some(advance) = advance.filter(|&width| width <= max) else {
                flush_non_empty_line(arena, line)?;
                used = self.wrap_word_into((word, max, size), line, arena)?;
                continue;
            };
            if !line.is_empty() && used + space + advance > max {
                if let Some(m) = self.try_join_candidate((line, candidate), word, (max, size))? {
                    used = m;
                    continue;
                }
                push_arena_line(arena, line)?;
                line.clear();
                used = 0.0;
            }
            if !line.is_empty() {
                line.push(' ');
                used += space;
            }
            line.push_str(word);
            used += advance;
        }
        push_arena_line(arena, line)?;
        Ok(arena.finish_str_span_list(list_start))
    }

    pub fn clusters(&mut self, text: &str, size: f32) -> Result<Vec<(usize, f64)>> {
        self.fallback_family()?.clusters(self, text, size)
    }

    pub(crate) fn clusters_into(
        &mut self,
        text: &str,
        size: f32,
        out: &mut Vec<(usize, f64)>,
    ) -> Result<()> {
        self.fallback_family()?
            .clusters_into(self, (text, size), out)
    }

    /// Sensitive text must never become a key in the long-lived label cache.
    pub fn private_lines<'a>(
        &mut self,
        text: &'a str,
        size: f32,
        width: f64,
    ) -> Result<Vec<&'a str>> {
        self.fallback_family()?
            .line_slices(self, text, (size, width * f64::from(self.scale)))
    }

    pub(crate) fn private_line_spans(
        &mut self,
        text: &str,
        (size, width): (f32, f64),
        out: &mut TypedArena<StrSpan>,
    ) -> Result<SliceSpan<StrSpan>> {
        self.fallback_family()?.line_spans_into(
            self,
            (text, size, width * f64::from(self.scale)),
            out,
        )
    }

    pub fn scale(&self) -> f64 {
        f64::from(self.scale)
    }

    #[cfg(test)]
    pub(crate) fn has_cached_label(&self, text: &str, size: f32) -> bool {
        self.cache
            .get(&(size.to_bits(), 0.0_f32.to_bits()))
            .is_some_and(|labels| labels.contains_key(text))
    }

    pub fn private_label(&mut self, text: &str, size: f32) -> Result<Label> {
        let family = self.fallback_family()?;
        let mut label = family.render(self, text, (size * self.scale, 0.0, [1.0; 2]))?;
        if self.mirrored_parent {
            label.mirror_glyphs()?;
        }
        if matches!(self.filter, Filter::Animated) {
            label.enhance();
        }
        Ok(label)
    }

    #[cfg(test)]
    pub fn private_label_with_boxes(
        &mut self,
        text: &str,
        size: f32,
        ranges: &[(usize, usize)],
    ) -> Result<(Label, Vec<Vec<TextBox>>)> {
        let family = self.fallback_family()?;
        let (mut label, boxes) = family.render_ranges(self, text, (size, ranges))?;
        if self.mirrored_parent {
            label.mirror_glyphs()?;
        }
        if matches!(self.filter, Filter::Animated) {
            label.enhance();
        }
        Ok((label, boxes))
    }

    pub(crate) fn private_label_with_flat_boxes(
        &mut self,
        (text, size, ranges): (&str, f32, &[(usize, usize)]),
        (boxes, groups): (
            &mut TypedArena<TextBox>,
            &mut TypedArena<SliceSpan<TextBox>>,
        ),
    ) -> Result<Label> {
        let family = self.fallback_family()?;
        let mut sink = fallback::FlatBoxSink { boxes, groups };
        let mut label = family.render_ranges_flat(self, (text, size, ranges), &mut sink)?;
        if self.mirrored_parent {
            label.mirror_glyphs()?;
        }
        if matches!(self.filter, Filter::Animated) {
            label.enhance();
        }
        Ok(label)
    }

    fn wrap_word_into(
        &mut self,
        (word, max, size): (&str, f64, f32),
        line: &mut String,
        arena: &mut FrameArena,
    ) -> Result<f64> {
        line.clear();
        let mut used = 0.0;
        let mut buf = [0u8; 4];
        for ch in word.chars() {
            let glyph = self.word_advance(ch.encode_utf8(&mut buf), size)?;
            if !line.is_empty() && used + glyph > max {
                push_arena_line(arena, line)?;
                line.clear();
                used = 0.0;
            }
            line.push(ch);
            used += glyph;
        }
        Ok(used)
    }

    pub fn label(&mut self, text: &str, size: f32) -> Result<&Label> {
        self.label_at(text, size, false)
    }

    pub fn label_at(&mut self, text: &str, size: f32, half_pixel: bool) -> Result<&Label> {
        self.positioned(text, size, if half_pixel { 0.5 } else { 0.0 })
    }

    fn positioned_index(&mut self, text: &str, size: f32, offset: f32) -> Result<(usize, usize)> {
        let key = (size.to_bits(), offset.to_bits());
        let bucket_idx = if let Some(idx) = self.cache.index_of(&key) {
            idx
        } else {
            self.cache
                .insert_returning_index(key, BoundedMap::new(LABELS_PER_BUCKET_CAP))
        };
        let label_idx = if let Some(idx) = self
            .cache
            .get_by_index(bucket_idx)
            .and_then(|labels| labels.index_of(text))
        {
            idx
        } else {
            let mut label = self.rasterize(text, size * self.scale, offset)?;
            if self.mirrored_parent {
                label.mirror_glyphs()?;
                // The mask already contains +offset. Mirroring negates it, so reflect
                // around the same fractional origin as the unmirrored text.
                label.left += 2.0 * f64::from(offset);
            }
            if matches!(self.filter, Filter::Menu) {
                label.filter_menu();
            } else if matches!(self.filter, Filter::Animated) {
                label.enhance();
            }
            // Viewbox scaling can generate many distinct fractional em sizes; evict oldest only.
            self.cache
                .get_by_index_mut(bucket_idx)
                .ok_or("missing label bucket")?
                .insert_returning_index(text.to_owned(), label)
        };
        Ok((bucket_idx, label_idx))
    }

    fn label_by_index(&self, (bucket_idx, label_idx): (usize, usize)) -> Result<&Label> {
        self.cache
            .get_by_index(bucket_idx)
            .and_then(|labels| labels.get_by_index(label_idx))
            .ok_or_else(|| "missing cached label".into())
    }

    pub fn positioned(&mut self, text: &str, size: f32, offset: f32) -> Result<&Label> {
        let indices = self.positioned_index(text, size, offset)?;
        self.label_by_index(indices)
    }

    fn trim_overflow_into(
        &mut self,
        (prefix, limit_px, size): (&str, f64, f32),
        sample: &mut String,
    ) -> Result<(usize, usize)> {
        let mut cuts = [0usize; 97];
        let mut count = 0;
        for (idx, ch) in prefix.char_indices() {
            count += 1;
            cuts[count] = idx + ch.len_utf8();
        }
        let (mut lo, mut hi) = (0, count);
        while hi > lo + 1 {
            let mid = usize::midpoint(lo, hi);
            sample.clear();
            sample.push_str(&prefix[..cuts[mid]]);
            sample.push('…');
            let indices = self.positioned_index(sample, size, 0.0)?;
            if self.label_by_index(indices)?.advance > limit_px {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        sample.clear();
        sample.push_str(&prefix[..cuts[lo]]);
        sample.push('…');
        self.positioned_index(sample, size, 0.0)
    }

    pub(crate) fn trimmed_label(
        &mut self,
        value: &str,
        limit_px: f64,
        size: f32,
    ) -> Result<Option<&Label>> {
        let prefix = trimmed_prefix(value);
        if prefix.is_empty() {
            return Ok(None);
        }
        let full = self.positioned_index(prefix, size, 0.0)?;
        if self.label_by_index(full)?.advance <= limit_px {
            return self.label_by_index(full).map(Some);
        }
        self.trimmed_label_overflow(prefix, limit_px, size)
    }

    pub(crate) fn trimmed_label_overflow(
        &mut self,
        value: &str,
        limit_px: f64,
        size: f32,
    ) -> Result<Option<&Label>> {
        let prefix = trimmed_prefix(value);
        if prefix.is_empty() {
            return Ok(None);
        }
        let mut sample = std::mem::take(&mut self.trim_buf);
        let indices = self.trim_overflow_into((prefix, limit_px, size), &mut sample);
        self.trim_buf = sample;
        self.label_by_index(indices?).map(Some)
    }

    pub(crate) fn trimmed_string(
        &mut self,
        value: &str,
        limit_px: f64,
        size: f32,
    ) -> Result<String> {
        let prefix = trimmed_prefix(value);
        if prefix.is_empty() {
            return Ok(String::new());
        }
        if self.label(prefix, size)?.advance <= limit_px {
            return Ok(prefix.to_owned());
        }
        let mut sample = std::mem::take(&mut self.trim_buf);
        let res = self.trim_overflow_into((prefix, limit_px, size), &mut sample);
        let out = res.map(|_| sample.clone());
        self.trim_buf = sample;
        out
    }

    pub fn set_mirrored_parent(&mut self, mirrored: bool) {
        if self.mirrored_parent != mirrored {
            self.mirrored_parent = mirrored;
            self.cache.clear();
            self.projected_cache.clear();
        }
        self.set_rtl(mirrored);
    }

    pub fn set_rtl(&mut self, rtl: bool) {
        if self.rtl != rtl {
            self.rtl = rtl;
            self.word_widths.clear();
            self.wrap_cache.clear();
            self.cache.clear();
            self.projected_cache.clear();
        }
    }

    fn cache_projected(&mut self, key: ProjectedKey, label: Label) {
        if self.projected_cache.len() >= PROJECTED_CACHE_CAP {
            self.projected_cache.pop_front();
        }
        self.projected_cache.push_back((key, label));
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite consumes f32 pixel scales and origins"
    )]
    fn render_projected(
        &mut self,
        text: &str,
        size: f32,
        (offset, sx, sy): (f64, f64, f64),
    ) -> Result<Label> {
        let family = self.fallback_family()?;
        let mut label = family.render(
            self,
            text,
            (size * self.scale, offset as f32, [sx as f32, sy as f32]),
        )?;
        match self.filter {
            Filter::Menu => label.filter_menu(),
            Filter::Animated => label.enhance(),
            Filter::Plain => {}
        }
        if self.mirrored_parent {
            label.mirror_glyphs()?;
        }
        Ok(label)
    }

    pub(crate) fn projected_ref(
        &mut self,
        text: &str,
        size: f32,
        transform: (f64, f64, f64),
    ) -> Result<&Label> {
        let size_bits = size.to_bits();
        let (offset, sx, sy) = transform;
        let quantized = (quantize_64(offset), quantize_64(sx), quantize_64(sy));
        if let Some(pos) = self
            .projected_cache
            .iter()
            .position(|(key, _)| key.matches(size_bits, quantized, text))
        {
            return self
                .projected_cache
                .get(pos)
                .map(|(_, label)| label)
                .ok_or_else(|| "missing projected label".into());
        }
        let label = self.render_projected(text, size, transform)?;
        let key = ProjectedKey {
            size: size_bits,
            offset: quantized.0,
            sx: quantized.1,
            sy: quantized.2,
            text: text.to_owned(),
        };
        self.cache_projected(key, label);
        self.projected_cache
            .back()
            .map(|(_, label)| label)
            .ok_or_else(|| "missing projected label".into())
    }

    pub fn projected(
        &mut self,
        text: &str,
        size: f32,
        transform: (f64, f64, f64),
    ) -> Result<Label> {
        self.projected_ref(text, size, transform).cloned()
    }

    fn rasterize(&mut self, text: &str, em: f32, origin: f32) -> Result<Label> {
        if !text.is_ascii() && self.needs_layout(text)? {
            return self
                .fallback_family()?
                .render(self, text, (em, origin, [1.0; 2]));
        }
        if self.kerning && !text.is_empty() {
            return self.shaped(text, em, origin);
        }
        self.rasterize_unshaped(text, em, origin)
    }

    fn query_unshaped_metrics(&mut self, text: &str) -> Result<usize> {
        self.scratch.arena.reset();
        let span = self
            .scratch
            .arena
            .push_u32_iter(text.chars().map(u32::from))
            .ok_or("FrameArena u32 overflow")?;
        let codepoints = self.scratch.arena.u32s(span);
        let len = codepoints.len();
        self.scratch.glyph_indices.resize(len, 0);
        self.scratch
            .glyph_metrics
            .resize(len, DWRITE_GLYPH_METRICS::default());
        let count = u32::try_from(len)?;
        // SAFETY: Both output slices have one writable element per input codepoint.
        unsafe {
            let indices = self.scratch.glyph_indices.as_mut_ptr();
            self.shared
                .face
                .GetGlyphIndices(codepoints.as_ptr(), count, indices)?;
            self.shared.face.GetDesignGlyphMetrics(
                indices,
                count,
                self.scratch.glyph_metrics.as_mut_ptr(),
                false,
            )?;
        }
        Ok(len)
    }

    fn rasterize_unshaped(&mut self, text: &str, em: f32, origin: f32) -> Result<Label> {
        let len = self.query_unshaped_metrics(text)?;
        let unit = f64::from(em) / f64::from(self.shared.metrics.designUnitsPerEm);
        let advance = self.scratch.glyph_metrics[..len]
            .iter()
            .map(|m| f64::from(m.advanceWidth))
            .sum::<f64>()
            * unit;
        let baseline = (f64::from(self.shared.metrics.ascent)
            - f64::from(self.shared.metrics.descent))
            * unit
            * 0.5;
        let analysis =
            Self::analyze_face(&self.shared, &self.scratch.glyph_indices[..len], em, None)?;
        let mut label = Self::mask(&analysis, advance, baseline)?;
        label.left += f64::from(origin);
        Ok(label)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "DirectWrite GetGlyphs and GetGlyphPlacements borrow the same run buffers and feature pointers"
    )]
    fn place_glyphs_into(&mut self, text: &str, em: f32) -> Result<f64> {
        self.scratch.arena.reset();
        let unit_span = self
            .scratch
            .arena
            .push_utf16(text)
            .ok_or("FrameArena u16 overflow")?;
        let units = self.scratch.arena.u16s(unit_span);
        let len = u32::try_from(units.len())?;
        let capacity = units.len() * 3 / 2 + 16;
        self.scratch.clusters.resize(units.len(), 0);
        self.scratch
            .text_props
            .resize(units.len(), DWRITE_SHAPING_TEXT_PROPERTIES::default());
        self.scratch.glyph_indices.resize(capacity, 0);
        self.scratch
            .glyph_props
            .resize(capacity, DWRITE_SHAPING_GLYPH_PROPERTIES::default());
        self.scratch.advances.resize(capacity, 0.0);
        self.scratch
            .offsets
            .resize(capacity, DWRITE_GLYPH_OFFSET::default());
        let mut count = 0;
        let mut run_features = [
            DWRITE_FONT_FEATURE {
                nameTag: DWRITE_FONT_FEATURE_TAG_KERNING,
                parameter: 1,
            },
            DWRITE_FONT_FEATURE {
                nameTag:
                    windows::Win32::Graphics::DirectWrite::DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                parameter: 1,
            },
        ];
        let features = DWRITE_TYPOGRAPHIC_FEATURES {
            features: run_features.as_mut_ptr(),
            featureCount: self.feature_count,
        };
        let range = &raw const features;
        let script = DWRITE_SCRIPT_ANALYSIS::default();
        // SAFETY: Text buffers have len entries. All glyph buffers have the same
        // capacity and remain alive for both calls. The feature covers the run.
        unsafe {
            let shaper = &self.shared.analyzer;
            shaper.GetGlyphs(
                PCWSTR(units.as_ptr()),
                len,
                &self.shared.face,
                false,
                false,
                &raw const script,
                w!("en-US"),
                None,
                Some(&raw const range),
                Some(&raw const len),
                1,
                u32::try_from(capacity)?,
                self.scratch.clusters.as_mut_ptr(),
                self.scratch.text_props.as_mut_ptr(),
                self.scratch.glyph_indices.as_mut_ptr(),
                self.scratch.glyph_props.as_mut_ptr(),
                &raw mut count,
            )?;
            shaper.GetGlyphPlacements(
                PCWSTR(units.as_ptr()),
                self.scratch.clusters.as_ptr(),
                self.scratch.text_props.as_mut_ptr(),
                len,
                self.scratch.glyph_indices.as_ptr(),
                self.scratch.glyph_props.as_ptr(),
                count,
                &self.shared.face,
                em,
                false,
                false,
                &raw const script,
                w!("en-US"),
                Some(&raw const range),
                Some(&raw const len),
                1,
                self.scratch.advances.as_mut_ptr(),
                self.scratch.offsets.as_mut_ptr(),
            )?;
        }
        let count = count as usize;
        self.scratch.glyph_indices.truncate(count);
        self.scratch.advances.truncate(count);
        self.scratch.offsets.truncate(count);
        Ok(self.scratch.advances.iter().copied().map(f64::from).sum())
    }

    fn shaped(&mut self, text: &str, em: f32, origin: f32) -> Result<Label> {
        let width = self.place_glyphs_into(text, em)?;
        let unit = f64::from(em) / f64::from(self.shared.metrics.designUnitsPerEm);
        let baseline = (f64::from(self.shared.metrics.ascent)
            - f64::from(self.shared.metrics.descent))
            * unit
            * 0.5;
        for offset in &mut self.scratch.offsets {
            offset.advanceOffset += origin;
        }
        let analysis = Self::analyze_face(
            &self.shared,
            &self.scratch.glyph_indices,
            em,
            Some((&self.scratch.advances, &self.scratch.offsets)),
        )?;
        Self::mask(&analysis, width, baseline)
    }

    fn needs_layout(&mut self, text: &str) -> Result<bool> {
        if self.rtl {
            return Ok(true);
        }
        if text.is_ascii() {
            return Ok(false);
        }
        self.scratch.arena.reset();
        let span = self
            .scratch
            .arena
            .push_u32_iter(text.chars().filter(|c| !c.is_ascii()).map(u32::from))
            .ok_or("FrameArena u32 overflow")?;
        let points = self.scratch.arena.u32s(span);
        if points.iter().copied().any(is_bidi_or_shaping_control) {
            return Ok(true);
        }
        self.scratch.glyph_indices.resize(points.len(), 0);
        // SAFETY: DirectWrite writes one index per Unicode scalar.
        unsafe {
            self.shared.face.GetGlyphIndices(
                points.as_ptr(),
                u32::try_from(points.len())?,
                self.scratch.glyph_indices.as_mut_ptr(),
            )?;
        }
        Ok(self.scratch.glyph_indices[..points.len()].contains(&0))
    }

    fn mask(analysis: &IDWriteGlyphRunAnalysis, advance: f64, baseline: f64) -> Result<Label> {
        let texture = DWRITE_TEXTURE_ALIASED_1x1;
        // SAFETY: Grayscale output has one byte per pixel in the queried bounds.
        unsafe {
            let bounds = analysis.GetAlphaTextureBounds(texture)?;
            let width = usize::try_from(bounds.right - bounds.left)?;
            let height = usize::try_from(bounds.bottom - bounds.top)?;
            let mut alpha = vec![0; width * height];
            if !alpha.is_empty() {
                analysis.CreateAlphaTexture(texture, &raw const bounds, &mut alpha)?;
            }
            Ok(Label {
                alpha,
                width,
                advance,
                left: f64::from(bounds.left) - advance / 2.0,
                top: f64::from(bounds.top) + baseline,
                baseline,
            })
        }
    }

    fn analyze_face(
        shared: &SharedFace,
        indices: &[u16],
        em: f32,
        positions: Option<(&[f32], &[DWRITE_GLYPH_OFFSET])>,
    ) -> Result<IDWriteGlyphRunAnalysis> {
        let mut run = DWRITE_GLYPH_RUN {
            glyphCount: u32::try_from(indices.len())?,
            fontFace: ManuallyDrop::new(Some(shared.face.clone())),
            fontEmSize: em,
            glyphIndices: indices.as_ptr(),
            glyphAdvances: positions.map_or(std::ptr::null(), |p| p.0.as_ptr()),
            glyphOffsets: positions.map_or(std::ptr::null(), |p| p.1.as_ptr()),
            ..Default::default()
        };
        // SAFETY: DirectWrite copies the run on creation. Release the cloned
        // COM reference exactly once, including on a failed analysis.
        unsafe {
            let result = shared.factory.CreateGlyphRunAnalysis(
                &raw const run,
                None,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_DISABLED,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                0.0,
                0.0,
            );
            ManuallyDrop::drop(&mut run.fontFace);
            Ok(result?)
        }
    }
}

fn is_bidi_or_shaping_control(cp: u32) -> bool {
    matches!(
        cp,
        0x590..=0xdff
            | 0x200c..=0x200f
            | 0x202a..=0x202e
            | 0x2066..=0x2069
            | 0xfb50..=0xfdff
            | 0xfe70..=0xfeff
    )
}

fn flush_non_empty_line(arena: &mut FrameArena, line: &mut String) -> Result<()> {
    if !line.is_empty() {
        push_arena_line(arena, line)?;
        line.clear();
    }
    Ok(())
}

fn trimmed_prefix(value: &str) -> &str {
    if value.len() <= 96 {
        return value;
    }
    value
        .char_indices()
        .nth(96)
        .map_or(value, |(end, _)| &value[..end])
}

fn push_arena_line(arena: &mut FrameArena, line: &str) -> Result<()> {
    let span = arena.push_str(line).ok_or("FrameArena text overflow")?;
    let _ = arena
        .push_str_span(span)
        .ok_or("FrameArena span list overflow")?;
    Ok(())
}
