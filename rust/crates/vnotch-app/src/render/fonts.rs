use super::atlas::ATLAS_SCALE;
use crate::text::Font;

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

    #[allow(
        clippy::cast_possible_truncation,
        reason = "DirectWrite uses f32 font sizes; greeting em size is <= 10 DIPs"
    )]
    fn draw_fitted_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (right_x, y, max_cx): (f64, f64, f64),
        (base_adv, scale): (f64, f64),
    ) -> crate::Result<()> {
        let font_scale = canvas.font.scale();
        let fit = (136.0 / base_adv).clamp(0.82, 1.0);
        let fit_em = (10.0 * fit) as f32;
        {
            let label = canvas.font.label(text, fit_em)?;
            let fit_adv = label.advance / font_scale;
            if fit_adv <= 136.0 {
                let cx = (right_x - fit_adv * 0.5 * scale).min(max_cx);
                return canvas
                    .target
                    .draw_label_scaled(label, (cx, y), (scale, [255; 3]));
            }
        }
        let Some(label) =
            canvas
                .font
                .trimmed_label_overflow(text, 136.0 * canvas.target.scale, fit_em)?
        else {
            return Ok(());
        };
        let fit_w = label.advance / font_scale;
        let cx = (right_x - fit_w * 0.5 * scale).min(max_cx);
        canvas
            .target
            .draw_label_scaled(label, (cx, y), (scale, [255; 3]))
    }

    pub(super) fn draw_digital_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (center_x, right_x, y): (f64, f64, f64),
        scale: f64,
    ) -> crate::Result<()> {
        let font_scale = canvas.font.scale();
        let base_adv = {
            let label = canvas.font.label(text, 10.0)?;
            let adv = label.advance / font_scale;
            if adv <= 94.0 {
                return canvas
                    .target
                    .draw_label_scaled(label, (center_x, y), (scale, [255; 3]));
            }
            adv
        };
        Self::draw_fitted_greeting(canvas, text, (right_x, y, center_x), (base_adv, scale))
    }

    pub(super) fn draw_calendar_greeting(
        canvas: &mut crate::canvas::Canvas<'_>,
        text: &str,
        (left_x, right_x, y): (f64, f64, f64),
        scale: f64,
    ) -> crate::Result<()> {
        let font_scale = canvas.font.scale();
        let base_adv = {
            let label = canvas.font.label(text, 10.0)?;
            let adv = label.advance / font_scale;
            if adv <= 90.0 {
                return canvas.target.draw_label_scaled(
                    label,
                    (left_x + adv * 0.5 * scale, y),
                    (scale, [255; 3]),
                );
            }
            adv
        };
        Self::draw_fitted_greeting(canvas, text, (right_x, y, right_x), (base_adv, scale))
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
