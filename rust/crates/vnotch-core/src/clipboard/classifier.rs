//! Offline clipboard content classification, color parsing, traits, and auto-grouping.

use std::f64::consts::PI;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;

use super::model::{ClipboardCapture, ClipboardKind};

/// Ordered canonical group names matching `ClipboardClassifier.GroupNames`.
pub const GROUP_NAMES: [&str; 6] = [
    "Work",
    "Ideas",
    "Email",
    "Shopping",
    "Receipts",
    "Important",
];

const IMAGE_EXTS: [&str; 9] = [
    ".png", ".jpg", ".jpeg", ".bmp", ".gif", ".tif", ".tiff", ".webp", ".ico",
];

const WORK_STRONG: [&str; 7] = [
    "project",
    "meeting",
    "deadline",
    "pull request",
    "dự án",
    "công việc",
    "cuộc họp",
];
const WORK_CTX: [&str; 3] = ["agenda", "task", "commit"];

const IDEAS_STRONG: [&str; 6] = [
    "idea",
    "brainstorm",
    "inspiration",
    "sketch",
    "ý tưởng",
    "cảm hứng",
];
const IDEAS_CTX: [&str; 2] = ["concept", "palette"];

const EMAIL_STRONG: [&str; 3] = ["subject:", "mailto:", "kính gửi"];
const EMAIL_CTX: [&str; 5] = ["from:", "to:", "dear ", "regards", "trân trọng"];

const SHOP_STRONG: [&str; 7] = [
    "shopping",
    "add to cart",
    "amazon.",
    "shopee.",
    "lazada.",
    "mua hàng",
    "giỏ hàng",
];
const SHOP_CTX: [&str; 2] = ["checkout", "product"];

const RECEIPT_STRONG: [&str; 5] = ["receipt", "invoice", "total paid", "hóa đơn", "hoá đơn"];
const RECEIPT_CTX: [&str; 3] = ["subtotal", "order total", "thanh toán"];

const IMP_STRONG: [&str; 6] = [
    "important",
    "urgent",
    "critical",
    "asap",
    "quan trọng",
    "khẩn cấp",
];

const DECL_KEYWORDS: [&str; 12] = [
    "decimal", "double", "string", "const", "float", "long", "bool", "char", "byte", "let", "var",
    "int",
];

const HTML_TAGS: [&str; 5] = ["script", "style", "html", "body", "div"];

/// Returns `true` if `path` ends with a supported clipboard image file extension.
#[must_use]
pub fn is_image_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let mut dot = None;
    for (idx, &b) in bytes.iter().enumerate().rev() {
        if b == b'.' {
            dot = Some(idx);
            break;
        }
        if matches!(b, b'\\' | b'/' | b':') {
            break;
        }
    }
    let Some(dot_idx) = dot else {
        return false;
    };
    if dot_idx + 1 >= path.len() {
        return false;
    }
    let ext = &path[dot_idx..];
    IMAGE_EXTS.iter().any(|ie| ext.eq_ignore_ascii_case(ie))
}

/// Detects the primary [`ClipboardKind`] for a capture, matching `ClipboardClassifier.Detect`.
#[must_use]
pub fn detect_kind(capture: &ClipboardCapture) -> ClipboardKind {
    if !capture.file_paths.is_empty() {
        return if capture.file_paths.iter().all(|p| is_image_path(p)) {
            ClipboardKind::Image
        } else {
            ClipboardKind::File
        };
    }
    if capture.image_png.is_some() {
        return ClipboardKind::Image;
    }
    let text = capture.text.trim();
    if try_parse_color(text).is_some() {
        return ClipboardKind::Color;
    }
    if is_http_or_mailto_link(text) {
        return ClipboardKind::Link;
    }
    if try_extract_hex_color(text).is_some() {
        return ClipboardKind::Color;
    }
    if looks_like_code(bounded_text_prefix(text)) {
        return ClipboardKind::Code;
    }
    ClipboardKind::Text
}

const MAX_CLASSIFY_SCAN_BYTES: usize = 65_536;

fn bounded_text_prefix(text: &str) -> &str {
    if text.len() <= MAX_CLASSIFY_SCAN_BYTES {
        text
    } else {
        &text[..text.floor_char_boundary(MAX_CLASSIFY_SCAN_BYTES)]
    }
}

fn is_http_or_mailto_link(trimmed: &str) -> bool {
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some(rest) = strip_ascii_prefix_icase(trimmed, "https://")
        .or_else(|| strip_ascii_prefix_icase(trimmed, "http://"))
    {
        return !rest.is_empty() && !rest.starts_with(['/', '?']);
    }
    if let Some(rest) = strip_ascii_prefix_icase(trimmed, "mailto:") {
        return !rest.is_empty();
    }
    false
}

fn strip_ascii_prefix_icase<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.as_bytes().get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix.as_bytes())
        .then(|| &s[prefix.len()..])
}

/// Parses `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`, `rgb(...)`/`rgba(...)`, or `hsl(...)`/`hsla(...)` to ARGB `u32`.
#[must_use]
pub fn try_parse_color(value: &str) -> Option<u32> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(hex) = text.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    parse_functional_color(text)
}

fn parse_hex_color(hex: &str) -> Option<u32> {
    let len = hex.len();
    if !matches!(len, 3 | 4 | 6 | 8) {
        return None;
    }
    let mut color: u32 = 0;
    for b in hex.bytes() {
        let d = hex_digit_val(b)?;
        if len <= 4 {
            color = (color << 8) | ((d << 4) | d);
        } else {
            color = (color << 4) | d;
        }
    }
    let expanded_len = if len <= 4 { len * 2 } else { len };
    if expanded_len == 6 {
        Some(0xFF00_0000 | color)
    } else {
        Some((color >> 8) | ((color & 0xFF) << 24))
    }
}

fn parse_functional_color(text: &str) -> Option<u32> {
    let inner = text.strip_suffix(')')?;
    let (is_rgb, args_str) = if let Some(rest) =
        strip_ascii_prefix_icase(inner, "rgb(").or_else(|| strip_ascii_prefix_icase(inner, "rgba("))
    {
        (true, rest)
    } else {
        let rest = strip_ascii_prefix_icase(inner, "hsl(")
            .or_else(|| strip_ascii_prefix_icase(inner, "hsla("))?;
        (false, rest)
    };

    let (parts, count) = split_color_args(args_str)?;
    let rgb = if is_rgb {
        [
            parse_rgb_channel(parts[0])?,
            parse_rgb_channel(parts[1])?,
            parse_rgb_channel(parts[2])?,
        ]
    } else {
        hsl_to_rgb(parts[0], parts[1], parts[2])?
    };

    let alpha = if count == 4 {
        parse_alpha(parts[3])?
    } else {
        1.0
    };
    let a = round_to_u8(alpha * 255.0);
    Some(
        (u32::from(a) << 24)
            | (u32::from(rgb[0]) << 16)
            | (u32::from(rgb[1]) << 8)
            | u32::from(rgb[2]),
    )
}

fn split_color_args(inner: &str) -> Option<([&str; 4], usize)> {
    let mut has_comma = false;
    let mut slash_pos = None;
    for (idx, b) in inner.bytes().enumerate() {
        if b == b',' {
            has_comma = true;
        } else if b == b'/' {
            if slash_pos.is_some() {
                return None;
            }
            slash_pos = Some(idx);
        }
    }
    if has_comma {
        if slash_pos.is_some() {
            return None;
        }
        return split_comma_args(inner);
    }
    split_space_args(inner, slash_pos)
}

fn split_comma_args(inner: &str) -> Option<([&str; 4], usize)> {
    let mut parts = [""; 4];
    let mut count = 0usize;
    for raw in inner.split(',') {
        if count >= 4 {
            return None;
        }
        let p = raw.trim();
        if p.is_empty() || p.chars().any(char::is_whitespace) {
            return None;
        }
        parts[count] = p;
        count += 1;
    }
    if matches!(count, 3 | 4) {
        Some((parts, count))
    } else {
        None
    }
}

fn split_space_args(inner: &str, slash_pos: Option<usize>) -> Option<([&str; 4], usize)> {
    let channels = match slash_pos {
        Some(pos) => inner[..pos].trim(),
        None => inner.trim(),
    };
    let mut parts = [""; 4];
    let mut count = 0usize;
    for tok in channels.split_whitespace() {
        if count >= 3 {
            return None;
        }
        parts[count] = tok;
        count += 1;
    }
    if count != 3 {
        return None;
    }
    if let Some(pos) = slash_pos {
        let alpha = inner[pos + 1..].trim();
        if alpha.is_empty() || alpha.chars().any(char::is_whitespace) {
            return None;
        }
        parts[count] = alpha;
        count += 1;
    }
    Some((parts, count))
}

fn parse_unsigned_number(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let mut seen_dot = false;
    let mut seen_digit = false;
    let mut int_part = 0.0_f64;
    let mut frac_part = 0.0_f64;
    let mut frac_div = 1.0_f64;
    for b in s.bytes() {
        if b == b'.' {
            if seen_dot {
                return None;
            }
            seen_dot = true;
        } else if b.is_ascii_digit() {
            seen_digit = true;
            let digit = f64::from(b - b'0');
            if seen_dot {
                frac_div *= 10.0;
                frac_part += digit / frac_div;
            } else {
                int_part = int_part * 10.0 + digit;
            }
        } else {
            return None;
        }
    }
    seen_digit.then_some(int_part + frac_part)
}

fn parse_percentage(s: &str) -> Option<f64> {
    let num = s.strip_suffix('%')?;
    let val = parse_unsigned_number(num)?;
    (0.0..=100.0).contains(&val).then_some(val)
}

fn parse_alpha(s: &str) -> Option<f64> {
    if s.ends_with('%') {
        return parse_percentage(s).map(|pct| pct / 100.0);
    }
    let val = parse_unsigned_number(s)?;
    (0.0..=1.0).contains(&val).then_some(val)
}

fn parse_rgb_channel(s: &str) -> Option<u8> {
    if s.ends_with('%') {
        let pct = parse_percentage(s)?;
        return Some(round_to_u8(pct * 255.0 / 100.0));
    }
    let val = parse_unsigned_number(s)?;
    (0.0..=255.0).contains(&val).then(|| round_to_u8(val))
}

fn parse_hue_degrees(s: &str) -> Option<f64> {
    let (num_part, max_val, scale) = if let Some(n) = strip_ascii_suffix_icase(s, "grad") {
        (n, 400.0, 0.9)
    } else if let Some(n) = strip_ascii_suffix_icase(s, "turn") {
        (n, 1.0, 360.0)
    } else if let Some(n) = strip_ascii_suffix_icase(s, "deg") {
        (n, 360.0, 1.0)
    } else if let Some(n) = strip_ascii_suffix_icase(s, "rad") {
        (n, 2.0 * PI, 180.0 / PI)
    } else {
        (s, 360.0, 1.0)
    };
    let val = parse_unsigned_number(num_part)?;
    (0.0..=max_val).contains(&val).then_some(val * scale)
}

fn strip_ascii_suffix_icase<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let sb = s.as_bytes();
    let suf = suffix.as_bytes();
    if sb.len() >= suf.len() && sb[sb.len() - suf.len()..].eq_ignore_ascii_case(suf) {
        s.get(..sb.len() - suf.len())
    } else {
        None
    }
}

fn hsl_to_rgb(h_str: &str, s_str: &str, l_str: &str) -> Option<[u8; 3]> {
    let deg = parse_hue_degrees(h_str)?;
    let sat = parse_percentage(s_str)? / 100.0;
    let lit = parse_percentage(l_str)? / 100.0;
    let hue = deg.rem_euclid(360.0);
    let chroma = (1.0 - (2.0 * lit - 1.0).abs()) * sat;
    let h_prime = hue / 60.0;
    let second = chroma * (1.0 - ((h_prime % 2.0) - 1.0).abs());
    let (r1, g1, b1) = if h_prime < 1.0 {
        (chroma, second, 0.0)
    } else if h_prime < 2.0 {
        (second, chroma, 0.0)
    } else if h_prime < 3.0 {
        (0.0, chroma, second)
    } else if h_prime < 4.0 {
        (0.0, second, chroma)
    } else if h_prime < 5.0 {
        (second, 0.0, chroma)
    } else {
        (chroma, 0.0, second)
    };
    let match_l = lit - chroma * 0.5;
    Some([
        round_to_u8((r1 + match_l) * 255.0),
        round_to_u8((g1 + match_l) * 255.0),
        round_to_u8((b1 + match_l) * 255.0),
    ])
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "Inputs are validated within [0.0, 255.0] before rounding"
)]
fn round_to_u8(val: f64) -> u8 {
    val.round_ties_even().clamp(0.0, 255.0) as u8
}

const fn hex_digit_val(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u32),
        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
        _ => None,
    }
}

fn is_word_or_hash(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '#'
}

/// Extracts a single uppercase `#HEX` token if exactly one standalone hex color appears in `text`.
#[must_use]
pub fn try_extract_hex_color(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut found: Option<&str> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(rel) = memchr::memchr(b'#', &bytes[i..]) else {
            break;
        };
        i += rel;
        if i > 0
            && let Some(prev) = text[..i].chars().next_back()
            && is_word_or_hash(prev)
        {
            i += 1;
            continue;
        }
        let hex_len = bytes[i + 1..]
            .iter()
            .take_while(|b| b.is_ascii_hexdigit())
            .count();
        if let Some(matched) = pick_hex_match_len(text, i, hex_len) {
            if found.is_some() {
                return None;
            }
            found = Some(&text[i..=i + matched]);
            i += 1 + matched;
            continue;
        }
        i += 1;
    }
    found.map(str::to_ascii_uppercase)
}

fn pick_hex_match_len(text: &str, hash_idx: usize, hex_len: usize) -> Option<usize> {
    for vl in [8usize, 6, 4, 3] {
        if hex_len >= vl {
            let end = hash_idx + 1 + vl;
            if end == text.len()
                || text[end..]
                    .chars()
                    .next()
                    .is_some_and(|ch| !is_word_or_hash(ch))
            {
                return Some(vl);
            }
        }
    }
    None
}

#[derive(Clone, Copy)]
struct GroupPatternMeta {
    group_idx: u8,
    ctx_bit: u8,
    is_strong: bool,
    ends_alnum: bool,
}

struct GroupMatchers {
    ascii_ac: Option<AhoCorasick>,
    ascii_meta: Vec<GroupPatternMeta>,
    all_ac: Option<AhoCorasick>,
    all_meta: Vec<GroupPatternMeta>,
}

#[derive(Default)]
struct GroupPatternLists {
    ascii_pats: Vec<&'static str>,
    ascii_meta: Vec<GroupPatternMeta>,
    all_pats: Vec<&'static str>,
    all_meta: Vec<GroupPatternMeta>,
}

impl GroupPatternLists {
    fn push(&mut self, pat: &'static str, meta: GroupPatternMeta) {
        self.all_pats.push(pat);
        self.all_meta.push(meta);
        if pat.is_ascii() {
            self.ascii_pats.push(pat);
            self.ascii_meta.push(meta);
        }
    }

    fn append_group(&mut self, group_idx: u8, strong: &[&'static str], ctx: &[&'static str]) {
        for &pat in strong {
            let ends_alnum = pat.chars().next_back().is_some_and(char::is_alphanumeric);
            self.push(
                pat,
                GroupPatternMeta {
                    group_idx,
                    ctx_bit: 0,
                    is_strong: true,
                    ends_alnum,
                },
            );
        }
        for (c_idx, &pat) in ctx.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation, reason = "c_idx < 8")]
            let ctx_bit = 1u8 << (c_idx as u8);
            let ends_alnum = pat.chars().next_back().is_some_and(char::is_alphanumeric);
            self.push(
                pat,
                GroupPatternMeta {
                    group_idx,
                    ctx_bit,
                    is_strong: false,
                    ends_alnum,
                },
            );
        }
    }
}

fn group_matchers() -> &'static GroupMatchers {
    static MATCHERS: OnceLock<GroupMatchers> = OnceLock::new();
    MATCHERS.get_or_init(|| {
        let rules: [(&[&str], &[&str]); 6] = [
            (&WORK_STRONG, &WORK_CTX),
            (&IDEAS_STRONG, &IDEAS_CTX),
            (&EMAIL_STRONG, &EMAIL_CTX),
            (&SHOP_STRONG, &SHOP_CTX),
            (&RECEIPT_STRONG, &RECEIPT_CTX),
            (&IMP_STRONG, &[]),
        ];
        let mut lists = GroupPatternLists::default();
        for (group_idx, &(strong, ctx)) in rules.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation, reason = "group_idx < 6")]
            lists.append_group(group_idx as u8, strong, ctx);
        }
        GroupMatchers {
            ascii_ac: AhoCorasick::builder()
                .ascii_case_insensitive(true)
                .build(&lists.ascii_pats)
                .ok(),
            ascii_meta: lists.ascii_meta,
            all_ac: AhoCorasick::new(&lists.all_pats).ok(),
            all_meta: lists.all_meta,
        }
    })
}

#[inline]
fn record_group_hit(meta: GroupPatternMeta, mask: &mut u32, ctx_hits: &mut [u8; 6]) -> bool {
    let g = usize::from(meta.group_idx);
    let group_bit = 1u32 << g;
    if meta.is_strong {
        *mask |= group_bit;
    } else {
        ctx_hits[g] |= meta.ctx_bit;
        if ctx_hits[g].count_ones() >= 2 {
            *mask |= group_bit;
        }
    }
    *mask == 0b11_1111
}

fn classify_groups_ascii(bytes: &[u8], matchers: &GroupMatchers) -> u32 {
    let Some(ref ac) = matchers.ascii_ac else {
        return 0;
    };
    let mut mask = 0u32;
    let mut ctx_hits = [0u8; 6];
    for mat in ac.find_overlapping_iter(bytes) {
        let meta = matchers.ascii_meta[mat.pattern().as_usize()];
        if (mask & (1u32 << meta.group_idx)) != 0 {
            continue;
        }
        let (start, end) = (mat.start(), mat.end());
        let start_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let end_ok = !meta.ends_alnum || end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if start_ok && end_ok && record_group_hit(meta, &mut mask, &mut ctx_hits) {
            break;
        }
    }
    mask
}

fn classify_groups_unicode(prefix: &str, matchers: &GroupMatchers) -> u32 {
    let Some(ref ac) = matchers.all_ac else {
        return 0;
    };
    let lowered = prefix.to_lowercase();
    let mut mask = 0u32;
    let mut ctx_hits = [0u8; 6];
    for mat in ac.find_overlapping_iter(&lowered) {
        let meta = matchers.all_meta[mat.pattern().as_usize()];
        if (mask & (1u32 << meta.group_idx)) != 0 {
            continue;
        }
        let (start, end) = (mat.start(), mat.end());
        let start_ok = start == 0
            || lowered[..start]
                .chars()
                .next_back()
                .is_some_and(|ch| !ch.is_alphanumeric());
        let end_ok = !meta.ends_alnum
            || end == lowered.len()
            || lowered[end..]
                .chars()
                .next()
                .is_some_and(|ch| !ch.is_alphanumeric());
        if start_ok && end_ok && record_group_hit(meta, &mut mask, &mut ctx_hits) {
            break;
        }
    }
    mask
}

/// Computes the 6-bit auto-group mask (`Work`, `Ideas`, `Email`, `Shopping`, `Receipts`, `Important`).
#[must_use]
pub fn classify_groups(text: &str) -> u32 {
    let prefix = bounded_text_prefix(text);
    if prefix.trim().is_empty() {
        return 0;
    }
    let matchers = group_matchers();
    if prefix.is_ascii() {
        classify_groups_ascii(prefix.as_bytes(), matchers)
    } else {
        classify_groups_unicode(prefix, matchers)
    }
}

/// Returns `true` if `name` matches Windows temporary screenshot filename `{...}.png`.
#[must_use]
pub fn is_screenshot_file_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() > 5 && bytes[0] == b'{' && bytes[bytes.len() - 5..].eq_ignore_ascii_case(b"}.png")
}

/// Returns `true` if `source_app` is a known Windows screenshot capture host.
#[must_use]
pub fn is_screenshot_source_app(source_app: &str) -> bool {
    let s = source_app.trim();
    s.eq_ignore_ascii_case("svchost")
        || s.eq_ignore_ascii_case("SnippingTool")
        || s.eq_ignore_ascii_case("ScreenClippingHost")
        || s.eq_ignore_ascii_case("ScreenSketch")
}

/// Returns `true` if `name` is an internal Windows clipboard or capture service host binary.
#[must_use]
pub fn is_system_clipboard_host_name(name: &str) -> bool {
    let s = name.trim();
    s.eq_ignore_ascii_case("svchost") || s.eq_ignore_ascii_case("ScreenClippingHost")
}

/// Returns ordered group names matching `ClipboardClassifier.Classify`.
#[must_use]
pub fn classify_group_names(text: &str) -> Vec<&'static str> {
    let prefix = bounded_text_prefix(text);
    if prefix.trim().is_empty() {
        return Vec::new();
    }
    let mask = classify_groups(prefix);
    let mut out = Vec::with_capacity(2);
    for (idx, &name) in GROUP_NAMES.iter().enumerate() {
        if (mask & (1u32 << idx)) != 0 {
            out.push(name);
        }
    }
    if prefix.contains('@') && contains_email(prefix) && !out.contains(&"Email") {
        out.push("Email");
    }
    out
}

/// Returns `true` if `text` contains an email address token.
#[must_use]
pub fn contains_email(text: &str) -> bool {
    let scan = bounded_text_prefix(text);
    for at_pos in memchr::memchr_iter(b'@', scan.as_bytes()) {
        if at_pos == 0 {
            continue;
        }
        let mut start = at_pos;
        for (idx, ch) in scan[..at_pos].char_indices().rev() {
            if is_regex_word_char(ch) || matches!(ch, '.' | '+' | '-') {
                start = idx;
            } else {
                break;
            }
        }
        if start < at_pos && is_word_boundary(scan, start) && email_matches_at(scan, start) {
            return true;
        }
    }
    false
}

fn email_matches_at(text: &str, pos: usize) -> bool {
    let local_len = scan_while(&text[pos..], |c| {
        is_regex_word_char(c) || matches!(c, '.' | '+' | '-')
    });
    let at_pos = pos + local_len;
    if local_len == 0 || !text[at_pos..].starts_with('@') {
        return false;
    }
    let dom_start = at_pos + 1;
    let dom_len = scan_while(&text[dom_start..], |c| {
        is_regex_word_char(c) || matches!(c, '.' | '-')
    });
    if dom_len < 4 {
        return false;
    }
    let dom = &text[dom_start..dom_start + dom_len];
    for (dot_rel, _) in dom.rmatch_indices('.') {
        if dot_rel == 0 || dot_rel >= dom.len().saturating_sub(1) {
            continue;
        }
        let tld_start = dom_start + dot_rel + 1;
        let tld_len = scan_while(&text[tld_start..], |c| c.is_ascii_alphabetic());
        if tld_len >= 2 && is_word_boundary(text, tld_start + tld_len) {
            return true;
        }
    }
    false
}

/// Returns `true` if `text` matches common source-code heuristics.
#[must_use]
pub fn looks_like_code(text: &str) -> bool {
    if text.len() < 3 {
        return false;
    }
    if has_arrow_block(text) {
        return true;
    }
    for line in text.split('\n') {
        let p = line.trim_start_matches([' ', '\t']);
        if !p.is_empty() && line_looks_like_code(p) {
            return true;
        }
    }
    false
}

fn has_arrow_block(text: &str) -> bool {
    let bytes = text.as_bytes();
    for idx in memchr::memchr_iter(b'=', bytes) {
        if bytes.get(idx + 1) == Some(&b'>') && text[idx + 2..].trim_start().starts_with('{') {
            return true;
        }
    }
    false
}

fn line_looks_like_code(p: &str) -> bool {
    matches_using_import_from(p)
        || matches_visibility_decl(p)
        || matches_typed_assignment(p)
        || matches_fn_def(p)
        || matches_sql_select(p)
        || matches_html_tag(p)
        || matches_call_semicolon(p)
}

fn matches_using_import_from(p: &str) -> bool {
    if let Some(after_using) = match_kw_ws(p, "using") {
        let ns_len = scan_while(after_using, |c| is_regex_word_char(c) || c == '.');
        if ns_len > 0 && after_using[ns_len..].starts_with(';') {
            return true;
        }
    }
    if match_kw_ws(p, "import").is_some() {
        return true;
    }
    if let Some(after_from) = match_kw_ws(p, "from") {
        let mod_len = scan_while(after_from, is_regex_word_char);
        if mod_len > 0
            && let Some(after_mod) = strip_leading_ws(&after_from[mod_len..])
            && strip_ascii_prefix_icase(after_mod, "import").is_some()
        {
            return true;
        }
    }
    false
}

fn matches_visibility_decl(p: &str) -> bool {
    let Some(mut rest) = match_kw_ws(p, "public")
        .or_else(|| match_kw_ws(p, "private"))
        .or_else(|| match_kw_ws(p, "internal"))
    else {
        return false;
    };
    if let Some(after_static) = match_kw_ws(rest, "static") {
        rest = after_static;
    }
    for kw in ["class", "void", "task"] {
        if let Some(tail) = strip_ascii_prefix_icase(rest, kw)
            && is_word_boundary(rest, rest.len() - tail.len())
        {
            return true;
        }
    }
    false
}

fn matches_typed_assignment(p: &str) -> bool {
    for kw in DECL_KEYWORDS {
        if let Some(after_kw) = match_kw_ws(p, kw) {
            let id_len = scan_while(after_kw, is_regex_word_char);
            return id_len > 0 && after_kw[id_len..].trim_start().starts_with('=');
        }
    }
    false
}

fn matches_fn_def(p: &str) -> bool {
    let Some(after_kw) = match_kw_ws(p, "def").or_else(|| match_kw_ws(p, "function")) else {
        return false;
    };
    let id_len = scan_while(after_kw, is_regex_word_char);
    id_len > 0 && after_kw[id_len..].starts_with('(')
}

fn matches_sql_select(p: &str) -> bool {
    let Some(after_select) = match_kw_ws(p, "select") else {
        return false;
    };
    let line = after_select.split('\n').next().unwrap_or("");
    let Some(first_ch) = line.chars().next() else {
        return false;
    };
    let mut rest = &line[first_ch.len_utf8()..];
    while let Some(ws_idx) = rest.find(char::is_whitespace) {
        let trimmed = rest[ws_idx..].trim_start();
        if trimmed.is_empty() {
            break;
        }
        if let Some(tail) = strip_ascii_prefix_icase(trimmed, "from")
            && is_word_boundary(trimmed, trimmed.len() - tail.len())
        {
            return true;
        }
        let skip = trimmed.chars().next().map_or(1, char::len_utf8);
        rest = &trimmed[skip..];
    }
    false
}

fn matches_html_tag(p: &str) -> bool {
    let Some(mut rest) = p.strip_prefix('<') else {
        return false;
    };
    if let Some(after_slash) = rest.strip_prefix('/') {
        rest = after_slash;
    }
    for tag in HTML_TAGS {
        if let Some(tail) = strip_ascii_prefix_icase(rest, tag)
            && is_word_boundary(rest, rest.len() - tail.len())
        {
            return true;
        }
    }
    false
}

fn matches_call_semicolon(p: &str) -> bool {
    let mut rest = p;
    loop {
        let seg = scan_while(rest, is_regex_word_char);
        if seg == 0 {
            return false;
        }
        rest = &rest[seg..];
        if let Some(after_dot) = rest.strip_prefix('.') {
            rest = after_dot;
            continue;
        }
        let Some(after_paren) = rest.strip_prefix('(') else {
            return false;
        };
        if after_paren.contains('\r') {
            return false;
        }
        let trimmed = after_paren.trim_end_matches([' ', '\t']);
        return trimmed.ends_with(");");
    }
}

fn match_kw_ws<'a>(p: &'a str, kw: &str) -> Option<&'a str> {
    let after = strip_ascii_prefix_icase(p, kw)?;
    strip_leading_ws(after)
}

fn strip_leading_ws(s: &str) -> Option<&str> {
    let first = s.chars().next()?;
    if first.is_whitespace() {
        Some(s.trim_start())
    } else {
        None
    }
}

fn scan_while(s: &str, pred: fn(char) -> bool) -> usize {
    for (idx, ch) in s.char_indices() {
        if !pred(ch) {
            return idx;
        }
    }
    s.len()
}

pub(crate) fn is_regex_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[inline]
const fn is_ascii_regex_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub(crate) fn is_word_boundary(s: &str, byte_pos: usize) -> bool {
    let bytes = s.as_bytes();
    let left = if byte_pos == 0 {
        false
    } else if bytes[byte_pos - 1] < 0x80 {
        is_ascii_regex_word(bytes[byte_pos - 1])
    } else {
        s[..byte_pos]
            .chars()
            .next_back()
            .is_some_and(is_regex_word_char)
    };
    let right = if byte_pos >= bytes.len() {
        false
    } else if bytes[byte_pos] < 0x80 {
        is_ascii_regex_word(bytes[byte_pos])
    } else {
        s[byte_pos..].chars().next().is_some_and(is_regex_word_char)
    };
    left != right
}

/// Browser/drag-drop payload flags and text/URL fields evaluated by [`eval_drop_category_payload`].
#[derive(Debug, Clone, Copy, Default)]
pub struct DropPayloadEvalInput<'a> {
    /// Optional plain text payload.
    pub text: Option<&'a str>,
    /// Optional HTML fragment payload.
    pub html: Option<&'a str>,
    /// Optional `text/uri-list` payload.
    pub uri_list: Option<&'a str>,
    /// Optional pre-resolved image URL.
    pub image_url: Option<&'a str>,
    /// Optional `DownloadURL` payload.
    pub download_url: Option<&'a str>,
    /// Optional local file paths carried by the payload.
    pub file_paths: &'a [String],
    /// Whether raw bitmap/encoded image bytes are attached.
    pub has_raw_image: bool,
}

/// Returns `true` if `id` is a custom clipboard label identifier (`label:<32-hex>`).
#[must_use]
pub fn is_custom_label_id(id: &str) -> bool {
    id.strip_prefix("label:")
        .is_some_and(|rest| rest.len() == 32 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Returns `true` if `path` is safe and local for clipboard drag-drop (rejects UNC, `\\.\`, `\??\`, `file://`, and DOS devices).
#[must_use]
pub fn is_local_drop_path(path: &str) -> bool {
    let trimmed = path.trim();
    strip_ascii_prefix_icase(trimmed, "file://").is_none()
        && super::ssrf::is_local_import_path(path)
}

fn is_accept_all_drop_category(category: &str) -> bool {
    matches!(category, "All" | "Pin" | "Personal" | "Archive")
        || GROUP_NAMES.contains(&category)
        || is_custom_label_id(category)
}

fn kind_matches_drop_category(kind: ClipboardKind, category: &str) -> bool {
    match category {
        "Text" => kind == ClipboardKind::Text,
        "Code" => kind == ClipboardKind::Code,
        "Links" => kind == ClipboardKind::Link,
        "Colors" => kind == ClipboardKind::Color,
        "Images" => kind == ClipboardKind::Image,
        "Files" => kind == ClipboardKind::File,
        _ => false,
    }
}

fn file_matches_drop_category(path: &str, category: &str) -> bool {
    let is_img = is_image_path(path);
    match category {
        "Images" => is_img,
        "Files" => !is_img,
        _ => false,
    }
}

/// Returns `true` for RFC 3986-style absolute URIs with a `>= 2`-char scheme and no whitespace.
///
/// Requiring `colon >= 2` intentionally excludes Windows drive paths (`C:\...`, `D:/...`) and
/// single-letter prefixes while accepting `https://`, `http://`, `mailto:`, `ftp://`, and custom schemes.
fn is_absolute_uri_like(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Some(colon) = trimmed.find(':') else {
        return false;
    };
    if colon < 2 {
        return false;
    }
    let scheme = trimmed.as_bytes();
    if !scheme[0].is_ascii_alphabetic()
        || !scheme[1..colon]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return false;
    }
    let rest = &trimmed[colon + 1..];
    !rest.is_empty() && !trimmed.chars().any(char::is_whitespace)
}

fn html_has_img_tag(html: &str) -> bool {
    super::index::contains_icase(html, "<img")
}

/// Evaluates `ClipboardTray.CanDropCategory(category, entries, files)` rules.
#[must_use]
pub fn eval_drop_category_entries(
    category: &str,
    entry_kinds: &[ClipboardKind],
    file_paths: &[String],
) -> bool {
    if entry_kinds.is_empty() && file_paths.is_empty() {
        return false;
    }
    if file_paths.iter().any(|p| !is_local_drop_path(p)) {
        return false;
    }
    if is_accept_all_drop_category(category) {
        return true;
    }
    if !matches!(
        category,
        "Images" | "Files" | "Text" | "Code" | "Links" | "Colors"
    ) {
        return false;
    }
    if entry_kinds.is_empty() {
        file_paths
            .iter()
            .all(|path| file_matches_drop_category(path, category))
    } else {
        entry_kinds
            .iter()
            .all(|&kind| kind_matches_drop_category(kind, category))
    }
}

/// Evaluates `ClipboardTray.CanDropPayloadCategory(category, payload)` rules.
#[must_use]
pub fn eval_drop_category_payload(category: &str, payload: &DropPayloadEvalInput<'_>) -> bool {
    if !payload.file_paths.is_empty() {
        return eval_drop_category_entries(category, &[], payload.file_paths);
    }
    if is_accept_all_drop_category(category) {
        return true;
    }
    let non_ws = |opt: Option<&str>| opt.is_some_and(|s| !s.trim().is_empty());
    match category {
        "Images" => {
            payload.has_raw_image
                || non_ws(payload.image_url)
                || non_ws(payload.download_url)
                || payload.html.is_some_and(html_has_img_tag)
        }
        "Links" => non_ws(payload.uri_list) || payload.text.is_some_and(is_absolute_uri_like),
        "Text" | "Code" | "Colors" => non_ws(payload.text) || non_ws(payload.html),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_parsing_and_hex_extraction_cover_edge_cases() {
        assert_eq!(try_parse_color("#fff"), Some(0xFFFF_FFFF));
        assert_eq!(try_parse_color("#1234"), Some(0x4411_2233));
        assert_eq!(try_parse_color("rgb(100% 0% 50% / 50%)"), Some(0x80FF_0080));
        assert_eq!(
            try_parse_color("hsl(200grad, 100%, 50%)"),
            Some(0xFF00_FFFF)
        );
        assert_eq!(try_parse_color("#GGGGGG"), None);

        assert_eq!(
            try_extract_hex_color("background: #abc;").as_deref(),
            Some("#ABC")
        );
        assert_eq!(try_extract_hex_color("two #111 and #222"), None);
        assert_eq!(try_extract_hex_color("word#112233"), None);
    }

    #[test]
    fn traits_and_groups_match_rules() {
        assert!(contains_email("Contact alice@example.com for details"));
        assert!(!contains_email("not@an_email"));
        assert!(looks_like_code("items.map(x => { return x + 1; })"));
        assert!(looks_like_code("SELECT id, name FROM users"));
        assert!(!looks_like_code("hello world"));
        assert_eq!(
            classify_group_names("Kính gửi anh, hóa đơn dự án khẩn cấp"),
            vec!["Work", "Email", "Receipts", "Important"]
        );
    }

    #[test]
    fn drop_local_paths_reject_unc_device_and_file_uri() {
        assert!(is_local_drop_path(r"C:\Temp\photo.png"));
        for bad in [
            r"\\server\share\file.txt",
            r"\\.\PhysicalDrive0",
            r"\??\C:\Windows\win.ini",
            "file:///C:/Temp/file.txt",
            r"C:\Temp\CON.txt",
            r"C:\Temp\NUL",
        ] {
            assert!(!is_local_drop_path(bad), "expected rejected {bad}");
        }
    }

    #[test]
    fn drop_entries_match_category_and_custom_labels() {
        let files = vec![r"C:\Temp\photo.png".to_owned()];
        assert!(eval_drop_category_entries("Images", &[], &files));
        assert!(!eval_drop_category_entries("Files", &[], &files));
        assert!(eval_drop_category_entries("All", &[], &files));
        assert!(eval_drop_category_entries(
            "label:0123456789abcdef0123456789abcdef",
            &[],
            &files
        ));
        assert!(!eval_drop_category_entries("UnknownTab", &[], &files));
        assert!(!eval_drop_category_entries(
            "All",
            &[],
            &[r"\\server\share\a.png".to_owned()]
        ));
        assert!(eval_drop_category_entries(
            "Links",
            &[ClipboardKind::Link],
            &[]
        ));
        assert!(!eval_drop_category_entries(
            "Links",
            &[ClipboardKind::Text],
            &[]
        ));
    }

    #[test]
    fn drop_payload_rules_match_html_images_links_and_text() {
        let img_payload = DropPayloadEvalInput {
            html: Some("<p><IMG src=\"https://example.com/a.png\"></p>"),
            ..DropPayloadEvalInput::default()
        };
        assert!(eval_drop_category_payload("Images", &img_payload));
        assert!(!eval_drop_category_payload("Links", &img_payload));
        assert!(eval_drop_category_payload("Text", &img_payload));

        let link_payload = DropPayloadEvalInput {
            text: Some("https://example.com/path"),
            ..DropPayloadEvalInput::default()
        };
        assert!(eval_drop_category_payload("Links", &link_payload));
        assert!(!eval_drop_category_payload("Images", &link_payload));
        assert!(!eval_drop_category_payload(
            "Links",
            &DropPayloadEvalInput {
                text: Some("hello world"),
                ..DropPayloadEvalInput::default()
            }
        ));
    }
}
