//! App notification filtering, text normalization, and 64-entry FNV-1a deduplication ring.

use serde::{Deserialize, Serialize};

/// Inline capacity of the deduplication ring (`64` slots, zero heap allocations).
pub const SEEN_RING_CAPACITY: usize = 64;

/// Content deduplication time window in milliseconds (`8 s`).
pub const DUPLICATE_CONTENT_WINDOW_MS: i64 = 8_000;

/// Maximum notification age accepted from Windows `UserNotificationListener` (`30 s`).
pub const MAX_NOTIFICATION_AGE_MS: i64 = 30_000;

const MAX_APP_CHARS_U16: usize = 48;
const MAX_TITLE_CHARS_U16: usize = 120;
const MAX_BODY_CHARS_U16: usize = 220;

const fn is_unicode_ws(ch: char) -> bool {
    matches!(
        ch,
        '\t'..='\r'
            | ' '
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

fn trim_unicode_ws(s: &str) -> &str {
    s.trim_matches(is_unicode_ws)
}

fn contains_ascii_icase(haystack: &str, needle_lower: &str) -> bool {
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn eq_icase(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

fn strip_prefix_icase<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.is_ascii() && prefix.is_ascii() {
        if text.len() > prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix) {
            return Some(&text[prefix.len()..]);
        }
        return None;
    }
    let mut t_chars = text.char_indices();
    let mut p_iter = prefix.chars().flat_map(char::to_lowercase);
    let mut match_end = 0usize;
    while let Some(pc) = p_iter.next() {
        let (idx, tc) = t_chars.next()?;
        let mut tc_lower = tc.to_lowercase();
        if tc_lower.next() != Some(pc) {
            return None;
        }
        for extra in tc_lower {
            if p_iter.next() != Some(extra) {
                return None;
            }
        }
        match_end = idx + tc.len_utf8();
    }
    (match_end < text.len()).then_some(&text[match_end..])
}

/// Computes the 64-bit FNV-1a UTF-16LE invariant-lowercase content hash over `(app, title, body)`.
#[must_use]
pub fn compute_notification_content_hash(app: &str, title: &str, body: &str) -> u64 {
    const OFFSET_BASIS: u64 = 14_695_981_039_346_656_037;
    const PRIME: u64 = 1_099_511_628_211;
    let mut hash = OFFSET_BASIS;

    let mut mix = |text: &str| {
        for ch in text.chars() {
            for lower in ch.to_lowercase() {
                let mut buf = [0u16; 2];
                for unit in lower.encode_utf16(&mut buf).iter().copied() {
                    hash ^= u64::from(unit & 0xFF);
                    hash = hash.wrapping_mul(PRIME);
                    hash ^= u64::from((unit >> 8) & 0xFF);
                    hash = hash.wrapping_mul(PRIME);
                }
            }
        }
        hash ^= 0xFF;
        hash = hash.wrapping_mul(PRIME);
    };

    mix(app);
    mix(title);
    mix(body);
    hash
}

/// Collapses runs of whitespace/newlines into single ASCII spaces bounded to `max_u16_units`.
#[must_use]
pub fn collapse_single_line(input: &str, max_u16_units: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_u16_units));
    let mut u16_len = 0usize;
    let mut pending_space = false;

    for ch in input.chars() {
        if is_unicode_ws(ch) {
            if u16_len > 0 {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            if u16_len + 1 >= max_u16_units {
                break;
            }
            out.push(' ');
            u16_len += 1;
            pending_space = false;
        }
        let clen = ch.len_utf16();
        if u16_len + clen > max_u16_units {
            break;
        }
        out.push(ch);
        u16_len += clen;
    }
    out
}

#[derive(Default)]
struct BodyNormState {
    u16_len: usize,
    pending_space: bool,
    pending_newline: bool,
    newline_count: u32,
}

impl BodyNormState {
    fn flush_sep(&mut self, out: &mut String, max_u16: usize) -> bool {
        if self.pending_newline {
            if self.u16_len + 1 >= max_u16 {
                return false;
            }
            if self.newline_count < 1 {
                out.push('\n');
                self.newline_count += 1;
            } else {
                out.push(' ');
            }
            self.u16_len += 1;
            self.pending_newline = false;
            self.pending_space = false;
        } else if self.pending_space {
            if self.u16_len + 1 >= max_u16 {
                return false;
            }
            out.push(' ');
            self.u16_len += 1;
            self.pending_space = false;
        }
        true
    }
}

/// Normalizes notification body text, keeping at most one `'\n'` and collapsing extra runs to spaces.
#[must_use]
pub fn normalize_body_text(input: &str, max_u16_units: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_u16_units));
    let mut st = BodyNormState::default();
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            if st.u16_len > 0 {
                st.pending_newline = true;
                st.pending_space = false;
            }
            continue;
        }
        if is_unicode_ws(ch) {
            if st.u16_len > 0 && !st.pending_newline {
                st.pending_space = true;
            }
            continue;
        }
        if !st.flush_sep(&mut out, max_u16_units) {
            break;
        }
        let clen = ch.len_utf16();
        if st.u16_len + clen > max_u16_units {
            break;
        }
        out.push(ch);
        st.u16_len += clen;
    }
    out
}

/// Extracts a human-friendly application display name from a Windows AUMID or executable path.
#[must_use]
pub fn extract_friendly_app_name_from_aumid(app_id: &str) -> String {
    let mut trimmed = trim_unicode_ws(app_id);
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(bang_pos) = trimmed.find('!')
        && bang_pos > 0
    {
        trimmed = &trimmed[..bang_pos];
    }
    if let Some(underscore_pos) = trimmed.rfind('_')
        && underscore_pos > 0
    {
        let tail_u16: usize = trimmed[underscore_pos..].chars().map(char::len_utf16).sum();
        if tail_u16 >= 10 {
            trimmed = &trimmed[..underscore_pos];
        }
    }
    if let Some(slash_pos) = trimmed.rfind(['\\', '/'])
        && slash_pos + 1 < trimmed.len()
    {
        trimmed = &trimmed[slash_pos + 1..];
    }
    if trimmed.len() > 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".exe") {
        trimmed = &trimmed[..trimmed.len() - 4];
    }
    if let Some(dot_pos) = trimmed.rfind('.')
        && dot_pos + 1 < trimmed.len()
    {
        trimmed = &trimmed[dot_pos + 1..];
    }
    collapse_single_line(trimmed, MAX_APP_CHARS_U16)
}

/// Returns `true` for V-Notch's own notifications so they never trigger recursive banners.
#[must_use]
pub fn is_self_notification(app_id: &str, app_name: &str) -> bool {
    contains_ascii_icase(app_id, "v-notch")
        || contains_ascii_icase(app_id, "vnotch")
        || eq_icase(app_name, "v-notch")
        || eq_icase(app_name, "vnotch")
}

#[derive(Debug, Clone, Copy, Default)]
struct SeenEntry {
    notification_id: u32,
    content_hash: u64,
    timestamp_ms: i64,
    occupied: bool,
}

/// Input payload for [`SeenNotificationRing::evaluate_and_format`].
#[derive(Debug, Clone, Copy)]
pub struct NotificationEvalInput<'a> {
    /// Windows toast notification ID (`0` if synthetic).
    pub notification_id: u32,
    /// Notification creation timestamp in Unix milliseconds.
    pub creation_unix_ms: i64,
    /// Current wall-clock timestamp in Unix milliseconds.
    pub now_unix_ms: i64,
    /// AppUserModelID or executable path.
    pub app_id: &'a str,
    /// Display name reported by WinRT `AppDisplayInfo`.
    pub app_name: &'a str,
    /// Notification title text.
    pub title: &'a str,
    /// Notification body text.
    pub body: &'a str,
}

/// Result of filtering, normalizing, and deduplicating a notification.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationEvalResult {
    /// Whether the notification passed age, self-filter, and deduplication checks.
    pub accepted: bool,
    /// 64-bit FNV-1a content hash (`0` when rejected before hashing).
    pub content_hash: u64,
    /// Normalized display app name (`""` when rejected).
    pub normalized_app: String,
    /// Normalized notification title (`""` when rejected).
    pub normalized_title: String,
    /// Normalized notification body (`""` when rejected).
    pub normalized_body: String,
}

/// Inline 64-slot ring buffer deduplicating toast notifications by ID and 8-second content hash.
#[derive(Debug, Clone)]
pub struct SeenNotificationRing {
    ring: [SeenEntry; SEEN_RING_CAPACITY],
    write_index: usize,
    seeded_watermark_ms: i64,
}

impl Default for SeenNotificationRing {
    fn default() -> Self {
        Self::new()
    }
}

impl SeenNotificationRing {
    /// Creates an empty 64-slot deduplication ring.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            ring: [SeenEntry {
                notification_id: 0,
                content_hash: 0,
                timestamp_ms: 0,
                occupied: false,
            }; SEEN_RING_CAPACITY],
            write_index: 0,
            seeded_watermark_ms: 0,
        }
    }

    /// Clears all ring entries and seeded timestamps.
    pub fn reset(&mut self) {
        self.ring = [SeenEntry::default(); SEEN_RING_CAPACITY];
        self.write_index = 0;
        self.seeded_watermark_ms = 0;
    }

    /// Seeds an existing OS notification ID so startup does not replay old toasts.
    pub fn seed_existing_id(&mut self, notification_id: u32, creation_unix_ms: i64) {
        if creation_unix_ms > self.seeded_watermark_ms {
            self.seeded_watermark_ms = creation_unix_ms;
        }
        if notification_id == 0 {
            return;
        }
        if self
            .ring
            .iter()
            .any(|e| e.occupied && e.notification_id == notification_id)
        {
            return;
        }
        self.ring[self.write_index] = SeenEntry {
            notification_id,
            content_hash: 0,
            timestamp_ms: creation_unix_ms,
            occupied: true,
        };
        self.write_index = (self.write_index + 1) % SEEN_RING_CAPACITY;
    }

    /// Evaluates, normalizes, and deduplicates `input`, recording accepted items in the ring.
    pub fn evaluate_and_format(
        &mut self,
        input: NotificationEvalInput<'_>,
    ) -> NotificationEvalResult {
        if is_self_notification(input.app_id, input.app_name) || is_stale_notification(&input) {
            return NotificationEvalResult::default();
        }
        let (norm_app, norm_title, norm_body) = normalize_fields(input);
        if norm_title.is_empty() && norm_body.is_empty() {
            return NotificationEvalResult::default();
        }
        let content_hash = compute_notification_content_hash(&norm_app, &norm_title, &norm_body);
        let effective_time = if input.now_unix_ms > 0 {
            input.now_unix_ms
        } else {
            input.creation_unix_ms
        };
        if self.is_duplicate(input.notification_id, content_hash, effective_time) {
            return NotificationEvalResult::default();
        }
        self.record(input.notification_id, content_hash, effective_time);
        NotificationEvalResult {
            accepted: true,
            content_hash,
            normalized_app: norm_app,
            normalized_title: norm_title,
            normalized_body: norm_body,
        }
    }

    fn record(&mut self, notification_id: u32, content_hash: u64, effective_time: i64) {
        self.ring[self.write_index] = SeenEntry {
            notification_id,
            content_hash,
            timestamp_ms: effective_time,
            occupied: true,
        };
        self.write_index = (self.write_index + 1) % SEEN_RING_CAPACITY;
    }

    fn is_duplicate(&self, notification_id: u32, content_hash: u64, effective_time: i64) -> bool {
        self.ring.iter().any(|entry| {
            if !entry.occupied {
                return false;
            }
            if notification_id != 0 && entry.notification_id == notification_id {
                return true;
            }
            entry.content_hash == content_hash
                && effective_time >= entry.timestamp_ms
                && (effective_time - entry.timestamp_ms) <= DUPLICATE_CONTENT_WINDOW_MS
        })
    }
}

const fn is_stale_notification(input: &NotificationEvalInput<'_>) -> bool {
    input.creation_unix_ms > 0
        && input.now_unix_ms > input.creation_unix_ms
        && (input.now_unix_ms - input.creation_unix_ms) > MAX_NOTIFICATION_AGE_MS
}

fn strip_app_title_prefix(norm_app: &str, norm_title: &mut String, norm_body: &str) {
    if norm_app.is_empty() || norm_title.is_empty() {
        return;
    }
    if eq_icase(norm_title, norm_app) {
        if !norm_body.is_empty() {
            norm_title.clear();
        }
    } else if let Some(rem_raw) = strip_prefix_icase(norm_title, norm_app) {
        let rem = trim_unicode_ws(rem_raw);
        if let Some(first) = rem.chars().next()
            && matches!(first, ':' | '-' | '|' | '\u{2013}' | '\u{2014}')
        {
            let after = trim_unicode_ws(&rem[first.len_utf8()..]);
            if !after.is_empty() {
                let updated = after.to_owned();
                *norm_title = updated;
            }
        }
    }
}

fn normalize_fields(input: NotificationEvalInput<'_>) -> (String, String, String) {
    let mut norm_app = collapse_single_line(input.app_name, MAX_APP_CHARS_U16);
    if norm_app.is_empty() {
        norm_app = extract_friendly_app_name_from_aumid(input.app_id);
    }
    let mut norm_title = collapse_single_line(input.title, MAX_TITLE_CHARS_U16);
    let mut norm_body = normalize_body_text(input.body, MAX_BODY_CHARS_U16);

    strip_app_title_prefix(&norm_app, &mut norm_title, &norm_body);

    if norm_title.is_empty() && !norm_body.is_empty() {
        if let Some(nl) = norm_body.find('\n') {
            norm_body[..nl].clone_into(&mut norm_title);
            norm_body = norm_body[nl + 1..].to_owned();
        } else {
            norm_title = std::mem::take(&mut norm_body);
        }
    }

    if !norm_body.is_empty()
        && (eq_icase(&norm_body, &norm_title) || eq_icase(&norm_body, &norm_app))
    {
        norm_body.clear();
    }
    (norm_app, norm_title, norm_body)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn dedup_ring_evicts_after_64_items() {
        let mut ring = SeenNotificationRing::new();
        let now = 1_700_000_000_000i64;
        ring.seed_existing_id(777, now - 100);
        let dup = ring.evaluate_and_format(NotificationEvalInput {
            notification_id: 777,
            creation_unix_ms: now,
            now_unix_ms: now,
            app_id: "a",
            app_name: "Mail",
            title: "T",
            body: "B",
        });
        assert!(!dup.accepted);

        for i in 1000..1064u32 {
            let res = ring.evaluate_and_format(NotificationEvalInput {
                notification_id: i,
                creation_unix_ms: now + i64::from(i),
                now_unix_ms: now + i64::from(i),
                app_id: "a",
                app_name: "App",
                title: &format!("T{i}"),
                body: &format!("B{i}"),
            });
            assert!(res.accepted);
        }

        let evicted = ring.evaluate_and_format(NotificationEvalInput {
            notification_id: 777,
            creation_unix_ms: now + 2000,
            now_unix_ms: now + 2000,
            app_id: "a",
            app_name: "Mail",
            title: "Fresh",
            body: "",
        });
        assert!(evicted.accepted);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn normalized_texts_never_exceed_u16_bounds(s in "\\PC*") {
            let line = collapse_single_line(&s, MAX_TITLE_CHARS_U16);
            let u16_count: usize = line.chars().map(char::len_utf16).sum();
            prop_assert!(u16_count <= MAX_TITLE_CHARS_U16);

            let body = normalize_body_text(&s, MAX_BODY_CHARS_U16);
            let body_u16: usize = body.chars().map(char::len_utf16).sum();
            prop_assert!(body_u16 <= MAX_BODY_CHARS_U16);
            prop_assert!(body.matches('\n').count() <= 1);
        }
    }
}
