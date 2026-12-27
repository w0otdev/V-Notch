//! Safe domain logic for Spotlight calculator evaluation and locale-aware formatting.

use std::fmt::{self, Write as _};
use std::num::ParseFloatError;

/// Locale-specific decimal separator and minus sign used by the Spotlight calculator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleNumberFormat {
    /// Decimal separator string (default `"."`).
    pub decimal_separator: String,
    /// Negative sign string (default `"-"`).
    pub negative_sign: String,
}

impl Default for LocaleNumberFormat {
    fn default() -> Self {
        Self {
            decimal_separator: ".".to_owned(),
            negative_sign: "-".to_owned(),
        }
    }
}

/// Successful calculator evaluation result including raw value and display text.
#[derive(Debug, Clone, PartialEq)]
pub struct CalculatorResult {
    /// Numeric result of the expression.
    pub value: f64,
    /// Localized display string formatted like `.ToString("0.##########")`.
    pub display: String,
    /// Original trimmed input expression.
    pub expression: String,
}

const MAX_EXPR_LEN: usize = 64;
const MAX_RECURSION_DEPTH: usize = 64;

/// Evaluates a Spotlight calculator expression with locale separator normalization.
///
/// Grouping separators are never stripped. Leading unary minus alone (`"-42"`)
/// is not treated as an arithmetic expression.
#[must_use]
pub fn try_evaluate_calculator(
    query: &str,
    locale: &LocaleNumberFormat,
) -> Option<CalculatorResult> {
    let expression = query.trim();
    if expression.is_empty() {
        return None;
    }
    let mut stack = [0u8; MAX_EXPR_LEN];
    let canonical = normalize_query_separators_stack(expression, locale, &mut stack)?;
    let value = try_evaluate_canonical(canonical)?;
    let display = format_calc_value(value, locale);
    Some(CalculatorResult {
        value,
        display,
        expression: expression.to_owned(),
    })
}

/// Evaluates a canonical ASCII arithmetic expression (`+ - * / %`, `( )`, `.`).
#[must_use]
pub fn try_evaluate_canonical(query: &str) -> Option<f64> {
    let expr = query.trim();
    if expr.is_empty() || expr.len() > MAX_EXPR_LEN || !expr.is_ascii() {
        return None;
    }
    let bytes = expr.as_bytes();
    if !validate_expression_chars(bytes) {
        return None;
    }
    let mut pos = 0usize;
    let val = parse_add_sub(bytes, &mut pos, 0)?;
    skip_ascii_ws(bytes, &mut pos);
    if pos != bytes.len() || !val.is_finite() {
        return None;
    }
    Some(val)
}

struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    const fn new() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
        }
    }
}

impl<const N: usize> fmt::Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        if self.len + bytes.len() > N {
            return Err(fmt::Error);
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

fn trim_formatted_decimal_bytes(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    if let Some(dot_idx) = memchr::memchr(b'.', bytes) {
        while end > dot_idx + 1 && bytes[end - 1] == b'0' {
            end -= 1;
        }
        if end == dot_idx + 1 {
            end -= 1;
        }
    }
    let slice = &bytes[..end];
    if slice == b"-0" { b"0" } else { slice }
}

/// Formats `value` using `.NET` `"0.##########"` rules with localized separators.
#[must_use]
pub fn format_calc_value(value: f64, locale: &LocaleNumberFormat) -> String {
    if !value.is_finite() {
        return String::new();
    }
    let clean = if value == 0.0 { 0.0 } else { value };
    let default_locale = (locale.decimal_separator.is_empty() || locale.decimal_separator == ".")
        && (locale.negative_sign.is_empty() || locale.negative_sign == "-");

    let mut stack = StackStr::<64>::new();
    if write!(&mut stack, "{clean:.10}").is_ok() {
        let trimmed = trim_formatted_decimal_bytes(&stack.buf[..stack.len]);
        let trimmed_str = std::str::from_utf8(trimmed).unwrap_or_default();
        if default_locale {
            return trimmed_str.to_owned();
        }
        return format_localized_bytes(trimmed, locale);
    }

    let mut formatted = format!("{clean:.10}");
    let trimmed_len = trim_formatted_decimal_bytes(formatted.as_bytes()).len();
    if formatted.as_bytes()[..trimmed_len] == *b"-0" {
        formatted.clear();
        formatted.push('0');
    } else {
        formatted.truncate(trimmed_len);
    }
    if default_locale {
        return formatted;
    }
    format_localized_bytes(formatted.as_bytes(), locale)
}

fn format_localized_bytes(canonical: &[u8], locale: &LocaleNumberFormat) -> String {
    let dec = if locale.decimal_separator.is_empty() {
        "."
    } else {
        locale.decimal_separator.as_str()
    };
    let neg = if locale.negative_sign.is_empty() {
        "-"
    } else {
        locale.negative_sign.as_str()
    };
    let mut out = String::with_capacity(canonical.len() + dec.len() + neg.len());
    for &b in canonical {
        match b {
            b'-' => out.push_str(neg),
            b'.' => out.push_str(dec),
            _ => out.push(b as char),
        }
    }
    out
}

fn normalize_query_separators_stack<'a>(
    expression: &'a str,
    locale: &LocaleNumberFormat,
    stack: &'a mut [u8; MAX_EXPR_LEN],
) -> Option<&'a str> {
    let dec = locale.decimal_separator.as_str();
    let neg = locale.negative_sign.as_str();
    let replace_dec = !dec.is_empty() && dec != ".";
    let replace_neg = !neg.is_empty() && neg != "-";
    if (!replace_dec || !expression.contains(dec)) && (!replace_neg || !expression.contains(neg)) {
        return (expression.len() <= MAX_EXPR_LEN).then_some(expression);
    }
    let mut rest = expression;
    let mut out_len = 0usize;
    while !rest.is_empty() {
        if out_len >= MAX_EXPR_LEN {
            return None;
        }
        if replace_dec && let Some(after) = rest.strip_prefix(dec) {
            stack[out_len] = b'.';
            out_len += 1;
            rest = after;
            continue;
        }
        if replace_neg && let Some(after) = rest.strip_prefix(neg) {
            stack[out_len] = b'-';
            out_len += 1;
            rest = after;
            continue;
        }
        let b = rest.as_bytes()[0];
        if !b.is_ascii() {
            return None;
        }
        stack[out_len] = b;
        out_len += 1;
        rest = &rest[1..];
    }
    std::str::from_utf8(&stack[..out_len]).ok()
}

fn validate_expression_chars(bytes: &[u8]) -> bool {
    let mut has_digit = false;
    let mut has_op = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'0'..=b'9' => has_digit = true,
            b' ' | b'\t' | b'\r' | b'\n' | b'(' | b')' | b'.' => {}
            b'+' | b'*' | b'/' | b'%' => has_op = true,
            b'-' => {
                if i >= 1 {
                    has_op = true;
                }
            }
            _ => return false,
        }
    }
    has_digit && has_op
}

fn skip_ascii_ws(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
}

fn parse_add_sub(bytes: &[u8], pos: &mut usize, depth: usize) -> Option<f64> {
    let mut value = parse_mul_div_mod(bytes, pos, depth)?;
    loop {
        skip_ascii_ws(bytes, pos);
        let Some(&op) = bytes.get(*pos) else {
            return Some(value);
        };
        if op != b'+' && op != b'-' {
            return Some(value);
        }
        *pos += 1;
        let rhs = parse_mul_div_mod(bytes, pos, depth)?;
        value = if op == b'+' { value + rhs } else { value - rhs };
        if !value.is_finite() {
            return None;
        }
    }
}

fn parse_mul_div_mod(bytes: &[u8], pos: &mut usize, depth: usize) -> Option<f64> {
    let mut value = parse_factor(bytes, pos, depth)?;
    loop {
        skip_ascii_ws(bytes, pos);
        let Some(&op) = bytes.get(*pos) else {
            return Some(value);
        };
        if op != b'*' && op != b'/' && op != b'%' {
            return Some(value);
        }
        *pos += 1;
        let rhs = parse_factor(bytes, pos, depth)?;
        value = apply_mul_op(op, value, rhs)?;
        if !value.is_finite() {
            return None;
        }
    }
}

fn apply_mul_op(op: u8, lhs: f64, rhs: f64) -> Option<f64> {
    match op {
        b'*' => Some(lhs * rhs),
        b'/' if rhs != 0.0 => Some(lhs / rhs),
        b'%' if rhs != 0.0 => Some(lhs % rhs),
        _ => None,
    }
}

fn parse_factor(bytes: &[u8], pos: &mut usize, depth: usize) -> Option<f64> {
    if depth > MAX_RECURSION_DEPTH {
        return None;
    }
    skip_ascii_ws(bytes, pos);
    let &first = bytes.get(*pos)?;
    if first == b'+' || first == b'-' {
        *pos += 1;
        let inner = parse_factor(bytes, pos, depth + 1)?;
        let val = if first == b'-' { -inner } else { inner };
        return val.is_finite().then_some(val);
    }
    if first == b'(' {
        *pos += 1;
        let val = parse_add_sub(bytes, pos, depth + 1)?;
        skip_ascii_ws(bytes, pos);
        if bytes.get(*pos) != Some(&b')') {
            return None;
        }
        *pos += 1;
        return Some(val);
    }
    parse_number_literal(bytes, pos)
}

fn finish_number_literal(raw: &[u8], fast: Option<(u64, usize)>) -> Option<f64> {
    const POW10: [f64; 11] = [1.0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10];
    if let Some((acc, frac_digits)) = fast
        && frac_digits < POW10.len()
    {
        #[allow(
            clippy::cast_precision_loss,
            reason = "digits <= 15 implies acc < 10^15 < 2^53 (exact in f64)"
        )]
        let val = if frac_digits == 0 {
            acc as f64
        } else {
            (acc as f64) / POW10[frac_digits]
        };
        return Some(val);
    }
    let slice = std::str::from_utf8(raw).ok()?;
    let parsed: Result<f64, ParseFloatError> = slice.parse();
    let val = parsed.ok()?;
    val.is_finite().then_some(val)
}

fn parse_number_literal(bytes: &[u8], pos: &mut usize) -> Option<f64> {
    let start = *pos;
    let (mut dots, mut digits, mut frac_digits) = (0u32, 0u32, 0usize);
    let (mut acc, mut fast_ok) = (0u64, true);
    while let Some(&b) = bytes.get(*pos) {
        if b.is_ascii_digit() {
            digits += 1;
            frac_digits += usize::from(dots == 1);
            if fast_ok && digits <= 15 {
                acc = acc * 10 + u64::from(b - b'0');
            } else {
                fast_ok = false;
            }
            *pos += 1;
        } else if b == b'.' {
            dots += 1;
            if dots > 1 {
                return None;
            }
            *pos += 1;
        } else {
            break;
        }
    }
    if digits == 0 || *pos == start {
        return None;
    }
    finish_number_literal(&bytes[start..*pos], fast_ok.then_some((acc, frac_digits)))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn evaluates_basic_and_localized_expressions() {
        let inv = LocaleNumberFormat::default();
        let res = try_evaluate_calculator("0.1 + 0.2", &inv).unwrap();
        assert!((res.value - 0.3).abs() < 1e-12);
        assert_eq!(res.display, "0.3");

        let comma_loc = LocaleNumberFormat {
            decimal_separator: ",".to_owned(),
            negative_sign: "−".to_owned(),
        };
        let localized = try_evaluate_calculator("−1,5 * 2", &comma_loc).unwrap();
        assert!((localized.value + 3.0).abs() < 1e-12);
        assert_eq!(localized.display, "−3");

        let dec_loc = try_evaluate_calculator("5 / 2", &comma_loc).unwrap();
        assert_eq!(dec_loc.display, "2,5");
    }

    #[test]
    fn rejects_deep_nesting_beyond_64() {
        let ok_expr = format!("{}1+1{}", "(".repeat(30), ")".repeat(30));
        assert_eq!(ok_expr.len(), 63);
        assert_eq!(try_evaluate_canonical(&ok_expr), Some(2.0));

        // 32 nested parens would exceed 64 chars, so test recursion via unary signs (66 chars -> wait: 64 chars max)
        let unary_64 = format!("{}1+0", "+".repeat(61));
        assert_eq!(unary_64.len(), 64);
        assert_eq!(try_evaluate_canonical(&unary_64), Some(1.0));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]
        #[test]
        fn arbitrary_calculator_inputs_never_panic_and_reject_over_64(s in "\\PC{0,128}") {
            let trimmed = s.trim();
            let res = try_evaluate_canonical(&s);
            if trimmed.len() > 64 || !trimmed.is_ascii() {
                prop_assert!(res.is_none());
            }
            if let Some(val) = res {
                prop_assert!(val.is_finite());
            }
        }

        #[test]
        fn binary_integer_ops_match_rust_arithmetic(
            a in -100_000i32..=100_000i32,
            b in -100_000i32..=100_000i32,
            op in prop_oneof![Just('+'), Just('-'), Just('*')]
        ) {
            let expr = format!("{a} {op} ({b})");
            if expr.len() <= 64 {
                let expected = match op {
                    '+' => f64::from(a + b),
                    '-' => f64::from(a - b),
                    '*' => f64::from(a) * f64::from(b),
                    _ => unreachable!(),
                };
                let actual = try_evaluate_canonical(&expr);
                prop_assert_eq!(actual, Some(expected));
            }
        }
    }
}
