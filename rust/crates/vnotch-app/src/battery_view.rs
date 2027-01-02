//! `BatteryGlyph`, percent label and linked-device indicator from MainWindow.xaml.
use crate::battery::{Mark, Pose};
use crate::canvas::{Canvas, Color, Target, WHITE, pixel_bound, tint};
use crate::text::Font;
use image::{GrayImage, Luma};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_digits_roll_through_intermediate_values_and_wrap_at_ten() {
        assert_eq!(reel_value(1, 7, 1, 0.5), 4.0);
        assert_eq!(reel_value(9, 0, 1, 0.5), 9.5);
        assert_eq!(reel_value(0, 9, -1, 0.5), -0.5);
    }
}

fn reel_value(old: u8, new: u8, trend: i32, progress: f64) -> f64 {
    let from = f64::from(old);
    let to = vnotch_core::foundation::numberflow::number_flow_destination(
        from,
        i32::from(new),
        trend,
        10,
    );
    crate::motion::mix(from, to, progress)
}

struct BatteryAtlas {
    ink: GrayImage,
    mask: GrayImage,
}

static BATTERY_ATLAS: std::sync::OnceLock<BatteryAtlas> = std::sync::OnceLock::new();

fn battery_atlas() -> crate::Result<&'static BatteryAtlas> {
    if let Some(atlas) = BATTERY_ATLAS.get() {
        return Ok(atlas);
    }
    let data = image::load_from_memory(include_bytes!("battery-icons.png"))?.into_rgba8();
    let mask = GrayImage::from_fn(240, 80, |x, y| Luma([data.get_pixel(x, y)[3]]));
    let ink = GrayImage::from_fn(240, 80, |x, y| {
        let pixel = data.get_pixel(x, y);
        Luma([crate::render::byte(
            f64::from(pixel[0]) * f64::from(pixel[3]) / 255.0,
        )])
    });
    Ok(BATTERY_ATLAS.get_or_init(|| BatteryAtlas { ink, mask }))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    BATTERY_ATLAS.get().is_some()
}

pub struct Glyphs;

impl Glyphs {
    #[allow(
        clippy::unnecessary_wraps,
        reason = "Preserves fallible loader signature while deferring PNG decode to first paint"
    )]
    pub fn load() -> crate::Result<Self> {
        Ok(Self)
    }

    #[allow(
        clippy::unused_self,
        reason = "Preserves Glyphs::draw(&self, ...) method signature while atlas lives in OnceLock"
    )]
    pub fn draw(&self, target: Target<'_>, font: &mut Font, pose: Pose) -> crate::Result<()> {
        let mut canvas = Canvas { target, font };
        let cx = -1.5;
        if pose.fill > 0.0 {
            canvas.fill(
                [-11.0, -4.5, 19.0 * pose.fill, 9.0],
                1.75 * pose.fill,
                WHITE,
            );
        }
        if pose.mark == Mark::Unknown {
            canvas.fill([cx - 3.0, -0.7, 6.0, 1.4], 0.7, WHITE);
        }
        if pose.mark == Mark::Plug {
            Self::symbol(&mut canvas, 1, 1.0)?;
        }
        if pose.bolt > 0.0 {
            let alpha = canvas.target.opacity;
            canvas.target.opacity *= pose.bolt;
            Self::symbol(&mut canvas, 0, 0.95 + 0.05 * pose.bolt)?;
            canvas.target.opacity = alpha;
        }
        Self::labels(&mut canvas, pose)
    }

    fn draw_rolling_digit(
        canvas: &mut Canvas<'_>,
        (old_ch, new_ch): (Option<char>, char),
        (cx, progress, trend): (f64, f64, i32),
        ink: Color,
    ) -> crate::Result<()> {
        let mut buf = [0_u8; 4];
        if old_ch == Some(new_ch) {
            return canvas.label(new_ch.encode_utf8(&mut buf), (cx, 0.5), (12.0, ink));
        }
        let saved_clip = canvas.target.clip;
        let saved_opacity = canvas.target.opacity;
        let scale = canvas.target.scale;
        let oy = canvas.target.origin.1;
        canvas.target.clip.top = saved_clip
            .top
            .max(pixel_bound(((oy - 7.5) * scale).floor()));
        canvas.target.clip.bottom = saved_clip
            .bottom
            .min(pixel_bound(((oy + 8.5) * scale).ceil()));
        if let Some(prev) = old_ch {
            // These two labels are formatted from whole percentages. The '%' slot is fixed.
            let digit = |ch: char| u8::try_from(ch).unwrap_or(b'0').saturating_sub(b'0');
            let value = reel_value(digit(prev), digit(new_ch), trend, progress);
            let first = vnotch_core::platform::round_to_i32_ties_even(value.floor());
            for row in first..=first + 1 {
                let offset = f64::from(row) - value;
                let ch = char::from(b'0' + u8::try_from(row.rem_euclid(10)).unwrap_or(0));
                canvas.target.opacity = saved_opacity * (1.0 - offset.abs() * 0.65);
                canvas.label(
                    ch.encode_utf8(&mut buf),
                    (cx, 0.5 + offset * 12.0 * 1.12),
                    (12.0, ink),
                )?;
            }
        } else {
            canvas.target.opacity = saved_opacity * progress;
            canvas.label(new_ch.encode_utf8(&mut buf), (cx, 0.5), (12.0, ink))?;
        }
        canvas.target.opacity = saved_opacity;
        canvas.target.clip = saved_clip;
        Ok(())
    }

    fn draw_rolling_label(
        canvas: &mut Canvas<'_>,
        (prev, curr): (i32, i32),
        progress: f64,
        ink: Color,
    ) -> crate::Result<()> {
        let old_text = format!("{prev}%");
        let new_text = format!("{curr}%");
        let total = canvas.font.label(&new_text, 12.0)?.advance / canvas.target.scale;
        let old_chars: Vec<char> = old_text.chars().collect();
        let new_chars: Vec<char> = new_text.chars().collect();
        let trend = if curr > prev { 1 } else { -1 };
        let mut cursor = -17.0 - total;
        let len_new = new_chars.len();
        let len_old = old_chars.len();
        for (idx, &ch) in new_chars.iter().enumerate() {
            let mut buf = [0_u8; 4];
            let adv =
                canvas.font.label(ch.encode_utf8(&mut buf), 12.0)?.advance / canvas.target.scale;
            let from_right = len_new - 1 - idx;
            let old_ch = len_old
                .checked_sub(from_right + 1)
                .and_then(|oi| old_chars.get(oi).copied());
            Self::draw_rolling_digit(
                canvas,
                (old_ch, ch),
                (cursor + adv * 0.5, progress, trend),
                ink,
            )?;
            cursor += adv;
        }
        Ok(())
    }

    fn labels(canvas: &mut Canvas<'_>, pose: Pose) -> crate::Result<()> {
        if let Some(percent) = pose.label {
            let ink = tint(WHITE, [255, 59, 48], pose.low_blend);
            if let Some(prev) = pose.prev_label
                && pose.roll < 1.0
                && percent >= 0
                && prev >= 0
            {
                Self::draw_rolling_label(canvas, (prev, percent), pose.roll, ink)?;
            } else {
                let label = if percent < 0 {
                    "—".into()
                } else {
                    format!("{percent}%")
                };
                let width = canvas.font.label(&label, 12.0)?.advance / canvas.target.scale;
                canvas.label(&label, (-17.0 - width / 2.0, 0.5), (12.0, ink))?;
            }
        }
        if pose.linked {
            let atlas = battery_atlas()?;
            canvas.icon(
                (&atlas.ink, 2),
                (-13.0 - pose.extra() + 6.75, 0.0),
                (1.0, 0.0, WHITE),
            );
        }
        Ok(())
    }

    fn symbol(canvas: &mut Canvas<'_>, index: u32, scale: f64) -> crate::Result<()> {
        let atlas = battery_atlas()?;
        canvas.morph_icon(1.0, (&atlas.mask, index), (-1.5, 0.0), (scale, 0.0, [0; 3]));
        canvas.morph_icon(1.0, (&atlas.ink, index), (-1.5, 0.0), (scale, 0.0, WHITE));
        Ok(())
    }
}
