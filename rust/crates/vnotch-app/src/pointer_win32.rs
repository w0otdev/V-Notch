use super::{
    Control, MSG, NotchView, PageButton, Preview, RELEASE, Result, SetCapture, ThumbnailAction,
    TransportAction, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSELEAVE, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WheelScrollOwner, WindowInput,
    allow_wheel_page_flip, chrome_win32, coalesce_wheel_delta, desktop_layer, release_pointer,
    route_wheel_input, unpack, wheel_delta,
};

pub(super) enum PointerResult {
    Handled(bool),
    Continue { hover: bool },
}

pub(super) struct PointerEvent<'a> {
    pub(super) msg: &'a MSG,
    pub(super) now: f64,
    pub(super) ticks: i64,
}

impl PointerEvent<'_> {
    fn glass_input(&self, host: &mut Preview) {
        let Self { msg, now, .. } = *self;
        let data = &host.view.settings;
        if host.probe
            || !host.surface.renderer.live_glass()
            || host.visibility.hidden()
            || !data.notch_style.eq_ignore_ascii_case("liquidglass")
        {
            return;
        }
        if host
            .workers
            .glass
            .input((&mut host.view, &host.surface), msg, now)
        {
            super::scheduler::schedule(host, now);
        }
    }

    fn wheel_input(&self, host: &mut Preview) -> Option<bool> {
        let Self { msg, now, .. } = *self;
        if self.scroll_notes(host) {
            return Some(true);
        }
        let cursor = unpack(msg.lParam.cast_unsigned());
        let point = (
            f64::from(cursor.x - host.placement.center.x) / host.surface.scale,
            f64::from(cursor.y - host.placement.center.y) / host.surface.scale,
        );
        let owner = self.wheel_owner(host);
        let delta = wheel_delta(msg.wParam);
        let allow_page_flip = allow_wheel_page_flip(&host.view, point, owner, (delta, now));
        let (result, flipped) = route_wheel_input(
            &mut host.view,
            (point, delta),
            (now, host.reduced_motion),
            allow_page_flip,
        );
        if host.view.switching_page() {
            coalesce_wheel_delta(host.hwnd, msg);
        }
        if flipped {
            crate::sounds::play(
                &host.view.settings,
                vnotch_core::audio::InteractionCue::Navigate,
            );
        }
        result
    }

    fn scroll_notes(&self, host: &mut Preview) -> bool {
        let Self { msg, now, .. } = *self;
        if host.view.target() == NotchView::Notes && !host.view.running() {
            let point = host
                .surface
                .wheel_point((host.hwnd, &mut host.view), msg.lParam, now);
            if point.1 >= 32.0
                && let Some(page) = host.surface.renderer.notes_page()
            {
                page.wheel(&mut host.view.notes, (point, wheel_delta(msg.wParam)), now);
                return true;
            }
        }
        false
    }

    fn wheel_owner(&self, host: &mut Preview) -> WheelScrollOwner {
        let Self { msg, now, .. } = *self;
        if host.clipboard.active {
            let local = host
                .surface
                .wheel_point((host.hwnd, &mut host.view), msg.lParam, now);
            match host.surface.tray_hit(local) {
                crate::tray::Hit::Search | crate::tray::Hit::Clear => WheelScrollOwner::TraySearch,
                _ => WheelScrollOwner::TrayContent,
            }
        } else if host.workers.mixer.active() {
            WheelScrollOwner::Mixer
        } else {
            WheelScrollOwner::None
        }
    }

    fn show_hidden_settings(&self, host: &Preview) -> bool {
        let Self { msg, .. } = *self;
        msg.message == WM_LBUTTONDOWN
            && host.view.target() == NotchView::Compact
            && !host.view.settings.show_settings_button
            && msg.wParam & 8 != 0
    }

    fn captured_pointer(&self, host: &mut Preview) -> Result<Option<bool>> {
        let Self { msg, now, ticks } = *self;
        if host.gestures.dragging_widget()
            && let Some(changed) = host.widget_event(msg, now)?
        {
            return Ok(Some(changed));
        }
        if let Some(changed) = host.volume_controls().volume_input(msg, now, ticks) {
            return Ok(Some(changed));
        }
        if let Some(redraw) = host.update_input(msg, now)? {
            return Ok(Some(redraw));
        }
        let before = host.view.target();
        if let Some(changed) = host.drag_event(msg, now)? {
            if before != host.view.target() && host.view.target() != NotchView::Compact {
                host.z_order()
                    .promote_for_interaction(desktop_layer::millis_i64(now));
            }
            return Ok(Some(changed));
        }
        if let Some(changed) = host.gesture_event(msg, now) {
            if !host.gestures.tracking() {
                super::hover_timer::after_gesture(host, msg, now);
            }
            return Ok(Some(changed));
        }
        Ok(None)
    }

    fn pre_pointer_cleanup(&self, host: &mut Preview) {
        let message = self.msg.message;
        let now = self.now;
        if matches!(
            message,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MOUSEWHEEL
        ) {
            host.panels.tooltip.hide();
        }
        if matches!(
            message,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | RELEASE
        ) {
            host.thumb_hover.cancel_enter();
        }
        if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
            && host.panels.system_menu_open()
        {
            host.dismiss_system_menu(now);
        }
    }

    pub(super) fn dispatch(&self, host: &mut Preview) -> Result<PointerResult> {
        let Self { msg, now, .. } = *self;
        if host.panels.notch.blocks_pointer(msg.message, now) {
            return Ok(PointerResult::Handled(false));
        }
        self.pre_pointer_cleanup(host);
        self.glass_input(host);
        if let Some(changed) = self.captured_pointer(host)? {
            return Ok(PointerResult::Handled(changed));
        }
        if matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONUP) && self.thumbnail_input(host) {
            return Ok(PointerResult::Handled(true));
        }
        if self.show_hidden_settings(host) {
            host.play_cue(vnotch_core::audio::InteractionCue::Menu);
            host.open_settings(crate::settings_editor::Section::Appearance, now)?;
            return Ok(PointerResult::Handled(true));
        }
        if msg.message == WM_MOUSEWHEEL
            && let Some(changed) = self.wheel_input(host)
        {
            return Ok(PointerResult::Handled(changed));
        }
        self.dispatch_hover(host)
    }

    fn dispatch_hover(&self, host: &mut Preview) -> Result<PointerResult> {
        let Self { msg, now, .. } = *self;
        let mut hover = self.interactive_hover(host);
        if self.status_pointer(host)? {
            return Ok(PointerResult::Handled(true));
        }
        hover |= super::hover_timer::event(host, msg, now)?;
        if let Some(redraw) = chrome_win32::tab_event(host, msg, now)? {
            return Ok(PointerResult::Handled(redraw || hover));
        }
        match msg.message {
            WM_MOUSELEAVE | WM_MOUSEMOVE | WM_MOUSEWHEEL
                if host.workers.mixer.active() && !host.view.running() =>
            {
                let changed = host.workers.mixer.pointer(
                    host.hwnd,
                    (&mut host.view, &host.surface),
                    (msg, now),
                )?;
                Ok(PointerResult::Handled(changed || hover))
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | RELEASE => {
                Ok(PointerResult::Handled(self.pointer(host)? || hover))
            }
            _ => Ok(PointerResult::Continue { hover }),
        }
    }

    fn press_media(&self, host: &mut Preview, point: (f64, f64)) -> bool {
        let Self { msg, now, .. } = *self;
        if host.view.target() == NotchView::Media && !host.view.running() {
            if host.view.frame(now).right_column(point) && host.gesture_input().begin_widget(msg) {
                return true;
            }
            return host.media_input().press(msg.lParam, now);
        }
        false
    }

    fn press_priority(&self, host: &mut Preview, point: (f64, f64)) -> Result<bool> {
        let Self { now, ticks, .. } = *self;
        if host.view.completing() {
            host.view
                .press_with_lock(point, (now, ticks), (false, false))?;
            if host.view.completion_actions.pressed.is_some() {
                // SAFETY: Mouse capture delivers the release even if the pointer leaves the pill.
                unsafe { SetCapture(host.hwnd) };
            }
            return Ok(true);
        }
        if host.view.target() == NotchView::Notes && !host.view.running() && point.1 >= 32.0 {
            host.view.notes.blur(now);
            return Ok(true);
        }
        host.timer_input().press_editor(point, now)
    }

    fn hits_second_tap_control(&self, host: &mut Preview, point: (f64, f64)) -> bool {
        let Self { msg, now, .. } = *self;
        let frame = host.view.frame(now);
        let local = host.surface.media_point(&mut host.view, msg.lParam, now);
        let media_hit = crate::media::hit(local)
            .is_some_and(|action| action != TransportAction::Seek || host.view.playback.can_seek());
        let widget_hit = frame.right_column(point)
            && !host
                .view
                .settings
                .expanded_widget
                .eq_ignore_ascii_case("none");
        let chrome_hit = host
            .view
            .navigation
            .hit((point.0, point.1 - frame.nav_y))
            .is_some()
            || crate::control_center::Controls::hit_control(&host.view.settings, &frame, point)
                .is_some()
            || PageButton::at(&host.view, &host.surface.renderer, &frame, point).is_some();
        media_hit || widget_hit || chrome_hit
    }

    fn press(&self, host: &mut Preview) -> Result<()> {
        let Self { msg, now, .. } = *self;
        let point = host.surface.page_point(&mut host.view, msg.lParam, now);
        let second_tap_eligible = host.gesture_input().can_capture_second_tap(now);
        let second_tap = second_tap_eligible && !self.hits_second_tap_control(host, point);
        if self.press_priority(host, point)?
            || (second_tap && host.gesture_input().begin_gesture(msg, now))
            || (host.clipboard.active
                && !host.view.running()
                && host.tray_session().tray_press(point, now))
            || self.press_media(host, point)
            || host
                .workers
                .mixer
                .press(host.hwnd, &mut host.view, (point, now))
            || (!second_tap_eligible && host.gesture_input().begin_gesture(msg, now))
        {
            return Ok(());
        }
        self.press_view(host, point)
    }

    fn press_view(&self, host: &mut Preview, point: (f64, f64)) -> Result<()> {
        let Self { msg, now, ticks } = *self;
        let before = host.view.target();
        if host.panels.inspector_drag()
            || host.view.press_with_lock(
                point,
                (now, ticks),
                (host.panels.inspector_locked(), host.page_input.double_click),
            )?
        {
            host.hover.cancel();
            host.placement.begin_drag(host.hwnd, msg.pt);
            host.thumb_hover.cancel(&mut host.view, now);
            return Ok(());
        }
        if before != host.view.target() && host.view.target() != NotchView::Compact {
            host.z_order()
                .promote_for_interaction(desktop_layer::millis_i64(now));
        }
        if host.view.timer.held != Control::None {
            host.play_cue(vnotch_core::audio::InteractionCue::Click);
            // SAFETY: Capture belongs to the thread that received the press.
            unsafe { SetCapture(host.hwnd) };
        }
        Ok(())
    }

    fn release(&self, host: &mut Preview) -> Result<bool> {
        let Self { msg, now, ticks } = *self;
        if !release_pointer(host.hwnd, msg.message != RELEASE) {
            return Ok(false);
        }
        if host.clipboard.active && !host.view.running() {
            return Ok(host.tray_session().tray_release(msg, now));
        }
        if host.view.mixer.holding_button() {
            host.view.mixer.release(now);
            return Ok(true);
        }
        if host.view.mixer.dragging() {
            host.view.mixer.release(now);
            if msg.message == WM_LBUTTONUP {
                crate::sounds::play(
                    &host.view.settings,
                    vnotch_core::audio::InteractionCue::Slider,
                );
            }
            return Ok(true);
        }
        if host.view.playback.held.is_some() {
            host.media_input().release(msg, now);
            return Ok(true);
        }
        let point = (msg.message == WM_LBUTTONUP)
            .then(|| host.surface.page_point(&mut host.view, msg.lParam, now));
        if host.view.completion_actions.pressed.is_some() {
            host.view.release_completion(point, (now, ticks))?;
            return Ok(true);
        }
        host.timer_input().release(point, (now, ticks))
    }

    fn pointer(&self, host: &mut Preview) -> Result<bool> {
        let Self { msg, now, .. } = *self;
        match msg.message {
            WM_LBUTTONDOWN => self.press(host)?,
            WM_MOUSEMOVE if host.view.timer.field.dragging => {
                let (x, _) = host.surface.page_point(&mut host.view, msg.lParam, now);
                host.timer_input().extend_selection(x, now)?;
            }
            WM_MOUSEMOVE if host.view.playback.held == Some(TransportAction::Seek) => {
                let (x, _) = host.surface.media_point(&mut host.view, msg.lParam, now);
                host.view.playback.drag_at(x, now);
            }
            WM_MOUSEMOVE
                if matches!(host.view.timer.held, Control::Volume(_) | Control::Step(_)) =>
            {
                let (x, y) = host.surface.page_point(&mut host.view, msg.lParam, now);
                host.view.timer.drag_at((x, y), now, host.reduced_motion)?;
            }
            WM_LBUTTONUP | RELEASE => return self.release(host),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn interactive_hover(&self, host: &mut Preview) -> bool {
        let msg = self.msg;
        if !matches!(msg.message, WM_MOUSEMOVE | WM_MOUSELEAVE) {
            return false;
        }
        if host.view.running() && msg.message != WM_MOUSELEAVE {
            host.thumb_hover.cancel_enter();
            return false;
        }
        self.update_interactive_hover(host)
    }

    fn update_interactive_hover(&self, host: &mut Preview) -> bool {
        let Self { msg, now, .. } = *self;
        let over = msg.message == WM_MOUSEMOVE;
        let frame = host.view.frame(now);
        let point = over.then(|| {
            host.surface
                .notch_point(msg.lParam, frame.width, host.view.island)
        });
        let cursor = host.surface.cursor_at(&host.view, &frame, point);
        WindowInput::sync_cursor(cursor, point.is_some());
        let reduced = host.reduced_motion;
        let nav_pt = point
            .filter(|_| frame.page != NotchView::Compact)
            .map(|(x, y)| (x, y - frame.nav_y));
        let mut changed = host.view.navigation.hover(nav_pt, now, reduced);
        changed |= super::hover_timer::pointer(
            host,
            (&frame, point),
            if over { msg.wParam } else { 0 },
            now,
        );
        if host.view.completion_ready(now) {
            let slot = point.and_then(|pt| host.view.completion_hit(pt, now));
            host.view.completion_actions.hover(slot, now, reduced);
            if let Some(point) = point {
                host.view.completion_actions.drag(point);
            }
            return true;
        }
        changed |= host
            .view
            .controls
            .hover((&host.view.settings, &frame), point, (now, reduced));
        changed |= host.surface.page_hover(
            &mut host.view,
            (msg.lParam, &frame),
            (point, (now, reduced)),
        );
        changed
    }

    fn thumbnail_input(&self, host: &mut Preview) -> bool {
        let Self { msg, now, .. } = *self;
        if host.view.running()
            || host.view.completing()
            || (msg.message == WM_LBUTTONDOWN && host.gesture_input().can_capture_second_tap(now))
        {
            return false;
        }
        let frame = host.view.frame(now);
        let point = host
            .surface
            .notch_point(msg.lParam, frame.width, host.view.island);
        let Some(action) = ThumbnailAction::resolve(&host.view, &frame, msg.message, point) else {
            return false;
        };
        host.status_menus().dismiss_status_menus(now);
        match action {
            ThumbnailAction::TogglePin => {
                if host.panels.system_menu_open() {
                    host.dismiss_system_menu(now);
                }
                host.media_input().toggle_pin(now);
            }
            ThumbnailAction::Expand => {
                host.thumb_hover.cancel(&mut host.view, now);
                host.view.toggle(now);
                host.z_order()
                    .promote_for_interaction(desktop_layer::millis_i64(now));
            }
            ThumbnailAction::ActivateSource => {
                host.media_input().activate_source();
            }
        }
        true
    }

    fn status_pointer(&self, host: &mut Preview) -> Result<bool> {
        let Self { msg, now, .. } = *self;
        if !matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN) || host.view.running() {
            return Ok(false);
        }
        let point = host.surface.page_point(&mut host.view, msg.lParam, now);
        let frame = host.view.frame(now);
        let id = crate::control_center::Controls::hit_control(&host.view.settings, &frame, point);
        match id {
            Some(id @ (2 | 3)) => {
                if msg.message == WM_LBUTTONDOWN {
                    chrome_win32::press_tab(host, msg, now);
                } else {
                    host.view
                        .controls
                        .trigger_press(id, now, host.reduced_motion);
                }
                host.activate_control(id, now)
            }
            Some(4) if msg.message == WM_RBUTTONDOWN => {
                host.view
                    .controls
                    .trigger_press(4, now, host.reduced_motion);
                host.activate_page_button(PageButton::Settings, now)?;
                Ok(true)
            }
            _ => {
                if id.is_none() || id == Some(4) {
                    host.status_menus().dismiss_status_menus(now);
                }
                Ok(false)
            }
        }
    }
}
