//! DirectWrite resolves fallback fonts, clusters and bidirectional run order.
//! Keep the embedded face for supported spans and the original SF Pro baseline.
#![allow(
    clippy::inline_always,
    clippy::ref_as_ptr,
    reason = "windows::core::implement generates the COM vtable"
)]

use super::{Font, Label, Result, TextBox};
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::OnceLock;
use vnotch_core::foundation::arena::{FrameArena, SliceSpan, StrSpan, TypedArena};
use windows::Win32::Foundation::{E_NOTIMPL, ERROR_INSUFFICIENT_BUFFER, RECT};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_CLUSTER_METRICS, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_GLYPH_RUN, DWRITE_GLYPH_RUN_DESCRIPTION, DWRITE_HIT_TEST_METRICS,
    DWRITE_LINE_METRICS, DWRITE_MATRIX, DWRITE_MEASURING_MODE,
    DWRITE_READING_DIRECTION_RIGHT_TO_LEFT, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_STRIKETHROUGH, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_UNDERLINE, DWRITE_UNICODE_RANGE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteFactory2,
    IDWriteFactory5, IDWriteFontCollection, IDWriteFontFace3, IDWriteFontFallback,
    IDWriteGlyphRunAnalysis, IDWriteInlineObject, IDWritePixelSnapping_Impl, IDWriteTextLayout,
    IDWriteTextLayout2, IDWriteTextRenderer, IDWriteTextRenderer_Impl,
};
use windows::core::{
    BOOL, ComObject, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result as WinResult, implement, w,
};
use zeroize::Zeroize as _;

struct FallbackRule {
    first: u32,
    last: u32,
    families: Vec<Vec<u16>>,
}

static SECONDARY_FALLBACK_RULES: OnceLock<Vec<FallbackRule>> = OnceLock::new();

fn secondary_fallback_rules() -> &'static [FallbackRule] {
    SECONDARY_FALLBACK_RULES.get_or_init(|| {
        // WPF's Global User Interface tries Yu Gothic UI before JhengHei UI
        // for shared Han characters; IconFont falls back to system Segoe
        // Fluent / MDL2 icon fonts for PUA glyphs outside embedded segmdl2.ttf.
        const SPECS: &[(u32, u32, &[&str])] = &[
            (
                0xe000,
                0xf8ff,
                &["Segoe Fluent Icons", "Segoe MDL2 Assets", "Segoe UI Symbol"],
            ),
            (0x3000, 0x9fff, &["Yu Gothic UI", "Microsoft JhengHei UI"]),
            (0xac00, 0xd7af, &["Malgun Gothic"]),
            (0x0900, 0x097f, &["Nirmala UI"]),
            (0x0600, 0x06ff, &["Segoe UI"]),
        ];
        SPECS
            .iter()
            .map(|&(first, last, names)| FallbackRule {
                first,
                last,
                families: names
                    .iter()
                    .map(|name| name.encode_utf16().chain([0]).collect())
                    .collect(),
            })
            .collect()
    })
}

fn utf8_line_end(value: &str, units: usize) -> Result<usize> {
    let mut remaining = units;
    for (offset, ch) in value.char_indices() {
        if remaining == 0 {
            return Ok(offset);
        }
        remaining = remaining
            .checked_sub(ch.len_utf16())
            .ok_or("Invalid UTF-16 line boundary")?;
    }
    if remaining != 0 {
        return Err("DirectWrite line exceeds input".into());
    }
    Ok(value.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_end_never_splits_surrogate_pairs() -> Result<()> {
        assert_eq!(utf8_line_end("a🌙b", 3)?, 5);
        assert!(utf8_line_end("a🌙b", 2).is_err());
        assert!(utf8_line_end("a", 2).is_err());
        assert_eq!(utf8_line_end("", 0)?, 0);
        Ok(())
    }

    #[test]
    fn animated_text_uses_the_nearest_scale_on_a_logarithmic_grid() {
        for (em, expected) in [
            (4.0, 5.0),
            (11.0, 9.1),
            (12.0, 13.7),
            (16.25, 13.7),
            (18.0, 21.8),
            (72.0, 66.8),
        ] {
            assert!((animation_em(em) - expected).abs() < f32::EPSILON);
        }
    }

    #[test]
    fn family_lazily_initializes_system_fallback_via_oncelock_on_first_layout() -> Result<()> {
        let font = Font::display(96, super::super::Weight::Bold)?;
        let family = Family::new(&font)?;
        assert!(!family.is_fallback_loaded());

        let mut clusters = Vec::new();
        family.clusters_into(&font, ("日本語", 13.0), &mut clusters)?;
        assert!(family.is_fallback_loaded());
        assert!(SECONDARY_FALLBACK_RULES.get().is_some());
        assert!(!clusters.is_empty());
        Ok(())
    }

    #[test]
    fn icons_font_falls_back_to_system_segoe_for_spotlight_ai_glyphs() -> Result<()> {
        let mut icons = Font::icons(96)?;
        let glyphs = ["\u{e72b}", "\u{e8c8}", "\u{e81c}", "\u{e70f}", "\u{e72c}"];
        let mut masks = Vec::with_capacity(glyphs.len());
        for glyph in glyphs {
            let label = icons.label(glyph, 14.0)?;
            assert!(
                label.alpha.iter().any(|&a| a > 0),
                "empty mask for {glyph:?}"
            );
            let mask = (label.width, label.alpha.clone());
            assert!(
                !masks.contains(&mask),
                "glyph {glyph:?} collapsed to duplicate/notdef mask"
            );
            masks.push(mask);
        }
        Ok(())
    }
}

/// Reusable contiguous scratch buffers for DirectWrite shaping, line breaking,
/// hit-testing, and `ClearType` glyph mask compositing.
#[derive(Default)]
struct FallbackScratch {
    utf16: Vec<u16>,
    clusters: Vec<DWRITE_CLUSTER_METRICS>,
    line_metrics: Vec<DWRITE_LINE_METRICS>,
    hit_metrics: Vec<DWRITE_HIT_TEST_METRICS>,
    mask_samples: Vec<u8>,
    blend_columns: Vec<Option<(usize, f64)>>,
}

/// Zeroizes sensitive UTF-16 text buffers on scope exit while preserving capacity.
struct ZeroizeUtf16Guard<'a>(&'a mut Vec<u16>);

impl Drop for ZeroizeUtf16Guard<'_> {
    fn drop(&mut self) {
        self.0.as_mut_slice().zeroize();
        self.0.clear();
    }
}

pub(super) struct FlatBoxSink<'a> {
    pub(super) boxes: &'a mut TypedArena<TextBox>,
    pub(super) groups: &'a mut TypedArena<SliceSpan<TextBox>>,
}

pub(super) struct Family {
    fallback: OnceLock<IDWriteFontFallback>,
    collection: IDWriteFontCollection,
    name: Vec<u16>,
    weight: DWRITE_FONT_WEIGHT,
    scratch: RefCell<FallbackScratch>,
}

impl Family {
    pub(super) fn new(font: &Font) -> Result<Self> {
        let factory: IDWriteFactory5 = font.shared.factory.cast()?;
        let face: IDWriteFontFace3 = font.shared.face.cast()?;
        // SAFETY: The embedded face has one backing file. The returned COM
        // collection retains it and the family name buffer includes the NUL.
        unsafe {
            let mut file = None;
            let mut count = 1;
            face.GetFiles(&raw mut count, Some(&raw mut file))?;
            let builder = factory.CreateFontSetBuilder()?;
            builder.AddFontFile(file.as_ref().ok_or("Missing embedded font file")?)?;
            let collection = factory
                .CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?
                .cast()?;
            let names = face.GetFamilyNames()?;
            let mut name = vec![0; usize::try_from(names.GetStringLength(0)?)? + 1];
            names.GetString(0, &mut name)?;
            Ok(Self {
                fallback: OnceLock::new(),
                collection,
                name,
                weight: face.GetWeight(),
                scratch: RefCell::new(FallbackScratch::default()),
            })
        }
    }

    #[cfg(test)]
    pub(super) fn is_fallback_loaded(&self) -> bool {
        self.fallback.get().is_some()
    }

    fn resolve_fallback(&self, factory: &IDWriteFactory2) -> WinResult<&IDWriteFontFallback> {
        if let Some(existing) = self.fallback.get() {
            return Ok(existing);
        }
        let built = Self::build_fallback(factory)?;
        let _ = self.fallback.set(built);
        self.fallback
            .get()
            .ok_or_else(|| windows::core::Error::from(E_NOTIMPL))
    }

    fn build_fallback(factory: &IDWriteFactory2) -> WinResult<IDWriteFontFallback> {
        let rules = secondary_fallback_rules();
        // SAFETY: `sys_collection` is a valid system font collection output slot,
        // and all family pointers reference `'static` NUL-terminated UTF-16 buffers
        // initialized inside `SECONDARY_FALLBACK_RULES`.
        unsafe {
            let mut sys_collection: Option<IDWriteFontCollection> = None;
            IDWriteFactory::GetSystemFontCollection(factory, &raw mut sys_collection, false)?;
            let builder = factory.CreateFontFallbackBuilder()?;
            let mut family_ptrs = [std::ptr::null::<u16>(); 4];
            for rule in rules {
                let count = rule.families.len().min(family_ptrs.len());
                for (slot, family) in family_ptrs.iter_mut().zip(&rule.families).take(count) {
                    *slot = family.as_ptr();
                }
                builder.AddMapping(
                    &[DWRITE_UNICODE_RANGE {
                        first: rule.first,
                        last: rule.last,
                    }],
                    &family_ptrs[..count],
                    sys_collection.as_ref(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    1.0,
                )?;
            }
            builder.AddMappings(&factory.GetSystemFontFallback()?)?;
            builder.CreateFontFallback()
        }
    }

    fn layout(&self, font: &Font, units: &[u16], em: f32) -> Result<IDWriteTextLayout2> {
        let fallback = self.resolve_fallback(&font.shared.factory)?;
        // SAFETY: The embedded family name stays valid through CreateTextFormat.
        unsafe {
            let format = font.shared.factory.CreateTextFormat(
                PCWSTR(self.name.as_ptr()),
                &self.collection,
                self.weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                em,
                w!("en-US"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if font.rtl {
                format.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT)?;
                format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            }
            let layout: IDWriteTextLayout2 = font
                .shared
                .factory
                .CreateTextLayout(units, &format, 0.0, em)?
                .cast()?;
            layout.SetFontFallback(fallback)?;
            let range = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: u32::try_from(units.len())?,
            };
            layout.SetPairKerning(true, range)?;
            Ok(layout)
        }
    }

    pub(super) fn clusters_into(
        &self,
        font: &Font,
        (value, size): (&str, f32),
        out: &mut Vec<(usize, f64)>,
    ) -> Result<()> {
        let mut scratch = self.scratch.borrow_mut();
        let FallbackScratch {
            utf16, clusters, ..
        } = &mut *scratch;
        utf16.clear();
        utf16.extend(value.encode_utf16());
        let units = ZeroizeUtf16Guard(utf16);
        let layout = self.layout(font, units.0, size)?;
        clusters.resize(units.0.len(), DWRITE_CLUSTER_METRICS::default());
        let mut count = 0;
        // SAFETY: Every cluster spans at least one of the input UTF-16 units.
        unsafe {
            layout.GetClusterMetrics(Some(clusters), &raw mut count)?;
        }
        let count = usize::try_from(count)?;
        out.clear();
        out.reserve(count);
        let mut end = 0;
        let mut width = 0.0;
        for cluster in &clusters[..count] {
            end += usize::from(cluster.length);
            // Ideal TextFormatter distances are measured in 1/300 DIP.
            width += (f64::from(cluster.width) * 300.0).round();
            out.push((end, width / 300.0));
        }
        Ok(())
    }

    pub(super) fn clusters(
        &self,
        font: &Font,
        value: &str,
        size: f32,
    ) -> Result<Vec<(usize, f64)>> {
        let mut out = Vec::new();
        self.clusters_into(font, (value, size), &mut out)?;
        Ok(out)
    }

    fn compute_line_metrics(
        &self,
        font: &Font,
        (value, size, max): (&str, f32, f64),
        scratch: &mut FallbackScratch,
    ) -> Result<usize> {
        let FallbackScratch {
            utf16,
            line_metrics,
            ..
        } = scratch;
        utf16.clear();
        utf16.extend(value.encode_utf16());
        let units = ZeroizeUtf16Guard(utf16);
        let layout = self.layout(font, units.0, size * font.scale)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: The metrics query and the line read use the same immutable layout.
        unsafe {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "DirectWrite uses f32 device coordinates"
            )]
            layout.SetMaxWidth(max as f32)?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            IDWriteTextLayout::GetMetrics(&layout, &raw mut metrics)?;
            let needed = usize::try_from(metrics.lineCount)?;
            line_metrics.resize(needed, DWRITE_LINE_METRICS::default());
            let mut count = 0;
            IDWriteTextLayout::GetLineMetrics(&layout, Some(line_metrics), &raw mut count)?;
            Ok(usize::try_from(count)?)
        }
    }

    pub(super) fn lines_into(
        &self,
        font: &Font,
        (value, size, max): (&str, f32, f64),
        arena: &mut FrameArena,
    ) -> Result<SliceSpan<StrSpan>> {
        let mut scratch = self.scratch.borrow_mut();
        let count = self.compute_line_metrics(font, (value, size, max), &mut scratch)?;
        let start_list = arena.begin_str_span_list().ok_or("FrameArena overflow")?;
        let mut remaining = value;
        for row in &scratch.line_metrics[..count] {
            let end = utf8_line_end(remaining, usize::try_from(row.length)?)?;
            let (line, rest) = remaining.split_at(end);
            let span = arena
                .push_str(line.trim_end())
                .ok_or("FrameArena text overflow")?;
            let _ = arena
                .push_str_span(span)
                .ok_or("FrameArena span list overflow")?;
            remaining = rest;
        }
        Ok(arena.finish_str_span_list(start_list))
    }

    pub(super) fn line_spans_into(
        &self,
        font: &Font,
        (value, size, max): (&str, f32, f64),
        out: &mut TypedArena<StrSpan>,
    ) -> Result<SliceSpan<StrSpan>> {
        let mut scratch = self.scratch.borrow_mut();
        let count = self.compute_line_metrics(font, (value, size, max), &mut scratch)?;
        let start_slice = out.begin_slice().ok_or("TypedArena overflow")?;
        let mut byte_offset = 0usize;
        for row in &scratch.line_metrics[..count] {
            let remaining = &value[byte_offset..];
            let end = utf8_line_end(remaining, usize::try_from(row.length)?)?;
            let trimmed = remaining[..end].trim_end();
            let span = StrSpan::new(u32::try_from(byte_offset)?, u32::try_from(trimmed.len())?);
            let _ = out.push(span).ok_or("TypedArena overflow")?;
            byte_offset += end;
        }
        Ok(out.finish_slice(start_slice))
    }

    pub(super) fn line_slices<'a>(
        &self,
        font: &Font,
        value: &'a str,
        (size, max): (f32, f64),
    ) -> Result<Vec<&'a str>> {
        let mut scratch = self.scratch.borrow_mut();
        let count = self.compute_line_metrics(font, (value, size, max), &mut scratch)?;
        let mut lines = Vec::with_capacity(count);
        let mut remaining = value;
        for row in &scratch.line_metrics[..count] {
            let end = utf8_line_end(remaining, usize::try_from(row.length)?)?;
            let (line, rest) = remaining.split_at(end);
            lines.push(line.trim_end());
            remaining = rest;
        }
        Ok(lines)
    }

    fn render_layout(
        font: &Font,
        layout: &IDWriteTextLayout2,
        (em, origin, axes): (f32, f32, [f32; 2]),
        scratch: &mut FallbackScratch,
    ) -> Result<Label> {
        let renderer = ComObject::new(Runs {
            factory: font.shared.factory.clone(),
            masks: RefCell::default(),
            axes,
        });
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: Draw invokes the renderer synchronously. All text and family
        // buffers live through the call. Trailing RTL alignment keeps x at zero.
        unsafe {
            IDWriteTextLayout::GetMetrics(layout, &raw mut metrics)?;
            layout.Draw(
                None,
                &renderer.to_interface::<IDWriteTextRenderer>(),
                origin / axes[0],
                0.0,
            )?;
        }
        let unit = f64::from(em) / f64::from(font.shared.metrics.designUnitsPerEm);
        let baseline = (f64::from(font.shared.metrics.ascent)
            - f64::from(font.shared.metrics.descent))
            * unit
            * 0.5;
        renderer.compose(
            f64::from(metrics.widthIncludingTrailingWhitespace * axes[0]),
            baseline * f64::from(axes[1]),
            scratch,
        )
    }

    pub(super) fn render(
        &self,
        font: &Font,
        text: &str,
        params: (f32, f32, [f32; 2]),
    ) -> Result<Label> {
        let mut scratch = self.scratch.borrow_mut();
        let layout = {
            encode_render_units_into(text, &mut scratch.utf16);
            let units = ZeroizeUtf16Guard(&mut scratch.utf16);
            self.layout(font, units.0, params.0)?
        };
        Self::render_layout(font, &layout, params, &mut scratch)
    }

    #[cfg(test)]
    pub(super) fn render_ranges(
        &self,
        font: &Font,
        text: &str,
        (size, ranges): (f32, &[(usize, usize)]),
    ) -> Result<(Label, Vec<Vec<TextBox>>)> {
        let em = size * font.scale;
        let mut scratch = self.scratch.borrow_mut();
        let layout = {
            encode_render_units_into(text, &mut scratch.utf16);
            let units = ZeroizeUtf16Guard(&mut scratch.utf16);
            self.layout(font, units.0, em)?
        };
        let label = Self::render_layout(font, &layout, (em, 0.0, [1.0; 2]), &mut scratch)?;
        let scale = f64::from(font.scale);
        let mut out = Vec::with_capacity(ranges.len());
        for &range in ranges {
            out.push(hit_test_byte_range(
                &layout,
                text,
                range,
                (scale, &mut scratch.hit_metrics),
            )?);
        }
        Ok((label, out))
    }

    pub(super) fn render_ranges_flat(
        &self,
        font: &Font,
        (text, size, ranges): (&str, f32, &[(usize, usize)]),
        sink: &mut FlatBoxSink<'_>,
    ) -> Result<Label> {
        let em = size * font.scale;
        let mut scratch = self.scratch.borrow_mut();
        let layout = {
            encode_render_units_into(text, &mut scratch.utf16);
            let units = ZeroizeUtf16Guard(&mut scratch.utf16);
            self.layout(font, units.0, em)?
        };
        let label = Self::render_layout(font, &layout, (em, 0.0, [1.0; 2]), &mut scratch)?;
        let scale = f64::from(font.scale);
        for &range in ranges {
            let start = sink.boxes.begin_slice().ok_or("TextBox arena overflow")?;
            hit_test_byte_range_into(
                &layout,
                (text, range, scale),
                &mut scratch.hit_metrics,
                sink.boxes,
            )?;
            let group = sink.boxes.finish_slice(start);
            let _ = sink
                .groups
                .push(group)
                .ok_or("TextBox group arena overflow")?;
        }
        Ok(label)
    }
}

fn encode_render_units_into(text: &str, units: &mut Vec<u16>) {
    // Keep Arabic percent signs with the following directional mark as in WPF.
    units.clear();
    units.reserve(text.len());
    for unit in text.encode_utf16() {
        if unit == 0x066a {
            units.push(0x061c);
        }
        units.push(unit);
    }
}

fn render_unit_offset(text: &str, byte: usize) -> Result<u32> {
    let mut count = 0usize;
    for unit in text.get(..byte).unwrap_or_default().encode_utf16() {
        count += 1 + usize::from(unit == 0x066a);
    }
    Ok(u32::try_from(count)?)
}

fn hit_test_range_once(
    layout: &IDWriteTextLayout2,
    (start, len): (u32, u32),
    buf: &mut [DWRITE_HIT_TEST_METRICS],
    count: &mut u32,
) -> WinResult<()> {
    // SAFETY: `layout` is valid, `buf` is writable, and `count` receives the metric count.
    unsafe {
        IDWriteTextLayout::HitTestTextRange(
            layout,
            start,
            len,
            0.0,
            0.0,
            Some(buf),
            &raw mut *count,
        )
    }
}

fn query_hit_boxes(
    layout: &IDWriteTextLayout2,
    range: (u32, u32),
    buf: &mut Vec<DWRITE_HIT_TEST_METRICS>,
) -> Result<usize> {
    const INSUFFICIENT_BUFFER: HRESULT = HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0);
    let mut count = 0u32;
    if buf.is_empty() {
        buf.resize(8, DWRITE_HIT_TEST_METRICS::default());
    }
    if let Err(err) = hit_test_range_once(layout, range, buf, &mut count) {
        if err.code() != INSUFFICIENT_BUFFER {
            return Err(err.into());
        }
        buf.resize(usize::try_from(count)?, DWRITE_HIT_TEST_METRICS::default());
        hit_test_range_once(layout, range, buf, &mut count)?;
    }
    Ok(usize::try_from(count)?)
}

fn cluster_metrics(layout: &IDWriteTextLayout2, pos: u32) -> Result<DWRITE_HIT_TEST_METRICS> {
    let (mut px, mut py) = (0.0_f32, 0.0_f32);
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    // SAFETY: All output pointers reference initialized stack locals.
    unsafe {
        IDWriteTextLayout::HitTestTextPosition(
            layout,
            pos,
            false,
            &raw mut px,
            &raw mut py,
            &raw mut metrics,
        )?;
    }
    Ok(metrics)
}

fn cluster_trim(layout: &IDWriteTextLayout2, pos: u32, tail: bool) -> Result<f64> {
    let c = cluster_metrics(layout, pos)?;
    if c.length == 0 {
        return Ok(0.0);
    }
    let cut = if tail {
        c.textPosition
            .saturating_add(c.length)
            .saturating_sub(pos + 1)
    } else {
        pos.saturating_sub(c.textPosition)
    };
    Ok(f64::from(c.width) * f64::from(cut) / f64::from(c.length))
}

fn clip_box_to_range(
    layout: &IDWriteTextLayout2,
    metric: &DWRITE_HIT_TEST_METRICS,
    (q_start, q_end): (u32, u32),
    scale: f64,
) -> Result<Option<TextBox>> {
    let m_start = metric.textPosition;
    let m_end = m_start.saturating_add(metric.length);
    if m_start >= q_end || m_end <= q_start || metric.width <= 0.0 {
        return Ok(None);
    }
    let trim_start = if m_start < q_start {
        cluster_trim(layout, q_start, false)?
    } else {
        0.0
    };
    let trim_end = if m_end > q_end {
        cluster_trim(layout, q_end.saturating_sub(1), true)?
    } else {
        0.0
    };
    let rtl = (metric.bidiLevel & 1) != 0;
    let left = f64::from(metric.left) + if rtl { trim_end } else { trim_start };
    let width = f64::from(metric.width) - trim_start - trim_end;
    Ok((width > 1e-4).then_some(TextBox {
        left: left / scale,
        width: width / scale,
        rtl,
    }))
}

#[cfg(test)]
fn hit_test_byte_range(
    layout: &IDWriteTextLayout2,
    text: &str,
    (start_byte, end_byte): (usize, usize),
    (scale, buf): (f64, &mut Vec<DWRITE_HIT_TEST_METRICS>),
) -> Result<Vec<TextBox>> {
    let q_start = render_unit_offset(text, start_byte)?;
    let q_end = render_unit_offset(text, end_byte)?;
    let Some(len) = q_end.checked_sub(q_start).filter(|&l| l > 0) else {
        return Ok(Vec::new());
    };
    let count = query_hit_boxes(layout, (q_start, len), buf)?;
    buf[..count].sort_by_key(|m| m.textPosition);
    let mut boxes = Vec::with_capacity(count);
    for metric in &buf[..count] {
        if let Some(tb) = clip_box_to_range(layout, metric, (q_start, q_end), scale)? {
            boxes.push(tb);
        }
    }
    Ok(boxes)
}

fn hit_test_byte_range_into(
    layout: &IDWriteTextLayout2,
    (text, (start_byte, end_byte), scale): (&str, (usize, usize), f64),
    buf: &mut Vec<DWRITE_HIT_TEST_METRICS>,
    out: &mut TypedArena<TextBox>,
) -> Result<()> {
    let q_start = render_unit_offset(text, start_byte)?;
    let q_end = render_unit_offset(text, end_byte)?;
    let Some(len) = q_end.checked_sub(q_start).filter(|&l| l > 0) else {
        return Ok(());
    };
    let count = query_hit_boxes(layout, (q_start, len), buf)?;
    buf[..count].sort_by_key(|m| m.textPosition);
    for metric in &buf[..count] {
        if let Some(tb) = clip_box_to_range(layout, metric, (q_start, q_end), scale)? {
            let _ = out.push(tb).ok_or("TextBox arena overflow")?;
        }
    }
    Ok(())
}

#[implement(IDWriteTextRenderer)]
struct Runs {
    factory: IDWriteFactory2,
    masks: RefCell<Vec<Mask>>,
    axes: [f32; 2],
}

// WpfGfx/core/resources/glyphrunslave.cpp uses geometric midpoints
// between cached realizations for TextHintingMode.Animated.
#[cfg(test)]
fn animation_em(em: f32) -> f32 {
    const GRID: [f32; 7] = [5.0, 6.5, 9.1, 13.7, 21.8, 37.1, 66.8];
    for pair in GRID.windows(2) {
        if em * em <= pair[0] * pair[1] {
            return pair[0];
        }
    }
    GRID[GRID.len() - 1]
}

struct Mask {
    analysis: IDWriteGlyphRunAnalysis,
    rect: RECT,
    x: f64,
    scale: [f64; 2],
}

impl Mask {
    fn padded(mut rect: RECT, analysis: IDWriteGlyphRunAnalysis, x: f32, scale: [f32; 2]) -> Self {
        // Transparent padding supplies both samples at the edge.
        rect.left -= 1;
        rect.right += 1;
        rect.top -= 1;
        rect.bottom += 1;
        Self {
            rect,
            analysis,
            x: f64::from(x),
            scale: scale.map(f64::from),
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "Round outward to the pixels touched by the bilinear kernel"
    )]
    fn bounds(&self) -> RECT {
        RECT {
            left: (self.x + f64::from(self.rect.left) / self.scale[0]).floor() as i32 - 1,
            top: (f64::from(self.rect.top) / self.scale[1]).floor() as i32 - 1,
            right: (self.x + f64::from(self.rect.right) / self.scale[0]).ceil() as i32 + 1,
            bottom: (f64::from(self.rect.bottom) / self.scale[1]).ceil() as i32 + 1,
        }
    }

    fn fill_texture(&self, samples: &mut Vec<u8>) -> Result<(usize, usize)> {
        let stride = 3 * usize::try_from(self.rect.right - self.rect.left)?;
        let rows = usize::try_from(self.rect.bottom - self.rect.top)?;
        samples.resize(stride * rows, 0);
        // SAFETY: DirectWrite returned this rect for a three-sample texture.
        unsafe {
            self.analysis.CreateAlphaTexture(
                DWRITE_TEXTURE_CLEARTYPE_3x1,
                &raw const self.rect,
                &mut samples[..stride * rows],
            )?;
        }
        Ok((stride, rows))
    }

    fn blend(
        &self,
        alpha: &mut [u8],
        (bounds, width): (RECT, usize),
        scratch: &mut FallbackScratch,
    ) -> Result<()> {
        let (stride, rows) = self.fill_texture(&mut scratch.mask_samples)?;
        let samples = &scratch.mask_samples[..stride * rows];
        // Sample the center of each destination pixel for grayscale output.
        let target = self.bounds();
        let start = usize::try_from(target.left - bounds.left)?;
        let end = usize::try_from(target.right - bounds.left)?;
        scratch.blend_columns.clear();
        scratch
            .blend_columns
            .extend((target.left..target.right).map(|x| {
                let local =
                    (f64::from(x) + 0.5 - self.x) * self.scale[0] - f64::from(self.rect.left);
                axis(local * 3.0 - 0.5, stride)
            }));
        for y in target.top..target.bottom {
            let local = (f64::from(y) + 0.5) * self.scale[1] - f64::from(self.rect.top);
            let Some((row, dy)) = axis(local - 0.5, rows) else {
                continue;
            };
            let line = usize::try_from(y - bounds.top)? * width;
            for (pixel, column) in alpha[line + start..line + end]
                .iter_mut()
                .zip(&scratch.blend_columns)
            {
                let Some((col, dx)) = *column else { continue };
                let at = row * stride + col;
                let top = f64::from(samples[at]) * (1.0 - dx) + f64::from(samples[at + 1]) * dx;
                let bottom = f64::from(samples[at + stride]) * (1.0 - dx)
                    + f64::from(samples[at + stride + 1]) * dx;
                *pixel = (*pixel).max(crate::render::byte(top * (1.0 - dy) + bottom * dy));
            }
        }
        Ok(())
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Only in-bounds nonnegative texel coordinates are sampled"
)]
fn axis(point: f64, extent: usize) -> Option<(usize, f64)> {
    let i = point as usize;
    (point >= 0.0 && i < extent - 1).then_some((i, point.fract()))
}

impl Runs {
    fn compose(&self, advance: f64, baseline: f64, scratch: &mut FallbackScratch) -> Result<Label> {
        let masks = self.masks.take();
        let mut bounds = masks.first().map_or_else(RECT::default, Mask::bounds);
        for mask in &masks {
            let rect = mask.bounds();
            bounds.left = bounds.left.min(rect.left);
            bounds.right = bounds.right.max(rect.right);
            bounds.top = bounds.top.min(rect.top);
            bounds.bottom = bounds.bottom.max(rect.bottom);
        }
        let width = usize::try_from(bounds.right - bounds.left)?;
        let mut alpha = vec![0; width * usize::try_from(bounds.bottom - bounds.top)?];
        for mask in masks {
            mask.blend(&mut alpha, (bounds, width), scratch)?;
        }
        Ok(Label {
            alpha,
            width,
            advance,
            baseline,
            left: f64::from(bounds.left) - advance * 0.5,
            top: f64::from(bounds.top) + baseline,
        })
    }
}

impl IDWritePixelSnapping_Impl for Runs_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> WinResult<BOOL> {
        Ok(true.into())
    }
    fn GetPixelsPerDip(&self, _: *const c_void) -> WinResult<f32> {
        Ok(1.0)
    }
    fn GetCurrentTransform(&self, _: *const c_void, matrix: *mut DWRITE_MATRIX) -> WinResult<()> {
        // SAFETY: DirectWrite provides a writable transform for this callback.
        unsafe {
            matrix.write(DWRITE_MATRIX {
                m11: 1.0,
                m22: 1.0,
                ..Default::default()
            });
        }
        Ok(())
    }
}

impl IDWriteTextRenderer_Impl for Runs_Impl {
    fn DrawGlyphRun(
        &self,
        _: *const c_void,
        x: f32,
        _: f32,
        mode: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<'_, IUnknown>,
    ) -> WinResult<()> {
        // SAFETY: DirectWrite owns the run until callback return and copies
        // the data into the analysis. The label supplies the common baseline.
        unsafe {
            let em = (*run).fontEmSize;
            let [sx, sy] = self.axes;
            // Rasterize directly at the requested device scale instead of snapping
            // to a coarse logarithmic em grid, preventing mid-animation jumps and
            // post-animation alignment/weight shifts.
            let scale = self.axes;
            // Match WPF's tiny off-axis component to suppress vertical grid fitting.
            let skew = 2.0 / (em * 65536.0);
            let transform = DWRITE_MATRIX {
                m11: scale[0],
                m22: scale[1],
                m12: skew,
                m21: skew,
                ..Default::default()
            };
            let analysis = IDWriteFactory::CreateGlyphRunAnalysis(
                &self.factory,
                run,
                1.0,
                Some(&raw const transform),
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                mode,
                0.0,
                0.0,
            )?;
            let rect = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1)?;
            if rect.right > rect.left && rect.bottom > rect.top {
                self.masks.borrow_mut().push(Mask::padded(
                    rect,
                    analysis,
                    x * sx,
                    [scale[0] / sx, scale[1] / sy],
                ));
            }
        }
        Ok(())
    }

    fn DrawUnderline(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_UNDERLINE,
        _: Ref<'_, IUnknown>,
    ) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn DrawStrikethrough(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: *const DWRITE_STRIKETHROUGH,
        _: Ref<'_, IUnknown>,
    ) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
    fn DrawInlineObject(
        &self,
        _: *const c_void,
        _: f32,
        _: f32,
        _: Ref<'_, IDWriteInlineObject>,
        _: BOOL,
        _: BOOL,
        _: Ref<'_, IUnknown>,
    ) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }
}
