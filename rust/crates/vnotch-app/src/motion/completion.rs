use super::{Curve, Frame, RestorePose, SoftSpring, exponential, mix, progress};
use crate::timer_view::CompletionActions;

#[derive(Default)]
pub(super) struct CompletionMotion {
    pub(super) started: Option<f64>,
    pub(super) restore: Option<f64>,
}

impl CompletionMotion {
    pub(super) fn ready(
        &self,
        actions: &CompletionActions,
        pages: &super::page::PageTransition,
        (now, reduced): (f64, bool),
    ) -> bool {
        self.started.is_some_and(|start| reduced || now >= start)
            && !pages.running()
            && !actions.exiting()
    }

    pub(super) fn begin(&mut self, actions: &mut CompletionActions, now: f64, reduced: bool) {
        *actions = CompletionActions::default();
        self.started = Some(if reduced { now } else { now + 420.0 });
    }

    pub(super) fn dismiss(&mut self, actions: &mut CompletionActions) {
        self.started = None;
        *actions = CompletionActions::default();
    }

    pub(super) fn reduce(&mut self, actions: &mut CompletionActions, entering: bool) {
        if actions.exiting() {
            self.dismiss(actions);
        } else if entering {
            let pressed = actions.pressed;
            *actions = CompletionActions::default();
            actions.pressed = pressed;
        }
    }

    pub(super) fn finish_if_due(
        &mut self,
        actions: &mut CompletionActions,
        music: &mut crate::compact_music::Music,
        (now, reduced): (f64, bool),
    ) {
        if !actions.finished(now) {
            return;
        }
        let restart = actions.is_restart_exit();
        self.dismiss(actions);
        if !restart {
            if !reduced {
                self.restore = Some(now);
            }
            music.trigger_thumbnail_reveal(now, reduced);
        }
    }

    pub(super) fn apply_restore(
        &mut self,
        frame: &mut Frame,
        (now, valid): (f64, bool),
        spring: &SoftSpring,
    ) {
        frame.completion_restore = None;
        let Some(start) = self.restore else {
            return;
        };
        let dt = now - start;
        if !valid || dt >= 300.0 {
            self.restore = None;
            return;
        }
        let t = progress(dt, 300.0);
        let pose = RestorePose {
            scale: mix(0.88, 1.0, spring.ease_out(t)),
            y: mix(-6.0, 0.0, exponential(t, 6.0)),
            alpha: Curve::CubicOut.sample(t),
        };
        frame.completion_restore = Some(pose);
        frame.idle_alpha *= pose.alpha;
        frame.idle_scale *= pose.scale;
    }
}
