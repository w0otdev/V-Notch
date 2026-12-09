//! Exact non-negative decimal arithmetic at the currency boundary.

#[derive(Debug)]
struct Decimal {
    digits: Vec<u8>,
    scale: usize,
}

fn parse(raw: &str) -> Option<Decimal> {
    if raw.len() > 128 {
        return None;
    }
    let (mantissa, exponent) = raw
        .split_once(['e', 'E'])
        .map_or(Some((raw, 0)), |(m, e)| Some((m, e.parse::<i32>().ok()?)))?;
    let mut scale = 0_i32;
    let mut fraction = false;
    let mut digits = Vec::new();
    for b in mantissa.bytes() {
        if b == b'.' && !fraction {
            fraction = true;
            continue;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        digits.push(b - b'0');
        scale += i32::from(fraction);
    }
    if digits.is_empty() {
        return None;
    }
    scale = scale.checked_sub(exponent)?;
    if !(-28..=128).contains(&scale) {
        return None;
    }
    if scale < 0 {
        digits.resize(digits.len() + usize::try_from(-scale).ok()?, 0);
        scale = 0;
    }
    normalize(digits, scale)
}

fn normalize(mut digits: Vec<u8>, mut scale: i32) -> Option<Decimal> {
    while scale > 0 && digits.last() == Some(&0) {
        digits.pop();
        scale -= 1;
    }
    if scale > 28 {
        return None;
    }
    let first = digits.iter().position(|d| *d != 0).unwrap_or(digits.len());
    digits.drain(..first);
    if digits.is_empty() {
        digits.push(0);
        scale = 0;
    }
    Some(Decimal {
        digits,
        scale: usize::try_from(scale).ok()?,
    })
}

/// Tests an exact decimal against an inclusive integer ceiling without float rounding.
#[must_use]
pub fn in_bounds(raw: &str, max: u64, allow_zero: bool) -> bool {
    let Some(value) = parse(raw) else {
        return false;
    };
    if value.digits == [0] {
        return allow_zero;
    }
    let whole_len = value.digits.len().saturating_sub(value.scale);
    let max = max.to_string();
    if whole_len != max.len() {
        return whole_len < max.len();
    }
    match value.digits[..whole_len]
        .iter()
        .map(|d| d + b'0')
        .cmp(max.bytes())
    {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Equal => value.digits[whole_len..].iter().all(|d| *d == 0),
        std::cmp::Ordering::Greater => false,
    }
}

/// Multiplies exact decimals and rounds ties away from zero, preserving up to 28 input places.
#[must_use]
pub fn multiply(amount: &str, rate: &str, places: usize) -> Option<String> {
    if places > 28 {
        return None;
    }
    let a = parse(amount)?;
    let b = parse(rate)?;
    let mut digits = vec![0_u32; a.digits.len() + b.digits.len() + 1];
    for (i, x) in a.digits.iter().rev().enumerate() {
        for (j, y) in b.digits.iter().rev().enumerate() {
            digits[i + j] += u32::from(*x) * u32::from(*y);
        }
    }
    for i in 0..digits.len() - 1 {
        digits[i + 1] += digits[i] / 10;
        digits[i] %= 10;
    }
    rescale(&mut digits, a.scale + b.scale, places);
    while digits.len() > places + 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    digits.resize(digits.len().max(places + 1), 0);
    let mut result = String::with_capacity(digits.len() + 1);
    for (i, digit) in digits.iter().enumerate().rev() {
        result.push(char::from(b'0' + u8::try_from(*digit).ok()?));
        if places > 0 && i == places {
            result.push('.');
        }
    }
    Some(result)
}

fn rescale(digits: &mut Vec<u32>, scale: usize, places: usize) {
    if scale > places {
        let drop = scale - places;
        digits.resize(digits.len().max(drop + 1), 0);
        let round_up = digits[drop - 1] >= 5;
        digits.drain(..drop);
        if round_up {
            digits[0] += 1;
            for i in 0..digits.len() - 1 {
                digits[i + 1] += digits[i] / 10;
                digits[i] %= 10;
            }
            if digits.last().copied().unwrap_or(0) >= 10 {
                let last = digits.len() - 1;
                let carry = digits[last] / 10;
                digits[last] %= 10;
                digits.push(carry);
            }
        }
    } else {
        digits.splice(..0, std::iter::repeat_n(0, places - scale));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_rounding_large_and_small_values() {
        assert_eq!(multiply("10.25", "25000", 0).as_deref(), Some("256250"));
        assert_eq!(multiply("1", "1.005", 2).as_deref(), Some("1.01"));
        assert_eq!(
            multiply(
                "999999999999999.9999999999999",
                "999999999.9999999999999999999",
                3
            )
            .as_deref(),
            Some("1000000000000000000000000.000")
        );
        assert_eq!(
            multiply("0.0000000000000000000000000001", "1e-28", 2).as_deref(),
            Some("0.00")
        );
        assert_eq!(multiply("999", "1", 0).as_deref(), Some("999"));
        assert_eq!(multiply("9.999", "1", 2).as_deref(), Some("10.00"));
    }
    #[test]
    fn rejects_invalid_and_exactly_over_limit() {
        assert!(in_bounds("1e9", 1_000_000_000, false));
        assert!(!in_bounds("1000000000.0000000001", 1_000_000_000, false));
        for raw in ["", "NaN", "-1", "1e1000", "1.2.3", "1e-29"] {
            assert!(!in_bounds(raw, 10, true));
        }
        assert!(in_bounds("0", 10, true));
        assert!(!in_bounds("0", 10, false));
    }
}
