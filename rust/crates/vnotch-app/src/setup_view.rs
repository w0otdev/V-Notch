//! SetupWindow.xaml geometry. Content and input share the same scrolled DIP bounds.
use super::{CANCEL, Control, Wizard};
use crate::Result;
use crate::canvas::{Canvas, Color, Rect, WHITE, layout_count, pixel_bound, tint};
use crate::changelog::text::Document;
use crate::dialogs::{ButtonMotion, canvas, glass_button_lit, inside, pixels};
use crate::menu_motion::draw_curved_rim;
use crate::motion::{exponential, progress};
use crate::onboarding::LANGUAGES;
use crate::text::{Font, Weight};
use image::{Rgba, RgbaImage, imageops};
use std::collections::HashMap;

type Assets = HashMap<(&'static str, u32), RgbaImage>;
const ROW_HEIGHT: f64 = 65.0;
const ROW_STRIDE: f64 = ROW_HEIGHT + 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThumbState {
    #[default]
    Idle,
    Hovered,
    Dragged,
}

impl ThumbState {
    fn color(self) -> Color {
        match self {
            Self::Idle => [90; 3],
            Self::Hovered => [122; 3],
            Self::Dragged => [154; 3],
        }
    }
}

pub struct SetupView {
    pub image: RgbaImage,
    entrance_buf: RgbaImage,
    scale: f64,
    width: f64,
    height: f64,
    font: Font,
    medium: Font,
    icons: Font,
    assets: Assets,
    path_left: f64,
    zoom: f64,
    previous_page: Option<u8>,
    hits: Vec<(Rect, Control)>,
    terms: Option<(String, Document)>,
    max_scroll: f64,
    scrollbar: Option<(Rect, Rect)>,
    thumb_state: ThumbState,
    status_flows: Vec<crate::widgets::NumberFlow>,
    body: Rect,
    policy: Rect,
}

impl SetupView {
    pub fn new(dpi: u32, width: f64, height: f64) -> Result<Self> {
        let scale = f64::from(dpi) / 96.0;
        let width = width.clamp(520.0, 1100.0);
        let height = height.clamp(420.0, 850.0);
        Ok(Self {
            image: RgbaImage::new(pixels(width, scale), pixels(height, scale)),
            entrance_buf: RgbaImage::default(),
            width,
            height,
            scale,
            font: Font::animated(dpi, Weight::Bold)?,
            medium: Font::animated(dpi, Weight::Medium)?,
            icons: Font::icons(dpi)?,
            path_left: 0.0,
            zoom: 1.0,
            previous_page: None,
            assets: HashMap::new(),
            hits: Vec::new(),
            terms: None,
            max_scroll: 0.0,
            scrollbar: None,
            thumb_state: ThumbState::Idle,
            status_flows: Vec::new(),
            body: [228.0, 80.0, width - 256.0, height - 171.0],
            policy: [0.0; 4],
        })
    }
    pub fn status_animating(&self, wizard: &Wizard) -> bool {
        wizard.page() == 6
            && self
                .status_flows
                .iter()
                .any(|flow| flow.animating(wizard.sampled() * 1000.0))
    }
    pub fn hover_scroll(&self, point: (f64, f64)) -> bool {
        self.scrollbar
            .is_some_and(|(_, thumb)| inside(thumb, point))
    }
    pub fn set_thumb_state(&mut self, state: ThumbState) -> bool {
        let changed = self.thumb_state != state;
        self.thumb_state = state;
        changed
    }
    pub fn can_scroll(&self, point: (f64, f64)) -> bool {
        inside(self.body, point) && self.max_scroll > 0.0
    }
    pub fn max_scroll(&self) -> f64 {
        self.max_scroll
    }
    pub fn scroll_value(w: &Wizard) -> f64 {
        match w.page() {
            0 => w.language_scroll,
            2 => w.terms.scroll,
            _ => w.scroll,
        }
    }
    pub fn set_scroll_value(&self, w: &mut Wizard, value: f64) {
        let clamped = value.clamp(0.0, self.max_scroll);
        match w.page() {
            0 => w.language_scroll = clamped,
            2 => w.terms.scroll = clamped,
            _ => w.scroll = clamped,
        }
    }
    pub fn hit(&self, p: (f64, f64)) -> Option<Control> {
        self.hits
            .iter()
            .rev()
            .find(|(r, id)| {
                inside(*r, p)
                    && (matches!(
                        id,
                        Control::Close | Control::Back | Control::Next | Control::Cancel
                    ) || inside(self.body, p))
            })
            .map(|(_, control)| *control)
    }
    pub fn content_point(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let (sx, sy) = crate::motion::liquid_axes(self.zoom);
        (
            (x - self.width * 0.5) / sx + self.width * 0.5,
            (y - self.height * 0.5) / sy + self.height * 0.5,
        )
    }
    pub fn size(&self) -> (f64, f64) {
        (self.width, self.height)
    }
    pub fn scroll_key(&self, w: &mut Wizard, key: usize) {
        let [x, y, _, height] = self.body;
        let viewport = self.scrollbar.map_or(height, |(track, _)| track[3] + 16.0);
        let dy = match key {
            33 => -viewport,
            34 => viewport,
            35 => self.max_scroll,
            36 => -self.max_scroll,
            38 => -48.0,
            40 => 48.0,
            _ => return,
        };
        self.scroll(w, (x, y), dy);
    }
    pub fn scroll(&self, w: &mut Wizard, point: (f64, f64), dy: f64) {
        if !inside(self.body, point) {
            return;
        }
        match w.page() {
            0 => w.language_scroll = (w.language_scroll + dy).clamp(0.0, self.max_scroll),
            2 => w.terms.scroll = (w.terms.scroll + dy).clamp(0.0, self.max_scroll),
            _ => w.scroll = (w.scroll + dy).clamp(0.0, self.max_scroll),
        }
    }
    pub fn grab_scroll(&self, point: (f64, f64)) -> Option<f64> {
        let (track, thumb) = self.scrollbar?;
        if !inside(track, point) {
            return None;
        }
        Some(if inside(thumb, point) {
            point.1 - thumb[1]
        } else {
            thumb[3] / 2.0
        })
    }
    pub fn drag_scroll(&self, w: &mut Wizard, top: f64) {
        let Some((track, thumb)) = self.scrollbar else {
            return;
        };
        let travel = track[3] - thumb[3];
        if travel > 0.0 {
            let change = (top - thumb[1]) * self.max_scroll / travel;
            self.scroll(w, (self.body[0], self.body[1]), change);
        }
    }
    pub fn place_path(&mut self, w: &mut Wizard, x: f64, extend: bool) -> Result<()> {
        if w.page() != 4 || w.turn.is_some() {
            return Ok(());
        }
        let text = w.directory();
        let mut units = 0;
        let mut previous = 0.0;
        for (end, width) in self.font.clusters(text, 13.0)? {
            if x < self.path_left + f64::midpoint(previous, width) {
                break;
            }
            units = end;
            previous = width;
        }
        let mut position = 0;
        for ch in text.chars() {
            if units < ch.len_utf16() {
                break;
            }
            units -= ch.len_utf16();
            position += ch.len_utf8();
        }
        w.caret = position;
        if !extend {
            w.anchor = position;
        }
        Ok(())
    }

    pub fn focus_next(&self, w: &mut Wizard, reverse: bool) {
        if w.transitioning() {
            return;
        }
        // Language rows are virtualized. Walk the full list and the XAML tab
        // order, independent of which rows are painted or the footer draw order.
        let mut order = vec![Control::Close];
        if w.page() == 0 {
            order.extend((0..LANGUAGES.len()).map(Control::Language));
        } else if w.page() == 2
            && let Some((_, doc)) = &self.terms
        {
            order.push(Control::Terms);
            order.extend((0..doc.link_count()).map(Control::TermsLink));
        }
        for id in [
            Control::Agree,
            Control::Path,
            Control::Browse,
            Control::Startup,
            Control::Launch,
            Control::Cancel,
            Control::Back,
            Control::Next,
        ] {
            if self.hits.iter().any(|(_, control)| *control == id) {
                order.push(id);
            }
        }
        let count = order.len();
        let current = order.iter().position(|id| Some(*id) == w.focus);
        let index = if reverse {
            (current.unwrap_or(0) + count - 1) % count
        } else {
            current.map_or(0, |v| (v + 1) % count)
        };
        self.focus_control(w, order[index]);
    }

    fn focus_control(&self, w: &mut Wizard, control: Control) {
        w.cancel_space();
        w.focus = Some(control);
        w.reset_caret_blink();
        if let Control::Language(_) = control {
            w.set_reveal_language(true);
        } else if let Control::TermsLink(index) = control
            && let Some((_, doc)) = &self.terms
            && let Some((_, [_, top, _, h])) = doc.link_info(index)
        {
            let target = w.terms.scroll.max(top + h - self.policy[3]).min(top);
            self.set_scroll_value(w, target);
        } else if matches!(
            control,
            Control::Path | Control::Browse | Control::Startup | Control::Launch
        ) && let Some((rect, _)) = self.hits.iter().find(|(_, id)| *id == control)
        {
            let dy = (rect[1] + rect[3] - self.body[1] - self.body[3])
                .max(0.0)
                .min(rect[1] - self.body[1]);
            let target = w.scroll + dy;
            self.set_scroll_value(w, target);
        }
    }

    pub fn language_key(&self, w: &mut Wizard, key: usize) -> bool {
        let Some(Control::Language(index)) = w.focus else {
            return false;
        };
        let target = match key {
            36 => 0,
            35 => LANGUAGES.len() - 1,
            38 => index.saturating_sub(1),
            40 => (index + 1).min(LANGUAGES.len() - 1),
            _ => return false,
        };
        self.focus_control(w, Control::Language(target));
        true
    }

    #[cfg(test)]
    pub(super) fn hit_rect(&self, control: Control) -> Option<Rect> {
        self.hits
            .iter()
            .find_map(|&(rect, id)| (id == control).then_some(rect))
    }

    #[cfg(test)]
    pub(super) fn focus_visible(&self, w: &Wizard) -> bool {
        self.hits.iter().any(|(rect, id)| {
            Some(*id) == w.focus
                && rect[3] >= ROW_HEIGHT - 0.01
                && rect[1] + rect[3] <= self.body[1] + self.body[3] + 0.01
        })
    }
    pub fn link(&self, w: &Wizard, p: (f64, f64)) -> Option<&str> {
        if w.page() != 2 || !inside(self.policy, p) {
            return None;
        }
        self.terms
            .as_ref()?
            .1
            .link((p.0 - self.policy[0], p.1 - self.policy[1] + w.terms.scroll))
    }
    pub fn focus_link(&self, w: &Wizard) -> Option<&str> {
        let Some(Control::TermsLink(index)) = w.focus else {
            return None;
        };
        self.terms.as_ref()?.1.link_info(index).map(|(url, _)| url)
    }
    pub fn entrance(w: &Wizard) -> (f64, f64) {
        let t = if w.reduced() {
            1.0
        } else {
            exponential(progress(w.sampled(), 0.6), 6.0)
        };
        (0.96 + 0.04 * t, t)
    }
    fn fade(&mut self, opacity: f64) {
        if opacity < 1.0 {
            let mut alpha = [0; 256];
            for (alpha_value, entry) in (0..=255).zip(&mut alpha) {
                *entry = crate::render::byte(f64::from(alpha_value) * opacity);
            }
            for pixel in self.image.pixels_mut() {
                let alpha_value = alpha[usize::from(pixel[3])];
                for v in &mut pixel.0[..3] {
                    *v = alpha[usize::from(*v)].min(alpha_value);
                }
                pixel[3] = alpha_value;
            }
        }
    }

    pub fn draw(&mut self, wizard: &mut Wizard) -> Result<()> {
        self.hits.clear();
        self.image.fill(0);
        let (zoom, opacity) = Self::entrance(wizard);
        self.zoom = zoom;
        if self.previous_page.replace(wizard.page()) != Some(wizard.page()) {
            self.thumb_state = ThumbState::Idle;
            self.status_flows.clear();
            wizard.set_reveal_language(wizard.page() == 0);
        }
        self.scrollbar = None;
        if zoom < 1.0 {
            let (w, h) = self.image.dimensions();
            if self.entrance_buf.dimensions() == (w, h) {
                self.entrance_buf.fill(0);
            } else {
                self.entrance_buf = RgbaImage::new(w, h);
            }
            std::mem::swap(&mut self.image, &mut self.entrance_buf);
            let result = self.render_page(wizard, (self.scale, (0.0, 0.0)));
            std::mem::swap(&mut self.image, &mut self.entrance_buf);
            self.max_scroll = result?;
            let (sx, sy) = crate::motion::liquid_axes(zoom);
            let offset = (
                f64::from(w) * (1.0 - sx) * 0.5,
                f64::from(h) * (1.0 - sy) * 0.5,
            );
            crate::dialogs::scale_layer(
                &self.entrance_buf,
                &mut self.image,
                ((sx, sy), offset),
                |p| p,
            );
        } else {
            self.max_scroll = self.render_page(wizard, (self.scale, (0.0, 0.0)))?;
        }
        self.fade(opacity);
        Ok(())
    }

    fn render_page(
        &mut self,
        wizard: &mut Wizard,
        (scale, origin): (f64, (f64, f64)),
    ) -> Result<f64> {
        let [x, y, width, height] = self.body;
        let mut page = Page {
            scrollbar: &mut self.scrollbar,
            thumb_state: self.thumb_state,
            status_flows: &mut self.status_flows,
            origin,
            c: canvas(&mut self.image, &mut self.font, scale),
            medium: &mut self.medium,
            icons: &mut self.icons,
            w: wizard,
            x,
            y,
            width,
            height,
            path_left: &mut self.path_left,
            hits: &mut self.hits,
            assets: &mut self.assets,
        };
        page.render_all((self.width, self.height), &mut self.terms, &mut self.policy)
    }
}

const LOGO: &[u8] = include_bytes!("../../../../Assets/logo.png");

fn load_asset<'a>(
    cache: &'a mut Assets,
    (name, bytes): (&'static str, &[u8]),
    (width, height): (u32, u32),
) -> Result<&'a RgbaImage> {
    let (w, h) = (width.max(1), height.max(1));
    match cache.entry((name, w)) {
        std::collections::hash_map::Entry::Vacant(slot) => {
            let decoded = image::load_from_memory(bytes)?.into_rgba8();
            Ok(slot.insert(imageops::resize(
                &decoded,
                w,
                h,
                imageops::FilterType::Triangle,
            )))
        }
        std::collections::hash_map::Entry::Occupied(slot) => Ok(slot.into_mut()),
    }
}

fn asset(
    surface: &mut Canvas<'_>,
    cache: &mut Assets,
    src: (&'static str, &[u8]),
    [x, y, w, h]: Rect,
) -> Result<()> {
    let scale = surface.target.scale;
    let image = load_asset(cache, src, (pixels(w, scale), pixels(h, scale)))?;
    let left = pixels(x + surface.target.origin.0, scale);
    let top = pixels(y + surface.target.origin.1, scale);
    for (dx, dy, p) in image.enumerate_pixels() {
        if p[3] != 0 {
            surface.target.blend(
                (left + dx, top + dy),
                [p[0], p[1], p[2]],
                f64::from(p[3]) / 255.0,
            );
        }
    }
    Ok(())
}

fn asset_clipped_circle(
    surface: &mut Canvas<'_>,
    cache: &mut Assets,
    src: (&'static str, &[u8]),
    (rect, circle): (Rect, (f64, f64, f64)),
) -> Result<()> {
    let scale = surface.target.scale;
    let image = load_asset(cache, src, (pixels(rect[2], scale), pixels(rect[3], scale)))?;
    let left = pixels(rect[0] + surface.target.origin.0, scale);
    let top = pixels(rect[1] + surface.target.origin.1, scale);
    let cx = (circle.0 + surface.target.origin.0) * scale;
    let cy = (circle.1 + surface.target.origin.1) * scale;
    let r = circle.2 * scale;
    for (dx, dy, p) in image.enumerate_pixels() {
        if p[3] == 0 {
            continue;
        }
        let (px, py) = (left + dx, top + dy);
        let dist = (f64::from(px) + 0.5 - cx).hypot(f64::from(py) + 0.5 - cy);
        let mask = (r + 0.5 - dist).clamp(0.0, 1.0);
        if mask > 0.0 {
            surface
                .target
                .blend((px, py), [p[0], p[1], p[2]], f64::from(p[3]) / 255.0 * mask);
        }
    }
    Ok(())
}

struct Page<'a> {
    scrollbar: &'a mut Option<(Rect, Rect)>,
    thumb_state: ThumbState,
    status_flows: &'a mut Vec<crate::widgets::NumberFlow>,
    origin: (f64, f64),
    c: Canvas<'a>,
    medium: &'a mut Font,
    icons: &'a mut Font,
    w: &'a mut Wizard,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    hits: &'a mut Vec<(Rect, Control)>,
    assets: &'a mut Assets,
    path_left: &'a mut f64,
}

impl Page<'_> {
    fn render_all(
        &mut self,
        (width, height): (f64, f64),
        terms: &mut Option<(String, Document)>,
        policy: &mut Rect,
    ) -> Result<f64> {
        self.shell(width, height)?;
        self.sidebar()?;
        let max_scroll = self.draw_content(terms, policy)?;
        self.footer(width, height)?;
        Ok(max_scroll)
    }

    fn background(&mut self, width: f64, height: f64) {
        let radius = if width < 580.0 { 18.0 } else { 24.0 };
        self.c.fill([0.0, 0.0, width, height], radius, WHITE);
        for pixel in self.c.target.image.pixels_mut() {
            let alpha_value = pixel[0];
            *pixel = Rgba([
                alpha_value / 31,
                alpha_value / 31,
                alpha_value / 25,
                alpha_value,
            ]);
        }
        self.c
            .fill([0.0, 58.0, width, height - 127.0], 0.0, [10, 10, 12]);
    }

    fn shell(&mut self, width: f64, height: f64) -> Result<()> {
        self.c.target.origin = self.origin;
        self.background(width, height);

        self.c.menu_text(
            &self.w.loc.get("setup.assistant"),
            (60.0, 29.0, width - 120.0),
            (14.0, [243; 3]),
        )?;
        let close_motion = self.w.control_motion(Control::Close);
        let close_hot = close_motion.hover_alpha().max(close_motion.press_alpha());
        let close_color = tint([153; 3], [255, 59, 48], close_hot);
        let close = crate::motion::ButtonTransform {
            scale: self.w.close_scale(),
            offset: close_motion.offset(),
        };
        draw_scaled_label(
            &mut self.c,
            "✕",
            close.point((width - 26.0, 29.0)),
            (16.0, close.scale, close_color),
        )?;
        if self.w.focus == Some(Control::Close) {
            draw_curved_rim(
                &mut self.c,
                close.rect([width - 42.0, 13.0, 32.0, 32.0]),
                (close.radius(8.0), 1.25),
                (WHITE, 0.70),
            );
        }
        self.hits
            .push(([width - 52.0, 0.0, 52.0, 58.0], Control::Close));
        asset(
            &mut self.c,
            self.assets,
            ("logo", LOGO),
            [18.0, 14.0, 30.0, 30.0],
        )?;
        Ok(())
    }

    fn sidebar(&mut self) -> Result<()> {
        let (y, body_height, s) = (self.y, self.height, self.c.target.scale);
        self.c
            .fill([28.0, y, 176.0, body_height], 20.0, [33, 33, 37]);
        self.c.fill(
            [29.0, y + 1.0, 174.0, body_height - 2.0],
            19.0,
            [16, 16, 20],
        );
        let clip = self.c.target.clip;
        self.c.target.clip.top = pixels(y + 17.0 + self.origin.1, s);
        self.c.target.clip.bottom = pixels(y + body_height - 17.0 + self.origin.1, s);
        let steps = self.w.model.steps.iter().filter(|s| s.visible);
        let tag = self.w.loc.get("setup.tagline");
        // Auto-sized sidebar content can exceed the grid's MaxWidth. WPF
        // clips the right edge of the column after measuring its text.
        let sidebar_width = (self.c.font.label(&tag, 11.5)?.advance / s).max(142.0);
        let lines = self
            .c
            .font
            .wrap_lines(&tag, sidebar_width * s + 0.01, 11.5)?;
        let first = 97.0 + 129.48 + 16.0 * f64::from(u32::try_from(lines.len())?);
        let active = steps
            .clone()
            .position(|s| s.index == self.w.step())
            .unwrap_or_default();
        let shift = (first + 21.72 * f64::from(u32::try_from(active)?) + 14.0
            - (y + body_height - 17.0))
            .max(0.0);
        self.c.target.origin.1 = self.origin.1 - shift;
        self.tagline(lines, sidebar_width)?;
        self.steps(first, sidebar_width)?;
        self.c.target.clip = clip;
        Ok(())
    }

    fn tagline(&mut self, lines: Vec<String>, sidebar_width: f64) -> Result<()> {
        asset(
            &mut self.c,
            self.assets,
            ("logo", LOGO),
            [45.0, 97.0, 68.0, 68.0],
        )?;
        self.c
            .menu_text("V-Notch", (45.0, 193.74, 142.0), (18.0, [200; 3]))?;
        let mut top = 216.48;
        for line in lines {
            self.c.menu_text(
                &line,
                (45.0, top - 1.5, sidebar_width + 0.01),
                (11.5, [159; 3]),
            )?;
            top += 16.0;
        }
        Ok(())
    }

    fn steps(&mut self, first: f64, sidebar_width: f64) -> Result<()> {
        let steps = self.w.model.steps.iter().filter(|s| s.visible);
        for (i, step) in steps.enumerate() {
            let mut label = self.w.loc.get(&format!("setup.step.{}", step.key));
            if self.w.model.is_upgrade
                && label
                    .as_bytes()
                    .get(..2)
                    .is_some_and(|b| b.iter().all(u8::is_ascii_digit))
            {
                label.replace_range(..2, &format!("{:02}", step.visible_ordinal));
            }
            let color = match step.index.cmp(&self.w.step()) {
                std::cmp::Ordering::Equal => 220,
                std::cmp::Ordering::Less => 159,
                std::cmp::Ordering::Greater => 143,
            };
            self.c.menu_text(
                &label,
                (
                    45.0,
                    first + 6.86 + f64::from(u32::try_from(i)?) * 21.72,
                    sidebar_width + 0.01,
                ),
                (11.5, [color; 3]),
            )?;
        }
        Ok(())
    }

    fn draw_content(
        &mut self,
        terms: &mut Option<(String, Document)>,
        policy: &mut Rect,
    ) -> Result<f64> {
        let (x, y, body_width, body_height) = (self.x, self.y, self.width, self.height);
        let s = self.c.target.scale;
        let clip = self.c.target.clip;
        self.c.target.clip.left = pixels(x + self.origin.0, s);
        self.c.target.clip.right = pixels(x + body_width + self.origin.0, s);
        self.c.target.clip.top = pixels(y + self.origin.1, s);
        self.c.target.clip.bottom = pixels(y + body_height + self.origin.1, s);
        let limit = match self.w.page() {
            0 => self.languages()?,
            2 => self.policy(terms, policy)?,
            _ => self.content()?,
        };
        self.fade_page();
        self.c.target.clip = clip;
        Ok(limit)
    }

    fn fade_page(&mut self) {
        // The departing ContentPresenter fades as one visual. Applying
        // opacity to each rounded rectangle separately leaves bright rims.
        if self
            .w
            .turn
            .as_ref()
            .is_some_and(super::super::onboarding::Transition::exiting)
        {
            let opacity = self.w.pose(0).0;
            let area = self.c.target.clip;
            for row in area.top..area.bottom {
                let stride = self.c.target.image.width() as usize;
                let start = row as usize * stride + area.left as usize;
                let end = row as usize * stride + area.right as usize;
                for p in &mut self.c.target.image.as_mut().as_chunks_mut::<4>().0[start..end] {
                    for (v, bg) in p[..3].iter_mut().zip([10.0, 10.0, 12.0]) {
                        *v = crate::render::byte(bg + opacity * (f64::from(*v) - bg));
                    }
                }
            }
        }
    }

    fn element(&mut self, index: u8) {
        let (alpha, dy) = self.w.pose(index);
        self.c.target.opacity = if self
            .w
            .turn
            .as_ref()
            .is_some_and(super::super::onboarding::Transition::exiting)
        {
            1.0
        } else {
            alpha
        };
        self.c.target.origin = (self.origin.0, self.origin.1 + dy);
    }
    fn paragraph(
        &mut self,
        text: &str,
        top: f64,
        (size, line, color): (f32, f64, Color),
    ) -> Result<f64> {
        let mut y = top;
        for paragraph in text.split('\n') {
            let lines =
                self.c
                    .font
                    .wrap_lines(paragraph, self.width * self.c.target.scale, size)?;
            if lines.is_empty() {
                y += line;
            }
            for row in lines {
                self.c.menu_text(
                    &row,
                    (self.x, y + f64::from(size) * 0.5967, self.width),
                    (size, color),
                )?;
                y += line;
            }
        }
        Ok(y)
    }
    fn footer_button_style(&self, id: Control) -> (FooterRole, ButtonMotion, Color, bool) {
        let primary = id == Control::Next;
        let disabled = primary && self.w.page() == 2 && !self.w.terms.accepted;
        let role = match (primary, disabled) {
            (true, true) => FooterRole::Disabled,
            (true, false) => FooterRole::Primary,
            (false, _) => FooterRole::Secondary,
        };
        let motion = if disabled {
            ButtonMotion::default()
        } else {
            self.w.control_motion(id)
        };
        let ink = if primary { [0; 3] } else { [200; 3] };
        (role, motion, ink, disabled)
    }

    fn footer_button(
        &mut self,
        id: Control,
        key: &str,
        (end, height, alpha): (f64, f64, f64),
    ) -> Result<f64> {
        let value = self.w.loc.get(key);
        let size = 48.0 + self.c.font.label(&value, 13.0)?.advance / self.c.target.scale;
        let rect = [end - size, height - 51.514, size, 35.514];
        let (role, motion, ink, disabled) = self.footer_button_style(id);
        let focused = self.w.focus == Some(id) && !disabled;
        self.c.target.opacity = alpha;
        let mut label = Ok(());
        let button = motion.spring.transform(motion.now, 0.96);
        let center = button.point((end - size / 2.0, height - 33.757));
        let drawn = button.rect(rect);
        self.c.group(drawn, |c| {
            glass_button_lit(c, drawn, role.color(motion), motion.hover_alpha());
            if focused {
                draw_curved_rim(c, drawn, (drawn[3] * 0.5, 1.5), ([112, 184, 255], 0.92));
            }
            label = draw_scaled_label(c, &value, center, (13.0, button.scale, ink));
        });
        label?;
        if !disabled && !self.w.transitioning() && alpha > 0.0 {
            let hit_y = rect[1] + self.c.target.origin.1 - self.origin.1;
            self.hits.push(([rect[0], hit_y, size, rect[3]], id));
        }
        Ok(size)
    }

    fn footer_labels(page: u8) -> (&'static str, &'static str) {
        let next = match page {
            CANCEL => "setup.btn.cancelSetup",
            7 => "setup.btn.finish",
            _ => "setup.btn.continue",
        };
        let back = if page == CANCEL {
            "setup.btn.keepSetup"
        } else {
            "setup.btn.back"
        };
        (next, back)
    }

    fn footer(&mut self, width: f64, height: f64) -> Result<()> {
        let page = self.w.page();
        let (mut alpha, mut dy) = self.w.buttons();
        if !self.w.reduced() && self.w.turn.is_none() && self.w.sampled() < 0.64 {
            let t = exponential(progress(self.w.sampled() - 0.24, 0.4), 6.0);
            alpha *= t;
            dy += 8.0 * (1.0 - t);
        }
        self.c.target.origin = (self.origin.0, self.origin.1 + dy);
        self.c.target.opacity = 1.0;
        self.c
            .fill([0.0, height - 68.514, width, 1.0], 0.0, [41, 41, 43]);
        let (next, back) = Self::footer_labels(page);
        let mut end = width - 24.0;
        for (id, key, show) in [
            (Control::Next, next, page != 6),
            (Control::Back, back, self.w.back_visible()),
            (
                Control::Cancel,
                "setup.btn.cancel",
                page < 6 || page == 6 && self.w.failed(),
            ),
        ] {
            if !show {
                continue;
            }
            end -= self.footer_button(id, key, (end, height, alpha))? + 12.0;
        }
        Ok(())
    }
}

impl Page<'_> {
    fn language_tile(
        &mut self,
        index: usize,
        rect: Rect,
        (selection, button): (f64, crate::motion::ButtonTransform),
    ) {
        let zoom = button.scale;
        let radius = button.radius(16.0);
        let id = Control::Language(index);
        let hover = self.w.language_hover(index);
        let [x, y, width, height] = rect;
        let bg = tint(
            tint([20, 20, 24], [26, 26, 32], hover),
            [30, 30, 38],
            selection,
        );
        let border = tint([45, 45, 49], WHITE, selection);
        let pad = 1.5 * zoom;
        self.c.fill(rect, radius, border);
        self.c.fill(
            [x + pad, y + pad, width - 2.0 * pad, height - 2.0 * pad],
            radius - pad,
            bg,
        );
        if self.w.focus == Some(id) {
            draw_curved_rim(
                &mut self.c,
                [x, y, width, height],
                (radius, 1.5),
                ([112, 184, 255], 0.92),
            );
        }
        self.c.fill(
            [x + 15.5 * zoom, y + 11.5 * zoom, 42.0 * zoom, 42.0 * zoom],
            21.0 * zoom,
            [38, 38, 46],
        );
    }

    fn draw_language_check(
        &mut self,
        (x, y): (f64, f64),
        pose: crate::onboarding::LanguagePose,
        zoom: f64,
    ) -> Result<()> {
        if pose.check <= 0.0 {
            return Ok(());
        }
        let opacity = self.c.target.opacity;
        self.c.target.opacity *= pose.check;
        let result = draw_scaled_label(
            &mut self.c,
            "✓",
            (x, y),
            (15.0, (0.5 + pose.selection * 0.5) * zoom, WHITE),
        );
        self.c.target.opacity = opacity;
        result
    }

    fn draw_language_labels(
        &mut self,
        (native, english): (&str, &str),
        [tx, ty, ..]: Rect,
        (text_w, zoom): (f64, f64),
    ) -> Result<()> {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "DirectWrite takes font sizes in f32 DIPs"
        )]
        let (native_sz, english_sz) = ((14.5 * zoom) as f32, (11.5 * zoom) as f32);
        self.c.menu_text(
            native,
            (tx + 71.5 * zoom, ty + 25.1 * zoom, text_w),
            (native_sz, WHITE),
        )?;
        self.c.menu_text(
            english,
            (tx + 71.5 * zoom, ty + 41.65 * zoom, text_w),
            (english_sz, [132; 3]),
        )
    }

    fn language_row(&mut self, index: usize, (start, y): (f64, f64)) -> Result<()> {
        let (code, native, english, bytes) = LANGUAGES[index];
        let id = Control::Language(index);
        let rect = [self.x, y, self.width - 21.0, ROW_HEIGHT];
        let pose = self.w.language_pose(index);
        let mut button = self.w.motion.language_buttons.transform(&index, 0.98);
        button.scale *= pose.scale;
        let zoom = button.scale;
        let tile = button.rect(rect);
        self.language_tile(index, tile, (pose.selection, button));
        let [tx, ty, tw, _] = tile;
        asset_clipped_circle(
            &mut self.c,
            self.assets,
            (code, bytes),
            (
                [tx + 16.5 * zoom, ty + 17.5 * zoom, 40.0 * zoom, 30.0 * zoom],
                (tx + 36.5 * zoom, ty + 32.5 * zoom, 21.0 * zoom),
            ),
        )?;
        self.draw_language_labels((native, english), tile, ((rect[2] - 110.0) * zoom, zoom))?;
        self.draw_language_check((tx + tw - 23.0 * zoom, ty + 32.5 * zoom), pose, zoom)?;
        let hit_h = ROW_HEIGHT - (start - y).max(0.0);
        self.hits
            .push(([rect[0], y.max(start), rect[2], hit_h], id));
        Ok(())
    }

    fn language_header(&mut self) -> Result<f64> {
        self.element(0);
        let y = self.paragraph(
            &self.w.loc.get("setup.language.headline"),
            self.y,
            (28.0, 33.4, WHITE),
        )?;
        self.element(1);
        Ok(self.paragraph(
            &self.w.loc.get("setup.language.description"),
            y + 10.0,
            (13.5, 21.0, [183; 3]),
        )? + 20.0)
    }

    fn reveal_selected_language(&mut self, visible: f64) {
        if !self.w.take_reveal_language() {
            return;
        }
        let index = match self.w.focus {
            Some(Control::Language(i)) => Some(i),
            _ => LANGUAGES
                .iter()
                .position(|(code, ..)| *code == self.w.options.language),
        };
        if let Some(i) = index {
            let top = ROW_STRIDE * layout_count(i);
            self.w.language_scroll = self
                .w
                .language_scroll
                .max(top + ROW_HEIGHT - visible)
                .min(top);
        }
    }

    fn languages(&mut self) -> Result<f64> {
        let start = self.language_header()?;
        let bottom = self.y + self.height;
        let visible = (bottom - start).max(0.0);
        let limit = (ROW_STRIDE * layout_count(LANGUAGES.len()) - visible).max(0.0);
        self.reveal_selected_language(visible);
        self.w.language_scroll = self.w.language_scroll.clamp(0.0, limit);
        self.c.target.clip.top = pixels(start + self.origin.1, self.c.target.scale);
        for index in 0..LANGUAGES.len() {
            self.element(u8::try_from(index)? + 2);
            let y = start + ROW_STRIDE * layout_count(index) - self.w.language_scroll;
            if y + ROW_HEIGHT <= start || y >= bottom {
                continue;
            }
            self.language_row(index, (start, y))?;
        }
        self.c.target.opacity = 1.0;
        self.c.target.origin = self.origin;
        *self.scrollbar = scrollbar(
            &mut self.c,
            [self.x + self.width - 15.0, start, 13.0, visible],
            (self.w.language_scroll, limit),
            self.thumb_state,
        );
        Ok(limit)
    }

    fn check_mark(&mut self, (x, y): (f64, f64), id: Control, enabled: bool) {
        let motion = if enabled {
            self.w.control_motion(id)
        } else {
            ButtonMotion::default()
        };
        let check = self.w.check_progress(id);
        let focused = enabled && self.w.focus == Some(id);
        let button = motion.spring.transform(motion.now, 0.94);
        let [bx, by, bw, bh] = button.rect([x, y, 20.0, 20.0]);
        let radius = button.radius(5.0);
        let off_border = tint([70, 70, 78], [108, 108, 120], motion.hover_alpha());
        let on_fill = tint([10, 132, 255], [45, 155, 255], motion.hover_alpha());
        let border = if focused {
            [112, 184, 255]
        } else {
            tint(off_border, on_fill, check)
        };
        let inner = tint([26, 26, 30], on_fill, check);
        let opacity = self.c.target.opacity;
        if !enabled {
            self.c.target.opacity *= 0.4;
        }
        self.c.fill([bx, by, bw, bh], radius, border);
        self.c.fill(
            [bx + 1.0, by + 1.0, bw - 2.0, bh - 2.0],
            radius - 1.0,
            inner,
        );
        if focused {
            let rim = [bx - 1.5, by - 1.5, bw + 3.0, bh + 3.0];
            draw_curved_rim(
                &mut self.c,
                rim,
                (radius + 1.5, 1.25),
                ([112, 184, 255], 0.85),
            );
        }
        if check > 0.01 {
            draw_check_stroke(&mut self.c, [bx, by, bw, bh], check);
        }
        self.c.target.opacity = opacity;
    }

    fn checkbox(&mut self, key: &str, y: f64, id: Control) -> Result<f64> {
        let enabled = match id {
            Control::Agree => self.w.terms.read,
            Control::Startup | Control::Launch => true,
            _ => return Err("Invalid setup checkbox".into()),
        };

        let x = self.x;
        self.check_mark((x, y), id, enabled);
        self.x += 30.0;
        self.width -= 30.0;
        let end = self.paragraph(
            &self.w.loc.get(key),
            y + 1.5,
            (
                if id == Control::Agree { 13.0 } else { 14.0 },
                20.0,
                if enabled { WHITE } else { [143; 3] },
            ),
        )?;
        self.x = x;
        self.width += 30.0;
        if enabled {
            self.hits.push(([x, y, self.width, end - y], id));
        }
        Ok(end)
    }

    fn policy_header(&mut self) -> Result<f64> {
        self.element(0);
        let y = self.paragraph(
            &self.w.loc.get("setup.terms.headline"),
            self.y,
            (24.0, 30.0, WHITE),
        )?;
        self.element(1);
        let y = self.paragraph(
            &self.w.loc.get("setup.terms.description"),
            y + 10.0,
            (13.5, 20.0, [173; 3]),
        )? + 16.0;
        Ok(y)
    }

    fn clip_document_area(&mut self, (x, y, width, visible): (f64, f64, f64, f64)) {
        let scale = self.c.target.scale;
        let before = self.c.target.clip;
        let origin = self.c.target.origin;
        self.c.target.clip.top = pixels(y + 19.0 + origin.1, scale).max(before.top);
        self.c.target.clip.bottom = pixels(y + 19.0 + visible + origin.1, scale).min(before.bottom);
        self.c.target.clip.right = pixels(x + width - 15.0 + origin.0, scale).min(before.right);
    }

    fn document(
        &mut self,
        cache: &mut Option<(String, Document)>,
        viewport: &mut Rect,
        (y, height): (f64, f64),
    ) -> Result<f64> {
        let (x, width, scale) = (self.x, self.width, self.c.target.scale);
        let document = ensure_terms_document(
            self.w.loc.current_language(),
            self.c.font,
            (width, scale),
            cache,
        )?;
        let visible = height - 38.0;
        self.w.terms.layout(document.height, visible);
        let before = self.c.target.clip;
        *viewport = [x + 23.0, y + 19.0, width - 56.0, visible];
        self.clip_document_area((x, y, width, visible));
        let focus = match self.w.focus {
            Some(Control::TermsLink(i)) => Some(i),
            _ => None,
        };
        let scroll = self.w.terms.scroll;
        document.draw_terms(&mut self.c, (x + 23.0, y + 19.0 - scroll), focus)?;
        let limit = (document.height - visible).max(0.0);
        *self.scrollbar = scrollbar(
            &mut self.c,
            [x + width - 30.0, y + 19.0, 13.0, visible],
            (scroll, limit),
            self.thumb_state,
        );
        self.c.target.clip = before;
        Ok(limit)
    }

    fn policy_footer(&mut self, y: f64) -> Result<()> {
        self.element(3);
        let color = if self.w.terms.read {
            [48, 209, 88]
        } else {
            [140, 149, 158]
        };
        self.c.menu_text(
            &self.w.terms.hint(&self.w.loc),
            (self.x, y + 20.0, self.width),
            (13.0, color),
        )?;
        self.checkbox("setup.terms.checkbox", y + 44.0, Control::Agree)?;
        Ok(())
    }

    fn policy(
        &mut self,
        cache: &mut Option<(String, Document)>,
        viewport: &mut Rect,
    ) -> Result<f64> {
        let y = self.policy_header()?;
        self.element(2);
        let (x, width, scale) = (self.x, self.width, self.c.target.scale);
        let lines = self.c.font.wrap_lines(
            &self.w.loc.get("setup.terms.checkbox"),
            (width - 30.0) * scale,
            13.0,
        )?;
        let height =
            (self.y + self.height - y - 44.0 - 20.0 * f64::from(u32::try_from(lines.len())?))
                .max(54.0);
        self.c.fill([x, y, width, height], 14.0, [36; 3]);
        self.c
            .fill([x + 1.0, y + 1.0, width - 2.0, height - 2.0], 13.0, [8; 3]);
        let limit = self.document(cache, viewport, (y, height))?;
        if self.w.focus == Some(Control::Terms) {
            draw_curved_rim(
                &mut self.c,
                [x, y, width, height],
                (14.0, 1.5),
                ([112, 184, 255], 0.92),
            );
        }
        self.policy_footer(y + height)?;
        Ok(limit)
    }
}

fn ensure_terms_document<'a>(
    language: String,
    font: &mut Font,
    (width, scale): (f64, f64),
    cache: &'a mut Option<(String, Document)>,
) -> Result<&'a Document> {
    if cache.as_ref().is_none_or(|(lang, _)| *lang != language) {
        let text = crate::onboarding::Terms::markdown(&language);
        *cache = Some((
            language,
            Document::layout(text, font, (width - 59.0, scale), true)?,
        ));
    }
    Ok(&cache.as_ref().ok_or("No terms document")?.1)
}

fn draw_check_stroke(c: &mut Canvas<'_>, [bx, by, bw, bh]: Rect, check: f64) {
    let pts = [
        (bx + bw * 0.25, by + bh * 0.5125),
        (bx + bw * 0.425, by + bh * 0.6875),
        (bx + bw * 0.75, by + bh * 0.3125),
    ];
    let total = (pts[1].0 - pts[0].0).hypot(pts[1].1 - pts[0].1)
        + (pts[2].0 - pts[1].0).hypot(pts[2].1 - pts[1].1);
    let before = c.target.opacity;
    c.target.opacity *= check;
    draw_check_sdf(c, pts, (1.0, total * check), WHITE);
    c.target.opacity = before;
}

fn scrollbar(
    surface: &mut Canvas<'_>,
    [x, y, w, h]: Rect,
    (scroll, max): (f64, f64),
    state: ThumbState,
) -> Option<(Rect, Rect)> {
    if max <= 0.0 {
        return None;
    }
    let track = (h - 16.0).max(0.0);
    let size = (track * h / (h + max)).max(12.0).min(track);
    let thumb = [x, y + 8.0 + (track - size) * scroll / max, w, size];
    surface.fill(thumb, 3.0, state.color());
    Some(([x, y + 8.0, w, track], thumb))
}

impl Page<'_> {
    fn card(&mut self, key: &str, body: &str, y: f64) -> Result<f64> {
        let title = self.w.loc.get(key);
        let value = self.w.loc.get(body);
        let rows =
            self.c
                .font
                .wrap_lines(&value, (self.width - 34.0) * self.c.target.scale, 13.0)?;
        let height = 52.514 + 20.0 * f64::from(u32::try_from(rows.len())?);
        self.c
            .fill([self.x, y, self.width, height], 14.0, [43, 43, 47]);
        self.c.fill(
            [self.x + 1.0, y + 1.0, self.width - 2.0, height - 2.0],
            13.0,
            [18, 18, 22],
        );
        self.c.menu_text(
            &title,
            (self.x + 17.0, y + 22.757, self.width - 34.0),
            (13.0, WHITE),
        )?;
        let mut top = y + 45.27;
        for line in rows {
            self.c.menu_text(
                &line,
                (self.x + 17.0, top, self.width - 34.0),
                (13.0, [200; 3]),
            )?;
            top += 20.0;
        }
        Ok(y + height + 10.0)
    }
    fn finish(&mut self, x: f64, top: f64) {
        let elapsed = if self.w.reduced() {
            1.0
        } else if self.w.turn.is_some() {
            0.0
        } else {
            self.w.sampled() - self.w.entered
        };
        finish_badge(&mut self.c, x, top, elapsed);
    }

    fn heading(&mut self, page: u8) -> Result<(&'static str, u8, f64)> {
        let x = self.x;
        let mut top = self.y - self.w.scroll;
        self.element(0);
        let (name, index) = match page {
            1 => {
                asset(
                    &mut self.c,
                    self.assets,
                    ("logo", LOGO),
                    [x, top, 52.0, 52.0],
                )?;
                top += 70.0;
                ("welcome", 1)
            }
            3 => {
                top = self.paragraph(
                    &self.w.loc.get("setup.intro.eyebrow"),
                    top,
                    (11.5, 13.72, [225; 3]),
                )? + 18.0;
                ("intro", 1)
            }
            4 => ("directory", 0),
            5 => ("startup", 0),
            6 => ("install", 0),
            7 => {
                self.finish(x, top);
                top += 108.0;
                ("finish", 1)
            }
            _ => ("cancel", 0),
        };
        Ok((name, index, top))
    }

    fn intro(&mut self, body: &str, mut top: f64, ink: Color) -> Result<f64> {
        let (x, width) = (self.x, self.width);
        let scale = self.c.target.scale;
        for line in self.medium.wrap_lines(body, width * scale, 14.0)? {
            self.c
                .with_font(self.medium)
                .menu_text(&line, (x, top + 8.35, width), (14.0, ink))?;
            top += 21.0;
        }
        Ok(top)
    }

    fn install_status(&mut self, text: &str, top: f64, ink: Color) -> Result<f64> {
        let mut rows = Vec::new();
        for para in text.split('\n') {
            let wrapped = self
                .c
                .font
                .wrap_lines(para, self.width * self.c.target.scale, 14.0)?;
            if wrapped.is_empty() {
                rows.push(String::new());
            } else {
                rows.extend(wrapped);
            }
        }
        self.status_flows
            .resize_with(rows.len(), crate::widgets::NumberFlow::default);
        self.status_flows.truncate(rows.len());
        let now_ms = self.w.sampled() * 1000.0;
        let reduced = self.w.reduced() || self.w.failed();
        let mut y = top;
        for (row, flow) in rows.iter().zip(self.status_flows.iter_mut()) {
            if !row.is_empty() {
                flow.sync(row, '.', (now_ms, reduced));
                flow.draw(
                    &mut self.c,
                    (self.x, y + 14.0 * 0.5967, 14.0, ink),
                    (now_ms, 1),
                )?;
            }
            y += 21.0;
        }
        Ok(y)
    }

    fn description(&mut self, name: &str, page: u8, mut top: f64) -> Result<f64> {
        let body = match page {
            1 => self.w.loc.get("setup.welcome.body"),
            3 => self.w.loc.get("setup.intro.lead"),
            6 => self.w.status.clone(),
            _ => self.w.loc.get(&format!("setup.{name}.description")),
        };
        let ink = if page == 6 && self.w.failed() {
            [255, 69, 58]
        } else {
            [206; 3]
        };
        if page == 3 {
            top = self.intro(&body, top, ink)?;
        } else if page == 6 {
            top = self.install_status(&body, top, ink)?;
        } else {
            top = self.paragraph(
                &body,
                top,
                (
                    14.0,
                    match page {
                        1 => 23.0,
                        4 => 16.707,
                        _ => 22.0,
                    },
                    ink,
                ),
            )?;
        }
        Ok(top)
    }

    fn path_selection(&mut self, (left, y): (f64, f64), caret: f64) -> Result<()> {
        let text = self.w.directory();
        let s = self.c.target.scale;
        if self.w.focus == Some(Control::Path) && self.w.anchor != self.w.caret {
            let anchor = self
                .c
                .font
                .private_label(&text[..self.w.anchor], 13.0)?
                .advance
                / s;
            self.c.fill(
                [
                    left + anchor.min(caret),
                    y + 19.0,
                    (caret - anchor).abs(),
                    16.0,
                ],
                0.0,
                [10, 122, 255],
            );
        }
        Ok(())
    }

    fn path_text(&mut self, y: f64, available: f64) -> Result<()> {
        let x = self.x;
        let text = self.w.directory();
        let s = self.c.target.scale;
        let caret = self
            .c
            .font
            .private_label(&text[..self.w.caret], 13.0)?
            .advance
            / s;
        let left = x + 43.0 - (caret - available + 2.0).max(0.0);
        let clip = self.c.target.clip;
        self.c.target.clip.left = pixels(x + 43.0, s);
        self.c.target.clip.right = pixels(x + 43.0 + available, s);
        *self.path_left = left;
        self.path_selection((left, y), caret)?;
        let path_label = self.c.font.private_label(self.w.directory(), 13.0)?;
        self.c.target.draw_label(
            &path_label,
            (left + path_label.advance / s / 2.0, y + 27.0),
            WHITE,
        )?;
        if self.w.caret_visible() {
            self.c.fill([left + caret, y + 19.0, 1.0, 16.0], 0.0, WHITE);
        }
        self.c.target.clip = clip;
        Ok(())
    }

    fn browse_button(&mut self, browse: Rect, label: &str) -> Result<()> {
        let motion = self.w.control_motion(Control::Browse);
        let color = tint(
            tint([10, 122, 255], [45, 155, 255], motion.hover_alpha()),
            [0, 108, 214],
            motion.press_alpha(),
        );
        let button = motion.spring.transform(motion.now, 0.96);
        let browse = button.rect(browse);
        glass_button_lit(&mut self.c, browse, color, motion.hover_alpha());
        if self.w.focus == Some(Control::Browse) {
            draw_curved_rim(&mut self.c, browse, (browse[3] * 0.5, 1.5), (WHITE, 0.78));
        }
        draw_scaled_label(
            &mut self.c,
            label,
            (browse[0] + browse[2] * 0.5, browse[1] + browse[3] * 0.5),
            (13.0, button.scale, WHITE),
        )
    }

    fn directory_field(&mut self, top: f64) -> Result<f64> {
        let (x, width) = (self.x, self.width);
        let y = top + 24.0;
        let label = self.w.loc.get("setup.directory.browse");
        let bw = (self.c.font.label(&label, 13.0)?.advance / self.c.target.scale + 24.0)
            .min(width * 0.48);
        let path_hover = self.w.control_motion(Control::Path).hover_alpha();
        let border = tint(
            tint([60; 3], [96, 98, 108], path_hover),
            [10, 122, 255],
            self.w.path_focus_alpha(),
        );
        self.c.fill([x, y, width, 54.0], 8.0, border);
        self.c
            .fill([x + 1.0, y + 1.0, width - 2.0, 52.0], 7.0, [26; 3]);
        self.c
            .with_font(self.icons)
            .label("\u{e8b7}", (x + 21.0, y + 27.0), (16.0, [206; 3]))?;
        self.path_text(y, width - bw - 68.0)?;
        let browse = [x + width - bw - 13.0, y + 11.0, bw, 32.0];
        self.browse_button(browse, &label)?;
        self.hits
            .push(([x, y, width - bw - 13.0, 54.0], Control::Path));
        self.hits.push((browse, Control::Browse));
        Ok(y + 54.0)
    }

    fn installation_progress(&mut self, top: f64) -> f64 {
        let (x, width) = (self.x, self.width);
        let y = top + 20.0;
        self.c.fill([x, y, width, 8.0], 4.0, [26; 3]);
        if self.w.failed() {
            return y + 8.0;
        }
        if let Some(p) = self.w.progress {
            self.c.fill([x, y, width * p, 8.0], 4.0, [48, 209, 88]);
        } else {
            let opacity = self.c.target.opacity;
            self.c.target.opacity *= 0.9;
            if self.w.reduced() {
                self.c
                    .fill([x + width * 0.3, y, width * 0.4, 8.0], 4.0, [48, 209, 88]);
            } else {
                let t = ((self.w.sampled() - self.w.progress_started) / 1.2).rem_euclid(1.0);
                let eased = if t < 0.5 {
                    4.0 * t.powi(3)
                } else {
                    1.0 - 4.0 * (1.0 - t).powi(3)
                };
                self.c.fill(
                    [x - 150.0 + 730.0 * eased, y, 140.0, 8.0],
                    4.0,
                    [48, 209, 88],
                );
            }
            self.c.target.opacity = opacity;
        }
        y + 8.0
    }

    fn controls(&mut self, page: u8, top: f64) -> Result<f64> {
        Ok(match page {
            3 => {
                let y = self.card(
                    "setup.intro.projectTitle",
                    "setup.intro.projectBody",
                    top + 18.0,
                )?;
                self.element(4);
                self.card("setup.intro.sourceTitle", "setup.intro.sourceBody", y)?
            }
            4 => self.directory_field(top)?,
            5 => self.checkbox("setup.startup.checkbox", top + 32.0, Control::Startup)?,
            6 => self.installation_progress(top),
            7 => self.checkbox("setup.finish.launch", top + 24.0, Control::Launch)?,
            CANCEL => self.card(
                "setup.cancel.warningTitle",
                "setup.cancel.warningBody",
                top + 24.0,
            )?,
            _ => top,
        })
    }

    fn content(&mut self) -> Result<f64> {
        let page = self.w.page();
        let (name, index, mut top) = self.heading(page)?;
        self.element(index);
        let heading = self.w.loc.get(&format!("setup.{name}.headline"));
        let size = if page == 1 { 34.0 } else { 28.0 };
        top = self.paragraph(
            &heading,
            top,
            (
                size,
                f64::from(size) * 1.193,
                if page == 1 { [200; 3] } else { WHITE },
            ),
        )? + 12.0;
        self.element(index + 1);
        top = self.description(name, page, top)?;
        self.element(index + 2);
        top = self.controls(page, top)?;
        Ok((top + self.w.scroll - self.y - self.height).max(0.0))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FooterRole {
    Primary,
    Secondary,
    Disabled,
}

impl FooterRole {
    fn color(self, motion: ButtonMotion) -> Color {
        let (base, hover, press) = match self {
            Self::Disabled => ([97; 3], [97; 3], [97; 3]),
            Self::Primary => (WHITE, [229; 3], [208; 3]),
            Self::Secondary => ([26; 3], [42; 3], [15; 3]),
        };
        tint(tint(base, hover, motion.hover), press, motion.press_alpha())
    }
}

fn sample_alpha(label: &crate::text::Label, height: usize, col_pos: f64, row_pos: f64) -> f64 {
    let width = label.width;
    if width == 0 || height == 0 || col_pos < -0.5 || row_pos < -0.5 {
        return 0.0;
    }
    let (x0, y0) = (col_pos.floor(), row_pos.floor());
    let (fx, fy) = (col_pos - x0, row_pos - y0);
    let get = |xi: f64, yi: f64| -> f64 {
        if xi < 0.0 || yi < 0.0 {
            return 0.0;
        }
        let col = usize::try_from(pixel_bound(xi)).unwrap_or(width);
        let row = usize::try_from(pixel_bound(yi)).unwrap_or(height);
        if col < width && row < height {
            f64::from(label.alpha[row * width + col]) / 255.0
        } else {
            0.0
        }
    };
    let top = get(x0, y0) * (1.0 - fx) + get(x0 + 1.0, y0) * fx;
    let bot = get(x0, y0 + 1.0) * (1.0 - fx) + get(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bot * fy
}

fn draw_scaled_label(
    canvas: &mut Canvas<'_>,
    text: &str,
    center: (f64, f64),
    (size, zoom, ink): (f32, f64, Color),
) -> Result<()> {
    if (zoom - 1.0).abs() <= f64::EPSILON {
        return canvas.label(text, center, (size, ink));
    }
    let label = canvas.font.label(text, size)?;
    if label.width == 0 {
        return Ok(());
    }
    let height = label.alpha.len() / label.width;
    let scale = canvas.target.scale;
    let cx = (canvas.target.origin.0 + center.0) * scale;
    let cy = (canvas.target.origin.1 + center.1) * scale;
    let (width_f, height_f) = (layout_count(label.width), layout_count(height));
    let x0 = pixel_bound((cx + label.left * zoom - 1.0).floor()).max(canvas.target.clip.left);
    let x1 = pixel_bound((cx + (label.left + width_f) * zoom + 1.0).ceil())
        .min(canvas.target.clip.right)
        .min(canvas.target.image.width());
    let y0 = pixel_bound((cy + label.top * zoom - 1.0).floor()).max(canvas.target.clip.top);
    let y1 = pixel_bound((cy + (label.top + height_f) * zoom + 1.0).ceil())
        .min(canvas.target.clip.bottom)
        .min(canvas.target.image.height());
    for row in y0..y1 {
        let sample_y = (f64::from(row) + 0.5 - cy) / zoom - label.top - 0.5;
        for col in x0..x1 {
            let sample_x = (f64::from(col) + 0.5 - cx) / zoom - label.left - 0.5;
            let cov = sample_alpha(label, height, sample_x, sample_y);
            if cov > 0.0 {
                canvas.target.blend((col, row), ink, cov);
            }
        }
    }
    Ok(())
}

fn segment_dist(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p.0 - (a.0 + dx * t)).hypot(p.1 - (a.1 + dy * t))
}

fn stroke_box(
    c: &Canvas<'_>,
    pts: [(f64, f64); 3],
    pad: f64,
) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let (mut min_x, mut max_x) = (pts[0].0, pts[0].0);
    let (mut min_y, mut max_y) = (pts[0].1, pts[0].1);
    for (px, py) in pts {
        min_x = min_x.min(px);
        max_x = max_x.max(px);
        min_y = min_y.min(py);
        max_y = max_y.max(py);
    }
    let clip = c.target.clip;
    let x0 = pixel_bound((min_x - pad).floor()).max(clip.left);
    let x1 = pixel_bound((max_x + pad).ceil())
        .min(clip.right)
        .min(c.target.image.width());
    let y0 = pixel_bound((min_y - pad).floor()).max(clip.top);
    let y1 = pixel_bound((max_y + pad).ceil())
        .min(clip.bottom)
        .min(c.target.image.height());
    (x0..x1, y0..y1)
}

fn draw_check_sdf(
    c: &mut Canvas<'_>,
    pts: [(f64, f64); 3],
    (radius, length): (f64, f64),
    color: Color,
) {
    if length <= 0.0 || c.target.opacity <= 0.0 {
        return;
    }
    let (ox, oy) = c.target.origin;
    let scale = c.target.scale;
    let to_px = |(px, py): (f64, f64)| ((px + ox) * scale, (py + oy) * scale);
    let [p0, p1, p2] = [to_px(pts[0]), to_px(pts[1]), to_px(pts[2])];
    let l1 = (p1.0 - p0.0).hypot(p1.1 - p0.1);
    let l2 = (p2.0 - p1.0).hypot(p2.1 - p1.1);
    let len = length * scale;
    let t1 = if l1 > 0.0 { (len / l1).min(1.0) } else { 1.0 };
    let e1 = (p0.0 + (p1.0 - p0.0) * t1, p0.1 + (p1.1 - p0.1) * t1);
    let seg2 = (len > l1 && l2 > 0.0).then(|| {
        let t2 = ((len - l1) / l2).min(1.0);
        (p1, (p1.0 + (p2.0 - p1.0) * t2, p1.1 + (p2.1 - p1.1) * t2))
    });
    let r = radius * scale;
    let (cols, rows) = stroke_box(c, [p0, p1, p2], r + 1.5);
    for row in rows {
        let py = f64::from(row) + 0.5;
        for col in cols.clone() {
            let p = (f64::from(col) + 0.5, py);
            let mut d = segment_dist(p, p0, e1);
            if let Some((a, b)) = seg2 {
                d = d.min(segment_dist(p, a, b));
            }
            let alpha = (r + 0.5 - d).clamp(0.0, 1.0);
            if alpha > 0.0 {
                c.target.blend((col, row), color, alpha);
            }
        }
    }
}

fn draw_radial_glow(c: &mut Canvas<'_>, (cx, cy): (f64, f64), radius: f64, color: Color) {
    if c.target.opacity <= 0.0 || radius <= 0.0 {
        return;
    }
    let scale = c.target.scale;
    let col_center = (cx + c.target.origin.0) * scale;
    let row_center = (cy + c.target.origin.1) * scale;
    let px_r = radius * scale;
    let clip = c.target.clip;
    let x0 = pixel_bound((col_center - px_r).floor()).max(clip.left);
    let x1 = pixel_bound((col_center + px_r).ceil())
        .min(clip.right)
        .min(c.target.image.width());
    let y0 = pixel_bound((row_center - px_r).floor()).max(clip.top);
    let y1 = pixel_bound((row_center + px_r).ceil())
        .min(clip.bottom)
        .min(c.target.image.height());
    let peak = 90.0 / 255.0;
    for row in y0..y1 {
        let dy = f64::from(row) + 0.5 - row_center;
        for col in x0..x1 {
            let dist = (f64::from(col) + 0.5 - col_center).hypot(dy);
            if dist < px_r {
                c.target
                    .blend((col, row), color, peak * (1.0 - dist / px_r));
            }
        }
    }
}

fn finish_badge(c: &mut Canvas<'_>, x: f64, y: f64, elapsed: f64) {
    let ease = |start, duration| 1.0 - (1.0 - progress(elapsed - start, duration)).powi(3);
    let opacity = c.target.opacity;
    c.target.opacity *= ease(0.04, 0.26);
    draw_radial_glow(c, (x + 42.0, y + 42.0), 42.0, [48, 209, 88]);
    c.target.opacity = opacity;
    c.fill([x + 6.0, y + 6.0, 72.0, 72.0], 36.0, [19, 51, 27]);
    let fill = ([16, 34, 22], [14, 28, 19], [12, 23, 16]);
    c.gradient([x + 7.5, y + 7.5, 69.0, 69.0], 34.5, fill);
    c.fill([x + 11.0, y + 11.0, 62.0, 62.0], 31.0, [44, 56, 49]);
    c.gradient([x + 12.0, y + 12.0, 60.0, 60.0], 30.0, fill);
    // Analytic polyline SDF along FinishCheckGeometry with smooth round caps and join.
    let pts = [
        (x + 24.0, y + 44.0),
        (x + 36.0, y + 56.0),
        (x + 60.0, y + 30.0),
    ];
    let total = 12.0_f64.hypot(12.0) + 24.0_f64.hypot(26.0);
    draw_check_sdf(c, pts, (2.75, total * ease(0.01, 0.52)), [48, 209, 88]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink_centroid(img: &RgbaImage) -> (f64, f64) {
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
    fn draw_scaled_label_at_near_unity_zoom_matches_settled_label() -> Result<()> {
        let mut font = Font::animated(120, Weight::Bold)?;
        let mut settled = RgbaImage::from_pixel(320, 96, Rgba([0, 0, 0, 255]));
        {
            let mut c = canvas(&mut settled, &mut font, 1.25);
            c.label("V-Notch Setup 2.7", (120.0, 36.0), (14.0, WHITE))?;
        }
        let mut near_unity = RgbaImage::from_pixel(320, 96, Rgba([0, 0, 0, 255]));
        {
            let mut c = canvas(&mut near_unity, &mut font, 1.25);
            draw_scaled_label(
                &mut c,
                "V-Notch Setup 2.7",
                (120.0, 36.0),
                (14.0, 0.9999, WHITE),
            )?;
        }
        let (sx, sy) = ink_centroid(&settled);
        let (nx, ny) = ink_centroid(&near_unity);
        assert!(
            (sx - nx).abs() < 0.15 && (sy - ny).abs() < 0.15,
            "draw_scaled_label shifted at zoom=0.9999: ({nx:.2},{ny:.2}) vs settled ({sx:.2},{sy:.2})"
        );
        Ok(())
    }

    #[test]
    fn setup_view_entrance_zoom_preserves_scroll_layout_and_converges() -> Result<()> {
        let mut w = Wizard::preview("en", String::new(), 1);
        let mut view = SetupView::new(120, 800.0, 620.0)?;
        w.advance(0.10);
        view.draw(&mut w)?;
        assert!(view.zoom < 1.0, "expected active entrance zoom");
        let during_scroll = view.max_scroll;
        w.advance(1.0);
        view.draw(&mut w)?;
        assert!((view.zoom - 1.0).abs() < 1e-6);
        assert!(
            (during_scroll - view.max_scroll).abs() < 1e-6,
            "entrance zoom reflowed page height: {during_scroll} vs {}",
            view.max_scroll
        );
        Ok(())
    }
}
