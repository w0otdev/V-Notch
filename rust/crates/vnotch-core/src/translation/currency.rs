//! Currency codes, price parsing, conflict detection, rate-window validation, and fixed-point conversion.

use super::unicode::{
    equals_unicode_icase, is_unicode_letter, is_unicode_number, is_unicode_whitespace, trim_unicode,
};

/// All 54 ISO-4217 currency codes supported by M11.
pub const SUPPORTED_CURRENCY_CODES: [&str; 54] = [
    "AED", "ARS", "AUD", "BDT", "BGN", "BHD", "BRL", "CAD", "CHF", "CLP", "CNY", "COP", "CZK",
    "DKK", "EGP", "EUR", "GBP", "HKD", "HUF", "IDR", "ILS", "INR", "ISK", "JPY", "KRW", "KWD",
    "LAK", "LKR", "MAD", "MMK", "MXN", "MYR", "NOK", "NPR", "NZD", "PEN", "PHP", "PKR", "PLN",
    "QAR", "RON", "RSD", "RUB", "SAR", "SEK", "SGD", "THB", "TRY", "TWD", "UAH", "USD", "UZS",
    "VND", "ZAR",
];

const LANG_CURRENCY_MAP: [(&str, &str); 53] = [
    ("af", "ZAR"),
    ("ar", "SAR"),
    ("ba", "RUB"),
    ("bn", "BDT"),
    ("ca", "EUR"),
    ("ceb", "PHP"),
    ("cs", "CZK"),
    ("cy", "GBP"),
    ("da", "DKK"),
    ("de", "EUR"),
    ("el", "EUR"),
    ("en", "USD"),
    ("es", "EUR"),
    ("et", "EUR"),
    ("fi", "EUR"),
    ("fr", "EUR"),
    ("ga", "EUR"),
    ("gd", "GBP"),
    ("gu", "INR"),
    ("he", "ILS"),
    ("hi", "INR"),
    ("hu", "HUF"),
    ("id", "IDR"),
    ("ilo", "PHP"),
    ("is", "ISK"),
    ("it", "EUR"),
    ("ja", "JPY"),
    ("jv", "IDR"),
    ("kn", "INR"),
    ("ko", "KRW"),
    ("lo", "LAK"),
    ("lt", "EUR"),
    ("lv", "EUR"),
    ("ml", "INR"),
    ("mr", "INR"),
    ("ms", "MYR"),
    ("my", "MMK"),
    ("ne", "NPR"),
    ("nl", "EUR"),
    ("no", "NOK"),
    ("ns", "ZAR"),
    ("or", "INR"),
    ("pa", "INR"),
    ("pl", "PLN"),
    ("pt", "BRL"),
    ("ro", "RON"),
    ("ru", "RUB"),
    ("sd", "PKR"),
    ("si", "LKR"),
    ("sk", "EUR"),
    ("sl", "EUR"),
    ("sr", "RSD"),
    ("su", "IDR"),
];

const LANG_CURRENCY_MAP_TAIL: [(&str, &str); 10] = [
    ("sv", "SEK"),
    ("ta", "INR"),
    ("th", "THB"),
    ("tl", "PHP"),
    ("tr", "TRY"),
    ("uk", "UAH"),
    ("ur", "PKR"),
    ("uz", "UZS"),
    ("vi", "VND"),
    ("xh", "ZAR"),
];

const LANG_CURRENCY_MAP_EXTRA: [(&str, &str); 3] = [("yi", "ILS"), ("zh", "CNY"), ("zu", "ZAR")];

const TOKEN_ALIASES: [(&str, &str); 35] = [
    ("US$", "USD"),
    ("DOLLAR", "USD"),
    ("DOLLARS", "USD"),
    ("BUCK", "USD"),
    ("BUCKS", "USD"),
    ("ĐÔ", "USD"),
    ("ĐÔ LA", "USD"),
    ("CA$", "CAD"),
    ("AU$", "AUD"),
    ("NZ$", "NZD"),
    ("HK$", "HKD"),
    ("S$", "SGD"),
    ("R$", "BRL"),
    ("€", "EUR"),
    ("EURO", "EUR"),
    ("EUROS", "EUR"),
    ("£", "GBP"),
    ("POUND", "GBP"),
    ("POUNDS", "GBP"),
    ("₫", "VND"),
    ("Đ", "VND"),
    ("ĐỒNG", "VND"),
    ("DONG", "VND"),
    ("₩", "KRW"),
    ("WON", "KRW"),
    ("₹", "INR"),
    ("RUPEE", "INR"),
    ("RUPEES", "INR"),
    ("฿", "THB"),
    ("BAHT", "THB"),
    ("₽", "RUB"),
    ("RUBLE", "RUB"),
    ("RUBLES", "RUB"),
    ("CN¥", "CNY"),
    ("YUAN", "CNY"),
];

const TOKEN_ALIASES_TAIL: [(&str, &str); 3] = [("RMB", "CNY"), ("JP¥", "JPY"), ("YEN", "JPY")];

/// Parsed price returned by [`try_parse_selected_price`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSelectedPrice {
    /// Normalized decimal amount string (e.g., `"1234.56"`).
    pub amount: String,
    /// Resolved 3-letter ISO currency code (e.g., `"USD"`).
    pub currency: String,
    /// `true` when bare `$` or `¥`/`￥` was resolved heuristically from source language/locale.
    pub assumed_currency: bool,
}

/// Inputs for [`validate_rate_window`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateWindowInput<'a> {
    /// Rate base ISO currency code.
    pub rate_base: &'a str,
    /// Rate quote ISO currency code.
    pub rate_quote: &'a str,
    /// Requested source currency code.
    pub source: &'a str,
    /// Requested target currency code.
    pub target: &'a str,
    /// Whether `0 < rate <= 1_000_000_000`.
    pub rate_in_bounds: bool,
    /// Day number of the rate publication date.
    pub rate_date_day_number: i32,
    /// Day number when the rate was checked/fetched.
    pub rate_checked_day_number: i32,
    /// Current local day number.
    pub today_day_number: i32,
}

/// Returns `true` if `code` is an exact uppercase 3-letter supported ISO currency code.
#[must_use]
pub fn is_supported_currency(code: &str) -> bool {
    code.len() == 3 && SUPPORTED_CURRENCY_CODES.binary_search(&code).is_ok()
}

/// Returns the standard display decimal places for `currency` (`0`, `2`, or `3`).
#[must_use]
pub fn decimal_places(currency: &str) -> i32 {
    match currency {
        "VND" | "JPY" | "KRW" | "CLP" => 0,
        "KWD" | "BHD" => 3,
        _ => 2,
    }
}

/// Maps a source language code to its default currency code (`None` when unmapped).
#[must_use]
pub fn currency_for_language(lang: &str) -> Option<&'static str> {
    LANG_CURRENCY_MAP
        .iter()
        .chain(LANG_CURRENCY_MAP_TAIL.iter())
        .chain(LANG_CURRENCY_MAP_EXTRA.iter())
        .find_map(|&(k, v)| (k == lang).then_some(v))
}

fn match_supported_iso_icase(token: &str) -> Option<&'static str> {
    if token.len() != 3 || !token.is_ascii() {
        return None;
    }
    let upper = token.to_ascii_uppercase();
    SUPPORTED_CURRENCY_CODES
        .binary_search(&upper.as_str())
        .ok()
        .map(|idx| SUPPORTED_CURRENCY_CODES[idx])
}

/// Resolves a currency symbol, word, or ISO token using `source` and `local_dollar` context.
#[must_use]
pub fn resolve_currency_token(
    token: &str,
    source: &str,
    local_dollar: &str,
) -> Option<&'static str> {
    let t = trim_unicode(token);
    if t == "$" {
        return SUPPORTED_CURRENCY_CODES
            .iter()
            .copied()
            .find(|&c| c == local_dollar);
    }
    if t == "¥" || t == "￥" {
        return match source {
            "zh" => Some("CNY"),
            "ja" => Some("JPY"),
            _ => None,
        };
    }
    if let Some(code) = TOKEN_ALIASES
        .iter()
        .chain(TOKEN_ALIASES_TAIL.iter())
        .find_map(|&(alias, code)| equals_unicode_icase(t, alias).then_some(code))
    {
        return Some(code);
    }
    match_supported_iso_icase(t)
}

/// Like [`resolve_currency_token`], but returns an owned string supporting arbitrary `local_dollar`.
#[must_use]
pub fn resolve_currency_token_owned(
    token: &str,
    source: &str,
    local_dollar: &str,
) -> Option<String> {
    let t = trim_unicode(token);
    if t == "$" {
        return (!local_dollar.is_empty()).then(|| local_dollar.to_owned());
    }
    resolve_currency_token(t, source, local_dollar).map(str::to_owned)
}

fn detect_decimal_mark(val: &str, max_places: usize) -> Result<Option<char>, ()> {
    let dot = val.rfind('.');
    let comma = val.rfind(',');
    match (dot, comma) {
        (Some(d), Some(c)) => Ok(Some(if d > c { '.' } else { ',' })),
        (Some(sep), None) | (None, Some(sep)) => {
            let decimals = val.len() - sep - 1;
            if decimals == 3 && max_places == 3 {
                return Err(());
            }
            if decimals == 1 || decimals == 2 {
                Ok(val[sep..].chars().next())
            } else {
                Ok(None)
            }
        }
        (None, None) => Ok(None),
    }
}

fn split_integer_fraction(
    val: &str,
    mark: Option<char>,
    max_places: usize,
) -> Option<(&str, &str)> {
    let Some(m) = mark else {
        return Some((val, ""));
    };
    let split = val.rfind(m)?;
    let int_p = &val[..split];
    let frac_p = &val[split + 1..];
    if frac_p.len() > max_places || !frac_p.bytes().all(|b| b.is_ascii_digit()) || int_p.contains(m)
    {
        return None;
    }
    Some((int_p, frac_p))
}

fn validate_and_strip_groups(integer_part: &str, clean: &mut String) -> bool {
    let mut group_sep: Option<u8> = None;
    for b in integer_part.bytes() {
        if !b.is_ascii_digit() {
            match group_sep {
                None => group_sep = Some(b),
                Some(prev) if prev != b => return false,
                _ => {}
            }
        }
    }
    let Some(sep) = group_sep else {
        if integer_part.is_empty() {
            return false;
        }
        clean.push_str(integer_part);
        return true;
    };
    if !matches!(sep, b'.' | b',' | b' ' | b'\'') {
        return false;
    }
    for (idx, group) in integer_part.split(sep as char).enumerate() {
        let valid_len = if idx == 0 {
            (1..=3).contains(&group.len())
        } else {
            group.len() == 3
        };
        if !valid_len || !group.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        clean.push_str(group);
    }
    true
}

/// Normalizes a formatted price amount string for `currency` (`None` when invalid).
#[must_use]
pub fn normalize_amount(value: &str, currency: &str) -> Option<String> {
    if value.is_empty() || value.chars().count() > 128 {
        return None;
    }
    let val: String = value
        .chars()
        .map(|c| {
            if c == '\u{00A0}' || c == '\u{202F}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    if !val.is_ascii() {
        return None;
    }
    let max_places = usize::try_from(decimal_places(currency)).ok()?;
    let mark = detect_decimal_mark(&val, max_places).ok()?;
    let (integer_part, fraction_part) = split_integer_fraction(&val, mark, max_places)?;
    let mut clean = String::with_capacity(val.len());
    if !validate_and_strip_groups(integer_part, &mut clean) {
        return None;
    }
    if !fraction_part.is_empty() {
        clean.push('.');
        clean.push_str(fraction_part);
    }
    Some(clean)
}

const fn is_price_single_symbol(ch: char) -> bool {
    matches!(
        ch,
        '$' | '€' | '£' | '¥' | '￥' | '₫' | 'đ' | 'Đ' | '₩' | '₹' | '฿' | '₽'
    )
}

fn match_qualified_symbol_token(s: &str, pos: usize) -> usize {
    let rest = &s[pos..];
    for pat in ["US$", "CA$", "AU$", "NZ$", "HK$"] {
        if rest
            .get(..pat.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(pat))
        {
            return pat.len();
        }
    }
    for prefix in ["CN¥", "cn¥", "Cn¥", "cN¥", "JP¥", "jp¥", "Jp¥", "jP¥"] {
        if rest.starts_with(prefix) {
            return prefix.len();
        }
    }
    for pat in ["S$", "R$"] {
        if rest.get(..2).is_some_and(|p| p.eq_ignore_ascii_case(pat)) {
            return 2;
        }
    }
    0
}

const fn is_price_amount_tail(ch: char) -> bool {
    ch.is_ascii_digit() || matches!(ch, '.' | ',' | '\'' | '\u{00A0}' | '\u{202F}' | ' ')
}

fn is_dollar_qualified_iso(code: &str) -> bool {
    matches!(code, "USD" | "CAD" | "AUD" | "NZD" | "HKD" | "SGD")
}

fn skip_ws(text: &str, mut cur: usize) -> usize {
    while let Some(ch) = text[cur..].chars().next()
        && is_unicode_whitespace(ch)
    {
        cur += ch.len_utf8();
    }
    cur
}

fn match_symbol_or_iso(text: &str, pos: usize) -> usize {
    let qual = match_qualified_symbol_token(text, pos);
    if qual > 0 {
        return qual;
    }
    if let Some(sub3) = text.get(pos..pos + 3)
        && match_supported_iso_icase(sub3).is_some()
    {
        return 3;
    }
    if let Some(ch) = text[pos..].chars().next()
        && is_price_single_symbol(ch)
    {
        return ch.len_utf8();
    }
    0
}

fn match_suffix_symbol_or_iso(text: &str, cur: usize) -> usize {
    if let Some(sub3) = text.get(cur..cur + 3)
        && match_supported_iso_icase(sub3).is_some()
    {
        return 3;
    }
    if let Some(ch) = text[cur..].chars().next()
        && is_price_single_symbol(ch)
    {
        return ch.len_utf8();
    }
    0
}

fn scan_amount_span(text: &str, start: usize) -> Option<usize> {
    if !text[start..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
    {
        return None;
    }
    let mut cur = start + 1;
    while let Some(ch) = text[cur..].chars().next()
        && is_price_amount_tail(ch)
    {
        cur += ch.len_utf8();
    }
    Some(cur)
}

fn scan_conflict_at(
    text: &str,
    pos: usize,
    source: &str,
    local_dollar: &str,
) -> Option<(bool, usize)> {
    let pfx_len = match_symbol_or_iso(text, pos);
    if pfx_len == 0 {
        return None;
    }
    let cur = skip_ws(text, scan_amount_span(text, skip_ws(text, pos + pfx_len))?);
    let sfx_len = match_suffix_symbol_or_iso(text, cur);
    let match_end = cur + sfx_len;
    if sfx_len == 0
        || text[match_end..]
            .chars()
            .next()
            .is_some_and(|c| is_unicode_letter(c) || is_unicode_number(c))
    {
        return None;
    }
    let prefix = &text[pos..pos + pfx_len];
    let left = resolve_currency_token_owned(prefix, source, local_dollar);
    let right = resolve_currency_token_owned(&text[cur..match_end], source, local_dollar);
    let qual_dollar = prefix == "$" && right.as_deref().is_some_and(is_dollar_qualified_iso);
    let qual_yen =
        (prefix == "¥" || prefix == "￥") && matches!(right.as_deref(), Some("JPY" | "CNY"));
    let conflict = !qual_dollar && !qual_yen && left.is_some() && right.is_some() && left != right;
    Some((conflict, match_end))
}

/// Scans `text` for conflicting prefix/suffix currency markers (e.g., `"$100 EUR"`).
#[must_use]
pub fn has_conflicting_currency(text: &str, source: &str, local_dollar: &str) -> bool {
    let mut pos = 0;
    while pos < text.len() {
        let prev_is_alnum = text[..pos]
            .chars()
            .next_back()
            .is_some_and(|p| is_unicode_letter(p) || is_unicode_number(p));
        if !prev_is_alnum
            && let Some((conflict, next_pos)) = scan_conflict_at(text, pos, source, local_dollar)
        {
            if conflict {
                return true;
            }
            pos = next_pos;
            continue;
        }
        pos += text[pos..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn scan_letter_affix(s: &str, pos: usize) -> usize {
    let mut cur = pos;
    while let Some(c) = s[cur..].chars().next()
        && is_unicode_letter(c)
    {
        cur += c.len_utf8();
    }
    let after_word1 = cur;
    let ws = skip_ws(s, after_word1);
    if ws > after_word1 && s[ws..].chars().next().is_some_and(is_unicode_letter) {
        let mut cur2 = ws;
        while let Some(c) = s[cur2..].chars().next()
            && is_unicode_letter(c)
        {
            cur2 += c.len_utf8();
        }
        return cur2 - pos;
    }
    after_word1 - pos
}

fn match_price_affix(s: &str, pos: usize) -> usize {
    if pos >= s.len() {
        return 0;
    }
    let qual = match_qualified_symbol_token(s, pos);
    if qual > 0 {
        return qual;
    }
    let Some(first) = s[pos..].chars().next() else {
        return 0;
    };
    if is_unicode_letter(first) {
        return scan_letter_affix(s, pos);
    }
    if is_price_single_symbol(first) {
        return first.len_utf8();
    }
    0
}

fn scan_price_tokens(text: &str) -> Option<(&str, &str, &str)> {
    let mut cur = skip_ws(text, 0);
    if cur >= text.len() {
        return None;
    }
    let pfx_len = match_price_affix(text, cur);
    let prefix = if pfx_len > 0 {
        let p = trim_unicode(&text[cur..cur + pfx_len]);
        cur = skip_ws(text, cur + pfx_len);
        p
    } else {
        ""
    };
    let amt_end = scan_amount_span(text, cur)?;
    let amount_raw = trim_unicode(&text[cur..amt_end]);
    cur = skip_ws(text, amt_end);
    let suffix = if cur < text.len() {
        let sfx_len = match_price_affix(text, cur);
        if sfx_len == 0 {
            return None;
        }
        let s = trim_unicode(&text[cur..cur + sfx_len]);
        cur = skip_ws(text, cur + sfx_len);
        s
    } else {
        ""
    };
    if cur != text.len() || (prefix.is_empty() && suffix.is_empty()) {
        return None;
    }
    Some((prefix, amount_raw, suffix))
}

struct PriceCurrencyQuery<'a> {
    prefix: &'a str,
    suffix: &'a str,
    source: &'a str,
    local_dollar: &'a str,
    override_code: &'a str,
}

fn resolve_price_currency(q: &PriceCurrencyQuery<'_>) -> Option<(String, bool)> {
    let primary = if q.prefix.is_empty() {
        q.suffix
    } else {
        q.prefix
    };
    let mut currency = resolve_currency_token_owned(primary, q.source, q.local_dollar);
    let explicit_suffix = (q.suffix.chars().count() == 3)
        .then(|| resolve_currency_token_owned(q.suffix, q.source, q.local_dollar))
        .flatten();
    let qualified_symbol = (q.prefix == "$"
        && explicit_suffix
            .as_deref()
            .is_some_and(is_dollar_qualified_iso))
        || ((q.prefix == "¥" || q.prefix == "￥")
            && matches!(explicit_suffix.as_deref(), Some("JPY" | "CNY")));
    if qualified_symbol {
        currency = explicit_suffix;
    } else if !q.prefix.is_empty()
        && !q.suffix.is_empty()
        && resolve_currency_token_owned(q.suffix, q.source, q.local_dollar) != currency
    {
        return None;
    }
    let overridden = !q.override_code.is_empty() && is_supported_currency(q.override_code);
    let bare_ambiguous =
        matches!(q.prefix, "$" | "¥" | "￥") || matches!(q.suffix, "$" | "¥" | "￥");
    if currency.is_none() && !bare_ambiguous {
        return None;
    }
    if overridden {
        currency = Some(q.override_code.to_owned());
    }
    let code = currency?;
    let assumed = !overridden && !qualified_symbol && bare_ambiguous;
    Some((code, assumed))
}

/// Parses a standalone price selection into normalized decimal amount and currency.
#[must_use]
pub fn try_parse_selected_price(
    text: &str,
    source: &str,
    local_dollar: &str,
    override_code: &str,
) -> Option<ParsedSelectedPrice> {
    if text.is_empty() || text.chars().count() > 128 {
        return None;
    }
    let (prefix, amount_raw, suffix) = scan_price_tokens(text)?;
    let (final_currency, assumed) = resolve_price_currency(&PriceCurrencyQuery {
        prefix,
        suffix,
        source,
        local_dollar,
        override_code,
    })?;
    let normalized_amount = normalize_amount(amount_raw, &final_currency)?;
    Some(ParsedSelectedPrice {
        amount: normalized_amount,
        currency: final_currency,
        assumed_currency: assumed,
    })
}

/// Validates a cached or freshly fetched Frankfurter exchange rate (`CurrencyRateService.Valid`).
#[must_use]
pub fn validate_rate_window(input: &RateWindowInput<'_>) -> bool {
    if !input.rate_in_bounds {
        return false;
    }
    if input.rate_base != input.source || input.rate_quote != input.target {
        return false;
    }
    input.rate_checked_day_number <= input.today_day_number
        && input.rate_date_day_number <= input.today_day_number + 1
        && input.rate_date_day_number >= input.today_day_number - 7
        && input.rate_date_day_number <= input.rate_checked_day_number + 1
}

/// Parses an unsigned decimal string `s` into `(scaled_integer, scale)`.
fn parse_decimal(s: &str) -> Option<(i128, u32)> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (int_part, frac_part) = match trimmed.split_once('.') {
        Some((i, f)) => (i, f),
        None => (trimmed, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut digits = String::with_capacity(int_part.len() + frac_part.len());
    digits.push_str(int_part);
    digits.push_str(frac_part);
    let val = digits.parse::<i128>().ok()?;
    let scale = u32::try_from(frac_part.len()).ok()?;
    Some((val, scale))
}

/// Converts `amount_str * rate_str` and rounds to `decimal_places(target_currency)` using `AwayFromZero`.
#[must_use]
pub fn convert_amount(amount_str: &str, rate_str: &str, target_currency: &str) -> Option<String> {
    let (amt, amt_scale) = parse_decimal(amount_str)?;
    let (rate, rate_scale) = parse_decimal(rate_str)?;
    let product = amt.checked_mul(rate)?;
    let total_scale = amt_scale + rate_scale;
    let target_places = u32::try_from(decimal_places(target_currency)).ok()?;

    if total_scale <= target_places {
        let shift = 10_i128.checked_pow(target_places - total_scale)?;
        let scaled = product.checked_mul(shift)?;
        return Some(format_scaled(scaled, target_places));
    }

    let drop_digits = total_scale - target_places;
    let divisor = 10_i128.checked_pow(drop_digits)?;
    let quotient = product / divisor;
    let remainder = product % divisor;
    let half = divisor / 2;
    let rounded = if remainder >= half {
        quotient.checked_add(1)?
    } else {
        quotient
    };
    Some(format_scaled(rounded, target_places))
}

fn format_scaled(value: i128, places: u32) -> String {
    if places == 0 {
        return value.to_string();
    }
    let scale = 10_i128.pow(places);
    let whole = value / scale;
    let frac = value % scale;
    format!("{whole}.{frac:0width$}", width = places as usize)
}
