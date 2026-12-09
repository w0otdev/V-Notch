//! Model-specific read-only feature reports; unrelated USB IDs are never probed.

use hidapi::DeviceInfo;
use vnotch_core::power::BluetoothDeviceType::Mouse;

use super::{WirelessBattery, device_name, hid::Descriptor, reading, sleeping};

pub(super) fn read(info: &DeviceInfo) -> Option<WirelessBattery> {
    match (info.vendor_id(), info.product_id()) {
        (0x3057, 0x1002 | 0x2002 | 0x1011) => vaxee(info),
        (0x1915, 0xAE1C | 0xAE11 | 0xAC11 | 0xAC12 | 0xAC13 | 0xAC1C | 0xAD8C) => sora(info),
        (0x093A, 0xEB01 | 0xE020) => ten(info),
        (0x3367, 0x1970) => endgame(info),
        _ => None,
    }
}

fn vaxee(info: &DeviceInfo) -> Option<WirelessBattery> {
    if (info.usage_page(), info.usage()) != (0xFF05, 1) {
        return None;
    }
    let device = Descriptor::feature(info, 64)?;
    let mut request = [0; 64];
    request[..5].copy_from_slice(&[0x0E, 0xA5, 0x0B, 1, 1]);
    let response = device.exchange(&request, 100)?;
    let value = vaxee_value(&response, 0x0B)?
        .checked_mul(5)
        .filter(|value| *value <= 100)?;
    request[2] = 0x10;
    let charging = device
        .exchange(&request, 100)
        .and_then(|reply| vaxee_value(&reply, 0x10))
        == Some(1);
    Some(reading(
        &device_name(info, "VAXEE wireless mouse"),
        Mouse,
        value,
        charging,
    ))
}

fn vaxee_value(report: &[u8], command: u8) -> Option<u8> {
    match report {
        [0x0E, 0xA5, echo, _, 1, value, ..] if *echo == command => Some(*value),
        _ => None,
    }
}

fn sora(info: &DeviceInfo) -> Option<WirelessBattery> {
    if (info.usage_page(), info.usage()) != (0xFFA0, 1) {
        return None;
    }
    let device = Descriptor::feature(info, 32)?;
    let mut request = [0; 32];
    request[..5].copy_from_slice(&[5, 0x15, 0, 0, 1]);
    let report = device.exchange(&request, 30)?;
    let sprime = !matches!(info.product_id(), 0xAE1C | 0xAE11);
    let cable = matches!(info.product_id(), 0xAE11 | 0xAC11 | 0xAC12 | 0xAC13);
    let name = if sprime {
        "Sprime PM1"
    } else {
        "Ninjutso Sora V2"
    };
    let (percentage, charging, connected) = sora_level(&report, [sprime, cable])?;
    Some(if connected {
        reading(name, Mouse, percentage, charging)
    } else {
        sleeping(name, Mouse)
    })
}

fn sora_level(report: &[u8], [sprime, cable]: [bool; 2]) -> Option<(u8, bool, bool)> {
    if report.len() < 13 || !report.starts_with(&[5, 0x15]) || report[9] > 100 {
        return None;
    }
    let full = sprime && report[11] != 0;
    let level = if full || (!sprime && report[9] == 0) {
        100
    } else {
        report[9]
    };
    Some((level, report[10] != 0 && !full, cable || report[12] != 0))
}

fn ten(info: &DeviceInfo) -> Option<WirelessBattery> {
    if (info.usage_page(), info.usage()) != (0xFF01, 1) {
        return None;
    }
    let device = Descriptor::feature(info, 16)?;
    let mut request = [0; 16];
    request[0] = 6;
    request[4] = 1;
    request[1] = 0x13;
    let online = device.exchange(&request, 30)?;
    if !online.starts_with(&[6, 0x13]) || online[8] != 1 {
        return Some(sleeping("Ninjutso Ten / Ten Air", Mouse));
    }
    request[1] = 0x12;
    let report = device.exchange(&request, 30)?;
    if !report.starts_with(&[6, 0x12]) || report[8] > 100 {
        return None;
    }
    let value = report[8];
    request[1] = 0x11;
    let charging = device
        .exchange(&request, 30)
        .is_some_and(|report| report.starts_with(&[6, 0x11]) && report[8] == 1);
    Some(reading(
        &device_name(info, "Ninjutso Ten / Ten Air"),
        Mouse,
        value,
        charging,
    ))
}

fn endgame(info: &DeviceInfo) -> Option<WirelessBattery> {
    if (info.usage_page(), info.usage()) != (0xFF01, 2) {
        return None;
    }
    let device = Descriptor::feature(info, 64)?;
    let mut request = [0; 64];
    request[..2].copy_from_slice(&[0xA1, 0xB4]);
    let mut report = device.exchange(&request, 150)?;
    for _ in 0..2 {
        if report.get(1) != Some(&3) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        report = device.get_feature(0xA1)?;
    }
    let name = "Endgame Gear 4K wireless mouse";
    match report.as_slice() {
        [0xA1, 1, ..] if report[16] <= 100 => Some(reading(name, Mouse, report[16], false)),
        [0xA1, 8 | 0x11, ..] => Some(sleeping(name, Mouse)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vaxee_checks_command_echo_and_payload() {
        assert_eq!(vaxee_value(&[14, 0xA5, 11, 0, 1, 17], 11), Some(17));
        assert_eq!(vaxee_value(&[14, 0xA5, 16, 0, 1, 17], 11), None);
        assert_eq!(vaxee_value(&[14, 0xA5, 11, 0, 0, 17], 11), None);
        assert_eq!(vaxee_value(&[], 11), None);
    }

    #[test]
    fn sora_and_sprime_have_different_zero_and_full_semantics() {
        let mut report = [0; 32];
        report[..2].copy_from_slice(&[5, 0x15]);
        assert_eq!(
            sora_level(&report, [false, false]),
            Some((100, false, false))
        );
        assert_eq!(sora_level(&report, [true, true]), Some((0, false, true)));
        report[11] = 1;
        report[10] = 1;
        assert_eq!(sora_level(&report, [true, true]), Some((100, false, true)));
        report[9] = 255;
        assert_eq!(sora_level(&report, [false, true]), None);
        assert_eq!(sora_level(&[], [true, false]), None);
    }
}
