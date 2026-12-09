//! ASUS ROG direct and Omni receiver battery channels.

use hidapi::{DeviceInfo, HidApi, HidDevice};
use vnotch_core::power::BluetoothDeviceType::{Headphones, Keyboard, Mouse};

use super::{
    WirelessBattery,
    catalog::{ROG, RogModel},
    hid::Descriptor,
    physical_interface, query, reading, sleeping,
};

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Vec<WirelessBattery> {
    if info.vendor_id() != 0x0B05 {
        return Vec::new();
    }
    if info.product_id() == 0x1ACE {
        return omni(api, info);
    }
    if matches!(info.product_id(), 0x1B84 | 0x1AFA | 0x1CAC) {
        return headset(api, info).into_iter().collect();
    }
    ROG.iter()
        .find(|model| model.pid == info.product_id() && matches(info, model))
        .and_then(|model| read_model(api, info, model))
        .into_iter()
        .collect()
}

fn matches(info: &DeviceInfo, model: &RogModel) -> bool {
    (model.interface == info.interface_number()
        || (model.interface < 0 && info.usage_page() >= 0xFF00))
        && model.collection.is_none_or(|tag| {
            info.path()
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains(tag)
        })
}

fn packet(device: &HidDevice, report_id: u8, command: u8, sub: u8) -> Option<Vec<u8>> {
    query(device, &[report_id, command, sub], |bytes| {
        let mut frame = bytes.to_vec();
        if report_id == 0 {
            frame.insert(0, 0);
        }
        (frame.len() >= 12
            && frame[0] == report_id
            && (frame[1..3] == [command, sub] || frame[1..3] == [0xFF, 0xAA]))
        .then_some(frame)
    })
}

fn read_model(api: &HidApi, info: &DeviceInfo, model: &RogModel) -> Option<WirelessBattery> {
    let caps = Descriptor::open(info)?.caps;
    if caps.InputReportByteLength < 12 || caps.OutputReportByteLength < 12 {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let report = packet(
        &device,
        model.report,
        0x12,
        if model.keyboard { 1 } else { 7 },
    )?;
    decode(&report, model)
}

fn decode(report: &[u8], model: &RogModel) -> Option<WirelessBattery> {
    if report.len() < 12 {
        return None;
    }
    let kind = if model.keyboard { Keyboard } else { Mouse };
    if report[1..3] == [0xFF, 0xAA] {
        return Some(sleeping(model.name, kind));
    }
    if report[..3] != [model.report, 0x12, if model.keyboard { 1 } else { 7 }] {
        return None;
    }
    let percent = report[model.offset].checked_mul(model.scale)?;
    if percent > 100 || (!model.keyboard && percent == 0) {
        return Some(sleeping(model.name, kind));
    }
    Some(reading(
        model.name,
        kind,
        percent,
        report[if model.keyboard { 9 } else { 10 }] == 1,
    ))
}

fn omni(api: &HidApi, info: &DeviceInfo) -> Vec<WirelessBattery> {
    if info.interface_number() != 2 || !info.path().to_string_lossy().contains("&col01") {
        return Vec::new();
    }
    let Some(device) = info.open_device(api).ok() else {
        return Vec::new();
    };
    let Some(report) = packet(&device, 1, 0xA0, 0) else {
        return Vec::new();
    };
    if report[1] != 0xA0 {
        return Vec::new();
    }
    let group = physical_interface(info);
    let paired: Vec<_> = report[5..]
        .chunks(4)
        .filter(|chunk| chunk.len() >= 2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    let mut batteries = Vec::new();
    for model in ROG
        .iter()
        .filter(|model| model.report != 0 && paired.contains(&model.pid))
    {
        if let Some(info) = api.device_list().find(|candidate| {
            candidate.vendor_id() == 0x0B05
                && candidate.product_id() == 0x1ACE
                && physical_interface(candidate) == group
                && matches(candidate, model)
        }) && let Some(battery) = read_model(api, info, model)
        {
            batteries.push(battery);
        }
    }
    batteries
}

fn headset(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if info.interface_number() != 3 || (info.usage_page(), info.usage()) != (0xFF00, 1) {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let cetra = info.product_id() == 0x1CAC;
    let report = packet(&device, 0xCC, 0x12, if cetra { 0x12 } else { 7 })?;
    let name = match info.product_id() {
        0x1B84 => "ROG Pelta",
        0x1AFA => "ROG Delta II",
        _ => "ROG Cetra Open Wireless",
    };
    if report[1..3] == [0xFF, 0xAA] || report[5..7] == [0xFF, 0xAA] {
        return Some(sleeping(name, Headphones));
    }
    let level = if cetra {
        report[5..7]
            .iter()
            .copied()
            .filter(|v| (1..=100).contains(v))
            .min()?
    } else {
        report[6]
    };
    if level > 100 {
        return None;
    }
    let charging = !cetra && packet(&device, 0xCC, 0x12, 8).is_some_and(|reply| reply[5] == 1);
    Some(reading(name, Headphones, level, charging))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rog_mouse_gauges_and_keyboard_percentages_use_their_own_offsets() {
        let mouse = ROG.iter().find(|model| model.pid == 0x18E5).unwrap();
        let mut report = [0; 12];
        report[..3].copy_from_slice(&[0, 0x12, 7]);
        report[5] = 3;
        assert_eq!(decode(&report, mouse).unwrap().percentage, Some(75));
        report[5] = 5;
        assert!(decode(&report, mouse).unwrap().asleep);
        assert!(decode(&[], mouse).is_none());
        let keyboard = ROG.iter().find(|model| model.keyboard).unwrap();
        report[..3].copy_from_slice(&[keyboard.report, 0x12, 1]);
        report[keyboard.offset] = 68;
        report[9] = 1;
        let result = decode(&report, keyboard).unwrap();
        assert_eq!(result.percentage, Some(68));
        assert!(result.charging);
    }
}
