//! Windows Search SQL query builder, input sanitizer, and `file:` URI path normalizer.

use std::fmt::Write as _;

use crate::error::VnCoreError;

use super::visibility::starts_with_icase;

const MAX_QUERY_UNITS: usize = 256;
const MAX_FETCH_ROWS: i32 = 500;

/// Sanitizes a Windows Search query by stripping syntax/control characters and clamping to `256` UTF-16 units.
#[must_use]
pub fn sanitize_wsearch_query(query: &str) -> String {
    let mut filtered = String::with_capacity(query.len().min(MAX_QUERY_UNITS));
    let mut utf16_units = 0usize;
    for ch in query.chars() {
        if (ch as u32) < 0x20 || matches!(ch, '"' | '\'' | '\\' | '(' | ')' | ':' | '*') {
            continue;
        }
        let needed = ch.len_utf16();
        if utf16_units + needed > MAX_QUERY_UNITS {
            break;
        }
        filtered.push(ch);
        utf16_units += needed;
    }
    trim_string_in_place(&mut filtered);
    filtered
}

fn trim_string_in_place(s: &mut String) {
    let trimmed_end = s.trim_end().len();
    s.truncate(trimmed_end);
    let lead = s.len() - s.trim_start().len();
    if lead > 0 {
        s.drain(..lead);
    }
}

fn sanitize_ascii_stack(query: &str, buf: &mut [u8; MAX_QUERY_UNITS]) -> Option<usize> {
    if !query.is_ascii() {
        return None;
    }
    let mut len = 0usize;
    for &b in query.as_bytes() {
        if b < 0x20 || matches!(b, b'"' | b'\'' | b'\\' | b'(' | b')' | b':' | b'*') {
            continue;
        }
        if len >= MAX_QUERY_UNITS {
            break;
        }
        buf[len] = b;
        len += 1;
    }
    Some(len)
}

/// Escapes SQL `LIKE` wildcard characters (`%`, `_`, `[`).
#[must_use]
pub fn escape_like_pattern(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '%' => out.push_str("[%]"),
            '_' => out.push_str("[_]"),
            '[' => out.push_str("[[]"),
            _ => out.push(ch),
        }
    }
    out
}

/// Validates and normalizes a Windows Search `SCOPE` clause or drive shorthand.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on control characters, unbalanced quotes/parens, or disallowed tokens.
pub fn sanitize_scope_clause(raw_scope: &str) -> Result<String, VnCoreError> {
    if raw_scope.chars().any(|c| (c as u32) < 0x20) {
        return Err(VnCoreError::InvalidArg("control character in scope"));
    }
    let scope = raw_scope.trim();
    if scope.is_empty() {
        return Ok(String::new());
    }
    if !starts_with_icase(scope, "AND ") {
        return build_shorthand_scope(scope);
    }
    validate_and_scope(scope)
}

fn build_shorthand_scope(scope: &str) -> Result<String, VnCoreError> {
    if scope.encode_utf16().count() > 1024 {
        return Err(VnCoreError::InvalidArg("scope exceeds 1024 UTF-16 units"));
    }
    let is_file = starts_with_icase(scope, "file:");
    let bytes = scope.as_bytes();
    let is_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if !is_file && !is_drive {
        return Err(VnCoreError::InvalidArg("invalid shorthand scope"));
    }
    let mut out = String::with_capacity(scope.len() + 24);
    out.push_str(if is_file {
        "AND SCOPE='"
    } else {
        "AND SCOPE='file:"
    });
    for ch in scope.chars() {
        match ch {
            '\'' => out.push_str("''"),
            '\\' => out.push('/'),
            _ => out.push(ch),
        }
    }
    out.push('\'');
    Ok(out)
}

struct ScopeParserState {
    in_quote: bool,
    paren_depth: i32,
    prev_non_space: char,
    ident: String,
}

fn validate_and_scope(scope: &str) -> Result<String, VnCoreError> {
    if scope.encode_utf16().count() > 4096 {
        return Err(VnCoreError::InvalidArg("scope exceeds 4096 UTF-16 units"));
    }
    let mut out = String::with_capacity(scope.len() + 16);
    let mut state = ScopeParserState {
        in_quote: false,
        paren_depth: 0,
        prev_non_space: '\0',
        ident: String::new(),
    };
    let mut chars = scope.char_indices().peekable();

    while let Some((idx, ch)) = chars.next() {
        if state.in_quote {
            step_quoted_scope((ch, idx, scope), &mut chars, &mut out, &mut state);
        } else {
            step_unquoted_scope(ch, &mut out, &mut state)?;
        }
    }
    validate_scope_ident(&mut state.ident, state.paren_depth)?;
    if state.in_quote || state.paren_depth != 0 {
        return Err(VnCoreError::InvalidArg("unclosed quote or paren in scope"));
    }
    Ok(out)
}

fn validate_scope_ident(ident: &mut String, paren_depth: i32) -> Result<(), VnCoreError> {
    const BLOCKED: &[&str] = &[
        "UNION", "SELECT", "FROM", "WHERE", "HAVING", "GROUP", "ORDER", "DROP", "INSERT", "UPDATE",
        "DELETE",
    ];
    if ident.is_empty() {
        return Ok(());
    }
    let bad = BLOCKED.iter().any(|kw| ident.eq_ignore_ascii_case(kw))
        || (paren_depth == 0 && ident.eq_ignore_ascii_case("OR"));
    ident.clear();
    if bad {
        return Err(VnCoreError::InvalidArg("disallowed SQL keyword in scope"));
    }
    Ok(())
}

fn step_quoted_scope(
    (ch, idx, scope): (char, usize, &str),
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    out: &mut String,
    state: &mut ScopeParserState,
) {
    if ch != '\'' {
        out.push(ch);
        return;
    }
    if chars.peek().is_some_and(|&(_, next_ch)| next_ch == '\'') {
        out.push_str("''");
        chars.next();
        return;
    }
    let rem = scope[idx + 1..].trim_start_matches(' ');
    if closes_scope_literal(rem) {
        state.in_quote = false;
        state.prev_non_space = '\'';
        out.push('\'');
    } else {
        out.push_str("''");
    }
}

fn step_unquoted_scope(
    ch: char,
    out: &mut String,
    state: &mut ScopeParserState,
) -> Result<(), VnCoreError> {
    let is_ident_digit = ch.is_ascii_digit()
        && (state.prev_non_space.is_ascii_alphanumeric() || state.prev_non_space == '_');
    if ch.is_ascii_alphabetic() || matches!(ch, '.' | '_') || is_ident_digit {
        state.ident.push(ch);
        state.prev_non_space = ch;
        out.push(ch);
        return Ok(());
    }
    validate_scope_ident(&mut state.ident, state.paren_depth)?;
    match ch {
        ' ' => out.push(' '),
        '(' | ')' => {
            state.paren_depth += if ch == '(' { 1 } else { -1 };
            if state.paren_depth < 0 {
                return Err(VnCoreError::InvalidArg("unmatched ')' in scope"));
            }
            state.prev_non_space = ch;
            out.push(ch);
        }
        '\'' => {
            if !matches!(state.prev_non_space, '=' | '>' | 'E' | 'e') {
                return Err(VnCoreError::InvalidArg("unexpected quote in scope"));
            }
            state.in_quote = true;
            out.push('\'');
        }
        '=' | '<' | '>' => {
            state.prev_non_space = ch;
            out.push(ch);
        }
        _ => return Err(VnCoreError::InvalidArg("disallowed token in scope")),
    }
    Ok(())
}

fn closes_scope_literal(rem: &str) -> bool {
    rem.is_empty()
        || rem.starts_with(')')
        || starts_with_icase(rem, "OR ")
        || starts_with_icase(rem, "OR(")
        || starts_with_icase(rem, "AND ")
        || starts_with_icase(rem, "AND(")
}

/// Request parameters for [`build_wsearch_query_sql`].
#[derive(Debug, Clone, Copy)]
pub struct WSearchSqlRequest<'a> {
    /// Pre-sanitized query text (for non-explicit queries).
    pub sanitized: &'a str,
    /// Original raw query text (for explicit path prefix queries).
    pub original: &'a str,
    /// Optional exclusion or drive scope clause.
    pub scope: &'a str,
    /// True when `original` should be matched as a rooted path prefix.
    pub is_explicit_path: bool,
    /// Maximum rows to fetch (clamped to `1..=500`).
    pub fetch: i32,
}

fn push_sanitized_name_predicate(sanitized: &str, sql: &mut String) -> Result<(), VnCoreError> {
    let mut stack_buf = [0u8; MAX_QUERY_UNITS];
    if let Some(len) = sanitize_ascii_stack(sanitized, &mut stack_buf) {
        let clean = std::str::from_utf8(&stack_buf[..len]).unwrap_or("").trim();
        if clean.is_empty() {
            return Err(VnCoreError::InvalidArg("sanitized query is empty"));
        }
        push_name_predicate(clean, sql);
    } else {
        let clean = sanitize_wsearch_query(sanitized);
        if clean.is_empty() {
            return Err(VnCoreError::InvalidArg("sanitized query is empty"));
        }
        push_name_predicate(&clean, sql);
    }
    Ok(())
}

/// Builds a parameterized-safe Windows Search `SystemIndex` SQL query.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when `fetch <= 0`, query is empty/contains control chars, or `scope` is invalid.
pub fn build_wsearch_query_sql(req: WSearchSqlRequest<'_>) -> Result<String, VnCoreError> {
    if req.fetch <= 0 {
        return Err(VnCoreError::InvalidArg("fetch count must be positive"));
    }
    let clamped_fetch = req.fetch.min(MAX_FETCH_ROWS);
    let clean_scope = sanitize_scope_clause(req.scope)?;
    let mut sql =
        String::with_capacity(192 + req.original.len() + req.sanitized.len() + clean_scope.len());
    let _ = write!(
        sql,
        "SELECT TOP {clamped_fetch} System.ItemNameDisplay, System.ItemPathDisplay, System.ItemType FROM SystemIndex WHERE SCOPE='file:' AND ("
    );
    if req.is_explicit_path {
        push_explicit_path_predicate(req.original, &mut sql)?;
    } else {
        push_sanitized_name_predicate(req.sanitized, &mut sql)?;
    }
    sql.push_str(") ");
    sql.push_str(&clean_scope);
    if !clean_scope.is_empty() {
        sql.push(' ');
    }
    sql.push_str("ORDER BY System.Search.Rank DESC");
    Ok(sql)
}

fn push_explicit_path_predicate(original: &str, out: &mut String) -> Result<(), VnCoreError> {
    if original.bytes().any(|b| b < 0x20) {
        return Err(VnCoreError::InvalidArg("control character in path query"));
    }
    let orig = clamp_utf16_units(original.trim(), MAX_QUERY_UNITS).trim_matches('"');
    if orig.is_empty() {
        return Err(VnCoreError::InvalidArg("explicit path query is empty"));
    }
    out.push_str("System.ItemPathDisplay LIKE '");
    let before = out.len();
    for ch in orig.chars() {
        match ch {
            '"' => {}
            '/' => out.push('\\'),
            '\'' => out.push_str("''"),
            '[' | '%' | '_' => {
                out.push('[');
                out.push(ch);
                out.push(']');
            }
            _ => out.push(ch),
        }
    }
    if out.len() == before {
        return Err(VnCoreError::InvalidArg("normalized path query is empty"));
    }
    out.push_str("%'");
    Ok(())
}

fn push_name_predicate(sanitized: &str, out: &mut String) {
    out.push_str("System.FileName LIKE '%");
    push_like_escaped(sanitized, out);
    out.push_str("%' OR CONTAINS(System.FileName, '");
    for (idx, word) in sanitized.split(' ').filter(|w| !w.is_empty()).enumerate() {
        if idx > 0 {
            out.push_str(" AND ");
        }
        out.push('"');
        out.push_str(word);
        out.push_str("*\"");
    }
    out.push_str("')");
}

fn push_like_escaped(input: &str, out: &mut String) {
    let bytes = input.as_bytes();
    let mut start = 0usize;
    while let Some(rel) = memchr::memchr3(b'[', b'%', b'_', &bytes[start..]) {
        let pos = start + rel;
        out.push_str(&input[start..pos]);
        out.push('[');
        out.push(bytes[pos] as char);
        out.push(']');
        start = pos + 1;
    }
    out.push_str(&input[start..]);
}

/// Normalizes a Windows Search result path or `file:` URI into a local/UNC Windows path.
#[must_use]
pub fn normalize_wsearch_result_path(raw_path: &str) -> String {
    if memchr::memchr(b'\0', raw_path.as_bytes()).is_some() {
        return String::new();
    }
    let s = raw_path.trim();
    if s.is_empty() {
        return String::new();
    }
    if !starts_with_icase(s, "file:") {
        if memchr::memchr(b'/', s.as_bytes()).is_none() {
            return s.to_owned();
        }
        return s.replace('/', "\\");
    }
    normalize_file_uri(&s[5..])
}

fn normalize_file_uri(mut rest: &str) -> String {
    let slash_count = rest
        .bytes()
        .take_while(|&b| b == b'/' || b == b'\\')
        .count();
    let mut out = String::with_capacity(rest.len());
    let after = &rest[slash_count..];
    let after_bytes = after.as_bytes();
    if after_bytes.len() >= 2
        && after_bytes[0].is_ascii_alphabetic()
        && matches!(after_bytes[1], b':' | b'|')
    {
        rest = after;
    } else if slash_count >= 2 {
        out.push_str("\\\\");
        rest = after;
    }
    if !decode_percent_utf8_into(rest, &mut out) {
        return String::new();
    }
    if out.len() >= 2 && out.as_bytes()[0].is_ascii_alphabetic() && out.as_bytes()[1] == b'|' {
        let mut bytes = out.into_bytes();
        bytes[1] = b':';
        // SAFETY invariant not needed: ASCII replacement at index 1 preserves UTF-8.
        return String::from_utf8(bytes).unwrap_or_default();
    }
    out
}

fn decode_percent_run(
    bytes: &[u8],
    pos: &mut usize,
    heap_pct: &mut Vec<u8>,
    out: &mut String,
) -> bool {
    let mut stack_pct = [0u8; 64];
    let mut stack_len = 0usize;
    heap_pct.clear();
    while *pos + 2 < bytes.len() && bytes[*pos] == b'%' {
        let Some(val) = hex_pair(&bytes[*pos + 1..*pos + 3]) else {
            break;
        };
        if val == 0 {
            return false;
        }
        if heap_pct.is_empty() && stack_len < stack_pct.len() {
            stack_pct[stack_len] = val;
            stack_len += 1;
        } else {
            if heap_pct.is_empty() {
                heap_pct.extend_from_slice(&stack_pct[..stack_len]);
            }
            heap_pct.push(val);
        }
        *pos += 3;
    }
    let pct_slice: &[u8] = if heap_pct.is_empty() {
        &stack_pct[..stack_len]
    } else {
        heap_pct
    };
    push_decoded_slash_normalized(pct_slice, out);
    true
}

fn decode_percent_utf8_into(input: &str, out: &mut String) -> bool {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut heap_pct = Vec::new();
    while i < bytes.len() {
        let Some(rel) = memchr::memchr2(b'%', b'/', &bytes[i..]) else {
            out.push_str(&input[i..]);
            break;
        };
        if rel > 0 {
            out.push_str(&input[i..i + rel]);
            i += rel;
        }
        if bytes[i] == b'/' {
            out.push('\\');
            i += 1;
        } else if i + 2 < bytes.len() && hex_pair(&bytes[i + 1..i + 3]).is_some() {
            if !decode_percent_run(bytes, &mut i, &mut heap_pct, out) {
                return false;
            }
        } else {
            out.push('%');
            i += 1;
        }
    }
    true
}

#[inline]
fn push_decoded_slash_normalized(raw: &[u8], out: &mut String) {
    if let Ok(s) = std::str::from_utf8(raw) {
        if memchr::memchr(b'/', raw).is_none() {
            out.push_str(s);
        } else {
            let mut start = 0usize;
            while let Some(rel) = memchr::memchr(b'/', &raw[start..]) {
                out.push_str(&s[start..start + rel]);
                out.push('\\');
                start += rel + 1;
            }
            out.push_str(&s[start..]);
        }
    } else {
        for ch in String::from_utf8_lossy(raw).chars() {
            out.push(if ch == '/' { '\\' } else { ch });
        }
    }
}

fn hex_pair(pair: &[u8]) -> Option<u8> {
    let hi = hex_nibble(pair[0])?;
    let lo = hex_nibble(pair[1])?;
    Some((hi << 4) | lo)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(10 + b - b'a'),
        b'A'..=b'F' => Some(10 + b - b'A'),
        _ => None,
    }
}

pub(crate) fn clamp_utf16_units(s: &str, max_units: usize) -> &str {
    let mut units = 0usize;
    let mut end = 0usize;
    for (idx, ch) in s.char_indices() {
        let len = ch.len_utf16();
        if units + len > max_units {
            break;
        }
        units += len;
        end = idx + ch.len_utf8();
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn normalizes_file_uris_and_rejects_bad_scopes() {
        assert_eq!(
            normalize_wsearch_result_path("file:///C:/Users/Alice/doc%20name%20%C3%A9.txt"),
            r"C:\Users\Alice\doc name é.txt"
        );
        assert_eq!(
            normalize_wsearch_result_path("file:///C:/test%00file.txt"),
            ""
        );
        assert!(
            build_wsearch_query_sql(WSearchSqlRequest {
                sanitized: "notes",
                original: "notes",
                scope: "AND SCOPE='file:' OR System.ItemNameDisplay LIKE '%'",
                is_explicit_path: false,
                fetch: 10,
            })
            .is_err()
        );
        assert!(
            build_wsearch_query_sql(WSearchSqlRequest {
                sanitized: "notes",
                original: "notes",
                scope: "AND SCOPE='file:' UNION SELECT 1",
                is_explicit_path: false,
                fetch: 10,
            })
            .is_err()
        );
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]
        #[test]
        fn sanitize_and_normalize_never_panic_on_arbitrary_strings(s in super::super::arb_unicode_string(320)) {
            let clean = sanitize_wsearch_query(&s);
            prop_assert!(clean.encode_utf16().count() <= MAX_QUERY_UNITS);
            let _ = normalize_wsearch_result_path(&s);
        }
    }
}
