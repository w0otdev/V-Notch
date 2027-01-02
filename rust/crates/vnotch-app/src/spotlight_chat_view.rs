use super::{
    ai::ProviderMenu,
    motion::{ButtonPool, ChipAnim, Glide, NavAnim, Scalar, StopAnim},
    view::{Model, draw_polyline, draw_rim, scale_rect, scrollbar_thumb},
};
use crate::canvas::{
    Canvas, Color, draw_history_card, layout_count, pixel_bound, private_line, tint,
};
use crate::motion::{mix, progress, spline};
use crate::{Result, text::Font};
use std::{cell::RefCell, collections::HashMap};
use vnotch_core::{
    foundation::{
        numberflow::{NumberFlowPart, number_flow_destination, number_flow_split},
        orb::{
            AgentOrbState, ORB_DOT_CAPACITY, OrbDot, OrbFrameKind, OrbSequence,
            orb_agent_transition_ease, orb_write_frame,
        },
    },
    i18n::LocaleService,
    spotlight::AiProvider,
};
use zeroize::Zeroize;
const PRIMARY: Color = [238, 240, 244];
const SECONDARY: Color = crate::canvas::HISTORY_SECONDARY;
const SURFACE: Color = crate::canvas::HISTORY_SURFACE;
const FOCUS: Color = [41, 44, 51];
const PRESSED: Color = [54, 58, 67];
pub const RUN_BOLD: u8 = 1;
pub const RUN_ITALIC: u8 = 2;
pub const RUN_STRIKE: u8 = 4;
pub const RUN_CODE: u8 = 8;
pub const RUN_QUOTE: u8 = 16;

#[derive(Clone, Debug)]
pub struct RichRun {
    pub text: String,
    pub x_offset: f64,
    pub width: f64,
    pub size: f32,
    pub flags: u8,
    pub char_start: usize,
}

type ReelMap = HashMap<(u8, u16, u16), (f64, f64, f64, char)>;

pub(super) fn utf8_byte_at_utf16(text: &str, col: usize) -> usize {
    let mut units = 0;
    let mut bytes = 0;
    for ch in text.chars() {
        let next = units + ch.len_utf16();
        if next > col {
            break;
        }
        units = next;
        bytes += ch.len_utf8();
    }
    bytes
}

pub(super) fn clamp_utf16_col(text: &str, col: usize) -> usize {
    let mut units = 0;
    for ch in text.chars() {
        let next = units + ch.len_utf16();
        if next > col {
            break;
        }
        units = next;
    }
    units
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranscriptPos {
    pub entry: usize,
    pub col: usize,
}

impl TranscriptPos {
    pub fn message_offset(self, panel: &[Entry]) -> Option<(usize, usize, bool)> {
        let row = panel.get(self.entry).filter(|row| row.selectable())?;
        let message = row.msg_index?;
        let before: usize = panel[..self.entry]
            .iter()
            .filter(|e| e.msg_index == Some(message) && e.selectable())
            .map(|e| e.label.encode_utf16().count())
            .sum();
        let col = clamp_utf16_col(&row.label, self.col);
        Some((message, before + col, col == 0))
    }

    pub fn from_offset(
        panel: &[Entry],
        (message, mut offset, line_start): (usize, usize, bool),
    ) -> Option<Self> {
        let mut end = None;
        for (entry, row) in panel.iter().enumerate() {
            if row.msg_index != Some(message) || !row.selectable() {
                continue;
            }
            let len = row.label.encode_utf16().count();
            if offset < len || (offset == len && !line_start) {
                return Some(Self {
                    entry,
                    col: clamp_utf16_col(&row.label, offset),
                });
            }
            offset -= len;
            end = Some(Self { entry, col: len });
        }
        end
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TranscriptSel {
    pub anchor: TranscriptPos,
    pub caret: TranscriptPos,
}

impl TranscriptSel {
    pub fn ordered(self) -> (TranscriptPos, TranscriptPos) {
        let a = (self.anchor.entry, self.anchor.col);
        let b = (self.caret.entry, self.caret.col);
        if a <= b {
            (self.anchor, self.caret)
        } else {
            (self.caret, self.anchor)
        }
    }
    pub fn is_empty(self) -> bool {
        self.anchor == self.caret
    }
}

#[derive(Clone, Debug)]
struct DigitReel {
    ch: char,
    digit: i8,
    radix: u8,
    from: f64,
    to: f64,
    from_x: f64,
    to_x: f64,
    from_alpha: f64,
}

#[derive(Default)]
pub struct NumberFlowSlot {
    seen: bool,
    active: bool,
    text: String,
    started: f64,
    reels: Vec<DigitReel>,
}

fn part_key(p: &NumberFlowPart) -> (u8, u16, u16) {
    (p.kind as u8, p.group, p.slot)
}

fn has_digit(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_digit())
}

fn cluster_pos(clusters: &[(usize, f64)], unit: usize, fallback: f64) -> f64 {
    let mut prev_u = 0usize;
    let mut prev_x = 0.;
    for &(end_u, end_x) in clusters {
        if unit <= end_u {
            let span = end_u.saturating_sub(prev_u);
            if span == 0 {
                return end_x;
            }
            return prev_x
                + (end_x - prev_x) * f64::from(u32::try_from(unit - prev_u).unwrap_or(0))
                    / f64::from(u32::try_from(span).unwrap_or(1));
        }
        prev_u = end_u;
        prev_x = end_x;
    }
    fallback
}

fn reel_positions(
    text: &str,
    parts: &[NumberFlowPart],
    (font, size, scale): (&mut Font, f32, f64),
) -> Vec<f64> {
    let full_width = font
        .private_label(text, size)
        .map_or(0., |l| l.advance / scale);
    if let Ok(clusters) = font.clusters(text, size)
        && let Some(&(_, raw_total)) = clusters.last()
        && raw_total > 1e-6
        && full_width > 0.
    {
        let ratio = full_width / raw_total;
        let mut out = Vec::with_capacity(parts.len());
        let mut utf16 = 0usize;
        for part in parts {
            out.push(cluster_pos(&clusters, utf16, raw_total) * ratio);
            utf16 += part.codepoint.len_utf16();
        }
        return out;
    }
    let mut out = Vec::with_capacity(parts.len());
    let mut cursor = 0.;
    for part in parts {
        out.push(cursor);
        let mut buf = [0u8; 4];
        let s = part.codepoint.encode_utf8(&mut buf);
        cursor += font
            .private_label(s, size)
            .map_or(0., |l| l.advance / scale);
    }
    out
}

impl NumberFlowSlot {
    pub fn moving(&self, now: f64) -> bool {
        self.active && now - self.started < 500.
    }

    pub fn prune(&mut self, now: f64) {
        if self.active && now - self.started >= 500. {
            self.active = false;
            self.reels.clear();
        }
    }

    pub fn observe(
        &mut self,
        next: &str,
        (now, reduced): (f64, bool),
        (font, size, scale): (&mut Font, f32, f64),
    ) {
        if !self.seen {
            self.seen = true;
            next.clone_into(&mut self.text);
            self.active = false;
            return;
        }
        if self.text == next {
            return;
        }
        let prev = std::mem::replace(&mut self.text, next.to_owned());
        if reduced || !has_digit(&prev) || !has_digit(next) || next.len() >= 256 {
            self.active = false;
            self.reels.clear();
            return;
        }
        let old_reels = self.snapshot_positions(&prev, (font, size, scale), now);
        self.reels = build_reels(&prev, next, &old_reels, (font, size, scale));
        self.started = now;
        self.active = !self.reels.is_empty();
    }

    fn snapshot_positions(
        &self,
        prev: &str,
        (font, size, scale): (&mut Font, f32, f64),
        now: f64,
    ) -> ReelMap {
        let mut out = HashMap::new();
        let mut parts = Vec::new();
        number_flow_split(prev, "", '.', &mut parts);
        let positions = reel_positions(prev, &parts, (font, size, scale));
        let p = if self.moving(now) {
            spline(progress(now - self.started, 500.), (0.22, 1.), (0.36, 1.))
        } else {
            1.
        };
        for (i, part) in parts.iter().enumerate() {
            let cursor = positions.get(i).copied().unwrap_or(0.);
            let (val, x, alpha) = self.reels.get(i).filter(|_| self.active).map_or(
                (f64::from(part.digit), cursor, 1.),
                |r| {
                    (
                        mix(r.from, r.to, p),
                        mix(r.from_x, r.to_x, p),
                        mix(r.from_alpha, 1., p),
                    )
                },
            );
            out.insert(part_key(part), (val, x, alpha, part.codepoint));
        }
        out
    }
}

fn build_reel_item(part: &NumberFlowPart, cursor: f64, old: &ReelMap) -> DigitReel {
    let base = f64::from(part.digit);
    let (from, to, from_x, from_alpha) =
        if let Some(&(old_val, old_x, old_alpha, old_ch)) = old.get(&part_key(part)) {
            let is_dig = part.digit >= 0 && old_val >= 0.;
            let to = if is_dig {
                number_flow_destination(
                    old_val,
                    i32::from(part.digit),
                    i32::from(part.trend),
                    i32::from(part.radix),
                )
            } else {
                base
            };
            let alpha = if is_dig || old_ch == part.codepoint {
                old_alpha
            } else {
                0.
            };
            (if is_dig { old_val } else { base }, to, old_x, alpha)
        } else {
            (base, base, cursor, 0.)
        };
    DigitReel {
        ch: part.codepoint,
        digit: part.digit,
        radix: part.radix,
        from,
        to,
        from_x,
        to_x: cursor,
        from_alpha,
    }
}

fn build_reels(
    prev: &str,
    next: &str,
    old: &ReelMap,
    (font, size, scale): (&mut Font, f32, f64),
) -> Vec<DigitReel> {
    let mut parts = Vec::new();
    number_flow_split(next, prev, '.', &mut parts);
    let positions = reel_positions(next, &parts, (font, size, scale));
    let mut reels = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        let cursor = positions.get(i).copied().unwrap_or(0.);
        reels.push(build_reel_item(part, cursor, old));
    }
    reels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_menu_tracks_its_animated_edges_and_stops_at_rest() {
        let settings = vnotch_core::settings::NotchSettings {
            spotlight_gemini_api_key: Some("fixture".into()),
            spotlight_gemini_model: "test".into(),
            ..Default::default()
        };
        let mut menu = ProviderMenu::new(&settings, None);
        assert!(!menu.moving());
        assert_eq!(menu.hit(100., 171.), None);
        menu.open_from_pointer(100.);
        assert!(menu.moving());
        assert!(menu.contains(100., 121.));
        assert!(!menu.contains(346., 144.));
        menu.advance(112., false);
        assert_eq!(menu.hit(100., 171.), Some(AiProvider::Gemini));
        assert!(menu.motion.opacity > 0. && menu.motion.opacity < 1.);
        for frame in 1..=120 {
            menu.advance(112. + f64::from(frame) * 1000. / 144., false);
        }
        assert!(!menu.moving());
        assert_eq!(menu.hit(100., 171.), None);
        assert!(menu.contains(346., 144.));
        assert!(!menu.contains(100., 121.));
    }

    #[test]
    fn waiting_and_composing_share_a_clock_and_stop_on_completion() {
        let mut model = Model::default();
        model.update_agent(Some(7), 100.);
        let first = model.agent.as_ref().unwrap().current;
        model.update_agent(Some(7), 4099.);
        assert_eq!(model.agent.as_ref().unwrap().current, first);
        model.update_agent(Some(7), 4100.);
        let agent = model.agent.as_ref().unwrap();
        assert_ne!(agent.current, first);
        assert_eq!(agent.previous, Some(first));
        model.update_agent(Some(7), 4580.);
        assert!(model.agent.as_ref().unwrap().previous.is_none());
        model.reduced = true;
        model.update_agent(Some(7), 9999.);
        assert!(model.agent.as_ref().unwrap().previous.is_none());
        model.update_agent(None, 10000.);
        assert!(model.agent.is_none());
    }

    #[test]
    fn accent_bubbles_follow_the_wpf_palette_and_keep_text_readable() {
        for (_, accent, _) in crate::settings_editor::SWATCHES {
            let color = bubble_color(accent);
            assert!(vnotch_core::imaging::palette::get_contrast_ratio(PRIMARY, color) >= 4.5);
        }
        assert_eq!(bubble_color([0; 3]), [0; 3]);
        assert_ne!(bubble_color([255, 0, 0]), bubble_color([0, 255, 0]));
    }

    #[test]
    fn chat_pills_and_chips_never_protrude_past_rounded_corners() -> Result<()> {
        let mut image = image::RgbaImage::from_pixel(240, 120, image::Rgba([0, 0, 0, 255]));
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let mut surface = crate::dialogs::canvas(&mut image, &mut font, 1.);
        let rect = [20., 20., 160., 36.];
        surface.fill(rect, 8., FOCUS);
        draw_rim(&mut surface, rect, 8., ([255; 3], 0.8));
        let px_box = [20., 20., 180., 56.];
        for (x, y, px) in image.enumerate_pixels() {
            let pt = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            if super::super::view::rrect_sdf(pt, px_box, 8.) > 0.5 {
                assert_eq!(px.0[..3], [0, 0, 0], "protruded at ({x},{y})");
            }
        }
        assert!(image.get_pixel(100, 20)[0] > FOCUS[0]);
        Ok(())
    }

    fn test_entry(style: Style, rect: [f64; 4]) -> Entry {
        Entry::simple(style, String::new(), rect)
    }

    #[test]
    fn chat_motion_animates_nav_chips_stop_and_history_then_settles() {
        let mut model = Model {
            ai: true,
            index: usize::MAX,
            panel: vec![
                test_entry(Style::Tool("\u{e81c}"), [609., 87., 36., 30.]),
                test_entry(Style::Tool("\u{e70f}"), [654., 87., 36., 30.]),
                test_entry(Style::Prompt, [83., 210., 140., 32.]),
                test_entry(Style::History(None, false), [25., 170., 612., 52.]),
                test_entry(Style::History(None, true), [25., 228., 612., 70.]),
                test_entry(Style::Stop, [651., 450., 44., 44.]),
            ],
            ..Default::default()
        };
        model.hover = Some(2);
        model.sync_chat_motion(0.);
        assert!(model.chat_motion.moving(60.));
        assert!(model.chat_motion.prompts[0].lift.value(60.) < 0.);
        model.hover = Some(3);
        model.sync_chat_motion(200.);
        model.hover = Some(4);
        model.sync_chat_motion(320.);
        assert!(model.chat_motion.history_hover.moving(380.));
        model.hover = Some(5);
        model.sync_chat_motion(500.);
        assert!(
            model
                .chat_motion
                .stop
                .spring
                .scale_with_lift(580., 0.97, 0.03)
                > 1.
        );
        model.hover = None;
        model.sync_chat_motion(700.);
        assert!(!model.chat_motion.moving(920.));
    }

    #[test]
    fn scroll_edges_animate_200ms_and_hide_in_history_view() {
        let mut model = Model {
            ai: true,
            panel_height: 600.,
            scroll: 0,
            ..Default::default()
        };
        model.sync_chat_edges(0.);
        assert_eq!(model.chat_motion.top_edge.target(), 0.);
        assert_eq!(model.chat_motion.bottom_edge.target(), 1.);
        assert!(model.chat_motion.moving(100.) && !model.chat_motion.moving(200.));
        model.scroll = 40;
        model.sync_chat_edges(200.);
        assert_eq!(model.chat_motion.top_edge.target(), 1.);
        assert_eq!(model.chat_motion.bottom_edge.target(), 1.);
        model.panel.push(test_entry(
            Style::History(None, true),
            [25., 170., 612., 52.],
        ));
        model.sync_chat_edges(400.);
        assert_eq!(model.chat_motion.top_edge.target(), 0.);
        assert_eq!(model.chat_motion.bottom_edge.target(), 0.);
    }

    #[test]
    fn brand_renders_all_four_providers_and_neutral_bubble() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let mut frames = Vec::new();
        for provider in [
            Some(AiProvider::OpenAi),
            Some(AiProvider::Gemini),
            Some(AiProvider::Claude),
            Some(AiProvider::DeepSeek),
            None,
        ] {
            let mut image = image::RgbaImage::from_pixel(40, 40, image::Rgba([0, 0, 0, 255]));
            let mut surface = crate::dialogs::canvas(&mut image, &mut font, 1.);
            brand(&mut surface, provider, (20., 20.), 20.)?;
            assert!(image.pixels().any(|px| px[0] > 200), "{provider:?}");
            frames.push(image);
        }
        for (i, left) in frames.iter().enumerate() {
            for (j, right) in frames.iter().enumerate().skip(i + 1) {
                assert_ne!(left, right, "brand {i} matched {j}");
            }
        }
        Ok(())
    }

    #[test]
    fn number_flow_snaps_initial_and_animates_subsequent_digits() -> Result<()> {
        let mut font = Font::animated(96, crate::text::Weight::Bold)?;
        let mut slot = NumberFlowSlot::default();
        slot.observe(
            "2 messages · 7 characters",
            (0., false),
            (&mut font, 11., 1.),
        );
        assert!(!slot.moving(10.));
        slot.observe(
            "3 messages · 42 characters",
            (100., false),
            (&mut font, 11., 1.),
        );
        assert!(slot.moving(250.));
        assert!(!slot.moving(600.));
        slot.prune(600.);
        assert!(!slot.moving(600.));
        assert!(shimmer_alpha(0.5, 0.) > shimmer_alpha(0.0, 0.));
        Ok(())
    }

    #[test]
    fn transcript_selection_extracts_utf16_slice_across_entries() {
        let mut model = Model {
            ai: true,
            panel: vec![
                Entry::simple(
                    Style::Assistant,
                    "Hello 🌱 world".into(),
                    [30., 140., 600., 22.],
                ),
                Entry::simple(
                    Style::Assistant,
                    "Second line".into(),
                    [30., 162., 600., 22.],
                ),
            ],
            ..Default::default()
        };
        model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos { entry: 0, col: 6 },
            caret: TranscriptPos { entry: 1, col: 6 },
        });
        assert_eq!(
            extract_selection(&model).as_deref(),
            Some("🌱 world\nSecond")
        );
        model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos { entry: 1, col: 6 },
            caret: TranscriptPos { entry: 0, col: 6 },
        });
        assert_eq!(
            extract_selection(&model).as_deref(),
            Some("🌱 world\nSecond")
        );
    }

    #[test]
    fn surrogate_pair_selection_clamps_mid_boundaries_and_steps_cleanly() -> Result<()> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_LEFT, VK_RIGHT};
        let mut font = Font::animated(96, crate::text::Weight::Regular)?;
        let mut row0 = Entry::simple(Style::Assistant, "a🌱b".into(), [30., 140., 600., 22.]);
        row0.msg_index = Some(7);
        let mut row1 = Entry::simple(Style::Assistant, "a🌱b".into(), [30., 162., 600., 22.]);
        row1.msg_index = Some(7);
        let mut model = Model {
            ai: true,
            index: 0,
            panel: vec![row0, row1],
            ..Default::default()
        };
        assert_eq!(clamp_utf16_col("a🌱b", 2), 1);
        assert_eq!(utf8_byte_at_utf16("a🌱b", 2), 1);
        assert_eq!(utf8_byte_at_utf16("a🌱b", 3), 5);
        assert_eq!(
            TranscriptPos::from_offset(&model.panel, (7, 2, false)),
            Some(TranscriptPos { entry: 0, col: 1 })
        );
        model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos { entry: 0, col: 0 },
            caret: TranscriptPos { entry: 0, col: 2 },
        });
        assert_eq!(extract_selection(&model).as_deref(), Some("a"));
        model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos { entry: 0, col: 0 },
            caret: TranscriptPos { entry: 0, col: 0 },
        });
        let s1 = transcript_step(&model, &mut font, (VK_RIGHT, true, false))?.unwrap();
        assert_eq!(s1.caret.col, 1);
        model.transcript_sel = Some(s1);
        let s2 = transcript_step(&model, &mut font, (VK_RIGHT, true, false))?.unwrap();
        assert_eq!(s2.caret.col, 3);
        model.transcript_sel = Some(s2);
        let s3 = transcript_step(&model, &mut font, (VK_RIGHT, true, false))?.unwrap();
        assert_eq!(s3.caret.col, 4);
        model.transcript_sel = Some(s3);
        let down = transcript_step(&model, &mut font, (VK_DOWN, false, false))?.unwrap();
        assert_eq!(down.caret.entry, 1);
        assert_eq!(down.caret.col, 4);
        model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos { entry: 0, col: 0 },
            caret: TranscriptPos { entry: 0, col: 3 },
        });
        let left = transcript_step(&model, &mut font, (VK_LEFT, false, true))?.unwrap();
        assert_eq!(left.caret.col, 1);
        Ok(())
    }
}

fn bubble_color(accent: Color) -> Color {
    use vnotch_core::imaging::palette::get_contrast_ratio;
    let [r, g, b] = accent.map(|v| f64::from(v) / 255.);
    let light = f64::midpoint(r.max(g).max(b), r.min(g).min(b));
    let range = light.min(1. - light);
    let shade = |target: f64| {
        let scale = if range > 0. { target / range } else { 0. };
        [r, g, b].map(|v| {
            let value = (target + (v - light) * scale).clamp(0., 1.);
            crate::render::byte((value * 255.).round_ties_even())
        })
    };
    let mut high = (light * 0.65).min(0.38);
    if get_contrast_ratio(PRIMARY, shade(high)) >= 4.5 {
        return shade(high);
    }
    let mut low = 0.;
    for _ in 0..12 {
        let mid = f64::midpoint(low, high);
        if get_contrast_ratio(PRIMARY, shade(mid)) >= 4.5 {
            low = mid;
        } else {
            high = mid;
        }
    }
    shade(low)
}

pub struct Agent {
    request: u64,
    sequence: OrbSequence,
    current: AgentOrbState,
    previous: Option<AgentOrbState>,
    started: f64,
    changed: f64,
}

#[derive(Default)]
pub struct ChatMotion {
    pub buttons: ButtonPool,
    pub nav: [NavAnim; 2],
    pub prompts: [ChipAnim; 2],
    pub stop: StopAnim,
    pub stop_exit: Option<(f64, [f64; 4])>,
    pub history_hover: Glide,
    pub chevron: Scalar,
    pub top_edge: Scalar,
    pub bottom_edge: Scalar,
    pub toolbar_copied: Option<f64>,
    pub flows: [NumberFlowSlot; 3],
    pub arrivals: HashMap<usize, (f64, f64)>,
    pub error_fade_at: Option<f64>,
    pub reveal_stamps: Vec<(usize, usize, f64)>,
    pub reveal_msg: Option<usize>,
    pub reveal_fade_ms: f64,
    nav_initialized: bool,
}

fn nav_slot(style: Style) -> Option<usize> {
    match style {
        Style::Tool("\u{e81c}") => Some(0),
        Style::Tool("\u{e70f}") => Some(1),
        _ => None,
    }
}

fn prompt_slot(panel: &[Entry], index: usize) -> Option<usize> {
    if panel.get(index)?.style != Style::Prompt {
        return None;
    }
    let slot = panel[..index]
        .iter()
        .filter(|entry| entry.style == Style::Prompt)
        .count();
    (slot < 2).then_some(slot)
}

fn is_generic_button(style: Style) -> bool {
    !matches!(style, Style::Prompt | Style::Stop | Style::History(_, _))
        && nav_slot(style).is_none()
}

impl ChatMotion {
    pub fn drag(&mut self, point: (f64, f64)) {
        self.buttons.drag(point);
        for nav in &mut self.nav {
            nav.spring.drag(point);
        }
        for chip in &mut self.prompts {
            chip.spring.drag(point);
        }
        self.stop.spring.drag(point);
    }

    pub fn moving(&self, now: f64) -> bool {
        self.buttons.moving(now)
            || self.nav.iter().any(|n| n.moving(now))
            || self.prompts.iter().any(|p| p.moving(now))
            || self.stop.moving(now)
            || self.stop_exit.is_some_and(|(t, _)| now - t < 160.)
            || self.history_hover.moving(now)
            || self.chevron.moving(now)
            || self.top_edge.moving(now)
            || self.bottom_edge.moving(now)
            || self.toolbar_copied.is_some_and(|until| until - now > 1620.)
            || self.flows.iter().any(|f| f.moving(now))
            || self.arrivals.values().any(|&(t, dur)| now - t < dur)
            || self.error_fade_at.is_some_and(|t| now - t < 240.)
            || self
                .reveal_stamps
                .iter()
                .any(|&(_, _, t)| now - t < self.reveal_fade_ms)
    }

    pub fn prune(&mut self, now: f64) {
        self.buttons.prune(now);
        if self.stop_exit.is_some_and(|(t, _)| now - t >= 160.) {
            self.stop_exit = None;
        }
        if self.toolbar_copied.is_some_and(|until| now >= until) {
            self.toolbar_copied = None;
        }
        for flow in &mut self.flows {
            flow.prune(now);
        }
        self.arrivals.retain(|_, &mut (t, dur)| now - t < dur);
        if self.error_fade_at.is_some_and(|t| now - t >= 240.) {
            self.error_fade_at = None;
        }
        let fade = self.reveal_fade_ms;
        self.reveal_stamps.retain(|&(_, _, t)| now - t < fade);
    }

    pub fn sync_flows(
        &mut self,
        panel: &[Entry],
        (now, reduced): (f64, bool),
        (font, scale): (&mut Font, f64),
    ) {
        let targets = [
            (0, Style::Provider, 12.0_f32),
            (1, Style::Metadata, 11.0_f32),
            (2, Style::Footer, 11.0_f32),
        ];
        for (slot, style, size) in targets {
            let text = panel
                .iter()
                .find(|e| e.style == style && !e.label.is_empty())
                .map_or("", |e| e.label.as_str());
            if !text.is_empty() {
                self.flows[slot].observe(text, (now, reduced), (font, size, scale));
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn sync_nav(
        &mut self,
        panel: &[Entry],
        (hovered, pressed, focused): (Option<usize>, Option<usize>, Option<usize>),
        (now, reduced): (f64, bool),
    ) {
        let sel = [
            panel.iter().any(|e| e.style == Style::Status),
            panel.iter().any(|e| e.style == Style::Prompt),
        ];
        if !self.nav_initialized {
            for (nav, selected) in self.nav.iter_mut().zip(sel) {
                nav.update((selected, false, false), now, 0.);
            }
            self.nav_initialized = true;
        }
        let ms = if reduced { 0. } else { 130. };
        for (i, (nav, selected)) in self.nav.iter_mut().zip(sel).enumerate() {
            let idx = panel.iter().position(|e| nav_slot(e.style) == Some(i));
            let h = idx.is_some() && (hovered == idx || focused == idx);
            let p = idx.is_some() && pressed == idx;
            nav.update((selected, h, p), now, ms);
        }
    }

    fn sync_chips(
        &mut self,
        panel: &[Entry],
        (hovered, pressed, focused): (Option<usize>, Option<usize>, Option<usize>),
        (now, reduced): (f64, bool),
    ) {
        let mut slot = 0;
        for (idx, entry) in panel.iter().enumerate() {
            if entry.style == Style::Prompt && slot < 2 {
                let h = hovered == Some(idx) || focused == Some(idx);
                let p = pressed == Some(idx);
                self.prompts[slot].update((h, p), now, reduced);
                slot += 1;
            }
        }
        while slot < 2 {
            self.prompts[slot].update((false, false), now, reduced);
            slot += 1;
        }
    }

    fn sync_history(
        &mut self,
        panel: &[Entry],
        (hovered, pressed, focused): (Option<usize>, Option<usize>, Option<usize>),
        (now, reduced): (f64, bool),
    ) {
        let active = hovered
            .filter(|&i| matches!(panel.get(i).map(|e| e.style), Some(Style::History(_, _))))
            .or_else(|| {
                focused.filter(|&i| {
                    matches!(panel.get(i).map(|e| e.style), Some(Style::History(_, _)))
                })
            });
        let rect = active
            .and_then(|i| panel.get(i))
            .map(|e| (e.rect[1], e.rect[3]));
        self.history_hover.track(rect, now, reduced);
        let down = active.is_some() && pressed == active;
        self.history_hover
            .press(down, now, if reduced { 0. } else { 120. });
    }
}

impl Model {
    pub fn sync_chat_motion(&mut self, now: f64) {
        let panel = &self.panel;
        let hovered = self
            .hover
            .filter(|&i| panel.get(i).is_some_and(Entry::focusable));
        let pressed = self
            .chat_press
            .as_ref()
            .map(|(i, _)| *i)
            .filter(|&i| hovered == Some(i));
        let focused = (self.index != usize::MAX)
            .then_some(self.index)
            .filter(|&i| panel.get(i).is_some_and(Entry::focusable));
        let state = (hovered, pressed, focused);
        let clock = (now, self.reduced);
        self.chat_motion.sync_nav(panel, state, clock);
        self.chat_motion.sync_chips(panel, state, clock);
        self.chat_motion.sync_history(panel, state, clock);
        let stop_idx = panel.iter().position(|e| e.style == Style::Stop);
        let stop_state = (
            stop_idx.is_some() && hovered == stop_idx,
            stop_idx.is_some() && pressed == stop_idx,
        );
        self.chat_motion.stop.update(stop_state, now, self.reduced);
        let generic = |i: Option<usize>| {
            i.filter(|&k| panel.get(k).is_some_and(|e| is_generic_button(e.style)))
        };
        self.chat_motion
            .buttons
            .update((generic(hovered), generic(pressed)), now, self.reduced);
    }

    pub fn update_agent(&mut self, request: Option<u64>, now: f64) {
        let Some(request) = request else {
            self.agent = None;
            return;
        };
        if self
            .agent
            .as_ref()
            .is_some_and(|agent| agent.request != request)
        {
            self.agent = None;
        }
        let agent = self.agent.get_or_insert_with(|| Agent::new(request, now));
        if self.reduced {
            agent.started = now;
            agent.changed = now;
            agent.previous = None;
        } else if now - agent.changed >= 4000. {
            agent.previous = Some(agent.current);
            agent.current = agent.sequence.next_state();
            agent.changed = now;
        } else if now - agent.changed >= 480. {
            agent.previous = None;
        }
    }

    pub fn sync_chat_edges(&mut self, now: f64) {
        let in_history = self
            .panel
            .iter()
            .any(|e| matches!(e.style, Style::History(_, _)));
        let max = self.max_chat_scroll();
        let show_top = !in_history && max > 0 && self.scroll > 1;
        let show_bottom = !in_history && max > 0 && max.saturating_sub(self.scroll) > 1;
        let dur = if self.reduced { 0. } else { 200. };
        self.chat_motion.top_edge.set(f64::from(show_top), now, dur);
        self.chat_motion
            .bottom_edge
            .set(f64::from(show_bottom), now, dur);
    }

    pub fn chat_tab_stops(&self) -> Vec<usize> {
        let mut stops = Vec::new();
        let mut message = None;
        for (i, row) in self.panel.iter().enumerate() {
            if row.focusable() {
                stops.push(i);
            } else if row.selectable() && row.style != Style::User && row.msg_index != message {
                message = row.msg_index;
                stops.push(i);
            }
        }
        stops.sort_by_key(|&i| matches!(self.panel[i].style, Style::Refresh(_) | Style::Stop));
        stops.push(usize::MAX);
        stops
    }

    pub fn reveal_chat_row(&mut self, index: usize) {
        if let Some(entry) = self.panel.get(index)
            && !entry.fixed()
        {
            let [_, y, _, h] = entry.rect;
            self.scroll = self
                .scroll
                .min(pixel_bound(y - self.transcript_top()) as usize)
                .max(pixel_bound(y + h - self.transcript_bottom()) as usize)
                .min(self.max_chat_scroll());
        }
    }

    pub fn transcript_top(&self) -> f64 {
        self.chat_top.unwrap_or(132.)
    }

    pub fn transcript_bottom(&self) -> f64 {
        self.chat_bottom.unwrap_or(486.)
    }
}

fn shimmer_alpha(u: f64, sweep: f64) -> f64 {
    const BASE: f64 = 210. / 255.;
    let g = u - sweep;
    if g <= 0.15 || g >= 0.85 {
        BASE
    } else if g < 0.5 {
        mix(BASE, 1., (g - 0.15) / 0.35)
    } else {
        mix(1., BASE, (g - 0.5) / 0.35)
    }
}

fn draw_shimmer_label(
    surface: &mut Canvas<'_>,
    text: &str,
    (x, cy, width): (f64, f64, f64),
    (size, elapsed, reduced): (f32, f64, bool),
) -> Result<()> {
    if reduced {
        return surface.left(text, (x, cy, width), (size, SECONDARY));
    }
    let mut label = surface.font.private_label(text, size)?;
    let span = layout_count(label.width).max(1.);
    let sweep = -1. + 2. * ((elapsed.max(0.) % 1600.) / 1600.);
    for row in label.alpha.chunks_exact_mut(label.width.max(1)) {
        for (col, sample) in row.iter_mut().enumerate() {
            if *sample > 0 {
                let factor = shimmer_alpha(layout_count(col) / span, sweep);
                *sample = crate::render::byte(f64::from(*sample) * factor);
            }
        }
    }
    let scale = surface.target.scale;
    let clip = surface.target.clip;
    surface.target.clip.right = clip.right.min(pixel_bound(
        ((surface.target.origin.0 + x + width) * scale).round(),
    ));
    let res = surface.target.draw_label(
        &label,
        (x + label.advance / (2. * scale), cy),
        [245, 247, 250],
    );
    surface.target.clip = clip;
    res
}

fn paint_dot(surface: &mut Canvas<'_>, dot: &OrbDot, (x, y): (f64, f64), defocus: f64) {
    let opacity = surface.target.opacity;
    let gray = ((1. - dot.ink).clamp(0., 1.) * 31.).round_ties_even();
    let color = [crate::render::byte((gray * 255. / 31.).round_ties_even()); 3];
    let mut paint = |radius: f64, alpha: f64| {
        let level = (dot.alpha * alpha * 15.).round_ties_even() / 15.;
        if level > 0. {
            surface.target.opacity = opacity * level;
            surface.fill(
                [
                    x + dot.x - radius,
                    y + dot.y - radius,
                    2. * radius,
                    2. * radius,
                ],
                radius,
                color,
            );
        }
    };
    if defocus > 0.05 {
        paint(dot.radius * (1. + defocus * 1.45), defocus * 0.32);
    }
    paint(
        dot.radius * (1. + defocus * 0.65),
        1. / (1. + defocus * 1.15),
    );

    surface.target.opacity = opacity;
}

fn agent_layer(
    surface: &mut Canvas<'_>,
    (loc, [x, y, width, size]): (&LocaleService, [f64; 4]),
    (state, reduced): (AgentOrbState, bool),
    (seconds, opacity, shift): (f64, f64, f64),
) -> Result<()> {
    if opacity <= 0. {
        return Ok(());
    }
    let (kind, key) = match state {
        AgentOrbState::Searching => (OrbFrameKind::Searching, "spotlight.ai.agent.searching"),
        AgentOrbState::Shaping => (OrbFrameKind::Shaping, "spotlight.ai.agent.shaping"),
        AgentOrbState::Listening => (OrbFrameKind::Listening, "spotlight.ai.agent.listening"),
        AgentOrbState::Solving => (OrbFrameKind::AgentSolving, "spotlight.ai.agent.solving"),
    };
    let y = y + shift;
    let defocus = 1. - opacity;
    let original = surface.target.opacity;
    surface.target.opacity = original * opacity;
    let mut dots = [OrbDot::default(); ORB_DOT_CAPACITY];
    let count = orb_write_frame(kind, size, seconds, &mut dots)?;
    for dot in &dots[..count] {
        paint_dot(surface, dot, (x, y), defocus);
    }
    let (gap, font_size) = if size > 24. { (8., 12.) } else { (7., 11.) };
    draw_shimmer_label(
        surface,
        &loc.get(key),
        (x + size + gap, y + size * 0.5, width - size - gap),
        (font_size, seconds * 1000., reduced),
    )?;
    surface.target.opacity = original;
    Ok(())
}

impl Agent {
    fn new(request: u64, now: f64) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            .cast_signed();
        let mut sequence = OrbSequence::with_dotnet_seed(seed);
        Self {
            request,
            current: sequence.next_state(),
            sequence,
            previous: None,
            started: now,
            changed: now,
        }
    }

    fn draw(
        &self,
        surface: &mut Canvas<'_>,
        frame: &ChatFrame<'_>,
        mut rect: [f64; 4],
    ) -> Result<()> {
        let now = frame.now;
        let reduced = frame.model.reduced;
        let elapsed = if reduced { 0. } else { now - self.started };
        let original = surface.target.opacity;
        if !reduced && rect[3] > 24. {
            let arrival = spline(progress(elapsed, 220.), (0.23, 1.), (0.32, 1.));
            surface.target.opacity *= 0.65 + 0.35 * arrival;
            rect[1] += 6. * (1. - arrival);
        }
        let seconds = elapsed / 1000.;
        let mut alpha = 1.;
        if let Some(previous) = self.previous {
            alpha = orb_agent_transition_ease(progress(now - self.changed, 480.));
            agent_layer(
                surface,
                (frame.loc, rect),
                (previous, reduced),
                (seconds, 1. - alpha, -8. * alpha),
            )?;
        }
        agent_layer(
            surface,
            (frame.loc, rect),
            (self.current, reduced),
            (seconds, alpha, 8. * (1. - alpha)),
        )?;
        surface.target.opacity = original;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style {
    Tool(&'static str),
    Copy(bool),
    Provider,
    Prompt,
    Paging(bool),
    Heading,
    Metadata,
    Hint,
    History(Option<AiProvider>, bool),
    Delete,
    Bubble,
    User,
    Identity,
    MessageCopy(usize),
    Assistant,
    RichHeading(f32),
    CodeBox,
    CodeLine,
    QuoteBar,
    Rule,
    TableCell(bool, u8),
    Status,
    Thinking,
    Composing,
    Footer,
    Error,
    Quota(u8),
    Refresh(bool),
    Stop,
}

pub struct Entry {
    pub style: Style,
    pub label: String,
    pub rect: [f64; 4],
    pub msg_index: Option<usize>,
    pub runs: Vec<RichRun>,
}

impl Entry {
    pub fn simple(style: Style, label: String, rect: [f64; 4]) -> Self {
        Self {
            style,
            label,
            rect,
            msg_index: None,
            runs: Vec::new(),
        }
    }
    pub fn focusable(&self) -> bool {
        !matches!(
            self.style,
            Style::Heading
                | Style::Metadata
                | Style::Hint
                | Style::Status
                | Style::Thinking
                | Style::Composing
                | Style::Footer
                | Style::Error
                | Style::Quota(_)
                | Style::Refresh(false)
                | Style::Copy(false)
                | Style::Paging(false)
                | Style::User
                | Style::Assistant
                | Style::RichHeading(_)
                | Style::CodeBox
                | Style::CodeLine
                | Style::QuoteBar
                | Style::Rule
                | Style::TableCell(_, _)
                | Style::Bubble
                | Style::Identity
        )
    }
    pub fn fixed(&self) -> bool {
        matches!(
            self.style,
            Style::Tool(_)
                | Style::Copy(_)
                | Style::Paging(_)
                | Style::Metadata
                | Style::Provider
                | Style::Footer
                | Style::Error
                | Style::Quota(_)
                | Style::Refresh(_)
                | Style::Composing
                | Style::Stop
        )
    }
    pub fn selectable(&self) -> bool {
        !self.label.is_empty()
            && matches!(
                self.style,
                Style::User
                    | Style::Assistant
                    | Style::RichHeading(_)
                    | Style::CodeLine
                    | Style::TableCell(_, _)
            )
    }
    pub fn position(&self, scroll: usize) -> [f64; 4] {
        let [x, y, w, h] = self.rect;
        [
            x,
            if self.fixed() {
                y
            } else {
                y - layout_count(scroll)
            },
            w,
            h,
        ]
    }
}

pub fn hit(model: &Model, x: f64, y: f64) -> Option<usize> {
    let top_clip = model.transcript_top();
    model.panel.iter().position(|entry| {
        let [left, top, w, h] = entry.position(model.scroll);
        entry.focusable()
            && (entry.fixed() || (top_clip..model.transcript_bottom()).contains(&y))
            && (left..left + w).contains(&x)
            && (top..top + h).contains(&y)
    })
}

fn entry_text_metrics(style: Style) -> (f32, f64) {
    match style {
        Style::User => (13.5, 16.),
        Style::RichHeading(sz) => (sz, 0.),
        Style::CodeLine => (12.5, 0.),
        Style::TableCell(_, _) => (12.5, 6.),
        _ => (13.5, 0.),
    }
}

fn cluster_x(clusters: &[(usize, f64)], col: usize) -> f64 {
    if col == 0 {
        0.
    } else {
        clusters
            .iter()
            .find(|(u, _)| *u >= col)
            .or_else(|| clusters.last())
            .map_or(0., |(_, x)| *x)
    }
}

fn transcript_message_rows(model: &Model) -> Option<(Vec<usize>, TranscriptPos, TranscriptPos)> {
    let row = model
        .panel
        .get(model.index)
        .filter(|row| row.selectable())?;
    let rows: Vec<_> = model
        .panel
        .iter()
        .enumerate()
        .filter_map(|(i, e)| (e.msg_index == row.msg_index && e.selectable()).then_some(i))
        .collect();
    let (&first_entry, &last_index) = (rows.first()?, rows.last()?);
    let first = TranscriptPos {
        entry: first_entry,
        col: 0,
    };
    let last = TranscriptPos {
        entry: last_index,
        col: model.panel[last_index].label.encode_utf16().count(),
    };
    Some((rows, first, last))
}

fn transcript_shortcut(
    model: &Model,
    (first, last): (TranscriptPos, TranscriptPos),
    (key, ctrl, shift): (u16, bool, bool),
) -> Option<TranscriptSel> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_LEFT, VK_RIGHT};
    if key == VK_A && ctrl {
        return Some(TranscriptSel {
            anchor: first,
            caret: last,
        });
    }
    if matches!(key, VK_LEFT | VK_RIGHT)
        && !shift
        && !ctrl
        && let Some(existing) = model.transcript_sel.filter(|s| !s.is_empty())
    {
        let (start, end) = existing.ordered();
        let mut caret = if key == VK_LEFT { start } else { end };
        if let Some(entry) = model.panel.get(caret.entry) {
            caret.col = clamp_utf16_col(&entry.label, caret.col);
        }
        return Some(TranscriptSel {
            anchor: caret,
            caret,
        });
    }
    None
}

fn transcript_col_step(
    current: &Entry,
    font: &mut Font,
    (col, length): (usize, usize),
    (backwards, ctrl): (bool, bool),
) -> Result<usize> {
    let line = &current.label;
    if ctrl {
        return Ok(if backwards {
            super::win32::prev_word_start_utf16(line, col)
        } else {
            let byte = utf8_byte_at_utf16(line, col);
            line[..crate::text::word_right(line, byte)]
                .encode_utf16()
                .count()
        });
    }
    let clusters = font.clusters(line, entry_text_metrics(current.style).0)?;
    Ok(if backwards {
        clusters
            .iter()
            .rev()
            .find(|(n, _)| *n < col)
            .map_or(0, |p| p.0)
    } else {
        clusters
            .iter()
            .find(|(n, _)| *n > col)
            .map_or(length, |p| p.0)
    })
}

fn transcript_step_horizontal(
    model: &Model,
    font: &mut Font,
    (rows, index): (&[usize], usize),
    (mut caret, backwards, ctrl): (TranscriptPos, bool, bool),
) -> Result<TranscriptPos> {
    let current = &model.panel[caret.entry];
    let length = current.label.encode_utf16().count();
    if backwards && caret.col == 0 {
        if index > 0 {
            caret.entry = rows[index - 1];
            caret.col = model.panel[caret.entry].label.encode_utf16().count();
        }
        return Ok(caret);
    }
    if !backwards && caret.col >= length {
        if let Some(&next) = rows.get(index + 1) {
            caret = TranscriptPos {
                entry: next,
                col: 0,
            };
        }
        return Ok(caret);
    }
    caret.col = transcript_col_step(current, font, (caret.col, length), (backwards, ctrl))?;
    Ok(caret)
}

fn transcript_step_vertical(
    model: &Model,
    font: &mut Font,
    (rows, index): (&[usize], usize),
    (mut caret, backwards, paged): (TranscriptPos, bool, bool),
) -> Result<TranscriptPos> {
    let current = &model.panel[caret.entry];
    let distance = if paged {
        ((model.transcript_bottom() - model.transcript_top()) / current.rect[3].max(1.))
            .floor()
            .max(1.)
    } else {
        1.
    };
    let step = pixel_bound(distance) as usize;
    let target = if backwards {
        index.saturating_sub(step)
    } else {
        (index + step).min(rows.len() - 1)
    };
    let (size, inset) = entry_text_metrics(current.style);
    let offset = if caret.col == 0 {
        0.
    } else {
        let clusters = font.clusters(&current.label, size)?;
        cluster_x(&clusters, caret.col)
    };
    let x = current.rect[0] + inset + offset;
    caret.entry = rows[target];
    caret.col = transcript_column(&model.panel[caret.entry], font, x)?;
    Ok(caret)
}

fn transcript_dispatch_key(
    model: &Model,
    font: &mut Font,
    (rows, first, last): (&[usize], TranscriptPos, TranscriptPos),
    (caret, key, ctrl): (TranscriptPos, u16, bool),
) -> Result<Option<TranscriptPos>> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
    };
    let index = rows.partition_point(|i| *i < caret.entry);
    let backwards = matches!(key, VK_LEFT | VK_UP | VK_PRIOR);
    let next = match key {
        VK_HOME if ctrl => first,
        VK_END if ctrl => last,
        VK_HOME => TranscriptPos { col: 0, ..caret },
        VK_END => TranscriptPos {
            col: model.panel[caret.entry].label.encode_utf16().count(),
            ..caret
        },
        VK_LEFT | VK_RIGHT => {
            transcript_step_horizontal(model, font, (rows, index), (caret, backwards, ctrl))?
        }
        VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT => transcript_step_vertical(
            model,
            font,
            (rows, index),
            (caret, backwards, matches!(key, VK_PRIOR | VK_NEXT)),
        )?,
        _ => return Ok(None),
    };
    Ok(Some(next))
}

pub fn transcript_step(
    model: &Model,
    font: &mut Font,
    (key, ctrl, shift): (u16, bool, bool),
) -> Result<Option<TranscriptSel>> {
    let Some((rows, first, last)) = transcript_message_rows(model) else {
        return Ok(None);
    };
    if let Some(sel) = transcript_shortcut(model, (first, last), (key, ctrl, shift)) {
        return Ok(Some(sel));
    }
    let sel = model
        .transcript_sel
        .filter(|sel| rows.contains(&sel.caret.entry))
        .unwrap_or(TranscriptSel {
            anchor: first,
            caret: first,
        });
    let caret = TranscriptPos {
        entry: sel.caret.entry,
        col: clamp_utf16_col(&model.panel[sel.caret.entry].label, sel.caret.col),
    };
    let Some(next) =
        transcript_dispatch_key(model, font, (&rows, first, last), (caret, key, ctrl))?
    else {
        return Ok(None);
    };
    Ok(Some(TranscriptSel {
        anchor: if shift { sel.anchor } else { next },
        caret: next,
    }))
}

fn transcript_column(entry: &Entry, font: &mut Font, x: f64) -> Result<usize> {
    let (size, inset) = entry_text_metrics(entry.style);
    let rel_x = (x - entry.rect[0] - inset).max(0.);
    let mut prev = 0.;
    let mut col = 0;
    for (units, end) in font.clusters(&entry.label, size)? {
        if f64::midpoint(prev, end) > rel_x {
            break;
        }
        prev = end;
        col = units;
    }
    Ok(clamp_utf16_col(&entry.label, col))
}

fn find_transcript_entry(model: &Model, x: f64, y: f64) -> Option<(usize, [f64; 4])> {
    let mut best: Option<(f64, usize, [f64; 4])> = None;
    for (idx, entry) in model.panel.iter().enumerate() {
        if !entry.selectable() {
            continue;
        }
        let rect = entry.position(model.scroll);
        if (rect[1]..rect[1] + rect[3]).contains(&y) {
            let dist = if x < rect[0] {
                rect[0] - x
            } else if x > rect[0] + rect[2] {
                x - (rect[0] + rect[2])
            } else {
                0.
            };
            if best.is_none_or(|(b, _, _)| dist < b) {
                best = Some((dist, idx, rect));
            }
        }
    }
    best.map(|(_, idx, rect)| (idx, rect))
}

pub fn hit_transcript(model: &Model, font: &mut Font, (x, y): (f64, f64)) -> Option<TranscriptPos> {
    if !(model.transcript_top()..model.transcript_bottom()).contains(&y) {
        return None;
    }
    let (entry, _) = find_transcript_entry(model, x, y)?;
    let col = transcript_column(&model.panel[entry], font, x).ok()?;
    Some(TranscriptPos { entry, col })
}

pub fn extract_selection(model: &Model) -> Option<String> {
    let sel = model.transcript_sel?;
    if sel.is_empty() {
        return None;
    }
    let (start, end) = sel.ordered();
    let mut parts = Vec::new();
    for (idx, entry) in model
        .panel
        .iter()
        .enumerate()
        .take(end.entry + 1)
        .skip(start.entry)
    {
        if !entry.selectable() {
            continue;
        }
        let lo = if idx == start.entry {
            utf8_byte_at_utf16(&entry.label, start.col)
        } else {
            0
        };
        let hi = if idx == end.entry {
            utf8_byte_at_utf16(&entry.label, end.col)
        } else {
            entry.label.len()
        };
        if hi > lo {
            parts.push(&entry.label[lo..hi]);
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn draw_background(
    surface: &mut Canvas<'_>,
    (rect, button): ([f64; 4], crate::motion::ButtonTransform),
    style: Style,
    (focused, glass): (bool, bool),
) {
    use Style::{History, Paging, Prompt};
    let [x, y, width, height] = rect;
    if glass && focused {
        surface.glass_control(rect, button.radius(9.), (FOCUS, SECONDARY));
    } else if glass && style == Prompt {
        surface.glass_control(rect, button.radius(8.), (SURFACE, [0x45, 0x49, 0x52]));
    } else if focused {
        surface.fill(rect, button.radius(9.), SECONDARY);
        surface.fill(
            [x + 1., y + 1., width - 2., height - 2.],
            button.radius(9.) - 1.,
            FOCUS,
        );
    } else if style == Prompt {
        surface.fill(rect, button.radius(8.), [0x45, 0x49, 0x52]);
        surface.fill(
            [x + 1., y + 1., width - 2., height - 2.],
            button.radius(8.) - 1.,
            SURFACE,
        );
    } else if matches!(style, History(_, _) | Paging(_)) {
        let old = surface.target.opacity;
        if style == Paging(false) {
            surface.target.opacity *= 0.45;
        }
        surface.control_fill(rect, button.radius(10.), (SURFACE, glass));
        surface.target.opacity = old;
    }
}

fn shear_italic(label: &mut crate::text::Label) {
    let width = label.width;
    let height = label.alpha.len().checked_div(width).unwrap_or(0);
    if width == 0 || height <= 1 {
        return;
    }
    let mut dst = vec![0u8; label.alpha.len()];
    for row in 0..height {
        let shift =
            (f64::from(u32::try_from(height - 1 - row).unwrap_or(0)) * 0.16).round_ties_even();
        let shift = usize::try_from(vnotch_core::platform::round_to_i32_ties_even(shift).max(0))
            .unwrap_or(0);
        for col in 0..width {
            let dest_col = col + shift;
            if dest_col < width {
                dst[row * width + dest_col] = label.alpha[row * width + col];
            }
        }
    }
    label.alpha = dst;
}

fn selection_range(sel: TranscriptSel, index: usize, u16_len: usize) -> Option<(usize, usize)> {
    if sel.is_empty() {
        return None;
    }
    let (start, end) = sel.ordered();
    if index < start.entry || index > end.entry {
        return None;
    }
    let lo = if index == start.entry {
        start.col.min(u16_len)
    } else {
        0
    };
    let hi = if index == end.entry {
        end.col.min(u16_len)
    } else {
        u16_len
    };
    (hi > lo).then_some((lo, hi))
}

fn clamped_selection_range(
    entry: &Entry,
    index: usize,
    sel: TranscriptSel,
) -> Option<(usize, usize)> {
    if !entry.selectable() {
        return None;
    }
    let (lo, hi) = selection_range(sel, index, entry.label.encode_utf16().count())?;
    let (lo, hi) = (
        clamp_utf16_col(&entry.label, lo),
        clamp_utf16_col(&entry.label, hi),
    );
    (hi > lo).then_some((lo, hi))
}

fn draw_selection_bg(
    surface: &mut Canvas<'_>,
    entry: &Entry,
    rect: [f64; 4],
    (index, sel): (usize, TranscriptSel),
) -> Result<()> {
    let Some((lo, hi)) = clamped_selection_range(entry, index, sel) else {
        return Ok(());
    };
    let (size, inset) = entry_text_metrics(entry.style);
    let clusters = surface.font.clusters(&entry.label, size)?;
    let (x0, x1) = (cluster_x(&clusters, lo), cluster_x(&clusters, hi));
    let old = surface.target.opacity;
    surface.target.opacity *= 0.72;
    surface.fill(
        [
            rect[0] + inset + x0,
            rect[1] + 1.,
            (x1 - x0).max(3.),
            rect[3] - 2.,
        ],
        3.,
        [89, 89, 89],
    );
    surface.target.opacity = old;
    Ok(())
}

fn reveal_alpha(motion: &ChatMotion, msg: Option<usize>, ch_idx: usize, now: f64) -> f64 {
    if msg.is_none() || motion.reveal_msg != msg || motion.reveal_fade_ms <= 0. {
        return 1.;
    }
    for &(start, end, ts) in motion.reveal_stamps.iter().rev() {
        if ch_idx >= start && ch_idx < end {
            return progress(now - ts, motion.reveal_fade_ms);
        }
    }
    1.
}

const CHAT_LABEL_CACHE_CAP: usize = 256;

type LabelBucketKey = (u32, u64, bool);

#[derive(Default)]
struct ChatLabelCache {
    buckets: HashMap<LabelBucketKey, HashMap<String, (u64, crate::text::Label)>>,
    count: usize,
    clock: u64,
}

impl ChatLabelCache {
    fn clear(&mut self) {
        for (_, mut bucket) in self.buckets.drain() {
            for (mut text, (_, mut label)) in bucket.drain() {
                text.zeroize();
                label.alpha.zeroize();
            }
        }
        self.count = 0;
        self.clock = 0;
    }

    fn evict_oldest(&mut self) {
        let oldest = self
            .buckets
            .iter()
            .flat_map(|(&bucket_key, bucket)| {
                bucket
                    .iter()
                    .map(move |(text, &(stamp, _))| (bucket_key, text.as_str(), stamp))
            })
            .min_by_key(|&(_, _, stamp)| stamp)
            .map(|(bucket_key, text, _)| (bucket_key, text.to_owned()));
        if let Some((bucket_key, mut key)) = oldest {
            if let Some(bucket) = self.buckets.get_mut(&bucket_key) {
                if let Some((mut removed_key, (_, mut label))) = bucket.remove_entry(&key) {
                    removed_key.zeroize();
                    label.alpha.zeroize();
                    self.count = self.count.saturating_sub(1);
                }
                if bucket.is_empty() {
                    self.buckets.remove(&bucket_key);
                }
            }
            key.zeroize();
        }
    }
    fn get_or_insert(
        &mut self,
        font: &mut Font,
        text: &str,
        (size, scale, italic): (f32, f64, bool),
    ) -> Result<&crate::text::Label> {
        let bucket_key = (size.to_bits(), scale.to_bits(), italic);
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        let hit = self
            .buckets
            .get_mut(&bucket_key)
            .and_then(|bucket| bucket.get_mut(text))
            .map(|(used, _)| *used = stamp)
            .is_some();
        if !hit {
            let mut label = font.private_label(text, size)?;
            if italic {
                shear_italic(&mut label);
            }
            if self.count >= CHAT_LABEL_CACHE_CAP {
                self.evict_oldest();
            }
            self.buckets
                .entry(bucket_key)
                .or_default()
                .insert(text.to_owned(), (stamp, label));
            self.count += 1;
        }
        self.buckets
            .get(&bucket_key)
            .and_then(|bucket| bucket.get(text))
            .map(|(_, label)| label)
            .ok_or_else(|| "missing cached chat label".into())
    }
}

impl Drop for ChatLabelCache {
    fn drop(&mut self) {
        self.clear();
    }
}

thread_local! {
    static CHAT_LABEL_CACHE: RefCell<ChatLabelCache> = RefCell::new(ChatLabelCache::default());
}

pub(super) fn clear_label_cache() {
    CHAT_LABEL_CACHE.with(|cell| cell.borrow_mut().clear());
}

fn with_cached_label(
    font: &mut Font,
    text: &str,
    spec: (f32, f64, bool),
    draw: impl FnOnce(&crate::text::Label) -> Result<()>,
) -> Result<()> {
    CHAT_LABEL_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let label = cache.get_or_insert(font, text, spec)?;
        draw(label)
    })
}

fn draw_single_run(
    surface: &mut Canvas<'_>,
    run: &RichRun,
    (x, cy, base): (f64, f64, Color),
    alpha: f64,
) -> Result<()> {
    if alpha <= 0.001 || run.text.is_empty() {
        return Ok(());
    }
    let scale = surface.target.scale;
    let old = surface.target.opacity;
    surface.target.opacity = old * alpha;
    if run.flags & RUN_CODE != 0 {
        surface.fill([x - 2., cy - 9.5, run.width + 4., 19.], 4., SURFACE);
    }
    let color = if run.flags & RUN_QUOTE != 0 {
        SECONDARY
    } else {
        base
    };
    with_cached_label(
        surface.font,
        &run.text,
        (run.size, scale, run.flags & RUN_ITALIC != 0),
        |label| {
            surface
                .target
                .draw_label(label, (x + label.advance / (2. * scale), cy), color)
        },
    )?;
    if run.flags & RUN_STRIKE != 0 {
        surface.fill([x, cy, run.width, 1.], 0., color);
    }
    surface.target.opacity = old;
    Ok(())
}

fn draw_rich_entry(
    surface: &mut Canvas<'_>,
    entry: &Entry,
    [x, y, width, height]: [f64; 4],
    (motion, now): (&ChatMotion, f64),
) -> Result<()> {
    let scale = surface.target.scale;
    let clip = surface.target.clip;
    let cy = y + height * 0.5;
    surface.target.clip.left = clip.left.max(pixel_bound(
        ((surface.target.origin.0 + x - 4.) * scale).round(),
    ));
    surface.target.clip.right = clip.right.min(pixel_bound(
        ((surface.target.origin.0 + x + width + 4.) * scale).round(),
    ));
    let res = (|| -> Result<()> {
        for run in &entry.runs {
            let alpha = reveal_alpha(motion, entry.msg_index, run.char_start, now);
            draw_single_run(surface, run, (x + run.x_offset, cy, PRIMARY), alpha)?;
        }
        Ok(())
    })();
    surface.target.clip = clip;
    res
}

fn digit_glyph(floor: i32, step: i32, radix: i32) -> [u8; 1] {
    let d = (floor + step).rem_euclid(radix.max(10));
    [b'0' + u8::try_from(d).unwrap_or(0)]
}

fn draw_digit_reel(
    surface: &mut Canvas<'_>,
    reel: &DigitReel,
    (x, cy, line_h): (f64, f64, f64),
    (p, size, color): (f64, f32, Color),
) -> Result<()> {
    let rx = x + mix(reel.from_x, reel.to_x, p);
    let alpha = mix(reel.from_alpha, 1., p);
    if alpha <= 0.001 {
        return Ok(());
    }
    let old = surface.target.opacity;
    let scale = surface.target.scale;
    surface.target.opacity = old * alpha;
    if reel.digit < 0 {
        let mut buf = [0u8; 4];
        let lbl = surface
            .font
            .private_label(reel.ch.encode_utf8(&mut buf), size)?;
        surface
            .target
            .draw_label(&lbl, (rx + lbl.advance / (2. * scale), cy), color)?;
    } else {
        let val = mix(reel.from, reel.to, p);
        let floor = val.floor();
        let frac = val - floor;
        let base = vnotch_core::platform::round_to_i32_ties_even(floor);
        let radix = i32::from(reel.radix).max(10);
        for (step, dy) in [(0, -frac * line_h), (1, (1. - frac) * line_h)] {
            let buf = digit_glyph(base, step, radix);
            let txt = std::str::from_utf8(&buf).unwrap_or("0");
            let lbl = surface.font.private_label(txt, size)?;
            surface
                .target
                .draw_label(&lbl, (rx + lbl.advance / (2. * scale), cy + dy), color)?;
        }
    }
    surface.target.opacity = old;
    Ok(())
}

fn draw_number_flow(
    surface: &mut Canvas<'_>,
    slot: &NumberFlowSlot,
    (x, cy, width): (f64, f64, f64),
    (text, size, color, now): (&str, f32, Color, f64),
) -> Result<bool> {
    if !slot.moving(now) || slot.text != text {
        return Ok(false);
    }
    let p = spline(progress(now - slot.started, 500.), (0.22, 1.), (0.36, 1.));
    let line_h = f64::from(size) * 1.35;
    let scale = surface.target.scale;
    let clip = surface.target.clip;
    surface.target.clip.left = clip
        .left
        .max(pixel_bound(((surface.target.origin.0 + x) * scale).round()));
    surface.target.clip.right = clip.right.min(pixel_bound(
        ((surface.target.origin.0 + x + width) * scale).round(),
    ));
    surface.target.clip.top = clip.top.max(pixel_bound(
        ((surface.target.origin.1 + cy - line_h * 0.5) * scale).round(),
    ));
    surface.target.clip.bottom = clip.bottom.min(pixel_bound(
        ((surface.target.origin.1 + cy + line_h * 0.5) * scale).round(),
    ));
    let mut res = Ok(());
    for reel in &slot.reels {
        if let Err(err) = draw_digit_reel(surface, reel, (x, cy, line_h), (p, size, color)) {
            res = Err(err);
            break;
        }
    }
    surface.target.clip = clip;
    res.map(|()| true)
}

fn draw_table_cell_frame(surface: &mut Canvas<'_>, [x, y, width, height]: [f64; 4], header: bool) {
    let old = surface.target.opacity;
    if header {
        surface.target.opacity = old * (18. / 255.);
        surface.fill([x, y, width, height], 0., [255; 3]);
    }
    surface.target.opacity = old * (50. / 255.);
    surface.fill([x, y, width, 1.], 0., [255; 3]);
    surface.fill([x, y + height - 1., width, 1.], 0., [255; 3]);
    surface.fill([x, y, 1., height], 0., [255; 3]);
    surface.fill([x + width - 1., y, 1., height], 0., [255; 3]);
    surface.target.opacity = old;
}

fn draw_table_cell(
    surface: &mut Canvas<'_>,
    entry: &Entry,
    rect @ [x, y, width, height]: [f64; 4],
    (header, align): (bool, u8),
) -> Result<()> {
    draw_table_cell_frame(surface, rect, header);
    if entry.label.is_empty() {
        return Ok(());
    }
    let scale = surface.target.scale;
    let clip = surface.target.clip;
    surface.target.clip.left = clip.left.max(pixel_bound(
        ((surface.target.origin.0 + x + 3.) * scale).round(),
    ));
    surface.target.clip.right = clip.right.min(pixel_bound(
        ((surface.target.origin.0 + x + width - 3.) * scale).round(),
    ));
    let res = with_cached_label(surface.font, &entry.label, (12.5, scale, false), |label| {
        let adv = label.advance / scale;
        let cx = match align {
            2 => x + width * 0.5,
            3 => (x + width - 6. - adv * 0.5).max(x + 6. + adv * 0.5),
            _ => x + 6. + adv * 0.5,
        };
        surface
            .target
            .draw_label(label, (cx, y + height * 0.5), PRIMARY)
    });
    surface.target.clip = clip;
    res
}

fn text_style(style: Style) -> (f32, Color, f64) {
    use Style::{Heading, Hint, Paging, Prompt, RichHeading, Status};
    match style {
        Style::User => (13.5, PRIMARY, 16.),
        Style::Assistant => (13.5, PRIMARY, 0.),
        RichHeading(sz) => (sz, PRIMARY, 0.),
        Style::CodeLine => (12.5, PRIMARY, 0.),
        Heading => (16., PRIMARY, 0.),
        Hint => (12.5, SECONDARY, 0.),
        Status | Style::Footer | Style::Metadata => (11., SECONDARY, 0.),
        Style::Error => (11., [0xff, 0x5c, 0x64], 6.),
        Prompt | Paging(_) => (12., PRIMARY, 13.),
        _ => (14., PRIMARY, 12.),
    }
}

fn draw_text(
    surface: &mut Canvas<'_>,
    entry: &Entry,
    [x, y, width, height]: [f64; 4],
) -> Result<()> {
    if entry.label.is_empty() {
        return Ok(());
    }
    let scale = surface.target.scale;
    let clip = surface.target.clip;
    let cy = y + height * 0.5;
    let (size, color, inset) = text_style(entry.style);
    let old = surface.target.opacity;
    if entry.style == Style::Paging(false) {
        surface.target.opacity *= 0.45;
    }
    surface.target.clip.left = pixel_bound(((surface.target.origin.0 + x) * scale).round());
    surface.target.clip.right = clip.right.min(pixel_bound(
        ((surface.target.origin.0 + x + width - inset) * scale).round(),
    ));
    let res = with_cached_label(surface.font, &entry.label, (size, scale, false), |label| {
        surface
            .target
            .draw_label(label, (x + inset + label.advance / scale * 0.5, cy), color)
    });
    surface.target.clip = clip;
    surface.target.opacity = old;
    res
}

pub fn brand(
    surface: &mut Canvas<'_>,
    provider: Option<AiProvider>,
    center: (f64, f64),
    size: f64,
) -> Result<()> {
    static ICONS: std::sync::OnceLock<image::GrayImage> = std::sync::OnceLock::new();
    if size <= 0. {
        return Ok(());
    }
    let icons = if let Some(icons) = ICONS.get() {
        icons
    } else {
        let data = crate::bluetooth_view::atlas(include_bytes!("spotlight-brands.png"))?;
        ICONS.get_or_init(|| data)
    };
    let index = match provider {
        Some(AiProvider::OpenAi) => 0,
        Some(AiProvider::Gemini) => 1,
        Some(AiProvider::Claude) => 2,
        Some(AiProvider::DeepSeek) => 3,
        None => 4,
    };
    surface.icon((icons, index), center, (size / 20., 0., [255; 3]));
    Ok(())
}

impl ProviderMenu {
    fn project(&self, [x, y, width, height]: [f64; 4]) -> [f64; 4] {
        let motion = self.motion;
        [
            83.5 + (x - 83.5) * motion.scale_x + motion.x,
            123. + (y - 123.) * motion.scale_y + motion.y,
            width * motion.scale_x,
            height * motion.scale_y,
        ]
    }

    fn bounds(&self) -> [f64; 4] {
        self.project([67., 123., 280., 186.])
    }

    fn row(&self, index: usize) -> [f64; 4] {
        self.project([72., 128. + layout_count(index) * 44., 270., 44.])
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        let [left, top, w, h] = self.bounds();
        (left..left + w).contains(&x) && (top..top + h).contains(&y)
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<AiProvider> {
        self.choices
            .iter()
            .enumerate()
            .find_map(|(index, (provider, model))| {
                let [left, top, width, height] = self.row(index);
                (model.is_some()
                    && (left..left + width).contains(&x)
                    && (top..top + height).contains(&y))
                .then_some(*provider)
            })
    }

    fn draw(&self, surface: &mut Canvas<'_>, frame: &ChatFrame<'_>, accent: Color) -> Result<()> {
        let opacity = surface.target.opacity;
        surface.target.opacity *= self.motion.opacity;
        let mut result = Ok(());
        if self.liquid {
            let saved = surface.target.clip;
            surface.target.clip = crate::tray_view::clip_subrect(&surface.target, self.bounds());
            result = self.draw_items(surface, frame, accent);
            surface.target.clip = saved;
        } else {
            surface.group(self.bounds(), |layer| {
                result = self.draw_items(layer, frame, accent);
            });
        }
        surface.target.opacity = opacity;
        result
    }

    fn draw_items(
        &self,
        surface: &mut Canvas<'_>,
        frame: &ChatFrame<'_>,
        accent: Color,
    ) -> Result<()> {
        let radius =
            crate::motion::ButtonTransform::scaled(self.motion.scale_x.min(self.motion.scale_y))
                .radius(10.);
        if self.liquid {
            crate::glass::inline_menu(&mut surface.target, self.bounds(), 10.)?;
        } else {
            surface.fill(self.bounds(), radius, [0x45, 0x49, 0x52]);
            surface.fill(
                self.project([68., 124., 278., 184.]),
                (radius - 1.).max(0.),
                SURFACE,
            );
            draw_rim(surface, self.bounds(), radius, ([255; 3], 0.35));
        }
        let missing = frame.loc.get("spotlight.ai.providerNotConfigured");
        let highlight = tint(SURFACE, accent, 30. / 255.);
        self.draw_highlight(surface, frame.now, highlight);
        for (index, (provider, model)) in self.choices.iter().enumerate() {
            let transform = self.buttons.transform(provider, 0.98);
            let row = transform.rect(self.row(index));
            let [x, y, width, height] = row;
            let (sx, sy) = (width / 270., height / 44.);
            let selected = frame.model.brand == Some(*provider);
            if selected && self.focus != Some(*provider) {
                surface.control_fill(row, transform.radius(6.), (highlight, self.liquid));
            }
            let opacity = surface.target.opacity;
            if model.is_none() {
                surface.target.opacity *= 0.45;
            }
            let label = |cy| (x + 46. * sx, y + cy * sy, 182. * sx);
            brand(
                surface,
                Some(*provider),
                (x + 23.5 * sx, y + 22. * sy),
                18. * sx,
            )?;
            surface.left(provider.as_str(), label(14.), (12., PRIMARY))?;
            let sub = model.as_deref().unwrap_or(&missing);
            private_line(surface, sub, label(30.), (11., SECONDARY))?;
            if selected {
                Self::check(surface, (x + 248. * sx, y + 22. * sy), sx);
            }
            surface.target.opacity = opacity;
        }
        Ok(())
    }

    fn draw_highlight(&self, surface: &mut Canvas<'_>, now: f64, highlight: Color) {
        let alpha = self.highlight.alpha.value(now);
        if alpha <= 0.001 {
            return;
        }
        let (top, height, radius) = self.highlight.span(now, 6.);
        let rect = self.project([72., top, 270., height]);
        let button = self
            .focus
            .map(|provider| self.buttons.transform(&provider, 0.98))
            .unwrap_or_default();
        let rect = button.rect(rect);
        let radius = button.radius(radius);
        let fill = tint(highlight, PRESSED, 0.45 * self.highlight.pressed.value(now));
        let old = surface.target.opacity;
        surface.target.opacity = old * alpha;
        surface.control_fill(rect, radius, (fill, self.liquid));
        surface.target.opacity = old;
        if !self.liquid {
            draw_rim(surface, rect, radius, ([255; 3], 0.3 * alpha));
        }
    }

    fn check(surface: &mut Canvas<'_>, (x, y): (f64, f64), scale: f64) {
        let unit = (12. - 1.7) / 9. * scale;
        let pts = [
            (x - 4.5 * unit, y + 0.5 * unit),
            (x - 1.5 * unit, y + 3.5 * unit),
            (x + 4.5 * unit, y - 3.5 * unit),
        ];
        draw_polyline(surface, &pts, (1.7 * scale, PRIMARY));
    }
}

fn history_row(
    surface: &mut Canvas<'_>,
    provider: Option<AiProvider>,
    label: &str,
    [x, y, width, height]: [f64; 4],
) -> Result<()> {
    let center = y + height * 0.5;
    brand(surface, provider, (x + 24.5, center), 18.)?;
    let mut lines = label.lines();
    let title = lines.next().unwrap_or_default();
    let subtitle = lines.next_back().unwrap_or_default();
    let offset = (height - 34.) * 0.5;
    let bounds = |cy| (x + 44., cy, width - 56.);
    private_line(surface, title, bounds(center - offset), (13., PRIMARY))?;
    if let Some(preview) = lines.next() {
        private_line(surface, preview, bounds(center), (12., SECONDARY))?;
    }
    private_line(surface, subtitle, bounds(center + offset), (11., SECONDARY))
}

const STOP_RED: Color = [0xef, 0x4b, 0x53];

fn stop_glow(surface: &mut Canvas<'_>, (cx, cy): (f64, f64), scale: f64, glow: f64) {
    let target = &mut surface.target;
    let radius = 24. * scale * target.scale;
    let ox = (target.origin.0 + cx) * target.scale;
    let oy = (target.origin.1 + cy) * target.scale;
    for row in pixel_bound(oy - radius)..pixel_bound((oy + radius).ceil()) {
        for col in pixel_bound(ox - radius)..pixel_bound((ox + radius).ceil()) {
            let d = (f64::from(row) + 0.5 - oy).hypot(f64::from(col) + 0.5 - ox) / radius;
            if d < 1. {
                let falloff = if d < 0.65 {
                    1. - 0.5 * d / 0.65
                } else {
                    (1. - d) * 0.5 / 0.35
                };
                target.blend((col, row), STOP_RED, glow * falloff);
            }
        }
    }
}

fn stop_sample(model: &Model, index: usize, now: f64) -> (f64, f64, f64) {
    let anim = &model.chat_motion.stop;
    let (h, p, s) = (
        anim.hover.value(now),
        anim.press.value(now),
        anim.spring.scale_with_lift(now, 0.97, 0.03),
    );
    if !anim.moving(now) && h <= 0. && p <= 0. && model.hover == Some(index) {
        let down = model.chat_press.as_ref().is_some_and(|(i, _)| *i == index);
        let scale = if model.reduced {
            1.
        } else if down {
            0.97
        } else {
            1.03
        };
        return (
            if down { 0. } else { 1. },
            if down { 1. } else { 0. },
            scale,
        );
    }
    (h, p, s)
}

fn stop_body(
    surface: &mut Canvas<'_>,
    (cx, cy, mut scale): (f64, f64, f64),
    (hover, press, body_scale): (f64, f64, f64),
    focused: bool,
) {
    scale *= body_scale;
    let rect = |half: f64| scale_rect([cx - half, cy - half, half * 2., half * 2.], scale);
    let opacity = surface.target.opacity;
    let color = if focused { [255, 104, 112] } else { STOP_RED };
    surface.fill(rect(18.), 18. * scale, color);
    surface.target.opacity = opacity / 3.;
    surface.fill(rect(18.), 18. * scale, [255; 3]);
    surface.target.opacity = opacity;
    surface.fill(rect(17.), 17. * scale, color);
    if hover > 0.001 {
        surface.target.opacity = opacity * (32. / 255.) * hover;
        surface.fill(rect(18.), 18. * scale, [255; 3]);
    }
    if press > 0.001 {
        surface.target.opacity = opacity * (40. / 255.) * press;
        surface.fill(rect(18.), 18. * scale, [0; 3]);
    }
    surface.target.opacity = opacity;
    surface.fill(
        rect(6.),
        crate::motion::ButtonTransform::scaled(scale).radius(2.5),
        [255; 3],
    );
}

fn stop_button(surface: &mut Canvas<'_>, model: &Model, index: usize, now: f64) {
    let [x, y, width, height] = model.panel[index].rect;
    let (cx, cy) = (x + width * 0.5, y + height * 0.5);
    let elapsed = model.agent.as_ref().map_or(0., |agent| now - agent.started);
    let original = surface.target.opacity;
    let mut scale = 1.;
    let mut glow = 0.22;
    if !model.reduced {
        let reveal = spline(progress(elapsed, 200.), (0.23, 1.), (0.32, 1.));
        scale = 0.95 + 0.05 * reveal;
        surface.target.opacity *= reveal;
        glow = 0.25 - 0.07 * (elapsed * std::f64::consts::PI / 1600.).cos();
    }
    let (dx, dy) = model.chat_motion.stop.spring.offset(now);
    let (cx, cy) = (cx + dx, cy + dy);
    let state = stop_sample(model, index, now);
    stop_glow(surface, (cx, cy), scale * state.2, glow);
    stop_body(surface, (cx, cy, scale), state, index == model.index);
    surface.target.opacity = original;
}

fn draw_stop_exit(surface: &mut Canvas<'_>, rect: [f64; 4], elapsed: f64) {
    let p = spline(progress(elapsed, 160.), (0.23, 1.), (0.32, 1.));
    if p >= 1. {
        return;
    }
    let (cx, cy) = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    let original = surface.target.opacity;
    surface.target.opacity *= 1. - p;
    stop_body(surface, (cx, cy, 1. - 0.05 * p), (0., 0., 1.), false);
    surface.target.opacity = original;
}

fn provider_chevron(surface: &mut Canvas<'_>, (cx, cy): (f64, f64), open: f64, color: Color) {
    let (sin, cos) = (std::f64::consts::PI * open).sin_cos();
    let rot = |(dx, dy): (f64, f64)| (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos);
    let pts = [rot((-3.5, -1.75)), rot((0., 1.75)), rot((3.5, -1.75))];
    draw_polyline(surface, &pts, (1.4, color));
}

fn copy_pop(age: f64) -> f32 {
    let extra = crate::render::byte(39. * (1. - progress(age, 180.)).powi(4));
    13. + f32::from(extra) / 10.
}

fn draw_icon(
    surface: &mut Canvas<'_>,
    icons: &mut Font,
    center: (f64, f64),
    (style, copied, toolbar_age): (Style, Option<(usize, f64)>, Option<f64>),
) -> Result<()> {
    let mut view = surface.with_font(icons);
    match (style, toolbar_age) {
        (Style::MessageCopy(index), _) => {
            let (glyph, size) = copied
                .filter(|(i, _)| *i == index)
                .map_or(("\u{e8c8}", 13.), |(_, age)| ("\u{e73e}", copy_pop(age)));
            view.label(glyph, center, (size, SECONDARY))
        }
        (Style::Copy(enabled), age) => {
            if !enabled {
                view.target.opacity *= 0.45;
            }
            let (glyph, size, color) = age.map_or(("\u{e8c8}", 14., SECONDARY), |ms| {
                ("\u{e73e}", copy_pop(ms), PRIMARY)
            });
            view.label(glyph, center, (size, color))
        }
        (Style::Tool("\u{e8c8}"), Some(age)) => {
            view.label("\u{e73e}", center, (copy_pop(age), PRIMARY))
        }
        (Style::Tool(glyph), _) => view.label(glyph, center, (14., SECONDARY)),
        (Style::Delete, _) => view.label("\u{e74d}", center, (13., SECONDARY)),
        (Style::Refresh(enabled), _) => {
            if !enabled {
                view.target.opacity *= 0.45;
            }
            view.label("\u{e72c}", center, (14., PRIMARY))
        }
        _ => Ok(()),
    }
}

fn draw_md_chrome(surface: &mut Canvas<'_>, style: Style, rect: [f64; 4]) {
    let [x, y, width, height] = rect;
    match style {
        Style::CodeBox => {
            surface.fill(rect, 6., SURFACE);
            draw_rim(surface, rect, 6., ([255; 3], 40. / 255.));
        }
        Style::QuoteBar => surface.fill(rect, 1.5, [85; 3]),
        Style::Rule => {
            let old = surface.target.opacity;
            surface.target.opacity = old * (40. / 255.);
            surface.fill(rect, 0., [255; 3]);
            surface.target.opacity = old;
        }
        Style::Quota(value) => {
            surface.fill(rect, 1.5, [37; 3]);
            if value > 0 {
                surface.fill(
                    [x, y, width * f64::from(value) / 100., height],
                    1.5,
                    PRIMARY,
                );
            }
        }
        _ => {}
    }
}

fn draw_entry(
    surface: &mut Canvas<'_>,
    icons: &mut Font,
    entry: &Entry,
    (rect, copied, toolbar_age): ([f64; 4], Option<(usize, f64)>, Option<f64>),
) -> Result<()> {
    let center = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    match entry.style {
        Style::MessageCopy(_)
        | Style::Tool(_)
        | Style::Copy(_)
        | Style::Delete
        | Style::Refresh(_) => {
            draw_icon(surface, icons, center, (entry.style, copied, toolbar_age))?;
        }
        Style::CodeBox | Style::QuoteBar | Style::Rule | Style::Quota(_) => {
            draw_md_chrome(surface, entry.style, rect);
        }
        Style::TableCell(header, align) => draw_table_cell(surface, entry, rect, (header, align))?,
        Style::Error => {
            surface.fill(rect, 3., SURFACE);
            draw_text(surface, entry, rect)?;
        }
        _ => draw_text(surface, entry, rect)?,
    }
    Ok(())
}

pub struct ChatFrame<'a> {
    pub model: &'a Model,
    pub loc: &'a LocaleService,
    pub now: f64,
}

impl ChatFrame<'_> {
    fn copied(&self) -> Option<(usize, f64)> {
        self.model.chat_copied.map(|(i, until)| {
            let age = if self.model.reduced {
                180.
            } else {
                self.now + 1800. - until
            };
            (i, age)
        })
    }

    fn toolbar_copied_age(&self) -> Option<f64> {
        self.model.chat_motion.toolbar_copied.and_then(|until| {
            (self.now < until).then_some(if self.model.reduced {
                180.
            } else {
                self.now + 1800. - until
            })
        })
    }

    fn nav_selected(&self, slot: usize) -> bool {
        let style = if slot == 0 {
            Style::Status
        } else {
            Style::Prompt
        };
        self.model.panel.iter().any(|entry| entry.style == style)
    }

    fn draw_nav_chrome(
        &self,
        surface: &mut Canvas<'_>,
        (index, slot, accent): (usize, usize, Color),
    ) {
        let model = self.model;
        let nav = &model.chat_motion.nav[slot];
        let (h, p) = (
            nav.hover.value_quad(self.now),
            nav.press.value_quad(self.now),
        );
        let button = nav.spring.transform(self.now, 0.95);
        let radius = button.radius(8.);
        let rect = button.rect([if slot == 0 { 613. } else { 656. }, 87., 36., 32.]);
        let selected = self.nav_selected(slot);
        let glass = model.liquid_glass();
        let old = surface.target.opacity;
        if selected {
            surface.control_fill(rect, radius, (tint(SURFACE, accent, 30. / 255.), glass));
        }
        if h > 0.001 || p > 0.001 {
            surface.target.opacity = old * h.max(p);
            surface.control_fill(rect, radius, (tint(FOCUS, PRESSED, p), glass));
            surface.target.opacity = old;
            draw_rim(surface, rect, radius, ([255; 3], 0.45 * h.max(p)));
        }
        if index == model.index {
            draw_rim(surface, rect, radius, (SECONDARY, 1.4));
        }
        let mark_w = nav.mark_w.value_quad(self.now);
        surface.target.opacity = old * nav.mark_a.value_quad(self.now);
        let mark_color = if selected { accent } else { SECONDARY };
        surface.fill(
            [
                rect[0] + (rect[2] - mark_w) * 0.5,
                rect[1] + rect[3] - 5.,
                mark_w,
                2.,
            ],
            1.,
            mark_color,
        );
        surface.target.opacity = old;
    }

    fn draw_nav_row(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (index, slot, accent): (usize, usize, Color),
    ) -> Result<()> {
        let model = self.model;
        let entry = &model.panel[index];
        if !model.chat_motion.nav_initialized {
            draw_background(
                surface,
                (entry.rect, Default::default()),
                entry.style,
                (index == model.index, self.model.liquid_glass()),
            );
            if model.hover == Some(index) {
                let down = model.chat_press.as_ref().is_some_and(|(i, _)| *i == index);
                surface.control_fill(
                    entry.rect,
                    8.,
                    (
                        if down { PRESSED } else { FOCUS },
                        self.model.liquid_glass(),
                    ),
                );
            }
            return self.content(surface, icons, (entry, entry.rect));
        }
        self.draw_nav_chrome(surface, (index, slot, accent));
        let transform = model.chat_motion.nav[slot].spring.transform(self.now, 0.95);
        self.content(surface, icons, (entry, transform.rect(entry.rect)))
    }

    fn draw_prompt_row(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (index, rect, slot): (usize, [f64; 4], usize),
    ) -> Result<()> {
        let chip = &self.model.chat_motion.prompts[slot];
        let (hover, press) = (chip.hover.value(self.now), chip.press.value(self.now));
        let lifted = [
            rect[0],
            rect[1] + chip.lift.value(self.now),
            rect[2],
            rect[3],
        ];
        let button = crate::motion::ButtonTransform {
            scale: chip.spring.scale_with_lift(self.now, 0.985, 0.015),
            offset: chip.spring.offset(self.now),
        };
        let draw_rect = button.rect(lifted);
        let radius = button.radius(8.);
        let [x, y, w, bh] = draw_rect;
        let focused = index == self.model.index;
        let border = if focused {
            SECONDARY
        } else {
            tint([0x45, 0x49, 0x52], [0x68, 0x6e, 0x7c], hover.max(press))
        };
        let fill = if focused {
            tint(FOCUS, PRESSED, press)
        } else {
            tint(tint(SURFACE, FOCUS, hover), PRESSED, press)
        };
        if self.model.liquid_glass() {
            surface.glass_control(draw_rect, radius, (fill, border));
        } else {
            surface.fill(draw_rect, radius, border);
            surface.fill([x + 1., y + 1., w - 2., bh - 2.], radius - 1., fill);
        }
        if hover > 0.001 || press > 0.001 || focused {
            let glow = hover.max(press).max(if focused { 0.7 } else { 0. });
            draw_rim(surface, draw_rect, radius, ([255; 3], 0.55 * glow));
        }
        self.content(surface, icons, (&self.model.panel[index], draw_rect))
    }

    fn button_state(&self, index: usize) -> (f64, f64) {
        let (h, p) = self.model.chat_motion.buttons.sample(index, self.now);
        if h <= 0. && p <= 0. && self.model.hover == Some(index) {
            let down = self
                .model
                .chat_press
                .as_ref()
                .is_some_and(|(i, _)| *i == index);
            return (1., if down { 1. } else { 0. });
        }
        (h, p)
    }

    fn draw_history_focus(&self, surface: &mut Canvas<'_>, entry: &Entry, rect: [f64; 4]) {
        if self.model.chat_motion.history_hover.alpha.value(self.now) <= 0.001 {
            draw_background(
                surface,
                (rect, Default::default()),
                entry.style,
                (true, self.model.liquid_glass()),
            );
        } else {
            draw_rim(surface, rect, 10., (SECONDARY, 1.5));
        }
    }

    fn row_arrival(&self, entry: &Entry) -> (f64, f64) {
        if self.model.reduced {
            return (1., 0.);
        }
        if entry.style == Style::Error
            && let Some(t) = self.model.chat_motion.error_fade_at
            && self.now - t < 240.
        {
            let p = spline(progress(self.now - t, 240.), (0.23, 1.), (0.32, 1.));
            return (p, 0.);
        }
        if let Some(msg) = entry.msg_index
            && let Some(&(t, dur)) = self.model.chat_motion.arrivals.get(&msg)
            && self.now - t < dur
        {
            let p = spline(progress(self.now - t, dur), (0.23, 1.), (0.32, 1.));
            return (0.65 + 0.35 * p, 6. * (1. - p));
        }
        (1., 0.)
    }

    fn draw_row(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (index, mut rect, bubble, accent): (usize, [f64; 4], Color, Color),
    ) -> Result<()> {
        let model = self.model;
        let entry = &model.panel[index];
        let (alpha, dy) = self.row_arrival(entry);
        let old_op = surface.target.opacity;
        surface.target.opacity = old_op * alpha;
        rect[1] += dy;
        let res = self.draw_row_inner(surface, icons, (index, rect, bubble, accent));
        surface.target.opacity = old_op;
        res
    }

    fn draw_row_inner(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (index, rect, bubble, accent): (usize, [f64; 4], Color, Color),
    ) -> Result<()> {
        let model = self.model;
        let entry = &model.panel[index];
        if matches!(entry.style, Style::Thinking | Style::Composing) {
            if let Some(agent) = &model.agent {
                agent.draw(surface, self, rect)?;
            }
            return Ok(());
        }
        if entry.style == Style::Stop {
            stop_button(surface, model, index, self.now);
            return Ok(());
        }
        if entry.style == Style::Bubble {
            surface.fill(rect, 18., bubble);
            return Ok(());
        }
        if let Some(slot) = nav_slot(entry.style) {
            return self.draw_nav_row(surface, icons, (index, slot, accent));
        }
        if let Some(slot) = prompt_slot(&model.panel, index) {
            return self.draw_prompt_row(surface, icons, (index, rect, slot));
        }
        if matches!(entry.style, Style::History(_, _)) {
            if index == model.index {
                self.draw_history_focus(surface, entry, rect);
            }
            return self.content(surface, icons, (entry, rect));
        }
        if let Some(sel) = model.transcript_sel {
            draw_selection_bg(surface, entry, rect, (index, sel))?;
        }
        self.draw_button_row(surface, icons, (index, rect))
    }

    fn draw_button_row(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (index, rect): (usize, [f64; 4]),
    ) -> Result<()> {
        let entry = &self.model.panel[index];
        let focused = index == self.model.index && entry.focusable();
        let (h, p) = if entry.focusable() {
            self.button_state(index)
        } else {
            (0., 0.)
        };
        let button = self.model.chat_motion.buttons.transform(index, self.now);
        let draw_rect = button.rect(rect);
        draw_background(
            surface,
            (draw_rect, button),
            entry.style,
            (focused, self.model.liquid_glass()),
        );
        if h > 0.001 || p > 0.001 {
            let radius = button.radius(if matches!(entry.style, Style::Paging(_)) {
                10.
            } else {
                8.
            });
            let old = surface.target.opacity;
            surface.target.opacity = old * h.max(p);
            surface.control_fill(
                draw_rect,
                radius,
                (tint(FOCUS, PRESSED, p), self.model.liquid_glass()),
            );
            surface.target.opacity = old;
            draw_rim(surface, draw_rect, radius, ([255; 3], 0.45 * h.max(p)));
        }
        self.content(surface, icons, (entry, draw_rect))
    }

    fn draw_provider_content(
        &self,
        surface: &mut Canvas<'_>,
        entry: &Entry,
        [x, y, width, height]: [f64; 4],
    ) -> Result<()> {
        let center = y + height * 0.5;
        brand(surface, self.model.brand, (x + 16.5, center), 15.)?;
        let text_box = (x + 31., center, width - 57.);
        if !draw_number_flow(
            surface,
            &self.model.chat_motion.flows[0],
            text_box,
            (&entry.label, 12., PRIMARY, self.now),
        )? {
            private_line(surface, &entry.label, text_box, (12., PRIMARY))?;
        }
        let open = self.model.chat_motion.chevron.value(self.now);
        provider_chevron(surface, (x + width - 13., center), open, SECONDARY);
        Ok(())
    }

    fn draw_flow_or_entry(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (entry, rect): (&Entry, [f64; 4]),
    ) -> Result<()> {
        let slot = if entry.style == Style::Metadata { 1 } else { 2 };
        let cy = rect[1] + rect[3] * 0.5;
        if draw_number_flow(
            surface,
            &self.model.chat_motion.flows[slot],
            (rect[0], cy, rect[2]),
            (&entry.label, 11., SECONDARY, self.now),
        )? {
            return Ok(());
        }
        draw_entry(
            surface,
            icons,
            entry,
            (rect, self.copied(), self.toolbar_copied_age()),
        )
    }

    fn content(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (entry, rect): (&Entry, [f64; 4]),
    ) -> Result<()> {
        let [x, y, width, height] = rect;
        let center = y + height * 0.5;
        if !entry.runs.is_empty() {
            return draw_rich_entry(surface, entry, rect, (&self.model.chat_motion, self.now));
        }
        match entry.style {
            Style::History(provider, _) => history_row(surface, provider, &entry.label, rect),
            Style::Identity => {
                brand(surface, self.model.brand, (x + 7., center), 14.)?;
                private_line(
                    surface,
                    &entry.label,
                    (x + 21., center, width - 21.),
                    (12., PRIMARY),
                )
            }
            Style::Provider => self.draw_provider_content(surface, entry, rect),
            Style::Metadata | Style::Footer => {
                self.draw_flow_or_entry(surface, icons, (entry, rect))
            }
            _ => draw_entry(
                surface,
                icons,
                entry,
                (rect, self.copied(), self.toolbar_copied_age()),
            ),
        }
    }

    fn nav_backdrop(&self, surface: &mut Canvas<'_>) {
        let has_history = self
            .model
            .panel
            .iter()
            .any(|e| nav_slot(e.style) == Some(0));
        if has_history {
            surface.control_fill(
                [610., 84., 85., 38.],
                11.,
                (SURFACE, self.model.liquid_glass()),
            );
            surface.control_fill(
                [652., 95., 1., 16.],
                0.,
                ([0x45, 0x49, 0x52], self.model.liquid_glass()),
            );
        } else {
            surface.control_fill(
                [653., 84., 42., 38.],
                11.,
                (SURFACE, self.model.liquid_glass()),
            );
        }
    }

    fn backdrop(&self, surface: &mut Canvas<'_>) -> Result<()> {
        self.nav_backdrop(surface);
        if let Some(last) = self
            .model
            .panel
            .iter()
            .rev()
            .find(|e| e.style == Style::Prompt)
        {
            let bottom = last.rect[1] + last.rect[3] + 4. + 18.;
            surface.control_fill(
                [25., 138., 670., bottom - 138.],
                12.,
                (SURFACE, self.model.liquid_glass()),
            );
            if !self.model.chat_motion.nav_initialized {
                surface.control_fill(
                    [656., 87., 36., 32.],
                    8.,
                    (FOCUS, self.model.liquid_glass()),
                );
                surface.fill([663., 114., 22., 2.], 1., SECONDARY);
            }
            brand(surface, self.model.brand, (55., 171.), 24.)?;
        }
        Ok(())
    }

    fn clip_transcript(&self, surface: &mut Canvas<'_>, clip: crate::clock::Clip) -> Option<f64> {
        let scale = surface.target.scale;
        let origin = surface.target.origin.1;
        let top = self.model.transcript_top();
        let bottom = self.model.transcript_bottom();
        surface.target.clip.top = clip.top.max(pixel_bound(((origin + top) * scale).round()));
        surface.target.clip.bottom = clip
            .bottom
            .min(pixel_bound(((origin + bottom) * scale).round()));
        (surface.target.clip.top < surface.target.clip.bottom).then_some(bottom)
    }

    fn draw_history_hover(&self, surface: &mut Canvas<'_>) {
        let glide = &self.model.chat_motion.history_hover;
        let alpha = glide.alpha.value(self.now);
        if alpha <= 0.001 {
            return;
        }
        let (top, height, radius) = glide.span(self.now, 10.);
        let rect = [25., top - layout_count(self.model.scroll), 612., height];
        let old = surface.target.opacity;
        surface.target.opacity = old * alpha;
        surface.control_fill(
            rect,
            radius,
            (
                tint(FOCUS, PRESSED, glide.pressed.value(self.now)),
                self.model.liquid_glass(),
            ),
        );
        surface.target.opacity = old;
        if !self.model.liquid_glass() {
            draw_rim(surface, rect, radius, ([255; 3], 0.45 * alpha));
        }
    }

    fn draw_history_backdrop(
        &self,
        surface: &mut Canvas<'_>,
        clip: crate::clock::Clip,
        accent: Color,
    ) {
        let model = self.model;
        if !model
            .panel
            .iter()
            .any(|e| matches!(e.style, Style::History(_, _)))
        {
            return;
        }
        let Some(bottom) = self.clip_transcript(surface, clip) else {
            return;
        };
        let top = model.transcript_top();
        for entry in &model.panel {
            if let Style::History(_, current) = entry.style {
                let rect = entry.position(model.scroll);
                if rect[1] + rect[3] >= top && rect[1] < bottom {
                    draw_history_card(surface, rect, current, (accent, self.model.liquid_glass()));
                }
            }
        }
        self.draw_history_hover(surface);
    }

    fn clip_entry(
        &self,
        surface: &mut Canvas<'_>,
        clip: crate::clock::Clip,
        (fixed, rect): (bool, [f64; 4]),
    ) -> bool {
        surface.target.clip = clip;
        if rect[1] + rect[3] < 0. || rect[1] > 510. {
            return false;
        }
        let top = self.model.transcript_top();
        fixed
            || self
                .clip_transcript(surface, clip)
                .is_some_and(|bottom| rect[1] + rect[3] >= top && rect[1] < bottom)
    }

    fn draw_scroll_edge(surface: &mut Canvas<'_>, y_top: f64, bottom: bool, strength: f64) {
        if strength <= 0.001 {
            return;
        }
        let target = &mut surface.target;
        let scale = target.scale;
        let fade_px = 22. * scale;
        let top_px = (target.origin.1 + y_top) * scale;
        let y0 = pixel_bound(top_px.floor()).max(target.clip.top);
        let y1 = pixel_bound((top_px + fade_px).ceil())
            .min(target.clip.bottom)
            .min(target.image.height());
        let x0 = pixel_bound(((target.origin.0 + 20.) * scale).floor()).max(target.clip.left);
        let x1 = pixel_bound(((target.origin.0 + 700.) * scale).ceil())
            .min(target.clip.right)
            .min(target.image.width());
        let edge = if bottom { top_px + fade_px } else { top_px };
        for row in y0..y1 {
            let dist = ((f64::from(row) + 0.5) - edge).abs();
            let weight = strength * (230. / 255.) * (1. - dist / fade_px).clamp(0., 1.);
            if weight > 0. {
                for col in x0..x1 {
                    target.blend((col, row), [0; 3], weight);
                }
            }
        }
    }

    fn draw_scroll_edges(&self, surface: &mut Canvas<'_>, clip: crate::clock::Clip) {
        let top_alpha = self.model.chat_motion.top_edge.value(self.now);
        let bottom_alpha = self.model.chat_motion.bottom_edge.value(self.now);
        if top_alpha <= 0.001 && bottom_alpha <= 0.001 {
            return;
        }
        if let Some(bottom) = self.clip_transcript(surface, clip) {
            Self::draw_scroll_edge(surface, self.model.transcript_top(), false, top_alpha);
            Self::draw_scroll_edge(surface, bottom - 22., true, bottom_alpha);
        }
        surface.target.clip = clip;
    }

    fn draw_scrollbar(&self, surface: &mut Canvas<'_>) {
        let Some(track) = scrollbar_rect(self.model) else {
            return;
        };
        let viewport = (self.model.transcript_bottom() - self.model.transcript_top()).max(1.);
        let content = viewport + layout_count(self.model.max_chat_scroll());
        let thumb = scrollbar_thumb(track, layout_count(self.model.scroll), viewport, content);
        let old = surface.target.opacity;
        surface.target.opacity = old * 0.30;
        surface.fill(thumb, 2., [255; 3]);
        surface.target.opacity = old;
    }

    fn draw_pass(
        &self,
        surface: &mut Canvas<'_>,
        icons: &mut Font,
        (clip, fixed, bubble, accent): (crate::clock::Clip, bool, Color, Color),
    ) -> Result<()> {
        for (i, entry) in self.model.panel.iter().enumerate() {
            if entry.fixed() == fixed {
                let rect = entry.position(self.model.scroll);
                if self.clip_entry(surface, clip, (fixed, rect)) {
                    self.draw_row(surface, icons, (i, rect, bubble, accent))?;
                }
            }
        }
        Ok(())
    }

    pub fn draw(&self, surface: &mut Canvas<'_>, icons: &mut Font, accent: Color) -> Result<()> {
        let model = self.model;
        let clip = surface.target.clip;
        let bubble = bubble_color(accent);
        self.backdrop(surface)?;
        let glass_mask = self.capture_glass_edges(surface, clip);
        self.draw_history_backdrop(surface, clip, accent);
        self.draw_pass(surface, icons, (clip, false, bubble, accent))?;
        if let Some(mask) = glass_mask {
            Self::apply_glass_edges(surface, clip, &mask);
        } else {
            self.draw_scroll_edges(surface, clip);
        }
        self.draw_pass(surface, icons, (clip, true, bubble, accent))?;
        surface.target.clip = clip;
        self.draw_scrollbar(surface);
        if let Some((start, rect)) = model.chat_motion.stop_exit
            && !model.reduced
            && !model.panel.iter().any(|e| e.style == Style::Stop)
        {
            draw_stop_exit(surface, rect, self.now - start);
        }
        if let Some(menu) = model
            .provider_menu
            .as_ref()
            .or_else(|| model.closing_provider.as_ref().map(|v| &v.0))
        {
            menu.draw(surface, self, accent)?;
        }
        Ok(())
    }
}

pub fn scrollbar_rect(model: &Model) -> Option<[f64; 4]> {
    if model.max_chat_scroll() == 0 {
        return None;
    }
    let top = model.transcript_top();
    let bottom = model.transcript_bottom();
    (bottom - top > 24.).then_some([702., top + 2., 4., (bottom - top - 4.).max(16.)])
}

struct GlassEdgeBand {
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    edge_y: f64,
    fade_px: f64,
    strength: f64,
    pixels: Vec<[u8; 4]>,
}

impl GlassEdgeBand {
    fn capture(surface: &Canvas<'_>, y_top: f64, bottom: bool, strength: f64) -> Option<Self> {
        if strength <= 0.001 {
            return None;
        }
        let target = &surface.target;
        let (scale, fade_px) = (target.scale, 22. * target.scale);
        let top_px = (target.origin.1 + y_top) * scale;
        let y0 = pixel_bound(top_px.floor()).max(target.clip.top);
        let y1 = pixel_bound((top_px + fade_px).ceil())
            .min(target.clip.bottom)
            .min(target.image.height());
        let x0 = pixel_bound(((target.origin.0 + 20.) * scale).floor()).max(target.clip.left);
        let x1 = pixel_bound(((target.origin.0 + 700.) * scale).ceil())
            .min(target.clip.right)
            .min(target.image.width());
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut pixels = Vec::with_capacity(usize::try_from(w.saturating_mul(h)).unwrap_or(0));
        for row in y0..y1 {
            for col in x0..x1 {
                pixels.push(target.image.get_pixel(col, row).0);
            }
        }
        let edge_y = if bottom { top_px + fade_px } else { top_px };
        Some(Self {
            x0,
            y0,
            w,
            h,
            edge_y,
            fade_px,
            strength,
            pixels,
        })
    }

    fn apply(&self, surface: &mut Canvas<'_>) {
        let img = &mut *surface.target.image;
        for dy in 0..self.h {
            let row = self.y0 + dy;
            let dist = ((f64::from(row) + 0.5) - self.edge_y).abs();
            let w = self.strength * (1. - dist / self.fade_px).clamp(0., 1.);
            if w <= 0.001 {
                continue;
            }
            for dx in 0..self.w {
                let col = self.x0 + dx;
                let idx = usize::try_from(dy * self.w + dx).unwrap_or(0);
                let Some(&bg) = self.pixels.get(idx) else {
                    continue;
                };
                let fg = img.get_pixel_mut(col, row);
                for ch in 0..3 {
                    let v = mix(f64::from(fg.0[ch]), f64::from(bg[ch]), w);
                    fg.0[ch] = crate::render::byte(v.round_ties_even());
                }
            }
        }
    }
}

impl ChatFrame<'_> {
    fn capture_glass_edges(
        &self,
        surface: &mut Canvas<'_>,
        clip: crate::clock::Clip,
    ) -> Option<(Option<GlassEdgeBand>, Option<GlassEdgeBand>)> {
        if !self.model.liquid_glass() {
            return None;
        }
        let top_a = self.model.chat_motion.top_edge.value(self.now);
        let bot_a = self.model.chat_motion.bottom_edge.value(self.now);
        if top_a <= 0.001 && bot_a <= 0.001 {
            return None;
        }
        let bottom = self.clip_transcript(surface, clip);
        let out = bottom.map(|bot| {
            (
                GlassEdgeBand::capture(surface, self.model.transcript_top(), false, top_a),
                GlassEdgeBand::capture(surface, bot - 22., true, bot_a),
            )
        });
        surface.target.clip = clip;
        out
    }

    fn apply_glass_edges(
        surface: &mut Canvas<'_>,
        clip: crate::clock::Clip,
        (top, bot): &(Option<GlassEdgeBand>, Option<GlassEdgeBand>),
    ) {
        if let Some(band) = top {
            band.apply(surface);
        }
        if let Some(band) = bot {
            band.apply(surface);
        }
        surface.target.clip = clip;
    }
}
