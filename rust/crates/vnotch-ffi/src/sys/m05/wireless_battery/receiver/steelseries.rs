use hidapi::{DeviceInfo, HidApi};
use vnotch_core::power::BluetoothDeviceType::Headphones;

use super::{WirelessBattery, query, reading};

#[derive(Clone, Copy)]
enum Headset {
    Arctis1,
    Arctis7,
    Arctis7Plus,
    Nova3Or5,
    Nova7 { steps: bool },
    NovaPro,
}

pub(super) fn read(api: &HidApi, info: &DeviceInfo) -> Option<WirelessBattery> {
    let (model, name) = model(info)?;
    let device = info.open_device(api).ok()?;
    let (percent, charging) = query(&device, &model.request(), |report| model.decode(report))?;
    Some(reading(name, Headphones, percent, charging))
}

fn model(info: &DeviceInfo) -> Option<(Headset, &'static str)> {
    use Headset::{Arctis1, Arctis7, Arctis7Plus, Nova3Or5, Nova7, NovaPro};
    let usage = (info.usage_page(), info.usage());
    match (info.product_id(), usage) {
        (0x12B3 | 0x12B6 | 0x12D7, (0xFF43, 0x0202)) => {
            Some((Arctis1, "SteelSeries Arctis 1 Wireless"))
        }
        (0x1260 | 0x12AD, (0xFF43, 0x0202)) => Some((Arctis7, "SteelSeries Arctis 7")),
        (0x220E | 0x2212 | 0x2216 | 0x2236, (0xFFC0, 1)) => {
            Some((Arctis7Plus, "SteelSeries Arctis 7+"))
        }
        (0x2269 | 0x226D, (0xFFC0, 1)) => Some((Nova3Or5, "SteelSeries Arctis Nova 3P Wireless")),
        (0x2232 | 0x2253, (0xFFC0, 1)) => Some((Nova3Or5, "SteelSeries Arctis Nova 5")),
        (0x2202 | 0x2206 | 0x220A | 0x223A | 0x227A | 0x22A4, (0xFFC0, 1)) => {
            Some((Nova7 { steps: true }, "SteelSeries Arctis Nova 7"))
        }
        (0x22A1 | 0x227E | 0x2258 | 0x229E | 0x22AD | 0x22A9 | 0x22A5 | 0x22A7, (0xFFC0, 1)) => {
            Some((Nova7 { steps: false }, "SteelSeries Arctis Nova 7"))
        }
        (0x12E0 | 0x12E5 | 0x225D, (0xFFC0 | 0xFF00, 1))
            if matches!(info.interface_number(), 3 | 4) =>
        {
            Some((NovaPro, "SteelSeries Arctis Nova Pro Wireless"))
        }
        _ => None,
    }
}

impl Headset {
    fn request(self) -> [u8; 2] {
        match self {
            Self::Arctis1 => [0x06, 0x12],
            Self::Arctis7 => [0x06, 0x18],
            Self::NovaPro => [0x06, 0xB0],
            _ => [0, 0xB0],
        }
    }

    fn decode(self, report: &[u8]) -> Option<(u8, bool)> {
        // HIDAPI removes Windows' zero report ID for the unnumbered Nova models.
        let reading = match (self, report) {
            (Self::Arctis1, [0x06, _, status, percent @ 0..=100, ..]) if *status != 1 => {
                (*percent, false)
            }
            (Self::Arctis7, [0x06, _, percent @ 1..=100, ..]) => (*percent, false),
            (Self::Arctis7Plus, [_, status, step @ 0..=4, power @ 0..=1, ..]) if *status != 1 => {
                (step * 25, *power == 1)
            }
            (Self::Nova3Or5, [_, status, _, percent @ 0..=100, power @ 0..=1, ..])
                if report.len() >= 16 && *status != 2 =>
            {
                (*percent, *power == 1)
            }
            (Self::Nova7 { steps }, [_, _, value, status @ 1..=8, ..]) => {
                let percent = if steps {
                    value.checked_mul(25)?
                } else {
                    *value
                };
                (percent, matches!(status, 1 | 2))
            }
            (Self::NovaPro, [0x06, ..]) => {
                let step = *report.get(6)?;
                let status = *report.get(15)?;
                if step > 8 || !matches!(status, 2 | 8) {
                    return None;
                }
                ((step * 25).div_ceil(2), status == 2)
            }
            _ => return None,
        };
        (reading.0 <= 100).then_some(reading)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nova_layout_uses_the_device_variant_and_rejects_offline_frames() {
        assert_eq!(
            Headset::Nova7 { steps: false }.decode(&[0xB0, 0, 73, 2]),
            Some((73, true))
        );
        assert_eq!(
            Headset::Nova7 { steps: true }.decode(&[0xB0, 0, 3, 3]),
            Some((75, false))
        );
        assert_eq!(
            Headset::Nova7 { steps: true }.decode(&[0xB0, 0, 9, 3]),
            None
        );
        assert_eq!(
            Headset::Nova7 { steps: false }.decode(&[0xB0, 0, 73, 0]),
            None
        );
    }
}
