use super::view::Model;
use crate::Result;
use crate::canvas::layout_count;
use std::{
    borrow::Cow,
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use vnotch_core::{
    foundation::{
        markdown::{MarkdownIrOp, MarkdownOptions, markdown_build_ir},
        math::{MenuSurfaceMotionState, step_menu_surface},
    },
    i18n::LocaleService,
    settings::NotchSettings,
    spotlight::{
        AiProvider, AiUsageSnapshot, ChatPage, ChatSummary, SpotlightAiMessage, SpotlightSavedChat,
        format_model_name, prune_chat_request_context,
    },
};
use vnotch_rust::{
    events::{EventQueue, SharedSlice, SharedStr, SharedText, share_slice, share_str, static_text},
    sys::m09::{ai_client::SpotlightAiClient, chat_repo::ChatRepoActor, events::SpotlightEvent},
};

use super::chat_view::{
    Entry, RUN_BOLD, RUN_CODE, RUN_ITALIC, RUN_QUOTE, RUN_STRIKE, RichRun, Style,
};
fn token_count(value: i64, culture: &[u16]) -> Result<String> {
    use windows_sys::Win32::Globalization::{LOCALE_SGROUPING, LOCALE_STHOUSAND};
    let separator = crate::timer_view::locale_value(culture, LOCALE_STHOUSAND)?;
    let groups = crate::timer_view::locale_value(culture, LOCALE_SGROUPING)?;
    let mut digits = value.unsigned_abs().to_string();
    let mut end = digits.len();
    let mut width = 0;
    for group in groups.split(';').chain(std::iter::repeat("0")) {
        let size = group.parse::<usize>()?;
        if size > 0 {
            width = size;
        }
        if width == 0 || end <= width {
            break;
        }
        end -= width;
        digits.insert_str(end, &separator);
    }
    if value < 0 {
        digits.insert(0, '-');
    }
    Ok(digits)
}

struct ChatPanel<'a> {
    entries: &'a mut Vec<Entry>,
    buttons: &'a mut Vec<Button>,
    loc: &'a LocaleService,
}
impl ChatPanel<'_> {
    fn add(&mut self, style: Style, rect: [f64; 4], (label, button): (String, Button)) {
        self.entries.push(Entry::simple(style, label, rect));
        self.buttons.push(button);
    }
    fn add_msg(
        &mut self,
        (style, rect): (Style, [f64; 4]),
        (label, button): (String, Button),
        (msg_index, runs): (usize, Vec<RichRun>),
    ) {
        self.entries.push(Entry {
            style,
            label,
            rect,
            msg_index: Some(msg_index),
            runs,
        });
        self.buttons.push(button);
    }
    fn tr(&self, key: &str) -> String {
        self.loc.get(&format!("spotlight.ai.{key}"))
    }
    fn header(&mut self, chat: &Chat, font: &mut crate::text::Font, scale: f64) -> Result<()> {
        use Style::{Provider, Tool};
        let back = if chat.page.is_some() {
            Button::CloseHistory
        } else {
            Button::Back
        };
        self.add(
            Tool("\u{e72b}"),
            [25., 87., 32., 32.],
            (self.tr("back"), back),
        );
        let provider = format_model_name(&chat.model, &chat.provider);
        let width = (font.private_label(&provider, 12.)?.advance / scale + 57.).min(260.);
        self.add(
            Provider,
            [67., 87., width, 32.],
            (provider, Button::Providers),
        );
        self.tools(chat);
        if !chat.messages.is_empty() {
            self.metadata(chat, (font, scale), 67. + width + 12.)?;
        }
        Ok(())
    }
    fn metadata(
        &mut self,
        chat: &Chat,
        (font, scale): (&mut crate::text::Font, f64),
        left: f64,
    ) -> Result<()> {
        let units: usize = chat
            .messages
            .iter()
            .map(|m| m.content.encode_utf16().count())
            .sum();
        let culture = crate::widgets::calendar_culture(&self.loc.current_culture());
        let label = self
            .tr("metadata")
            .replace("{0}", &chat.messages.len().to_string())
            .replace("{1:N0}", &token_count(i64::try_from(units)?, &culture)?);
        let right = 568. - 12.;
        let width = (font.private_label(&label, 11.)?.advance / scale)
            .ceil()
            .min(right - left);
        self.add(
            Style::Metadata,
            [right - width, 87., width, 32.],
            (label, Button::None),
        );
        Ok(())
    }
    fn tools(&mut self, chat: &Chat) {
        use Style::{Copy, Tool};
        let has_messages = !chat.messages.is_empty();
        self.add(
            Copy(has_messages),
            [568., 87., 32., 32.],
            (
                self.tr("copy"),
                if has_messages {
                    Button::Copy
                } else {
                    Button::None
                },
            ),
        );
        if chat.enabled {
            let action = if chat.page.is_some() {
                Button::CloseHistory
            } else {
                Button::History(0)
            };
            self.add(
                Tool("\u{e81c}"),
                [609., 87., 36., 30.],
                (self.tr("history"), action),
            );
        }
        self.add(
            Tool("\u{e70f}"),
            [654., 87., 36., 30.],
            (self.tr("newChat"), Button::New),
        );
    }
    fn history_row_entry(&mut self, chat: &Chat, item: &ChatSummary, y: f64) -> Result<f64> {
        let label = history_label(item, self.loc)?;
        let height = if label.lines().count() > 2 { 70. } else { 52. };
        let current = !chat.id.is_empty() && item.id == chat.id;
        self.add(
            Style::History(AiProvider::parse(&item.provider), current),
            [25., y, 612., height],
            (label, Button::Load(item.id.clone())),
        );
        self.add(
            Style::Delete,
            [643., y + (height - 48.) * 0.5, 48., 48.],
            (self.tr("delete"), Button::Delete(item.id.clone())),
        );
        Ok(y + height + 6.)
    }

    fn history(
        &mut self,
        chat: &Chat,
        (start, page): (usize, &ChatPage),
        mut y: f64,
    ) -> Result<(f64, bool)> {
        let heading = format!("{}  {}", self.tr("history"), page.total_count);
        self.add(Style::Status, [25., y, 668., 26.], (heading, Button::None));
        y += 32.;
        if page.total_count == 0 {
            self.add(
                Style::Hint,
                [25., y, 668., 30.],
                (self.tr("noHistory"), Button::None),
            );
        }
        for item in &page.items {
            y = self.history_row_entry(chat, item, y)?;
        }
        let has_pager = start > 0 || start + page.items.len() < page.total_count;
        Ok((y + if has_pager { 42. } else { 6. }, has_pager))
    }

    fn pinned_history_paging(&mut self, start: usize, page: &ChatPage, y: f64) {
        use Style::Paging;
        let has_prev = start > 0;
        let has_next = start + page.items.len() < page.total_count;
        self.add(
            Paging(has_prev),
            [25., y, 310., 32.],
            (
                self.tr("previousPage"),
                if has_prev {
                    Button::History(start.saturating_sub(40))
                } else {
                    Button::None
                },
            ),
        );
        self.add(
            Paging(has_next),
            [376., y, 310., 32.],
            (
                self.tr("nextPage"),
                if has_next {
                    Button::History(start + 40)
                } else {
                    Button::None
                },
            ),
        );
    }
    fn welcome(&mut self, font: &mut crate::text::Font, scale: f64) -> Result<f64> {
        use Style::{Heading, Hint, Prompt};
        let title_height = 16. * super::view::DISPLAY_LINE_HEIGHT;
        self.add(
            Heading,
            [83., 156., 594., title_height],
            (self.tr("newChat"), Button::None),
        );
        let mut y = 156. + title_height + 5.;
        for line in font.private_lines(&self.tr("welcomeHint"), 12.5, 594.)? {
            self.add(Hint, [83., y - 2., 594., 20.], (line.into(), Button::None));
            y += 20.;
        }
        y += 16.;
        let mut x = 83.;
        for key in ["promptOne", "promptTwo"] {
            let label = self.tr(key);
            let width = (font.private_label(&label, 12.)?.advance / scale + 26.).min(594.);
            if x + width > 677. {
                x = 83.;
                y += 36.;
            }
            self.add(
                Prompt,
                [x, y, width, 32.],
                (label.clone(), Button::Prompt(label)),
            );
            x += width + 8.;
        }
        Ok(y + 32. + 4. + 18. + 8. + 22.)
    }
    fn prompt(
        &mut self,
        text: &str,
        (font, scale): (&mut crate::text::Font, f64),
        (global, mut y): (usize, f64),
    ) -> Result<f64> {
        let lines = font.private_lines(text, 13.5, 488.)?;
        let width = match lines.as_slice() {
            [line] => (font.private_label(line, 13.5)?.advance / scale + 32.)
                .ceil()
                .min(520.),
            _ => 520.,
        };
        let left = 687. - width;
        let height = 24. + 22. * layout_count(lines.len());
        self.add_msg(
            (Style::Bubble, [left, y + 4., width, height]),
            (String::new(), Button::None),
            (global, Vec::new()),
        );
        y += 14.;
        for line in lines {
            self.add_msg(
                (Style::User, [left, y, width, 22.]),
                (line.into(), Button::None),
                (global, Vec::new()),
            );
            y += 22.;
        }
        Ok(y + 30.)
    }

    fn paging(&mut self, chat: &Chat, y: f64) -> (f64, Option<f64>) {
        use Style::Paging;
        let start = chat.paging.first_visible(chat.messages.len());
        let older = start > 0 && (chat.enabled || start > chat.paging.offset);
        let latest = chat.paging.page_end.is_some();
        if !older && !latest {
            return (y, None);
        }
        self.add(
            Paging(older),
            [25., 136., 310., 32.],
            (
                self.tr("olderMessages"),
                if older {
                    Button::Older(start)
                } else {
                    Button::None
                },
            ),
        );
        self.add(
            Paging(latest),
            [376., 136., 310., 32.],
            (
                self.tr("latestMessages"),
                if latest { Button::Latest } else { Button::None },
            ),
        );
        (174., Some(174.))
    }

    fn response_header(&mut self, chat: &Chat, global: usize, y: f64) {
        let model = format_model_name(&chat.model, &chat.provider);
        self.add_msg(
            (Style::Identity, [25., y + 8., 628., 32.]),
            (model, Button::None),
            (global, Vec::new()),
        );
        self.add_msg(
            (Style::MessageCopy(global), [655., y + 8., 32., 32.]),
            (self.tr("copy"), Button::CopyMessage(global)),
            (global, Vec::new()),
        );
    }

    fn messages(
        &mut self,
        chat: &Chat,
        (font, scale): (&mut crate::text::Font, f64),
        start: f64,
    ) -> Result<(f64, Option<f64>)> {
        let (mut y, top) = self.paging(chat, start);
        let last_idx = chat.messages.len().saturating_sub(1);
        for index in chat.paging.visible_range(chat.messages.len()) {
            let message = &chat.paging.display_messages(&chat.messages)[index];
            let global = chat.paging.display_offset() + index;
            if message.role == "user" {
                y = self.prompt(&message.content, (font, scale), (global, y))?;
                continue;
            }
            let visible = chat.display_content(index);
            if visible.is_empty() {
                continue;
            }
            self.response_header(chat, global, y);
            y += 44.;
            let streaming = chat.running() && index == last_idx;
            y = self.markdown_ir(
                visible,
                (font, scale),
                (global, y, message.is_incomplete, streaming),
            )?;
            y += 28.;
        }
        if chat.running() && chat.reveal.visible_bytes == 0 {
            self.add(
                Style::Thinking,
                [25., y + 6., 600., 28.],
                (String::new(), Button::None),
            );
            y += 46.;
        }
        Ok((y, top))
    }

    fn markdown_ir(
        &mut self,
        text: &str,
        (font, scale): (&mut crate::text::Font, f64),
        (msg_idx, y, incomplete, streaming): (usize, f64, bool, bool),
    ) -> Result<f64> {
        let opts = MarkdownOptions {
            https_only_links: false,
            soft_break_as_space: false,
            stream_close_spans: incomplete,
            link_images: false,
        };
        let bytes = markdown_build_ir(text, opts)?;
        let ir_ops: Vec<MarkdownIrOp> = postcard::from_bytes(&bytes)?;
        let mut lay = MdLayout {
            panel: self,
            font,
            scale,
            msg_idx,
            streaming,
            char_cursor: 0,
            y,
            first_block: true,
        };
        lay.render_blocks(&ir_ops, (30., 687.), 0)?;
        Ok(lay.y)
    }

    fn usage(&self, chat: &Chat) -> Result<(String, Option<u8>)> {
        let mut parts = Vec::new();
        let mut quota = None;
        if let Some(usage) = &chat.usage {
            let culture = crate::widgets::calendar_culture(&self.loc.current_culture());
            if let Some(count) = usage.tokens {
                parts.push(
                    self.tr("usage.tokens")
                        .replace("{0}", &token_count(count, &culture)?),
                );
            }
            if let Some(remaining) = usage.remaining {
                let mut value = token_count(remaining, &culture)?;
                if let Some(limit) = usage.limit {
                    value.push_str(" / ");
                    value.push_str(&token_count(limit, &culture)?);
                    if limit > 0 {
                        let capacity = i128::from(limit);
                        let available = i128::from(remaining.clamp(0, limit));
                        quota = Some(u8::try_from((available * 100 + capacity / 2) / capacity)?);
                    }
                }
                parts.push(self.tr("usage.quota").replace("{0}", &value));
            }
        }
        if chat.provider == "DeepSeek"
            && let Some(balance) = &chat.balance
        {
            parts.push(self.tr("usage.balance").replace("{0}", balance));
        }
        Ok((parts.join(" · "), quota))
    }

    fn footer_status(&self, chat: &Chat) -> (Style, String) {
        let error = chat.status.ends_with("Error")
            || matches!(
                chat.status.as_ref(),
                "spotlight.ai.configure"
                    | "spotlight.ai.tooLong"
                    | "spotlight.ai.requestTimeout"
                    | "spotlight.ai.timeout"
                    | "spotlight.ai.usage.failed"
            );
        if error {
            let mut text = self.loc.get(&chat.status);
            if let Some(diag) = &chat.meta.diagnostic {
                text.push_str(" (");
                text.push_str(diag);
                text.push(')');
            }
            (Style::Error, text)
        } else if let Some(secs) = chat.waiting_elapsed_secs() {
            let waiting = self
                .loc
                .get("spotlight.ai.waiting")
                .replace("{0}", &secs.to_string());
            (Style::Footer, waiting)
        } else if chat.status.is_empty() || chat.running() {
            (Style::Footer, String::new())
        } else {
            (Style::Footer, self.loc.get(&chat.status))
        }
    }

    fn footer_usage(
        &mut self,
        mut right: f64,
        center: f64,
        (refresh, quota): (Option<bool>, Option<u8>),
    ) {
        if let Some(enabled) = refresh {
            right -= 32.;

            self.add(
                Style::Refresh(enabled),
                [right, center - 16., 32., 32.],
                (
                    self.tr("usage.refresh"),
                    if enabled {
                        Button::RefreshBalance
                    } else {
                        Button::None
                    },
                ),
            );
            right -= 4.;
        }
        if let Some(percent) = quota {
            self.add(
                Style::Quota(percent),
                [right - 40., center - 1.5, 40., 3.],
                (String::new(), Button::None),
            );
        }
    }

    fn footer_text(
        &mut self,
        lines: Vec<&str>,
        (left, text_right, center): (f64, f64, f64),
        (style, agent_y): (Style, Option<f64>),
    ) {
        if let Some(cy) = agent_y {
            self.add(
                Style::Composing,
                [25., cy - 12., 173., 24.],
                (String::new(), Button::None),
            );
        }
        let start = center - layout_count(lines.len()) * 8.;
        for (i, line) in lines.into_iter().enumerate() {
            self.add(
                style,
                [left, start + layout_count(i) * 16., text_right - left, 16.],
                (line.to_owned(), Button::None),
            );
        }
    }

    fn footer(
        &mut self,
        chat: &Chat,
        font: &mut crate::text::Font,
        end: f64,
    ) -> Result<(f64, Option<f64>)> {
        let (usage, quota) = self.usage(chat)?;
        let show_refresh = chat.provider == "DeepSeek"
            && (!usage.is_empty()
                || chat.deepseek_key == DeepSeekKeyState::Configured
                || chat.status == "spotlight.ai.usage.failed");
        let refresh = show_refresh.then_some(chat.balance_request.is_none());
        let (style, status) = self.footer_status(chat);
        let right = 639.;
        let text_right = right
            - if refresh.is_some() { 36. } else { 0. }
            - if quota.is_some() { 48. } else { 0. };
        let composing = chat.running() && chat.reveal.visible_bytes > 0;
        let text = match (status.is_empty(), usage.is_empty()) {
            (false, false) => format!("{status} · {usage}"),
            (false, true) => status,
            _ => usage,
        };
        let (lines, left, extra) = footer_lines(font, &text, text_right, composing)?;
        let height = (layout_count(lines.len()) * 16. + 6.).max(44.) + extra;
        let top = (end + 12.).clamp(268. - height, 494. - height);
        let center = top + f64::midpoint(height, extra);
        let agent_y = composing.then_some(if extra > 0. { top + 12. } else { center });
        self.footer_text(lines, (left, text_right, center), (style, agent_y));
        self.footer_usage(right, center, (refresh, quota));
        if let Some(request) = chat.current {
            self.add(
                Style::Stop,
                [651., top + (height - 44.) * 0.5, 44., 44.],
                (self.tr("stop"), Button::Stop(request)),
            );
        }

        Ok((end + 12. + height, Some(top - 12.)))
    }
    fn populate(
        &mut self,
        chat: &Chat,
        font: &mut crate::text::Font,
        scale: f64,
    ) -> Result<(f64, Option<f64>, Option<f64>)> {
        self.header(chat, font, scale)?;
        let y = 138.;
        let (y, chat_top, history_pager) = if let Some((start, page)) = &chat.page {
            let (end_y, has_pager) = self.history(chat, (*start, page), y)?;
            (end_y, None, has_pager.then_some((*start, page)))
        } else if chat.messages.is_empty() {
            (self.welcome(font, scale)?, None, None)
        } else {
            let (end_y, top) = self.messages(chat, (font, scale), y)?;
            (end_y, top, None)
        };
        let (total_y, mut bottom) = self.footer(chat, font, y)?;
        if let (Some((start, page)), Some(foot_top)) = (history_pager, bottom) {
            self.pinned_history_paging(start, page, foot_top - 36.);
            bottom = Some(foot_top - 42.);
        }
        Ok((total_y, bottom, chat_top))
    }
}

struct InlineSpan {
    text: String,
    flags: u8,
    char_start: usize,
}

fn split_word_chunks(text: &str, base_char: usize) -> Vec<(&str, usize, usize)> {
    let mut out = Vec::new();
    let mut start_b = 0;
    let mut start_c = base_char;
    let mut c_idx = base_char;
    let mut in_ws = false;
    for (b_idx, ch) in text.char_indices() {
        let ws = ch.is_whitespace();
        if b_idx > start_b && ws != in_ws {
            out.push((&text[start_b..b_idx], start_c, c_idx));
            start_b = b_idx;
            start_c = c_idx;
        }
        in_ws = ws;
        c_idx += 1;
    }
    if start_b < text.len() {
        out.push((&text[start_b..], start_c, c_idx));
    }
    out
}

fn push_segment_runs(
    plain: &str,
    (lo, hi, s0, flags, ch_base): (usize, usize, usize, u8, usize),
    (font, scale, base_size, streaming): (&mut crate::text::Font, f64, f32, bool),
    (runs, x): (&mut Vec<RichRun>, &mut f64),
) -> Result<()> {
    let skip_chars = plain[s0..lo].chars().count();
    let size = if flags & RUN_CODE != 0 {
        12.
    } else {
        base_size
    };
    let pad = if flags & RUN_CODE != 0 { 2. } else { 0. };
    let chunks = if streaming {
        split_word_chunks(&plain[lo..hi], ch_base + skip_chars)
    } else {
        let end_c = ch_base + skip_chars + plain[lo..hi].chars().count();
        vec![(&plain[lo..hi], ch_base + skip_chars, end_c)]
    };
    for (chunk, c0, _c1) in chunks {
        *x += pad;
        let w = font.private_label(chunk, size)?.advance / scale;
        runs.push(RichRun {
            text: chunk.to_owned(),
            x_offset: *x,
            width: w,
            size,
            flags,
            char_start: c0,
        });
        *x += w + pad;
    }
    Ok(())
}

fn build_line_runs(
    plain: &str,
    (line_lo, line_hi): (usize, usize),
    segs: &[(usize, usize, u8, usize)],
    spec: (&mut crate::text::Font, f64, f32, bool),
) -> Result<Vec<RichRun>> {
    let rich_mask = RUN_CODE | RUN_ITALIC | RUN_STRIKE | RUN_QUOTE;
    let needs_runs = spec.3
        || segs
            .iter()
            .any(|&(s0, s1, fl, _)| s1 > line_lo && s0 < line_hi && (fl & rich_mask) != 0);
    if !needs_runs {
        return Ok(Vec::new());
    }
    let (font, scale, base_size, streaming) = spec;
    let mut runs = Vec::new();
    let mut x = 0.;
    for &(s0, s1, flags, ch_base) in segs {
        let (lo, hi) = (s0.max(line_lo), s1.min(line_hi));
        if hi > lo {
            push_segment_runs(
                plain,
                (lo, hi, s0, flags, ch_base),
                (font, scale, base_size, streaming),
                (&mut runs, &mut x),
            )?;
        }
    }
    Ok(runs)
}

fn plain_char_count(md: &str, incomplete: bool) -> usize {
    let opts = MarkdownOptions {
        stream_close_spans: incomplete,
        ..Default::default()
    };
    let Ok(bytes) = markdown_build_ir(md, opts) else {
        return md.chars().count();
    };
    let Ok(ir_ops) = postcard::from_bytes::<Vec<MarkdownIrOp>>(&bytes) else {
        return md.chars().count();
    };
    let mut links: Vec<String> = Vec::new();
    let mut total = 0;
    for op in &ir_ops {
        match op {
            MarkdownIrOp::Text(s) | MarkdownIrOp::CodeInline(s) => total += s.chars().count(),
            MarkdownIrOp::TaskCheck(_) => total += 2,
            MarkdownIrOp::StartLink { url, .. } => links.push(url.clone()),
            MarkdownIrOp::EndLink => {
                if let Some(u) = links.pop()
                    && !u.is_empty()
                {
                    total += u.chars().count() + 3;
                }
            }
            _ => {}
        }
    }
    total
}

struct MdLayout<'a, 'b> {
    panel: &'a mut ChatPanel<'b>,
    font: &'a mut crate::text::Font,
    scale: f64,
    msg_idx: usize,
    streaming: bool,
    char_cursor: usize,
    y: f64,
    first_block: bool,
}

impl MdLayout<'_, '_> {
    fn push_span(&mut self, line: &mut Vec<InlineSpan>, text: String, flags: u8) {
        let len = text.chars().count();
        line.push(InlineSpan {
            text,
            flags,
            char_start: self.char_cursor,
        });
        self.char_cursor += len;
    }

    fn collect_inlines(
        &mut self,
        (ops, idx): (&[MarkdownIrOp], &mut usize),
        end_op: &MarkdownIrOp,
        quote_depth: u8,
    ) -> Vec<Vec<InlineSpan>> {
        let mut lines: Vec<Vec<InlineSpan>> = vec![Vec::new()];
        let mut flags = if quote_depth > 0 { RUN_QUOTE } else { 0 };
        let mut hrefs: Vec<String> = Vec::new();
        while *idx < ops.len() && &ops[*idx] != end_op {
            self.step_inline(&ops[*idx], &mut lines, (&mut flags, &mut hrefs));
            *idx += 1;
        }
        if *idx < ops.len() && &ops[*idx] == end_op {
            *idx += 1;
        }
        lines
    }

    fn step_inline(
        &mut self,
        op: &MarkdownIrOp,
        lines: &mut Vec<Vec<InlineSpan>>,
        (flags, hrefs): (&mut u8, &mut Vec<String>),
    ) {
        let Some(cur) = lines.last_mut() else {
            return;
        };
        match op {
            MarkdownIrOp::Text(s) => self.push_span(cur, s.clone(), *flags),
            MarkdownIrOp::CodeInline(s) => self.push_span(cur, s.clone(), *flags | RUN_CODE),
            MarkdownIrOp::TaskCheck(done) => {
                self.push_span(cur, if *done { "☑ " } else { "☐ " }.into(), *flags);
            }
            MarkdownIrOp::StartStrong => *flags |= RUN_BOLD,
            MarkdownIrOp::EndStrong => *flags &= !RUN_BOLD,
            MarkdownIrOp::StartEmphasis => *flags |= RUN_ITALIC,
            MarkdownIrOp::EndEmphasis => *flags &= !RUN_ITALIC,
            MarkdownIrOp::StartStrikethrough => *flags |= RUN_STRIKE,
            MarkdownIrOp::EndStrikethrough => *flags &= !RUN_STRIKE,
            MarkdownIrOp::StartLink { url, .. } => hrefs.push(url.clone()),
            MarkdownIrOp::EndLink => {
                if let Some(u) = hrefs.pop()
                    && !u.is_empty()
                {
                    self.push_span(cur, format!(" ({u})"), *flags);
                }
            }
            MarkdownIrOp::SoftBreak | MarkdownIrOp::HardBreak => lines.push(Vec::new()),
            _ => {}
        }
    }

    fn wrap_plain_ranges(
        &mut self,
        plain: &str,
        size: f32,
        max_w: f64,
    ) -> Result<Vec<(String, (usize, usize))>> {
        let mut scan = 0;
        Ok(self
            .font
            .private_lines(plain, size, max_w)?
            .into_iter()
            .map(|line| {
                let pos = plain[scan..].find(line).map_or(scan, |p| scan + p);
                scan = pos + line.len();
                (line.to_owned(), (pos, scan))
            })
            .collect())
    }

    fn emit_span_line(
        &mut self,
        spans: &[InlineSpan],
        (left, max_w): (f64, f64),
        (style, size, line_h): (Style, f32, f64),
    ) -> Result<()> {
        let mut plain = String::new();
        let mut segs = Vec::with_capacity(spans.len());
        for sp in spans {
            let s0 = plain.len();
            plain.push_str(&sp.text);
            segs.push((s0, plain.len(), sp.flags, sp.char_start));
        }
        if plain.is_empty() {
            return Ok(());
        }
        let items = self.wrap_plain_ranges(&plain, size, max_w)?;
        for (line, range) in items {
            let runs = build_line_runs(
                &plain,
                range,
                &segs,
                (self.font, self.scale, size, self.streaming),
            )?;
            self.panel.add_msg(
                (style, [left, self.y + 2., max_w, line_h]),
                (line, Button::None),
                (self.msg_idx, runs),
            );
            self.y += line_h;
        }
        Ok(())
    }

    fn render_blocks(
        &mut self,
        ops: &[MarkdownIrOp],
        (left, right): (f64, f64),
        quote: u8,
    ) -> Result<()> {
        let mut idx = 0;
        while idx < ops.len() {
            self.render_one_block((ops, &mut idx), (left, right), quote)?;
        }
        Ok(())
    }

    fn render_rule(&mut self, (left, right): (f64, f64)) {
        if !self.first_block {
            self.y += 4.;
        }
        self.first_block = false;
        self.panel.add_msg(
            (
                Style::Rule,
                [left, self.y + 8., (right - left).max(16.), 1.],
            ),
            (String::new(), Button::None),
            (self.msg_idx, Vec::new()),
        );
        self.y += 17.;
    }

    fn render_one_block(
        &mut self,
        (ops, idx): (&[MarkdownIrOp], &mut usize),
        bounds: (f64, f64),
        quote: u8,
    ) -> Result<()> {
        let op = &ops[*idx];
        *idx += 1;
        match op {
            MarkdownIrOp::StartParagraph => self.render_para((ops, idx), bounds, quote),
            MarkdownIrOp::StartHeading { level } => {
                self.render_heading((ops, idx), bounds, (*level, quote))
            }
            MarkdownIrOp::StartCodeBlock { .. } => self.render_code(ops, idx, bounds),
            MarkdownIrOp::StartBlockQuote => self.render_quote((ops, idx), bounds, quote),
            MarkdownIrOp::StartList { ordered, start } => {
                self.render_list((ops, idx), bounds, ((*ordered, *start), quote))
            }
            MarkdownIrOp::StartTable { alignments } => {
                let aligns = alignments.clone();
                self.render_table((ops, idx), bounds, &aligns);
                Ok(())
            }
            MarkdownIrOp::Rule => {
                self.render_rule(bounds);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn render_para(
        &mut self,
        stream: (&[MarkdownIrOp], &mut usize),
        (left, right): (f64, f64),
        quote: u8,
    ) -> Result<()> {
        if !self.first_block {
            self.y += 8.;
        }
        self.first_block = false;
        let lines = self.collect_inlines(stream, &MarkdownIrOp::EndParagraph, quote);
        for spans in lines {
            self.emit_span_line(
                &spans,
                (left, (right - left).max(40.)),
                (Style::Assistant, 13.5, 22.),
            )?;
        }
        Ok(())
    }

    fn render_heading(
        &mut self,
        stream: (&[MarkdownIrOp], &mut usize),
        (left, right): (f64, f64),
        (level, quote): (u8, u8),
    ) -> Result<()> {
        if !self.first_block {
            self.y += 10.;
        }
        self.first_block = false;
        let size = (20. - f32::from(level.saturating_sub(1)) * 2.).max(14.);
        let line_h = f64::from(size) * 1.45;
        let lines = self.collect_inlines(stream, &MarkdownIrOp::EndHeading, quote);
        for spans in lines {
            self.emit_span_line(
                &spans,
                (left, (right - left).max(40.)),
                (Style::RichHeading(size), size, line_h),
            )?;
        }
        self.y += 4.;
        Ok(())
    }

    fn collect_code_lines(
        &mut self,
        ops: &[MarkdownIrOp],
        idx: &mut usize,
        max_w: f64,
    ) -> Result<Vec<String>> {
        let mut raw = String::new();
        while *idx < ops.len() && ops[*idx] != MarkdownIrOp::EndCodeBlock {
            if let MarkdownIrOp::Text(s) = &ops[*idx] {
                raw.push_str(s);
                self.char_cursor += s.chars().count();
            }
            *idx += 1;
        }
        if *idx < ops.len() {
            *idx += 1;
        }
        let mut wrapped = Vec::new();
        for src in raw.trim_end_matches('\n').split('\n') {
            if src.is_empty() {
                wrapped.push(String::new());
            } else {
                for l in self.font.private_lines(src, 12.5, max_w)? {
                    wrapped.push(l.to_owned());
                }
            }
        }
        Ok(wrapped)
    }

    fn render_code(
        &mut self,
        ops: &[MarkdownIrOp],
        idx: &mut usize,
        (left, right): (f64, f64),
    ) -> Result<()> {
        let max_w = (right - left - 24.).max(40.);
        let wrapped = self.collect_code_lines(ops, idx, max_w)?;
        if !self.first_block {
            self.y += 6.;
        }
        self.first_block = false;
        let line_h = 19.;
        let box_h = 20. + line_h * layout_count(wrapped.len().max(1));
        self.panel.add_msg(
            (
                Style::CodeBox,
                [left, self.y, (right - left).max(64.), box_h],
            ),
            (String::new(), Button::None),
            (self.msg_idx, Vec::new()),
        );
        let mut ly = self.y + 10.;
        for line in wrapped {
            self.panel.add_msg(
                (Style::CodeLine, [left + 12., ly, max_w, line_h]),
                (line, Button::None),
                (self.msg_idx, Vec::new()),
            );
            ly += line_h;
        }
        self.y += box_h + 4.;
        Ok(())
    }

    fn render_quote(
        &mut self,
        (ops, idx): (&[MarkdownIrOp], &mut usize),
        (left, right): (f64, f64),
        quote: u8,
    ) -> Result<()> {
        if !self.first_block {
            self.y += 6.;
        }
        let start_y = self.y;
        self.first_block = true;
        while *idx < ops.len() && ops[*idx] != MarkdownIrOp::EndBlockQuote {
            self.render_one_block((ops, idx), (left + 15., right), quote + 1)?;
        }
        if *idx < ops.len() {
            *idx += 1;
        }
        self.first_block = false;
        let bar_h = (self.y - start_y).max(20.);
        self.panel.add_msg(
            (Style::QuoteBar, [left, start_y + 2., 3., bar_h]),
            (String::new(), Button::None),
            (self.msg_idx, Vec::new()),
        );
        Ok(())
    }

    fn render_list(
        &mut self,
        (ops, idx): (&[MarkdownIrOp], &mut usize),
        (left, right): (f64, f64),
        ((ordered, start), quote): ((bool, u64), u8),
    ) -> Result<()> {
        let mut item_num = start.max(1);
        while *idx < ops.len() && ops[*idx] != MarkdownIrOp::EndList {
            if ops[*idx] != MarkdownIrOp::StartItem {
                *idx += 1;
                continue;
            }
            *idx += 1;
            if !self.first_block {
                self.y += 8.;
            }
            self.first_block = true;
            let marker = if ordered {
                format!("{item_num}.")
            } else {
                "•".into()
            };
            item_num += 1;
            self.panel.add_msg(
                (Style::Assistant, [left + 5., self.y + 2., 20., 22.]),
                (marker, Button::None),
                (self.msg_idx, Vec::new()),
            );
            self.render_list_item((ops, idx), (left + 22., right), quote)?;
            self.first_block = false;
        }
        if *idx < ops.len() {
            *idx += 1;
        }
        Ok(())
    }

    fn render_list_item(
        &mut self,
        (ops, idx): (&[MarkdownIrOp], &mut usize),
        (body_left, right): (f64, f64),
        quote: u8,
    ) -> Result<()> {
        let mut loose = vec![Vec::new()];
        let mut flags = if quote > 0 { RUN_QUOTE } else { 0 };
        let mut links = Vec::new();
        let flush_loose = |this: &mut Self, lines: &mut Vec<Vec<InlineSpan>>| -> Result<()> {
            for spans in std::mem::replace(lines, vec![Vec::new()]) {
                if !spans.is_empty() {
                    this.first_block = false;
                    this.emit_span_line(
                        &spans,
                        (body_left, (right - body_left).max(40.)),
                        (Style::Assistant, 13.5, 22.),
                    )?;
                }
            }
            Ok(())
        };
        while *idx < ops.len() && ops[*idx] != MarkdownIrOp::EndItem {
            if is_inline_op(&ops[*idx]) {
                self.step_inline(&ops[*idx], &mut loose, (&mut flags, &mut links));
                *idx += 1;
            } else {
                flush_loose(self, &mut loose)?;
                self.render_one_block((ops, idx), (body_left, right), quote)?;
            }
        }
        flush_loose(self, &mut loose)?;
        if *idx < ops.len() {
            *idx += 1;
        }
        Ok(())
    }

    fn render_table(
        &mut self,
        (ops, idx): (&[MarkdownIrOp], &mut usize),
        (left, right): (f64, f64),
        aligns: &[u8],
    ) {
        let rows = collect_table_rows(ops, idx, &mut self.char_cursor);
        let cols = rows
            .iter()
            .map(|(_, cells)| cells.len())
            .max()
            .unwrap_or(0)
            .max(1);
        if !self.first_block {
            self.y += 8.;
        }
        self.first_block = false;
        let col_w = (right - left).max(60.) / layout_count(cols);
        for (is_header, cells) in rows {
            for (c_idx, cell) in cells.into_iter().enumerate() {
                let align = aligns.get(c_idx).copied().unwrap_or(0);
                self.panel.add_msg(
                    (
                        Style::TableCell(is_header, align),
                        [left + col_w * layout_count(c_idx), self.y, col_w, 28.],
                    ),
                    (cell, Button::None),
                    (self.msg_idx, Vec::new()),
                );
            }
            self.y += 28.;
        }
        self.y += 4.;
    }
}

type TableRow = (bool, Vec<String>);

fn is_inline_op(op: &MarkdownIrOp) -> bool {
    matches!(
        op,
        MarkdownIrOp::Text(_)
            | MarkdownIrOp::CodeInline(_)
            | MarkdownIrOp::SoftBreak
            | MarkdownIrOp::HardBreak
            | MarkdownIrOp::TaskCheck(_)
            | MarkdownIrOp::StartEmphasis
            | MarkdownIrOp::EndEmphasis
            | MarkdownIrOp::StartStrong
            | MarkdownIrOp::EndStrong
            | MarkdownIrOp::StartStrikethrough
            | MarkdownIrOp::EndStrikethrough
            | MarkdownIrOp::StartLink { .. }
            | MarkdownIrOp::EndLink
    )
}

fn step_table_op(
    op: &MarkdownIrOp,
    (rows, cur_row): (&mut Vec<TableRow>, &mut Option<TableRow>),
    (cur_cell, in_head): (&mut Option<String>, &mut bool),
    char_cursor: &mut usize,
) {
    match op {
        MarkdownIrOp::StartTableHead => {
            *in_head = true;
            *cur_row = Some((true, Vec::new()));
        }
        MarkdownIrOp::EndTableHead => {
            if let Some(row) = cur_row.take()
                && !row.1.is_empty()
            {
                rows.push(row);
            }
            *in_head = false;
        }
        MarkdownIrOp::StartTableRow => *cur_row = Some((*in_head, Vec::new())),
        MarkdownIrOp::EndTableRow => {
            if let Some(row) = cur_row.take() {
                rows.push(row);
            }
        }
        MarkdownIrOp::StartTableCell => *cur_cell = Some(String::new()),
        MarkdownIrOp::EndTableCell => {
            if let (Some((_, cells)), Some(text)) = (cur_row, cur_cell.take()) {
                cells.push(text);
            }
        }
        MarkdownIrOp::Text(s) | MarkdownIrOp::CodeInline(s) => {
            if let Some(cell) = cur_cell {
                cell.push_str(s);
            }
            *char_cursor += s.chars().count();
        }
        _ => {}
    }
}

fn collect_table_rows(
    ops: &[MarkdownIrOp],
    idx: &mut usize,
    char_cursor: &mut usize,
) -> Vec<(bool, Vec<String>)> {
    let mut rows = Vec::new();
    let mut in_head = false;
    let mut cur_row: Option<(bool, Vec<String>)> = None;
    let mut cur_cell: Option<String> = None;
    while *idx < ops.len() && ops[*idx] != MarkdownIrOp::EndTable {
        step_table_op(
            &ops[*idx],
            (&mut rows, &mut cur_row),
            (&mut cur_cell, &mut in_head),
            char_cursor,
        );
        *idx += 1;
    }
    if *idx < ops.len() {
        *idx += 1;
    }
    rows
}

fn footer_lines<'a>(
    font: &mut crate::text::Font,
    text: &'a str,
    text_right: f64,
    composing: bool,
) -> Result<(Vec<&'a str>, f64, f64)> {
    let mut left = if composing { 208. } else { 25. };
    let mut lines = if text.is_empty() {
        Vec::new()
    } else {
        font.private_lines(text, 11., text_right - left - 12.)?
    };
    if lines.len() > 2 && composing {
        left = 25.;
        lines = font.private_lines(text, 11., text_right - left - 12.)?;
    }
    let extra = if composing && left < 100. { 28. } else { 0. };

    Ok((lines, left, extra))
}

fn history_label(item: &ChatSummary, loc: &LocaleService) -> Result<String> {
    use vnotch_core::foundation::markdown::markdown_plain_preview;
    use windows_sys::Win32::Globalization::LOCALE_SSHORTDATE;
    let mut lines = vec![item.title.replace(['\r', '\n'], " ")];
    let preview = markdown_plain_preview(&item.preview);
    if !preview.is_empty() {
        lines.push(preview.replace(['\r', '\n'], " "));
    }
    let model = format_model_name(&item.model, &item.provider);
    let millis = item.updated_utc_ticks / 10_000 - 62_135_596_800_000;
    if let Some(time) = crate::settings_editor::local_system_time(millis) {
        let culture = crate::widgets::calendar_culture(&loc.current_culture());
        let pattern = crate::timer_view::locale_value(&culture, LOCALE_SSHORTDATE)?;
        let date = crate::widgets::date_label(&time, &culture, &pattern)?;
        let clock = crate::usage_view::local_label(loc, millis.div_euclid(1000), false)?;
        lines.push(format!("{model} · {date} {clock}"));
    } else {
        lines.push(model);
    }
    Ok(lines.join("\n"))
}

fn config<'a>(s: &'a NotchSettings, provider: &str) -> (&'a str, &'a str) {
    let (key, model) = match provider {
        "OpenAI" => (&s.spotlight_open_ai_api_key, &s.spotlight_open_ai_model),
        "Claude" => (&s.spotlight_claude_api_key, &s.spotlight_claude_model),
        "Gemini" => (&s.spotlight_gemini_api_key, &s.spotlight_gemini_model),
        "DeepSeek" => (&s.spotlight_deep_seek_api_key, &s.spotlight_deep_seek_model),
        _ => return ("", ""),
    };
    (key.as_deref().unwrap_or_default().trim(), model.trim())
}
fn online(s: &NotchSettings) -> bool {
    !s.enable_local_only_mode && s.allow_online_ai
}

pub struct ProviderMenu {
    pub choices: [(AiProvider, Option<String>); 4],
    pub focus: Option<AiProvider>,
    pub pressed: Option<AiProvider>,
    pub(super) buttons: crate::motion::ButtonSprings<AiProvider>,
    pub(super) motion: MenuSurfaceMotionState,
    pub(super) liquid: bool,
    pub(super) highlight: super::motion::Glide,
    highlight_moving: bool,
    last_frame: Option<f64>,
}

fn resting_menu_motion() -> MenuSurfaceMotionState {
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

impl ProviderMenu {
    pub fn new(settings: &NotchSettings, current: Option<AiProvider>) -> Self {
        use AiProvider::{Claude, DeepSeek, Gemini, OpenAi};
        let choices = [OpenAi, Gemini, Claude, DeepSeek].map(|provider| {
            let (key, model) = config(settings, provider.as_str());
            let configured = !key.is_empty() && !model.is_empty();
            (provider, configured.then(|| model.to_owned()))
        });
        let focus = choices
            .iter()
            .filter(|(_, model)| model.is_some())
            .map(|(provider, _)| *provider)
            .min_by_key(|provider| Some(*provider) != current);
        let mut highlight = super::motion::Glide::default();
        if let Some(i) = choices.iter().position(|(p, _)| Some(*p) == focus) {
            highlight.snap_to(Some((128. + layout_count(i) * 44., 44.)));
        }
        Self {
            choices,
            focus,
            pressed: None,
            buttons: Default::default(),
            motion: resting_menu_motion(),
            liquid: settings.notch_style.eq_ignore_ascii_case("liquidglass"),
            highlight,
            highlight_moving: false,
            last_frame: None,
        }
    }

    pub fn open_from_pointer(&mut self, now: f64) {
        self.motion.scale_x = 0.985;
        self.motion.scale_y = 1. - (1. - self.motion.scale_x) * 0.65;
        self.motion.y = -2.;
        self.motion.opacity = 0.;
        self.sync_shape();
        self.last_frame = Some(now);
    }

    pub(super) fn sync_shape(&mut self) {
        if self.liquid {
            let t = self.motion.opacity;
            self.motion.scale_x = crate::motion::mix(33. / 280., 1., t);
            self.motion.scale_y = crate::motion::mix(33. / 186., 1., t);
            self.motion.y = -33. * (1. - t);
        }
    }

    pub fn moving(&self) -> bool {
        self.last_frame.is_some() || self.highlight_moving || self.buttons.moving()
    }

    pub fn advance(&mut self, now: f64, reduced: bool) {
        self.buttons.step(now, reduced);
        if let Some(last) = self.last_frame {
            let seconds = (now - last) / 1000.;
            let settled = if self.liquid {
                let done = crate::menu_motion::step_liquid_open(&mut self.motion, seconds, reduced);
                self.sync_shape();
                done
            } else {
                step_menu_surface(&mut self.motion, seconds, reduced)
            };
            self.last_frame = (!settled).then_some(now);
        }
        if reduced {
            self.highlight.snap_to(self.focus.and_then(|target| {
                self.choices
                    .iter()
                    .position(|(p, _)| *p == target)
                    .map(|i| (128. + layout_count(i) * 44., 44.))
            }));
        }
        self.highlight_moving = self.highlight.moving(now);
    }

    pub fn set_focus(&mut self, focus: Option<AiProvider>, now: f64, reduced: bool) {
        self.focus = focus;
        self.buttons.step(now, reduced);
        self.buttons
            .sync(self.focus.as_ref(), self.pressed.as_ref(), reduced);
        let rect = focus.and_then(|target| {
            self.choices
                .iter()
                .position(|(p, _)| *p == target)
                .map(|i| (128. + layout_count(i) * 44., 44.))
        });
        self.highlight.track(rect, now, reduced);
        self.highlight_moving = self.highlight.moving(now);
    }

    pub fn set_pressed(&mut self, pressed: Option<AiProvider>, now: f64, reduced: bool) {
        self.pressed = pressed;
        self.buttons.step(now, reduced);
        self.buttons
            .sync(self.focus.as_ref(), self.pressed.as_ref(), reduced);
        let dur = if reduced { 0. } else { 110. };
        self.highlight.press(pressed.is_some(), now, dur);
        self.highlight_moving = self.highlight.moving(now);
    }

    #[cfg(test)]
    pub fn step(&mut self, backwards: bool) {
        self.step_at(if backwards { -1 } else { 1 }, 0., true);
    }

    pub fn step_at(&mut self, delta: i32, now: f64, reduced: bool) {
        let count = self.choices.len();
        let back = delta < 0;
        let mut index = self
            .choices
            .iter()
            .position(|(p, _)| Some(*p) == self.focus)
            .unwrap_or(if back { 0 } else { count - 1 });
        for _ in 0..count {
            index = (index + if back { count - 1 } else { 1 }) % count;
            if self.choices[index].1.is_some() {
                self.set_focus(Some(self.choices[index].0), now, reduced);
                break;
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Button {
    Back,
    CloseHistory,
    Providers,
    New,
    Stop(u64),
    RefreshBalance,
    Copy,
    CopyMessage(usize),
    History(usize),
    Load(String),
    Older(usize),
    Latest,
    Delete(String),
    Prompt(String),
    None,
}
enum HistoryReply {
    Restored(Box<SpotlightSavedChat>),
    Selected(Box<SpotlightSavedChat>, usize),
    Copied(String),
    Flushed,
    Page(usize, ChatPage),
    Failed,
}

enum HistoryCommand {
    Restore(String, String),
    Load(String, usize),
    Copy(String, usize, String, std::sync::Weak<()>),
    Save(Box<SpotlightSavedChat>, bool),
    List(usize),
    Delete(String, usize),
    Release,
}

impl HistoryCommand {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep replies alongside history command variants"
    )]
    fn run(self, store: &ChatRepoActor) -> Result<Option<HistoryReply>> {
        let result = match self {
            Self::Restore(provider, model) => return restore_chat(store, &provider, &model),
            Self::Load(id, before) => {
                store.flush()?;
                let end = if before == 0 {
                    i32::MAX
                } else {
                    i32::try_from(before)?
                };
                let chat = store.load(&id, end, 32)?.ok_or("Missing chat page")?;
                HistoryReply::Selected(Box::new(chat), before)
            }
            Self::Copy(id, before, tail, ticket) => {
                return conversation_text(store, &id, (before, &tail), &ticket)
                    .map(|text| text.map(HistoryReply::Copied));
            }
            Self::Save(chat, trim) => {
                store.enqueue_save(*chat)?;
                if !trim {
                    return Ok(None);
                }
                store.flush()?;
                HistoryReply::Flushed
            }
            Self::Delete(id, start) => {
                store.flush()?;
                store.delete(&id)?;
                return Self::List(start).run(store);
            }
            Self::List(start) => {
                let (offset, page) = load_history_page(store, start)?;
                HistoryReply::Page(offset, page)
            }
            Self::Release => return Ok(None),
        };
        Ok(Some(result))
    }
}

fn restore_chat(
    store: &ChatRepoActor,
    provider: &str,
    model: &str,
) -> Result<Option<HistoryReply>> {
    let json = store.latest_json(provider, model)?;
    if json.is_empty() {
        return Ok(None);
    }
    let summary: ChatSummary = serde_json::from_str(&json)?;
    let chat = store
        .load(&summary.id, i32::MAX, 32)?
        .ok_or("Missing recent chat")?;
    Ok(Some(HistoryReply::Restored(Box::new(chat))))
}

fn conversation_text(
    store: &ChatRepoActor,
    id: &str,
    (before, tail): (usize, &str),
    ticket: &std::sync::Weak<()>,
) -> Result<Option<String>> {
    if ticket.strong_count() == 0 {
        return Ok(None);
    }
    store.flush()?;
    let mut text = String::new();
    for start in (0..before).step_by(100) {
        if ticket.strong_count() == 0 {
            return Ok(None);
        }
        let end = (start + 100).min(before);
        let page = store
            .load(id, i32::try_from(end)?, i32::try_from(end - start)?)?
            .filter(|p| p.message_offset == start && p.messages.len() == end - start)
            .ok_or("Spotlight conversation page unavailable")?;
        if start > 0 {
            text.push_str("\n\n");
        }
        append_messages(&mut text, &page.messages);
    }
    if ticket.strong_count() == 0 {
        return Ok(None);
    }
    if before > 0 {
        text.push_str("\n\n");
    }
    text.push_str(tail);
    Ok(Some(text))
}

fn append_messages(out: &mut String, messages: &[SpotlightAiMessage]) {
    for (index, message) in messages.iter().enumerate() {
        if index != 0 {
            out.push_str("\n\n");
        }
        out.push_str(&message.content);
    }
}

fn message_text(messages: &[SpotlightAiMessage]) -> String {
    let mut text = String::new();
    append_messages(&mut text, messages);
    text
}

type HistoryInbox = VecDeque<(u64, HistoryCommand)>;

fn queue_history(
    inbox: &mut HistoryInbox,
    revision: u64,
    mut command: HistoryCommand,
) -> Result<()> {
    inbox.retain(|(_, cmd)| !matches!(cmd, HistoryCommand::Copy(_, _, _, ticket) if ticket.strong_count() == 0));
    if let HistoryCommand::Save(new, trim) = &mut command
        && let Some((_, HistoryCommand::Save(old, old_trim))) = inbox.back()
        && old.id == new.id
        && old.message_offset == new.message_offset
    {
        *trim |= *old_trim;
        inbox.pop_back();
    }
    if inbox.len() >= 32 {
        return Err("Spotlight history queue full".into());
    }
    inbox.push_back((revision, command));
    Ok(())
}

struct HistoryWorker {
    sender: crossbeam_channel::Sender<()>,
    inbox: Arc<parking_lot::Mutex<HistoryInbox>>,
    finished: crossbeam_channel::Receiver<bool>,
}

impl HistoryWorker {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep history channel setup with thread startup"
    )]
    fn start(
        profile: PathBuf,
        events: Arc<EventQueue<SpotlightEvent>>,
        replies: Arc<EventQueue<(u64, HistoryReply)>>,
    ) -> Result<Self> {
        let (sender, wakes) = crossbeam_channel::bounded(1);
        let inbox = Arc::new(parking_lot::Mutex::new(HistoryInbox::new()));
        let commands = inbox.clone();
        let (done, finished) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("Spotlight history".into())
            .spawn(move || {
                let mut store: Option<ChatRepoActor> = None;
                let mut clean = true;
                while wakes.recv().is_ok() {
                    loop {
                        let Some((revision, command)) = commands.lock().pop_front() else {
                            break;
                        };
                        if matches!(command, HistoryCommand::Release) {
                            clean &= finish_history(store.take());
                            continue;
                        }
                        let saving = matches!(command, HistoryCommand::Save(..));
                        let result = open_history(&mut store, &profile, &events)
                            .and_then(|active| command.run(active));
                        let reply = match result {
                            Ok(Some(reply)) => reply,
                            Ok(None) => continue,
                            Err(_) => {
                                clean &= !saving;
                                crate::media::report(format_args!(
                                    "Spotlight history operation failed"
                                ));
                                HistoryReply::Failed
                            }
                        };
                        if replies.push_latest((revision, reply)).is_err() {
                            crate::media::report(format_args!(
                                "Spotlight history reply unavailable"
                            ));
                        }
                    }
                }
                clean &= finish_history(store);
                let _ = done.send(clean);
            })?;
        Ok(Self {
            sender,
            inbox,
            finished,
        })
    }

    fn enqueue(&self, revision: u64, command: HistoryCommand) -> Result<()> {
        let mut inbox = self.inbox.lock();
        queue_history(&mut inbox, revision, command)?;
        if let Err(crossbeam_channel::TrySendError::Disconnected(())) = self.sender.try_send(()) {
            inbox.clear();
            return Err("Spotlight history worker unavailable".into());
        }
        Ok(())
    }

    fn shutdown(self) -> Result<()> {
        drop(self.sender);
        if !self
            .finished
            .recv_timeout(std::time::Duration::from_secs(5))?
        {
            return Err("Spotlight history flush failed".into());
        }
        Ok(())
    }
}

fn open_history<'a>(
    store: &'a mut Option<ChatRepoActor>,
    profile: &std::path::Path,
    events: &Arc<EventQueue<SpotlightEvent>>,
) -> Result<&'a ChatRepoActor> {
    if let Some(active) = store {
        return Ok(active);
    }
    Ok(store.insert(ChatRepoActor::open(
        events,
        &profile.join("spotlight-chats.enc.store").to_string_lossy(),
        Some(&profile.join("spotlight-chats.enc").to_string_lossy()),
    )?))
}

fn finish_history(store: Option<ChatRepoActor>) -> bool {
    store.is_none_or(|store| store.flush().is_ok())
}

#[derive(Default)]
struct ReplyReveal {
    visible_bytes: usize,
    next_word_ms: f64,
    completed: Option<AiUsageSnapshot>,
    stamps: Vec<(usize, usize, f64)>,
    chunks: Vec<SharedStr>,
    plain_chars: usize,
    fade_ms: f64,
}

#[derive(PartialEq)]
struct TranscriptKey {
    revision: u64,
    history: bool,
    offset: usize,
    count: usize,
    visible: usize,
    scale: f64,
    language: String,
    status: SharedText,
    waiting_secs: Option<u64>,
    diagnostic: Option<SharedStr>,
}

#[derive(Default)]
struct TurnMeta {
    started: Option<std::time::Instant>,
    diagnostic: Option<SharedStr>,
    error_shake: bool,
}

type MessageOffset = (usize, usize, bool);

#[derive(Default)]
struct PanelSnapshot {
    focus: Option<Button>,
    message: Option<usize>,
    selection: Option<(MessageOffset, MessageOffset)>,
}

struct BalanceRequest {
    reply: Arc<EventQueue<Option<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl BalanceRequest {
    fn start(client: Arc<SpotlightAiClient>, hwnd: isize, key: &str) -> Result<Self> {
        let key = zeroize::Zeroizing::new(key.to_owned());

        let reply = Arc::new(EventQueue::new(1, hwnd, super::WAKE));
        let target = Arc::clone(&reply);
        let runtime = vnotch_rust::sys::m09::shared_tokio_runtime()?;
        let task = runtime.spawn(async move {
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                client.get_balance_async(&key),
            )
            .await;
            let balance = match result {
                Ok(Ok(value)) => Some(value),
                Ok(Err(_)) | Err(_) => None,
            };
            if target.push(balance).is_err() {
                crate::media::report(format_args!("Spotlight balance result undelivered"));
            }
        });

        Ok(Self { reply, task })
    }
}

impl Drop for BalanceRequest {
    fn drop(&mut self) {
        self.reply.set_target_hwnd(0);
        self.task.abort();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeepSeekKeyState {
    Missing,
    Configured,
}

impl DeepSeekKeyState {
    fn from_settings(settings: &NotchSettings) -> Self {
        if config(settings, "DeepSeek").0.is_empty() {
            Self::Missing
        } else {
            Self::Configured
        }
    }
}

const PRIVATE_BYTE_LIMIT: usize = 16 * 1024 * 1024;
const PRIVATE_MESSAGE_LIMIT: usize = 512;

fn json_storage(value: &serde_json::Value) -> usize {
    use serde_json::Value;
    std::mem::size_of::<Value>()
        + match value {
            Value::String(text) => text.capacity(),
            Value::Array(values) => values.iter().map(json_storage).sum(),
            Value::Object(fields) => fields
                .iter()
                .map(|(key, value)| key.capacity() + json_storage(value))
                .sum(),
            _ => 0,
        }
}

#[derive(Default)]
struct TranscriptPaging {
    older_page: Option<(usize, Vec<SpotlightAiMessage>)>,
    offset: usize,
    page_end: Option<usize>,
}

impl TranscriptPaging {
    fn first_visible(&self, count: usize) -> usize {
        self.display_offset() + self.visible_range(count).start
    }

    fn latest(&mut self) {
        self.older_page = None;
        self.page_end = None;
    }

    fn release_cached_page(&mut self) {
        if self.older_page.take().is_some() {
            self.page_end = None;
        }
    }

    fn accept_older(&mut self, id: &str, chat: SpotlightSavedChat, before: usize) -> Result<()> {
        if id != chat.id
            || self.display_offset() != before
            || chat.messages.is_empty()
            || chat.message_offset + chat.messages.len() != before
        {
            return Err("Spotlight conversation changed during paging".into());
        }
        self.older_page = Some((chat.message_offset, chat.messages));
        self.page_end = Some(before);
        Ok(())
    }

    fn display_offset(&self) -> usize {
        self.older_page
            .as_ref()
            .map_or(self.offset, |(offset, _)| *offset)
    }

    fn display_messages<'a>(
        &'a self,
        messages: &'a [SpotlightAiMessage],
    ) -> &'a [SpotlightAiMessage] {
        self.older_page.as_ref().map_or(messages, |(_, page)| page)
    }

    fn visible_range(&self, count: usize) -> std::ops::Range<usize> {
        if let Some((_, page)) = &self.older_page {
            return 0..page.len();
        }
        let end = self.page_end.map_or(count, |global| {
            global.saturating_sub(self.offset).min(count)
        });
        end.saturating_sub(32)..end
    }

    fn message_content<'a>(
        &'a self,
        messages: &'a [SpotlightAiMessage],
        global: usize,
    ) -> Option<&'a str> {
        let message = if global < self.offset {
            let (offset, page) = self.older_page.as_ref()?;
            page.get(global.checked_sub(*offset)?)?
        } else {
            messages.get(global - self.offset)?
        };
        (message.role == "assistant" && !message.content.is_empty()).then_some(&message.content)
    }
}

pub struct Chat {
    queue: Arc<EventQueue<SpotlightEvent>>,
    event_buf: Vec<SpotlightEvent>,
    client: Option<Arc<SpotlightAiClient>>,
    balance_request: Option<BalanceRequest>,
    balance: Option<SharedStr>,
    repo: Option<HistoryWorker>,
    conversation_copy: Option<String>,
    copy_ticket: Option<Arc<()>>,
    paging: TranscriptPaging,
    restored: Arc<EventQueue<(u64, HistoryReply)>>,
    initialized: bool,
    revision: u64,
    epoch: u64,
    laid_out_epoch: Option<u64>,
    preferred_provider: String,
    deepseek_key: DeepSeekKeyState,
    profile: PathBuf,
    enabled: bool,
    current: Option<u64>,
    reveal: ReplyReveal,
    provider: String,
    model: String,
    pub(super) id: String,
    pub draft: String,
    pub messages: Vec<SpotlightAiMessage>,
    status: SharedText,
    pub buttons: Vec<Button>,
    page: Option<(usize, ChatPage)>,
    usage: Option<AiUsageSnapshot>,
    transcript: Option<TranscriptKey>,
    meta: TurnMeta,
    pending_arrivals: Vec<(usize, f64)>,
    pending_error_fade: bool,
}
impl Chat {
    pub fn new(hwnd: isize, wake: u32, profile: PathBuf, s: &NotchSettings) -> Self {
        Self {
            queue: Arc::new(EventQueue::new(512, hwnd, wake)),
            event_buf: Vec::new(),
            client: None,
            balance_request: None,
            balance: None,
            repo: None,
            conversation_copy: None,
            copy_ticket: None,
            paging: TranscriptPaging::default(),
            restored: Arc::new(EventQueue::new(64, hwnd, wake)),
            initialized: false,
            revision: 0,
            epoch: 0,
            laid_out_epoch: None,
            preferred_provider: s.spotlight_ai_provider.clone(),
            deepseek_key: DeepSeekKeyState::from_settings(s),
            profile,
            enabled: s.save_ai_chat_history,
            current: None,
            reveal: ReplyReveal::default(),
            provider: s.spotlight_ai_provider.clone(),
            model: config(s, &s.spotlight_ai_provider).1.into(),
            id: String::new(),
            draft: String::new(),
            messages: vec![],
            status: static_text(""),
            buttons: vec![],
            page: None,
            usage: None,
            transcript: None,
            meta: TurnMeta::default(),
            pending_arrivals: Vec::new(),
            pending_error_fade: false,
        }
    }
    pub fn configure(&mut self, previous: &NotchSettings, s: &NotchSettings) -> Result<bool> {
        self.transcript = None;
        self.deepseek_key = DeepSeekKeyState::from_settings(s);
        let history_changed = self.enabled != s.save_ai_chat_history;
        let default = &s.spotlight_ai_provider;
        let selection_changed = previous.spotlight_ai_provider != *default
            || config(previous, default).1 != config(s, default).1;
        if history_changed || selection_changed {
            if history_changed {
                self.enabled = false;
            }
            self.reset()?;
            self.draft.clear();
            if selection_changed {
                self.preferred_provider.clone_from(default);
            }
            self.use_preference(s);
            self.enabled = s.save_ai_chat_history;
            self.initialized = false;
            self.release_private_history()?;
            return Ok(true);
        }
        let account_changed = config(previous, &self.provider) != config(s, &self.provider);
        if !online(s) || !s.enable_spotlight || account_changed {
            self.cancel_balance();
            self.cancel()?;
        }
        if account_changed {
            self.usage = None;
            self.balance = None;
            if self.messages.is_empty() {
                self.use_preference(s);
            }
        }
        Ok(false)
    }
    fn release_private_history(&mut self) -> Result<()> {
        self.conversation_copy = None;
        if !self.enabled
            && let Some(worker) = &self.repo
        {
            worker.enqueue(self.revision, HistoryCommand::Release)?;
        }
        Ok(())
    }

    pub fn running(&self) -> bool {
        self.current.is_some()
    }

    pub fn active_request(&self) -> Option<u64> {
        self.current
    }

    pub fn waiting_elapsed_secs(&self) -> Option<u64> {
        (self.running() && self.reveal.visible_bytes == 0)
            .then(|| self.meta.started.map_or(0, |s| s.elapsed().as_secs()))
    }

    pub fn waiting_tick_ms(&self) -> Option<u32> {
        (self.running() && self.reveal.visible_bytes == 0).then(|| {
            let elapsed = self.meta.started.map_or(0, |s| s.elapsed().as_millis());
            let rem = 1000 - u32::try_from(elapsed % 1000).unwrap_or(0);
            rem.clamp(50, 1000)
        })
    }

    pub fn take_error_shake(&mut self) -> bool {
        std::mem::take(&mut self.meta.error_shake)
    }

    #[cfg(test)]
    pub fn mark_running_for_test(&mut self, id: u64) {
        self.current = Some(id);
    }

    pub fn release_transcript_cache(&mut self) {
        self.buttons.clear();
        self.buttons.shrink_to_fit();
        self.event_buf.clear();
        self.event_buf.shrink_to_fit();
        self.pending_arrivals.clear();
        self.pending_arrivals.shrink_to_fit();
        if !self.running() {
            self.reveal.stamps.clear();
            self.reveal.stamps.shrink_to_fit();
            self.reveal.chunks.clear();
            self.reveal.chunks.shrink_to_fit();
            if self.balance_request.is_none() {
                self.client = None;
            }
        }
        self.transcript = None;
        self.page = None;
        self.paging.release_cached_page();
        super::chat_view::clear_label_cache();
    }

    pub fn shrink_scratch(&mut self) {
        self.event_buf.clear();
        self.event_buf.shrink_to_fit();
        self.pending_arrivals.clear();
        self.pending_arrivals.shrink_to_fit();
        if !self.running() {
            self.reveal.stamps.clear();
            self.reveal.stamps.shrink_to_fit();
            self.reveal.chunks.clear();
            self.reveal.chunks.shrink_to_fit();
            if self.balance_request.is_none() {
                self.client = None;
            }
        }
    }

    fn clear_meta(&mut self) {
        self.meta.started = None;
        self.meta.diagnostic = None;
    }

    fn client(&mut self) -> Result<Arc<SpotlightAiClient>> {
        if let Some(client) = &self.client {
            return Ok(Arc::clone(client));
        }
        let client = Arc::new(SpotlightAiClient::new(self.queue.clone())?);
        self.client = Some(Arc::clone(&client));
        Ok(client)
    }

    pub fn cancel_balance(&mut self) {
        if self.balance_request.take().is_some() {
            self.transcript = None;
        }
    }

    pub fn refresh_balance(&mut self, settings: &NotchSettings) -> Result<()> {
        if self.balance_request.is_some() || self.provider != "DeepSeek" {
            return Ok(());
        }
        if !online(settings) {
            self.status = "spotlight.ai.privacyBlocked".into();
            return Ok(());
        }
        let (key, _) = config(settings, &self.provider);
        if key.is_empty() {
            self.status = "spotlight.ai.configure".into();
            return Ok(());
        }
        self.balance_request = Some(BalanceRequest::start(
            self.client()?,
            self.queue.target_hwnd(),
            key,
        )?);
        if self.status == "spotlight.ai.usage.failed" {
            self.status = static_text("");
        }
        self.transcript = None;
        Ok(())
    }

    fn accept_balance(&mut self) {
        let Some(request) = &self.balance_request else {
            return;
        };
        if let Some(result) = request.reply.drain_latest() {
            self.cancel_balance();
            if result.is_none() {
                crate::media::report(format_args!("Spotlight balance unavailable"));
                if !self.running() {
                    self.status = static_text("spotlight.ai.usage.failed");
                }
            }
            self.balance = result
                .filter(|value| !value.is_empty() && value != "—")
                .map(share_str);
        }
    }

    fn display_content(&self, index: usize) -> &str {
        let content = &self.paging.display_messages(&self.messages)[index].content;
        if self.running() && index + 1 == self.messages.len() {
            content.get(..self.reveal.visible_bytes).unwrap_or(content)
        } else {
            content
        }
    }

    pub fn reveal_delay(&self, now: f64) -> Option<f64> {
        let reply = self.messages.last()?;
        (self.running() && self.reveal.visible_bytes < reply.content.len())
            .then(|| (self.reveal.next_word_ms - now).max(1.))
    }

    pub fn set_status(&mut self, key: &str) {
        self.status = Cow::Owned(key.to_owned());
        self.transcript = None;
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy accessor for streaming status and markdown chunks"
    )]
    pub fn status_shared(&self) -> SharedText {
        self.status.clone()
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy snapshot accessor for streamed AI markdown chunks"
    )]
    pub fn stream_chunks_snapshot(&self) -> SharedSlice<SharedStr> {
        share_slice(self.reveal.chunks.clone())
    }

    pub fn sync_motion_events(&mut self, m: &mut Model, now: f64) {
        for (idx, dur) in self.pending_arrivals.drain(..) {
            if !m.reduced {
                m.chat_motion.arrivals.insert(idx, (now, dur));
            }
        }
        if std::mem::take(&mut self.pending_error_fade) && !m.reduced {
            m.chat_motion.error_fade_at = Some(now);
        }
        if self.running() && !self.messages.is_empty() && !m.reduced {
            let msg_idx = self.paging.offset + self.messages.len() - 1;
            let fade = self.reveal.fade_ms;
            self.reveal.stamps.retain(|&(_, _, t)| now - t < fade);
            m.chat_motion.reveal_msg = Some(msg_idx);
            m.chat_motion.reveal_fade_ms = fade;
            m.chat_motion.reveal_stamps.clone_from(&self.reveal.stamps);
        } else {
            m.chat_motion.reveal_msg = None;
            m.chat_motion.reveal_stamps.clear();
        }
    }

    fn step_word_reveal(
        reveal: &mut ReplyReveal,
        reply: &SpotlightAiMessage,
        now: f64,
        speed: i32,
    ) -> Result<()> {
        use vnotch_core::foundation::markdown::markdown_reveal_prefix_utf8;
        let remaining = reply
            .content
            .get(reveal.visible_bytes..)
            .ok_or("Invalid AI reveal offset")?;
        reveal.visible_bytes += markdown_reveal_prefix_utf8(remaining, 1)?;
        let step_ms = 1000. / f64::from(speed.clamp(2, 30));
        reveal.next_word_ms = now + step_ms;
        reveal.fade_ms = step_ms.min(240.);
        let visible = reply.content.get(..reveal.visible_bytes).unwrap_or("");
        let next_chars = plain_char_count(visible, reply.is_incomplete);
        if next_chars > reveal.plain_chars {
            reveal.stamps.push((reveal.plain_chars, next_chars, now));
            reveal.plain_chars = next_chars;
        }
        Ok(())
    }

    pub fn advance_reply(&mut self, now: f64, speed: i32, instant: bool) -> Result<()> {
        if !self.running() {
            return Ok(());
        }
        let msg_idx = self.paging.offset + self.messages.len().saturating_sub(1);
        let was_empty = self.reveal.visible_bytes == 0;
        let Some(reply) = self.messages.last_mut() else {
            return Ok(());
        };
        if instant {
            self.reveal.visible_bytes = reply.content.len();
            self.reveal.stamps.clear();
        } else if now >= self.reveal.next_word_ms && self.reveal.visible_bytes < reply.content.len()
        {
            Self::step_word_reveal(&mut self.reveal, reply, now, speed)?;
            if was_empty && self.reveal.visible_bytes > 0 {
                self.pending_arrivals.push((msg_idx, 280.));
            }
        }
        if self.reveal.visible_bytes == reply.content.len()
            && let Some(usage) = self.reveal.completed.take()
        {
            reply.is_incomplete = false;
            self.current = None;
            self.clear_meta();
            self.usage = Some(usage);
            self.status = "spotlight.ai.hint".into();
            self.persist_turn();
        }
        Ok(())
    }
    fn use_preference(&mut self, settings: &NotchSettings) {
        self.provider.clone_from(&self.preferred_provider);
        self.model = config(settings, &self.provider).1.into();
    }

    pub fn select_provider(
        &mut self,
        settings: &NotchSettings,
        provider: AiProvider,
    ) -> Result<bool> {
        let name = provider.as_str();
        let (key, model) = config(settings, name);
        if name == self.provider || key.is_empty() || model.is_empty() {
            return Ok(false);
        }
        self.reset()?;
        name.clone_into(&mut self.preferred_provider);
        self.use_preference(settings);
        self.status = "spotlight.ai.hint".into();
        Ok(true)
    }

    pub fn new_chat(&mut self, settings: &NotchSettings) -> Result<()> {
        self.reset()?;
        self.draft.clear();
        self.use_preference(settings);
        self.status = "spotlight.ai.hint".into();
        Ok(())
    }
    fn reset(&mut self) -> Result<()> {
        self.invalidate_history_requests();
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel_balance();
        self.balance = None;
        self.cancel()?;
        self.save()?;
        self.messages.clear();
        self.id.clear();
        self.latest();
        self.paging.offset = 0;
        self.usage = None;
        self.status = static_text("");
        self.clear_meta();
        self.page = None;
        super::chat_view::clear_label_cache();
        Ok(())
    }
    fn schedule(&mut self, command: HistoryCommand) -> Result<()> {
        if !self.enabled {
            return Err("Spotlight history disabled".into());
        }
        let worker = match &self.repo {
            Some(worker) => worker,
            None => self.repo.insert(HistoryWorker::start(
                self.profile.clone(),
                self.queue.clone(),
                self.restored.clone(),
            )?),
        };
        worker.enqueue(self.revision, command)
    }

    pub fn restore_latest(&mut self) -> Result<()> {
        if self.enabled && !self.initialized && self.messages.is_empty() {
            self.schedule(HistoryCommand::Restore(
                self.provider.clone(),
                self.model.clone(),
            ))?;
            self.initialized = true;
        }
        Ok(())
    }

    fn can_restore(&self, revision: u64) -> bool {
        revision == self.revision
            && self.enabled
            && !self.running()
            && self.messages.is_empty()
            && self.page.is_none()
    }

    pub fn accept_restore(&mut self) -> bool {
        let mut events = Vec::new();
        self.restored.drain_into(&mut events, 64);
        let mut changed = false;
        for (revision, result) in events {
            if revision != self.revision || !self.enabled {
                continue;
            }
            match result {
                HistoryReply::Flushed => self.trim_persisted(revision, true),
                HistoryReply::Page(start, page) => {
                    self.page = Some((start, page));
                    self.transcript = None;
                    changed = true;
                }
                HistoryReply::Restored(chat) => {
                    if self.can_restore(revision)
                        && self.provider == chat.provider
                        && self.model == chat.model
                    {
                        self.restore_messages(*chat);
                        changed = true;
                    }
                }
                HistoryReply::Selected(chat, before) => {
                    if self.apply_loaded(*chat, before).is_ok() {
                        changed = true;
                    } else {
                        self.status = "spotlight.ai.saveError".into();
                    }
                }
                HistoryReply::Copied(text) => self.conversation_copy = Some(text),
                HistoryReply::Failed => self.status = "spotlight.ai.saveError".into(),
            }
        }
        changed
    }

    fn restore_messages(&mut self, mut chat: SpotlightSavedChat) {
        self.epoch = self.epoch.wrapping_add(1);
        self.latest();
        if chat.messages.last().is_some_and(|m| m.role == "user")
            && let Some(message) = chat.messages.pop()
        {
            chat.draft = message.content;
        }
        self.id = chat.id;
        self.paging.offset = chat.message_offset;
        self.messages = chat.messages;
        if self.draft.is_empty() {
            self.draft = chat.draft;
        }
    }

    fn trim_persisted(&mut self, revision: u64, saved: bool) {
        if revision != self.revision || !self.enabled || self.running() {
            return;
        }
        if !saved {
            self.status = "spotlight.ai.saveError".into();
        } else if self.messages.len() > 64 {
            let count = self.messages.len() - 32;
            self.messages.drain(..count);
            self.paging.offset += count;
        }
    }

    fn private_bytes(&self) -> usize {
        self.messages
            .iter()
            .map(|msg| {
                msg.content.capacity()
                    + msg.role.capacity()
                    + msg
                        .gemini_parts
                        .iter()
                        .flatten()
                        .map(json_storage)
                        .sum::<usize>()
            })
            .sum()
    }

    fn private_full(&self, additional: usize) -> bool {
        !self.enabled
            && (self.messages.len() >= PRIVATE_MESSAGE_LIMIT
                || self.private_bytes().saturating_add(additional) >= PRIVATE_BYTE_LIMIT)
    }

    fn persist_turn(&mut self) {
        if self.private_full(0) {
            self.status = static_text("spotlight.ai.privateLimitError");
            self.reveal = ReplyReveal::default();
            return;
        }
        if self.save_snapshot(self.messages.len() > 64).is_err() {
            self.status = "spotlight.ai.saveError".into();
        }
    }

    pub fn save(&mut self) -> Result<()> {
        self.save_snapshot(false)
    }

    fn save_snapshot(&mut self, trim: bool) -> Result<()> {
        if !self.enabled || self.messages.is_empty() {
            return Ok(());
        }
        if self.id.is_empty() {
            self.id = format!(
                "{:032x}",
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
            );
        }
        let chat = SpotlightSavedChat {
            id: self.id.clone(),
            provider: self.provider.clone(),
            model: self.model.clone(),
            draft: self.draft.clone(),
            updated_utc_ticks: 621_355_968_000_000_000
                + i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() / 100)?,
            messages: self.messages.clone(),
            message_offset: self.paging.offset,
            total_messages: self.paging.offset + self.messages.len(),
        };
        self.schedule(HistoryCommand::Save(Box::new(chat), trim))
    }

    pub fn request_history(&mut self, start: usize) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        self.invalidate_history_requests();
        self.cancel()?;
        self.save()?;
        self.schedule(HistoryCommand::List(start))
    }

    pub fn request_delete(&mut self, id: &str) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        let start = self.page.as_ref().map_or(0, |(offset, _)| *offset);
        if self.id == id {
            self.cancel()?;
        }
        self.invalidate_history_requests();
        self.schedule(HistoryCommand::Delete(id.to_owned(), start))?;
        if self.id == id {
            self.epoch = self.epoch.wrapping_add(1);
            self.messages.clear();
            self.id.clear();
            self.draft.clear();
            self.latest();
            self.paging.offset = 0;
        }
        Ok(())
    }

    pub fn invalidate_history_requests(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.copy_ticket = None;
        self.conversation_copy = None;
    }

    pub fn close_history(&mut self) {
        self.invalidate_history_requests();
        self.page = None;
        self.latest();
    }

    pub fn latest(&mut self) {
        if self.paging.older_page.is_some() {
            self.invalidate_history_requests();
        }
        self.paging.latest();
        self.transcript = None;
    }

    pub fn older(&mut self, before: usize) -> Result<()> {
        if self.running() || before == 0 || before != self.paging.first_visible(self.messages.len())
        {
            return Ok(());
        }
        if before == self.paging.display_offset() {
            if !self.enabled {
                return Ok(());
            }
            return self.request_load(&self.id.clone(), before);
        }
        self.invalidate_history_requests();
        self.paging.page_end = Some(before);
        Ok(())
    }
    pub fn message_content(&self, global: usize) -> Option<&str> {
        self.paging.message_content(&self.messages, global)
    }

    pub fn request_conversation(&mut self) -> Result<Option<String>> {
        let tail = message_text(&self.messages);
        if self.paging.offset == 0 {
            return Ok(Some(tail));
        }
        self.invalidate_history_requests();
        let ticket = Arc::new(());
        self.copy_ticket = Some(ticket.clone());
        self.schedule(HistoryCommand::Copy(
            self.id.clone(),
            self.paging.offset,
            tail,
            Arc::downgrade(&ticket),
        ))?;
        Ok(None)
    }

    pub fn viewing_history(&self) -> bool {
        self.page.is_some()
    }

    pub fn take_conversation(&mut self) -> Option<String> {
        self.conversation_copy.take()
    }

    pub fn request_load(&mut self, id: &str, before: usize) -> Result<()> {
        self.cancel()?;
        self.invalidate_history_requests();
        self.schedule(HistoryCommand::Load(id.to_owned(), before))
    }

    fn apply_loaded(&mut self, chat: SpotlightSavedChat, before: usize) -> Result<()> {
        if before > 0 {
            self.paging.accept_older(&self.id, chat, before)?;
            self.transcript = None;
            return Ok(());
        }
        if self.provider != chat.provider || self.model != chat.model {
            self.cancel_balance();
            self.balance = None;
            self.usage = None;
        }
        self.provider.clone_from(&chat.provider);
        self.model.clone_from(&chat.model);
        self.draft.clear();
        self.restore_messages(chat);
        self.page = None;
        self.status = static_text("");
        self.clear_meta();
        Ok(())
    }

    pub fn cancel(&mut self) -> Result<()> {
        if self.reveal.completed.is_some() {
            return self.advance_reply(0., 0, true);
        }
        if let Some(id) = self.current.take() {
            if let Some(client) = &self.client {
                let _ = client.cancel_stream(id);
            }
            self.clear_meta();
            self.end_interrupted_turn();
            self.status = "spotlight.ai.cancelled".into();
            self.persist_turn();
        }
        Ok(())
    }
    fn end_interrupted_turn(&mut self) {
        self.reveal = ReplyReveal::default();
        if let [.., prompt, reply] = self.messages.as_slice()
            && prompt.role == "user"
            && reply.role == "assistant"
            && reply.content.is_empty()
        {
            if self.draft.is_empty() {
                self.draft.clone_from(&prompt.content);
            }
            self.messages.truncate(self.messages.len() - 2);
        }
    }

    fn start_reply(&mut self, id: u64, prompt: SpotlightAiMessage) {
        self.invalidate_history_requests();
        self.current = Some(id);
        self.reveal = ReplyReveal::default();
        self.meta = TurnMeta {
            started: Some(std::time::Instant::now()),
            diagnostic: None,
            error_shake: false,
        };
        self.page = None;
        self.latest();
        self.draft.clear();
        let user_global = self.paging.offset + self.messages.len();
        self.messages.push(prompt);
        let mut reply = SpotlightAiMessage::new("assistant", "");
        reply.is_incomplete = true;
        self.messages.push(reply);
        self.pending_arrivals.push((user_global, 260.));
        self.status = "spotlight.ai.waiting".into();
    }

    fn request(&self, key: &str, prompt: &SpotlightAiMessage) -> zeroize::Zeroizing<String> {
        let mut context = prune_chat_request_context(&self.messages);
        context.push(prompt.clone());
        zeroize::Zeroizing::new(
            serde_json::json!({
            "provider": self.provider,
            "apiKey": key,
            "model": self.model,
            "messages": prune_chat_request_context(&context),
            "idleTimeoutMs":60000
            })
            .to_string(),
        )
    }

    fn request_model<'a>(&'a self, s: &'a NotchSettings) -> &'a str {
        if self.messages.is_empty() {
            config(s, &self.provider).1
        } else {
            self.model.trim()
        }
    }

    fn reject_send(&mut self, status: &'static str, shake: bool) -> bool {
        self.clear_meta();
        self.status = static_text(status);
        self.meta.error_shake = shake;
        self.pending_error_fade = true;
        false
    }

    pub fn send(&mut self, s: &NotchSettings, text: &str) -> Result<bool> {
        if self.running() || text.trim().is_empty() {
            return Ok(false);
        }
        if !self.enabled
            && (self.messages.len() + 2 > PRIVATE_MESSAGE_LIMIT
                || self.private_full(text.trim().len()))
        {
            return Ok(self.reject_send("spotlight.ai.privateLimitError", true));
        }
        if !online(s) {
            return Ok(self.reject_send("spotlight.ai.privacyBlocked", false));
        }
        if text.trim().encode_utf16().count() > 16_000 {
            return Ok(self.reject_send("spotlight.ai.tooLong", true));
        }
        let (key, _) = config(s, &self.provider);
        let model = self.request_model(s);
        if key.is_empty() || model.is_empty() {
            return Ok(self.reject_send("spotlight.ai.configure", true));
        }
        if self.messages.is_empty() {
            self.model = model.into();
        }
        let prompt = SpotlightAiMessage::new("user", text.trim());
        let json = self.request(key, &prompt);
        let id = match self.client()?.start_stream(&json) {
            Ok(id) => id,
            Err(vnotch_core::VnCoreError::Unauthorized(_)) => {
                return Ok(self.reject_send("spotlight.ai.authError", true));
            }
            Err(_) => return Ok(self.reject_send("spotlight.ai.requestError", true)),
        };
        self.start_reply(id, prompt);
        Ok(true)
    }
    fn stream_error(&mut self, message_key: String, diagnostic: String) {
        self.current = None;
        self.meta.started = None;
        self.meta.diagnostic = (!diagnostic.trim().is_empty()).then(|| share_str(diagnostic));
        self.meta.error_shake = true;
        self.pending_error_fade = true;
        self.end_interrupted_turn();
        self.status = Cow::Owned(message_key);
        self.persist_turn();
    }

    fn stream(&mut self, event: SpotlightEvent) {
        use SpotlightEvent::{
            AiStreamCompleted, AiStreamDelta, AiStreamError, AiStreamGeminiParts,
        };
        let (Some(id), Some(last)) = (self.current, self.messages.last_mut()) else {
            return;
        };
        if self.reveal.completed.is_some() {
            return;
        }
        match event {
            AiStreamDelta { request_id, delta } if request_id == id => {
                self.meta.started = None;
                self.meta.diagnostic = None;
                if !delta.is_empty() {
                    let chunk = share_str(delta);
                    last.content.push_str(&chunk);
                    self.reveal.chunks.push(chunk);
                }
                self.status = static_text("spotlight.ai.streaming");
            }
            AiStreamGeminiParts { request_id, parts } if request_id == id => {
                append_gemini_parts(&mut last.gemini_parts, parts);
            }
            AiStreamCompleted { request_id, usage } if request_id == id => {
                self.reveal.completed = Some(usage);
            }
            AiStreamError {
                request_id,
                message_key,
                diagnostic,
            } if request_id == id => self.stream_error(message_key, diagnostic),
            _ => {}
        }
    }

    pub fn drain(&mut self) {
        self.accept_balance();
        let mut batch = std::mem::take(&mut self.event_buf);
        batch.clear();
        self.queue.drain_into(&mut batch, 4096);
        for event in batch.drain(..) {
            if let SpotlightEvent::ChatSaved { chat_id, ok, .. } = event {
                if self.enabled && !ok && chat_id == self.id {
                    self.status = static_text("spotlight.ai.saveError");
                }
            } else {
                self.stream(event);
            }
        }
        self.event_buf = batch;
        if !self.enabled && self.running() && self.private_bytes() >= PRIVATE_BYTE_LIMIT {
            if let Err(error) = self.cancel() {
                crate::media::report(format_args!("Stopping private stream: {error}"));
            }
            self.status = static_text("spotlight.ai.privateLimitError");
        }
    }

    fn transcript_key(&self, loc: &LocaleService, scale: f64) -> Option<TranscriptKey> {
        (self.page.is_some() || !self.messages.is_empty()).then(|| TranscriptKey {
            revision: self.revision,
            history: self.page.is_some(),
            offset: self.paging.display_offset(),
            count: self.paging.display_messages(&self.messages).len(),
            visible: self
                .paging
                .display_messages(&self.messages)
                .len()
                .checked_sub(1)
                .map_or(0, |last| self.display_content(last).len()),
            scale,
            language: loc.current_language(),
            status: self.status.clone(),
            waiting_secs: self.waiting_elapsed_secs(),
            diagnostic: self.meta.diagnostic.clone(),
        })
    }

    fn restore_focus(&self, m: &mut Model, focus: Option<&Button>, message: Option<usize>) {
        if let Some(id) = message {
            m.index = m
                .panel
                .iter()
                .position(|e| e.msg_index == Some(id) && e.selectable())
                .unwrap_or(usize::MAX);
        } else if let Some(action) = focus {
            if *action == Button::None {
                m.index = usize::MAX;
            } else if self.buttons.get(m.index) != Some(action) {
                m.index = self
                    .buttons
                    .iter()
                    .position(|b| b == action)
                    .unwrap_or(usize::MAX);
            }
        } else if m.index != usize::MAX {
            m.index = usize::MAX;
        }
        if let Some((index, action)) = &mut m.chat_press
            && self.buttons.get(*index) != Some(&*action)
        {
            let moved = self.buttons.iter().position(|b| b == &*action);
            if m.hover == Some(*index) {
                m.hover = moved;
            }
            *index = moved.unwrap_or(usize::MAX);
        }
        if m.hover.is_some_and(|i| i >= m.panel.len()) {
            m.hover = None;
        }
    }

    fn snapshot_panel_state(&self, m: &Model) -> PanelSnapshot {
        if self.laid_out_epoch != Some(self.epoch) {
            return PanelSnapshot::default();
        }
        let focus = self.buttons.get(m.index).cloned();
        let message = m
            .panel
            .get(m.index)
            .filter(|row| row.selectable())
            .and_then(|row| row.msg_index);
        let selection = m.transcript_sel.and_then(|sel| {
            Some((
                sel.anchor.message_offset(&m.panel)?,
                sel.caret.message_offset(&m.panel)?,
            ))
        });
        PanelSnapshot {
            focus,
            message,
            selection,
        }
    }

    fn layout_panel(
        &mut self,
        m: &mut Model,
        loc: &LocaleService,
        (font, scale): (&mut crate::text::Font, f64),
    ) -> Result<(f64, Option<f64>, Option<f64>)> {
        let snap = self.snapshot_panel_state(m);
        m.panel.clear();
        let mut buttons = std::mem::take(&mut self.buttons);
        buttons.clear();
        let result = ChatPanel {
            entries: &mut m.panel,
            buttons: &mut buttons,
            loc,
        }
        .populate(self, font, scale);
        self.buttons = buttons;
        let (y, bottom, top) = result?;
        self.laid_out_epoch = Some(self.epoch);
        self.restore_focus(m, snap.focus.as_ref(), snap.message);
        m.transcript_sel = snap.selection.and_then(|(anchor, caret)| {
            use super::chat_view::{TranscriptPos, TranscriptSel};
            Some(TranscriptSel {
                anchor: TranscriptPos::from_offset(&m.panel, anchor)?,
                caret: TranscriptPos::from_offset(&m.panel, caret)?,
            })
        });
        Ok((y, bottom, top))
    }

    pub fn panel(
        &mut self,
        m: &mut Model,
        loc: &LocaleService,
        (font, scale): (&mut crate::text::Font, f64),
    ) -> Result<()> {
        m.brand = AiProvider::parse(&self.provider);
        let transcript = self.transcript_key(loc, scale);
        if transcript.is_some() && self.transcript == transcript && !m.panel.is_empty() {
            m.scroll = m.scroll.min(m.max_chat_scroll());
            return Ok(());
        }
        let old_extent = m.max_chat_scroll();
        let selecting = m.transcript_sel.is_some_and(|sel| !sel.is_empty());
        let follow = self.page.is_none()
            && !self.messages.is_empty()
            && !selecting
            && old_extent.saturating_sub(m.scroll) < 32;
        let (y, bottom, top) = self.layout_panel(m, loc, (font, scale))?;
        m.chat_top = top;
        m.chat_bottom = bottom;
        self.transcript = transcript;
        m.panel_height = y - 68.;
        let extent = m.max_chat_scroll();
        m.scroll = if follow && old_extent != extent {
            extent
        } else {
            m.scroll.min(extent)
        };
        Ok(())
    }
    pub fn shutdown(&mut self) -> Result<()> {
        self.cancel_balance();
        self.restored.set_target_hwnd(0);
        self.queue.set_target_hwnd(0);
        self.copy_ticket = None;
        let saved = self.cancel().and_then(|()| self.save());
        if let Some(worker) = self.repo.take() {
            worker.shutdown()?;
        }
        saved?;
        Ok(())
    }
}

fn load_history_page(store: &ChatRepoActor, start: usize) -> Result<(usize, ChatPage)> {
    store.flush()?;
    let mut offset = start;
    loop {
        let page: ChatPage =
            postcard::from_bytes(&store.list_postcard(i32::try_from(offset)?, 40)?)?;
        if offset == 0 || !page.items.is_empty() {
            return Ok((offset, page));
        }
        offset = offset.saturating_sub(40);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_stream_keeps_received_text_and_releases_stream_chunks_at_limit() {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        chat.start_reply(7, SpotlightAiMessage::new("user", "question"));
        chat.messages.last_mut().unwrap().content = "x".repeat(PRIVATE_BYTE_LIMIT);
        chat.drain();
        assert!(!chat.running());
        assert_eq!(
            chat.messages.last().unwrap().content.len(),
            PRIVATE_BYTE_LIMIT
        );
        assert!(chat.reveal.chunks.is_empty());
        assert_eq!(chat.status, "spotlight.ai.privateLimitError");
    }

    #[test]
    fn private_limit_preserves_messages_and_draft_until_new_chat() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        chat.messages = vec![SpotlightAiMessage::new("assistant", "kept"); PRIVATE_MESSAGE_LIMIT];
        chat.draft = "next".into();
        assert!(!chat.send(&settings, "next")?);
        assert_eq!(chat.status, "spotlight.ai.privateLimitError");
        assert_eq!(chat.messages.len(), PRIVATE_MESSAGE_LIMIT);
        assert_eq!(chat.draft, "next");
        assert!(chat.repo.is_none());
        chat.messages = vec![SpotlightAiMessage::new(
            "assistant",
            "x".repeat(PRIVATE_BYTE_LIMIT),
        )];
        assert!(chat.private_full(0));
        chat.new_chat(&settings)?;
        assert!(!chat.private_full(0));
        Ok(())
    }

    #[test]
    fn history_saves_coalesce_without_skipping_flush_or_crossing_reads() -> Result<()> {
        let mut pending = std::collections::VecDeque::new();
        let save = |trim| {
            HistoryCommand::Save(
                Box::new(SpotlightSavedChat {
                    id: "a".into(),
                    provider: String::new(),
                    model: String::new(),
                    draft: String::new(),
                    updated_utc_ticks: 0,
                    messages: Vec::new(),
                    message_offset: 0,
                    total_messages: 0,
                }),
                trim,
            )
        };
        queue_history(&mut pending, 1, save(true))?;
        queue_history(&mut pending, 2, save(false))?;
        assert!(matches!(
            pending.front(),
            Some((2, HistoryCommand::Save(_, true)))
        ));
        queue_history(&mut pending, 3, HistoryCommand::List(0))?;
        queue_history(&mut pending, 4, save(false))?;
        assert_eq!(pending.len(), 3);
        Ok(())
    }

    #[test]
    fn copied_pages_preserve_unicode_and_empty_messages() {
        let mut text = String::new();
        append_messages(
            &mut text,
            &[
                SpotlightAiMessage::new("user", "🌱"),
                SpotlightAiMessage::new("assistant", ""),
            ],
        );
        assert_eq!(text, "🌱\n\n");
    }

    #[test]
    fn stop_remains_interactive_when_scrolled_away_from_the_stream() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.start_reply(35, SpotlightAiMessage::new("user", "Xin chào"));
        for (dpi, locale) in [(96, "en"), (120, "vi"), (144, "ar")] {
            let mut view = super::super::view::View::new(dpi, locale)?;
            model.update_agent(Some(35), 10.);
            chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
            let stop = chat
                .buttons
                .iter()
                .position(|b| *b == Button::Stop(35))
                .unwrap();
            assert!(model.panel[stop].fixed());
            model.index = stop;
            model.chat_press = Some((stop, Button::Stop(35)));
            let mut pose = super::super::Pose {
                height: model.height(10.),
                ..Default::default()
            };
            view.draw(&model, pose, 10.)?;
            chat.stream(SpotlightEvent::AiStreamDelta {
                request_id: 35,
                delta: "Xin chào مرحبا 🌱\n".repeat(48),
            });
            chat.advance_reply(50., 10, true)?;
            chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
            assert!(model.max_chat_scroll() > 100);
            let stop = chat
                .buttons
                .iter()
                .position(|b| *b == Button::Stop(35))
                .unwrap();
            assert_eq!(model.index, stop);
            assert!(matches!(model.chat_press, Some((i, Button::Stop(35))) if i == stop));
            let [x, y, width, height] = model.panel[stop].rect;
            assert!(y + height <= model.height(50.));
            pose.height = model.height(50.);
            for scroll in [0, model.max_chat_scroll()] {
                model.scroll = scroll;
                assert_eq!(
                    super::super::chat_view::hit(&model, x + width / 2., y + height / 2.),
                    Some(stop)
                );
                assert!(super::super::chat_view::hit(&model, x - 5., y + height / 2.).is_none());
                view.draw(&model, pose, 50.)?;
            }
        }
        chat.cancel()?;
        chat.panel(
            &mut model,
            &LocaleService::new(&[]),
            (
                &mut crate::text::Font::animated(96, crate::text::Weight::Bold)?,
                1.,
            ),
        )?;
        assert!(!chat.buttons.contains(&Button::Stop(35)));
        assert_eq!(model.index, usize::MAX);
        Ok(())
    }

    #[test]
    fn cancelled_balance_cannot_overwrite_another_session() -> Result<()> {
        let settings = NotchSettings {
            spotlight_ai_provider: "DeepSeek".into(),
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        let runtime = vnotch_rust::sys::m09::shared_tokio_runtime()?;
        let pending = || BalanceRequest {
            reply: Arc::new(EventQueue::new(1, 0, 0)),
            task: runtime.spawn(std::future::pending()),
        };
        let old = pending();
        let delayed = Arc::clone(&old.reply);
        chat.balance_request = Some(old);
        chat.cancel_balance();
        chat.balance_request = Some(pending());
        delayed.push(Some("1.00 USD".into()))?;
        chat.drain();
        assert!(chat.balance.is_none());
        let next = chat.balance_request.as_ref().unwrap();
        next.reply.push(Some("2.00 USD".into()))?;
        chat.drain();
        assert_eq!(chat.balance.as_deref(), Some("2.00 USD"));
        assert!(chat.balance_request.is_none());
        chat.balance_request = Some(pending());
        chat.balance_request.as_ref().unwrap().reply.push(None)?;
        chat.drain();
        assert_eq!(chat.status, "spotlight.ai.usage.failed");
        assert!(chat.balance_request.is_none() && chat.balance.is_none());
        Ok(())
    }

    #[test]
    fn quota_and_balance_are_scoped_to_the_active_provider_and_credentials() -> Result<()> {
        let s = NotchSettings {
            spotlight_ai_provider: "DeepSeek".into(),
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let mut view = super::super::view::View::new(120, "vi")?;
        let mut model = Model::default();
        chat.usage = Some(AiUsageSnapshot {
            tokens: Some(1300),
            remaining: Some(8000),
            limit: Some(10000),
            ..Default::default()
        });
        chat.balance = Some("3.00 USD".into());
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(
            model
                .panel
                .iter()
                .any(|e| e.label.contains("8.000 / 10.000"))
        );
        assert!(model.panel.iter().any(|e| e.label.contains("3.00 USD")));
        assert!(
            model
                .panel
                .iter()
                .any(|e| matches!(e.style, Style::Quota(80)))
        );
        assert!(chat.buttons.contains(&Button::RefreshBalance));
        chat.refresh_balance(&s)?;
        assert_eq!(chat.status, "spotlight.ai.privacyBlocked");
        assert!(chat.client.is_none() && chat.balance_request.is_none());
        let mut updated = s.clone();
        updated.spotlight_deep_seek_api_key = Some("local-test-value".into());
        chat.configure(&s, &updated)?;
        assert!(chat.balance.is_none() && chat.usage.is_none());
        updated.spotlight_open_ai_model = "fixture".into();
        updated.spotlight_open_ai_api_key = Some("fixture".into());
        assert!(chat.select_provider(&updated, AiProvider::OpenAi)?);
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(!chat.buttons.contains(&Button::RefreshBalance));
        Ok(())
    }

    #[test]
    fn toolbar_counts_original_utf16_and_excludes_metadata_from_focus() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        let mut view = super::super::view::View::new(120, "en")?;
        let mut model = Model::default();
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(
            model
                .panel
                .iter()
                .any(|e| e.style == Style::Heading && e.label == "New chat")
        );
        let welcome_height = model.panel_height;
        assert!(
            !model
                .panel
                .iter()
                .any(|entry| entry.style == Style::Metadata)
        );
        chat.status = static_text("spotlight.ai.privacyBlocked");
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert_eq!(model.panel_height, welcome_height);
        chat.status = static_text("");
        chat.messages.push(SpotlightAiMessage::new("user", "🌱"));
        chat.messages
            .push(SpotlightAiMessage::new("assistant", "**a**"));
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        let metadata = model
            .panel
            .iter()
            .find(|e| e.style == Style::Metadata)
            .unwrap();
        assert_eq!(metadata.label, "2 messages · 7 characters");
        assert!(metadata.fixed() && !metadata.focusable());
        Ok(())
    }

    #[test]
    fn transcript_formats_markdown_but_copy_returns_the_original_message() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        let mut view = super::super::view::View::new(120, "ar")?;
        let mut model = Model::default();
        let raw = "**مرحبا** [xin chào](https://example.org)";
        chat.paging.offset = 32;
        chat.messages
            .push(SpotlightAiMessage::new("user", "**raw**"));
        chat.messages
            .push(SpotlightAiMessage::new("assistant", raw));
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(
            model
                .panel
                .iter()
                .any(|e| e.style == Style::User && e.label == "**raw**")
        );
        assert!(
            model.panel.iter().any(|e| e.style == Style::Assistant
                && e.label == "مرحبا xin chào (https://example.org)")
        );
        assert!(chat.buttons.contains(&Button::CopyMessage(33)));
        assert_eq!(chat.message_content(33), Some(raw));
        model.index = model
            .panel
            .iter()
            .position(|e| e.style == Style::Assistant)
            .unwrap();
        let mut wider = super::super::view::View::new(144, "ar")?;
        chat.panel(&mut model, &wider.loc, (&mut wider.font, wider.scale))?;
        assert_eq!(model.panel[model.index].msg_index, Some(33));
        assert!(model.panel[model.index].selectable());
        assert!(chat.message_content(31).is_none());
        assert!(chat.message_content(32).is_none());
        Ok(())
    }

    #[test]
    fn closing_after_the_final_delta_keeps_a_completed_turn() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        chat.start_reply(12, SpotlightAiMessage::new("user", "Hello"));
        chat.stream(SpotlightEvent::AiStreamDelta {
            request_id: 12,
            delta: "A B C".into(),
        });
        chat.stream(SpotlightEvent::AiStreamCompleted {
            request_id: 12,
            usage: AiUsageSnapshot::default(),
        });
        chat.advance_reply(0., 2, false)?;
        chat.cancel()?;
        assert_eq!(chat.display_content(1), "A B C");
        assert!(!chat.running() && !chat.messages[1].is_incomplete);
        assert!(chat.usage.is_some());
        Ok(())
    }

    #[test]
    fn failed_or_superseded_history_flush_never_discards_messages() -> Result<()> {
        let s = NotchSettings {
            save_ai_chat_history: true,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        chat.id = "fixture".into();
        chat.messages = vec![SpotlightAiMessage::new("assistant", "message"); 66];
        chat.queue.push(SpotlightEvent::ChatSaved {
            chat_id: chat.id.clone(),
            ok: false,
            error: None,
        })?;
        chat.drain();
        assert_eq!(chat.status, "spotlight.ai.saveError");
        chat.trim_persisted(chat.revision, false);
        chat.trim_persisted(chat.revision + 1, true);
        assert_eq!((chat.paging.offset, chat.messages.len()), (0, 66));
        chat.trim_persisted(chat.revision, true);
        assert_eq!((chat.paging.offset, chat.messages.len()), (34, 32));
        Ok(())
    }

    #[test]
    fn completed_reply_reveals_words_at_the_configured_rate_and_preserves_unicode() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        chat.start_reply(9, SpotlightAiMessage::new("user", "Hello"));
        let text = "Chào 👋 bạn 你好";
        chat.stream(SpotlightEvent::AiStreamDelta {
            request_id: 9,
            delta: text.into(),
        });
        chat.stream(SpotlightEvent::AiStreamCompleted {
            request_id: 9,
            usage: AiUsageSnapshot::default(),
        });
        chat.advance_reply(10., 2, false)?;
        assert!(chat.running());
        assert_eq!(chat.display_content(1), "Chào ");
        assert_eq!(chat.messages[1].content, text);
        chat.advance_reply(509., 2, false)?;
        assert_eq!(chat.display_content(1), "Chào ");
        chat.advance_reply(510., 10, false)?;
        assert_eq!(chat.display_content(1), "Chào 👋 ");
        chat.advance_reply(610., 10, false)?;
        assert_eq!(chat.display_content(1), "Chào 👋 bạn ");
        chat.advance_reply(611., 10, true)?;
        assert_eq!(chat.display_content(1), text);
        assert!(!chat.running());
        assert!(!chat.messages[1].is_incomplete);
        assert!(chat.reveal_delay(612.).is_none());
        Ok(())
    }

    #[test]
    fn failed_first_delta_restores_the_prompt_once_without_a_phantom_turn() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        chat.start_reply(5, SpotlightAiMessage::new("user", "Quay lại"));
        chat.stream(SpotlightEvent::AiStreamError {
            request_id: 5,
            message_key: "spotlight.ai.networkError".into(),
            diagnostic: String::new(),
        });
        assert!(chat.messages.is_empty());
        assert_eq!(chat.draft, "Quay lại");
        assert!(!chat.running());
        chat.start_reply(6, SpotlightAiMessage::new("user", "Quay lại"));
        chat.stream(SpotlightEvent::AiStreamDelta {
            request_id: 6,
            delta: "partial reply".into(),
        });
        chat.cancel()?;
        assert!(chat.draft.is_empty());
        assert_eq!(chat.display_content(1), "partial reply");
        assert!(chat.messages[1].is_incomplete);
        assert!(chat.reveal_delay(200.).is_none());
        Ok(())
    }

    #[test]
    fn oversized_prompt_counts_utf16_units_before_creating_a_client() -> Result<()> {
        let s = NotchSettings {
            enable_local_only_mode: false,
            allow_online_ai: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut ai = Chat::new(0, 0, PathBuf::new(), &s);
        assert!(!ai.send(&s, &"👋".repeat(8001))?);
        assert_eq!(ai.status, "spotlight.ai.tooLong");
        assert!(ai.client.is_none() && ai.messages.is_empty());
        Ok(())
    }
    #[test]
    fn streamed_content_only_follows_near_the_tail() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            enable_local_only_mode: true,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        let mut view = super::super::view::View::new(96, "en")?;
        let mut m = Model::default();
        chat.messages = vec![SpotlightAiMessage::new("assistant", "fixture"); 24];
        chat.panel(&mut m, &view.loc, (&mut view.font, view.scale))?;
        assert!(m.scroll > 32);
        m.scroll -= 32;
        let reading = m.scroll;
        chat.messages
            .push(SpotlightAiMessage::new("assistant", "more"));
        chat.panel(&mut m, &view.loc, (&mut view.font, view.scale))?;
        assert_eq!(m.scroll, reading);
        m.scroll = m.max_chat_scroll() - 31;
        chat.messages
            .push(SpotlightAiMessage::new("assistant", "last"));
        chat.panel(&mut m, &view.loc, (&mut view.font, view.scale))?;
        assert_eq!(m.scroll, m.max_chat_scroll());
        Ok(())
    }
    #[test]
    fn toggling_history_discards_the_previous_session_before_changing_storage() -> Result<()> {
        let mut settings = NotchSettings {
            save_ai_chat_history: false,
            enable_local_only_mode: true,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        for enabled in [true, false] {
            let mut updated = settings.clone();
            updated.save_ai_chat_history = enabled;
            chat.start_reply(77, SpotlightAiMessage::new("user", "private draft"));
            chat.stream(SpotlightEvent::AiStreamDelta {
                request_id: 77,
                delta: "do not persist".into(),
            });
            let revision = chat.revision;
            assert!(chat.configure(&settings, &updated)?);
            assert_eq!(chat.enabled, enabled);
            assert!(!chat.can_restore(revision));
            assert!(!chat.running() && chat.repo.is_none() && chat.messages.is_empty());
            assert!(chat.draft.is_empty() && chat.id.is_empty() && chat.page.is_none());
            assert!(!chat.initialized);
            settings = updated;
        }
        Ok(())
    }

    #[test]
    fn switching_provider_keeps_the_interrupted_prompt_or_newer_draft() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            enable_local_only_mode: true,
            spotlight_gemini_api_key: Some("fixture".into()),
            spotlight_gemini_model: "gemini-test".into(),
            ..Default::default()
        };
        for (draft, expected) in [("", "chưa trả lời 🌱"), ("bản mới", "bản mới")] {
            let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
            chat.start_reply(42, SpotlightAiMessage::new("user", "chưa trả lời 🌱"));
            draft.clone_into(&mut chat.draft);
            assert!(chat.select_provider(&settings, AiProvider::Gemini)?);
            assert_eq!(chat.draft, expected);
            assert!(chat.messages.is_empty() && !chat.running());
            chat.new_chat(&settings)?;
            assert!(chat.draft.is_empty());
        }
        Ok(())
    }

    #[test]
    fn saved_model_survives_unrelated_settings_and_reselecting_the_same_provider() -> Result<()> {
        let settings = NotchSettings {
            spotlight_open_ai_model: "default".into(),
            spotlight_open_ai_api_key: Some("fixture".into()),
            save_ai_chat_history: false,
            enable_local_only_mode: true,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        chat.model = "previous".into();
        chat.messages
            .push(SpotlightAiMessage::new("assistant", "old answer"));
        let mut next = settings.clone();
        next.language = "ar".into();
        assert!(!chat.configure(&settings, &next)?);
        assert!(!chat.select_provider(&next, AiProvider::OpenAi)?);
        assert!(!chat.select_provider(&next, AiProvider::Claude)?);
        assert_eq!(chat.model, "previous");
        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.request_model(&next), "previous");
        next.spotlight_open_ai_model = "new".into();
        assert!(chat.configure(&settings, &next)?);
        assert!(chat.messages.is_empty());
        assert_eq!(chat.model, "new");
        Ok(())
    }

    #[test]
    fn welcome_hit_targets_and_provider_choice_stay_offline() -> Result<()> {
        use super::super::{chat_view, motion::Pose, view::View};
        let settings = NotchSettings {
            save_ai_chat_history: false,
            enable_local_only_mode: true,
            spotlight_gemini_api_key: Some("fixture".into()),
            spotlight_gemini_model: "gemini-test".into(),
            spotlight_claude_api_key: Some("  ".into()),
            spotlight_claude_model: "disabled".into(),
            spotlight_deep_seek_api_key: Some("fixture".into()),
            spotlight_deep_seek_model: "test".into(),
            ..Default::default()
        };
        let mut ai = Chat::new(0, 0, PathBuf::new(), &settings);
        for (dpi, language) in [(96, "en"), (120, "vi"), (144, "ar")] {
            let mut view = View::new(dpi, language)?;
            let mut model = Model {
                ai: true,
                index: usize::MAX,
                ..Default::default()
            };
            ai.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
            let prompts: Vec<_> = model
                .panel
                .iter()
                .filter(|e| e.style == Style::Prompt)
                .collect();
            assert_eq!(prompts.len(), 2);
            let [left, top, width, _] = prompts[0].rect;
            assert!(prompts[1].rect[0] >= left + width + 8. || prompts[1].rect[1] > top);
            let first = chat_view::hit(&model, 100., 230.).unwrap();
            assert!(matches!(ai.buttons[first], Button::Prompt(_)));
            assert!(chat_view::hit(&model, 100., 164.).is_none());
            view.draw(
                &model,
                Pose {
                    height: model.height(0.),
                    ..Default::default()
                },
                0.,
            )?;
            let mut menu = ProviderMenu::new(&settings, model.brand);
            assert_eq!(menu.focus, Some(AiProvider::Gemini));
            assert_eq!(menu.hit(100., 144.), None);
            assert_eq!(menu.hit(100., 185.), Some(AiProvider::Gemini));
            assert_eq!(menu.hit(100., 238.), None);
            menu.step(false);
            assert_eq!(menu.focus, Some(AiProvider::DeepSeek));
            menu.step(true);
            assert_eq!(menu.focus, Some(AiProvider::Gemini));
            model.provider_menu = Some(menu);
            view.draw(
                &model,
                Pose {
                    height: model.height(0.),
                    ..Default::default()
                },
                0.,
            )?;
            ai.select_provider(&settings, AiProvider::Gemini)?;
            assert_eq!(ai.provider, "Gemini");
            assert!(ai.client.is_none() && ai.repo.is_none());
        }
        Ok(())
    }
    #[test]
    fn provider_menu_reaches_the_keyboard_render_in_all_locales_and_dpis() -> Result<()> {
        use super::super::{motion::Pose, view::View};
        let settings = NotchSettings {
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            spotlight_gemini_api_key: Some("fixture".into()),
            spotlight_gemini_model: "Thử é مرحبا 日 🌱".repeat(8),
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        for dpi in [96, 120, 144] {
            let mut view = View::new(dpi, "en")?;
            let languages = view.loc.available_languages();
            assert!(languages.len() >= 17);
            for language in languages {
                view.loc.set_language(&language.code);
                let mut model = Model {
                    ai: true,
                    index: usize::MAX,
                    ..Default::default()
                };
                chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
                model.provider_menu = Some(ProviderMenu::new(&settings, model.brand));
                let pose = Pose {
                    height: model.height(0.),
                    ..Default::default()
                };
                view.draw(&model, pose, 0.)?;
                let keyboard = view.image.clone();
                let menu = model.provider_menu.as_mut().unwrap();
                menu.open_from_pointer(0.);
                menu.advance(16., false);
                view.draw(&model, pose, 16.)?;
                assert!(view.image != keyboard);
                for tick in 2..=40 {
                    model
                        .provider_menu
                        .as_mut()
                        .unwrap()
                        .advance(f64::from(tick) * 16., false);
                }
                view.draw(&model, pose, 640.)?;
                assert!(view.image == keyboard, "{} {dpi}", language.code);
            }
        }
        Ok(())
    }

    #[test]
    fn offline_never_starts_http() -> Result<()> {
        let s = NotchSettings {
            enable_local_only_mode: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut ai = Chat::new(0, 0, PathBuf::new(), &s);
        assert!(!ai.send(&s, "hello")?);
        assert_eq!(ai.status, "spotlight.ai.privacyBlocked");
        assert!(ai.client.is_none() && ai.repo.is_none());
        Ok(())
    }
    #[test]
    fn private_transcript_pages_without_disk_and_latest_keeps_the_draft() -> Result<()> {
        let settings = NotchSettings {
            save_ai_chat_history: false,
            enable_local_only_mode: true,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &settings);
        chat.draft = "pending".into();
        for index in 0..70 {
            chat.messages.push(SpotlightAiMessage::new(
                "assistant",
                format!("reply {index}"),
            ));
        }
        let mut view = super::super::view::View::new(120, "ar")?;
        let mut model = Model::default();
        for (start, end) in [(38, 70), (6, 38), (0, 6), (38, 70)] {
            chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
            let copies: Vec<_> = chat
                .buttons
                .iter()
                .filter_map(|button| match button {
                    Button::CopyMessage(i) => Some(*i),
                    _ => None,
                })
                .collect();
            assert_eq!(copies, (start..end).collect::<Vec<_>>());
            assert_eq!(chat.buttons.contains(&Button::Latest), end < 70);
            assert_eq!(chat.buttons.contains(&Button::Older(start)), start > 0);
            if start > 0 {
                chat.older(start)?;
            } else {
                chat.latest();
            }
        }
        assert_eq!(chat.draft, "pending");
        assert!(chat.repo.is_none());
        Ok(())
    }

    fn wait_history(chat: &mut Chat) {
        assert!(
            chat.restored
                .wait_non_empty(std::time::Duration::from_secs(5))
        );
        chat.accept_restore();
        assert_ne!(chat.status, "spotlight.ai.saveError");
    }

    #[test]
    fn stale_conversation_copy_is_discarded_after_navigation() -> Result<()> {
        let mut chat = Chat::new(0, 0, PathBuf::new(), &NotchSettings::default());
        chat.enabled = true;
        chat.restored
            .push((chat.revision, HistoryReply::Copied("old chat".into())))?;
        chat.close_history();
        chat.accept_restore();
        assert!(chat.take_conversation().is_none());
        Ok(())
    }

    #[test]
    fn encrypted_history_keeps_tail_when_loading_older_messages() -> Result<()> {
        let profile = std::env::temp_dir().join(format!(
            "spotlight-test-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        let s = NotchSettings {
            save_ai_chat_history: true,
            enable_local_only_mode: true,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, profile.clone(), &s);
        for i in 0..70 {
            chat.messages.push(SpotlightAiMessage::new(
                if i % 2 == 0 { "user" } else { "assistant" },
                format!("fixture {i}"),
            ));
        }
        chat.draft = "thử nghiệm".into();
        chat.persist_turn();
        assert!(
            chat.restored
                .wait_non_empty(std::time::Duration::from_secs(3))
        );
        assert!(!chat.accept_restore());
        assert_eq!((chat.paging.offset, chat.messages.len()), (38, 32));
        let id = chat.id.clone();
        chat.shutdown()?;
        drop(chat);
        let mut chat = Chat::new(0, 0, profile.clone(), &s);
        chat.restore_latest()?;
        assert!(
            chat.restored
                .wait_non_empty(std::time::Duration::from_secs(3))
        );
        assert!(chat.accept_restore());
        assert_eq!(chat.id, id);
        assert_eq!(chat.messages.len(), 32);
        assert_eq!(chat.draft, "thử nghiệm");
        chat.request_history(0)?;
        wait_history(&mut chat);
        assert_eq!(chat.page.as_ref().unwrap().1.total_count, 1);
        let mut view = super::super::view::View::new(120, "vi")?;
        let mut panel = Model {
            ai: true,
            ..Default::default()
        };
        chat.panel(&mut panel, &view.loc, (&mut view.font, view.scale))?;
        assert!(
            panel
                .panel
                .iter()
                .any(|row| matches!(row.style, Style::History(_, true))
                    && row.label.contains("fixture 69")
                    && row.label.contains('·'))
        );
        view.draw(
            &panel,
            super::super::Pose {
                height: panel.height(0.),
                ..Default::default()
            },
            0.,
        )?;
        chat.request_load(&id, 0)?;
        wait_history(&mut chat);
        assert_eq!((chat.paging.offset, chat.messages.len()), (38, 32));
        assert!(chat.request_conversation()?.is_none());
        wait_history(&mut chat);
        let text = chat.take_conversation().ok_or("no copy result")?;
        assert_eq!(text.split("\n\n").count(), 70);
        assert!(text.starts_with("fixture 0\n\n"));
        assert!(text.ends_with("fixture 69"));
        assert_eq!(chat.draft, "thử nghiệm");
        chat.older(38)?;
        wait_history(&mut chat);
        assert_eq!((chat.paging.offset, chat.messages.len()), (38, 32));
        assert_eq!(chat.paging.display_offset(), 6);
        assert_eq!(chat.paging.visible_range(chat.messages.len()), 0..32);
        chat.older(6)?;
        wait_history(&mut chat);
        assert_eq!(chat.messages.len(), 32);
        assert_eq!(chat.paging.visible_range(chat.messages.len()), 0..6);
        assert_eq!(chat.message_content(1), Some("fixture 1"));
        assert_eq!(chat.message_content(69), Some("fixture 69"));
        chat.latest();
        assert!(chat.paging.older_page.is_none());
        assert_eq!(chat.paging.visible_range(chat.messages.len()), 0..32);
        chat.save()?;

        chat.request_load(&id, 0)?;
        wait_history(&mut chat);
        assert_eq!(chat.messages.last().unwrap().content, "fixture 69");
        assert!(chat.request_conversation()?.is_none());
        wait_history(&mut chat);
        assert_eq!(chat.take_conversation().as_ref(), Some(&text));
        chat.messages
            .push(SpotlightAiMessage::new("user", "pending 🌱"));
        chat.save()?;

        chat.request_load(&id, 0)?;
        wait_history(&mut chat);
        assert_eq!(chat.draft, "pending 🌱");
        assert_eq!(chat.messages.last().unwrap().content, "fixture 69");
        chat.request_delete(&id)?;
        wait_history(&mut chat);
        assert_eq!(chat.page.as_ref().unwrap().1.total_count, 0);
        chat.shutdown()?;
        drop(chat);
        std::fs::remove_dir_all(profile)?;
        Ok(())
    }
    #[test]
    fn cancelled_stream_cannot_update_new_chat() -> Result<()> {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut ai = Chat::new(0, 0, PathBuf::new(), &s);
        ai.current = Some(12);
        ai.messages.push(SpotlightAiMessage::new("assistant", ""));
        ai.queue.push(SpotlightEvent::AiStreamDelta {
            request_id: 10,
            delta: "old".into(),
        })?;
        ai.queue.push(SpotlightEvent::AiStreamDelta {
            request_id: 12,
            delta: "new".into(),
        })?;
        ai.drain();
        assert_eq!(ai.messages[0].content, "new");
        Ok(())
    }

    #[test]
    fn waiting_elapsed_and_error_diagnostics_render_in_footer() -> Result<()> {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let mut view = super::super::view::View::new(96, "en")?;
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.start_reply(1, SpotlightAiMessage::new("user", "Ping"));
        chat.meta.started = Some(std::time::Instant::now() - std::time::Duration::from_secs(3));
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(
            model
                .panel
                .iter()
                .any(|e| e.style == Style::Footer && e.label.contains("3s"))
        );
        chat.stream(SpotlightEvent::AiStreamError {
            request_id: 1,
            message_key: "spotlight.ai.networkError".into(),
            diagnostic: "HTTP 503".into(),
        });
        assert!(chat.take_error_shake() && !chat.take_error_shake());
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(
            model
                .panel
                .iter()
                .any(|e| e.style == Style::Error && e.label.contains("(HTTP 503)"))
        );
        Ok(())
    }

    #[test]
    fn release_transcript_cache_clears_buttons_and_preserves_messages() {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        chat.messages.push(SpotlightAiMessage::new("user", "Keep"));
        chat.buttons.push(Button::Copy);
        chat.release_transcript_cache();
        assert!(chat.buttons.is_empty() && chat.transcript.is_none());
        assert_eq!(chat.messages.len(), 1);
    }

    #[test]
    fn markdown_ir_renders_headings_code_quotes_rules_lists_and_tables() -> Result<()> {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let md = "# Title\n\n> Quoted\n\n---\n\n```rs\nlet x = 1;\n```\n\n| A | B |\n|---|---:|\n| 1 | 2 |\n\n- [x] Done with `code`";
        chat.messages.push(SpotlightAiMessage::new("assistant", md));
        let mut view = super::super::view::View::new(96, "en")?;
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(
            model
                .panel
                .iter()
                .any(|e| matches!(e.style, Style::RichHeading(sz) if sz >= 19.))
        );
        assert!(model.panel.iter().any(|e| e.style == Style::QuoteBar));
        assert!(model.panel.iter().any(|e| e.style == Style::Rule));
        assert!(model.panel.iter().any(|e| e.style == Style::CodeBox));
        assert!(
            model
                .panel
                .iter()
                .any(|e| e.style == Style::CodeLine && e.label.contains("let x"))
        );
        assert!(
            model
                .panel
                .iter()
                .any(|e| matches!(e.style, Style::TableCell(true, _)))
        );
        assert!(
            model
                .panel
                .iter()
                .any(|e| e.runs.iter().any(|r| r.flags & RUN_CODE != 0))
        );
        Ok(())
    }

    #[test]
    fn pinned_pagination_stays_fixed_and_marks_disabled_edges() -> Result<()> {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        for i in 0..40 {
            chat.messages
                .push(SpotlightAiMessage::new("assistant", format!("msg {i}")));
        }
        let mut view = super::super::view::View::new(96, "en")?;
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        let pagers: Vec<_> = model
            .panel
            .iter()
            .filter(|e| matches!(e.style, Style::Paging(_)))
            .collect();
        assert_eq!(pagers.len(), 2);
        assert!(pagers.iter().all(|e| e.fixed()));
        assert_eq!(pagers[0].style, Style::Paging(true));
        assert_eq!(pagers[1].style, Style::Paging(false));
        assert_eq!(model.chat_top, Some(174.));
        Ok(())
    }

    #[test]
    fn streaming_while_selecting_preserves_surrogate_selection_and_holds_scroll() -> Result<()> {
        use super::super::chat_view::{TranscriptPos, TranscriptSel, extract_selection};
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let mut view = super::super::view::View::new(96, "en")?;
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.start_reply(51, SpotlightAiMessage::new("user", "Start"));
        chat.stream(SpotlightEvent::AiStreamDelta {
            request_id: 51,
            delta: "a🌱b initial reply".into(),
        });
        chat.advance_reply(10., 10, true)?;
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        let reply_entry = model
            .panel
            .iter()
            .position(|e| e.msg_index == Some(1) && e.selectable())
            .unwrap();
        model.index = reply_entry;
        model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos {
                entry: reply_entry,
                col: 0,
            },
            caret: TranscriptPos {
                entry: reply_entry,
                col: 3,
            },
        });
        assert_eq!(extract_selection(&model).as_deref(), Some("a🌱"));
        let pinned_scroll = model.scroll;
        chat.stream(SpotlightEvent::AiStreamDelta {
            request_id: 51,
            delta: "\n".to_owned() + &"more streamed lines 🌱\n".repeat(30),
        });
        chat.advance_reply(20., 10, true)?;
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert_eq!(extract_selection(&model).as_deref(), Some("a🌱"));
        assert_eq!(model.scroll, pinned_scroll);
        assert!(model.max_chat_scroll() > pinned_scroll);
        Ok(())
    }

    #[test]
    fn switching_conversations_clears_selection_and_message_focus() -> Result<()> {
        use super::super::chat_view::{TranscriptPos, TranscriptSel};
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let mut view = super::super::view::View::new(96, "en")?;
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.messages
            .push(SpotlightAiMessage::new("assistant", "Chat A a🌱b"));
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        let row = model
            .panel
            .iter()
            .position(|e| e.msg_index == Some(0) && e.selectable())
            .unwrap();
        model.index = row;
        model.transcript_sel = Some(TranscriptSel {
            anchor: TranscriptPos { entry: row, col: 0 },
            caret: TranscriptPos { entry: row, col: 6 },
        });
        chat.new_chat(&s)?;
        chat.messages.push(SpotlightAiMessage::new(
            "assistant",
            "Chat B completely different",
        ));
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(model.transcript_sel.is_none());
        assert_eq!(model.index, usize::MAX);
        Ok(())
    }

    #[test]
    fn restore_focus_resets_stale_index_and_hover_after_hidden_cache_release() -> Result<()> {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let mut view = super::super::view::View::new(96, "en")?;
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.messages
            .push(SpotlightAiMessage::new("assistant", "Persisted"));
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        model.index = 99;
        model.hover = Some(99);
        chat.release_transcript_cache();
        model.panel.clear();
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert_eq!(model.index, usize::MAX);
        assert!(model.hover.is_none());
        Ok(())
    }

    #[test]
    fn assistant_arrival_fires_on_first_delta_not_start_reply() -> Result<()> {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let mut model = Model {
            ai: true,
            ..Default::default()
        };
        chat.start_reply(7, SpotlightAiMessage::new("user", "Hi"));
        assert_eq!(chat.pending_arrivals.len(), 1);
        assert_eq!(chat.pending_arrivals[0].0, 0);
        chat.sync_motion_events(&mut model, 100.);
        assert!(model.chat_motion.arrivals.contains_key(&0));
        assert!(!model.chat_motion.arrivals.contains_key(&1));
        chat.messages
            .last_mut()
            .unwrap()
            .content
            .push_str("Hello world");
        chat.advance_reply(500., 10, false)?;
        assert_eq!(chat.pending_arrivals.len(), 1);
        assert_eq!(chat.pending_arrivals[0].0, 1);
        assert!((chat.pending_arrivals[0].1 - 280.).abs() <= f64::EPSILON);
        chat.sync_motion_events(&mut model, 500.);
        let &(started, dur) = model.chat_motion.arrivals.get(&1).unwrap();
        assert!((started - 500.).abs() <= f64::EPSILON && (dur - 280.).abs() <= f64::EPSILON);
        chat.advance_reply(650., 10, false)?;
        assert!(chat.pending_arrivals.is_empty());
        Ok(())
    }

    #[test]
    fn provider_menu_advance_honors_dynamic_reduced_motion() {
        let s = NotchSettings {
            spotlight_gemini_api_key: Some("k".into()),
            spotlight_gemini_model: "m".into(),
            ..Default::default()
        };
        let mut menu = ProviderMenu::new(&s, None);
        menu.open_from_pointer(0.);
        assert!(menu.moving());
        menu.advance(16., true);
        assert!(!menu.moving());
        assert!((menu.motion.opacity - 1.).abs() <= f64::EPSILON);
        assert!((menu.motion.scale_x - 1.).abs() <= f64::EPSILON);
    }

    #[test]
    fn streaming_status_and_markdown_chunks_preserve_zero_copy_identity() {
        let s = NotchSettings {
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        chat.start_reply(9, SpotlightAiMessage::new("user", "hi"));
        chat.stream(SpotlightEvent::AiStreamDelta {
            request_id: 9,
            delta: "## Hello ".into(),
        });
        chat.stream(SpotlightEvent::AiStreamDelta {
            request_id: 9,
            delta: "**world**".into(),
        });
        assert!(matches!(
            chat.status_shared(),
            Cow::Borrowed("spotlight.ai.streaming")
        ));
        let chunks = chat.stream_chunks_snapshot();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].as_ptr(), chat.reveal.chunks[0].as_ptr());
        assert_eq!(chunks[1].as_ptr(), chat.reveal.chunks[1].as_ptr());
    }

    #[test]
    fn gemini_sse_parts_accumulate_and_preserve_thought_signatures() {
        let s = NotchSettings {
            spotlight_ai_provider: "Gemini".into(),
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        chat.start_reply(5, SpotlightAiMessage::new("user", "hi"));
        chat.stream(SpotlightEvent::AiStreamGeminiParts {
            request_id: 5,
            parts: vec![serde_json::json!({"text": "plan ", "thought": true})],
        });
        chat.stream(SpotlightEvent::AiStreamGeminiParts {
            request_id: 5,
            parts: vec![
                serde_json::json!({"text": "done", "thought": true}),
                serde_json::json!({"text": "sig", "thought": true, "thoughtSignature": "abc123"}),
            ],
        });
        chat.stream(SpotlightEvent::AiStreamGeminiParts {
            request_id: 5,
            parts: vec![serde_json::json!({"text": "Hello "})],
        });
        chat.stream(SpotlightEvent::AiStreamGeminiParts {
            request_id: 5,
            parts: vec![serde_json::json!({"text": "world!"})],
        });
        let parts = chat.messages.last().unwrap().gemini_parts.as_ref().unwrap();
        assert_eq!(
            parts,
            &vec![
                serde_json::json!({"text": "plan done", "thought": true}),
                serde_json::json!({"text": "sig", "thought": true, "thoughtSignature": "abc123"}),
                serde_json::json!({"text": "Hello world!"}),
            ]
        );
    }

    #[test]
    fn deepseek_refresh_button_visible_when_configured_or_after_failure_and_bad_key_reports_auth()
    -> Result<()> {
        let s = NotchSettings {
            spotlight_ai_provider: "DeepSeek".into(),
            spotlight_deep_seek_api_key: Some("bad key with space".into()),
            spotlight_deep_seek_model: "deepseek-chat".into(),
            enable_local_only_mode: false,
            allow_online_ai: true,
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut chat = Chat::new(0, 0, PathBuf::new(), &s);
        let mut view = super::super::view::View::new(120, "en")?;
        let mut model = Model::default();
        chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(chat.buttons.contains(&Button::RefreshBalance));

        assert!(!chat.send(&s, "hello")?);
        assert_eq!(chat.status, "spotlight.ai.authError");

        let empty_key = NotchSettings {
            spotlight_ai_provider: "DeepSeek".into(),
            save_ai_chat_history: false,
            ..Default::default()
        };
        let mut failed_chat = Chat::new(0, 0, PathBuf::new(), &empty_key);
        failed_chat.status = static_text("spotlight.ai.usage.failed");
        failed_chat.panel(&mut model, &view.loc, (&mut view.font, view.scale))?;
        assert!(failed_chat.buttons.contains(&Button::RefreshBalance));
        Ok(())
    }
}

fn plain_text_part(part: &serde_json::Value) -> Option<(bool, &str)> {
    let obj = part.as_object()?;
    let text = obj.get("text")?.as_str()?;
    if obj.len() == 1 {
        Some((false, text))
    } else if obj.len() == 2 && obj.get("thought") == Some(&serde_json::Value::Bool(true)) {
        Some((true, text))
    } else {
        None
    }
}

fn append_gemini_parts(
    target: &mut Option<Vec<serde_json::Value>>,
    incoming: Vec<serde_json::Value>,
) {
    let dest = target.get_or_insert_with(Vec::new);
    for part in incoming {
        if let Some((thought, text)) = plain_text_part(&part)
            && let Some(prev) = dest.last_mut()
            && plain_text_part(prev).is_some_and(|(prev_thought, _)| prev_thought == thought)
            && let Some(serde_json::Value::String(prev_text)) = prev.get_mut("text")
        {
            prev_text.push_str(text);
            continue;
        }
        dest.push(part);
    }
}
