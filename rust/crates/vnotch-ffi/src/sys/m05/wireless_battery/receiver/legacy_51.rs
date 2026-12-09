//! Keychron 1K and Darmoshark Telink receivers share a small status mailbox in report 51.

use hidapi::DeviceInfo;
use vnotch_core::power::BluetoothDeviceType::Mouse;

use super::{WirelessBattery, hid::Descriptor, reading};

pub(super) fn read(info: &DeviceInfo) -> Option<WirelessBattery> {
    if info.usage_page() != 0x8C {
        return None;
    }
    let keychron = info.vendor_id() == 0x3434
        && (matches!(info.product_id(), 0xD030 | 0xD031)
            || keychron_name(info.product_id()).is_some());
    let darmoshark = info.vendor_id() == 0x248A && matches!(info.product_id(), 0xFF30 | 0xFF31);
    if !keychron && !darmoshark {
        return None;
    }
    let device = Descriptor::open(info)?;
    if !(16..=1001).contains(&device.caps.FeatureReportByteLength) {
        return None;
    }
    if darmoshark {
        return darmoshark_read(&device, info.product_id());
    }
    let report = mailbox(&device, 6)?;
    let (product, level, charging) = keychron_level(&report)?;
    Some(reading(keychron_name(product)?, Mouse, level, charging))
}

fn mailbox(device: &Descriptor, command: u8) -> Option<Vec<u8>> {
    let mut request = vec![0; usize::from(device.caps.FeatureReportByteLength)];
    request[..2].copy_from_slice(&[0x51, command]);
    let mut report = device.exchange(&request, 40)?;
    for _ in 0..4 {
        if report.starts_with(&[0x51, command]) {
            return Some(report);
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
        report = device.get_feature(0x51)?;
    }
    None
}

fn keychron_name(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0xD032 | 0xD033 => "Keychron M3",
        0xD035 => "Keychron M1",
        0xD036 | 0xD03E => "Keychron M3 mini",
        0xD03B => "Keychron M2",
        0xD03D => "Keychron M2 mini",
        0xD03F => "Keychron M6",
        0xD044 => "Keychron M7",
        _ => return None,
    })
}

fn keychron_level(report: &[u8]) -> Option<(u16, u8, bool)> {
    if report.len() < 13
        || !report.starts_with(&[0x51, 6, 1])
        || report[4..6] != [0x34, 0x34]
        || report[11] > 100
        || report[12] > 1
    {
        return None;
    }
    Some((
        u16::from_le_bytes([report[6], report[7]]),
        report[11],
        report[12] == 1,
    ))
}

fn darmoshark_read(device: &Descriptor, pid: u16) -> Option<WirelessBattery> {
    let (product, name) = if pid == 0xFF30 {
        (0xFF12u16, "Darmoshark M3")
    } else {
        (0xFF18, "Darmoshark M3S")
    };
    let bound = mailbox(device, 3)?;
    if bound.len() < 8
        || bound[3..5] != [0x8A, 0x24]
        || bound[5..7] != product.to_le_bytes()
        || bound[7] == 0
    {
        return None;
    }
    let report = mailbox(device, 6)?;
    if report.len() < 12
        || report[2] != 1
        || report[4..6] != [0x8A, 0x24]
        || report[6..8] != product.to_le_bytes()
        || report[11] > 100
    {
        return None;
    }
    Some(reading(name, Mouse, report[11], false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keychron_status_requires_a_paired_mouse_identity() {
        let report = [0x51, 6, 1, 0, 0x34, 0x34, 0x33, 0xD0, 0, 0, 0, 68, 1];
        assert_eq!(keychron_level(&report), Some((0xD033, 68, true)));
        assert_eq!(keychron_name(0xD033), Some("Keychron M3"));
        assert_eq!(keychron_name(0x0A50), None);
        let mut wrong = report;
        wrong[4] = 0x35;
        assert_eq!(keychron_level(&wrong), None);
        wrong[4] = 0x34;
        wrong[11] = 255;
        assert_eq!(keychron_level(&wrong), None);
        assert_eq!(keychron_level(&[]), None);
    }
}
