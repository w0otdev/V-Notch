//! TaskbarIcon.ContextMenu in Windows/MainWindow.xaml.
use crate::Result;
use crate::canvas::{Canvas, Target, WHITE};
use crate::clock::Clip;
use crate::text::{Font, Weight};
use image::{GrayImage, Luma, RgbaImage};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_wraps_and_separators_cannot_run_actions() {
        let mut menu = Menu::default();
        menu.navigate(true, 0.0);
        assert_eq!(menu.focus, Some(Action::Exit));
        menu.navigate(false, 1.0);
        assert_eq!(menu.focus, Some(Action::Expand));
        for (action, y) in ROWS {
            assert_eq!(hit(236.0, 35.0, y), Some(action));
        }
        for y in [8.0, 115.0, 158.0, 233.0, 274.0] {
            assert_eq!(hit(236.0, 35.0, y), None);
        }
        assert_eq!(hit(236.0, 10.0, 30.0), None);
        assert_eq!(hit(236.0, 220.0, 30.0), None);
        menu.press(Some(Action::Exit), 5.0);
        menu.select(Some(Action::Restart), 8.0);
        assert_eq!(menu.release(Some(Action::Restart), 10.0), None);
        menu.press(Some(Action::Invisible), 11.0);
        assert_eq!(
            menu.release(Some(Action::Invisible), 12.0),
            Some(Action::Invisible)
        );
    }

    #[test]
    fn hover_reverses_from_current_value_and_motion_settles() {
        let mut menu = Menu::default();
        menu.select(Some(Action::Visibility), 0.0);
        let current = menu.rows[1].highlight.value(24.0, 180.0);
        assert!(current > 0.0 && current < 1.0);
        menu.select(None, 24.0);
        assert_eq!(menu.rows[1].highlight.value(24.0, 180.0), current);
        assert!(menu.moving(203.0));
        assert!(!menu.moving(204.0));
        assert_eq!(menu.rows[1].highlight.value(205.0, 180.0), 0.0);
    }

    #[test]
    fn opacity_precedes_shadow_and_settled_content_does_not_resample() -> Result<()> {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let mut view = View::new(
            96,
            &locale,
            &State {
                hidden: false,
                invisible: false,
            },
        )?;
        let mut menu = Menu::default();
        let anchor = (0.5, 1.0);
        let start = view.opening(&menu, (0.0, 0.0), anchor)?;
        assert!(start.as_raw().iter().all(|&channel| channel == 0));
        let first = view.opening(&menu, (0.0, 1000.0 / 60.0), anchor)?;
        assert_eq!(first.get_pixel(185, 53)[3], 148);
        // The Expand label must already be visible during the zoom, past the icon.
        assert!(first.enumerate_pixels().any(|(x, y, pixel)| {
            (56..110).contains(&x) && (24..50).contains(&y) && pixel[0] > 40
        }));
        menu.reduced = true;
        let small = view.opening(&menu, (0.0, 1000.0 / 60.0), anchor)?;
        assert_eq!(small.get_pixel(185, 53)[3], 203);
        menu.reduced = false;
        let resting = view.image.as_ptr();
        assert_eq!(view.opening(&menu, (0.0, 200.0), anchor)?.as_ptr(), resting);
        Ok(())
    }

    #[test]
    fn opening_preserves_the_selected_anchor_and_respects_reduced_motion() {
        let start = entrance(0.0, false, (1.0, 0.0));
        assert_eq!(start, (0.95, 3.0, -4.0, 0.0));
        assert_eq!(entrance(200.0, false, (0.0, 1.0)), (1.0, 0.0, 0.0, 1.0));
        assert_eq!(entrance(0.0, true, (0.0, 1.0)), (1.0, 0.0, 0.0, 0.0));
        assert_eq!(entrance(80.0, true, (1.0, 1.0)), (1.0, 0.0, 0.0, 1.0));
    }

    #[test]
    fn press_squish_uses_snappy_down_and_smooth_release() {
        let mut menu = Menu::default();
        menu.press(Some(Action::Settings), 10.0);
        let down = menu.rows[3].scale.value(50.0);
        assert!(down > 0.7 && down < 1.0);
        assert_eq!(menu.rows[3].scale.value(90.0), 1.0);
        assert_eq!(
            menu.release(Some(Action::Settings), 100.0),
            Some(Action::Settings)
        );
        let rebound = menu.rows[3].scale.value(140.0);
        assert!(rebound > 0.0 && rebound < 1.0);
        assert!(!menu.moving(285.0));
        assert_eq!(menu.rows[3].scale.value(285.0), 0.0);
    }

    #[test]
    fn press_down_opacity_uses_140ms_normal_and_80ms_reduced() {
        let mut menu = Menu::default();
        menu.press(Some(Action::Settings), 10.0);
        let at_80 = menu.rows[3].pressed.value(90.0);
        assert!(at_80 > 0.0 && at_80 < 1.0);
        assert!((menu.rows[3].pressed.value(150.0) - 1.0).abs() < 1e-6);
        let mut reduced = Menu {
            reduced: true,
            ..Menu::default()
        };
        reduced.press(Some(Action::Settings), 10.0);
        let red_mid = reduced.rows[3].pressed.value(50.0);
        assert!(red_mid > 0.0 && red_mid < 1.0);
        assert!((reduced.rows[3].pressed.value(90.0) - 1.0).abs() < 1e-6);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Expand,
    Visibility,
    Reset,
    Settings,
    Invisible,
    Restart,
    Exit,
}

// Each MenuItem occupies 32 DIP. The three separators add 11 DIP each.
const ROWS: [(Action, f64); 7] = [
    (Action::Expand, 30.0),
    (Action::Visibility, 62.0),
    (Action::Reset, 94.0),
    (Action::Settings, 137.0),
    (Action::Invisible, 180.0),
    (Action::Restart, 212.0),
    (Action::Exit, 255.0),
];
pub const HEIGHT: f64 = 289.0;

pub fn hit(width: f64, x: f64, y: f64) -> Option<Action> {
    if !(16.0..width - 16.0).contains(&x) {
        return None;
    }
    ROWS.into_iter()
        .find(|(_, cy)| (cy - 16.0..cy + 16.0).contains(&y))
        .map(|row| row.0)
}

fn ease(ms: f64, duration: f64) -> f64 {
    crate::motion::spline((ms / duration).clamp(0.0, 1.0), (0.23, 1.0), (0.32, 1.0))
}

pub fn entrance(ms: f64, reduced: bool, anchor: (f64, f64)) -> (f64, f64, f64, f64) {
    if reduced {
        return (1.0, 0.0, 0.0, ease(ms, 80.0));
    }
    let remaining = 1.0 - ease(ms, 200.0);
    (
        1.0 - remaining * 0.05,
        (anchor.0 - 0.5) * 6.0 * remaining,
        (anchor.1 - 0.5) * 8.0 * remaining,
        ease(ms, 140.0),
    )
}

#[derive(Default)]
struct Fade {
    from: f64,
    target: bool,
    start: f64,
}

impl Fade {
    fn value(&self, now: f64, duration: f64) -> f64 {
        let amount = ease(now - self.start, duration);
        self.from * (1.0 - amount) + f64::from(self.target) * amount
    }

    fn set(&mut self, value: bool, now: f64, duration: f64) {
        if value != self.target {
            self.from = self.value(now, duration);
            self.start = now;
            self.target = value;
        }
    }
}

struct PressFade {
    from: f64,
    target: bool,
    start: f64,
    duration: f64,
}

impl Default for PressFade {
    fn default() -> Self {
        Self {
            from: 0.0,
            target: false,
            start: 0.0,
            duration: 80.0,
        }
    }
}

impl PressFade {
    fn value(&self, now: f64) -> f64 {
        let amount = ease(now - self.start, self.duration);
        self.from * (1.0 - amount) + f64::from(self.target) * amount
    }

    fn set(&mut self, value: bool, now: f64, duration: f64) {
        if value != self.target {
            self.from = self.value(now);
            self.start = now;
            self.duration = duration;
            self.target = value;
        }
    }
}

#[derive(Default)]
struct Row {
    highlight: Fade,
    content: Fade,
    pressed: PressFade,
    scale: PressFade,
}

#[derive(Default)]
pub struct Menu {
    pub focus: Option<Action>,
    pressed: Option<Action>,
    rows: [Row; ROWS.len()],
    pub reduced: bool,
    until: f64,
}

impl Menu {
    fn ink(&self, action: Action) -> [u8; 3] {
        match action {
            Action::Exit if self.focus == Some(action) => [255, 105, 97],
            Action::Exit => [255, 69, 58],
            _ => WHITE,
        }
    }

    pub fn moving(&self, now: f64) -> bool {
        now < self.until
    }

    pub fn navigate(&mut self, reverse: bool, now: f64) {
        let index = ROWS.iter().position(|row| self.focus == Some(row.0));
        let last = ROWS.len() - 1;
        let next = if reverse {
            index.map_or(last, |i| (i + last) % ROWS.len())
        } else {
            index.map_or(0, |i| (i + 1) % ROWS.len())
        };
        self.select(Some(ROWS[next].0), now);
    }

    pub fn select(&mut self, focus: Option<Action>, now: f64) {
        if focus != self.focus {
            self.focus = focus;
            self.pressed = None;
            self.retarget(now);
        }
    }

    pub fn press(&mut self, action: Option<Action>, now: f64) {
        self.focus = action;
        self.pressed = action;
        self.retarget(now);
    }

    pub fn release(&mut self, action: Option<Action>, now: f64) -> Option<Action> {
        let clicked = self.pressed.take().filter(|a| Some(*a) == action);
        self.focus = action;
        self.retarget(now);
        clicked
    }

    fn durations(&self) -> (f64, f64) {
        if self.reduced {
            (80.0, 80.0)
        } else {
            (180.0, 140.0)
        }
    }

    fn retarget(&mut self, now: f64) {
        let (motion, opacity) = self.durations();
        self.until = now + motion;
        for ((action, _), row) in ROWS.into_iter().zip(&mut self.rows) {
            let focus = Some(action) == self.focus;
            let down = Some(action) == self.pressed;
            let press_ms = if down { 80.0 } else { motion };
            row.highlight.set(focus, now, motion);
            row.content.set(focus, now, opacity);
            row.pressed.set(down, now, opacity);
            row.scale.set(down && !self.reduced, now, press_ms);
        }
    }
}

pub struct State {
    pub hidden: bool,
    pub invisible: bool,
}

impl State {
    fn labels(&self, locale: &LocaleService) -> [String; ROWS.len()] {
        [
            "tray.expand",
            if self.hidden {
                "tray.show"
            } else {
                "tray.hide"
            },
            "tray.reset",
            "tray.settings",
            if self.invisible {
                "settings.privacy.invisible.disable"
            } else {
                "settings.privacy.invisible.enable"
            },
            "tray.restart",
            "tray.exit",
        ]
        .map(|key| locale.get(key))
    }
}

static SYSTEM_TRAY_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

fn system_tray_icons() -> Result<&'static GrayImage> {
    if let Some(icons) = SYSTEM_TRAY_ICONS.get() {
        return Ok(icons);
    }
    let atlas = image::load_from_memory(include_bytes!("system-tray-icons.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(720, 80, |x, y| Luma([atlas.get_pixel(x, y)[3]]));
    Ok(SYSTEM_TRAY_ICONS.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    SYSTEM_TRAY_ICONS.get().is_some()
}

pub struct View {
    image: RgbaImage,
    transition: Option<RgbaImage>,
    transform: (f64, f64, f64),
    pub width: f64,
    pub scale: f64,
    font: Font,
    labels: [String; ROWS.len()],
    glyphs: [u32; ROWS.len()],
}

impl View {
    pub fn new(dpi: u32, locale: &LocaleService, state: &State) -> Result<Self> {
        let labels = state.labels(locale);
        let mut font = Font::animated(dpi, Weight::Bold)?;
        let scale = f64::from(dpi) / 96.0;
        let mut width = 236.0_f64;
        for label in &labels {
            // Left edge 54, right margin 14, row inset 10, surface inset 6, outer margin 10.
            width = width.max(94.0 + font.label(label, 13.0)?.advance / scale);
        }
        let size = |dip| u32::try_from(round_to_i32_ties_even(dip * scale));
        Ok(Self {
            image: RgbaImage::new(size(width)?, size(HEIGHT)?),
            transition: None,
            transform: (1.0, 0.0, 0.0),
            width,
            scale,
            font,
            labels,
            glyphs: [
                0,
                if state.hidden { 2 } else { 1 },
                3,
                4,
                if state.invisible { 6 } else { 5 },
                7,
                8,
            ],
        })
    }

    pub fn screen_hit(&self, x: i32, y: i32) -> Option<Action> {
        let (zoom, tx, ty) = self.transform;
        hit(
            self.width,
            (f64::from(x) / self.scale - tx) / zoom,
            (f64::from(y) / self.scale - ty) / zoom,
        )
    }

    pub fn opening(
        &mut self,
        menu: &Menu,
        (now, elapsed): (f64, f64),
        anchor: (f64, f64),
    ) -> Result<&RgbaImage> {
        let (zoom, dx, dy, opacity) = entrance(elapsed, menu.reduced, anchor);
        let tx = (10.0 + anchor.0 * (self.width - 20.0)) * (1.0 - zoom) + dx;
        let ty = (8.0 + anchor.1 * (HEIGHT - 20.0)) * (1.0 - zoom) + dy;
        self.transform = (zoom, tx, ty);
        let alpha = crate::render::byte(255.0 * opacity);
        let scale = self.scale * zoom;
        let origin = (10.0 + tx / zoom, 8.0 + ty / zoom);
        let offset = (origin.0 * scale, origin.1 * scale);
        let shell = crate::power_view::Shell::Taskbar {
            origin,
            opacity: alpha,
        };
        let size = (self.width - 20.0, HEIGHT - 20.0);
        if zoom >= 1.0 && alpha == 255 && offset.0.fract() == 0.0 && offset.1.fract() == 0.0 {
            self.transition = None;
            crate::power_view::draw_shell(&mut self.image, size, scale, shell);
            self.draw_rows(menu, now, (zoom, (0.0, 0.0)))?;
            return Ok(&self.image);
        }
        // WPF snaps baselines and separators in the effect's local pixel grid.
        // Only the translation of that surface is filtered, never its zoom.
        if alpha != 0 {
            self.image.as_mut().fill(0);
            self.draw_rows(menu, now, (zoom, (-10.0, -8.0)))?;
        }
        let image = self
            .transition
            .get_or_insert_with(|| RgbaImage::new(self.image.width(), self.image.height()));
        crate::power_view::draw_shell(image, size, scale, shell);
        if alpha != 0 {
            composite_rows(&self.image, image, offset, alpha);
        }
        Ok(image)
    }

    fn draw_rows(
        &mut self,
        menu: &Menu,
        now: f64,
        (surface_zoom, origin): (f64, (f64, f64)),
    ) -> Result<()> {
        let scale = self.scale * surface_zoom;
        let mut canvas = canvas(&mut self.image, &mut self.font, scale);
        canvas.target.origin = origin;
        separators(&mut canvas, self.width);
        let icons = system_tray_icons()?;
        let (motion, opacity) = menu.durations();
        for (index, (action, cy)) in ROWS.into_iter().enumerate() {
            let row = &menu.rows[index];
            let hover = row.highlight.value(now, motion);
            let zoom = 1.0 - 0.03 * row.scale.value(now);
            let fade = 1.0 - 0.28 * row.pressed.value(now);
            let ink = menu.ink(action);
            let scale_x = |x: f64| (x - self.width * 0.5) * zoom + self.width * 0.5;
            highlight(&mut canvas, action, (self.width, cy, zoom), fade * hover);
            let glyph = self.glyphs[index];
            let icon_size = icon_size(glyph, menu.reduced, hover);
            canvas.target.opacity = fade * (0.72 + 0.28 * row.content.value(now, opacity));
            canvas.icon(
                (icons, glyph),
                (scale_x(35.0), cy),
                (zoom * icon_size / 20.0, 0.0, ink),
            );
            #[expect(
                clippy::cast_possible_truncation,
                reason = "DirectWrite accepts a 32-bit em size between 12 and 13 DIP"
            )]
            let size = (13.0 * zoom * surface_zoom) as f32;
            canvas.menu_text(
                &self.labels[index],
                (scale_x(54.0), cy, (self.width - 94.0) * zoom),
                (size, ink),
            )?;
        }
        Ok(())
    }
}

fn separators(canvas: &mut Canvas<'_>, width: f64) {
    let origin = canvas.target.origin;
    let scale = canvas.target.scale;
    let snap = |y: f64| ((y + origin.1) * scale).round() / scale - origin.1;
    let left = ((25.0 + origin.0) * scale).round() / scale - origin.0;
    let right = ((width - 25.0 + origin.0) * scale).round() / scale - origin.0;
    for y in [115.0, 158.0, 233.0] {
        canvas.fill(
            [left, snap(y), right - left, snap(y + 1.0) - snap(y)],
            0.0,
            [64; 3],
        );
    }
}

fn composite_rows(src: &RgbaImage, dst: &mut RgbaImage, (tx, ty): (f64, f64), alpha: u8) {
    // Two interpolation weights and one foreground opacity share this denominator.
    const DENOMINATOR: u32 = 255 * 255 * 255;
    debug_assert!(tx >= 0.0 && ty >= 0.0);
    let left = round_to_i32_ties_even(tx.floor()).unsigned_abs() as usize;
    let top = round_to_i32_ties_even(ty.floor()).unsigned_abs() as usize;
    let fx = u32::from(crate::render::byte(tx.fract() * 255.0));
    let fy = u32::from(crate::render::byte(ty.fract() * 255.0));
    let stride = src.width() as usize;
    let (data, _) = src.as_raw().as_chunks::<4>();
    let (out, _) = dst.as_mut().as_chunks_mut::<4>();
    let mix = |a: u8, b: u8| u32::from(a) * (255 - fx) + u32::from(b) * fx;
    for (y, row) in out.chunks_exact_mut(stride).skip(top + 1).enumerate() {
        let above = &data[y * stride..][..stride];
        let below = &data[(y + 1) * stride..][..stride];
        for (x, pixel) in row.iter_mut().skip(left + 1).enumerate() {
            if below[x] == [0; 4]
                && below[x + 1] == [0; 4]
                && above[x] == [0; 4]
                && above[x + 1] == [0; 4]
            {
                continue;
            }
            for channel in 0..3 {
                let a = mix(above[x + 1][channel], above[x][channel]);
                let b = mix(below[x + 1][channel], below[x][channel]);
                let value = (a * fy + b * (255 - fy)) * u32::from(alpha);
                pixel[channel] =
                    ((value + DENOMINATOR / 2) / DENOMINATOR).to_le_bytes()[0].min(pixel[3]);
            }
        }
    }
}

fn canvas<'a>(image: &'a mut RgbaImage, font: &'a mut Font, scale: f64) -> Canvas<'a> {
    let clip = Clip {
        left: 0,
        top: 0,
        right: image.width(),
        bottom: image.height(),
    };
    Canvas {
        target: Target {
            image,
            clip,
            scale,
            origin: (0.0, 0.0),
            opacity: 1.0,
        },
        font,
    }
}

fn icon_size(glyph: u32, reduced: bool, hover: f64) -> f64 {
    if glyph == 6 {
        13.0
    } else if reduced {
        14.0
    } else {
        14.0 * (1.0 + 0.12 * hover)
    }
}

fn highlight(
    canvas: &mut Canvas<'_>,
    action: Action,
    (panel, cy, zoom): (f64, f64, f64),
    intensity: f64,
) {
    if intensity <= 0.0 {
        return;
    }
    let width = (panel - 32.0) * zoom;
    let x = (panel - width) * 0.5;
    let danger = action == Action::Exit;
    let color = if danger { [255, 69, 58] } else { WHITE };
    let rim = intensity * (if danger { 20.0 } else { 13.0 }) / 255.0;
    canvas.target.opacity = rim;
    canvas.fill([x, cy - 15.0 * zoom, width, 30.0 * zoom], 8.0 * zoom, color);
    // WPF fills the inside of the border. Account for the outer pass
    // already covering the same black pixels under the inner fill.
    canvas.target.opacity = (intensity * 24.0 / 255.0 - rim) / (1.0 - rim);
    canvas.fill(
        [x + zoom, cy - 14.0 * zoom, width - 2.0 * zoom, 28.0 * zoom],
        7.0 * zoom,
        color,
    );
}
