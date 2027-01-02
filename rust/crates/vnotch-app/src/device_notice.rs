use crate::motion::{Frame, MainView, SoftSpring, exponential, mix, progress};
use vnotch_core::platform::CompactPillSlot;
use vnotch_core::power::DEFAULT_BT_NOTIFY_DISMISS_MS;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layout, Result};
    use vnotch_core::platform::NotchView;

    fn compact() -> Result<MainView> {
        Ok(MainView::new(Layout {
            island: false,
            widget: false,
        })?)
    }

    fn sample(connected: bool) -> Connection {
        Connection {
            name: "Studio Headphones".into(),
            icon: 1,
            connected,
        }
    }

    #[test]
    fn a_device_change_cancels_pending_volume_and_carries_the_previous_stretch() -> Result<()> {
        let mut view = compact()?;
        view.volume.wheel(120, 100, 0.0).unwrap();
        assert!(view.show_device(sample(true), 290.0, 0.0)?);
        assert!(view.volume.wheel(120, 200, 1.0).is_some());
        let before = view.frame(140.0);
        assert!(view.show_device(sample(false), 250.0, 140.0)?);
        let after = view.frame(140.0);
        assert!((before.width - after.width).abs() < 1e-6);
        assert!((before.height - after.height).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn charging_in_place_uses_the_notice_clock_and_respects_live_motion_changes() -> Result<()> {
        let mut view = compact()?;
        let charge = |percentage| {
            Content::Charging(crate::battery::Charge::new(
                &vnotch_core::power::BatterySnapshot {
                    has_battery: true,
                    percentage,
                    ..Default::default()
                },
            ))
        };
        view.show_device(charge(99), 268.0, 0.0)?;
        view.show_device(charge(100), 272.0, 900.0)?;
        assert_eq!(view.frame(1000.0).device.unwrap().roll_ms, 100.0);
        view.set_reduced(true);
        let reduced = view.frame(1010.0).device.unwrap();
        assert_eq!((reduced.sx, reduced.sy, reduced.roll_ms), (1.0, 1.0, 500.0));
        assert!(!view.device.as_ref().unwrap().animating());
        assert!(view.frame(3900.0).device.is_none());
        Ok(())
    }

    #[test]
    fn power_preempts_bluetooth_and_updates_without_replaying_the_fade() -> Result<()> {
        let mut view = compact()?;
        view.show_device(sample(true), 231.0, 0.0)?;
        let charge = || {
            Content::Charging(crate::battery::Charge::new(
                &vnotch_core::power::BatterySnapshot {
                    has_battery: true,
                    is_plugged_in: true,
                    percentage: 72,
                    ..Default::default()
                },
            ))
        };
        assert!(view.show_device(charge(), 180.0, 900.0)?);
        let peak = view.frame(1040.0).device.unwrap();
        assert!((peak.sx - 1.06).abs() < 1e-5);
        assert!((peak.sy - 0.95).abs() < 1e-5);
        assert!(!view.show_device(sample(false), 240.0, 1900.0)?);
        assert_eq!(view.frame(1910.0).width, 258.0);
        assert!(view.show_device(charge(), 260.0, 4000.0)?);
        let update = view.frame(4000.0).device.unwrap();
        assert_eq!((update.alpha, update.y, update.icon_scale), (1.0, 0.0, 1.0));
        assert_eq!(view.frame(6800.0).width, 260.0);
        assert!(view.frame(7500.0).device.is_none());
        Ok(())
    }

    #[test]
    fn notification_yields_to_navigation_and_does_not_return_after_collapse() -> Result<()> {
        let mut view = compact()?;
        assert!(view.show_device(sample(true), 231.0, 0.0)?);
        assert!(view.frame(500.0).device.is_some());
        view.navigate(NotchView::Media, 520.0);
        assert!(!view.show_device(sample(false), 250.0, 550.0)?);
        assert!(view.frame(1320.0).device.is_none());
        view.navigate(NotchView::Compact, 1400.0);
        assert!(view.frame(2200.0).device.is_none());
        Ok(())
    }

    #[test]
    fn width_is_bounded_and_the_hold_uses_a_single_wakeup() -> Result<()> {
        let mut view = compact()?;
        let original = view.frame(0.0);
        view.show_device(sample(true), 450.0, 0.0)?;
        let peak = view.frame(140.0);
        let pose = peak.device.unwrap();
        assert!((pose.sx - 1.08).abs() < 1e-5);
        assert!((pose.sy - 0.94).abs() < 1e-5);
        let held = view.frame(710.0);
        assert_eq!(held.width, original.width + 96.0);
        assert!(!view.needs_timer());
        assert_eq!(
            view.device
                .as_ref()
                .unwrap()
                .delay(710.0)
                .unwrap()
                .as_millis(),
            2290
        );
        assert!(view.frame(3110.0).device.unwrap().alpha < 1.0);
        let restored = view.frame(3520.0);
        assert_eq!(restored.width, original.width);
        assert_eq!(restored.idle_alpha, 1.0);
        assert!(view.device.is_none());
        Ok(())
    }

    #[test]
    fn a_replacement_owns_its_own_dismissal_and_restores_current_playback() -> Result<()> {
        let mut view = compact()?;
        let media = vnotch_rust::sys::m10::MediaSnapshot {
            track: "Sample".into(),
            is_playing: true,
            ..Default::default()
        };
        view.music.update(&media, 0.0);
        view.show_device(sample(true), 270.0, 500.0)?;
        assert!(view.frame(1200.0).music.is_none());
        view.show_device(sample(false), 280.0, 3200.0)?;
        let replacement = view.frame(4200.0);
        assert_eq!(replacement.device.unwrap().alpha, 1.0);
        assert_eq!(replacement.width, 280.0);
        assert!(view.frame(6600.0).music.unwrap().alpha < 1.0);
        assert_eq!(view.frame(6800.0).music.unwrap().alpha, 1.0);
        Ok(())
    }

    #[test]
    fn reduced_motion_releases_the_slot_at_the_hold_deadline() -> Result<()> {
        let mut view = compact()?;
        view.set_reduced(true);
        view.show_device(sample(true), 270.0, 0.0)?;
        assert!(!view.accepts_device(CompactPillSlot::Volume, 2999.0));
        assert!(view.accepts_device(CompactPillSlot::Volume, 3000.0));
        Ok(())
    }

    #[test]
    fn reduced_motion_notice_holds_immediately_with_single_wakeup_and_exits_cleanly() -> Result<()>
    {
        let mut view = compact()?;
        view.battery.reduced = true;
        assert!(view.show_device(sample(true), 270.0, 100.0)?);
        let frame = view.frame(100.0);
        let pose = frame.device.unwrap();
        assert_eq!(
            (pose.alpha, pose.y, pose.icon_scale, pose.sx, pose.sy),
            (1.0, 0.0, 1.0, 1.0, 1.0)
        );
        assert_eq!(frame.width, 270.0);
        assert!(!view.needs_timer());
        assert_eq!(
            view.device
                .as_ref()
                .unwrap()
                .delay(100.0)
                .unwrap()
                .as_millis(),
            3000
        );
        assert!(view.device.as_ref().unwrap().due(3100.0));
        let done = view.frame(3100.0);
        assert!(done.device.is_none());
        assert_eq!(done.idle_alpha, 1.0);
        assert!(view.device.is_none());
        Ok(())
    }

    #[test]
    fn hovered_notice_bounce_peaks_above_compact_rest_scale_and_settles_to_it() -> Result<()> {
        let mut view = compact()?;
        view.hovered = true;
        view.set_compact_hover(true, 0.0);
        let _ = view.frame(600.0);
        assert!(view.show_device(sample(true), 270.0, 600.0)?);
        let peak = view.frame(740.0).device.unwrap();
        assert!((peak.sx - 1.16).abs() < 1e-5);
        let settled = view.frame(1300.0).device.unwrap();
        assert!((settled.sx - 1.08).abs() < 1e-5);
        view.set_reduced(true);
        let reduced = view.frame(1310.0).device.unwrap();
        assert!((reduced.sx - 1.0).abs() < 1e-6);
        Ok(())
    }
}

pub struct Connection {
    pub name: String,
    pub icon: u32,
    pub connected: bool,
}

pub enum Content {
    Bluetooth(Connection),
    Charging(crate::battery::Charge),
}

impl From<Connection> for Content {
    fn from(value: Connection) -> Self {
        Self::Bluetooth(value)
    }
}

impl Content {
    fn slot(&self) -> CompactPillSlot {
        match self {
            Self::Bluetooth(_) => CompactPillSlot::Bluetooth,
            Self::Charging(_) => CompactPillSlot::Charging,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub alpha: f64,
    pub y: f64,
    pub icon_scale: f64,
    pub sx: f64,
    pub sy: f64,
    pub roll_ms: f64,
}

pub struct Notice {
    pub content: Content,
    update_in_place: bool,
    reduced: bool,
    started: f64,
    from: f64,
    from_axes: (f64, f64),
    desired: f64,
    spring: SoftSpring,
    holding: bool,
}

impl MainView {
    pub fn accepts_device(&self, slot: CompactPillSlot, now: f64) -> bool {
        self.settled_compact()
            && self.notification.is_none()
            && (slot >= CompactPillSlot::Volume || !self.volume.active(now))
            && self
                .device
                .as_ref()
                .is_none_or(|n| slot >= n.content.slot() || !n.owns_slot(now))
    }

    pub fn show_device(
        &mut self,
        content: impl Into<Content>,
        desired: f64,
        now: f64,
    ) -> crate::Result<bool> {
        let content = content.into();
        if !self.accepts_device(content.slot(), now) {
            return Ok(false);
        }
        let spring = SoftSpring::new()?;
        let frame = self.frame(now);
        self.music.cancel_peek();
        self.music.cancel_thumbnail_hover(now);
        self.volume.dismiss();
        self.device = Some(Notice::new(
            (content, desired),
            (&frame, self.device.as_ref()),
            (now, self.battery.is_reduced()),
            spring,
        ));
        Ok(true)
    }
}

impl Notice {
    fn new(
        (content, desired): (Content, f64),
        (frame, previous): (&Frame, Option<&Self>),
        (now, reduced): (f64, bool),
        spring: SoftSpring,
    ) -> Self {
        let from_axes = frame
            .device
            .map_or_else(|| (1.0 + frame.compact_hover_dx, 1.0), |p| (p.sx, p.sy));
        let from = frame.width / from_axes.0;
        let update_in_place = matches!(content, Content::Charging(_))
            && previous
                .is_some_and(|n| matches!(n.content, Content::Charging(_)) && n.owns_slot(now));
        Self {
            content,
            update_in_place,
            reduced,
            started: now,
            from,
            from_axes,
            desired,
            spring,
            holding: false,
        }
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced |= reduced;
    }

    pub fn animating(&self) -> bool {
        !self.holding
    }

    fn exit_time(&self) -> f64 {
        self.started + f64::from(DEFAULT_BT_NOTIFY_DISMISS_MS)
    }

    fn owns_slot(&self, now: f64) -> bool {
        let fade = if self.reduced { 0.0 } else { 250.0 };
        now < self.exit_time() + fade
    }

    pub fn delay(&self, now: f64) -> Option<std::time::Duration> {
        self.holding.then(|| {
            std::time::Duration::from_secs_f64(((self.exit_time() - now) / 1000.0).max(0.001))
        })
    }

    pub fn due(&self, now: f64) -> bool {
        self.holding && now >= self.exit_time()
    }

    fn dimensions(&self, compact: f64) -> (f64, f64) {
        let (extra, duration) = match &self.content {
            Content::Charging(charge) => (if charge.watts.is_some() { 56.0 } else { 28.0 }, 500.0),
            Content::Bluetooth(_) => (0.0, 460.0),
        };
        (
            self.desired
                .clamp(compact + extra, (compact + 96.0).max(320.0)),
            duration,
        )
    }

    fn apply_reduced(&mut self, frame: &mut Frame, exit: f64) -> bool {
        if exit >= 0.0 {
            return false;
        }
        self.holding = true;
        frame.width = self.dimensions(frame.width).0;
        frame.device = Some(Pose {
            alpha: 1.0,
            y: 0.0,
            icon_scale: 1.0,
            sx: 1.0,
            sy: 1.0,
            roll_ms: 500.0,
        });
        frame.idle_alpha = 0.0;
        true
    }

    fn apply_exit(frame: &mut Frame, (compact, target): (f64, f64), exit: f64) {
        let shrink = exponential(progress(exit, 400.0), 6.0);
        let bounds = |width| (width, frame.height, frame.radius);
        (frame.width, _, frame.radius) =
            crate::motion::liquid_bounds(bounds(target), bounds(compact), shrink);
        let fade = progress(exit, 250.0).powi(2);
        if exit < 250.0 {
            frame.device = Some(Pose {
                alpha: 1.0 - fade,
                y: -4.0 * fade,
                icon_scale: 1.0,
                sx: 1.0,
                sy: 1.0,
                roll_ms: 500.0,
            });
        }
        frame.idle_alpha = 1.0 - (1.0 - progress(exit - 250.0, 250.0)).powi(3);
    }

    pub fn apply(&mut self, frame: &mut Frame, now: f64, hovered: bool) -> bool {
        let age = now - self.started;
        let exit = now - self.exit_time();
        if self.reduced {
            return self.apply_reduced(frame, exit);
        }
        if exit >= 500.0 {
            return false;
        }
        self.holding = age >= 700.0 && exit < 0.0;
        let compact = frame.width;
        let (target, duration) = self.dimensions(compact);
        if exit >= 0.0 {
            Self::apply_exit(frame, (compact, target), exit);
        } else {
            let rest_x = if hovered { 1.08 } else { 1.0 };
            let pose = self.enter(age, rest_x);
            let grow = self.spring.ease_out(progress(age, duration));
            let (width, _, radius) = crate::motion::liquid_bounds(
                (self.from, frame.height, frame.radius),
                (target, frame.height, frame.radius),
                grow,
            );
            frame.width = (width + (target - self.from) * (grow - grow.clamp(0.0, 1.0))) * pose.sx;
            frame.radius = radius * pose.sy;
            frame.height *= pose.sy;
            frame.device = Some(pose);
            frame.idle_alpha = 0.0;
        }
        true
    }

    fn enter_axes(&self, age: f64, (stretch, squash): (f64, f64), rest_x: f64) -> (f64, f64) {
        let bounce = if age < 140.0 {
            1.0 - (1.0 - progress(age, 140.0)).powi(2)
        } else {
            1.0 - self.spring.ease_out(progress(age - 140.0, 560.0))
        };
        if age < 140.0 {
            (
                mix(self.from_axes.0, rest_x + stretch, bounce),
                mix(self.from_axes.1, 1.0 - squash, bounce),
            )
        } else {
            (rest_x + stretch * bounce, 1.0 - squash * bounce)
        }
    }

    fn enter(&self, age: f64, rest_x: f64) -> Pose {
        let (stretch, squash, start_scale) = match self.content {
            Content::Charging(_) => (0.06, 0.05, 0.6),
            Content::Bluetooth(_) => (0.08, 0.06, 0.8),
        };
        let (sx, sy) = self.enter_axes(age, (stretch, squash), rest_x);
        let alpha = if self.update_in_place {
            1.0
        } else {
            exponential(progress(age - 100.0, 350.0), 7.0)
        };
        let icon_scale = if self.update_in_place || age < 150.0 {
            1.0
        } else {
            start_scale + (1.0 - start_scale) * self.spring.ease_out(progress(age - 150.0, 400.0))
        };
        Pose {
            sx,
            sy,
            alpha,
            y: 6.0 * (1.0 - alpha),
            icon_scale,
            roll_ms: if self.update_in_place {
                age.clamp(0.0, 500.0)
            } else {
                500.0
            },
        }
    }
}
