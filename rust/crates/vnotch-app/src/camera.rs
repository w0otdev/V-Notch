//! The Win32 preview uses the M13 local event queue, independent of the WPF dispatcher.
use super::motion::{HoverFade, PressBounce, exponential, mix, progress};
use std::io::Write;
use std::sync::Arc;
use vnotch_core::VnCoreError;
use vnotch_core::webcam::{DEFAULT_PREVIEW_MAX_HEIGHT, DEFAULT_PREVIEW_MAX_WIDTH, WebcamFrameKind};
use vnotch_rust::sys::webcam::CaptureStartConfig;
use vnotch_rust::sys::webcam::{WebcamCaptureEngine, WebcamEventSink, WebcamSessionEvent};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_selection_preserves_source_group_identity() {
        assert_eq!(capture_config("").device_id, None);
        assert_eq!(
            capture_config("device-A").device_id.as_deref(),
            Some("device-A")
        );
    }

    #[test]
    fn idle_tab_and_late_frame_keep_device_closed() {
        let mut camera = Camera::default();
        assert!(!camera.poll(0.0));
        assert!(camera.engine.is_none());
        assert!(camera.show_frame(7, (2, 2), 0.0).is_ok());
        assert!(camera.image().is_none());
        assert!(!camera.polling());
    }

    #[test]
    fn interrupted_zoom_freezes_the_last_frame_and_releases_pixels() {
        let mut camera = Camera::default();
        camera.sample(vec![10; 16], (2, 2), 100.0).unwrap();
        let halfway = camera.pose(161.0);
        assert!(halfway.alpha > 0.0 && halfway.alpha < 1.0);
        camera.stop(161.0);
        assert_eq!(camera.pose(420.0), halfway);
        assert!(camera.pose(490.0).alpha < halfway.alpha);
        camera.poll(581.0);
        assert!(camera.image().is_none());
        assert!(!camera.polling());
        assert_eq!(camera.pose(581.0), Pose::hidden());
        assert_eq!(camera.bgra.capacity(), 0);
    }

    #[test]
    fn leaving_during_stop_never_restores_the_full_camera_image() {
        let mut camera = Camera::default();
        camera.sample(vec![7; 16], (2, 2), 0.0).unwrap();
        camera.stop(500.0);
        let transition = camera.pose(862.0);
        assert!(transition.alpha > 0.0 && transition.alpha < 1.0);
        camera.detach(862.0);
        assert!(!camera.polling());
        assert_eq!(camera.pose(970.0), transition);
    }

    #[test]
    fn old_events_and_bad_dimensions_cannot_replace_current_frame() {
        let mut camera = Camera::default();
        camera.sample(vec![6; 24], (3, 2), 0.0).unwrap();
        camera.show_frame(2, (1, 1), 40.0).unwrap();
        assert!(camera.show_frame(1, (4, 2), 45.0).is_err());
        assert!(camera.show_frame(1, (-4, 2), 50.0).is_err());
        assert!(camera.show_frame(1, (i32::MAX, i32::MAX), 50.0).is_err());
        assert_eq!(camera.image().unwrap().1, (3, 2));
        camera.show_frame(1, (2, 2), 65.0).unwrap();
        assert_eq!(camera.image().unwrap().1, (2, 2));
        assert_eq!(camera.pose(380.0).alpha, 1.0);
        camera.detach(380.0);
        camera.show_frame(1, (1, 1), 400.0).unwrap();
        assert_eq!(camera.image().unwrap().1, (2, 2));
        assert!(!camera.polling());
        camera.reset();
        assert!(camera.image().is_none());
        assert_eq!(camera.bgra.capacity(), 0);
    }

    #[test]
    fn camera_hover_and_press_feedback_settle_to_idle() {
        let mut camera = Camera::default();
        assert!(camera.set_hover(true, (10.0, false)));
        assert!(camera.animating(85.0));
        assert!(camera.feedback(85.0).0 > 0.5);
        camera.trigger_press(100.0, false);
        assert!(camera.feedback(180.0).1 < 0.96);
        assert!(camera.set_hover(false, (200.0, false)));
        assert!(!camera.animating(500.0));
        let (hover, scale) = camera.feedback(500.0);
        assert!(hover.abs() < 1e-9 && (scale - 1.0).abs() < 1e-9);
    }

    #[test]
    fn enabling_reduced_motion_finishes_pending_zoom_feedback_and_exit() {
        let mut camera = Camera::default();
        camera.sample(vec![7; 16], (2, 2), 0.0).unwrap();
        camera.set_hover(true, (10.0, false));
        camera.trigger_press(20.0, false);
        camera.set_reduced(true);
        assert_eq!(camera.feedback(60.0), (1.0, 1.0));
        assert!(!camera.animating(60.0));
        camera.set_reduced(false);
        assert_eq!(camera.pose(80.0).alpha, 1.0);
        camera.show_frame(1, (2, 2), 85.0).unwrap();
        assert_eq!(camera.pose(85.0).alpha, 1.0);
        assert!(camera.image().is_some());
        camera.stop(90.0);
        camera.trigger_press(95.0, false);
        assert_eq!(camera.feedback(175.0).1, 1.0);
        camera.set_reduced(true);
        assert!(camera.image().is_none());
        assert!(!camera.polling());
    }

    #[test]
    fn reduced_motion_snaps_camera_morph_in_and_stop_immediately() {
        let mut camera = Camera::default();
        camera.set_reduced(true);
        camera.sample(vec![10; 16], (2, 2), 100.0).unwrap();
        let shown = camera.pose(100.0);
        assert_eq!(shown.alpha, 1.0);
        assert_eq!(shown.zoom, 1.0);
        assert_eq!(shown.overlay, 0.0);
        assert_eq!(shown.blur, 0.0);
        assert!(!camera.animating(100.0));
        camera.stop(120.0);
        assert!(camera.image().is_none());
        assert!(!camera.polling());
        assert_eq!(camera.pose(120.0), Pose::hidden());
        assert!(camera.reduced);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub alpha: f64,
    pub zoom: f64,
    pub overlay: f64,
    pub blur: f64,
}

impl Pose {
    fn hidden() -> Self {
        Self {
            alpha: 0.0,
            zoom: 1.06,
            overlay: 1.0,
            blur: 16.0,
        }
    }
}

fn capture_config(device: &str) -> CaptureStartConfig {
    CaptureStartConfig {
        device_id: (!device.is_empty()).then(|| device.to_owned()),
        ..CaptureStartConfig::default()
    }
}

#[derive(Default)]
pub struct Camera {
    engine: Option<Arc<WebcamCaptureEngine>>,
    generation: Option<u64>,
    bgra: Vec<u8>,
    size: (u32, u32),
    first: Option<f64>,
    exit: Option<(f64, Pose)>,
    frozen: Option<Pose>,
    hover: HoverFade,
    bounce: PressBounce,
    reduced: bool,
    pub failed: bool,
}

impl Camera {
    pub fn set_reduced(&mut self, reduced: bool) {
        if self.reduced == reduced {
            return;
        }
        self.reduced = reduced;
        if reduced && self.exit.is_some() {
            self.reset();
        } else if reduced {
            self.bounce = PressBounce::default();
            let hovered = self.hover.value(f64::INFINITY) > 0.0;
            self.hover.reset();
            self.hover.set(hovered, (0.0, true));
            self.first = None;
        }
    }

    pub fn set_hover(&mut self, active: bool, (now, reduced): (f64, bool)) -> bool {
        self.set_reduced(reduced);
        self.hover.set(active, (now, reduced))
    }

    fn switching(&self) -> bool {
        self.exit.is_some()
            || self.engine.as_ref().is_some_and(|engine| {
                let state = engine.state_snapshot();
                state.is_starting() || state.is_stopping()
            })
    }

    pub fn hold(&mut self, point: (f64, f64), now: f64, reduced: bool) {
        self.set_reduced(reduced);
        if !self.switching() {
            self.bounce.hold(now, 0.94, reduced);
            self.bounce.drag(point);
        }
    }

    pub fn drag(&mut self, point: (f64, f64)) -> bool {
        self.bounce.drag(point)
    }

    pub fn release(&mut self, now: f64) {
        self.bounce.release(now);
    }

    pub fn overlay_transform(&self, now: f64) -> crate::motion::ButtonTransform {
        let lift = if self.failed { 0.06 } else { 0.08 };
        crate::motion::ButtonTransform {
            scale: self.bounce.scale(now, 1.0 + lift * self.hover.spring(now)),
            offset: self.bounce.offset(now),
        }
    }

    pub fn trigger_press(&mut self, now: f64, reduced: bool) {
        self.set_reduced(reduced);
        if self.switching() {
            self.release(now);
            return;
        }
        self.bounce.trigger(now, 0.94, reduced);
    }

    pub fn feedback(&self, now: f64) -> (f64, f64) {
        (self.hover.value(now), self.bounce.scale(now, 1.0))
    }

    pub fn animating(&self, now: f64) -> bool {
        self.hover.animating(now)
            || self.bounce.animating(now)
            || (!self.reduced && self.first.is_some_and(|start| now < start + 380.0))
            || self.exit.is_some_and(|(start, _)| now < start + 420.0)
    }
    fn exit_pose(from: Pose, elapsed: f64) -> Pose {
        let fade = exponential(progress(elapsed - 302.4, 117.6), 6.0);
        Pose {
            alpha: mix(from.alpha, 0.0, fade),
            zoom: mix(from.zoom, 1.04, fade),
            overlay: mix(
                from.overlay,
                1.0,
                exponential(progress(elapsed - 277.2, 142.8), 6.0),
            ),
            blur: mix(
                from.blur,
                16.0,
                exponential(progress(elapsed - 294.0, 126.0), 6.0),
            ),
        }
    }

    pub fn pose(&self, now: f64) -> Pose {
        if let Some(pose) = self.frozen {
            return pose;
        }
        if let Some((time, from)) = self.exit {
            return Self::exit_pose(from, now - time);
        }
        if self.size.0 == 0 {
            return Pose::hidden();
        }
        let Some(time) = self.first else {
            return Pose {
                alpha: 1.0,
                zoom: 1.0,
                overlay: 0.0,
                blur: 0.0,
            };
        };
        let elapsed = now - time;
        let fade = exponential(progress(elapsed, 380.0), 6.0);
        Pose {
            alpha: fade,
            zoom: mix(1.06, 1.0, fade),
            overlay: (1.0 - progress(elapsed - 40.0, 320.0)).powi(2),
            blur: 16.0 * (1.0 - fade),
        }
    }

    pub fn toggle(&mut self, now: f64, device: &str) {
        if self.switching() {
            return;
        }
        if self.engine.is_some() {
            self.stop(now);
            return;
        }
        let engine = Arc::new(WebcamCaptureEngine::new(WebcamEventSink::new_local()));
        self.failed = false;
        match engine.start(capture_config(device)) {
            Ok(generation) => {
                self.generation = Some(generation);
                self.engine = Some(engine);
            }
            Err(err) => self.fail(&err),
        }
    }

    pub fn polling(&self) -> bool {
        self.engine.is_some() || self.exit.is_some()
    }

    pub fn stop(&mut self, now: f64) {
        if self.reduced {
            self.reset();
            return;
        }
        self.exit = Some((now, self.pose(now)));
        self.generation = None;
        if let Some(engine) = self.engine.take() {
            engine.stop(1);
        }
    }

    // Stop immediately when leaving the tab, retaining only the last frame during the slide.
    pub fn detach(&mut self, now: f64) {
        self.frozen = Some(self.pose(now));
        self.generation = None;
        self.exit = None;
        if let Some(engine) = self.engine.take() {
            engine.stop(0);
        }
    }

    pub fn reset(&mut self) {
        let reduced = self.reduced;
        if let Some(engine) = self.engine.take() {
            engine.stop(0);
        }
        *self = Self::default();
        self.reduced = reduced;
    }

    fn fail(&mut self, error: &dyn std::fmt::Display) {
        let _ = writeln!(std::io::stderr().lock(), "Camera preview: {error}");
        let reduced = self.reduced;
        *self = Self::default();
        self.reduced = reduced;
        self.failed = true;
    }

    pub fn poll(&mut self, now: f64) -> bool {
        if let Some((start, _)) = self.exit {
            if now - start >= 420.0 {
                self.reset();
            }
            return true;
        }
        let Some(engine) = self.engine.as_ref().map(Arc::clone) else {
            return false;
        };
        let mut ready = false;
        for event in engine.drain_local_events(16) {
            match event {
                WebcamSessionEvent::Failed {
                    generation,
                    message,
                } if Some(generation) == self.generation => {
                    self.fail(&message);
                    return true;
                }
                WebcamSessionEvent::FrameReady { generation }
                    if Some(generation) == self.generation =>
                {
                    ready = true;
                }
                _ => {}
            }
        }
        if ready && let Err(error) = self.acquire(&engine, now) {
            self.fail(&error);
        }
        ready || self.first.is_some_and(|start| now - start < 400.0)
    }

    fn acquire(&mut self, engine: &WebcamCaptureEngine, now: f64) -> Result<(), VnCoreError> {
        if self.bgra.is_empty() {
            self.bgra.resize(
                usize::try_from(DEFAULT_PREVIEW_MAX_HEIGHT * DEFAULT_PREVIEW_MAX_WIDTH * 4)
                    .map_err(|_| VnCoreError::InvalidArg("camera buffer size"))?,
                0,
            );
        }
        let frame = match engine.acquire_frame(0, Some(&mut self.bgra)) {
            Err(VnCoreError::BufferTooSmall { required }) if required <= 4096 * 2160 * 4 => {
                self.bgra.resize(
                    usize::try_from(required)
                        .map_err(|_| VnCoreError::InvalidArg("camera frame too large"))?,
                    0,
                );
                engine.acquire_frame(0, Some(&mut self.bgra))?
            }
            result => result?,
        };
        if frame.kind == WebcamFrameKind::CpuReady {
            self.show_frame(frame.generation, (frame.width, frame.height), now)?;
        }
        Ok(())
    }

    fn show_frame(
        &mut self,
        generation: u64,
        (width, height): (i32, i32),
        now: f64,
    ) -> Result<(), VnCoreError> {
        if self.generation != Some(generation) {
            return Ok(());
        }
        let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) else {
            return Err(VnCoreError::InvalidArg("negative camera frame dimensions"));
        };
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) * 4 > self.bgra.len() as u64 {
            return Err(VnCoreError::InvalidArg("invalid camera frame dimensions"));
        }
        if self.size.0 == 0 && !self.reduced {
            self.first = Some(now);
        }
        self.size = (w, h);
        Ok(())
    }

    pub fn image(&self) -> Option<(&[u8], (u32, u32))> {
        (self.size.0 > 0).then_some((self.bgra.as_slice(), self.size))
    }

    #[cfg(any(test, feature = "frame-compare"))]
    pub fn sample(
        &mut self,
        pixels: Vec<u8>,
        (width, height): (i32, i32),
        now: f64,
    ) -> Result<(), VnCoreError> {
        self.bgra = pixels;
        self.generation = Some(1);
        self.show_frame(1, (width, height), now)
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.take() {
            engine.stop(0);
        }
    }
}
