use super::{
    Control, CursorKind, Frame, MainView, NotchView, Surface, TransportAction, camera_hit,
    media_local_point,
};

impl Surface {
    pub(super) fn cursor_at(
        &self,
        view: &MainView,
        frame: &Frame,
        point: Option<(f64, f64)>,
    ) -> CursorKind {
        let mut flags = 0_u8;
        if view.navigation.dragging() || view.controls.dragging() {
            flags |= CURSOR_FLAG_DRAG;
        }
        if self.renderer.notices.has_quota() {
            flags |= CURSOR_FLAG_QUOTA;
        }
        if let Some(pt) = point {
            flags |= self.page_cursor_flag(view, frame.page, pt);
        }
        resolve_cursor(frame, view, (point, flags))
    }

    fn page_cursor_flag(&self, view: &MainView, page: NotchView, pt: (f64, f64)) -> u8 {
        match page {
            NotchView::Timer
                if view.timer.input().is_some()
                    && (view.timer.field.dragging || Control::at(pt.0, pt.1) == Control::Edit) =>
            {
                CURSOR_FLAG_IBEAM
            }
            NotchView::Notes => match self.renderer.notes_page().and_then(|page| page.hit(pt)) {
                Some(crate::notes::Hit::Field(_)) => CURSOR_FLAG_IBEAM,
                Some(_) => CURSOR_FLAG_HAND,
                None => 0,
            },
            NotchView::AiUsage if self.renderer.usage_hit_index(pt).is_some() => CURSOR_FLAG_HAND,
            NotchView::Secondary => {
                use crate::tray::Hit;
                match self.tray_hit(pt) {
                    Hit::Search | Hit::LabelField | Hit::ResetField => CURSOR_FLAG_IBEAM,
                    Hit::Background | Hit::Backdrop => 0,
                    _ => CURSOR_FLAG_HAND,
                }
            }
            _ => 0,
        }
    }
}

pub(super) const CURSOR_FLAG_DRAG: u8 = 1 << 0;
pub(super) const CURSOR_FLAG_QUOTA: u8 = 1 << 1;
pub(super) const CURSOR_FLAG_IBEAM: u8 = 1 << 2;
pub(super) const CURSOR_FLAG_HAND: u8 = 1 << 3;

pub(super) fn expanded_cursor_hand(frame: &Frame, view: &MainView, pt: (f64, f64)) -> bool {
    view.navigation.hit((pt.0, pt.1 - frame.nav_y)).is_some()
        || crate::control_center::Controls::hit_control(&view.settings, frame, pt).is_some()
        || (frame.page == NotchView::Media && media_interactive_hit(frame, view, pt))
        || (frame.page == NotchView::Camera && camera_hit(pt))
        || (frame.page == NotchView::AudioMixer && view.mixer.interactive(pt, frame.now))
        || (frame.page == NotchView::Timer
            && match Control::at(pt.0, pt.1) {
                Control::None => false,
                Control::Step(_) => !view.timer.state().is_running,
                _ => true,
            })
}

pub(super) fn resolve_cursor(
    frame: &Frame,
    view: &MainView,
    (point, flags): (Option<(f64, f64)>, u8),
) -> CursorKind {
    if flags & CURSOR_FLAG_DRAG != 0 {
        return CursorKind::SizeWe;
    }
    let Some(pt) = point.filter(|_| flags & CURSOR_FLAG_QUOTA == 0) else {
        return CursorKind::Arrow;
    };
    if flags & CURSOR_FLAG_IBEAM != 0 {
        return CursorKind::IBeam;
    }
    if frame.update.is_some_and(|pose| pose.hit(pt)) {
        return if view.update.as_ref().is_some_and(|b| b.installing) {
            CursorKind::Wait
        } else {
            CursorKind::Hand
        };
    }
    if view.completing() {
        return if view.completion_hit(pt, frame.now).is_some() {
            CursorKind::Hand
        } else {
            CursorKind::Arrow
        };
    }
    if frame.page == NotchView::Compact
        || flags & CURSOR_FLAG_HAND != 0
        || expanded_cursor_hand(frame, view, pt)
    {
        CursorKind::Hand
    } else {
        CursorKind::Arrow
    }
}

fn media_interactive_hit(frame: &Frame, view: &MainView, pt: (f64, f64)) -> bool {
    let media_hit = crate::media::hit(media_local_point(frame, view, pt));
    frame.right_column(pt)
        || crate::media::thumbnail_hit(frame, view.island, pt)
        || (view.playback.active() && crate::media::track_text_hit(frame, view.island, pt))
        || media_hit
            .is_some_and(|action| action != TransportAction::Seek || view.playback.can_seek())
}
