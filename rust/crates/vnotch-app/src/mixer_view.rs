//! AudioMixerView.xaml.cs creates its rows in code. These use the same
//! column widths and centers, independent of the current shell width.
use super::Result;
use super::canvas::{Canvas, Color, Target, WHITE};
use super::clock::ClockCanvas;
use super::mixer::{
    HEADER, MENU_ITEM, Menu, Mixer, ROW_HEIGHT, Row, SLIDER_LEFT, SLIDER_WIDTH, SYSTEM_TOP, THUMB,
};
use super::motion::{blend_rgb, exponential, progress};
use super::text::Font;
use image::GrayImage;

const MUTED: Color = [140; 3];
const TRACK: Color = [77; 3];

pub(crate) fn shimmer_alpha(x_norm: f64, now: f64) -> f64 {
    let phase = (now.max(0.0) / 1600.0).rem_euclid(1.0);
    let center = -0.20 + 1.50 * phase;
    let glow = (1.0 - (x_norm - center).abs() / 0.25).clamp(0.0, 1.0);
    (105.0 + 140.0 * glow) / 255.0
}

struct Labels {
    system: String,
    applications: String,
    volume: String,
    device: String,
    redirect: String,
    none: String,
    input: String,
    output: String,
    microphone: String,
    speakers: String,
    loading: String,
}

static MIXER_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

fn mixer_icons() -> Result<&'static GrayImage> {
    if let Some(icons) = MIXER_ICONS.get() {
        return Ok(icons);
    }
    let rgba = image::load_from_memory(include_bytes!("mixer-icons.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        image::Luma([rgba.get_pixel(x, y)[3]])
    });
    Ok(MIXER_ICONS.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    MIXER_ICONS.get().is_some()
}

pub struct MixerView {
    labels: Labels,
    font: Font,
    strips: [StripBackup; 2],
}

impl MixerView {
    pub fn new(dpi: u32, locale: &vnotch_core::i18n::LocaleService) -> Result<Self> {
        Ok(Self {
            labels: Labels {
                system: locale.get("audio.system"),
                applications: locale.get("audio.applications"),
                volume: locale.get("audio.volume"),
                device: locale.get("audio.device"),
                redirect: locale.get("audio.redirectTo"),
                none: locale.get("audio.noRedirect"),
                input: locale.get("audio.input"),
                output: locale.get("audio.output"),
                microphone: locale.get("audio.microphone"),
                speakers: locale.get("audio.speakers"),
                loading: locale.get("audio.loading"),
            },
            font: Font::new(dpi)?,
            strips: [StripBackup::default(), StripBackup::default()],
        })
    }

    pub fn draw(&mut self, target: Target<'_>, mixer: &Mixer, now: f64) -> Result<()> {
        let mut panel = Panel {
            canvas: Canvas {
                target,
                font: &mut self.font,
            },
            labels: &self.labels,
            icons: mixer_icons()?,
            strips: &mut self.strips,
            mixer,
            now,
        };
        let elapsed = mixer.loaded.map_or(0.0, |start| now - start);
        let alpha = panel.canvas.target.opacity;
        if elapsed < 180.0 {
            panel.loading(progress(elapsed, 180.0).powi(3))?;
        }
        if elapsed > 55.0 {
            let root = exponential(progress(elapsed - 55.0, 360.0), 5.0);
            let origin = panel.canvas.target.origin;
            let clip = panel.canvas.target.clip;
            panel.canvas.target.opacity = alpha * root;
            panel.canvas.target.origin.1 += 10.0 * (1.0 - root);
            panel.contents()?;
            panel.canvas.target.origin = origin;
            panel.canvas.target.clip = clip;
            panel.canvas.target.opacity = alpha;
            if let Some(menu) = mixer.menu.or(mixer.closing_menu) {
                panel.menu(menu)?;
            }
        }
        Ok(())
    }
}

struct Panel<'a> {
    canvas: Canvas<'a>,
    labels: &'a Labels,
    icons: &'a GrayImage,
    strips: &'a mut [StripBackup; 2],
    mixer: &'a Mixer,
    now: f64,
}

impl Panel<'_> {
    fn loading(&mut self, fade: f64) -> Result<()> {
        let y = self.mixer.height(self.now) / 2.0 + 1.0 - 6.0 * fade;
        self.canvas.target.opacity *= 1.0 - fade;
        self.canvas
            .fill([342.0, y - 18.0, 36.0, 36.0], 18.0, [24; 3]);
        self.canvas
            .fill([343.0, y - 17.0, 34.0, 34.0], 17.0, [18; 3]);
        self.canvas
            .icon((self.icons, 3), (360.0, y), (1.2, 0.0, MUTED));
        if self.mixer.reduced {
            return self
                .canvas
                .label(&self.labels.loading, (360.0, y + 35.0), (12.0, MUTED));
        }
        self.shimmer_label(&self.labels.loading, (360.0, y + 35.0), 12.0)
    }

    fn shimmer_label(&mut self, text: &str, (cx, cy): (f64, f64), size: f32) -> Result<()> {
        let label = self.canvas.font.label(text, size)?;
        if label.width == 0 {
            return Ok(());
        }
        let target = &mut self.canvas.target;
        let left = vnotch_core::platform::round_to_i32_ties_even(
            (target.origin.0 + cx) * target.scale + label.left - label.advance * 0.5,
        );
        let top = vnotch_core::platform::round_to_i32_ties_even(
            (target.origin.1 + cy) * target.scale + label.top,
        );
        let span = f64::from(u32::try_from(label.width.max(1))?);
        for (row, pixels) in label.alpha.chunks_exact(label.width).enumerate() {
            let Ok(py) = u32::try_from(top + i32::try_from(row)?) else {
                continue;
            };
            for (col, &cov) in pixels.iter().enumerate() {
                if cov == 0 {
                    continue;
                }
                let Ok(px) = u32::try_from(left + i32::try_from(col)?) else {
                    continue;
                };
                let x_norm = f64::from(u32::try_from(col)?) / span;
                let strength = shimmer_alpha(x_norm, self.now) * f64::from(cov) / 255.0;
                target.blend((px, py), WHITE, strength);
            }
        }
        Ok(())
    }

    fn contents(&mut self) -> Result<()> {
        let mixer = self.mixer;
        let system = mixer.system.amount(self.now);
        let apps = mixer.apps.amount(self.now);
        let top = mixer.apps_top(self.now) - mixer.scroll;
        let view_bottom = mixer.height(self.now) - 26.0;
        self.clip_y(SYSTEM_TOP, view_bottom);
        let viewport = self.canvas.target.clip;
        let fades = mixer.scroll_fades(self.now);
        let band = ((view_bottom - SYSTEM_TOP) * 0.06).max(0.0);
        capture_fade_strips(&self.canvas.target, self.strips, fades, (view_bottom, band));
        let alpha = self.canvas.target.opacity;
        for (index, y, amount, is_system) in [
            (0, SYSTEM_TOP - mixer.scroll, system, true),
            (mixer.apps_header_index(), top, apps, false),
        ] {
            let reveal = mixer.reveal(index, self.now);
            self.canvas.target.opacity = alpha * reveal;
            self.header(y + 10.0 * (1.0 - reveal), amount, is_system)?;
        }
        self.canvas.target.opacity = alpha;
        self.draw_rows((system, apps, top), viewport)?;
        self.canvas.target.clip = viewport;
        apply_fade_strips(&mut self.canvas.target, self.strips, fades);
        Ok(())
    }

    fn draw_rows(
        &mut self,
        (system, apps, top): (f64, f64, f64),
        clip: super::clock::Clip,
    ) -> Result<()> {
        let mixer = self.mixer;
        let alpha = self.canvas.target.opacity;
        for (index, (row, center)) in mixer.rows(self.now).enumerate() {
            if center < SYSTEM_TOP - ROW_HEIGHT || center > mixer.height(self.now) {
                continue;
            }
            self.canvas.target.clip = clip;
            let amount = if matches!(row, Row::App(_)) {
                let count = f64::from(u32::try_from(mixer.snapshot.sessions.len())?);
                self.clip_y(top + HEADER, top + HEADER + apps * count * ROW_HEIGHT);
                apps
            } else {
                self.clip_y(SYSTEM_TOP - mixer.scroll + HEADER, top - 14.0);
                system
            };
            if amount <= 0.0 {
                continue;
            }
            let order = match row {
                Row::Output | Row::Input => index + 1,
                Row::App(_) => mixer.apps_header_index() + index - 1,
            };
            let reveal = mixer.reveal(order, self.now);
            self.canvas.target.opacity = alpha * amount * reveal;
            let y = center + 10.0 * (1.0 - reveal);
            self.name(row, y, index)?;
            self.slider(row, y)?;
            self.device(row, y)?;
        }
        Ok(())
    }

    #[allow(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "Saturating pixel bounds intersect the existing clip"
    )]
    fn clip_y(&mut self, top: f64, bottom: f64) {
        let target = &mut self.canvas.target;
        let pixel = |y: f64| ((target.origin.1 + y) * target.scale).round() as u32;
        target.clip.top = target.clip.top.max(pixel(top));
        target.clip.bottom = target.clip.bottom.min(pixel(bottom));
    }

    fn header(&mut self, top: f64, amount: f64, system: bool) -> Result<()> {
        let title = if system {
            &self.labels.system
        } else {
            &self.labels.applications
        };
        let right = if system {
            &self.labels.device
        } else {
            &self.labels.redirect
        };
        let y = top + 8.95;
        let angle = (amount - 1.0) * std::f64::consts::FRAC_PI_2;
        let (hover, button) = self.mixer.header_feedback(system, self.now);
        let chevron_ink = blend_rgb([138; 3], [220; 3], hover);
        self.canvas.morph_icon(
            1.0,
            (self.icons, 6),
            button.point((23.0, y)),
            (button.scale, angle, chevron_ink),
        );
        self.canvas.left(
            title,
            (35.0 + button.offset.0, y + button.offset.1, 180.0),
            (15.0, WHITE),
        )?;
        let alpha = self.canvas.target.opacity;
        self.canvas.target.opacity *= amount;
        let header_ink = if self.mixer.is_liquid_glass() {
            WHITE
        } else {
            MUTED
        };
        if system {
            self.canvas
                .label(&self.labels.volume, (326.5, y), (12.0, header_ink))?;
        }
        self.canvas.label(right, (591.0, y), (12.0, header_ink))?;
        self.canvas.target.opacity = alpha;
        Ok(())
    }

    fn name(&mut self, row: Row, y: f64, index: usize) -> Result<()> {
        if matches!(row, Row::App(_)) {
            let session = &self.mixer.snapshot.sessions[index - 2];
            if let Some((bitmap, fade)) = self.mixer.app_icon(session, self.now) {
                crate::shell_icon_cache::draw_icon_rgba(
                    &mut self.canvas.target,
                    bitmap,
                    [18.0, y - 10.0, 20.0, 20.0],
                    fade,
                );
            } else {
                self.canvas
                    .icon((self.icons, 2), (28.0, y), (1.0, 0.0, WHITE));
            }
            return self
                .canvas
                .left(&session.display_name, (45.0, y, 130.0), (13.5, WHITE));
        }
        let (icon, name) = match row {
            Row::Output => (0, &self.labels.output),
            _ => (1, &self.labels.input),
        };
        self.canvas
            .icon((self.icons, icon), (27.0, y), (1.0, 0.0, WHITE));
        self.canvas.left(name, (45.0, y, 130.0), (13.5, WHITE))
    }

    fn mute_button(&mut self, row: Row, y: f64) {
        let (hover, button, morph) = self.mixer.mute_feedback(row, self.now);
        let (x, y) = button.point((222.0, y));
        let scale = button.scale;
        let base = blend_rgb(MUTED, WHITE, hover);
        let ink = blend_rgb(base, [235, 95, 85], morph);
        self.canvas
            .morph_icon(1.0, (self.icons, 3), (x, y), (scale, 0.0, ink));
        if morph > 0.01 {
            let mut pen = ClockCanvas {
                image: self.canvas.target.image,
                clip: self.canvas.target.clip,
                center: (
                    (self.canvas.target.origin.0 + x) * self.canvas.target.scale,
                    (self.canvas.target.origin.1 + y) * self.canvas.target.scale,
                ),
                scale: self.canvas.target.scale * scale,
                opacity: self.canvas.target.opacity * morph,
            };
            let reach = 5.5 * morph;
            pen.stroke_over((-reach, -reach), (reach, reach), (1.8, [235, 95, 85]));
        }
    }

    fn slider_percent(&mut self, value: f64, y: f64) -> Result<()> {
        let percent = format!("{}%", (value * 100.0).round_ties_even());
        let half =
            self.canvas.font.label(&percent, 12.5)?.advance / (2.0 * self.canvas.target.scale);
        let pct_ink = if self.mixer.is_liquid_glass() {
            WHITE
        } else {
            MUTED
        };
        self.canvas
            .label(&percent, (484.0 - half, y), (12.5, pct_ink))
    }

    fn slider(&mut self, row: Row, y: f64) -> Result<()> {
        let value = f64::from(self.mixer.level(row));
        let fill = THUMB / 2.0 + (SLIDER_WIDTH - THUMB) * value;
        let hover = self.mixer.highlight(row, self.now);
        let held = self.mixer.is_held(row);
        let (sx, sy, anchor) = self.mixer.overscroll(row, self.now);
        let radius = (2.0 + 1.5 * hover) * sy;
        let thumb = THUMB * 0.5 * (1.0 + if held { 0.22 } else { 0.18 * hover });
        let pivot = SLIDER_LEFT + SLIDER_WIDTH * anchor;
        let left = pivot + (SLIDER_LEFT - pivot) * sx;
        let width = SLIDER_WIDTH * sx;
        let fill_w = fill * sx;
        self.mute_button(row, y);
        self.canvas.neutral_fill(
            [left, y - radius, width, radius * 2.0],
            radius,
            (TRACK[0], self.mixer.is_liquid_glass()),
        );
        let accent = self.mixer.accent_color();
        self.canvas
            .fill([left, y - radius, fill_w, radius * 2.0], radius, accent);
        self.thumb_glow(held, (left + fill_w, y), thumb);
        self.canvas.fill(
            crate::dialogs::scaled_rect(
                [left + fill_w - THUMB * 0.5, y - THUMB * 0.5, THUMB, THUMB],
                2.0 * thumb / THUMB,
            ),
            thumb,
            WHITE,
        );
        self.slider_percent(value, y)
    }

    fn thumb_glow(&mut self, held: bool, (cx, cy): (f64, f64), thumb: f64) {
        if !held {
            return;
        }
        let mut glow = ClockCanvas {
            image: self.canvas.target.image,
            clip: self.canvas.target.clip,
            center: (
                (self.canvas.target.origin.0 + cx) * self.canvas.target.scale,
                (self.canvas.target.origin.1 + cy) * self.canvas.target.scale,
            ),
            scale: self.canvas.target.scale,
            opacity: self.canvas.target.opacity * 0.28,
        };
        glow.fill_circle_glow((0.0, 0.0), (thumb, thumb + 7.5), WHITE);
    }

    fn device(&mut self, row: Row, y: f64) -> Result<()> {
        let choices = self.mixer.devices(row);
        let (hover, button, chevron_angle) = self.mixer.device_feedback(row, self.now);
        let press_scale = button.scale;
        let bounds = button.rect([488.0, y - 14.0, 200.0, 28.0]);
        let (dx, dy) = button.offset;
        let y = y + dy;
        let border = blend_rgb([38; 3], [64; 3], hover);
        if self.mixer.is_liquid_glass() {
            self.canvas
                .neutral_fill(bounds, button.radius(6.), (border[0], true));
        } else {
            self.canvas.glass_outline(bounds, button.radius(6.), border);
        }
        let (icon, fallback) = match row {
            Row::Output => (0, &self.labels.speakers),
            Row::Input => (1, &self.labels.microphone),
            Row::App(_) => (4, &self.labels.none),
        };
        let text = choices
            .iter()
            .find(|d| d.is_default)
            .map_or(fallback, |d| &d.friendly_name);
        let scale = if icon == 4 { 1.0 } else { 13.0 / 16.0 };
        self.canvas.morph_icon(
            scale,
            (self.icons, icon),
            (588.0 + dx - 84.5 * bounds[2] / 200.0, y),
            (press_scale, 0.0, MUTED),
        );
        let (color, width) = if choices.is_empty() {
            (MUTED, 165.0)
        } else {
            let ink = blend_rgb(MUTED, WHITE, hover);
            self.canvas.morph_icon(
                1.0,
                (self.icons, 5),
                (588.0 + dx + 89.0 * bounds[2] / 200.0, y),
                (press_scale, chevron_angle, ink),
            );
            (WHITE, 151.0)
        };
        self.canvas.left(
            text,
            (588.0 + dx - 72.0 * press_scale, y, width * press_scale),
            (12.0, color),
        )
    }

    fn menu_background(&mut self, top: f64, height: f64) -> Result<()> {
        if self.mixer.is_liquid_glass() {
            crate::glass::inline_menu(&mut self.canvas.target, [488., top, 200., height], 9.)?;
        } else {
            self.canvas.fill([488.0, top, 200.0, height], 9.0, [60; 3]);
            self.canvas
                .fill([489.0, top + 1.0, 198.0, height - 2.0], 8.0, [28; 3]);
        }
        Ok(())
    }

    fn menu(&mut self, menu: Menu) -> Result<()> {
        let top = menu.top(self.now);
        self.canvas.target.opacity *= menu.fade(self.now);
        let glass = self.mixer.is_liquid_glass();
        let height = menu.visible_height(self.now);
        self.menu_background(top, height)?;
        self.clip_y(top + 5.0, top + height - 5.0);
        if let Some(hy) = self.mixer.menu_highlight_y(self.now) {
            self.canvas.neutral_fill(
                [493.0, hy - MENU_ITEM / 2.0, 190.0, MENU_ITEM],
                5.0,
                (54, glass),
            );
        }
        for (index, device) in self.mixer.devices(menu.row).iter().enumerate() {
            let y = top + 5.0 + (f64::from(u32::try_from(index)?) + 0.5) * MENU_ITEM - menu.offset;
            if y < top - 15.0 || y > top + menu.height + 15.0 {
                continue;
            }
            if device.is_default {
                self.canvas.neutral_fill(
                    [493.0, y - MENU_ITEM / 2.0, 190.0, MENU_ITEM],
                    5.0,
                    (54, glass),
                );
                self.canvas.label("✓", (506.0, y), (12.0, WHITE))?;
            }
            self.canvas
                .left(&device.friendly_name, (518.0, y, 156.0), (12.0, WHITE))?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct StripBackup {
    x0: u32,
    x1: u32,
    y0: u32,
    y1: u32,
    pixels: Vec<u8>,
}

fn capture_strip(target: &Target<'_>, (from_y, to_y): (f64, f64), out: &mut StripBackup) {
    out.pixels.clear();
    out.x0 = target.clip.left;
    out.x1 = target.clip.right.min(target.image.width());
    out.y0 = super::canvas::pixel_bound(((target.origin.1 + from_y) * target.scale).floor())
        .max(target.clip.top);
    out.y1 = super::canvas::pixel_bound(((target.origin.1 + to_y) * target.scale).ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    if out.x0 < out.x1 && out.y0 < out.y1 {
        let stride = target.image.width() as usize * 4;
        let row_bytes = (out.x1 - out.x0) as usize * 4;
        let needed = row_bytes * (out.y1 - out.y0) as usize;
        if out.pixels.capacity() < needed {
            out.pixels.reserve(needed);
        }
        for row in out.y0..out.y1 {
            let start = row as usize * stride + out.x0 as usize * 4;
            out.pixels
                .extend_from_slice(&target.image.as_raw()[start..start + row_bytes]);
        }
    }
}

fn capture_fade_strips(
    target: &Target<'_>,
    strips: &mut [StripBackup; 2],
    (top_fade, bottom_fade): (f64, f64),
    (view_bottom, band): (f64, f64),
) {
    if top_fade > 0.001 && band > 0.0 {
        capture_strip(target, (SYSTEM_TOP, SYSTEM_TOP + band), &mut strips[0]);
    } else {
        strips[0].pixels.clear();
    }
    if bottom_fade > 0.001 && band > 0.0 {
        capture_strip(target, (view_bottom - band, view_bottom), &mut strips[1]);
    } else {
        strips[1].pixels.clear();
    }
}

fn apply_fade_strips(
    target: &mut Target<'_>,
    strips: &[StripBackup; 2],
    (top_fade, bottom_fade): (f64, f64),
) {
    apply_scroll_fade(target, &strips[0], top_fade, true);
    apply_scroll_fade(target, &strips[1], bottom_fade, false);
}

fn apply_scroll_fade(target: &mut Target<'_>, strip: &StripBackup, strength: f64, from_top: bool) {
    if strip.pixels.is_empty() || strength <= 0.001 {
        return;
    }
    let rows = (strip.y1 - strip.y0).max(1);
    let stride = target.image.width() as usize * 4;
    let row_bytes = (strip.x1 - strip.x0) as usize * 4;
    let raw = target.image.as_mut();
    for (i, bg) in (strip.y0..strip.y1).zip(strip.pixels.chunks_exact(row_bytes)) {
        let t = (f64::from(i - strip.y0) + 0.5) / f64::from(rows);
        let edge = if from_top { t } else { 1.0 - t };
        let keep = (1.0 - strength * (1.0 - edge)).clamp(0.0, 1.0);
        let start = i as usize * stride + strip.x0 as usize * 4;
        for (dst, &old) in raw[start..start + row_bytes].iter_mut().zip(bg) {
            let base = f64::from(old);
            *dst = super::render::byte(base + (f64::from(*dst) - base) * keep);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_device_menu_preserves_backdrop_color() -> Result<()> {
        let mut mixer = Mixer::default();
        mixer.configure(&vnotch_core::settings::NotchSettings {
            notch_style: "liquidglass".into(),
            ..Default::default()
        });
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut view = MixerView::new(96, &locale)?;
        let mut image = image::RgbaImage::from_pixel(720, 100, image::Rgba([20, 120, 220, 255]));
        let target = Target {
            clip: crate::clock::Clip {
                left: 0,
                top: 0,
                right: 720,
                bottom: 100,
            },
            image: &mut image,
            origin: (0., 0.),
            scale: 1.,
            opacity: 1.,
        };
        Panel {
            canvas: Canvas {
                target,
                font: &mut view.font,
            },
            labels: &view.labels,
            icons: mixer_icons()?,
            strips: &mut view.strips,
            mixer: &mixer,
            now: 0.,
        }
        .menu_background(10., 80.)?;
        let [r, _, b, _] = image.get_pixel(580, 50).0;
        assert!(b.saturating_sub(r) > 140);
        Ok(())
    }

    #[test]
    fn redirect_preserves_backdrop_during_and_after_transition() -> Result<()> {
        let mut mixer = Mixer::default();
        mixer.update(crate::compare::sample_mixer(), -1000.0);
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut view = MixerView::new(96, &locale)?;
        let backdrop = image::Rgba([40, 60, 80, 255]);
        for opacity in [0.5, 1.0] {
            let mut image = image::RgbaImage::from_pixel(720, 380, backdrop);
            let target = Target {
                clip: super::super::clock::Clip {
                    left: 0,
                    top: 0,
                    right: 720,
                    bottom: 380,
                },
                image: &mut image,
                origin: (0.0, 0.0),
                scale: 1.0,
                opacity,
            };
            view.draw(target, &mixer, 500.0)?;
            for y in [85, 127, 207] {
                assert_ne!(*image.get_pixel(488, y), backdrop);
                assert_eq!(*image.get_pixel(493, y), backdrop);
            }
        }
        Ok(())
    }

    #[test]
    fn scroll_fade_strips_preserve_backdrop_near_clipped_edges() {
        let mut image = image::RgbaImage::from_pixel(20, 40, image::Rgba([10, 20, 30, 255]));
        let mut target = Target {
            clip: super::super::clock::Clip {
                left: 0,
                top: 0,
                right: 20,
                bottom: 40,
            },
            image: &mut image,
            origin: (0.0, 0.0),
            scale: 1.0,
            opacity: 1.0,
        };
        let mut top = StripBackup::default();
        let mut bottom = StripBackup::default();
        capture_strip(&target, (0.0, 10.0), &mut top);
        capture_strip(&target, (30.0, 40.0), &mut bottom);
        let top_cap = top.pixels.capacity();
        capture_strip(&target, (0.0, 10.0), &mut top);
        assert_eq!(top.pixels.capacity(), top_cap);
        for p in target.image.pixels_mut() {
            *p = image::Rgba([250, 250, 250, 255]);
        }
        apply_scroll_fade(&mut target, &top, 1.0, true);
        apply_scroll_fade(&mut target, &bottom, 1.0, false);
        assert!(target.image.get_pixel(5, 0)[0] < 40);
        assert!(target.image.get_pixel(5, 9)[0] > 200);
        assert!(target.image.get_pixel(5, 20)[0] == 250);
        assert!(target.image.get_pixel(5, 30)[0] > 200);
        assert!(target.image.get_pixel(5, 39)[0] < 40);
    }

    fn roi_color_stats(image: &image::RgbaImage, y_center: u32) -> (bool, bool) {
        let mut lit = false;
        let mut colored = false;
        for row in y_center.saturating_sub(10)..(y_center + 10).min(image.height()) {
            for col in 18..38 {
                let p = image.get_pixel(col, row).0;
                lit |= p[0] > 16 || p[1] > 16 || p[2] > 16;
                colored |= p[0] != p[1] || p[1] != p[2];
            }
        }
        (lit, colored)
    }

    #[test]
    fn explorer_app_session_renders_color_icon_while_empty_path_keeps_monochrome_glyph()
    -> Result<()> {
        let mut snap = crate::compare::sample_mixer();
        snap.sessions[0].exe_path = Some(r"C:\Windows\explorer.exe".into());
        let icon = crate::shell_icon_cache::extract_app_icon_rgba(r"C:\Windows\explorer.exe", true)
            .unwrap();
        let mut mixer = Mixer::default();
        mixer.update(snap, -1000.0);
        mixer.set_app_icon(r"C:\Windows\explorer.exe", std::sync::Arc::new(icon), 0.0);
        assert!(mixer.animating(80.0));
        assert!(!mixer.animating(200.0));
        let locale = vnotch_core::i18n::LocaleService::new(&[]);
        let mut view = MixerView::new(96, &locale)?;
        let mut image = image::RgbaImage::from_pixel(720, 380, image::Rgba([0, 0, 0, 255]));
        let target = Target {
            clip: super::super::clock::Clip {
                left: 0,
                top: 0,
                right: 720,
                bottom: 380,
            },
            image: &mut image,
            origin: (0.0, 0.0),
            scale: 1.0,
            opacity: 1.0,
        };
        view.draw(target, &mixer, 500.0)?;
        let (lit_explorer, color_explorer) = roi_color_stats(&image, 207);
        let (lit_empty, color_empty) = roi_color_stats(&image, 249);
        assert!(lit_explorer && color_explorer);
        assert!(lit_empty && !color_empty);
        Ok(())
    }

    #[test]
    fn loading_shimmer_sweeps_over_1600ms_and_liquid_glass_brightens_headers() {
        let a = shimmer_alpha(0.0, 213.0);
        let b = shimmer_alpha(0.9, 213.0);
        let c = shimmer_alpha(0.9, 1173.0);
        assert!(a > b && c > b);
        assert!((shimmer_alpha(0.3, 0.0) - shimmer_alpha(0.3, 1600.0)).abs() < 1e-6);
    }
}
