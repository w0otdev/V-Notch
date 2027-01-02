use super::{Confirmation, Hit, Icon, Panel, canvas, inside, pixels};
#[path = "dialogs_icons.rs"]
mod icons;
use crate::Result;
use crate::canvas::{Canvas, Color, Rect, WHITE, tint};
use crate::menu_motion::draw_curved_rim;
use crate::render::byte;
use crate::text::{Font, Weight};
use image::RgbaImage;

pub struct DialogView {
    pub image: RgbaImage,
    scale: f64,
    font: Font,
    panel: RgbaImage,
    content: Content,
}

struct Content {
    message: Vec<String>,
    detail: Vec<String>,
    buttons: [Vec<String>; 2],
    actions: [Rect; 2],
    card: Rect,
    accent: Color,
    hover: Color,
    ink: Color,
}

fn backdrop(height: f64, scale: f64) -> Result<RgbaImage> {
    let panel = Panel {
        size: (560.0, height),
        margin: 36.0,
        radius: 22.0,
        background: [2, 244],
        border: 20,
        shadow: (22.0, 6.0, 0.45),
    }
    .layers(scale)?;
    let mut panel = panel;
    let rows = pixels((height * scale).floor(), 1.0);
    if panel.height() != rows {
        panel = image::imageops::crop_imm(&panel, 0, 0, panel.width(), rows).to_image();
    }
    Ok(panel)
}

impl Content {
    fn new(font: &mut Font, dialog: &Confirmation, scale: f64, colors: [Color; 3]) -> Result<Self> {
        let opts = &dialog.options;
        let message = font.wrap_lines(&dialog.message, 438.0 * scale, 14.0)?;
        let detail = if opts.detail.is_empty() {
            Vec::new()
        } else {
            font.wrap_lines(&opts.detail, 408.0 * scale, 11.5)?
        };
        let buttons = [
            font.wrap_lines(&opts.cancel, 183.0 * scale, 13.0)?,
            font.wrap_lines(&opts.confirm, 183.0 * scale, 13.0)?,
        ];
        let rows = buttons[0].len().max(buttons[1].len());
        let bh = (26.0 + 15.514 * f64::from(u32::try_from(rows)?)).max(44.0);
        let y = 127.0 + 21.0 * f64::from(u32::try_from(message.len())?);
        let dh = if detail.is_empty() {
            0.0
        } else {
            26.0 + 16.0 * f64::from(u32::try_from(detail.len())?)
        };
        let by = y + if dh > 0.0 { dh + 18.0 } else { 0.0 };
        let [accent, hover, ink] = colors;
        Ok(Self {
            message,
            detail,
            buttons,
            actions: [[61.0, by, 213.0, bh], [286.0, by, 213.0, bh]],
            card: [61.0, y, 438.0, dh],
            accent,
            hover,
            ink,
        })
    }
    fn heading(surface: &mut Canvas<'_>, opts: &super::Options) -> Result<()> {
        let pixel_scale = surface.target.scale;
        icons::draw(surface, opts.icon);
        surface.menu_text(&opts.title, (97.0, 74.0, 402.0), (18.0, [200; 3]))?;
        if !opts.badge.is_empty() {
            let x = 107.0 + surface.font.label(&opts.title, 18.0)?.advance / pixel_scale;
            let w = surface.font.label(&opts.badge, 11.0)?.advance / pixel_scale + 16.0;
            surface.fill([x, 64.437, w, 19.127], 4.0, [200; 3]);
            surface.label(&opts.badge, (x + w / 2.0, 74.0), (11.0, [26; 3]))?;
        }
        Ok(())
    }
    fn body(&self, surface: &mut Canvas<'_>, dialog: &Confirmation) -> Result<()> {
        // BlockLineHeight scales the ascent relative to the entire line.
        // DirectWrite's draw_label takes the center of the natural em box.
        let baseline = 14.0 * (1950.0 - 494.0) / (2.0 * 2048.0);
        let mut y = 103.0 + 21.0 * (1950.0 / 2444.0) - baseline;
        for line in &self.message {
            surface.menu_text(line, (61.0, y, 438.0), (14.0, [216, 222, 229]))?;
            y += 21.0;
        }
        if !self.detail.is_empty() {
            let motion = dialog.button_motion(Hit::Link);
            let button = motion.spring.transform(motion.now, 0.985);
            let card = button.rect(self.card);
            let [x, top, w, h] = card;
            let radius = button.radius(14.0);
            let glow = if dialog.link().is_some() {
                motion.hover_alpha().max(motion.press_alpha())
            } else {
                0.0
            };
            let border = tint([17; 3], [48, 52, 60], glow);
            let fill = tint([8; 3], [14, 15, 18], glow);
            surface.fill(card, radius, border);
            surface.fill([x + 1.0, top + 1.0, w - 2.0, h - 2.0], radius - 1.0, fill);
            if dialog.focus == Some(Hit::Link) {
                draw_curved_rim(surface, card, (radius, 1.5), ([112, 184, 255], 0.92));
            }
            let (left, top) = button.point((76.0, self.card[1]));
            let mut y = top + 13.0 + 11.5 * 0.5967;
            for line in &self.detail {
                surface.menu_text(line, (left, y, 408.0), (11.5, [140, 149, 158]))?;
                y += 16.0;
            }
        }
        Ok(())
    }
    fn colors(&self, dialog: &Confirmation, hit: Hit) -> (Color, Color) {
        let motion = dialog.button_motion(hit);
        let (base, hovered, pressed, ink) = if hit == Hit::Cancel {
            ([20; 3], [27; 3], [32; 3], [200; 3])
        } else if dialog.options.danger {
            ([217, 56, 58], [232, 72, 74], [184, 40, 42], WHITE)
        } else {
            (self.accent, self.hover, self.hover, self.ink)
        };
        let over = tint(base, hovered, motion.hover_alpha());
        (tint(over, pressed, motion.press_alpha()), ink)
    }
    fn buttons(&self, surface: &mut Canvas<'_>, dialog: &Confirmation) -> Result<()> {
        for (i, hit) in [Hit::Cancel, Hit::Confirm].into_iter().enumerate() {
            let motion = dialog.button_motion(hit);
            let (color, ink) = self.colors(dialog, hit);
            let button = motion.spring.transform(motion.now, 0.985);
            let scale = button.scale;
            let rect = button.rect(self.actions[i]);
            let [x, y, w, h] = rect;
            glass_button_lit(surface, rect, color, motion.hover_alpha());
            if dialog.focus == Some(hit) {
                let rim = if hit == Hit::Confirm && dialog.options.danger {
                    (WHITE, 0.85)
                } else {
                    ([112, 184, 255], 0.92)
                };
                draw_curved_rim(surface, rect, (rect[3] * 0.5, 1.5), rim);
            }
            #[allow(
                clippy::cast_possible_truncation,
                reason = "DirectWrite takes font sizes in f32 DIPs"
            )]
            let font_size = (13.0 * scale) as f32;
            let step = 15.514 * scale;
            let mut line_y = y + h / 2.0
                - step * 0.5 * f64::from(u32::try_from(self.buttons[i].len().saturating_sub(1))?);
            for line in &self.buttons[i] {
                surface.label(line, (x + w / 2.0, line_y), (font_size, ink))?;
                line_y += step;
            }
        }
        Ok(())
    }
}

fn fade(image: &mut RgbaImage, opacity: f64) {
    if opacity < 1.0 {
        let mut table = [0; 256];
        for (level, entry) in (0..=255).zip(&mut table) {
            *entry = byte(f64::from(level) * opacity);
        }
        let rear = byte(f64::from(table[2]) * (1.0 - 244.0 / 255.0 * opacity));
        for p in image.pixels_mut() {
            let base = if p[0] == 2 && p[1] == 2 && p[2] == 2 {
                rear
            } else {
                0
            };
            let alpha = p[3];
            for ch in &mut p.0[..3] {
                *ch = (table[usize::from(*ch)] + base).min(alpha);
            }
        }
    }
}

impl DialogView {
    pub fn new(dpi: u32, dialog: &Confirmation, colors: [Color; 3]) -> Result<Self> {
        let scale = f64::from(dpi) / 96.0;
        let mut font = Font::animated(dpi, Weight::Bold)?;
        let content = Content::new(&mut font, dialog, scale, colors)?;
        let [_, by, _, bh] = content.actions[0];
        let height = (by + bh + 61.0).ceil();
        let panel = backdrop(height, scale)?;
        Ok(Self {
            image: RgbaImage::new(panel.width(), panel.height()),
            panel,
            font,
            scale,
            content,
        })
    }

    pub fn hit(&self, dialog: &Confirmation, point: (f64, f64)) -> Option<Hit> {
        if dialog.closing() {
            return None;
        }
        let pose = dialog.pose();
        let cy = f64::from(self.image.height()) / self.scale * 0.5;
        let p = (
            (point.0 - 280.0) / pose.scale + 280.0,
            (point.1 - cy - pose.offset) / pose.scale + cy,
        );
        if inside(self.content.actions[0], p) {
            Some(Hit::Cancel)
        } else if inside(self.content.actions[1], p) {
            Some(Hit::Confirm)
        } else if inside(self.content.card, p) && dialog.link().is_some() {
            Some(Hit::Link)
        } else {
            None
        }
    }

    pub fn draw(&mut self, dialog: &Confirmation) -> Result<()> {
        let pose = dialog.pose();
        let pixel_scale = self.scale * pose.scale;
        let center = f64::from(self.image.height()) / self.scale / 2.0;
        let offset = (
            280.0 * (1.0 - pose.scale),
            center * (1.0 - pose.scale) + pose.offset,
        );
        transform(
            &self.panel,
            &mut self.image,
            (pose.scale, self.scale, pose.offset),
            pose.opacity,
        );
        let mut scaled;
        let font = if (pose.scale - 1.0).abs() <= f64::EPSILON {
            &mut self.font
        } else {
            scaled = self.font.snapshot(pixel_scale);
            &mut scaled
        };
        let mut surface = canvas(&mut self.image, font, pixel_scale);
        surface.target.origin = (offset.0 / pose.scale, offset.1 / pose.scale);
        Content::heading(&mut surface, &dialog.options)?;
        self.content.body(&mut surface, dialog)?;
        self.content.buttons(&mut surface, dialog)?;
        fade(&mut self.image, pose.opacity);
        Ok(())
    }
}

pub(crate) fn glass_button_lit(surface: &mut Canvas<'_>, rect: Rect, base: Color, glow: f64) {
    let [x, y, w, h] = rect;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let glow = glow.clamp(0.0, 1.0);
    let light = |a: f64| base.map(|v| byte(f64::from(v) + a * f64::from(255 - v) / 255.0));
    let dark = base.map(|v| byte(f64::from(v) * 247.0 / 255.0));
    let outer = (h * 0.5).min(w * 0.5);
    surface.gradient(
        rect,
        outer,
        (light(47.0 + 14.0 * glow), light(15.0 + 6.0 * glow), dark),
    );
    if w > 2.0 && h > 2.0 {
        let inner = (h * 0.5 - 1.0).clamp(0.0, (w - 2.0) * 0.5);
        surface.gradient(
            [x + 1.0, y + 1.0, w - 2.0, h - 2.0],
            inner,
            (light(12.0 + 5.0 * glow), light(4.0 + 2.0 * glow), dark),
        );
    }
}

fn transform(src: &RgbaImage, dst: &mut RgbaImage, (zoom, dpi, dy): (f64, f64, f64), alpha: f64) {
    let (sx, sy) = crate::motion::liquid_axes(zoom);
    let offset = (
        280.0 * (1.0 - sx) * dpi,
        f64::from(src.height()) * (1.0 - sy) * 0.5 + dy * dpi,
    );
    let opacity = u32::from(byte(alpha * 255.0));
    let fade = |value: u8| u32::from(value) * opacity / 255;
    super::scale_layer(
        src,
        dst,
        ((sx, sy), offset),
        |[ink, base, front, shadow]| {
            let base = fade(base);
            let front = fade(front);
            let rear = base + fade(shadow) * (255 - base) / 255;
            let coverage = front + (rear * (255 - front) + 127) / 255;
            [ink, ink, ink, coverage.to_le_bytes()[0]]
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use vnotch_core::i18n::LocaleService;

    #[test]
    fn every_dialog_icon_and_link_supports_keyboard_focus_and_closing() -> Result<()> {
        let loc = LocaleService::new(&[]);
        for icon in [
            Icon::Info,
            Icon::Question,
            Icon::Warning,
            Icon::Trash,
            Icon::Error,
        ] {
            let options = super::super::Options {
                icon,
                detail: "https://example.org".into(),
                ..Default::default()
            };
            let mut d = Confirmation::new(&loc, "message", options, true);
            let mut view = DialogView::new(96, &d, [[216, 219, 224], [235; 3], [34, 37, 45]])?;
            let [x, y, width, height] = view.content.card;
            let point = (x + width * 0.5, y + height * 0.5);
            assert_eq!(view.hit(&d, point), Some(Hit::Link));
            view.draw(&d)?;
            let normal = view.image.clone();
            assert_eq!(d.key(9, true), None);
            view.draw(&d)?;
            assert_ne!(view.image, normal);
            d.close(false);
            assert_eq!(view.hit(&d, point), None);
        }
        Ok(())
    }

    #[test]
    fn keyboard_focus_draws_distinct_focus_rim_on_confirmation_buttons() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let palette = [[255, 255, 255], [229, 229, 229], [0, 0, 0]];
        let mut dialog = Confirmation::new(
            &locale,
            "Confirm action?",
            super::super::Options::default(),
            true,
        );
        let mut view = DialogView::new(96, &dialog, palette)?;
        view.draw(&dialog)?;
        let unfocused = view.image.clone();
        dialog.focus = Some(Hit::Cancel);
        view.draw(&dialog)?;
        assert_ne!(view.image, unfocused);
        let [x, y, w, _] = view.content.actions[0];
        let edge = view
            .image
            .get_pixel(pixels(x + w * 0.5, 1.0), pixels(y + 1.0, 1.0));
        assert!(edge[2] > edge[0] && edge[2] > 100);
        Ok(())
    }

    #[test]
    fn pressed_button_morphs_the_border_while_the_label_scales_to_0_985() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let palette = [[255, 255, 255], [229, 229, 229], [0, 0, 0]];
        let mut dialog = Confirmation::new(
            &locale,
            "Confirm action?",
            super::super::Options::default(),
            false,
        );
        dialog.advance(0.30);
        let mut view = DialogView::new(144, &dialog, palette)?;
        dialog.hover = Some(Hit::Confirm);
        dialog.advance(0.20);
        view.draw(&dialog)?;
        let hovered = view.image.clone();
        dialog.pressed = Some(Hit::Confirm);
        dialog.advance(0.22);
        let motion = dialog.button_motion(Hit::Confirm);
        let button = motion.spring.transform(motion.now, 0.985);
        assert!((button.scale - 0.985).abs() < 1e-9);
        let rect = view.content.actions[1];
        let drawn = button.rect(rect);
        assert!(drawn[2] / rect[2] > drawn[3] / rect[3]);
        view.draw(&dialog)?;
        assert_ne!(view.image, hovered);
        Ok(())
    }
}
