//! Read-only Razer headset commands with bounded, slow polling.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use hidapi::{DeviceInfo, HidApi, HidDevice};
use parking_lot::Mutex;
use vnotch_core::power::BluetoothDeviceType::Headphones;

use super::{WirelessBattery, query, reading};

type Cache = HashMap<Vec<u8>, (Instant, Option<WirelessBattery>)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
static SEQUENCE: AtomicU8 = AtomicU8::new(0);
const INTERVAL: Duration = Duration::from_secs(300);

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    if info.vendor_id() != 0x1532
        || info.product_id() != 0x0565
        || info.usage_page() != 0xFF14
        || info.usage() != 1
    {
        return None;
    }
    let mut cache = CACHE.lock();
    let cache = cache.get_or_insert_with(HashMap::new);
    cache.retain(|_, (time, _)| time.elapsed() < INTERVAL);
    if let Some((_, value)) = cache.get(info.path().to_bytes()) {
        return value.clone();
    }
    let value = poll(api, info);
    if cache.len() >= 32 {
        cache.clear();
    }
    cache.insert(
        info.path().to_bytes().to_vec(),
        (Instant::now(), value.clone()),
    );
    value
}

fn poll(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    let device = info.open_device(api).ok()?;
    let level = get(&device, 0x21)?;
    if level > 100 {
        return None;
    }
    let charging = get(&device, 0x2A).is_some_and(|value| matches!(value, 1 | 2));
    Some(reading(
        "Razer BlackShark V2 HyperSpeed",
        Headphones,
        level,
        charging,
    ))
}

fn get(device: &HidDevice, command: u8) -> Option<u8> {
    let sequence = 0x60 | (SEQUENCE.fetch_add(1, Ordering::Relaxed) & 0x1F);
    let mut request = [0; 64];
    request[0] = 2;
    request[2] = sequence;
    request[6] = 4;
    request[9] = 0x80;
    request[10] = command;
    request[62] = request[..62].iter().fold(0, |sum, byte| sum ^ byte);
    query(device, &request, |report| decode(report, command, sequence))
}

fn decode(report: &[u8], command: u8, sequence: u8) -> Option<u8> {
    if report.len() < 64
        || report[0] != 2
        || report[2] != sequence
        || report[10] != command
        || report[12] < 1
        || report[1..62].iter().fold(0, |sum, byte| sum ^ byte) != report[62]
    {
        return None;
    }
    Some(report[13])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headset_mailbox_checks_sequence_command_and_checksum() {
        let mut frame = [0; 64];
        frame[0] = 2;
        frame[2] = 0x61;
        frame[10] = 0x21;
        frame[12] = 1;
        frame[13] = 74;
        frame[62] = frame[1..62].iter().fold(0, |sum, byte| sum ^ byte);
        assert_eq!(decode(&frame, 0x21, 0x61), Some(74));
        assert_eq!(decode(&frame, 0x2A, 0x61), None);
        assert_eq!(decode(&frame, 0x21, 0x62), None);
        frame[13] = 73;
        assert_eq!(decode(&frame, 0x21, 0x61), None);
        assert_eq!(decode(&[], 0x21, 0x61), None);
    }
}
