//! SpotlightWindow.xaml. Positions are relative to Shell in DIPs.
use super::{
    motion::{AiGlowAnim, Glide, Pose, Scalar, back_out_022, cubic_in_out, mode_pop, reveal},
    search::{Action, CollapseSnapshot, ROW, Search, VIEWPORT},
    solid_icons::{self, MorphIcon, SolidIcon},
};
use crate::canvas::{layout_count, pixel_bound, tint};
use crate::{
    Result,
    canvas::{Canvas, Color, Target, WHITE},
    clock::Clip,
    motion::{mix, progress, spline},
    settings_editor::SWATCHES,
    text::{Font, Weight},
};
use image::RgbaImage;
use std::collections::HashMap;
use vnotch_core::{
    foundation::{
        catalog_match::normalize_for_loose_match,
        controls::highlighted_text_fill_mask_utf8,
        math::{MenuSurfaceMotionState, step_menu_surface},
    },
    glass::{RoundedRectQuery, rounded_rect_inside_superellipse},
    i18n::LocaleService,
    spotlight::{
        PresentationFlags, PresentationInput, SearchCompleteness, SpotlightPresentation,
        SpotlightResultKind, SpotlightSearchItem, resolve_presentation,
    },
};
pub const WIDTH: f64 = 968.;
pub const HEIGHT: f64 = 650.;
pub(super) const DISPLAY_LINE_HEIGHT: f64 = 1.193_333_333_333_333_4;
pub const ACTION_TOP: f64 = 72. + 6. + 32. + 6. + 7.;
pub const ACTION_ROW: f64 = 16. + 13.5 * DISPLAY_LINE_HEIGHT;

pub struct PinFeedback {
    pub target: String,
    pub pinned: bool,
    pub started: f64,
    pub duration: f64,
    pub generation: u64,
    pub session: u64,
}
impl PinFeedback {
    pub fn reveal(&self, now: f64) -> f64 {
        let t = progress(now - self.started, self.duration);
        let eased = 1. - (1. - t).powi(3);
        if self.pinned { eased } else { 1. - eased }
    }
    pub fn finished(&self, now: f64) -> bool {
        now >= self.started + self.duration
    }
}

const FLAG_SHADOW: u8 = 1;
const FLAG_LIQUID_GLASS: u8 = 2;
const FLAG_HIDE_GLASS_RIMS: u8 = 4;

#[derive(Clone, Copy)]
pub struct ModelFlags(u8);

impl Default for ModelFlags {
    fn default() -> Self {
        Self(FLAG_SHADOW)
    }
}

pub struct EscBadge(pub Scalar);

impl Default for EscBadge {
    fn default() -> Self {
        Self(Scalar::new(1.))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContextAction {
    Copy,
    Paste,
    SelectAll,
    ExcludedFolders,
}

pub struct ContextItem {
    pub action: ContextAction,
    pub label: String,
    pub enabled: bool,
}

pub struct ContextMenu {
    pub origin: (f64, f64),
    pub items: Vec<ContextItem>,
    pub focus: Option<usize>,
    pub pressed: Option<usize>,
    width: f64,
    motion: MenuSurfaceMotionState,
    highlight: Glide,
    last_frame: Option<f64>,
}

fn resting_ctx_motion() -> MenuSurfaceMotionState {
    MenuSurfaceMotionState {
        scale_x: 1.,
        scale_y: 1.,
        x: 0.,
        y: 0.,
        opacity: 1.,
        scale_x_velocity: 0.,
        scale_y_velocity: 0.,
        x_velocity: 0.,
        y_velocity: 0.,
        opacity_velocity: 0.,
    }
}

impl ContextMenu {
    pub fn open_at(
        origin: (f64, f64),
        items: Vec<ContextItem>,
        width: f64,
        (now, reduced): (f64, bool),
    ) -> Self {
        let mut motion = resting_ctx_motion();
        let last_frame = if reduced {
            None
        } else {
            motion.scale_x = 0.985;
            motion.scale_y = 0.99;
            motion.y = -2.;
            motion.opacity = 0.;
            Some(now)
        };
        Self {
            origin,
            items,
            focus: None,
            pressed: None,
            width,
            motion,
            highlight: Glide::default(),
            last_frame,
        }
    }

    fn raw_bounds(&self) -> [f64; 4] {
        let h = 10. + layout_count(self.items.len()) * 32.;
        [self.origin.0, self.origin.1, self.width, h]
    }

    fn project(&self, [left, top, width, height]: [f64; 4]) -> [f64; 4] {
        let (ox, oy) = self.origin;
        let motion = self.motion;
        [
            ox + (left - ox) * motion.scale_x + motion.x,
            oy + (top - oy) * motion.scale_y + motion.y,
            width * motion.scale_x,
            height * motion.scale_y,
        ]
    }

    pub fn bounds(&self) -> [f64; 4] {
        self.project(self.raw_bounds())
    }

    fn row_rect(&self, index: usize) -> [f64; 4] {
        let (ox, oy) = self.origin;
        self.project([
            ox + 5.,
            oy + 5. + layout_count(index) * 32.,
            self.width - 10.,
            32.,
        ])
    }

    pub fn contains(&self, px: f64, py: f64) -> bool {
        let [left, top, width, height] = self.bounds();
        (left..left + width).contains(&px) && (top..top + height).contains(&py)
    }

    pub fn hit(&self, px: f64, py: f64) -> Option<usize> {
        self.items.iter().enumerate().find_map(|(idx, item)| {
            let [left, top, width, height] = self.row_rect(idx);
            (item.enabled
                && (left..left + width).contains(&px)
                && (top..top + height).contains(&py))
            .then_some(idx)
        })
    }

    pub fn moving(&self, now: f64) -> bool {
        self.last_frame.is_some() || self.highlight.moving(now)
    }

    pub fn advance(&mut self, now: f64, reduced: bool) {
        if let Some(last) = self.last_frame {
            let settled = step_menu_surface(&mut self.motion, (now - last) / 1000., reduced);
            self.last_frame = (!settled).then_some(now);
        }
        if reduced {
            self.highlight.snap_to(
                self.focus
                    .map(|i| (self.origin.1 + 5. + layout_count(i) * 32., 32.)),
            );
        }
    }

    pub fn set_focus(&mut self, index: Option<usize>, now: f64, reduced: bool) {
        self.focus = index;
        let rect = index.map(|i| (self.origin.1 + 5. + layout_count(i) * 32., 32.));
        self.highlight.track(rect, now, reduced);
    }

    pub fn set_pressed(&mut self, index: Option<usize>, now: f64, reduced: bool) {
        self.pressed = index;
        let dur = if reduced { 0. } else { 110. };
        self.highlight.press(index.is_some(), now, dur);
    }

    pub fn step(&mut self, delta: i32, now: f64, reduced: bool) {
        let count = self.items.len();
        if count == 0 {
            return;
        }
        let back = delta < 0;
        let mut idx = self.focus.unwrap_or(if back { 0 } else { count - 1 });
        for _ in 0..count {
            idx = (idx + if back { count - 1 } else { 1 }) % count;
            if self.items[idx].enabled {
                self.set_focus(Some(idx), now, reduced);
                break;
            }
        }
    }

    pub fn draw(&self, surface: &mut Canvas<'_>, accent: Color, now: f64) -> Result<()> {
        let old_op = surface.target.opacity;
        surface.target.opacity = old_op * self.motion.opacity;
        let bounds = self.bounds();
        let inner = [
            bounds[0] + 1.,
            bounds[1] + 1.,
            bounds[2] - 2.,
            bounds[3] - 2.,
        ];
        surface.fill(bounds, 10., [0x45, 0x49, 0x52]);
        surface.fill(inner, 9., [24, 26, 30]);
        draw_rim(surface, bounds, 10., (WHITE, 0.35));
        self.draw_highlight(surface, accent, now);
        let res = self.draw_rows(surface);
        surface.target.opacity = old_op;
        res
    }

    fn draw_highlight(&self, surface: &mut Canvas<'_>, accent: Color, now: f64) {
        let alpha = self.highlight.alpha.value(now);
        if alpha <= 0.001 {
            return;
        }
        let rect = self.project([
            self.origin.0 + 5.,
            self.highlight.y.value(now),
            self.width - 10.,
            self.highlight.height.value(now),
        ]);
        let hi = tint([24, 26, 30], accent, 30. / 255.);
        let fill = tint(hi, [54, 58, 67], 0.45 * self.highlight.pressed.value(now));
        let old = surface.target.opacity;
        surface.target.opacity = old * alpha;
        surface.fill(rect, 6., fill);
        surface.target.opacity = old;
        draw_rim(surface, rect, 6., (WHITE, 0.3 * alpha));
    }

    fn draw_rows(&self, surface: &mut Canvas<'_>) -> Result<()> {
        let sx = self.motion.scale_x;
        for (i, item) in self.items.iter().enumerate() {
            let [x, y, w, h] = self.row_rect(i);
            let old = surface.target.opacity;
            if !item.enabled {
                surface.target.opacity = old * 0.45;
            }
            surface.left(
                &item.label,
                (x + 12. * sx, y + h * 0.5, (w - 24. * sx).max(8.)),
                (12.5, [238, 240, 244]),
            )?;
            surface.target.opacity = old;
        }
        Ok(())
    }
}

pub(super) fn scrollbar_thumb(
    [x, y, w, track]: [f64; 4],
    scroll: f64,
    viewport: f64,
    content: f64,
) -> [f64; 4] {
    let max_scroll = (content - viewport).max(1.);
    let thumb = (track * viewport / content.max(1.)).max(16.).min(track);
    let offset = (track - thumb) * (scroll / max_scroll).clamp(0., 1.);
    [x, y + offset, w, thumb]
}

pub(super) fn search_scrollbar_track(pose_height: f64) -> [f64; 4] {
    let viewport = (pose_height - 80.).clamp(0., VIEWPORT);
    [705.5, 74., 4., (viewport - 4.).max(0.)]
}

#[derive(Default)]
pub struct Model {
    pub search: Search,
    pub selection: (usize, usize),
    pub focus: bool,
    pub typed: Option<f64>,
    pub blink_at: f64,
    pub hover: Option<usize>,
    pub hover_at: f64,
    pub menu: Vec<Action>,
    pub index: usize,
    pub menu_at: f64,
    pub(super) menu_exit: Option<f64>,
    pub(super) menu_from: f64,
    pub(super) menu_selected_at: f64,
    pub(super) menu_prev_index: Option<usize>,
    pub result_hover: Glide,
    pub menu_hover: Glide,
    pub menu_back_hover: Scalar,
    pub menu_back_press: Scalar,
    pub header_hover: Scalar,
    pub header_press: Scalar,
    pub mode_morph_at: Option<f64>,
    pub mode_from: Option<MorphIcon>,
    pub mode_switch_at: Option<f64>,
    pub ai_glow: AiGlowAnim,
    pub esc_badge: EscBadge,
    pub collapse: Option<CollapseSnapshot>,
    pub prompt_reveal_at: Option<f64>,
    pub pin_feedback: Option<PinFeedback>,
    pub failure: String,
    pub icons: HashMap<String, RgbaImage>,
    pub ai: bool,
    pub brand: Option<vnotch_core::spotlight::AiProvider>,
    pub provider_menu: Option<super::ai::ProviderMenu>,
    pub context_menu: Option<ContextMenu>,
    pub chat_press: Option<(usize, super::ai::Button)>,
    pub chat_copied: Option<(usize, f64)>,
    pub chat_motion: super::chat_view::ChatMotion,
    pub agent: Option<super::chat_view::Agent>,
    pub chat_top: Option<f64>,
    pub chat_bottom: Option<f64>,
    pub transcript_sel: Option<super::chat_view::TranscriptSel>,
    pub panel: Vec<super::chat_view::Entry>,
    pub panel_height: f64,
    pub scroll: usize,
    pub reveal_at: Option<f64>,
    pub morph_snapshot: Option<(RgbaImage, f64)>,
    pub ear_opacity: f64,
    pub glass_dark: f64,
    pub glass_power: f64,
    pub flags: ModelFlags,
    pub reduced: bool,
}
impl Model {
    pub fn input_focused(&self) -> bool {
        self.focus
            && (!self.ai || self.index == usize::MAX)
            && self.provider_menu.is_none()
            && self.context_menu.is_none()
    }

    pub fn enable_shadow(&self) -> bool {
        self.flags.0 & FLAG_SHADOW != 0
    }
    pub fn set_enable_shadow(&mut self, on: bool) {
        if on {
            self.flags.0 |= FLAG_SHADOW;
        } else {
            self.flags.0 &= !FLAG_SHADOW;
        }
    }
    pub fn liquid_glass(&self) -> bool {
        self.flags.0 & FLAG_LIQUID_GLASS != 0
    }
    pub fn set_liquid_glass(&mut self, on: bool) {
        if on {
            self.flags.0 |= FLAG_LIQUID_GLASS;
        } else {
            self.flags.0 &= !FLAG_LIQUID_GLASS;
        }
    }
    pub fn hide_glass_rims(&self) -> bool {
        self.flags.0 & FLAG_HIDE_GLASS_RIMS != 0
    }
    pub fn set_hide_glass_rims(&mut self, on: bool) {
        if on {
            self.flags.0 |= FLAG_HIDE_GLASS_RIMS;
        } else {
            self.flags.0 &= !FLAG_HIDE_GLASS_RIMS;
        }
    }
    pub fn collapsing(&self, now: f64) -> bool {
        !self.ai
            && !self.menu_open()
            && self.search.rows.is_empty()
            && self.search.status(now).is_none()
            && self
                .collapse
                .as_ref()
                .is_some_and(|c| now - c.started < 240.)
    }
    pub fn sync_esc_badge(&mut self, now: f64) {
        let show = self.ai || self.height(now) <= 66.;
        let dur = if self.reduced { 0. } else { 140. };
        self.esc_badge.0.set(f64::from(show), now, dur);
    }
    pub fn max_chat_scroll(&self) -> usize {
        pixel_bound((self.panel_height - 426.).ceil().max(0.)) as usize
    }
    pub fn show_menu(&mut self, now: f64) {
        if let Some(row) = self.search.current() {
            self.menu = super::search::actions(row);
            self.menu_at = now;
            self.menu_exit = None;
            self.menu_from = 0.;
            self.menu_selected_at = now;
            self.menu_prev_index = None;
            self.menu_hover.clear();
            self.menu_back_hover.snap(0.);
            self.menu_back_press.snap(0.);
            self.index = 0;
            self.hover = None;
        }
    }
    pub fn menu_open(&self) -> bool {
        !self.menu.is_empty() && self.menu_exit.is_none()
    }
    pub fn menu_moving(&self, now: f64) -> bool {
        !self.menu.is_empty()
            && match self.menu_exit {
                Some(start) => now - start < 270.,
                None => {
                    now - self.menu_at < 280. + layout_count(self.menu.len()) * 18.
                        || now - self.menu_selected_at < 165.
                }
            }
    }
    pub fn close_menu(&mut self, now: f64) {
        self.menu_hover.track(None, now, self.reduced);
        let dur = if self.reduced { 0. } else { 120. };
        self.menu_back_hover.set(0., now, dur);
        self.menu_back_press.set(0., now, dur);
        if self.reduced {
            self.menu.clear();
        } else {
            self.menu_exit = Some(now);
        }
    }
    fn action_position(&self, now: f64) -> f64 {
        let target = layout_count(self.index) * ACTION_ROW;
        if self.reduced {
            return target;
        }
        mix(
            self.menu_from,
            target,
            reveal(progress(now - self.menu_selected_at, 165.)),
        )
    }
    pub fn select_action(&mut self, i: usize, now: f64) {
        if self.menu_open() && i < self.menu.len() && self.index != i {
            self.menu_from = self.action_position(now);
            self.menu_prev_index = Some(self.index);
            self.menu_selected_at = now;
            self.index = i;
        }
    }
    pub(super) fn partial_hint(&self) -> bool {
        !self.ai
            && !self.menu_open()
            && !self.search.rows.is_empty()
            && self.search.completeness == Some(SearchCompleteness::Partial)
    }
    pub fn height(&self, now: f64) -> f64 {
        let content = if self.ai {
            let minimum = if self.provider_menu.is_some() {
                244.
            } else {
                200.
            };
            self.panel_height.clamp(minimum, 426.)
        } else if self.menu_open() {
            ACTION_TOP - 72. + 2. + layout_count(self.menu.len()) * ACTION_ROW
        } else if !self.search.rows.is_empty() {
            (layout_count(self.search.rows.len()) * ROW).min(VIEWPORT)
        } else if self.search.status(now).is_some() {
            130.
        } else {
            0.
        };
        let content = content
            + if self.partial_hint() {
                10. + 11. * DISPLAY_LINE_HEIGHT
            } else {
                0.
            };
        let failure = if self.failure.is_empty() { 0. } else { 34. };
        if content + failure == 0. {
            66.
        } else {
            80. + content + failure
        }
    }
}
pub struct View {
    pub image: RgbaImage,
    pub scale: f64,
    pub loc: LocaleService,
    pub(super) font: Font,
    regular: Font,
    glyphs: Font,
    pub accent: Color,
    pub offset: f64,
    pub limit: f64,
    pub damage_bottom: u32,
    previous_bottom: u32,
    glass: Option<crate::glass::Plate>,
}
impl View {
    pub fn new(dpi: u32, language: &str) -> Result<Self> {
        let scale = f64::from(dpi) / 96.;
        let loc = LocaleService::new(&[]);
        loc.set_language(language);
        Ok(Self {
            image: RgbaImage::new(
                pixel_bound((WIDTH * scale).round()),
                pixel_bound((HEIGHT * scale).round()),
            ),
            scale,
            loc,
            font: Font::animated(dpi, Weight::Bold)?,
            regular: Font::animated(dpi, Weight::Regular)?,
            glyphs: Font::icons(dpi)?,
            accent: SWATCHES[0].1,
            damage_bottom: 0,
            previous_bottom: 0,
            offset: 0.,
            limit: 620.,
            glass: None,
        })
    }
    pub fn set_glass(&mut self, plate: Option<crate::glass::Plate>) {
        self.glass = plate;
    }
    pub fn align_glass(&mut self, req: &crate::glass::worker::Request) {
        if let Some(plate) = &mut self.glass {
            plate.align(req);
        }
    }
    pub fn set_accent(&mut self, id: &str) {
        self.accent = SWATCHES
            .iter()
            .find(|s| s.0 == id)
            .unwrap_or(&SWATCHES[0])
            .1;
    }
    pub fn hit(&mut self, text: &str, x: f64) -> Result<usize> {
        let mut end = 0;
        let mut cursor = 0.;
        for (units, width) in self.font.clusters(text, 20.)? {
            if f64::midpoint(cursor, width) > x + self.offset - 27. {
                break;
            }
            cursor = width;
            end = units;
        }
        Ok(super::chat_view::clamp_utf16_col(text, end))
    }
    pub fn draw(&mut self, model: &Model, pose: Pose, now: f64) -> Result<()> {
        let shell_origin = ((WIDTH - pose.width) * 0.5, SHELL_TOP);
        let clip = self.prepare(model, pose, shell_origin);
        let content_origin = (shell_origin.0, SHELL_TOP + pose.offset);
        let mut frame = Frame {
            surface: Canvas {
                target: Target {
                    clip,
                    image: &mut self.image,
                    origin: content_origin,
                    scale: self.scale,
                    opacity: pose.content,
                },
                font: &mut self.font,
            },
            glyphs: &mut self.glyphs,
            regular: &mut self.regular,
            loc: &self.loc,
            accent: self.accent,
            model,
            pose,
            now,
        };
        let visible = model.height(now) > 66. || model.collapsing(now);
        self.limit = frame.header()?;
        self.offset = frame.input(self.limit)?;
        if visible {
            frame.results()?;
        }
        frame.draw_overlays(shell_origin)?;
        if pose.opacity < 1. {
            self.fade(pose);
        }
        Ok(())
    }

    fn prepare(&mut self, model: &Model, pose: Pose, (x, y): (f64, f64)) -> Clip {
        let scale = self.scale;
        let bottom = pixel_bound(((y + pose.height + 25.) * scale).ceil()).min(self.image.height());
        self.damage_bottom = bottom.max(self.previous_bottom);
        self.previous_bottom = bottom;
        let pixels = self.image.width() as usize * 4 * self.damage_bottom as usize;
        self.image.as_mut()[..pixels].fill(0);
        if model.liquid_glass() {
            paint_glass_shell(
                &mut self.image,
                self.glass.as_ref(),
                model,
                (pose, x, y, scale),
            );
        } else {
            shell(
                &mut self.image,
                pose,
                (x, y),
                (scale, model.enable_shadow()),
            );
            if model.ear_opacity > 0.001 {
                draw_shell_ears(&mut self.image, pose, (x, y), (scale, model.ear_opacity));
            }
        }
        Clip {
            left: pixel_bound(((x + 1.) * scale).round()),
            top: pixel_bound(((y + 1.) * scale).round()),
            right: pixel_bound(((x + pose.width - 1.) * scale).round()),
            bottom: pixel_bound(((y + pose.height - 1.) * scale).round()),
        }
    }

    fn fade(&mut self, pose: Pose) {
        let scale = self.scale;
        let opacity = pose.opacity;
        let fade_lut: [u8; 256] = std::array::from_fn(|v| {
            crate::render::byte(f64::from(u8::try_from(v).unwrap_or(255)) * opacity)
        });
        let inside_alpha_lut: [u8; 256] = std::array::from_fn(|v| {
            let a = fade_lut[v];
            a.saturating_add(crate::render::byte((255. - f64::from(a)) * opacity))
        });
        let width_px = self.image.width();
        let stride = width_px as usize;
        let active_rows = self.damage_bottom as usize;
        let (pixels, _) = self.image.as_mut().as_chunks_mut::<4>();
        let thresh_in = pose.radius - 1. - 0.5 / scale;
        let thresh_out = pose.radius - 1. + 0.5 / scale;
        for (row_index, row) in pixels[..stride * active_rows]
            .chunks_exact_mut(stride)
            .enumerate()
        {
            let v = ((layout_count(row_index) + 0.5) / scale - SHELL_TOP - pose.height * 0.5).abs()
                - pose.height * 0.5
                + pose.radius;
            fade_spotlight_row(
                row,
                (&fade_lut, &inside_alpha_lut),
                (pose, scale, v),
                (thresh_in, thresh_out),
            );
        }
    }
}

const SHELL_TOP: f64 = 16.;
struct Frame<'a> {
    surface: Canvas<'a>,
    glyphs: &'a mut Font,
    regular: &'a mut Font,
    loc: &'a LocaleService,
    accent: Color,
    model: &'a Model,
    pose: Pose,
    now: f64,
}

impl Frame<'_> {
    fn entering(&self) -> Option<f64> {
        self.model
            .reveal_at
            .filter(|_| !self.model.reduced)
            .map(|t| self.now - t)
    }

    fn mode_switch(&self) -> Option<f64> {
        self.model
            .mode_switch_at
            .filter(|_| !self.model.reduced)
            .map(|t| self.now - t)
    }

    fn mode_icon_size(&self) -> f64 {
        let pop = self
            .model
            .mode_morph_at
            .filter(|_| !self.model.reduced)
            .map_or(1., |t| mode_pop(self.now - t));
        19. * pop * (1. - 0.04 * self.model.header_press.value(self.now))
    }

    fn draw_mode_icon(&mut self, center: (f64, f64), size: f64) -> Result<()> {
        let model = self.model;
        if let Some(t) = model.mode_morph_at
            && !model.reduced
            && self.now - t < 380.
        {
            let target_icon = if model.ai {
                MorphIcon::from_brand(model.brand)
            } else {
                MorphIcon::Magnifier
            };
            let from_icon = model.mode_from.unwrap_or(if model.ai {
                MorphIcon::Magnifier
            } else {
                MorphIcon::from_brand(model.brand)
            });
            let ease = 1. - (1. - progress(self.now - t, 380.)).powi(3);
            solid_icons::draw_mode_morph(
                &mut self.surface,
                (from_icon, target_icon),
                (center.0, center.1, size),
                ease,
            );
        } else if model.ai {
            super::chat_view::brand(&mut self.surface, model.brand, center, size)?;
        } else {
            magnifier(&mut self.surface, center, size, 0.);
        }
        Ok(())
    }

    fn header(&mut self) -> Result<f64> {
        let (model, pose) = (self.model, self.pose);
        let badge = if model.ai {
            format!("TAB · {}", self.loc.get("spotlight.searchMode"))
        } else {
            "TAB · AI".into()
        };
        let mut right = 720. - 54.;
        let badge_opacity = model.esc_badge.0.value_quad(self.now);
        if badge_opacity > 0.001 {
            self.surface.target.opacity *= badge_opacity;
            let hover = model.header_hover.value(self.now);
            let press = model.header_press.value(self.now);
            let style = (11., [208, 208, 216], hover, press);
            right -= draw_badge_state(&mut self.surface, &badge, (right, 33.), style)?;
            self.surface.target.opacity = pose.content;
        }
        self.draw_mode_icon((720. - 30.5, 33.), self.mode_icon_size())?;
        Ok(right - 16.)
    }

    fn input(&mut self, limit: f64) -> Result<f64> {
        let surface = &mut self.surface;
        let clip = surface.target.clip;
        let x = surface.target.origin.0;
        let scale = surface.target.scale;
        let model = self.model;
        let search = &model.search;
        surface.target.clip.right = clip.right.min(pixel_bound(((x + limit) * scale).round()));
        surface.target.clip.left = clip.left.max(pixel_bound(((x + 23.) * scale).round()));
        let (selection_start, selection_end) = model.selection;
        let start = advance(surface, &search.query, selection_start)?;
        let end = if selection_start == selection_end {
            start
        } else {
            advance(surface, &search.query, selection_end)?
        };
        let offset = (25. + end - limit + 2.).max(0.);
        let left = 27. - offset;
        let focused = model.input_focused();
        if focused && selection_start != selection_end {
            let (x0, x1) = (start.min(end), start.max(end));
            surface.fill([left + x0, 22., x1 - x0, 24.], 0., [89; 3]);
        }
        self.query(offset, limit)?;
        self.surface.target.clip = clip;
        if focused && selection_start == selection_end {
            self.caret(left + end);
        }
        Ok(offset)
    }

    fn draw_placeholder(&mut self, limit: f64) -> Result<()> {
        let key = if self.model.ai {
            "spotlight.ai.placeholder"
        } else {
            "spotlight.placeholder"
        };
        let label = self.loc.get(key);
        let bounds = (30., 33., limit - 30.);
        if label.chars().any(|ch| matches!(ch, '\u{600}'..='\u{6ff}')) {
            self.surface
                .with_font(self.regular)
                .menu_text(&label, bounds, (20., [153; 3]))
        } else {
            let color = if self.model.ai {
                [212, 215, 222]
            } else {
                [153; 3]
            };
            self.surface.menu_text(&label, bounds, (20., color))
        }
    }

    fn query(&mut self, offset: f64, limit: f64) -> Result<()> {
        let model = self.model;
        let search = &model.search;
        if search.query.is_empty() {
            return self.draw_placeholder(limit);
        }
        let surface = &mut self.surface;
        let left = 27. - offset;
        let mut label = surface.font.private_label(&search.query, 20.)?;
        let width = label.advance / surface.target.scale;
        if model.ai
            && !model.reduced
            && let Some(start) = model.prompt_reveal_at
        {
            apply_prompt_reveal(&mut label, self.now - start, surface.target.scale);
        }
        surface
            .target
            .draw_label(&label, (left + width * 0.5, 34.), [236; 3])?;
        if !model.ai
            && offset == 0.
            && search.ready()
            && let Some(item) = search.rows.first()
        {
            completion(surface, item, &search.query, (left + width, limit))?;
        }
        Ok(())
    }

    fn caret(&mut self, x: f64) {
        let model = self.model;
        let now = self.now;
        let surface = &mut self.surface;
        let (alpha, glow) = super::motion::caret(
            now - model.blink_at,
            model.typed.map(|t| now - t),
            model.reduced,
        );
        surface.target.opacity *= alpha;
        caret_glow(surface, x + 1., glow);
        surface.fill([x, 22., 2., 22.], 1., WHITE);
        surface.target.opacity = self.pose.content;
    }

    fn draw_chat(&mut self) -> Result<()> {
        // AiPanel sits inside the clipped content grid. Reserve its lower
        // margin (4), the grid margin (7) and shell border (1) during reveal.
        let target = &mut self.surface.target;
        let bottom = (target.origin.1 + self.pose.height - 12.) * target.scale;
        target.clip.bottom = target.clip.bottom.min(pixel_bound(bottom.round()));
        if target.clip.bottom <= target.clip.top {
            return Ok(());
        }
        if let Some(t) = self.mode_switch() {
            let remaining = 1. - spline(progress(t, 280.), (0.23, 1.), (0.32, 1.));
            self.surface.target.opacity *= 1. - 0.35 * remaining;
            self.surface.target.origin.1 += 6. * remaining;
        }
        let chat = super::chat_view::ChatFrame {
            model: self.model,
            loc: self.loc,
            now: self.now,
        };
        // WPF fades the entire panel. Blending each nested fill individually
        // would leave the suggestion interiors brighter than their parent.
        let opacity = self.surface.target.opacity;
        if self.model.liquid_glass() && opacity < 1. {
            let (ox, oy) = self.surface.target.origin;
            let mut result = Ok(());
            self.surface.group([-ox, -oy, WIDTH, HEIGHT], |surface| {
                result = chat.draw(surface, self.glyphs, self.accent);
            });
            return result;
        }
        self.surface.target.opacity = 1.;
        chat.draw(&mut self.surface, self.glyphs, self.accent)?;
        self.fade_chat(opacity);
        self.surface.target.opacity = opacity;
        Ok(())
    }

    fn fade_chat(&mut self, opacity: f64) {
        if opacity >= 1. {
            return;
        }
        // The shell underneath the clipped panel is black. Scale RGB once,
        // keeping the shell's coverage and rounded edges intact.
        let target = &mut self.surface.target;
        let clip = target.clip;
        let levels: [u8; 256] =
            std::array::from_fn(|i| crate::render::byte(layout_count(i) * opacity));
        let stride = target.image.width() as usize * 4;
        let rows = target.image.as_mut().chunks_exact_mut(stride);
        for row in rows.take(clip.bottom as usize).skip(clip.top as usize) {
            let pixels = row.as_chunks_mut::<4>().0;
            for pixel in &mut pixels[clip.left as usize..clip.right as usize] {
                for channel in &mut pixel[..3] {
                    *channel = levels[usize::from(*channel)];
                }
            }
        }
    }

    fn draw_collapse(&mut self, snap: &CollapseSnapshot) -> Result<()> {
        let elapsed = self.now - snap.started;
        let fade = 1. - reveal(progress(elapsed, 180.));
        if fade <= 0.001 {
            return Ok(());
        }
        let shift = -6. * reveal(progress(elapsed, 220.));
        let old_op = self.surface.target.opacity;
        let old_y = self.surface.target.origin.1;
        let clip = self.surface.target.clip;
        self.surface.target.opacity = old_op * fade;
        self.surface.target.origin.1 = old_y + shift;
        let res = if let Some(key) = snap.status {
            self.status(key)
        } else {
            let viewport = (self.pose.height - 80.).clamp(0., VIEWPORT);
            self.draw_snapshot_rows(snap, viewport)?;
            if snap.partial {
                self.surface.target.clip = clip;
                let y = self.pose.height - 18.;
                self.surface.menu_text(
                    &self.loc.get("spotlight.partial.hint"),
                    (25., y, 670.),
                    (11., [212, 215, 222]),
                )?;
            }
            Ok(())
        };
        self.surface.target.opacity = old_op;
        self.surface.target.origin.1 = old_y;
        self.surface.target.clip = clip;
        res
    }

    fn draw_context_overlay(&mut self) -> Result<()> {
        let Some(menu) = &self.model.context_menu else {
            return Ok(());
        };
        let old = self.surface.target.clip;
        let (w, h) = self.surface.target.image.dimensions();
        self.surface.target.clip = Clip {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        let res = menu.draw(&mut self.surface, self.accent, self.now);
        self.surface.target.clip = old;
        res
    }

    fn draw_overlays(&mut self, shell_origin: (f64, f64)) -> Result<()> {
        let glow = self.model.ai_glow.value(self.now);
        if glow > 0.001 {
            draw_ai_glow(
                self.surface.target.image,
                self.pose,
                shell_origin,
                (self.surface.target.scale, glow),
            );
        }
        if let Some((snap, started)) = &self.model.morph_snapshot
            && !self.model.reduced
        {
            let alpha = 1. - cubic_in_out(progress(self.now - *started, 260.));
            if alpha > 0.001 {
                draw_morph_snapshot(
                    self.surface.target.image,
                    snap,
                    self.surface.target.clip,
                    (self.surface.target.scale, alpha),
                );
            }
        }
        self.draw_context_overlay()
    }

    fn results(&mut self) -> Result<()> {
        let (model, now) = (self.model, self.now);
        let entering = self.entering();
        let clip = self.surface.target.clip;
        let scale = self.surface.target.scale;
        if let Some(t) = entering {
            self.surface.target.opacity *= reveal(progress(t, 220.));
            self.surface.target.origin.1 -= 8. * (1. - reveal(progress(t, 250.)));
        }
        self.surface.fill([1., 65., 718., 1.], 0., [20; 3]);
        self.surface.target.clip.top = pixel_bound(((SHELL_TOP + 72.) * scale).round());
        if model.ai {
            self.draw_chat()?;
        } else if model.menu_open() || model.menu_moving(now) && !model.reduced {
            self.draw_action_transition()?;
        } else if let Some(key) = model.search.status(now) {
            self.status(key)?;
        } else if let Some(snap) = &model.collapse
            && model.collapsing(now)
        {
            self.draw_collapse(snap)?;
        } else {
            self.list()?;
        }
        if !model.failure.is_empty() {
            self.surface.target.clip = clip;
            self.surface.left(
                &model.failure,
                (23., self.pose.height - 17., 670.),
                (12., [255, 92, 100]),
            )?;
        }
        Ok(())
    }

    fn status(&mut self, key: &str) -> Result<()> {
        let model = self.model;
        let surface = &mut self.surface;
        if key == "spotlight.unavailable" {
            warning(surface);
        } else if key == "spotlight.searching" {
            let elapsed = if model.reduced {
                0.
            } else {
                self.now - model.search.grace
            };
            if !model.reduced {
                surface.target.opacity *= reveal(progress(elapsed, 150.));
            }
            search_activity(surface, elapsed);
        } else {
            surface
                .with_font(self.glyphs)
                .label("\u{e721}", (360., 110.), (24., [158; 3]))?;
        }
        surface.label(&self.loc.get(key), (360., 140.), (14., [216; 3]))?;
        surface.label(
            &self.loc.get(&format!("{key}.hint")),
            (360., 159.),
            (11., [158; 3]),
        )?;
        Ok(())
    }

    fn list(&mut self) -> Result<()> {
        let entering = self.entering();
        let mode_sw = self.mode_switch();
        let pose = self.pose;
        let surface = &mut self.surface;
        let scale = surface.target.scale;
        let clip = surface.target.clip;
        surface.target.clip.bottom = surface
            .target
            .clip
            .bottom
            .min(pixel_bound(((SHELL_TOP + 72. + VIEWPORT) * scale).round()));
        if let Some(t) = mode_sw {
            let rem = 1. - spline(progress(t, 240.), (0.23, 1.), (0.32, 1.));
            surface.target.opacity *= 1. - 0.35 * rem;
            surface.target.origin.1 += 6. * rem;
        } else if let Some(t) = entering {
            surface.target.origin.1 -= 6. * (1. - reveal(progress(t, 240.)));
        }
        let viewport = (pose.height - 80.).clamp(0., VIEWPORT);
        surface.target.clip.top = pixel_bound(((surface.target.origin.1 + 72.) * scale).round());
        surface.target.clip.bottom = surface.target.clip.bottom.min(pixel_bound(
            ((surface.target.origin.1 + 72. + viewport) * scale).round(),
        ));
        self.draw_rows(viewport)?;
        let surface = &mut self.surface;
        if self.model.partial_hint() {
            surface.target.clip = clip;
            let y = pose.height - 18.;
            surface.menu_text(
                &self.loc.get("spotlight.partial.hint"),
                (25., y, 670.),
                (11., [212, 215, 222]),
            )?;
        }
        Ok(())
    }
}

fn advance(surface: &mut Canvas<'_>, query: &str, column_index: usize) -> Result<f64> {
    let byte = super::chat_view::utf8_byte_at_utf16(query, column_index);
    if byte == 0 {
        return Ok(0.);
    }
    Ok(surface.font.private_label(&query[..byte], 20.)?.advance / surface.target.scale)
}

fn completion(
    surface: &mut Canvas<'_>,
    item: &SpotlightSearchItem,
    query: &str,
    (x, limit): (f64, f64),
) -> Result<()> {
    let title = presentation(item).display_title;
    let count = query.chars().count();
    if let Some((split, _)) = title.char_indices().nth(count)
        && title[..split].to_lowercase() == query.to_lowercase()
    {
        surface.left(
            &title[split..],
            (x, 34., (limit - x).max(0.)),
            (20., [148; 3]),
        )?;
    }
    Ok(())
}

fn presentation(row: &SpotlightSearchItem) -> SpotlightPresentation {
    resolve_presentation(
        PresentationInput {
            kind: row.kind,
            title: &row.title,
            subtitle: &row.subtitle,
            target: &row.target,
        },
        PresentationFlags {
            is_pinned: row.is_pinned,
            is_recent: row.is_recent,
        },
    )
}
fn draw_badge(
    c: &mut Canvas<'_>,
    text: &str,
    (right, cy): (f64, f64),
    (size, color): (f32, Color),
) -> Result<f64> {
    draw_badge_state(c, text, (right, cy), (size, color, 0., 0.))
}

fn draw_badge_state(
    canvas: &mut Canvas<'_>,
    text: &str,
    (right, cy): (f64, f64),
    (size, color, hover, press): (f32, Color, f64, f64),
) -> Result<f64> {
    let width = canvas.font.label(text, size)?.advance / canvas.target.scale + 20.;
    let height = 9. + f64::from(size) * 1.2;
    let rect = scale_rect(
        [right - width, cy - height / 2., width, height],
        1. - 0.04 * press,
    );
    let [x, y, w, bh] = rect;
    let border = tint([60, 60, 70], [98, 102, 114], hover.max(press).clamp(0., 1.));
    let fill = tint(tint([34, 34, 40], [48, 51, 60], hover), [58, 62, 72], press);
    canvas.fill(rect, 6., border);
    canvas.fill([x + 1., y + 1., w - 2., bh - 2.], 5., fill);
    if hover > 0.001 || press > 0.001 {
        draw_rim(canvas, rect, 6., (WHITE, 0.55 * hover.max(press)));
    }
    let ink = tint(color, WHITE, 0.35 * hover.max(press));
    canvas.label(text, (x + w * 0.5, y + bh * 0.5), (size, ink))?;
    Ok(width)
}

impl Frame<'_> {
    fn scrollbar(&mut self, viewport: f64, extent: f64) {
        let track = [705.5, 74., 4., (viewport - 4.).max(0.)];
        let thumb = scrollbar_thumb(track, self.model.search.scroll, viewport, extent);
        self.surface.fill(thumb, 2., [58; 3]);
    }

    fn draw_snapshot_rows(&mut self, snap: &CollapseSnapshot, viewport: f64) -> Result<()> {
        let extent = layout_count(snap.rows.len()) * ROW;
        let row_width = if viewport + 0.01 < extent { 684. } else { 704. };
        if let Some(sel) = snap.selected {
            let top = 74. + layout_count(sel) * ROW - snap.scroll;
            self.draw_selection_pill(top, row_width, 1.);
        }
        for (index, item) in snap.rows.iter().enumerate() {
            let y = 101. + layout_count(index) * ROW - snap.scroll;
            if !(44.0..540.).contains(&y) {
                continue;
            }
            self.row_with_query(item, &snap.published, y)?;
            if index < 9 {
                let text = format!("Ctrl+{}", index + 1);
                draw_badge(
                    &mut self.surface,
                    &text,
                    (row_width - 6., y),
                    (10., [153; 3]),
                )?;
            }
        }
        Ok(())
    }

    fn draw_rows(&mut self, viewport: f64) -> Result<()> {
        let search = &self.model.search;
        let extent = layout_count(search.rows.len()) * ROW;
        let scrolling = viewport + 0.01 < extent;
        let row_width = if scrolling { 684. } else { 704. };
        self.selection(row_width);
        let hover_alpha = self.model.result_hover.alpha.value(self.now);
        if hover_alpha > 0.001 {
            let y = 74. + self.model.result_hover.y.value(self.now) - search.scroll;
            self.hover_pill([8., y, row_width, 54.], hover_alpha);
        }
        if scrolling && viewport > 0. {
            self.scrollbar(viewport, extent);
        }
        for (index, item) in search.rows.iter().enumerate() {
            let y = 101. + layout_count(index) * ROW - search.scroll;
            if !(44.0..540.).contains(&y) {
                continue;
            }
            if hover_alpha <= 0.001 && self.model.hover == Some(index) {
                self.hover(y, row_width);
            }
            self.row_with_query(item, &search.published, y)?;
            if index < 9 {
                let text = format!("Ctrl+{}", index + 1);
                draw_badge(
                    &mut self.surface,
                    &text,
                    (row_width - 6., y),
                    (10., [153; 3]),
                )?;
            }
        }
        Ok(())
    }

    fn draw_selection_pill(&mut self, top: f64, row_width: f64, opacity: f64) {
        if opacity <= 0.001 {
            return;
        }
        let surface = &mut self.surface;
        let accent = self.accent;
        let old = surface.target.opacity;
        surface.target.opacity = old * opacity;
        let pill = [8., top, row_width, 54.];
        surface.fill(
            pill,
            8.,
            accent.map(|v| u8::try_from((u16::from(v) * 30 + 127) / 255).unwrap_or_default()),
        );
        draw_clipped_bar(surface, (pill, 8.), ([8., top + 4., 3., 46.], 1.5), accent);
        surface.target.opacity = old;
    }

    fn selection(&mut self, row_width: f64) {
        let model = self.model;
        let search = &model.search;
        let now = self.now;
        if search.selected.is_some() {
            let alpha = search
                .fade_at
                .filter(|_| !model.reduced)
                .map_or(1., |start| 1. - (1. - progress(now - start, 140.)).powi(2));
            let top =
                74. + search.glide(if model.reduced { f64::MAX } else { now }) - search.scroll;
            self.draw_selection_pill(top, row_width, alpha);
        } else if let Some((y, started)) = search.glide_fade_out
            && !model.reduced
            && now - started < 100.
        {
            let alpha = (1. - progress(now - started, 100.)).powi(2);
            self.draw_selection_pill(74. + y - search.scroll, row_width, alpha);
        }
    }

    fn hover_pill(&mut self, rect: [f64; 4], weight: f64) {
        let surface = &mut self.surface;
        let old = surface.target.opacity;
        surface.target.opacity = old * weight * 0.063;
        surface.fill(rect, 8., WHITE);
        surface.target.opacity = old;
        draw_rim(surface, rect, 8., (WHITE, 0.25 * weight));
    }

    fn hover(&mut self, y: f64, row_width: f64) {
        let model = self.model;
        let surface = &mut self.surface;
        let now = self.now;
        let old = surface.target.opacity;
        surface.target.opacity *= if model.reduced {
            0.063
        } else {
            progress(now - model.hover_at, 100.) * 0.063
        };
        surface.fill([8., y - 27., row_width, 54.], 8., WHITE);
        surface.target.opacity = old;
    }

    fn pin_reveal(&self, item: &SpotlightSearchItem) -> f64 {
        if let Some(fb) = &self.model.pin_feedback
            && fb.target.eq_ignore_ascii_case(&item.target)
        {
            if self.model.reduced {
                f64::from(fb.pinned)
            } else {
                fb.reveal(self.now)
            }
        } else {
            f64::from(item.is_pinned)
        }
    }

    fn row_with_query(&mut self, item: &SpotlightSearchItem, query: &str, y: f64) -> Result<()> {
        let model = self.model;
        let surface = &mut self.surface;
        let glyphs = &mut *self.glyphs;
        let info = presentation(item);
        if let Some(icon) = cached_icon(model, item) {
            draw_bitmap_icon(surface, icon, (22., y - 16.));
        } else if let Some(solid) = SolidIcon::for_item(item) {
            solid_icons::draw(surface, solid, (38., y), (22., [212, 215, 222]));
        } else {
            surface
                .with_font(glyphs)
                .label(info.glyph, (38., y), (20., [180; 3]))?;
        }
        if is_shortcut_target(&item.target) {
            solid_icons::draw_shortcut_arrow(&mut self.surface, (22., y - 16.));
        }
        let reveal = self.pin_reveal(item);
        if reveal > 0.001 {
            solid_icons::draw_media_pin_badge(&mut self.surface, (22., y - 16.), reveal);
        }
        let title_y = if item.subtitle.is_empty() { y } else { y - 8. };
        self.title_with_query(&info.display_title, query, title_y)?;
        if !item.subtitle.is_empty() {
            let sub = Self::subtitle(self.loc, info.display_subtitle);
            self.surface
                .menu_text(&sub, (72., y + 10., 540.), (11.5, [158; 3]))?;
        }
        Ok(())
    }

    fn subtitle(loc: &LocaleService, subtitle: String) -> String {
        if subtitle.starts_with("spotlight.") {
            loc.get(&subtitle)
        } else {
            subtitle
        }
    }

    fn title_with_query(&mut self, title: &str, query: &str, title_y: f64) -> Result<()> {
        let mask = highlight_mask(title, query);
        if mask.is_empty() {
            return self
                .surface
                .menu_text(title, (72., title_y, 540.), (15., [230; 3]));
        }
        let mut x = 72.;
        let chars: Vec<(usize, char)> = title.char_indices().collect();
        let mut idx = 0;
        while idx < chars.len() && x < 612. {
            let start = idx;
            let matched = mask[idx];
            while idx < chars.len() && mask[idx] == matched {
                idx += 1;
            }
            let b0 = chars[start].0;
            let b1 = chars.get(idx).map_or(title.len(), |&(b, _)| b);
            let seg = &title[b0..b1];
            let color = if matched { self.accent } else { [230; 3] };
            let adv = self.surface.font.label(seg, 15.)?.advance / self.surface.target.scale;
            self.surface
                .menu_text(seg, (x, title_y, (612. - x).max(0.)), (15., color))?;
            x += adv;
        }
        Ok(())
    }

    fn draw_action_transition(&mut self) -> Result<()> {
        let (results, actions) = self.panes();
        let surface = &mut self.surface;
        let height = self.pose.height;
        let (x, y) = surface.target.origin;
        let opacity = surface.target.opacity;
        let clip = surface.target.clip;
        surface.target.clip.bottom = surface.target.clip.bottom.min(pixel_bound(
            ((y + height - 8.) * surface.target.scale).round(),
        ));
        if results.opacity > 0. {
            surface.target.opacity = opacity * results.opacity;
            surface.target.origin = (x + results.dx, y + results.dy);
            self.draw_rows((height - 80.).clamp(0., VIEWPORT))?;
        }
        if actions.opacity > 0. {
            self.surface.target.opacity = opacity * actions.opacity;
            self.surface.target.origin = (x + actions.dx, y + actions.dy);
            self.draw_menu()?;
        }
        let surface = &mut self.surface;
        surface.target.origin = (x, y);
        surface.target.opacity = opacity;
        surface.target.clip = clip;
        Ok(())
    }
    fn menu_elapsed(&self) -> f64 {
        let model = self.model;
        if model.reduced {
            1000.
        } else {
            self.now - model.menu_exit.unwrap_or(model.menu_at)
        }
    }

    fn panes(&self) -> (Pane, Pane) {
        use vnotch_core::foundation::math::{MotionMode, spotlight_quick_actions_motion};
        let opening = self.model.menu_open();
        let t = self.menu_elapsed();
        let motion = spotlight_quick_actions_motion(opening, 720., MotionMode::Normal);
        let enter = reveal(progress(t, f64::from(motion.enter_duration_ms)));
        let exit = spline(
            progress(t, f64::from(motion.exit_duration_ms)),
            (0.26, 0.82),
            (0.28, 1.),
        );
        let departing = Pane {
            dx: 0.,
            dy: -4. * exit,
            opacity: 1. - exit,
        };
        let arriving = Pane {
            dx: 0.,
            dy: -8. * (1. - enter),
            opacity: reveal(progress(t, if opening { 220. } else { 230. })),
        };
        let (mut results, mut actions) = if opening {
            (departing, arriving)
        } else {
            (arriving, departing)
        };
        let slide = if opening { exit } else { enter };
        results.dx = mix(motion.results_from_x, motion.results_to_x, slide);
        let slide = if opening { enter } else { exit };
        actions.dx = mix(motion.actions_from_x, motion.actions_to_x, slide);
        (results, actions)
    }

    fn draw_menu_row(
        &mut self,
        (index, action, row): (usize, Action, &SpotlightSearchItem),
        (stagger, enter_ms, slide_x): (f64, f64, f64),
        old: f64,
    ) -> Result<()> {
        let (model, now) = (self.model, self.now);
        let elapsed = if model.reduced {
            1000.
        } else {
            now - model.menu_at - layout_count(index) * stagger
        };
        self.surface.target.opacity = old * reveal(progress(elapsed, 220.));
        let remaining = 1. - reveal(progress(elapsed, enter_ms));
        let x = slide_x * remaining;
        let y = ACTION_TOP + ACTION_ROW * (layout_count(index) + 0.5) - 5. * remaining;
        let label = action_title(self.loc, action, row);
        self.surface
            .menu_text(&label, (25. + x, y, 630.), (13.5, [230; 3]))?;
        let icon_t = (elapsed - 25.).max(0.);
        let icon_pop = if model.reduced {
            1.
        } else {
            mix(0.68, 1., back_out_022(progress(icon_t, enter_ms)))
        };
        let icon_fade = if model.reduced {
            1.
        } else {
            reveal(progress(icon_t, 220.))
        };
        self.surface.target.opacity = old * icon_fade;
        let weight = action_icon_weight(model, index, now);
        action_icon(
            &mut self.surface,
            self.glyphs,
            (action, weight, icon_pop),
            (685. + x, y),
        )
    }

    fn draw_menu(&mut self) -> Result<()> {
        use vnotch_core::foundation::math::{MotionMode, spotlight_quick_actions_motion};
        let Some(row) = self.model.search.current() else {
            return Ok(());
        };
        let motion = spotlight_quick_actions_motion(true, 720., MotionMode::Normal);
        self.heading(row)?;
        self.selected_action();
        let hover_alpha = self.model.menu_hover.alpha.value(self.now);
        if hover_alpha > 0.001 {
            let top = ACTION_TOP + 1. + self.model.menu_hover.y.value(self.now);
            self.hover_pill([10., top, 700., ACTION_ROW - 2.], hover_alpha);
        }
        let timing = (
            f64::from(motion.stagger_step_ms),
            f64::from(motion.enter_duration_ms),
            motion.item_slide_x,
        );
        let old = self.surface.target.opacity;
        for (index, &action) in self.model.menu.iter().enumerate() {
            self.draw_menu_row((index, action, row), timing, old)?;
        }
        self.surface.target.opacity = old;
        Ok(())
    }
    fn draw_menu_back(&mut self) -> Result<()> {
        let (bh, bp) = (
            self.model.menu_back_hover.value(self.now),
            self.model.menu_back_press.value(self.now),
        );
        let surface = &mut self.surface;
        if bh > 0.001 || bp > 0.001 {
            let rect = scale_rect([15., 78., 32., 32.], 1. - 0.06 * bp);
            let old = surface.target.opacity;
            let bg = tint([41, 44, 51], [54, 58, 67], bp);
            surface.target.opacity = old * bh.max(bp);
            surface.fill(rect, 8., bg);
            surface.target.opacity = old;
            draw_rim(surface, rect, 8., (WHITE, 0.45 * bh.max(bp)));
        }
        let size = 11. - 0.66 * f32::from(crate::render::byte(bp * 100.)) / 100.;
        let ink = tint([212, 215, 222], WHITE, 0.3 * bh.max(bp));
        surface
            .with_font(self.glyphs)
            .label("\u{e72b}", (31., 94.), (size, ink))
    }

    fn heading(&mut self, row: &SpotlightSearchItem) -> Result<()> {
        self.draw_menu_back()?;
        let icon = cached_icon(self.model, row);
        let surface = &mut self.surface;
        let info = presentation(row);
        if let Some(bitmap) = icon {
            draw_bitmap_icon_sized(surface, bitmap, (59., 84.), 20.);
        } else if let Some(solid) = SolidIcon::for_item(row) {
            solid_icons::draw(surface, solid, (69., 94.), (17., [200; 3]));
        } else {
            surface
                .with_font(self.glyphs)
                .label(info.glyph, (69., 94.), (17., [200; 3]))?;
        }
        let title_y = if row.subtitle.is_empty() { 94. } else { 87. };
        surface.menu_text(&info.display_title, (91., title_y, 550.), (14., [230; 3]))?;
        if !row.subtitle.is_empty() {
            let sub = Self::subtitle(self.loc, info.display_subtitle);
            surface.menu_text(&sub, (91., 103., 550.), (11., [153; 3]))?;
        }
        surface.label("← Esc", (686., 94.), (11., [153; 3]))?;
        surface.fill([15., 118., 690., 1.], 0., [20; 3]);
        Ok(())
    }

    fn selected_action(&mut self) {
        let surface = &mut self.surface;
        let accent = self.accent;
        let top = ACTION_TOP + 1. + self.model.action_position(self.now);
        let pill = [10., top, 700., ACTION_ROW - 2.];
        surface.fill(
            pill,
            8.,
            accent.map(|v| u8::try_from((u16::from(v) * 30 + 127) / 255).unwrap_or_default()),
        );
        draw_clipped_bar(
            surface,
            (pill, 8.),
            ([10., top + 4., 3., ACTION_ROW - 10.], 1.5),
            accent,
        );
    }
}

struct Pane {
    dx: f64,
    dy: f64,
    opacity: f64,
}

fn sample_bilinear(icon: &RgbaImage, sx: f64, sy: f64) -> ([u8; 3], f64) {
    let mw = icon.width().saturating_sub(1);
    let mh = icon.height().saturating_sub(1);
    let x0 = pixel_bound(sx.floor()).min(mw);
    let y0 = pixel_bound(sy.floor()).min(mh);
    let (x1, y1) = ((x0 + 1).min(mw), (y0 + 1).min(mh));
    let fx = (sx - f64::from(x0)).clamp(0., 1.);
    let fy = (sy - f64::from(y0)).clamp(0., 1.);
    let corners = [
        (icon.get_pixel(x0, y0).0, (1. - fx) * (1. - fy)),
        (icon.get_pixel(x1, y0).0, fx * (1. - fy)),
        (icon.get_pixel(x0, y1).0, (1. - fx) * fy),
        (icon.get_pixel(x1, y1).0, fx * fy),
    ];
    let ch = |idx: usize| -> f64 { corners.iter().map(|(px, wt)| f64::from(px[idx]) * wt).sum() };
    (
        [
            crate::render::byte(ch(0)),
            crate::render::byte(ch(1)),
            crate::render::byte(ch(2)),
        ],
        ch(3) / 255.,
    )
}

fn apply_prompt_reveal(label: &mut crate::text::Label, elapsed: f64, scale: f64) {
    let width = label.width;
    if width == 0 || elapsed >= 360. {
        return;
    }
    let p = spline(progress(elapsed, 360.), (0.22, 0.61), (0.36, 1.));
    let span = layout_count(width);
    let feather = (28. * scale).min(span * 0.25).max(1.);
    let edge = (span + feather) * p;
    for row in label.alpha.chunks_exact_mut(width) {
        for (col, sample) in row.iter_mut().enumerate() {
            let factor = ((edge - layout_count(col)) / feather).clamp(0., 1.);
            *sample = crate::render::byte(f64::from(*sample) * factor);
        }
    }
}

fn cached_icon<'a>(model: &'a Model, item: &SpotlightSearchItem) -> Option<&'a RgbaImage> {
    if solid_icons::prefer_solid_icon(item) {
        return None;
    }
    let key = solid_icons::icon_request_key(item)?;
    model.icons.get(&key)
}

pub(super) fn draw_bitmap_icon(surface: &mut Canvas<'_>, icon: &RgbaImage, origin: (f64, f64)) {
    draw_bitmap_icon_sized(surface, icon, origin, 32.);
}

fn draw_bitmap_icon_sized(
    surface: &mut Canvas<'_>,
    icon: &RgbaImage,
    (left_dip, top_dip): (f64, f64),
    size_dip: f64,
) {
    if icon.width() == 0 || icon.height() == 0 || size_dip <= 0. {
        return;
    }
    let size = pixel_bound((size_dip * surface.target.scale).round()).max(1);
    let left = vnotch_core::platform::round_to_i32_ties_even(
        (surface.target.origin.0 + left_dip) * surface.target.scale,
    );
    let top = vnotch_core::platform::round_to_i32_ties_even(
        (surface.target.origin.1 + top_dip) * surface.target.scale,
    );
    let sx = f64::from(icon.width()) / f64::from(size);
    let sy = f64::from(icon.height()) / f64::from(size);
    for py in 0..size {
        let Ok(dst_y) = u32::try_from(top.saturating_add(py.cast_signed())) else {
            continue;
        };
        let v = (f64::from(py) + 0.5) * sy - 0.5;
        for px in 0..size {
            let Ok(dst_x) = u32::try_from(left.saturating_add(px.cast_signed())) else {
                continue;
            };
            let u = (f64::from(px) + 0.5) * sx - 0.5;
            let (rgb, alpha) = sample_bilinear(icon, u, v);
            if alpha > 0. {
                surface.target.blend((dst_x, dst_y), rgb, alpha);
            }
        }
    }
}

fn to_px_rect(target: &Target<'_>, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
    let scale = target.scale;
    [
        (x + target.origin.0) * scale,
        (y + target.origin.1) * scale,
        (x + target.origin.0 + w) * scale,
        (y + target.origin.1 + h) * scale,
    ]
}

fn px_bounds(target: &Target<'_>, box_px: [f64; 4]) -> (u32, u32, u32, u32) {
    let x0 = pixel_bound(box_px[0].floor()).max(target.clip.left);
    let x1 = pixel_bound(box_px[2].ceil())
        .min(target.clip.right)
        .min(target.image.width());
    let y0 = pixel_bound(box_px[1].floor()).max(target.clip.top);
    let y1 = pixel_bound(box_px[3].ceil())
        .min(target.clip.bottom)
        .min(target.image.height());
    (x0, x1, y0, y1)
}

fn action_icon_weight(model: &Model, index: usize, now: f64) -> f64 {
    if model.reduced || (model.menu_selected_at - model.menu_at).abs() <= f64::EPSILON {
        return if index == model.index { 1. } else { 0. };
    }
    let t = reveal(progress(now - model.menu_selected_at, 150.));
    if index == model.index {
        t
    } else if model.menu_prev_index == Some(index) {
        1. - t
    } else {
        0.
    }
}

pub(super) fn scale_rect([x, y, w, h]: [f64; 4], scale: f64) -> [f64; 4] {
    let (sw, sh) = (w * scale, h * scale);
    [x + (w - sw) * 0.5, y + (h - sh) * 0.5, sw, sh]
}

pub(super) fn rrect_sdf((px, py): (f64, f64), [l, t, r, b]: [f64; 4], rad: f64) -> f64 {
    let dx = (l + rad - px).max(px - r + rad);
    let dy = (t + rad - py).max(py - b + rad);
    if dx > 0. && dy > 0. {
        dx.hypot(dy) - rad
    } else {
        dx.max(dy) - rad
    }
}

fn rim_weight(frac: f64) -> f64 {
    let t = frac.clamp(0., 1.);
    let alpha = if t < 0.35 {
        mix(40., 18., t / 0.35)
    } else if t < 0.70 {
        mix(18., 6., (t - 0.35) / 0.35)
    } else {
        mix(6., 2., (t - 0.70) / 0.30)
    };
    alpha / 255.
}

pub(super) fn draw_rim(
    surface: &mut Canvas<'_>,
    rect: [f64; 4],
    radius: f64,
    (color, strength): (Color, f64),
) {
    let [_, _, w, h] = rect;
    if strength <= 0.001 || w <= 0. || h <= 0. || surface.target.opacity <= 0. {
        return;
    }
    let target = &mut surface.target;
    let s = target.scale;
    let box_px = to_px_rect(target, rect);
    let rad = s * radius.min(w * 0.5).min(h * 0.5);
    let (x0, x1, y0, y1) = px_bounds(target, box_px);
    let inset = s + 1.5;
    for row in y0..y1 {
        let py = f64::from(row) + 0.5;
        let edge_y = py < box_px[1] + rad + inset || py > box_px[3] - rad - inset;
        let gain = strength * rim_weight((py - box_px[1]) / (box_px[3] - box_px[1]).max(1.));
        let lx = pixel_bound((box_px[0] + inset).ceil()).clamp(x0, x1);
        let rx = pixel_bound((box_px[2] - inset).floor()).clamp(lx, x1);
        let (skip_start, skip_end) = if edge_y { (x1, x1) } else { (lx, rx) };
        for col in (x0..skip_start).chain(skip_end..x1) {
            let dist = rrect_sdf((f64::from(col) + 0.5, py), box_px, rad);
            let ring = ((0.5 - dist).clamp(0., 1.) - (0.5 - (dist + s)).clamp(0., 1.)).max(0.);
            if ring > 0. {
                target.blend((col, row), color, ring * gain);
            }
        }
    }
}

pub(super) fn draw_clipped_bar(
    surface: &mut Canvas<'_>,
    (pill, pill_r): ([f64; 4], f64),
    (bar, bar_r): ([f64; 4], f64),
    color: Color,
) {
    let target = &mut surface.target;
    if target.opacity <= 0. {
        return;
    }
    let s = target.scale;
    let (p_box, b_box) = (to_px_rect(target, pill), to_px_rect(target, bar));
    let p_rad = s * pill_r.min(pill[2] * 0.5).min(pill[3] * 0.5);
    let b_rad = s * bar_r.min(bar[2] * 0.5).min(bar[3] * 0.5);
    let (x0, x1, y0, y1) = px_bounds(target, b_box);
    for row in y0..y1 {
        let py = f64::from(row) + 0.5;
        for col in x0..x1 {
            let pt = (f64::from(col) + 0.5, py);
            let cov = (0.5 - rrect_sdf(pt, b_box, b_rad)).clamp(0., 1.)
                * (0.5 - rrect_sdf(pt, p_box, p_rad)).clamp(0., 1.);
            if cov > 0. {
                target.blend((col, row), color, cov);
            }
        }
    }
}

fn seg_dist((px, py): (f64, f64), (ax, ay): (f64, f64), (bx, by): (f64, f64)) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq > f64::EPSILON {
        ((px - ax) * dx + (py - ay) * dy) / len_sq
    } else {
        0.
    }
    .clamp(0., 1.);
    (px - (ax + t * dx)).hypot(py - (ay + t * dy))
}

pub(super) fn draw_polyline(
    surface: &mut Canvas<'_>,
    points: &[(f64, f64)],
    (stroke, color): (f64, Color),
) {
    if points.len() < 2 || surface.target.opacity <= 0. {
        return;
    }
    let target = &mut surface.target;
    let (s, half) = (target.scale, stroke * 0.5 * target.scale);
    let pad = half + 1.5;
    let (ox, oy) = target.origin;
    let (mut b0, mut b1, mut b2, mut b3) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &(x, y) in points {
        let (px, py) = ((x + ox) * s, (y + oy) * s);
        (b0, b1, b2, b3) = (b0.min(px), b1.min(py), b2.max(px), b3.max(py));
    }
    let (x0, x1, y0, y1) = px_bounds(target, [b0 - pad, b1 - pad, b2 + pad, b3 + pad]);
    for row in y0..y1 {
        let py = f64::from(row) + 0.5;
        for col in x0..x1 {
            let pt = (f64::from(col) + 0.5, py);
            let mut best = f64::MAX;
            for pair in points.windows(2) {
                let a = ((pair[0].0 + ox) * s, (pair[0].1 + oy) * s);
                let b = ((pair[1].0 + ox) * s, (pair[1].1 + oy) * s);
                best = best.min(seg_dist(pt, a, b));
            }
            let cov = (half + 0.5 - best).clamp(0., 1.);
            if cov > 0. {
                target.blend((col, row), color, cov);
            }
        }
    }
}

fn action_title(loc: &LocaleService, action: Action, row: &SpotlightSearchItem) -> String {
    let key = match action {
        Action::Open => "open",
        Action::Reveal => "reveal",
        Action::Elevate => "runAsAdmin",
        Action::Copy if row.kind == SpotlightResultKind::Calculation => "copy",
        Action::Copy => "copyPath",
        Action::Pin if row.is_pinned => "unpin",
        Action::Pin => "pin",
        Action::Alias => "alias",
        Action::Exclude => "excludeFolder",
        Action::Preferences => "excludedFolders",
    };
    if action == Action::Open && row.kind == SpotlightResultKind::SystemAction {
        if row.title.starts_with("spotlight.system.") {
            let localized = loc.get(&row.title);
            if !vnotch_core::spotlight::should_use_fallback(&localized, &row.title) {
                return localized;
            }
        }
        row.title.clone()
    } else {
        loc.get(&format!("spotlight.{key}"))
    }
}

fn action_icon(
    surface: &mut Canvas<'_>,
    glyphs: &mut Font,
    (action, weight, pop): (Action, f64, f64),
    (cx, y): (f64, f64),
) -> Result<()> {
    let icon = match action {
        Action::Open => "\u{e8a7}",
        Action::Reveal | Action::Exclude | Action::Preferences => "\u{e8b7}",
        Action::Elevate => "\u{ea18}",
        Action::Copy => "\u{e8c8}",
        Action::Pin => "\u{e718}",
        Action::Alias => "\u{e8ec}",
    };
    let old = surface.target.opacity;
    surface.target.opacity = old * mix(0.56, 0.96, weight);
    let size = mix(16., 17.6, weight) * pop;
    if matches!(
        action,
        Action::Reveal | Action::Exclude | Action::Preferences
    ) {
        folder_icon(surface, (cx, y), size, action != Action::Reveal);
    } else {
        let base_pt = 12.8 + 1.28 * f32::from(crate::render::byte(weight * 100.)) / 100.;
        let scale_pt = f32::from(crate::render::byte((pop * 100.).clamp(10., 200.))) / 100.;
        surface
            .with_font(glyphs)
            .label(icon, (cx, y), (base_pt * scale_pt, WHITE))?;
    }
    surface.target.opacity = old;
    Ok(())
}
// QuickActionFolderGeometry and QuickActionExcludeFolderGeometry share a 24 DIP viewbox.
fn folder_icon(surface: &mut Canvas<'_>, (cx, cy): (f64, f64), size: f64, exclude: bool) {
    let scale = size / 24.;
    let (left, top, width, height) = if exclude {
        (7.5, 12.2, 9., 2.8)
    } else {
        (5., 9.5, 14., 2.5)
    };
    let x = cx - size * 0.5;
    let y = cy - size * 0.5;
    let pixel_scale = surface.target.scale;
    let ox = (x + surface.target.origin.0) * pixel_scale;
    let oy = (y + surface.target.origin.1) * pixel_scale;
    let unit = pixel_scale * scale;
    for row_index in pixel_bound(oy.floor())..pixel_bound((oy + size * pixel_scale).ceil()) {
        for column_index in pixel_bound(ox.floor())..pixel_bound((ox + size * pixel_scale).ceil()) {
            let u = (f64::from(column_index) + 0.5 - ox) / unit;
            let v = (f64::from(row_index) + 0.5 - oy) / unit;
            let edge = 4. + ((u - 10.) * 1.25).clamp(0., 2.5);
            let dx = (u - u.clamp(4., 20.)).abs();
            let dy = (v - v.clamp(edge + 2., 18.5)).abs();
            let outer = 2. - dx.hypot(dy);
            let cutout = (left - u)
                .max(u - left - width)
                .max(top - v)
                .max(v - top - height);
            surface.target.blend(
                (column_index, row_index),
                WHITE,
                (0.5 + unit * outer.min(cutout)).clamp(0., 1.),
            );
        }
    }
}
fn caret_glow(surface: &mut Canvas<'_>, cx: f64, opacity: f64) {
    let pixel_scale = surface.target.scale;
    let x = (cx + surface.target.origin.0) * pixel_scale;
    let y = (33. + surface.target.origin.1) * pixel_scale;
    // Gaussian integral over the 2 by 22 DIP caret, BlurRadius = 10.
    let tail = |distance: f64| {
        let falloff = distance * 0.3;
        1. / (1. + (falloff * (1.596 + 0.071 * falloff * falloff)).exp())
    };
    for i in
        pixel_bound((x - 11. * pixel_scale).floor())..pixel_bound((x + 11. * pixel_scale).ceil())
    {
        let dx = (f64::from(i) + 0.5 - x).abs() / pixel_scale;
        let column = opacity * (tail(dx - 1.) - tail(dx + 1.));
        for j in pixel_bound((y - 21. * pixel_scale).floor())
            ..pixel_bound((y + 21. * pixel_scale).ceil())
        {
            let dy = (f64::from(j) + 0.5 - y).abs() / pixel_scale;
            surface.target.blend((i, j), WHITE, column * tail(dy - 11.));
        }
    }
}

// The two strokes share a centre. Rotate only the three-quarter gradient arc.
fn search_activity(c: &mut Canvas<'_>, elapsed: f64) {
    let (sin, cos) = (std::f64::consts::TAU * elapsed / 1000.).sin_cos();
    status_icon(c, |dx, dy, scale| {
        let ring = (0.5 + scale * (0.9 - (dx.hypot(dy) - 10.).abs())).clamp(0., 1.);
        let u = dx * cos + dy * sin;
        let v = dy * cos - dx * sin;
        let arc = if u < 0. && v < 0. {
            let cap = u.hypot(v + 10.).min((u + 10.).hypot(v));
            (0.5 + scale * (0.9 - cap)).clamp(0., 1.)
        } else {
            ring
        };
        let alpha = arc * (32. + 200. * ((u + v + 20.) / 40.).clamp(0., 1.)) / 255.;
        alpha + (1. - alpha) * ring * 24. / 255.
    });
}

fn warning(c: &mut Canvas<'_>) {
    status_icon(c, |x, y, scale| {
        let side = (x.abs() - 7.).mul_add(0.857, -(y - 7.) * 0.515);
        let edge = if y > 7. && x.abs() > 7. {
            (x.abs() - 7.).hypot(y - 7.)
        } else if y < -7. && x.abs() < 2.8 {
            x.hypot(y + 7.)
        } else {
            side.max(y - 7.)
        };
        let hole = x.hypot(y - y.clamp(-3., 1.5)).min(x.hypot(y - 5.5));
        (0.5 + scale * (3. - edge).min(hole - 1.2)).clamp(0., 1.) * 200. / 255.
    });
}

fn status_icon(c: &mut Canvas<'_>, coverage: impl Fn(f64, f64, f64) -> f64) {
    let s = c.target.scale;
    let x = (360. + c.target.origin.0) * s;
    let y = (110. + c.target.origin.1) * s;
    for j in pixel_bound((y - 12. * s).floor())..pixel_bound((y + 12. * s).ceil()) {
        for i in pixel_bound((x - 13. * s).floor())..pixel_bound((x + 13. * s).ceil()) {
            let alpha = coverage(
                (f64::from(i) + 0.5 - x) / s,
                (f64::from(j) + 0.5 - y) / s,
                s,
            );
            c.target.blend((i, j), WHITE, alpha);
        }
    }
}

fn magnifier(surface: &mut Canvas<'_>, (cx, cy): (f64, f64), size: f64, angle: f64) {
    let pixel_scale = surface.target.scale;
    let x = (cx + surface.target.origin.0) * pixel_scale;
    let y = (cy + surface.target.origin.1) * pixel_scale;
    let radius = size * pixel_scale * 0.5;
    let (sin, cos) = angle.sin_cos();
    for row_index in pixel_bound((y - radius).floor())..pixel_bound((y + radius).ceil()) {
        for column_index in pixel_bound((x - radius).floor())..pixel_bound((x + radius).ceil()) {
            let dx = f64::from(column_index) + 0.5 - x;
            let dy = f64::from(row_index) + 0.5 - y;
            let u = dx * cos + dy * sin;
            let v = dy * cos - dx * sin;
            let ring = ((u - 0.16 * radius).hypot(v + 0.16 * radius) - 0.56 * radius).abs();
            let handle = ((v - u) * 0.5).clamp(0.32 * radius, 0.70 * radius);
            let distance = ring.min((u + handle).hypot(v - handle));
            surface.target.blend(
                (column_index, row_index),
                WHITE,
                (0.5 + pixel_scale - distance).clamp(0., 1.),
            );
        }
    }
}
fn is_shortcut_target(target: &str) -> bool {
    let lower = target.as_bytes();
    lower.len() >= 4
        && (lower[lower.len() - 4..].eq_ignore_ascii_case(b".lnk")
            || lower[lower.len() - 4..].eq_ignore_ascii_case(b".url"))
}

fn diacritic_fallback_mask(title: &str, query: &str) -> Vec<bool> {
    let needle = normalize_for_loose_match(query);
    if needle.is_empty() {
        return Vec::new();
    }
    let mut folded = String::new();
    let mut char_map = Vec::new();
    for (orig_idx, ch) in title.chars().enumerate() {
        let mut buf = [0u8; 4];
        let norm = normalize_for_loose_match(ch.encode_utf8(&mut buf));
        for nc in norm.chars() {
            folded.push(nc);
            char_map.push(orig_idx);
        }
    }
    let Some(byte_pos) = folded.find(&needle) else {
        return Vec::new();
    };
    let start_c = folded[..byte_pos].chars().count();
    let len_c = needle.chars().count();
    let mut out = vec![false; title.chars().count()];
    for &orig in &char_map[start_c..(start_c + len_c).min(char_map.len())] {
        if let Some(slot) = out.get_mut(orig) {
            *slot = true;
        }
    }
    out
}

fn highlight_mask(title: &str, query: &str) -> Vec<bool> {
    let q = query.trim();
    if title.is_empty() || q.is_empty() {
        return Vec::new();
    }
    let count = title.chars().count();
    let mut raw = vec![0u8; count];
    if let Ok((true, written)) = highlighted_text_fill_mask_utf8(title, q, &mut raw)
        && written == count
    {
        return raw.into_iter().map(|v| v != 0).collect();
    }
    diacritic_fallback_mask(title, q)
}

fn ear_curve_y(u: f64) -> f64 {
    // M 0,0 L 11,0 L 11,10 C 11,4.4 6.2,0 0,0 Z
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..8 {
        let mid = f64::midpoint(lo, hi);
        let inv = 1. - mid;
        let x = inv * inv * inv * 11. + 3. * inv * inv * mid * 11. + 3. * inv * mid * mid * 6.2;
        if x > u {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t = f64::midpoint(lo, hi);
    let inv = 1. - t;
    inv * inv * inv * 10. + 3. * inv * inv * t * 4.4
}

fn draw_one_ear(
    image: &mut RgbaImage,
    (left_dip, top_dip): (f64, f64),
    (scale, opacity): (f64, f64),
    right_side: bool,
) {
    let y0 = pixel_bound((top_dip * scale).floor());
    let y1 = pixel_bound(((top_dip + 10.5) * scale).ceil()).min(image.height());
    let x0 = pixel_bound((left_dip * scale).floor());
    let x1 = pixel_bound(((left_dip + 11.5) * scale).ceil()).min(image.width());
    for row in y0..y1 {
        let v = (f64::from(row) + 0.5) / scale - top_dip;
        if !(-0.5..=10.5).contains(&v) {
            continue;
        }
        for col in x0..x1 {
            let mut u = (f64::from(col) + 0.5) / scale - left_dip;
            if !(-0.5..=11.5).contains(&u) {
                continue;
            }
            if right_side {
                u = 11. - u;
            }
            let cov = (0.5 + (ear_curve_y(u.clamp(0., 11.)) - v) * scale).clamp(0., 1.)
                * (0.5 + (11. - u) * scale).clamp(0., 1.)
                * (0.5 + v * scale).clamp(0., 1.);
            let alpha = crate::render::byte((cov * opacity * 255.).round_ties_even());
            if alpha > 0 {
                let px = image.get_pixel_mut(col, row);
                let keep = u16::from(255 - alpha);
                for ch in px.0.iter_mut().take(3) {
                    *ch = u8::try_from((u16::from(*ch) * keep + 127) / 255).unwrap_or(0);
                }
                px.0[3] = alpha.saturating_add(
                    u8::try_from((u16::from(px.0[3]) * keep + 127) / 255).unwrap_or(0),
                );
            }
        }
    }
}

fn draw_shell_ears(
    image: &mut RgbaImage,
    pose: Pose,
    (x, y): (f64, f64),
    (scale, opacity): (f64, f64),
) {
    draw_one_ear(image, (x - 10., y), (scale, opacity), false);
    draw_one_ear(image, (x + pose.width - 1., y), (scale, opacity), true);
}

fn blend_ai_glow_row(
    image: &mut RgbaImage,
    (row, x0, x1): (u32, u32, u32),
    (box_px, rad): ([f64; 4], f64),
    (scale, strength): (f64, f64),
) {
    let py = f64::from(row) + 0.5;
    let inset = scale + 1.5;
    let edge_y = py < box_px[1] + rad + inset || py > box_px[3] - rad - inset;
    let lx = pixel_bound((box_px[0] + inset).ceil()).clamp(x0, x1);
    let rx = pixel_bound((box_px[2] - inset).floor()).clamp(lx, x1);
    let (s0, s1) = if edge_y { (x1, x1) } else { (lx, rx) };
    for col in (x0..s0).chain(s1..x1) {
        let d = rrect_sdf((f64::from(col) + 0.5, py), box_px, rad);
        let ring = ((0.5 - d).clamp(0., 1.) - (0.5 - (d + scale)).clamp(0., 1.)).max(0.);
        let alpha = ring * strength;
        if alpha > 0. {
            let px = image.get_pixel_mut(col, row);
            for ch in px.0.iter_mut().take(3) {
                let v = f64::from(*ch) * (1. - alpha) + 255. * alpha;
                *ch = crate::render::byte(v.round_ties_even());
            }
        }
    }
}

fn draw_ai_glow(image: &mut RgbaImage, pose: Pose, (x, y): (f64, f64), (scale, glow): (f64, f64)) {
    let strength = (38. / 255.) * glow;
    let box_px = [
        x * scale,
        y * scale,
        (x + pose.width) * scale,
        (y + pose.height) * scale,
    ];
    let y0 = pixel_bound(box_px[1].floor());
    let y1 = pixel_bound(box_px[3].ceil()).min(image.height());
    let x0 = pixel_bound(box_px[0].floor());
    let x1 = pixel_bound(box_px[2].ceil()).min(image.width());
    let cy = (y + pose.height * 0.5) * scale;
    for row in y0..y1 {
        let rad = scale
            * if f64::from(row) + 0.5 < cy {
                pose.top_radius
            } else {
                pose.radius
            };
        blend_ai_glow_row(image, (row, x0, x1), (box_px, rad), (scale, strength));
    }
}

fn draw_morph_snapshot(
    image: &mut RgbaImage,
    snap: &RgbaImage,
    clip: Clip,
    (scale, alpha): (f64, f64),
) {
    let left = vnotch_core::platform::round_to_i32_ties_even(
        f64::from(image.width()) * 0.5 - f64::from(snap.width()) * 0.5,
    );
    let top = vnotch_core::platform::round_to_i32_ties_even((SHELL_TOP * scale).round());
    for sy in 0..snap.height() {
        let Ok(dy) = u32::try_from(top.saturating_add(sy.cast_signed())) else {
            continue;
        };
        if dy < clip.top || dy >= clip.bottom || dy >= image.height() {
            continue;
        }
        for sx in 0..snap.width() {
            let Ok(dx) = u32::try_from(left.saturating_add(sx.cast_signed())) else {
                continue;
            };
            if dx < clip.left || dx >= clip.right || dx >= image.width() {
                continue;
            }
            let src = snap.get_pixel(sx, sy).0;
            let sa = (f64::from(src[3]) / 255.) * alpha;
            if sa <= 0.001 {
                continue;
            }
            let dst = image.get_pixel_mut(dx, dy);
            let inv = 1. - sa;
            for ch in 0..3 {
                let v = f64::from(src[ch]) * alpha + f64::from(dst.0[ch]) * inv;
                dst.0[ch] = crate::render::byte(v.round_ties_even());
            }
            dst.0[3] = crate::render::byte((sa * 255. + f64::from(dst.0[3]) * inv).min(255.));
        }
    }
}

fn glass_shadow_at(dx: f64, dy: f64, radius: f64) -> f64 {
    let d = if dx > 0. && dy > 0. {
        dx.hypot(dy) - radius
    } else {
        dx.max(dy) - radius
    };
    let falloff = d * 3. / 20.;
    0.55 / (1. + (falloff * (1.596 + 0.071 * falloff * falloff)).exp())
}

fn paint_glass_pixel(
    px: &mut [u8; 4],
    (inside, edge, shadow): (f64, f64, f64),
    (dark, rim_on, has_plate): (f64, bool, bool),
) {
    let mut rgb = if has_plate {
        [f64::from(px[0]), f64::from(px[1]), f64::from(px[2])]
    } else {
        [11. * 0.78, 14. * 0.78, 18. * 0.78]
    };
    let mut a = if has_plate {
        f64::from(px[3])
    } else {
        255. * 0.78
    };
    let keep = (1. - dark).clamp(0., 1.);
    for ch in &mut rgb {
        *ch *= keep;
    }
    a = (a + (255. - a) * dark).min(255.);
    if rim_on && edge > 0. {
        let r = edge * 0.28;
        for ch in &mut rgb {
            *ch = (*ch * (1. - r) + 255. * r).min(255.);
        }
        a = (a + (255. - a) * r).min(255.);
    }
    let out_a = (inside * a + (1. - inside) * shadow * 255.).clamp(0., 255.);
    for (dst, val) in px[..3].iter_mut().zip(rgb) {
        *dst = crate::render::byte((val * inside).clamp(0., 255.));
    }
    px[3] = crate::render::byte(out_a);
}

struct GlassShellGeom {
    pose: Pose,
    scale: f64,
    power: f64,
    bx: f64,
    by: f64,
    cx: f64,
    cy: f64,
    top_r: f64,
    bot_r: f64,
}

struct GlassShellStyle {
    dark: f64,
    rim_on: bool,
    has_plate: bool,
    shadow_on: bool,
    dark_rgb_lut: [u8; 256],
    dark_alpha_lut: [u8; 256],
    no_plate_interior: [u8; 4],
}

impl GlassShellStyle {
    fn new(dark: f64, flags: u8) -> Self {
        let rim_on = (flags & 1) != 0;
        let has_plate = (flags & 2) != 0;
        let shadow_on = (flags & 4) != 0;
        let keep = (1. - dark).clamp(0., 1.);
        let dark_rgb_lut = std::array::from_fn(|v| {
            crate::render::byte((f64::from(u8::try_from(v).unwrap_or(255)) * keep).clamp(0., 255.))
        });
        let dark_alpha_lut = std::array::from_fn(|v| {
            let a = f64::from(u8::try_from(v).unwrap_or(255));
            crate::render::byte((a + (255. - a) * dark).min(255.).clamp(0., 255.))
        });
        let no_plate_a = (255. * 0.78 + (255. - 255. * 0.78) * dark).min(255.);
        let no_plate_interior = [
            crate::render::byte((11. * 0.78 * keep).clamp(0., 255.)),
            crate::render::byte((14. * 0.78 * keep).clamp(0., 255.)),
            crate::render::byte((18. * 0.78 * keep).clamp(0., 255.)),
            crate::render::byte(no_plate_a.clamp(0., 255.)),
        ];
        Self {
            dark,
            rim_on,
            has_plate,
            shadow_on,
            dark_rgb_lut,
            dark_alpha_lut,
            no_plate_interior,
        }
    }
}

fn fade_exterior_span(span: &mut [[u8; 4]], fade_lut: &[u8; 256]) {
    for px in span {
        if px[3] != 0 {
            *px = [
                fade_lut[usize::from(px[0])],
                fade_lut[usize::from(px[1])],
                fade_lut[usize::from(px[2])],
                fade_lut[usize::from(px[3])],
            ];
        }
    }
}

fn fade_interior_span(span: &mut [[u8; 4]], fade_lut: &[u8; 256], alpha_lut: &[u8; 256]) {
    for px in span {
        if px[3] != 0 {
            *px = [
                fade_lut[usize::from(px[0])],
                fade_lut[usize::from(px[1])],
                fade_lut[usize::from(px[2])],
                alpha_lut[usize::from(px[3])],
            ];
        }
    }
}

#[inline]
fn fade_border_col(
    px: &mut [u8; 4],
    fade_lut: &[u8; 256],
    (pose, scale): (Pose, f64),
    (col, v): (usize, f64),
) {
    if px[3] == 0 {
        return;
    }
    *px = [
        fade_lut[usize::from(px[0])],
        fade_lut[usize::from(px[1])],
        fade_lut[usize::from(px[2])],
        fade_lut[usize::from(px[3])],
    ];
    let u =
        ((layout_count(col) + 0.5) / scale - WIDTH * 0.5).abs() - pose.width * 0.5 + pose.radius;
    let dist = if u > 0. && v > 0. {
        u.hypot(v)
    } else {
        u.max(v)
    };
    let inside = (0.5 + (pose.radius - 1. - dist) * scale).clamp(0., 1.);
    px[3] += crate::render::byte((255. - f64::from(px[3])) * pose.opacity * inside);
}

fn fade_spotlight_row(
    row: &mut [[u8; 4]],
    (fade_lut, inside_alpha_lut): (&[u8; 256], &[u8; 256]),
    (pose, scale, v): (Pose, f64, f64),
    (thresh_in, thresh_out): (f64, f64),
) {
    if v >= thresh_out {
        fade_exterior_span(row, fade_lut);
        return;
    }
    let width = row.len();
    let out_half = pose.width * 0.5 - pose.radius + thresh_out;
    let ext_l = (pixel_bound(((WIDTH * 0.5 - out_half) * scale).floor()) as usize).min(width);
    let ext_r =
        (pixel_bound(((WIDTH * 0.5 + out_half) * scale).ceil() + 1.) as usize).clamp(ext_l, width);
    let (in_l, in_r) = if v <= thresh_in {
        let in_half = pose.width * 0.5 - pose.radius + if v > 0. { 0. } else { thresh_in };
        if in_half > 1. {
            let l = (pixel_bound(((WIDTH * 0.5 - in_half) * scale).ceil() + 1.) as usize)
                .clamp(ext_l, ext_r);
            let r =
                (pixel_bound(((WIDTH * 0.5 + in_half) * scale).floor()) as usize).clamp(l, ext_r);
            (l, r)
        } else {
            (ext_r, ext_r)
        }
    } else {
        (ext_r, ext_r)
    };
    fade_exterior_span(&mut row[..ext_l], fade_lut);
    fade_exterior_span(&mut row[ext_r..], fade_lut);
    fade_interior_span(&mut row[in_l..in_r], fade_lut, inside_alpha_lut);
    for col in (ext_l..in_l).chain(in_r..ext_r) {
        fade_border_col(&mut row[col], fade_lut, (pose, scale), (col, v));
    }
}

fn paint_glass_exterior_span(
    span: &mut [[u8; 4]],
    start_col: u32,
    g: &GlassShellGeom,
    (rad, sh_dy, shadow_on): (f64, f64, bool),
) {
    if !shadow_on {
        span.fill([0; 4]);
        return;
    }
    let flat_half = g.bx - (rad - sh_dy.min(0.)) * g.scale;
    let end_col = start_col + u32::try_from(span.len()).unwrap_or(0);
    let (fl, fr) = if flat_half > 1. {
        let l = pixel_bound((g.cx - flat_half).ceil() + 1.).clamp(start_col, end_col);
        let r = pixel_bound((g.cx + flat_half).floor()).clamp(l, end_col);
        (l, r)
    } else {
        (end_col, end_col)
    };
    let (mid_l, mid_r) = ((fl - start_col) as usize, (fr - start_col) as usize);
    if mid_l < mid_r {
        let sh = glass_shadow_at(sh_dy.min(0.) - 1., sh_dy, rad);
        let a = crate::render::byte((sh * 255.).clamp(0., 255.));
        span[mid_l..mid_r].fill([0, 0, 0, a]);
    }
    for rel in (0..mid_l).chain(mid_r..span.len()) {
        let px = f64::from(start_col + u32::try_from(rel).unwrap_or(0)) + 0.5 - g.cx;
        let sh = glass_shadow_at((px / g.scale).abs() - g.pose.width * 0.5 + rad, sh_dy, rad);
        span[rel] = [0, 0, 0, crate::render::byte((sh * 255.).clamp(0., 255.))];
    }
}

fn paint_glass_interior_span(span: &mut [[u8; 4]], style: &GlassShellStyle) {
    if !style.has_plate {
        span.fill(style.no_plate_interior);
    } else if style.dark > 0. {
        for px in span {
            *px = [
                style.dark_rgb_lut[usize::from(px[0])],
                style.dark_rgb_lut[usize::from(px[1])],
                style.dark_rgb_lut[usize::from(px[2])],
                style.dark_alpha_lut[usize::from(px[3])],
            ];
        }
    }
}

#[inline]
fn paint_glass_border_col(
    dst: &mut [u8; 4],
    (col, py): (u32, f64),
    g: &GlassShellGeom,
    (rad, sh_dy, style): (f64, f64, &GlassShellStyle),
) {
    let px = f64::from(col) + 0.5 - g.cx;
    let q = RoundedRectQuery {
        px,
        py,
        bx: g.bx,
        by: g.by,
        top_radius: g.top_r,
        bottom_radius: g.bot_r,
    };
    let inside = rounded_rect_inside_superellipse(q, g.power);
    let cov = (inside + 0.5).clamp(0., 1.);
    let sh = if style.shadow_on && cov < 1. {
        glass_shadow_at((px / g.scale).abs() - g.pose.width * 0.5 + rad, sh_dy, rad)
    } else {
        0.
    };
    let rim = if cov > 0. {
        (0.5 + 0.85 * g.scale - inside).clamp(0., 1.)
    } else {
        0.
    };
    paint_glass_pixel(
        dst,
        (cov, rim, sh),
        (style.dark, style.rim_on, style.has_plate),
    );
}

fn glass_row_inner_bounds(
    py: f64,
    g: &GlassShellGeom,
    rim_on: bool,
    (ext_l, ext_r): (u32, u32),
) -> (u32, u32) {
    let rim_margin = if rim_on { 0.5 + 0.85 * g.scale } else { 0.5 };
    if g.by - py.abs() <= rim_margin + 1e-6 {
        return (ext_r, ext_r);
    }
    let r_px = if py < 0. { g.top_r } else { g.bot_r };
    let inset = if py.abs() > g.by - r_px {
        r_px.max(rim_margin)
    } else {
        rim_margin
    };
    let inner_half = g.bx - inset;
    if inner_half <= 1. {
        return (ext_r, ext_r);
    }
    let l = pixel_bound((g.cx - inner_half).ceil() + 1.).clamp(ext_l, ext_r);
    let r = pixel_bound((g.cx + inner_half).floor()).clamp(l, ext_r);
    (l, r)
}

fn paint_glass_row_slice(
    line: &mut [[u8; 4]],
    (row, x0, x1): (u32, u32, u32),
    g: &GlassShellGeom,
    style: &GlassShellStyle,
) {
    let py = f64::from(row) + 0.5 - g.cy;
    let rad = if py < 0. {
        g.pose.top_radius
    } else {
        g.pose.radius
    };
    let sh_dy = ((py / g.scale) - 4.).abs() - g.pose.height * 0.5 + rad;
    let sh_ctx = (rad, sh_dy, style.shadow_on);
    if py.abs() >= g.by + 0.5 {
        paint_glass_exterior_span(&mut line[x0 as usize..x1 as usize], x0, g, sh_ctx);
        return;
    }
    let ext_l = pixel_bound((g.cx - g.bx - 0.5).floor()).clamp(x0, x1);
    let ext_r = pixel_bound((g.cx + g.bx + 0.5).ceil() + 1.).clamp(ext_l, x1);
    let (in_l, in_r) = glass_row_inner_bounds(py, g, style.rim_on, (ext_l, ext_r));
    paint_glass_exterior_span(&mut line[x0 as usize..ext_l as usize], x0, g, sh_ctx);
    paint_glass_exterior_span(&mut line[ext_r as usize..x1 as usize], ext_r, g, sh_ctx);
    paint_glass_interior_span(&mut line[in_l as usize..in_r as usize], style);
    for col in (ext_l..in_l).chain(in_r..ext_r) {
        paint_glass_border_col(&mut line[col as usize], (col, py), g, (rad, sh_dy, style));
    }
}

impl GlassShellGeom {
    fn new(pose: Pose, (x, y, scale): (f64, f64, f64), power: f64) -> Self {
        let (bx, by) = (pose.width * 0.5 * scale, pose.height * 0.5 * scale);
        let max_r = bx.min(by);
        Self {
            pose,
            scale,
            power: if power > 0. { power } else { 3. },
            bx,
            by,
            cx: (x + pose.width * 0.5) * scale,
            cy: (y + pose.height * 0.5) * scale,
            top_r: (pose.top_radius * scale).min(max_r),
            bot_r: (pose.radius * scale).min(max_r),
        }
    }
}

fn paint_glass_shell(
    image: &mut RgbaImage,
    plate: Option<&crate::glass::Plate>,
    model: &Model,
    (pose, x, y, scale): (Pose, f64, f64, f64),
) {
    if let Some(p) = plate {
        p.paint_at(
            image,
            (pose.width, pose.height),
            (scale, x + pose.width * 0.5, y),
        );
    }
    let geom = GlassShellGeom::new(pose, (x, y, scale), model.glass_power);
    let width = image.width();
    let x0 = pixel_bound((x - 24.) * scale).min(width);
    let x1 = pixel_bound(((x + pose.width + 24.) * scale).ceil()).min(width);
    let y1 = pixel_bound(((y + pose.height + 25.) * scale).ceil()).min(image.height());
    let y0 = pixel_bound(((y - 21.) * scale).floor()).min(y1);
    let flags = u8::from(!model.hide_glass_rims())
        | (u8::from(plate.is_some()) << 1)
        | (u8::from(model.enable_shadow()) << 2);
    let style = GlassShellStyle::new(model.glass_dark, flags);
    let stride = width as usize;
    let (pixels, _) = image.as_mut().as_chunks_mut::<4>();
    for row in 0..y0 {
        let start = row as usize * stride;
        pixels[start + x0 as usize..start + x1 as usize].fill([0; 4]);
    }
    for row in y0..y1 {
        let start = row as usize * stride;
        paint_glass_row_slice(
            &mut pixels[start..start + stride],
            (row, x0, x1),
            &geom,
            &style,
        );
    }
}

fn shell_alpha(
    (dx, dy): (f64, f64),
    shadow_distance: f64,
    (radius, pixel_scale): (f64, f64),
    enable_shadow: bool,
) -> u8 {
    let edge = |dy: f64| {
        if dx > 0. && dy > 0. {
            (dx * dx + dy * dy).sqrt() - radius
        } else {
            dx.max(dy) - radius
        }
    };
    let coverage = (0.5 - edge(dy) * pixel_scale).clamp(0., 1.);
    let alpha = if coverage >= 1. || !enable_shadow {
        coverage
    } else {
        let shadow = edge(shadow_distance);
        // Gaussian edge integral for BlurRadius=20 and depth=4.
        let falloff = shadow * 3. / 20.;
        let shade = 0.6 / (1. + (falloff * (1.596 + 0.071 * falloff * falloff)).exp());
        coverage + (1. - coverage) * shade
    };
    // The software DropShadowEffect truncates alpha to an 8-bit channel.
    crate::render::byte((255. * alpha).trunc())
}

fn shell_span(
    row: &mut [u8],
    bounds: std::ops::Range<usize>,
    middle: usize,
    alpha_at: impl Fn(usize) -> u8,
) {
    let width = row.len() / 4;
    let center = alpha_at(width / 2);
    for px in row[middle * 4..(width - middle) * 4].as_chunks_mut::<4>().0 {
        px[3] = center;
    }
    for column_index in bounds.start..middle {
        row[4 * column_index + 3] = alpha_at(column_index);
    }
    for column_index in width - middle..bounds.end {
        row[4 * column_index + 3] = alpha_at(column_index);
    }
}

fn shell(
    image: &mut RgbaImage,
    pose: Pose,
    (x, y): (f64, f64),
    (pixel_scale, enable_shadow): (f64, bool),
) {
    let width = image.width() as usize;
    let cx = x + pose.width * 0.5;
    let cy = y + pose.height * 0.5;
    let left = pixel_bound((x - 24.) * pixel_scale) as usize;
    let right = (pixel_bound(((x + pose.width + 24.) * pixel_scale).ceil()) as usize).min(width);
    for (row_index, row) in image
        .as_mut()
        .chunks_exact_mut(width * 4)
        .take(pixel_bound((y + pose.height + 25.) * pixel_scale) as usize)
        .enumerate()
    {
        let v = (layout_count(row_index) + 0.5) / pixel_scale - cy;
        let radius = if v < 0. { pose.top_radius } else { pose.radius };
        let dy = v.abs() - pose.height * 0.5 + radius;
        // The straight central span has one distance to both horizontal edges.
        let middle = pixel_bound(((x + radius + 20.) * pixel_scale).ceil()) as usize;
        let middle = middle.clamp(left, width / 2);
        let alpha_at = |column_index: usize| {
            let dx = ((layout_count(column_index) + 0.5) / pixel_scale - cx).abs()
                - pose.width * 0.5
                + radius;
            shell_alpha(
                (dx, dy),
                (v - 4.).abs() - pose.height * 0.5 + radius,
                (radius, pixel_scale),
                enable_shadow,
            )
        };
        shell_span(row, left..right, middle, alpha_at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rim_and_clipped_accent_bar_never_protrude_past_rounded_corners() -> Result<()> {
        let mut image = RgbaImage::from_pixel(120, 80, image::Rgba([0, 0, 0, 255]));
        let mut font = Font::animated(96, Weight::Bold)?;
        let mut canvas = crate::dialogs::canvas(&mut image, &mut font, 1.);
        let pill = [10., 10., 100., 54.];
        let bar = [10., 14., 3., 46.];
        draw_rim(&mut canvas, pill, 14., (WHITE, 1.));
        draw_clipped_bar(&mut canvas, (pill, 14.), (bar, 1.5), [100, 180, 255]);
        let px_box = [10., 10., 110., 64.];
        for (x, y, px) in image.enumerate_pixels() {
            let dist = rrect_sdf((f64::from(x) + 0.5, f64::from(y) + 0.5), px_box, 14.);
            if dist > 0.5 {
                assert_eq!(px.0[..3], [0, 0, 0], "protruded at ({x},{y}) dist={dist}");
            }
        }
        assert!(image.get_pixel(60, 10)[0] > 0);
        assert!(image.get_pixel(11, 35)[2] > 0);
        Ok(())
    }

    #[test]
    fn analytic_file_icon_has_clean_chamfer_without_black_staircase_over_selection() -> Result<()> {
        let mut image = RgbaImage::from_pixel(80, 60, image::Rgba([10, 24, 48, 255]));
        let mut font = Font::animated(96, Weight::Bold)?;
        let mut canvas = crate::dialogs::canvas(&mut image, &mut font, 1.);
        let item = SpotlightSearchItem::new(
            "f",
            SpotlightResultKind::File,
            "Notes.txt",
            r"C:\Fixture\Notes.txt",
        );
        let solid = SolidIcon::for_item(&item).unwrap();
        solid_icons::draw(&mut canvas, solid, (38., 30.), (22., [212, 215, 222]));
        assert_eq!(image.get_pixel(44, 22).0, [10, 24, 48, 255]);
        assert_eq!(image.get_pixel(37, 33).0, [10, 24, 48, 255]);
        assert!(image.get_pixel(32, 30)[0] > 100);
        Ok(())
    }

    #[test]
    fn row_and_heading_render_hydrated_bitmap_or_solid_icon() -> Result<()> {
        let mut view = View::new(96, "en")?;
        let mut model = Model {
            reduced: true,
            ..Default::default()
        };
        let gen_id = model.search.begin("app".into(), 0.);
        let rows = vec![
            SpotlightSearchItem::new("a", SpotlightResultKind::Application, "App", r"C:\App.exe"),
            SpotlightSearchItem::new("d", SpotlightResultKind::File, "Doc.txt", r"C:\Doc.txt"),
        ];
        model
            .search
            .publish((gen_id, rows), Some(SearchCompleteness::Complete), 10.);
        let green = RgbaImage::from_pixel(16, 16, image::Rgba([20, 210, 80, 255]));
        let red = RgbaImage::from_pixel(16, 16, image::Rgba([230, 20, 20, 255]));
        model.icons.insert(r"C:\App.exe".into(), green);
        model.icons.insert(r"C:\Doc.txt".into(), red);
        let pose = Pose {
            height: model.height(20.),
            ..Default::default()
        };
        view.draw(&model, pose, 20.)?;
        assert!(view.image.get_pixel(162, 117)[1] > 180);
        let doc_px = view.image.get_pixel(156, 175);
        assert!(doc_px[0] > 180 && doc_px[2] > 180);
        model.show_menu(30.);
        let menu_pose = Pose {
            height: model.height(30.),
            ..Default::default()
        };
        view.draw(&model, menu_pose, 30.)?;
        assert!(view.image.get_pixel(193, 110)[1] > 180);
        Ok(())
    }

    #[test]
    fn pin_feedback_animates_240ms_in_and_160ms_out() {
        let pin = PinFeedback {
            target: r"C:\App.exe".into(),
            pinned: true,
            started: 100.,
            duration: 240.,
            generation: 1,
            session: 1,
        };
        assert_eq!(pin.reveal(100.), 0.);
        assert!(pin.reveal(220.) > 0.5 && !pin.finished(339.));
        assert_eq!(pin.reveal(340.), 1.);
        assert!(pin.finished(340.));
        let unpin = PinFeedback {
            pinned: false,
            duration: 160.,
            ..pin
        };
        assert_eq!(unpin.reveal(100.), 1.);
        assert!(unpin.reveal(180.) < 0.5 && !unpin.finished(259.));
        assert_eq!(unpin.reveal(260.), 0.);
        assert!(unpin.finished(260.));
    }

    #[test]
    fn prompt_reveal_sweeps_alpha_from_empty_to_full_over_360ms() {
        let make = || crate::text::Label {
            alpha: vec![200; 100],
            width: 50,
            left: 0.,
            top: 0.,
            advance: 50.,
            baseline: 0.,
        };
        let mut start = make();
        apply_prompt_reveal(&mut start, 0., 1.);
        assert!(start.alpha.iter().all(|&a| a == 0));
        let mut mid = make();
        apply_prompt_reveal(&mut mid, 120., 1.);
        assert!(mid.alpha[0] > mid.alpha[49]);
        let mut done = make();
        apply_prompt_reveal(&mut done, 360., 1.);
        assert!(done.alpha.iter().all(|&a| a == 200));
    }

    #[test]
    fn fuzzy_and_diacritic_highlight_mask_marks_expected_characters() {
        let mask = highlight_mask("Calculator", "calc");
        assert_eq!(&mask[..4], &[true, true, true, true]);
        assert!(mask[4..].iter().all(|&m| !m));
        let vn = highlight_mask("Máy tính", "may");
        assert_eq!(&vn[..3], &[true, true, true]);
        assert!(highlight_mask("Notes", "").is_empty());
    }

    #[test]
    fn esc_badge_fades_bidirectionally_and_context_menu_tracks_hits() {
        let mut m = Model::default();
        assert_eq!(m.esc_badge.0.value_quad(0.), 1.);
        let g = m.search.begin("a".into(), 0.);
        m.search.publish(
            (
                g,
                vec![SpotlightSearchItem::new(
                    "1",
                    SpotlightResultKind::Application,
                    "A",
                    "a",
                )],
            ),
            Some(SearchCompleteness::Complete),
            10.,
        );
        m.sync_esc_badge(10.);
        let mid = m.esc_badge.0.value_quad(80.);
        assert!(mid > 0. && mid < 1.);
        assert_eq!(m.esc_badge.0.value_quad(150.), 0.);
        let items = vec![
            ContextItem {
                action: ContextAction::Copy,
                label: "Copy".into(),
                enabled: false,
            },
            ContextItem {
                action: ContextAction::Paste,
                label: "Paste".into(),
                enabled: true,
            },
        ];
        let mut cm = ContextMenu::open_at((40., 40.), items, 160., (0., true));
        assert_eq!(cm.hit(60., 55.), None);
        assert_eq!(cm.hit(60., 88.), Some(1));
        cm.step(1, 0., true);
        assert_eq!(cm.focus, Some(1));
    }

    #[test]
    fn input_hit_and_advance_preserve_surrogate_pair_boundaries_and_default_limit() -> Result<()> {
        let mut view = View::new(96, "en")?;
        assert!(view.limit > 0.);
        for step in 0..80 {
            let col = view.hit("a🌱b", f64::from(step) * 2.)?;
            assert!(
                matches!(col, 0 | 1 | 3 | 4),
                "unexpected mid-surrogate col {col}"
            );
        }
        let mut canvas = Canvas {
            target: Target {
                clip: Clip {
                    left: 0,
                    top: 0,
                    right: view.image.width(),
                    bottom: view.image.height(),
                },
                image: &mut view.image,
                origin: (0., 0.),
                scale: view.scale,
                opacity: 1.,
            },
            font: &mut view.font,
        };
        let at_1 = advance(&mut canvas, "a🌱b", 1)?;
        let at_2 = advance(&mut canvas, "a🌱b", 2)?;
        let at_3 = advance(&mut canvas, "a🌱b", 3)?;
        assert!((at_1 - at_2).abs() < f64::EPSILON);
        assert!(at_3 > at_1);
        Ok(())
    }

    #[test]
    fn quick_actions_align_row_zero_and_context_menu_honors_reduced() {
        let mut model = Model::default();
        let g = model.search.begin("a".into(), 0.);
        let item =
            SpotlightSearchItem::new("1", SpotlightResultKind::Application, "App", r"C:\App.exe");
        model
            .search
            .publish((g, vec![item]), Some(SearchCompleteness::Complete), 10.);
        model.search.select(0, false, 10.);
        model.show_menu(20.);
        assert!(model.action_position(20.).abs() <= f64::EPSILON);
        assert!(model.action_position(500.).abs() <= f64::EPSILON);
        model.select_action(1, 500.);
        assert!(model.action_position(560.) > 0. && model.action_position(560.) < ACTION_ROW);
        assert!((model.action_position(700.) - ACTION_ROW).abs() <= f64::EPSILON);
        let items = vec![ContextItem {
            action: ContextAction::Paste,
            label: "Paste".into(),
            enabled: true,
        }];
        let mut cm = ContextMenu::open_at((40., 40.), items, 160., (0., false));
        assert!(cm.moving(0.));
        cm.advance(16., true);
        assert!(!cm.moving(16.));
        assert!((cm.motion.opacity - 1.).abs() <= f64::EPSILON);
    }

    #[test]
    fn liquid_glass_chat_panel_fades_via_group_with_content_opacity() -> Result<()> {
        let mut view = View::new(96, "en")?;
        let mut model = Model {
            ai: true,
            panel_height: 240.,
            panel: vec![crate::window::spotlight::chat_view::Entry::simple(
                crate::window::spotlight::chat_view::Style::Assistant,
                "Hello world".into(),
                [26., 120., 300., 28.],
            )],
            ..Default::default()
        };
        model.set_liquid_glass(true);
        let h = model.height(100.);
        let render = |v: &mut View, content: f64| -> Result<RgbaImage> {
            let pose = Pose {
                height: h,
                content,
                ..Default::default()
            };
            v.draw(&model, pose, 100.)?;
            Ok(v.image.clone())
        };
        let zero = render(&mut view, 0.)?;
        let half = render(&mut view, 0.5)?;
        let full = render(&mut view, 1.)?;
        assert_ne!(zero, half);
        assert_ne!(half, full);
        Ok(())
    }

    #[test]
    fn quick_actions_icon_entrance_animates_over_280ms_enter_duration() -> Result<()> {
        let mut view = View::new(96, "en")?;
        let mut model = Model::default();
        let g = model.search.begin("app".into(), 0.);
        let item =
            SpotlightSearchItem::new("1", SpotlightResultKind::Application, "App", r"C:\App.exe");
        model
            .search
            .publish((g, vec![item]), Some(SearchCompleteness::Complete), 0.);
        model.search.select(0, false, 0.);
        model.show_menu(0.);
        assert!((back_out_022(progress(220., 280.)) - 1.).abs() > 0.01);
        let pose = Pose {
            height: model.height(245.),
            ..Default::default()
        };
        view.draw(&model, pose, 245.)?;
        let mid = view.image.clone();
        view.draw(&model, pose, 320.)?;
        assert_ne!(mid, view.image);
        Ok(())
    }

    #[test]
    fn liquid_glass_shell_preserves_dark_interior_and_exterior_shadow() -> Result<()> {
        let mut view = View::new(96, "en")?;
        let mut model = Model::default();
        model.set_liquid_glass(true);
        model.glass_dark = 0.64;
        let pose = Pose {
            height: model.height(100.),
            ..Default::default()
        };
        view.draw(&model, pose, 100.)?;
        let cx = view.image.width() / 2;
        let cy = pixel_bound((SHELL_TOP + pose.height * 0.5).round());
        let interior = view.image.get_pixel(cx, cy).0;
        assert!(interior[0] < 180 && interior[1] < 180 && interior[2] < 180);
        assert!(interior[..3].iter().all(|&c| c <= interior[3]));
        let sh_y = pixel_bound((SHELL_TOP + pose.height + 3.).round());
        let shadow = view.image.get_pixel(cx, sh_y).0;
        assert!(shadow[3] > 0 && shadow[3] < 150);
        assert_eq!(&shadow[..3], &[0, 0, 0]);
        Ok(())
    }

    #[test]
    fn fast_spotlight_glass_shell_and_fade_match_scalar_reference_bit_for_bit() -> Result<()> {
        for (scale, dark, top_r, rim_on, shadow_on) in [
            (1.0, 0.0, 0.0, true, true),
            (1.25, 0.64, 18.0, true, true),
            (1.5, 0.42, 0.0, false, false),
        ] {
            let pose = Pose {
                width: 180.,
                height: 92.,
                radius: 20.,
                top_radius: top_r,
                opacity: 0.63,
                ..Default::default()
            };
            let width = pixel_bound((WIDTH * scale).ceil());
            let height = pixel_bound((200. * scale).ceil());
            let left = (WIDTH - pose.width) * 0.5;
            let top = SHELL_TOP;
            let base = RgbaImage::from_fn(width, height, |px, py| {
                image::Rgba([
                    u8::try_from((px * 7 + py * 3) % 256).unwrap_or(0),
                    u8::try_from((px * 11 + py * 5) % 256).unwrap_or(0),
                    u8::try_from((px * 13 + py * 17) % 256).unwrap_or(0),
                    255,
                ])
            });
            for has_plate in [false, true] {
                let mut fast = base.clone();
                let mut expected = base.clone();
                let flags =
                    u8::from(rim_on) | (u8::from(has_plate) << 1) | (u8::from(shadow_on) << 2);
                let style = GlassShellStyle::new(dark, flags);
                let (bx, by) = (pose.width * 0.5 * scale, pose.height * 0.5 * scale);
                let max_r = bx.min(by);
                let geom = GlassShellGeom {
                    pose,
                    scale,
                    power: 3.,
                    bx,
                    by,
                    cx: (left + pose.width * 0.5) * scale,
                    cy: (top + pose.height * 0.5) * scale,
                    top_r: (pose.top_radius * scale).min(max_r),
                    bot_r: (pose.radius * scale).min(max_r),
                };
                let x0 = pixel_bound((left - 24.) * scale).min(width);
                let x1 = pixel_bound(((left + pose.width + 24.) * scale).ceil()).min(width);
                let y1 = pixel_bound(((top + pose.height + 25.) * scale).ceil()).min(height);
                let stride = width as usize;
                let (fast_px, _) = fast.as_mut().as_chunks_mut::<4>();
                for row in 0..y1 {
                    let row_start = row as usize * stride;
                    paint_glass_row_slice(
                        &mut fast_px[row_start..row_start + stride],
                        (row, x0, x1),
                        &geom,
                        &style,
                    );
                }
                for row in 0..y1 {
                    let py = f64::from(row) + 0.5 - geom.cy;
                    let rad = if py < 0. {
                        geom.pose.top_radius
                    } else {
                        geom.pose.radius
                    };
                    let sh_dy = ((py / geom.scale) - 4.).abs() - geom.pose.height * 0.5 + rad;
                    for col in x0..x1 {
                        let px = f64::from(col) + 0.5 - geom.cx;
                        let query = RoundedRectQuery {
                            px,
                            py,
                            bx: geom.bx,
                            by: geom.by,
                            top_radius: geom.top_r,
                            bottom_radius: geom.bot_r,
                        };
                        let res =
                            vnotch_core::glass::rounded_rect_edge_superellipse(query, geom.power);
                        let cov = (res.inside + 0.5).clamp(0., 1.);
                        let sh = if shadow_on && cov < 1. {
                            glass_shadow_at(
                                (px / geom.scale).abs() - geom.pose.width * 0.5 + rad,
                                sh_dy,
                                rad,
                            )
                        } else {
                            0.
                        };
                        let rim = if cov > 0. {
                            (0.5 + 0.85 * geom.scale - res.inside).clamp(0., 1.)
                        } else {
                            0.
                        };
                        paint_glass_pixel(
                            &mut expected.get_pixel_mut(col, row).0,
                            (cov, rim, sh),
                            (dark, rim_on, has_plate),
                        );
                    }
                }
                assert_eq!(
                    fast, expected,
                    "shell scale={scale} dark={dark} has_plate={has_plate}"
                );

                let mut view = View::new(
                    vnotch_core::platform::round_to_i32_ties_even(96. * scale).cast_unsigned(),
                    "en",
                )?;
                view.image = fast.clone();
                view.damage_bottom = y1;
                view.fade(pose);
                for row in 0..y1 {
                    let vy = ((f64::from(row) + 0.5) / scale - SHELL_TOP - pose.height * 0.5).abs()
                        - pose.height * 0.5
                        + pose.radius;
                    for col in 0..width {
                        let px = &mut expected.get_pixel_mut(col, row).0;
                        if px[3] == 0 {
                            continue;
                        }
                        for ch in px.iter_mut() {
                            *ch = crate::render::byte(f64::from(*ch) * pose.opacity);
                        }
                        let ux = ((f64::from(col) + 0.5) / scale - WIDTH * 0.5).abs()
                            - pose.width * 0.5
                            + pose.radius;
                        let dist = if ux > 0. && vy > 0. {
                            ux.hypot(vy)
                        } else {
                            ux.max(vy)
                        };
                        let inside = (0.5 + (pose.radius - 1. - dist) * scale).clamp(0., 1.);
                        px[3] +=
                            crate::render::byte((255. - f64::from(px[3])) * pose.opacity * inside);
                    }
                }
                assert_eq!(
                    view.image, expected,
                    "fade scale={scale} dark={dark} has_plate={has_plate}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn action_title_localizes_system_action_key() {
        let loc = LocaleService::new(&[]);
        let row = SpotlightSearchItem::new(
            "sys:restart",
            SpotlightResultKind::SystemAction,
            "spotlight.system.restart",
            "",
        );
        let resolved = action_title(&loc, Action::Open, &row);
        assert!(!resolved.starts_with("spotlight.system."));
        assert_eq!(resolved, loc.get("spotlight.system.restart"));
    }
}
