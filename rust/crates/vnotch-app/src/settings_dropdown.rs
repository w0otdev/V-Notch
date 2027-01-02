//! Mirrors `SettingsComboBoxStyles.xaml`, `SettingsComboBoxSurface` and `SettingsSelectionMotion`.
use super::{
    Canvas, Clip, Color, Font, Rect, Result, Rgba, RgbaImage, TEXT, Target, WHITE, byte, contains,
};
use crate::settings_editor::{Action, Choice, Dropdown, Editor};
use vnotch_core::foundation::math::{
    MenuNavStepInput, MenuSurfaceMotionState, NavPillSpringState, NavPillVisual, step_menu_surface,
    step_nav_pill,
};
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::round_to_i32_ties_even;

const INSET: f64 = 5.0;
const ROW_HEIGHT: f64 = Dropdown::ROW - 4.0;
const HEADER_HEIGHT: f64 = Dropdown::HEADER;
const BAR_WIDTH: f64 = 16.8;
const BACKGROUND: Color = [36; 3];
const CLOSE_DURATION: f64 = 0.120;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ThumbState {
    #[default]
    Idle,
    Hover,
    Drag,
}

#[derive(Clone)]
pub(super) enum RowEntry {
    Header(String),
    Option {
        index: usize,
        label: String,
        badge: Option<String>,
    },
}

pub(super) fn build_rows(
    kind: Choice,
    editor: &Editor,
    locale: &LocaleService,
    items: &[String],
) -> Vec<RowEntry> {
    if kind != Choice::Model {
        return Vec::new();
    }
    let models = editor.model_rows();
    let recommended = locale.get("translation.recommended");
    let suffix = format!(" · {recommended}");
    let mut out = Vec::with_capacity(models.len() + 2);
    let mut last_group = None;
    for row in models {
        let Some(raw) = items.get(row.index) else {
            continue;
        };
        if last_group != Some(row.specialist) {
            let key = if row.specialist {
                "translation.category.specialist"
            } else {
                "translation.category.general"
            };
            out.push(RowEntry::Header(locale.get(key)));
            last_group = Some(row.specialist);
        }
        let (label, badge) = raw.strip_suffix(&suffix).map_or_else(
            || (raw.clone(), None),
            |label| (label.to_owned(), Some(recommended.clone())),
        );
        out.push(RowEntry::Option {
            index: row.index,
            label,
            badge,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_editor::Choice;

    #[test]
    fn text_menu_wraps_enabled_actions_and_recedes_on_dismissal() {
        let items = std::array::from_fn(|i| (i, String::new(), matches!(i, 1 | 5)));
        let mut menu = TextMenu::new((860., 695.), items, true);
        let [x, y, w, h] = menu.motion.frame().unwrap().rect;
        assert!(x + w <= super::super::SettingsView::WIDTH);
        assert!(y + h <= super::super::SettingsView::HEIGHT);
        assert_eq!(menu.hit((x + INSET, y + INSET)), None);
        menu.step(true);
        assert_eq!(menu.command(), Some(5));
        menu.step(false);
        assert_eq!(menu.command(), Some(1));
        menu.close(false);
        assert!(menu.closing);
        assert!(!menu.advance(0., true));
    }

    #[test]
    fn liquid_dropdown_reverses_before_landing_and_finishes_on_the_control() -> Result<()> {
        let state = Dropdown::new(Choice::Language, 3, Some(0));
        let anchor = [300., 120., 180., 32.];
        let mut surface = Surface::new(anchor, state, 1., false)?;
        surface.set_glass(anchor, true, false);
        assert_eq!(surface.visible_bounds(), anchor);
        surface.advance(0.016, false);
        let partial = surface.visible_bounds();
        assert!(partial[3] > anchor[3] && partial[3] < surface.bounds[3]);
        surface.begin_close(false);
        assert_eq!(surface.visible_bounds(), partial);
        surface.advance(0., true);
        assert!(surface.close_finished());
        Ok(())
    }

    #[test]
    fn repeated_partial_glass_frames_sample_the_original_page() -> Result<()> {
        let state = Dropdown::new(Choice::Language, 1, Some(0));
        let anchor = [40., 12., 180., 44.];
        let mut surface = Surface::new(anchor, state, 1., false)?;
        surface.set_glass(anchor, true, true);
        surface.image.as_mut().fill(0);
        surface.image.put_pixel(90, 20, Rgba([255; 4]));
        let mut page = RgbaImage::from_pixel(260, 170, Rgba([60, 90, 140, 255]));
        surface.composite_glass(&mut page, anchor, true)?;
        assert_eq!(page.get_pixel(130, 76).0, [255; 4]);
        let first = page.clone();
        surface.composite_glass(&mut page, anchor, false)?;
        assert_eq!(page, first);
        surface.set_glass(anchor, false, false);
        assert!(surface.backdrop.is_none());
        assert_eq!(surface.image.get_pixel(90, 20).0, [36, 36, 36, 255]);
        Ok(())
    }

    #[test]
    fn changing_direction_keeps_both_velocities_and_fixed_hit_boxes() -> Result<()> {
        let mut popup = Dropdown::new(Choice::Language, 17, Some(0));
        let mut surface = Surface::new([254.0, 210.0, 551.2, 44.0], popup, 1.25, false)?;
        let point = (311.0, 254.0 + INSET + Dropdown::ROW * 3.5);
        assert_eq!(surface.row_at(point, popup), Some(3));
        popup.hover(Some(3));
        surface.retarget(popup, false);
        surface.advance(1.0 / 60.0, false);
        let before = surface.pill;
        assert!(before.bottom_velocity > before.top_velocity);
        popup.hover(Some(0));
        surface.retarget(popup, false);
        assert_eq!(before, surface.pill);
        assert_eq!(surface.row_at(point, popup), Some(3));
        assert_eq!(surface.row_at((311.0, 255.0), popup), None);
        surface.advance(0.0, true);
        assert!(!surface.moving());
        assert_eq!(surface.pose(), [2.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
        Ok(())
    }

    #[test]
    fn model_keys_follow_display_order_and_reveal_whole_rows_across_headers() -> Result<()> {
        use crate::settings_editor::{ChoiceKey, Section};
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(
            &vnotch_core::settings::NotchSettings::default(),
            Section::Translation,
        );
        let before = editor.data.translation_model_id.clone();
        let (items, _) = Choice::Model.options(&editor, &locale);
        let rows = build_rows(Choice::Model, &editor, &locale, &items);
        let order: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                RowEntry::Option { index, .. } => Some(*index),
                RowEntry::Header(_) => None,
            })
            .collect();
        editor.edit(Action::Dropdown(Choice::Model), 0.0);
        let popup = editor.input.dropdown.unwrap();
        let mut surface = Surface::new([282.0, 266.0, 523.2, 44.0], popup, 1.0, false)?;
        surface.set_rows(rows, popup);
        for (slot, &index) in order.iter().enumerate() {
            editor.navigate_choice(
                &locale,
                if slot == 0 {
                    ChoiceKey::Home
                } else {
                    ChoiceKey::Down
                },
            );
            let state = editor.input.dropdown.unwrap();
            assert_eq!(state.current, index);
            let top = surface.option_top(index) - surface.effective_offset(state);
            assert!(top >= -1e-6 && top + Dropdown::ROW <= state.viewport() + 1e-6);
            assert_eq!(editor.data.translation_model_id, before);
        }
        editor.navigate_choice(&locale, ChoiceKey::Up);
        editor.navigate_choice(&locale, ChoiceKey::Accept);
        assert_eq!(
            Choice::Model.options(&editor, &locale).1,
            Some(order[order.len() - 2])
        );
        Ok(())
    }

    #[test]
    fn dropdown_close_fade_thumb_tint_and_grouped_model_headers() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let mut editor = Editor::new(
            &vnotch_core::settings::NotchSettings::default(),
            crate::settings_editor::Section::Translation,
        );
        editor.hardware = Some((16.0, 8.0, 12));
        let (items, selected) = Choice::Model.options(&editor, &locale);
        let rows = build_rows(Choice::Model, &editor, &locale, &items);
        assert!(matches!(rows.first(), Some(RowEntry::Header(_))));
        assert!(
            rows.iter()
                .any(|r| matches!(r, RowEntry::Option { badge: Some(_), .. }))
        );
        let popup = Dropdown::new(Choice::Model, items.len(), selected);
        let mut surface = Surface::new([282.0, 266.0, 523.2, 44.0], popup, 1.0, false)?;
        surface.set_rows(rows, popup);
        let header_pt = (320.0, surface.bounds[1] + INSET + 10.0);
        assert_eq!(surface.row_at(header_pt, popup), None);
        let first_opt = (320.0, surface.bounds[1] + INSET + HEADER_HEIGHT + 12.0);
        assert!(surface.row_at(first_opt, popup).is_some());
        assert!(surface.set_thumb_state(ThumbState::Hover));
        assert!(surface.set_thumb_state(ThumbState::Drag));
        surface.begin_close(false);
        assert!(surface.closing() && !surface.close_finished());
        surface.advance(0.060, false);
        assert!((surface.close_alpha() - 0.25).abs() < 1e-6);
        surface.advance(0.060, false);
        assert!(surface.close_finished() && surface.close_alpha().abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn scroll_is_clipped_to_the_viewport_and_does_not_move_the_anchor() -> Result<()> {
        let mut popup = Dropdown::new(Choice::Language, 17, Some(1));
        let surface = Surface::new([254.0, 571.0, 551.2, 44.0], popup, 1.5, false)?;
        let rect = surface.bounds;
        assert!((rect[1] + rect[3] - 571.0).abs() < 0.5);
        let point = (310.0, rect[1] + 6.0);
        assert_eq!(surface.row_at(point, popup), Some(0));
        popup.wheel(-120);
        assert_eq!(surface.row_at(point, popup), Some(1));
        assert_eq!(surface.row_at((804.0, point.1), popup), None);
        assert!(
            surface
                .row_at((310.0, rect[1] + rect[3] - 2.0), popup)
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn keyboard_opened_dropdown_snaps_without_entrance_spring() -> Result<()> {
        let popup = Dropdown::new(Choice::Language, 17, Some(0));
        let surface = Surface::new([254.0, 210.0, 551.2, 44.0], popup, 1.0, true)?;
        assert!(!surface.moving());
        assert_eq!(surface.pose(), [2.0, 1.0, 1.0, 1.0, 1.0, 1.0]);
        let mouse = Surface::new([254.0, 210.0, 551.2, 44.0], popup, 1.0, false)?;
        assert!(mouse.moving());
        assert!(mouse.pose()[5] < 1.0);
        Ok(())
    }

    #[test]
    fn grouped_dropdown_uses_effective_max_scroll_and_guards_tiny_viewport() -> Result<()> {
        let locale = LocaleService::new(&[]);
        let editor = Editor::new(
            &vnotch_core::settings::NotchSettings::default(),
            crate::settings_editor::Section::Translation,
        );
        let (items, selected) = Choice::Model.options(&editor, &locale);
        let rows = build_rows(Choice::Model, &editor, &locale, &items);
        let popup = Dropdown::new(Choice::Model, items.len(), selected);
        let mut surface = Surface::new([282.0, 266.0, 523.2, 44.0], popup, 1.0, true)?;
        surface.set_rows(rows, popup);
        assert!(surface.effective_max_scroll(popup) > popup.max_scroll());
        assert!((surface.row_width(popup) - (surface.bounds[2] - 2.0 - BAR_WIDTH)).abs() < 1e-6);
        let [x, y, _, h] = surface.thumb(popup).unwrap();
        let (ratio, page) = surface
            .scrollbar((surface.bounds[0] + x, surface.bounds[1] + y), popup)
            .unwrap();
        let expected = surface.effective_max_scroll(popup) / (popup.viewport() - 16.0 - h).max(1.0);
        assert!(ratio.is_finite() && (ratio - expected).abs() < 1e-6);
        assert_eq!(page, 0.0);

        // Headers can push effective_max_scroll > 0 even when count = 1 (popup.max_scroll() == 0).
        let tiny = Dropdown::new(Choice::Model, 1, Some(0));
        assert_eq!(tiny.max_scroll(), 0.0);
        let mut tiny_surface = Surface::new([282.0, 266.0, 523.2, 44.0], tiny, 1.0, true)?;
        let header_rows: Vec<RowEntry> = (0..10)
            .map(|i| RowEntry::Header(format!("Group {i}")))
            .chain([RowEntry::Option {
                index: 0,
                label: "Only".into(),
                badge: None,
            }])
            .collect();
        tiny_surface.set_rows(header_rows, tiny);
        assert!(tiny_surface.effective_max_scroll(tiny) > 0.0);
        assert!(
            (tiny_surface.row_width(tiny) - (tiny_surface.bounds[2] - 2.0 - BAR_WIDTH)).abs()
                < 1e-6
        );
        let [tx, ty, _, th] = tiny_surface.thumb(tiny).unwrap();
        let (tiny_ratio, _) = tiny_surface
            .scrollbar(
                (tiny_surface.bounds[0] + tx, tiny_surface.bounds[1] + ty),
                tiny,
            )
            .unwrap();
        let expected_tiny =
            tiny_surface.effective_max_scroll(tiny) / (tiny.viewport() - 16.0 - th).max(1.0);
        assert!(tiny_ratio.is_finite() && tiny_ratio > 0.0);
        assert!((tiny_ratio - expected_tiny).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn pointer_outside_droplist_or_on_scrollbar_keeps_highlighted_option() -> Result<()> {
        let mut popup = Dropdown::new(Choice::Language, 17, Some(1));
        let mut surface = Surface::new([282.0, 210.0, 520.0, 38.0], popup, 1.0, true)?;
        let row = surface.row_at((320.0, surface.bounds[1] + 130.0), popup);
        assert_eq!(row, Some(3));
        assert!(popup.hover(row));
        surface.retarget(popup, true);
        assert!(!surface.moving());
        for outside in [
            (100.0, 100.0),
            (
                surface.bounds[0] + surface.bounds[2] - 4.0,
                surface.bounds[1] + 80.0,
            ),
            (320.0, surface.bounds[1] + surface.bounds[3] + 40.0),
        ] {
            assert_eq!(surface.row_at(outside, popup), None);
            assert!(!popup.hover(None));
            surface.retarget(popup, false);
            assert_eq!(popup.current, 3);
            assert!(!surface.moving());
        }
        Ok(())
    }
}

pub(crate) struct TextMenu {
    items: [(usize, String, bool); 8],
    motion: crate::menu_motion::LiquidMorph,
    height: f64,
    focus: Option<usize>,
    pub(crate) pressed: Option<usize>,
    pub(crate) closing: bool,
    pub(super) moving: bool,
}

impl TextMenu {
    pub(super) fn new(
        (x, y): (f64, f64),
        items: [(usize, String, bool); 8],
        reduced: bool,
    ) -> Self {
        let width = super::SettingsView::PANEL_WIDTH * 0.5;
        let height = 2. * INSET
            + items
                .iter()
                .map(|(id, _, _)| Self::row_height(*id))
                .sum::<f64>();
        let left = x.clamp(INSET, super::SettingsView::WIDTH - width - INSET);
        let top = y.clamp(INSET, super::SettingsView::HEIGHT - height - INSET);
        let mut motion = crate::menu_motion::LiquidMorph::new(
            [x, y, ROW_HEIGHT, ROW_HEIGHT],
            [left, top, width, height],
            None,
        );
        let moving = motion.advance(0., reduced);
        Self {
            items,
            motion,
            height,
            focus: None,
            pressed: None,
            closing: false,
            moving,
        }
    }

    fn row_height(id: usize) -> f64 {
        if id == 0 { 2. * INSET } else { Dropdown::ROW }
    }

    pub(super) fn advance(&mut self, seconds: f64, reduced: bool) -> bool {
        self.moving = self.motion.advance(seconds, reduced);
        self.motion.frame().is_some()
    }

    pub(crate) fn close(&mut self, reduced: bool) {
        self.closing = true;
        self.motion.close();
        self.advance(0., reduced);
    }

    pub(crate) fn contains(&self, point: (f64, f64)) -> bool {
        self.motion
            .frame()
            .is_some_and(|frame| contains(frame.rect, point))
    }

    pub(crate) fn hit(&self, point: (f64, f64)) -> Option<usize> {
        let rect = self.motion.frame()?.rect;
        if !contains(rect, point) {
            return None;
        }
        let mut top = rect[1] + INSET;
        for (i, (id, _, enabled)) in self.items.iter().enumerate() {
            let bottom = top + Self::row_height(*id);
            if *enabled && (top..bottom).contains(&point.1) {
                return Some(i);
            }
            top = bottom;
        }
        None
    }

    pub(crate) fn hover(&mut self, point: (f64, f64)) -> bool {
        let hit = self.hit(point);
        let changed = self.focus != hit;
        self.focus = hit;
        changed
    }

    pub(crate) fn step(&mut self, back: bool) {
        let count = self.items.len();
        let mut i = self.focus.unwrap_or(if back { 0 } else { count - 1 });
        for _ in 0..count {
            i = (i + if back { count - 1 } else { 1 }) % count;
            if self.items[i].2 {
                self.focus = Some(i);
                break;
            }
        }
    }

    pub(crate) fn command(&self) -> Option<i32> {
        let (id, _, enabled) = self.items.get(self.focus?)?;
        if *enabled {
            i32::try_from(*id).ok()
        } else {
            None
        }
    }

    pub(super) fn draw(&self, mut canvas: Canvas<'_>, accent: Color) -> Result<()> {
        let Some(frame) = self.motion.frame() else {
            return Ok(());
        };
        let [left, top, width, height] = frame.rect;
        crate::glass::inline_frame(&mut canvas.target, frame)?;
        canvas.target.clip = crate::tray_view::clip_subrect(&canvas.target, frame.rect);
        let opacity = ((height - ROW_HEIGHT) / (self.height - ROW_HEIGHT)).clamp(0., 1.);
        let mut y = top + INSET;
        for (i, (id, label, enabled)) in self.items.iter().enumerate() {
            let center = y + Self::row_height(*id) * 0.5;
            canvas.target.opacity = if *enabled { opacity } else { opacity * 0.45 };
            if *id == 0 {
                canvas.neutral_fill(
                    [left + INSET, center, width - INSET * 2., 1.],
                    0.,
                    (66, true),
                );
            } else {
                if self.focus == Some(i) {
                    let tint = crate::canvas::tint(BACKGROUND, accent, 30. / 255.);
                    canvas.control_fill(
                        [
                            left + INSET,
                            center - ROW_HEIGHT * 0.5,
                            width - 2. * INSET,
                            ROW_HEIGHT,
                        ],
                        12.,
                        (tint, true),
                    );
                }
                canvas.menu_text(
                    label,
                    (left + 19., center, (width - 36.).max(0.)),
                    (12., TEXT),
                )?;
            }
            y += Self::row_height(*id);
        }
        Ok(())
    }
}

pub(super) struct Surface {
    pub(super) image: RgbaImage,
    pub(super) bounds: Rect,
    pub(super) clip: Clip,
    pub(super) scale: f64,
    entrance: MenuSurfaceMotionState,
    glass: Option<crate::menu_motion::LiquidMorph>,
    backdrop: Option<(Clip, RgbaImage)>,
    opening: bool,
    pill: NavPillSpringState,
    visual: NavPillVisual,
    target: f64,
    selecting: bool,
    highlighted: bool,
    close_elapsed: Option<f64>,
    thumb_state: ThumbState,
    rows: Vec<RowEntry>,
}

impl Surface {
    #[expect(
        clippy::too_many_lines,
        reason = "Initialize the backing surface and both WPF springs together"
    )]
    pub(super) fn new(
        anchor: Rect,
        popup: Dropdown,
        scale: f64,
        from_keyboard: bool,
    ) -> Result<Self> {
        let [x, y, w, h] = anchor;
        let height = popup.viewport() + 2.0 * INSET;
        let top = if y + h + height <= super::SettingsView::HEIGHT - 19.0 {
            y + h
        } else {
            y - height
        };
        let left = round_to_i32_ties_even(x * scale).unsigned_abs();
        let top = round_to_i32_ties_even(top.max(0.0) * scale).unsigned_abs();
        let width = u32::try_from(round_to_i32_ties_even((w.ceil() * scale).floor()))?;
        let rows = u32::try_from(round_to_i32_ties_even((height.ceil() * scale).floor()))?;
        let target = Dropdown::row_top(popup.current) + 2.0;
        let (scale_x, scale_y, opacity) = if from_keyboard {
            (1.0, 1.0, 1.0)
        } else {
            (0.99, 0.9935, 0.0)
        };
        Ok(Self {
            image: frame((w, height), (width, rows), scale),
            bounds: [f64::from(left) / scale, f64::from(top) / scale, w, height],
            clip: Clip {
                left,
                top,
                right: left + width,
                bottom: top + rows,
            },
            scale,
            glass: None,
            backdrop: None,
            entrance: MenuSurfaceMotionState {
                scale_x,
                scale_y,
                opacity,
                x: 0.0,
                y: 0.0,
                scale_x_velocity: 0.0,
                scale_y_velocity: 0.0,
                opacity_velocity: 0.0,
                x_velocity: 0.0,
                y_velocity: 0.0,
            },
            opening: !from_keyboard,
            pill: NavPillSpringState {
                top: target,
                bottom: target + ROW_HEIGHT,
                top_velocity: 0.0,
                bottom_velocity: 0.0,
                width_scale: 1.0,
                width_velocity: 0.0,
            },
            visual: NavPillVisual {
                translate_y: target,
                scale_x: 1.0,
                scale_y: 1.0,
            },
            highlighted: popup.highlighted,
            target,
            selecting: false,
            close_elapsed: None,
            thumb_state: ThumbState::Idle,
            rows: Vec::new(),
        })
    }

    pub(super) fn set_rows(&mut self, rows: Vec<RowEntry>, popup: Dropdown) {
        let had = !self.rows.is_empty();
        self.rows = rows;
        if !self.rows.is_empty() && !had {
            let y = self.option_top(popup.current) + 2.0;
            self.target = y;
            self.pill.top = y;
            self.pill.bottom = y + ROW_HEIGHT;
            self.visual.translate_y = y;
        }
    }

    pub(super) fn set_glass(&mut self, anchor: Rect, enabled: bool, reduced: bool) {
        if !enabled {
            if self.glass.take().is_some() {
                self.backdrop = None;
                self.image = frame(
                    (self.bounds[2], self.bounds[3]),
                    self.image.dimensions(),
                    self.scale,
                );
            }
            return;
        }
        if let Some(motion) = &mut self.glass {
            motion.retarget(anchor, self.bounds);
            self.opening = motion.advance(0., reduced);
        } else {
            let mut motion = crate::menu_motion::LiquidMorph::new(anchor, self.bounds, None);
            self.opening = motion.advance(0., reduced || !self.opening);
            self.entrance.scale_x = 1.;
            self.entrance.scale_y = 1.;
            self.entrance.opacity = 1.;
            self.glass = Some(motion);
        }
    }

    pub(super) fn visible_bounds(&self) -> Rect {
        self.glass
            .as_ref()
            .and_then(crate::menu_motion::LiquidMorph::frame)
            .map_or(self.bounds, |frame| frame.rect)
    }

    pub(super) fn begin_close(&mut self, reduced: bool) {
        if let Some(motion) = &mut self.glass {
            motion.close();
            motion.advance(0., reduced);
        }
        self.backdrop = None;
        self.close_elapsed = Some(if reduced { CLOSE_DURATION } else { 0.0 });
    }

    #[cfg(test)]
    pub(super) fn closing(&self) -> bool {
        self.close_elapsed.is_some()
    }

    pub(super) fn close_finished(&self) -> bool {
        if let Some(motion) = &self.glass {
            return motion.frame().is_none();
        }
        self.close_elapsed.is_some_and(|e| e >= CLOSE_DURATION)
    }

    pub(super) fn close_alpha(&self) -> f64 {
        let Some(elapsed) = self.close_elapsed else {
            return 1.0;
        };
        (1.0 - (elapsed / CLOSE_DURATION).clamp(0.0, 1.0)).powi(2)
    }

    pub(super) fn set_thumb_state(&mut self, state: ThumbState) -> bool {
        let changed = self.thumb_state != state;
        self.thumb_state = state;
        changed
    }

    fn total_height(&self, popup: Dropdown) -> f64 {
        if self.rows.is_empty() {
            return Dropdown::row_top(popup.count);
        }
        self.rows
            .iter()
            .map(|r| match r {
                RowEntry::Header(_) => HEADER_HEIGHT,
                RowEntry::Option { .. } => Dropdown::ROW,
            })
            .sum()
    }

    fn option_top(&self, option_index: usize) -> f64 {
        if self.rows.is_empty() {
            return Dropdown::row_top(option_index);
        }
        let mut y = 0.0;
        for row in &self.rows {
            match row {
                RowEntry::Header(_) => y += HEADER_HEIGHT,
                RowEntry::Option { index, .. } if *index == option_index => return y,
                RowEntry::Option { .. } => y += Dropdown::ROW,
            }
        }
        Dropdown::row_top(option_index)
    }

    fn effective_max_scroll(&self, popup: Dropdown) -> f64 {
        (self.total_height(popup) - Dropdown::VIEWPORT).max(0.0)
    }

    fn effective_offset(&self, popup: Dropdown) -> f64 {
        popup.offset.clamp(0.0, self.effective_max_scroll(popup))
    }

    pub(super) fn reposition(&mut self, anchor: Rect, state: Dropdown, scale: f64) -> Result<()> {
        // The spring and selection offsets are in DIPs. Only the backing pixels change.
        let next = Self::new(anchor, state, scale, !self.opening)?;
        self.image = next.image;
        self.backdrop = None;
        self.bounds = next.bounds;
        self.clip = next.clip;
        self.scale = scale;
        Ok(())
    }

    pub(super) fn moving(&self) -> bool {
        if let Some(elapsed) = self.close_elapsed {
            return elapsed < CLOSE_DURATION;
        }
        self.selecting || self.opening
    }

    pub(super) fn retarget(&mut self, popup: Dropdown, reduced: bool) {
        let y = self.option_top(popup.current) + 2.0;
        let snap = !self.highlighted || !popup.highlighted;
        self.highlighted = popup.highlighted;
        if (y - self.target).abs() > f64::EPSILON {
            self.target = y;
            self.selecting = true;
        }
        if snap && !reduced && self.glass.is_some() {
            self.pill.top = y;
            self.pill.bottom = y + ROW_HEIGHT;
            self.pill.top_velocity = 0.;
            self.pill.bottom_velocity = 0.;
            self.visual.translate_y = y;
            self.selecting = false;
        } else if reduced || snap {
            self.advance(0.0, true);
        }
    }

    pub(super) fn advance(&mut self, elapsed_seconds: f64, reduced_motion: bool) {
        if let Some(motion) = &mut self.glass {
            self.opening = motion.advance(elapsed_seconds, reduced_motion);
            if self.close_elapsed.is_some() {
                return;
            }
        }
        if let Some(elapsed) = &mut self.close_elapsed {
            *elapsed = if reduced_motion {
                CLOSE_DURATION
            } else {
                (*elapsed + elapsed_seconds).min(CLOSE_DURATION)
            };
            return;
        }
        if self.opening && self.glass.is_none() {
            self.opening = !step_menu_surface(&mut self.entrance, elapsed_seconds, reduced_motion);
        }
        if self.selecting {
            let (visual, settled) = step_nav_pill(
                &mut self.pill,
                MenuNavStepInput {
                    target_y: self.target,
                    item_height: ROW_HEIGHT,
                    elapsed_seconds,
                    reduced_motion,
                },
            );
            self.visual = visual;
            self.selecting = !settled;
        }
    }

    pub(super) fn pose(&self) -> [f64; 6] {
        let sx = 1.0 + (self.visual.scale_x - 1.0) * 0.04;
        let sy = 1.0 + (self.visual.scale_y - 1.0) * 0.04;
        let y = self.visual.translate_y + (self.visual.scale_y - sy) * ROW_HEIGHT * 0.5;
        [
            y,
            sx,
            sy,
            self.entrance.scale_x,
            self.entrance.scale_y,
            self.entrance.opacity.clamp(0.0, 1.0),
        ]
    }
}

fn frame((width, height): (f64, f64), (cols, rows): (u32, u32), scale: f64) -> RgbaImage {
    RgbaImage::from_fn(cols, rows, |col, row| {
        let x = (f64::from(col) + 0.5) / scale;
        let y = (f64::from(row) + 0.5) / scale;
        let side = x.min(width - x);
        let bottom = height - y;
        let distance = if side < 12.5 && bottom < 12.5 {
            12.5 - (12.5 - side).hypot(12.5 - bottom)
        } else {
            side.min(bottom).min(y)
        };
        let inner = ((distance - 1.0) * scale + 0.5).clamp(0.0, 1.0);
        if inner >= 1.0 {
            return Rgba([36, 36, 36, 255]);
        }
        let outer = (distance * scale + 0.5).clamp(0.0, 1.0);
        let t = y / height;
        let alpha = if t < 0.5 {
            56.0 - 68.0 * t
        } else {
            31.0 - 18.0 * t
        };
        let rim = alpha * (outer - inner) / 255.0;
        let opacity = inner + (1.0 - inner) * rim;
        if opacity <= 0.0 {
            return Rgba([0; 4]);
        }
        let value = byte(36.0 * inner + (1.0 - inner) * rim * 255.0);
        Rgba([value, value, value, byte(opacity * 255.0)])
    })
}

impl Surface {
    fn row_width(&self, popup: Dropdown) -> f64 {
        let bar = if self.effective_max_scroll(popup) > 0.0 {
            BAR_WIDTH
        } else {
            0.0
        };
        self.bounds[2] - 2.0 - bar
    }

    pub(super) fn row_at(&self, point: (f64, f64), popup: Dropdown) -> Option<usize> {
        let [x, y, _, _] = self.visible_bounds();
        if !contains(self.visible_bounds(), point)
            || !contains(
                [x + 1.0, y + INSET, self.row_width(popup), popup.viewport()],
                point,
            )
        {
            return None;
        }
        let offset = point.1 - y - INSET + self.effective_offset(popup);
        if self.rows.is_empty() {
            let row =
                usize::try_from(round_to_i32_ties_even((offset / Dropdown::ROW).floor())).ok()?;
            return (row < popup.count).then_some(row);
        }
        let mut cursor = 0.0;
        for row in &self.rows {
            let h = match row {
                RowEntry::Header(_) => HEADER_HEIGHT,
                RowEntry::Option { .. } => Dropdown::ROW,
            };
            if offset >= cursor && offset < cursor + h {
                return match row {
                    RowEntry::Header(_) => None,
                    RowEntry::Option { index, .. } => Some(*index),
                };
            }
            cursor += h;
        }
        None
    }

    pub(super) fn hit(&self, p: (f64, f64), popup: Dropdown) -> Option<(Rect, Action)> {
        let index = self.row_at(p, popup)?;
        let [x, y, _, _] = self.visible_bounds();
        let top = self.option_top(index) - self.effective_offset(popup);
        let clipped_top = top.max(0.0);
        let height = (top + Dropdown::ROW).min(popup.viewport()) - clipped_top;
        Some((
            [
                x + 1.0,
                y + INSET + clipped_top,
                self.row_width(popup),
                height,
            ],
            Action::Select(popup.kind, index),
        ))
    }

    fn thumb(&self, popup: Dropdown) -> Option<Rect> {
        let max = self.effective_max_scroll(popup);
        if max <= 0.0 {
            return None;
        }
        let track = popup.viewport() - 16.0;
        let height = (track * popup.viewport() / self.total_height(popup)).max(8.0);
        let y = INSET + 8.0 + (track - height) * self.effective_offset(popup) / max;
        Some([self.bounds[2] - BAR_WIDTH, y, BAR_WIDTH - 2.0, height])
    }

    pub(super) fn thumb_hovered(&self, point: (f64, f64), popup: Dropdown) -> bool {
        let Some([x, y, w, h]) = self.thumb(popup) else {
            return false;
        };
        let bounds = self.visible_bounds();
        let local = (point.0 - bounds[0], point.1 - bounds[1]);
        contains(bounds, point) && contains([x - 1.0, y, w + 2.0, h], local)
    }

    pub(super) fn scrollbar(&self, point: (f64, f64), popup: Dropdown) -> Option<(f64, f64)> {
        let [x, y, w, h] = self.thumb(popup)?;
        let [left, top, _, _] = self.visible_bounds();
        let local = (point.0 - left, point.1 - top);
        if !contains(self.visible_bounds(), point)
            || !contains([x - 1.0, INSET, w + 2.0, popup.viewport()], local)
        {
            return None;
        }
        let ratio = self.effective_max_scroll(popup) / (popup.viewport() - 16.0 - h).max(1.0);
        let page = if local.1 < y {
            -popup.viewport()
        } else if local.1 >= y + h {
            popup.viewport()
        } else {
            0.0
        };
        Some((ratio, page))
    }

    pub(super) fn composite_glass(
        &mut self,
        image: &mut RgbaImage,
        anchor: Rect,
        full: bool,
    ) -> Result<Option<Clip>> {
        let Some(frame) = self
            .glass
            .as_ref()
            .and_then(crate::menu_motion::LiquidMorph::frame)
        else {
            return Ok(None);
        };
        let px = |v: f64| crate::canvas::pixel_bound((v * self.scale).ceil());
        let clip = Clip {
            top: self.clip.top.min(px(anchor[1]).saturating_sub(1)),
            bottom: self
                .clip
                .bottom
                .max(px(anchor[1] + anchor[3]))
                .min(image.height()),
            left: self.clip.left.min(px(anchor[0]).saturating_sub(1)),
            right: self
                .clip
                .right
                .max(px(anchor[0] + anchor[2]))
                .min(image.width()),
        };
        if !full && let Some((old, base)) = &self.backdrop {
            image::imageops::replace(image, base, i64::from(old.left), i64::from(old.top));
        } else if self.close_elapsed.is_none() {
            let base = image::imageops::crop_imm(
                image,
                clip.left,
                clip.top,
                clip.right.saturating_sub(clip.left),
                clip.bottom.saturating_sub(clip.top),
            );
            self.backdrop = Some((clip, base.to_image()));
        }
        let mut target = Target {
            image,
            scale: self.scale,
            origin: (0., 0.),
            opacity: 1.,
            clip,
        };
        crate::glass::inline_frame(&mut target, frame)?;
        let [left, top, width, height] = frame.rect;
        let travel = (self.bounds[1] - anchor[1]).abs();
        let alpha = if travel > f64::EPSILON {
            ((top - anchor[1]).abs() / travel).min(1.)
        } else {
            1.
        };
        let ox = px(left);
        let oy = px(top);
        let shape = crate::motion::Frame {
            width,
            height,
            radius: frame.radius,
            ..Default::default()
        };
        for (x, y, src) in self.image.enumerate_pixels() {
            if src.0 == [0; 4] || !clip.contains(ox + x, oy + y) {
                continue;
            }
            let point = (
                (f64::from(x) + 0.5) / self.scale - width * 0.5,
                (f64::from(y) + 0.5) / self.scale,
            );
            if crate::glass::inside(&shape, 1., frame.exponent, point) > 0. {
                let dest = target.image.get_pixel_mut(ox + x, oy + y);
                let keep = 1. - alpha * f64::from(src[3]) / 255.;
                for (out, ink) in dest.0.iter_mut().zip(src.0) {
                    *out = byte(f64::from(ink) * alpha + f64::from(*out) * keep);
                }
            }
        }
        Ok(Some(clip))
    }

    pub(super) fn composite_faded(&self, image: &mut RgbaImage, alpha: f64) {
        let scale = byte(alpha.clamp(0.0, 1.0) * 255.0);
        if scale == 0 {
            return;
        }
        let stride = image.width() as usize;
        let width = self.image.width() as usize;
        let (dest, _) = image.as_mut().as_chunks_mut::<4>();
        let (src, _) = self.image.as_raw().as_chunks::<4>();
        for (y, row) in src.chunks_exact(width).enumerate() {
            let start = (self.clip.top as usize + y) * stride + self.clip.left as usize;
            for (pixel, color) in dest[start..start + width].iter_mut().zip(row) {
                let sa = (u16::from(color[3]) * u16::from(scale) + 127) / 255;
                let inverse = 255 - sa;
                for ch in 0..4 {
                    let fg = (u16::from(color[ch]) * u16::from(scale) + 127) / 255;
                    let bg = (u16::from(pixel[ch]) * inverse + 127) / 255;
                    pixel[ch] = fg.saturating_add(bg).min(255).to_le_bytes()[0];
                }
            }
        }
    }

    pub(super) fn composite(&self, image: &mut RgbaImage, full: bool) {
        let stride = image.width() as usize;
        let width = self.image.width() as usize;
        let (dest, _) = image.as_mut().as_chunks_mut::<4>();
        let (src, _) = self.image.as_raw().as_chunks::<4>();
        let clip = self.content_clip();
        for (y, row) in src.chunks_exact(width).enumerate() {
            let start = (self.clip.top as usize + y) * stride + self.clip.left as usize;
            let out = &mut dest[start..start + width];
            if full {
                for (pixel, color) in out.iter_mut().zip(row) {
                    let inverse = 255 - u16::from(color[3]);
                    for channel in 0..4 {
                        let base = (u16::from(pixel[channel]) * inverse + 127) / 255;
                        pixel[channel] = color[channel].saturating_add(base.to_le_bytes()[0]);
                    }
                }
            } else if (clip.top as usize..clip.bottom as usize).contains(&y) {
                let range = clip.left as usize..clip.right as usize;
                out[range.clone()].copy_from_slice(&row[range]);
            }
        }
    }

    fn content_clip(&self) -> Clip {
        let px = |v: f64| round_to_i32_ties_even(v * self.scale).unsigned_abs();
        Clip {
            left: px(4.5),
            right: px(self.bounds[2] - 4.5),
            top: px(INSET),
            bottom: px(self.bounds[3] - INSET),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Geometry and clipping share the same transform across popup layers"
    )]
    pub(super) fn render(
        &mut self,
        popup: Dropdown,
        items: &[String],
        (font, accent): (&mut Font, Color),
    ) -> Result<()> {
        let [pill_y, sx, sy, zoom_x, zoom_y, opacity] = self.pose();
        let w = self.bounds[2];
        let row_width = self.row_width(popup);
        let thumb = self.thumb(popup);
        let thumb_color = match self.thumb_state {
            ThumbState::Idle => [90; 3],
            ThumbState::Hover => [122; 3],
            ThumbState::Drag => [154; 3],
        };
        let scroll_offset = self.effective_offset(popup);
        let scale = self.scale;
        let clip = self.content_clip();
        let _overlay = self
            .glass
            .is_some()
            .then(crate::canvas::GlassOverlay::begin);
        if self.glass.is_some() {
            self.image.as_mut().fill(0);
        }
        let mut canvas = Canvas {
            font,
            target: Target {
                image: &mut self.image,
                origin: (0.0, 0.0),
                scale,
                clip,
                opacity: 1.0,
            },
        };
        if self.glass.is_none() {
            canvas.fill([0.0, 0.0, w, self.bounds[3]], 0.0, BACKGROUND);
        }
        let horizontal = |v: f64| w * 0.5 + (v - w * 0.5) * zoom_x;
        let vertical = |v: f64| INSET + (v - scroll_offset) * zoom_y;
        canvas.target.opacity = opacity;
        if popup.highlighted {
            let width = (row_width - 8.0) * sx;
            let x = 1.0 + (row_width - width) * 0.5;
            let tint = crate::canvas::tint(BACKGROUND, accent, 30.0 / 255.0);
            canvas.control_fill(
                [
                    horizontal(x),
                    vertical(pill_y),
                    width * zoom_x,
                    ROW_HEIGHT * sy * zoom_y,
                ],
                12.0,
                (tint, self.glass.is_some()),
            );
        }
        if self.rows.is_empty() {
            for (index, name) in items.iter().enumerate() {
                let top = Dropdown::row_top(index) - scroll_offset;
                if top >= popup.viewport() {
                    break;
                }
                if top + Dropdown::ROW <= 0.0 {
                    continue;
                }
                let ink = if popup.selected == Some(index)
                    || (popup.highlighted && index == popup.current)
                {
                    WHITE
                } else {
                    TEXT
                };
                let center = vertical(Dropdown::row_top(index) + Dropdown::ROW * 0.5);
                canvas.menu_text(
                    name,
                    (horizontal(19.0), center, row_width - 36.0),
                    (12.0, ink),
                )?;
            }
        } else {
            render_grouped_rows(
                &mut canvas,
                &self.rows,
                popup,
                (scroll_offset, row_width, w, zoom_x, zoom_y),
            )?;
        }
        if let Some([x, y, width, height]) = thumb {
            canvas.fill(
                [
                    horizontal(x),
                    INSET + (y - INSET) * zoom_y,
                    width * zoom_x,
                    height * zoom_y,
                ],
                3.0,
                thumb_color,
            );
        }
        Ok(())
    }
}

fn draw_grouped_option(
    canvas: &mut Canvas<'_>,
    (index, label, badge): (usize, &str, Option<&str>),
    popup: Dropdown,
    (center, row_width, w, zoom_x): (f64, f64, f64, f64),
) -> Result<()> {
    let horizontal = |v: f64| w * 0.5 + (v - w * 0.5) * zoom_x;
    let selected = popup.selected == Some(index) || (popup.highlighted && index == popup.current);
    let ink = if selected { WHITE } else { TEXT };
    let badge_w = if let Some(text) = badge {
        let tw = canvas.font.label(text, 11.0)?.advance / canvas.target.scale;
        let pill_w = tw + 10.0;
        let pill_x = horizontal(row_width - 14.0 - pill_w);
        canvas.fill([pill_x, center - 8.5, pill_w, 17.0], 4.0, [200; 3]);
        canvas.label(text, (pill_x + pill_w * 0.5, center), (11.0, [26; 3]))?;
        pill_w + 8.0
    } else {
        0.0
    };
    canvas.menu_text(
        label,
        (
            horizontal(19.0),
            center,
            (row_width - 36.0 - badge_w).max(20.0),
        ),
        (12.0, ink),
    )
}

fn render_grouped_rows(
    canvas: &mut Canvas<'_>,
    rows: &[RowEntry],
    popup: Dropdown,
    (offset, row_width, w, zoom_x, zoom_y): (f64, f64, f64, f64, f64),
) -> Result<()> {
    let horizontal = |v: f64| w * 0.5 + (v - w * 0.5) * zoom_x;
    let vertical = |v: f64| INSET + (v - offset) * zoom_y;
    let mut y = 0.0;
    for row in rows {
        let height = match row {
            RowEntry::Header(_) => HEADER_HEIGHT,
            RowEntry::Option { .. } => Dropdown::ROW,
        };
        if y + height > offset && y - offset < popup.viewport() {
            match row {
                RowEntry::Header(title) => canvas.menu_text(
                    title,
                    (horizontal(15.0), vertical(y + 15.0), row_width - 28.0),
                    (11.0, [216, 222, 229]),
                )?,
                RowEntry::Option {
                    index,
                    label,
                    badge,
                } => draw_grouped_option(
                    canvas,
                    (*index, label, badge.as_deref()),
                    popup,
                    (vertical(y + Dropdown::ROW * 0.5), row_width, w, zoom_x),
                )?,
            }
        }
        y += height;
    }
    Ok(())
}
