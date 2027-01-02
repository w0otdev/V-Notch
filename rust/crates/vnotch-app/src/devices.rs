//! Device identities and fallback behavior follow UI/MonitorSelection.cs and SettingsWindow.Camera.cs.
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::{NotchPosition as Anchor, PointI32, RectI32, round_to_i32_ties_even};
use vnotch_core::power::BluetoothBatteryDevice;
use vnotch_core::settings::{
    AUTO_BLUETOOTH_BATTERY_DEVICE_ID, NotchPosition, NotchSettings, SYSTEM_BATTERY_DEVICE_ID,
};
use vnotch_rust::sys::{m04::desktop_probe::monitor_get_device_id_utf8, m07::mixer, webcam};
use windows_sys::Win32::Foundation::{LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Queries local Windows hardware on an interactive desktop"]
    fn local_device_choices_match_windows_endpoints() -> crate::Result<()> {
        let devices = Devices {
            displays: displays(),
            cameras: webcam::enumerate_color_devices()?,
            speakers: mixer::enumerate_devices(0).map_err(std::io::Error::from_raw_os_error)?,
            batteries: vnotch_rust::sys::m05::PowerBtMonitorHost::default()
                .refresh_devices_blocking(true)?,
        };
        println!(
            "Displays {}, cameras {}, outputs {}, Bluetooth batteries {}",
            devices.displays.len(),
            devices.cameras.len(),
            devices.speakers.len(),
            devices.batteries.len()
        );
        let locale = LocaleService::new(&[]);
        for (index, speaker) in devices.speakers.iter().enumerate() {
            let (labels, selected) = devices.speaker_choices(&speaker.id, &locale);
            assert_eq!(selected, Some(index + 1));
            assert!(labels[index + 1] == speaker.friendly_name);
        }
        for camera in &devices.cameras {
            assert!(!camera.id.is_empty() && !camera.name.is_empty());
        }
        for (index, battery) in devices.batteries.iter().enumerate() {
            assert_eq!(
                devices.battery_choices(&battery.id, &locale).1,
                Some(index + 2)
            );
        }
        Ok(())
    }

    #[test]
    fn custom_anchor_refits_on_every_resize_at_negative_origins_and_mixed_dpi() -> crate::Result<()>
    {
        let displays = [
            Display {
                id: "primary".into(),
                bounds: RECT {
                    left: 0,
                    top: 0,
                    right: 2560,
                    bottom: 1440,
                },
                ..Default::default()
            },
            Display {
                id: "dock".into(),
                bounds: RECT {
                    left: -1920,
                    top: -240,
                    right: 0,
                    bottom: 840,
                },
                ..Default::default()
            },
        ];
        let placement = Placement::capture(&displays, POINT { x: -4, y: 837 }).unwrap();
        let mut data = NotchSettings::default();
        Placement::apply(Some(&placement), &mut data);
        assert_eq!(selected(&displays, &data), Some(1));
        let screen = resolve(&displays, &data).unwrap();
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for (width, height) in [(230.0, 34.0), (488.0, 164.0), (920.0, 276.0), (230.0, 34.0)] {
                let point = screen.place(&data, (width, height), scale)?;
                let x = (width * scale).ceil();
                let y = (height * scale).ceil();
                assert_eq!(f64::from(point.x), -(x / 2.0).ceil());
                assert_eq!(f64::from(point.y), 840.0 - y);
            }
        }
        assert_eq!(
            Placement::capture(&displays, POINT { x: 1, y: 10 })
                .unwrap()
                .index,
            0
        );
        assert_eq!(
            Placement::capture(&displays, POINT { x: -1500, y: 1100 })
                .unwrap()
                .index,
            1
        );
        assert!(Placement::capture(&[], POINT::default()).is_none());
        Ok(())
    }

    #[test]
    fn banner_space_uses_work_area_and_custom_anchor_before_island_inset() {
        let screen = Display {
            work: RECT {
                left: -800,
                top: -300,
                right: -200,
                bottom: 300,
            },
            ..Default::default()
        };
        assert_eq!(screen.notification_area(-400, 1.5, false), (400.0, 400.0));
        assert_eq!(screen.notification_area(150, 1.5, true), (400.0, 92.0));
    }

    #[test]
    fn tray_width_uses_the_selected_work_area_in_dips() {
        let mut screen = Display {
            bounds: RECT {
                left: -1440,
                right: 0,
                top: -160,
                bottom: 900,
            },
            work: RECT {
                left: -1392,
                right: 0,
                top: -160,
                bottom: 900,
            },
            ..Default::default()
        };
        assert_eq!(screen.tray_width(1.5), 848.0);
        assert_eq!(screen.tray_width(2.0), 616.0);
        assert_eq!(screen.tray_width(1.0), 920.0);
        screen.work.left = -900;
        assert_eq!(screen.tray_width(2.0), 420.0);
    }

    #[test]
    fn monitor_choices_keep_disconnected_identity_and_follow_reconnection() {
        let locale = LocaleService::new(&[]);
        let mut devices = Devices::default();
        let mut data = NotchSettings {
            monitor_device_id: "dock".into(),
            monitor_index: 4,
            ..Default::default()
        };
        devices.displays.push(Display {
            id: "primary".into(),
            primary: true,
            ..Default::default()
        });
        let (names, current) = devices.monitor_choices(&data, &locale);
        assert_eq!(current, Some(1));
        assert_eq!(names[1], locale.get("settings.display.disconnected"));
        devices.displays.push(Display {
            id: "DOCK".into(),
            ..Default::default()
        });
        devices.displays.swap(0, 1);
        let (names, current) = devices.monitor_choices(&data, &locale);
        assert_eq!(current, Some(0));
        assert_eq!(names.len(), 2);
        data.monitor_device_id.clear();
        assert_eq!(devices.monitor_choices(&data, &locale).1, Some(0));
        devices.displays.clear();
        assert_eq!(devices.monitor_choices(&data, &locale).1, None);
    }

    #[test]
    fn reconnect_uses_stable_identity_instead_of_a_recycled_index() {
        let primary = Display {
            id: "primary".into(),
            primary: true,
            ..Default::default()
        };
        let external = Display {
            id: "usb".into(),
            bounds: RECT {
                left: -1920,
                right: 0,
                top: -100,
                bottom: 980,
            },
            ..Default::default()
        };
        let screens = vec![external, primary];
        let mut data = NotchSettings {
            monitor_device_id: "unplugged".into(),
            ..Default::default()
        };
        assert_eq!(selected(&screens, &data), None);
        assert!(resolve(&screens, &data).unwrap().primary);
        data.monitor_device_id = "USB".into();
        data.monitor_index = 1;
        let point = resolve(&screens, &data).unwrap().anchor();
        assert_eq!((point.x, point.y), (-960, -100));
        data.monitor_device_id.clear();
        assert_eq!(selected(&screens, &data), Some(1));
        assert!(resolve(&[], &data).is_none());
    }
}

#[derive(Clone, Default)]
pub struct Display {
    pub id: String,
    pub name: String,
    bounds: RECT,
    pub(crate) work: RECT,
    primary: bool,
}

#[derive(Clone)]
pub struct Placement {
    pub index: i32,
    pub device_id: String,
    pub position: NotchPosition,
}

impl Placement {
    pub fn capture(displays: &[Display], point: POINT) -> Option<Self> {
        let (index, screen) = displays
            .iter()
            .enumerate()
            .filter(|(_, screen)| {
                screen.bounds.right > screen.bounds.left && screen.bounds.bottom > screen.bounds.top
            })
            .min_by_key(|(_, screen)| screen.distance_squared(point))?;
        let position = Anchor::from_anchor(
            screen.rect(),
            PointI32 {
                x: point.x,
                y: point.y,
            },
        );
        Some(Self {
            index: i32::try_from(index).ok()?,
            device_id: screen.id.clone(),
            position: NotchPosition {
                x_fraction: position.x_fraction,
                y_fraction: position.y_fraction,
            },
        })
    }

    pub fn apply(placement: Option<&Self>, settings: &mut NotchSettings) {
        // Reset position clears the anchor while retaining the selected monitor.
        settings.custom_notch_position = placement.map(|p| p.position.clone());
        if let Some(p) = placement {
            settings.monitor_device_id.clone_from(&p.device_id);
            settings.monitor_index = p.index;
        }
    }
}

impl Display {
    fn rect(&self) -> RectI32 {
        RectI32 {
            left: self.bounds.left,
            top: self.bounds.top,
            width: self.bounds.right - self.bounds.left,
            height: self.bounds.bottom - self.bounds.top,
        }
    }

    fn distance_squared(&self, point: POINT) -> u64 {
        let bounds = self.bounds;
        let x = point.x.clamp(bounds.left, bounds.right - 1);
        let y = point.y.clamp(bounds.top, bounds.bottom - 1);
        let dx = u64::from(point.x.abs_diff(x));
        let dy = u64::from(point.y.abs_diff(y));
        (dx * dx).saturating_add(dy * dy)
    }

    pub fn place(
        &self,
        data: &NotchSettings,
        (width, height): (f64, f64),
        scale: f64,
    ) -> crate::Result<POINT> {
        let Some(position) = &data.custom_notch_position else {
            return Ok(self.anchor());
        };
        let anchor = Anchor {
            x_fraction: position.x_fraction,
            y_fraction: position.y_fraction,
        };
        let point = anchor.resolve(
            self.rect(),
            round_to_i32_ties_even((width * scale).ceil()),
            round_to_i32_ties_even((height * scale).ceil()),
        )?;
        Ok(POINT {
            x: point.x,
            y: point.y,
        })
    }

    pub(crate) fn work_size(&self) -> (f64, f64) {
        (
            f64::from(self.work.right) - f64::from(self.work.left),
            f64::from(self.work.bottom) - f64::from(self.work.top),
        )
    }

    pub fn notification_area(&self, anchor_y: i32, scale: f64, island: bool) -> (f64, f64) {
        let width = f64::from(self.work.right) - f64::from(self.work.left);
        let height = f64::from(self.work.bottom) - f64::from(anchor_y.max(self.work.top));
        let inset = if island { 8.0 } else { 0.0 };
        (width / scale, (height / scale - inset).max(0.0))
    }

    pub fn tray_width(&self, scale: f64) -> f64 {
        let width = self.work.right - self.work.left;
        (f64::from(width) / scale - 80.0).clamp(420.0, 920.0)
    }

    pub fn anchor(&self) -> POINT {
        POINT {
            x: self.bounds.left + (self.bounds.right - self.bounds.left) / 2,
            y: self.bounds.top,
        }
    }

    pub fn label(&self, index: usize, locale: &LocaleService) -> String {
        let mut label = locale
            .get("settings.display.name")
            .replace("{0}", &(index + 1).to_string());
        if self.primary {
            label.push_str(&locale.get("settings.display.primary"));
        }
        let width = self.bounds.right - self.bounds.left;
        let height = self.bounds.bottom - self.bounds.top;
        format!("{label} ({width} × {height})")
    }
}

pub fn selected(displays: &[Display], data: &NotchSettings) -> Option<usize> {
    if data.monitor_device_id.is_empty() {
        usize::try_from(data.monitor_index)
            .ok()
            .filter(|&idx| idx < displays.len())
    } else {
        displays
            .iter()
            .position(|item| item.id.eq_ignore_ascii_case(&data.monitor_device_id))
    }
}

pub fn resolve<'a>(displays: &'a [Display], data: &NotchSettings) -> Option<&'a Display> {
    selected(displays, data)
        .map(|index| &displays[index])
        .or_else(|| displays.iter().find(|d| d.primary))
        .or_else(|| displays.first())
}

unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, ctx: LPARAM) -> i32 {
    let mut info = MONITORINFOEXW::default();
    let Ok(size) = u32::try_from(size_of::<MONITORINFOEXW>()) else {
        return 0;
    };
    info.monitorInfo.cbSize = size;
    // SAFETY: EnumDisplayMonitors lends the handle and invokes us synchronously with the
    // exclusive Vec below. The base MONITORINFO is the first member of MONITORINFOEXW.
    unsafe {
        if GetMonitorInfoW(monitor, &raw mut info.monitorInfo) != 0 {
            let list = &mut *(ctx as *mut Vec<MONITORINFOEXW>);
            list.push(info);
        }
    }
    1
}

pub fn displays() -> Vec<Display> {
    let mut items: Vec<MONITORINFOEXW> = Vec::new();
    // SAFETY: No DC or clipping rectangle. The vector outlives all synchronous callbacks.
    let ok = unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect),
            (&raw mut items) as LPARAM,
        )
    };
    if ok == 0 {
        crate::media::report(format_args!(
            "Enumerating displays failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    items
        .into_iter()
        .map(|info| {
            let n = info
                .szDevice
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(info.szDevice.len());
            let name = String::from_utf16_lossy(&info.szDevice[..n]);
            Display {
                id: monitor_get_device_id_utf8(&name),
                name,
                bounds: info.monitorInfo.rcMonitor,
                work: info.monitorInfo.rcWork,
                primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            }
        })
        .collect()
}

#[derive(Clone, Default)]
pub struct Devices {
    pub displays: Vec<Display>,
    pub batteries: Vec<BluetoothBatteryDevice>,
    pub cameras: Vec<webcam::devices::WebcamDeviceInfo>,
    pub speakers: Vec<vnotch_core::audio::mixer::AudioDeviceInfo>,
}

impl Devices {
    pub fn monitor_choices(
        &self,
        data: &NotchSettings,
        locale: &LocaleService,
    ) -> (Vec<String>, Option<usize>) {
        let mut labels: Vec<_> = self
            .displays
            .iter()
            .enumerate()
            .map(|(i, display)| display.label(i, locale))
            .collect();
        let current = selected(&self.displays, data).or_else(|| {
            if data.monitor_device_id.is_empty() {
                return (!labels.is_empty()).then_some(0);
            }
            let index = labels.len();
            labels.push(locale.get("settings.display.disconnected"));
            Some(index)
        });
        (labels, current)
    }

    pub fn same_search_options(&self, other: &Self) -> bool {
        self.batteries == other.batteries
            && self.cameras == other.cameras
            && self.speakers == other.speakers
            && self.displays.len() == other.displays.len()
            && self.displays.iter().zip(&other.displays).all(|(a, b)| {
                a.primary == b.primary
                    && a.bounds.right - a.bounds.left == b.bounds.right - b.bounds.left
                    && a.bounds.bottom - a.bounds.top == b.bounds.bottom - b.bounds.top
            })
    }

    pub fn battery_ids<'a>(&'a self, selected: &'a str) -> impl Iterator<Item = &'a str> {
        let known = [SYSTEM_BATTERY_DEVICE_ID, AUTO_BLUETOOTH_BATTERY_DEVICE_ID]
            .into_iter()
            .chain(self.batteries.iter().map(|device| device.id.as_str()));
        // A paired device can be offline or absent on a different PC.
        let missing = !known.clone().any(|id| id.eq_ignore_ascii_case(selected));
        known.chain(missing.then_some(selected))
    }

    pub fn battery_choices(
        &self,
        selected: &str,
        locale: &LocaleService,
    ) -> (Vec<String>, Option<usize>) {
        let current = self
            .battery_ids(selected)
            .position(|id| id.eq_ignore_ascii_case(selected));
        let unavailable = |name: &str| {
            locale
                .get("settings.batteryDevice.unavailable")
                .replace("{0}", name)
        };
        let mut labels = vec![
            locale.get("settings.batteryDevice.system"),
            locale.get("settings.batteryDevice.auto"),
        ];
        labels.extend(self.batteries.iter().map(|device| {
            if !device.is_connected {
                unavailable(&device.name)
            } else if device.has_reading() {
                format!("{} · {}%", device.name, device.percentage)
            } else {
                format!("{} · —", device.name)
            }
        }));
        if current == Some(labels.len()) {
            labels.push(unavailable(selected));
        }
        (labels, current)
    }

    pub fn speaker_choices(
        &self,
        selected: &str,
        locale: &LocaleService,
    ) -> (Vec<String>, Option<usize>) {
        let mut labels = vec![locale.get("settings.visualizerAudio.default")];
        labels.extend(
            self.speakers
                .iter()
                .map(|device| device.friendly_name.clone()),
        );
        let index = if selected.trim().is_empty() {
            0
        } else if let Some(index) = self
            .speakers
            .iter()
            .position(|device| device.id == selected)
        {
            index + 1
        } else {
            labels.push(
                locale
                    .get("settings.visualizerAudio.unavailable")
                    .replace("{0}", selected),
            );
            labels.len() - 1
        };
        (labels, Some(index))
    }

    pub fn discover() -> Self {
        let cameras = webcam::enumerate_color_devices().unwrap_or_else(|error| {
            crate::media::report(format_args!("Camera enumeration failed: {error}"));
            Vec::new()
        });
        let speakers = mixer::enumerate_devices(0).unwrap_or_else(|error| {
            crate::media::report(format_args!("Output device enumeration failed: {error}"));
            Vec::new()
        });
        Self {
            displays: displays(),
            batteries: Vec::new(),
            cameras,
            speakers,
        }
    }
}
