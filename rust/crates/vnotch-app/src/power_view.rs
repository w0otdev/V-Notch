//! `MainWindow.xaml` `StatusBarMenuSurface` and `DisplayControlMenuItemStyle`.
use crate::Result;
use crate::canvas::{Canvas, Color, Target, WHITE, tint};
use crate::clock::Clip;
use crate::menu_motion::{
    Highlight, HoverMap, PanelHeight, PressState, SCROLL, Scrollbar, Tween, with_button,
};
use crate::power::{Snapshot, summary};
use crate::render::byte;
use crate::settings_editor::SWATCHES;
use crate::text::{Font, Weight};
use image::{GrayImage, RgbaImage};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even;
use vnotch_core::power::BatterySnapshot;

pub const WIDTH: f64 = 274.0;
pub const LEFT: f64 = 24.0;
pub const TOP: f64 = 20.0;
pub(crate) const SHADOW_OFFSET: i32 = 5;
const LINE: f64 = 15.513_333;
const ROW: f64 = 36.0;
const DIVIDER: f64 = 15.0;
pub const PLAN_VIEWPORT: f64 = 220.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power::Plan;

    #[test]
    fn glass_menu_controls_start_on_a_clear_surface_after_a_skin_change() {
        let mut image = RgbaImage::new(320, 200);
        shell(&mut image, 250., 140., 1.);
        assert_eq!(image.get_pixel(100, 60)[3], 255);
        {
            let _overlay = crate::canvas::GlassOverlay::begin();
            shell(&mut image, 250., 140., 1.);
            assert!(image.as_raw().iter().all(|&v| v == 0));
        }
        shell(&mut image, 250., 140., 1.);
        assert_eq!(image.get_pixel(100, 60)[3], 255);
    }

    #[test]
    fn fractional_menu_background_covers_the_inside_of_the_rim() {
        // At 120 DPI the inner fill covers 3/4 of the second pixel.
        // WPF composites it over the antialiased border before the shadow.
        for (scale, y, expected) in [(1.25, 26, 4_u8), (1.5, 31, 14_u8)] {
            let mut image = RgbaImage::new(483, 260);
            shell(&mut image, 274.0, 129.0, scale);
            let inner = image.get_pixel(image.width() / 2, y);
            assert!(inner[0].abs_diff(expected) <= 1, "{scale} {inner:?}");
            assert_eq!(image.get_pixel(image.width() / 2, y + 1).0, [0, 0, 0, 255]);
        }
    }

    #[test]
    fn resizing_clips_the_bright_badge_to_the_translucent_bottom_edge() -> Result<()> {
        let mut menu = Menu::default();
        let mut view = View::new(96)?;
        let locale = LocaleService::new(&[]);
        view.draw(&menu, None, &locale, "default")?;
        menu.snapshot.plans.push(Plan {
            id: 1,
            name: "Balanced".into(),
        });
        menu.snapshot.active = Some(1);
        for _ in 0..32 {
            view.draw(&menu, None, &locale, "default")?;
            assert!(
                view.image
                    .pixels()
                    .all(|p| p.0[..3].iter().all(|v| *v <= p[3]))
            );
            view.advance(1.0 / 105.0, false);
        }
        Ok(())
    }

    #[test]
    fn changing_plans_preserves_height_and_velocity_until_settled() -> Result<()> {
        let mut view = View::new(120)?;
        let mut menu = Menu::default();
        let locale = LocaleService::new(&[]);
        view.draw(&menu, None, &locale, "default")?;
        let start = view.height;
        menu.snapshot.plans.push(Plan {
            id: 1,
            name: "Balanced".into(),
        });
        view.draw(&menu, None, &locale, "default")?;
        assert!((view.height - start).abs() < 1e-6);
        assert_eq!(view.hit((54.0, TOP + start + 2.0)), None);
        assert!(!view.advance(0.016, false));
        view.draw(&menu, None, &locale, "default")?;
        let middle = view.height;
        assert!(middle > start && middle < view.size.target);
        let speed = view.size.motion.y_velocity;
        menu.snapshot.plans.clear();
        view.draw(&menu, None, &locale, "default")?;
        assert!((view.height - middle).abs() < 1e-6);
        assert!((view.size.motion.y_velocity - speed).abs() < 1e-6);
        for _ in 0..120 {
            if view.advance(0.016, false) {
                break;
            }
        }
        view.draw(&menu, None, &locale, "default")?;
        assert!((view.height - start).abs() < 1e-6);
        assert!(view.advance(0.0, false));
        Ok(())
    }

    #[test]
    fn keyboard_pages_keep_a_visible_plan_selected_and_skip_pending_rows() {
        let mut menu = Menu::default();
        menu.snapshot.plans = (0..14)
            .map(|id| Plan {
                id,
                name: id.to_string(),
            })
            .collect();
        menu.navigate_plans((false, true));
        assert_eq!(menu.focus, Some(Action::Plan(0)));
        menu.navigate_plans((true, false));
        assert_eq!(menu.focus, Some(Action::Plan(6)));
        menu.navigate_plans((true, true));
        assert_eq!(menu.focus, Some(Action::Plan(13)));
        assert_eq!(menu.offset, menu.max_scroll());
        menu.pending = true;
        menu.navigate_plans((false, false));
        assert_eq!(menu.focus, Some(Action::Settings));
    }

    #[test]
    fn overflow_clips_partial_plans_and_keeps_the_footer_fixed() -> Result<()> {
        let mut view = View::new(96)?;
        let mut menu = Menu::default();
        menu.snapshot.plans = (0..10)
            .map(|id| Plan {
                id,
                name: id.to_string(),
            })
            .collect();
        let locale = LocaleService::new(&[]);
        view.draw(&menu, None, &locale, "default")?;
        let footer = view.rows.last().copied();
        assert_eq!(menu.max_scroll(), 140.0);
        assert_eq!(view.hit((285.0, 100.0)), None);
        menu.set_scroll(19.0);
        view.draw(&menu, None, &locale, "default")?;
        assert_eq!(view.hit((60.0, 60.0)), None);
        assert_eq!(view.hit((60.0, 85.0)), Some(Action::Plan(1)));
        assert_eq!(view.rows.last().copied(), footer);
        menu.focus = Some(Action::Settings);
        menu.update(Snapshot::default());
        assert_eq!(menu.focus, Some(Action::Settings));
        assert_eq!(menu.offset, 0.0);
        Ok(())
    }

    #[test]
    fn scroll_uses_plan_identity_and_separators_are_inert() -> Result<()> {
        let mut view = View::new(96)?;
        let mut data = Menu::default();
        data.snapshot.plans = (0..10)
            .map(|id| Plan {
                id,
                name: format!("Plan {id}"),
            })
            .collect();
        let locale = LocaleService::new(&[]);
        view.draw(&data, None, &locale, "default")?;
        assert_eq!(view.hit((52.0, 60.0)), None);
        assert_eq!(view.hit((52.0, 85.0)), Some(Action::Plan(0)));
        data.set_scroll(ROW);
        view.draw(&data, None, &locale, "default")?;
        assert_eq!(view.hit((52.0, 85.0)), Some(Action::Plan(1)));
        data.focus = Some(Action::Plan(6));
        data.navigate(false);
        assert_eq!(data.focus, Some(Action::Plan(7)));
        assert_eq!(data.offset, 8.0 * ROW - 220.0);
        view.select(data.focus, true);
        view.draw(&data, None, &locale, "default")?;
        assert_eq!(view.hit((52.0, 265.0)), data.focus);
        assert!(view.image.get_pixel(200, 265)[0] >= 60);
        let linked = BatterySnapshot {
            device_id: "bt".into(),
            device_name: "BT".into(),
            ..Default::default()
        };
        view.draw(&data, Some(&linked), &locale, "default")?;
        assert!(view.advance(0.0, true));
        assert!(view.rows.is_empty());
        data.focus = Some(Action::Settings);
        view.navigate(&mut data, false);
        assert_eq!(data.focus, None);
        assert_eq!(view.selection(&data), None);
        data.focus = Some(Action::Plan(7));
        assert_eq!(view.selection(&data), None);
        Ok(())
    }

    #[test]
    fn row_press_and_hover_fade_settle_to_idle() -> Result<()> {
        let mut view = View::new(120)?;
        let mut menu = Menu::default();
        menu.snapshot.plans.push(Plan {
            id: 1,
            name: "Balanced".into(),
        });
        let locale = LocaleService::new(&[]);
        view.draw(&menu, None, &locale, "default")?;
        assert!(!view.animating());
        menu.focus = Some(Action::Plan(1));
        view.select(menu.focus, false);
        view.set_pressed(Some(Action::Plan(1)));
        assert!(view.animating());
        view.advance(0.04 / 1.75, false);
        let (scale, alpha) = view.press.pose(Action::Plan(1));
        assert!(scale < 1.0 && scale > 0.985 && alpha < 1.0);
        view.set_pressed(None);
        menu.focus = None;
        view.select(None, false);
        for _ in 0..40 {
            view.advance(1.0 / 60.0 / 1.75, false);
        }
        assert!(!view.animating());
        assert_eq!(view.press.pose(Action::Plan(1)), (1.0, 1.0));
        Ok(())
    }

    #[test]
    fn pending_plan_switch_skips_plan_rows_and_reduced_motion_snaps() -> Result<()> {
        let mut view = View::new(120)?;
        let mut menu = Menu::default();
        menu.snapshot.plans.push(Plan {
            id: 1,
            name: "Balanced".into(),
        });
        menu.pending = true;
        menu.navigate(false);
        assert_eq!(menu.focus, Some(Action::Settings));
        menu.navigate(true);
        assert_eq!(menu.focus, Some(Action::Settings));
        let locale = LocaleService::new(&[]);
        menu.snapshot.failed = true;
        view.draw(&menu, None, &locale, "default")?;
        menu.focus = Some(Action::Settings);
        view.select(menu.focus, false);
        view.set_pressed(Some(Action::Settings));
        assert!(view.animating());
        assert!(!view.advance(0.016, true));
        assert!((view.press.pose(Action::Settings).0 - 1.0).abs() < 1e-6);
        assert!(view.advance(0.080 / 1.75, true));
        assert!(!view.animating());
        Ok(())
    }

    #[test]
    fn pending_plan_disabled_opacity_fades_over_140ms_and_80ms_reduced() -> Result<()> {
        let mut view = View::new(120)?;
        let mut menu = Menu::default();
        menu.snapshot.plans.push(Plan {
            id: 1,
            name: "Balanced".into(),
        });
        let locale = LocaleService::new(&[]);
        view.draw(&menu, None, &locale, "default")?;
        assert!(!view.animating());
        assert!((view.plans_enabled.value() - 1.0).abs() < 1e-6);
        menu.pending = true;
        view.draw(&menu, None, &locale, "default")?;
        assert!(view.animating());
        view.advance(0.070 / 1.75, false);
        let mid = view.plans_enabled.value();
        assert!(mid > 0.4 && mid < 1.0);
        view.advance(0.070 / 1.75, false);
        assert!((view.plans_enabled.value() - 0.4).abs() < 1e-6);
        menu.pending = false;
        view.draw(&menu, None, &locale, "default")?;
        view.advance(0.040 / 1.75, true);
        let mid_red = view.plans_enabled.value();
        assert!(mid_red > 0.4 && mid_red < 1.0);
        view.advance(0.040 / 1.75, true);
        assert!((view.plans_enabled.value() - 1.0).abs() < 1e-6);
        assert!(!view.animating());
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Plan(u128),
    Settings,
}

#[derive(Default)]
pub struct Menu {
    pub snapshot: Snapshot,
    pub focus: Option<Action>,
    pub pending: bool,
    pub offset: f64,
}

impl Menu {
    fn extent(&self) -> f64 {
        ROW * f64::from(u32::try_from(self.snapshot.plans.len()).unwrap_or_default())
    }

    pub fn max_scroll(&self) -> f64 {
        (self.extent() - PLAN_VIEWPORT).max(0.0)
    }

    pub fn set_scroll(&mut self, offset: f64) {
        self.offset = offset.clamp(0.0, self.max_scroll());
        self.focus = None;
    }

    pub fn navigate_plans(&mut self, (down, edge): (bool, bool)) {
        if self.pending || self.snapshot.plans.is_empty() {
            self.focus = Some(Action::Settings);
            return;
        }
        let last = self.snapshot.plans.len() - 1;
        let current = self
            .snapshot
            .plans
            .iter()
            .position(|plan| self.focus == Some(Action::Plan(plan.id)));
        let page =
            usize::try_from(round_to_i32_ties_even((PLAN_VIEWPORT / ROW).floor())).unwrap_or(1);
        let index = match current {
            _ if edge => {
                if down {
                    last
                } else {
                    0
                }
            }
            Some(index) if down => (index + page).min(last),
            Some(index) => index.saturating_sub(page),
            None if down => 0,
            None => last,
        };
        self.select_plan(index);
    }

    fn select_plan(&mut self, index: usize) {
        let top = ROW * f64::from(u32::try_from(index).unwrap_or_default());
        self.offset = self.offset.clamp(top + ROW - PLAN_VIEWPORT, top).max(0.0);
        self.focus = Some(Action::Plan(self.snapshot.plans[index].id));
    }

    pub fn navigate(&mut self, reverse: bool) {
        if self.pending {
            self.focus = Some(Action::Settings);
            return;
        }
        let plans = &self.snapshot.plans;
        let count = plans.len() + 1;
        let selected = match self.focus {
            Some(Action::Plan(id)) => plans.iter().position(|p| p.id == id),
            Some(Action::Settings) => Some(plans.len()),
            None => None,
        };
        let index = if reverse {
            (selected.unwrap_or(0) + count - 1) % count
        } else {
            selected.map_or(0, |i| (i + 1) % count)
        };
        if index == plans.len() {
            self.focus = Some(Action::Settings);
        } else {
            self.select_plan(index);
        }
    }

    pub fn update(&mut self, snapshot: Snapshot) {
        self.snapshot = snapshot;
        self.offset = self.offset.min(self.max_scroll());
        self.pending = false;
        if let Some(Action::Plan(id)) = self.focus
            && !self.snapshot.plans.iter().any(|plan| plan.id == id)
        {
            self.focus = None;
        }
    }
}

static POWER_ICONS: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();
static POWER_ICONS_RTL: std::sync::OnceLock<GrayImage> = std::sync::OnceLock::new();

pub(crate) fn power_icons(rtl: bool) -> Result<&'static GrayImage> {
    let base = if let Some(cached) = POWER_ICONS.get() {
        cached
    } else {
        let decoded = crate::bluetooth_view::atlas(include_bytes!("power-icons.png"))?;
        POWER_ICONS.get_or_init(|| decoded)
    };
    if !rtl {
        return Ok(base);
    }
    Ok(POWER_ICONS_RTL.get_or_init(|| crate::bluetooth_view::mirrored_atlas(base)))
}

#[cfg(test)]
pub(crate) fn atlas_initialized() -> bool {
    POWER_ICONS.get().is_some()
}

pub struct View {
    pub image: RgbaImage,
    pub height: f64,
    size: PanelHeight,
    highlight: Highlight,
    hover: HoverMap<Action>,
    press: PressState<Action>,
    active_fade: HoverMap<u128>,
    plans_enabled: Tween,
    initialized: bool,
    active_seen: bool,
    highlight_in_list: bool,
    scale: f64,
    label: Font,
    heading: Font,
    rows: Vec<(f64, Action)>,
    list_bounds: (f64, f64),
    last_offset: f64,
    pub scrollbar: Option<Scrollbar>,
}

impl View {
    pub fn new(dpi: u32) -> Result<Self> {
        Ok(Self {
            image: RgbaImage::new(0, 0),
            height: 0.0,
            size: PanelHeight::default(),
            highlight: Highlight::default(),
            hover: HoverMap::default(),
            press: PressState::default(),
            active_fade: HoverMap::default(),
            plans_enabled: Tween::new(1.0),
            initialized: false,
            active_seen: false,
            highlight_in_list: false,
            scale: f64::from(dpi) / 96.0,
            label: Font::menu(dpi, Weight::Bold)?,
            heading: Font::menu(dpi, Weight::Semibold)?,
            rows: Vec::new(),
            list_bounds: (0.0, 0.0),
            last_offset: 0.0,
            scrollbar: None,
        })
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

    pub fn set_pressed(&mut self, action: Option<Action>) {
        self.press.set(action, (0.985, 0.70));
    }

    pub fn animating(&self) -> bool {
        self.size.moving()
            || self.highlight.moving
            || self.hover.moving()
            || self.press.moving()
            || self.active_fade.moving()
            || self.plans_enabled.moving()
    }

    pub fn advance(&mut self, dt: f64, reduced: bool) -> bool {
        let real = dt * 1.75;
        self.highlight.advance(real, reduced);
        self.hover.advance(real, reduced);
        self.press.advance(real, reduced);
        self.active_fade.advance(real, reduced);
        self.plans_enabled.advance_opacity(real, reduced);
        self.size.advance(dt, reduced)
            && !self.highlight.moving
            && !self.hover.moving()
            && !self.press.moving()
            && !self.active_fade.moving()
            && !self.plans_enabled.moving()
    }

    pub fn select(&mut self, focus: Option<Action>, keyboard: bool) {
        if focus.is_some() {
            self.highlight_in_list = matches!(focus, Some(Action::Plan(_)));
        }
        let target = self
            .rows
            .iter()
            .find(|(_, action)| Some(*action) == focus)
            .map(|(cy, _)| (cy - ROW / 2.0 - TOP - 5.0, ROW - 2.0));
        self.highlight.select(target, keyboard);
        if keyboard || !self.initialized {
            self.press.hover(None);
            self.hover.snap(focus);
        } else {
            self.hover.select(focus, 0.140);
            self.press.hover(focus);
        }
    }

    pub fn selection(&self, menu: &Menu) -> Option<Action> {
        menu.focus
            .filter(|focus| self.rows.iter().any(|(_, action)| action == focus))
    }

    pub fn navigate(&self, menu: &mut Menu, reverse: bool) {
        if self.rows.is_empty() {
            menu.focus = None;
        } else {
            menu.navigate(reverse);
        }
    }

    pub fn hit(&self, (x, y): (f64, f64)) -> Option<Action> {
        if y >= TOP + self.height - 1.0 || !(LEFT + 6.0..LEFT + WIDTH - 6.0).contains(&x) {
            return None;
        }
        if self.scrollbar.is_some_and(|bar| bar.contains((x, y))) {
            return None;
        }
        let in_list = (self.list_bounds.0..self.list_bounds.1).contains(&y);
        self.rows
            .iter()
            .find(|(cy, action)| {
                (y - cy).abs() < ROW / 2.0 && (in_list || *action == Action::Settings)
            })
            .map(|row| row.1)
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Keep the WPF layout pass and matching hit targets together"
    )]
    pub fn draw(
        &mut self,
        menu: &Menu,
        reading: Option<&BatterySnapshot>,
        locale: &LocaleService,
        accent_name: &str,
    ) -> Result<()> {
        let system = reading.is_none_or(|r| r.device_id.is_empty());
        let mut lines = Vec::new();
        for line in summary(reading, menu.snapshot.health, locale).lines() {
            lines.extend(self.heading.wrap_lines(line, 242.0 * self.scale, 13.0)?);
        }
        let mut y = TOP + 12.0;
        let mut height = 22.0 + LINE * f64::from(u32::try_from(lines.len())?);
        let plans = &menu.snapshot.plans;
        let list = system && !plans.is_empty();
        let list_height = menu.extent().min(PLAN_VIEWPORT);
        let list_top = TOP + 16.0 + LINE * f64::from(u32::try_from(lines.len())?) + DIVIDER;
        let list_bottom = list_top + list_height;
        self.list_bounds = (list_top, list_bottom);
        self.scrollbar = if list {
            Scrollbar::new(
                (WIDTH - 6.0 - SCROLL, list_top),
                (list_height, menu.extent()),
                menu.offset,
            )
        } else {
            None
        };
        let error_lines = if system && menu.snapshot.failed {
            self.heading.wrap_lines(
                &locale.get("battery.menu.planError"),
                242.0 * self.scale,
                12.0,
            )?
        } else {
            Vec::new()
        };
        let error_height = if error_lines.is_empty() {
            0.0
        } else if error_lines.len() == 1 {
            24.0
        } else {
            10.0 + 14.32 * f64::from(u32::try_from(error_lines.len())?)
        };
        if list {
            height += DIVIDER * 2.0 + list_height;
        }
        if system {
            height += ROW;
        }
        height += error_height;
        let keyboard_scroll = menu.focus.is_some()
            && (self.selection(menu).is_none()
                || (self.last_offset - menu.offset).abs() > f64::EPSILON);
        self.last_offset = menu.offset;
        self.rows.clear();
        if system {
            let mut top = list_top - menu.offset;
            for plan in plans {
                if top >= list_bottom {
                    break;
                }
                if top + ROW > list_top {
                    self.rows.push((top + ROW / 2.0, Action::Plan(plan.id)));
                }
                top += ROW;
            }
            self.rows
                .push((TOP + height - 6.0 - ROW / 2.0, Action::Settings));
            self.select(menu.focus, keyboard_scroll);
        } else {
            self.select(None, true);
        }
        if self.active_seen {
            self.active_fade.select(menu.snapshot.active, 0.180);
        } else {
            self.active_fade.snap(menu.snapshot.active);
            if menu.snapshot.active.is_some() {
                self.active_seen = true;
            }
        }
        let plans_opacity = if menu.pending { 0.4 } else { 1.0 };
        if self.initialized {
            self.plans_enabled.set(plans_opacity, 0.140);
        } else {
            self.plans_enabled.snap(plans_opacity);
        }
        self.initialized = true;
        self.height = self.size.resolve(height);
        let height = self.height;
        let width = u32::try_from(round_to_i32_ties_even((WIDTH + 2.0 * LEFT) * self.scale))?;
        let pixels = u32::try_from(round_to_i32_ties_even(
            (height.ceil() + TOP + 24.0) * self.scale,
        ))?;
        if self.image.dimensions() != (width, pixels) {
            self.image = RgbaImage::new(width, pixels);
        }
        shell(&mut self.image, WIDTH, height, self.scale);
        let clip = Clip {
            left: 0,
            top: 0,
            right: width,
            // Canvas blends onto the opaque interior. A partially covered last
            // row belongs to the translucent rim, even when rounding up.
            bottom: u32::try_from(round_to_i32_ties_even(
                ((TOP + height - 1.0) * self.scale).floor(),
            ))?,
        };
        let target = Target {
            image: &mut self.image,
            clip,
            origin: (LEFT, 0.0),
            scale: self.scale,
            opacity: 1.0,
        };
        let mut canvas = Canvas {
            target,
            font: &mut self.heading,
        };
        let in_list = matches!(menu.focus, Some(Action::Plan(_)))
            || (menu.focus.is_none() && self.highlight_in_list);
        if in_list {
            canvas.target.clip.top = u32::try_from(round_to_i32_ties_even(list_top * self.scale))?;
            canvas.target.clip.bottom = clip.bottom.min(u32::try_from(round_to_i32_ties_even(
                list_bottom * self.scale,
            ))?);
        }
        let plan_width = if self.scrollbar.is_some() {
            WIDTH - SCROLL
        } else {
            WIDTH
        };
        self.highlight.draw(
            &mut canvas,
            (if in_list { plan_width } else { WIDTH }, 0.0),
            self.press.highlight(),
        );
        canvas.target.clip = clip;
        for line in lines {
            canvas.left(&line, (16.0, y + LINE / 2.0, 242.0), (13.0, [178; 3]))?;
            y += LINE;
        }
        if !system {
            return Ok(());
        }
        y += 4.0;
        canvas.font = &mut self.label;
        let accent = SWATCHES
            .iter()
            .find(|s| s.0 == accent_name)
            .unwrap_or(&SWATCHES[0])
            .1;
        let style = RowStyle {
            accent,
            icons: power_icons(false)?,
            menu,
            hover: &self.hover,
            press: &self.press,
            active_fade: &self.active_fade,
            plans_opacity: self.plans_enabled.value(),
        };
        if list {
            y = divider(&mut canvas, WIDTH, y) - menu.offset;
            canvas.target.clip.top = u32::try_from(round_to_i32_ties_even(list_top * self.scale))?;
            canvas.target.clip.bottom = clip.bottom.min(u32::try_from(round_to_i32_ties_even(
                list_bottom * self.scale,
            ))?);
            for plan in plans {
                if y >= list_bottom {
                    break;
                }
                if y + ROW > list_top {
                    style.draw(
                        &mut canvas,
                        y,
                        plan.icon(),
                        &plan.name,
                        Action::Plan(plan.id),
                    )?;
                }
                y += ROW;
            }
            if let Some(bar) = self.scrollbar {
                bar.draw(&mut canvas);
            }
            canvas.target.clip = clip;
            y = divider(&mut canvas, WIDTH, list_bottom);
        }
        if !error_lines.is_empty() {
            let mut ey = y + 11.0;
            for line in &error_lines {
                canvas.left(line, (16.0, ey, 242.0), (12.0, [178; 3]))?;
                ey += 14.32;
            }
            y += error_height;
        }
        style.draw(
            &mut canvas,
            y,
            4,
            &locale.get("battery.wireless.settings"),
            Action::Settings,
        )
    }
}

struct RowStyle<'a> {
    accent: Color,
    icons: &'a GrayImage,
    menu: &'a Menu,
    hover: &'a HoverMap<Action>,
    press: &'a PressState<Action>,
    active_fade: &'a HoverMap<u128>,
    plans_opacity: f64,
}

impl RowStyle<'_> {
    fn draw_badge(
        &self,
        canvas: &mut Canvas<'_>,
        (cy, icon, button): (f64, u32, crate::motion::ButtonTransform),
        (opacity, check_t, hover_t): (f64, f64, f64),
    ) {
        let badge_scale = button.scale * (1.0 + 0.06 * check_t);
        let (rect, center) =
            crate::menu_motion::row_badge(button, (WIDTH * 0.5, 30.0, cy), (24.0, badge_scale));
        let badge_alpha = (32.0 / 255.0) + (1.0 - 32.0 / 255.0) * check_t;
        let badge_color = tint(WHITE, self.accent, check_t);
        canvas.target.opacity = opacity * badge_alpha;
        canvas.fill(rect, rect[2].min(rect[3]) * 0.5, badge_color);
        canvas.target.opacity = opacity * (0.45 + 0.55 * hover_t.max(check_t));
        let color = tint(WHITE, [28, 30, 35], check_t);
        canvas.morph_icon(1.0, (self.icons, icon), center, (badge_scale, 0.0, color));
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Menu rows share their icon, label and action with the WPF template"
    )]
    fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        y: f64,
        icon: u32,
        label: &str,
        action: Action,
    ) -> Result<()> {
        let check_t = match action {
            Action::Plan(id) => self.active_fade.value(id),
            Action::Settings => 0.0,
        };
        let hover_t = self.hover.value(action);
        let (button_transform, press_alpha) = self.press.visual(action);
        let base_opacity = if action == Action::Settings {
            1.0
        } else {
            self.plans_opacity
        };
        let opacity = base_opacity * press_alpha;
        let cy = y + ROW / 2.0;
        self.draw_badge(
            canvas,
            (cy, icon, button_transform),
            (opacity, check_t, hover_t),
        );
        let result = with_button(canvas, (WIDTH * 0.5, cy), button_transform, |canvas| {
            canvas.target.opacity = opacity;
            let inset = if action != Action::Settings && self.menu.max_scroll() > 0.0 {
                SCROLL
            } else {
                0.0
            };
            canvas.left(label, (52.0, cy, 192.0 - inset), (13.0, WHITE))
        });
        canvas.target.opacity = 1.0;
        result
    }
}

pub fn divider(canvas: &mut Canvas<'_>, width: f64, y: f64) -> f64 {
    // TraySeparatorStyle snaps both edges independently at fractional DPI.
    let scale = canvas.target.scale;
    let snap = |dip: f64| (dip * scale).round() / scale;
    let left = snap(LEFT + 15.0) - LEFT;
    let right = snap(LEFT + width - 15.0) - LEFT;
    let top = snap(y + 7.0);
    canvas.fill([left, top, right - left, snap(y + 8.0) - top], 0.0, [64; 3]);
    y + DIVIDER
}

// WPF draws the 1 DIP translucent rim around the black interior, then
// composites both over the 22 DIP shadow displaced 5 DIP downwards.
pub fn shell(image: &mut RgbaImage, width: f64, height: f64, scale: f64) {
    draw_shell(
        image,
        (width, height),
        scale,
        Shell::Status { radius: 12.0 },
    );
}

#[derive(Clone, Copy)]
pub enum Shell {
    Status { radius: f64 },
    Taskbar { origin: (f64, f64), opacity: u8 },
}

impl Shell {
    fn rim(self, dy: f64, half: f64) -> f64 {
        match self {
            Self::Taskbar { .. } => 36.0,
            Self::Status { .. } if dy < 0.0 => 22.0 - dy * 34.0 / half,
            Self::Status { .. } => 22.0 - dy * 9.0 / half,
        }
    }
}

pub fn draw_shell(image: &mut RgbaImage, (width, height): (f64, f64), scale: f64, shell: Shell) {
    if crate::canvas::GlassOverlay::active() {
        image.as_mut().fill(0);
        return;
    }
    let (origin, opaque, radius) = match shell {
        Shell::Status { radius } => ((LEFT, TOP), true, radius),
        Shell::Taskbar { origin, opacity } => {
            let t = f64::from(opacity) / 255.0;
            (origin, opacity == 255, 12.0 * (1.0 + t * (1.0 - t)))
        }
    };
    let half = height / 2.0;
    for (y, row) in (0_u32..).zip(image.rows_mut()) {
        let py = (f64::from(y) + 0.5) / scale - origin.1;
        let dy = py - half;
        let rim = shell.rim(dy, half);
        for (x, pixel) in (0_u32..).zip(row) {
            let px = (f64::from(x) + 0.5) / scale - origin.0;
            let dx = (px - width / 2.0).abs() - width / 2.0 + radius;
            let v = dy.abs() - half + radius;
            let d = if dx > 0.0 && v > 0.0 {
                dx.hypot(v)
            } else {
                dx.max(v)
            } - radius;
            if opaque && d < -1.0 - 0.5 / scale {
                pixel.0 = [0, 0, 0, 255];
                continue;
            }
            let black = (0.5 - (d + 1.0) * scale).clamp(0.0, 1.0);
            // StatusBarMenuSurface paints the inner fill over the rim. At
            // fractional DPI the two coverage masks overlap in one pixel.
            let border = (0.5 - d * scale).clamp(0.0, 1.0) - black;
            let white = border * rim * (1.0 - black);
            let shadow = shadow(
                dx - (radius - 1.0),
                (dy - f64::from(SHADOW_OFFSET)).abs() - half + 1.0,
            );
            pixel.0 = shell.compose(black, white, shadow);
        }
    }
}

impl Shell {
    fn compose(self, black: f64, white: f64, shadow: f64) -> [u8; 4] {
        if let Self::Taskbar { opacity, .. } = self
            && opacity < 255
        {
            // DropShadowEffect receives the faded surface. Its shadow is visible
            // through the interior during the first 140 ms.
            let amount = f64::from(opacity) / 255.0;
            let face = byte((black * 255.0 + white) * amount);
            let ink = byte(white * amount);
            let behind = ((255.0 - f64::from(face)) * shadow * amount / 255.0).floor();
            return [ink, ink, ink, face.saturating_add(byte(behind))];
        }
        let alpha = black * 255.0 + white + (1.0 - black - white / 255.0) * shadow;
        let ink = byte(white);
        [ink, ink, ink, byte(alpha)]
    }
}

// The 22 DIP WPF blur spans three standard deviations. Near a
// corner both edges attenuate the shadow, even inside the radius.
fn shadow(horizontal: f64, vertical: f64) -> f64 {
    let corner = (14.0 - horizontal.abs()).max(0.0) * (14.0 - vertical.abs()).max(0.0);
    122.4 * shadow_blur(horizontal, 22.) * shadow_blur(vertical, 22.) * (1.0 - corner / 480.0)
}

pub(crate) fn shadow_blur(distance: f64, spread: f64) -> f64 {
    if distance < -spread {
        return 1.0;
    }
    if distance > spread {
        return 0.0;
    }
    let x = distance / (spread / 3.0);
    1.0 / (1.0 + (1.5976 * x + 0.07056 * x * x * x).exp())
}
