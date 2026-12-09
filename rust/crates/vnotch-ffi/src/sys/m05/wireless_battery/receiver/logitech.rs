use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use hidapi::{DeviceInfo, HidApi, HidDevice};
use vnotch_core::power::{BluetoothDeviceType, detect_bluetooth_device_type};

use super::{Level, WirelessBattery, device_name, drain, physical_interface};

const SOFTWARE_ID: u8 = 0x0B;
const SHORT: u8 = 0x10;
const LONG: u8 = 0x11;

#[derive(Default)]
struct Receiver<'a> {
    short: Option<&'a DeviceInfo>,
    long: Option<&'a DeviceInfo>,
    slots: u8,
}

struct Hidpp {
    short: Option<HidDevice>,
    long: Option<HidDevice>,
}

// Receiver IDs from Solaar's USB table. Only vendor HID++ collections receive requests.
fn slot_count(pid: u16) -> Option<u8> {
    match pid {
        0xC52B | 0xC532 | 0xC548 => Some(6),
        0xC52F | 0xC534 => Some(2),
        0xC518 | 0xC51A | 0xC51B | 0xC521 | 0xC525 | 0xC526 | 0xC52E | 0xC531 | 0xC537 | 0xC539
        | 0xC53A | 0xC53D | 0xC53F | 0xC541 | 0xC545 | 0xC547 | 0xC54D | 0xC54F => Some(1),
        _ => None,
    }
}

pub(super) fn scan(api: &HidApi, devices: &[&DeviceInfo]) -> Vec<WirelessBattery> {
    let mut receivers = BTreeMap::<_, Receiver<'_>>::new();
    for &info in devices.iter().filter(|info| info.vendor_id() == 0x046D) {
        let slots = slot_count(info.product_id()).unwrap_or(0);
        let is_short = match (info.usage_page(), info.usage()) {
            (0xFF00, 1) | (0xFF43, 0x0301) => true,
            (0xFF00, 2) | (0xFF43, 0x0302 | 0x0202) => false,
            _ => continue,
        };
        let group = receivers.entry(physical_interface(info)).or_default();
        if is_short {
            group.short = Some(info);
        } else {
            group.long = Some(info);
        }
        group.slots = slots;
    }
    receivers
        .into_values()
        .flat_map(|receiver| receiver.read(api))
        .collect()
}

impl Receiver<'_> {
    fn read(&self, api: &HidApi) -> Vec<WirelessBattery> {
        let link = Hidpp {
            short: self.short.and_then(|info| info.open_device(api).ok()),
            long: self.long.and_then(|info| info.open_device(api).ok()),
        };
        let Some(info) = self.long.or(self.short) else {
            return Vec::new();
        };
        let (first, last) = if self.slots == 0 {
            (0xFF, 0xFF)
        } else {
            (1, self.slots)
        };
        (first..=last)
            .filter_map(|slot| link.read_battery(slot, info.product_id()))
            .map(|mut reading| {
                if self.slots == 0 && reading.name.starts_with("Logitech wireless device") {
                    reading.name = device_name(info, "Logitech wireless device");
                    if info.usage_page() == 0xFF43 {
                        reading.kind = BluetoothDeviceType::Headphones;
                    }
                }
                reading
            })
            .collect()
    }
}

impl Hidpp {
    fn request(
        &self,
        address: [u8; 3],
        args: &[u8],
        force_short: bool,
    ) -> Option<Result<Vec<u8>, u8>> {
        let mut packet = [0; 20];
        let (output, length) = if let Some(long) = self.long.as_ref().filter(|_| !force_short) {
            packet[0] = LONG;
            (long, 20)
        } else {
            packet[0] = SHORT;
            (self.short.as_ref()?, 7)
        };
        packet[1..4].copy_from_slice(&address);
        packet
            .get_mut(4..length)?
            .get_mut(..args.len())?
            .copy_from_slice(args);
        let inputs = [self.long.as_ref(), self.short.as_ref()];
        for device in inputs.into_iter().flatten() {
            drain(device);
        }
        output.write(&packet[..length]).ok()?;
        read_reply(inputs, address)
    }

    fn call(&self, [slot, feature, function]: [u8; 3], args: &[u8]) -> Option<Vec<u8>> {
        self.request([slot, feature, (function << 4) | SOFTWARE_ID], args, false)?
            .ok()
    }

    fn feature(&self, slot: u8, id: u16) -> Option<u8> {
        self.call([slot, 0, 0], &id.to_be_bytes())?
            .first()
            .copied()
            .filter(|index| *index != 0)
    }

    fn read_battery(&self, slot: u8, pid: u16) -> Option<WirelessBattery> {
        let (percentage, level, charging) =
            match self.request([slot, 0, 0x10 | SOFTWARE_ID], &[0, 0, 0x5A], false)? {
                Ok(reply) if matches!(reply.as_slice(), [2..=255, _, 0x5A, ..]) => {
                    self.read_hidpp2(slot, pid)?
                }
                Err(1) => self.read_hidpp1(slot)?,
                _ => return None,
            };
        let (name, kind) = self.identity(slot).unwrap_or_else(|| {
            (
                format!("Logitech wireless device {slot}"),
                BluetoothDeviceType::Unknown,
            )
        });
        Some(WirelessBattery {
            radio_id: 0,
            name,
            kind,
            percentage,
            level,
            charging,
            asleep: false,
            controller_number: None,
        })
    }

    fn read_hidpp2(&self, slot: u8, pid: u16) -> Option<(Option<u8>, Option<Level>, bool)> {
        if let Some(feature) = self.feature(slot, 0x1004)
            && let Some(reply) = self.call([slot, feature, 1], &[])
            && let Some(reading) = unified_level(&reply)
        {
            return Some(reading);
        }
        if let Some(feature) = self.feature(slot, 0x1000)
            && let Some(reply) = self.call([slot, feature, 0], &[])
            && let [percent @ 0..=100, _, state @ 0..=6, ..] = reply.as_slice()
        {
            return Some((Some(*percent), None, matches!(*state, 1..=4)));
        }
        self.read_voltage(slot, pid)
    }

    fn read_voltage(&self, slot: u8, pid: u16) -> Option<(Option<u8>, Option<Level>, bool)> {
        for feature_id in [0x1001, 0x1F20] {
            let Some(feature) = self.feature(slot, feature_id) else {
                continue;
            };
            let reply = self.call([slot, feature, 0], &[])?;
            let [high, low, state, ..] = reply.as_slice() else {
                continue;
            };
            let millivolts = u16::from_be_bytes([*high, *low]);
            let percent = super::voltage::logitech_percent(pid, millivolts)?;
            let charging = if feature_id == 0x1001 {
                state & 0x80 != 0
            } else {
                *state == 3
            };
            return Some((Some(percent), None, charging));
        }
        None
    }

    fn read_hidpp1(&self, slot: u8) -> Option<(Option<u8>, Option<Level>, bool)> {
        if let Some(Ok(reply)) = self.request([slot, 0x81, 0x0D], &[], true)
            && let [percent @ 1..=100, _, status, ..] = reply.as_slice()
        {
            return Some((Some(*percent), None, matches!(*status, 0x21..=0x24)));
        }
        let reply = self.request([slot, 0x81, 0x07], &[], true)?.ok()?;
        let [level @ 1..=7, status, ..] = reply.as_slice() else {
            return None;
        };
        let level = match level {
            1 => Level::Empty,
            2..=4 => Level::Low,
            5..=6 => Level::Medium,
            _ => Level::Full,
        };
        Some((None, Some(level), matches!(*status, 0x21..=0x24)))
    }

    fn identity(&self, slot: u8) -> Option<(String, BluetoothDeviceType)> {
        let feature = self.feature(slot, 0x0005)?;
        let count = (*self.call([slot, feature, 0], &[])?.first()?).min(64);
        let mut bytes = Vec::with_capacity(usize::from(count));
        while bytes.len() < usize::from(count) {
            let offset = u8::try_from(bytes.len()).ok()?;
            let chunk = self.call([slot, feature, 1], &[offset])?;
            let available = usize::from(count - offset).min(chunk.len());
            if available == 0 {
                return None;
            }
            bytes.extend_from_slice(&chunk[..available]);
        }
        let name = String::from_utf8_lossy(&bytes)
            .trim_matches('\0')
            .trim()
            .to_owned();
        let device_type = self
            .call([slot, feature, 2], &[])
            .and_then(|reply| reply.first().copied());
        let kind = match device_type {
            Some(0 | 2) => BluetoothDeviceType::Keyboard,
            Some(3..=5) => BluetoothDeviceType::Mouse,
            Some(8) => BluetoothDeviceType::Headphones,
            _ => detect_bluetooth_device_type(&name),
        };
        (!name.is_empty()).then_some((name, kind))
    }
}

fn read_reply(inputs: [Option<&HidDevice>; 2], address: [u8; 3]) -> Option<Result<Vec<u8>, u8>> {
    // Bolt can need nearly a second to reach an idle device. Empty slots normally reply with an error immediately.
    let end = Instant::now() + Duration::from_secs(1);
    let mut frame = [0; 20];
    while Instant::now() < end {
        let mut open = false;
        for device in inputs.into_iter().flatten() {
            if let Ok(count) = device.read_timeout(&mut frame, 15) {
                open = true;
                if let Some(reply) = parse_reply(&frame[..count], address) {
                    return Some(reply.map(<[u8]>::to_vec));
                }
            }
        }
        if !open {
            break;
        }
    }
    None
}

fn parse_reply(frame: &[u8], address: [u8; 3]) -> Option<Result<&[u8], u8>> {
    let [report, slot, feature, function, payload @ ..] = frame else {
        return None;
    };
    let minimum = match *report {
        SHORT => 7,
        LONG => 20,
        _ => return None,
    };
    if frame.len() < minimum || *slot != address[0] {
        return None;
    }
    if [*feature, *function] == address[1..] {
        return Some(Ok(payload));
    }
    if matches!(feature, 0x8F | 0xFF)
        && let [original_function, error, ..] = payload
        && [*function, *original_function] == address[1..]
    {
        return Some(Err(*error));
    }
    None
}

fn unified_level(reply: &[u8]) -> Option<(Option<u8>, Option<Level>, bool)> {
    let [percent @ 0..=100, flags, state @ 0..=6, ..] = reply else {
        return None;
    };
    let charging = matches!(*state, 1 | 2);
    if *percent > 0 {
        return Some((Some(*percent), None, charging));
    }
    let level = match flags & 0x0F {
        8 => Level::Full,
        4 => Level::Medium,
        2 => Level::Low,
        1 => Level::Empty,
        _ => return None,
    };
    Some((None, Some(level), charging))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_match_the_device_function_and_software_id() {
        assert_eq!(
            parse_reply(&[SHORT, 1, 3, 0x0B, 72, 0, 1], [1, 3, 0x0B]),
            Some(Ok(&[72, 0, 1][..]))
        );
        assert_eq!(
            parse_reply(&[SHORT, 2, 3, 0x0B, 72, 0, 1], [1, 3, 0x0B]),
            None
        );
        assert_eq!(
            parse_reply(&[SHORT, 1, 3, 0x0C, 72, 0, 1], [1, 3, 0x0B]),
            None
        );
        assert_eq!(
            parse_reply(&[SHORT, 1, 0x8F, 3, 0x0B, 9, 0], [1, 3, 0x0B]),
            Some(Err(9))
        );
    }

    #[test]
    fn unified_battery_preserves_coarse_levels_without_inventing_percentages() {
        assert!(matches!(
            unified_level(&[0, 2, 0]),
            Some((None, Some(Level::Low), false))
        ));
        assert!(matches!(
            unified_level(&[79, 4, 1]),
            Some((Some(79), None, true))
        ));
        assert!(unified_level(&[255, 4, 1]).is_none());
    }
}
