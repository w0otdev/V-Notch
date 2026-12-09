use std::fs::OpenOptions;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::thread;
use std::time::Duration;

use hidapi::DeviceInfo;
use vnotch_core::power::BluetoothDeviceType;
use vnotch_core::power::BluetoothDeviceType::{Keyboard, Mouse};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetFeature, HidD_GetPreparsedData,
    HidD_SetFeature, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

use super::{WirelessBattery, catalog, device_name, reading};

const REPORT_SIZE: usize = 91;
const BATTERY: u8 = 0x80;
const CHARGING: u8 = 0x84;

fn model(pid: u16) -> Option<(&'static str, BluetoothDeviceType, i32, u8)> {
    Some(match pid {
        0x007B => ("Razer Viper Ultimate", Mouse, 2, 0x3F),
        0x007D => ("Razer DeathAdder V2 Pro", Mouse, 2, 0x3F),
        0x0088 => ("Razer Basilisk Ultimate", Mouse, 2, 0x3F),
        0x00A6 => ("Razer Viper V2 Pro", Mouse, 0, 0x1F),
        0x00AB => ("Razer Basilisk V3 Pro", Mouse, 0, 0x1F),
        0x00B7 | 0x00C3 => ("Razer DeathAdder V3 Pro", Mouse, 0, 0x1F),
        0x00B8 => ("Razer Viper V3 HyperSpeed", Mouse, 0, 0x1F),
        0x00C1 => ("Razer Viper V3 Pro", Mouse, 0, 0x1F),
        0x025C => ("Razer BlackWidow V3 Pro", Keyboard, 2, 0x9F),
        0x0271 => ("Razer BlackWidow V3 Mini HyperSpeed", Keyboard, 2, 0x9F),
        0x0290 => ("Razer DeathStalker V2 Pro", Keyboard, 2, 0x9F),
        0x0296 => ("Razer DeathStalker V2 Pro Tenkeyless", Keyboard, 2, 0x9F),
        0x02BA => ("Razer BlackWidow V4 Mini HyperSpeed", Keyboard, 2, 0x9F),
        _ => extra_model(pid)?,
    })
}

fn extra_model(pid: u16) -> Option<(&'static str, BluetoothDeviceType, i32, u8)> {
    Some(match pid {
        0x02D2 => (
            "Razer BlackWidow V4 Low-profile Tenkeyless HyperSpeed",
            Keyboard,
            2,
            0x9F,
        ),
        0x02D5 => (
            "Razer BlackWidow V4 Tenkeyless HyperSpeed",
            Keyboard,
            2,
            0x9F,
        ),
        _ if catalog::RAZER_MICE.contains(&pid) => ("Razer wireless mouse", Mouse, -1, 0x1F),
        0x02C9 => (
            "Razer BlackWidow V4 Low-profile HyperSpeed",
            Keyboard,
            2,
            0x9F,
        ),
        0x0258 | 0x0292 | 0x0298 | 0x02B9 | 0x02CD | 0x02D4 | 0x02D7 => {
            ("Razer wireless keyboard", Keyboard, 2, 0x1F)
        }
        0x025A => ("Razer BlackWidow V3 Pro", Keyboard, 2, 0x3F),
        _ => return None,
    })
}

pub(super) fn read(info: &DeviceInfo) -> Option<WirelessBattery> {
    let (name, kind, interface, transaction) = model(info.product_id())?;
    if interface >= 0 && info.interface_number() != interface {
        return None;
    }
    // Some Razer receivers expose the feature mailbox on the system mouse collection.
    // Open with zero access so Windows continues to own the input stream.
    let file = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(info.path().to_str().ok()?)
        .ok()?;
    let device = file.as_raw_handle();
    if !has_power_report(device) {
        return None;
    }
    let (raw, transaction) = [transaction, 0x3F, 0xFF]
        .into_iter()
        .find_map(|tid| query_power(device, tid, BATTERY).map(|level| (level, tid)))?;
    let percent = u8::try_from((u16::from(raw) * 100 + 127) / 255).ok()?;
    let charging = query_power(device, transaction, CHARGING) == Some(1);
    Some(reading(&device_name(info, name), kind, percent, charging))
}

fn has_power_report(device: HANDLE) -> bool {
    let mut preparsed = 0;
    let mut caps = HIDP_CAPS::default();
    // SAFETY: device is an open HID handle. HID owns the returned preparsed data until freed.
    unsafe {
        if !HidD_GetPreparsedData(device, &raw mut preparsed) {
            return false;
        }
        let status = HidP_GetCaps(preparsed, &raw mut caps);
        HidD_FreePreparsedData(preparsed);
        status == HIDP_STATUS_SUCCESS && usize::from(caps.FeatureReportByteLength) == REPORT_SIZE
    }
}

fn query_power(device: HANDLE, transaction: u8, command: u8) -> Option<u8> {
    let request = power_request(transaction, command);
    let size = u32::try_from(REPORT_SIZE).ok()?;
    let mut send = true;
    for delay in [18, 40, 40] {
        // SAFETY: device has a feature report of this size, and request contains size initialized bytes.
        if send && !unsafe { HidD_SetFeature(device, request.as_ptr().cast(), size) } {
            return None;
        }
        thread::sleep(Duration::from_millis(delay));
        let mut reply = [0; REPORT_SIZE];
        // SAFETY: reply contains size writable bytes and its first byte sets the report ID to zero.
        if !unsafe { HidD_GetFeature(device, reply.as_mut_ptr().cast(), size) } {
            return None;
        }
        if let Some(value) = power_reply(&reply, transaction, command) {
            return Some(value);
        }
        let matches_request = reply[2..9] == request[2..9] && reply[89] == checksum(&reply);
        if matches_request && matches!(reply[1], 3 | 5) {
            break;
        }
        send = !matches_request || reply[1] != 1;
    }
    None
}

fn power_request(transaction: u8, command: u8) -> [u8; REPORT_SIZE] {
    let mut report = [0; REPORT_SIZE];
    report[2] = transaction;
    report[6..9].copy_from_slice(&[2, 7, command]);
    report[89] = checksum(&report);
    report
}

fn power_reply(report: &[u8; REPORT_SIZE], transaction: u8, command: u8) -> Option<u8> {
    // The feature mailbox may also contain responses to Synapse.
    (report[..9] == [0, 2, transaction, 0, 0, 0, 2, 7, command] && report[89] == checksum(report))
        .then_some(report[10])
}

fn checksum(report: &[u8; REPORT_SIZE]) -> u8 {
    report[3..89].iter().fold(0, |crc, byte| crc ^ byte)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn razer_only_accepts_the_matching_crc_checked_reply() {
        let mut reply = power_request(0x9F, BATTERY);
        assert_eq!(reply[89], 0x85);
        reply[1] = 2;
        reply[10] = 192;
        reply[89] ^= 0xC0;
        assert_eq!(power_reply(&reply, 0x9F, BATTERY), Some(192));
        assert_eq!(power_reply(&reply, 0x1F, BATTERY), None);
        assert_eq!(power_reply(&reply, 0x9F, CHARGING), None);
        reply[10] = 193;
        assert_eq!(power_reply(&reply, 0x9F, BATTERY), None);
    }
}
