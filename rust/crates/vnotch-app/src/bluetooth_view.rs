//! Wireless devices and Bluetooth panels from MainWindow.BatteryMenu and `BluetoothMenuView`.
use crate::Result;
use crate::bluetooth::{Action, Device, Menu};
use crate::canvas::{Canvas, Color, Target, WHITE, tint};
use crate::clock::Clip;
use crate::menu_motion::{
    Highlight, HoverMap, PanelHeight, PressState, SCROLL, Scrollbar, Tween, draw_curved_rim,
    with_button,
};
use crate::motion::SoftSpring;
use crate::power_view::{LEFT, TOP, divider, shell};
use crate::settings_editor::SWATCHES;
use crate::text::{Font, Weight};
use image::{GrayImage, Luma, RgbaImage};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even as round;

const LINE: f64 = 15.513_333;
const SECONDARY: Color = [178; 3];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arabic_radio_and_scrollbar_move_with_the_language() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let menu = Menu::sample("Devices7");
        let mut view = View::new(120)?;
        for (language, radio, bar, opposite) in
            [("ar", 60.0, 48.0, 300.0), ("en", 300.0, 316.0, 60.0)]
        {
            locale.set_language(language);
            view.draw(&menu, &locale, "default")?;
            assert_eq!(view.hit(&menu, (radio, 46.0)), Some(Action::Radio));
            assert_eq!(view.hit(&menu, (opposite, 46.0)), None);
            let row = view.top + 24.0;
            assert!(view.scrollbar(&menu).unwrap().contains((bar, row)));
            assert_eq!(view.hit(&menu, (bar, row)), None);
            assert_eq!(view.hit(&menu, (180.0, row)), Some(Action::Device(0)));
        }
        Ok(())
    }

    #[test]
    fn entering_radio_page_measures_destination_before_the_shell_switch() -> Result<()> {
        let mut view = View::new(96)?;
        let locale = LocaleService::new(&[]);
        let radio = Menu::sample("Loading");
        view.draw(&Menu::sample("Wireless7"), &locale, "default")?;
        view.draw(&radio, &locale, "default")?;
        assert_eq!(view.height, view.size.target);
        Ok(())
    }

    #[test]
    fn scrollbar_hit_drag_page_and_line_follow_the_same_geometry() -> Result<()> {
        for (name, x) in [("Wireless7", 284.0), ("Devices7", 316.0)] {
            let mut menu = Menu::sample(name);
            let mut view = View::new(120)?;
            view.draw(&menu, &LocaleService::new(&[]), "default")?;
            let bar = view.scrollbar(&menu).unwrap();
            use crate::menu_motion::ScrollPress;
            let middle = view.top + menu.viewport() / 2.0;
            assert_eq!(view.hit(&menu, (x, middle)), None);
            assert!(bar.contains((x, middle)));
            assert!(!bar.contains((x - SCROLL, middle)));
            let ScrollPress::Grip(grip) = bar.press(middle) else {
                panic!("thumb")
            };
            menu.scroll(bar.drag(grip, middle + 500.0) - menu.offset);
            assert_eq!(menu.offset, menu.extent() - menu.viewport());
            let end = view.scrollbar(&menu).unwrap();
            assert_eq!(
                end.press(view.top + SCROLL + 1.0),
                ScrollPress::Move(-menu.viewport())
            );
            assert_eq!(
                bar.press(view.top + menu.viewport() - 1.0),
                ScrollPress::Move(16.0)
            );
            menu.scroll(bar.drag(grip, middle - 100.0) - menu.offset);
            assert_eq!(menu.offset, 0.0);
            menu.devices.truncate(3);
            assert!(view.scrollbar(&menu).is_none());
        }
        Ok(())
    }

    #[test]
    fn scrolled_rows_keep_their_identity_above_the_fixed_actions() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::sample("Wireless7");
        let mut view = View::new(96)?;
        view.draw(&menu, &locale, "default")?;
        assert_eq!(view.hit(&menu, (85.0, 44.0)), Some(Action::Device(0)));
        menu.scroll(100.0);
        assert_eq!(view.hit(&menu, (85.0, 44.0)), Some(Action::Device(1)));
        assert_eq!(view.hit(&menu, (85.0, 289.0)), Some(Action::Open));
        assert_eq!(view.hit(&menu, (85.0, 325.0)), Some(Action::Settings));
        Ok(())
    }

    #[test]
    fn radio_toggle_and_settings_press_animate_and_settle() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::sample("Devices3");
        let mut view = View::new(120)?;
        view.draw(&menu, &locale, "default")?;
        assert!(!view.moving());
        menu.radio = false;
        menu.focus = Some(Action::Settings);
        view.set_pressed(Some(Action::Settings), false);
        view.draw(&menu, &locale, "default")?;
        assert!(view.moving());
        view.advance(0.05, false);
        assert!(view.controls.thumb() > 0.0 && view.controls.thumb() < 18.0);
        let (scale, alpha) = view.controls.press.pose(Action::Settings);
        assert!(scale < 1.0 && alpha < 1.0);
        view.set_pressed(None, false);
        menu.focus = None;
        view.draw(&menu, &locale, "default")?;
        for _ in 0..30 {
            view.advance(1.0 / 60.0, false);
        }
        assert!(!view.moving());
        assert!((view.controls.thumb()).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn reduced_motion_snaps_radio_toggle_and_page_switch_clears_highlight() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut wireless = Menu::sample("Wireless3");
        let mut view = View::new(120)?;
        view.draw(&wireless, &locale, "default")?;
        wireless.focus = Some(Action::Open);
        view.draw(&wireless, &locale, "default")?;
        assert!(view.highlight.moving);
        let mut devices = Menu::sample("Devices3");
        view.draw(&devices, &locale, "default")?;
        assert!(!view.highlight.moving);
        devices.radio = false;
        devices.focus = Some(Action::Settings);
        view.set_pressed(Some(Action::Settings), false);
        view.draw(&devices, &locale, "default")?;
        assert!(view.moving());
        view.advance(0.016, true);
        assert!((view.controls.thumb()).abs() < 1e-6);
        assert!((view.controls.press.pose(Action::Settings).0 - 1.0).abs() < 1e-6);
        view.advance(0.064, true);
        assert!(!view.moving());
        Ok(())
    }

    #[test]
    fn radio_disabled_opacity_fades_over_140ms_and_80ms_reduced() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut devices = Menu::sample("Devices3");
        let mut view = View::new(120)?;
        view.draw(&devices, &locale, "default")?;
        assert!(!view.moving());
        assert!((view.controls.radio_enabled.value() - 1.0).abs() < 1e-6);
        devices.available = false;
        view.draw(&devices, &locale, "default")?;
        assert!(view.moving());
        view.advance(0.070, false);
        let mid = view.controls.radio_enabled.value();
        assert!(mid > 0.4 && mid < 1.0);
        view.advance(0.070, false);
        assert!((view.controls.radio_enabled.value() - 0.4).abs() < 1e-6);
        devices.available = true;
        view.draw(&devices, &locale, "default")?;
        view.advance(0.040, true);
        let mid_red = view.controls.radio_enabled.value();
        assert!(mid_red > 0.4 && mid_red < 1.0);
        view.advance(0.040, true);
        assert!((view.controls.radio_enabled.value() - 1.0).abs() < 1e-6);
        assert!(!view.moving());
        Ok(())
    }

    #[test]
    fn wireless_device_highlight_clips_to_viewport_and_insets_for_ltr_and_rtl_scrollbar()
    -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::sample("Wireless7");
        menu.scroll(24.0);
        menu.focus = Some(Action::Device(0));
        let mut view = View::new(96)?;
        view.set_keyboard(true);
        for (lang, bar_x, pill_x) in [("en", 282_u32, 38_u32), ("ar", 38_u32, 282_u32)] {
            locale.set_language(lang);
            view.draw(&menu, &locale, "default")?;
            let above = view.image.get_pixel(120, 22);
            let inside = view.image.get_pixel(120, 28);
            let pill_edge = view.image.get_pixel(pill_x, 28);
            let bar = view.image.get_pixel(bar_x, 28);
            assert!(above[0] < 20, "{lang} leaked above viewport: {above:?}");
            assert!(inside[0] >= 50, "{lang} missing highlight: {inside:?}");
            assert!(
                (50..120).contains(&pill_edge[0]),
                "{lang} pill edge wrong: {pill_edge:?}"
            );
            assert!(bar[0] >= 200, "{lang} scrollbar obscured: {bar:?}");
        }
        Ok(())
    }
}

struct Controls {
    hover: HoverMap<Action>,
    press: PressState<Action>,
    radio_color: Tween,
    radio_enabled: Tween,
    thumb_start: f64,
    thumb_elapsed: f64,
    radio_on: bool,
    wireless_page: bool,
    spring: SoftSpring,
    initialized: bool,
}

impl Controls {
    const THUMB_DUR: f64 = 0.220;

    fn new() -> Result<Self> {
        Ok(Self {
            hover: HoverMap::default(),
            press: PressState::default(),
            radio_color: Tween::new(0.0),
            radio_enabled: Tween::new(0.4),
            thumb_start: 0.0,
            thumb_elapsed: Self::THUMB_DUR,
            radio_on: false,
            wireless_page: false,
            spring: SoftSpring::new()?,
            initialized: false,
        })
    }

    fn thumb(&self) -> f64 {
        let target = if self.radio_on { 18.0 } else { 0.0 };
        let eased = self.spring.ease_out(self.thumb_elapsed / Self::THUMB_DUR);
        self.thumb_start + (target - self.thumb_start) * eased
    }

    fn sync(&mut self, menu: &Menu, keyboard: bool) {
        let radio_alpha = if menu.available { 1.0 } else { 0.4 };
        if self.initialized && self.wireless_page == menu.wireless {
            if self.radio_on != menu.radio {
                self.thumb_start = self.thumb();
                self.radio_on = menu.radio;
                self.thumb_elapsed = 0.0;
                self.radio_color.set(f64::from(menu.radio), 0.180);
            }
            self.radio_enabled.set(radio_alpha, 0.140);
            if keyboard {
                self.press.hover(None);
                self.hover.snap(menu.focus);
            } else {
                self.hover.select(menu.focus, 0.150);
                self.press.hover(menu.focus);
            }
        } else {
            self.initialized = true;
            self.wireless_page = menu.wireless;
            self.radio_on = menu.radio;
            self.thumb_start = if menu.radio { 18.0 } else { 0.0 };
            self.thumb_elapsed = Self::THUMB_DUR;
            self.radio_color.snap(f64::from(menu.radio));
            self.radio_enabled.snap(radio_alpha);
            self.hover.snap(menu.focus);
            self.press.snap_clear();
        }
    }

    fn set_pressed(&mut self, action: Option<Action>, wireless: bool) {
        let params = match action {
            Some(Action::Radio) => (0.94, 0.92),
            Some(Action::Settings) if !wireless => (0.98, 0.78),
            Some(_) => (0.985, 0.70),
            None => (1.0, 1.0),
        };
        self.press.set(action, params);
    }

    fn advance_reduced(&mut self, seconds: f64, reduced: bool) {
        self.hover.advance(seconds, reduced);
        self.press.advance(seconds, reduced);
        self.radio_enabled.advance_opacity(seconds, reduced);
        if reduced {
            self.radio_color.snap(self.radio_color.target());
            self.thumb_elapsed = Self::THUMB_DUR;
        } else {
            self.radio_color.advance(seconds);
            self.thumb_elapsed = (self.thumb_elapsed + seconds).min(Self::THUMB_DUR);
        }
    }

    fn moving(&self) -> bool {
        self.hover.moving()
            || self.press.moving()
            || self.radio_color.moving()
            || self.radio_enabled.moving()
            || self.thumb_elapsed < Self::THUMB_DUR
    }
}

pub struct View {
    pub image: RgbaImage,
    pub height: f64,
    scale: f64,
    size: PanelHeight,
    highlight: Highlight,
    controls: Controls,
    bold: Font,
    semi: Font,
    pub top: f64,
    footer: f64,
    rtl: bool,
    keyboard_focus: bool,
    highlight_in_list: bool,
}

static BLUETOOTH_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();
static BLUETOOTH_ICONS_RTL: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

pub(crate) fn mirrored_atlas(source: &GrayImage) -> GrayImage {
    let mut mirrored = source.clone();
    for icon in mirrored.as_mut().as_chunks_mut::<80>().0 {
        icon.reverse();
    }
    mirrored
}

pub(crate) fn bluetooth_icons(rtl: bool) -> Result<&'static GrayImage> {
    let base = if let Some(cached) = BLUETOOTH_ICONS.get() {
        cached
    } else {
        let decoded = atlas(include_bytes!("bluetooth-icons.png"))?;
        BLUETOOTH_ICONS.get_or_init(|| decoded)
    };
    if !rtl {
        return Ok(base);
    }
    Ok(BLUETOOTH_ICONS_RTL.get_or_init(|| mirrored_atlas(base)))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    BLUETOOTH_ICONS.get().is_some()
}

pub fn atlas(bytes: &[u8]) -> Result<GrayImage> {
    let data = image::load_from_memory(bytes)?.into_rgba8();
    Ok(GrayImage::from_fn(data.width(), 80, |x, y| {
        Luma([data.get_pixel(x, y)[3]])
    }))
}

impl View {
    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            image: RgbaImage::new(0, 0),
            height: 0.0,
            scale: f64::from(dpi) / 96.0,
            size: PanelHeight::default(),
            highlight: Highlight::default(),
            controls: Controls::new()?,
            bold: Font::menu(dpi, Weight::Bold)?,
            semi: Font::menu(dpi, Weight::Semibold)?,
            top: 0.0,
            footer: 0.0,
            rtl: false,
            keyboard_focus: false,
            highlight_in_list: false,
        })
    }

    pub fn set_morphing(&mut self, morphing: bool) {
        self.size.set_bypass(morphing);
    }

    pub fn set_highlight_latch(&mut self, latched: bool) -> bool {
        self.highlight.set_latch(latched)
    }

    pub fn set_keyboard(&mut self, keyboard: bool) {
        self.keyboard_focus = keyboard;
    }
    pub fn scrollbar(&self, menu: &Menu) -> Option<Scrollbar> {
        let inset = if menu.wireless { 6.0 } else { 16.0 };
        let x = if self.rtl {
            inset
        } else {
            menu.width() - SCROLL - inset
        };
        Scrollbar::new((x, self.top), (menu.viewport(), menu.extent()), menu.offset)
    }

    pub fn hit(&self, menu: &Menu, (x, y): (f64, f64)) -> Option<Action> {
        if !(LEFT + 6.0..LEFT + menu.width() - 6.0).contains(&x) || y > TOP + self.height - 1.0 {
            return None;
        }
        if menu.wireless {
            if (self.footer..self.footer + 72.0).contains(&y) {
                return Some(if y < self.footer + 36.0 {
                    Action::Open
                } else {
                    Action::Settings
                });
            }
        } else {
            let start = if self.rtl {
                LEFT * 2.0 + menu.width() - x
            } else {
                x
            };
            if (280.0..326.0).contains(&start) && (32.0..60.0).contains(&y) && menu.available {
                return Some(Action::Radio);
            }
            if (40.0..326.0).contains(&x) && (70.0..109.513_333).contains(&y) {
                return Some(Action::Settings);
            }
        }
        if !(self.top..self.top + menu.viewport()).contains(&y)
            || self.scrollbar(menu).is_some_and(|bar| bar.contains((x, y)))
            || (!menu.wireless && !(40.0..326.0).contains(&x))
        {
            return None;
        }
        let index = round(((y - self.top + menu.offset) / menu.row()).floor());
        Some(Action::Device(usize::try_from(index).ok()?))
    }
    pub fn drag_button(&mut self, point: (f64, f64)) -> bool {
        self.controls.press.drag(point)
    }

    pub fn set_pressed(&mut self, action: Option<Action>, wireless: bool) {
        self.controls.set_pressed(action, wireless);
    }
    pub fn moving(&self) -> bool {
        self.size.moving() || self.highlight.moving || self.controls.moving()
    }
    pub fn advance(&mut self, seconds: f64, reduced: bool) {
        self.highlight.advance(seconds, reduced);
        self.controls.advance_reduced(seconds, reduced);
        self.size.advance(seconds / 1.75, reduced);
    }
    #[expect(
        clippy::too_many_lines,
        reason = "Measure both menus with the same DPI rounding and viewport policy"
    )]
    fn measure(&mut self, menu: &Menu, locale: &LocaleService) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        if menu.wireless {
            self.top = 26.0;
            if menu.devices.is_empty() {
                lines = self.semi.wrap_lines(
                    &locale.get("battery.wireless.empty"),
                    242.0 * self.scale,
                    12.0,
                )?;
            }
            let list = if lines.is_empty() {
                menu.viewport()
            } else {
                15.0 + 14.32 * f64::from(u32::try_from(lines.len())?)
            };
            self.footer = 41.0 + list;
            self.height = self.size.resolve(self.footer + 58.0);
        } else {
            if let Some(key) = menu.error.or_else(|| {
                (menu.devices.is_empty() && !menu.loading).then_some("bluetooth.menu.empty")
            }) {
                lines = self
                    .bold
                    .wrap_lines(&locale.get(key), 282.0 * self.scale, 13.0)?;
            }
            let count = u32::try_from(lines.len())?;
            let status = if count > 0 || menu.devices.is_empty() {
                10.0 + LINE * f64::from(count.max(1))
            } else {
                0.0
            };
            self.top = 145.026_667 + status;
            self.height = self.size.resolve(self.top + menu.viewport() - 9.0);
        }
        let width = u32::try_from(round((menu.width() + LEFT * 2.0) * self.scale))?;
        let height = u32::try_from(round((self.height.ceil() + 44.0) * self.scale))?;
        if self.image.dimensions() != (width, height) {
            self.image = RgbaImage::new(width, height);
        }
        Ok(lines)
    }
    #[expect(
        clippy::too_many_lines,
        reason = "The list and fixed actions share a single clipped surface"
    )]
    pub fn draw(&mut self, menu: &Menu, locale: &LocaleService, accent: &str) -> Result<()> {
        let rtl = vnotch_core::i18n::is_rtl_culture(&locale.current_culture());
        self.rtl = rtl;
        self.bold.set_rtl(self.rtl);
        self.semi.set_rtl(self.rtl);
        if self.controls.initialized && self.controls.wireless_page != menu.wireless {
            // The shell handoff already animates page size. Only live updates need a height spring.
            self.size = PanelHeight::default();
        }
        let lines = self.measure(menu, locale)?;
        self.controls.sync(menu, self.keyboard_focus);
        let scroll = self.scrollbar(menu);
        let scale = self.scale;
        shell(&mut self.image, menu.width(), self.height, scale);
        let clip = Clip {
            left: 0,
            right: self.image.width(),
            top: 0,
            bottom: u32::try_from(round(((TOP + self.height - 1.0) * scale).floor()))?,
        };
        let wireless_in_list = self.prepare_highlight(menu)?;
        let mut canvas = Canvas {
            target: Target {
                image: &mut self.image,
                scale,
                clip,
                origin: (LEFT, 0.0),
                opacity: 1.0,
            },
            font: &mut self.bold,
        };
        let accent = SWATCHES
            .iter()
            .find(|s| s.0 == accent)
            .unwrap_or(&SWATCHES[0])
            .1;
        let icons = bluetooth_icons(self.rtl)?;
        let style = Style {
            locale,
            menu,
            controls: &self.controls,
            keyboard_focus: self.keyboard_focus,
            icons,
            rtl: self.rtl,
            accent,
        };
        if menu.wireless {
            draw_wireless_highlight(
                (&self.highlight, self.controls.press.highlight()),
                &mut canvas,
                (self.top, self.scale, self.rtl),
                (menu, wireless_in_list, scroll.is_some()),
            )?;
            let gear = crate::power_view::power_icons(self.rtl)?;
            style.actions(&mut canvas, self.footer, gear)?;
            let mut empty = canvas.with_font(&mut self.semi);
            let mut y = 38.16;
            for line in lines {
                style.leading(&mut empty, &line, (16.0, y, 242.0), (12.0, SECONDARY))?;
                y += 14.32;
            }
        } else {
            style.header(&mut canvas.with_font(&mut self.semi))?;
            if menu.loading {
                style.trailing(
                    &mut canvas,
                    &locale.get("bluetooth.menu.loading"),
                    (300.0, 130.27),
                    (11.0, [115; 3]),
                )?;
            }
            let mut y = 147.026_667 + LINE / 2.0;
            for line in lines {
                style.leading(&mut canvas, &line, (18.0, y, 282.0), (13.0, SECONDARY))?;
                y += LINE;
            }
        }
        let mut list = canvas.with_font(&mut self.semi);
        list.target.clip.top = u32::try_from(round(self.top * scale))?;
        list.target.clip.bottom = clip
            .bottom
            .min(u32::try_from(round((self.top + menu.viewport()) * scale))?);
        let mut y = self.top - menu.offset;
        for (i, device) in menu.devices.iter().enumerate() {
            if y >= self.top + menu.viewport() {
                break;
            }
            if y + menu.row() > self.top {
                if menu.wireless {
                    style.wireless(&mut list, (i, y), device)?;
                } else {
                    style.device(&mut list, (i, y), device)?;
                }
            }
            y += menu.row();
        }
        if let Some(bar) = scroll {
            bar.draw(&mut list);
        }
        if !menu.wireless {
            canvas.target.clip = list.target.clip;
            let mut y = self.top - menu.offset + 33.076_667;
            for (i, device) in menu.devices.iter().enumerate() {
                if y > self.top + menu.viewport() + 7.0 {
                    break;
                }
                if y >= self.top - 7.0 {
                    let (button_transform, press_alpha) =
                        self.controls.press.visual(Action::Device(i));
                    canvas.target.opacity = press_alpha;
                    with_button(
                        &mut canvas,
                        (menu.width() * 0.5, y - 9.256_667),
                        button_transform,
                        |canvas| {
                            style.leading(
                                canvas,
                                &locale.get(device.status()),
                                (61.0, y, 166.0),
                                (11.0, SECONDARY),
                            )
                        },
                    )?;
                    canvas.target.opacity = 1.0;
                }
                y += menu.row();
            }
        }
        Ok(())
    }

    fn wireless_focus_y(&self, menu: &Menu) -> Result<Option<f64>> {
        Ok(match menu.focus {
            Some(Action::Open) => Some(self.footer),
            Some(Action::Settings) => Some(self.footer + 36.0),
            Some(Action::Device(i)) => {
                Some(self.top + f64::from(u32::try_from(i)?) * 36.0 - menu.offset)
            }
            _ => None,
        })
    }

    fn prepare_highlight(&mut self, menu: &Menu) -> Result<bool> {
        if !menu.wireless {
            self.highlight.select(None, true);
            return Ok(false);
        }
        if menu.focus.is_some() {
            self.highlight_in_list = matches!(menu.focus, Some(Action::Device(_)));
        }
        let y = self.wireless_focus_y(menu)?;
        self.highlight
            .select(y.map(|top| (top - 25.0, 34.0)), self.keyboard_focus);
        Ok(matches!(menu.focus, Some(Action::Device(_)))
            || (menu.focus.is_none() && self.highlight_in_list))
    }
}

fn draw_wireless_highlight(
    (highlight, button): (&Highlight, crate::motion::ButtonTransform),
    canvas: &mut Canvas<'_>,
    (top, scale, rtl): (f64, f64, bool),
    (menu, in_list, has_scroll): (&Menu, bool, bool),
) -> Result<()> {
    if !in_list {
        highlight.draw(canvas, (menu.width(), 0.0), button);
        return Ok(());
    }
    let (saved_clip, saved_origin) = (canvas.target.clip, canvas.target.origin);
    canvas.target.clip.top = u32::try_from(round(top * scale))?;
    canvas.target.clip.bottom = saved_clip
        .bottom
        .min(u32::try_from(round((top + menu.viewport()) * scale))?);
    let width = if has_scroll {
        canvas.target.origin.0 += f64::from(rtl) * SCROLL;
        menu.width() - SCROLL
    } else {
        menu.width()
    };
    highlight.draw(canvas, (width, 0.0), button);
    (canvas.target.clip, canvas.target.origin) = (saved_clip, saved_origin);
    Ok(())
}

struct Style<'a> {
    menu: &'a Menu,
    locale: &'a LocaleService,
    controls: &'a Controls,
    keyboard_focus: bool,
    icons: &'a GrayImage,
    accent: Color,
    rtl: bool,
}

impl Style<'_> {
    fn x(&self, start: f64, width: f64) -> f64 {
        if self.rtl {
            self.menu.width() - start - width
        } else {
            start
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Same text, box and font parameters as Canvas::menu_text"
    )]
    fn leading(
        &self,
        canvas: &mut Canvas<'_>,
        value: &str,
        (start, y, max): (f64, f64, f64),
        style: (f32, Color),
    ) -> Result<()> {
        if !self.rtl {
            return canvas.menu_text(value, (start, y, max), style);
        }
        let text = canvas.trimmed(value, max, style.0)?;
        if text.is_empty() {
            return Ok(());
        }
        let width = canvas.font.label(&text, style.0)?.advance / canvas.target.scale;
        canvas.menu_text(&text, (self.x(start, width), y, width + 0.01), style)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Same text, box and font parameters as Canvas::menu_text"
    )]
    fn trailing(
        &self,
        canvas: &mut Canvas<'_>,
        label: &str,
        (x, y): (f64, f64),
        style: (f32, Color),
    ) -> Result<f64> {
        if label.is_empty() {
            return Ok(x);
        }
        let width = (canvas.font.label(label, style.0)?.advance / canvas.target.scale).min(120.0);
        self.leading(canvas, label, (x - width, y, width + 0.01), style)?;
        Ok(x - width)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Render the radio and its associated settings row"
    )]
    fn header(&self, canvas: &mut Canvas<'_>) -> Result<()> {
        let menu = self.menu;
        self.leading(
            canvas,
            &self.locale.get("spotlight.system.bluetooth"),
            (18.0, 46.0, 238.0),
            (13.0, WHITE),
        )?;
        let radio_t = self.controls.radio_color.value();
        let radio_focus =
            f64::from(self.keyboard_focus && menu.available && menu.focus == Some(Action::Radio));
        let (radio_transform, _) = self.controls.press.visual(Action::Radio);
        let thumb = self.controls.thumb();
        let radio_left = self.x(256.0, 46.0);
        canvas.target.opacity = self.controls.radio_enabled.value();
        let radio = [radio_left, 32.0, 46.0, 28.0];
        let bounds = radio_transform.rect(radio);
        canvas.group(bounds, |c| {
            if radio_focus > 1e-4 {
                draw_curved_rim(c, bounds, (bounds[3] * 0.5, 1.0), (WHITE, radio_focus));
            }
            let track = radio_transform.child_rect(radio, [self.x(258.0, 42.0), 34.0, 42.0, 24.0]);
            c.fill(track, track[3] * 0.5, tint([64; 3], self.accent, radio_t));
            let knob = crate::motion::liquid_thumb(
                [self.x(261.0 + thumb, 18.0), 37.0, 18.0, 18.0],
                thumb / 18.0,
            );
            let knob = radio_transform.child_rect(radio, knob);
            c.fill(
                knob,
                knob[2].min(knob[3]) * 0.5,
                tint(WHITE, [34, 37, 45], radio_t),
            );
        });
        canvas.target.opacity = 1.0;
        let settings_hover = self.controls.hover.value(Action::Settings);
        let (settings_transform, set_alpha) = self.controls.press.visual(Action::Settings);
        for top in [69.0, 109.513_333] {
            canvas.fill([16.0, top, 286.0, 1.0], 0.0, [38; 3]);
        }
        canvas.target.opacity = set_alpha;
        if settings_hover > 1e-4 {
            canvas.fill(
                settings_transform.rect([16.0, 70.0, 286.0, 39.513_333]),
                settings_transform.radius(6.0),
                tint([0; 3], [18; 3], settings_hover),
            );
        }
        with_button(
            canvas,
            (self.menu.width() * 0.5, 89.756_667),
            settings_transform,
            |canvas| -> Result<()> {
                self.leading(
                    canvas,
                    &self.locale.get("battery.wireless.bluetoothSettings"),
                    (19.0, 89.756_667, 280.0),
                    (13.0, WHITE),
                )
            },
        )?;
        canvas.target.opacity = 1.0;
        self.leading(
            canvas,
            &self.locale.get("bluetooth.menu.devices"),
            (18.0, 130.27, 190.0),
            (13.0, WHITE),
        )
    }
    fn actions(&self, canvas: &mut Canvas<'_>, footer: f64, gear: &GrayImage) -> Result<()> {
        divider(canvas, 274.0, footer - 15.0);
        let rows = [
            (
                footer + 18.0,
                Action::Open,
                "spotlight.system.bluetooth",
                (self.icons, 14),
            ),
            (
                footer + 54.0,
                Action::Settings,
                "battery.wireless.bluetoothSettings",
                (gear, 4),
            ),
        ];
        for (y, action, key, glyph) in rows {
            self.action_row(canvas, (y, action, key), glyph)?;
        }
        Ok(())
    }

    fn action_row(
        &self,
        canvas: &mut Canvas<'_>,
        (y, action, key): (f64, Action, &str),
        glyph: (&GrayImage, u32),
    ) -> Result<()> {
        let hover_t = self.controls.hover.value(action);
        let (button_transform, press_alpha) = self.controls.press.visual(action);
        let (rect, center) = crate::menu_motion::row_badge(
            button_transform,
            (137.0, self.x(30.0, 0.0), y),
            (24.0, button_transform.scale),
        );
        canvas.target.opacity = press_alpha * 32.0 / 255.0;
        canvas.fill(rect, rect[2].min(rect[3]) * 0.5, WHITE);
        canvas.target.opacity = press_alpha * (0.45 + 0.55 * hover_t);
        canvas.morph_icon(1.0, glyph, center, (button_transform.scale, 0.0, WHITE));
        let out = with_button(
            canvas,
            (137.0, y),
            button_transform,
            |canvas| -> Result<()> {
                canvas.target.opacity = press_alpha;
                self.leading(
                    canvas,
                    &self.locale.get(key),
                    (52.0, y, 192.0),
                    (13.0, WHITE),
                )
            },
        );
        canvas.target.opacity = 1.0;
        out
    }

    fn device_opacity(&self, index: usize) -> f64 {
        0.45 + 0.55 * self.controls.hover.value(Action::Device(index))
    }

    fn value_edge(&self) -> f64 {
        let end = self.menu.width() - 18.0;
        if self.menu.extent() > self.menu.viewport() {
            end - SCROLL
        } else {
            end
        }
    }

    fn wireless(
        &self,
        canvas: &mut Canvas<'_>,
        (index, top): (usize, f64),
        device: &Device,
    ) -> Result<()> {
        let y = top + 18.0;
        let (button_transform, press_alpha) = self.controls.press.visual(Action::Device(index));
        let ink = if device.asleep { SECONDARY } else { WHITE };
        let (rect, center) = crate::menu_motion::row_badge(
            button_transform,
            (self.menu.width() * 0.5, self.x(30.0, 0.0), y),
            (24.0, button_transform.scale),
        );
        canvas.target.opacity = press_alpha * 32.0 / 255.0;
        canvas.fill(rect, rect[2].min(rect[3]) * 0.5, WHITE);
        canvas.target.opacity = press_alpha * self.device_opacity(index);
        canvas.morph_icon(
            1.0,
            (self.icons, device.kind as u32),
            center,
            (button_transform.scale, 0.0, ink),
        );
        let out = with_button(
            canvas,
            (self.menu.width() * 0.5, y),
            button_transform,
            |canvas| self.wireless_row(canvas, (ink, y, press_alpha), device),
        );
        canvas.target.opacity = 1.0;
        out
    }

    fn wireless_row(
        &self,
        canvas: &mut Canvas<'_>,
        (ink, y, alpha): (Color, f64, f64),
        device: &Device,
    ) -> Result<()> {
        let color = wireless_color(device);
        canvas.target.opacity = alpha;
        let x = self.trailing(
            canvas,
            &device.value(self.locale, true),
            (self.value_edge(), y),
            (12.0, color),
        )?;
        self.leading(
            canvas,
            &device.title(self.locale),
            (52.0, y, x - 64.0),
            (13.0, ink),
        )
    }

    fn device(
        &self,
        canvas: &mut Canvas<'_>,
        (index, top): (usize, f64),
        device: &Device,
    ) -> Result<()> {
        let y = top + 23.82;
        let (button_transform, press_alpha) = self.controls.press.visual(Action::Device(index));
        self.device_badge(
            canvas,
            (index, top, press_alpha),
            (device.kind as u32, button_transform),
        );
        let out = with_button(
            canvas,
            (self.menu.width() * 0.5, y),
            button_transform,
            |canvas| self.device_row(canvas, (top, press_alpha), device),
        );
        canvas.target.opacity = 1.0;
        out
    }

    fn device_row(
        &self,
        canvas: &mut Canvas<'_>,
        (top, alpha): (f64, f64),
        device: &Device,
    ) -> Result<()> {
        let y = top + 23.82;
        canvas.target.opacity = alpha;
        let color = if device.percent.is_some_and(|v| v <= 20) {
            [255, 69, 0]
        } else {
            WHITE
        };
        let x = self.trailing(
            canvas,
            &device.value(self.locale, false),
            (self.value_edge(), y),
            (13.0, color),
        )?;
        self.leading(
            canvas,
            &device.title(self.locale),
            (61.0, top + 15.756_667, x - 70.0),
            (13.0, WHITE),
        )
    }

    fn device_badge(
        &self,
        canvas: &mut Canvas<'_>,
        (index, top, alpha): (usize, f64, f64),
        (kind, button): (u32, crate::motion::ButtonTransform),
    ) {
        let y = top + 23.82;
        let (rect, center) = crate::menu_motion::row_badge(
            button,
            (self.menu.width() * 0.5, self.x(36.0, 0.0), y),
            (30.0, button.scale),
        );
        canvas.target.opacity = alpha;
        canvas.fill(rect, rect[2].min(rect[3]) * 0.5, self.accent);
        canvas.target.opacity = alpha * self.device_opacity(index);
        canvas.morph_icon(
            1.0,
            (self.icons, 7 + kind),
            center,
            (button.scale, 0.0, [34, 37, 45]),
        );
    }
}

fn wireless_color(device: &Device) -> Color {
    if device.asleep {
        SECONDARY
    } else if device.charging {
        [48, 209, 88]
    } else if device.percent <= Some(20) && device.percent.is_some() {
        [255, 59, 48]
    } else {
        WHITE
    }
}
