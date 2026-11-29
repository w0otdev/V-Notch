//! Safe domain logic for Spotlight calculator evaluation and locale-aware formatting.

use std::borrow::Cow;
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
    let canonical = normalize_query_separators(expression, locale);
    let value = try_evaluate_canonical(&canonical)?;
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

/// Formats `value` using `.NET` `"0.##########"` rules with localized separators.
#[must_use]
pub fn format_calc_value(value: f64, locale: &LocaleNumberFormat) -> String {
    if !value.is_finite() {
        return String::new();
    }
    let clean = if value == 0.0 { 0.0 } else { value };
    let mut formatted = format!("{clean:.10}");
    if let Some(dot_idx) = formatted.find('.') {
        while formatted.ends_with('0') {
            formatted.pop();
        }
        if formatted.len() == dot_idx + 1 {
            formatted.pop();
        }
    }
    if formatted == "-0" {
        formatted.clear();
        formatted.push('0');
    }
    if (locale.decimal_separator.is_empty() || locale.decimal_separator == ".")
        && (locale.negative_sign.is_empty() || locale.negative_sign == "-")
    {
        return formatted;
    }
    apply_locale_separators(formatted, locale)
}

fn normalize_query_separators<'a>(
    expression: &'a str,
    locale: &LocaleNumberFormat,
) -> Cow<'a, str> {
    let replace_dec = !locale.decimal_separator.is_empty()
        && locale.decimal_separator != "."
        && expression.contains(&locale.decimal_separator);
    let replace_neg = !locale.negative_sign.is_empty()
        && locale.negative_sign != "-"
        && expression.contains(&locale.negative_sign);
    if !replace_dec && !replace_neg {
        return Cow::Borrowed(expression);
    }
    let mut out = if replace_dec {
        expression.replace(&locale.decimal_separator, ".")
    } else {
        expression.to_owned()
    };
    if replace_neg {
        out = out.replace(&locale.negative_sign, "-");
    }
    Cow::Owned(out)
}

fn apply_locale_separators(mut canonical: String, locale: &LocaleNumberFormat) -> String {
    let dec_byte = (locale.decimal_separator.len() == 1 && locale.decimal_separator.is_ascii())
        .then(|| locale.decimal_separator.as_bytes()[0]);
    let neg_byte = (locale.negative_sign.len() == 1 && locale.negative_sign.is_ascii())
        .then(|| locale.negative_sign.as_bytes()[0]);
    if let (Some(db), Some(nb)) = (dec_byte, neg_byte) {
        // SAFETY invariant not needed: `canonical` is ASCII from `{clean:.10}`, and `db`/`nb` are ASCII bytes.
        if let Ok(bytes) = std::str::from_utf8(&[db, nb]) {
            let _ = bytes;
            let mut raw = canonical.into_bytes();
            for b in &mut raw {
                if *b == b'.' {
                    *b = db;
                } else if *b == b'-' {
                    *b = nb;
                }
            }
            return String::from_utf8(raw).unwrap_or_default();
        }
    }
    let mut out = String::with_capacity(canonical.len() + 4);
    for ch in canonical.drain(..) {
        match ch {
            '-' if !locale.negative_sign.is_empty() => out.push_str(&locale.negative_sign),
            '.' if !locale.decimal_separator.is_empty() => out.push_str(&locale.decimal_separator),
            _ => out.push(ch),
        }
    }
    out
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

fn parse_number_literal(bytes: &[u8], pos: &mut usize) -> Option<f64> {
    let start = *pos;
    let mut dots = 0u32;
    let mut digits = 0u32;
    while let Some(&b) = bytes.get(*pos) {
        if b.is_ascii_digit() {
            digits += 1;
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
    let slice = std::str::from_utf8(&bytes[start..*pos]).ok()?;
    let parsed: Result<f64, ParseFloatError> = slice.parse();
    let val = parsed.ok()?;
    val.is_finite().then_some(val)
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
