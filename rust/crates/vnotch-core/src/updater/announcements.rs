//! Pure-safe parser and seen-state logic for pinned GitHub Discussions announcements.

use serde::{Deserialize, Serialize};

/// Official public GitHub Discussions page for V-Notch.
pub const OFFICIAL_DISCUSSIONS_URL: &str = "https://github.com/w0otdev/V-Notch/discussions";
/// Maximum HTML response payload accepted when parsing pinned discussions (2 MiB).
pub const MAX_ANNOUNCEMENTS_HTML_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of pinned discussions returned per check.
pub const MAX_PINNED_ANNOUNCEMENTS: usize = 4;
/// Maximum number of seen announcement IDs retained in local state.
pub const MAX_SEEN_ANNOUNCEMENT_IDS: usize = 64;
/// Schema version for `announcements-cache.json`.
pub const ANNOUNCEMENTS_CACHE_SCHEMA_VERSION: u32 = 1;
/// Default local TTL for pinned announcement checks (30 minutes).
pub const ANNOUNCEMENTS_CACHE_TTL_SECS: i64 = 1800;

const MAX_PINNED_SECTION_BYTES: usize = 65_536;
const MAX_TITLE_CHARS: usize = 160;
const MAX_SUMMARY_CHARS: usize = 240;
const CARD_CONTEXT_WINDOW_BYTES: usize = 2048;

const PINNED_START_MARKERS: [&str; 6] = [
    "aria-label=\"pinned discussions\"",
    "aria-label=\"pinned\"",
    "id=\"pinned-discussions\"",
    "data-testid=\"pinned-discussions\"",
    "js-pinned-discussions",
    "pinned-discussion",
];

const PINNED_END_MARKERS: [&str; 5] = [
    "aria-label=\"discussions\"",
    "id=\"discussions-list\"",
    "data-testid=\"discussions-list\"",
    "js-discussions-list",
    "action=\"/w0otdev/v-notch/discussions\"",
];

/// A pinned announcement parsed from the repository's GitHub Discussions page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinnedAnnouncement {
    /// Stable identifier (`"discussion:<number>"`).
    pub id: String,
    /// Numeric GitHub discussion ID.
    pub number: u64,
    /// Plain-text discussion title.
    pub title: String,
    /// Short plain-text metadata or summary shown in the notification body.
    #[serde(default)]
    pub summary: String,
    /// Canonical HTTPS URL on `github.com`.
    pub url: String,
    /// Discussion category label when detected (e.g. `"Announcements"`).
    #[serde(default)]
    pub category: String,
}

/// Persistent local cache and seen-state stored in `announcements-cache.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AnnouncementsCache {
    /// Cache schema version.
    pub schema_version: u32,
    /// Last HTTP `ETag` validator returned by GitHub.
    pub etag: Option<String>,
    /// Unix timestamp (seconds) of the last successful fetch.
    pub last_check_unix_s: i64,
    /// Last parsed list of pinned announcements.
    pub pinned: Vec<PinnedAnnouncement>,
    /// Stable announcement IDs already shown or dismissed by the user.
    pub seen_ids: Vec<String>,
}

impl Default for AnnouncementsCache {
    fn default() -> Self {
        Self {
            schema_version: ANNOUNCEMENTS_CACHE_SCHEMA_VERSION,
            etag: None,
            last_check_unix_s: 0,
            pinned: Vec::new(),
            seen_ids: Vec::new(),
        }
    }
}

impl AnnouncementsCache {
    /// Returns `true` when the cached pinned list is still within `ttl_secs`.
    #[must_use]
    pub const fn is_fresh(&self, now_unix_s: i64, ttl_secs: i64) -> bool {
        self.last_check_unix_s > 0
            && now_unix_s >= self.last_check_unix_s
            && (now_unix_s - self.last_check_unix_s) < ttl_secs
    }
}

/// Validates that `url` targets the official V-Notch GitHub Discussions listing page.
#[must_use]
pub fn is_official_discussions_page_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.contains('@') || trimmed.contains('?') || trimmed.contains('#') {
        return false;
    }
    let Some(path) = strip_github_origin(trimmed) else {
        return false;
    };
    let Some(rest) = strip_official_repo_prefix(path) else {
        return false;
    };
    let rest_trim = rest.trim_end_matches('/');
    rest_trim.eq_ignore_ascii_case("discussions")
        || starts_with_ignore_ascii_case(rest_trim, "discussions/categories/")
}

/// Validates that `url` targets an individual official V-Notch GitHub Discussion.
#[must_use]
pub fn is_official_discussion_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.contains('@') || trimmed.contains('?') || trimmed.contains('#') {
        return false;
    }
    strip_github_origin(trimmed).is_some() && parse_discussion_href(trimmed).is_some()
}

/// Parses pinned announcements from a GitHub Discussions HTML document.
#[must_use]
pub fn parse_pinned_discussions_html(html: &str) -> Vec<PinnedAnnouncement> {
    let bounded = truncate_utf8_bytes(html, MAX_ANNOUNCEMENTS_HTML_BYTES);
    let lower = bounded.to_ascii_lowercase();
    if let Some(section) = find_pinned_section(bounded, &lower) {
        let items = extract_discussions_from_slice(section);
        if !items.is_empty() {
            return items;
        }
    }
    extract_discussions_near_pin_markers(bounded, &lower)
}

/// Filters `pinned` to announcements whose IDs have not yet been recorded in `seen_ids`.
#[must_use]
pub fn select_unseen_announcements(
    pinned: &[PinnedAnnouncement],
    seen_ids: &[String],
) -> Vec<PinnedAnnouncement> {
    pinned
        .iter()
        .filter(|item| !contains_id_ci(seen_ids, &item.id))
        .cloned()
        .collect()
}

/// Appends newly seen announcement IDs while deduplicating and capping to `max_entries`.
#[must_use]
pub fn merge_seen_announcement_ids(
    existing: &[String],
    newly_seen: &[String],
    max_entries: usize,
) -> Vec<String> {
    let cap = max_entries.max(1);
    let mut merged: Vec<String> = Vec::with_capacity(existing.len() + newly_seen.len());
    for raw in existing.iter().chain(newly_seen.iter()) {
        let id = raw.trim();
        if !id.is_empty() && !contains_id_ci(&merged, id) {
            merged.push(id.to_owned());
        }
    }
    if merged.len() > cap {
        let drop_count = merged.len() - cap;
        merged.drain(0..drop_count);
    }
    merged
}

fn contains_id_ci(list: &[String], target: &str) -> bool {
    let needle = target.trim();
    list.iter()
        .any(|item| item.trim().eq_ignore_ascii_case(needle))
}

fn strip_github_origin(url: &str) -> Option<&str> {
    const PREFIX: &str = "https://github.com/";
    if starts_with_ignore_ascii_case(url, PREFIX) {
        url.get(PREFIX.len()..)
    } else {
        None
    }
}

fn strip_official_repo_prefix(path: &str) -> Option<&str> {
    for owner in ["w0otdev/v-notch/", "rainaku/v-notch/"] {
        if starts_with_ignore_ascii_case(path, owner) {
            return path.get(owner.len()..);
        }
    }
    None
}

fn parse_discussion_href(href: &str) -> Option<(String, u64)> {
    let clean = href.trim().split(['?', '#']).next()?;
    let rel = if let Some(after_origin) = strip_github_origin(clean) {
        after_origin
    } else {
        clean.strip_prefix('/')?
    };
    let after_repo = strip_official_repo_prefix(rel)?;
    if !starts_with_ignore_ascii_case(after_repo, "discussions/") {
        return None;
    }
    let rest = after_repo
        .get("discussions/".len()..)?
        .trim_end_matches('/');
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number = rest.parse::<u64>().ok()?;
    if number == 0 {
        return None;
    }
    Some((format!("{OFFICIAL_DISCUSSIONS_URL}/{number}"), number))
}

fn find_pinned_section<'a>(html: &'a str, lower: &str) -> Option<&'a str> {
    let start = PINNED_START_MARKERS
        .iter()
        .filter_map(|marker| lower.find(marker))
        .min()?;
    let tail_lower = lower.get(start..)?;
    let end_offset = PINNED_END_MARKERS
        .iter()
        .filter_map(|marker| tail_lower.find(marker))
        .filter(|&offset| offset > 0)
        .min()
        .unwrap_or(tail_lower.len())
        .min(MAX_PINNED_SECTION_BYTES);
    let end = floor_char_boundary(html, start.saturating_add(end_offset));
    html.get(start..end)
}

fn extract_discussions_from_slice(slice: &str) -> Vec<PinnedAnnouncement> {
    let mut results: Vec<PinnedAnnouncement> = Vec::new();
    let mut cursor = 0usize;
    while cursor < slice.len() && results.len() < MAX_PINNED_ANNOUNCEMENTS {
        let Some((next_cursor, item)) = parse_next_anchor(slice, cursor) else {
            break;
        };
        cursor = next_cursor;
        if let Some(ann) = item
            && !results.iter().any(|existing| existing.number == ann.number)
        {
            results.push(ann);
        }
    }
    results
}

fn extract_discussions_near_pin_markers(html: &str, lower: &str) -> Vec<PinnedAnnouncement> {
    let mut results: Vec<PinnedAnnouncement> = Vec::new();
    let mut pos = 0usize;
    while pos < lower.len() && results.len() < MAX_PINNED_ANNOUNCEMENTS {
        let Some(hit) = find_next_pin_marker(lower, pos) else {
            break;
        };
        let end = floor_char_boundary(html, hit.saturating_add(CARD_CONTEXT_WINDOW_BYTES));
        if let Some(window) = html.get(hit..end) {
            for item in extract_discussions_from_slice(window) {
                if !results.iter().any(|e| e.number == item.number) {
                    results.push(item);
                    break;
                }
            }
        }
        pos = ceil_char_boundary(lower, hit.saturating_add(8));
    }
    results
}

fn find_next_pin_marker(lower: &str, from: usize) -> Option<usize> {
    let tail = lower.get(from..)?;
    let a = tail.find("octicon-pin");
    let b = tail.find(">pinned<");
    match (a, b) {
        (Some(x), Some(y)) => Some(from + x.min(y)),
        (Some(x), None) => Some(from + x),
        (None, Some(y)) => Some(from + y),
        (None, None) => None,
    }
}

struct AnchorSpan<'a> {
    tag_start: usize,
    next_cursor: usize,
    open_tag: &'a str,
    inner: &'a str,
}

fn find_anchor_span(slice: &str, from: usize) -> Option<AnchorSpan<'_>> {
    let tail = slice.get(from..)?;
    let open_rel = find_ascii_ci(tail, "<a")?;
    let tag_start = from + open_rel;
    let after_a = slice.as_bytes().get(tag_start + 2).copied()?;
    if !after_a.is_ascii_whitespace() && after_a != b'>' {
        return Some(AnchorSpan {
            tag_start,
            next_cursor: tag_start + 2,
            open_tag: "",
            inner: "",
        });
    }
    let tag_end = tag_start + slice.get(tag_start..)?.find('>')?;
    let close_pos = tag_end + 1 + find_ascii_ci(slice.get(tag_end + 1..)?, "</a>")?;
    Some(AnchorSpan {
        tag_start,
        next_cursor: close_pos + 4,
        open_tag: slice.get(tag_start..=tag_end)?,
        inner: slice.get(tag_end + 1..close_pos)?,
    })
}

fn parse_next_anchor(slice: &str, from: usize) -> Option<(usize, Option<PinnedAnnouncement>)> {
    let span = find_anchor_span(slice, from)?;
    if span.open_tag.is_empty() {
        return Some((span.next_cursor, None));
    }
    let Some(href) = extract_attr_value(span.open_tag, "href") else {
        return Some((span.next_cursor, None));
    };
    let Some((url, number)) = parse_discussion_href(href) else {
        return Some((span.next_cursor, None));
    };
    let title = truncate_chars(
        &normalize_text(&strip_tags_and_decode(span.inner)),
        MAX_TITLE_CHARS,
    );
    if is_ignored_link_title(&title) {
        return Some((span.next_cursor, None));
    }
    let context = surrounding_card_window(slice, span.tag_start, span.next_cursor);
    let category = extract_nearby_category(context);
    let summary = build_summary(context, &category, &title);
    Some((
        span.next_cursor,
        Some(PinnedAnnouncement {
            id: format!("discussion:{number}"),
            number,
            title,
            summary,
            url,
            category,
        }),
    ))
}

fn is_ignored_link_title(title: &str) -> bool {
    title.len() < 2
        || title
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b',' || b == b' ')
        || title.eq_ignore_ascii_case("pinned")
}

fn surrounding_card_window(slice: &str, tag_start: usize, tag_end: usize) -> &str {
    let max_end = floor_char_boundary(slice, tag_end.saturating_add(1024));
    let mut end = max_end;
    if let Some(after) = slice.get(tag_end..max_end) {
        for marker in ["pinned-item", "Box-row"] {
            if let Some(rel) = find_ascii_ci(after, marker) {
                end = end.min(tag_end + rel);
            }
        }
    }
    slice.get(tag_start..end).unwrap_or("")
}

fn extract_nearby_category(window: &str) -> String {
    let Some(pos) = find_ascii_ci(window, "/discussions/categories/") else {
        return String::new();
    };
    let Some(after) = window.get(pos..) else {
        return String::new();
    };
    let Some(gt) = after.find('>') else {
        return String::new();
    };
    let Some(rest) = after.get(gt + 1..) else {
        return String::new();
    };
    let Some(close) = find_ascii_ci(rest, "</a>") else {
        return String::new();
    };
    let label = normalize_text(&strip_tags_and_decode(rest.get(..close).unwrap_or("")));
    truncate_chars(&label, 48)
}

fn build_summary(window: &str, category: &str, title: &str) -> String {
    if let Some(excerpt) = extract_excerpt_paragraph(window, title) {
        return excerpt;
    }
    if !category.is_empty() {
        return category.to_owned();
    }
    String::new()
}

fn extract_excerpt_paragraph(window: &str, title: &str) -> Option<String> {
    let p_start = find_ascii_ci(window, "<p")?;
    let after_p = window.get(p_start..)?;
    let gt = after_p.find('>')?;
    let body = after_p.get(gt + 1..)?;
    let close = find_ascii_ci(body, "</p>")?;
    let text = normalize_text(&strip_tags_and_decode(body.get(..close)?));
    if text.len() < 4 || text.eq_ignore_ascii_case(title) {
        return None;
    }
    Some(truncate_chars(&text, MAX_SUMMARY_CHARS))
}

fn extract_attr_value<'a>(tag: &'a str, attr_name: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let pos = lower.find(&needle)?;
    let after = tag.get(pos + needle.len()..)?.trim_start();
    let first = after.as_bytes().first().copied()?;
    if first == b'"' || first == b'\'' {
        let rest = after.get(1..)?;
        let end = rest.find(char::from(first))?;
        rest.get(..end)
    } else {
        let end = after
            .find(|c: char| c.is_ascii_whitespace() || c == '>')
            .unwrap_or(after.len());
        after.get(..end)
    }
}

fn strip_tags_and_decode(input: &str) -> String {
    let mut no_tags = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => {
                in_tag = true;
                no_tags.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }
    decode_html_entities(&no_tags)
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or(""));
        let after = rest.get(amp + 1..).unwrap_or("");
        if let Some(semi) = after.find(';').filter(|&idx| idx <= 12) {
            let entity = after.get(..semi).unwrap_or("");
            if let Some(ch) = decode_single_entity(entity) {
                out.push(ch);
                rest = after.get(semi + 1..).unwrap_or("");
                continue;
            }
        }
        out.push('&');
        rest = after;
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
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => decode_numeric_entity(entity),
    }
}

fn decode_numeric_entity(entity: &str) -> Option<char> {
    let body = entity.strip_prefix('#')?;
    let code = if let Some(hex) = body.strip_prefix('x').or_else(|| body.strip_prefix('X')) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        body.parse::<u32>().ok()?
    };
    char::from_u32(code).filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
}

fn normalize_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else if !ch.is_control() {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = input.chars().take(keep).collect();
    out.push('\u{2026}');
    out
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let end = floor_char_boundary(input, max_bytes);
    input.get(..end).unwrap_or("")
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    haystack
        .to_ascii_lowercase()
        .find(&needle.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HTML: &str = r#"
    <div aria-label="Pinned Discussions" class="pinned-discussions">
      <div class="pinned-item">
        <a data-hovercard-type="discussion" href="/w0otdev/V-Notch/discussions/42">
          V-Notch 2.5 Rust Engine &amp; Native Cutover!
        </a>
        <a href="/w0otdev/V-Notch/discussions/categories/announcements">Announcements</a>
        <p>V-Notch now runs on pure Rust core with lower RAM &amp; faster blur.</p>
        <a href="/w0otdev/V-Notch/discussions/42">12</a>
      </div>
      <div class="pinned-item">
        <a data-hovercard-type="discussion" href="/w0otdev/V-Notch/discussions/17">
          Community Roadmap &#39;26
        </a>
        <a href="/w0otdev/V-Notch/discussions/categories/general">General</a>
      </div>
    </div>
    <div aria-label="Discussions">
      <a data-hovercard-type="discussion" href="/w0otdev/V-Notch/discussions/99">
        Unpinned regular discussion
      </a>
    </div>
    "#;

    #[test]
    fn parses_only_pinned_discussions_and_decodes_entities() {
        let items = parse_pinned_discussions_html(SAMPLE_HTML);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "discussion:42");
        assert_eq!(items[0].number, 42);
        assert_eq!(items[0].title, "V-Notch 2.5 Rust Engine & Native Cutover!");
        assert_eq!(items[0].category, "Announcements");
        assert_eq!(
            items[0].summary,
            "V-Notch now runs on pure Rust core with lower RAM & faster blur."
        );
        assert_eq!(
            items[0].url,
            "https://github.com/w0otdev/V-Notch/discussions/42"
        );
        assert_eq!(items[1].id, "discussion:17");
        assert_eq!(items[1].title, "Community Roadmap '26");
        assert_eq!(items[1].summary, "General");
    }

    #[test]
    fn fallback_parses_octicon_pin_cards_without_section_label() {
        let html = r#"
        <div class="Box-row">
          <svg class="octicon octicon-pin"></svg>
          <a data-hovercard-type="discussion" href="/w0otdev/V-Notch/discussions/88">
            Hotfix Notice
          </a>
        </div>
        "#;
        let items = parse_pinned_discussions_html(html);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "discussion:88");
        assert_eq!(items[0].title, "Hotfix Notice");
    }

    #[test]
    fn filters_seen_and_caps_merged_ids() {
        let items = parse_pinned_discussions_html(SAMPLE_HTML);
        let unseen = select_unseen_announcements(&items, &["discussion:42".to_owned()]);
        assert_eq!(unseen.len(), 1);
        assert_eq!(unseen[0].id, "discussion:17");

        let merged = merge_seen_announcement_ids(
            &["discussion:1".to_owned(), "discussion:2".to_owned()],
            &["discussion:2".to_owned(), "discussion:3".to_owned()],
            2,
        );
        assert_eq!(merged, vec!["discussion:2", "discussion:3"]);
    }

    #[test]
    fn validates_official_discussion_urls_strictly() {
        assert!(is_official_discussions_page_url(OFFICIAL_DISCUSSIONS_URL));
        assert!(is_official_discussion_url(
            "https://github.com/w0otdev/V-Notch/discussions/42"
        ));
        assert!(!is_official_discussion_url(
            "https://evil.example/w0otdev/V-Notch/discussions/42"
        ));
        assert!(!is_official_discussion_url(
            "http://github.com/w0otdev/V-Notch/discussions/42"
        ));
        assert!(!is_official_discussions_page_url(
            "https://github.com/w0otdev/V-Notch/discussions?evil=1"
        ));
    }
}
