//! Sidebar motion from `SettingsWindow.Navigation.cs`, `SettingsSelectionMotion` and `SettingsNavHoverMotion`.
use super::{Canvas, Color, INK, Rect, Result, SECTIONS, Section};
use crate::canvas::same_rect;
use image::GrayImage;
use vnotch_core::foundation::math::{
    MenuNavStepInput, NavHoverSpringState, NavHoverStepInput, NavPillSpringState, NavPillVisual,
    step_nav_hover, step_nav_pill,
};
use vnotch_core::i18n::LocaleService;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_keep_hover_and_reentry_keeps_momentum() {
        let mut motion = Navigation::new(Section::Appearance);
        assert!(motion.hover(Some(Section::Skins), false));
        motion.advance(0.1, false);
        assert_eq!(motion.row_at((80.0, 182.0)), Some(Section::Skins));
        assert_eq!(motion.row_at((80.0, 193.0)), Some(Section::Behavior));
        assert_eq!(motion.row_at((203.5, 193.0)), None);
        motion.hover(Some(Section::Spotlight), false);
        motion.advance(0.016, false);
        assert!(motion.hover_state.y_velocity > 0.0);
        let state = motion.hover_state;
        motion.hover(Some(Section::Behavior), false);
        assert_eq!(motion.hover_state, state);
        motion.hover(None, false);
        motion.advance(0.1, false);
        motion.advance(0.1, false);
        let fading = motion.hover_state;
        assert!((0.001..0.05).contains(&fading.opacity));
        motion.hover(Some(Section::Devices), false);
        assert_eq!(motion.hover_state, fading);
        for _ in 0..60 {
            motion.advance(1.0 / 60.0, false);
        }
        assert!(!motion.moving());
        assert_eq!(motion.hover_state.opacity.to_bits(), 1.0_f64.to_bits());
    }

    #[test]
    fn dragging_a_sidebar_button_keeps_its_hit_region_and_releases_on_cancel() {
        let mut motion = Navigation::new(Section::Appearance);
        let section = Section::Skins;
        let point = (80.0, 182.0);
        let rect = slot(section);
        motion.hover(Some(section), false);
        assert!(motion.press(Some(rect), Some(point), false));
        motion.advance(0.08, false);
        assert!(motion.press(Some(rect), Some((96.0, 182.0)), false));
        let button = motion.buttons.transform(&section, 0.94);
        assert!(button.offset.0 > 0.0 && button.scale < 1.0);
        assert_eq!(motion.row_at(point), Some(section));
        motion.press(None, None, false);
        motion.advance(0.25, false);
        assert_eq!(motion.buttons.transform(&section, 0.94).offset, (0.0, 0.0));
    }

    #[test]
    fn selection_retargets_both_edges_and_reduced_motion_snaps() {
        let mut motion = Navigation::new(Section::Appearance);
        motion.hover(Some(Section::Privacy), false);
        motion.select(Section::Privacy, false);
        motion.advance(1.0 / 60.0, false);
        let selection = motion.pill;
        assert!(selection.bottom_velocity > selection.top_velocity);
        motion.select(Section::Behavior, false);
        assert_eq!(selection, motion.pill);
        motion.hover(Some(Section::Behavior), true);
        assert!(!motion.moving());
        assert_eq!(motion.pose(), [87.5, 1.0, 1.0, 87.5, 0.0, 0.12]);
    }

    #[test]
    fn sidebar_nav_labels_fit_without_truncation_across_all_locales() -> Result<()> {
        let locale = LocaleService::new(&[]);
        for dpi in [96_u32, 120] {
            let scale = f64::from(dpi) / 96.0;
            let mut font = crate::text::Font::menu(dpi, crate::text::Weight::Bold)?;
            let mut img = image::RgbaImage::new(240, 48);
            let mut canvas = Canvas {
                target: crate::canvas::Target {
                    clip: crate::clock::Clip {
                        left: 0,
                        top: 0,
                        right: 240,
                        bottom: 48,
                    },
                    image: &mut img,
                    origin: (0.0, 0.0),
                    scale,
                    opacity: 1.0,
                },
                font: &mut font,
            };
            for lang in ["vi", "en", "ru", "fr", "it", "pl", "ja"] {
                locale.set_language(lang);
                for (section, key) in SECTIONS {
                    let label = locale.get(key);
                    let em = nav_label_em(&mut canvas, &label, NAV_LABEL_MAX_W)?;
                    assert!(
                        (10.4..=13.0).contains(&em),
                        "unexpected sidebar font size {em} for {lang}/{key} ({label})"
                    );
                    if matches!(lang, "vi" | "en") || section == Section::ControlCenter {
                        let width = canvas.font.label(&label, em)?.advance / scale;
                        assert!(
                            width <= NAV_LABEL_MAX_W + 0.05,
                            "sidebar label truncated for {lang}/{key} ({label}): {width:.2} > {NAV_LABEL_MAX_W} at {dpi} DPI"
                        );
                        let trimmed = canvas.trimmed(&label, NAV_LABEL_MAX_W, em)?;
                        assert_eq!(
                            trimmed, label,
                            "sidebar label trimmed with ellipsis for {lang}/{key} at {dpi} DPI"
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

const TOP: f64 = 95.0;
const HEIGHT: f64 = 28.0;
const WIDTH: f64 = 174.0;
const NAV_LABEL_MAX_W: f64 = 131.0;
const INACTIVE: [u8; 4] = [255, 255, 255, 115];
const HOVERED: [u8; 4] = [216, 220, 228, 255];
const ACTIVE: [u8; 4] = [INK[0], INK[1], INK[2], 255];
const FADE_SECONDS: f64 = 0.12;

pub(super) fn slot(section: Section) -> Rect {
    [29.0, TOP + offset(section), WIDTH, HEIGHT]
}

fn offset(section: Section) -> f64 {
    0.5 + 29.0 * f64::from(section as u8)
}

#[derive(Clone, Copy)]
struct Ink {
    from: [u8; 4],
    target: [u8; 4],
    elapsed: f64,
}

impl Ink {
    fn solid(target: [u8; 4]) -> Self {
        Self {
            from: target,
            target,
            elapsed: FADE_SECONDS,
        }
    }

    fn current(self) -> [u8; 4] {
        if self.elapsed >= FADE_SECONDS {
            return self.target;
        }
        let remaining = (1.0 - self.elapsed / FADE_SECONDS).powi(3);
        std::array::from_fn(|index| {
            let end = f64::from(self.target[index]);
            super::byte(end + (f64::from(self.from[index]) - end) * remaining)
        })
    }

    fn retarget(&mut self, target: [u8; 4]) {
        if target == ACTIVE {
            *self = Self::solid(target);
        } else if self.target != target {
            *self = Self {
                from: self.current(),
                target,
                elapsed: 0.0,
            };
        }
    }
}

pub struct Navigation {
    pub selected: Section,
    buttons: crate::motion::ButtonSprings<Section>,
    pressed: Option<Section>,
    hovered: Option<Section>,
    pill: NavPillSpringState,
    visual: NavPillVisual,
    hover_state: NavHoverSpringState,
    hover_y: f64,
    ink: [Ink; SECTIONS.len()],
    selecting: bool,
    hovering: bool,
}

impl Navigation {
    pub fn new(selected: Section) -> Self {
        let y = offset(selected);
        let mut ink = [Ink::solid(INACTIVE); SECTIONS.len()];
        ink[selected as usize] = Ink::solid(ACTIVE);
        Self {
            selected,
            buttons: Default::default(),
            pressed: None,
            hovered: None,
            pill: NavPillSpringState {
                top: y,
                bottom: y + HEIGHT,
                top_velocity: 0.0,
                bottom_velocity: 0.0,
                width_scale: 1.0,
                width_velocity: 0.0,
            },
            visual: NavPillVisual {
                translate_y: y,
                scale_x: 1.0,
                scale_y: 1.0,
            },
            hover_state: NavHoverSpringState {
                y: 0.0,
                y_velocity: 0.0,
                opacity: 0.0,
                opacity_velocity: 0.0,
                selected_opacity: 0.0,
                selected_velocity: 0.0,
            },
            hover_y: 0.0,
            ink,
            selecting: false,
            hovering: false,
        }
    }

    pub fn moving(&self) -> bool {
        self.selecting
            || self.hovering
            || self.buttons.moving()
            || self.ink.iter().any(|color| color.elapsed < FADE_SECONDS)
    }

    pub fn hovered(&self) -> Option<Section> {
        self.hovered
    }

    pub fn row_at(&self, point: (f64, f64)) -> Option<Section> {
        if !super::contains([29.0, TOP, WIDTH, 435.0], point) {
            return None;
        }
        // WPF leaves the previous hover intact in the 1 DIP row margin.
        SECTIONS
            .iter()
            .find_map(|&(section, _)| super::contains(slot(section), point).then_some(section))
            .or(self.hovered)
    }

    pub fn press(&mut self, rect: Option<Rect>, point: Option<(f64, f64)>, reduced: bool) -> bool {
        let pressed = rect.and_then(|rect| {
            SECTIONS
                .iter()
                .find_map(|&(section, _)| same_rect(slot(section), rect).then_some(section))
        });
        let changed = self.pressed != pressed;
        if changed {
            self.pressed = pressed;
            self.buttons
                .sync(self.hovered.as_ref(), pressed.as_ref(), reduced);
        }
        let dragged = point.is_some_and(|point| self.buttons.drag(point));
        changed || dragged
    }

    pub fn hover(&mut self, hovered: Option<Section>, reduced: bool) -> bool {
        if self.hovered == hovered {
            return false;
        }
        if let Some(section) = hovered {
            self.hover_y = offset(section);
            // Re-entering during a fade retains both velocity and position.
            if !self.hovering
                && self.hover_state.opacity == 0.0
                && (section != self.selected || self.hovered.is_none())
            {
                self.hover_state.y = self.hover_y;
                self.hover_state.y_velocity = 0.0;
            }
        }
        self.hovered = hovered;
        self.buttons
            .sync(hovered.as_ref(), self.pressed.as_ref(), reduced);
        self.retarget(reduced);
        true
    }

    pub fn select(&mut self, selected: Section, reduced: bool) {
        if self.selected != selected {
            self.selected = selected;
            self.selecting = true;
            self.retarget(reduced);
        }
    }

    fn retarget(&mut self, reduced: bool) {
        for (section, _) in SECTIONS {
            let target = if section == self.selected {
                ACTIVE
            } else if Some(section) == self.hovered {
                HOVERED
            } else {
                INACTIVE
            };
            self.ink[section as usize].retarget(target);
        }
        self.hovering = true;
        if reduced {
            self.advance(0.0, true);
        }
    }

    pub fn advance(&mut self, elapsed_seconds: f64, reduced_motion: bool) {
        self.buttons.advance(elapsed_seconds, reduced_motion);
        if self.selecting {
            let (visual, settled) = step_nav_pill(
                &mut self.pill,
                MenuNavStepInput {
                    target_y: offset(self.selected),
                    item_height: HEIGHT,
                    elapsed_seconds,
                    reduced_motion,
                },
            );
            self.visual = visual;
            self.selecting = !settled;
        }
        if self.hovering {
            let selected = self.hovered == Some(self.selected);
            self.hovering = !step_nav_hover(
                &mut self.hover_state,
                NavHoverStepInput {
                    target_y: self.hover_y,
                    visible: self.hovered.is_some() && !selected,
                    selected,
                    elapsed_seconds,
                    reduced_motion,
                },
            );
        }
        for color in &mut self.ink {
            color.elapsed = if reduced_motion {
                FADE_SECONDS
            } else {
                (color.elapsed + elapsed_seconds).min(FADE_SECONDS)
            };
        }
    }

    pub fn pose(&self) -> [f64; 6] {
        [
            self.visual.translate_y,
            self.visual.scale_x,
            self.visual.scale_y,
            self.hover_state.y,
            self.hover_state.opacity.clamp(0.0, 1.0),
            self.hover_state.selected_opacity.clamp(0.0, 1.0) * 0.12,
        ]
    }

    fn draw_indicators(&self, canvas: &mut Canvas<'_>, accent: Color) {
        let [y, sx, sy, hover_y, alpha, overlay] = self.pose();
        canvas.target.opacity = alpha * 24.0 / 255.0;
        let hovered = self
            .hovered
            .map(|id| self.buttons.transform(&id, 0.94))
            .unwrap_or_default();
        let hover = hovered.rect([29.0, TOP + hover_y, WIDTH, HEIGHT]);
        canvas.fill(hover, hovered.radius(14.0), accent);
        let active = [
            116.0 - WIDTH * sx / 2.0,
            TOP + y + HEIGHT * (1.0 - sy) / 2.0,
            WIDTH * sx,
            HEIGHT * sy,
        ];
        canvas.target.opacity = 1.0;
        let tint = crate::canvas::tint(accent, [228, 230, 235], overlay);
        let selected = self.buttons.transform(&self.selected, 0.94);
        canvas.fill(
            selected.rect(active),
            selected.radius(14.0 * sy.min(sx)),
            tint,
        );
    }

    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        (icons, locale): (&GrayImage, &LocaleService),
        (accent, searching, entrance, feedback): (
            Color,
            bool,
            Option<&super::entrance::Entrance>,
            &super::feedback::Feedback,
        ),
    ) -> Result<()> {
        if !searching {
            self.draw_indicators(canvas, accent);
        }
        for (section, key) in SECTIONS {
            let (fade, offset_y) = entrance.map_or((1.0, 0.0), |motion| motion.row(section));
            if fade <= 0.0 {
                continue;
            }
            let center = TOP + offset(section) + HEIGHT / 2.0 + offset_y;
            let [r, g, b, opacity] = if searching {
                INACTIVE
            } else {
                self.ink[section as usize].current()
            };
            let badge = feedback.badge_pose(key);
            let show_badge = badge.is_some_and(|(alpha, _)| alpha > 0.0);
            let max_w = if show_badge { 86.0 } else { NAV_LABEL_MAX_W };
            canvas.target.opacity =
                fade * f64::from(opacity) / 255.0 * if searching { 0.35 } else { 1.0 };
            let button = self.buttons.transform(&section, 0.94);
            canvas.morph_icon(
                1.0,
                (icons, section as u32),
                button.point((48.0, center)),
                (button.scale, 0.0, [r, g, b]),
            );
            let (x, y) = button.point((65.0, center));
            draw_nav_label(canvas, &locale.get(key), (x, y, max_w), [r, g, b])?;
            if show_badge && let Some((alpha, scale)) = badge {
                draw_new_badge(canvas, locale, (197.0, center), (fade * alpha, scale))?;
            }
        }
        canvas.target.opacity = 1.0;
        Ok(())
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "DirectWrite accepts f32 font sizes; sidebar labels stay in 10.4..=13.0 DIPs"
)]
fn nav_label_em(canvas: &mut Canvas<'_>, text: &str, max_w: f64) -> Result<f32> {
    let base_em = 13.0_f32;
    let adv = canvas.font.label(text, base_em)?.advance / canvas.target.scale;
    if adv > max_w {
        Ok((13.0 * ((max_w - 0.5) / adv).clamp(0.80, 1.0)) as f32)
    } else {
        Ok(base_em)
    }
}

fn draw_nav_label(
    canvas: &mut Canvas<'_>,
    text: &str,
    (x, y, max_w): (f64, f64, f64),
    color: Color,
) -> Result<()> {
    let em = nav_label_em(canvas, text, max_w)?;
    canvas.menu_text(text, (x, y, max_w), (em, color))
}

pub(super) fn draw_new_badge(
    canvas: &mut Canvas<'_>,
    locale: &LocaleService,
    (right, center_y): (f64, f64),
    (opacity, scale): (f64, f64),
) -> Result<()> {
    let text = locale.get("common.new");
    let tw = canvas.font.label(&text, 9.0)?.advance / canvas.target.scale;
    let w = (tw + 10.0) * scale;
    let h = 15.0 * scale;
    let x = right - w;
    let y = center_y - h * 0.5;
    let prev = canvas.target.opacity;
    canvas.target.opacity = opacity;
    canvas.fill([x, y, w, h], 4.0 * scale, [157, 218, 184]);
    canvas.label(&text, (x + w * 0.5, center_y), (9.0, [21, 48, 34]))?;
    canvas.target.opacity = prev;
    Ok(())
}
