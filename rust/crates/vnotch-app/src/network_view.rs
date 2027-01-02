//! `StatusBarMenuHostStyle` and `StatusBarMenuItemStyle` in MainWindow.xaml.
use crate::Result;
use crate::canvas::{Canvas, Color, GlassOverlay, HISTORY_SECONDARY, Target, WHITE, tint};
use crate::clock::Clip;
use crate::menu_motion::{
    CheckedFades, Highlight, HoverMap, PanelHeight, PressState, SCROLL, Scrollbar, stable_key,
    with_button,
};
use crate::network::{Action, Icon, Page, Row, Snapshot};
use crate::power_view::{LEFT, TOP, divider, shell};
use crate::render::byte;
use crate::settings_editor::SWATCHES;
use crate::text::{Font, Weight};
use image::{GrayImage, Luma, RgbaImage};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even as round;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshing_menu_keeps_focus_and_animates_height_without_moving_hits() -> Result<()> {
        let sample = crate::network::sample();
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &Snapshot::default(), &locale, true);
        let mut view = View::new(120)?;
        menu.navigate(true);
        let last = menu.selected().cloned();
        view.draw(&menu, &locale, "default")?;
        let start = view.height;
        menu.update(sample.rows(Page::Network, &locale, true));
        assert_eq!(last.as_ref(), menu.selected());
        view.draw(&menu, &locale, "default")?;
        assert_eq!(start, view.height);
        assert!(view.animating());
        let bottom = (LEFT + 40.0, TOP + menu.top(menu.rows.len() - 1) + 12.0);
        assert_eq!(view.hit(&menu, bottom), None);
        for _ in 0..60 {
            view.advance(1.0 / 60.0);
            view.draw(&menu, &locale, "default")?;
        }
        assert!(view.height > start);
        assert!(!view.animating());
        assert_eq!(view.hit(&menu, bottom), menu.focus);
        Ok(())
    }

    #[test]
    fn keyboard_scroll_reaches_last_row_and_skips_disabled_items() -> Result<()> {
        let mut data = crate::network::sample();
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &data, &locale, true);
        menu.navigate(false);
        menu.navigate(false);
        menu.navigate(false);
        assert_eq!(menu.selected(), Some(&Action::Open(Page::Wifi)));
        data.status.wifi_networks.resize(12, Default::default());
        let mut sub = Menu::new(Page::Wifi, &data, &locale, true);
        let mut view = View::new(120)?;
        view.draw(&sub, &locale, "default")?;
        assert_eq!(view.height, 392.0);
        sub.navigate(true);
        assert!(sub.scroll > 0.0);
        assert_eq!(sub.hit((LEFT + 32.0, TOP + 370.0), view.width), sub.focus);
        assert_eq!(sub.hit((LEFT + 32.0, TOP + 400.0), view.width), None);
        Ok(())
    }

    #[test]
    fn refresh_keeps_focus_on_the_same_wifi_row_when_it_becomes_connected() {
        let mut data = crate::network::sample();
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Wifi, &data, &locale, false);
        menu.focus = Some(1);
        data.status.wifi_networks[0].connected = false;
        data.status.wifi_networks[1].connected = true;
        menu.update(data.rows(Page::Wifi, &locale, false));
        assert_eq!(menu.focus, Some(1));
        assert_eq!(menu.selected(), Some(&Action::Selected));
    }

    #[test]
    fn wifi_scrollbar_does_not_activate_rows_and_keys_reveal_the_target() -> Result<()> {
        let mut data = crate::network::sample();
        data.status.wifi_networks.resize(24, Default::default());
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Wifi, &data, &locale, true);
        let mut view = View::new(96)?;
        view.draw(&menu, &locale, "default")?;
        assert_eq!(
            view.hit(&menu, (LEFT + view.width - 10.0, TOP + 50.0)),
            None
        );
        menu.edge(true);
        assert_eq!(menu.scroll_value(), menu.max_scroll());
        menu.page_by(false);
        assert!(menu.scroll_value() < menu.max_scroll());
        assert!(menu.top(menu.focus.unwrap()) >= 6.0);
        menu.edge(false);
        assert_eq!(menu.scroll_value(), 0.0);
        assert_eq!(menu.focus, Some(0));
        Ok(())
    }

    #[test]
    fn pointer_retargets_hover_on_the_first_frame() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &crate::network::sample(), &locale, true);
        let mut view = View::new(96)?;
        view.draw(&menu, &locale, "default")?;
        menu.focus = Some(0);
        view.advance_menu(&menu, 0.016, false);
        assert!(view.hover.value(0) > 0.0);
        menu.focus = Some(1);
        view.advance_menu(&menu, 0.016, false);
        assert!(view.hover.value(1) > 0.0);
        view.advance_menu(&menu, 0.060, false);
        assert_eq!(view.hover.value(0), 0.0);
        assert_eq!(view.hover.value(1), 1.0);
        Ok(())
    }

    #[test]
    fn adapter_hover_reuses_measurements_and_refresh_updates_both_labels() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Adapters, &crate::network::sample(), &locale, true);
        let _overlay = GlassOverlay::begin();
        let mut view = View::new(120)?;
        view.draw(&menu, &locale, "default")?;
        let width = view.width;
        let detail = view.measurements[1].detail_width;
        menu.focus = Some(1);
        view.advance_menu(&menu, 1. / 120., false);
        view.draw(&menu, &locale, "default")?;
        assert_eq!(view.width, width);
        assert_eq!(view.measurements[1].detail_width, detail);

        menu.rows[1].detail = String::new();
        menu.rows[1].title = "Ethernet".repeat(20);
        view.measure(&menu)?;
        assert_eq!(view.measurements[1].detail_width, 0.);
        assert_eq!(view.measurements[1].title, menu.rows[1].title);
        let mut fresh = View::new(120)?;
        fresh.measure(&menu)?;
        assert_eq!(view.width, fresh.width);
        menu.rows.truncate(1);
        view.measure(&menu)?;
        assert_eq!(view.measurements.len(), 1);
        Ok(())
    }

    #[test]
    fn glass_submenus_fit_the_highlight_and_reserve_space_for_checks() {
        let locale = LocaleService::new(&[]);
        let data = crate::network::sample();
        let mut wifi = Menu::new(Page::Wifi, &data, &locale, true);
        let toggle = wifi.rows.pop().unwrap();
        wifi.rows = vec![toggle];
        assert_eq!(wifi.detail_inset(), 38.);
        let _overlay = GlassOverlay::begin();
        assert_eq!(wifi.detail_inset(), BADGE_CENTER - BADGE_SIZE / 2.);
        let adapters = Menu::new(Page::Adapters, &data, &locale, true);
        assert_eq!(adapters.detail_inset(), 38. - Highlight::INSET);
    }

    #[test]
    fn glass_adapter_selection_has_matching_top_and_bottom_corners() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Adapters, &crate::network::sample(), &locale, true);
        menu.rows[0].checked = true;
        let mut view = View::new(96)?;
        let _overlay = GlassOverlay::begin();
        view.draw(&menu, &locale, "default")?;
        let x = u32::try_from(round(LEFT + Highlight::INSET + 3.))?;
        let y = u32::try_from(round(TOP + menu.top(0) + 1.))?;
        let bottom = y + u32::try_from(round(ROW_FILL_HEIGHT))? - 1;
        let alpha = |row| view.image.get_pixel(x, row)[3];
        assert!(alpha(y + 3) > 0);
        for offset in 0..8 {
            assert_eq!(alpha(y + offset), alpha(bottom - offset));
        }
        Ok(())
    }

    #[test]
    fn glass_adapter_action_uses_readable_secondary_ink() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let menu = Menu::new(Page::Adapters, &crate::network::sample(), &locale, true);
        let mut view = View::new(96)?;
        let _overlay = GlassOverlay::begin();
        view.draw(&menu, &locale, "default")?;
        let row = &menu.rows[1];
        let right = LEFT + view.width - menu.detail_inset();
        let width = advance(&mut view.font, &row.detail, 11., view.scale)?.min(185.);
        let top = TOP + menu.top(1);
        let brightest = view
            .image
            .enumerate_pixels()
            .filter(|(x, y, _)| {
                (right - width..right).contains(&f64::from(*x))
                    && (top..top + row.height()).contains(&f64::from(*y))
            })
            .map(|(_, _, px)| px[0])
            .max()
            .unwrap_or_default();
        assert!(brightest > crate::canvas::MUTED_TEXT[0]);
        Ok(())
    }

    #[test]
    fn row_press_and_hover_fade_settle_to_idle() -> Result<()> {
        let sample = crate::network::sample();
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &sample, &locale, true);
        let mut view = View::new(120)?;
        view.draw(&menu, &locale, "default")?;
        assert!(!view.animating());
        menu.focus = Some(0);
        view.set_pressed(Some(0));
        view.draw(&menu, &locale, "default")?;
        assert!(view.animating());
        view.advance(0.04);
        let (scale, alpha) = view.press.pose(0);
        assert!(scale < 1.0 && scale > 0.985 && alpha < 1.0);
        view.set_pressed(None);
        menu.focus = None;
        view.draw(&menu, &locale, "default")?;
        for _ in 0..40 {
            view.advance(1.0 / 60.0);
        }
        assert!(!view.animating());
        assert_eq!(view.press.pose(0), (1.0, 1.0));
        Ok(())
    }

    #[test]
    fn reduced_motion_snaps_network_hover_press_and_resize() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &Snapshot::default(), &locale, true);
        let mut view = View::new(120)?;
        view.draw(&menu, &locale, "default")?;
        menu.update(crate::network::sample().rows(Page::Network, &locale, true));
        menu.focus = Some(0);
        view.set_pressed(Some(0));
        view.draw(&menu, &locale, "default")?;
        assert!(view.animating());
        view.advance_with_reduced(0.016, true);
        assert!((view.press.pose(0).0 - 1.0).abs() < 1e-6);
        assert!(view.press.pose(0).1 > 0.70 && view.press.pose(0).1 < 1.0);
        view.advance_with_reduced(0.064, true);
        assert!(!view.animating());
        assert!((view.press.pose(0).0 - 1.0).abs() < 1e-6);
        assert!((view.press.pose(0).1 - 0.70).abs() < 1e-6);
        menu.focus = Some(999);
        view.select(&menu, false);
        Ok(())
    }

    #[test]
    fn checked_row_fade_snaps_on_open_and_animates_over_180ms() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Dns, &crate::network::sample(), &locale, true);
        let mut view = View::new(120)?;
        view.draw(&menu, &locale, "default")?;
        assert!(!view.animating());
        let checked_idx = menu.rows.iter().position(|r| r.checked).unwrap();
        let other_idx = menu
            .rows
            .iter()
            .position(|r| !r.checked && r.enabled())
            .unwrap();
        menu.rows[checked_idx].checked = false;
        menu.rows[other_idx].checked = true;
        view.draw(&menu, &locale, "default")?;
        assert!(view.animating());
        view.advance(0.09);
        let fade_out = view
            .checked_fade
            .value(row_key(Page::Dns, &menu.rows[checked_idx]), false);
        let fade_in = view
            .checked_fade
            .value(row_key(Page::Dns, &menu.rows[other_idx]), true);
        assert!(fade_out > 0.0 && fade_out < 1.0);
        assert!(fade_in > 0.0 && fade_in < 1.0);
        view.advance_with_reduced(0.080, true);
        assert!(!view.animating());
        Ok(())
    }

    #[test]
    fn disabled_row_opacity_fades_over_140ms_and_80ms_reduced() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Network, &crate::network::sample(), &locale, true);
        let mut view = View::new(120)?;
        view.draw(&menu, &locale, "default")?;
        assert!(!view.animating());
        let key = row_key(Page::Network, &menu.rows[0]);
        assert!((view.enabled_fade.value(key, true) - 1.0).abs() < 1e-6);
        menu.set_pending(&Action::Airplane(true));
        view.draw(&menu, &locale, "default")?;
        assert!(view.animating());
        view.advance(0.070);
        let mid = view.enabled_fade.value(key, false);
        assert!(mid > 0.0 && mid < 1.0);
        view.advance(0.070);
        assert!(view.enabled_fade.value(key, false).abs() < 1e-6);
        assert!(!view.animating());
        menu.update(crate::network::sample().rows(Page::Network, &locale, true));
        view.draw(&menu, &locale, "default")?;
        view.advance_with_reduced(0.040, true);
        let mid_red = view.enabled_fade.value(key, true);
        assert!(mid_red > 0.0 && mid_red < 1.0);
        view.advance_with_reduced(0.040, true);
        assert!((view.enabled_fade.value(key, true) - 1.0).abs() < 1e-6);
        assert!(!view.animating());
        Ok(())
    }

    #[test]
    fn check_badge_opacity_uses_140ms_normal_80ms_reduced_and_scale_uses_180ms() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut menu = Menu::new(Page::Dns, &crate::network::sample(), &locale, true);
        let mut view = View::new(120)?;
        view.draw(&menu, &locale, "default")?;
        let other = menu
            .rows
            .iter()
            .position(|r| !r.checked && r.enabled())
            .unwrap();
        let key = row_key(Page::Dns, &menu.rows[other]);
        menu.rows[other].checked = true;
        view.draw(&menu, &locale, "default")?;
        view.advance(0.140);
        assert!((view.checked_opacity.value(key, true) - 1.0).abs() < 1e-6);
        assert!(view.checked_fade.value(key, true) < 1.0);
        view.advance(0.040);
        assert!((view.checked_fade.value(key, true) - 1.0).abs() < 1e-6);
        menu.rows[other].checked = false;
        view.draw(&menu, &locale, "default")?;
        view.advance_with_reduced(0.040, true);
        assert!(view.checked_fade.value(key, false).abs() < 1e-6);
        let alpha_mid = view.checked_opacity.value(key, false);
        assert!(alpha_mid > 0.0 && alpha_mid < 1.0);
        view.advance_with_reduced(0.040, true);
        assert!(view.checked_opacity.value(key, false).abs() < 1e-6);
        Ok(())
    }
}

const HEADER: f64 = 28.513_333;
const ROW_FILL_HEIGHT: f64 = 34.;
const DETAIL_INSET: f64 = 38.;
const CHECK_INSET: f64 = 25.;
pub(crate) const HOVER_SECONDS: f64 = 0.070;
pub(crate) const BADGE_SIZE: f64 = 24.;
pub(crate) const BADGE_CENTER: f64 = 30.;
pub(crate) const ARROW_INSET: f64 = 25.5;

pub struct Menu {
    pub page: Page,
    pub rows: Vec<Row>,
    pub focus: Option<usize>,
    scroll: f64,
}

impl Menu {
    pub fn new(page: Page, data: &Snapshot, locale: &LocaleService, local: bool) -> Self {
        Self {
            page,
            rows: data.rows(page, locale, local),
            focus: None,
            scroll: 0.0,
        }
    }

    fn header(&self) -> f64 {
        if self.page == Page::Network {
            HEADER
        } else {
            0.0
        }
    }

    fn row_height(&self, row: &Row) -> f64 {
        if row.icon == Icon::Divider && self.page == Page::Network {
            15.0
        } else {
            row.height()
        }
    }

    fn extent(&self) -> f64 {
        self.rows.iter().map(|row| self.row_height(row)).sum()
    }

    fn viewport(&self) -> f64 {
        let height = self.extent();
        if self.page == Page::Network {
            height
        } else {
            height.min(380.0)
        }
    }

    pub fn update(&mut self, rows: Vec<Row>) {
        self.focus = self.focus.and_then(|index| {
            let old = self.rows.get(index)?;
            let same_row = |row: &Row| {
                row.enabled()
                    && row.title == old.title
                    && (row.action == old.action || self.page == Page::Wifi && row.icon == old.icon)
            };
            if rows.get(index).is_some_and(same_row) {
                Some(index)
            } else {
                rows.iter().position(same_row)
            }
        });
        self.rows = rows;
        self.scroll = self.scroll.min(self.max_scroll());
    }

    pub fn set_pending(&mut self, action: &Action) {
        for (index, row) in self.rows.iter_mut().enumerate() {
            let airplane = matches!(action, Action::Airplane(_)) && row.icon == Icon::Airplane;
            if &row.action == action || airplane {
                row.detail = "...".into();
                if airplane {
                    row.action = Action::Disabled;
                    if self.focus == Some(index) {
                        self.focus = None;
                    }
                }
            }
        }
    }

    pub fn scrollbar(&self, width: f64) -> Option<Scrollbar> {
        Scrollbar::new(
            (width - 6.0 - SCROLL, TOP + 6.0 + self.header()),
            (self.viewport(), self.extent()),
            self.scroll,
        )
    }

    pub fn edge(&mut self, last: bool) {
        self.focus = None;
        self.navigate(last);
    }

    pub fn page_by(&mut self, down: bool) {
        let Some(start) = self.focus else {
            self.edge(!down);
            return;
        };
        let top = self.top(start);
        let mut index = start;
        while let Some(next) = index.checked_add_signed(if down { 1 } else { -1 })
            && next < self.rows.len()
        {
            index = next;
            if self.rows[index].enabled() {
                self.focus = Some(index);
                if (self.top(index) - top).abs() >= self.viewport() {
                    break;
                }
            }
        }
        if let Some(index) = self.focus {
            self.reveal(index);
        }
    }

    fn reveal(&mut self, index: usize) {
        let top = self.top(index) - 6.0 - self.header();
        let bottom = top + self.rows[index].height();
        self.set_scroll(self.scroll + top.min(0.0) + (bottom - self.viewport()).max(0.0));
    }

    fn detail_inset(&self) -> f64 {
        if !GlassOverlay::active() {
            return DETAIL_INSET;
        }
        match self.page {
            Page::Wifi if self.rows.len() == 1 => BADGE_CENTER - BADGE_SIZE / 2.,
            Page::Adapters => DETAIL_INSET - Highlight::INSET,
            _ => DETAIL_INSET,
        }
    }

    pub fn selected(&self) -> Option<&Action> {
        self.focus
            .and_then(|i| self.rows.get(i))
            .filter(|r| r.enabled())
            .map(|r| &r.action)
    }

    pub fn top(&self, index: usize) -> f64 {
        6.0 + self.header()
            + self
                .rows
                .iter()
                .take(index)
                .map(|row| self.row_height(row))
                .sum::<f64>()
            - self.scroll
    }

    pub fn hit(&self, (x, y): (f64, f64), width: f64) -> Option<usize> {
        if self
            .scrollbar(width)
            .is_some_and(|bar| bar.contains((x, y)))
        {
            return None;
        }
        let y = y - TOP - 6.0 - self.header();
        if !(0.0..self.viewport()).contains(&y) || !(LEFT + 6.0..LEFT + width - 6.0).contains(&x) {
            return None;
        }
        let mut end = -self.scroll;
        for (index, row) in self.rows.iter().enumerate() {
            end += self.row_height(row);
            if y < end {
                return row.enabled().then_some(index);
            }
        }
        None
    }

    pub fn scroll_value(&self) -> f64 {
        self.scroll
    }

    pub fn max_scroll(&self) -> f64 {
        (self.extent() - self.viewport()).max(0.0)
    }

    pub fn set_scroll(&mut self, value: f64) {
        self.scroll = value.clamp(0.0, self.max_scroll());
    }

    pub fn navigate(&mut self, reverse: bool) {
        let count = self.rows.len();
        let mut index = self
            .focus
            .unwrap_or(if reverse { 0 } else { count.saturating_sub(1) });
        for _ in 0..count {
            index = if reverse {
                (index + count - 1) % count
            } else {
                (index + 1) % count
            };
            if self.rows[index].enabled() {
                self.focus = Some(index);
                self.reveal(index);
                return;
            }
        }
        self.focus = None;
    }
}

fn row_key(page: Page, row: &Row) -> u64 {
    let salt = (page as u8).wrapping_mul(31).wrapping_add(row.icon as u8);
    stable_key(salt, &row.title)
}

static NETWORK_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

fn network_icons() -> Result<&'static GrayImage> {
    if let Some(icons) = NETWORK_ICONS.get() {
        return Ok(icons);
    }
    let atlas = image::load_from_memory(include_bytes!("network-icons.png"))?.into_rgba8();
    let decoded = GrayImage::from_fn(atlas.width(), 80, |x, y| Luma([atlas.get_pixel(x, y)[3]]));
    Ok(NETWORK_ICONS.get_or_init(|| decoded))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    NETWORK_ICONS.get().is_some()
}

#[derive(Default)]
struct RowMeasurement {
    title: String,
    title_width: f64,
    detail: String,
    detail_width: f64,
}

pub struct View {
    measurements: Vec<RowMeasurement>,
    size: PanelHeight,
    highlight: Highlight,
    hover: HoverMap<usize>,
    press: PressState<usize>,
    checked_fade: CheckedFades,
    checked_opacity: CheckedFades,
    enabled_fade: CheckedFades,
    initialized: bool,
    font: Font,
    scale: f64,
    pub width: f64,
    pub height: f64,
    pub image: RgbaImage,
}

fn advance(font: &mut Font, text: &str, size: f32, scale: f64) -> Result<f64> {
    if text.is_empty() {
        return Ok(0.0);
    }
    let end = text.char_indices().nth(96).map_or(text.len(), |(i, _)| i);
    Ok(font.label(&text[..end], size)?.advance / scale)
}

impl View {
    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            measurements: Vec::new(),
            size: PanelHeight::default(),
            highlight: Highlight::settings_hover(),
            hover: HoverMap::default(),
            press: PressState::default(),
            checked_fade: CheckedFades::default(),
            checked_opacity: CheckedFades::default(),
            enabled_fade: CheckedFades::default(),
            initialized: false,
            font: Font::menu(dpi, Weight::Bold)?,
            scale: f64::from(dpi) / 96.0,
            width: 0.0,
            height: 0.0,
            image: RgbaImage::new(0, 0),
        })
    }

    pub(crate) fn switch_submenu(&mut self, menu: &Menu) -> Result<()> {
        self.measure(menu)?;
        self.highlight = Highlight::settings_hover();
        self.hover.snap(None);
        self.press.snap_clear();
        self.checked_fade = CheckedFades::default();
        self.checked_opacity = CheckedFades::default();
        self.enabled_fade = CheckedFades::default();
        self.initialized = false;
        Ok(())
    }

    pub fn set_morphing(&mut self, morphing: bool) {
        self.size.set_bypass(morphing);
    }

    pub fn set_highlight_latch(&mut self, latched: bool) -> bool {
        self.highlight.set_latch(latched)
    }

    pub fn drag_button(&mut self, point: (f64, f64)) -> bool {
        self.press.drag(point)
    }

    pub fn set_pressed(&mut self, index: Option<usize>) {
        self.press.set(index, (0.985, 0.70));
    }

    pub fn hit(&self, menu: &Menu, point: (f64, f64)) -> Option<usize> {
        if point.1 >= TOP + self.height - 1.0 {
            return None;
        }
        menu.hit(point, self.width)
    }

    pub fn animating(&self) -> bool {
        self.size.moving()
            || self.highlight.moving
            || self.hover.moving()
            || self.press.moving()
            || self.checked_fade.moving()
            || self.checked_opacity.moving()
            || self.enabled_fade.moving()
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn advance(&mut self, seconds: f64) {
        self.advance_with_reduced(seconds, false);
    }

    pub fn advance_menu(&mut self, menu: &Menu, seconds: f64, reduced: bool) {
        // Retarget before integrating so a quick sweep never steps toward the previous row.
        self.select(menu, reduced);
        self.advance_with_reduced(seconds, reduced);
    }

    pub fn advance_with_reduced(&mut self, seconds: f64, reduced: bool) {
        self.highlight.advance(seconds, reduced);
        self.hover.advance(seconds, reduced);
        self.press.advance(seconds, reduced);
        self.checked_fade.advance(seconds, reduced);
        self.checked_opacity.advance_opacity(seconds, reduced);
        self.enabled_fade.advance_opacity(seconds, reduced);
        let _ = self.size.advance(seconds / 1.75, reduced);
    }

    pub fn select(&mut self, menu: &Menu, keyboard: bool) {
        let target = menu.focus.and_then(|i| {
            menu.rows
                .get(i)
                .map(|row| (menu.top(i) + menu.scroll - 5.0, row.height() - 2.0))
        });
        self.highlight.select(target, keyboard);
        if keyboard || !self.initialized {
            self.press.hover(None);
            self.hover.snap(menu.focus);
        } else {
            self.hover.select(menu.focus, HOVER_SECONDS);
            self.press.hover(menu.focus);
        }
    }

    fn measure_rows(&mut self, menu: &Menu) -> Result<f64> {
        let mut width: f64 = if menu.page == Page::Network {
            314.0
        } else {
            220.0
        };
        self.measurements
            .resize_with(menu.rows.len(), RowMeasurement::default);
        for (row, measured) in menu.rows.iter().zip(&mut self.measurements) {
            if measured.title != row.title {
                measured.title_width =
                    advance(&mut self.font, &row.title, 13.0, self.scale)?.min(215.0);
                measured.title.clone_from(&row.title);
            }
            if measured.detail != row.detail {
                measured.detail_width =
                    advance(&mut self.font, &row.detail, 11.0, self.scale)?.min(185.0);
                measured.detail.clone_from(&row.detail);
            }
            let padding = if row.icon == Icon::None { 56.0 } else { 102.0 };
            width = width.max(measured.title_width + measured.detail_width + padding);
        }
        Ok(width)
    }

    pub fn measure(&mut self, menu: &Menu) -> Result<()> {
        let main = menu.page == Page::Network;
        let width = self.measure_rows(menu)?;
        // WPF measures the host once, then fixes its width while snapshots hydrate.
        if !main || self.width == 0.0 {
            self.width = width + if menu.max_scroll() > 0.0 { SCROLL } else { 0.0 };
        }
        let height = 12.0 + menu.header() + menu.viewport();
        self.height = if main {
            self.size.resolve(height)
        } else {
            height
        };
        let w = u32::try_from(round((self.width + 2.0 * LEFT) * self.scale))?;
        let h = u32::try_from(round((self.height.ceil() + TOP + 24.0) * self.scale))?;
        if self.image.dimensions() != (w, h) {
            self.image = RgbaImage::new(w, h);
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "The clipping region and scrolling offsets share one layout pass"
    )]
    pub fn draw(&mut self, menu: &Menu, locale: &LocaleService, accent: &str) -> Result<()> {
        self.measure(menu)?;
        self.select(menu, false);
        self.checked_fade.sync(
            menu.rows
                .iter()
                .map(|row| (row_key(menu.page, row), row.checked)),
            0.180,
        );
        self.checked_opacity.sync(
            menu.rows
                .iter()
                .map(|row| (row_key(menu.page, row), row.checked)),
            0.140,
        );
        self.enabled_fade.sync_keep_new(
            menu.rows
                .iter()
                .map(|row| (row_key(menu.page, row), row.enabled())),
            0.140,
        );
        self.initialized = true;
        shell(&mut self.image, self.width, self.height, self.scale);
        let clip = Clip {
            left: 0,
            top: u32::try_from(round((TOP + 6.0) * self.scale))?,
            right: self.image.width(),
            bottom: u32::try_from(round(((TOP + self.height - 1.0) * self.scale).floor()))?.min(
                u32::try_from(round(
                    (TOP + 6.0 + menu.header() + menu.viewport()) * self.scale,
                ))?,
            ),
        };
        let mut canvas = Canvas {
            target: Target {
                image: &mut self.image,
                clip,
                origin: (LEFT, 0.0),
                scale: self.scale,
                opacity: 1.0,
            },
            font: &mut self.font,
        };
        let bar = menu.scrollbar(self.width);
        let row_width = if bar.is_some() {
            self.width - SCROLL
        } else {
            self.width
        };
        self.highlight.draw(
            &mut canvas,
            (row_width, menu.scroll),
            self.press.highlight(),
        );
        let mut y = TOP + 6.0;
        if menu.page == Page::Network {
            canvas.menu_text(
                &locale.get("network.title"),
                (18.0, y + 13.756_667, self.width - 36.0),
                (13.0, WHITE),
            )?;
            y += HEADER;
        }
        y -= menu.scroll;
        let swatch = SWATCHES
            .iter()
            .find(|s| s.0 == accent)
            .unwrap_or(&SWATCHES[0]);
        let style = Style {
            icons: network_icons()?,
            measurements: &self.measurements,
            width: row_width,
            detail_inset: menu.detail_inset(),
            accent: swatch.1,
            strong: swatch.2,
            hover: &self.hover,
            press: &self.press,
            checked: &self.checked_fade,
            checked_opacity: &self.checked_opacity,
            enabled: &self.enabled_fade,
            page: menu.page,
        };
        for (i, row) in menu.rows.iter().enumerate() {
            if y >= TOP + self.height - 1.0 {
                break;
            }
            if row.icon == Icon::Divider {
                let h = menu.row_height(row);
                divider(&mut canvas, row_width, y + (h - 15.0) / 2.0);
                y += h;
            } else {
                if y + row.height() > TOP + 6.0 {
                    style.draw(&mut canvas, row, (i, y))?;
                }
                y += row.height();
            }
        }
        if let Some(bar) = bar {
            bar.draw(&mut canvas);
        }
        Ok(())
    }
}

struct Style<'a> {
    icons: &'a GrayImage,
    measurements: &'a [RowMeasurement],
    width: f64,
    detail_inset: f64,
    accent: Color,
    strong: Color,
    hover: &'a HoverMap<usize>,
    press: &'a PressState<usize>,
    checked: &'a CheckedFades,
    checked_opacity: &'a CheckedFades,
    enabled: &'a CheckedFades,
    page: Page,
}

impl Style<'_> {
    fn draw(&self, canvas: &mut Canvas<'_>, row: &Row, (index, y): (usize, f64)) -> Result<()> {
        let cy = y + row.height() / 2.0;
        let w = self.width;
        let key = row_key(self.page, row);
        let hover_t = self.hover.value(index);
        let check_t = self.checked.value(key, row.checked);
        let check_alpha = self.checked_opacity.value(key, row.checked);
        let enabled_t = self.enabled.value(key, row.enabled());
        let (button_transform, press_alpha) = self.press.visual(index);
        self.background(
            canvas,
            (row, button_transform),
            (y, press_alpha, check_t, check_alpha),
        );
        if row.icon != Icon::None {
            canvas.target.opacity = (0.4 + 0.6 * enabled_t) * press_alpha;
            self.badge(canvas, (row, button_transform), (cy, hover_t, check_t));
        }
        let result = with_button(canvas, (w * 0.5, cy), button_transform, |canvas| {
            if row.icon == Icon::None {
                canvas.target.opacity = press_alpha;
                return canvas.menu_text(
                    &row.title,
                    (18.0, cy, (w - 56.0).min(215.0)),
                    (13.0, WHITE),
                );
            }
            canvas.target.opacity = (0.4 + 0.6 * enabled_t) * press_alpha;
            self.labels(canvas, row, (index, cy, hover_t, check_t))
        });
        canvas.target.opacity = 1.0;
        result
    }

    fn badge(
        &self,
        canvas: &mut Canvas<'_>,
        (row, button): (&Row, crate::motion::ButtonTransform),
        (cy, hover_t, check_t): (f64, f64, f64),
    ) {
        let w = self.width;
        let zoom = button.scale * (1.0 + 0.06 * check_t);
        let (rect, center) =
            crate::menu_motion::row_badge(button, (w * 0.5, BADGE_CENTER, cy), (BADGE_SIZE, zoom));
        let opacity = canvas.target.opacity;
        let badge_alpha = 32.0 / 255.0 + (1.0 - 32.0 / 255.0) * check_t;
        canvas.target.opacity = opacity * badge_alpha;
        canvas.fill(
            rect,
            rect[2].min(rect[3]) * 0.5,
            tint(WHITE, self.accent, check_t),
        );
        let color = tint(WHITE, [28, 30, 35], check_t);
        let icon_alpha = (0.45 + 0.55 * hover_t) * (1.0 - check_t) + check_t;
        canvas.target.opacity = opacity * icon_alpha;
        canvas.morph_icon(
            1.0,
            (self.icons, row.icon as u32),
            center,
            (zoom, 0.0, color),
        );
        canvas.target.opacity = opacity;
        if matches!(row.action, Action::Open(_)) || row.icon == Icon::Dns && !row.enabled() {
            let nudge = if row.enabled() { 1.5 * hover_t } else { 0.0 };
            let sx = crate::motion::liquid_axes(button.scale).0;
            canvas.morph_icon(
                1.0,
                (self.icons, Icon::Arrow as u32),
                button.point((w * 0.5 + (w * 0.5 - ARROW_INSET + nudge) * sx, cy)),
                (button.scale, 0.0, WHITE),
            );
        }
    }

    fn labels(
        &self,
        canvas: &mut Canvas<'_>,
        row: &Row,
        (index, cy, hover_t, check_t): (usize, f64, f64, f64),
    ) -> Result<()> {
        let w = self.width;
        let detail = self.measurements[index].detail_width.min(w - 117.0);
        canvas.menu_text(
            &row.title,
            (52.0, cy, (w - 102.0 - detail).min(215.0)),
            (13.0, WHITE),
        )?;
        let ink = if GlassOverlay::active() {
            tint(HISTORY_SECONDARY, WHITE, hover_t.max(check_t))
        } else {
            canvas.target.opacity *= 0.45 + 0.25 * check_t;
            WHITE
        };
        canvas.menu_text(
            &row.detail,
            (w - self.detail_inset - detail, cy, detail),
            (11.0, ink),
        )?;
        Ok(())
    }

    fn background(
        &self,
        canvas: &mut Canvas<'_>,
        (row, button): (&Row, crate::motion::ButtonTransform),
        (y, alpha, check_t, check_alpha): (f64, f64, f64, f64),
    ) {
        let w = self.width;
        if check_t > 1e-4 {
            let rect = button.rect([6.0, y + 1.0, w - 12.0, ROW_FILL_HEIGHT]);
            let radius = button.radius(Highlight::ROW_RADIUS);
            if GlassOverlay::active() {
                canvas.target.opacity = alpha * check_t * 30. / 255.;
                canvas.fill(rect, radius, self.accent);
            } else {
                let [left, top, width, height] = rect;
                canvas.target.opacity = alpha * check_t * 34.0 / 255.0;
                canvas.group(rect, |canvas| {
                    canvas.fill(rect, radius, WHITE);
                    // Canvas::group uses 8-bit fixed point. Preserve the original
                    // premultiplied AccentSubtleBrush values on black.
                    let tint_rgb = self.accent.map(|v| {
                        let ink = (f64::from(v) * 30.0 / 255.0).round();
                        byte(ink * 256.0 / 34.0)
                    });
                    canvas.fill(
                        [left + 1.0, top + 1.0, width - 2.0, height - 2.0],
                        radius - 1.0,
                        tint_rgb,
                    );
                });
            }
        }
        if check_alpha > 1e-4 {
            canvas.target.opacity = alpha * check_alpha;
            canvas.morph_icon(
                1.0,
                (self.icons, Icon::Check as u32),
                button.point((
                    w - CHECK_INSET + (DETAIL_INSET - self.detail_inset),
                    y + row.height() / 2.0,
                )),
                ((0.7 + 0.3 * check_t) * button.scale, 0.0, self.strong),
            );
        }
    }
}
