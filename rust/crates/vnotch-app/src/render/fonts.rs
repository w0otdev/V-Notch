use super::atlas::ATLAS_SCALE;
use crate::text::Font;

const GREETING_WIDTH: f64 = 136.0;

#[derive(Default)]
pub(super) struct RenderFonts {
    pub(super) media: Option<Font>,
    copied: Option<Font>,
    pub(super) compact_title: Option<(u32, Font)>,
}

impl RenderFonts {
    pub(super) fn copied(&mut self, dpi: u32) -> crate::Result<&mut Font> {
        match &mut self.copied {
            Some(font) => Ok(font),
            slot @ None => Ok(slot.insert(Font::animated(dpi, crate::text::Weight::Semibold)?)),
        }
    }

    pub(super) fn draw_digital_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (center_x, right_x, y): (f64, f64, f64),
        scale: f64,
    ) -> crate::Result<()> {
        let font_scale = canvas.font.scale();
        let label = canvas.font.label(text, 10.0)?;
        let width = label.advance / font_scale;
        if width > GREETING_WIDTH {
            return Ok(());
        }
        let cx = if width <= 94.0 {
            center_x
        } else {
            (right_x - width * 0.5 * scale).min(center_x)
        };
        canvas
            .target
            .draw_label_scaled(label, (cx, y), (scale, crate::canvas::WHITE))
    }

    pub(super) fn draw_calendar_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (left_x, right_x, y): (f64, f64, f64),
        scale: f64,
    ) -> crate::Result<()> {
        let font_scale = canvas.font.scale();
        let label = canvas.font.label(text, 10.0)?;
        let width = label.advance / font_scale;
        if width > GREETING_WIDTH {
            return Ok(());
        }
        let half = width * 0.5 * scale;
        let cx = if width <= 90.0 {
            left_x + half
        } else {
            right_x - half
        };
        canvas
            .target
            .draw_label_scaled(label, (cx, y), (scale, crate::canvas::WHITE))
    }

    pub(super) fn media(&mut self, dpi: u32) -> crate::Result<&mut Font> {
        match &mut self.media {
            Some(font) => Ok(font),
            slot @ None => Ok(slot.insert(Font::new(dpi)?)),
        }
    }

    pub(super) fn trim_idle(&mut self) {
        if let Some(font) = &mut self.media {
            font.trim_idle();
        }
        if let Some(font) = &mut self.copied {
            font.trim_idle();
        }
        if let Some((_, font)) = &mut self.compact_title {
            font.trim_idle();
        }
    }
}

pub(super) fn media_title_top(top: f64, scale: f64) -> f64 {
    const ASCENT: f64 = 14.0 * 1950.0 / 2048.0;
    let atlas_baseline = (ASCENT * ATLAS_SCALE).round() / ATLAS_SCALE;
    ((top + ASCENT) * scale).round() / scale - atlas_baseline
}

pub(super) fn cached_bold_font(
    slot: &mut Option<(u32, Font)>,
    dpi: u32,
) -> crate::Result<&mut Font> {
    if slot.as_ref().is_none_or(|(cached, _)| *cached != dpi) {
        *slot = Some((dpi, Font::animated(dpi, crate::text::Weight::Bold)?));
    }
    slot.as_mut()
        .map(|(_, font)| font)
        .ok_or_else(|| "compact title font unavailable".into())
}
