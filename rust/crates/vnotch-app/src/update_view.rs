//! UpdateDownloadWindow.xaml. Keep the shadow and invariant title out of the timer path.
use crate::Result;
use crate::dialogs::{Panel, canvas, pixels};
use crate::text::{Font, Weight};
use image::RgbaImage;
use vnotch_core::i18n::LocaleService;

const GREEN: [u8; 3] = [48, 209, 88];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_text_uses_the_reported_value_while_the_bar_catches_up() {
        assert_eq!(percent_text(Some(42.5)), "43%");
        assert_eq!(percent_text(Some(-1.0)), "0%");
        assert_eq!(percent_text(Some(115.0)), "100%");
        assert_eq!(percent_text(Some(f64::NAN)), "...");
        assert_eq!(percent_text(None), "...");
    }
}

fn percent_text(value: Option<f64>) -> String {
    match value {
        Some(p) if p.is_finite() => format!("{:.0}%", p.clamp(0.0, 100.0).round()),
        _ => "...".into(),
    }
}

pub struct ProgressView {
    pub image: RgbaImage,
    base: RgbaImage,
    regular: Font,
    semibold: Font,
    scale: f64,
}

impl ProgressView {
    pub fn new(dpi: u32, loc: &LocaleService) -> Result<Self> {
        Self::with_title(dpi, &loc.get("update.installingTitle"))
    }

    pub(crate) fn with_title(dpi: u32, title: &str) -> Result<Self> {
        let scale = f64::from(dpi) / 96.0;
        let mut base = Panel {
            size: (400.0, 140.0),
            margin: 20.0,
            radius: 14.0,
            background: [5, 240],
            border: 38,
            shadow: (22.0, 0.0, 0.58),
        }
        .draw(scale)?;
        let mut semibold = Font::animated(dpi, Weight::Semibold)?;
        let mut c = canvas(&mut base, &mut semibold, scale);
        c.fill([37.0, 41.055, 8.0, 8.0], 4.0, GREEN);
        c.menu_text(title, (53.0, 45.055, 310.0), (13.5, [229; 3]))?;
        Ok(Self {
            image: base.clone(),
            base,
            regular: Font::animated(dpi, Weight::Regular)?,
            semibold,
            scale,
        })
    }

    fn smooth_edges(&mut self, track: f64, (top, bottom): (f64, f64)) {
        let scale = self.scale;
        for (edge, coverage) in [(top, 1.0 - top.fract()), (bottom, bottom.fract())] {
            let y = pixels(edge.floor(), 1.0);
            for x in pixels(37.0, scale)..pixels(37.0 + track, scale) {
                let p = self.image.get_pixel_mut(x, y);
                for channel in &mut p.0[..3] {
                    *channel = crate::render::byte(5.0 + (f64::from(*channel) - 5.0) * coverage);
                }
            }
        }
    }

    fn draw_bar(
        c: &mut crate::canvas::Canvas<'_>,
        track: f64,
        percent: Option<f64>,
        (elapsed, reduced): (f64, bool),
    ) {
        c.fill([37.0, 91.695, track, 8.0], 4.0, [26; 3]);
        if let Some(value) = percent {
            c.fill([37.0, 91.695, track * value / 100.0, 8.0], 4.0, GREEN);
        } else if reduced {
            c.target.opacity = 0.9;
            c.fill([37.0 + track * 0.3, 91.695, track * 0.4, 8.0], 4.0, GREEN);
        } else {
            let scale = c.target.scale;
            c.target.clip.left = pixels(37.0, scale);
            c.target.clip.right = pixels(37.0 + track, scale);
            c.target.opacity = 0.9;
            let t = (elapsed / 1.15).rem_euclid(1.0);
            let ease = if t < 0.5 {
                4.0 * t.powi(3)
            } else {
                1.0 - 4.0 * (1.0 - t).powi(3)
            };
            c.fill([-63.0 + 440.0 * ease, 91.695, 96.0, 8.0], 4.0, GREEN);
        }
    }

    #[cfg(test)]
    pub fn draw(&mut self, status: &str, percent: Option<f64>, elapsed: f64) -> Result<()> {
        self.draw_with_motion(status, percent, (elapsed, false))
    }

    #[cfg(test)]
    pub fn draw_with_motion(
        &mut self,
        status: &str,
        percent: Option<f64>,
        (elapsed, reduced): (f64, bool),
    ) -> Result<()> {
        self.draw_progress(status, (percent, percent), (elapsed, reduced))
    }

    pub fn draw_progress(
        &mut self,
        status: &str,
        (shown, reported): (Option<f64>, Option<f64>),
        (elapsed, reduced): (f64, bool),
    ) -> Result<()> {
        let scale = self.scale;
        self.image.as_mut().copy_from_slice(self.base.as_raw());
        let mut c = canvas(&mut self.image, &mut self.regular, scale);
        c.menu_text(status, (37.0, 71.971, 326.0), (11.5, [205; 3]))?;
        let percent = shown.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 100.0));
        let label = percent_text(reported);
        let width = self.semibold.label(&label, 11.5)?.advance / scale;
        let track = 316.0 - width;
        c.with_font(&mut self.semibold).menu_text(
            &label,
            (363.0 - width, 95.695, width + 0.01),
            (11.5, [230; 3]),
        )?;
        // The indicator and its track share a fractional ClipToBounds viewport.
        let top = 91.695 * scale;
        let bottom = 99.695 * scale;
        Self::draw_bar(&mut c, track, percent, (elapsed, reduced));
        self.smooth_edges(track, (top, bottom));
        Ok(())
    }
}
