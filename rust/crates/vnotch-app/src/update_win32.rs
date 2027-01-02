use super::dialogs_win32::{self, ProgressWindow};
use super::{
    GetCapture, NotchSettings, NotchView, Preview, RELEASE, ReleaseCapture, Result, SetCapture,
    WM_MOUSELEAVE,
};
use crate::control_center::UpdateBadge;
use crate::settings::UpdateCheck;
use crate::settings_editor::{Editor, Section};
use crate::update::{BadgeTransition, Effect, Presenter, Status};
use crossbeam_channel::TryRecvError;
use std::io;
use std::time::Duration;
use vnotch_core::audio::InteractionCue;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    KillTimer, MB_ICONERROR, MB_ICONWARNING, MSG, PostQuitMessage, SetTimer, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_TIMER,
};

const CHECK: usize = 3;
const POLL: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Request {
    Automatic,
    Manual,
    Download,
}

#[derive(Default)]
pub(super) struct Session {
    pending: Option<UpdateCheck>,
    presenter: Option<Box<Presenter>>,
    progress: Option<ProgressWindow>,
    badge_transition: BadgeTransition,
    automatic_channel: Option<bool>,
    automatic_check: bool,
    polling: bool,
    failed: bool,
}

pub(super) fn badge_delay(view: &super::MainView, unobstructed: bool) -> Option<Duration> {
    view.update.as_ref().and_then(|badge| {
        let shown = unobstructed
            && !matches!(view.target(), NotchView::Compact | NotchView::Secondary)
            && !view.settings.expanded_widget.eq_ignore_ascii_case("none");
        (shown && !badge.reduced && !badge.installing).then_some(Duration::from_millis(33))
    })
}

impl Session {
    pub(super) fn sync_exit(
        &self,
        update: &mut Option<UpdateBadge>,
        widget: &str,
        (now, reduced): (f64, bool),
    ) {
        if self.badge_transition.finished_exit(now, reduced) {
            *update = None;
            return;
        }
        let Some(badge) = update else {
            return;
        };
        if widget.eq_ignore_ascii_case("none") {
            badge.begin_exit(now);
        } else {
            badge.cancel_exit();
        }
        if badge.exit_finished(now) {
            *update = None;
        }
    }

    pub(super) fn apply_overlay(&self, frame: &mut super::Frame, now: f64, reduced: bool) {
        if let Some(pose) = &mut frame.update
            && self.badge_transition.is_exiting()
        {
            let (dy, alpha) = self.badge_transition.sample(now, reduced);
            pose.y += dy;
            pose.alpha *= alpha;
        }
    }

    pub(super) fn badge_animating(&self, now: f64, reduced: bool) -> bool {
        self.badge_transition.animating(now, reduced)
    }

    fn update_settings_status(
        &self,
        settings: &mut Option<super::settings_win32::Dialog>,
    ) -> Result<()> {
        if let Some(dialog) = settings {
            let previous = dialog.editor.update_status;
            self.populate(&mut dialog.editor);
            if previous != dialog.editor.update_status && dialog.editor.section == Section::Updates
            {
                dialog.paint(false)?;
            }
        }
        Ok(())
    }

    pub(super) fn apply_invisible(&mut self, enabled: bool) {
        if let Some(progress) = &mut self.progress {
            progress.apply_invisible(enabled);
        }
    }

    pub(super) fn badge_enabled(&self, badge: Option<&UpdateBadge>) -> bool {
        badge.is_some_and(|badge| !badge.installing && !badge.is_exiting())
            && !self.badge_transition.is_exiting()
    }

    fn status(&self) -> Status {
        if self.pending.is_some() {
            Status::Checking
        } else if let Some(presenter) = &self.presenter {
            presenter.status()
        } else if self.failed {
            Status::Unavailable
        } else {
            Status::Idle
        }
    }

    pub(super) fn populate(&self, editor: &mut Editor) {
        editor.update_status = self.status();
        let version = self
            .presenter
            .as_ref()
            .and_then(|p| p.detected())
            .map_or("", |r| r.version.as_str());
        version.clone_into(&mut editor.update_version);
    }

    fn configure(&mut self, data: &NotchSettings, committed: bool) -> bool {
        let online = !data.enable_local_only_mode;
        let channel = data.include_prerelease_updates;
        if self.pending.as_ref().is_some_and(|job| !job.matches(data)) {
            self.pending = None;
        }
        if let Some(presenter) = &mut self.presenter {
            presenter.configure(crate::update::Policy {
                online,
                prerelease: channel,
            });
            if self.automatic_check
                && !data.auto_check_updates
                && presenter.status() == Status::Checking
            {
                presenter.cancel();
            }
        }
        let previous = self.automatic_channel;
        if committed || !online || !data.auto_check_updates || previous != Some(channel) {
            self.automatic_channel =
                (committed && online && data.auto_check_updates).then_some(channel);
        }
        previous != self.automatic_channel
    }

    fn start(&mut self, data: &NotchSettings, request: Request) -> Result<()> {
        if data.enable_local_only_mode {
            return Ok(());
        }
        if request == Request::Download {
            if let Some(presenter) = &mut self.presenter {
                presenter.download()?;
            }
        } else if !self.status().busy() {
            let force = request == Request::Manual;
            self.automatic_check = !force;
            if let Some(presenter) = &mut self.presenter {
                presenter.check(force);
            } else {
                self.pending = UpdateCheck::start(data, force)?;
            }
        }
        Ok(())
    }

    fn poll(&mut self, data: &NotchSettings) -> Result<Effect> {
        if let Some(job) = &self.pending {
            if !job.matches(data) {
                self.pending = None;
                return Ok(Effect::None);
            }
            let mut presenter = match job.result.try_recv() {
                Ok(result) => result?,
                Err(TryRecvError::Empty) => return Ok(Effect::None),
                Err(error) => return Err(error.into()),
            };
            presenter.check(job.force);
            self.pending = None;
            self.presenter = Some(Box::new(presenter));
        }
        Ok(self.presenter.as_mut().map_or(Effect::None, |p| p.poll()))
    }

    fn stop(&mut self) {
        self.pending = None;
        self.progress = None;
        if let Some(presenter) = &mut self.presenter {
            presenter.cancel();
        }
        self.failed = true;
    }
}

fn timer(hwnd: HWND, id: usize, period: Option<u32>) -> io::Result<()> {
    // SAFETY: The main UI thread owns both timer IDs and destroys the HWND on exit.
    unsafe {
        if let Some(ms) = period {
            if SetTimer(hwnd, id, ms, None) == 0 {
                return Err(io::Error::last_os_error());
            }
        } else {
            KillTimer(hwnd, id);
        }
    }
    Ok(())
}

fn disarm_badge(badge: &mut UpdateBadge, now: f64) -> bool {
    badge.hover(false, now);
    badge.bounce.release(now);
    std::mem::take(&mut badge.pressed)
}

pub(super) struct UpdateHost<'a> {
    hwnd: HWND,
    updates: &'a mut Session,
    view: &'a mut super::MainView,
    settings_window: &'a mut Option<super::settings_win32::Dialog>,
    locale: &'a vnotch_core::i18n::LocaleService,
    reduced_motion: bool,
    probe: bool,
}

impl Preview {
    pub(super) fn update_host(&mut self) -> UpdateHost<'_> {
        UpdateHost {
            hwnd: self.hwnd,
            updates: &mut self.updates,
            view: &mut self.view,
            settings_window: &mut self.panels.settings_window,
            locale: &self.surface.renderer.locale,
            reduced_motion: self.reduced_motion,
            probe: self.probe,
        }
    }

    fn update_hit(&mut self, msg: &MSG, now: f64) -> Option<bool> {
        if self
            .view
            .update
            .as_ref()
            .is_none_or(UpdateBadge::is_exiting)
            || self.updates.badge_transition.is_exiting()
            || self.view.controls.pressed()
            || self.view.navigation.pressed()
            || self.view.playback.held.is_some()
            || self.placement.dragging()
            || self.gestures.tracking()
            || !matches!(
                msg.message,
                WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | RELEASE
            )
        {
            return None;
        }
        Some(
            if matches!(msg.message, RELEASE | WM_MOUSELEAVE) || self.view.running() {
                false
            } else {
                let frame = self.view.frame(now);
                frame.update.is_some_and(|pose| {
                    pose.hit(
                        self.surface
                            .notch_point(msg.lParam, frame.width, self.view.island),
                    )
                })
            },
        )
    }

    pub(super) fn update_input(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        let Some(hit) = self.update_hit(msg, now) else {
            return Ok(None);
        };
        let point = matches!(msg.message, WM_LBUTTONDOWN | WM_MOUSEMOVE)
            .then(|| self.surface.page_point(&mut self.view, msg.lParam, now));
        let Some(badge) = self.view.update.as_mut() else {
            return Ok(None);
        };
        match msg.message {
            WM_LBUTTONDOWN if hit => {
                badge.pressed = !badge.installing;
                if badge.pressed {
                    badge.bounce.hold(now, 0.88, badge.reduced);
                    if let Some(point) = point {
                        badge.bounce.drag(point);
                    }
                    // SAFETY: The main HWND owns this press until release or cancellation.
                    unsafe { SetCapture(self.hwnd) };
                }
                self.hover.cancel();
                self.status_menus().dismiss_status_menus(now);
                Ok(Some(true))
            }
            WM_LBUTTONUP | RELEASE if badge.pressed => {
                self.update_host().release_update(msg, now, hit)
            }
            WM_MOUSEMOVE | WM_MOUSELEAVE => {
                let mut changed = badge.hover(hit && !badge.installing, now);
                changed |= point.is_some_and(|point| badge.bounce.drag(point));
                if hit {
                    super::WindowInput::track_window_leave(self.hwnd)?;
                    self.hover.cancel();
                    return Ok(Some(changed));
                }
                if changed {
                    super::hover_timer::event(self, msg, now)?;
                    return Ok(Some(true));
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }
}

impl UpdateHost<'_> {
    pub(super) fn configure_updates(&mut self, now: f64, committed: bool) -> Result<()> {
        if self.probe {
            return Ok(());
        }
        let changed = self.updates.configure(&self.view.settings, committed);
        self.relayout_update();
        if changed {
            let interval = self.updates.automatic_channel.map(|_| 90_000);
            if let Err(error) = timer(self.hwnd, CHECK, interval) {
                crate::media::report(format_args!("Automatic update timer: {error}"));
            }
            if interval.is_some() {
                self.request_update(Request::Automatic, now)?;
                return Ok(());
            }
        }
        self.sync_update(now, false)?;
        Ok(())
    }

    pub(super) fn request_update(&mut self, request: Request, now: f64) -> Result<bool> {
        if self.probe || (request == Request::Automatic && self.updates.automatic_channel.is_none())
        {
            return Ok(false);
        }
        let result = self.updates.start(&self.view.settings, request);
        if let Err(error) = &result {
            crate::media::report(format_args!("Start update: {error}"));
            self.updates.stop();
            if request == Request::Download {
                let locale = self.locale;
                dialogs_win32::message(
                    self.hwnd,
                    &locale.get("error.updateErrorTitle"),
                    &locale.get("error.updateError"),
                    MB_ICONERROR,
                );
            }
        }
        self.sync_update(now, false)
    }

    fn poll_update(&mut self, now: f64) -> Result<Option<bool>> {
        let old = self.updates.status();
        let effect = self
            .updates
            .poll(&self.view.settings)
            .unwrap_or_else(|error| {
                crate::media::report(format_args!("Poll update: {error}"));
                self.updates.stop();
                Effect::None
            });
        if effect == Effect::RequestShutdown {
            self.updates.progress = None;
            // SAFETY: Only the verified installer handoff can request shutdown.
            // Its presenter retains the lease until the message pump exits.
            unsafe { PostQuitMessage(0) };
            return Ok(Some(false));
        }
        if self.updates.status() == old
            && old.busy()
            && effect == Effect::None
            && self
                .updates
                .progress
                .as_ref()
                .is_none_or(|window| !window.needs_refresh(self.locale, self.reduced_motion))
        {
            return Ok(Some(false));
        }
        self.sync_update(now, effect == Effect::CloseProgressAndWarn)
            .map(Some)
    }

    pub(super) fn update_event(&mut self, msg: &MSG, now: f64) -> Result<Option<bool>> {
        if msg.hwnd == self.hwnd && msg.message == WM_TIMER {
            match msg.wParam {
                CHECK => return self.request_update(Request::Automatic, now).map(Some),
                POLL => {
                    return self.poll_update(now);
                }
                _ => {}
            }
        }
        if self.updates.progress.is_some()
            && let Some(presenter) = &mut self.updates.presenter
        {
            let handled = ProgressWindow::event(
                &mut self.updates.progress,
                msg,
                presenter,
                (self.locale, self.reduced_motion),
            );
            match handled {
                Ok(false) => {}
                Ok(true) if self.updates.progress.is_some() => return Ok(Some(false)),
                Ok(true) => return self.sync_update(now, false).map(Some),
                Err(error) => {
                    crate::media::report(format_args!("Update progress event: {error}"));
                    self.updates.stop();
                    return self.sync_update(now, true).map(Some);
                }
            }
        }
        Ok(None)
    }

    fn release_badge_capture(&self) {
        // SAFETY: A channel change may invalidate a captured press before button-up.
        unsafe {
            if GetCapture() == self.hwnd {
                ReleaseCapture();
            }
        }
    }

    fn show_update_badge(&mut self, now: f64, reduced: bool) {
        let visible_expanded = !matches!(
            self.view.target(),
            NotchView::Compact | NotchView::Secondary
        ) && self.view.has_widget();
        let reshow = self.view.update.is_none()
            || self.updates.badge_transition.is_exiting()
            || self
                .view
                .update
                .as_ref()
                .is_some_and(UpdateBadge::is_exiting);
        let badge = self
            .view
            .update
            .get_or_insert_with(|| UpdateBadge::new(&self.view.settings));
        badge.reduced = reduced;
        if reshow {
            badge.start_or_defer(now, visible_expanded);
            self.updates.badge_transition.begin_enter(now, reduced);
        }
        badge.installing = self.updates.progress.is_some();
        if badge.installing && disarm_badge(badge, now) {
            self.release_badge_capture();
        }
    }

    fn hide_update_badge(&mut self, now: f64, reduced: bool) {
        self.updates.badge_transition.begin_exit(now, reduced);
        if self
            .view
            .update
            .as_mut()
            .is_some_and(|badge| disarm_badge(badge, now))
        {
            self.release_badge_capture();
        }
        if self.updates.badge_transition.finished_exit(now, reduced) {
            self.view.update = None;
        }
    }

    fn update_badge(&mut self, now: f64) -> bool {
        let was_visible = self.view.update.is_some();
        let visible = self
            .updates
            .presenter
            .as_ref()
            .is_some_and(|p| p.has_candidate());
        let reduced = self.reduced_motion;
        if visible {
            self.show_update_badge(now, reduced);
        } else if was_visible {
            self.hide_update_badge(now, reduced);
        }
        (was_visible || visible) && self.view.target() != NotchView::Compact
    }

    fn sync_update_progress(&mut self, polling: bool) -> Result<()> {
        let schedule = if self.updates.polling == polling {
            Ok(())
        } else {
            timer(self.hwnd, POLL, polling.then_some(100))
        };
        self.updates.polling = polling;
        schedule?;
        if let Some(presenter) = &self.updates.presenter {
            ProgressWindow::sync(
                &mut self.updates.progress,
                self.hwnd,
                presenter,
                (self.locale, self.reduced_motion),
            )?;
        }
        Ok(())
    }

    fn sync_update(&mut self, now: f64, mut warn: bool) -> Result<bool> {
        let status = self.updates.status();
        if let Err(error) = self.sync_update_progress(status.busy()) {
            crate::media::report(format_args!("Update progress: {error}"));
            warn |= matches!(status, Status::Preparing | Status::Downloading(_));
            self.updates.stop();
            self.updates.polling = false;
            timer(self.hwnd, POLL, None)?;
        }
        if warn {
            let locale = self.locale;
            dialogs_win32::message(
                self.hwnd,
                &locale.get("error.updateFailedTitle"),
                &locale.get("error.updateFailed"),
                MB_ICONWARNING,
            );
        }
        self.updates.update_settings_status(self.settings_window)?;
        Ok(self.update_badge(now))
    }

    pub(super) fn relayout_update(&mut self) {
        if let Some(badge) = &mut self.view.update {
            badge.layout(&self.view.settings);
        }
    }

    pub(super) fn activate_update_badge(&mut self, now: f64) -> Result<bool> {
        if !self.updates.badge_enabled(self.view.update.as_ref()) {
            return Ok(false);
        }
        if !self.probe {
            crate::sounds::play(&self.view.settings, InteractionCue::Confirm);
        }
        self.request_update(Request::Download, now)
    }

    fn release_update(&mut self, msg: &MSG, now: f64, hit: bool) -> Result<Option<bool>> {
        let Some(badge) = self.view.update.as_mut() else {
            return Ok(None);
        };
        // SAFETY: Ignore old capture notifications queued before the current press.
        let captured = unsafe { GetCapture() == self.hwnd };
        if captured && msg.message == RELEASE {
            return Ok(Some(false));
        }
        badge.pressed = false;
        badge.bounce.release(now);
        if captured {
            // SAFETY: We still own the capture as checked above.
            unsafe { ReleaseCapture() };
            if hit {
                self.activate_update_badge(now)?;
            }
        }
        Ok(Some(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_visible_idle_update_badge_accepts_activation() {
        let mut session = Session::default();
        let mut badge = UpdateBadge::new(&NotchSettings::default());
        assert!(!session.badge_enabled(None));
        assert!(session.badge_enabled(Some(&badge)));
        badge.installing = true;
        assert!(!session.badge_enabled(Some(&badge)));
        badge.installing = false;
        badge.begin_exit(2.0);
        assert!(!session.badge_enabled(Some(&badge)));
        badge.start_or_defer(5.0, true);
        assert!(session.badge_enabled(Some(&badge)));
        assert_eq!(badge.started, Some(5.0));
        session.badge_transition.begin_exit(10.0, false);
        assert!(!session.badge_enabled(Some(&badge)));
    }

    #[test]
    fn hiding_or_installing_a_badge_disarms_a_captured_press() {
        let mut badge = UpdateBadge::new(&NotchSettings::default());
        badge.pressed = true;
        badge.hover(true, 1.0);
        assert!(disarm_badge(&mut badge, 2.0));
        assert!(!badge.pressed);
        assert!(!disarm_badge(&mut badge, 3.0));
        assert!(!badge.hover(false, 4.0));
    }

    #[test]
    fn drafts_revoke_automatic_work_but_only_committed_settings_enable_it() {
        let mut session = Session::default();
        let mut data = NotchSettings {
            auto_check_updates: true,
            enable_local_only_mode: false,
            include_prerelease_updates: false,
            ..Default::default()
        };
        assert!(!session.configure(&data, false));
        assert!(session.configure(&data, true));
        assert_eq!(session.automatic_channel, Some(false));
        data.include_prerelease_updates = true;
        assert!(session.configure(&data, false));
        assert_eq!(session.automatic_channel, None);
        assert!(session.configure(&data, true));
        assert_eq!(session.automatic_channel, Some(true));
        data.auto_check_updates = false;
        assert!(session.configure(&data, false));
        assert_eq!(session.automatic_channel, None);
        data.auto_check_updates = true;
        assert!(session.configure(&data, true));
        data.enable_local_only_mode = true;
        assert!(session.configure(&data, false));
        assert_eq!(session.automatic_channel, None);
    }
}
