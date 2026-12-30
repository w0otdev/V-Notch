use super::{
    CompactThumbHover, Control, HWND, MSG, MainView, NotchView, PageInput, Panels, Preview,
    RELEASE, Result, StatusSessions, Surface, THUMB_BLOCKED, THUMB_BUTTON_HELD, THUMB_GESTURE,
    THUMB_SUPPRESSED, WM_LBUTTONUP, WM_MOUSELEAVE, WM_MOUSEMOVE, WM_TIMER, WindowInput, gestures,
    outside_shell, placement, power_win32, scheduler, tray_win32,
};

struct HoverInput<'a> {
    hwnd: HWND,
    view: &'a mut MainView,
    surface: &'a Surface,
    hover: &'a mut HoverTimer,
    thumb_hover: &'a mut CompactThumbHover,
    panels: &'a Panels,
    gestures: &'a gestures::Gestures,
    placement: &'a placement::State,
    status: &'a StatusSessions,
    clipboard: &'a tray_win32::Session,
    page_input: &'a PageInput,
    starting: bool,
    needs_schedule: bool,
}

fn process<T>(host: &mut Preview, now: f64, action: impl FnOnce(&mut HoverInput<'_>) -> T) -> T {
    let mut input = HoverInput {
        hwnd: host.hwnd,
        view: &mut host.view,
        surface: &host.surface,
        hover: &mut host.hover,
        thumb_hover: &mut host.thumb_hover,
        panels: &host.panels,
        gestures: &host.gestures,
        placement: &host.placement,
        status: &host.status,
        clipboard: &host.clipboard,
        page_input: &host.page_input,
        starting: host.startup.active(),
        needs_schedule: false,
    };
    let result = action(&mut input);
    if input.needs_schedule {
        scheduler::schedule(host, now);
    }
    result
}

pub(super) fn event(host: &mut Preview, msg: &MSG, now: f64) -> Result<bool> {
    process(host, now, |input| input.hover_event(msg, now))
}

pub(super) fn poll(host: &mut Preview, now: f64) -> bool {
    process(host, now, |input| input.poll_compact_thumb_hover(now))
}

pub(super) fn after_gesture(host: &mut Preview, msg: &MSG, now: f64) {
    process(host, now, |input| {
        input.sync_thumb_hover_after_gesture(msg, now);
    });
}

pub(super) fn pointer(
    host: &mut Preview,
    (frame, point): (&super::Frame, Option<(f64, f64)>),
    wparam: usize,
    now: f64,
) -> bool {
    process(host, now, |input| {
        let flags = input.thumb_hover_flags(wparam);
        let changed = input
            .thumb_hover
            .on_pointer(input.view, (frame, point), (now, flags));
        input.needs_schedule = input.thumb_hover.pending(input.view);
        changed
    })
}

impl HoverInput<'_> {
    fn widget_hover(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let was_hovered = self.view.hovered;
        if msg.message == WM_MOUSEMOVE && !was_hovered {
            WindowInput::track_window_leave(self.hwnd)?;
            self.view.hovered = true;
        } else if msg.message == WM_MOUSELEAVE {
            self.view.hovered = false;
        }
        let allow_stretch = self.view.hovered && !self.suppress_hover() && !self.starting;
        let stretch = self.view.set_compact_hover(allow_stretch, now);
        Ok(stretch
            || (was_hovered != self.view.hovered
                && self.view.settings.idle_hover_only
                && self.view.target() == NotchView::Compact))
    }

    fn suppress_hover(&self) -> bool {
        self.panels.inspector_locked()
            || self.gestures.dragging_widget()
            || self.panels.settings_navigating()
            || self.panels.system_menu_open()
            || self.placement.dragging()
            || self.gestures.tracking()
            || self.gestures.pending_tap()
            || power_win32::StatusMenu::active(self.status, self.panels.power_menu.as_ref())
                .is_some()
            || self.clipboard.editing(self.view, self.page_input)
            || self.page_input.pressed_button.is_some()
            || self.view.timer.held != Control::None
            || self.view.playback.held.is_some()
            || self.view.mixer.dragging()
            || self.view.navigation.pressed()
            || self.view.controls.pressed()
    }

    fn hover_event(&mut self, msg: &MSG, now: f64) -> Result<bool> {
        let reveal = self.widget_hover(msg, now)?;
        if self.suppress_hover()
            || self.view.completing()
            || self.view.notification.is_some()
            || self.view.volume.active(now)
            || self.view.target() == NotchView::Secondary
            || self.panels.notch.in_spotlight()
        {
            self.hover.cancel();
            if !self.gestures.tracking() && !self.view.volume.active(now) {
                self.thumb_hover.cancel(self.view, now);
            }
            return Ok(reveal);
        }
        let compact = self.view.target() == NotchView::Compact;
        match msg.message {
            WM_MOUSEMOVE | WM_MOUSELEAVE => {
                if self.hover.update((msg.message, compact), now, self.view) {
                    self.needs_schedule = true;
                }
            }
            WM_TIMER if self.hover.should_toggle(compact, self.view, now) => {
                self.thumb_hover.cancel(self.view, now);
                self.view.toggle(now);
                return Ok(true);
            }
            _ => {}
        }
        Ok(reveal)
    }

    fn thumb_hover_flags(&self, wparam: usize) -> u8 {
        let mut flags = 0_u8;
        if self.starting || self.panels.notch.in_spotlight() {
            flags |= THUMB_BLOCKED;
        }
        if self.gestures.tracking() {
            flags |= THUMB_GESTURE;
        } else if self.suppress_hover() {
            flags |= THUMB_SUPPRESSED;
        }
        if wparam & 0x0013 != 0 {
            flags |= THUMB_BUTTON_HELD;
        }
        flags
    }

    fn poll_compact_thumb_hover(&mut self, now: f64) -> bool {
        if self.thumb_hover.enter_deadline().is_none()
            && !self.view.music.thumbnail_hovered()
            && self.view.music.hover_deadline().is_none()
        {
            return false;
        }
        let (frame, leave_due) = CompactThumbHover::prepare_timer(self.view, now);
        let cursor =
            self.surface
                .live_notch_cursor(self.placement.center, frame.width, self.view.island);
        let flags = self.thumb_hover_flags(0);
        let changed =
            self.thumb_hover
                .on_timer(self.view, (&frame, cursor), (now, leave_due, flags));
        if self.thumb_hover.pending(self.view) {
            self.needs_schedule = true;
        }
        changed
    }

    fn sync_thumb_hover_after_gesture(&mut self, msg: &MSG, now: f64) {
        if self.view.target() != NotchView::Compact {
            self.thumb_hover.cancel(self.view, now);
            return;
        }
        if !self.view.music.thumbnail_hovered()
            || !matches!(
                msg.message,
                WM_LBUTTONUP | RELEASE | windows_sys::Win32::UI::WindowsAndMessaging::WM_CANCELMODE
            )
        {
            return;
        }
        let frame = self.view.frame(now);
        let point = (msg.message == WM_LBUTTONUP)
            .then(|| {
                self.surface
                    .notch_point(msg.lParam, frame.width, self.view.island)
            })
            .or_else(|| {
                self.surface
                    .live_notch_cursor(self.placement.center, frame.width, self.view.island)
            });
        let flags = self.thumb_hover_flags(0);
        self.thumb_hover
            .on_pointer(self.view, (&frame, point), (now, flags));
        if self.view.music.hover_deadline().is_some() {
            self.needs_schedule = true;
        }
    }
}

#[derive(Default)]
pub(super) struct HoverTimer {
    due: Option<(bool, f64)>,
    grace_until: f64,
}

impl HoverTimer {
    pub(super) fn pending(&self) -> bool {
        self.due.is_some()
    }

    pub(super) fn expanded(&mut self, now: f64) {
        self.grace_until = now + 800.0;
    }

    pub(super) fn status_menu_closed(&mut self, view: &MainView, now: f64) {
        self.grace_until = status_grace(now, self.grace_until);
        if view.target() != NotchView::Compact
            && !view.settings.disable_mouse_leave_auto_close
            && outside_shell()
        {
            self.due = Some((
                false,
                collapse_due(now, self.grace_until, view.settings.hover_collapse_delay),
            ));
        }
    }

    pub(super) fn cancel(&mut self) {
        self.due = None;
    }

    pub(super) fn update(
        &mut self,
        (message, compact): (u32, bool),
        now: f64,
        view: &MainView,
    ) -> bool {
        let data = &view.settings;
        if message == WM_MOUSEMOVE {
            if !data.enable_hover_expand && data.disable_mouse_leave_auto_close {
                return false;
            }
            if compact && !view.running() && data.enable_hover_expand {
                self.due
                    .get_or_insert((true, now + f64::from(data.hover_expand_delay)));
            } else {
                self.due = None;
            }
        } else if message == WM_MOUSELEAVE {
            self.due = (!compact && !data.disable_mouse_leave_auto_close).then(|| {
                (
                    false,
                    collapse_due(now, self.grace_until, data.hover_collapse_delay),
                )
            });
        }
        true
    }

    pub(super) fn should_toggle(&mut self, compact: bool, view: &MainView, now: f64) -> bool {
        if !self.due.is_some_and(|(_, deadline)| now >= deadline) {
            return false;
        }
        let Some((open, _)) = take_ready_hover_due(&mut self.due, view.running()) else {
            return false;
        };
        let data = &view.settings;
        let enabled = if open {
            data.enable_hover_expand
        } else {
            !data.disable_mouse_leave_auto_close
        };
        enabled && open == compact && open != outside_shell()
    }
}

fn collapse_due(now: f64, grace_until: f64, delay_ms: i32) -> f64 {
    (now + f64::from(delay_ms)).max(grace_until + 50.0)
}

fn status_grace(now: f64, previous: f64) -> f64 {
    previous.max(now + 180.0)
}

fn take_ready_hover_due(due: &mut Option<(bool, f64)>, running: bool) -> Option<(bool, f64)> {
    (!running).then(|| due.take()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_grace_preserves_the_longer_configured_delay() {
        assert_eq!(collapse_due(500.0, 800.0, 100), 850.0);
        assert_eq!(collapse_due(500.0, 800.0, 600), 1100.0);
        assert_eq!(collapse_due(900.0, 800.0, 100), 1000.0);
    }

    #[test]
    fn closing_a_menu_preserves_a_longer_hover_grace() {
        assert_eq!(status_grace(50.0, 0.0), 230.0);
        assert_eq!(status_grace(50.0, 800.0), 800.0);
    }

    #[test]
    fn hover_due_stays_armed_while_transition_is_running() {
        let mut due = Some((false, 500.0));
        assert_eq!(take_ready_hover_due(&mut due, true), None);
        assert_eq!(due, Some((false, 500.0)));
        assert_eq!(take_ready_hover_due(&mut due, false), Some((false, 500.0)));
        assert_eq!(due, None);
    }
}
