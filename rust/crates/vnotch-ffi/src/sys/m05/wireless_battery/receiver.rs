//! Read-only battery queries on known USB receiver HID collections.

mod atk;
mod logitech;
mod razer;
mod steelseries;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use hidapi::{BusType, DeviceInfo, HidApi, HidDevice};
use parking_lot::Mutex;
use vnotch_core::power::BluetoothDeviceType;

use super::{Level, WirelessBattery};

static SCAN: Mutex<Option<(Instant, Vec<WirelessBattery>)>> = Mutex::new(None);
const REQUEST_TIMEOUT_MS: u64 = 700;

pub(super) fn read_devices() -> Vec<WirelessBattery> {
    let mut cache = SCAN.lock();
    if let Some((time, devices)) = cache.as_ref()
        && time.elapsed() < Duration::from_secs(2)
    {
        return devices.clone();
    }
    let mut devices = HidApi::new().map_or_else(|_| Vec::new(), |api| scan(&api));
    if let Some((_, previous)) = cache.as_ref() {
        retain_sleeping_levels(&mut devices, previous);
    }
    *cache = Some((Instant::now(), devices.clone()));
    devices
}

fn retain_sleeping_levels(devices: &mut [WirelessBattery], previous: &[WirelessBattery]) {
    let names: Vec<_> = devices.iter().map(|device| device.name.clone()).collect();
    for device in devices.iter_mut().filter(|device| device.asleep) {
        let mut matches = previous
            .iter()
            .filter(|last| last.name == device.name && last.kind == device.kind);
        if names.iter().filter(|name| **name == device.name).count() == 1
            && let Some(last) = matches.next()
            && matches.next().is_none()
        {
            device.percentage = last.percentage;
        }
    }
}

fn scan(api: &HidApi) -> Vec<WirelessBattery> {
    let usb_devices: Vec<_> = api
        .device_list()
        .filter(|info| matches!(info.bus_type(), BusType::Usb))
        .collect();
    let mut batteries = logitech::scan(api, &usb_devices);
    let mut read = HashSet::new();
    for info in usb_devices
        .into_iter()
        .filter(|info| matches!(info.vendor_id(), 0x1038 | 0x1532 | 0x03F0 | 0x373B))
    {
        let id = physical_interface(info);
        if read.contains(&id) {
            continue;
        }
        let result = match info.vendor_id() {
            0x1038 => steelseries::read(api, info),
            0x1532 => razer::read(info),
            0x03F0 => read_hyperx(api, info),
            0x373B => atk::read(api, info),
            _ => None,
        };
        if let Some(result) = result {
            read.insert(id);
            batteries.push(result);
        }
    }
    batteries
}

pub(super) fn same_name(left: &str, right: &str) -> bool {
    fn normalized(name: &str) -> String {
        let mut name = name.trim().to_lowercase();
        if let Some(stripped) = name
            .strip_prefix("logitech ")
            .or_else(|| name.strip_prefix("logi "))
        {
            name = stripped.to_owned();
        }
        for suffix in [
            " hyperspeed dongle",
            " wireless receiver",
            " receiver",
            " dongle",
            " (wireless)",
        ] {
            if let Some(stripped) = name.strip_suffix(suffix) {
                name.truncate(stripped.len());
                break;
            }
        }
        name
    }
    normalized(left) == normalized(right)
}

// HID collections from one Windows interface have the same instance stem.
fn physical_interface(info: &DeviceInfo) -> String {
    let path = info.path().to_string_lossy().to_ascii_lowercase();
    let mut parts = path.split('#').skip(1);
    if let (Some(hardware), Some(instance)) = (parts.next(), parts.next())
        && let Some((interface, _)) = hardware.rsplit_once("&col")
        && let Some((stem, _)) = instance.rsplit_once('&')
    {
        return format!("{interface}#{stem}");
    }
    path
}

fn reading(
    name: &str,
    kind: BluetoothDeviceType,
    percentage: u8,
    charging: bool,
) -> WirelessBattery {
    WirelessBattery {
        name: name.into(),
        kind,
        percentage: Some(percentage),
        level: None,
        charging,
        asleep: false,
        controller_number: None,
    }
}

fn drain(device: &HidDevice) {
    let mut buffer = [0; 128];
    for _ in 0..16 {
        if !matches!(device.read_timeout(&mut buffer, 0), Ok(1..)) {
            break;
        }
    }
}

fn query<T>(device: &HidDevice, command: &[u8], decode: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    drain(device);
    device.write(command).ok()?;
    let deadline = Instant::now() + Duration::from_millis(REQUEST_TIMEOUT_MS);
    let mut buffer = [0; 128];
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let wait = i32::try_from(left.as_millis()).ok()?.max(1);
        let count = device.read_timeout(&mut buffer, wait).ok()?;
        if count == 0 {
            break;
        }
        if let Some(value) = decode(&buffer[..count]) {
            return Some(value);
        }
    }
    None
}

fn read_hyperx(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    // 03f0:028e is the original Pulsefire Haste Wireless dongle. Haste 2 uses a different protocol.
    if (info.product_id(), info.usage_page(), info.usage()) != (0x028E, 0xFF00, 1) {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let (percent, charging) = query(&device, &[0, 0x51], hyperx_level)?;
    Some(reading(
        "HyperX Pulsefire Haste Wireless",
        BluetoothDeviceType::Mouse,
        percent,
        charging,
    ))
}

fn hyperx_level(report: &[u8]) -> Option<(u8, bool)> {
    match report {
        [0x51, _, _, _, percent @ 1..=100, status @ 0..=2, ..] => Some((*percent, *status == 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeping_receiver_keeps_last_level_without_claiming_it_is_charging() {
        let previous = vec![reading(
            "ATK wireless mouse",
            BluetoothDeviceType::Mouse,
            72,
            true,
        )];
        let mut sleeping = previous.clone();
        sleeping[0].percentage = None;
        sleeping[0].charging = false;
        sleeping[0].asleep = true;
        retain_sleeping_levels(&mut sleeping, &previous);
        assert_eq!(sleeping[0].percentage, Some(72));
        assert!(sleeping[0].asleep);
        assert!(!sleeping[0].charging);
        sleeping[0].percentage = None;
        retain_sleeping_levels(&mut sleeping, &[]);
        assert_eq!(sleeping[0].percentage, None);
        sleeping.push(sleeping[0].clone());
        retain_sleeping_levels(&mut sleeping, &previous);
        assert!(sleeping.iter().all(|device| device.percentage.is_none()));
    }

    #[test]
    fn hyperx_rejects_empty_unrelated_and_truncated_reports() {
        assert_eq!(hyperx_level(&[0x51, 0, 0, 0, 81, 1]), Some((81, true)));
        assert_eq!(hyperx_level(&[0x51, 0, 0, 0, 0, 1]), None);
        assert_eq!(hyperx_level(&[0x52, 0, 0, 0, 81, 1]), None);
        assert_eq!(hyperx_level(&[0x51, 0, 0, 0, 81]), None);
    }
}
