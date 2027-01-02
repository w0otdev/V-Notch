use super::{Action, INK, MUTED, Result, SECTIONS, SWATCHES, Section, TEXT, Ui, WHITE};
use crate::canvas::{Color, Rect, tint};
use crate::settings::{Cleanup, Transfer};
use crate::settings_editor::{CONTROLS, Choice, Entry, List, Slider, color, order};
use crate::settings_glass::GlassField;
use crate::translation_models::{self, Operation};
use crate::tray_hotkey::Shortcut;
use crate::update::Status;
use vnotch_core::platform::nav_tabs::{SUPPORTED_NAV_TAB_KEYS, parse_unique_tokens};
use vnotch_core::settings::NotchSettings;

pub(super) const CARD_RADIUS: f64 = 18.0;

pub(super) fn card_color() -> Color {
    tint([8; 3], WHITE, 0.06)
}

const STAR_PATH: [[f64; 2]; 10] = [
    [12.0, 2.0],
    [15.09, 8.26],
    [22.0, 9.27],
    [17.0, 14.14],
    [18.18, 21.02],
    [12.0, 17.77],
    [5.82, 21.02],
    [7.0, 14.14],
    [2.0, 9.27],
    [8.91, 8.26],
];

const ARROW_PATH: [[f64; 2]; 7] = [
    [8.0, 2.5],
    [2.5, 8.0],
    [6.25, 8.0],
    [6.25, 13.5],
    [9.75, 13.5],
    [9.75, 8.0],
    [13.5, 8.0],
];

fn star_points((cx, cy): (f64, f64), size: f64, (scale, angle): (f64, f64)) -> [[f64; 2]; 10] {
    let unit = size / 20.0 * scale;
    let (sin, cos) = angle.sin_cos();
    STAR_PATH.map(|[vx, vy]| {
        let lx = (vx - 12.0) * unit;
        let ly = (vy - 11.51) * unit;
        [cx + lx * cos - ly * sin, cy + lx * sin + ly * cos]
    })
}

fn arrow_polygon((cx, cy): (f64, f64), scale: f64, down: bool) -> [[f64; 2]; 7] {
    let flip = if down { -1.0 } else { 1.0 };
    ARROW_PATH.map(|[vx, vy]| [cx + (vx - 8.0) * scale, cy + (vy - 8.0) * scale * flip])
}

fn rotated_chevron((cx, cy): (f64, f64), base: [[f64; 2]; 3], angle: f64) -> [[f64; 2]; 3] {
    let (sin, cos) = angle.sin_cos();
    base.map(|[lx, ly]| [cx + lx * cos - ly * sin, cy + lx * sin + ly * cos])
}

fn entry_key(entry: Entry) -> String {
    match entry {
        Entry::NotchColor(border) => format!("entry.notchColor.{border}"),
        Entry::Number(index) => format!("entry.number.{index}"),
        Entry::UsageColor(index) => format!("entry.usageColor.{index}"),
        Entry::City => "entry.city".into(),
        Entry::Hotkey(kind) => kind.label().into(),
        Entry::Youtube => "entry.youtube".into(),
        Entry::AiKey => "entry.aiKey".into(),
        Entry::AiModel => "entry.aiModel".into(),
        Entry::ExcludedApps => "entry.excludedApps".into(),
    }
}

fn choice_key(kind: Choice) -> &'static str {
    match kind {
        Choice::Idle => "combo.idle",
        Choice::Expanded => "combo.expanded",
        Choice::ClockStyle => "combo.clockStyle",
        Choice::Monitor => "combo.monitor",
        Choice::Battery => "combo.battery",
        Choice::Camera => "combo.camera",
        Choice::Speaker => "combo.speaker",
        Choice::Gpu => "combo.gpu",
        Choice::Priority => "combo.priority",
        Choice::Language => "combo.language",
        Choice::Skin => "combo.skin",
        Choice::GlassPreset => "combo.glassPreset",
        Choice::Opening => "combo.opening",
        Choice::Provider => "combo.provider",
        Choice::Source => "combo.source",
        Choice::Target => "combo.target",
        Choice::Model => "combo.model",
        Choice::CustomPrompt => "combo.customPrompt",
        Choice::Currency => "combo.currency",
    }
}

fn arrow_key(list: List, source: usize, up: bool) -> String {
    let tag = match list {
        List::Tabs => "t",
        List::Controls => "c",
        List::Lyrics => "l",
        List::Subtitles => "s",
    };
    format!("arrow.{tag}.{source}.{up}")
}

fn privacy_feedback(ms: f64) -> (bool, f64) {
    let remaining = |t: f64| (1.0 - t).powi(2);
    if ms < 120.0 {
        (false, remaining(ms / 120.0))
    } else if ms < 280.0 {
        (true, 1.0 - remaining((ms - 120.0) / 160.0))
    } else if ms < 1580.0 {
        (true, 1.0)
    } else if ms < 1720.0 {
        (true, remaining((ms - 1580.0) / 140.0))
    } else {
        (false, 1.0 - remaining(((ms - 1720.0) / 180.0).min(1.0)))
    }
}

pub(super) fn bottom_space(section: Section) -> f64 {
    match section {
        Section::Behavior | Section::ControlCenter | Section::FileTray => 16.0,
        Section::Donating | Section::Updates => 6.0,
        _ => 0.0,
    }
}

#[derive(Clone, Copy)]
struct Flag {
    read: fn(&NotchSettings) -> bool,
    write: fn(&mut NotchSettings) -> &mut bool,
}

macro_rules! flag {
    ($field:ident) => {
        Flag {
            read: |s| s.$field,
            write: |s| &mut s.$field,
        }
    };
}
#[path = "settings_search.rs"]
pub(super) mod search;

#[path = "settings_glass_page.rs"]
mod glass_page;

const USAGE_CHOICES: [(&str, Flag, [&str; 2]); 3] = [
    (
        "aiUsage.order",
        flag!(ai_usage_claude_first),
        ["Codex → Claude", "Claude → Codex"],
    ),
    (
        "aiUsage.density",
        flag!(ai_usage_compact),
        ["aiUsage.comfortable", "aiUsage.compact"],
    ),
    (
        "aiUsage.metric",
        flag!(ai_usage_show_used_percent),
        ["aiUsage.remaining", "aiUsage.usedMetric"],
    ),
];

const CONTROL_FLAGS: [Row; 5] = [
    (
        "settings.controlCenter.showBluetooth",
        flag!(show_bluetooth_indicator),
    ),
    ("settings.showBattery", flag!(show_battery_indicator)),
    (
        "settings.controlCenter.showNetwork",
        flag!(show_network_indicator),
    ),
    (
        "settings.controlCenter.showDisplay",
        flag!(show_display_indicator),
    ),
    (
        "settings.controlCenter.showSettings",
        flag!(show_settings_button),
    ),
];

type Row = (&'static str, Flag);

const IDLE_FLAGS: [Row; 3] = [
    ("settings.idleWidget.showSeconds", flag!(idle_show_seconds)),
    ("settings.idleWidget.showDate", flag!(idle_show_date)),
    ("settings.idleWidget.hoverOnly", flag!(idle_hover_only)),
];

const TRAY_SLIDERS: [(&str, Slider); 2] = [
    ("settings.trayCaptureDelay", Slider::Delay),
    ("settings.trayRetentionDays", Slider::RetentionDays),
];

#[expect(
    clippy::too_many_lines,
    reason = "The settings table maps localization keys to typed properties"
)]
fn rows(section: Section) -> &'static [Row] {
    match section {
        Section::Behavior => &[
            ("settings.autoStart", flag!(auto_start)),
            (
                "settings.interactionSounds",
                flag!(enable_interaction_sounds),
            ),
            ("settings.allowNotchDragging", flag!(allow_notch_dragging)),
            ("settings.stayBehindWindows", flag!(stay_behind_windows)),
            ("settings.helloGreeting", flag!(enable_hello_greeting)),
            (
                "settings.hideExclusiveFs",
                flag!(hide_on_exclusive_fullscreen),
            ),
            (
                "settings.hideWindowedFs",
                flag!(hide_on_windowed_fullscreen),
            ),
            ("settings.hoverExpand", flag!(enable_hover_expand)),
            (
                "settings.disableAutoClose",
                flag!(disable_mouse_leave_auto_close),
            ),
            ("settings.reopenLastView", flag!(reopen_last_view_on_expand)),
            (
                "settings.keepMediaPinned",
                flag!(keep_media_pinned_on_track_change),
            ),
            ("settings.idleAutoHide", flag!(enable_idle_auto_hide)),
            ("settings.systemNotify", flag!(show_system_notifications)),
            ("settings.hideCamera", flag!(hide_camera)),
        ],
        Section::Privacy => &[
            ("settings.privacy.localOnly", flag!(enable_local_only_mode)),
            (
                "settings.privacy.onlineArtwork",
                flag!(enable_online_artwork_lookup),
            ),
            ("settings.privacy.onlineLyrics", flag!(enable_online_lyrics)),
            ("settings.privacy.ai", flag!(allow_online_ai)),
            ("settings.privacy.subtitles", flag!(allow_online_subtitles)),
            ("settings.privacy.canvas", flag!(allow_online_canvas)),
            ("settings.privacy.weather", flag!(allow_online_weather)),
            (
                "settings.privacy.indicators",
                flag!(enable_privacy_indicators),
            ),
            (
                "settings.privacy.browserUrl",
                flag!(enable_browser_url_inspection),
            ),
            ("settings.privacy.invisible", flag!(invisible_mode)),
            ("settings.privacy.chatHistory", flag!(save_ai_chat_history)),
            ("settings.privacy.logging", flag!(enable_diagnostic_logging)),
            (
                "settings.privacy.spotlightHistory",
                flag!(enable_spotlight_history),
            ),
        ],
        Section::Advanced => &[
            ("settings.enableDebugMode", flag!(enable_debug_mode)),
            ("settings.enableSpotifyLyrics", flag!(enable_spotify_lyrics)),
            (
                "settings.enableYouTubeSubtitles",
                flag!(enable_you_tube_subtitles),
            ),
        ],
        Section::Updates => &[
            ("settings.privacy.autoUpdates", flag!(auto_check_updates)),
            (
                "settings.updates.prerelease",
                flag!(include_prerelease_updates),
            ),
        ],
        Section::Spotlight => &[("settings.enableSpotlight", flag!(enable_spotlight))],
        Section::Performance => &[
            ("settings.enableBlurEffects", flag!(enable_blur_effects)),
            ("settings.enableShadow", flag!(enable_shadow)),
        ],
        Section::Devices => &[("settings.hideCamera", flag!(hide_camera))],
        Section::FileTray => &[
            ("settings.trayCaptureText", flag!(clipboard_capture_text)),
            (
                "settings.trayCaptureImages",
                flag!(clipboard_capture_images),
            ),
            ("settings.trayCaptureFiles", flag!(clipboard_capture_files)),
            (
                "settings.trayDeleteSensitive",
                flag!(clipboard_auto_delete_sensitive),
            ),
            (
                "settings.trayEncryptFiles",
                flag!(clipboard_encrypt_history_files),
            ),
        ],
        Section::AiUsage => &[
            ("aiUsage.showCodex", flag!(ai_usage_show_codex)),
            ("aiUsage.showClaude", flag!(ai_usage_show_claude)),
            ("aiUsage.showWeekly", flag!(ai_usage_show_weekly)),
            ("aiUsage.showResets", flag!(ai_usage_show_resets)),
            ("aiUsage.showPlan", flag!(ai_usage_show_plan)),
            ("aiUsage.showLogos", flag!(ai_usage_show_logos)),
        ],
        _ => &[],
    }
}

#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "Group each XAML section and its DIP layout with the corresponding input targets"
)]
impl Ui<'_> {
    pub(super) fn page_height(&self) -> f64 {
        match self.editor.section {
            Section::Devices => 406.0,
            _ => 500.0,
        }
    }

    pub(super) fn page(&mut self, top: f64) -> Result<()> {
        let section = self.editor.section;
        match section {
            Section::Devices => self.devices(top),
            _ => Ok(()),
        }
    }

    fn experimental(&mut self, title: &str, y: f64, limit: f64) -> Result<()> {
        self.component(y - 9.5, 19.0, |ui| {
            let label = ui.locale.get(title);
            let badge = ui.locale.get("settings.badge.experimental");
            let scale = ui.canvas.target.scale;
            let x = 262.0 + ui.canvas.font.label(&label, 14.0)?.advance / scale;
            let width = ui.canvas.font.label(&badge, 11.0)?.advance / scale + 16.0;
            if x + width <= limit {
                ui.canvas.fill([x, y - 9.5, width, 19.0], 4.0, TEXT);
                ui.canvas
                    .label(&badge, (x + width / 2.0, y), (11.0, [22; 3]))?;
            }
            Ok(())
        })?;
        Ok(())
    }

    fn tree_elbow(
        &mut self,
        trunk_x: f64,
        branch_y: f64,
        end_x: f64,
        (start_y, radius): (f64, f64),
    ) {
        let reveal = self.turn.as_ref().map_or(1.0, |t| t.peek_opacity());
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * reveal;
        let r = radius
            .min((branch_y - start_y).abs())
            .min((end_x - trunk_x).abs());
        if r <= 0.5 {
            self.canvas.fill(
                [trunk_x, branch_y - 1.0, end_x - trunk_x, 2.0],
                1.0,
                [115; 3],
            );
            self.canvas.target.opacity = saved;
            return;
        }
        let mut pts = [[0.0; 2]; 9];
        pts[0] = [trunk_x, branch_y - r];
        for i in 1..=7 {
            let t = f64::from(i) / 7.0;
            let inv = 1.0 - t;
            pts[usize::try_from(i).unwrap_or(0)] = [trunk_x + t * t * r, branch_y - inv * inv * r];
        }
        pts[8] = [end_x, branch_y];
        self.canvas.stroke_polyline(&pts, 2.0, [115; 3]);
        self.canvas.target.opacity = saved;
    }

    fn tree_trunk(&mut self, x: f64, top_y: f64, joints: &[f64]) {
        let reveal = self.turn.as_ref().map_or(1.0, |t| t.peek_opacity());
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * reveal;
        if let Some(&last_y) = joints.last() {
            let end_y = (last_y - 8.0).max(top_y);
            if end_y > top_y {
                self.canvas
                    .fill([x - 1.0, top_y, 2.0, end_y - top_y], 1.0, [115; 3]);
            }
        }
        self.canvas.target.opacity = saved;
        for &joint_y in joints {
            self.tree_elbow(x, joint_y, x + 16.0, (top_y, 8.0));
        }
    }

    fn draw_scaled_layer(
        &mut self,
        (left, top, width, full_h): (f64, f64, f64, f64),
        (draw_h, opacity, slide_y): (f64, f64, f64),
        draw: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<()> {
        let target = &mut self.canvas.target;
        let px =
            |dip| vnotch_core::platform::round_to_i32_ties_even(dip * target.scale).unsigned_abs();
        let (lw, lh) = (px(width), px(full_h.max(1.0)));
        let [r, g, b] = self.card_fill;
        let mut layer = image::RgbaImage::from_pixel(lw, lh, image::Rgba([r, g, b, 255]));
        let (origin, clip, alpha) = (target.origin, target.clip, target.opacity);
        std::mem::swap(target.image, &mut layer);
        target.origin = (-left, -top);
        target.clip = crate::clock::Clip {
            left: 0,
            right: lw,
            top: 0,
            bottom: lh,
        };
        target.opacity = 1.0;
        let result = draw(self);
        let target = &mut self.canvas.target;
        std::mem::swap(target.image, &mut layer);
        target.origin = origin;
        target.clip = clip;
        target.opacity = alpha;
        result?;
        target.opacity *= opacity;
        super::page_turn::draw_scaled(target, &layer, [left, top + slide_y, width, draw_h]);
        target.opacity = alpha;
        Ok(())
    }

    fn collapsible_group(
        &mut self,
        key: super::feedback::CollapsibleKey,
        (top, width, content_h): (f64, f64, f64),
        enabled: bool,
        draw: impl FnOnce(&mut Self) -> Result<()>,
    ) -> Result<f64> {
        let (stretch, opacity, slide_y) = self.feedback.collapsible_pose(key, enabled);
        let height = content_h * stretch;
        if stretch <= 0.0 {
            return Ok(0.0);
        }
        if stretch >= 1.0 && opacity >= 1.0 && slide_y.abs() <= f64::EPSILON && enabled {
            draw(self)?;
            return Ok(content_h);
        }
        let first = self.hits.len();
        self.draw_scaled_layer(
            (247.0, top, width, content_h),
            (height, opacity, slide_y),
            draw,
        )?;
        if enabled {
            for (rect, _) in &mut self.hits[first..] {
                rect[1] = top + slide_y + (rect[1] - top) * stretch;
                rect[3] *= stretch;
            }
        } else {
            self.hits.truncate(first);
        }
        Ok(height)
    }

    fn skins(&mut self, top: f64) -> Result<()> {
        let width = self.control_right - 254.0;
        self.text("settings.skin", 254.0, top + 38.0, width, 14.0, TEXT)?;
        self.experimental("settings.skin", top + 36.0, 822.0)?;
        let h = self.wrapped("settings.skin.hint", 254.0, top + 61.0, width, 12.0, 18.0)?;
        let mut y = top + 62.0 + h;
        let warning = self.locale.get("settings.skin.warning");
        for line in self.canvas.font.private_lines(&warning, 12.0, width)? {
            self.canvas
                .menu_text(line.trim_end(), (254.0, y, width), (12.0, [224, 163, 48]))?;
            y += 14.32;
        }
        self.combo([254.0, y + 9.0, width, 44.0], Choice::Skin)
    }

    fn field(&mut self, entry: Entry, y: f64) -> Result<()> {
        self.component(y, 44.0, |ui| {
            let x = if matches!(entry, Entry::UsageColor(_)) {
                338.0
            } else if matches!(entry, Entry::Hotkey(_)) || ui.editor.searching() {
                254.0
            } else {
                282.0
            };
            let width = ui.control_right - x;
            let rect = [x, y, width, 44.0];
            let focused = match entry {
                Entry::Hotkey(kind) => ui.editor.input.recording == Some(kind),
                _ => ui.editor.input.entry == Some(entry),
            };
            let key = entry_key(entry);
            let (hover, focus) = ui.feedback.input_box(
                &key,
                (x + width * 0.5, y + 22.0 + ui.canvas.target.origin.1),
                focused,
            );
            let invalid_color = match entry {
                Entry::Hotkey(kind) => ui.editor.hotkey_error(kind).is_some(),
                Entry::UsageColor(i) => ui.editor.accounts.usage_invalid[i],
                _ => false,
            };
            if invalid_color {
                ui.canvas.fill(rect, 12.0, [242, 139, 130]);
            } else if focus >= 1.0 {
                ui.canvas.fill(rect, 12.0, ui.accent);
            } else {
                let blend = |stop: Color| tint(tint(stop, [72, 72, 82], hover), ui.accent, focus);
                ui.canvas
                    .gradient(rect, 12.0, (blend([62; 3]), blend([29; 3]), blend([21; 3])));
            }
            let bg = if invalid_color {
                tint([25, 25, 28], [242, 139, 130], 0.086)
            } else {
                tint([25, 25, 28], [30, 30, 35], hover)
            };
            ui.canvas
                .fill([x + 1.0, y + 1.0, width - 2.0, 42.0], 11.0, bg);
            let reveal = entry == Entry::Youtube && !ui.editor.searching();
            let ink = if invalid_color {
                [242, 139, 130]
            } else {
                [229, 229, 234]
            };
            if let Entry::Hotkey(kind) = entry {
                let value = kind.value(&ui.editor.data);
                let display = if focused {
                    ui.locale.get("settings.hotkey.recording")
                } else if value.trim().is_empty() {
                    ui.locale.get("settings.hotkey.assign")
                } else {
                    value.to_owned()
                };
                ui.canvas
                    .menu_text(&display, (x + 17.0, y + 22.0, width - 34.0), (13.0, ink))?;
                ui.hits.push((rect, Action::Record(kind)));
                return Ok(());
            }
            if focused || entry == Entry::Youtube && ui.editor.youtube_visible {
                let line = super::EntryLine::new(ui.canvas.font, ui.editor, entry, rect)?;
                line.draw(
                    &mut ui.canvas,
                    focused.then(|| ui.editor.entry_range()),
                    (ui.accent, ink, ui.caret_visible),
                )?;
            } else {
                let value = ui.editor.entry_text(entry);
                let bullets;
                let display = if ui.editor.masked(entry) {
                    bullets = "•".repeat(value.chars().take(64).count());
                    bullets.as_str()
                } else {
                    value
                };
                let text_width = if reveal { width - 70.0 } else { width - 34.0 };
                ui.canvas
                    .menu_text(display, (x + 17.0, y + 22.0, text_width), (13.0, ink))?;
            }
            ui.hits.push((rect, Action::Focus(entry)));
            if reveal {
                let target = &mut ui.canvas.target;
                let opacity = target.opacity;
                let left = x + width - 40.0;
                let position = (left + 8.0 + target.origin.0, y + 12.0 + target.origin.1);
                for (shown, shape, fill) in [
                    (
                        false,
                        &ui.update_icons.eye_open,
                        super::icon::FillRule::EvenOdd,
                    ),
                    (
                        true,
                        &ui.update_icons.eye_closed,
                        super::icon::FillRule::NonZero,
                    ),
                ] {
                    let elapsed = ui.editor.eye_elapsed;
                    let fade = |delay: f64| {
                        1.0 - ((1.0_f64 - (elapsed - delay) / 0.2).clamp(0.0, 1.0)).powi(2)
                    };
                    target.opacity = opacity
                        * if shown == ui.editor.youtube_visible {
                            fade(0.100)
                        } else {
                            1.0 - fade(0.0)
                        };
                    super::icon::paint(target, shape, position, (20.0, 20.0, [204; 3], fill));
                }
                target.opacity = opacity;
                ui.hits
                    .push(([left, y + 4.0, 36.0, 36.0], Action::RevealYoutube));
            }
            Ok(())
        })?;
        Ok(())
    }

    pub(super) fn spotlight(&mut self, top: f64) -> Result<f64> {
        let intro = self.wrap_lines(
            &self.locale.get("settings.enableSpotlight.hint"),
            551.2,
            12.0,
        )?;
        let conflict = if self.editor.data.enable_spotlight
            && self.editor.notices.hotkeys.spotlight_conflict
        {
            self.wrap_lines(
                &self.locale.get("settings.enableSpotlight.conflict"),
                551.2,
                11.5,
            )?
        } else {
            Vec::new()
        };
        let conflict_h = if conflict.is_empty() {
            0.0
        } else {
            5.0 + 17.0 * f64::from(u32::try_from(conflict.len())?)
        };
        let hint = self.wrap_lines(&self.locale.get("settings.spotlightAi.hint"), 523.2, 12.0)?;
        let notice = self.wrap_lines(
            &self.locale.get("settings.spotlightAi.disclaimer"),
            523.2,
            12.0,
        )?;
        let height = 710.0
            + conflict_h
            + 18.0 * f64::from(u32::try_from(intro.len() + hint.len() + notice.len())?);
        self.card(top, height);
        self.flag(
            "settings.enableSpotlight",
            254.0,
            top + 43.0,
            flag!(enable_spotlight),
        )?;
        let mut base = top + self.render_lines(&intro, (254.0, top + 75.0), 12.0, 18.0)?;
        if !conflict.is_empty() {
            let y = base + 80.0;
            self.component(y - 17.0 * 0.55, conflict_h - 5.0, |ui| {
                ui.draw_colored_lines(&conflict, (254.0, y), (11.5, 17.0), [255, 180, 84])
            })?;
            base += conflict_h;
        }
        let enabled = self.editor.data.enable_spotlight;
        let first = self.hits.len();
        self.canvas.target.opacity =
            self.feedback
                .dep_opacity("spotlight.children", enabled, (0.45, 0.240));
        let hint_h = 18.0 * f64::from(u32::try_from(hint.len())?);
        let notice_h = 18.0 * f64::from(u32::try_from(notice.len())?);
        let y_end = base + 243.0 + hint_h + 18.0 + notice_h + 29.0;
        let joints = [
            base + 111.0,
            base + 217.0,
            y_end,
            y_end + 102.0,
            y_end + 204.0,
            y_end + 320.0,
        ];
        self.tree_trunk(262.0, base + 87.0, &joints);
        self.text(
            "settings.spotlight.defaultMode",
            282.0,
            base + 112.0,
            523.2,
            14.0,
            TEXT,
        )?;
        self.combo([282.0, base + 129.0, 523.2, 44.0], Choice::Opening)?;
        self.text("spotlight.ai.title", 282.0, base + 218.0, 523.2, 14.0, TEXT)?;
        let y = base + 243.0;
        let y = y + self.render_lines(&hint, (282.0, y), 12.0, 18.0)? + 18.0;
        let y = y + self.render_lines(&notice, (282.0, y), 12.0, 18.0)? + 29.0;
        self.text("settings.spotlightAi.provider", 282.0, y, 523.2, 14.0, TEXT)?;
        self.combo([282.0, y + 21.0, 523.2, 44.0], Choice::Provider)?;
        self.text(
            "settings.spotlightAi.model",
            282.0,
            y + 102.0,
            523.2,
            14.0,
            TEXT,
        )?;
        self.field(Entry::AiModel, y + 123.0)?;
        self.text(
            "settings.spotlightAi.key",
            282.0,
            y + 204.0,
            523.2,
            14.0,
            TEXT,
        )?;
        self.field(Entry::AiKey, y + 225.0)?;
        self.slider(
            Slider::AiSpeed,
            "settings.spotlightAi.speed",
            282.0,
            y + 309.0,
        )?;
        if !enabled {
            self.hits.truncate(first);
        }
        self.canvas.target.opacity = 1.0;
        Ok(height)
    }

    fn translation_intro(&mut self, top: f64) -> Result<f64> {
        let intro = self.wrap_lines(&self.locale.get("translation.enableHint"), 551.2, 12.0)?;
        let mut guide = Vec::new();
        let mut extra = 0.0;
        if self.editor.model.guide {
            extra += 54.0;
            for key in [
                "translation.usageSetup",
                "translation.usageSelection",
                "translation.usageActions",
                "translation.qualityHint",
            ] {
                let lines = self.wrap_lines(&self.locale.get(key), 523.2, 12.0)?;
                extra += 18.0 * f64::from(u32::try_from(lines.len())?) + 10.0;
                guide.push(lines);
            }
        }
        let height = 18.0 * f64::from(u32::try_from(intro.len())?);
        self.flag(
            "translation.enable",
            254.0,
            top + 43.0,
            flag!(enable_live_translation),
        )?;
        self.experimental("translation.enable", top + 43.0, 740.0)?;
        self.render_lines(&intro, (254.0, top + 77.0), 12.0, 18.0)?;
        let y = top + 79.0 + height;
        let guide_fade = self.component(y, 42.0, |ui| {
            ui.draw_expander(
                [254.0, y, 551.2, 42.0],
                "expander.guide",
                (
                    "translation.usageTitle",
                    ui.editor.model.guide,
                    Action::Guide,
                ),
                14.0,
            )
        })?;
        let mut line = y + 60.0;
        let guide_opacity = self.canvas.target.opacity;
        if !guide.is_empty() {
            self.canvas.target.opacity = guide_opacity * guide_fade;
        }
        for (index, lines) in guide.into_iter().enumerate() {
            let (child_a, child_dy) = self
                .feedback
                .expander_child_pose(super::feedback::CollapsibleKey::TranslationGuide, index);
            let saved_a = self.canvas.target.opacity;
            let saved_y = self.canvas.target.origin.1;
            self.canvas.target.opacity = saved_a * child_a;
            self.canvas.target.origin.1 += child_dy;
            if index == 3 {
                let available = (self.editor.model.installed
                    || self.editor.data.enable_currency_conversion)
                    && self
                        .editor
                        .model
                        .operation
                        .is_none_or(|op| op == Operation::Check);
                let opacity = self.canvas.target.opacity;
                if !available {
                    self.canvas.target.opacity *= 0.45;
                }
                let width = self
                    .button_width("translation.fromClipboard", 0.0, 18.0)?
                    .min(523.2);
                let before = self.hits.len();
                self.button(
                    [282.0, line - 8.0, width, 46.0],
                    "translation.fromClipboard",
                    Action::TranslationPreview,
                    false,
                )?;
                if !available {
                    self.hits.truncate(before);
                    self.canvas.target.opacity = opacity;
                }
                line += 54.0;
            }
            line += self.render_lines(&lines, (282.0, line), 12.0, 18.0)? + 10.0;
            self.canvas.target.opacity = saved_a;
            self.canvas.target.origin.1 = saved_y;
        }
        self.canvas.target.opacity = guide_opacity;
        Ok(y + extra)
    }

    fn translation_model(&mut self, base: f64) -> Result<f64> {
        self.text(
            "translation.modelTitle",
            282.0,
            base + 213.0,
            523.2,
            14.0,
            TEXT,
        )?;
        let hardware = if let Some((ram, vram, threads)) = self.editor.hardware {
            self.locale
                .get("translation.hardware")
                .replace("{0:0.#}", &format!("{ram:.1}"))
                .replace("{1:0.#}", &format!("{vram:.1}"))
                .replace("{2}", &threads.to_string())
        } else {
            self.locale.get("translation.hardwareUnknown")
        };
        self.line(&hardware, 282.0, base + 238.0, 12.0)?;
        self.combo([282.0, base + 266.0, 523.2, 44.0], Choice::Model)?;
        if self
            .editor
            .model
            .operation
            .is_some_and(|op| op != Operation::Check)
        {
            self.hits.pop();
        }
        self.model_details(base)
    }

    pub(super) fn translation(&mut self, top: f64) -> Result<f64> {
        self.card(top, self.card_height);
        let base = self.translation_intro(top)?;
        let enabled = self.editor.data.enable_live_translation;
        let first = self.hits.len();
        self.canvas.target.opacity =
            self.feedback
                .dep_opacity("translation.children", enabled, (0.45, 0.240));
        for offset in [68.0, 183.0] {
            self.canvas
                .fill([282.0, base + offset, 523.2, 1.0], 0.0, [28; 3]);
        }
        for (x, key, kind) in [
            (282.0, "translation.source", Choice::Source),
            (551.6, "translation.target", Choice::Target),
        ] {
            self.text(key, x, base + 98.0, 253.6, 14.0, TEXT)?;
            self.combo([x, base + 115.0, 253.6, 44.0], kind)?;
        }
        let mut y = self.translation_model(base)?;
        let auto_y = y;
        self.flag("translation.auto", 282.0, y, flag!(auto_live_translation))?;
        y += self.wrapped("translation.autoHint", 282.0, y + 32.0, 523.2, 12.0, 18.0)? + 65.0;
        let ignore_y = y;
        self.flag(
            "translation.ignoreFullscreen",
            282.0,
            y,
            flag!(translation_ignore_fullscreen),
        )?;
        let excl_y = y + 48.0;
        self.text("translation.excludedApps", 282.0, excl_y, 523.2, 14.0, TEXT)?;
        self.field(Entry::ExcludedApps, y + 68.0)?;
        y += self.wrapped(
            "translation.excludedAppsHint",
            282.0,
            y + 130.0,
            523.2,
            12.0,
            18.0,
        )? + 180.0;
        let mut format_ys = [0.0; 2];
        for (idx, (key, field)) in [
            ("translation.formatText", flag!(format_translation_text)),
            ("translation.humanizer", flag!(enable_translation_humanizer)),
        ]
        .into_iter()
        .enumerate()
        {
            format_ys[idx] = y;
            self.flag(key, 282.0, y, field)?;
            y += self.wrapped(&format!("{key}Hint"), 282.0, y + 32.0, 523.2, 12.0, 18.0)? + 61.0;
        }
        let curr_y = y;
        self.flag(
            "translation.currencyEnable",
            282.0,
            y,
            flag!(enable_currency_conversion),
        )?;
        let currency = self.hits.len();
        let parent_op = self.canvas.target.opacity;
        self.canvas.target.opacity = parent_op
            * self.feedback.dep_opacity(
                "translation.currency",
                self.editor.data.enable_currency_conversion,
                (0.45, 0.240),
            );
        self.branch(310.0, y + 51.0, 29.0);
        self.text(
            "translation.currencyTarget",
            310.0,
            y + 51.0,
            495.2,
            14.0,
            TEXT,
        )?;
        self.combo([310.0, y + 68.0, 495.2, 44.0], Choice::Currency)?;
        let bottom = y
            + 148.0
            + self.wrapped(
                "translation.currencyHint",
                310.0,
                y + 128.0,
                495.2,
                12.0,
                18.0,
            )?;
        if !self.editor.data.enable_currency_conversion {
            self.hits.truncate(currency);
        }
        self.canvas.target.opacity = parent_op;
        let tuning_top = bottom + 16.0;
        self.tree_trunk(
            262.0,
            base + 67.0,
            &[
                base + 98.0,
                base + 213.0,
                auto_y,
                ignore_y,
                excl_y,
                format_ys[0],
                format_ys[1],
                curr_y,
                tuning_top + 18.0,
            ],
        );
        let bottom = self.tuning(tuning_top)?;
        if !enabled {
            self.hits.truncate(first);
        }
        self.canvas.target.opacity = 1.0;
        Ok(bottom - top + 26.0)
    }

    fn model_details(&mut self, base: f64) -> Result<f64> {
        use vnotch_core::translation::policy::PromptKind;
        if let Some(custom) = self
            .editor
            .model
            .custom
            .get(&self.editor.data.translation_model_id)
        {
            let size = if custom.size >= 1_000_000_000 {
                let n = custom.size.saturating_add(5_000_000) / 10_000_000;
                format!("{}.{:02} GB", n / 100, n % 100)
            } else {
                let n = (custom.size + 50_000) / 100_000;
                format!("{}.{} MB", n / 10, n % 10)
            };
            let desc = format!("{} · {size}", custom.name);
            self.text(
                "translation.customUnrated",
                282.0,
                base + 331.0,
                523.2,
                13.0,
                self.strong,
            )?;
            let mut y = base + 353.0;
            y += self.wrap_value(&desc, 282.0, y, 523.2, 12.0, 18.0)? + 12.0;
            return self.model_actions(y, true);
        }
        let Some(model) = translation_models::selected(&self.editor.data) else {
            self.wrapped(
                "translation.modelInvalid",
                282.0,
                base + 331.0,
                523.2,
                12.0,
                18.0,
            )?;
            return Ok(base + 421.0);
        };
        let rating = self
            .locale
            .get("translation.rating")
            .replace("{0}", &model.translation_rating.to_string());
        self.canvas
            .left(&rating, (282.0, base + 331.0, 523.2), (13.0, self.strong))?;
        let mut y = base + 351.0;
        y += self.wrapped("translation.ratingHint", 282.0, y, 523.2, 12.0, 18.0)? + 6.0;
        let mut hint = if model.id == translation_models::LITE.id {
            self.locale.get("translation.liteHint")
        } else {
            let requirements = self
                .locale
                .get("translation.modelRequirements")
                .replace("{0}", &model.minimum_ram_gib.to_string())
                .replace("{1}", &model.gpu_gib.to_string());
            let low = self
                .editor
                .hardware
                .is_some_and(|(ram, _, _)| ram > 0.0 && ram < f64::from(model.minimum_ram_gib));
            let fit = self.locale.get(if low {
                "translation.modelLowMemory"
            } else {
                "translation.modelEstimate"
            });
            format!("{requirements} {fit}")
        };
        if model.prompt_kind == PromptKind::TranslateGemma {
            hint.push(' ');
            hint.push_str(&self.locale.get("translation.modelSourceHint"));
        }
        y += self.wrap_value(&hint, 282.0, y, 523.2, 12.0, 18.0)? + 6.0;
        let bytes: u64 = model.assets.iter().map(|asset| asset.size_bytes).sum();
        let hundredths = (bytes + 5_000_000) / 10_000_000;
        let size = format!("{}.{:02}", hundredths / 100, hundredths % 100);
        let desc = self
            .locale
            .get("translation.modelDetails")
            .replace("{0}", model.display_name)
            .replace("{1:0.00}", &size)
            .replace("{2}", model.license);
        y += self.wrap_value(&desc, 282.0, y, 523.2, 12.0, 18.0)? + 12.0;
        self.model_actions(y, false)
    }

    fn format_bytes(bytes: u64) -> String {
        if bytes >= 1_000_000_000 {
            let n = bytes.saturating_add(5_000_000) / 10_000_000;
            format!("{}.{:02} GB", n / 100, n % 100)
        } else {
            let n = (bytes + 50_000) / 100_000;
            format!("{}.{} MB", n / 10, n % 10)
        }
    }

    fn draw_model_progress_card(&mut self, y: f64, caption: &str) -> Result<f64> {
        let (alpha, dy, val, shimmer) = self
            .feedback
            .translation_progress_pose(self.editor.model.percent);
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * alpha;
        let top = y - 6.0 + dy;
        self.canvas.fill([282.0, top, 523.2, 68.0], 12.0, [38; 3]);
        self.canvas
            .fill([283.0, top + 1.0, 521.2, 66.0], 11.0, [18, 18, 20]);
        let pct_text = format!("{:.0}%", val.clamp(0.0, 100.0));
        let pct_w = self.canvas.font.label(&pct_text, 12.0)?.advance / self.canvas.target.scale;
        self.canvas
            .left(caption, (296.0, top + 16.0, 480.0 - pct_w), (12.0, TEXT))?;
        self.canvas.left(
            &pct_text,
            (791.2 - pct_w, top + 16.0, pct_w + 1.0),
            (12.0, self.strong),
        )?;
        self.draw_model_progress_bar(top + 32.0, val, shimmer);
        let detail = self.model_progress_detail();
        self.canvas
            .left(&detail, (296.0, top + 52.0, 495.2), (11.0, MUTED))?;
        self.canvas.target.opacity = saved;
        Ok(78.0)
    }

    fn draw_model_progress_bar(&mut self, y: f64, val: f64, shimmer: Option<f64>) {
        let track = [296.0, y, 495.2, 6.0];
        self.canvas.fill(track, 3.0, [38; 3]);
        let frac = (val / 100.0).clamp(0.0, 1.0);
        let fill_w = (495.2 * frac).max(if frac > 0.0 { 6.0 } else { 0.0 });
        if fill_w > 0.0 {
            self.canvas.fill([296.0, y, fill_w, 6.0], 3.0, self.accent);
        }
        if let Some(t) = shimmer {
            let pulse_x = 296.0 - 90.0 + (495.2 + 90.0) * t;
            let left = pulse_x.max(296.0);
            let right = (pulse_x + 90.0).min(791.2);
            if right > left {
                let saved = self.canvas.target.opacity;
                self.canvas.target.opacity = saved * 0.42;
                self.canvas.fill([left, y, right - left, 6.0], 3.0, WHITE);
                self.canvas.target.opacity = saved;
            }
        }
    }

    fn model_progress_detail(&self) -> String {
        if self.editor.model.stage == crate::settings_editor::ModelStage::Runtime {
            return "LLamaSharp".to_owned();
        }
        let total = if self.editor.model.total_bytes > 0 {
            self.editor.model.total_bytes
        } else {
            translation_models::selected(&self.editor.data)
                .map_or(0, |m| m.assets.iter().map(|a| a.size_bytes).sum())
        };
        let dl = if self.editor.model.downloaded_bytes > 0 {
            self.editor.model.downloaded_bytes
        } else {
            total.saturating_mul(u64::from(self.editor.model.percent)) / 100
        };
        let size = self
            .locale
            .get("translation.downloadSize")
            .replace("{0}", &Self::format_bytes(dl))
            .replace("{1}", &Self::format_bytes(total));
        if self.editor.model.bytes_per_sec > 0.0 {
            let bps = self.editor.model.bytes_per_sec;
            let rate = if bps >= 1_000_000_000.0 {
                format!("{:.2} GB", bps / 1_000_000_000.0)
            } else {
                format!("{:.1} MB", bps / 1_000_000.0)
            };
            let speed = self
                .locale
                .get("translation.downloadSpeed")
                .replace("{0}", &rate);
            format!("{size} · {speed}")
        } else {
            size
        }
    }

    fn draw_model_ready_card(&mut self, y: f64) -> Result<f64> {
        let (alpha, dy) = self.feedback.translation_ready_pose(true);
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * alpha;
        let top = y - 6.0 + dy;
        self.canvas
            .fill([282.0, top, 523.2, 62.0], 12.0, [40, 74, 52]);
        self.canvas
            .fill([283.0, top + 1.0, 521.2, 60.0], 11.0, [18, 24, 20]);
        self.canvas
            .fill([296.0, top + 17.0, 28.0, 28.0], 14.0, [36, 92, 56]);
        self.canvas.stroke_polyline(
            &[
                [304.5, top + 31.0],
                [308.5, top + 35.0],
                [316.0, top + 26.5],
            ],
            2.0,
            WHITE,
        );
        let ready = self.locale.get("translation.modelReady");
        self.canvas
            .left(&ready, (336.0, top + 21.0, 455.0), (13.0, [157, 218, 184]))?;
        let hint_key = if !self.editor.data.enable_live_translation {
            "translation.readyEnableHint"
        } else if self.editor.data.auto_live_translation {
            "translation.readyAutoHint"
        } else {
            "translation.readyManualHint"
        };
        let hint = self.locale.get(hint_key);
        self.canvas
            .left(&hint, (336.0, top + 41.0, 455.0), (11.5, MUTED))?;
        self.canvas.target.opacity = saved;
        Ok(74.0)
    }

    fn model_actions(&mut self, mut y: f64, custom: bool) -> Result<f64> {
        let job = self.editor.model.operation;
        let installed = self.editor.model.installed;
        let active_job = job.is_some_and(|op| op != Operation::Check);
        let downloading = job == Some(Operation::Download);
        if active_job {
            let cap_key = match job {
                Some(Operation::Download) if self.editor.model.percent == 0 => {
                    "translation.connecting"
                }
                Some(Operation::Download) => "translation.downloadingTitle",
                Some(Operation::Import) if custom => "translation.customImport",
                Some(Operation::Import) => "translation.import",
                Some(Operation::Remove) => "translation.remove",
                _ => "translation.verifying",
            };
            let caption = self.locale.get(cap_key);
            y += self.draw_model_progress_card(y, &caption)?;
        } else if job == Some(Operation::Check) {
            let status = self.locale.get("translation.verifying");
            y += self.wrap_value(&status, 282.0, y, 523.2, 12.0, 18.0)? + 18.0;
        } else if installed && self.editor.model.status.is_none() {
            y += self.draw_model_ready_card(y)?;
        } else {
            let key = self
                .editor
                .model
                .status
                .unwrap_or("translation.modelMissing");
            let status = self
                .locale
                .get(key)
                .replace("{0}", &self.editor.model.percent.to_string());
            y += self.wrap_value(&status, 282.0, y, 523.2, 12.0, 18.0)? + 18.0;
        }
        let mut x = 282.0;
        for (key, action, active, min_width) in [
            (
                if downloading {
                    "translation.cancel"
                } else {
                    "translation.download"
                },
                Action::Model(Operation::Download),
                job.is_none() || downloading,
                135.0,
            ),
            (
                "translation.import",
                Action::Model(Operation::Import),
                job.is_none() && !custom,
                135.0,
            ),
            (
                "translation.modelSource",
                Action::ModelSource,
                !self.editor.data.enable_local_only_mode,
                172.0,
            ),
            (
                "translation.remove",
                Action::Model(Operation::Remove),
                job.is_none() && (installed || custom),
                123.0,
            ),
        ] {
            let primary = matches!(action, Action::Model(Operation::Download));
            if primary && (installed || custom) || custom && matches!(action, Action::ModelSource) {
                continue;
            }
            let label = self.locale.get(key);
            let width = (self.canvas.font.label(&label, 13.0)?.advance / self.canvas.target.scale
                + 24.0)
                .clamp(min_width, 523.2);
            if x + width > 805.2 {
                x = 282.0;
                y += 54.0;
            }
            let opacity = self.canvas.target.opacity;
            if !active {
                self.canvas.target.opacity *= 0.45;
            }
            self.button([x, y, width, 46.0], key, action, primary)?;
            if !active {
                self.hits.pop();
            }
            self.canvas.target.opacity = opacity;
            x += width + 8.0;
        }
        y += 76.0;
        if custom {
            return Ok(y + 25.0);
        }
        Ok(y + self.wrapped("translation.downloadPrivacy", 282.0, y, 523.2, 12.0, 18.0)? + 43.0)
    }

    fn draw_expander(
        &mut self,
        rect: Rect,
        key: &str,
        (title, expanded, action): (&str, bool, Action),
        font_size: f32,
    ) -> Result<f64> {
        let [x, y, w, h] = rect;
        let cy = y + h * 0.5;
        let center = (x + w * 0.5, cy + self.canvas.target.origin.1);
        let (hover, press, focused, angle_t, button) =
            self.feedback.expander(key, center, expanded);
        let drawn = button.rect(rect);
        let [x, y, w, h] = drawn;
        let cy = y + h * 0.5;
        let border = if focused {
            self.accent
        } else {
            tint([35; 3], [50; 3], hover)
        };
        let fill = tint(tint([26; 3], [35; 3], hover), [22; 3], press);
        let radius = button.radius(10.0);
        self.canvas.glass_pill(drawn, radius, (fill, press));
        self.canvas.rounded_ring(drawn, radius, (1.0, border));
        let angle = angle_t * std::f64::consts::FRAC_PI_2;
        let chevron = rotated_chevron(
            (x + 16.0, cy),
            [[-2.0, -4.0], [2.0, 0.0], [-2.0, 4.0]],
            angle,
        );
        let chev_ink = tint([200, 209, 221], WHITE, hover.max(f64::from(focused)));
        self.canvas.stroke_polyline(&chevron, 1.7, chev_ink);
        self.text(title, x + 28.0, cy + 1.0, w - 40.0, font_size, TEXT)?;
        self.hits.push((rect, action));
        Ok(angle_t)
    }

    fn tuning(&mut self, mut y: f64) -> Result<f64> {
        let tuning_fade = self.component(y, 36.0, |ui| {
            ui.draw_expander(
                [282.0, y, 523.2, 36.0],
                "expander.tuning",
                (
                    "translation.advanced",
                    ui.editor.model.tuning,
                    Action::Tuning,
                ),
                13.0,
            )
        })?;
        y += 36.0;
        if !self.editor.model.tuning {
            return Ok(y);
        }
        let saved_opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = saved_opacity * tuning_fade;
        y += 22.0;
        let (p0_a, p0_y) = self
            .feedback
            .expander_child_pose(super::feedback::CollapsibleKey::TranslationTuning, 0);
        let base_y0 = self.canvas.target.origin.1;
        let base_alpha0 = self.canvas.target.opacity;
        self.canvas.target.opacity = base_alpha0 * p0_a;
        self.canvas.target.origin.1 += p0_y;
        self.text("translation.customPrompt", 282.0, y, 523.2, 14.0, TEXT)?;
        let first = self.hits.len();
        let locked = self
            .editor
            .model
            .operation
            .is_some_and(|op| op != Operation::Check);
        if locked {
            self.canvas.target.opacity *= 0.45;
        }
        self.combo([282.0, y + 18.0, 523.2, 44.0], Choice::CustomPrompt)?;
        let width = self
            .button_width("translation.customImport", 96.0, 18.0)?
            .min(523.2);
        self.button(
            [282.0, y + 70.0, width, 46.0],
            "translation.customImport",
            Action::ImportCustom,
            false,
        )?;
        if locked {
            self.hits.truncate(first);
        }
        self.canvas.target.opacity = base_alpha0;
        self.canvas.target.origin.1 = base_y0;
        y += 131.0;
        y += self.wrapped("translation.customHint", 282.0, y, 523.2, 12.0, 18.0)? + 16.0;
        y += self.wrapped("translation.advancedHint", 282.0, y, 523.2, 12.0, 18.0)? + 2.0;
        for (index, field) in crate::settings_editor::TUNING.iter().enumerate() {
            let (ca, cy) = self.feedback.expander_child_pose(
                super::feedback::CollapsibleKey::TranslationTuning,
                index + 1,
            );
            let prev_a = self.canvas.target.opacity;
            let prev_o = self.canvas.target.origin.1;
            self.canvas.target.opacity = prev_a * ca;
            self.canvas.target.origin.1 += cy;
            if let Some(group) = field.group {
                self.text(
                    &format!("translation.advancedGroup.{group}"),
                    282.0,
                    y + 36.0,
                    523.2,
                    14.0,
                    TEXT,
                )?;
                y += 58.0;
            }
            let lines = self.wrap_lines(&self.locale.get(field.key), 411.2, 12.0)?;
            let height = f64::from(u32::try_from(lines.len())?) * 18.0;
            let center = y + height.max(44.0) / 2.0;
            self.render_lines(&lines, (282.0, center - height / 2.0 + 9.0), 12.0, 18.0)?;
            self.component(center - 22.0, 44.0, |ui| {
                let input = ui
                    .editor
                    .input
                    .number
                    .as_ref()
                    .filter(|(active, _)| *active == index);
                let rect = [709.2, center - 22.0, 96.0, 44.0];
                let key = entry_key(Entry::Number(index));
                let (hover, focus) = ui.feedback.input_box(
                    &key,
                    (757.2, center + ui.canvas.target.origin.1),
                    input.is_some(),
                );
                let border = tint(tint([43; 3], [66, 66, 76], hover), ui.accent, focus);
                let fill = tint([26, 26, 28], [32, 32, 36], hover);
                ui.canvas.fill(rect, 12.0, border);
                ui.canvas
                    .fill([710.2, center - 21.0, 94.0, 42.0], 11.0, fill);
                if input.is_some() {
                    let line = super::EntryLine::new(
                        ui.canvas.font,
                        ui.editor,
                        Entry::Number(index),
                        rect,
                    )?;
                    line.draw(
                        &mut ui.canvas,
                        Some(ui.editor.entry_range()),
                        (ui.accent, TEXT, ui.caret_visible),
                    )?;
                } else {
                    let value = (field.read)(&ui.editor.data).to_string();
                    let width =
                        ui.canvas.font.label(&value, 13.0)?.advance / ui.canvas.target.scale;
                    ui.canvas.left(
                        &value,
                        (791.2 - width.min(68.0), center, 68.0),
                        (13.0, TEXT),
                    )?;
                }
                ui.hits.push((rect, Action::Number(index)));
                Ok(())
            })?;
            self.canvas.target.opacity = prev_a;
            self.canvas.target.origin.1 = prev_o;
            y += height.max(44.0) + 12.0;
        }
        y += 12.0;
        for (key, action) in [
            ("translation.fastPreset", Action::FastTranslation),
            ("translation.advancedReset", Action::ResetTuning),
        ] {
            let width = (self.canvas.font.label(&self.locale.get(key), 13.0)?.advance
                / self.canvas.target.scale
                + 36.0)
                .clamp(96.0, 523.2);
            self.button([282.0, y, width, 46.0], key, action, false)?;
            y += 46.0;
            if matches!(action, Action::FastTranslation) {
                y += 16.0;
                y += self.wrapped("translation.fastHint", 282.0, y, 523.2, 12.0, 18.0)?;
            }
        }
        self.canvas.target.opacity = saved_opacity;
        Ok(y)
    }

    fn draw_donating_hero(&mut self, center: f64, button: Rect, star_label: &str) -> Result<()> {
        let opacity = self.canvas.target.opacity;
        let (star_scale, star_angle, glow_opacity) = self.feedback.star_pose();
        self.canvas.target.opacity = opacity * (34.0 / 255.0);
        self.canvas.fill_polygon(
            &star_points((280.0, center), 44.0, (1.18, 0.0)),
            [255, 184, 0],
        );
        self.canvas.target.opacity = opacity * 0.36 * glow_opacity;
        self.canvas
            .radial_glow((280.0, center), 26.0 * star_scale, [255, 184, 0]);
        self.canvas.target.opacity = opacity;
        self.canvas.fill_polygon(
            &star_points((280.0, center), 44.0, (star_scale, star_angle)),
            [255, 200, 61],
        );
        let [bx, by, bw, bh] = button;
        let bcenter = (bx + bw * 0.5, by + bh * 0.5 + self.canvas.target.origin.1);
        let (hover, press, _, transform) =
            self.feedback
                .button("settings.donating.star.button", bcenter, true);
        let scale = transform.scale;
        let bounds = transform.rect(button);
        let w = bounds[2];
        let center = center + transform.offset.1;
        self.glass_button(bounds, tint(self.accent, self.strong, hover), 1.0, press)?;
        self.canvas.fill_polygon(
            &star_points((bounds[0] + 25.0 * scale, center), 14.0 * scale, (1.0, 0.0)),
            [255, 160, 0],
        );
        self.canvas.left(
            star_label,
            (bounds[0] + 40.0 * scale, center, w - 45.0 * scale),
            (13.0, INK),
        )?;
        self.hits.push((button, Action::Link(super::LINKS[1])));
        Ok(())
    }

    pub(super) fn donating(&mut self, start: f64) -> Result<f64> {
        const PAYPAL: &str = "https://www.paypal.com/paypalme/PhuocLe678";
        self.card(start, self.card_height - bottom_space(Section::Donating));
        let top = start;
        let star = self.locale.get("settings.donating.star.button");
        let scale = self.canvas.target.scale;
        let width = (self.canvas.font.label(&star, 13.0)?.advance / scale + 58.0).min(260.0);
        let description = self.locale.get("settings.donating.star.description");
        let lines = self.wrap_lines(&description, 463.2 - width, 12.0)?;
        let header_height = 26.0 + 17.0 * f64::from(u32::try_from(lines.len())?);
        let center = top + 15.0 + header_height / 2.0;
        self.component(center - 23.0, 46.0, |ui| {
            let button = [801.2 - width, center - 20.0, width, 40.0];
            ui.draw_donating_hero(center, button, &star)
        })?;
        self.text(
            "settings.donating.star.title",
            320.0,
            top + 27.7,
            463.2 - width,
            14.0,
            TEXT,
        )?;
        self.render_lines(&lines, (320.0, top + 50.55), 12.0, 17.0)?;
        let top = top + header_height - 60.0;
        self.canvas
            .fill([254.0, top + 91.0, 551.2, 1.0], 0.0, [27; 3]);
        self.text(
            "settings.donating.title",
            254.0,
            top + 120.7,
            333.2,
            14.0,
            TEXT,
        )?;
        let hint_center = (scale - 1.0).clamp(0.0, 0.2);
        let description_height = self.wrapped(
            "settings.donating.description",
            254.0,
            top + 144.0 + hint_center,
            333.2,
            12.0,
            18.0,
        )?;
        let paypal_top = top + 150.0 + description_height;
        let caption = self.locale.get("settings.donating.paypal");
        let paypal_width =
            (self.canvas.font.label(&caption, 13.0)?.advance / scale + 36.0).clamp(174.0, 333.2);
        self.button(
            [254.0, paypal_top, paypal_width, 40.0],
            "settings.donating.paypal",
            Action::Link(PAYPAL),
            true,
        )?;
        self.component(paypal_top + 44.0, 20.0, |ui| {
            ui.line(PAYPAL, 254.0, paypal_top + 54.0 + hint_center, 12.0)?;
            ui.hits.push((
                [254.0, paypal_top + 44.0, 333.2, 20.0],
                Action::Link(PAYPAL),
            ));
            Ok(())
        })?;
        let bank_title = self.locale.get("settings.donating.bank");
        let bank_width = self.canvas.font.label(&bank_title, 14.0)?.advance / scale;
        let bank_center = self.control_right - bank_width.clamp(176.0, 196.0) / 2.0;
        self.component(top + 111.0, 19.0, |ui| {
            ui.canvas
                .label(&bank_title, (bank_center, top + 120.7), (14.0, TEXT))?;
            Ok(())
        })?;
        self.component(top + 136.0, 160.0, |ui| {
            ui.canvas
                .fill([bank_center - 80.0, top + 136.0, 160.0, 160.0], 12.0, WHITE);
            if let Some(qr) = ui.qr {
                let width = 144.0 * f64::from(qr.width()) / f64::from(qr.height());
                super::page_turn::draw_scaled(
                    &mut ui.canvas.target,
                    qr,
                    [bank_center - width / 2.0, top + 144.0, width, 144.0],
                );
            }
            Ok(())
        })?;
        let hint = self.wrap_lines(&self.locale.get("settings.donating.bank.hint"), 176.0, 12.0)?;
        let hint_height = 18.0 * f64::from(u32::try_from(hint.len())?);
        self.component(top + 300.0, hint_height, |ui| {
            let mut y = top + 310.0 + hint_center;
            for line in &hint {
                ui.canvas.label(line, (bank_center, y), (12.0, MUTED))?;
                y += 18.0;
            }
            Ok(())
        })?;
        let divider = (top + 300.0 + hint_height).max(paypal_top + 62.0) + 10.0;
        self.canvas.fill([254.0, divider, 551.2, 1.0], 0.0, [27; 3]);
        let top = divider - 346.0;
        self.text(
            "settings.donating.otherProjects.title",
            256.0,
            top + 371.7,
            549.2,
            14.0,
            TEXT,
        )?;
        self.text(
            "settings.donating.otherProjects.subtitle",
            256.0,
            top + 393.0,
            549.2,
            12.0,
            MUTED,
        )?;
        for (x, name, desc, url) in [
            (
                270.0,
                "Vertex",
                "settings.donating.otherProjects.vertex.desc",
                "https://github.com/w0otdev/Vertex",
            ),
            (
                551.6,
                "Scroll-V",
                "settings.donating.otherProjects.scrollv.desc",
                "https://github.com/w0otdev/Scroll-V",
            ),
        ] {
            self.component(top + 431.0, 20.0, |ui| {
                ui.canvas
                    .left(name, (x, top + 441.0, 238.0), (14.0, TEXT))?;
                Ok(())
            })?;
            self.wrapped(desc, x, top + 474.0, 238.0, 12.0, 16.0)?;
            self.component(top + 511.0, 32.0, |ui| {
                let rect = [x, top + 511.0, 91.0, 32.0];
                let center = (x + 45.5, top + 527.0 + ui.canvas.target.origin.1);
                let (hover, press, focused, transform) = ui.feedback.button(url, center, false);
                let bounds = transform.rect(rect);
                let base = if focused { [36; 3] } else { [24; 3] };
                let face = tint(base, WHITE, hover * (14.0 / 255.0));
                ui.glass_button(bounds, face, 1.0, press)?;
                ui.canvas.label(
                    "GitHub",
                    transform.point((x + 45.5, top + 527.0)),
                    (12.0, TEXT),
                )?;
                ui.hits.push((rect, Action::Link(url)));
                Ok(())
            })?;
        }
        Ok(top - start + 584.0)
    }

    pub(super) fn updates(&mut self, top: f64) -> Result<f64> {
        self.card(top, self.card_height - bottom_space(Section::Updates));
        let local = self.editor.data.enable_local_only_mode;
        let first = self.hits.len();
        self.canvas.target.opacity =
            self.feedback
                .dep_opacity("updates.localOnly", !local, (0.45, 0.240));
        let mut y = top + 43.0;
        for &(key, field) in rows(Section::Updates).iter().rev() {
            self.flag(key, 254.0, y, field)?;
            let h = self.wrapped(&format!("{key}.hint"), 254.0, y + 32.0, 551.2, 12.0, 18.0)?;
            y += 72.0 + h;
        }
        let state = self.editor.update_status;
        let status = if local {
            self.locale.get("update.localOnly")
        } else {
            state.label(self.locale, &self.editor.update_version)
        };
        let check_width = self.button_width("settings.checkUpdate", 92.0, 18.0)?;
        let changelog_width = self.button_width("settings.btn.changelog", 140.0, 18.0)?;
        self.component(y - 18.0, 22.0, |ui| {
            ui.canvas
                .left(&status, (254.0, y - 5.0, 539.2 - check_width), (14.0, TEXT))?;
            Ok(())
        })?;
        let version = self
            .locale
            .get("settings.currentVersion")
            .replace("{0}", env!("CARGO_PKG_VERSION"));
        self.component(y + 9.0, 18.0, |ui| {
            ui.line(&version, 254.0, y + 18.0, 12.0)?;
            Ok(())
        })?;
        self.button(
            [805.2 - check_width, y - 16.0, check_width, 40.0],
            "settings.checkUpdate",
            Action::CheckUpdates,
            false,
        )?;
        if self.editor.update_busy() {
            self.hits.pop();
        }
        if matches!(
            state,
            Status::Available | Status::Preparing | Status::Downloading(_)
        ) {
            self.button(
                [254.0, y + 54.0, 551.2, 46.0],
                "settings.downloadInstall",
                Action::DownloadUpdate,
                true,
            )?;
            if state != Status::Available {
                self.hits.pop();
            }
            y += 50.0;
        }
        if local {
            self.hits.truncate(first);
        }
        self.canvas.target.opacity = 1.0;
        self.button(
            [254.0, y + 58.0, changelog_width, 46.0],
            "settings.btn.changelog",
            Action::Changelog,
            false,
        )?;
        let icons = self.update_icons;
        for (index, (key, shape, action)) in [
            (
                "settings.reportBug",
                &icons.report_bug,
                Action::Link(crate::settings_editor::UPDATE_LINKS[0]),
            ),
            (
                "settings.requestFeature",
                &icons.request_feature,
                Action::Link(crate::settings_editor::UPDATE_LINKS[1]),
            ),
            (
                "settings.discussions",
                &icons.discussion,
                Action::Link(crate::settings_editor::UPDATE_LINKS[2]),
            ),
            (
                "settings.clearCache",
                &icons.clear_cache,
                Action::Cleanup(Cleanup::Cache),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            self.text(key, 254.0, y + 141.0, 499.2, 14.0, TEXT)?;
            let description = match (action, self.editor.notices.cache_removed) {
                (Action::Cleanup(_), Some(0)) => self.locale.get("settings.clearCache.clean"),
                (Action::Cleanup(_), Some(count)) => self
                    .locale
                    .get("settings.clearCache.done")
                    .replace("{0}", &count.to_string()),
                _ => self.locale.get(&format!("{key}.hint")),
            };
            let hint = self.wrap_value(&description, 254.0, y + 164.0, 499.2, 12.0, 18.0)?;
            self.component(y + 130.0, 40.0, |ui| {
                let target = &mut ui.canvas.target;
                let state = ui.editor.update_icons[index];
                let rect = crate::motion::ButtonTransform::scaled(state.scale()).rect([
                    785.2 - 18.0 + target.origin.0,
                    y + 150.0 - 18.0 + target.origin.1,
                    36.0,
                    36.0,
                ]);
                super::icon::paint_rect(
                    target,
                    shape,
                    rect,
                    (
                        36.0,
                        if state.highlighted { ui.strong } else { TEXT },
                        super::icon::FillRule::EvenOdd,
                    ),
                );
                ui.hits.push(([765.2, y + 130.0, 40.0, 40.0], action));
                Ok(())
            })?;
            y += 62.0 + hint;
        }
        Ok(y - top + 131.0)
    }

    fn grouped_flag(
        &mut self,
        key: &str,
        field: Flag,
        x: f64,
        y: f64,
        divider: bool,
    ) -> Result<f64> {
        let right = 812.2;
        let width = right - x - 80.0;
        let title = self.wrap_lines(&self.locale.get(key), width, 15.5)?;
        let hint = self.wrap_lines(&self.locale.get(&format!("{key}.hint")), width, 12.5)?;
        let title_height = crate::canvas::layout_count(title.len()) * 19.0;
        let height =
            26.0 + (title_height + 3.0 + crate::canvas::layout_count(hint.len()) * 16.0).max(34.0);
        self.component(y, height, |ui| {
            if divider {
                ui.canvas
                    .fill([x, y, right - x, 1.0], 0.0, tint(ui.card_fill, WHITE, 0.08));
            }
            if title.len() == 1 {
                ui.text(key, x, y + 22.5, width, 15.5, WHITE)?;
            } else {
                ui.draw_colored_lines(&title, (x, y + 22.5), (15.5, 19.0), WHITE)?;
            }
            ui.draw_lines(&hint, (x, y + 24.0 + title_height), 12.5, 16.0)?;
            ui.switch(
                key,
                right - 30.0,
                y + height * 0.5,
                (field.read)(&ui.editor.data),
            )?;
            ui.hits
                .push(([x, y, right - x, height], Action::Toggle(field.write)));
            Ok(height)
        })
    }

    pub(super) fn behavior(&mut self, top: f64) -> Result<f64> {
        self.card(top, self.card_height - bottom_space(Section::Behavior));
        let mut y = top;
        for &(key, field) in rows(Section::Behavior) {
            y += self.grouped_flag(key, field, 247.0, y, y > top)?;
            let data = &self.editor.data;
            match key {
                "settings.interactionSounds" => {
                    y +=
                        self.child_slider(Slider::Volume, y, data.enable_interaction_sounds)? + 13.0
                }
                "settings.hoverExpand" => {
                    y += self.child_slider(Slider::Hover, y, data.enable_hover_expand)? + 13.0
                }
                "settings.idleAutoHide" => {
                    y += self.child_slider(Slider::IdleDelay, y, data.enable_idle_auto_hide)? + 13.0
                }
                "settings.systemNotify" => y += self.notification_options(y + 18.0)? + 18.0,
                _ => {}
            }
        }
        y += 32.0;
        for kind in Shortcut::ALL {
            self.text(kind.label(), 254.0, y - 9.4, 551.2, 14.0, TEXT)?;
            self.field(Entry::Hotkey(kind), y + 12.0)?;
            if let Some(error) = self.editor.hotkey_error(kind) {
                y += self.wrapped(error, 254.0, y + 74.2, 551.2, 12.0, 18.0)?;
            }
            y += 117.0;
        }
        let hint = self.wrapped(
            "settings.clipboardHotkey.hint",
            254.0,
            y - 42.8,
            551.2,
            12.0,
            18.0,
        )?;
        Ok(y + hint - top)
    }

    fn branch(&mut self, x: f64, y: f64, height: f64) {
        let trunk_x = x - 20.0;
        let top_y = y - height;
        let radius = 8.0_f64.min(height.max(0.0));
        let straight = (height - radius).max(0.0);
        if straight > 0.0 {
            let reveal = self.turn.as_ref().map_or(1.0, |t| t.peek_opacity());
            let saved = self.canvas.target.opacity;
            self.canvas.target.opacity = saved * reveal;
            self.canvas
                .fill([trunk_x - 1.0, top_y, 2.0, straight], 1.0, [115; 3]);
            self.canvas.target.opacity = saved;
        }
        self.tree_elbow(trunk_x, y, x - 4.0, (top_y, radius));
    }

    fn child_slider(&mut self, slider: Slider, y: f64, enabled: bool) -> Result<f64> {
        let (key, x) = match slider {
            Slider::Volume => ("settings.interactionSoundVolume", 282.0),
            Slider::Hover => ("settings.expandDelay", 282.0),
            Slider::IdleDelay => ("settings.idleAutoHideDelay", 282.0),
            Slider::NotificationDuration => ("settings.notificationDuration", 310.0),
            _ => return Err("Unknown behavior slider".into()),
        };
        let opacity = self.canvas.target.opacity;
        let count = self.hits.len();
        self.canvas.target.opacity =
            opacity * self.feedback.dep_opacity(key, enabled, (0.4, 0.240));
        self.branch(x, y + 11.0, 22.0);
        let height = self.slider(slider, key, x, y)?;
        self.canvas.target.opacity = opacity;
        if !enabled {
            self.hits.truncate(count);
        }
        Ok(height)
    }

    fn notification_options(&mut self, y: f64) -> Result<f64> {
        let data = &self.editor.data;
        let opacity = self.canvas.target.opacity;
        let count = self.hits.len();
        self.canvas.target.opacity = opacity
            * self.feedback.dep_opacity(
                "behavior.autoDismiss",
                data.show_system_notifications,
                (0.4, 0.240),
            );
        self.branch(282.0, y, 30.0);
        self.flag(
            "settings.autoDismissNotify",
            282.0,
            y,
            flag!(auto_dismiss_notifications),
        )?;
        self.canvas.target.opacity = opacity;
        if !data.show_system_notifications {
            self.hits.truncate(count);
        }
        let height = self.wrapped(
            "settings.autoDismissNotify.hint",
            282.0,
            y + 32.0,
            523.2,
            12.0,
            18.0,
        )?;
        let duration = self.child_slider(
            Slider::NotificationDuration,
            y + 56.0 + height,
            data.show_system_notifications && data.auto_dismiss_notifications,
        )?;
        Ok(116.0 + height + duration)
    }

    pub(super) fn card(&mut self, top: f64, height: f64) {
        self.card_at([229.0, top, 601.2, height]);
    }

    pub(super) fn card_at(&mut self, [left, top, width, height]: [f64; 4]) {
        self.canvas
            .fill([left, top, width, height], CARD_RADIUS, self.card_fill);
    }

    pub(super) fn system(&mut self, top: f64) -> Result<f64> {
        let mut hints = Vec::new();
        for (key, width) in [
            ("settings.language.hint", 551.2),
            ("settings.enableWeather.hint", 551.2),
            ("settings.manualCity.hint", 523.2),
            ("settings.exportSettings.hint", 443.2),
            ("settings.importSettings.hint", 443.2),
        ] {
            hints.push(self.wrap_lines(&self.locale.get(key), width, 12.0)?);
        }
        let height = |i: usize| f64::from(u32::try_from(hints[i].len()).unwrap_or_default()) * 18.0;
        let first = 328.0 + height(0) + height(1) + height(2);
        self.card(top, first);
        self.text("settings.language", 254.0, top + 38.0, 551.2, 14.0, TEXT)?;
        self.render_lines(&hints[0], (254.0, top + 61.0), 12.0, 18.0)?;
        let combo = top + 67.0 + height(0);
        self.combo([254.0, combo, 551.2, 44.0], Choice::Language)?;
        self.flag(
            "settings.enableWeather",
            254.0,
            combo + 90.0,
            flag!(enable_weather),
        )?;
        self.render_lines(&hints[1], (254.0, combo + 122.0), 12.0, 18.0)?;
        let city = combo + 147.0 + height(1);
        let bounds = [282.0, city + 21.0, 523.2, 44.0];
        let card_opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = card_opacity
            * self.feedback.dep_opacity(
                "system.manualCity",
                self.editor.data.enable_weather,
                (0.45, 0.240),
            );
        self.branch(282.0, city, 25.0);
        self.text("settings.manualCity", 282.0, city, 523.2, 14.0, TEXT)?;
        self.component(bounds[1], bounds[3], |ui| {
            if ui.editor.data.enable_weather {
                ui.hits.push((bounds, Action::Focus(Entry::City)));
            }
            let focused = ui.editor.input.entry == Some(Entry::City);
            let (hover, focus) = ui.feedback.input_box(
                "entry.city",
                (282.0 + 261.6, city + 43.0 + ui.canvas.target.origin.1),
                focused,
            );
            let border = tint(tint([43; 3], [66, 66, 76], hover), ui.accent, focus);
            let fill = tint([26, 26, 28], [32, 32, 36], hover);
            ui.canvas.fill(bounds, 12.0, border);
            ui.canvas
                .fill([283.0, city + 22.0, 521.2, 42.0], 11.0, fill);
            if focused {
                let line = super::EntryLine::new(ui.canvas.font, ui.editor, Entry::City, bounds)?;
                line.draw(
                    &mut ui.canvas,
                    Some(ui.editor.entry_range()),
                    (ui.accent, TEXT, ui.caret_visible),
                )
            } else {
                ui.canvas.left(
                    &ui.editor.data.manual_city,
                    (296.0, city + 43.0, 495.2),
                    (13.0, TEXT),
                )
            }
        })?;
        self.render_lines(&hints[2], (282.0, city + 83.0), 12.0, 18.0)?;
        self.canvas.target.opacity = card_opacity;
        let backup = top + first + 10.0;
        let second = 194.0
            + height(3)
            + height(4)
            + if self.editor.notices.transfer_status.is_some() {
                22.0
            } else {
                0.0
            };
        self.card(backup, second);
        self.text(
            "settings.section.backup",
            254.0,
            backup + 34.0,
            551.2,
            14.0,
            TEXT,
        )?;
        let mut y = backup + 82.0;
        for (i, key, kind) in [
            (3, "settings.exportSettings", Transfer::Export),
            (4, "settings.importSettings", Transfer::Import),
        ] {
            self.text(key, 254.0, y, 443.2, 14.0, TEXT)?;
            self.render_lines(&hints[i], (254.0, y + 23.0), 12.0, 18.0)?;
            self.button(
                [709.2, y - 19.0 + height(i) / 2.0, 96.0, 38.0],
                &format!("{key}.btn"),
                Action::Transfer(kind),
                false,
            )?;
            y += 62.0 + height(i);
        }
        if let Some(key) = self.editor.notices.transfer_status {
            self.text(
                key,
                254.0,
                backup + second - 24.0,
                551.2,
                12.0,
                [48, 209, 88],
            )?;
        }
        Ok(first + 10.0 + second)
    }

    pub(super) fn privacy(&mut self, top: f64) -> Result<f64> {
        let options = rows(Section::Privacy);
        let mut hints = Vec::with_capacity(options.len());
        let mut height = 0.0;
        for &(key, _) in options {
            let mut text = self.locale.get(&format!("{key}.hint"));
            if key == "settings.privacy.invisible" {
                text.push(' ');
                text.push_str(&self.locale.get(
                    if self.editor.notices.hotkeys.invisible_registered {
                        "settings.privacy.invisible.shortcut"
                    } else {
                        "settings.privacy.invisible.shortcutUnavailable"
                    },
                ));
            }
            let width = if hints.is_empty() { 521.2 } else { 551.2 };
            let lines = self.wrap_lines(&text, width, 12.0)?;
            height += f64::from(u32::try_from(lines.len())?) * 18.0;
            hints.push(lines);
        }
        let local_height = 61.0 + f64::from(u32::try_from(hints[0].len())?) * 18.0;
        let height = height + 61.0 + 12.0 * 72.0 + 3.0 * 27.9333 + 110.0;
        self.card(top, height);
        let local = self.editor.data.enable_local_only_mode;
        self.canvas
            .fill([254.0, top + 13.0, 551.2, local_height], 12.0, [36; 3]);
        self.canvas.fill(
            [255.0, top + 14.0, 549.2, local_height - 2.0],
            11.0,
            [18; 3],
        );
        self.component(top + 21.0, 36.0, |ui| {
            ui.text(options[0].0, 269.0, top + 40.8, 455.0, 14.0, TEXT)?;
            ui.switch(options[0].0, 760.2, top + 39.0, local)?;
            ui.hits.push((
                [269.0, top + 21.0, 521.2, 36.0],
                Action::Toggle(options[0].1.write),
            ));
            Ok(())
        })?;
        self.render_lines(&hints[0], (269.0, top + 71.1), 12.0, 18.0)?;
        let (badge_alpha, badge_scale) = self.feedback.local_only_badge(local);
        let network_opacity = self
            .feedback
            .dep_opacity("privacy.network", !local, (0.35, 0.260));
        let network_start = self.hits.len();
        let mut y = top + local_height + 74.9333;
        for (i, &(key, field)) in options.iter().enumerate().skip(1) {
            if i == 7 {
                self.canvas.target.opacity = 1.0;
                if local {
                    self.hits.truncate(network_start);
                }
            }
            let header = match i {
                1 => Some("settings.privacy.section.network"),
                7 => Some("settings.privacy.section.sensors"),
                9 => Some("settings.privacy.section.storage"),
                _ => None,
            };
            if let Some(header) = header {
                if i > 1 {
                    y += 27.9333;
                }
                self.text(header, 254.0, y - 41.0, 551.2, 10.0, MUTED)?;
                if i == 1 && badge_alpha > 0.001 {
                    self.draw_local_only_pill(y - 41.0, badge_alpha, badge_scale)?;
                }
            }
            if i == 1 {
                self.canvas.target.opacity = network_opacity;
            }
            if key == "settings.privacy.canvas" {
                let data = &self.editor.data;
                self.toggle(
                    key,
                    254.0,
                    y,
                    data.allow_online_canvas && data.enable_spotify_canvas,
                    Action::Canvas,
                )?;
            } else {
                self.flag(key, 254.0, y, field)?;
            }
            y += 72.0 + self.render_lines(&hints[i], (254.0, y + 32.1), 12.0, 18.0)?;
        }
        for (x, key, action, cleared) in [
            (
                254.0,
                "settings.privacy.clearSpotlight",
                Action::ClearHistory,
                self.editor.notices.history_cleared,
            ),
            (
                534.6,
                "settings.privacy.clearLog",
                Action::Cleanup(Cleanup::Log),
                self.editor.notices.log_cleared,
            ),
        ] {
            let (success, alpha) = cleared.map_or((false, 1.0), |at| {
                privacy_feedback(at.elapsed().as_secs_f64() * 1000.0)
            });
            let label = if success {
                "settings.privacy.cleared"
            } else {
                key
            };
            let opacity = self.canvas.target.opacity;
            self.canvas.target.opacity *= alpha;
            self.button([x, y - 12.0, 270.6, 38.0], label, action, false)?;
            self.canvas.target.opacity = opacity;
        }
        Ok(height)
    }

    fn draw_local_only_pill(&mut self, center_y: f64, alpha: f64, scale: f64) -> Result<()> {
        let label = self.locale.get("settings.privacy.localOnly.badge");
        let tw = self.canvas.font.label(&label, 10.0)?.advance / self.canvas.target.scale;
        let w = (tw + 16.0) * scale;
        let h = 18.0 * scale;
        let x = 805.2 - w;
        let y = center_y - h * 0.5;
        let saved = self.canvas.target.opacity;
        self.canvas.target.opacity = saved * alpha;
        let fill = tint([18; 3], self.accent, 0.20);
        let border = tint([28; 3], self.accent, 0.45);
        self.canvas.fill([x, y, w, h], h * 0.5, border);
        self.canvas.fill(
            [x + 1.0, y + 1.0, (w - 2.0).max(0.0), (h - 2.0).max(0.0)],
            (h * 0.5 - 1.0).max(0.0),
            fill,
        );
        self.canvas
            .label(&label, (x + w * 0.5, center_y), (10.0, self.strong))?;
        self.canvas.target.opacity = saved;
        Ok(())
    }

    fn lyrics_providers(&mut self, header: f64, hints: &[String]) -> Result<(f64, f64)> {
        let data = &self.editor.data;
        let opacity = self.canvas.target.opacity;
        let hit_start = self.hits.len();
        let lyrics_op =
            self.feedback
                .dep_opacity("adv.lyrics", data.enable_spotify_lyrics, (0.45, 0.240));
        self.canvas.target.opacity = opacity * lyrics_op;
        self.text(
            "settings.lyrics.providers",
            282.0,
            header + 13.0,
            445.2,
            14.0,
            TEXT,
        )?;
        let mut y = header + 38.0 + self.render_lines(hints, (282.0, header + 36.0), 12.0, 18.0)?;
        let providers = order(data, List::Lyrics);
        self.arrows(
            header + 17.0,
            self.editor.provider,
            providers.len(),
            List::Lyrics,
        );
        let list_start = y;
        let dragging_lyrics = self.editor.dragging_priority(Some(List::Lyrics));
        let sel_y = list_start + 66.0 * f64::from(u32::try_from(self.editor.provider).unwrap_or(0));
        let mode = if dragging_lyrics {
            super::feedback::LyricsBarMode::Hidden
        } else if self.editor.rows.is_some() {
            super::feedback::LyricsBarMode::Reorder
        } else {
            super::feedback::LyricsBarMode::Normal
        };
        let (ind_y, ind_h, ind_op) = self.feedback.lyrics_indicator((sel_y, 62.0), mode);
        if ind_op > 0.001 {
            let saved = self.canvas.target.opacity;
            self.canvas.target.opacity = saved * ind_op;
            self.canvas
                .fill([282.0, ind_y, 523.2, ind_h], 12.0, [32, 33, 34]);
            self.canvas.target.opacity = saved;
        }
        let top_idx = self.editor.row_top_index(List::Lyrics);
        for (index, name) in providers.iter().enumerate() {
            if Some(index) != top_idx {
                self.draw_provider_slot(index, name, y, false)?;
            }
            y += 66.0;
        }
        if let Some(index) = top_idx
            && let Some(name) = providers.get(index)
        {
            let slot_y = list_start + 66.0 * f64::from(u32::try_from(index).unwrap_or(0));
            self.draw_provider_slot(index, name, slot_y, dragging_lyrics)?;
        }
        if !data.enable_spotify_lyrics {
            self.hits.truncate(hit_start);
        }
        self.canvas.target.opacity = opacity;
        Ok((y, lyrics_op))
    }

    pub(super) fn advanced(&mut self, top: f64) -> Result<f64> {
        let data = &self.editor.data;
        let mut hints = Vec::new();
        for (key, width) in [
            ("settings.enableSpotifyLyrics", 551.2),
            ("settings.lyrics.providers", 445.2),
            ("settings.enableSpotifyCanvas", 523.2),
            ("settings.enableYouTubeSubtitles", 551.2),
            ("settings.ignoreYouTubeAutoSubtitles", 523.2),
            ("settings.subtitlePriority", 523.2),
            ("settings.youtubeApi", 551.2),
            ("settings.enableDebugMode", 551.2),
        ] {
            hints.push(self.wrap_lines(&self.locale.get(&format!("{key}.hint")), width, 12.0)?);
        }
        let total = hints.iter().map(Vec::len).sum::<usize>();
        let yt_pose = self.feedback.collapsible_pose(
            super::feedback::CollapsibleKey::YouTubeApiKey,
            data.enable_you_tube_api,
        );
        let key_height = 148.0 * yt_pose.0;
        let height = 2140.0 + key_height + 18.0 * f64::from(u32::try_from(total)?);
        self.card(top, height);
        self.flag(
            "settings.enableSpotifyLyrics",
            254.0,
            top + 43.0,
            flag!(enable_spotify_lyrics),
        )?;
        let header = top + 85.0 + self.render_lines(&hints[0], (254.0, top + 75.0), 12.0, 18.0)?;
        let (mut y, lyrics_op) = self.lyrics_providers(header, &hints[1])?;
        let canvas_row_y = y;
        let enabled = data.enable_spotify_canvas && data.allow_online_canvas;
        let canvas_available = data.enable_spotify_lyrics && !data.enable_local_only_mode;
        self.canvas.target.opacity =
            self.feedback
                .dep_opacity("adv.canvas", canvas_available, (0.45, 0.240));
        self.component(y + 12.0, 36.0, |ui| {
            ui.text(
                "settings.enableSpotifyCanvas",
                282.0,
                y + 31.8,
                444.0,
                14.0,
                TEXT,
            )?;
            ui.switch("settings.enableSpotifyCanvas", 775.2, y + 30.0, enabled)?;
            if canvas_available {
                ui.hits
                    .push(([282.0, y + 12.0, 523.2, 36.0], Action::Canvas));
            }
            Ok(())
        })?;
        y += 70.0 + self.render_lines(&hints[2], (282.0, y + 62.0), 12.0, 18.0)?;
        let hit_start = self.hits.len();
        self.canvas.target.opacity = self.feedback.dep_opacity(
            "adv.canvasBright",
            enabled && canvas_available,
            (0.45, 0.240),
        );
        self.branch(310.0, y + 11.0, 22.0);
        self.slider(
            Slider::Brightness,
            "settings.spotifyCanvasBrightness",
            310.0,
            y,
        )?;
        if !enabled || !canvas_available {
            self.hits.truncate(hit_start);
        }
        self.canvas.target.opacity = lyrics_op;
        self.tree_trunk(
            262.0,
            header - 14.0,
            &[header + 13.0, canvas_row_y + 30.0, y + 114.0, y + 222.0],
        );
        let lyrics_bg_enabled = data.enable_spotify_lyrics || data.enable_you_tube_subtitles;
        self.canvas.target.opacity =
            self.feedback
                .dep_opacity("adv.lyricsBg", lyrics_bg_enabled, (0.45, 0.240));
        let hit_start = self.hits.len();
        self.slider(
            Slider::DarkOverlay,
            "settings.lyricsDarkOverlay",
            282.0,
            y + 103.0,
        )?;
        self.flag(
            "settings.brightenDarkLyricsBackground",
            282.0,
            y + 222.0,
            flag!(brighten_dark_lyrics_background),
        )?;
        if !lyrics_bg_enabled {
            self.hits.truncate(hit_start);
        }
        self.canvas.target.opacity = 1.0;
        y += 308.0;
        self.flag(
            "settings.enableYouTubeSubtitles",
            254.0,
            y,
            flag!(enable_you_tube_subtitles),
        )?;
        y += 90.0 + self.render_lines(&hints[3], (254.0, y + 32.0), 12.0, 18.0)?;
        let hit_start = self.hits.len();
        self.canvas.target.opacity = self.feedback.dep_opacity(
            "adv.subtitles",
            data.enable_you_tube_subtitles,
            (0.45, 0.240),
        );
        let sub_auto_y = y;
        self.flag(
            "settings.ignoreYouTubeAutoSubtitles",
            282.0,
            y,
            flag!(ignore_you_tube_auto_subtitles),
        )?;
        y += 67.0 + self.render_lines(&hints[4], (282.0, y + 32.0), 12.0, 18.0)?;
        self.tree_trunk(262.0, sub_auto_y - 22.0, &[sub_auto_y, y]);
        self.text("settings.subtitlePriority", 282.0, y, 523.2, 14.0, TEXT)?;
        y += 23.0 + self.render_lines(&hints[5], (282.0, y + 23.0), 12.0, 18.0)?;
        y = self.subtitle_rows(282.0, y)?;
        if !data.enable_you_tube_subtitles {
            self.hits.truncate(hit_start);
        }
        self.canvas.target.opacity = 1.0;
        y += 52.0;
        self.flag("settings.youtubeApi", 254.0, y, flag!(enable_you_tube_api))?;
        y += 82.0 + self.render_lines(&hints[6], (254.0, y + 32.0), 12.0, 18.0)?;
        let yt_top = y - 20.0;
        if yt_pose.0 > 0.001 && yt_pose.1 > 0.001 {
            let saved = self.canvas.target.opacity;
            self.canvas.target.opacity = saved * yt_pose.1;
            self.branch(282.0, yt_top + yt_pose.2 + 2.0, 18.0 * yt_pose.0);
            self.canvas.target.opacity = saved;
        }
        y += self.collapsible_group(
            super::feedback::CollapsibleKey::YouTubeApiKey,
            (yt_top, 560.0, 148.0),
            data.enable_you_tube_api,
            |ui| ui.youtube_field(yt_top),
        )?;
        self.flag(
            "settings.enableDebugMode",
            254.0,
            y,
            flag!(enable_debug_mode),
        )?;
        self.render_lines(&hints[7], (254.0, y + 32.0), 12.0, 18.0)?;
        Ok(height)
    }

    fn draw_provider_slot(
        &mut self,
        index: usize,
        name: &str,
        base_y: f64,
        lifted: bool,
    ) -> Result<()> {
        let (offset, lift_scale) = self.editor.row_pose(List::Lyrics, index);
        let top = base_y + offset;
        self.component(top, 62.0, |ui| {
            if top + 62.0 >= ui.top && top + ui.canvas.target.origin.1 <= super::CONTENT_END {
                ui.provider_row(index, name, top, (lift_scale, lifted))?;
            } else {
                ui.hits.push((
                    [282.0, top, 523.2, 62.0],
                    Action::Priority(List::Lyrics, index),
                ));
            }
            Ok(())
        })
    }

    fn subtitle_rows(&mut self, x: f64, y: f64) -> Result<f64> {
        let keys = order(&self.editor.data, List::Subtitles);
        let top_idx = self.editor.row_top_index(List::Subtitles);
        let dragging = self.editor.dragging_priority(Some(List::Subtitles));
        for (index, key) in keys.iter().enumerate() {
            if Some(index) != top_idx {
                let row_y = y + 48.0 * f64::from(u32::try_from(index).unwrap_or(0));
                self.draw_subtitle_row(x, row_y, index, (key, false))?;
            }
        }
        if let Some(index) = top_idx
            && let Some(key) = keys.get(index)
        {
            let row_y = y + 48.0 * f64::from(u32::try_from(index).unwrap_or(0));
            self.draw_subtitle_row(x, row_y, index, (key, dragging))?;
        }
        Ok(y + 48.0 * f64::from(u32::try_from(keys.len()).unwrap_or(0)))
    }

    fn draw_subtitle_row(
        &mut self,
        x: f64,
        base_y: f64,
        index: usize,
        (key, lifted): (&str, bool),
    ) -> Result<()> {
        let width = self.control_right - x;
        let (offset, scale) = self.editor.row_pose(List::Subtitles, index);
        self.component(base_y + offset, 44.0, |ui| {
            let y = base_y + offset;
            let pad = width * (scale - 1.0) / 2.0;
            let rect = [
                x - pad,
                y - 22.0 * (scale - 1.0),
                width * scale,
                44.0 * scale,
            ];
            let border = if lifted {
                tint([60, 60, 66], ui.accent, 0.45)
            } else {
                [36, 36, 40]
            };
            let bg = if lifted { [34, 34, 38] } else { [26; 3] };
            ui.canvas.fill(rect, 8.0, border);
            ui.canvas.fill(
                [rect[0] + 1.0, rect[1] + 1.0, rect[2] - 2.0, rect[3] - 2.0],
                7.0,
                bg,
            );
            ui.text(
                &format!("settings.subtitleMode.{key}"),
                x + 28.0 - pad,
                y + 22.0,
                400.0,
                14.0,
                TEXT,
            )?;
            ui.hits.push((
                [x, y, width - 75.2, 44.0],
                Action::Priority(List::Subtitles, index),
            ));
            ui.arrows(y + 22.0, index, 3, List::Subtitles);
            Ok(())
        })
    }

    fn youtube_field(&mut self, top: f64) -> Result<()> {
        self.text("settings.youtubeApiKey", 282.0, top, 523.2, 14.0, TEXT)?;
        self.wrapped(
            "settings.youtubeApiKey.hint",
            282.0,
            top + 23.0,
            523.2,
            12.0,
            18.0,
        )?;
        self.field(Entry::Youtube, top + 44.0)?;
        if let Some(status) = self.editor.youtube_status() {
            let color = match status {
                "settings.youtubeApi.statusValid" => [48, 209, 88],
                "settings.youtubeApi.statusUnexpectedLength" => [255, 214, 10],
                _ => [255, 69, 58],
            };
            self.text(status, 282.0, top + 108.0, 523.2, 12.0, color)?;
        }
        Ok(())
    }

    fn provider_row(
        &mut self,
        index: usize,
        name: &str,
        y: f64,
        (lift_scale, lifted): (f64, bool),
    ) -> Result<()> {
        let selected = index == self.editor.provider;
        let center = (282.0 + 261.6, y + 31.0 + self.canvas.target.origin.1);
        let (hover, button, focused) = self.feedback.lyrics_row_press(name, center);
        let scale = lift_scale * button.scale;
        let origin = self.canvas.target.origin;
        if !lifted {
            self.canvas.target.origin = button.point(origin);
        }
        let row = crate::motion::ButtonTransform::scaled(scale);
        let rect = row.rect([282.0, y, 523.2, 62.0]);
        let [_, _, sw, sh] = rect;
        let radius = row.radius(12.0);
        let opacity = self.canvas.target.opacity;
        if lifted {
            self.canvas
                .fill(rect, radius, tint([76, 76, 84], self.accent, 0.35));
            self.canvas.fill(
                [rect[0] + 1.0, rect[1] + 1.0, sw - 2.0, sh - 2.0],
                radius - 1.0,
                [36, 37, 40],
            );
        }
        let hi = hover.max(f64::from(focused));
        if hi > 0.0 {
            self.canvas.target.opacity = opacity * hi * (14.0 / 255.0);
            self.canvas.fill(rect, radius, WHITE);
        }
        self.canvas.target.opacity = opacity;
        self.canvas.left(
            &(index + 1).to_string(),
            (294.0, y + 33.0, 26.0),
            (14.0, if index == 0 { self.strong } else { MUTED }),
        )?;
        self.canvas.left(
            name,
            (320.0, y + 23.0, 445.2),
            (14.0, if selected { self.strong } else { TEXT }),
        )?;
        let provider = match name {
            "BiniLyrics" | "BetterLyrics" | "Unison" => "amll",
            "BetterLyrics Portato" => "qqmusic",
            "PaxSenix" | "PaxSenix: Musixmatch" | "LyricsPlus" | "SimpMusic" | "Musixmatch" => {
                "lrcmux"
            }
            "KuGou" => "kugou",
            "Qobuzify" => "",
            _ => "lrclib",
        };
        if !provider.is_empty() {
            self.wrapped(
                &format!("settings.lyrics.provider.{provider}.desc"),
                320.0,
                y + 44.0,
                445.2,
                12.0,
                18.0,
            )?;
        }
        let grip = if selected {
            self.strong
        } else {
            tint([100, 106, 112], TEXT, hi)
        };
        for dy in [28.0, 31.0, 34.0] {
            self.canvas.fill([779.0, y + dy, 12.0, 1.2], 0.0, grip);
        }
        self.canvas.target.origin = origin;
        self.hits.push((
            [282.0, y, 523.2, 62.0],
            Action::Priority(List::Lyrics, index),
        ));
        Ok(())
    }

    fn measure_preset_row(&mut self, id: i32, desc: &str) -> Result<(f64, f64, Vec<String>)> {
        let status = self.locale.get("settings.performance.preset.active");
        let mut reserved = self.canvas.font.label(&status, 12.0)?.advance;
        if id == vnotch_core::perf::PERF_SELECTION_BACKUP {
            let restore = self.locale.get("settings.performance.preset.rollback");
            reserved = reserved.max(self.canvas.font.label(&restore, 12.0)?.advance);
        }
        let width = 496.2 - reserved / self.canvas.target.scale;
        let lines = self.wrap_lines(desc, width, 12.0)?;
        let h = 46.0 + 18.0 * f64::from(u32::try_from(lines.len())?);
        Ok((width, h, lines))
    }

    fn presets(&mut self, top: f64) -> Result<f64> {
        use vnotch_core::perf::{
            PERF_PRESET_BALANCED, PERF_PRESET_ECO, PERF_PRESET_EVERYDAY, PERF_PRESET_HIGH_END,
            PERF_SELECTION_BACKUP,
        };
        self.text(
            "settings.performance.presets",
            254.0,
            top + 37.6,
            551.2,
            14.0,
            TEXT,
        )?;
        let lines = self.wrapped(
            "settings.performance.presets.hint",
            254.0,
            top + 61.0,
            551.2,
            12.0,
            18.0,
        )?;
        let mut y = top + 65.0 + lines;
        let mut entries = Vec::with_capacity(5);
        if let Some(time) = &self.editor.notices.backup_time {
            let desc = self
                .locale
                .get("settings.performance.preset.backup.desc")
                .replace("{0}", time);
            let (w, h, wrapped) = self.measure_preset_row(PERF_SELECTION_BACKUP, &desc)?;
            entries.push((
                PERF_SELECTION_BACKUP,
                "settings.performance.preset.backup".to_owned(),
                y,
                h,
                w,
                wrapped,
                true,
            ));
            y += h + 17.0;
        }
        for (id, suffix) in [
            (PERF_PRESET_ECO, "eco"),
            (PERF_PRESET_EVERYDAY, "everyday"),
            (PERF_PRESET_BALANCED, "balanced"),
            (PERF_PRESET_HIGH_END, "high"),
        ] {
            let key = format!("settings.performance.preset.{suffix}");
            let desc = self.locale.get(&format!("{key}.desc"));
            let (w, h, wrapped) = self.measure_preset_row(id, &desc)?;
            entries.push((id, key, y, h, w, wrapped, false));
            y += h + 4.0;
        }
        let active_box = entries
            .iter()
            .find(|e| e.0 == self.editor.active_preset)
            .map(|e| (e.2, e.3));
        if self.canvas.target.clip.bottom > self.canvas.target.clip.top {
            let target = active_box.unwrap_or((top + 65.0 + lines, 64.0));
            let (ind_y, ind_h, ind_op) =
                self.feedback.preset_indicator(target, active_box.is_some());
            if ind_op > 0.001 {
                let saved = self.canvas.target.opacity;
                self.canvas.target.opacity = saved * ind_op * 0.10;
                self.canvas
                    .fill([254.0, ind_y, 551.2, ind_h], 10.0, self.accent);
                self.canvas.target.opacity = saved;
            }
        }
        for (id, key, row_y, h, width, wrapped, is_backup) in entries {
            self.preset_row_measured(row_y, h, id, (&key, width, &wrapped, is_backup))?;
            if is_backup {
                self.canvas
                    .fill([258.0, row_y + h + 8.0, 543.2, 1.0], 0.0, [25; 3]);
            }
        }
        if let Some(status) = self.editor.notices.profile_status {
            self.text(status, 254.0, y + 14.0, 551.2, 12.0, self.strong)?;
            y += 36.0;
        }
        Ok(y)
    }

    pub(super) fn performance(&mut self, top: f64) -> Result<f64> {
        self.card(top, self.card_height);
        let mut y = self.presets(top)? + 57.0;
        self.flag(
            "settings.animationFps.auto",
            254.0,
            y,
            flag!(auto_animation_fps),
        )?;
        let d = &self.editor.data;
        let disabled = d.auto_animation_fps;
        let hits = self.hits.len();
        self.canvas.target.opacity =
            self.feedback
                .dep_opacity("perf.manualFps", !disabled, (0.43, 0.240));
        self.branch(282.0, y + 43.0, 23.0);
        self.slider(Slider::Fps, "settings.animationFps", 282.0, y + 32.0)?;
        self.canvas.target.opacity = 1.0;
        if disabled {
            self.hits.truncate(hits);
        }
        y += 199.0;
        for &(key, field) in rows(Section::Performance) {
            self.flag(key, 254.0, y, field)?;
            y += 72.0 + self.wrapped(&format!("{key}.hint"), 254.0, y + 32.0, 551.2, 12.0, 18.0)?;
        }
        self.text("settings.gpuPreference", 254.0, y, 551.2, 14.0, TEXT)?;
        let gpu_hint = self.wrapped(
            "settings.gpuPreference.hint",
            254.0,
            y + 23.0,
            551.2,
            12.0,
            18.0,
        )?;
        let note_y = y + 25.0 + gpu_hint;
        let note_lines = self.wrap_lines(
            &self.locale.get("settings.gpuPreference.restartNote"),
            551.2,
            11.5,
        )?;
        let note_h =
            self.draw_colored_lines(&note_lines, (254.0, note_y), (11.5, 16.0), [255, 159, 10])?;
        let gpu_combo = note_y + (note_h - 4.0).max(12.0);
        self.combo([254.0, gpu_combo, 200.0, 44.0], Choice::Gpu)?;
        y = gpu_combo + 83.0;
        self.text("settings.processPriority", 254.0, y, 551.2, 14.0, TEXT)?;
        let pri_hint = self.wrapped(
            "settings.processPriority.hint",
            254.0,
            y + 23.0,
            551.2,
            12.0,
            18.0,
        )?;
        let pri_combo = y + 30.0 + pri_hint;
        self.combo([254.0, pri_combo, 200.0, 44.0], Choice::Priority)?;
        Ok(pri_combo + 80.0 - top)
    }

    fn devices(&mut self, top: f64) -> Result<()> {
        let mut y = top + 38.0;
        for (kind, key) in [
            (Choice::Monitor, "settings.activeMonitor"),
            (Choice::Camera, "settings.camera"),
            (Choice::Speaker, "settings.visualizerAudio"),
        ] {
            self.text(key, 254.0, y, 568.0, 14.0, TEXT)?;
            self.text(&format!("{key}.hint"), 254.0, y + 23.0, 568.0, 12.0, MUTED)?;
            self.combo([254.0, y + 39.0, 568.0, 44.0], kind)?;
            y += 124.0;
        }
        Ok(())
    }

    fn combo(&mut self, bounds: crate::canvas::Rect, kind: Choice) -> Result<()> {
        let disabled = match kind {
            Choice::Battery => !self.editor.data.show_battery_indicator,
            Choice::Provider | Choice::Opening => !self.editor.data.enable_spotlight,
            Choice::Model
            | Choice::CustomPrompt
            | Choice::Source
            | Choice::Target
            | Choice::Currency => !self.editor.data.enable_live_translation,
            _ => false,
        };
        self.component(bounds[1], bounds[3], |ui| {
            ui.draw_combo(bounds, kind, disabled)
        })
    }

    fn draw_combo(
        &mut self,
        bounds: crate::canvas::Rect,
        kind: Choice,
        disabled: bool,
    ) -> Result<()> {
        let (options, selected) = kind.options(self.editor, self.locale);
        let [x, y, w, h] = bounds;
        if matches!(
            kind,
            Choice::Idle | Choice::ClockStyle | Choice::Skin | Choice::Opening | Choice::Provider
        ) && (2..=4).contains(&options.len())
            && let Some(index) = selected
        {
            let mut width = 100.0;
            for label in &options {
                width = f64::max(
                    width,
                    self.canvas.font.label(label, 12.8)?.advance / self.canvas.target.scale + 24.0,
                );
            }
            width *= crate::canvas::layout_count(options.len());
            if width <= w {
                let first = self.hits.len();
                let opacity = self.canvas.target.opacity;
                if disabled {
                    self.canvas.target.opacity *= 0.45;
                }
                let result = self.segmented(choice_key(kind), [x, y, w, h], &options, index, |i| {
                    Action::Select(kind, i)
                });
                if disabled {
                    self.hits.truncate(first);
                    self.canvas.target.opacity = opacity;
                }
                return result;
            }
        }
        let value = selected
            .and_then(|idx| options.get(idx))
            .cloned()
            .unwrap_or_else(|| match kind {
                Choice::Monitor => self.locale.get("settings.display.disconnected"),
                _ => String::new(),
            });
        let opacity = self.canvas.target.opacity;
        if disabled {
            self.canvas.target.opacity *= 0.45;
        }
        let open = self
            .editor
            .input
            .dropdown
            .is_some_and(|popup| popup.kind == kind);
        let (hover, press, focused, open_t, button) = if disabled {
            (0.0, 0.0, false, f64::from(open), Default::default())
        } else {
            self.feedback.combo(
                choice_key(kind),
                (x + w * 0.5, y + h * 0.5 + self.canvas.target.origin.1),
                open,
            )
        };
        let background = if open || focused {
            [36; 3]
        } else {
            [25, 25, 28]
        };
        let drawn = button.rect(bounds);
        let [x, y, w, h] = drawn;
        let radius = button.radius(12.0);
        self.canvas.group(drawn, |canvas| {
            canvas.fill(drawn, radius, [43; 3]);
            if open {
                canvas.fill([x, y + h * 0.5, w, h * 0.5], 0.0, [43; 3]);
                canvas.fill([x + 1.0, y + h * 0.5, w - 2.0, h * 0.5], 0.0, background);
            }
            canvas.glass_pill(
                [x + 1.0, y + 1.0, w - 2.0, h - 1.0],
                radius - 1.0,
                (background, if open { 0.0 } else { press }),
            );
            if hover > 0.0 {
                let prev = canvas.target.opacity;
                canvas.target.opacity = prev * hover * (12.0 / 255.0);
                canvas.fill([x + 1.0, y + 1.0, w - 2.0, h - 2.0], radius - 1.0, WHITE);
                canvas.target.opacity = prev;
            }
        });
        let scale = button.scale;
        self.canvas
            .left(&value, (x + 14.0, y + h * 0.5, w - 52.0), (12.0, TEXT))?;
        let angle = open_t * std::f64::consts::PI;
        let chevron = rotated_chevron(
            (x + w - 19.0, y + h * 0.5),
            [
                [-4.0 * scale, -2.0 * scale],
                [0.0, 2.0 * scale],
                [4.0 * scale, -2.0 * scale],
            ],
            angle,
        );
        let chev_ink = tint(
            [200, 209, 221],
            WHITE,
            hover.max(open_t).max(f64::from(focused)),
        );
        self.canvas.stroke_polyline(&chevron, 1.6, chev_ink);
        self.canvas.target.opacity = opacity;
        if !disabled && !options.is_empty() {
            self.hits.push((bounds, Action::Dropdown(kind)));
        }
        Ok(())
    }

    fn preset_row_measured(
        &mut self,
        y: f64,
        h: f64,
        id: i32,
        (key, width, lines, is_backup): (&str, f64, &[String], bool),
    ) -> Result<()> {
        let mut title = self.locale.get(key);
        if id == self.editor.recommended {
            title.push_str(" · ");
            title.push_str(&self.locale.get("settings.performance.preset.recommended"));
        }
        let active = self.editor.active_preset == id;
        let kind = if is_backup {
            super::feedback::PresetKind::Backup
        } else {
            super::feedback::PresetKind::Regular
        };
        self.component(y, h, |ui| {
            let center = (529.6, y + h * 0.5 + ui.canvas.target.origin.1);
            let measured = ui.canvas.target.clip.bottom > ui.canvas.target.clip.top;
            let (hover, press, focused, selected, button) = if measured {
                ui.feedback.preset(key, center, active)
            } else {
                (0.0, 0.0, false, f64::from(active), Default::default())
            };
            let extra = ui.feedback.preset_row_extra(id, active, kind);
            let bounds = button.rect([254.0, y + extra.enter_y, 551.2, h]);
            let [_, ry, sw, sh] = bounds;
            let opacity = ui.canvas.target.opacity * extra.enter_alpha;
            ui.canvas.target.opacity = opacity;
            let hi = hover.max(f64::from(focused));
            if hi > 0.0 {
                ui.canvas.target.opacity = opacity * hi * 0.055;
                ui.canvas.fill(bounds, button.radius(10.0), WHITE);
            }
            if press > 0.0 {
                ui.canvas.target.opacity = opacity * press * 0.08;
                ui.canvas.fill(bounds, button.radius(10.0), ui.accent);
            }
            ui.canvas.target.opacity = opacity;
            ui.canvas.left(
                &title,
                (bounds[0] + 28.0, ry + 23.9, width),
                (13.5, if active { ui.strong } else { TEXT }),
            )?;
            ui.draw_lines(lines, (bounds[0] + 28.0, ry + 45.1), 12.0, 18.0)?;
            if selected > 0.0 {
                let bar_h = (sh - 26.0).max(0.0) * extra.accent_scale;
                let bar_y = bounds[1] + (sh - bar_h) * 0.5;
                ui.canvas.target.opacity = opacity * selected;
                ui.canvas
                    .fill([bounds[0] + 13.0, bar_y, 3.0, bar_h], 1.5, ui.accent);
                ui.canvas.target.opacity = opacity;
            }
            if selected > 0.001 {
                let status = ui.locale.get("settings.performance.preset.active");
                let rw = ui.canvas.font.label(&status, 12.0)?.advance / ui.canvas.target.scale;
                ui.canvas.target.opacity = opacity * selected;
                ui.canvas.left(
                    &status,
                    (
                        bounds[0] + sw - 15.0 - rw + extra.active_x,
                        ry + h * 0.5,
                        rw + 0.1,
                    ),
                    (12.0, ui.strong),
                )?;
            }
            if is_backup && 1.0 - selected > 0.001 {
                let rb = ui.locale.get("settings.performance.preset.rollback");
                let rw = ui.canvas.font.label(&rb, 12.0)?.advance / ui.canvas.target.scale;
                ui.canvas.target.opacity = opacity * (1.0 - selected);
                ui.canvas.left(
                    &rb,
                    (
                        bounds[0] + sw - 15.0 - rw + extra.rollback_x,
                        ry + h * 0.5,
                        rw + 0.1,
                    ),
                    (12.0, ui.strong),
                )?;
            }
            ui.canvas.target.opacity = opacity;
            ui.hits.push(([254.0, y, 551.2, h], Action::Preset(id)));
            Ok(())
        })
    }

    fn flag(&mut self, key: &str, x: f64, y: f64, field: Flag) -> Result<()> {
        let checked = (field.read)(&self.editor.data);
        self.toggle(key, x, y, checked, Action::Toggle(field.write))
    }

    fn toggle(&mut self, key: &str, x: f64, y: f64, checked: bool, action: Action) -> Result<()> {
        self.component(y - 18.0, 36.0, |ui| {
            ui.text(key, x, y + 1.8, ui.control_right - x - 80.0, 15.5, WHITE)?;
            ui.switch(key, ui.control_right - 30.0, y, checked)?;
            ui.hits
                .push(([x, y - 18.0, ui.control_right - x, 36.0], action));
            Ok(())
        })
    }

    fn switch(&mut self, key: &str, x: f64, y: f64, checked: bool) -> Result<()> {
        let center = (x, y + self.canvas.target.origin.1);
        let ([offset, stretch, lift, on], hover, focused) =
            self.feedback.switch(key, center, checked);
        if focused {
            self.canvas
                .fill([x - 32.0, y - 15.5, 64.0, 31.0], 15.5, self.accent);
            self.canvas
                .fill([x - 30.5, y - 14.0, 61.0, 28.0], 14.0, self.card_fill);
        }
        let track = tint(self.card_fill, WHITE, 0.21 + 0.05 * hover);
        self.canvas.fill(
            [x - 30.0, y - 13.5, 60.0, 27.0],
            13.5,
            tint(track, [52, 199, 89], on),
        );
        let width = (36.0 + 14.8 * lift) * stretch;
        let height = (23.0 + 10.8 * lift) / stretch;
        let knob = [
            x - 10.0 + offset - width * 0.5,
            y - height * 0.5,
            width,
            height,
        ];
        self.glass_thumb(knob, lift)
    }

    fn glass_thumb(&mut self, knob: Rect, lift: f64) -> Result<()> {
        let height = knob[3];
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity *= 1.0 - 0.78 * lift.min(1.0);
        self.canvas.glass_pill(knob, height * 0.5, (WHITE, 0.35));
        self.canvas.target.opacity = opacity;
        self.button_lens(knob, lift.min(1.0))
    }

    fn segmented(
        &mut self,
        key: &str,
        bounds: Rect,
        labels: &[String],
        selected: usize,
        action: impl Fn(usize) -> Action,
    ) -> Result<()> {
        use crate::canvas::layout_count;
        let [x, y, width, h] = bounds;
        let step = width / layout_count(labels.len());
        let cy = y + h * 0.5;
        let center = (x + width * 0.5, cy + self.canvas.target.origin.1);
        let [offset, stretch, lift, _] = self.feedback.segment(
            key,
            center,
            step,
            width - step,
            layout_count(selected) * step,
        );
        let track = tint(self.card_fill, WHITE, 0.09);
        self.canvas.fill([x, cy - 17.0, width, 34.0], 17.0, track);
        let mut texts = Vec::with_capacity(labels.len());
        for (i, label) in labels.iter().enumerate() {
            let left = x + layout_count(i) * step;
            let cx = left + step * 0.5;
            let cell = [left, y, step, h];
            self.hits.push((cell, action(i)));
            let (hover, _, focused, _, _) =
                self.feedback
                    .choice(&format!("{key}.{i}"), (cx, center.1), selected == i);
            if focused && self.feedback.segment_focus() {
                self.canvas
                    .glass_outline([left, cy - 17.0, step, 34.0], 17.0, TEXT);
            }
            let text = self.canvas.trimmed(label, step - 12.0, 12.8)?;
            self.canvas
                .label(&text, (cx, cy), (12.8, tint(MUTED, TEXT, hover)))?;
            texts.push((text, cx));
        }
        let w = (step + lift * (step * 0.07 + 2.8)) * stretch;
        let rest = 34.0
            - 2.0 * (0.5 * self.canvas.target.scale).round().max(1.0) / self.canvas.target.scale;
        let height = (rest + lift * (44.36 - rest)) / stretch;
        let lens = [
            x + step * 0.5 + offset - w * 0.5,
            cy - height * 0.5,
            w,
            height,
        ];
        let face = tint(track, WHITE, 0.145 * (1.0 - lift.min(1.0)));
        let size = 12.8 + 1.92 * f32::from(crate::render::byte(lift.min(1.0) * 255.0)) / 255.0;
        self.canvas.lens(lens, lift, |canvas| {
            canvas.fill(lens, height * 0.5, face);
            for (text, cx) in texts {
                if (cx - lens[0] - w * 0.5).abs() < (w + step) * 0.5 {
                    canvas.label(&text, (cx, cy), (size, WHITE))?;
                    canvas.label(&text, (cx + 0.3, cy), (size, WHITE))?;
                }
            }
            Ok(())
        })
    }

    pub(super) fn appearance(&mut self, start: f64) -> Result<f64> {
        self.card(start, self.card_height);
        let d = &self.editor.data;
        let name = self
            .locale
            .get(&format!("settings.accentColor.{}", d.accent_color));
        let width = self.canvas.font.label(&name, 12.0)?.advance / self.canvas.target.scale;
        self.component(start + 23.1, 18.0, |ui| {
            ui.canvas.left(
                &name,
                (805.2 - width, start + 32.1, width + 0.1),
                (12.0, ui.strong),
            )?;
            Ok(())
        })?;
        self.text(
            "settings.accentColor",
            254.0,
            start + 38.0,
            400.0,
            14.0,
            TEXT,
        )?;
        self.text(
            "settings.accentColor.hint",
            254.0,
            start + 61.0,
            551.2,
            12.0,
            MUTED,
        )?;
        self.swatches(0, start + 101.0)?;
        self.text(
            "settings.notchFill",
            254.0,
            start + 166.0,
            551.2,
            14.0,
            TEXT,
        )?;
        self.text(
            "settings.notchFill.hint",
            254.0,
            start + 189.0,
            551.2,
            12.0,
            MUTED,
        )?;
        let fill_err = self.swatches(1, start + 229.0)?;
        let border_y = start + 355.0 + fill_err;
        self.flag(
            "settings.notchBorder",
            254.0,
            border_y,
            flag!(enable_notch_border),
        )?;
        let mut y = border_y + 68.0 + self.border_options(border_y + 18.0)?;
        self.flag(
            "settings.dynamicIslandMode",
            254.0,
            y,
            flag!(enable_dynamic_island_mode),
        )?;
        self.component(y + 22.0, 18.0, |ui| {
            ui.text(
                "settings.dynamicIslandMode.hint",
                254.0,
                y + 32.0,
                551.2,
                12.0,
                MUTED,
            )
        })?;
        y += 78.0;
        let island_enabled = d.enable_dynamic_island_mode;
        let saved_opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = saved_opacity
            * self
                .feedback
                .dep_opacity("appearance.islandSize", island_enabled, (0.4, 0.240));
        let island_hits = self.hits.len();
        self.tree_trunk(262.0, y - 14.0, &[y + 11.0, y + 130.0]);
        for (slider, key) in [
            (Slider::IslandWidth, "settings.dynamicIslandWidth"),
            (Slider::IslandHeight, "settings.dynamicIslandHeight"),
        ] {
            self.slider(slider, key, 282.0, y)?;
            y += if slider == Slider::IslandWidth {
                119.0
            } else {
                123.0
            };
        }
        if !island_enabled {
            self.hits.truncate(island_hits);
        }
        self.canvas.target.opacity = saved_opacity;
        for (slider, key) in [
            (Slider::Width, "settings.width"),
            (Slider::Height, "settings.height"),
            (Slider::Radius, "settings.cornerRadius"),
            (Slider::Opacity, "settings.opacity"),
        ] {
            self.slider(slider, key, 254.0, y)?;
            y += 123.0;
        }
        y = self.tabs(y)?;
        for (kind, key) in [
            (Choice::Idle, "settings.idleWidget"),
            (Choice::Expanded, "settings.expandedWidget"),
            (Choice::ClockStyle, "settings.clockPageStyle"),
        ] {
            let hint = self
                .locale
                .get(&format!("{key}.hint"))
                .replace("{0}", &self.locale.get("settings.nav.system"))
                .replace("{1}", &self.locale.get("settings.nav.privacy"));
            if kind == Choice::ClockStyle {
                let (labels, selected) = kind.options(self.editor, self.locale);
                let mut fits = true;
                for label in &labels {
                    fits &= self.canvas.font.label(label, 12.8)?.advance / self.canvas.target.scale
                        <= 88.0;
                }
                if fits && let Some(index) = selected {
                    let title = self.wrap_lines(&self.locale.get(key), 245.2, 15.5)?;
                    let lines = self.wrap_lines(&hint, 245.2, 12.5)?;
                    let title_height = crate::canvas::layout_count(title.len()) * 19.0;
                    let height =
                        29.0 + title_height + crate::canvas::layout_count(lines.len()) * 16.0;
                    self.component(y, height, |ui| {
                        ui.canvas.fill(
                            [247.0, y, 565.2, 1.0],
                            0.0,
                            tint(ui.card_fill, WHITE, 0.08),
                        );
                        ui.draw_colored_lines(&title, (247.0, y + 22.5), (15.5, 19.0), WHITE)?;
                        ui.draw_lines(&lines, (247.0, y + 24.0 + title_height), 12.5, 16.0)?;
                        ui.segmented(
                            choice_key(kind),
                            [512.2, y + height * 0.5 - 17.0, 300.0, 34.0],
                            &labels,
                            index,
                            |i| Action::Select(kind, i),
                        )
                    })?;
                    y += height;
                    continue;
                }
            }
            self.text(key, 254.0, y + 13.0, 551.2, 15.5, WHITE)?;
            y += 42.0 + self.wrap_value(&hint, 254.0, y + 35.0, 551.2, 12.5, 18.0)?;
            self.combo([254.0, y, 551.2, 44.0], kind)?;
            y += 44.0;
            if kind == Choice::Idle {
                y += self.idle_options(y)?;
            }
            y += 32.0;
        }
        let blur_art_enabled = d.enable_blur_effects && d.show_media_art_background;
        for (key, x, field) in [
            (
                "settings.mediaArtBackground",
                254.0,
                flag!(show_media_art_background),
            ),
            (
                "settings.enableSubjectBlur",
                282.0,
                flag!(enable_subject_blur),
            ),
            ("settings.enableSmartCrop", 254.0, flag!(enable_smart_crop)),
        ] {
            y += if x > 254.0 { 8.0 } else { 4.0 };
            let disabled = key == "settings.enableSubjectBlur" && !blur_art_enabled;
            let opacity = self.canvas.target.opacity;
            let hit_start = self.hits.len();
            if key == "settings.enableSubjectBlur" {
                self.canvas.target.opacity = opacity
                    * self.feedback.dep_opacity(
                        "appearance.subjectBlur",
                        blur_art_enabled,
                        (0.45, 0.240),
                    );
                self.branch(282.0, y + 18.0, 26.0);
            }
            y += self.grouped_flag(key, field, x, y, true)?;
            if disabled {
                self.hits.truncate(hit_start);
            }
            self.canvas.target.opacity = opacity;
        }
        let opacity = self.canvas.target.opacity;
        let hit_start = self.hits.len();
        self.canvas.target.opacity = opacity
            * self
                .feedback
                .dep_opacity("appearance.blurBright", blur_art_enabled, (0.45, 0.240));
        y +=
            4.0 + self.slider(
                Slider::BlurBrightness,
                "settings.blurBrightness",
                254.0,
                y + 4.0,
            )? + 28.0;
        if !blur_art_enabled {
            self.hits.truncate(hit_start);
        }
        self.canvas.target.opacity = opacity;
        Ok(y - start)
    }

    fn tab_icon(&mut self, index: usize, center: (f64, f64), scale: f64) -> Result<()> {
        self.canvas.icon(
            (self.icons, 20 + u32::try_from(index)?),
            center,
            (scale, 0.0, WHITE),
        );
        Ok(())
    }

    fn draw_tab_slot(
        &mut self,
        slot: usize,
        key: &str,
        (y, width): (f64, f64),
        (visible, lifted): (&[&str], bool),
    ) -> Result<()> {
        let d = &self.editor.data;
        let labels = [
            "nav.media",
            "nav.clipboard",
            "nav.timer",
            "nav.audio",
            "nav.camera",
            "nav.aiUsage",
            "nav.notes",
        ];
        let Some(i) = SUPPORTED_NAV_TAB_KEYS
            .iter()
            .position(|k| k.eq_ignore_ascii_case(key))
        else {
            return Ok(());
        };
        let checked = match i {
            0 => true,
            4 => !d.hide_camera,
            _ => visible.iter().any(|v| v.eq_ignore_ascii_case(key)),
        };
        let (offset, scale) = self.editor.row_pose(List::Tabs, slot);
        let ry = y + offset;
        self.component(ry - 19.0, 38.0, |ui| {
            let (rw, rh) = ((width - 20.0) * scale, 38.0 * scale);
            let rect = [264.0 + (width - 20.0 - rw) * 0.5, ry - rh * 0.5, rw, rh];
            let border = if lifted {
                tint([76; 3], ui.accent, 0.45)
            } else {
                [40; 3]
            };
            let bg = if lifted { [42, 42, 46] } else { [32; 3] };
            ui.canvas.fill(rect, 8.0, border);
            ui.canvas
                .fill([rect[0] + 1.0, rect[1] + 1.0, rw - 2.0, rh - 2.0], 7.0, bg);
            ui.tab_icon(i, (344.5, ry), 0.89)?;
            ui.canvas.menu_text(
                &ui.locale.get(labels[i]),
                (359.0, ry, width - 172.0),
                (14.0, TEXT),
            )?;
            let opacity = ui.canvas.target.opacity;
            if i == 0 {
                ui.canvas.target.opacity *= 0.45;
            }
            ui.switch(labels[i], 301.0, ry, checked)?;
            ui.canvas.target.opacity = opacity;
            if i != 0 {
                let toggle_w = (ui.control_right - 58.0 - 270.0).max(62.0);
                ui.hits
                    .push(([270.0, ry - 18.0, toggle_w, 36.0], Action::Tab(i)));
            }
            let x = ui.control_right - 37.0;
            let grip = [x - 17.0, ry - 13.0, 34.0, 26.0];
            ui.canvas.fill(grip, 6.0, [45; 3]);
            for dy in [-3.0, 0.0, 3.0] {
                ui.canvas.fill([x - 6.0, ry + dy, 12.0, 1.4], 0.7, [155; 3]);
            }
            ui.hits.push((grip, Action::Priority(List::Tabs, slot)));
            Ok(())
        })
    }

    fn tabs(&mut self, mut y: f64) -> Result<f64> {
        self.text("settings.navTabs", 254.0, y + 13.0, 500.0, 14.0, TEXT)?;
        self.text("settings.navTabs.hint", 254.0, y + 36.0, 551.0, 12.0, MUTED)?;
        let visible_csv = self.editor.data.visible_nav_tabs.clone();
        let visible = parse_unique_tokens(&visible_csv);
        let keys = order(&self.editor.data, List::Tabs);
        let width = self.control_right - 254.0;
        self.canvas.fill(
            [
                254.0,
                y + 56.0,
                width,
                16.0 + 44.0 * crate::canvas::layout_count(keys.len()),
            ],
            14.0,
            [20; 3],
        );
        y += 86.0;
        let list_start = y;
        let top_idx = self.editor.row_top_index(List::Tabs);
        let dragging = self.editor.dragging_priority(Some(List::Tabs));
        for (slot, key) in keys.iter().enumerate() {
            if Some(slot) != top_idx {
                self.draw_tab_slot(slot, key, (y, width), (&visible, false))?;
            }
            y += 44.0;
        }
        if let Some(slot) = top_idx
            && let Some(key) = keys.get(slot)
        {
            let sy = list_start + 44.0 * f64::from(u32::try_from(slot).unwrap_or(0));
            self.draw_tab_slot(slot, key, (sy, width), (&visible, dragging))?;
        }
        let label = self.locale.get("settings.tab.reset");
        let reset_width =
            self.canvas.font.label(&label, 13.0)?.advance / self.canvas.target.scale + 24.0;
        self.button(
            [254.0, y - 4.0, reset_width, 46.0],
            "settings.tab.reset",
            Action::ResetTabs,
            false,
        )?;
        Ok(y + 82.0)
    }

    fn idle_options(&mut self, y: f64) -> Result<f64> {
        let appearance = self.editor.data.notch_appearance();
        let show_idle = appearance.show_time || appearance.show_weather;
        let clock_pose = self.feedback.collapsible_pose(
            super::feedback::CollapsibleKey::IdleClock,
            appearance.show_time,
        );
        let idle_h = 88.0 * clock_pose.0 + 120.0;
        let margin = if show_idle { 10.0 } else { 0.0 };
        let body_top = y + margin;
        let body_h = self.collapsible_group(
            super::feedback::CollapsibleKey::IdleWidget,
            (body_top, 560.0, idle_h),
            show_idle,
            |ui| {
                let mut iy = body_top;
                iy += ui.collapsible_group(
                    super::feedback::CollapsibleKey::IdleClock,
                    (iy, 560.0, 88.0),
                    appearance.show_time,
                    |inner| {
                        inner.flag(IDLE_FLAGS[0].0, 254.0, iy + 22.0, IDLE_FLAGS[0].1)?;
                        inner.flag(IDLE_FLAGS[1].0, 254.0, iy + 66.0, IDLE_FLAGS[1].1)
                    },
                )?;
                ui.flag(IDLE_FLAGS[2].0, 254.0, iy + 22.0, IDLE_FLAGS[2].1)?;
                ui.slider(Slider::IdleOpacity, "settings.opacity", 254.0, iy + 54.0)?;
                Ok(())
            },
        )?;
        Ok(margin + body_h)
    }

    fn border_options(&mut self, top: f64) -> Result<f64> {
        let enabled = self.editor.data.enable_notch_border;
        let (stretch, opacity) = self.feedback.border_pose(enabled);
        let content_h = 108.0 + self.notch_error_height(1, self.control_right - 282.0)?;
        let top = top + 6.0;
        let height = content_h * stretch;
        let extent = 10.0 + height;
        if stretch <= 0.0 {
            return Ok(if enabled { extent } else { 0.0 });
        }
        if stretch >= 1.0 && opacity >= 1.0 && enabled {
            self.swatches(2, top + 32.0)?;
            return Ok(extent);
        }
        let target = &mut self.canvas.target;
        let px =
            |dip| vnotch_core::platform::round_to_i32_ties_even(dip * target.scale).unsigned_abs();
        let (width, rows) = (px(560.0), px(content_h));
        let [r, g, b] = self.card_fill;
        let mut layer = image::RgbaImage::from_pixel(width, rows, image::Rgba([r, g, b, 255]));
        let (origin, clip, alpha) = (target.origin, target.clip, target.opacity);
        std::mem::swap(target.image, &mut layer);
        target.origin = (-247.0, -top);
        target.clip = crate::clock::Clip {
            left: 0,
            right: width,
            top: 0,
            bottom: rows,
        };
        target.opacity = 1.0;
        let first = self.hits.len();
        let result = self.swatches(2, top + 32.0);
        let target = &mut self.canvas.target;
        std::mem::swap(target.image, &mut layer);
        target.origin = origin;
        target.clip = clip;
        target.opacity = alpha;
        result?;
        target.opacity *= opacity;
        super::page_turn::draw_scaled(target, &layer, [247.0, top, 560.0, height]);
        target.opacity = alpha;
        if enabled {
            for (rect, _) in &mut self.hits[first..] {
                rect[1] = top + (rect[1] - top) * stretch;
                rect[3] *= stretch;
            }
        } else {
            self.hits.truncate(first);
        }
        Ok(extent)
    }

    pub(in crate::settings_view) fn notch_error_height(
        &mut self,
        slot: usize,
        width: f64,
    ) -> Result<f64> {
        if !self.editor.input.notch_invalid[slot] {
            return Ok(0.0);
        }
        let message = format!("! {}", self.locale.get("aiUsage.colorError"));
        let lines = self.wrap_lines(&message, width, 11.5)?;
        Ok(4.0 + 17.0 * f64::from(u32::try_from(lines.len())?))
    }

    fn draw_notch_error(&mut self, slot: usize, (left, y, width): (f64, f64, f64)) -> Result<f64> {
        if !self.editor.input.notch_invalid[slot] {
            return Ok(0.0);
        }
        let message = format!("! {}", self.locale.get("aiUsage.colorError"));
        let lines = self.wrap_lines(&message, width, 11.5)?;
        let height = 17.0 * f64::from(u32::try_from(lines.len())?);
        self.component(y + 80.0, height, |ui| {
            ui.draw_colored_lines(&lines, (left, y + 89.0), (11.5, 17.0), [255, 69, 58])
        })?;
        Ok(4.0 + height)
    }

    fn swatches(&mut self, row: usize, y: f64) -> Result<f64> {
        let left = if row == 2 {
            self.branch(282.0, y, 32.0);
            282.0
        } else {
            254.0
        };
        let width = self.control_right - left;
        let data = &self.editor.data;
        let hex = if row == 1 {
            &data.notch_fill_color
        } else {
            &data.notch_border_color
        };
        for (index, (id, swatch, _)) in SWATCHES.into_iter().enumerate() {
            let x = left + 13.0 + 46.0 * f64::from(u8::try_from(index)?);
            let rgb = if row == 1 && index == 0 {
                [0; 3]
            } else {
                swatch
            };
            self.component(y - 20.0, 40.0, |ui| {
                let selected = if row == 0 {
                    id == data.accent_color
                } else {
                    Some(rgb) == color(hex)
                };
                let key = format!("swatch.{row}.{index}");
                let (hover, press, focused, check_t, button) =
                    ui.feedback
                        .swatch(&key, (x, y + ui.canvas.target.origin.1), selected);
                let opacity = ui.canvas.target.opacity;
                let feedback_alpha = if focused {
                    24.0 / 255.0
                } else {
                    (12.0 / 255.0) * hover
                };
                if feedback_alpha > 0.0 {
                    ui.canvas.target.opacity = opacity * feedback_alpha;
                    ui.canvas.fill(
                        button.rect([x - 20.0, y - 20.0, 40.0, 40.0]),
                        button.radius(20.0),
                        WHITE,
                    );
                }
                let hit = [x - 20.0, y - 20.0, 40.0, 40.0];
                let swatch = button.rect([x - 13.0, y - 13.0, 26.0, 26.0]);
                let (x, y) = button.point((x, y));
                let scale = button.scale;
                ui.canvas.target.opacity = opacity * (1.0 - 0.25 * press);
                ui.canvas.fill(swatch, button.radius(13.0), rgb);
                if check_t > 0.0 {
                    let ink = if rgb == [0; 3] { WHITE } else { INK };
                    let cs = scale * (0.6 + 0.4 * check_t);
                    ui.canvas.target.opacity = opacity * (1.0 - 0.25 * press) * check_t;
                    ui.canvas.stroke_polyline(
                        &[
                            [x - 4.5 * cs, y + 0.5 * cs],
                            [x - 1.5 * cs, y + 3.5 * cs],
                            [x + 4.5 * cs, y - 3.5 * cs],
                        ],
                        2.0 * cs,
                        ink,
                    );
                }
                ui.canvas.target.opacity = opacity;
                ui.hits.push((hit, Action::Swatch(row, index)));
                Ok(())
            })?;
        }
        if row != 0 {
            self.component(y + 32.0, 44.0, |ui| {
                let rect = [left, y + 32.0, width, 44.0];
                let field = Entry::NotchColor(row == 2);
                let focused = ui.editor.input.entry == Some(field);
                let key = entry_key(field);
                let (hover, focus) = ui.feedback.input_box(
                    &key,
                    (left + width * 0.5, y + 54.0 + ui.canvas.target.origin.1),
                    focused,
                );
                let invalid = ui.editor.input.notch_invalid[row - 1];
                let outline = if invalid {
                    [242, 139, 130]
                } else {
                    tint(tint([42; 3], [66, 66, 76], hover), ui.accent, focus)
                };
                let fill = if invalid {
                    tint([25, 25, 28], [242, 139, 130], 0.086)
                } else {
                    tint([25, 25, 28], [30, 30, 35], hover)
                };
                ui.canvas.fill(rect, 12.0, outline);
                ui.canvas
                    .fill([left + 1.0, y + 33.0, width - 2.0, 42.0], 11.0, fill);
                let ink = if invalid {
                    [242, 139, 130]
                } else {
                    [224, 224, 229]
                };
                if focused {
                    let line = super::EntryLine::new(ui.canvas.font, ui.editor, field, rect)?;
                    line.draw(
                        &mut ui.canvas,
                        Some(ui.editor.entry_range()),
                        (ui.accent, ink, ui.caret_visible),
                    )?;
                } else {
                    let value = ui.editor.entry_text(field);
                    let text_width = width - 33.2;
                    let x = if vnotch_core::i18n::is_rtl_culture(&ui.locale.current_culture()) {
                        let advance =
                            ui.canvas.font.label(value, 13.0)?.advance / ui.canvas.target.scale;
                        ui.control_right - 17.0 - advance.min(text_width)
                    } else {
                        left + 17.0
                    };
                    ui.canvas
                        .left(value, (x, y + 54.0, text_width), (13.0, ink))?;
                }
                ui.hits.push((rect, Action::Input(row == 2)));
                Ok(())
            })?;
            return self.draw_notch_error(row - 1, (left, y, width));
        }
        Ok(0.0)
    }

    fn slider(&mut self, slider: Slider, key: &str, x: f64, y: f64) -> Result<f64> {
        let w = self.control_right - x;
        let hints = if matches!(
            slider,
            Slider::Motion
                | Slider::UsageBar
                | Slider::AiSpeed
                | Slider::IdleOpacity
                | Slider::Glass(_)
        ) {
            Vec::new()
        } else {
            self.wrap_lines(&self.locale.get(&format!("{key}.hint")), w - 2.0, 12.0)?
        };
        let height = if hints.is_empty() {
            62.0
        } else {
            69.0 + 18.0 * f64::from(u32::try_from(hints.len())?)
        };
        self.component(y, height, |ui| ui.draw_slider(slider, key, x, y, &hints))?;
        Ok(height)
    }

    fn draw_slider(
        &mut self,
        slider: Slider,
        key: &str,
        x: f64,
        y: f64,
        hints: &[String],
    ) -> Result<()> {
        let (min, max, _) = slider.range();
        let value = slider.read(&self.editor.data);
        let unit = match slider {
            Slider::Glass(field) => field.unit(),
            Slider::Opacity
            | Slider::IdleOpacity
            | Slider::Volume
            | Slider::Motion
            | Slider::BlurBrightness
            | Slider::Brightness
            | Slider::DarkOverlay => "%",
            Slider::IdleDelay | Slider::NotificationDuration => " s",
            Slider::Delay | Slider::Hover => " ms",
            Slider::Fps | Slider::AiSpeed | Slider::RetentionDays => "",
            _ => " px",
        };
        self.text(key, x + 2.0, y + 11.0, 722.0 - x, 14.0, TEXT)?;
        let label = if slider == Slider::Glass(GlassField::TargetFps) && value == 0 {
            self.locale.get("settings.fps.auto")
        } else if matches!(slider, Slider::Glass(field) if field != GlassField::BevelMode && (min, max) == (0, 1))
        {
            self.locale.get(if value == 0 {
                "network.off"
            } else {
                "network.on"
            })
        } else if matches!(slider, Slider::IdleDelay | Slider::NotificationDuration) {
            format!("{}{unit}", f64::from(value) / 1000.0)
        } else if slider == Slider::AiSpeed {
            format!(
                "{value}{}",
                self.locale.get("settings.spotlightAi.speedUnit")
            )
        } else {
            format!("{value}{unit}")
        };
        let width = self.canvas.font.label(&label, 13.0)?.advance / self.canvas.target.scale;
        self.canvas.label(
            &label,
            (self.control_right - 2.0 - width * 0.5, y + 11.0),
            (13.0, [216, 222, 229]),
        )?;
        let w = self.control_right - x;
        let lines = self.draw_lines(hints, (x + 2.0, y + 36.0), 12.0, 18.0)?;
        let top = y + if lines > 0.0 { 33.0 + lines } else { 26.0 };
        let raw_progress = (f64::from(value - min) / f64::from(max - min)).clamp(0.0, 1.0);
        let onscreen = top + 36.0 + self.canvas.target.origin.1 >= self.top
            && top + self.canvas.target.origin.1 <= super::CONTENT_END;
        let slider_id = if slider == Slider::IdleOpacity {
            "settings.idleOpacity"
        } else {
            key
        };
        let pose = self.feedback.slider(
            slider_id,
            (x + w * 0.5, top + 18.0 + self.canvas.target.origin.1),
            (slider, raw_progress, onscreen),
        );
        let sw = w * pose.scale_x;
        let sx = x + pose.anchor_x * (w - sw);
        let cy = top + 18.0;
        let track_height = 6.0 * pose.scale_y;
        let track = [sx + 7.0, cy - track_height * 0.5, sw - 14.0, track_height];
        self.canvas.fill(
            track,
            track_height * 0.5,
            tint(self.card_fill, WHITE, 0.18 + 0.05 * pose.hover),
        );
        let travel = (sw - 37.0).max(0.0);
        let offset = travel * pose.progress;
        let cx = sx + 18.5 + offset;
        let near = offset.min(travel - offset);
        let correction = 11.5 * (1.0 - near / 17.4).clamp(0.0, 1.0).powi(2);
        let end = if pose.progress < 0.5 {
            cx - correction
        } else {
            cx + correction
        };
        let fill = (end - track[0]).clamp(0.0, track[2]);
        if fill > 0.0 {
            self.canvas.fill(
                [track[0], track[1], fill, track_height],
                track_height * 0.5,
                self.accent,
            );
        }
        let width = 37.0 + 20.8 * pose.lift;
        let height = (24.0 + 13.0 * pose.lift) * pose.scale_y;
        let knob = [cx - width * 0.5, cy - height * 0.5, width, height];
        if pose.focused && !pose.dragging {
            self.canvas.rounded_ring(
                [knob[0] - 2.0, knob[1] - 2.0, width + 4.0, height + 4.0],
                height * 0.5 + 2.0,
                (1.0, TEXT),
            );
        }
        self.glass_thumb(knob, pose.lift)?;
        self.hits.push(([x, top, w, 36.0], Action::Slider(slider)));
        Ok(())
    }

    fn arrows(&mut self, y: f64, source: usize, count: usize, list: List) {
        if list == List::Controls {
            self.hits.push((
                [255.0, y - 15.0, 34.0, 30.0],
                Action::Priority(list, source),
            ));
            for x in [270.0, 274.0] {
                for dy in [-5.0, 0.0, 5.0] {
                    self.canvas
                        .fill([x - 1.0, y + dy - 1.0, 2.0, 2.0], 1.0, MUTED);
                }
            }
        }
        let opacity = self.canvas.target.opacity;
        for (x, step) in [(753.0, -1), (789.0, 1)] {
            let rect = [x - 15.0, y - 15.0, 30.0, 30.0];
            let target = source.checked_add_signed(step).filter(|&i| i < count);
            let (hover, press, focused, transform) = if let Some(target) = target {
                self.hits.push((
                    rect,
                    Action::Move {
                        list,
                        source,
                        target,
                    },
                ));
                let key = arrow_key(list, source, step < 0);
                self.feedback
                    .compact_button(&key, (x, y + self.canvas.target.origin.1))
            } else {
                self.canvas.target.opacity = opacity * 0.35;
                (0.0, 0.0, false, crate::motion::ButtonTransform::default())
            };
            let scale = transform.scale;
            let bounds = transform.rect([x - 15.0, y - 15.0, 30.0, 30.0]);
            let radius = transform.radius(8.0);
            let (x, y) = transform.point((x, y));
            let bg = if focused { [36; 3] } else { [22; 3] };
            let face = tint(bg, WHITE, hover * (18.0 / 255.0));
            self.canvas
                .glass_pill(bounds, radius, (face, 0.65 + 0.35 * press));
            let ink = tint([216, 222, 229], WHITE, hover.max(f64::from(focused)));
            if list == List::Subtitles {
                let sign = if step < 0 { -1.0 } else { 1.0 };
                let pts = [
                    [x - 4.0 * scale, y - 2.0 * sign * scale],
                    [x, y + 2.0 * sign * scale],
                    [x + 4.0 * scale, y - 2.0 * sign * scale],
                ];
                self.canvas.stroke_polyline(&pts, 1.6 * scale, ink);
            } else {
                self.canvas
                    .fill_polygon(&arrow_polygon((x, y), scale, step > 0), ink);
            }
            self.canvas.target.opacity = opacity;
        }
    }

    fn draw_control_slot(
        &mut self,
        slot: usize,
        key: &str,
        (y, row_height): (f64, f64),
        lifted: bool,
    ) -> Result<()> {
        let Some(i) = CONTROLS.iter().position(|k| k.eq_ignore_ascii_case(key)) else {
            return Ok(());
        };
        let d = &self.editor.data;
        let (offset, scale) = self.editor.row_pose(List::Controls, slot);
        let ry = y + offset;
        self.component(ry - 18.0, 36.0, |ui| {
            if lifted {
                let (rw, rh) = (551.2 * scale, row_height * scale);
                let bg = [254.0 + (551.2 - rw) * 0.5, ry - rh * 0.5, rw, rh];
                ui.canvas.fill(bg, 10.0, tint([68; 3], ui.accent, 0.4));
                ui.canvas.fill(
                    [bg[0] + 1.0, bg[1] + 1.0, rw - 2.0, rh - 2.0],
                    9.0,
                    [28, 28, 32],
                );
            }
            let (label, field) = CONTROL_FLAGS[i];
            ui.text(label, 295.0, ry + 1.8, 360.0, 14.0, TEXT)?;
            ui.switch(label, 697.0, ry, (field.read)(d))?;
            ui.hits
                .push(([295.0, ry - 18.0, 432.0, 36.0], Action::Toggle(field.write)));
            ui.canvas.fill([255.0, ry - 15.0, 34.0, 30.0], 6.0, [20; 3]);
            ui.arrows(ry, slot, 5, List::Controls);
            Ok(())
        })
    }

    pub(super) fn controls(&mut self, start: f64) -> Result<f64> {
        self.card(
            start,
            self.card_height - bottom_space(Section::ControlCenter),
        );
        let hint = self.wrapped(
            "settings.controlCenter.hint",
            254.0,
            start + 23.0,
            551.2,
            12.0,
            18.0,
        )?;
        let reorder = self.wrapped(
            "settings.controlCenter.reorder.hint",
            254.0,
            start + 29.0 + hint,
            551.2,
            12.0,
            18.0,
        )?;
        let keys = order(&self.editor.data, List::Controls);
        let mut y = start + 33.0 + hint + reorder;
        let mut slots = Vec::with_capacity(keys.len());
        for (slot, key) in keys.iter().enumerate() {
            if !CONTROLS.iter().any(|k| k.eq_ignore_ascii_case(key)) {
                continue;
            }
            let row_height = 62.0;
            let center = y + row_height / 2.0;
            slots.push((slot, key.as_str(), center, row_height));
            y += row_height + 4.0;
        }
        if let Some(drop_slot) = self.editor.priority_drop_slot(List::Controls)
            && let Some(&(_, _, cy, rh)) = slots.get(drop_slot)
        {
            let marker = [254.0, cy - rh * 0.5, 551.2, rh];
            let saved = self.canvas.target.opacity;
            self.canvas.target.opacity = saved * 0.10;
            self.canvas.fill(marker, 10.0, self.accent);
            self.canvas.target.opacity = saved * 0.55;
            self.canvas.rounded_ring(marker, 10.0, (1.5, self.accent));
            self.canvas.target.opacity = saved;
        }
        let top_idx = self.editor.row_top_index(List::Controls);
        let dragging = self.editor.dragging_priority(Some(List::Controls));
        for &(slot, key, cy, rh) in &slots {
            if Some(slot) != top_idx {
                self.draw_control_slot(slot, key, (cy, rh), false)?;
            }
        }
        if let Some(slot) = top_idx
            && let Some(&(_, key, cy, rh)) = slots.iter().find(|s| s.0 == slot)
        {
            self.draw_control_slot(slot, key, (cy, rh), dragging)?;
        }
        y += 31.0;
        let show_battery = self.editor.data.show_battery_indicator;
        let combo_top = self.maybe_disabled("cc.battery", show_battery, (0.45, 0.140), |ui| {
            ui.flag(
                "settings.controlCenter.showBatteryPercentage",
                254.0,
                y + 8.0,
                flag!(show_battery_percentage),
            )?;
            ui.text("settings.batteryDevice", 254.0, y + 68.0, 551.2, 14.0, TEXT)?;
            let device_hint = ui.wrapped(
                "settings.batteryDevice.hint",
                254.0,
                y + 92.0,
                551.2,
                12.0,
                18.0,
            )?;
            let combo_top = y + 89.0 + device_hint;
            ui.combo([254.0, combo_top, 551.2, 44.0], Choice::Battery)?;
            Ok(combo_top)
        })?;
        Ok(combo_top - start + 97.0)
    }

    pub(super) fn usage(&mut self, top: f64) -> Result<f64> {
        self.card(top, self.card_height);
        let start = top;
        let d = &self.editor.data;
        self.flag(
            "aiUsage.enable",
            254.0,
            start + 47.0,
            flag!(enable_ai_usage_monitoring),
        )?;
        let hint = self.wrapped("aiUsage.hint", 254.0, start + 85.0, 551.2, 12.0, 18.0)?;
        let mut start = start + hint - 18.0;
        let tree_base = start;
        if d.enable_ai_usage_monitoring {
            let refresh = if self.editor.accounts.usage_busy {
                "aiUsage.state.Loading"
            } else {
                "aiUsage.refresh"
            };
            let width = self.button_width(refresh, 68.0, 18.0)?.min(252.0);
            let enabled =
                !self.editor.accounts.usage_busy && (d.track_codex_usage || d.track_claude_usage);
            self.text("aiUsage.preview", 282.0, start + 152.0, 252.0, 14.0, TEXT)?;
            self.usage_button(
                [805.2 - width, start + 129.0, width, 46.0],
                refresh,
                Action::RefreshUsage,
                enabled,
            )?;
            self.component(start + 185.0, 96.0, |ui| {
                let origin = ui.canvas.target.origin;
                ui.canvas.target.origin = (origin.0 + 282.0, origin.1 + start + 233.0);
                let result = crate::usage_view::compact_accounts(
                    &mut ui.canvas,
                    d,
                    ui.locale,
                    (
                        ui.editor.accounts.usage[0].as_ref(),
                        ui.editor.accounts.usage[1].as_ref(),
                        ui.editor.accounts.usage_bridge,
                    ),
                );
                ui.canvas.target.origin = origin;
                result
            })?;
            start += 176.0;
        }
        self.canvas.target.opacity = self.feedback.dep_opacity(
            "usage.connections",
            d.enable_ai_usage_monitoring,
            (0.43, 0.240),
        );
        if d.enable_ai_usage_monitoring {
            self.tree_trunk(
                262.0,
                tree_base + 118.0,
                &[
                    tree_base + 152.0,
                    start + 152.0,
                    start + 203.0,
                    start + 305.0,
                ],
            );
        } else {
            self.tree_trunk(
                262.0,
                start + 118.0,
                &[start + 152.0, start + 203.0, start + 305.0],
            );
        }
        self.text(
            "aiUsage.connections",
            282.0,
            start + 152.0,
            523.0,
            14.0,
            TEXT,
        )?;
        for (index, name) in [(0, "Codex"), (1, "Claude Code")] {
            let y = start + 203.0 + f64::from(index) * 102.0;
            let (checked, field): (bool, Flag) = if index == 0 {
                (d.track_codex_usage, flag!(track_codex_usage))
            } else {
                (d.track_claude_usage, flag!(track_claude_usage))
            };
            self.component(y - 18.0, 36.0, |ui| {
                ui.canvas
                    .left(name, (282.0, y + 2.0, 430.0), (14.0, TEXT))?;
                ui.switch(name, 775.2, y, checked)?;
                if d.enable_ai_usage_monitoring {
                    ui.hits
                        .push(([282.0, y - 18.0, 523.0, 36.0], Action::Toggle(field.write)));
                }
                Ok(())
            })?;
            self.component(y + 27.0, 18.0, |ui| {
                let status = ui.editor.usage_status(index, ui.locale);
                ui.canvas
                    .left(&status, (282.0, y + 36.0, 523.0), (12.0, MUTED))?;
                Ok(())
            })?;
        }
        self.canvas.target.opacity = 1.0;
        let bridge = self.editor.accounts.usage_bridge;
        if !bridge.is_connected() {
            let connect = self.button_width("aiUsage.install", 0.0, 18.0)?;
            self.usage_button(
                [282.0, start + 353.0, connect, 46.0],
                "aiUsage.install",
                Action::ConnectClaude,
                !self.editor.accounts.usage_busy,
            )?;
        }
        if let Some(key) = self.editor.accounts.usage_feedback {
            self.wrapped(key, 282.0, start + 415.0, 523.2, 12.0, 18.0)?;
        }
        self.text("aiUsage.customize", 254.0, start + 468.0, 551.0, 14.0, TEXT)?;
        self.text(
            "aiUsage.customizeHint",
            254.0,
            start + 495.0,
            551.0,
            12.0,
            MUTED,
        )?;
        let mut y = self.usage_studio(start + 527.0)? + 42.0;
        let adv_y = y;
        self.text("aiUsage.advanced", 254.0, y, 551.2, 14.0, TEXT)?;
        let mut adv_joints = Vec::with_capacity(3);
        for (provider, controls) in [
            (
                "Codex",
                &[
                    ("aiUsage.browse", Action::BrowseCodex, true),
                    ("translation.autoDetect", Action::AutoCodex, true),
                    (
                        "aiUsage.manage",
                        Action::Link("https://chatgpt.com/codex/settings/usage"),
                        true,
                    ),
                ][..],
            ),
            (
                "Claude",
                &[
                    (
                        "aiUsage.remove",
                        Action::DisconnectClaude,
                        bridge.matches_bridge_command && !self.editor.accounts.usage_busy,
                    ),
                    (
                        "aiUsage.manage",
                        Action::Link("https://claude.ai/settings/usage"),
                        true,
                    ),
                ][..],
            ),
        ] {
            y += 40.0;
            let hdr_y = y;
            adv_joints.push(hdr_y);
            self.canvas
                .left(provider, (282.0, y, 523.2), (14.0, TEXT))?;
            let mut x = 310.0;
            y += 22.0;
            let mut btn_rows = vec![y + 23.0];
            let prefix = self
                .canvas
                .font
                .label(&format!("{provider} · "), 13.0)?
                .advance
                / self.canvas.target.scale;
            for &(key, action, enabled) in controls {
                let mut width = self.button_width(key, 68.0, 18.0)?;
                if matches!(action, Action::AutoCodex | Action::Link(_)) {
                    width += prefix;
                }
                width = width.min(495.2);
                if x + width > 805.2 {
                    x = 310.0;
                    y += 54.0;
                    btn_rows.push(y + 23.0);
                }
                self.usage_button([x, y, width, 46.0], key, action, enabled)?;
                x += width + 8.0;
            }
            self.tree_trunk(290.0, hdr_y + 14.0, &btn_rows);
            y += 54.0;
        }
        adv_joints.push(y + 23.0);
        self.tree_trunk(262.0, adv_y + 16.0, &adv_joints);
        let guide = self.button_width("aiUsage.guide", 96.0, 18.0)?;
        self.button(
            [282.0, y, guide, 46.0],
            "aiUsage.guide",
            Action::Link("https://github.com/w0otdev/V-Notch/blob/main/docs/AI_ACCOUNT_USAGE.md"),
            false,
        )?;
        Ok(y - top + 80.0)
    }

    fn usage_studio(&mut self, top: f64) -> Result<f64> {
        let right = self.control_right;
        self.control_right -= 206.0;
        let mut y = top + 28.0;
        let mut studio_joints = Vec::with_capacity(8);
        let toggles = rows(Section::AiUsage);
        for &(key, field) in &toggles[..2] {
            studio_joints.push(y);
            self.usage_flag(key, field, 282.0, y)?;
            y += 62.0;
        }
        for (title, field, labels) in USAGE_CHOICES {
            studio_joints.push(y);
            y = self.usage_choices(title, field, labels, 282.0, y)?;
        }
        let details_y = y;
        studio_joints.push(details_y);
        self.text("aiUsage.visibleDetails", 282.0, y, 317.2, 14.0, TEXT)?;
        y += 48.0;
        let mut detail_joints = Vec::with_capacity(toggles.len().saturating_sub(2));
        for &(key, field) in &toggles[2..] {
            detail_joints.push(y);
            self.usage_flag(key, field, 310.0, y)?;
            y += 62.0;
        }
        self.tree_trunk(290.0, details_y + 18.0, &detail_joints);
        let colors_y = y;
        studio_joints.push(colors_y);
        self.text("aiUsage.colorsAndBars", 282.0, y, 317.2, 14.0, TEXT)?;
        let palette_y = y + 42.0;
        y = self.usage_palette(palette_y)?;
        let bar_y = y;
        y += self.slider(Slider::UsageBar, "aiUsage.barHeight", 310.0, y)? + 16.0;
        let motion_y = y;
        y += self.slider(Slider::Motion, "aiUsage.motion", 310.0, y)? + 16.0;
        self.tree_trunk(
            290.0,
            colors_y + 18.0,
            &[palette_y, bar_y + 11.0, motion_y + 11.0],
        );
        studio_joints.push(y + 23.0);
        self.tree_trunk(262.0, top + 4.0, &studio_joints);
        let reset = self
            .button_width("aiUsage.resetAppearance", 96.0, 18.0)?
            .min(317.2);
        self.button(
            [282.0, y, reset, 46.0],
            "aiUsage.resetAppearance",
            Action::ResetUsage,
            false,
        )?;
        self.control_right = right;
        let bottom = y + 46.0;
        let height = crate::usage_view::example_height(&self.editor.data);
        let y = (top + 4.0).max(self.top + 12.0).min(bottom - height);
        if y < super::CONTENT_END && y + height >= self.top {
            self.component(y, height, |ui| {
                let border = ui.feedback.usage_border(ui.strong);
                ui.canvas
                    .fill([right - 188.0, y, 188.0, height], 14.0, border);
                ui.canvas.fill(
                    [right - 187.0, y + 1.0, 186.0, height - 2.0],
                    13.0,
                    [7, 7, 9],
                );
                let origin = ui.canvas.target.origin;
                ui.canvas.target.origin = (origin.0 + right - 169.0, origin.1 + y + 17.0);
                let result = crate::usage_view::example(&mut ui.canvas, &ui.editor.data, ui.locale);
                ui.canvas.target.origin = origin;
                result
            })?;
        }
        Ok(bottom)
    }

    fn usage_palette(&mut self, mut y: f64) -> Result<f64> {
        y = self.usage_choices(
            "aiUsage.palette",
            flag!(ai_usage_status_colors),
            ["aiUsage.statusColors", "aiUsage.customColors"],
            310.0,
            y,
        )?;
        let disabled = self.editor.data.ai_usage_status_colors;
        let first = self.hits.len();
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity
            * self
                .feedback
                .dep_opacity("usage.customColors", !disabled, (0.45, 0.240));
        let mut color_joints = [0.0; 2];
        for (index, name) in [(0, "Codex"), (1, "Claude")] {
            color_joints[index] = y;
            self.canvas.left(name, (338.0, y, 261.2), (14.0, TEXT))?;
            self.field(Entry::UsageColor(index), y + 20.0)?;
            y += 80.0;
            if self.editor.accounts.usage_invalid[index] {
                let text = format!("! {}", self.locale.get("aiUsage.colorError"));
                for line in self.wrap_lines(&text, 261.2, 12.0)? {
                    self.canvas
                        .left(&line, (338.0, y, 261.2), (12.0, [255, 69, 58]))?;
                    y += 18.0;
                }
            }
        }
        self.tree_trunk(318.0, color_joints[0] - 16.0, &color_joints);
        y += self.wrapped("aiUsage.colorHint", 338.0, y, 261.2, 12.0, 18.0)? + 20.0;
        if disabled {
            self.hits.truncate(first);
        }
        self.canvas.target.opacity = opacity;
        Ok(y)
    }

    fn usage_flag(&mut self, key: &str, field: Flag, x: f64, y: f64) -> Result<()> {
        self.component(y - 18.0, 36.0, |ui| {
            let right = ui.control_right;
            ui.text(key, x, y + 1.8, right - x - 80.0, 14.0, TEXT)?;
            ui.switch(key, right - 30.0, y, (field.read)(&ui.editor.data))?;
            ui.hits
                .push(([x, y - 18.0, right - x, 36.0], Action::Toggle(field.write)));
            Ok(())
        })
    }

    fn usage_choices(
        &mut self,
        title: &str,
        field: Flag,
        labels: [&str; 2],
        x: f64,
        mut y: f64,
    ) -> Result<f64> {
        let width = self.control_right - x;
        let names = labels.map(|key| {
            if key.starts_with("aiUsage.") {
                self.locale.get(key)
            } else {
                key.to_owned()
            }
        });
        let mut fits = true;
        for name in &names {
            fits &= self.canvas.font.label(name, 12.8)?.advance / self.canvas.target.scale + 12.0
                <= width * 0.5;
        }
        if fits {
            self.text(title, x, y, width, 15.5, TEXT)?;
            let inverted = title == "aiUsage.palette";
            let selected = usize::from((field.read)(&self.editor.data) != inverted);
            self.component(y + 16.0, 44.0, |ui| {
                ui.segmented(title, [x, y + 16.0, width, 44.0], &names, selected, |i| {
                    Action::Choose(field.write, (i == 1) != inverted)
                })
            })?;
            return Ok(y + 86.0);
        }
        let title_y = y;
        self.text(title, x, y, width, 14.0, TEXT)?;
        y += 16.0;
        let mut radio_joints = [0.0; 2];
        for (i, key) in labels.into_iter().enumerate() {
            let value = (i == 1) != (title == "aiUsage.palette");
            let selected = (field.read)(&self.editor.data) == value;
            let label = if key.starts_with("aiUsage.") {
                self.locale.get(key)
            } else {
                key.to_owned()
            };
            let lines = self.wrap_lines(&label, width - 56.0, 14.0)?;
            let h = (12.0 + 18.0 * f64::from(u32::try_from(lines.len())?)).max(34.0);
            radio_joints[i] = y + h / 2.0;
            self.component(y, h, |ui| {
                let cy = y + h / 2.0;
                let choice_key = format!("choice.{title}.{i}");
                let (hover, _, focused, sel, button) = ui.feedback.choice(
                    &choice_key,
                    (
                        x + 28.0 + (width - 28.0) * 0.5,
                        cy + ui.canvas.target.origin.1,
                    ),
                    selected,
                );
                let opacity = ui.canvas.target.opacity;
                if hover > 0.0 {
                    ui.canvas.target.opacity = opacity * hover * (10.0 / 255.0);
                    ui.canvas.fill(
                        button.rect([x + 22.0, y, width - 22.0, h]),
                        button.radius(8.0),
                        WHITE,
                    );
                    ui.canvas.target.opacity = opacity;
                }
                let idle_ring = tint(
                    tint([114, 114, 122], [168, 168, 178], hover),
                    [216, 222, 229],
                    f64::from(focused),
                );
                let ring = tint(idle_ring, ui.strong, sel);
                ui.canvas.fill(
                    button.rect([x + 29.0, cy - 8.0, 16.0, 16.0]),
                    button.radius(8.0),
                    ring,
                );
                ui.canvas.fill(
                    button.rect([x + 30.5, cy - 6.5, 13.0, 13.0]),
                    button.radius(6.5),
                    [8; 3],
                );
                if sel > 0.0 {
                    let r = 4.0 * sel;
                    ui.canvas.fill(
                        button.rect([x + 37.0 - r, cy - r, 2.0 * r, 2.0 * r]),
                        button.radius(r),
                        ui.strong,
                    );
                }
                let ink = tint(TEXT, [216, 222, 229], hover);
                let mut line_y = y + 15.0;
                for line in &lines {
                    ui.canvas
                        .left(line, (x + 56.0, line_y, width - 56.0), (14.0, ink))?;
                    line_y += 18.0;
                }
                ui.hits.push((
                    [x + 28.0, y, width - 28.0, h],
                    Action::Choose(field.write, value),
                ));
                Ok(())
            })?;
            y += h + 4.0;
        }
        self.tree_trunk(x + 8.0, title_y + 14.0, &radio_joints);
        Ok(y + 26.0)
    }

    fn usage_button(
        &mut self,
        rect: crate::canvas::Rect,
        key: &str,
        action: Action,
        enabled: bool,
    ) -> Result<()> {
        let opacity = self.canvas.target.opacity;
        let first = self.hits.len();
        if !enabled {
            self.canvas.target.opacity *= 0.45;
        }
        self.button(rect, key, action, false)?;
        if !enabled {
            self.hits.truncate(first);
        }
        self.canvas.target.opacity = opacity;
        Ok(())
    }

    fn maybe_disabled<T>(
        &mut self,
        key: &'static str,
        enabled: bool,
        (dim, dur): (f64, f64),
        draw: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let first = self.hits.len();
        let opacity = self.canvas.target.opacity;
        self.canvas.target.opacity = opacity * self.feedback.dep_opacity(key, enabled, (dim, dur));
        let result = draw(self);
        if !enabled {
            self.hits.truncate(first);
        }
        self.canvas.target.opacity = opacity;
        result
    }

    pub(super) fn tray(&mut self, start: f64) -> Result<f64> {
        self.text(
            "settings.trayAdvanced",
            254.0,
            start + 38.0,
            551.0,
            14.0,
            TEXT,
        )?;
        let lines = self.wrapped(
            "settings.trayAdvanced.hint",
            254.0,
            start + 61.0,
            551.0,
            12.0,
            18.0,
        )?;
        let first_y = start + 91.0 + lines;
        let mut y = first_y;
        let mut joints = Vec::with_capacity(rows(Section::FileTray).len() + TRAY_SLIDERS.len());
        for &(key, field) in rows(Section::FileTray) {
            joints.push(y);
            self.flag(key, 282.0, y, field)?;
            y += 48.0;
        }
        let d = &self.editor.data;
        let any_capture =
            d.clipboard_capture_text || d.clipboard_capture_images || d.clipboard_capture_files;
        y -= 18.0;
        for (key, slider) in TRAY_SLIDERS {
            joints.push(y + 10.0);
            let height = if slider == Slider::Delay {
                self.maybe_disabled("tray.delay", any_capture, (0.4, 0.240), |ui| {
                    ui.slider(slider, key, 282.0, y)
                })?
            } else {
                self.slider(slider, key, 282.0, y)?
            };
            y += height + 18.0;
        }
        self.tree_trunk(262.0, first_y - 22.0, &joints);
        Ok(y - start + 51.0)
    }
}
