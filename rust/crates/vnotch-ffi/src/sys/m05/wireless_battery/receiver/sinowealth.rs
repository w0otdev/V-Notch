//! Read-only status mailboxes used by Glorious, LAMZU, G-Wolves and Hitscan.

use hidapi::{DeviceInfo, HidApi};
use vnotch_core::power::BluetoothDeviceType::Mouse;

use super::{
    WirelessBattery, catalog, device_name, hid::Descriptor, infer_kind, reading, sleeping,
};

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    let (fallback, delay, lamzu) = profile(info)?;
    let device = Descriptor::feature(info, 65)?;
    let mut request = [0; 65];
    request[3] = 2;
    request[4] = 2;
    request[6] = 0x83;
    let response = device.exchange(&request, delay)?;
    let (percent, charging, asleep) = decode(&response, lamzu)?;
    let kind = if lamzu {
        Mouse
    } else {
        infer_kind(api, info, Mouse)
    };
    let name = device_name(info, fallback);
    Some(match percent {
        Some(percent) if !asleep => reading(&name, kind, percent, charging),
        _ => sleeping(&name, kind),
    })
}

fn profile(info: &DeviceInfo) -> Option<(&'static str, u64, bool)> {
    let (vid, pid) = (info.vendor_id(), info.product_id());
    if let Some((_, _, name)) = catalog::LAMZU
        .iter()
        .find(|(vendor, pids, _)| *vendor == vid && pids.contains(&pid))
    {
        return Some((name, 100, true));
    }
    Some(match vid {
        0x258A => ("Glorious / Sinowealth wireless device", 50, false),
        0x3770 => ("Hitscan wireless mouse", 200, false),
        0x33E4 => ("G-Wolves wireless mouse", 100, false),
        0x36A7 if wlmouse(info) => ("WLMouse wireless mouse", 100, false),
        _ => return None,
    })
}

fn wlmouse(info: &DeviceInfo) -> bool {
    const PIDS: &[u16] = &[
        0xA856, 0xA860, 0xA861, 0xA866, 0xA867, 0xA868, 0xA869, 0xA870, 0xA871, 0xA874, 0xA878,
        0xA879, 0xA880, 0xA882, 0xA883, 0xA884, 0xA885,
    ];
    (info.usage_page(), info.usage()) == (0xFFFF, 0) && PIDS.contains(&info.product_id())
}

fn decode(report: &[u8], lamzu: bool) -> Option<(Option<u8>, bool, bool)> {
    let report = if lamzu && report.first() == Some(&0xA1) {
        report
    } else {
        report.get(1..)?
    };
    if report.len() < 8
        || report[3] != 2
        || report[5] != 0x83
        || !matches!(report[0], 0xA0 | 0xA1 | 0xA2 | 0xA4)
    {
        return None;
    }
    let awake = matches!(report[0], 0xA1 | 0xA2) && report[7] > 0;
    if awake && report[7] > 100 {
        return None;
    }
    Some((awake.then_some(report[7]), awake && report[6] == 1, !awake))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_requires_the_mailbox_marker_and_a_real_percentage() {
        let mut report = [0, 0xA1, 0, 0, 2, 0, 0x83, 1, 84];
        assert_eq!(decode(&report, false), Some((Some(84), true, false)));
        assert_eq!(decode(&report[1..], true), Some((Some(84), true, false)));
        report[1] = 0xA4;
        assert_eq!(decode(&report, false), Some((None, false, true)));
        report[1] = 0xA1;
        report[8] = 0;
        assert_eq!(decode(&report, false), Some((None, false, true)));
        report[8] = 101;
        assert_eq!(decode(&report, false), None);
        report[6] = 0x84;
        assert_eq!(decode(&report, false), None);
        assert_eq!(decode(&[], false), None);
    }
}
