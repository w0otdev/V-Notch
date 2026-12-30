use vnotch_core::platform::NotchView;
use vnotch_core::settings::NotchSettings;

pub(super) struct TabState {
    pub(super) previous: NotchView,
    pub(super) fallback: Option<NotchView>,
    pub(super) wheel_until: f64,
}

impl TabState {
    pub(super) fn sync_settings(
        &mut self,
        navigation: &mut crate::navigation::Navigation,
        settings: &NotchSettings,
        (active, reduced): (NotchView, bool),
    ) {
        *navigation = crate::navigation::Navigation::new(settings);
        navigation.reduced = reduced;
        navigation.snap_active(if active == NotchView::Compact {
            NotchView::Media
        } else {
            active
        });
        self.fallback = (active != NotchView::Compact
            && active != NotchView::Media
            && !navigation.contains(active))
        .then_some(NotchView::Media);
    }

    pub(super) fn take_fallback(
        &mut self,
        target: NotchView,
        navigation: &crate::navigation::Navigation,
    ) -> Option<NotchView> {
        self.fallback
            .take()
            .filter(|_| target != NotchView::Compact && !navigation.contains(target))
    }

    pub(super) fn expand_target(
        &self,
        reopen: bool,
        navigation: &crate::navigation::Navigation,
    ) -> NotchView {
        if reopen && navigation.contains(self.previous) {
            self.previous
        } else {
            NotchView::Media
        }
    }

    pub(super) fn activate(
        &mut self,
        navigation: &mut crate::navigation::Navigation,
        (previous, target): (NotchView, NotchView),
        (now, reduced): (f64, bool),
    ) {
        if previous != NotchView::Compact && target == NotchView::Compact {
            self.previous = previous;
        }
        if target == NotchView::Compact {
            navigation.snap_active(NotchView::Media);
        } else {
            navigation.set_active(target, now, reduced);
        }
    }

    pub(super) fn wheel_target(
        &mut self,
        navigation: &crate::navigation::Navigation,
        (current, running): (NotchView, bool),
        (delta, now): (i16, f64),
    ) -> Option<NotchView> {
        if current == NotchView::Compact || running || delta == 0 || now < self.wheel_until {
            return None;
        }
        let page = navigation.wheel_tab(current, i32::from(delta))?;
        self.wheel_until = now + 400.0;
        Some(page)
    }
}

pub(super) fn pressed_tab(
    navigation: &crate::navigation::Navigation,
    (x, y): (f64, f64),
) -> Option<NotchView> {
    if !(1.0..27.0).contains(&y) {
        return None;
    }
    navigation.hit((x, y))
}
