use super::{
    ANCHOR, Frame, Panels, Preview, Result, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, dialogs_win32, frame_clock, spotlight,
};

#[derive(Default)]
pub(super) enum NotchOwner {
    #[default]
    Main,
    Spotlight,
    Returning(SpotlightHandoff),
}

impl NotchOwner {
    pub(super) fn blocks_pointer(&self, message: u32, now: f64) -> bool {
        self.returning(now)
            && matches!(
                message,
                WM_LBUTTONDOWN
                    | WM_LBUTTONUP
                    | WM_RBUTTONDOWN
                    | WM_RBUTTONUP
                    | WM_MOUSEMOVE
                    | WM_MOUSEWHEEL
            )
    }

    fn return_to_main(now: f64, (reduced, blur): (bool, bool)) -> Self {
        if reduced {
            Self::Main
        } else {
            Self::Returning(SpotlightHandoff { started: now, blur })
        }
    }

    pub(super) fn in_spotlight(&self) -> bool {
        matches!(self, Self::Spotlight)
    }

    pub(super) fn returning(&self, now: f64) -> bool {
        matches!(self, Self::Returning(handoff) if handoff.active(now))
    }

    fn cancel_return(&mut self) {
        if matches!(self, Self::Returning(_)) {
            *self = Self::Main;
        }
    }

    pub(super) fn apply_handoff(&mut self, frame: &mut Frame, now: f64) {
        if let Self::Returning(handoff) = self {
            frame.handoff = handoff.sample(now);
            if frame.handoff.is_none() {
                *self = Self::Main;
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct SpotlightHandoff {
    started: f64,
    blur: bool,
}

impl SpotlightHandoff {
    fn sample(self, now: f64) -> Option<(f64, f64)> {
        let dt = now - self.started;
        if !(0.0..500.0).contains(&dt) {
            return None;
        }
        let alpha_t = 1.0 - (1.0 - crate::motion::progress(dt, 225.0)).powi(3);
        let opacity = crate::motion::mix(0.3, 1.0, alpha_t);
        let blur_t = 1.0 - (1.0 - crate::motion::progress(dt, 500.0)).powi(3);
        let blur = if self.blur {
            crate::motion::mix(14.0, 0.0, blur_t)
        } else {
            0.0
        };
        Some((opacity, blur))
    }

    fn active(self, now: f64) -> bool {
        let dt = now - self.started;
        (0.0..500.0).contains(&dt)
    }
}

fn notify_history_cleared(panels: &mut Panels) -> Result<()> {
    while let Some(success) = panels
        .spotlight
        .as_mut()
        .and_then(spotlight::Spotlight::next_history_clear)
    {
        if let Some(dialog) = &mut panels.settings_window {
            dialog.history_cleared(success)?;
        }
    }
    Ok(())
}

fn confirm_spotlight(
    window: &mut Preview,
    session: u64,
    title: String,
    message: &str,
) -> Result<()> {
    let options = crate::dialogs::Options {
        title,
        danger: true,
        ..Default::default()
    };
    let dialog = crate::dialogs::Confirmation::new(
        &window.surface.renderer.locale,
        message,
        options,
        window.reduced_motion,
    )
    .with_fps(frame_clock::dialog_fps(
        &window.view.settings,
        Some(window.clock.refresh),
    ));
    let colors = crate::settings_view::dialog_palette(&window.view.settings.accent_color);
    let confirmed = dialogs_win32::confirm(window.hwnd, dialog, colors);
    window.reset_inspector_turn_after_modal();
    if let Some(host) = &mut window.panels.spotlight {
        host.confirm(session, confirmed)?;
    }
    Ok(())
}

fn transfer_spotlight_background(window: &mut Preview, redraw: bool) -> Result<()> {
    let Some(host) = &mut window.panels.spotlight else {
        return Ok(());
    };
    if window
        .view
        .settings
        .notch_style
        .eq_ignore_ascii_case("liquidglass")
    {
        if let Some(plate) = window.surface.renderer.replace_glass(None) {
            host.set_opening_glass(plate)?;
        }
        return Ok(());
    }
    if redraw {
        let frame = window.view.frame(window.panels.last_now);
        let time = window.clock.widget_time(&frame, &window.view);
        window.surface.draw((&frame, &window.view), &time, false)?;
    }
    host.set_open_snapshot(Some(window.surface.renderer.surface.clone()));
    Ok(())
}

fn handle_spotlight_opened(window: &mut Preview) -> Result<()> {
    let same_monitor = window
        .panels
        .spotlight
        .as_ref()
        .is_none_or(spotlight::Spotlight::morphs_from_notch);
    window.gesture_input().cancel_gesture();
    window.hover.cancel();
    let thumb_reset = window
        .thumb_hover
        .cancel(&mut window.view, window.panels.last_now);
    let shell_reset = window.view.reset_shell_effects();
    window.panels.tooltip.hide_now();
    window.panels.notch.cancel_return();
    window.status_menus().close_status_menus();
    if same_monitor {
        if !window.reduced_motion {
            transfer_spotlight_background(window, thumb_reset || shell_reset)?;
        }
        window.panels.notch = NotchOwner::Spotlight;
        window.workers.glass.pause(&mut window.surface.renderer);
        if let Some(position) = ANCHOR.get() {
            window.surface.show_at(window.hwnd, position, 0)?;
        }
    }
    Ok(())
}

fn apply_spotlight_event(window: &mut Preview, event: spotlight::Event, now: f64) -> Result<bool> {
    use spotlight::Event;
    match event {
        Event::Opened => {
            handle_spotlight_opened(window)?;
            Ok(false)
        }
        Event::Closed => {
            window.panels.notch = NotchOwner::Main;
            Ok(true)
        }
        Event::ReturnHandoff => {
            window.panels.notch = NotchOwner::return_to_main(
                now,
                (
                    window.reduced_motion,
                    window.view.settings.enable_blur_effects,
                ),
            );
            Ok(true)
        }
        Event::Confirm {
            session,
            title,
            message,
        } => {
            confirm_spotlight(window, session, title, &message)?;
            Ok(false)
        }
    }
}

pub(super) fn drain_events(window: &mut Preview, now: f64) -> Result<bool> {
    notify_history_cleared(&mut window.panels)?;
    let mut redraw = false;
    while let Some(event) = window
        .panels
        .spotlight
        .as_mut()
        .and_then(spotlight::Spotlight::next_event)
    {
        redraw |= apply_spotlight_event(window, event, now)?;
    }
    Ok(redraw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_return_releases_ownership_and_can_be_interrupted() {
        let mut owner = NotchOwner::Spotlight;
        owner.cancel_return();
        assert!(owner.in_spotlight());
        owner = NotchOwner::return_to_main(100.0, (false, true));
        assert!(!owner.in_spotlight());
        assert!(owner.returning(100.0));
        assert!(!owner.returning(600.0));
        owner.cancel_return();
        assert!(matches!(owner, NotchOwner::Main));
        assert!(matches!(
            NotchOwner::return_to_main(100.0, (true, true)),
            NotchOwner::Main
        ));
    }

    #[test]
    fn returning_notch_blocks_only_pointer_messages_until_the_last_frame() {
        let owner = NotchOwner::return_to_main(100.0, (false, false));
        for message in [
            WM_LBUTTONDOWN,
            WM_LBUTTONUP,
            WM_RBUTTONDOWN,
            WM_RBUTTONUP,
            WM_MOUSEMOVE,
            WM_MOUSEWHEEL,
        ] {
            assert!(!owner.blocks_pointer(message, 99.0));
            assert!(owner.blocks_pointer(message, 100.0));
            assert!(owner.blocks_pointer(message, 599.0));
            assert!(!owner.blocks_pointer(message, 600.0));
        }
        assert!(!owner.blocks_pointer(super::super::WM_KEYDOWN, 200.0));
        let reduced = NotchOwner::return_to_main(100.0, (true, true));
        assert!(!reduced.blocks_pointer(WM_LBUTTONDOWN, 100.0));
    }

    #[test]
    fn spotlight_handoff_fades_blurs_and_expires_after_500ms() {
        let handoff = SpotlightHandoff {
            started: 100.0,
            blur: true,
        };
        assert!(handoff.active(100.0));
        let (a0, b0) = handoff.sample(100.0).unwrap();
        assert!((a0 - 0.3).abs() < 1e-6 && (b0 - 14.0).abs() < 1e-6);
        let (a1, b1) = handoff.sample(325.0).unwrap();
        assert!((a1 - 1.0).abs() < 1e-6 && b1 > 0.0 && b1 < 14.0);
        assert!(handoff.sample(600.0).is_none());
        assert!(!handoff.active(600.0));
        let no_blur = SpotlightHandoff {
            started: 0.0,
            blur: false,
        };
        assert_eq!(no_blur.sample(50.0).unwrap().1, 0.0);
    }
}
