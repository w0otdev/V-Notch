use super::PointerInput;
use super::SpotlightMouse;
use super::motion::Motion;
use super::search::Action;
use super::view::Model;
use super::win32::{CursorKind, Host};
use super::{ai, chat_view, search, view, win32};
use crate::Result;
use crate::canvas::{layout_count, pixel_bound};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
};

pub(super) const UI_DIFF_MON: u8 = 1;
pub(super) const UI_TRANSCRIPT_DRAG: u8 = 2;

#[derive(Default)]
pub(super) struct PointerState {
    pub(super) drag: Option<usize>,
    pub(super) pressed_row: Option<usize>,
    pressed_menu_row: Option<usize>,
    scroll_drag: Option<(u8, f64)>,
    pub(super) wheel_remainder: i32,
    pub(super) click_streak: (f64, i32, i32, u8),
    pub(super) flags: u8,
}

impl PointerState {
    fn drag_scrollbar(&self, (model, motion): (&mut Model, &Motion), y: f64, now: f64) {
        let Some((kind, grab)) = self.scroll_drag else {
            return;
        };
        if kind == 1 {
            if let Some(track) = chat_view::scrollbar_rect(model) {
                let vp = (model.transcript_bottom() - model.transcript_top()).max(1.);
                let max_s = layout_count(model.max_chat_scroll());
                let thumb =
                    view::scrollbar_thumb(track, layout_count(model.scroll), vp, vp + max_s);
                let frac = ((y - grab - track[1]) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
                model.scroll = pixel_bound((frac * max_s).round()) as usize;
                model.sync_chat_edges(now);
            }
        } else {
            let pose = motion.sample(now);
            let track = view::search_scrollbar_track(pose.height);
            let vp = (pose.height - 80.).clamp(0., search::VIEWPORT);
            let extent = layout_count(model.search.rows.len()) * search::ROW;
            let thumb = view::scrollbar_thumb(track, model.search.scroll, vp, extent);
            let frac = ((y - grab - track[1]) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
            let max_s = model.search.max_scroll();
            model.search.scroll = (frac * max_s).clamp(0., max_s);
            model.search.snap_after_scroll(now);
        }
    }

    fn chat_scroll_offset(&mut self, delta: i32) -> isize {
        let distance = delta
            .saturating_mul(72)
            .saturating_add(self.wheel_remainder);
        self.wheel_remainder = distance % 120;
        -(distance / 120) as isize
    }

    pub(super) fn triple_click(&mut self, msg: &MSG, now: f64) -> bool {
        let (lt, lx, ly, cnt) = self.click_streak;
        let near = now - lt < 500. && (msg.pt.x - lx).abs() <= 4 && (msg.pt.y - ly).abs() <= 4;
        if msg.message == WM_LBUTTONDOWN && near && cnt == 2 {
            self.click_streak = (now, msg.pt.x, msg.pt.y, 0);
            return true;
        }
        if msg.message == WM_LBUTTONDOWN {
            self.click_streak = (now, msg.pt.x, msg.pt.y, 1);
        }
        false
    }

    pub(super) fn clear_active(&mut self) {
        self.drag = None;
        self.pressed_row = None;
        self.pressed_menu_row = None;
        self.scroll_drag = None;
        self.wheel_remainder = 0;
        self.flags &= !UI_TRANSCRIPT_DRAG;
    }
}

#[derive(PartialEq)]
struct HoverSnapshot {
    hover: Option<usize>,
    header_target: u64,
    menu_back_target: u64,
    result_hover: (u64, u64),
    menu_hover: (u64, u64),
    index: usize,
    context_focus: Option<usize>,
    provider_focus: Option<vnotch_core::spotlight::AiProvider>,
    chat_scroll: usize,
    search_scroll: u64,
    transcript_sel: Option<(usize, usize, usize, usize)>,
}

impl Model {
    pub(super) fn fade_hover(&mut self, now: f64) {
        self.fade_body_hover(now);
        let dur = if self.reduced { 0. } else { 160. };
        self.header_hover.set(0., now, dur);
        self.header_button.set(false, false, (now, self.reduced));
    }

    pub(super) fn track_header_hover(
        &mut self,
        host: &Host,
        on_toggle: bool,
        now: f64,
    ) -> Result<()> {
        let reduced = self.reduced;
        if on_toggle && self.header_hover.target() <= 0. {
            host.track_leave()?;
        }
        let dur = if reduced {
            0.
        } else if on_toggle {
            130.
        } else {
            160.
        };
        self.header_button.set(on_toggle, false, (now, reduced));
        self.header_hover
            .set(if on_toggle { 1. } else { 0. }, now, dur);
        Ok(())
    }

    fn update_result_hover(
        &mut self,
        host: &Host,
        (x, y): (f64, f64),
        now: f64,
    ) -> Result<Option<usize>> {
        let reduced = self.reduced;
        let s = &self.search;
        let i = pixel_bound((y - 72. + s.scroll) / search::ROW) as usize;
        let right = if s.max_scroll() > 0. { 692. } else { 712. };
        let inside = (8.0..right).contains(&x) && (72.0..512.).contains(&y);
        let hover = (inside && i < s.rows.len() && s.ready()).then_some(i);
        if self.hover != hover {
            if hover.is_some() && self.hover.is_none() {
                host.track_leave()?;
            }
            self.hover = hover;
            self.hover_at = now;
        }
        let rect = hover.map(|idx| (layout_count(idx) * search::ROW, 54.));
        self.result_hover.track(rect, now, reduced);
        Ok(hover)
    }

    fn scroll_chat_wheel(&mut self, offset: isize, now: f64) -> bool {
        let prev = self.scroll;
        self.scroll = self
            .scroll
            .saturating_add_signed(offset)
            .min(self.max_chat_scroll());
        if self.scroll == prev {
            return false;
        }
        self.sync_chat_edges(now);
        true
    }

    pub(super) fn clear_interactions(&mut self) {
        self.chat_press = None;
        self.hover = None;
        self.result_hover.clear();
        self.menu_hover.clear();
        self.menu_back_hover.snap(0.);
        self.menu_back_press.snap(0.);
        self.header_hover.snap(0.);
        self.header_press.snap(0.);
        self.header_button = Default::default();
        self.back_button = Default::default();
        self.mode_morph_at = None;
        self.chat_motion.clear();
    }

    pub(super) fn fade_body_hover(&mut self, now: f64) {
        let reduced = self.reduced;
        let dur = if reduced { 0. } else { 160. };
        self.hover = None;
        self.result_hover.track(None, now, reduced);
        self.menu_hover.track(None, now, reduced);
        self.menu_back_hover.set(0., now, dur);
        self.back_button
            .set(false, self.menu_back_press.target() > 0., (now, reduced));
        if self.ai {
            self.sync_chat_motion(now);
        }
    }

    pub(super) fn stop_rect(&self) -> Option<[f64; 4]> {
        self.panel
            .iter()
            .find(|e| e.style == chat_view::Style::Stop)
            .map(|e| e.rect)
    }

    pub(super) fn select_transcript_word(&mut self, pos: Option<chat_view::TranscriptPos>) {
        if let Some(p) = pos
            && let Some(entry) = self.panel.get(p.entry)
        {
            let (s, e) = win32::word_bounds_utf16(&entry.label, p.col);
            self.transcript_sel = Some(chat_view::TranscriptSel {
                anchor: chat_view::TranscriptPos {
                    entry: p.entry,
                    col: s,
                },
                caret: chat_view::TranscriptPos {
                    entry: p.entry,
                    col: e,
                },
            });
        }
    }

    pub(super) fn focus_transcript_message(&mut self, entry: usize) {
        let msg = self.panel[entry].msg_index;
        self.index = self
            .panel
            .iter()
            .position(|item| item.msg_index == msg && item.selectable())
            .unwrap_or(entry);
    }

    fn chat_cursor(&self, x: f64, y: f64) -> CursorKind {
        let on_bar = chat_view::scrollbar_rect(self)
            .is_some_and(|t| (697.0..=714.).contains(&x) && (t[1]..=t[1] + t[3]).contains(&y));
        if chat_view::hit(self, x, y).is_some() || on_bar {
            return CursorKind::Hand;
        }
        let in_clip = (self.transcript_top()..self.transcript_bottom()).contains(&y);
        let on_text = in_clip
            && self.panel.iter().any(|e| {
                let r = e.position(self.scroll);
                e.selectable()
                    && (r[0]..r[0] + r[2]).contains(&x)
                    && (r[1]..r[1] + r[3]).contains(&y)
            });
        if on_text {
            CursorKind::IBeam
        } else {
            CursorKind::Arrow
        }
    }

    fn normalize_mouse_event(&self, msg: &MSG, (x, y): (f64, f64), limit: f64) -> MSG {
        let mut pointer = *msg;
        if pointer.message == WM_LBUTTONDBLCLK {
            let input_text = y < 65. && x < limit;
            let transcript = self.ai
                && y >= 65.
                && chat_view::hit(self, x, y).is_none()
                && chat_view::scrollbar_rect(self).is_none_or(|[left, _, _, _]| x < left);
            if self.context_menu.is_some()
                || self.provider_menu.is_some()
                || !(input_text || transcript)
            {
                pointer.message = WM_LBUTTONDOWN;
            }
        }
        pointer
    }

    fn hover_snapshot(&self) -> HoverSnapshot {
        HoverSnapshot {
            hover: self.hover,
            header_target: self.header_hover.target().to_bits(),
            menu_back_target: self.menu_back_hover.target().to_bits(),
            result_hover: (
                self.result_hover.alpha.target().to_bits(),
                self.result_hover.y.target().to_bits(),
            ),
            menu_hover: (
                self.menu_hover.alpha.target().to_bits(),
                self.menu_hover.y.target().to_bits(),
            ),
            index: self.index,
            context_focus: self.context_menu.as_ref().and_then(|c| c.focus),
            provider_focus: self.provider_menu.as_ref().and_then(|p| p.focus),
            chat_scroll: self.scroll,
            search_scroll: self.search.scroll.to_bits(),
            transcript_sel: self
                .transcript_sel
                .map(|s| (s.anchor.entry, s.anchor.col, s.caret.entry, s.caret.col)),
        }
    }

    pub(super) fn action_scroll(&self, button: &ai::Button) -> usize {
        use ai::Button;
        match button {
            Button::Load(_) | Button::Older(_) | Button::Latest | Button::CloseHistory => {
                usize::MAX
            }
            Button::Providers
            | Button::Copy
            | Button::CopyMessage(_)
            | Button::Stop(_)
            | Button::RefreshBalance => self.scroll,
            _ => 0,
        }
    }
}

impl PointerInput<'_> {
    pub(super) fn refresh_hover_after_wheel(&mut self, msg: &MSG, now: f64) -> Result<()> {
        let Some((x, y, limit)) = self.frame.surface.as_ref().map(|view| {
            (
                f64::from(msg.pt.x - self.frame.origin.x) / view.scale - 124.,
                f64::from(msg.pt.y - self.frame.origin.y) / view.scale - 16.,
                view.renderer.limit,
            )
        }) else {
            return Ok(());
        };
        self.update_cursor(x, y);
        if y < 65. {
            self.model.fade_body_hover(now);
            return self.model.track_header_hover(
                self.host,
                x >= limit && self.pointer.drag.is_none(),
                now,
            );
        }
        self.model.track_header_hover(self.host, false, now)?;
        if self.model.ai {
            let hit = chat_view::hit(self.model, x, y);
            if hit.is_some() && self.model.hover.is_none() {
                self.host.track_leave()?;
            }
            self.model.hover = hit;
            self.model.sync_chat_motion(now);
        } else {
            self.model.update_result_hover(self.host, (x, y), now)?;
        }
        Ok(())
    }

    pub(super) fn wheel(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let delta = crate::window::coalesce_wheel_delta(self.host.hwnd, msg);
        if delta == 0 || self.model.menu_open() {
            return Ok(false);
        }
        let scrolled = if self.model.ai {
            self.model
                .scroll_chat_wheel(self.pointer.chat_scroll_offset(delta), now)
        } else {
            let s = &mut self.model.search;
            let offset = (s.scroll - f64::from(delta) / 120. * 48.).clamp(0., s.max_scroll());
            let moved = (offset - s.scroll).abs() > f64::EPSILON;
            if moved {
                s.scroll = offset;
                s.snap_after_scroll(now);
            }
            moved
        };
        if scrolled {
            self.refresh_hover_after_wheel(msg, now)?;
        }
        Ok(scrolled)
    }

    pub(super) fn menu_back_mouse(
        &mut self,
        message: u32,
        (x, y): (f64, f64),
        now: f64,
    ) -> Result<bool> {
        let reduced = self.model.reduced;
        let back = (15.0..47.).contains(&x) && (78.0..110.).contains(&y);
        if back && self.model.menu_back_hover.target() <= 0. {
            self.host.track_leave()?;
        }
        let b_dur = match (reduced, back) {
            (true, _) => 0.,
            (false, true) => 130.,
            (false, false) => 160.,
        };
        self.model
            .menu_back_hover
            .set(if back { 1. } else { 0. }, now, b_dur);
        let p_dur = if reduced { 0. } else { 100. };
        let pressed = if message == WM_LBUTTONDOWN {
            back
        } else {
            message != WM_LBUTTONUP && self.model.menu_back_press.target() > 0.
        };
        self.model.back_button.set(back, pressed, (now, reduced));
        self.model.back_button.drag((x, y));
        if message == WM_LBUTTONDOWN && back {
            self.model.menu_back_press.set(1., now, p_dur);
            // SAFETY: Capture tracks release of the quick-actions back button.
            unsafe { SetCapture(self.host.hwnd) };
            return Ok(true);
        }
        if message == WM_LBUTTONUP && self.model.menu_back_press.target() > 0. {
            self.host.release_capture();
            self.model.menu_back_press.set(0., now, p_dur);
            if back {
                self.model.close_menu(now);
            }
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn chat_scrollbar_down(&mut self, (x, y): (f64, f64), now: f64) -> bool {
        let Some(track) = chat_view::scrollbar_rect(self.model) else {
            return false;
        };
        if !(697.0..=714.).contains(&x) || !(track[1]..=track[1] + track[3]).contains(&y) {
            return false;
        }
        let vp = (self.model.transcript_bottom() - self.model.transcript_top()).max(1.);
        let max_s = layout_count(self.model.max_chat_scroll());
        let thumb = view::scrollbar_thumb(track, layout_count(self.model.scroll), vp, vp + max_s);
        let grab = if (thumb[1]..=thumb[1] + thumb[3]).contains(&y) {
            y - thumb[1]
        } else {
            let frac =
                ((y - track[1] - thumb[3] * 0.5) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
            self.model.scroll = pixel_bound((frac * max_s).round()) as usize;
            self.model.sync_chat_edges(now);
            thumb[3] * 0.5
        };
        self.pointer.scroll_drag = Some((1, grab));
        true
    }

    pub(super) fn search_scrollbar_down(&mut self, (x, y): (f64, f64), now: f64) -> bool {
        if self.model.menu_open() || self.model.search.max_scroll() <= 0. {
            return false;
        }
        let pose = self.frame.motion.sample(now);
        let track = view::search_scrollbar_track(pose.height);
        if !(700.0..=715.).contains(&x) || !(track[1]..=track[1] + track[3]).contains(&y) {
            return false;
        }
        let vp = (pose.height - 80.).clamp(0., search::VIEWPORT);
        let extent = layout_count(self.model.search.rows.len()) * search::ROW;
        let thumb = view::scrollbar_thumb(track, self.model.search.scroll, vp, extent);
        let grab = if (thumb[1]..=thumb[1] + thumb[3]).contains(&y) {
            y - thumb[1]
        } else {
            let frac =
                ((y - track[1] - thumb[3] * 0.5) / (track[3] - thumb[3]).max(1.)).clamp(0., 1.);
            let max_s = self.model.search.max_scroll();
            self.model.search.scroll = (frac * max_s).clamp(0., max_s);
            self.model.search.snap_after_scroll(now);
            thumb[3] * 0.5
        };
        self.pointer.scroll_drag = Some((0, grab));
        true
    }

    pub(super) fn try_scrollbar_down(&mut self, pos: (f64, f64), now: f64) -> bool {
        let hit = if self.model.ai {
            self.chat_scrollbar_down(pos, now)
        } else {
            self.search_scrollbar_down(pos, now)
        };
        if hit {
            // SAFETY: Popup owns capture until release or capture loss.
            unsafe { SetCapture(self.host.hwnd) };
        }
        hit
    }

    pub(super) fn update_cursor(&self, x: f64, y: f64) {
        let limit = self
            .frame
            .surface
            .as_ref()
            .map_or(620., |s| s.renderer.limit);
        let kind = if y < 65. {
            if x < limit {
                CursorKind::IBeam
            } else {
                CursorKind::Hand
            }
        } else if self.model.ai {
            self.model.chat_cursor(x, y)
        } else if self.model.menu_open() {
            let on_back = (15.0..47.).contains(&x) && (78.0..110.).contains(&y);
            let idx = pixel_bound((y - view::ACTION_TOP) / view::ACTION_ROW) as usize;
            let on_row =
                y >= view::ACTION_TOP && (10.0..710.).contains(&x) && idx < self.model.menu.len();
            if on_back || on_row {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            }
        } else if self.model.search.ready()
            && !self.model.search.rows.is_empty()
            && (72.0..512.).contains(&y)
            && (8.0..715.).contains(&x)
        {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        };
        self.host.set_cursor(kind);
    }

    pub(super) fn handle_drag_mouse(
        &mut self,
        message: u32,
        (x, y): (f64, f64),
        now: f64,
    ) -> Result<bool> {
        if self.pointer.scroll_drag.is_some() {
            self.pointer
                .drag_scrollbar((self.model, &self.frame.motion), y, now);
            if message == WM_LBUTTONUP {
                self.pointer.scroll_drag = None;
                self.host.release_capture();
            }
            return Ok(true);
        }
        if message == WM_LBUTTONUP && self.pointer.drag.is_some() {
            self.drag_input(WM_LBUTTONUP, x)?;
            self.pointer.drag = None;
            self.host.release_capture();
            return Ok(true);
        }
        Ok(message == WM_LBUTTONDOWN && self.try_scrollbar_down((x, y), now))
    }

    pub(super) fn capture_lost(&mut self) {
        if !self.host.captured() {
            let (now, reduced) = (super::elapsed_ms(self.epoch), self.model.reduced);
            let dur = if reduced { 0. } else { 100. };
            self.pointer.clear_active();
            self.model.chat_press = None;
            self.model.menu_back_press.set(0., now, dur);
            self.model.back_button.set(false, false, (now, reduced));
            self.model.header_press.set(0., now, dur);
            if let Some(menu) = &mut self.model.provider_menu {
                menu.set_pressed(None, now, reduced);
            }
            if let Some(menu) = &mut self.model.context_menu {
                menu.set_pressed(None, now, reduced);
            }
            if self.model.ai {
                self.model.sync_chat_motion(now);
            }
        }
    }
}

impl SpotlightMouse<'_> {
    pub(super) fn menu_mouse(&mut self, msg: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        self.input
            .model
            .track_header_hover(&self.input.shell.host, false, now)?;
        if self
            .pointer_input()
            .menu_back_mouse(msg.message, (x, y), now)?
        {
            return Ok(());
        }
        let row = self.track_menu_row((x, y), now)?;
        if let Some(i) = row
            && let Some(action) = self.input.model.menu.get(i).copied()
        {
            self.input.model.select_action(i, now);
            if msg.message == WM_LBUTTONDOWN {
                self.input.pointer.pressed_menu_row = Some(i);
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.shell.host.hwnd) };
            } else if msg.message == WM_LBUTTONUP {
                let matched = self.input.pointer.pressed_menu_row.take() == Some(i);
                self.input.shell.host.release_capture();
                if matched {
                    self.command = Some(super::InputCommand::Activate(action));
                }
            }
        } else if msg.message == WM_LBUTTONUP
            && self.input.pointer.pressed_menu_row.take().is_some()
        {
            self.input.shell.host.release_capture();
        }
        Ok(())
    }

    fn track_menu_row(&mut self, (x, y): (f64, f64), now: f64) -> Result<Option<usize>> {
        let reduced = self.input.model.reduced;
        let row = (y >= view::ACTION_TOP && (10.0..710.).contains(&x))
            .then(|| pixel_bound((y - view::ACTION_TOP) / view::ACTION_ROW) as usize)
            .filter(|&i| i < self.input.model.menu.len());
        if row.is_some() && self.input.model.menu_hover.alpha.target() <= 0. {
            self.input.shell.host.track_leave()?;
        }
        let target = row.map(|i| (layout_count(i) * view::ACTION_ROW, view::ACTION_ROW - 2.));
        self.input.model.menu_hover.track(target, now, reduced);
        Ok(row)
    }

    pub(super) fn result_click(&mut self, message: u32, hit: Option<usize>, now: f64) {
        if let Some(i) = hit
            && matches!(message, WM_LBUTTONDOWN | WM_RBUTTONUP)
        {
            self.input.model.search.select(i, true, now);
        }
        match message {
            WM_LBUTTONDOWN if hit.is_some() => {
                self.input.pointer.pressed_row = hit;
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.shell.host.hwnd) };
            }
            WM_RBUTTONUP if hit.is_some() => self.input.keyboard_focus().menu(),
            WM_LBUTTONUP => {
                let pressed = self.input.pointer.pressed_row.take();
                self.input.shell.host.release_capture();
                if let Some(i) = hit
                    && pressed == Some(i)
                    && self.input.model.search.selected == Some(i)
                {
                    self.command = Some(super::InputCommand::Activate(Action::Open));
                }
            }
            _ => {}
        }
    }

    pub(super) fn result_mouse(&mut self, msg: &MSG, (x, y): (f64, f64), now: f64) -> Result<()> {
        self.input
            .model
            .track_header_hover(&self.input.shell.host, false, now)?;
        let hover = self
            .input
            .model
            .update_result_hover(&self.input.shell.host, (x, y), now)?;
        self.result_click(msg.message, hover, now);
        Ok(())
    }

    pub(super) fn route_body_mouse(
        &mut self,
        msg: &MSG,
        (x, y): (f64, f64),
        now: f64,
    ) -> Result<()> {
        if self.input.model.chat_press.is_some()
            || self.input.pointer.flags & UI_TRANSCRIPT_DRAG != 0
        {
            return self.chat_mouse(msg, x, y);
        }
        if self.input.model.menu_back_press.target() > 0.
            || self.input.pointer.pressed_menu_row.is_some()
        {
            return self.menu_mouse(msg, (x, y), now);
        }
        if self.input.pointer.pressed_row.is_some() {
            return self.result_mouse(msg, (x, y), now);
        }
        if y < 65. || self.input.pointer.drag.is_some() {
            return self.input_mouse(msg, (x, y));
        }
        if self.input.model.ai {
            self.chat_mouse(msg, x, y)
        } else if self.input.model.menu_open() {
            self.menu_mouse(msg, (x, y), now)
        } else {
            self.result_mouse(msg, (x, y), now)
        }
    }

    pub(super) fn dispatch_mouse(
        &mut self,
        pointer: &MSG,
        (x, y): (f64, f64),
        now: f64,
    ) -> Result<()> {
        if self.input.model.context_menu.is_some() {
            return self.context_mouse(pointer.message, x, y);
        }
        if self.input.model.provider_menu.is_some() {
            return self.provider_mouse(pointer.message, x, y);
        }
        if self
            .pointer_input()
            .handle_drag_mouse(pointer.message, (x, y), now)?
        {
            return Ok(());
        }
        self.pointer_input().update_cursor(x, y);
        self.route_body_mouse(pointer, (x, y), now)
    }

    pub(super) fn mouse(&mut self, msg: &MSG) -> Result<bool> {
        let now = super::elapsed_ms(self.input.epoch);
        let Some(view) = &self.input.frame.surface else {
            return Ok(false);
        };
        let x = f64::from(msg.pt.x - self.input.frame.origin.x) / view.scale - 124.;
        let y = f64::from(msg.pt.y - self.input.frame.origin.y) / view.scale - 16.;
        let pointer = self
            .input
            .model
            .normalize_mouse_event(msg, (x, y), view.renderer.limit);
        if pointer.message == WM_MOUSEWHEEL
            && self.input.model.context_menu.is_none()
            && self.input.model.provider_menu.is_none()
        {
            return self.pointer_input().wheel(&pointer, now);
        }
        if pointer.message == WM_MOUSEMOVE {
            let before = self.input.model.hover_snapshot();
            self.dispatch_mouse(&pointer, (x, y), now)?;
            return Ok(self.input.pointer.drag.is_some()
                || self.input.model.chat_press.is_some()
                || self.input.model.menu_back_press.target() > 0.
                || self
                    .input
                    .model
                    .context_menu
                    .as_ref()
                    .is_some_and(|m| m.pressed.is_some())
                || self
                    .input
                    .model
                    .provider_menu
                    .as_ref()
                    .is_some_and(|m| m.pressed.is_some())
                || self.input.model.hover_snapshot() != before);
        }
        self.dispatch_mouse(&pointer, (x, y), now)?;
        Ok(true)
    }
}
