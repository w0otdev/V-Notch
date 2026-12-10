//! Airoha RACE headsets and Alienware telemetry on their USB receiver control pipes.

use std::thread;
use std::time::Duration;

use hidapi::{DeviceInfo, HidApi};
use vnotch_core::power::BluetoothDeviceType::{Headphones, Mouse};

use super::{WirelessBattery, hid::Descriptor, query, reading};

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    match (info.vendor_id(), info.product_id()) {
        (0x1E71, 0x2101 | 0x2129) => nzxt(api, info),
        (0x413C, 0xA515) => alienware(api, info),
        _ => race(api, info),
    }
}

fn race(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    let (name, cable) = race_profile(info.vendor_id(), info.product_id())?;
    if (info.usage_page(), info.usage()) != (0xFF13, 1) {
        return None;
    }
    if !cable
        && info
            .product_string()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .ends_with("dongle")
    {
        return None;
    }
    let control = Descriptor::open(info)?;
    if control.caps.InputReportByteLength != 62 || control.caps.OutputReportByteLength != 62 {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = [0; 62];
    request[..10].copy_from_slice(&[6, 7, 0x80, 5, 0x5A, 3, 0, 0xD6, 0x0C, 0]);
    device.write(&request).ok()?;
    let mut level = None;
    for attempt in 0..10 {
        if attempt >= 3 && level.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(60));
        if let Some(report) = control.get_input(7) {
            level = race_level(&report).or(level);
        }
    }
    Some(reading(name, Headphones, level?, cable))
}

fn race_level(report: &[u8]) -> Option<u8> {
    if report.len() < 3 || report[0] != 7 || report[1] == 0 {
        return None;
    }
    let end = (3 + usize::from(report[1])).min(report.len());
    report[3..end]
        .windows(9)
        .filter_map(|frame| {
            (frame.starts_with(&[5, 0x5D, 5, 0, 0xD6, 0x0C, 0]) && frame[8] <= 100)
                .then_some(frame[8])
        })
        .next_back()
}

fn alienware(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if info.interface_number() != 5 || (info.usage_page(), info.usage()) != (0xFF13, 1) {
        return None;
    }
    let control = Descriptor::open(info)?;
    if (
        control.caps.InputReportByteLength,
        control.caps.OutputReportByteLength,
    ) != (62, 62)
    {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = [0; 62];
    request[..3].copy_from_slice(&[6, 0xC0, 0x0A]);
    device.write(&request).ok()?;
    for _ in 0..12 {
        thread::sleep(Duration::from_millis(15));
        let report = control.get_input(7)?;
        if let Some((level, charging)) = alienware_level(&report) {
            return Some(reading("Alienware AW920H", Headphones, level, charging));
        }
    }
    None
}

fn alienware_level(report: &[u8]) -> Option<(u8, bool)> {
    if report.len() < 14
        || !report.starts_with(&[7, 0xC0, 0x0A, 9, 0])
        || report[5] != 1
        || report[3..13].iter().fold(0, |sum, b| sum ^ b) != report[13]
    {
        return None;
    }
    let level = if report[8] == 1 {
        report[11]
    } else {
        report[6]
    };
    (level > 0 && level <= 100 && report[7] <= 1).then_some((level, report[7] == 1))
}

fn nzxt(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if (info.usage_page(), info.usage()) != (0xFFCA, 1) {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = [0; 64];
    request[1..6].copy_from_slice(&[0x4E, 2, 0x81, 0, 0xB0]);
    let (level, charging) = query(&device, &request, nzxt_level)?;
    Some(reading("NZXT Lift Elite", Mouse, level, charging))
}

fn nzxt_level(report: &[u8]) -> Option<(u8, bool)> {
    if report.len() < 27 || !report.starts_with(&[0x4E, 2, 0x97]) {
        return None;
    }
    let value = u16::from_le_bytes([report[17], report[18]]);
    (value <= 100)
        .then(|| (u8::try_from(value).ok(), report[22] & 1 != 0))
        .and_then(|(level, charging)| Some((level?, charging)))
}

fn race_profile(vendor: u16, product: u16) -> Option<(&'static str, bool)> {
    Some(match (vendor, product) {
        (0x3329, 0x4B18 | 0x4B19) => ("Audeze Maxwell", false),
        (0x3329, 0x4B1A | 0x4B1E) => ("Audeze Maxwell", true),
        (0x3329, 0x4B28 | 0x4B29) => ("Audeze Maxwell 2", false),
        (0x0ECB, 0x20D9) => ("AKG N9 Hybrid", false),
        (0x3738, 0x0072) => ("ENDORFY Viro Wireless", false),
        (0x34F0, 0x5310 | 0x3210) => ("Skullcandy PLYR / SLYR", false),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn race_ignores_acknowledgements_and_old_buffer_tails() {
        let frame = [7, 9, 0x80, 5, 0x5D, 5, 0, 0xD6, 0x0C, 0, 0, 62];
        assert_eq!(race_level(&frame), Some(62));
        let mut empty = frame;
        empty[1] = 0;
        assert_eq!(race_level(&empty), None);
        empty[1] = 4;
        assert_eq!(race_level(&empty), None);
        let mut acknowledgement = frame;
        acknowledgement[4] = 0x5B;
        assert_eq!(race_level(&acknowledgement), None);
        let mut invalid = frame;
        invalid[11] = 255;
        assert_eq!(race_level(&invalid), None);
    }

    #[test]
    fn alienware_and_nzxt_require_their_own_reply_headers() {
        let frame = [7, 0xC0, 0x0A, 9, 0, 1, 95, 0, 0, 28, 16, 95, 2, 6];
        assert_eq!(alienware_level(&frame), Some((95, false)));
        let mut corrupted = frame;
        corrupted[6] = 94;
        assert_eq!(alienware_level(&corrupted), None);
        assert_eq!(nzxt_level(&[0x4E, 0xE5, 0]), None);
        assert_eq!(alienware_level(&[]), None);
    }
}
