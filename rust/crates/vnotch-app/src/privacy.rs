//! Compact privacy indicator from MainWindow.PrivacyIndicators.cs.
use crate::canvas::Color;
use crate::motion::{Curve, SoftSpring, ValueTween, exponential, mix, progress};
use crate::render::byte;
use std::f64::consts::PI;
use vnotch_core::VnCoreError;
use vnotch_rust::sys::m05::{M05Event, PrivacyMonitorHost, PrivacyStateSnapshot};

const MIC: Color = [0xff, 0x95, 0x00];
const CAMERA: Color = [0x30, 0xd1, 0x58];
const LOCATION: Color = [0, 0xae, 0xef];
const SCREEN: Color = [0xff, 0x3b, 0x30];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_and_external_camera_follow_capture_priority() {
        let mut snapshot = PrivacyStateSnapshot {
            is_enabled: true,
            location_in_use: true,
            camera_apps: vec!["Camera".into()],
            mic_apps: vec!["Mic".into()],
            ..Default::default()
        };
        assert_eq!(color(&snapshot, true), Some(LOCATION));
        assert_eq!(color(&snapshot, false), Some(CAMERA));
        snapshot.mic_signal_active = true;
        assert_eq!(color(&snapshot, false), Some(MIC));
        snapshot.screen_recording_active = true;
        assert_eq!(color(&snapshot, false), Some(SCREEN));
        snapshot.is_enabled = false;
        assert_eq!(color(&snapshot, false), None);
    }

    #[test]
    fn dot_breathes_and_blends_in_linear_light_then_stops_redrawing() -> crate::Result<()> {
        let mut dot = Indicator::new()?;
        dot.set(Some(LOCATION), 0.0);
        assert!(dot.sample(true, 0.0).unwrap().scale.abs() < 1e-6);
        assert!((dot.sample(true, 180.0).unwrap().scale - 1.2).abs() < 1e-6);
        assert!((dot.sample(true, 1400.0).unwrap().alpha - 0.4).abs() < 1e-6);
        dot.set(Some(CAMERA), 1500.0);
        assert_eq!(dot.sample(true, 1650.0).unwrap().color, [32, 193, 184]);
        dot.set(None, 3000.0);
        assert!((dot.sample(true, 3125.0).unwrap().alpha - 0.75).abs() < 1e-6);
        assert!(dot.sample(true, 3250.0).is_none());
        assert!(!dot.animating());
        Ok(())
    }

    #[test]
    fn a_suppressed_dot_restores_latest_color_and_ignores_a_stale_fade() -> crate::Result<()> {
        let mut dot = Indicator::new()?;
        dot.set(Some(CAMERA), 0.0);
        assert!(dot.sample(false, 40.0).is_none());
        assert!(!dot.animating());
        dot.set(Some(MIC), 100.0);
        assert!(dot.sample(false, 120.0).is_none());
        let restored = dot.sample(true, 150.0).unwrap();
        assert_eq!(restored.color, MIC);
        assert!(restored.alpha.abs() < 1e-6);
        dot.set(None, 450.0);
        dot.set(Some(SCREEN), 500.0);
        assert_eq!(dot.sample(true, 850.0).unwrap().color, SCREEN);
        Ok(())
    }

    #[test]
    fn own_camera_changes_recompute_priority_without_needing_a_new_system_event()
    -> crate::Result<()> {
        let mut indicator = Indicator::new()?;
        indicator.host = Some(PrivacyMonitorHost::new());
        let events = indicator.host.as_ref().unwrap().events().clone();
        events.push(M05Event::PrivacyChanged(PrivacyStateSnapshot {
            is_enabled: true,
            camera_apps: vec!["Camera".into()],
            location_in_use: true,
            ..Default::default()
        }))?;
        assert!(indicator.receive(true, 0.0));
        assert_eq!(indicator.active_color(), Some(LOCATION));
        assert!(indicator.receive(false, 200.0));
        assert_eq!(indicator.active_color(), Some(CAMERA));
        indicator.configure(None, 300.0);
        assert!(!indicator.receive(true, 350.0));
        assert_eq!(indicator.active_color(), None);
        Ok(())
    }

    #[test]
    fn restoring_music_after_suppression_uses_its_final_margin_immediately() -> crate::Result<()> {
        let mut dot = Indicator::new()?;
        dot.set(Some(MIC), 0.0);
        dot.set_compact_music(true, 0.0);
        dot.sample(true, 700.0);
        dot.set_compact_music(false, 720.0);
        assert!(dot.sample(false, 720.0).is_none());
        assert!(!dot.margin_animating(730.0));
        dot.set_compact_music(true, 1300.0);
        assert_eq!(dot.sample(true, 1300.0).unwrap().margin, 34.0);
        Ok(())
    }

    #[test]
    fn disabled_host_cannot_deliver_late_events() -> crate::Result<()> {
        let mut dot = Indicator::new()?;
        dot.host = Some(PrivacyMonitorHost::new());
        let queue = dot.host.as_ref().unwrap().events().clone();
        let message = M05Event::PrivacyChanged(PrivacyStateSnapshot {
            is_enabled: true,
            mic_signal_active: true,
            ..Default::default()
        });
        queue.push(message.clone())?;
        assert!(dot.receive(false, 0.0));
        dot.configure(None, 100.0);
        queue.push(message)?;
        assert!(!dot.receive(false, 200.0));
        assert!(dot.sample(true, 400.0).is_none());
        Ok(())
    }

    #[test]
    fn reduced_motion_snaps_dot_and_compact_music_glides_margin() -> crate::Result<()> {
        let mut dot = Indicator::new()?;
        dot.set_compact_music(false, 0.0);
        dot.set_compact_music(true, 100.0);
        assert!(dot.margin_animating(200.0));
        dot.set(Some(CAMERA), 100.0);
        let mid = dot.sample(true, 200.0).unwrap();
        assert!(mid.margin > 27.0 && mid.margin < 34.0);
        assert!((dot.sample(true, 560.0).unwrap().margin - 34.0).abs() < 1e-6);
        assert!(!dot.margin_animating(560.0));
        dot.set_reduced(true);
        dot.set(Some(MIC), 600.0);
        let snapped = dot.sample(true, 600.0).unwrap();
        assert_eq!(snapped.color, MIC);
        assert!((snapped.alpha - 1.0).abs() < 1e-6);
        assert!((snapped.scale - 1.0).abs() < 1e-6);
        assert!(!dot.animating());
        dot.set_compact_music(false, 610.0);
        assert!((dot.sample(true, 610.0).unwrap().margin - 27.0).abs() < 1e-6);
        dot.set(None, 620.0);
        assert!(dot.sample(true, 620.0).is_none());
        Ok(())
    }
}

pub(super) fn color(state: &PrivacyStateSnapshot, own_camera: bool) -> Option<Color> {
    if !state.is_enabled {
        None
    } else if state.screen_recording_active {
        Some(SCREEN)
    } else if state.mic_signal_active {
        Some(MIC)
    } else if !own_camera && !state.camera_apps.is_empty() {
        Some(CAMERA)
    } else {
        state.location_in_use.then_some(LOCATION)
    }
}

fn linear(value: u8) -> f64 {
    let v = f64::from(value) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb(value: f64) -> u8 {
    let v = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    byte(255.0 * v)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    pub color: Color,
    pub alpha: f64,
    pub scale: f64,
    pub margin: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarginState {
    Unset,
    Compact,
    Music,
}

struct Fade {
    color: Color,
    from: Color,
    changed: f64,
    started: f64,
    restored: bool,
    exit: Option<f64>,
}

impl Fade {
    fn new(color: Color, now: f64, restored: bool) -> Self {
        Self {
            color,
            from: color,
            changed: now,
            started: now,
            restored,
            exit: None,
        }
    }

    fn tint(&self, now: f64) -> Color {
        let t = progress(now - self.changed, 300.0);
        if t >= 1.0 || self.from == self.color {
            return self.color;
        }
        let fraction = 0.5 - 0.5 * (PI * t).cos();
        std::array::from_fn(|i| srgb(mix(linear(self.from[i]), linear(self.color[i]), fraction)))
    }
}

pub struct Indicator {
    // Store only the display priority. Consumer names stay in the M05 queue.
    host: Option<PrivacyMonitorHost>,
    system_color: Option<Color>,
    without_camera: Option<Color>,
    current: Option<Color>,
    fade: Option<Fade>,
    suppressed: bool,
    reduced: bool,
    margin_state: MarginState,
    margin: ValueTween,
    spring: SoftSpring,
}

impl Drop for Indicator {
    fn drop(&mut self) {
        if let Some(host) = &self.host {
            host.events().set_target_hwnd(0);
        }
    }
}

impl Indicator {
    pub fn new() -> Result<Self, VnCoreError> {
        let spring = SoftSpring::new()?;
        Ok(Self {
            host: None,
            system_color: None,
            without_camera: None,
            current: None,
            fade: None,
            suppressed: false,
            reduced: false,
            margin_state: MarginState::Unset,
            margin: ValueTween::snap(27.0, Curve::ExpOut6),
            spring,
        })
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
        if reduced {
            self.settle_margin();
            if let Some(fade) = &mut self.fade {
                fade.from = fade.color;
            }
        }
    }

    fn settle_margin(&mut self) {
        let target = self.margin.value(f64::INFINITY);
        self.margin = ValueTween::snap(target, Curve::ExpOut6);
    }

    pub fn set_compact_music(&mut self, active: bool, now: f64) {
        let next = if active {
            MarginState::Music
        } else {
            MarginState::Compact
        };
        let target = if active { 34.0 } else { 27.0 };
        if self.margin_state == MarginState::Unset || self.suppressed {
            self.margin_state = next;
            self.margin = ValueTween::snap(target, Curve::ExpOut6);
            return;
        }
        if self.margin_state != next {
            self.margin_state = next;
            let duration = if self.reduced { 0.0 } else { 450.0 };
            self.margin.set(target, now, duration);
        }
    }

    #[cfg(test)]
    pub(super) fn queue_snapshot(&mut self, state: PrivacyStateSnapshot) -> crate::Result<()> {
        let host = self.host.get_or_insert_with(PrivacyMonitorHost::new);
        host.events().push(M05Event::PrivacyChanged(state))?;
        Ok(())
    }

    #[cfg(test)]
    fn active_color(&self) -> Option<Color> {
        self.current
    }

    pub fn margin_animating(&self, now: f64) -> bool {
        !self.reduced && self.margin.animating(now)
    }

    pub fn configure(&mut self, hwnd: Option<isize>, now: f64) {
        if let Some(handle) = hwnd {
            if self.host.is_none() {
                let host = PrivacyMonitorHost::new();
                host.events().set_target_hwnd(handle);
                host.set_enabled(true);
                self.host = Some(host);
            }
        } else {
            if let Some(host) = self.host.take() {
                host.events().set_target_hwnd(0);
            }
            self.system_color = None;
            self.without_camera = None;
            self.set(None, now);
        }
    }

    pub fn receive(&mut self, own_camera: bool, now: f64) -> bool {
        let Some(host) = &self.host else { return false };
        let mut pending = Vec::new();
        host.events().drain_into(&mut pending, usize::MAX);
        if let Some(state) = pending.into_iter().rev().find_map(|event| match event {
            M05Event::PrivacyChanged(state) => Some(state),
            _ => None,
        }) {
            self.system_color = color(&state, false);
            self.without_camera = color(&state, true);
        }
        // The local preview may start or stop between two identical M05 samples.
        let next = if own_camera {
            self.without_camera
        } else {
            self.system_color
        };
        self.set(next, now)
    }

    pub fn set(&mut self, value: Option<Color>, now: f64) -> bool {
        if self.current == value {
            return false;
        }
        self.current = value;
        if self.suppressed {
            return false;
        }
        match (value, self.fade.as_mut()) {
            (Some(next), Some(fade)) if fade.exit.is_none() => {
                fade.from = if self.reduced { next } else { fade.tint(now) };
                fade.changed = now;
                fade.color = next;
            }
            (Some(next), _) => self.fade = Some(Fade::new(next, now, false)),
            (None, Some(fade)) if self.reduced => {
                let _ = fade;
                self.fade = None;
            }
            (None, Some(fade)) => fade.exit = Some(now),
            (None, None) => return false,
        }
        true
    }

    pub fn animating(&self) -> bool {
        !self.reduced && self.fade.is_some()
    }

    fn scale(&self, age: f64) -> f64 {
        if age < 180.0 {
            return 1.2 * exponential(progress(age, 180.0), 7.0);
        }
        if age >= 400.0 {
            return 1.0;
        }
        1.0 + 0.2 * (1.0 - self.spring.ease_out(progress(age - 180.0, 220.0)))
    }

    fn active_alpha(fade: &Fade, age: f64, now: f64) -> Option<f64> {
        if let Some(exit) = fade.exit {
            if now - exit >= 250.0 {
                return None;
            }
            return Some(1.0 - progress(now - exit, 250.0).powi(2));
        }
        let opacity = if fade.restored {
            1.0 - (1.0 - progress(age, 250.0)).powi(3)
        } else {
            exponential(progress(age, 350.0), 7.0)
        };
        Some(opacity * (0.7 + 0.3 * (age * PI / 1400.0).cos()))
    }

    pub fn sample(&mut self, visible: bool, now: f64) -> Option<Dot> {
        if !visible {
            self.suppressed = true;
            self.settle_margin();
            self.fade = None;
            return None;
        }
        if self.suppressed {
            self.suppressed = false;
            self.fade = self.current.map(|value| Fade::new(value, now, true));
        }
        let fade = self.fade.as_ref()?;
        let margin = self.margin.value(now);
        if self.reduced {
            if fade.exit.is_some() {
                self.fade = None;
                return None;
            }
            return Some(Dot {
                color: fade.color,
                alpha: 1.0,
                scale: 1.0,
                margin,
            });
        }
        let age = now - fade.started;
        let Some(alpha) = Self::active_alpha(fade, age, now) else {
            self.fade = None;
            return None;
        };
        Some(Dot {
            color: fade.tint(now),
            alpha,
            scale: if fade.restored { 1.0 } else { self.scale(age) },
            margin,
        })
    }
}
