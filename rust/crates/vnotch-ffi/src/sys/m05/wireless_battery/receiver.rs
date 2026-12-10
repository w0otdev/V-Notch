//! Read-only battery queries on known USB receiver HID collections.

mod atk_bitmouse;
mod catalog;
mod compx;
mod corsair;
mod feature_mice;
mod generic;
mod headsets;
mod hid;
mod hyperx;
mod keyboards;
mod legacy_51;
mod logitech;
mod mchose;
mod msi;
mod razer;
mod razer_headset;
mod rog;
mod rongyuan;
mod sinowealth;
mod steelseries;
mod voltage;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use hidapi::{BusType, DeviceInfo, HidApi, HidDevice};
use parking_lot::Mutex;
use vnotch_core::power::{BluetoothDeviceType, detect_bluetooth_device_type};

use super::{Level, WirelessBattery};

type ReceiverReading = (String, WirelessBattery);
static SCAN: Mutex<Option<(Instant, Vec<ReceiverReading>)>> = Mutex::new(None);
const REQUEST_TIMEOUT_MS: u64 = 700;
const MAX_RECEIVER_DEVICES: usize = 64;

pub(super) fn read_devices() -> Vec<WirelessBattery> {
    let mut cache = SCAN.lock();
    if let Some((time, devices)) = cache.as_ref()
        && time.elapsed() < Duration::from_secs(2)
    {
        return devices.iter().map(|(_, reading)| reading.clone()).collect();
    }
    let mut devices = HidApi::new().map_or_else(|_| Vec::new(), |api| scan(&api));
    devices.truncate(MAX_RECEIVER_DEVICES);
    if let Some((_, previous)) = cache.as_ref() {
        retain_sleeping_levels(&mut devices, previous);
    }
    let readings = devices.iter().map(|(_, reading)| reading.clone()).collect();
    *cache = Some((Instant::now(), devices));
    readings
}

fn retain_sleeping_levels(devices: &mut [ReceiverReading], previous: &[ReceiverReading]) {
    let ids: Vec<_> = devices.iter().map(|(id, _)| id.clone()).collect();
    for (id, device) in devices.iter_mut() {
        let mut matches = previous.iter().filter(|(last_id, _)| last_id == id);
        if ids.iter().filter(|candidate| *candidate == id).count() == 1
            && let Some((_, last)) = matches.next()
            && matches.next().is_none()
        {
            if device.asleep {
                device.percentage = last.percentage;
            }
            if device.radio_id != 0 && generic_name(&device.name) && !generic_name(&last.name) {
                device.name.clone_from(&last.name);
            }
        }
    }
}

fn scan(api: &HidApi) -> Vec<ReceiverReading> {
    let usb_devices: Vec<_> = api
        .device_list()
        .filter(|info| matches!(info.bus_type(), BusType::Usb))
        .collect();
    let mut batteries: Vec<_> = logitech::scan(api, &usb_devices)
        .into_iter()
        .map(|reading| (format!("logitech:{}", reading.name), reading))
        .collect();
    let mut read = HashSet::new();
    for info in usb_devices {
        if batteries.len() >= MAX_RECEIVER_DEVICES {
            break;
        }
        let id = physical_interface(info);
        if read.contains(&id) {
            continue;
        }
        let results = read_vendor(api, info);
        if !results.is_empty() {
            read.insert(id.clone());
            for reading in results {
                append_reading(&mut batteries, &id, reading);
            }
        }
    }
    batteries
}

fn append_reading(devices: &mut Vec<ReceiverReading>, interface: &str, reading: WirelessBattery) {
    let id = if reading.radio_id == 0 {
        format!("{interface}:{:?}:{}", reading.kind, reading.name)
    } else {
        format!("radio:{:x}", reading.radio_id)
    };
    if reading.radio_id != 0
        && let Some((_, previous)) = devices.iter_mut().find(|(key, _)| key == &id)
    {
        if (previous.asleep && !reading.asleep)
            || (!reading.asleep && reading.charging && !previous.charging)
        {
            *previous = reading;
        }
        return;
    }
    devices.push((id, reading));
}

fn read_vendor(api: &HidApi, info: &DeviceInfo) -> Vec<WirelessBattery> {
    let multiple = match info.vendor_id() {
        0x0B05 => rog::read(api, info),
        0x1B1C => corsair::read(api, info),
        _ => Vec::new(),
    };
    if !multiple.is_empty() {
        return multiple;
    }
    let slots = rongyuan::read(info);
    if !slots.is_empty() {
        return slots;
    }
    let mut reading = match info.vendor_id() {
        0x1038 => steelseries::read(api, info),
        0x1532 => razer::read(info).or_else(|| razer_headset::read(api, info)),
        0x03F0 | 0x0951 => hyperx::read(api, info).or_else(|| read_hyperx(api, info)),
        0x373B => atk_bitmouse::read(api, info).or_else(|| compx::read(api, info)),
        _ => compx::read(api, info),
    }
    .or_else(|| sinowealth::read(api, info))
    .or_else(|| feature_mice::read(info))
    .or_else(|| legacy_51::read(info))
    .or_else(|| mchose::read(api, info))
    .or_else(|| msi::read(api, info))
    .or_else(|| keyboards::read(api, info))
    .or_else(|| headsets::read(api, info))
    .or_else(|| generic::read(api, info));
    refine_receiver_name(info, &mut reading);
    reading.into_iter().collect()
}

fn refine_receiver_name(info: &DeviceInfo, reading: &mut Option<WirelessBattery>) {
    // A multi-slot receiver's USB serial identifies the receiver, not an individual slot.
    // Those protocols return above and supply their own per-slot names.
    if let Some(device) = reading
        && generic_name(&device.name)
        && let Some(serial) = info.serial_number()
        && let Some(name) =
            super::super::power::usb_sibling_name(info.vendor_id(), info.product_id(), serial)
        && !generic_name(&name)
    {
        device.name = name;
    }
}

fn sleeping(name: &str, kind: BluetoothDeviceType) -> WirelessBattery {
    WirelessBattery {
        radio_id: 0,
        name: name.into(),
        kind,
        percentage: None,
        level: None,
        charging: false,
        asleep: true,
        controller_number: None,
    }
}

fn device_name(info: &DeviceInfo, fallback: &str) -> String {
    let product = info.product_string().unwrap_or_default().trim();
    if generic_name(product) {
        fallback.to_owned()
    } else {
        product.to_owned()
    }
}

fn generic_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.is_empty()
        || lower.contains("receiver")
        || lower.contains("dongle")
        || matches!(
            lower.as_str(),
            "mouse" | "keyboard" | "headset" | "usb input device" | "hid battery device"
        )
        || [
            "wireless mouse",
            "wireless keyboard",
            "wireless headset",
            "wireless device",
        ]
        .iter()
        .filter_map(|suffix| lower.strip_suffix(*suffix))
        .any(|prefix| generic_receiver_brand(prefix.trim_end()))
}

fn generic_receiver_brand(prefix: &str) -> bool {
    matches!(
        prefix,
        "" | "atk"
            | "cherry xtrfy"
            | "compx"
            | "corsair"
            | "g-wolves"
            | "hecate"
            | "hitscan"
            | "logitech"
            | "mchose"
            | "pulsar"
            | "razer"
            | "redragon"
            | "rongyuan"
            | "sonix"
            | "vaxee"
            | "wlmouse"
            | "glorious / sinowealth"
    )
}

fn infer_kind(
    api: &HidApi,
    info: &DeviceInfo,
    fallback: BluetoothDeviceType,
) -> BluetoothDeviceType {
    let known = detect_bluetooth_device_type(info.product_string().unwrap_or_default());
    if known != BluetoothDeviceType::Unknown {
        return known;
    }
    let usages: Vec<_> = api
        .device_list()
        .filter(|other| {
            other.vendor_id() == info.vendor_id()
                && other.product_id() == info.product_id()
                && other.usage_page() == 1
        })
        .map(DeviceInfo::usage)
        .collect();
    if usages.iter().filter(|usage| **usage == 6).count() >= 2 {
        return BluetoothDeviceType::Keyboard;
    }
    if usages.contains(&2) {
        return BluetoothDeviceType::Mouse;
    }
    if usages.contains(&6) {
        return BluetoothDeviceType::Keyboard;
    }
    if usages.iter().any(|usage| matches!(usage, 4 | 5)) {
        return BluetoothDeviceType::GameController;
    }
    fallback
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
        radio_id: 0,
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
    query_for(
        device,
        command,
        Duration::from_millis(REQUEST_TIMEOUT_MS),
        decode,
    )
}

fn query_for<T>(
    device: &HidDevice,
    command: &[u8],
    timeout: Duration,
    decode: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    drain(device);
    device.write(command).ok()?;
    read_response(device, timeout, decode)
}

fn read_response<T>(
    device: &HidDevice,
    timeout: Duration,
    decode: impl Fn(&[u8]) -> Option<T>,
) -> Option<T> {
    let deadline = Instant::now() + timeout;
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
    if info.vendor_id() != 0x03F0
        || (info.product_id(), info.usage_page(), info.usage()) != (0x028E, 0xFF00, 1)
    {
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
    fn generic_descriptions_yield_to_product_names() {
        assert!(generic_name("Wireless mouse 8k dongle-L"));
        assert!(generic_name("Pulsar wireless mouse"));
        assert!(!generic_name("ATK A9 Ultimate"));
        assert!(!generic_name("Pulsar X2 Wireless Mouse"));
    }

    #[test]
    fn a_mouse_on_its_cable_and_receiver_is_one_device_but_other_radios_stay_separate() {
        let mut receiver = sleeping("ATK wireless mouse", BluetoothDeviceType::Mouse);
        receiver.radio_id = 0x373B_0012_3456;
        let mut cable = reading("ATK A9 Ultimate", BluetoothDeviceType::Mouse, 80, true);
        cable.radio_id = receiver.radio_id;
        let mut devices = Vec::new();
        append_reading(&mut devices, "dongle", receiver.clone());
        append_reading(&mut devices, "cable", cable);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].1.percentage, Some(80));
        assert_eq!(devices[0].1.name, "ATK A9 Ultimate");
        let mut next = Vec::new();
        append_reading(&mut next, "dongle", receiver.clone());
        retain_sleeping_levels(&mut next, &devices);
        assert_eq!(next[0].1.percentage, Some(80));
        assert_eq!(next[0].1.name, "ATK A9 Ultimate");
        receiver.radio_id += 1;
        append_reading(&mut devices, "second dongle", receiver);
        assert_eq!(devices.len(), 2);
    }

    #[test]
    fn sleeping_receiver_keeps_last_level_without_claiming_it_is_charging() {
        let previous = vec![(
            "receiver-a".to_owned(),
            reading("ATK wireless mouse", BluetoothDeviceType::Mouse, 72, true),
        )];
        let mut sleeping = previous.clone();
        sleeping[0].1.percentage = None;
        sleeping[0].1.charging = false;
        sleeping[0].1.asleep = true;
        retain_sleeping_levels(&mut sleeping, &previous);
        assert_eq!(sleeping[0].1.percentage, Some(72));
        assert!(sleeping[0].1.asleep);
        assert!(!sleeping[0].1.charging);
        sleeping[0].1.percentage = None;
        retain_sleeping_levels(&mut sleeping, &[]);
        assert_eq!(sleeping[0].1.percentage, None);
        sleeping[0].0 = "receiver-b".into();
        retain_sleeping_levels(&mut sleeping, &previous);
        assert_eq!(sleeping[0].1.percentage, None);
        sleeping.push(sleeping[0].clone());
        retain_sleeping_levels(&mut sleeping, &previous);
        assert!(
            sleeping
                .iter()
                .all(|(_, device)| device.percentage.is_none())
        );
    }

    #[test]
    fn hyperx_rejects_empty_unrelated_and_truncated_reports() {
        assert_eq!(hyperx_level(&[0x51, 0, 0, 0, 81, 1]), Some((81, true)));
        assert_eq!(hyperx_level(&[0x51, 0, 0, 0, 0, 1]), None);
        assert_eq!(hyperx_level(&[0x52, 0, 0, 0, 81, 1]), None);
        assert_eq!(hyperx_level(&[0x51, 0, 0, 0, 81]), None);
    }
}
