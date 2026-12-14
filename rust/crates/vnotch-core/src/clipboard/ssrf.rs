//! SSRF public-IP filter, Windows device/local path checks, and drop payload extraction.

use std::net::Ipv6Addr;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use crate::error::VnCoreError;
use crate::security::paths::{is_fully_qualified_windows_path, local_path_is_unc};

use super::classifier::is_regex_word_char;

/// Returns `true` if `tag` is a recognized Windows cloud-placeholder reparse tag.
#[must_use]
pub const fn is_cloud_placeholder_tag(tag: u32) -> bool {
    (tag & 0xFFFF_0FFF) == 0x9000_001A || tag == 0x8000_0021 || tag == 0x8000_0015
}

/// Evaluates raw 4-byte IPv4 or 16-byte IPv6 / IPv4-mapped IPv6 address bytes.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `addr.len()` is neither 4 nor 16.
pub fn is_public_ip_bytes(addr: &[u8]) -> Result<bool, VnCoreError> {
    match addr.len() {
        4 => Ok(is_public_ipv4([addr[0], addr[1], addr[2], addr[3]])),
        16 => {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(addr);
            Ok(is_public_ipv6(Ipv6Addr::from(octets)))
        }
        _ => Err(VnCoreError::InvalidArg("IP address must be 4 or 16 bytes")),
    }
}

const fn is_public_ipv6(v6: Ipv6Addr) -> bool {
    let b = v6.octets();
    // Unwrap IPv4-mapped IPv6 (::ffff:a.b.c.d)
    if b[0] == 0
        && b[1] == 0
        && b[2] == 0
        && b[3] == 0
        && b[4] == 0
        && b[5] == 0
        && b[6] == 0
        && b[7] == 0
        && b[8] == 0
        && b[9] == 0
        && b[10] == 0xFF
        && b[11] == 0xFF
    {
        return is_public_ipv4([b[12], b[13], b[14], b[15]]);
    }
    (b[0] & 0xE0) == 0x20
        && !(b[0] == 0x20 && b[1] == 0x02)
        && !(b[0] == 0x20 && b[1] == 0x01 && b[2] == 0 && b[3] == 0)
        && !(b[0] == 0x20 && b[1] == 0x01 && b[2] == 0 && b[3] == 0x02 && b[4] == 0 && b[5] == 0)
        && !(b[0] == 0x20 && b[1] == 0x01 && b[2] == 0 && (b[3] & 0xF0) == 0x10)
        && !(b[0] == 0x20 && b[1] == 0x01 && b[2] == 0 && (b[3] & 0xF0) == 0x20)
        && !(b[0] == 0x20 && b[1] == 0x01 && b[2] == 0x0D && b[3] == 0xB8)
}

const fn is_public_ipv4(b: [u8; 4]) -> bool {
    b[0] != 0
        && b[0] != 10
        && b[0] != 127
        && b[0] < 224
        && !(b[0] == 100 && b[1] >= 64 && b[1] <= 127)
        && !(b[0] == 169 && b[1] == 254)
        && !(b[0] == 172 && b[1] >= 16 && b[1] <= 31)
        && !(b[0] == 192
            && (b[1] == 168
                || (b[1] == 0 && (b[2] == 0 || b[2] == 2))
                || (b[1] == 88 && b[2] == 99)))
        && !(b[0] == 198 && (b[1] == 18 || b[1] == 19))
        && !(b[0] == 198 && b[1] == 51 && b[2] == 100)
        && !(b[0] == 203 && b[1] == 0 && b[2] == 113)
}

/// Returns `true` if `path` targets a Win32/NT device namespace or reserved DOS device name.
#[must_use]
pub fn is_blocked_device_path(path: &str) -> bool {
    let raw = path.trim();
    if raw.is_empty() {
        return false;
    }
    if has_device_namespace_prefix(raw) {
        return true;
    }
    let bytes = raw.as_bytes();
    let mut start = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        2
    } else {
        0
    };
    while start < raw.len() {
        while start < raw.len() && is_sep_byte(bytes[start]) {
            start += 1;
        }
        if start >= raw.len() {
            break;
        }
        let mut end = start;
        while end < raw.len() && !is_sep_byte(bytes[end]) {
            end += 1;
        }
        if is_reserved_dos_segment(&raw[start..end]) {
            return true;
        }
        start = end;
    }
    false
}

/// Returns `true` if `path` is a fully-qualified non-UNC, non-device local filesystem path.
#[must_use]
pub fn is_local_import_path(path: &str) -> bool {
    let trimmed = path.trim();
    !trimmed.is_empty()
        && !path.contains('\0')
        && is_fully_qualified_windows_path(trimmed)
        && !local_path_is_unc(trimmed)
        && !is_blocked_device_path(trimmed)
}

fn has_device_namespace_prefix(raw: &str) -> bool {
    let b = raw.as_bytes();
    if b.len() >= 4 && is_sep_byte(b[0]) {
        if is_sep_byte(b[1]) && matches!(b[2], b'.' | b'?') && is_sep_byte(b[3]) {
            return true;
        }
        if b[1] == b'?' && b[2] == b'?' && is_sep_byte(b[3]) {
            return true;
        }
    }
    false
}

fn is_reserved_dos_segment(raw_seg: &str) -> bool {
    let mut seg = raw_seg.split(':').next().unwrap_or("");
    seg = seg.trim_end_matches([' ', '.']);
    if let Some((stem, _)) = seg.split_once('.') {
        seg = stem;
    }
    seg = seg.trim_end_matches(' ');
    if is_named_dos_device(seg) {
        return true;
    }
    is_com_or_lpt_port(seg)
}

fn is_named_dos_device(seg: &str) -> bool {
    seg.eq_ignore_ascii_case("CON")
        || seg.eq_ignore_ascii_case("PRN")
        || seg.eq_ignore_ascii_case("AUX")
        || seg.eq_ignore_ascii_case("NUL")
        || seg.eq_ignore_ascii_case("CONIN$")
        || seg.eq_ignore_ascii_case("CONOUT$")
}

fn is_com_or_lpt_port(seg: &str) -> bool {
    let mut chars = seg.chars();
    let (Some(c0), Some(c1), Some(c2), Some(d), None) = (
        chars.next(),
        chars.next(),
        chars.next(),
        chars.next(),
        chars.next(),
    ) else {
        return false;
    };
    let is_com = c0.eq_ignore_ascii_case(&'C')
        && c1.eq_ignore_ascii_case(&'O')
        && c2.eq_ignore_ascii_case(&'M');
    let is_lpt = c0.eq_ignore_ascii_case(&'L')
        && c1.eq_ignore_ascii_case(&'P')
        && c2.eq_ignore_ascii_case(&'T');
    (is_com || is_lpt) && matches!(d, '1'..='9' | '\u{00B9}' | '\u{00B2}' | '\u{00B3}')
}

const fn is_sep_byte(b: u8) -> bool {
    b == b'\\' || b == b'/'
}

/// Extracts the URL part of an `image/<mime>:<name>:<url>` `DownloadURL` payload.
#[must_use]
pub fn extract_download_url_image(download: &str) -> Option<&str> {
    let db = download.as_bytes();
    if db.len() < 6 || !db[..6].eq_ignore_ascii_case(b"image/") {
        return None;
    }
    let first = download.find(':')?;
    let second = download[first + 1..].find(':')?;
    Some(&download[first + 1 + second + 1..])
}

/// Validates a `data:image/...;base64,...` URI against `max_image_bytes` and returns the comma index.
#[must_use]
pub fn validate_data_uri_image(value: &str, max_image_bytes: i32) -> Option<usize> {
    if max_image_bytes < 0 {
        return None;
    }
    let comma = value.find(',')?;
    let header = &value[..comma];
    let hb = header.as_bytes();
    if hb.len() < "data:image/;base64".len()
        || !hb[..11].eq_ignore_ascii_case(b"data:image/")
        || !hb[hb.len() - 7..].eq_ignore_ascii_case(b";base64")
    {
        return None;
    }
    let max_b64_len = (i64::from(max_image_bytes) * 4) / 3 + 4;
    let actual_b64_len = i64::try_from(value.len().saturating_sub(comma)).ok()?;
    (actual_b64_len <= max_b64_len).then_some(comma)
}

/// Validates and decodes a `data:image/...;base64,...` URI within `max_image_bytes`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if the URI is invalid or exceeds `max_image_bytes`.
pub fn decode_data_uri_image(value: &str, max_image_bytes: i32) -> Result<Vec<u8>, VnCoreError> {
    let comma = validate_data_uri_image(value, max_image_bytes)
        .ok_or(VnCoreError::InvalidArg("unsupported or oversized data URI"))?;
    let decoded = BASE64_STANDARD
        .decode(&value[comma + 1..])
        .map_err(|_| VnCoreError::InvalidArg("invalid base64 image data"))?;
    if decoded.len() > usize::try_from(max_image_bytes).unwrap_or(0) {
        return Err(VnCoreError::LimitExceeded("data URI image exceeds limit"));
    }
    Ok(decoded)
}

/// Extracts byte `(offset, len)` of the first `<img ... src=...>` attribute value.
#[must_use]
pub fn extract_html_img_src(html: &str) -> Option<(usize, usize)> {
    let bytes = html.as_bytes();
    let mut i = 0usize;
    while i + 4 < bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1..i + 4].eq_ignore_ascii_case(b"img")
            && html[i + 4..]
                .chars()
                .next()
                .is_some_and(|c| !is_regex_word_char(c))
            && let Some(found) = scan_img_src_attr(html, i + 4)
        {
            return Some(found);
        }
        i += html[i..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn scan_img_src_attr(html: &str, start: usize) -> Option<(usize, usize)> {
    let bytes = html.as_bytes();
    let mut k = start;
    while k < bytes.len() && bytes[k] != b'>' {
        if k + 3 <= bytes.len()
            && html[..k]
                .chars()
                .next_back()
                .is_some_and(|c| !is_regex_word_char(c))
            && bytes[k..k + 3].eq_ignore_ascii_case(b"src")
            && html
                .get(k + 3..)
                .and_then(|s| s.chars().next())
                .is_none_or(|c| !is_regex_word_char(c))
        {
            let mut p = skip_ws(html, k + 3);
            if html.as_bytes().get(p) == Some(&b'=') {
                p = skip_ws(html, p + 1);
                if let Some(span) = read_attr_value(html, p) {
                    return Some(span);
                }
            }
        }
        k += html[k..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

fn read_attr_value(html: &str, p: usize) -> Option<(usize, usize)> {
    let first = html[p..].chars().next()?;
    if matches!(first, '"' | '\'') {
        let val_start = p + 1;
        let rel_end = html[val_start..].find(first)?;
        return (rel_end > 0).then_some((val_start, rel_end));
    }
    let val_start = p;
    let rel_end = html[val_start..]
        .find(|c: char| c.is_whitespace() || c == '>')
        .unwrap_or(html.len() - val_start);
    (rel_end > 0).then_some((val_start, rel_end))
}

/// Extracts byte `(offset, len)` of a `SourceURL:` `CF_HTML` header line.
#[must_use]
pub fn extract_source_url(html: &str) -> Option<(usize, usize)> {
    const PREFIX: &str = "SourceURL:";
    let mut line_start = 0usize;
    while line_start < html.len() {
        let line_rem = &html[line_start..];
        let lb = line_rem.as_bytes();
        if lb.len() > PREFIX.len() && lb[..PREFIX.len()].eq_ignore_ascii_case(PREFIX.as_bytes()) {
            let val_start = line_start + PREFIX.len();
            let val_len = html[val_start..]
                .find(['\r', '\n'])
                .unwrap_or(html.len() - val_start);
            if val_len > 0 {
                return Some((val_start, val_len));
            }
        }
        let Some(nl) = line_rem.find('\n') else {
            break;
        };
        line_start += nl + 1;
    }
    None
}

/// Strips HTML tags from the `<!--StartFragment-->`..`<!--EndFragment-->` slice.
#[must_use]
pub fn strip_html_fragment_tags(html: &str) -> String {
    const START_MARKER: &str = "<!--StartFragment-->";
    const END_MARKER: &str = "<!--EndFragment-->";
    let fragment = if let Some(s) = html.find(START_MARKER)
        && let Some(e) = html[s..].find(END_MARKER)
    {
        &html[s + START_MARKER.len()..s + e]
    } else {
        html
    };
    let mut out = String::with_capacity(fragment.len());
    let mut pos = 0usize;
    while pos < fragment.len() {
        let rem = &fragment[pos..];
        if rem.starts_with('<')
            && let Some(close) = rem[1..].find('>')
            && close > 0
        {
            out.push(' ');
            pos += close + 2;
            continue;
        }
        let ch = rem.chars().next().unwrap_or('\0');
        out.push(ch);
        pos += ch.len_utf8();
    }
    out
}

/// Basic HTML entity decoding matching `WebUtility.HtmlDecode` for drop `img src` / fragment text.
#[must_use]
pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp..];
        let scan_end = after.len().min(16);
        if let Some(semi) = after.as_bytes()[..scan_end].iter().position(|&b| b == b';')
            && let Some(decoded) = decode_single_entity(&after[1..semi])
        {
            out.push(decoded);
            rest = &after[semi + 1..];
            continue;
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

fn decode_single_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" | "#39" => Some('\''),
        "nbsp" => Some('\u{00A0}'),
        _ => {
            let num = entity.strip_prefix('#')?;
            let code = if let Some(hex) = num.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                num.parse::<u32>().ok()?
            };
            char::from_u32(code)
        }
    }
}

fn skip_ws(s: &str, mut pos: usize) -> usize {
    while let Some(ch) = s[pos..].chars().next() {
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_and_device_paths_and_drop_parsers() {
        assert!(is_public_ip_bytes(&[8, 8, 8, 8]).unwrap());
        assert!(!is_public_ip_bytes(&[127, 0, 0, 1]).unwrap());
        assert!(!is_public_ip_bytes(&[169, 254, 169, 254]).unwrap());
        assert!(!is_public_ip_bytes(&[192, 0, 0, 1]).unwrap());
        assert!(is_public_ip_bytes(&[192, 0, 78, 24]).unwrap());
        assert!(!is_public_ip_bytes(&[198, 19, 0, 1]).unwrap());
        assert!(!is_public_ip_bytes(&[198, 51, 100, 1]).unwrap());
        assert!(is_public_ip_bytes(&[198, 51, 101, 1]).unwrap());
        assert!(!is_public_ip_bytes(&[203, 0, 113, 1]).unwrap());
        assert!(is_public_ip_bytes(&[203, 0, 114, 1]).unwrap());
        assert!(
            is_public_ip_bytes(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 8, 8, 8, 8]).unwrap()
        );
        assert!(
            !is_public_ip_bytes(&[0x20, 0x01, 0x0D, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])
                .unwrap()
        );
        assert!(is_public_ip_bytes(&[0; 3]).is_err());
        assert!(is_public_ip_bytes(&[192, 0, 78, 24]).unwrap());
        assert!(!is_public_ip_bytes(&[192, 0, 2, 1]).unwrap());
    }

    #[test]
    fn device_paths_and_drop_parsers() {
        assert!(is_blocked_device_path(r"\\.\PhysicalDrive0"));
        assert!(is_blocked_device_path(r"C:\temp\LPT9:stream"));
        assert!(!is_blocked_device_path(r"C:\temp\com10.txt"));
        assert!(!is_local_import_path(r"relative\file.txt"));
        assert!(!is_local_import_path(r"C:relative\file.txt"));
        assert!(!is_local_import_path(r"\rooted\file.txt"));
        assert!(is_local_import_path(r"C:\local\file.txt"));
        assert!(!is_local_import_path(r"\\server\share\file.txt"));

        assert_eq!(
            extract_download_url_image("image/png:photo.png:https://example.com/photo.png"),
            Some("https://example.com/photo.png")
        );
        assert_eq!(
            strip_html_fragment_tags(
                "<html><!--StartFragment--><b>Hello</b><i>World</i><!--EndFragment--></html>"
            ),
            " Hello  World "
        );
        assert!(!local_path_is_unc(r"C:\Việt\a.png"));
        assert!(local_path_is_unc(r" \\attacker\share\x"));
        assert_eq!(decode_html_entities("&éééééééé"), "&éééééééé");
    }

    #[test]
    fn rejects_deprecated_6to4_bmwg_and_orchid_ips() {
        assert!(!is_public_ip_bytes(&[192, 88, 99, 1]).unwrap());
        assert!(is_public_ip_bytes(&[192, 88, 100, 1]).unwrap());
        assert!(
            !is_public_ip_bytes(&[
                0x20, 0x02, 0x7F, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1
            ])
            .unwrap()
        );
        assert!(
            !is_public_ip_bytes(&[
                0x20, 0x01, 0x00, 0x02, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1
            ])
            .unwrap()
        );
        assert!(
            is_public_ip_bytes(&[
                0x20, 0x01, 0x00, 0x02, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1
            ])
            .unwrap()
        );
        assert!(
            !is_public_ip_bytes(&[0x20, 0x01, 0x00, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])
                .unwrap()
        );
        assert!(
            !is_public_ip_bytes(&[0x20, 0x01, 0x00, 0x2F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])
                .unwrap()
        );
        assert!(
            is_public_ip_bytes(&[0x20, 0x01, 0x00, 0x30, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])
                .unwrap()
        );
    }
}
