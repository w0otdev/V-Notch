//! `HyperX` Cloud receiver protocols and Pulsefire Haste 2/Dart telemetry.

use hidapi::{DeviceInfo, HidApi, HidDevice};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use vnotch_core::power::BluetoothDeviceType::{Headphones, Mouse};

use super::{WirelessBattery, hid::Descriptor, query, reading, sleeping};

#[derive(Clone, Copy)]
enum Family {
    Cloud3,
    Cloud2,
    Cloud3S,
    Kingston,
    Haste2,
    Dart,
}

type LinkCache = HashMap<Vec<u8>, (bool, Instant)>;
static LINKS: Mutex<Option<LinkCache>> = Mutex::new(None);
const SETTLE: Duration = Duration::from_secs(6);

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    let (family, name) = profile(info)?;
    let control = Descriptor::open(info)?;
    if control.caps.InputReportByteLength < 8 || control.caps.OutputReportByteLength < 2 {
        return None;
    }
    if !matches!(family, Family::Cloud3S) && info.usage_page() < 0xFF00 {
        return None;
    }
    if matches!(family, Family::Kingston) {
        if (info.usage_page(), info.usage()) != (0xFF13, 1) {
            return None;
        }
        let _ = control.get_input(6);
    }
    let device = info.open_device(api).ok()?;
    match family {
        Family::Haste2 => haste(&device, info, name),
        Family::Dart => dart(&device),
        _ => cloud(&device, family, name),
    }
}

fn profile(info: &DeviceInfo) -> Option<(Family, &'static str)> {
    use Family::{Cloud2, Cloud3, Cloud3S, Dart, Haste2, Kingston};
    Some(match (info.vendor_id(), info.product_id()) {
        (0x03F0, 0x0FCC | 0x05B7 | 0x0C9D) => (Cloud3, "HyperX Cloud III Wireless"),
        (0x03F0, 0x069F | 0x0995) => (Cloud3, "HyperX Cloud II Core Wireless"),
        (0x03F0, 0x06BE | 0x02CC) => (Cloud3S, "HyperX Cloud III S Wireless"),
        (0x03F0, 0x0696 | 0x018B | 0x0D93 | 0x0C8C) => (Cloud2, "HyperX Cloud II Wireless"),
        (0x0951, 0x1718) => (Kingston, "HyperX Cloud II Wireless"),
        (0x0951, 0x16EA | 0x16EB) => (Kingston, "HyperX Cloud Flight S"),
        (0x03F0, 0x0AB5) => (Haste2, "HyperX Pulsefire Haste 2 Core Wireless"),
        (0x03F0, 0x0DA0) => (Haste2, "HyperX Pulsefire Haste 2 Mini"),
        (0x03F0, 0x0F98 | 0x0D97) => (Haste2, "HyperX Pulsefire Haste 2 Wireless"),
        (0x0951, 0x16E1) => (Dart, "HyperX Pulsefire Dart"),
        _ => return None,
    })
}

impl Family {
    fn get(self, device: &HidDevice, command: u8) -> Option<Vec<u8>> {
        let request = match self {
            Self::Cloud3 => vec![0x66, command],
            Self::Cloud2 => vec![6, 0xFF, 0xBB, command],
            Self::Cloud3S => vec![0x0C, 2, 3, 1, 0, command],
            Self::Kingston => vec![
                6, 0, 2, 0, 0x9A, 0, 0, 0x68, 0x4A, 0x8E, 0x0A, 0, 0, 0, 0xBB, command, 0,
            ],
            _ => return None,
        };
        query(device, &request, |report| {
            self.matches(report, command).then(|| report.to_vec())
        })
    }

    fn matches(self, report: &[u8], command: u8) -> bool {
        match self {
            Self::Cloud3 => report.len() >= 5 && report.starts_with(&[0x66, command]),
            Self::Cloud2 => report.len() >= 8 && report.starts_with(&[6, 0xFF, 0xBB, command]),
            Self::Cloud3S => {
                report.len() >= 7 && report[0] == 0x0C && report[5] == command && report[6] != 0xFF
            }
            Self::Kingston => {
                report.len() >= 8 && report[0] == 0x0B && report[2] == 0xBB && report[3] == command
            }
            _ => false,
        }
    }
}

fn cloud(device: &HidDevice, family: Family, name: &str) -> Option<WirelessBattery> {
    let (percent, charging) = match family {
        Family::Cloud3 => {
            if family.get(device, 0x82)?[2] == 0 {
                return Some(sleeping(name, Headphones));
            }
            let level = family.get(device, 0x89)?[4];
            (
                level,
                family
                    .get(device, 0x8A)
                    .is_some_and(|report| report[2] == 1),
            )
        }
        Family::Cloud2 => (
            family.get(device, 2)?[7],
            family.get(device, 3).is_some_and(|report| report[4] == 1),
        ),
        Family::Kingston => (family.get(device, 2)?[7], false),
        Family::Cloud3S => {
            if family.get(device, 2)?[6] != 2 {
                return Some(sleeping(name, Headphones));
            }
            (
                family.get(device, 6)?[6],
                family
                    .get(device, 0x48)
                    .is_some_and(|report| matches!(report[6], 1 | 2)),
            )
        }
        _ => return None,
    };
    (percent <= 100).then(|| reading(name, Headphones, percent, charging))
}

fn haste(device: &HidDevice, info: &DeviceInfo, name: &str) -> Option<WirelessBattery> {
    let linked = info.product_id() == 0x0D97
        || query(device, &[0x52, 1], |report| {
            (report.len() >= 8 && report.starts_with(&[0x53, 1]))
                .then_some(report.get(2).copied())
                .flatten()
        })
        .is_none_or(|value| value != 0);
    if !haste_settled(info, linked) {
        return Some(sleeping(name, Mouse));
    }
    let mut waking = false;
    for _ in 0..4 {
        let report = query(device, &[0x50, 2], |report| {
            (report.first() == Some(&0xFF) || (report.len() >= 8 && report.starts_with(&[0x51, 2])))
                .then(|| report.to_vec())
        })?;
        if report[0] == 0xFF {
            waking = true;
            std::thread::sleep(std::time::Duration::from_millis(30));
            continue;
        }
        if waking {
            haste_settled(info, false);
            if !haste_settled(info, true) {
                return Some(sleeping(name, Mouse));
            }
        }
        return (report[2] <= 100 && report[3] <= 2)
            .then(|| reading(name, Mouse, report[2], report[3] != 0));
    }
    None
}

fn haste_settled(info: &DeviceInfo, online: bool) -> bool {
    let now = Instant::now();
    let mut cache = LINKS.lock();
    let cache = cache.get_or_insert_with(HashMap::new);
    if cache.len() >= 32 && !cache.contains_key(info.path().to_bytes()) {
        cache.clear();
    }
    let (changed, settled) =
        link_transition(cache.get(info.path().to_bytes()).copied(), online, now);
    cache.insert(info.path().to_bytes().to_vec(), (online, changed));
    settled
}

fn link_transition(
    previous: Option<(bool, Instant)>,
    online: bool,
    now: Instant,
) -> (Instant, bool) {
    let changed = match previous {
        Some((true, changed)) if online => changed,
        None if online => now.checked_sub(SETTLE).unwrap_or(now),
        _ => now,
    };
    (
        changed,
        online && now.saturating_duration_since(changed) >= SETTLE,
    )
}

fn dart(device: &HidDevice) -> Option<WirelessBattery> {
    let value = query(device, &[0, 0x51], |report| match report {
        [0x51, 0, 0, 3, level @ 0..=100, state @ 0..=2, ..] => Some((*level, *state == 1)),
        _ => None,
    })?;
    Some(reading("HyperX Pulsefire Dart", Mouse, value.0, value.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haste_reconnect_waits_for_the_firmware_placeholder_to_settle() {
        let now = Instant::now();
        assert!(link_transition(None, true, now).1);
        let (changed, ready) = link_transition(Some((false, now)), true, now);
        assert!(!ready);
        assert!(!link_transition(Some((true, changed)), true, now + Duration::from_secs(5)).1);
        assert!(link_transition(Some((true, changed)), true, now + SETTLE).1);
        assert!(!link_transition(Some((true, changed)), false, now + SETTLE).1);
    }

    #[test]
    fn hyperx_families_only_accept_their_own_echoed_commands() {
        assert!(Family::Cloud3.matches(&[0x66, 0x89, 0, 0, 69], 0x89));
        assert!(!Family::Cloud3.matches(&[0x66, 0x8A, 0, 0, 69], 0x89));
        assert!(Family::Cloud2.matches(&[6, 0xFF, 0xBB, 2, 0, 0, 0, 72], 2));
        assert!(!Family::Kingston.matches(&[6, 0xFF, 0xBB, 2, 0, 0, 0, 72], 2));
        assert!(Family::Kingston.matches(&[0x0B, 0, 0xBB, 2, 0, 0, 0, 72], 2));
        assert!(!Family::Cloud3S.matches(&[0x0C, 2, 3, 1, 0, 6, 0xFF], 6));
        assert!(!Family::Cloud2.matches(&[], 2));
    }
}
