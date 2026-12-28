//! Control Center status. M05 samples the selected source on the `BatteryModule` cadence.
use crate::motion::{mix, progress, spline};
use crossbeam_channel::{RecvTimeoutError, Sender, TrySendError, bounded};
use std::sync::Arc;
use std::time::Duration;
use vnotch_core::power::BatterySnapshot;
use vnotch_rust::events::{EventQueue, WM_VNOTCH_WAKE};
use vnotch_rust::sys::m05::PowerBtMonitorHost;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retargets_from_the_displayed_charge_and_snaps_on_device_changes() {
        let mut indicator = Indicator::default();
        let mut reading = BatterySnapshot {
            has_battery: true,
            percentage: 18,
            ..Default::default()
        };
        indicator.update(reading.clone(), 0.0);
        assert_eq!(indicator.pose(true, 0.0).fill, 0.18);
        reading.percentage = 73;
        reading.is_charging = true;
        indicator.update(reading.clone(), 10.0);
        let half = indicator.pose(true, 160.0);
        assert!((half.fill - 0.455).abs() < 0.00001);
        assert_eq!(half.extra(), 30.206_667);
        assert_eq!(indicator.pose(false, 160.0).extra(), 0.0);
        reading.percentage = 100;
        indicator.update(reading.clone(), 160.0);
        assert_eq!(indicator.pose(true, 160.0).fill, half.fill);
        reading.device_id = "headset".into();
        reading.percentage = 40;
        indicator.update(reading, 200.0);
        assert_eq!(indicator.pose(false, 200.0).fill, 0.4);
        assert_eq!(indicator.pose(false, 200.0).extra(), 17.5);
    }

    #[test]
    fn power_events_require_two_valid_readings_for_the_same_source() {
        let mut indicator = Indicator::default();
        let mut value = BatterySnapshot {
            has_battery: true,
            percentage: 76,
            ..Default::default()
        };
        assert!(indicator.update(value.clone(), 0.0).is_none());
        value.is_charging = true;
        let plug = indicator.update(value.clone(), 1.0).unwrap();
        assert_eq!(plug.key, "battery.charging");
        value.is_plugged_in = true;
        assert!(indicator.update(value.clone(), 2.0).is_none());
        value.is_charging = false;
        value.is_plugged_in = false;
        let unplug = indicator.update(value.clone(), 3.0).unwrap();
        assert_eq!(unplug.key, "battery.onBattery");
        value.device_id = "controller".into();
        value.is_plugged_in = true;
        assert!(indicator.update(value.clone(), 4.0).is_none());
        value.has_battery = false;
        assert!(indicator.update(value.clone(), 5.0).is_none());
        value.has_battery = true;
        value.is_plugged_in = false;
        assert!(indicator.update(value, 6.0).is_none());
    }

    #[test]
    fn charge_text_handles_ac_full_unknown_and_signed_rates() {
        let mut value = BatterySnapshot {
            has_battery: true,
            is_plugged_in: true,
            has_power_rate: true,
            power_watts: 0.08,
            ..Default::default()
        };
        let ac = Charge::new(&value);
        assert_eq!(ac.key, "battery.menu.ac");
        assert_eq!(ac.percent, "—");
        assert!(ac.watts.is_none());
        value.percentage = 100;
        value.power_watts = 12.5;
        let full = Charge::new(&value);
        assert_eq!(full.key, "battery.fullyCharged");
        assert_eq!(full.watts.as_deref(), Some("13 W"));
        value.power_watts = -8.25;
        assert_eq!(Charge::new(&value).watts.as_deref(), Some("8.3 W"));
        value.power_watts = f64::NAN;
        assert!(Charge::new(&value).watts.is_none());
    }

    #[test]
    fn charge_glyph_pose_matches_in_notch_bolt_plug_and_unknown_marks() {
        let charging = Charge::new(&BatterySnapshot {
            has_battery: true,
            percentage: 92,
            is_charging: true,
            is_plugged_in: true,
            ..Default::default()
        });
        assert_eq!(charging.accent(), [48, 209, 88]);
        assert_eq!(
            charging.glyph_pose(),
            Pose {
                fill: 0.92,
                bolt: 1.0,
                mark: Mark::Empty,
                ..Default::default()
            }
        );

        let full = Charge::new(&BatterySnapshot {
            has_battery: true,
            percentage: 100,
            is_charging: true,
            is_plugged_in: true,
            ..Default::default()
        });
        assert_eq!(full.accent(), [48, 209, 88]);
        assert_eq!(
            full.glyph_pose(),
            Pose {
                fill: 1.0,
                bolt: 0.0,
                mark: Mark::Plug,
                ..Default::default()
            }
        );

        let ac = Charge::new(&BatterySnapshot {
            has_battery: true,
            percentage: 80,
            is_plugged_in: true,
            ..Default::default()
        });
        assert_eq!(ac.accent(), [48, 209, 88]);
        assert_eq!(
            ac.glyph_pose(),
            Pose {
                fill: 0.8,
                bolt: 0.0,
                mark: Mark::Plug,
                ..Default::default()
            }
        );

        let battery = Charge::new(&BatterySnapshot {
            has_battery: true,
            percentage: 64,
            ..Default::default()
        });
        assert_eq!(battery.accent(), [255, 149, 0]);
        assert_eq!(
            battery.glyph_pose(),
            Pose {
                fill: 0.64,
                bolt: 0.0,
                mark: Mark::Empty,
                ..Default::default()
            }
        );

        let unknown = Charge::new(&BatterySnapshot::default());
        assert_eq!(unknown.accent(), [255, 149, 0]);
        assert_eq!(
            unknown.glyph_pose(),
            Pose {
                fill: 0.0,
                bolt: 0.0,
                mark: Mark::Unknown,
                ..Default::default()
            }
        );
    }

    #[test]
    fn system_source_delivers_a_snapshot_off_the_ui_thread() -> crate::Result<()> {
        let worker = Worker::start("", 0)?;
        assert!(worker.events.wait_non_empty(Duration::from_secs(3)));
        let reading = worker.receive().ok_or("No M05 battery reading")?;
        worker.refresh();
        assert!(reading.device_id.is_empty());
        assert!((-1..=100).contains(&reading.percentage));
        Ok(())
    }

    #[test]
    fn reduced_motion_and_unchanged_readings_settle_without_idle_animation() {
        let mut indicator = Indicator::default();
        let mut reading = BatterySnapshot {
            has_battery: true,
            percentage: 55,
            ..Default::default()
        };
        indicator.update(reading.clone(), 0.0);
        assert!(!indicator.animating(0.0));
        reading.percentage = 65;
        reading.is_charging = true;
        indicator.reduced = true;
        indicator.update(reading.clone(), 10.0);
        assert!(!indicator.animating(10.0));
        let snapped = indicator.pose(true, 10.0);
        assert_eq!((snapped.fill, snapped.bolt), (0.65, 1.0));
        indicator.reduced = false;
        indicator.update(reading.clone(), 50.0);
        assert!(!indicator.animating(50.0));
        reading.is_battery_saver = true;
        reading.percentage = 40;
        indicator.update(reading, 100.0);
        assert!(!indicator.animating(100.0));
        assert_eq!(indicator.pose(true, 100.0).fill, 0.4);
    }

    #[test]
    fn low_battery_color_fades_over_200ms_and_digits_roll_on_live_updates() {
        let mut indicator = Indicator::default();
        let mut reading = BatterySnapshot {
            has_battery: true,
            percentage: 18,
            ..Default::default()
        };
        indicator.update(reading.clone(), 0.0);
        let init = indicator.pose(true, 0.0);
        assert_eq!(init.low_blend, 1.0);
        assert_eq!(init.prev_label, None);
        reading.percentage = 73;
        reading.is_plugged_in = true;
        indicator.update(reading, 100.0);
        let mid = indicator.pose(true, 200.0);
        assert!(mid.low_blend > 0.0 && mid.low_blend < 1.0);
        assert_eq!(mid.prev_label, Some(18));
        assert!(mid.roll > 0.0 && mid.roll < 1.0);
        let rolling = indicator.pose(true, 450.0);
        assert_eq!(rolling.prev_label, Some(18));
        assert!(indicator.animating(599.0));
        let done = indicator.pose(true, 600.0);
        assert_eq!(done.low_blend, 0.0);
        assert_eq!(done.prev_label, None);
        assert!(!indicator.animating(600.0));
    }

    #[test]
    fn unavailable_source_clears_stale_percentage_and_does_not_carry_a_bolt_across_devices() {
        let mut indicator = Indicator::default();
        let mut reading = BatterySnapshot {
            has_battery: true,
            percentage: 70,
            is_charging: true,
            ..Default::default()
        };
        indicator.update(reading.clone(), 0.0);
        reading.has_battery = false;
        reading.is_charging = false;
        reading.device_id = "headset".into();
        indicator.update(reading, 500.0);
        let pose = indicator.pose(true, 500.0);
        assert_eq!(pose.label, Some(-1));
        assert_eq!(pose.mark, Mark::Unknown);
        assert_eq!(pose.bolt, 0.0);
    }

    #[test]
    fn refresh_bursts_never_block_and_receive_coalesces_to_latest_snapshot() {
        let (refresh, wake) = bounded(1);
        let worker = Worker {
            source: String::new(),
            events: Arc::new(EventQueue::new(4, 0, WM_VNOTCH_WAKE)),
            refresh,
        };
        // Bursting refresh() while the bounded(1) wake slot is unread never blocks.
        for _ in 0..32 {
            worker.refresh();
        }
        assert!(wake.try_recv().is_ok());
        assert!(wake.try_recv().is_err());

        for pct in [10, 40, 65, 88, 95] {
            assert!(
                worker
                    .events
                    .push_latest(BatterySnapshot {
                        has_battery: true,
                        percentage: pct,
                        ..Default::default()
                    })
                    .is_ok()
            );
        }
        let latest = worker.receive().unwrap();
        assert_eq!(latest.percentage, 95);
        assert!(worker.receive().is_none());
    }
}

pub struct Worker {
    pub source: String,
    events: Arc<EventQueue<BatterySnapshot>>,
    refresh: Sender<()>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.events.set_target_hwnd(0);
    }
}

impl Worker {
    pub fn start(source: &str, hwnd: isize) -> std::io::Result<Self> {
        let events = Arc::new(EventQueue::new(4, hwnd, WM_VNOTCH_WAKE));
        let output = Arc::clone(&events);
        let (refresh, wake) = bounded(1);
        let device = source.to_owned();
        std::thread::Builder::new()
            .name("preview-battery".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let host = PowerBtMonitorHost::default();
                let mut last = None;
                loop {
                    let snapshot = host.query_battery(&device);
                    if last.as_ref() != Some(&snapshot) {
                        match output.push_latest(snapshot.clone()) {
                            Ok(()) => last = Some(snapshot),
                            Err(error) => {
                                crate::media::report(format_args!("Battery sample: {error}"));
                            }
                        }
                    }
                    if matches!(
                        wake.recv_timeout(Duration::from_secs(15)),
                        Err(RecvTimeoutError::Disconnected)
                    ) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            source: source.into(),
            events,
            refresh,
        })
    }

    pub fn refresh(&self) {
        // Collapse bursts of power broadcasts while M05 is sampling the source.
        if let Err(TrySendError::Disconnected(())) = self.refresh.try_send(()) {
            crate::media::report(format_args!("Battery monitor stopped"));
        }
    }

    pub fn receive(&self) -> Option<BatterySnapshot> {
        self.events.drain_latest()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mark {
    #[default]
    Empty,
    Unknown,
    Plug,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub label: Option<i32>,
    pub prev_label: Option<i32>,
    pub roll: f64,
    pub fill: f64,
    pub bolt: f64,
    pub low_blend: f64,
    pub mark: Mark,
    pub low: bool,
    pub linked: bool,
}

impl Pose {
    // NumberFlowText's 12 DIP tabular advance and 4 DIP trailing margin.
    pub fn extra(self) -> f64 {
        let label = match self.label {
            None => 0.0,
            Some(100..) => 37.97,
            Some(10..) => 30.206_667,
            Some(0..) => 22.443_334,
            Some(_) => 14.336_667,
        };
        if self.linked { label + 17.5 } else { label }
    }

    pub fn offset(self, slots: &[Option<f64>; 5], id: usize) -> Option<f64> {
        let center = slots[id]?;
        let Some(battery) = slots[1] else {
            return Some(center);
        };
        let shift = if id == 1 {
            self.extra() / 2.0
        } else if center > battery {
            self.extra()
        } else {
            0.0
        };
        Some(center + shift)
    }
}

#[derive(Clone, PartialEq)]
pub struct Charge {
    pub key: &'static str,
    pub percent: String,
    pub watts: Option<String>,
    pub plugged: bool,
    pub fill: f64,
}

impl Charge {
    pub fn new(reading: &BatterySnapshot) -> Self {
        let plugged = reading.is_power_connected();
        let key = if !plugged {
            "battery.onBattery"
        } else if reading.is_fully_charged() {
            "battery.fullyCharged"
        } else if reading.is_charging {
            "battery.charging"
        } else {
            "battery.menu.ac"
        };
        let rate = reading.power_watts.abs();
        let watts = (reading.has_power_rate && rate.is_finite() && rate >= 0.1).then(|| {
            if rate >= 10.0 {
                format!("{:.0} W", rate.round())
            } else {
                format!("{:.1} W", (rate * 10.0).round() / 10.0)
            }
        });
        Self {
            key,
            percent: reading.percentage_text(),
            watts,
            plugged,
            fill: reading.fill_ratio(),
        }
    }

    pub const fn accent(&self) -> [u8; 3] {
        if self.plugged {
            [48, 209, 88]
        } else {
            [255, 149, 0]
        }
    }

    pub fn glyph_pose(&self) -> Pose {
        let charging = self.key == "battery.charging";
        let mark = if self.plugged && !charging {
            Mark::Plug
        } else if !self.plugged && self.percent == "—" {
            Mark::Unknown
        } else {
            Mark::Empty
        };
        Pose {
            fill: self.fill,
            bolt: f64::from(charging),
            mark,
            ..Default::default()
        }
    }
}

fn cubic_in_out(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t.powi(3)
    } else {
        1.0 - 4.0 * (1.0 - t).powi(3)
    }
}

fn is_low_battery(reading: &BatterySnapshot) -> bool {
    reading.has_battery && (0..=20).contains(&reading.percentage) && !reading.is_power_connected()
}

#[derive(Default)]
pub struct Indicator {
    pub reduced: bool,
    reading: Option<BatterySnapshot>,
    from: Pose,
    start: f64,
    prev_percent: Option<i32>,
    roll_start: f64,
}

impl Indicator {
    pub fn reading(&self) -> Option<&BatterySnapshot> {
        self.reading.as_ref()
    }

    pub fn is_reduced(&self) -> bool {
        self.reduced || self.reading.as_ref().is_some_and(|r| r.is_battery_saver)
    }

    fn sync_roll(
        &mut self,
        reading: &BatterySnapshot,
        (old_pct, now): (Option<i32>, f64),
        reset: bool,
    ) {
        if reset {
            self.from.fill = reading.fill_ratio();
            self.from.low_blend = f64::from(is_low_battery(reading));
            self.prev_percent = None;
        } else if old_pct.is_some_and(|old| {
            reading.has_battery && reading.percentage >= 0 && old != reading.percentage
        }) {
            self.prev_percent = old_pct;
            self.roll_start = now;
        } else if !reading.has_battery || reading.percentage < 0 {
            self.prev_percent = None;
        }
    }

    pub fn update(&mut self, reading: BatterySnapshot, now: f64) -> Option<Charge> {
        let changed = self.reading.as_ref().is_some_and(|last| {
            reading.device_id == last.device_id
                && reading.has_battery
                && last.has_battery
                && reading.is_power_connected() != last.is_power_connected()
        });
        let charge = changed.then(|| Charge::new(&reading));
        let switched = self
            .reading
            .as_ref()
            .is_none_or(|r| r.device_id != reading.device_id);
        let old_pct = self
            .reading
            .as_ref()
            .and_then(|r| (r.has_battery && r.percentage >= 0).then_some(r.percentage));
        self.from = self.pose(false, now);
        let reduced = self.reduced || reading.is_battery_saver;
        self.sync_roll(&reading, (old_pct, now), reduced || switched);
        if reduced || (switched && self.reading.is_some()) {
            let charging =
                reading.has_battery && reading.is_charging && !reading.is_fully_charged();
            self.from.bolt = f64::from(charging);
        }
        self.start = now;
        self.reading = Some(reading);
        charge
    }

    pub fn animating(&self, now: f64) -> bool {
        let Some(reading) = &self.reading else {
            return false;
        };
        if self.is_reduced() {
            return false;
        }
        let elapsed = now - self.start;
        let charging = reading.has_battery && reading.is_charging && !reading.is_fully_charged();
        let low = f64::from(is_low_battery(reading));
        let fill_moving = elapsed < 300.0 && (self.from.fill - reading.fill_ratio()).abs() > 1e-6;
        let bolt_moving = elapsed < 250.0 && (self.from.bolt - f64::from(charging)).abs() > 1e-6;
        let low_moving = elapsed < 200.0 && (self.from.low_blend - low).abs() > 1e-6;
        let roll_moving = self
            .prev_percent
            .is_some_and(|old| old != reading.percentage && (now - self.roll_start) < 500.0);
        fill_moving || bolt_moving || low_moving || roll_moving
    }

    fn mark(reading: &BatterySnapshot, charging: bool) -> Mark {
        let connected = reading.is_power_connected();
        if connected && !charging {
            Mark::Plug
        } else if !connected && (!reading.has_battery || reading.percentage < 0) {
            Mark::Unknown
        } else {
            Mark::Empty
        }
    }

    fn roll_pose(&self, reading: &BatterySnapshot, now: f64, enabled: bool) -> (Option<i32>, f64) {
        let roll_t = progress(now - self.roll_start, 500.0);
        let rolling = enabled
            && self
                .prev_percent
                .is_some_and(|old| old != reading.percentage && roll_t < 1.0);
        (
            rolling.then_some(self.prev_percent).flatten(),
            if rolling {
                spline(roll_t, (0.23, 1.0), (0.32, 1.0))
            } else {
                1.0
            },
        )
    }

    fn blend_metrics(
        &self,
        elapsed: f64,
        target_fill: f64,
        (low, charging): (bool, bool),
    ) -> (f64, f64, f64) {
        let reduced = self.is_reduced();
        let ease = cubic_in_out(progress(elapsed, 300.0));
        let bolt_t = if reduced {
            1.0
        } else {
            1.0 - (1.0 - progress(elapsed, 250.0)).powi(3)
        };
        let low_t = cubic_in_out(progress(elapsed, 200.0));
        let low_blend = if reduced {
            f64::from(low)
        } else {
            mix(self.from.low_blend, f64::from(low), low_t)
        };
        let fill = if reduced {
            target_fill
        } else {
            mix(self.from.fill, target_fill, ease)
        };
        (
            low_blend,
            fill,
            mix(self.from.bolt, f64::from(charging), bolt_t),
        )
    }

    pub fn pose(&self, percentage: bool, now: f64) -> Pose {
        let Some(reading) = &self.reading else {
            return Pose::default();
        };
        let low = is_low_battery(reading);
        let charging = reading.has_battery && reading.is_charging && !reading.is_fully_charged();
        let (low_blend, fill, bolt) =
            self.blend_metrics(now - self.start, reading.fill_ratio(), (low, charging));
        let (prev_label, roll) = self.roll_pose(reading, now, percentage && !self.is_reduced());
        let label = if reading.has_battery {
            reading.percentage
        } else {
            -1
        };
        Pose {
            label: percentage.then_some(label),
            prev_label,
            roll,
            low,
            low_blend,
            linked: !reading.device_id.is_empty(),
            fill,
            bolt,
            mark: Self::mark(reading, charging),
        }
    }
}
