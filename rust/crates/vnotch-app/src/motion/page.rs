use super::effects::MotionMode;
use super::expansion::{self, Expansion};
use super::page_motion::{PageCurve, PageSwitch};
use super::{Frame, SHELL_DURATION};
use vnotch_core::VnCoreError;
use vnotch_core::platform::{NotchTransitionCoordinator, NotchView};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Transition {
    Shell,
    Page,
}

pub(super) struct PageTransition {
    coordinator: NotchTransitionCoordinator,
    pub(super) kind: Transition,
    pub(super) from: Frame,
    pub(super) started: f64,
    curve: PageCurve,
}

impl PageTransition {
    pub(super) fn state(&self) -> (NotchView, bool) {
        let state = self.coordinator.snapshot();
        (state.target_view, state.is_transition_active)
    }

    pub(super) fn request(&mut self, target: NotchView, reason: &str) -> bool {
        self.coordinator.request_view(target, reason, false).won
    }

    pub(super) fn expanded(&self) -> bool {
        self.coordinator.is_expanded()
    }

    pub(super) fn set_kind(&mut self, previous: NotchView, target: NotchView) {
        self.kind = if previous != NotchView::Compact && target != NotchView::Compact {
            Transition::Page
        } else {
            Transition::Shell
        };
    }

    pub(super) fn running(&self) -> bool {
        self.coordinator.snapshot().is_transition_active
    }

    pub(super) fn new(from: &Frame) -> Result<Self, VnCoreError> {
        let curve = PageCurve::new()?;
        Ok(Self {
            coordinator: NotchTransitionCoordinator::new(),
            kind: Transition::Shell,
            from: *from,
            started: 0.0,
            curve,
        })
    }

    pub(super) fn target(&self) -> NotchView {
        self.coordinator.snapshot().target_view
    }

    pub(super) fn complete_if_due(&mut self, elapsed: f64, duration: f64) -> bool {
        if !self.running() || elapsed < duration {
            return false;
        }
        self.coordinator
            .complete_transition(self.coordinator.snapshot().active_transition_id);
        true
    }

    pub(super) fn duration(
        &self,
        opening: bool,
        motion: MotionMode,
        completion: Option<f64>,
    ) -> f64 {
        if motion == MotionMode::Reduced {
            return 0.0;
        }
        if opening && self.kind == Transition::Shell && self.target() != NotchView::AiUsage {
            576.0
        } else if self.from.page == NotchView::AiUsage && self.target() == NotchView::Media {
            400.0
        } else if self.target() == NotchView::AiUsage {
            620.0
        } else if completion.is_some() {
            420.0
        } else {
            SHELL_DURATION
        }
    }

    pub(super) fn sample(
        &self,
        ((opening, elapsed, duration), shell): ((bool, f64, f64), (bool, bool)),
        ((compact, completion), navigation): (
            (&Frame, Option<f64>),
            &crate::navigation::Navigation,
        ),
        (usage_elapsed, bounds): (impl FnOnce() -> f64, impl FnOnce() -> (f64, f64)),
    ) -> Frame {
        let expansion = Expansion {
            from: &self.from,
            curve: &self.curve,
        };
        let mut frame = if self.kind == Transition::Page {
            let timing = (elapsed, usage_elapsed());
            let size = bounds();
            PageSwitch {
                from: &self.from,
                curve: &self.curve,
                target: self.target(),
            }
            .switch_page(timing, size, (shell.0, navigation))
        } else if opening && self.target() == NotchView::Timer && self.from.completion_ms.is_some()
        {
            expansion.restart(elapsed, shell)
        } else if opening && self.target() != NotchView::Media {
            expansion.reopen_page((elapsed, usage_elapsed()), shell, (self.target(), bounds))
        } else if opening {
            expansion.reveal(elapsed, shell)
        } else if elapsed >= duration {
            *compact
        } else {
            expansion::collapse(&self.from, elapsed, compact, completion)
        };
        expansion::animate_idle(&self.from, &mut frame, elapsed, opening);
        frame
    }
}

pub(super) fn bounds(
    target: NotchView,
    (tray_width, island): (f64, bool),
    (from, usage_height): (&Frame, impl FnOnce() -> f64),
    (mixer, now): (&crate::mixer::Mixer, f64),
) -> (f64, f64) {
    match target {
        NotchView::Secondary => (tray_width, 268.0),
        NotchView::Camera => (520.0, 328.0),
        NotchView::Notes => crate::notes_view::SIZE,
        NotchView::AiUsage => (480.0, usage_height()),
        NotchView::Timer => (600.0, 376.0),
        NotchView::AudioMixer => (super::MIXER_WIDTH, mixer.height(now)),
        _ => (from.expanded_width(), if island { 154.0 } else { 147.0 }),
    }
}

pub(super) fn transition(view: &mut super::MainView, now: f64) -> Frame {
    let opening = view.pages.expanded();
    sync_media_width(view, now);
    if !view.running() && !opening {
        return view.compact;
    }
    let elapsed = (now - view.pages.started).max(0.0);
    let duration = view
        .pages
        .duration(opening, view.motion_mode, view.completion.started);
    let sample_elapsed = if view.reduced() { 10_000.0 } else { elapsed };
    finish_transition(view, (elapsed, duration), opening, now);
    view.pages.sample(
        (
            (opening, sample_elapsed, duration),
            (view.island, view.cover.flying.is_some()),
        ),
        ((&view.compact, view.completion.started), &view.navigation),
        (
            || super::usage::elapsed(sample_elapsed, view.reduced(), &view.settings),
            || {
                bounds(
                    view.target(),
                    (view.tray.width, view.island),
                    (&view.pages.from, || {
                        crate::usage_view::expanded_height(view)
                    }),
                    (&view.mixer, view.pages.started + sample_elapsed),
                )
            },
        ),
    )
}

fn finish_transition(
    view: &mut super::MainView,
    (elapsed, duration): (f64, f64),
    opening: bool,
    now: f64,
) {
    if view.pages.complete_if_due(elapsed, duration) && !opening {
        view.compact.reset_chrome();
        if super::shell::ShellMotion::uses_glass(&view.settings)
            && view.music.active()
            && !view.reduced()
        {
            view.shell.glass_shadow_start = Some(now);
        }
    }
}

fn sync_media_width(view: &mut super::MainView, now: f64) {
    if view.target() == NotchView::Media {
        let widget = view.compact.effective_media_widget(&view.playback);
        let motion = (view.running(), view.reduced());
        view.shell.sync_lyrics_width(
            (&mut view.pages.from.widget, widget),
            (now, view.last_now),
            motion,
        );
    }
}
