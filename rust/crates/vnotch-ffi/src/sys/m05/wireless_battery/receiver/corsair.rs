//! Corsair Void/HS headset telemetry and read-only Slipstream/Bragi properties.

use std::time::Duration;

use hidapi::{DeviceInfo, HidApi, HidDevice};
use vnotch_core::power::{
    BluetoothDeviceType,
    BluetoothDeviceType::{Headphones, Mouse},
};

use super::{
    WirelessBattery, device_name, hid::Descriptor, infer_kind, query_for, reading, sleeping,
};

const VOID: &[u16] = &[
    0x1B1C, 0x1B27, 0x0A14, 0x0A16, 0x0A17, 0x0A1D, 0x0A1A, 0x1B2A, 0x1B23, 0x1B29, 0x0A55, 0x0A51,
    0x0A52, 0x0A38, 0x0A4F, 0x0A2B, 0x0A75, 0x0A56,
];
const BRAGI: &[u16] = &[
    0x2A08, 0x2A02, 0x0A97, 0x0A64, 0x0A62, 0x0A3E, 0x0A3D, 0x2B00,
];

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Vec<WirelessBattery> {
    if info.vendor_id() != 0x1B1C {
        return Vec::new();
    }
    if VOID.contains(&info.product_id()) {
        return void(api, info).into_iter().collect();
    }
    let Some(caps) = Descriptor::open(info).map(|device| device.caps) else {
        return Vec::new();
    };
    if !matches!(caps.InputReportByteLength, 64 | 65)
        || !matches!(caps.OutputReportByteLength, 64 | 65)
        || !(info.usage_page() == 0xFF42
            || (BRAGI.contains(&info.product_id())
                && (info.usage_page() >= 0xFF00 || info.interface_number() == 4)))
    {
        return Vec::new();
    }
    let Some(device) = info.open_device(api).ok() else {
        return Vec::new();
    };
    let mut mailbox = Bragi {
        device,
        framing: None,
        numbered: caps.OutputReportByteLength == 64,
    };
    let mut batteries = Vec::new();
    for target in [9u8, 10, 11, 8] {
        if target == 8 && !batteries.is_empty() {
            break;
        }
        if let Some(battery) = bragi_battery(&mut mailbox, api, info, target) {
            batteries.push(battery);
        }
    }
    batteries
}

fn void(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if !matches!(info.usage_page(), 0xFFC5 | 0xFF00) {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let (level, charging, connected) =
        query_for(&device, &[0xC9, 0x64], Duration::from_secs(1), void_level)?;
    let name = device_name(info, "Corsair wireless headset");
    Some(if connected {
        reading(&name, Headphones, level, charging)
    } else {
        sleeping(&name, Headphones)
    })
}

fn void_level(report: &[u8]) -> Option<(u8, bool, bool)> {
    if report.len() < 5 || report[0] != 0xC9 || report[1] != 0x64 {
        return None;
    }
    let level = report[2] & 0x7F;
    (level <= 100 && matches!(report[4], 0 | 1 | 2 | 4 | 5)).then_some((
        level,
        matches!(report[4], 4 | 5),
        report[4] != 0,
    ))
}

struct Bragi {
    device: HidDevice,
    framing: Option<bool>,
    numbered: bool,
}

impl Bragi {
    fn get(&mut self, target: u8, property: u8) -> Option<u32> {
        for plain in [false, true] {
            if self.framing.is_some_and(|mode| mode != plain) {
                continue;
            }
            let request = if plain {
                vec![0, target, 2, property]
            } else if self.numbered {
                vec![2, target, 2, property]
            } else {
                vec![0, 2, target, 2, property]
            };
            let result = query_for(
                &self.device,
                &request,
                Duration::from_millis(300),
                |report| bragi_value(report, target, plain),
            );
            if result.is_some() {
                self.framing = Some(plain);
                return result;
            }
        }
        None
    }
}

fn bragi_value(report: &[u8], target: u8, plain: bool) -> Option<u32> {
    let payload = if plain {
        report
    } else {
        report.strip_prefix(&[2])?
    };
    if payload.len() < 7 || payload[..3] != [target & 7, 2, 0] {
        return None;
    }
    Some(u32::from_le_bytes(payload[3..7].try_into().ok()?))
}

fn bragi_battery(
    mailbox: &mut Bragi,
    api: &HidApi,
    info: &DeviceInfo,
    target: u8,
) -> Option<WirelessBattery> {
    let paired_id = if target == 8 {
        u32::from(info.product_id())
    } else {
        mailbox.get(target, 0x12)?
    };
    if paired_id == 0 || paired_id > 0xFFFF {
        return None;
    }
    let level = mailbox.get(target, 0x0F)?;
    if level > 1000 {
        return None;
    }
    let (name, kind) = if paired_id == 0x1B7E {
        ("Corsair Dark Core RGB Pro SE".into(), Mouse)
    } else if paired_id & 0xFF00 == 0x0A00 {
        (device_name(info, "Corsair wireless headset"), Headphones)
    } else {
        (
            device_name(info, &format!("Corsair wireless device {}", target & 7)),
            infer_kind(api, info, BluetoothDeviceType::Unknown),
        )
    };
    let charging = mailbox.get(target, 0x10) == Some(1);
    Some(reading(
        &name,
        kind,
        u8::try_from((level + 5) / 10).ok()?,
        charging,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corsair_responses_check_slot_status_and_framing() {
        assert_eq!(
            bragi_value(&[2, 1, 2, 0, 0xDE, 3, 0, 0], 9, false),
            Some(990)
        );
        assert_eq!(bragi_value(&[1, 2, 0, 0xDE, 3, 0, 0], 9, true), Some(990));
        assert_eq!(bragi_value(&[2, 1, 2, 0, 0xDE, 3, 0, 0], 10, false), None);
        assert_eq!(bragi_value(&[2, 1, 2, 5, 0, 0, 0, 0], 9, false), None);
        assert_eq!(bragi_value(&[], 8, false), None);
        assert_eq!(
            void_level(&[0xC9, 0x64, 0x80 | 0x47, 0, 4]),
            Some((71, true, true))
        );
        assert_eq!(
            void_level(&[0xC9, 0x64, 71, 0, 0]),
            Some((71, false, false))
        );
        assert_eq!(void_level(&[0xC9, 0x65, 71, 0, 4]), None);
    }
}
