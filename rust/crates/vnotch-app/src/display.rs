//! Display menu model. Keep custom time edits separate from system readbacks.
use vnotch_core::display::{NightLightOptions, NightLightPatch};
use vnotch_core::foundation::controls::{ElasticSliderMouseInput, elastic_slider_eval_mouse};
use vnotch_core::platform::round_to_i32_ties_even;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_schedule_write_preserves_later_edits_and_unsaved_hours() {
        let mut menu = Menu::sample("Custom");
        let edit = menu.patch(Action::Schedule).unwrap();
        menu.hours[0] = "15:4".into();
        menu.options.as_mut().unwrap().strength = 77;
        menu.save_failed(&edit, Menu::sample("Custom").options);
        assert!(menu.scheduled());
        assert_eq!(menu.hours[0], "15:4");
        assert_eq!(menu.options.as_ref().unwrap().strength, 77);
        assert_eq!(menu.error, Some("display.nightSaveFailed"));
        let edit = menu.patch(Action::Solar).unwrap();
        menu.patch(Action::Custom).unwrap();
        menu.save_failed(&edit, Menu::sample("Solar").options);
        assert!(menu.custom());
        assert_eq!(menu.error, None);
    }

    #[test]
    fn times_require_two_valid_distinct_clock_values() {
        let mut menu = Menu::sample("Custom");
        for bad in ["21:60", "24:00", "7:00", "07:00", "0+:00", "11:🕰"] {
            menu.hours[0] = bad.into();
            assert!(menu.patch(Action::Apply).is_none());
            assert_eq!(menu.error, Some("display.nightInvalidHours"));
        }
        menu.hours[0] = "23:59".into();
        let edit = menu.patch(Action::Apply).unwrap().patch;
        assert_eq!(edit.start_minutes, Some(1439));
        assert_eq!(edit.end_minutes, Some(420));
        assert_eq!(edit.strength, None);
        assert_eq!(menu.error, None);
    }

    #[test]
    fn disabling_night_light_and_missing_location_block_inapplicable_edits() {
        let mut menu = Menu::sample("Off");
        assert!(menu.patch(Action::Schedule).is_none());
        let mut menu = Menu::sample("NoLocation");
        assert!(menu.patch(Action::Solar).is_none());
        assert!(menu.custom());
        assert_eq!(
            menu.patch(Action::Schedule).unwrap().patch.schedule_enabled,
            Some(false)
        );
        assert!(menu.patch(Action::Apply).is_none());
    }

    #[test]
    fn slider_clamps_overshoot_at_both_ends() {
        assert_eq!(slider_drag(-80.0).map(|v| v.0), Some(0));
        assert_eq!(slider_drag(172.0).map(|v| v.0), Some(50));
        assert_eq!(slider_drag(302.0).map(|v| v.0), Some(100));
        let (low, left_overflow, left_dir) = slider_drag(10.0).unwrap();
        assert_eq!((low, left_dir), (0, -1));
        assert!(left_overflow < 0.0);
        let (high, right_overflow, right_dir) = slider_drag(340.0).unwrap();
        assert_eq!((high, right_dir), (100, 1));
        assert!(right_overflow > 0.0);
    }

    #[test]
    fn step_hour_wraps_midnight_and_redundant_mode_click_is_noop() {
        let mut menu = Menu::sample("Custom");
        assert!(menu.patch(Action::Custom).is_none());
        menu.hours[0] = " 23:50 ".into();
        assert!(menu.step_hour(0, 15));
        assert_eq!(menu.hours[0], "00:05");
        assert!(menu.step_hour(0, -15));
        assert_eq!(menu.hours[0], "23:50");
        menu.hours[0] = " 22:15 ".into();
        let edit = menu.patch(Action::Apply).unwrap().patch;
        assert_eq!(edit.start_minutes, Some(22 * 60 + 15));
        assert!(menu.patch(Action::Solar).is_some());
        assert!(menu.patch(Action::Solar).is_none());
        assert!(!menu.step_hour(0, 15));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Brightness,
    Theme,
    Night,
    Strength,
    Schedule,
    Solar,
    Custom,
    Hour(usize),
    Apply,
    Settings,
}

pub struct Edit {
    pub patch: NightLightPatch,
    revision: u64,
}

#[derive(Default)]
pub struct Revisions {
    latest: u64,
    strength: u64,
    schedule: u64,
    mode: u64,
    hours: u64,
}

impl Revisions {
    fn record(&mut self, patch: NightLightPatch) -> Edit {
        self.latest = self.latest.wrapping_add(1);
        if patch.strength.is_some() {
            self.strength = self.latest;
        }
        if patch.schedule_enabled.is_some() {
            self.schedule = self.latest;
        }
        if patch.sunset_to_sunrise.is_some() {
            self.mode = self.latest;
        }
        if patch.start_minutes.is_some() {
            self.hours = self.latest;
        }
        Edit {
            patch,
            revision: self.latest,
        }
    }
}

#[derive(Default)]
pub struct Menu {
    pub revisions: Revisions,
    pub brightness: Option<u8>,
    pub light: Option<bool>,
    pub options: Option<NightLightOptions>,
    pub hours: [String; 2],
    pub loading: bool,
    pub theme_pending: bool,
    pub night_pending: bool,
    pub error: Option<&'static str>,
    pub focus: Option<Action>,
}

pub fn slider_drag(x: f64) -> Option<(u8, f64, i32)> {
    let eval = elastic_slider_eval_mouse(&ElasticSliderMouseInput {
        mouse_x: x - 42.0,
        width: 260.0,
        track_edge_pad: 14.0,
        min_val: 0.0,
        max_val: 100.0,
        tick_freq: 0.1,
    })
    .ok()?;
    let value = u8::try_from(round_to_i32_ties_even(eval.snapped_value)).ok()?;
    Some((value, eval.drag_overflow, eval.overscroll_dir))
}

fn empty_patch() -> NightLightPatch {
    NightLightPatch {
        strength: None,
        schedule_enabled: None,
        sunset_to_sunrise: None,
        start_minutes: None,
        end_minutes: None,
    }
}

fn minutes(text: &str) -> Option<u16> {
    let bytes = text.trim().as_bytes();
    let [a, b, b':', c, d] = *bytes else {
        return None;
    };
    if ![a, b, c, d].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hour = (a - b'0') * 10 + b - b'0';
    let minute = (c - b'0') * 10 + d - b'0';
    (hour < 24 && minute < 60).then_some(u16::from(hour) * 60 + u16::from(minute))
}

impl Menu {
    pub fn sample(name: &str) -> Self {
        if name == "Loading" {
            return Self {
                loading: true,
                ..Self::default()
            };
        }
        let mut menu = Self {
            brightness: Some(63),
            light: Some(name == "Off"),
            ..Self::default()
        };
        menu.load_options(Some(NightLightOptions {
            enabled: Some(name != "Off"),
            strength: 42,
            sun_available: name != "NoLocation",
            schedule_enabled: matches!(name, "Solar" | "Custom" | "NoLocation"),
            sunset_to_sunrise: name == "Solar",
            start_minutes: 1260,
            end_minutes: 420,
        }));
        menu
    }

    pub fn load_options(&mut self, options: Option<NightLightOptions>) {
        if let Some(data) = &options {
            self.hours = [data.start_minutes, data.end_minutes]
                .map(|time| format!("{:02}:{:02}", time / 60, time % 60));
        }
        self.options = options;
    }

    pub fn night(&self) -> Option<bool> {
        self.options.as_ref()?.enabled
    }
    pub fn scheduled(&self) -> bool {
        self.options.as_ref().is_some_and(|n| n.schedule_enabled)
    }
    pub fn solar_available(&self) -> bool {
        self.options.as_ref().is_some_and(|n| n.sun_available)
    }
    pub fn custom(&self) -> bool {
        self.options
            .as_ref()
            .is_some_and(|n| !n.sun_available || !n.sunset_to_sunrise)
    }
    pub fn enabled(&self, action: Action) -> bool {
        let editable = self.night() == Some(true) && !self.night_pending;
        match action {
            Action::Brightness => self.brightness.is_some(),
            Action::Theme => !self.loading && !self.theme_pending,
            Action::Night => self.night().is_some() && !self.night_pending,
            Action::Strength | Action::Schedule => editable,
            Action::Solar => editable && self.scheduled() && self.solar_available(),
            Action::Custom => editable && self.scheduled(),
            Action::Hour(_) | Action::Apply => editable && self.scheduled() && self.custom(),
            Action::Settings => true,
        }
    }

    // An older write can finish after another control has been edited. Restore
    // only the fields still owned by this write and leave draft text intact.
    pub fn save_failed(&mut self, edit: &Edit, readback: Option<NightLightOptions>) {
        let last = &self.revisions;
        let id = edit.revision;
        if ![last.strength, last.schedule, last.mode, last.hours].contains(&id) {
            return;
        }
        if let (Some(current), Some(saved)) = (&mut self.options, readback) {
            if last.strength == id {
                current.strength = saved.strength;
            }
            if last.schedule == id {
                current.schedule_enabled = saved.schedule_enabled;
            }
            if last.mode == id {
                current.sunset_to_sunrise = saved.sunset_to_sunrise;
            }
        }
        if self.focus.is_some_and(|a| !self.enabled(a)) {
            self.focus = None;
        }
        self.error.get_or_insert("display.nightSaveFailed");
    }

    pub fn step_hour(&mut self, index: usize, delta_minutes: i32) -> bool {
        if index >= 2 || !self.enabled(Action::Hour(index)) {
            return false;
        }
        let Some(current) = minutes(&self.hours[index]) else {
            return false;
        };
        let next = (i32::from(current) + delta_minutes).rem_euclid(1440);
        self.hours[index] = format!("{:02}:{:02}", next / 60, next % 60);
        self.error = None;
        true
    }

    fn apply_hours(&mut self, edit: &mut NightLightPatch) -> bool {
        let start = minutes(&self.hours[0]);
        let end = minutes(&self.hours[1]);
        if start.is_none() || end.is_none() || start == end {
            self.error = Some("display.nightInvalidHours");
            return false;
        }
        edit.start_minutes = start;
        edit.end_minutes = end;
        edit.sunset_to_sunrise = Some(false);
        true
    }

    pub fn patch(&mut self, action: Action) -> Option<Edit> {
        if !self.enabled(action) {
            return None;
        }
        let mut edit = empty_patch();
        if action == Action::Apply {
            if !self.apply_hours(&mut edit) {
                return None;
            }
        } else {
            let options = self.options.as_mut()?;
            match action {
                Action::Strength => edit.strength = Some(options.strength),
                Action::Schedule => {
                    options.schedule_enabled = !options.schedule_enabled;
                    options.sunset_to_sunrise &= options.sun_available;
                    edit.schedule_enabled = Some(options.schedule_enabled);
                    edit.sunset_to_sunrise = Some(options.sunset_to_sunrise);
                }
                Action::Solar | Action::Custom => {
                    let solar = action == Action::Solar;
                    if options.sunset_to_sunrise == solar {
                        return None;
                    }
                    options.sunset_to_sunrise = solar;
                    edit.sunset_to_sunrise = Some(solar);
                }
                _ => return None,
            }
        }
        self.error = None;
        Some(self.revisions.record(edit))
    }
}
