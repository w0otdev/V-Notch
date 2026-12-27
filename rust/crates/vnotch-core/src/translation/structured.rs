//! Structured Markdown signature verification, emoji detection, and social-icon normalization.

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::error::TranslationError;

use super::fact_scanner::{find_shortcodes, has_letter_outside_shortcodes};
use super::unicode::is_unicode_whitespace;

const MARKDOWN_OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS);

const fn is_emoji_rune(r: u32) -> bool {
    matches!(
        r,
        0x1F000..=0x1FAFF
            | 0x2600..=0x27BF
            | 0x2190..=0x21FF
            | 0x2300..=0x23FF
            | 0x2B00..=0x2BFF
            | 0x25AA
            | 0x25AB
            | 0x25B6
            | 0x25C0
            | 0xFE0F
            | 0x20E3
            | 0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
    )
}

/// Returns `true` if `element` contains at least one emoji/symbol code point.
#[must_use]
pub fn contains_emoji(element: &str) -> bool {
    element.chars().any(|ch| is_emoji_rune(ch as u32))
}

fn contains_only_icons_inner(text: &str, allow_whitespace: bool) -> bool {
    let mut any = false;
    let mut iter = text.chars().peekable();
    while let Some(first) = iter.next() {
        let mut is_ws = is_unicode_whitespace(first);
        let mut has_emoji = is_emoji_rune(first as u32);
        while let Some(&next) = iter.peek() {
            if crate::settings::unicode_tables::is_combining_mark(next)
                || next == '\u{FE0F}'
                || next == '\u{20E3}'
                || next == '\u{200D}'
            {
                if is_emoji_rune(next as u32) {
                    has_emoji = true;
                }
                is_ws = false;
                iter.next();
            } else {
                break;
            }
        }
        if allow_whitespace && is_ws {
            continue;
        }
        if !has_emoji {
            return false;
        }
        any = true;
    }
    any
}

/// Returns `true` if `text` consists solely of emoji/icon sequences and optional whitespace.
#[must_use]
pub fn is_only_icons(text: &str) -> bool {
    contains_only_icons_inner(text, true)
}

/// Validates whether a link `(url, label)` is a Facebook CDN emoji image/link (`IsSocialIcon`).
#[must_use]
pub fn is_social_icon(url: Option<&str>, label: &str) -> bool {
    let Some(raw) = url else {
        return false;
    };
    let Some(after_scheme) = raw.strip_prefix("https://") else {
        return false;
    };
    let (host_port, path) = match after_scheme.find('/') {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => return false,
    };
    let host = host_port.split(':').next().unwrap_or(host_port);
    let host_ok = host.eq_ignore_ascii_case("fbcdn.net")
        || (host.len() > ".fbcdn.net".len()
            && host.as_bytes()[host.len() - ".fbcdn.net".len()..]
                .eq_ignore_ascii_case(b".fbcdn.net"));
    host_ok && path.starts_with("/images/emoji.php/") && contains_only_icons_inner(label, false)
}

/// Returns `true` if `text` contains non-plain Markdown constructs (emphasis, links, headings, code, lists, tables).
#[must_use]
pub fn has_markdown(text: &str) -> bool {
    for event in Parser::new_ext(text, MARKDOWN_OPTIONS) {
        match event {
            Event::Start(Tag::Paragraph)
            | Event::End(TagEnd::Paragraph)
            | Event::Text(_)
            | Event::SoftBreak
            | Event::HardBreak => {}
            _ => return true,
        }
    }
    false
}

struct SocialLinkFrame {
    start: usize,
    is_image: bool,
    url: String,
    label: String,
    pure: bool,
}

#[derive(Default)]
struct SocialIconCollector {
    stack: Vec<SocialLinkFrame>,
    replacements: Vec<(Range<usize>, String)>,
}

impl SocialIconCollector {
    fn push_frame(&mut self, start: usize, is_image: bool, url: &str) {
        if let Some(parent) = self.stack.last_mut() {
            parent.pure = false;
        }
        self.stack.push(SocialLinkFrame {
            start,
            is_image,
            url: url.to_owned(),
            label: String::new(),
            pure: true,
        });
    }

    fn step(&mut self, event: Event<'_>, range: Range<usize>) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                self.push_frame(range.start, false, &dest_url);
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                self.push_frame(range.start, true, &dest_url);
            }
            Event::Text(t) => {
                if let Some(frame) = self.stack.last_mut()
                    && frame.pure
                {
                    frame.label.push_str(&t);
                }
            }
            Event::End(end @ (TagEnd::Link | TagEnd::Image)) => {
                let expect_image = matches!(end, TagEnd::Image);
                if self
                    .stack
                    .last()
                    .is_some_and(|f| f.is_image == expect_image)
                    && let Some(frame) = self.stack.pop()
                    && frame.pure
                    && is_social_icon(Some(&frame.url), &frame.label)
                {
                    self.replacements
                        .push((frame.start..range.end, frame.label));
                }
            }
            _ => {
                if let Some(frame) = self.stack.last_mut() {
                    frame.pure = false;
                }
            }
        }
    }
}

fn collect_social_icon_replacements(text: &str) -> Vec<(Range<usize>, String)> {
    let mut collector = SocialIconCollector::default();
    for (event, range) in Parser::new_ext(text, MARKDOWN_OPTIONS).into_offset_iter() {
        collector.step(event, range);
    }
    collector.replacements
}

fn contains_fbcdn_icase(text: &str) -> bool {
    const NEEDLE: &[u8] = b"fbcdn.net";
    let bytes = text.as_bytes();
    if bytes.len() < NEEDLE.len() {
        return false;
    }
    let mut i = 0usize;
    let limit = bytes.len() - NEEDLE.len();
    while i <= limit {
        let Some(rel) = memchr::memchr2(b'f', b'F', &bytes[i..=limit]) else {
            return false;
        };
        let pos = i + rel;
        if bytes[pos..pos + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            return true;
        }
        i = pos + 1;
    }
    false
}

fn normalize_social_icons_cow(text: &str) -> std::borrow::Cow<'_, str> {
    if !contains_fbcdn_icase(text) {
        return std::borrow::Cow::Borrowed(text);
    }
    let replacements = collect_social_icon_replacements(text);
    if replacements.is_empty() {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (range, label) in replacements {
        if range.start >= cursor {
            out.push_str(&text[cursor..range.start]);
            out.push_str(&label);
            cursor = range.end;
        }
    }
    out.push_str(&text[cursor..]);
    std::borrow::Cow::Owned(out)
}

/// Replaces Facebook CDN emoji links `[😀](https://...fbcdn.net/images/emoji.php/...)` with `😀`.
#[must_use]
pub fn normalize_social_icons(text: &str) -> String {
    normalize_social_icons_cow(text).into_owned()
}

fn decode_basic_html_entities_cow(text: &str) -> std::borrow::Cow<'_, str> {
    if memchr::memchr(b'&', text.as_bytes()).is_none() {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while pos < text.len() {
        if text[pos..].starts_with('&')
            && let Some(semi_rel) = text[pos + 1..].find(';')
        {
            let entity = &text[pos + 1..pos + 1 + semi_rel];
            if let Some(ch) = decode_entity(entity) {
                out.push(ch);
                pos += semi_rel + 2;
                continue;
            }
        }
        if let Some(ch) = text[pos..].chars().next() {
            out.push(ch);
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    std::borrow::Cow::Owned(out)
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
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

#[derive(Default)]
struct MarkdownTagCollector {
    in_code_block: bool,
    code_buf: String,
    in_link: Option<(bool, String, String)>,
}

impl MarkdownTagCollector {
    fn step_start(&mut self, tag: Tag<'_>, parts: &mut Vec<String>) {
        match tag {
            Tag::CodeBlock(_) => {
                self.in_code_block = true;
                self.code_buf.clear();
            }
            Tag::Link {
                dest_url, title, ..
            } => {
                self.in_link = Some((false, dest_url.to_string(), title.to_string()));
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                self.in_link = Some((true, dest_url.to_string(), title.to_string()));
            }
            Tag::Emphasis => parts.push("emphasis:1".to_owned()),
            Tag::Strong | Tag::Strikethrough => parts.push("emphasis:2".to_owned()),
            Tag::Heading { level, .. } => parts.push(format!("heading:{}", level as u8)),
            Tag::BlockQuote(_) => parts.push("QuoteBlock".to_owned()),
            Tag::Table(_) => parts.push("Table".to_owned()),
            Tag::TableRow => parts.push("TableRow".to_owned()),
            Tag::TableCell => parts.push("TableCell".to_owned()),
            _ => {}
        }
    }

    fn step(&mut self, event: Event<'_>, parts: &mut Vec<String>) {
        match event {
            Event::Code(code) if self.in_link.is_none() => parts.push(format!("code:{code}")),
            Event::Start(tag) => self.step_start(tag, parts),
            Event::End(TagEnd::CodeBlock) => {
                self.in_code_block = false;
                parts.push(format!("block:{}", self.code_buf));
            }
            Event::Text(t) if self.in_code_block => self.code_buf.push_str(&t),
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((is_img, url, title)) = self.in_link.take() {
                    parts.push(format!("link:{is_img}:{url}:{title}"));
                }
            }
            Event::TaskListMarker(checked) => parts.push(format!("task:{}", i32::from(checked))),
            Event::Rule => parts.push("ThematicBreakBlock".to_owned()),
            _ => {}
        }
    }
}

fn collect_markdown_tags(text: &str, parts: &mut Vec<String>) {
    let mut collector = MarkdownTagCollector::default();
    for event in Parser::new_ext(text, MARKDOWN_OPTIONS) {
        collector.step(event, parts);
    }
}

/// Computes the sorted structural signature of `text` for Markdown/emoji/shortcode parity.
#[must_use]
pub fn structured_signature(text: &str) -> Vec<String> {
    let normalized = normalize_social_icons_cow(text);
    let mut parts = Vec::new();
    collect_markdown_tags(&normalized, &mut parts);

    let decoded = decode_basic_html_entities_cow(&normalized);
    if !decoded.is_ascii() {
        collect_emoji_signature(&decoded, &mut parts);
    }

    if memchr::memchr(b':', normalized.as_bytes()).is_some() {
        let mut shortcodes = Vec::new();
        find_shortcodes(&normalized, &mut shortcodes);
        for (off, len) in shortcodes {
            parts.push(format!("shortcode:{}", &normalized[off..off + len]));
        }
    }
    parts.sort();
    parts
}

fn collect_emoji_signature(decoded: &str, parts: &mut Vec<String>) {
    let mut iter = decoded.char_indices().peekable();
    while let Some((start_idx, first)) = iter.next() {
        let mut end_idx = start_idx + first.len_utf8();
        while let Some(&(next_idx, next_ch)) = iter.peek() {
            if crate::settings::unicode_tables::is_combining_mark(next_ch)
                || matches!(next_ch, '\u{FE0F}' | '\u{20E3}' | '\u{200D}')
            {
                end_idx = next_idx + next_ch.len_utf8();
                iter.next();
            } else {
                break;
            }
        }
        let cluster = &decoded[start_idx..end_idx];
        if contains_emoji(cluster) {
            parts.push(format!("emoji:{cluster}"));
        }
    }
}

#[derive(Default)]
struct ProseScanner {
    in_code_block: bool,
    link_state: Option<(String, String, bool)>,
    found_prose: bool,
}

impl ProseScanner {
    fn step(&mut self, event: Event<'_>) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => self.in_code_block = true,
            Event::End(TagEnd::CodeBlock) => self.in_code_block = false,
            _ if self.in_code_block => {}
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                self.link_state = Some((dest_url.to_string(), String::new(), true));
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((url, label, pure_text)) = self.link_state.take()
                    && (!pure_text || (label != url && has_letter_outside_shortcodes(&label)))
                {
                    self.found_prose = true;
                }
            }
            Event::Text(t) => {
                if let Some((_, ref mut label, _)) = self.link_state {
                    label.push_str(&t);
                } else if has_letter_outside_shortcodes(&t) {
                    self.found_prose = true;
                }
            }
            _ => {
                if let Some((_, _, ref mut pure_text)) = self.link_state {
                    *pure_text = false;
                }
            }
        }
    }
}

/// Returns `true` when `text` contains translatable prose outside code blocks, autolinks, and shortcodes.
#[must_use]
pub fn has_translatable_prose(text: &str) -> bool {
    let mut scanner = ProseScanner::default();
    for event in Parser::new_ext(text, MARKDOWN_OPTIONS) {
        scanner.step(event);
        if scanner.found_prose {
            return true;
        }
    }
    false
}

/// Returns `Some(signature)` if `text` contains translatable prose outside autolinks/shortcodes.
#[must_use]
pub fn source_structured_signature(text: &str) -> Option<Vec<String>> {
    has_translatable_prose(text).then(|| structured_signature(text))
}

/// Validates that `translated` preserves the structural signature of `source`.
///
/// # Errors
/// Returns [`TranslationError::ModelInvalid`] if the structural signature changed.
pub fn verify_structured_translation(
    source_signature: &[String],
    translated: &str,
) -> Result<(), TranslationError> {
    if source_signature == structured_signature(translated).as_slice() {
        Ok(())
    } else {
        Err(TranslationError::ModelInvalid(
            "translation.literalsChanged".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_signature_includes_table_row_and_cell_tags() {
        let md = "| A | B |\n| --- | --- |\n| one | two |";
        let sig = structured_signature(md);
        assert!(sig.contains(&"Table".to_owned()));
        assert!(sig.contains(&"TableRow".to_owned()));
        assert!(sig.contains(&"TableCell".to_owned()));

        let same_shape = "| X | Y |\n| --- | --- |\n| three | four |";
        assert!(verify_structured_translation(&sig, same_shape).is_ok());

        let missing_col = "| X |\n| --- |\n| three |";
        assert!(verify_structured_translation(&sig, missing_col).is_err());
    }

    #[test]
    fn social_icon_suffix_can_start_inside_a_multibyte_hostname() {
        assert!(!is_social_icon(
            Some("https://例12345678/images/emoji.php/x"),
            "😭"
        ));
        assert!(is_social_icon(
            Some("https://例.FBCDN.NET/images/emoji.php/x"),
            "😭"
        ));
    }

    #[test]
    fn normalize_social_icons_handles_links_images_and_non_emoji_guards() {
        const ASSET: &str = "https://static.xx.fbcdn.net/images/emoji.php/v9/t40/1/16/1f62d.png";
        assert_eq!(
            normalize_social_icons(&format!("[😭]({ASSET}) ![😭]({ASSET})")),
            "😭 😭"
        );
        assert_eq!(
            normalize_social_icons(&format!("Hello [😭]({ASSET})")),
            "Hello 😭"
        );
        assert_eq!(
            normalize_social_icons(&format!("Hello ![😭]({ASSET})")),
            "Hello 😭"
        );
        assert_eq!(
            normalize_social_icons(&format!("[![😭]({ASSET})](https://example.com)")),
            "[😭](https://example.com)"
        );

        let unchanged = [
            format!("[Open]({ASSET})"),
            format!("![Open]({ASSET})"),
            "[😭](https://example.com/form)".to_owned(),
            "![😭](https://example.com/form)".to_owned(),
            format!("`[😭]({ASSET})`"),
            format!("`![😭]({ASSET})`"),
            format!("```\n![😭]({ASSET})\n```"),
        ];
        for source in unchanged {
            assert_eq!(normalize_social_icons(&source), source);
        }

        let image_sig = structured_signature(&format!("Hello ![😭]({ASSET})"));
        assert!(verify_structured_translation(&image_sig, "Xin chào 😭").is_ok());
    }
}
