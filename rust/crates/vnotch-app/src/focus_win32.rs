use super::{
    BLUR, Frame, MSG, MainView, NotchView, PageButton, Preview, Renderer, Result, TIMER_BUTTONS,
    WM_KEYDOWN, WM_LBUTTONDOWN, desktop_layer, keyboard_win32, release_pointer,
    resolve_usage_keyboard_button, timer_button_count, update_win32, volume_key_action,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FocusItem {
    NavTab(NotchView),
    Update,
    Control(usize),
    PageAction(NotchView, usize),
    Completion(u8),
}

impl FocusItem {
    pub(super) fn active(self, view: &MainView) -> bool {
        match self {
            FocusItem::Completion(_) => view.completing() && !view.completion_actions.exiting(),
            FocusItem::PageAction(page, _) => view.target() == page,
            _ => view.target() != NotchView::Compact,
        }
    }

    fn next(items: &[Self], current: Option<Self>, reverse: bool) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let next = match current.and_then(|cur| items.iter().position(|&item| item == cur)) {
            Some(idx) if reverse => items[(idx + items.len() - 1) % items.len()],
            Some(idx) => items[(idx + 1) % items.len()],
            None if reverse => items[items.len() - 1],
            None => items[0],
        };
        Some(next)
    }
}

struct FocusLayout<'a> {
    view: &'a MainView,
    renderer: &'a Renderer,
    updates: &'a update_win32::Session,
    text_input_active: bool,
}

impl<'a> FocusLayout<'a> {
    fn new(
        view: &'a MainView,
        renderer: &'a Renderer,
        updates: &'a update_win32::Session,
        clipboard_active: bool,
    ) -> Self {
        let text_input_active = view.notes.editing()
            || view.timer.input().is_some()
            || (clipboard_active
                && (view.tray.search || !matches!(view.tray.overlay, crate::tray::Overlay::None)));
        Self {
            view,
            renderer,
            updates,
            text_input_active,
        }
    }

    fn focus_items(&self, frame: &Frame) -> Vec<FocusItem> {
        if self.view.completion_ready(frame.now) {
            return vec![FocusItem::Completion(0), FocusItem::Completion(1)];
        }
        if frame.page == NotchView::Compact {
            return Vec::new();
        }
        let mut items: Vec<FocusItem> = self
            .view
            .navigation
            .visible_pages()
            .into_iter()
            .map(FocusItem::NavTab)
            .collect();
        if frame.update.is_some() && self.updates.badge_enabled(self.view.update.as_ref()) {
            items.push(FocusItem::Update);
        }
        for id in 0..5 {
            if crate::control_center::Controls::slot_center(&self.view.settings, frame, id)
                .is_some()
            {
                items.push(FocusItem::Control(id));
            }
        }
        let count = self.page_action_count(frame);
        items.extend((0..count).map(|index| FocusItem::PageAction(frame.page, index)));
        items
    }

    fn page_action_count(&self, frame: &Frame) -> usize {
        match frame.page {
            NotchView::Media => 3,
            NotchView::Camera => 1,
            NotchView::Timer => timer_button_count(self.view.timer.state().is_running),
            NotchView::AiUsage => self.renderer.usage_buttons().len(),
            NotchView::Notes => self
                .renderer
                .notes_page()
                .map_or(0, |page| page.buttons.len()),
            _ => 0,
        }
    }

    fn focus_ring_for(
        &self,
        item: FocusItem,
        frame: &Frame,
        now: f64,
    ) -> Option<crate::motion::FocusRing> {
        let left = (f64::from(crate::render::WIDTH) - frame.width) * 0.5;
        let rect = match item {
            FocusItem::NavTab(page) => {
                let (cx, cy) = self.view.navigation.tab_center(page, now)?;
                ([left + cx - 13.0, cy + frame.nav_y - 13.0, 26.0, 26.0], 8.0)
            }
            FocusItem::Update => {
                if !self.updates.badge_enabled(self.view.update.as_ref()) {
                    return None;
                }
                let pose = frame.update?;
                ([left + pose.x - 13.0, pose.y - 13.0, 26.0, 26.0], 8.0)
            }
            FocusItem::Control(id) => {
                let (cx, cy) =
                    crate::control_center::Controls::slot_center(&self.view.settings, frame, id)?;
                let hw = crate::control_center::width(id) * 0.5;
                ([left + cx - hw, cy - 13.0, hw * 2.0, 26.0], 8.0)
            }
            FocusItem::PageAction(page, slot) => {
                if page != frame.page || self.view.running() || self.text_input_active {
                    return None;
                }
                return self.page_action_ring(slot, frame);
            }
            FocusItem::Completion(slot) => return self.completion_ring(slot, frame, now),
        };
        Some(crate::motion::FocusRing {
            rect: rect.0,
            radius: rect.1,
        })
    }

    fn completion_ring(
        &self,
        slot: u8,
        frame: &Frame,
        now: f64,
    ) -> Option<crate::motion::FocusRing> {
        if !self.view.completion_ready(now) {
            return None;
        }
        let left = (f64::from(crate::render::WIDTH) - frame.width) * 0.5;
        let offset = if slot == 0 { 48.0 } else { 22.0 };
        Some(crate::motion::FocusRing {
            rect: [
                left + frame.width - offset - 12.0,
                frame.height / 2.0 - 12.0,
                24.0,
                24.0,
            ],
            radius: 12.0,
        })
    }

    fn page_action_ring(&self, slot: usize, frame: &Frame) -> Option<crate::motion::FocusRing> {
        let center = f64::from(crate::render::WIDTH) * 0.5;
        let (rect, radius) = match frame.page {
            NotchView::Media => {
                let start = (f64::from(crate::render::WIDTH) - frame.expanded_width()) * 0.5
                    + crate::media::TRACK_LEFT;
                let dx = [16.0, 89.5, 163.0].get(slot).copied()?;
                let y = frame.content_y + if self.view.island { 3.5 } else { 0.0 } + 118.265;
                ([start + dx - 14.0, y - 14.0, 28.0, 28.0], 9.0)
            }
            NotchView::Camera if slot == 0 => (
                [center - 244.0, 36.0, 488.0, (frame.height - 52.0).max(20.0)],
                14.0,
            ),
            NotchView::Timer if slot < timer_button_count(self.view.timer.state().is_running) => {
                let (_, mut rect, radius) = TIMER_BUTTONS[slot];
                rect[0] += center - 300.0;
                (rect, radius)
            }
            NotchView::Notes => {
                let (mut rect, _) = *self.renderer.notes_page()?.buttons.get(slot)?;
                rect[0] += center - crate::notes_view::SIZE.0 * 0.5;
                (rect, 9.0)
            }
            NotchView::AiUsage => {
                let (mut rect, _) = *self.renderer.usage_buttons().get(slot)?;
                rect[0] += center - 240.0;
                (rect, 7.0)
            }
            _ => return None,
        };
        Some(crate::motion::FocusRing { rect, radius })
    }
}

pub(super) struct PageKeyboard<'a> {
    pub(super) hwnd: super::HWND,
    pub(super) view: &'a mut MainView,
    pub(super) renderer: &'a mut Renderer,
    pub(super) page_input: &'a mut super::PageInput,
    updates: &'a update_win32::Session,
    clipboard_active: bool,
}

impl PageKeyboard<'_> {
    pub(super) fn step_keyboard_focus(&mut self, reverse: bool, now: f64) -> bool {
        let frame = self.view.frame(now);
        let items = FocusLayout::new(
            self.view,
            self.renderer,
            self.updates,
            self.clipboard_active,
        )
        .focus_items(&frame);
        let Some(next) = FocusItem::next(&items, self.page_input.keyboard_focus, reverse) else {
            return false;
        };
        self.page_input.keyboard_focus = Some(next);
        true
    }
}

impl Preview {
    pub(super) fn page_keyboard(&mut self) -> PageKeyboard<'_> {
        PageKeyboard {
            hwnd: self.hwnd,
            view: &mut self.view,
            renderer: &mut self.surface.renderer,
            page_input: &mut self.page_input,
            updates: &self.updates,
            clipboard_active: self.clipboard.active,
        }
    }

    fn focus_layout(&self) -> FocusLayout<'_> {
        FocusLayout::new(
            &self.view,
            &self.surface.renderer,
            &self.updates,
            self.clipboard.active,
        )
    }

    fn close_open_menus(&mut self, now: f64) -> bool {
        if self.panels.system_menu_open() {
            self.dismiss_system_menu(now);
            return true;
        }
        let Some(menu) = self.active_status_menu() else {
            return false;
        };
        menu.escape(&mut self.status_menus(), now);
        true
    }

    fn try_dismiss_with_escape(&mut self, now: f64) -> bool {
        if self.view.navigation.cancel_drag(now) || self.view.controls.cancel_drag(now) {
            release_pointer(self.hwnd, true);
            return true;
        }
        if self.view.timer.input().is_some() {
            self.view
                .timer
                .character_at('\u{1b}', (now, 0), self.reduced_motion);
            return true;
        }
        self.page_input.keyboard_focus = None;
        self.panels.tooltip.hide();
        self.hover.cancel();
        self.thumb_hover.cancel(&mut self.view, now);
        if self.clipboard.active && self.tray_session().try_tray_escape(now) {
            return true;
        }
        if self.close_open_menus(now) {
            return true;
        }
        if !self.panels.inspector_locked() && self.view.target() != NotchView::Compact {
            self.view.timer.cancel();
            self.view.navigate(NotchView::Compact, now);
            return true;
        }
        false
    }

    fn activate_page_action(&mut self, slot: usize, (now, ticks): (f64, i64)) -> Result<bool> {
        match self.view.target() {
            NotchView::Media => return Ok(self.media_input().activate_slot(slot, now)),
            NotchView::Camera if slot == 0 => self.activate_page_button(PageButton::Camera, now)?,
            NotchView::Notes => return Ok(self.page_keyboard().activate_note_slot(slot, now)),
            NotchView::Timer if slot < timer_button_count(self.view.timer.state().is_running) => {
                let control = TIMER_BUTTONS[slot].0;
                self.view
                    .timer
                    .press_at(control, (now, ticks), self.reduced_motion)?;
                self.view.timer.release_at(now);
                self.play_cue(vnotch_core::audio::InteractionCue::Click);
            }
            NotchView::AiUsage => {
                let Some(button) = resolve_usage_keyboard_button(&self.surface.renderer, slot)
                else {
                    return Ok(false);
                };
                self.activate_page_button(button, now)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn activate_keyboard_focus(&mut self, item: FocusItem, time: (f64, i64)) -> Result<bool> {
        let now = time.0;
        let frame = self.view.frame(now);
        if !self.focus_layout().focus_items(&frame).contains(&item) {
            return Ok(self.page_keyboard().step_keyboard_focus(false, now));
        }
        match item {
            FocusItem::NavTab(page) => {
                if page != self.view.target() {
                    self.play_cue(vnotch_core::audio::InteractionCue::Navigate);
                    self.view.timer.cancel();
                    self.view.navigate_tab(page, now);
                    self.z_order()
                        .promote_for_interaction(desktop_layer::millis_i64(now));
                }
                Ok(true)
            }
            FocusItem::Update => {
                self.update_host().activate_update_badge(now)?;
                Ok(true)
            }
            FocusItem::Control(id) => {
                self.view
                    .controls
                    .trigger_press(id, now, self.reduced_motion);
                self.activate_control(id, now)
            }
            FocusItem::PageAction(_, slot) => self.activate_page_action(slot, time),
            FocusItem::Completion(slot) => {
                self.view.activate_completion(slot, time)?;
                Ok(true)
            }
        }
    }

    fn handle_focus_key(
        &mut self,
        focus: FocusItem,
        msg: &MSG,
        time: (f64, i64),
    ) -> Result<Option<bool>> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
        };
        let now = time.0;
        match u16::try_from(msg.wParam).ok() {
            Some(VK_ESCAPE) => Ok(Some(self.try_dismiss_with_escape(now))),
            Some(VK_TAB) => Ok(Some(
                self.page_keyboard()
                    .step_keyboard_focus(keyboard_win32::modifiers().shift, now),
            )),
            Some(VK_LEFT | VK_RIGHT) => {
                let reverse = msg.wParam == usize::from(VK_LEFT);
                if let FocusItem::NavTab(page) = focus {
                    let next = self.view.navigation.next_tab(page, reverse);
                    self.page_input.keyboard_focus = Some(FocusItem::NavTab(next));
                    return Ok(Some(true));
                }
                Ok(Some(self.page_keyboard().step_keyboard_focus(reverse, now)))
            }
            Some(VK_RETURN | VK_SPACE) if msg.lParam & (1 << 30) != 0 => Ok(Some(false)),
            Some(VK_RETURN | VK_SPACE) => self.activate_keyboard_focus(focus, time).map(Some),
            _ => Ok(None),
        }
    }

    pub(super) fn extended_keyboard_navigation(
        &mut self,
        msg: &MSG,
        time: (f64, i64),
    ) -> Result<Option<bool>> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
        // SAFETY: Ignore a deferred blur after focus has returned to the same window.
        if msg.message == BLUR && unsafe { GetFocus() } == self.hwnd {
            return Ok(Some(false));
        }
        if msg.message == BLUR || msg.message == WM_LBUTTONDOWN {
            self.page_input.keyboard_focus = None;
            return Ok(None);
        }
        let Some(focus) = self.page_input.keyboard_focus else {
            return Ok(None);
        };
        if msg.message != WM_KEYDOWN || self.view.running() || self.focus_layout().text_input_active
        {
            return Ok(None);
        }
        self.handle_focus_key(focus, msg, time)
    }

    pub(super) fn accessibility_key(&mut self, msg: &MSG, now: f64, ticks: i64) -> Option<bool> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_SPACE, VK_TAB};
        if msg.message != WM_KEYDOWN || self.view.running() {
            return None;
        }
        let vk = u16::try_from(msg.wParam).ok()?;
        if vk == VK_ESCAPE {
            return self.try_dismiss_with_escape(now).then_some(true);
        }
        if self.view.timer.input().is_some() {
            return self.timer_focus_key(vk, now, ticks);
        }
        if self.focus_layout().text_input_active {
            return None;
        }
        if vk == VK_TAB
            && (self.view.target() != NotchView::Compact || self.view.completion_ready(now))
        {
            return Some(
                self.page_keyboard()
                    .step_keyboard_focus(keyboard_win32::modifiers().shift, now),
            );
        }
        if vk == VK_SPACE && self.view.target() == NotchView::Media {
            return Some(msg.lParam & (1 << 30) == 0 && self.media_input().activate_slot(1, now));
        }
        let rtl =
            vnotch_core::i18n::is_rtl_culture(&self.surface.renderer.locale.current_culture());
        self.volume_controls()
            .apply_volume_key(volume_key_action(vk, rtl)?, now, ticks)
    }

    fn timer_focus_key(&mut self, vk: u16, now: f64, ticks: i64) -> Option<bool> {
        match self.timer_input().key(vk, (now, ticks))? {
            super::timer_win32::KeyResult::Handled => Some(true),
            super::timer_win32::KeyResult::Tab(reverse) => {
                self.page_input.keyboard_focus = Some(FocusItem::PageAction(NotchView::Timer, 2));
                Some(self.page_keyboard().step_keyboard_focus(reverse, now))
            }
        }
    }
    pub(super) fn keyboard_ring(
        &self,
        item: FocusItem,
        frame: &Frame,
        now: f64,
    ) -> Option<crate::motion::FocusRing> {
        self.focus_layout().focus_ring_for(item, frame, now)
    }
}
