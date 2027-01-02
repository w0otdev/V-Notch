use super::super::{RELEASE, Result, WindowInput};
use super::DialogMouse;
use super::Interaction;
use super::PointerInput;
use super::{CursorKind, Dialog, Effect, SETTINGS_CURSOR, bounds, cursor_resource};
use crate::changelog::Hit as HistoryHit;
use crate::settings_editor::{Action, List, Section};
use std::ptr;
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    LoadCursorW, MSG, SetCursor, WM_CONTEXTMENU, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL,
};

#[derive(Default)]
pub(super) struct ClickStreak {
    pub(super) count: u8,
    at: Option<std::time::Instant>,
    pos: (f64, f64),
}

impl ClickStreak {
    pub(super) fn register(&mut self, pos: (f64, f64), dblclk: bool) -> u8 {
        let now = std::time::Instant::now();
        let near = self.at.is_some_and(|t| t.elapsed().as_millis() <= 500)
            && (pos.0 - self.pos.0).hypot(pos.1 - self.pos.1) <= 4.0;
        self.count = if near {
            (self.count % 3) + 1
        } else if dblclk {
            2
        } else {
            1
        };
        self.at = Some(now);
        self.pos = pos;
        self.count
    }
}

#[derive(Default)]
pub(super) struct PointerState {
    pub(super) popup_drag: Option<(f64, f64, f64)>,
    pub(super) selecting_query: bool,
    selecting_entry: Option<crate::canvas::Rect>,
    pub(super) click_streak: ClickStreak,
    pub(super) pressed: Option<crate::canvas::Rect>,
    pub(super) pressed_history: Option<HistoryHit>,
    hovered_update: Option<usize>,
    pub(super) priority_drag: Option<(List, usize)>,
}

impl PointerInput<'_> {
    pub(super) fn control_input(&mut self, msg: &MSG) -> Result<bool> {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK;
        let renderer = &mut self.surface.renderer;
        let point = match msg.message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                let pos = super::super::unpack(msg.lParam.cast_unsigned());
                let dip = |v: i32| f64::from(v) / self.surface.scale;
                Some((dip(pos.x), dip(pos.y)))
            }
            RELEASE if self.pointer.pressed.is_none() => {
                let control = renderer.cancel_control_press();
                let history = renderer.history_pointer(None, None);
                return Ok(control || history);
            }
            WM_MOUSEWHEEL => {
                let pos = super::super::unpack(msg.lParam.cast_unsigned());
                let rect = bounds(self.hwnd)?;
                Some((
                    f64::from(pos.x - rect.left) / self.surface.scale,
                    f64::from(pos.y - rect.top) / self.surface.scale,
                ))
            }
            super::super::WM_MOUSELEAVE => None,
            _ => return Ok(false),
        };
        let point = point.filter(|_| self.editor.input.dropdown.is_none());
        let track_leave = point.is_some() && !renderer.tracking_pointer();
        let controls = renderer.control_input(point, self.pointer.pressed);
        let local = point.and_then(|p| renderer.entrance_point(p));
        let thumb = renderer.set_main_thumb_state(local, self.editor.input.scroll_drag.is_some());
        let history = renderer.history_pointer(local, self.pointer.pressed_history.as_ref());
        let changed = controls || thumb || history;
        if track_leave {
            WindowInput::track_window_leave(self.hwnd)?;
        }
        Ok(changed)
    }

    pub(super) fn update_icon_input(&mut self, msg: &MSG) -> Result<bool> {
        let renderer = &self.surface.renderer;
        let over_icons = self.editor.section == Section::Updates
            && !self.editor.searching()
            && !renderer.history_open()
            && self.editor.input.dropdown.is_none();
        if !over_icons || matches!(msg.message, super::super::WM_MOUSELEAVE | WM_MOUSEWHEEL) {
            self.pointer.hovered_update = None;
        } else if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP) {
            let pos = super::super::unpack(msg.lParam.cast_unsigned());
            let dip = |v: i32| f64::from(v) / self.surface.scale;
            let hover = renderer
                .entrance_point((dip(pos.x), dip(pos.y)))
                .and_then(|p| renderer.hit(p))
                .and_then(|(_, a)| a.update_icon());
            if hover.is_some() && self.pointer.hovered_update.is_none() {
                WindowInput::track_window_leave(self.hwnd)?;
            }
            self.pointer.hovered_update = hover;
        }
        let icon_at = |r| renderer.focus_hit(r).and_then(Action::update_icon);
        let pressed = self.pointer.pressed.and_then(icon_at);
        let focused = self.editor.input.keyboard_focus.and_then(icon_at);
        let mut changed = false;
        for (index, icon) in self.editor.update_icons.iter_mut().enumerate() {
            let hovered = self.pointer.hovered_update == Some(index);
            changed |= icon.target(
                (
                    over_icons && (hovered || focused == Some(index)),
                    hovered && pressed == Some(index),
                ),
                renderer.reduced_motion,
            );
        }
        Ok(changed)
    }

    pub(super) fn nav_input(&mut self, msg: &MSG, view: &super::super::MainView) -> Result<()> {
        let hovered = if self.editor.searching()
            || self.editor.input.dropdown.is_some()
            || msg.message == super::super::WM_MOUSELEAVE
        {
            None
        } else if msg.message == WM_MOUSEMOVE {
            let point = super::super::unpack(msg.lParam.cast_unsigned());
            let dip = |v: i32| f64::from(v) / self.surface.scale;
            let renderer = &self.surface.renderer;
            renderer
                .entrance_point((dip(point.x), dip(point.y)))
                .and_then(|p| renderer.navigation.row_at(p))
        } else {
            self.surface.renderer.navigation.hovered()
        };
        if hovered == self.surface.renderer.navigation.hovered() {
            return Ok(());
        }
        let reduced = super::super::reduce_motion(view);
        self.surface.renderer.reduced_motion = reduced;
        if self.surface.renderer.navigation.hover(hovered, reduced) {
            if hovered.is_some() {
                WindowInput::track_window_leave(self.hwnd)?;
            }
            if reduced && !self.surface.renderer.entering() {
                self.surface.present_navigation(self.hwnd, self.editor)?;
            }
        }
        Ok(())
    }

    pub(super) fn dropdown_pointer(&mut self, point: (f64, f64), inside: bool) -> Result<Effect> {
        let dragging = self.pointer.popup_drag.is_some();
        let thumb_changed = self
            .surface
            .renderer
            .dropdown_thumb_state(inside.then_some(point), dragging);
        let Some(popup) = &mut self.editor.input.dropdown else {
            return Ok(Effect::None);
        };
        if let Some((start, offset, ratio)) = self.pointer.popup_drag {
            if inside {
                popup.scroll_to(offset + (point.1 - start) * ratio);
                return Ok(Effect::Dropdown);
            }
            return Ok(if thumb_changed {
                Effect::Dropdown
            } else {
                Effect::None
            });
        }
        let hover = match self.surface.renderer.hit(point) {
            Some((_, Action::Select(_, index))) if inside => Some(index),
            _ => None,
        };
        if !popup.hover(hover) && !thumb_changed {
            return Ok(Effect::None);
        }
        if hover.is_some() || thumb_changed {
            WindowInput::track_window_leave(self.hwnd)?;
        }
        Ok(Effect::Dropdown)
    }

    pub(super) fn end_capture(&mut self, msg: &MSG) -> bool {
        // SAFETY: Ignore capture changes posted before a subsequent drag.
        unsafe {
            if GetCapture() == self.hwnd {
                if msg.message == RELEASE {
                    return false;
                }
                ReleaseCapture();
            }
        }
        if self.editor.input.drag.take().is_some() && msg.message == WM_LBUTTONUP {
            crate::sounds::play(
                &self.editor.data,
                vnotch_core::audio::InteractionCue::Slider,
            );
        }
        self.editor.input.scroll_drag = None;
        self.pointer.popup_drag = None;
        self.surface.renderer.history_scrollbar_release();
        let selecting_entry = self.pointer.selecting_entry.take().is_some();
        let selecting_query = std::mem::take(&mut self.pointer.selecting_query);
        !selecting_entry && !selecting_query
    }

    pub(super) fn release_priority_drag(&mut self, msg: &MSG, point: (f64, f64)) -> Option<Effect> {
        let (list, source) = self.pointer.priority_drag.take()?;
        if self.editor.dragging_priority(None) {
            let changed = self
                .editor
                .finish_priority_drag(msg.message != WM_LBUTTONUP);
            return Some(if changed {
                Effect::Preview
            } else {
                Effect::Paint
            });
        }
        self.editor.priority_drag = None;
        if msg.message == WM_LBUTTONUP
            && let Some((_, Action::Priority(destination, target))) =
                self.surface.renderer.hit(point)
            && list == destination
            && source != target
        {
            self.editor.edit(
                Action::Move {
                    list,
                    source,
                    target,
                },
                0.0,
            );
            return Some(Effect::Preview);
        }
        None
    }

    pub(super) fn cursor_at(&self, point: (f64, f64)) -> CursorKind {
        if self.editor.dragging_priority(None) || self.pointer.priority_drag.is_some() {
            return CursorKind::SizeNs;
        }
        let r = &self.surface.renderer;
        if r.history_open() && (r.history_dragging_scrollbar() || r.history_contains(point)) {
            return if r.history_dragging_scrollbar()
                || r.history_over_scrollbar(point)
                || r.history_hit(point).is_some()
            {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        if self.editor.input.dropdown.is_some() {
            return if r.hit(point).is_some() || r.dropdown_scrollbar(point).is_some() {
                CursorKind::Hand
            } else {
                CursorKind::Arrow
            };
        }
        match r.hit(point) {
            Some((_, Action::Priority(..))) => CursorKind::SizeNs,
            Some((_, Action::Search | Action::Input(_) | Action::Number(_) | Action::Focus(_))) => {
                CursorKind::IBeam
            }
            Some((_, Action::PromptBackground)) | None => CursorKind::Arrow,
            Some(_) => CursorKind::Hand,
        }
    }

    pub(super) fn discord_tooltip(&self, point: (f64, f64)) -> Option<(u32, String, POINT)> {
        let (rect, text) = self.surface.renderer.sidebar_discord_tooltip(point)?;
        let width = f64::from(self.surface.renderer.image.width()) / self.surface.scale;
        let cx = rect[0] + rect[2] * 0.5;
        let x = if self.surface.renderer.rtl {
            width - cx
        } else {
            cx
        };
        let mut pt = POINT {
            x: vnotch_core::platform::round_to_i32_ties_even(x * self.surface.scale),
            y: vnotch_core::platform::round_to_i32_ties_even(
                (rect[1] + rect[3]) * self.surface.scale,
            ),
        };
        // SAFETY: ClientToScreen translates this live UI-thread dialog point in place.
        unsafe {
            if ClientToScreen(self.hwnd, &raw mut pt) == 0 {
                return None;
            }
        }
        Some((100, text, pt))
    }

    pub(super) fn update_cursor(&self, point: Option<(f64, f64)>) {
        let next = point.map_or(CursorKind::Arrow, |pt| self.cursor_at(pt));
        if SETTINGS_CURSOR.replace(next) != next && !self.probe {
            // SAFETY: Updates cursor immediately on the owning UI thread.
            unsafe {
                SetCursor(LoadCursorW(ptr::null_mut(), cursor_resource(next)));
            }
        }
    }

    pub(super) fn cancel_active_drag(&mut self) -> Option<Effect> {
        let priority = self.pointer.priority_drag.take().is_some();
        let slider = self.editor.input.drag.take().is_some();
        let scroll = self.editor.input.scroll_drag.take().is_some();
        let popup = self.pointer.popup_drag.take().is_some();
        let history_scroll = self.surface.renderer.history_scrollbar_release();
        let text_drag = self.pointer.selecting_entry.take().is_some()
            | std::mem::take(&mut self.pointer.selecting_query);
        if !priority && !slider && !scroll && !popup && !history_scroll && !text_drag {
            return None;
        }
        // SAFETY: Only release mouse capture if owned by this dialog HWND.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
        if slider {
            self.surface.renderer.release_slider_drag();
        }
        if popup {
            self.surface.renderer.dropdown_thumb_state(None, false);
        }
        if scroll {
            self.surface.renderer.set_main_thumb_state(None, false);
        }
        Some(if priority && self.editor.finish_priority_drag(true) {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    pub(super) fn handle_dropdown_wheel(
        &mut self,
        msg: &MSG,
        scale: f64,
        wheel: i16,
    ) -> Result<Effect> {
        let Some(popup) = &mut self.editor.input.dropdown else {
            return Ok(Effect::None);
        };
        let rect = bounds(self.hwnd)?;
        let pos = super::super::unpack(msg.lParam.cast_unsigned());
        let local = (
            f64::from(pos.x - rect.left) / scale,
            f64::from(pos.y - rect.top) / scale,
        );
        let renderer = &self.surface.renderer;
        if !renderer
            .entrance_point(local)
            .is_some_and(|p| renderer.dropdown_contains(p))
        {
            return Ok(Effect::None);
        }
        popup.wheel(wheel);
        Ok(Effect::Dropdown)
    }

    pub(super) fn handle_wheel(&mut self, msg: &MSG, scale: f64) -> Result<Effect> {
        let raw = crate::window::coalesce_wheel_delta(self.hwnd, msg);
        if raw == 0 {
            return Ok(Effect::None);
        }
        let wheel = i16::try_from(raw.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap_or(0);
        if self.editor.input.dropdown.is_some() {
            return self.handle_dropdown_wheel(msg, scale, wheel);
        }
        self.editor.input.keyboard_focus = None;
        self.keyboard.priority_focus = None;
        if self.surface.renderer.history_open() {
            let rect = bounds(self.hwnd)?;
            let local = (
                f64::from(msg.pt.x - rect.left) / scale,
                f64::from(msg.pt.y - rect.top) / scale,
            );
            let renderer = &mut self.surface.renderer;
            let changed = renderer
                .entrance_point(local)
                .is_some_and(|p| renderer.history_scroll(p, wheel));
            let smooth = !renderer.reduced_motion && renderer.history_scrolling();
            return Ok(if changed && !smooth {
                Effect::Paint
            } else {
                Effect::None
            });
        }
        self.editor.wheel(wheel, self.surface.renderer.max_scroll);
        Ok(Effect::None)
    }
}

impl DialogMouse<'_> {
    pub(super) fn press(
        &mut self,
        (point, dblclk): ((f64, f64), bool),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        self.input.ui.keyboard.history_focus = false;
        if let Some(key) = self
            .input
            .ui
            .surface
            .renderer
            .setting_badge_at(self.input.editor, point)
        {
            self.input.dismiss_setting_badge(store, key);
        }
        if let Some(effect) = self.press_history(point) {
            return Ok(effect);
        }
        if let Some(effect) = self.press_dropdown(point, store)? {
            return Ok(effect);
        }
        self.press_action(point, dblclk, store)
    }

    fn press_action(
        &mut self,
        point: (f64, f64),
        dblclk: bool,
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        if let Some((rect, action)) = self.input.ui.surface.renderer.hit(point)
            && !matches!(action, Action::Slider(_) | Action::ScrollThumb(_))
        {
            if let Some(field) = action.entry()
                && self.input.editor.input.dropdown.is_none()
            {
                return self
                    .input
                    .press_entry((point, dblclk), (rect, action, field));
            }
            if let Action::Priority(list, index) = action
                && self.input.editor.input.dropdown.is_none()
            {
                self.input.ui.pointer.priority_drag = Some((list, index));
                self.input.editor.edit(action, 0.0);
                self.input.editor.begin_priority_drag(list, index, point.1);
                if list == List::Lyrics {
                    self.input.editor.input.keyboard_focus = Some(rect);
                }
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.hwnd) };
                return Ok(Effect::Paint);
            }
            if matches!(
                action,
                Action::Swatch(..) | Action::Choose(..) | Action::Select(..)
            ) {
                self.input.editor.input.keyboard_focus = Some(rect);
                self.input.ui.surface.renderer.pointer_focus(rect);
            }
            self.input.ui.pointer.pressed = Some(rect);
            // SAFETY: The event runs on the UI thread that owns this live capture window.
            unsafe { SetCapture(self.input.hwnd) };
            Ok(Effect::None)
        } else {
            self.page().activate(point, store)
        }
    }

    fn press_dropdown(
        &mut self,
        point: (f64, f64),
        store: &crate::settings::Preferences,
    ) -> Result<Option<Effect>> {
        if let Some(popup) = &mut self.input.editor.input.dropdown {
            if let Some((ratio, page)) = self.input.ui.surface.renderer.dropdown_scrollbar(point) {
                if page == 0.0 {
                    self.input.ui.pointer.popup_drag = Some((point.1, popup.offset, ratio));
                    self.input
                        .ui
                        .surface
                        .renderer
                        .dropdown_thumb_state(Some(point), true);
                    // SAFETY: The event runs on the UI thread that owns this live capture window.
                    unsafe { SetCapture(self.input.hwnd) };
                } else {
                    popup.scroll_to(popup.offset + page);
                }
                return Ok(Some(Effect::Dropdown));
            }
            if self.input.ui.surface.renderer.dropdown_contains(point)
                && self.input.ui.surface.renderer.hit(point).is_none()
            {
                return Ok(Some(Effect::None));
            }
        } else if let Some((rect, action @ (Action::Dropdown(_) | Action::Record(_)))) =
            self.input.ui.surface.renderer.hit(point)
        {
            self.input.editor.input.keyboard_focus = Some(rect);
            if matches!(action, Action::Dropdown(_)) {
                self.input
                    .ui
                    .surface
                    .renderer
                    .set_dropdown_from_keyboard(false);
            }
            return self.page().activate(point, store).map(Some);
        }
        Ok(None)
    }

    fn press_history(&mut self, point: (f64, f64)) -> Option<Effect> {
        let prompt = matches!(
            self.input.ui.surface.renderer.hit(point),
            Some((
                _,
                Action::RestartLater
                    | Action::RestartNow
                    | Action::PromptBackground
                    | Action::Discord(_)
                    | Action::Announcement(_)
            ))
        );
        if !prompt
            && self.input.ui.surface.renderer.history_open()
            && self
                .input
                .ui
                .surface
                .renderer
                .history_scrollbar_press(point)
        {
            if self.input.ui.surface.renderer.history_dragging_scrollbar() {
                // SAFETY: The event runs on the UI thread that owns this live capture window.
                unsafe { SetCapture(self.input.hwnd) };
            }
            return Some(Effect::Paint);
        }
        if !prompt && let Some(hit) = self.input.ui.surface.renderer.history_hit(point) {
            self.input.ui.pointer.pressed_history = Some(hit);
            // SAFETY: The event runs on the UI thread that owns this live capture window.
            unsafe { SetCapture(self.input.hwnd) };
            return Some(Effect::None);
        }
        None
    }

    pub(super) fn release(
        &mut self,
        msg: &MSG,
        point: (f64, f64),
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        let popup_drag = self.input.ui.pointer.popup_drag.is_some();
        let drag = self.input.editor.input.drag;
        if !self.input.pointer_input().end_capture(msg) {
            return Ok(Effect::None);
        }
        if popup_drag {
            self.input
                .ui
                .surface
                .renderer
                .dropdown_thumb_state((msg.message == WM_LBUTTONUP).then_some(point), false);
            return Ok(Effect::Dropdown);
        }
        let slider_released = self.input.ui.surface.renderer.release_slider_drag();
        if msg.message == WM_LBUTTONUP
            && let Some((rect, slider)) = drag
            && self
                .input
                .editor
                .edit(Action::Slider(slider), (point.0 - rect[0]) / rect[2])
        {
            return Ok(Effect::Preview);
        }
        if let Some(hit) = self.input.ui.pointer.pressed_history.take() {
            return Ok(self.input.history().history_release(hit, msg, point));
        }
        if let Some(effect) = self.input.pointer_input().release_priority_drag(msg, point) {
            return Ok(effect);
        }
        if let Some(point) = self.released_control(msg, point) {
            return self.page().activate(point, store);
        }
        Ok(if slider_released {
            Effect::Paint
        } else {
            Effect::None
        })
    }

    fn released_control(&mut self, msg: &MSG, point: (f64, f64)) -> Option<(f64, f64)> {
        let rect = self.input.ui.pointer.pressed.take()?;
        if msg.message != WM_LBUTTONUP {
            return None;
        }
        let view = &self.input.ui.surface.renderer;
        let point = view.switch_release_point(rect, point)?;
        let (current, action) = view.hit(point)?;
        if crate::canvas::same_rect(rect, current) {
            return Some(point);
        }
        let same_group = match (view.focus_hit(rect), action) {
            (Some(Action::Choose(a, _)), Action::Choose(b, _)) => {
                std::ptr::fn_addr_eq(a, b) && rect[1] == current[1]
            }
            (Some(Action::Select(a, _)), Action::Select(b, _)) => {
                a == b && self.input.editor.input.dropdown.is_none()
            }
            _ => false,
        };
        if same_group {
            self.input.editor.input.keyboard_focus = Some(current);
            self.input.ui.surface.renderer.pointer_focus(current);
        }
        same_group.then_some(point)
    }

    pub(super) fn button_down(
        &mut self,
        point: (f64, f64),
        double: bool,
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        self.input
            .ui
            .keyboard
            .cancel_ime_composition(self.input.hwnd);
        self.input.ui.surface.renderer.clear_history_focus();
        if self.input.editor.input.dropdown.is_none() {
            self.input.editor.input.keyboard_focus = None;
        }
        self.input.ui.keyboard.priority_focus = None;
        if let Some((rect, Action::Search)) = self.input.ui.surface.renderer.hit(point) {
            self.input.editor.input.keyboard_focus = Some(rect);
            return self.press_search(point, double);
        }
        if self.finish_entry_on_press(point) {
            let changed = self.input.editor.finish_input();
            let effect = self.press((point, double), store)?;
            return Ok(match effect {
                Effect::None | Effect::Paint if changed => Effect::Preview,
                Effect::None => Effect::Paint,
                other => other,
            });
        }
        self.press_after_search(point, double, store)
    }

    fn press_search(&mut self, point: (f64, f64), double: bool) -> Result<Effect> {
        let position = self
            .input
            .ui
            .surface
            .renderer
            .search_position(self.input.editor, point.0)?;
        let was_search = self.input.editor.input.search;
        let changed = !was_search && self.input.editor.edit(Action::Search, 0.0);
        if !was_search {
            self.input.ui.pointer.click_streak = ClickStreak::default();
        }
        self.input.ui.keyboard.history_focus = false;
        let clicks = self.input.ui.pointer.click_streak.register(point, double);
        if was_search && self.select_query_clicks(clicks, position) {
            return Ok(Effect::Paint);
        }
        let extend = was_search && super::super::keyboard_win32::modifiers().shift;
        self.input.editor.place_query(position, extend);
        // SAFETY: The event runs on the UI thread that owns this live capture window.
        unsafe {
            SetCapture(self.input.hwnd);
        }
        self.input.ui.pointer.selecting_query = true;
        self.input.text().sync_caret_timer(true);
        Ok(if changed {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    fn press_after_search(
        &mut self,
        point: (f64, f64),
        double: bool,
        store: &crate::settings::Preferences,
    ) -> Result<Effect> {
        if self.input.editor.input.pending_query.is_some() {
            if matches!(
                self.input.ui.surface.renderer.hit(point),
                Some((_, Action::ClearSearch))
            ) {
                return self.input.text().clear_search();
            }
            if self.input.ui.surface.renderer.waiting_for_search() {
                return match self.input.ui.surface.renderer.hit(point) {
                    Some((_, Action::Page(_) | Action::Close | Action::Search)) => {
                        self.press((point, double), store)
                    }
                    _ => Ok(Effect::None),
                };
            }
            self.input.text().stop_search_timer();
            self.input
                .ui
                .surface
                .renderer
                .flush_search(self.input.editor)?;
            if self.input.editor.searching() {
                self.profile().load_presets(store)?;
            }
            self.painter().paint(false)?;
        }
        self.press((point, double), store)
    }

    fn finish_entry_on_press(&mut self, point: (f64, f64)) -> bool {
        if let Some(field) = self.input.editor.input.entry
            && self
                .input
                .ui
                .surface
                .renderer
                .hit(point)
                .and_then(|(_, action)| action.entry())
                != Some(field)
            && matches!(
                field,
                crate::settings_editor::Entry::UsageColor(_)
                    | crate::settings_editor::Entry::NotchColor(_)
                    | crate::settings_editor::Entry::Number(_)
            )
        {
            return true;
        }
        false
    }

    fn select_query_clicks(&mut self, clicks: u8, position: usize) -> bool {
        if clicks == 2 {
            self.input.editor.select_query_word(position);
            self.input.ui.pointer.selecting_query = false;
            self.input.text().sync_caret_timer(true);
            return true;
        }
        if clicks == 3 {
            self.input.editor.select_query_all();
            self.input.ui.pointer.selecting_query = false;
            self.input.text().sync_caret_timer(true);
            return true;
        }
        false
    }
}

impl Interaction<'_> {
    pub(super) fn press_entry(
        &mut self,
        (point, dblclk): ((f64, f64), bool),
        (rect, action, field): (crate::canvas::Rect, Action, crate::settings_editor::Entry),
    ) -> Result<Effect> {
        self.editor.input.keyboard_focus = Some(rect);
        let same_field = self.editor.input.entry == Some(field);
        let changed = !same_field && self.editor.edit(action, 0.0);
        if !same_field {
            self.ui.pointer.click_streak = ClickStreak::default();
            self.editor.place_entry(0, false);
        }
        let position =
            self.ui
                .surface
                .renderer
                .entry_position(self.editor, field, (rect, point.0))?;
        let clicks = self.ui.pointer.click_streak.register(point, dblclk);
        if same_field && self.select_entry_clicks(clicks, position) {
            return Ok(Effect::Paint);
        }
        let extend = same_field && super::super::keyboard_win32::modifiers().shift;
        self.editor.place_entry(position, extend);
        // SAFETY: This thread owns the dialog. Release ends the selection gesture.
        unsafe {
            SetCapture(self.hwnd);
        }
        self.ui.pointer.selecting_entry = Some(rect);
        self.text().sync_caret_timer(true);
        Ok(if changed {
            Effect::Preview
        } else {
            Effect::Paint
        })
    }

    fn select_entry_clicks(&mut self, clicks: u8, position: usize) -> bool {
        if clicks == 2 {
            self.editor.select_entry_word(position);
            self.ui.pointer.selecting_entry = None;
            self.text().sync_caret_timer(true);
            return true;
        }
        if clicks == 3 {
            self.editor.select_entry_all();
            self.ui.pointer.selecting_entry = None;
            self.text().sync_caret_timer(true);
            return true;
        }
        false
    }

    pub(super) fn context_event(&mut self, msg: &MSG, point: (f64, f64)) -> Result<Effect> {
        let [x0, x1, y0, y1, ..] = msg.lParam.to_le_bytes();
        let scale = self.ui.surface.scale;

        self.ui.keyboard.cancel_ime_composition(self.hwnd);
        if self.editor.input.dropdown.is_some() {
            return Ok(self.choice_key(VK_ESCAPE));
        }
        if msg.message == WM_CONTEXTMENU {
            return self.keyboard_context(scale);
        }
        let Some((rect, action)) = self.ui.surface.renderer.hit(point) else {
            return Ok(Effect::None);
        };
        let same_field = match action {
            Action::Search => self.editor.input.search,
            _ if action.entry().is_some() => self.editor.input.entry == action.entry(),
            _ => return Ok(Effect::None),
        };
        self.ui.surface.renderer.clear_history_focus();
        self.ui.pointer.click_streak = ClickStreak::default();
        self.editor.input.keyboard_focus = Some(rect);
        let changed = !same_field && self.editor.edit(action, 0.0);
        if !same_field {
            self.text().sync_caret_timer(true);
        }
        let local = (
            f64::from(i16::from_le_bytes([x0, x1])) / scale,
            f64::from(i16::from_le_bytes([y0, y1])) / scale,
        );
        let effect = self.text().show_text_context_menu(local)?;
        Ok(match effect {
            Effect::None | Effect::Paint if changed => Effect::Preview,
            Effect::None if !same_field => Effect::Paint,
            other => other,
        })
    }

    fn keyboard_context(&mut self, scale: f64) -> Result<Effect> {
        let Some(rect) = self
            .editor
            .input
            .keyboard_focus
            .or_else(|| self.ui.surface.renderer.active_text_rect(self.editor))
        else {
            return Ok(Effect::None);
        };
        let x = rect[0] + 12.0;
        let x = if self.ui.surface.renderer.rtl {
            f64::from(self.ui.surface.renderer.image.width()) / scale - x
        } else {
            x
        };
        self.text()
            .show_text_context_menu((x, rect[1] + rect[3] * 0.5))
    }

    pub(super) fn move_event(&mut self, msg: &MSG, point: (f64, f64)) -> Result<Effect> {
        match msg.message {
            WM_MOUSEMOVE if self.ui.surface.renderer.history_dragging_scrollbar() => {
                let moved = self.ui.surface.renderer.history_scrollbar_drag(point);
                Ok(if moved { Effect::Paint } else { Effect::None })
            }
            WM_MOUSEMOVE if self.ui.pointer.priority_drag.is_some() => {
                let (repaint, preview) = self.editor.update_priority_drag(point.1);
                Ok(if preview {
                    Effect::Preview
                } else if repaint {
                    Effect::Paint
                } else {
                    Effect::None
                })
            }
            WM_MOUSEMOVE
                if let (Some(rect), Some(field)) =
                    (self.ui.pointer.selecting_entry, self.editor.input.entry) =>
            {
                self.extend_entry(field, rect, point)
            }
            WM_MOUSEMOVE if self.ui.pointer.selecting_query => self.extend_query(point),
            _ => self.move_control(msg, point),
        }
    }

    fn move_control(&mut self, msg: &MSG, point: (f64, f64)) -> Result<Effect> {
        match msg.message {
            WM_MOUSEMOVE | super::super::WM_MOUSELEAVE if self.editor.input.dropdown.is_some() => {
                self.pointer_input()
                    .dropdown_pointer(point, msg.message == WM_MOUSEMOVE)
            }
            WM_MOUSEMOVE if self.editor.input.scroll_drag.is_some() => {
                self.editor
                    .drag_scroll(point.1, self.ui.surface.renderer.max_scroll);
                Ok(Effect::Paint)
            }
            WM_MOUSEMOVE => {
                if let Some((rect, slider)) = self.editor.input.drag {
                    let slider_moved = self
                        .ui
                        .surface
                        .renderer
                        .set_slider_drag(Some((slider, rect, point.0)));
                    if self
                        .editor
                        .edit(Action::Slider(slider), (point.0 - rect[0]) / rect[2])
                    {
                        return Ok(Effect::Preview);
                    }
                    if slider_moved {
                        return Ok(Effect::Paint);
                    }
                }
                Ok(Effect::None)
            }
            _ => Ok(Dialog::forward_message(msg)),
        }
    }

    fn extend_query(&mut self, point: (f64, f64)) -> Result<Effect> {
        let position = self
            .ui
            .surface
            .renderer
            .search_position(self.editor, point.0)?;
        if position == self.editor.query_caret() {
            return Ok(Effect::None);
        }
        self.editor.place_query(position, true);
        self.text().sync_caret_timer(true);
        Ok(Effect::Paint)
    }

    fn extend_entry(
        &mut self,
        field: crate::settings_editor::Entry,
        rect: crate::canvas::Rect,
        point: (f64, f64),
    ) -> Result<Effect> {
        let position =
            self.ui
                .surface
                .renderer
                .entry_position(self.editor, field, (rect, point.0))?;
        if position == self.editor.entry_caret() {
            return Ok(Effect::None);
        }
        self.editor.place_entry(position, true);
        self.text().sync_caret_timer(true);
        Ok(Effect::Paint)
    }
}
