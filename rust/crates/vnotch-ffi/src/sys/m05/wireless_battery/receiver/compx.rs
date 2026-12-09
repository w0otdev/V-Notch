//! CompX/Kysona battery protocol shared by ATK, VXE, Pulsar and other mouse families.
//! Packet layout documented by the upstream Kysona driver and ATK web driver.

use hidapi::{DeviceInfo, HidApi, HidDevice};
use vnotch_core::power::BluetoothDeviceType;

use super::hid::Descriptor;
use super::{WirelessBattery, query};

const STATUS: u8 = 0x03;
const BATTERY: u8 = 0x04;
const REPORT_ID: u8 = 0x08;

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if !supports(info.vendor_id(), info.product_id())
        || (info.usage_page(), info.usage()) != (0xFF02, 2)
    {
        return None;
    }
    let caps = Descriptor::open(info)?.caps;
    if caps.InputReportByteLength < 17
        || caps.OutputReportByteLength < 17
        || (info.product_id() == 0xFB40 && caps.OutputReportByteLength != 17)
    {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let status = exchange(&device, STATUS);
    let battery = if status.is_some_and(|report| report[6] == 0) {
        None
    } else {
        exchange(&device, BATTERY).and_then(|report| battery_level(&report))
    };
    if status.is_none() && battery.is_none() {
        return None;
    }
    Some(WirelessBattery {
        radio_id: radio_id(info.vendor_id(), status.as_ref()),
        name: name(info),
        kind: BluetoothDeviceType::Mouse,
        percentage: battery.map(|(percentage, _)| percentage),
        level: None,
        charging: battery.is_some_and(|(_, charging)| charging),
        asleep: battery.is_none(),
        controller_number: None,
    })
}

fn radio_id(vendor: u16, status: Option<&[u8; 17]>) -> u64 {
    if vendor != 0x373B {
        return 0;
    }
    let Some(report) = status else {
        return 0;
    };
    let address = u32::from_be_bytes([0, report[7], report[8], report[9]]);
    if matches!(address, 0 | 0x00FF_FFFF) {
        return 0;
    }
    (u64::from(vendor) << 32) | u64::from(address)
}

fn supports(vid: u16, pid: u16) -> bool {
    match vid {
        0x3554 => pid != 0xFA09,
        0x373B => !matches!(pid, 0x11CA | 0x11CB | 0x1203 | 0x1204 | 0x1178),
        0x3770 | 0x33E4 | 0x3710 => true,
        0x35BB => matches!(pid, 0xD3FA..=0xD3FD),
        0x1B1C => matches!(pid, 0x2B2A | 0x2B34),
        0x046A => pid == 0x0330,
        0x260D => matches!(pid, 0x1154 | 0x1196 | 0x1114 | 0x1143),
        _ => false,
    }
}

fn name(info: &DeviceInfo) -> String {
    let fallback = match info.vendor_id() {
        0x373B if info.product_id() == 0x11B6 => "ATK A9 Ultimate",
        0x373B => "ATK wireless mouse",
        0x3710 => "Pulsar wireless mouse",
        0x3770 => "Hitscan Hyperlight",
        0x33E4 => "G-Wolves wireless mouse",
        0x35BB => "HECATE wireless mouse",
        0x1B1C => "Corsair Sabre V2 Pro",
        0x046A => "CHERRY XTRFY wireless mouse",
        0x260D if matches!(info.product_id(), 0x1154 | 0x1196) => "DAREU A950 Wing",
        0x260D => "Zenith Pro",
        0x3554 if matches!(info.product_id(), 0xF55D | 0xF5D5 | 0xF55E) => {
            "Redragon wireless mouse"
        }
        _ => "CompX wireless mouse",
    };
    super::device_name(info, fallback)
}

fn exchange(device: &HidDevice, command: u8) -> Option<[u8; 17]> {
    let mut request = [0; 17];
    request[0] = REPORT_ID;
    request[1] = command;
    request[16] = checksum(&request);
    query(device, &request, |bytes| {
        let frame: [u8; 17] = bytes.get(..17)?.try_into().ok()?;
        (frame[0] == REPORT_ID
            && frame[1] == command
            && frame[2] == 0
            && frame[5] >= 1
            && frame[16] == checksum(&frame))
        .then_some(frame)
    })
}

fn checksum(frame: &[u8; 17]) -> u8 {
    frame[..16]
        .iter()
        .fold(0x55u8, |sum, byte| sum.wrapping_sub(*byte))
}

fn battery_level(report: &[u8; 17]) -> Option<(u8, bool)> {
    (report[0] == REPORT_ID
        && report[1] == BATTERY
        && report[2] == 0
        && report[5] >= 2
        && report[16] == checksum(report)
        && report[6] <= 100)
        .then_some((report[6], report[7] != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atk_radio_identity_survives_the_link_changing_to_usb() {
        let mut status = [0; 17];
        status[7..10].copy_from_slice(&[0x12, 0x34, 0x56]);
        let offline = radio_id(0x373B, Some(&status));
        status[6] = 1;
        assert_eq!(radio_id(0x373B, Some(&status)), offline);
        assert_ne!(offline, 0);
        assert_eq!(radio_id(0x3554, Some(&status)), 0);
        assert_eq!(radio_id(0x373B, None), 0);
        status[7..10].fill(0);
        assert_eq!(radio_id(0x373B, Some(&status)), 0);
    }

    #[test]
    fn battery_report_checks_command_checksum_and_percentage() {
        let mut frame = [0; 17];
        frame[0] = REPORT_ID;
        frame[1] = BATTERY;
        frame[5] = 4;
        frame[6] = 72;
        frame[7] = 1;
        frame[16] = checksum(&frame);
        assert_eq!(battery_level(&frame), Some((72, true)));
        frame[2] = 1;
        frame[16] = checksum(&frame);
        assert_eq!(battery_level(&frame), None);
        frame[2] = 0;
        frame[16] = checksum(&frame);
        frame[6] = 73;
        assert_eq!(battery_level(&frame), None);
        frame[6] = 255;
        frame[16] = checksum(&frame);
        assert_eq!(battery_level(&frame), None);
        frame[6] = 72;
        frame[1] = STATUS;
        frame[16] = checksum(&frame);
        assert_eq!(battery_level(&frame), None);
    }
}
