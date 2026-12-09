//! ATK receiver battery protocol on the vendor collection, report 08.
//! Packet layout documented by the upstream Kysona driver and ATK web driver.

use hidapi::{DeviceInfo, HidApi, HidDevice};
use vnotch_core::power::BluetoothDeviceType;

use super::{WirelessBattery, query};

const STATUS: u8 = 0x03;
const BATTERY: u8 = 0x04;
const REPORT_ID: u8 = 0x08;

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if info.product_id() != 0x11D9 || (info.usage_page(), info.usage()) != (0xFF02, 2) {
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
    // This receiver is shared by several ATK models; its USB name only identifies the dongle.
    Some(WirelessBattery {
        name: "ATK wireless mouse".into(),
        kind: BluetoothDeviceType::Mouse,
        percentage: battery.map(|(percentage, _)| percentage),
        level: None,
        charging: battery.is_some_and(|(_, charging)| charging),
        asleep: battery.is_none(),
        controller_number: None,
    })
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
