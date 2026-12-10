//! ATK/VXE `NearLink`, Zero and Holtek Nano receivers use distinct battery channels.

use std::time::Duration;

use hidapi::{DeviceInfo, HidApi, HidDevice};
use vnotch_core::power::BluetoothDeviceType::Mouse;

use super::{WirelessBattery, drain, hid::Descriptor, query, read_response, reading, sleeping};

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if info.vendor_id() != 0x373B {
        return None;
    }
    if info.product_id() == 0x1178 {
        return nano(api, info);
    }
    let (zero, cable) = match info.product_id() {
        0x1216 => (false, false),
        0x124C => (false, true),
        0x1154 => (true, true),
        0x124F | 0x1155 => (true, false),
        _ => return None,
    };
    if (info.usage_page(), info.usage()) != (0xFF05, 1) {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let name = if zero {
        "ATK Zero"
    } else {
        "ATK / VXE NearLink mouse"
    };
    let level = bitmouse_query(&device, [zero, cable], 7)?;
    if !(1..=100).contains(&level) {
        return Some(sleeping(name, Mouse));
    }
    let charging = if zero {
        cable && bitmouse_query(&device, [zero, cable], 8) == Some(2)
    } else {
        cable || bitmouse_query(&device, [zero, cable], 0x0F) == Some(1)
    };
    Some(reading(name, Mouse, level, charging))
}

fn bitmouse_query(device: &HidDevice, [zero, cable]: [bool; 2], command: u8) -> Option<u8> {
    let mut request = [0; 64];
    request[0] = 8;
    request[2] = 0x72;
    request[3] = 2;
    request[5] = u8::from(!zero || !cable);
    request[6] = command;
    request[7] = 1;
    request[1] = if zero {
        0x7D
    } else {
        request[2..].iter().fold(0u8, |sum, b| sum.wrapping_add(*b))
    };
    query(device, &request, |report| {
        bitmouse_value(report, command, zero)
    })
}

fn bitmouse_value(report: &[u8], command: u8, zero: bool) -> Option<u8> {
    match report {
        [8, 0x72, status, _, 0, echo, 1, value, ..]
            if *echo == command && *status != 0xFF && (!zero || *status == 0) =>
        {
            Some(*value)
        }
        _ => None,
    }
}

fn nano(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if (info.usage_page(), info.usage()) != (0xFF10, 1) {
        return None;
    }
    let caps = Descriptor::open(info)?.caps;
    if !(9..=128).contains(&caps.FeatureReportByteLength) || caps.InputReportByteLength < 11 {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = vec![0; usize::from(caps.FeatureReportByteLength)];
    request[1] = 0x82;
    drain(&device);
    device.send_feature_report(&request).ok()?;
    let (level, charging, connected) =
        read_response(&device, Duration::from_millis(700), nano_level)?;
    Some(if connected {
        reading("ATK 8K Nano mouse", Mouse, level, charging)
    } else {
        sleeping("ATK 8K Nano mouse", Mouse)
    })
}

fn nano_level(report: &[u8]) -> Option<(u8, bool, bool)> {
    if report.len() < 10 || report[0] != 0x82 {
        return None;
    }
    let level = report[8] & 0x7F;
    (level <= 100).then_some((level, report[8] & 0x80 != 0, report[9] != 0 && level != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atk_protocols_cannot_accept_each_others_frames_or_stale_zero_replies() {
        assert_eq!(
            bitmouse_value(&[8, 0x72, 0, 1, 0, 7, 1, 81], 7, true),
            Some(81)
        );
        assert_eq!(bitmouse_value(&[8, 0x72, 1, 1, 0, 7, 1, 81], 7, true), None);
        assert_eq!(
            bitmouse_value(&[8, 0x72, 0, 1, 0, 8, 1, 81], 7, false),
            None
        );
        assert_eq!(bitmouse_value(&[8, 4, 0, 0, 0, 1, 81, 1], 7, false), None);
        let mut nano = [0x82, 0, 0, 0, 0, 0, 0, 0, 0x80 | 0x44, 1];
        assert_eq!(nano_level(&nano), Some((68, true, true)));
        nano[9] = 0;
        assert_eq!(nano_level(&nano), Some((68, true, false)));
        assert_eq!(nano_level(&[]), None);
    }
}
