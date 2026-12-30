use super::{CompactThumbHover, MainView, NotchView, Preview, RELEASE, Surface, wheel_delta};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
        WindowsAndMessaging::{MSG, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL},
    },
};

pub(crate) struct VolumeCapture(HWND);

impl VolumeCapture {
    pub(crate) fn begin(hwnd: HWND) -> Option<Self> {
        // SAFETY: The pointer event came from this thread's own live HWND.
        unsafe {
            SetCapture(hwnd);
            if GetCapture() == hwnd {
                Some(Self(hwnd))
            } else {
                None
            }
        }
    }
}

impl Drop for VolumeCapture {
    fn drop(&mut self) {
        // SAFETY: Capture is thread-local and could already have moved to another HWND.
        unsafe {
            if GetCapture() == self.0 {
                ReleaseCapture();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VolumeKeyAction {
    Step(i16),
    Absolute(u8),
}

pub(super) fn ends_volume_drag(msg: &MSG) -> bool {
    matches!(msg.message, WM_LBUTTONUP | RELEASE)
        || (msg.message == WM_MOUSEMOVE && msg.wParam & 1 == 0)
}

pub(super) fn volume_key_action(vk: u16, rtl: bool) -> Option<VolumeKeyAction> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
    };
    let dir = if rtl { -1 } else { 1 };
    match vk {
        VK_LEFT => Some(VolumeKeyAction::Step(-120 * dir)),
        VK_RIGHT => Some(VolumeKeyAction::Step(120 * dir)),
        VK_DOWN => Some(VolumeKeyAction::Step(-120)),
        VK_UP => Some(VolumeKeyAction::Step(120)),
        VK_NEXT => Some(VolumeKeyAction::Step(-240)),
        VK_PRIOR => Some(VolumeKeyAction::Step(240)),
        VK_HOME => Some(VolumeKeyAction::Absolute(0)),
        VK_END => Some(VolumeKeyAction::Absolute(100)),
        _ => None,
    }
}

pub(super) struct VolumeInput<'a> {
    hwnd: HWND,
    view: &'a mut MainView,
    surface: &'a Surface,
    thumb_hover: &'a mut CompactThumbHover,
    tracking: bool,
    reduced_motion: bool,
    probe: bool,
}

impl VolumeInput<'_> {
    fn submit_step(&mut self, before: Option<i32>, job: crate::volume::Job) {
        if self.view.volume.active_ticks() != before {
            crate::sounds::play(
                &self.view.settings,
                vnotch_core::audio::InteractionCue::Slider,
            );
        }
        self.view.music.cancel_peek();
        self.view.volume.submit(
            self.hwnd as isize,
            &self.view.playback.snapshot.source_app_id,
            job,
        );
        self.thumb_hover.cancel_enter();
    }

    pub(super) fn apply_volume_key(
        &mut self,
        action: VolumeKeyAction,
        now: f64,
        ticks: i64,
    ) -> Option<bool> {
        if self.view.target() != NotchView::Compact
            || !self.view.volume.active(now)
            || self.view.running()
        {
            return None;
        }
        let app = &self.view.playback.snapshot.source_app_id;
        if self.probe || app.is_empty() {
            return Some(false);
        }
        self.view.volume.reduced = self.reduced_motion;
        let before = self.view.volume.active_ticks();
        let job = match action {
            VolumeKeyAction::Step(delta) => {
                let Some(job) = self.view.volume.wheel(delta, ticks, now) else {
                    return Some(false);
                };
                job
            }
            VolumeKeyAction::Absolute(pct) => {
                self.view
                    .volume
                    .drag((14.0 + f64::from(pct), 128.0), false, now)
            }
        };
        self.submit_step(before, job);
        Some(true)
    }

    pub(super) fn volume_input(&mut self, msg: &MSG, now: f64, ticks: i64) -> Option<bool> {
        if self.view.volume.dragging() && ends_volume_drag(msg) {
            // SAFETY: A delayed capture-change message may refer to a preceding gesture.
            if msg.message == RELEASE && unsafe { GetCapture() } == self.hwnd {
                return Some(false);
            }
            self.view.volume.release(now);
            return Some(true);
        }
        if self.view.target() != NotchView::Compact || self.view.completing() {
            return None;
        }
        if msg.message == WM_MOUSEWHEEL {
            return Some(self.volume_wheel(wheel_delta(msg.wParam), ticks, now));
        }
        if msg.message != WM_LBUTTONDOWN
            && !(msg.message == WM_MOUSEMOVE && self.view.volume.dragging())
        {
            return None;
        }
        if self.view.volume.active(now) && !self.probe && self.drag_volume(msg, now) {
            return Some(true);
        }
        if msg.message == WM_LBUTTONDOWN {
            self.view.volume.suppress(ticks);
        }
        None
    }

    fn volume_wheel(&mut self, delta: i16, ticks: i64, now: f64) -> bool {
        self.view.wheel(delta, now);
        let app = &self.view.playback.snapshot.source_app_id;
        if self.probe
            || self.view.settings.enable_hover_expand
            || self.tracking
            || !self.view.music.active()
            || !self
                .view
                .accepts_device(vnotch_core::platform::CompactPillSlot::Volume, now)
            || app.is_empty()
        {
            return false;
        }
        self.view.volume.reduced = self.reduced_motion;
        let before = self.view.volume.active_ticks();
        let Some(job) = self.view.volume.wheel(delta, ticks, now) else {
            return false;
        };
        self.submit_step(before, job);
        true
    }

    fn drag_volume(&mut self, msg: &MSG, now: f64) -> bool {
        let frame = self.view.frame(now);
        let (x, y) = self
            .surface
            .notch_point(msg.lParam, frame.width, self.view.island);
        let inside =
            (14.0..=frame.width - 14.0).contains(&x) && (y - frame.height * 0.5).abs() <= 20.0;
        if !self.view.volume.dragging()
            && (msg.message != WM_LBUTTONDOWN || !inside || !self.view.volume.begin_drag(self.hwnd))
        {
            return false;
        }
        let rtl =
            vnotch_core::i18n::is_rtl_culture(&self.surface.renderer.locale.current_culture());
        let before = self.view.volume.active_ticks();
        let job = self.view.volume.drag((x, frame.width), rtl, now);
        if self.view.volume.active_ticks() != before {
            crate::sounds::play(
                &self.view.settings,
                vnotch_core::audio::InteractionCue::Slider,
            );
        }
        self.view.volume.submit(
            self.hwnd as isize,
            &self.view.playback.snapshot.source_app_id,
            job,
        );
        true
    }

    pub(super) fn refresh_volume(&mut self, now: f64) -> bool {
        let volume = self.view.volume.receive(
            self.hwnd as isize,
            &self.view.playback.snapshot.source_app_id,
            now,
        );
        if volume && self.view.volume.active(now) {
            self.thumb_hover.cancel_enter();
        }
        volume
    }
}

impl Preview {
    pub(super) fn volume_controls(&mut self) -> VolumeInput<'_> {
        VolumeInput {
            hwnd: self.hwnd,
            view: &mut self.view,
            surface: &self.surface,
            thumb_hover: &mut self.thumb_hover,
            tracking: self.gestures.tracking(),
            reduced_motion: self.reduced_motion,
            probe: self.probe,
        }
    }
}
