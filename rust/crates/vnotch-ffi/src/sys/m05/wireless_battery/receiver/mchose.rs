//! MCHOSE inverted mouse status and BLK headset battery reports.

use hidapi::{DeviceInfo, HidApi};
use vnotch_core::power::BluetoothDeviceType::{Headphones, Mouse};

use super::{WirelessBattery, device_name, hid::Descriptor, query, reading, sleeping};

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if matches!(
        (info.vendor_id(), info.product_id()),
        (0x291D, 0x385D) | (0x3837, 0x6009 | 0x600A | 0x600D)
    ) {
        return headset(api, info);
    }
    if !(info.vendor_id() == 0x5253
        || (info.vendor_id() == 0x3837
            && matches!(
                info.product_id(),
                0x100C | 0x100B | 0x100A | 0x1001 | 0x1012
            )))
        || (info.usage_page(), info.usage()) != (0xFF01, 1)
    {
        return None;
    }
    let device = Descriptor::feature(info, 65)?;
    let mut request = [0xFF; 65];
    request[0] = 0x12;
    request[1] = !6;
    let report = device.exchange(&request, 50)?;
    let (level, charging) = mouse_level(&report, info.vendor_id(), info.product_id())?;
    let name = device_name(info, "MCHOSE wireless mouse");
    Some(level.map_or_else(
        || sleeping(&name, Mouse),
        |level| reading(&name, Mouse, level, charging),
    ))
}

fn mouse_level(report: &[u8], vendor: u16, product: u16) -> Option<(Option<u8>, bool)> {
    if report.len() < 13 || !report.starts_with(&[0x12, !6]) {
        return None;
    }
    let mut payload = [0; 11];
    for (target, source) in payload.iter_mut().zip(&report[2..13]) {
        *target = !source;
    }
    if payload.iter().all(|b| *b == 0) {
        return Some((None, false));
    }
    let paired_vendor = u16::from_le_bytes([payload[0], payload[1]]);
    let paired_product = u16::from_le_bytes([payload[2], payload[3]]);
    let ultra =
        (vendor, product, paired_vendor, paired_product) == (0x5253, 0x1020, 0x3837, 0x4016);
    if paired_vendor != vendor && !(vendor == 0x3837 && paired_vendor == 0x41E4) && !ultra {
        return None;
    }
    (payload[9] <= 100 && payload[10] <= 1).then_some((Some(payload[9]), payload[10] == 1))
}

fn headset(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if !matches!(info.usage_page(), 0xFF90 | 0xFF82) || info.usage() != 1 {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = [0; 64];
    request[..3].copy_from_slice(&[0x55, 0x65, 1]);
    let (level, charging) = query(&device, &request, headset_level)?;
    let name = device_name(info, "MCHOSE wireless headset");
    Some(level.map_or_else(
        || sleeping(&name, Headphones),
        |level| reading(&name, Headphones, level, charging),
    ))
}

fn headset_level(report: &[u8]) -> Option<(Option<u8>, bool)> {
    match report {
        [0x55, 0x65, _, 26, ..] => Some((None, false)),
        [0x55, 0x65, level @ 0..=100, state @ 2..=4, ..] => Some((Some(*level), *state == 3)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverted_status_requires_the_paired_vendor_and_a_real_level() {
        let mut reply = [0xFF; 65];
        reply[0] = 0x12;
        reply[1] = !6;
        assert_eq!(mouse_level(&reply, 0x3837, 0x100C), Some((None, false)));
        for (index, value) in [0xE4, 0x41, 1, 0, 0, 0, 0, 1, 9, 78, 1]
            .into_iter()
            .enumerate()
        {
            reply[index + 2] = !value;
        }
        assert_eq!(mouse_level(&reply, 0x3837, 0x100C), Some((Some(78), true)));
        assert_eq!(mouse_level(&reply, 0x5253, 0x1020), None);
        assert_eq!(headset_level(&[0x55, 0x65, 82, 3]), Some((Some(82), true)));
        assert_eq!(headset_level(&[0x55, 0x65, 82, 26]), Some((None, false)));
        assert_eq!(headset_level(&[0x55, 0x65, 255, 2]), None);
        assert_eq!(headset_level(&[]), None);
    }
}
