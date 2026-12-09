//! Shared mouse/keyboard receiver status; no slot-routing or configuration commands.

use hidapi::DeviceInfo;
use vnotch_core::power::BluetoothDeviceType::{Keyboard, Mouse};

use super::{WirelessBattery, catalog, device_name, hid::Descriptor, reading};

pub(super) fn read(info: &DeviceInfo) -> Vec<WirelessBattery> {
    let identity = (u32::from(info.vendor_id()) << 16) | u32::from(info.product_id());
    if !catalog::RONGYUAN.contains(&identity)
        || info.interface_number() != 2
        || (info.usage_page(), info.usage()) != (0xFFFF, 2)
    {
        return Vec::new();
    }
    let Some(device) = Descriptor::open(info)
        .filter(|device| (7..=65).contains(&device.caps.FeatureReportByteLength))
    else {
        return Vec::new();
    };
    let mut request = vec![0; usize::from(device.caps.FeatureReportByteLength)];
    request[1] = 0xF7;
    let Some(report) = device.exchange(&request, 30) else {
        return Vec::new();
    };
    slots(&report, identity == 0x3151_4011)
        .into_iter()
        .map(|(keyboard, percent)| {
            let kind = if keyboard { Keyboard } else { Mouse };
            let base = device_name(info, "Rongyuan wireless device");
            let name = format!("{base} ({})", if keyboard { "keyboard" } else { "mouse" });
            reading(&name, kind, percent, false)
        })
        .collect()
}

fn slots(report: &[u8], keyboard_flag_unused: bool) -> Vec<(bool, u8)> {
    if report.len() < 7 || report[0] != 0 || report[2..7].iter().all(|value| *value == 0) {
        return Vec::new();
    }
    [(true, 2, 4), (false, 3, 5)]
        .into_iter()
        .filter(|(keyboard, level, offline)| {
            (report[*offline] == 0 || (*keyboard && keyboard_flag_unused)) && report[*level] <= 100
        })
        .map(|(keyboard, level, _)| (keyboard, report[level]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_receiver_keeps_keyboard_and_mouse_separate() {
        assert_eq!(
            slots(&[0, 1, 72, 38, 0, 0, 1], false),
            vec![(true, 72), (false, 38)]
        );
        assert_eq!(slots(&[0, 1, 255, 38, 0, 0, 1], false), vec![(false, 38)]);
        assert_eq!(slots(&[0, 1, 72, 38, 1, 1, 1], false), Vec::new());
        assert_eq!(slots(&[0, 1, 72, 38, 1, 1, 1], true), vec![(true, 72)]);
        assert_eq!(slots(&[], false), [] as [(bool, u8); 0]);
        assert_eq!(slots(&[0; 7], true), [] as [(bool, u8); 0]);
    }
}
