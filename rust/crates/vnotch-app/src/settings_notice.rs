use super::{
    Action, Clip, Editor, Result, SettingsView, TEXT, Ui, byte, icon, round_to_i32_ties_even,
};
use image::RgbaImage;

#[derive(Default)]
pub struct Notice {
    discord: bool,
    elapsed: f64,
    start: f64,
    phase: Phase,
    surface: Option<RgbaImage>,
}

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Settled,
    Showing,
    Hiding,
}

impl Notice {
    pub fn show(&mut self) {
        self.phase = Phase::Showing;
        self.elapsed = if self.discord { -0.090 } else { 0.0 };
    }

    pub fn dismiss(&mut self) {
        self.start = self.opacity();
        self.phase = Phase::Hiding;
        self.elapsed = 0.0;
    }

    pub fn moving(&self) -> bool {
        self.phase != Phase::Settled
    }

    pub fn leaving(&self) -> bool {
        self.phase == Phase::Hiding
    }

    fn duration(&self) -> f64 {
        match (self.discord, self.leaving()) {
            (false, false) => 0.350,
            (false, true) => 0.250,
            (true, false) => 0.380,
            (true, true) => 0.240,
        }
    }

    fn opacity(&self) -> f64 {
        // Both transforms use the same exponential ease as Cpp26PromptBanner.
        match self.phase {
            Phase::Showing => {
                let remaining = (1.0 - self.elapsed / self.duration()).clamp(0.0, 1.0);
                1.0 - (6.0 * remaining).exp_m1() / 6.0_f64.exp_m1()
            }
            Phase::Hiding => {
                let t = (self.elapsed / self.duration()).min(1.0);
                self.start * (1.0 - (5.0 * t).exp_m1() / 5.0_f64.exp_m1())
            }
            Phase::Settled => 1.0,
        }
    }

    pub(super) fn offset(&self) -> f64 {
        let distance = if self.discord { 22.0 } else { 20.0 };
        distance * (1.0 - self.opacity())
    }

    fn advance(&mut self, seconds: f64) -> bool {
        self.elapsed += seconds.max(0.0);
        self.elapsed >= self.duration()
    }
}

// The restart prompt floats above the scrolling content. Its resting state
// differs from the introductory notice, whose visibility belongs to the profile.
#[derive(Default)]
pub struct Prompt {
    requested: bool,
    animation: Notice,
}

impl Prompt {
    pub(super) fn discord() -> Self {
        let mut prompt = Self::default();
        prompt.animation.discord = true;
        prompt
    }

    pub(super) fn sync(&mut self, show: bool) {
        if self.requested == show {
            return;
        }
        self.requested = show;
        if show {
            self.animation.show();
        } else {
            self.animation.dismiss();
        }
    }

    pub fn visible(&self) -> bool {
        self.requested || self.moving()
    }

    pub fn moving(&self) -> bool {
        self.animation.moving()
    }

    pub fn advance(&mut self, seconds: f64) {
        if self.moving() && self.animation.advance(seconds) {
            self.animation.phase = Phase::Settled;
        }
    }

    pub(super) fn offset(&self) -> f64 {
        self.animation.offset()
    }
}

impl SettingsView {
    pub(super) fn draw_prompts(&mut self, editor: &Editor) -> Result<()> {
        let (accent, strong) = self.current_accent(editor);
        let mut ui = Ui {
            feedback: &mut self.feedback,
            canvas: crate::dialogs::canvas(&mut self.image, &mut self.font, self.scale),
            icons: &self.icons,
            update_icons: &self.update_icons,
            editor,
            locale: &self.locale,
            hits: &mut self.hits,
            accent,
            strong,
            control_right: 805.2,
            card_fill: [8; 3],
            qr: None,
            top: 0.0,
            card_height: self.card_height,
            turn: None,
            caret_visible: self.caret_visible,
            main_thumb_state: super::dropdown::ThumbState::Idle,
        };
        let mut bottom = super::CONTENT_END - 4.0;
        if self.restart.visible() {
            bottom -= ui.restart_prompt(&self.restart)?;
        }
        if self.discord.visible() {
            bottom -= ui.discord_prompt(&self.discord, bottom)? + 8.0;
        }
        if self.announcement.visible() {
            ui.announcement_prompt(&self.announcement, bottom)?;
        }
        Ok(())
    }

    pub fn notice_clip(&self) -> Clip {
        let pixel = |dip: f64| round_to_i32_ties_even(dip * self.scale).unsigned_abs();
        Clip {
            left: pixel(224.0),
            top: pixel(90.0),
            right: pixel(846.0),
            bottom: pixel(180.0),
        }
    }

    // Cache only the freshly drawn banner. Each animation tick then blends a
    // small strip without reshaping text or invalidating the settings list.
    pub(super) fn prepare_notice(&mut self) {
        let clip = self.notice_clip();
        let height = round_to_i32_ties_even(73.0 * self.scale).unsigned_abs();
        self.notice.surface = Some(
            image::imageops::crop_imm(
                &self.image,
                clip.left,
                clip.top,
                clip.right - clip.left,
                height,
            )
            .to_image(),
        );
        self.compose_notice();
    }

    pub fn advance_notice(&mut self, seconds: f64) {
        if !self.notice.moving() {
            return;
        }
        let finished = self.notice.advance(seconds);
        self.compose_notice();
        if finished {
            self.notice = Notice::default();
        }
    }

    fn compose_notice(&mut self) {
        let Some(surface) = &self.notice.surface else {
            return;
        };
        let clip = self.notice_clip();
        let offset = round_to_i32_ties_even(self.notice.offset() * self.scale).unsigned_abs();
        let opacity = u16::from(byte(self.notice.opacity() * 255.0));
        let stride = self.image.width() as usize * 4;
        let width = surface.width() as usize * 4;
        for y in clip.top..clip.bottom {
            let start = y as usize * stride + clip.left as usize * 4;
            let dst = &mut self.image.as_mut()[start..start + width];
            let bg = &self.background.as_raw()[start..start + width];
            let source_y = y.checked_sub(clip.top + offset);
            let Some(row) = source_y.filter(|&row| row < surface.height()) else {
                dst.copy_from_slice(bg);
                continue;
            };
            let pos = row as usize * width;
            let src = &surface.as_raw()[pos..pos + width];
            for ((value, &pixel), &base) in dst.iter_mut().zip(src).zip(bg) {
                let mixed = u16::from(pixel) * opacity + u16::from(base) * (255 - opacity);
                *value = ((mixed + 127) / 255).to_le_bytes()[0];
            }
        }
    }

    pub(super) fn notice_hit(&self, point: (f64, f64)) -> Option<(super::Rect, Action)> {
        if self.notice.leaving() {
            return None;
        }
        self.hits.iter().find_map(|&(mut rect, action)| {
            if !matches!(action, Action::Dismiss | Action::Cpp26Details)
                || rect[1] < 90.0
                || rect[1] >= 162.0
            {
                return None;
            }
            rect[1] += self.notice.offset();
            super::contains(rect, point).then_some((rect, action))
        })
    }
}

impl Ui<'_> {
    pub(super) fn discussion_icon(&mut self, center: f64) {
        // The Updates glyph is normalized to 36 units, without the original
        // XAML path's (2,3)..(23,24) inset in a 24-unit Canvas.
        let unit = 32.0 / 24.0;
        icon::paint(
            &mut self.canvas.target,
            &self.update_icons.discussion,
            (244.25 + 2.0 * unit, center - 16.0 + 3.0 * unit),
            (21.0 * unit, 36.0, [10, 132, 255], icon::FillRule::EvenOdd),
        );
    }

    fn discord_text(&mut self, lines: &[String], top: f64, width: f64) -> Result<()> {
        self.text(
            "settings.discordBanner.title",
            286.2,
            top + 8.05,
            width,
            13.5,
            [242, 244, 248],
        )?;
        for (index, line) in lines.iter().enumerate() {
            let y = top + 26.11 + 16.0 * f64::from(u32::try_from(index)?);
            self.canvas
                .left(line, (286.2, y, width), (11.5, [174, 183, 200]))?;
        }
        Ok(())
    }

    fn discord_actions(
        &mut self,
        prompt: &Prompt,
        center: f64,
        (x, dismiss, join): (f64, f64, f64),
    ) -> Result<()> {
        for (left, w, key, join) in [
            (x, dismiss, "settings.discordBanner.dismiss", false),
            (827.8 - join, join, "settings.discordBanner.join", true),
        ] {
            let bounds = [left, center - 19.0, w, 38.0];
            let (ink, transform) = if join {
                (super::WHITE, self.draw_discord_cta(bounds, key)?)
            } else {
                self.draw_discord_ghost(bounds, key)?
            };
            self.canvas.label(
                &self.locale.get(key),
                transform.point((left + w / 2.0, center)),
                (12.5, ink),
            )?;
            if prompt.requested {
                self.hits.push((bounds, Action::Discord(join)));
            }
        }
        Ok(())
    }

    fn discord_prompt(&mut self, prompt: &Prompt, bottom: f64) -> Result<f64> {
        let dismiss = self.button_width("settings.discordBanner.dismiss", 68.0, 13.0)?;
        let join = self.button_width("settings.discordBanner.join", 112.0, 16.0)?;
        let x = 827.8 - join - 8.0 - dismiss;
        let width = x - 14.0 - 286.2;
        let lines = self.wrap_lines(
            &self.locale.get("settings.discordBanner.message"),
            width,
            11.5,
        )?;
        let text_height = 18.11 + 16.0 * f64::from(u32::try_from(lines.len())?);
        let height = 26.4 + text_height.max(38.0);
        let y = bottom - height + prompt.offset();
        let center = y + height / 2.0;
        let rect = [225.0, y, 620.0, height];
        let opacity = prompt.animation.opacity();
        self.canvas.target.opacity = opacity;
        self.hits.push((rect, Action::PromptBackground));
        self.canvas.fill(rect, 10.0, [47, 54, 121]);
        self.canvas
            .fill([226.2, y + 1.2, 617.6, height - 2.4], 8.8, [15, 17, 26]);
        self.canvas.icon(
            (self.icons, 19),
            (258.2, center),
            (1.75, 0.0, [88, 101, 242]),
        );
        self.discord_text(&lines, center - text_height / 2.0, width)?;
        self.discord_actions(prompt, center, (x, dismiss, join))?;
        Ok(height)
    }

    fn summary_lines(&mut self, summary: &str, width: f64, bottom: f64) -> Result<Vec<String>> {
        let message = if summary.trim().is_empty() {
            "Pinned announcement on GitHub Discussions."
        } else {
            summary
        };
        let mut lines = self.wrap_lines(message, width, 11.5)?;
        // Leave both actions reachable even with an unusually long cached summary.
        let max_lines = ((bottom - 90.0 - 44.61) / 13.723).floor().max(1.0);
        let max_lines = usize::try_from(round_to_i32_ties_even(max_lines))?;
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                last.push('…');
            }
        }
        Ok(lines)
    }

    fn announcement_title(
        &mut self,
        title: &str,
        (index, count): (usize, usize),
        (title_y, width): (f64, f64),
    ) -> Result<()> {
        let mut title_width = width;
        if count > 1 {
            let badge = format!("{}/{}", index + 1, count);
            let scale = self.canvas.target.scale;
            let w = self.canvas.font.label(&badge, 10.5)?.advance / scale + 12.0;
            title_width -= 8.0 + w;
            let text = self.canvas.font.label(title, 13.5)?.advance / scale;
            let left = 290.25 + title_width.min(text) + 8.0;
            self.canvas
                .fill([left, title_y - 7.25, w, 14.5], 6.0, [15, 39, 67]);
            self.canvas
                .label(&badge, (left + w / 2.0, title_y), (10.5, [100, 181, 255]))?;
        }
        self.canvas
            .left(title, (290.25, title_y, title_width), (13.5, TEXT))?;
        Ok(())
    }

    fn announcement_actions(
        &mut self,
        prompt: &Prompt,
        center: f64,
        (x, dismiss, details): (f64, f64, f64),
    ) -> Result<()> {
        let first = self.hits.len();
        self.draw_button(
            [x, center - 17.0, dismiss, 34.0],
            "settings.cpp26Banner.dismiss",
            Action::Announcement(false),
            false,
        )?;
        self.draw_button(
            [827.75 - details, center - 17.0, details, 34.0],
            "settings.cpp26Banner.details",
            Action::Announcement(true),
            true,
        )?;
        if !prompt.requested {
            self.hits.truncate(first);
        }
        Ok(())
    }

    fn announcement_prompt(&mut self, prompt: &Prompt, bottom: f64) -> Result<()> {
        let items = &self.editor.notices.announcements;
        // During the exit animation keep rendering the last dismissed item.
        let index = self
            .editor
            .notices
            .announcement_index
            .min(items.len().saturating_sub(1));
        let Some(item) = items.get(index) else {
            return Ok(());
        };
        let dismiss = self.button_width("settings.cpp26Banner.dismiss", 68.0, 18.0)?;
        let details = self.button_width("settings.cpp26Banner.details", 110.0, 18.0)?;
        let x = 827.75 - details - 8.0 - dismiss;
        let width = x - 14.0 - 290.25;
        let lines = self.summary_lines(&item.summary, width, bottom)?;
        let text_height = 18.11 + 13.723 * f64::from(u32::try_from(lines.len())?);
        let height = 26.5 + text_height.max(34.0);
        let y = bottom - height + prompt.offset();
        let center = y + height / 2.0;
        let opacity = prompt.animation.opacity();
        self.prompt_shadow(y, height, opacity);
        self.canvas
            .fill([225.0, y, 620.0, height], 16.0, [13, 84, 157]);
        self.canvas
            .fill([226.25, y + 1.25, 617.5, height - 2.5], 14.75, [16, 22, 32]);
        self.discussion_icon(center);
        let title_y = center - text_height / 2.0 + 8.05;
        self.announcement_title(&item.title, (index, items.len()), (title_y, width))?;
        self.draw_lines(&lines, (290.25, title_y + 16.92), 11.5, 13.723)?;
        self.hits
            .push(([225.0, y, 620.0, height], Action::PromptBackground));
        self.announcement_actions(prompt, center, (x, dismiss, details))?;
        Ok(())
    }

    fn restart_background(&mut self, prompt: &Prompt, (y, height): (f64, f64), center: f64) {
        let rect = [225.0, y, 620.0, height];
        self.hits.push((rect, Action::PromptBackground));
        self.prompt_shadow(y, height, prompt.animation.opacity());
        self.canvas.fill(rect, 16.0, [154, 98, 12]);
        self.canvas
            .fill([226.25, y + 1.25, 617.5, height - 2.5], 14.75, [24, 20, 14]);
        icon::paint(
            &mut self.canvas.target,
            &self.update_icons.restart,
            (244.25, center - 16.0),
            (32.0, 24.0, [255, 159, 10], icon::FillRule::EvenOdd),
        );
    }

    fn restart_actions(
        &mut self,
        prompt: &Prompt,
        center: f64,
        (actions_x, later, now): (f64, f64, f64),
    ) -> Result<()> {
        let first = self.hits.len();
        self.draw_button(
            [actions_x, center - 17.0, later, 34.0],
            "settings.restartBanner.later",
            Action::RestartLater,
            false,
        )?;
        self.draw_button(
            [827.75 - now, center - 17.0, now, 34.0],
            "settings.restartBanner.restartNow",
            Action::RestartNow,
            true,
        )?;
        if !prompt.requested {
            self.hits.truncate(first);
        }
        Ok(())
    }

    fn restart_prompt(&mut self, prompt: &Prompt) -> Result<f64> {
        let later = self.button_width("settings.restartBanner.later", 68.0, 18.0)?;
        let now = self.button_width("settings.restartBanner.restartNow", 110.0, 18.0)?;
        let actions_x = 827.75 - now - 8.0 - later;
        let width = actions_x - 14.0 - 290.25;
        let lines = self.wrap_lines(
            &self.locale.get("settings.restartBanner.message"),
            width,
            11.5,
        )?;
        let text_height = 18.11 + 13.723 * f64::from(u32::try_from(lines.len())?);
        let height = 26.5 + text_height.max(34.0);
        let y = super::CONTENT_END + 4.0 - height + prompt.offset();
        let center = y + height / 2.0;
        self.restart_background(prompt, (y, height), center);
        let text_top = center - text_height / 2.0;
        self.text(
            "settings.restartBanner.title",
            290.25,
            text_top + 8.05,
            width,
            13.5,
            TEXT,
        )?;
        self.draw_lines(&lines, (290.25, text_top + 24.97), 11.5, 13.723)?;
        self.restart_actions(prompt, center, (actions_x, later, now))?;
        Ok(height)
    }

    fn prompt_shadow(&mut self, y: f64, height: f64, opacity: f64) {
        if self.editor.data.enable_shadow {
            for spread in (1..=20).rev().map(f64::from) {
                self.canvas.target.opacity = opacity * 0.045 * (1.0 - spread / 21.0);
                self.canvas.fill(
                    [
                        225.0 - spread,
                        y + 4.0 - spread,
                        620.0 + spread * 2.0,
                        height + spread * 2.0,
                    ],
                    16.0 + spread,
                    [0; 3],
                );
            }
        }
        self.canvas.target.opacity = opacity;
    }
}
