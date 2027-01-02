use crate::camera::Camera;
use crate::media::Playback;
use crate::mixer::Mixer;
use crate::notes::Notes;
use crate::timer::Timer;
use vnotch_core::platform::NotchView;

struct PageChange {
    previous: NotchView,
    target: NotchView,
    now: f64,
    reduced: bool,
}

impl PageChange {
    fn switch_content(
        &self,
        (notes, timer): (&mut Notes, &mut Timer),
        (mixer, playback, camera): (&mut Mixer, &mut Playback, &mut Camera),
    ) {
        let (previous, target, now) = (self.previous, self.target, self.now);
        if target == NotchView::Notes {
            notes.leaving = false;
        } else if previous == NotchView::Notes {
            notes.begin_exit(now);
        }
        if previous == NotchView::Timer && target != previous {
            timer.cancel();
        }
        if previous == NotchView::AudioMixer {
            mixer.reset(now);
        }
        if previous == NotchView::Media && target != NotchView::Media {
            playback.leave_page(now, self.reduced);
        }
        if target == NotchView::Camera && previous != target {
            *camera = crate::camera::Camera::default();
            camera.set_reduced(self.reduced);
        } else if previous == NotchView::Camera && previous != target {
            camera.detach(now);
        }
    }

    fn enter(&self, timer: &mut Timer, mixer: &mut Mixer, reason: &str) {
        let (previous, target, now) = (self.previous, self.target, self.now);
        if target == NotchView::AudioMixer {
            mixer.enter(previous == NotchView::Compact, now);
        }
        if target == NotchView::Timer {
            let animate_at = (reason != "CountdownRestart" && !self.reduced).then_some(now);
            timer.begin_unfold(previous == NotchView::Compact, animate_at);
        }
    }
}

pub(super) fn navigate(view: &mut super::MainView, target: NotchView, now: f64, reason: &str) {
    if view.completing() && reason != "CountdownRestart" {
        if target == NotchView::Compact {
            return;
        }
        view.completion.dismiss(&mut view.completion_actions);
    }
    let from = prepare_navigation(view, target, now);
    let previous = view.target();
    if !view.pages.request(target, reason) {
        return;
    }
    activate_tabs(view, previous, target, now);
    let change = PageChange {
        previous,
        target,
        now,
        reduced: view.reduced(),
    };
    change.switch_content(
        (&mut view.notes, &mut view.timer),
        (&mut view.mixer, &mut view.playback, &mut view.camera),
    );
    view.controls.reset();
    view.effects.reset_usage();
    view.pages.from = from;
    change.enter(&mut view.timer, &mut view.mixer, reason);
    view.pages.set_kind(previous, target);
    if view.pages.kind == super::page::Transition::Shell
        && super::shell::ShellMotion::uses_glass(&view.settings)
    {
        view.shell.glass_shadow_start = None;
    }
    view.pages.started = now;
}

fn activate_tabs(view: &mut super::MainView, previous: NotchView, target: NotchView, now: f64) {
    let timing = (now, view.reduced());
    view.tabs
        .activate(&mut view.navigation, (previous, target), timing);
    view.compact_motion.hover.reset();
    view.cover.navigate(
        (previous, target, now),
        (&mut view.music, &mut view.playback.artwork),
        (
            view.motion_mode,
            view.completion.started.is_some(),
            view.island,
            view.compact.height,
        ),
    );
}

fn prepare_navigation(view: &mut super::MainView, target: NotchView, now: f64) -> super::Frame {
    view.music.cancel_peek();
    view.music.snap_thumbnail_hover_off();
    let mut from = view.frame(now);
    from.remove_shell_bounce();
    view.shell
        .settle_bounce_on_navigate(target, (now, view.reduced()), &view.music.spring);
    view.volume.dismiss();
    from.volume = None;
    view.preview_music = false;
    view.notification = None;
    view.compact_motion.restore = None;
    view.completion.restore = None;
    view.shell.cancel_resize();
    view.device = None;
    from
}

pub(super) fn advance_content(
    (frame, from): (&mut super::Frame, &mut super::Frame),
    (camera, mixer): (&mut Camera, &mut Mixer),
    (target, now): (NotchView, f64),
) {
    if target == NotchView::Camera {
        frame.camera_time = now;
    } else if frame.camera_alpha == 0.0 && from.camera_alpha > 0.0 {
        *camera = Camera::default();
        from.camera_alpha = 0.0;
        from.camera_time = 0.0;
    }
    if frame.mixer_alpha > 0.0 {
        frame.mixer_time = now;
        mixer.advance(now);
    }
}
