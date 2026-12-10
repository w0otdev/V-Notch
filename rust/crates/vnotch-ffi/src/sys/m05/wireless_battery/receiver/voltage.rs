//! Published Logitech/G HUB discharge curves for models exposing voltage instead of state of charge.

const LI_ION: &[(u16, u8)] = &[
    (4186, 100),
    (4067, 90),
    (3989, 80),
    (3922, 70),
    (3859, 60),
    (3811, 50),
    (3778, 40),
    (3751, 30),
    (3717, 20),
    (3671, 10),
    (3646, 5),
    (3579, 2),
    (3500, 0),
];
const G533: &[(u16, u8)] = &[
    (4200, 100),
    (3850, 50),
    (3790, 30),
    (3750, 20),
    (3680, 5),
    (3330, 0),
];
const G535: &[(u16, u8)] = &[
    (4175, 100),
    (3817, 50),
    (3766, 30),
    (3730, 20),
    (3664, 5),
    (3310, 0),
];
const G633: &[(u16, u8)] = &[
    (4100, 100),
    (3950, 80),
    (3850, 60),
    (3750, 40),
    (3650, 20),
    (3500, 10),
    (3300, 5),
    (3150, 0),
];
const G733: &[(u16, u8)] = &[
    (4175, 100),
    (4127, 95),
    (4086, 90),
    (4054, 85),
    (4001, 80),
    (3968, 75),
    (3944, 70),
    (3914, 65),
    (3875, 60),
    (3840, 55),
    (3818, 50),
    (3800, 45),
    (3783, 40),
    (3771, 35),
    (3759, 30),
    (3744, 25),
    (3725, 20),
    (3695, 15),
    (3675, 10),
    (3630, 5),
    (3341, 0),
];
const PRO: &[(u16, u8)] = &[
    (4150, 100),
    (3830, 50),
    (3780, 30),
    (3740, 20),
    (3670, 5),
    (3320, 0),
];
const PRO_X: &[(u16, u8)] = &[
    (4102, 100),
    (4046, 95),
    (3993, 90),
    (3950, 85),
    (3915, 80),
    (3877, 75),
    (3838, 70),
    (3809, 65),
    (3789, 60),
    (3772, 55),
    (3758, 50),
    (3747, 45),
    (3736, 40),
    (3722, 35),
    (3707, 30),
    (3687, 25),
    (3661, 20),
    (3644, 15),
    (3548, 10),
    (3426, 5),
    (3293, 0),
];

pub(super) fn logitech_percent(pid: u16, millivolts: u16) -> Option<u8> {
    if !(2500..=4600).contains(&millivolts) {
        return None;
    }
    let curve = match pid {
        0x0A66 => G533,
        0x0AC4 => G535,
        0x0A5C | 0x0A89 | 0x0A5B | 0x0A87 | 0x0AFE => G633,
        0x0AB5 => G733,
        0x0AAA | 0x0ABA => PRO_X,
        0x0AA7 | 0x0AFB => PRO,
        _ => LI_ION,
    };
    if millivolts >= curve.first()?.0 {
        return Some(100);
    }
    if millivolts <= curve.last()?.0 {
        return Some(0);
    }
    let pair = curve.windows(2).find(|pair| millivolts >= pair[1].0)?;
    let (high, low) = (pair[0], pair[1]);
    let range = u32::from(high.0 - low.0);
    let rise = u32::from(millivolts - low.0) * u32::from(high.1 - low.1);
    u8::try_from(u32::from(low.1) + (rise + range / 2) / range).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headset_calibration_is_model_specific_and_rejects_non_cell_values() {
        assert_eq!(logitech_percent(0x0A66, 3850), Some(50));
        assert_eq!(logitech_percent(0x0AC4, 3817), Some(50));
        assert_eq!(logitech_percent(0x0AB5, 3818), Some(50));
        assert_eq!(logitech_percent(0x0ABA, 3758), Some(50));
        assert_eq!(logitech_percent(0xC548, 3811), Some(50));
        assert_eq!(logitech_percent(0x0AB5, 0), None);
        assert_eq!(logitech_percent(0x0AB5, 65535), None);
        let levels: Vec<_> = (3341..=4175)
            .filter_map(|v| logitech_percent(0x0AB5, v))
            .collect();
        assert!(levels.windows(2).all(|pair| pair[0] <= pair[1]));
    }
}
