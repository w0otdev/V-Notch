//! MSI VERSA 300 Elite and Clutch GM31 read-only telemetry.

use hidapi::{DeviceInfo, HidApi};
use vnotch_core::power::BluetoothDeviceType::Mouse;

use super::{WirelessBattery, query, reading, sleeping};

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if info.vendor_id() != 0x0DB0 || info.interface_number() != 1 {
        return None;
    }
    let (page, usage, name) = match info.product_id() {
        0x9E22 => (0xFF0D, 0xB0, "MSI VERSA 300 Elite Wireless"),
        0x0D3C | 0x0D3B => (0xFF00, 1, "MSI Clutch GM31 Lightweight Wireless"),
        _ => return None,
    };
    if (info.usage_page(), info.usage()) != (page, usage) {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = [0; 65];
    request[1..3].copy_from_slice(&[0x0F, 0x20]);
    let (level, charging) = query(&device, &request, level)?;
    Some(if level == 0 && !charging {
        sleeping(name, Mouse)
    } else {
        reading(name, Mouse, level, charging)
    })
}

fn level(report: &[u8]) -> Option<(u8, bool)> {
    if report.len() < 15 || !report.starts_with(&[0x0F, 0x20]) {
        return None;
    }
    let value = report[14] & 0x7F;
    (value <= 100).then_some((value, report[14] & 0x80 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_masks_the_charging_bit_and_rejects_error_echoes() {
        let mut report = [0; 65];
        report[..2].copy_from_slice(&[0x0F, 0x20]);
        report[14] = 0x80 | 0x56;
        assert_eq!(level(&report), Some((86, true)));
        report[14] = 127;
        assert_eq!(level(&report), None);
        report[0] = 0xFF;
        assert_eq!(level(&report), None);
        assert_eq!(level(&[]), None);
    }
}
