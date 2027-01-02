//! TaskbarIcon.ContextMenu in Windows/MainWindow.xaml.
use crate::Result;
use crate::canvas::{Canvas, Target, WHITE};
use crate::clock::Clip;
use crate::settings::QuickSetting;
use crate::settings_editor::SWATCHES;
use crate::text::{Font, Weight};
use image::{GrayImage, Luma, RgbaImage};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::settings::NotchSettings;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_hover_uses_one_even_fill() -> Result<()> {
        let mut image = RgbaImage::new(100, 40);
        let mut font = Font::animated(96, Weight::Bold)?;
        let _overlay = crate::canvas::GlassOverlay::begin();
        highlight(
            &mut canvas(&mut image, &mut font, 1.),
            Action::Expand,
            (100., 20., Default::default()),
            1.,
        );
        assert!(image.get_pixel(50, 5)[3] > 0);
        assert_eq!(image.get_pixel(50, 5), image.get_pixel(50, 10));
        Ok(())
    }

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
        for y in [8.0, 115.0, 158.0, 265.0, 340.0, HEIGHT - 15.0] {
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
    fn captured_press_survives_pointer_drift_but_cannot_activate_a_different_row() {
        let mut menu = Menu::default();
        let settings = Some(Action::Settings);
        menu.press(settings, 0.0);
        menu.hover(None, 1.0);
        menu.hover(Some(Action::Exit), 2.0);
        menu.hover(settings, 3.0);
        assert_eq!(menu.release(settings, 4.0), settings);
        assert_eq!(menu.release(settings, 5.0), None);
        menu.press(settings, 6.0);
        menu.hover(Some(Action::Exit), 7.0);
        assert_eq!(menu.release(Some(Action::Exit), 8.0), None);
        menu.press(settings, 9.0);
        menu.cancel_press(10.0);
        assert_eq!(menu.release(settings, 11.0), None);
    }

    #[test]
    fn quick_toggles_follow_keyboard_order_and_skip_pending_writes() {
        let mut menu = Menu::default();
        menu.select(Some(Action::Settings), 0.0);
        for (i, setting) in [
            QuickSetting::IdleAutoHide,
            QuickSetting::InteractionSounds,
            QuickSetting::ReduceMotion,
        ]
        .into_iter()
        .enumerate()
        {
            menu.navigate(false, 1.0);
            assert_eq!(menu.focus, Some(Action::Toggle(setting)));
            assert_eq!(hit(236.0, 190.0, ROWS[4 + i].1), menu.focus);
        }
        menu.sync_settings(&NotchSettings::default(), true, 2.0);
        menu.select(Some(Action::Settings), 3.0);
        menu.navigate(false, 4.0);
        assert_eq!(menu.focus, Some(Action::Restart));
    }

    #[test]
    fn quick_settings_track_external_updates_and_reversals() {
        let mut data = NotchSettings::default();
        data.enable_idle_auto_hide = true;
        data.interaction_sound_volume = 0.0;
        let mut menu = Menu::default();
        assert!(menu.sync_settings(&data, false, 0.0));
        assert!(!menu.enabled(Action::Reset));
        assert!(!menu.sync_settings(&data, false, 1.0));
        assert_eq!(
            menu.rows[4].checked.as_ref().unwrap().value(0.0, 180.0),
            1.0
        );
        assert!(!menu.rows[5].checked.as_ref().unwrap().target);
        data.enable_idle_auto_hide = false;
        assert!(menu.sync_settings(&data, false, 10.0));
        let mid = menu.rows[4].checked.as_ref().unwrap().value(40.0, 180.0);
        assert!(mid > 0.0 && mid < 1.0);
        data.enable_idle_auto_hide = true;
        menu.sync_settings(&data, false, 40.0);
        assert_eq!(
            menu.rows[4].checked.as_ref().unwrap().value(40.0, 180.0),
            mid
        );
        let action = Some(Action::Toggle(QuickSetting::IdleAutoHide));
        menu.press(action, 50.0);
        menu.sync_settings(&data, true, 51.0);
        assert_eq!(menu.release(action, 52.0), None);
    }

    #[test]
    fn pending_write_cancels_a_press_even_while_hovering_another_row() {
        let mut menu = Menu::default();
        let data = NotchSettings::default();
        let action = Some(Action::Toggle(QuickSetting::InteractionSounds));
        menu.press(action, 0.0);
        menu.hover(Some(Action::Settings), 1.0);
        menu.sync_settings(&data, true, 2.0);
        menu.sync_settings(&data, false, 3.0);
        assert_eq!(menu.release(action, 4.0), None);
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
            i32::MAX,
        )?;
        let mut menu = Menu::default();
        let start = view.opening(&menu, (0.0, 0.0))?;
        assert!(start.as_raw().iter().all(|&channel| channel == 0));
        let first = view.opening(&menu, (0.0, 1000.0 / 60.0))?;
        assert_eq!(first.get_pixel(185, 53)[3], 148);
        assert!(first.enumerate_pixels().any(|(x, y, pixel)| {
            (56..110).contains(&x) && (24..50).contains(&y) && pixel[0] > 40
        }));
        menu.reduced = true;
        let small = view.opening(&menu, (0.0, 1000.0 / 60.0))?;
        assert_eq!(small.get_pixel(185, 53)[3], 203);
        menu.reduced = false;
        let resting = view.image.as_ptr();
        assert_eq!(view.opening(&menu, (0.0, 200.0))?.as_ptr(), resting);
        Ok(())
    }

    #[test]
    fn opening_keeps_the_same_click_targets_at_fractional_dpi() -> Result<()> {
        let locale = LocaleService::new(&[]);
        locale.set_language("vi");
        let state = State {
            hidden: false,
            invisible: false,
        };
        let menu = Menu::default();
        for dpi in [96, 120, 144, 168, 192] {
            let mut view = View::new(dpi, &locale, &state, i32::MAX)?;
            let x = round_to_i32_ties_even((view.width - 20.0) * view.scale);
            for elapsed in [0.0, 16.0, 80.0, 200.0] {
                view.opening(&menu, (elapsed, elapsed))?;
                for (action, cy) in ROWS {
                    let y = round_to_i32_ties_even((cy - 15.0) * view.scale);
                    assert_eq!(view.screen_hit(x, y), Some(action));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn translated_labels_keep_menu_width_stable_when_visibility_changes() -> Result<()> {
        let locale = LocaleService::new(&[]);
        for language in ["en", "vi", "de", "ar"] {
            locale.set_language(language);
            let normal = State {
                hidden: false,
                invisible: false,
            };
            let hidden = State {
                hidden: true,
                invisible: true,
            };
            let a = View::new(120, &locale, &normal, 1024)?;
            let b = View::new(120, &locale, &hidden, 1024)?;
            assert_eq!(a.image.dimensions(), b.image.dimensions());
            let narrow = View::new(120, &locale, &normal, 300)?;
            assert!(narrow.image.width() <= 300);
        }
        Ok(())
    }

    #[test]
    fn press_squish_uses_snappy_down_and_smooth_release() {
        let mut menu = Menu::default();
        menu.press(Some(Action::Settings), 10.0);
        let down = menu.rows[3].spring.scale(50.0, 0.97);
        assert!(down > 0.97 && down < 1.0);
        assert!((0.97..down).contains(&menu.rows[3].spring.scale(90.0, 0.97)));
        assert_eq!(
            menu.release(Some(Action::Settings), 100.0),
            Some(Action::Settings)
        );
        let rebound = menu.rows[3].spring.scale(200.0, 0.97);
        assert!(rebound > 1.015);
        assert!(!menu.moving(330.0));
        assert!((menu.rows[3].spring.scale(330.0, 0.97) - 1.015).abs() < 1e-9);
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
    Toggle(QuickSetting),
    Invisible,
    Restart,
    Exit,
}

pub(crate) const ROWS: [(Action, f64); 10] = [
    (Action::Expand, 30.0),
    (Action::Visibility, 62.0),
    (Action::Reset, 94.0),
    (Action::Settings, 137.0),
    (Action::Toggle(QuickSetting::IdleAutoHide), 180.0),
    (Action::Toggle(QuickSetting::InteractionSounds), 212.0),
    (Action::Toggle(QuickSetting::ReduceMotion), 244.0),
    (Action::Invisible, 287.0),
    (Action::Restart, 319.0),
    (Action::Exit, 362.0),
];
pub const MIN_WIDTH: f64 = 236.0;
pub const HEIGHT: f64 = 396.0;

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
    checked: Option<Fade>,
    highlight: Fade,
    content: Fade,
    pressed: PressFade,
    spring: crate::motion::ButtonSpring,
}

#[derive(Default)]
pub struct Menu {
    pub focus: Option<Action>,
    pressed: Option<Action>,
    rows: [Row; ROWS.len()],
    pub reduced: bool,
    write_pending: bool,
    reset_disabled: bool,
    accent: Option<crate::canvas::Color>,
    until: f64,
}

impl Menu {
    pub fn sync_settings(&mut self, settings: &NotchSettings, pending: bool, now: f64) -> bool {
        let accent = SWATCHES
            .iter()
            .find(|s| s.0 == settings.accent_color)
            .unwrap_or(&SWATCHES[0])
            .1;
        let reset_disabled = settings.custom_notch_position.is_none();
        let changed = self.write_pending != pending
            || self.reset_disabled != reset_disabled
            || self.accent != Some(accent);
        self.write_pending = pending;
        self.reset_disabled = reset_disabled;
        self.accent = Some(accent);
        if self.focus.is_some_and(|action| !self.enabled(action)) {
            self.select(None, now);
        } else if self.pressed.is_some_and(|action| !self.enabled(action)) {
            self.cancel_press(now);
        }
        self.sync_switches(settings, now) || changed
    }

    fn sync_switches(&mut self, settings: &NotchSettings, now: f64) -> bool {
        let mut changed = false;
        let duration = self.durations().0;
        for ((action, _), row) in ROWS.into_iter().zip(&mut self.rows) {
            let Action::Toggle(setting) = action else {
                continue;
            };
            let enabled = setting.enabled(settings);
            let checked = row.checked.get_or_insert_with(|| Fade {
                from: f64::from(enabled),
                target: enabled,
                start: now,
            });
            if checked.target != enabled {
                checked.set(enabled, now, duration);
                self.until = now + duration;
                changed = true;
            }
        }
        changed
    }

    pub fn enabled(&self, action: Action) -> bool {
        match action {
            Action::Toggle(_) | Action::Invisible => !self.write_pending,
            Action::Reset => !self.reset_disabled && !self.write_pending,
            _ => true,
        }
    }

    fn ink(&self, action: Action) -> [u8; 3] {
        match action {
            Action::Exit if self.focus == Some(action) => [255, 105, 97],
            Action::Exit => [255, 69, 58],
            _ => WHITE,
        }
    }

    pub fn moving(&self, now: f64) -> bool {
        now < self.until || self.rows.iter().any(|row| row.spring.animating(now))
    }

    pub fn drag(&mut self, point: (f64, f64)) -> bool {
        self.rows.iter_mut().any(|row| row.spring.drag(point))
    }

    pub fn navigate(&mut self, reverse: bool, now: f64) {
        let index = ROWS.iter().position(|row| self.focus == Some(row.0));
        let last = ROWS.len() - 1;
        let step = if reverse { last } else { 1 };
        let mut next = index.unwrap_or(if reverse { 0 } else { last });
        for _ in ROWS {
            next = (next + step) % ROWS.len();
            let action = ROWS[next].0;
            if self.enabled(action) {
                self.select(Some(action), now);
                return;
            }
        }
    }

    pub fn select(&mut self, focus: Option<Action>, now: f64) {
        if self.focus != focus || self.pressed.is_some() {
            self.focus = focus;
            self.pressed = None;
            self.retarget(now);
        }
    }

    pub fn cancel_press(&mut self, now: f64) {
        if self.pressed.take().is_some() {
            self.retarget(now);
        }
    }

    pub fn hover(&mut self, focus: Option<Action>, now: f64) {
        if focus != self.focus {
            self.focus = focus;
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
            let down = focus && Some(action) == self.pressed;
            row.highlight.set(focus, now, motion);
            row.content.set(focus, now, opacity);
            row.pressed.set(down, now, opacity);
            row.spring.set(focus, down, (now, self.reduced));
        }
    }
}

pub struct State {
    pub hidden: bool,
    pub invisible: bool,
}

impl State {
    fn item(&self, action: Action) -> (&'static str, Option<u32>) {
        match action {
            Action::Expand => ("tray.expand", Some(0)),
            Action::Visibility if self.hidden => ("tray.show", Some(2)),
            Action::Visibility => ("tray.hide", Some(1)),
            Action::Reset => ("tray.reset", Some(3)),
            Action::Settings => ("tray.settings", Some(4)),
            Action::Toggle(QuickSetting::IdleAutoHide) => ("settings.idleAutoHide", None),
            Action::Toggle(QuickSetting::InteractionSounds) => ("settings.interactionSounds", None),
            Action::Toggle(QuickSetting::ReduceMotion) => ("tray.reduceMotion", None),
            Action::Invisible if self.invisible => ("settings.privacy.invisible.disable", Some(6)),
            Action::Invisible => ("settings.privacy.invisible.enable", Some(5)),
            Action::Restart => ("tray.restart", Some(7)),
            Action::Exit => ("tray.exit", Some(8)),
        }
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
    pub width: f64,
    pub scale: f64,
    font: Font,
    rtl: bool,
    items: [(String, Option<u32>); ROWS.len()],
}

fn label_insets(glyph: Option<u32>) -> (f64, f64) {
    if glyph.is_some() {
        (54.0, 40.0)
    } else {
        (26.0, 74.0)
    }
}

impl View {
    pub fn new(dpi: u32, locale: &LocaleService, state: &State, max_width: i32) -> Result<Self> {
        let items = ROWS.map(|(action, _)| {
            let (key, glyph) = state.item(action);
            (locale.get(key), glyph)
        });
        let rtl = vnotch_core::i18n::is_rtl_culture(&locale.current_culture());
        let mut font = Font::animated(dpi, Weight::Bold)?;
        font.set_rtl(rtl);
        let scale = f64::from(dpi) / 96.0;
        let mut width = MIN_WIDTH;
        for (label, glyph) in &items {
            let (left, right) = label_insets(*glyph);
            width = width.max(left + right + font.label(label, 13.0)?.advance / scale);
        }
        let alternate = State {
            hidden: !state.hidden,
            invisible: !state.invisible,
        };
        for action in [Action::Visibility, Action::Invisible] {
            let (key, glyph) = alternate.item(action);
            let (left, right) = label_insets(glyph);
            width = width.max(left + right + font.label(&locale.get(key), 13.0)?.advance / scale);
        }
        let width = width.min(f64::from(max_width) / scale);
        let size = |dip| u32::try_from(round_to_i32_ties_even(dip * scale));
        Ok(Self {
            image: RgbaImage::new(size(width)?, size(HEIGHT)?),
            width,
            scale,
            font,
            rtl,
            items,
        })
    }

    pub fn screen_hit(&self, x: i32, y: i32) -> Option<Action> {
        hit(
            self.width,
            f64::from(x) / self.scale,
            f64::from(y) / self.scale,
        )
    }

    pub(super) fn controls(&self) -> &RgbaImage {
        &self.image
    }

    pub fn opening(&mut self, menu: &Menu, (now, elapsed): (f64, f64)) -> Result<&RgbaImage> {
        let opacity = crate::render::byte(255.0 * ease(elapsed, menu.durations().1));
        let shell = crate::power_view::Shell::Taskbar {
            origin: (10.0, 8.0),
            opacity,
        };
        let size = (self.width - 20.0, HEIGHT - 20.0);
        crate::power_view::draw_shell(&mut self.image, size, self.scale, shell);
        if opacity != 0 {
            self.draw_rows(menu, now)?;
        }
        if opacity != 0 && opacity != 255 {
            for pixel in self.image.pixels_mut() {
                for channel in &mut pixel.0[..3] {
                    *channel =
                        ((u16::from(*channel) * u16::from(opacity) + 127) / 255).to_le_bytes()[0];
                }
            }
        }
        Ok(&self.image)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Draw icons, switches and labels with the same row geometry and press animation"
    )]
    fn draw_rows(&mut self, menu: &Menu, now: f64) -> Result<()> {
        let mut canvas = canvas(&mut self.image, &mut self.font, self.scale);
        separators(&mut canvas, self.width);
        let icons = system_tray_icons()?;
        let (motion, opacity) = menu.durations();
        for (index, (action, cy)) in ROWS.into_iter().enumerate() {
            let row = &menu.rows[index];
            let hover = row.highlight.value(now, motion);
            let button = row.spring.transform(now, 0.97);
            let zoom = button.scale;
            canvas.target.origin = (0.0, 0.0);
            let fade = 1.0 - 0.28 * row.pressed.value(now);
            let ink = menu.ink(action);
            let (sx, _) = crate::motion::liquid_axes(zoom);
            let scale_x = |x: f64| (x - self.width * 0.5) * sx + self.width * 0.5;
            let leading = |x: f64| if self.rtl { self.width - x } else { x };
            highlight(&mut canvas, action, (self.width, cy, button), fade * hover);
            canvas.target.origin = button.offset;
            let (label, glyph) = &self.items[index];
            let enabled = if menu.enabled(action) { 1.0 } else { 0.4 };
            let content = enabled * fade * (0.72 + 0.28 * row.content.value(now, opacity));
            canvas.target.opacity = content;
            if let Some(glyph) = *glyph {
                let size = icon_size(glyph, menu.reduced, hover);
                canvas.morph_icon(
                    size / 20.0,
                    (icons, glyph),
                    (scale_x(leading(35.0)), cy),
                    (zoom, 0.0, ink),
                );
            } else {
                let checked = row.checked.as_ref().is_some_and(|value| value.target);
                let on = if menu.reduced {
                    f64::from(checked)
                } else {
                    row.checked
                        .as_ref()
                        .map_or(0.0, |value| value.value(now, motion))
                };
                let thumb = if self.rtl { 1.0 - on } else { on };
                canvas.target.opacity = enabled * fade;
                crate::display_view::draw_menu_switch(
                    &mut canvas,
                    (
                        (scale_x(leading(self.width - 44.0)), cy),
                        crate::motion::ButtonTransform::scaled(zoom),
                    ),
                    (
                        menu.accent.unwrap_or(SWATCHES[0].1),
                        hover,
                        menu.focus == Some(action),
                    ),
                    (checked, on, 14.0 * thumb),
                );
                canvas.target.opacity = content;
            }
            #[expect(
                clippy::cast_possible_truncation,
                reason = "DirectWrite accepts a 32-bit em size between 12 and 13 DIP"
            )]
            let size = (13.0 * zoom) as f32;
            let (left, right) = label_insets(*glyph);
            let width = (self.width - left - right) * zoom;
            let mut x = scale_x(leading(left));
            if self.rtl {
                x -= (canvas.font.label(label, size)?.advance / self.scale).min(width);
            }
            canvas.menu_text(label, (x, cy, width), (size, ink))?;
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
    for y in [115.0, 158.0, 265.0, 340.0] {
        canvas.fill(
            [left, snap(y), right - left, snap(y + 1.0) - snap(y)],
            0.0,
            [64; 3],
        );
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
    (panel, cy, button): (f64, f64, crate::motion::ButtonTransform),
    intensity: f64,
) {
    if intensity <= 0.0 {
        return;
    }
    let zoom = button.scale;
    let rect = button.rect([16.0, cy - 15.0, panel - 32.0, 30.0]);
    let [x, y, width, height] = rect;
    let radius = button.radius(8.0);
    let danger = action == Action::Exit;
    let color = if danger { [255, 69, 58] } else { WHITE };
    if crate::canvas::GlassOverlay::active() {
        canvas.target.opacity = intensity * 24. / 255.;
        canvas.fill(rect, radius, color);
        return;
    }
    let rim = intensity * (if danger { 20.0 } else { 13.0 }) / 255.0;
    canvas.target.opacity = rim;
    canvas.fill(rect, radius, color);
    // WPF fills the inside of the border. Account for the outer pass
    // already covering the same black pixels under the inner fill.
    canvas.target.opacity = (intensity * 24.0 / 255.0 - rim) / (1.0 - rim);
    canvas.fill(
        [x + zoom, y + zoom, width - 2.0 * zoom, height - 2.0 * zoom],
        radius - zoom,
        color,
    );
}
