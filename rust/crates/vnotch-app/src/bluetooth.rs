//! Wireless battery and Bluetooth menu data from the same provider as WPF.
use std::borrow::Cow;
use std::sync::Arc;
use vnotch_core::i18n::LocaleService;
use vnotch_core::power::BluetoothDeviceType as Kind;
use vnotch_rust::events::{
    SharedSlice, SharedStr, SharedText, share_slice, share_str, static_text,
};
use vnotch_rust::sys::m05::wireless_battery::{Level, WirelessBattery};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireless_and_bluetooth_share_the_readings_but_not_their_empty_values() {
        let locale = LocaleService::new(&[]);
        locale.set_language("en");
        let menu = Menu::sample("Wireless6");
        assert_eq!(menu.devices[2].value(&locale, true), "—");
        assert_eq!(menu.devices[2].value(&locale, false), "");
        assert_eq!(menu.devices[5].title(&locale), "Xbox controller 1");
        assert_eq!(menu.devices[5].value(&locale, true), "Low");
    }

    #[test]
    fn percentage_follows_dotnet_p0_for_all_bundled_cultures() {
        let locale = LocaleService::new(&[]);
        let menu = Menu::sample("Devices3");
        for &language in vnotch_core::i18n::DEFAULT_LANGUAGE_ORDER {
            locale.set_language(language);
            let expected = match language {
                "ar" => "82٪\u{061c}",
                "ru" | "de" | "fr" | "es" => "82 %",
                "tr" => "%82",
                _ => "82%",
            };
            for wireless in [true, false] {
                assert_eq!(
                    menu.devices[0].value(&locale, wireless),
                    expected,
                    "{language}"
                );
            }
        }
    }

    #[test]
    fn scrolling_clamps_after_devices_disconnect() {
        let mut menu = Menu::sample("Devices7");
        menu.scroll(1200.0);
        assert!((menu.offset - 47.48).abs() < 0.001);
        menu.devices.truncate(3);
        menu.scroll(0.0);
        assert_eq!(menu.offset, 0.0);
    }

    #[test]
    fn device_names_and_snapshots_share_immutable_arc_storage_zero_copy() {
        let locale = LocaleService::new(&[]);
        let menu = Menu::sample("Devices3");
        let snapshot = menu.devices_snapshot();
        let cloned_snapshot = Arc::clone(&snapshot);
        assert_eq!(snapshot.as_ptr(), cloned_snapshot.as_ptr());
        assert_eq!(
            menu.devices[0].name_shared().as_ptr(),
            snapshot[0].name_shared().as_ptr()
        );
        assert!(matches!(
            menu.devices[0].title_cow(&locale),
            Cow::Borrowed(_)
        ));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Radio,
    Open,
    Settings,
    Device(usize),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    pub kind: Kind,
    name: SharedStr,
    controller: Option<u32>,
    pub percent: Option<u8>,
    level: Option<Level>,
    pub asleep: bool,
    pub charging: bool,
}

impl From<WirelessBattery> for Device {
    fn from(device: WirelessBattery) -> Self {
        Self {
            kind: device.kind,
            name: share_str(device.name),
            controller: device.controller_number,
            percent: device.percentage,
            level: device.level,
            asleep: device.asleep,
            charging: device.charging,
        }
    }
}

impl Device {
    pub fn same_source(&self, other: &Self) -> bool {
        self.kind == other.kind && self.name == other.name && self.controller == other.controller
    }

    #[allow(
        dead_code,
        reason = "Additive zero-copy accessor for shared Bluetooth device names"
    )]
    pub fn name_shared(&self) -> SharedStr {
        Arc::clone(&self.name)
    }

    pub fn title_cow(&self, locale: &LocaleService) -> Cow<'_, str> {
        self.controller.map_or_else(
            || Cow::Borrowed(&*self.name),
            |n| {
                Cow::Owned(
                    locale
                        .get("battery.wireless.controller")
                        .replace("{0}", &n.to_string()),
                )
            },
        )
    }

    pub fn title(&self, locale: &LocaleService) -> String {
        self.title_cow(locale).into_owned()
    }

    pub fn value_cow(&self, locale: &LocaleService, wireless: bool) -> SharedText {
        if let Some(p) = self.percent {
            // Both WPF wireless menus use the active culture's P0 pattern.
            return Cow::Owned(match locale.current_culture().as_str() {
                "ar-SA" => format!("{p}٪\u{061c}"),
                "ru-RU" | "de-DE" | "fr-FR" | "es-ES" => format!("{p} %"),
                "tr-TR" => format!("%{p}"),
                _ => format!("{p}%"),
            });
        }
        let key = match self.level {
            Some(Level::Empty) => "battery.wireless.level.empty",
            Some(Level::Low) => "battery.wireless.level.low",
            Some(Level::Medium) => "battery.wireless.level.medium",
            Some(Level::Full) => "battery.wireless.level.full",
            None => {
                return if wireless {
                    static_text("—")
                } else {
                    static_text("")
                };
            }
        };
        Cow::Owned(locale.get(key))
    }

    pub fn value(&self, locale: &LocaleService, wireless: bool) -> String {
        self.value_cow(locale, wireless).into_owned()
    }
    pub fn status(&self) -> &'static str {
        if self.asleep {
            "battery.wireless.asleep"
        } else if self.charging {
            "battery.charging"
        } else {
            "bluetooth.connected"
        }
    }
}

#[derive(Clone, Default, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Radio power, capability, loading and panel selection are independent"
)]
pub struct Menu {
    pub wireless: bool,
    pub radio: bool,
    pub available: bool,
    pub loading: bool,
    pub error: Option<&'static str>,
    pub devices: Vec<Device>,
    pub offset: f64,
    pub focus: Option<Action>,
}

impl Menu {
    #[allow(
        dead_code,
        reason = "Additive zero-copy accessor for Bluetooth device list snapshots"
    )]
    pub fn devices_snapshot(&self) -> SharedSlice<Device> {
        share_slice(self.devices.clone())
    }
    #[expect(
        clippy::too_many_lines,
        reason = "Mirror the seven device fixtures in CaptureBluetoothMenu"
    )]
    pub fn sample(name: &str) -> Self {
        let wireless = name.starts_with("Wireless");
        let n = name
            .chars()
            .last()
            .and_then(|c| c.to_digit(10))
            .unwrap_or_default();
        let devices = [
            ("Fenda F380X", Kind::Headphones, Some(82)),
            ("Wireless keyboard", Kind::Keyboard, Some(56)),
            ("Living room TV", Kind::Unknown, None),
            ("Mouse", Kind::Mouse, Some(14)),
            ("Speaker", Kind::Speaker, Some(45)),
            ("", Kind::GameController, None),
            ("Phone", Kind::Phone, Some(67)),
        ]
        .into_iter()
        .take(n as usize)
        .map(|(name, kind, percent)| Device {
            name: name.into(),
            kind,
            percent,
            controller: (kind == Kind::GameController).then_some(1),
            level: (kind == Kind::GameController).then_some(Level::Low),
            charging: kind == Kind::Speaker,
            asleep: kind == Kind::Keyboard,
        })
        .collect();
        Self {
            wireless,
            devices,
            radio: n > 0,
            available: !matches!(name, "Loading" | "Error"),
            loading: name == "Loading",
            error: (name == "Error").then_some("bluetooth.menu.changeFailed"),
            ..Self::default()
        }
    }
    pub fn width(&self) -> f64 {
        if self.wireless { 274.0 } else { 318.0 }
    }
    pub fn row(&self) -> f64 {
        if self.wireless { 36.0 } else { 47.64 }
    }
    pub fn extent(&self) -> f64 {
        self.row() * f64::from(u32::try_from(self.devices.len()).unwrap_or_default())
    }
    pub fn viewport(&self) -> f64 {
        self.extent().min(if self.wireless { 230.0 } else { 286.0 })
    }
    pub fn scroll(&mut self, delta: f64) {
        self.offset = (self.offset + delta).clamp(0.0, self.extent() - self.viewport());
    }
}
