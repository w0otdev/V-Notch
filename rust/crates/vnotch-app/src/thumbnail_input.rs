use super::{Frame, MainView, NotchView, WM_LBUTTONDOWN, WM_RBUTTONUP};
pub(super) const THUMB_BLOCKED: u8 = 1;
pub(super) const THUMB_SUPPRESSED: u8 = 2;
pub(super) const THUMB_GESTURE: u8 = 4;
pub(super) const THUMB_BUTTON_HELD: u8 = 8;

fn thumb_hover_blocked(view: &MainView, frame: &Frame, now: f64, flags: u8) -> bool {
    frame.page != NotchView::Compact
        || view.running()
        || view.completing()
        || view.settings.enable_hover_expand
        || view.volume.active(now)
        || view.notification.is_some()
        || view.device.is_some()
        || frame.music.is_none()
        || frame.peek.is_some_and(|peek| peek.holding)
        || flags & THUMB_BLOCKED != 0
}

#[derive(Default)]
pub(super) struct CompactThumbHover {
    enter_due: Option<f64>,
}

impl CompactThumbHover {
    pub(super) fn pending(&self, view: &MainView) -> bool {
        self.enter_deadline().is_some() || view.music.hover_deadline().is_some()
    }

    pub(super) fn enter_deadline(&self) -> Option<f64> {
        self.enter_due
    }

    pub(super) fn cancel_enter(&mut self) {
        self.enter_due = None;
    }

    pub(super) fn cancel(&mut self, view: &mut MainView, now: f64) -> bool {
        let had_enter = self.enter_due.take().is_some();
        let had_hover = view.music.thumbnail_hovered() || view.music.hover_deadline().is_some();
        view.music.cancel_thumbnail_hover(now);
        had_enter || had_hover
    }

    fn cancel_blocked(&mut self, view: &mut MainView, now: f64) -> bool {
        let had_enter = self.enter_due.take().is_some();
        let cancelled = !view.volume.active(now) && self.cancel(view, now);
        had_enter || cancelled
    }

    pub(super) fn on_pointer(
        &mut self,
        view: &mut MainView,
        (frame, point): (&Frame, Option<(f64, f64)>),
        (now, flags): (f64, u8),
    ) -> bool {
        if thumb_hover_blocked(view, frame, now, flags) {
            return self.cancel_blocked(view, now);
        }
        let Some(geom) = crate::compact_music::compact_geometry(frame, view.island) else {
            return self.cancel(view, now);
        };
        if view.music.thumbnail_hovered() {
            self.enter_due = None;
            if flags & THUMB_GESTURE != 0 {
                return false;
            }
            if flags & THUMB_SUPPRESSED != 0 {
                return self.cancel(view, now);
            }
            let keep =
                point.is_some_and(|pt| geom.contains_exit_zone(frame, (view.island, true), pt));
            return view.music.set_thumbnail_hovered(keep, now);
        }
        if flags & (THUMB_SUPPRESSED | THUMB_GESTURE | THUMB_BUTTON_HELD) != 0
            || !point.is_some_and(|pt| crate::media::thumbnail_hit(frame, view.island, pt))
        {
            self.enter_due = None;
            return false;
        }
        let delay = f64::from(view.settings.hover_expand_delay).max(0.0);
        if delay <= 0.0 {
            self.enter_due = None;
            return view.music.set_thumbnail_hovered(true, now);
        }
        self.enter_due.get_or_insert(now + delay);
        false
    }

    fn poll_leave(
        &mut self,
        view: &mut MainView,
        (frame, cursor): (&Frame, Option<(f64, f64)>),
        (now, due, flags): (f64, f64, u8),
    ) -> bool {
        if view.volume.active(now) {
            self.enter_due = None;
            return false;
        }
        if thumb_hover_blocked(view, frame, now, flags) || flags & THUMB_SUPPRESSED != 0 {
            self.enter_due = None;
            view.music.cancel_thumbnail_hover(now);
            return true;
        }
        if flags & THUMB_GESTURE != 0 {
            return false;
        }
        let keep = crate::compact_music::compact_geometry(frame, view.island).is_some_and(|geom| {
            cursor.is_some_and(|pt| geom.contains_exit_zone(frame, (view.island, true), pt))
        });
        if keep {
            return false;
        }
        view.music.finish_thumbnail_hover_leave(due);
        true
    }

    pub(super) fn prepare_timer(view: &mut MainView, now: f64) -> (Frame, Option<f64>) {
        let leave_due = view.music.hover_deadline().filter(|&due| now >= due);
        if leave_due.is_some() {
            view.music.defer_thumbnail_hover_leave(now);
        }
        (view.frame(now), leave_due)
    }

    pub(super) fn on_timer(
        &mut self,
        view: &mut MainView,
        (frame, cursor): (&Frame, Option<(f64, f64)>),
        (now, leave_due, flags): (f64, Option<f64>, u8),
    ) -> bool {
        if let Some(due) = leave_due {
            return self.poll_leave(view, (frame, cursor), (now, due, flags));
        }
        if thumb_hover_blocked(view, frame, now, flags) {
            return self.cancel_blocked(view, now);
        }
        let Some(due) = self.enter_due else {
            return false;
        };
        if now < due {
            return false;
        }
        self.enter_due = None;
        if flags & (THUMB_SUPPRESSED | THUMB_GESTURE | THUMB_BUTTON_HELD) != 0 {
            return false;
        }
        let inside =
            crate::compact_music::compact_geometry(frame, view.island).is_some_and(|geom| {
                cursor.is_some_and(|pt| geom.contains_exit_zone(frame, (view.island, false), pt))
            });
        inside && view.music.set_thumbnail_hovered(true, now)
    }
}

pub(super) fn compact_thumbnail_click_blocked(view: &MainView) -> bool {
    view.settings.enable_gesture_controls && view.playback.active()
}

pub(super) fn should_activate_track_text(
    message: u32,
    frame: &Frame,
    playback: &crate::media::Playback,
    (island, point): (bool, (f64, f64)),
) -> bool {
    message == WM_LBUTTONDOWN
        && playback.active()
        && crate::media::track_text_hit(frame, island, point)
}

pub(super) enum ThumbnailAction {
    TogglePin,
    Expand,
    ActivateSource,
}

impl ThumbnailAction {
    pub(super) fn resolve(
        view: &MainView,
        frame: &Frame,
        message: u32,
        point: (f64, f64),
    ) -> Option<Self> {
        if should_activate_track_text(message, frame, &view.playback, (view.island, point)) {
            return Some(Self::ActivateSource);
        }
        if !crate::media::thumbnail_hit(frame, view.island, point) {
            return None;
        }
        if message == WM_RBUTTONUP {
            return Some(Self::TogglePin);
        }
        if frame.page == NotchView::Compact {
            return (!compact_thumbnail_click_blocked(view)).then_some(Self::Expand);
        }
        Some(Self::ActivateSource)
    }
}
