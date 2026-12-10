//! `SONiX` and Evision keyboard battery channels, including shared receiver identities.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use hidapi::{DeviceInfo, HidApi, HidDevice};
use parking_lot::Mutex;
use vnotch_core::power::BluetoothDeviceType::Keyboard;

use super::{WirelessBattery, catalog, device_name, hid::Descriptor, query, query_for, reading};

static SEQUENCE: AtomicU16 = AtomicU16::new(1);
type SlowCache = HashMap<Vec<u8>, (Instant, Option<WirelessBattery>)>;
static SLOW: Mutex<Option<SlowCache>> = Mutex::new(None);
const SLOW_INTERVAL: Duration = Duration::from_secs(600);

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if (info.usage_page(), info.usage()) == (0xFF60, 0x61) {
        return sonix(api, info);
    }
    if (info.usage_page(), info.usage()) != (0xFF1C, 0x92) {
        return None;
    }
    let mode = evision_model(info)?;
    let mut cache = SLOW.lock();
    let cache = cache.get_or_insert_with(HashMap::new);
    cache.retain(|_, (time, _)| time.elapsed() < SLOW_INTERVAL);
    let key = info.path().to_bytes().to_vec();
    if let Some((_, reading)) = cache.get(&key) {
        return reading.clone();
    }
    let result = evision(api, info, mode);
    if cache.len() >= 32 {
        cache.clear();
    }
    cache.insert(key, (Instant::now(), result.clone()));
    result
}

fn sonix(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    catalog::SONIX.iter().find(|(vid, pid, interface)| {
        *vid == info.vendor_id()
            && *pid == info.product_id()
            && (*interface < 0 || *interface == info.interface_number())
    })?;
    let caps = Descriptor::open(info)?.caps;
    if (caps.InputReportByteLength, caps.OutputReportByteLength) != (33, 33) {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = [0; 33];
    request[1..3].copy_from_slice(&[0x20, 1]);
    request[32] = 0x21;
    let level = query(&device, &request, sonix_level);
    let (percent, charging) = match level {
        Some(level) => (level, false),
        None if info.vendor_id() == 0x0C45 => ajazz_info(&device)?,
        _ => return None,
    };
    Some(reading(
        &device_name(info, "SONiX wireless keyboard"),
        Keyboard,
        percent,
        charging,
    ))
}

fn sonix_level(report: &[u8]) -> Option<u8> {
    match report {
        [0x20, 1, 0, level @ 1..=100, ..] => Some(*level),
        _ => None,
    }
}

fn ajazz_info(device: &HidDevice) -> Option<(u8, bool)> {
    let mut info = Vec::with_capacity(48);
    for address in [0u8, 24] {
        let mut request = [0; 33];
        request[1..5].copy_from_slice(&[0xAA, 0x10, 24, address]);
        request[7] = u8::from(address == 24);
        let block = query(device, &request, |report| {
            (report.starts_with(&[0x55, 0x10, 24, address, 0]))
                .then(|| report.get(8..32).map(<[u8]>::to_vec))
                .flatten()
        })?;
        info.extend(block);
    }
    (info[16] == 2 && info[17] <= 100 && info[18] <= 2).then_some((info[17], info[18] != 0))
}

fn evision_model(info: &DeviceInfo) -> Option<u8> {
    let name = info
        .product_string()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match (info.vendor_id(), info.product_id()) {
        (0x373B, 0x1012 | 0x305F) | (0x320F, 0x50C3) => Some(0),
        (0x320F, 0x5088 | 0x5055) if name.starts_with("vgn ") || name.starts_with("vxe ") => {
            Some(6)
        }
        (0x320F, 0x5088 | 0x5055)
            if name.starts_with("atk v75x")
                || name == "wireless gaming keyboard"
                || name == "rainy 75" =>
        {
            Some(0)
        }
        (0x046A, 0x00EA | 0x00E3) => Some(3),
        _ => None,
    }
}

fn evision(api: &HidApi, info: &DeviceInfo, mode: u8) -> Option<WirelessBattery> {
    let caps = Descriptor::open(info)?.caps;
    if caps.InputReportByteLength < 32 || caps.OutputReportByteLength < 32 {
        return None;
    }
    let device = info.open_device(api).ok()?;
    let mut request = vec![0; usize::from(caps.OutputReportByteLength)];
    request[0] = 4;
    request[1..3].copy_from_slice(&SEQUENCE.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    request[3] = 0x1A;
    request[4] = mode;
    if mode == 3 {
        request[7] = 0x55;
        request[1..3].copy_from_slice(&0x72u16.to_le_bytes());
    }
    let (percent, charging) =
        query_for(&device, &request, Duration::from_millis(2500), |report| {
            evision_level(report, &request, mode == 3)
        })?;
    Some(reading(
        &device_name(info, "Wireless keyboard"),
        Keyboard,
        percent,
        charging,
    ))
}

fn evision_level(report: &[u8], request: &[u8], cherry: bool) -> Option<(u8, bool)> {
    if report.len() < 10 || report[0] != 4 || report[3] != 0x1A || report[8] > 100 {
        return None;
    }
    if !cherry
        && (report[1..3] != request[1..3] || report[5] != 0 || report[6] != 0 || report[9] > 2)
    {
        return None;
    }
    Some((report[8], report[9] != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_frames_reject_sequence_mismatch_and_invalid_levels() {
        let request = [4, 21, 3, 0x1A];
        let mut reply = [4, 21, 3, 0x1A, 0, 0, 0, 0, 66, 1];
        assert_eq!(evision_level(&reply, &request, false), Some((66, true)));
        reply[1] = 22;
        assert_eq!(evision_level(&reply, &request, false), None);
        assert_eq!(evision_level(&reply, &request, true), Some((66, true)));
        reply[8] = 255;
        assert_eq!(evision_level(&reply, &request, true), None);
        assert_eq!(sonix_level(&[0x20, 1, 0, 52]), Some(52));
        assert_eq!(sonix_level(&[0x20, 1, 0, 0]), None);
        assert_eq!(sonix_level(&[0x20, 2, 0, 52]), None);
        assert_eq!(sonix_level(&[]), None);
    }
}
