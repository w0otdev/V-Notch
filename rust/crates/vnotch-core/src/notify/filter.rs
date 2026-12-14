//! App notification filtering, text normalization, and 64-entry FNV-1a deduplication ring.

use serde::{Deserialize, Serialize};

/// Inline capacity of the deduplication ring (`64` slots, zero heap allocations).
pub const SEEN_RING_CAPACITY: usize = 64;

/// Content deduplication time window in milliseconds (`8 s`).
pub const DUPLICATE_CONTENT_WINDOW_MS: i64 = 8_000;

/// Maximum notification age accepted from Windows `UserNotificationListener` (`30 s`).
pub const MAX_NOTIFICATION_AGE_MS: i64 = 30_000;

const MAX_APP_CHARS_U16: usize = 48;
const ASCII_SCRATCH_BYTES: usize = 220;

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
fn mix_hash_text(mut hash: u64, text: &str) -> u64 {
    const PRIME: u64 = 1_099_511_628_211;
    const PRIME_SQ: u64 = PRIME.wrapping_mul(PRIME);
    if text.is_ascii() {
        for &b in text.as_bytes() {
            hash ^= u64::from(b.to_ascii_lowercase());
            hash = hash.wrapping_mul(PRIME_SQ);
        }
    } else {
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
    }
    (hash ^ 0xFF).wrapping_mul(PRIME)
}

/// Computes the 64-bit FNV-1a case-folded UTF-16LE content hash over `(app, title, body)`.
#[must_use]
pub fn compute_notification_content_hash(app: &str, title: &str, body: &str) -> u64 {
    const OFFSET_BASIS: u64 = 14_695_981_039_346_656_037;
    let h = mix_hash_text(OFFSET_BASIS, app);
    let h = mix_hash_text(h, title);
    mix_hash_text(h, body)
}

#[inline]
const fn is_ascii_ws_byte(b: u8) -> bool {
    matches!(b, b'\t'..=b'\r' | b' ')
}

fn is_clean_single_line_ascii(bytes: &[u8]) -> bool {
    if bytes.is_empty() || is_ascii_ws_byte(bytes[0]) || is_ascii_ws_byte(bytes[bytes.len() - 1]) {
        return false;
    }
    let mut prev_space = false;
    for &b in bytes {
        if b > b' ' {
            prev_space = false;
        } else if b == b' ' {
            if prev_space {
                return false;
            }
            prev_space = true;
        } else if is_ascii_ws_byte(b) {
            return false;
        } else {
            prev_space = false;
        }
    }
    true
}

fn collapse_ascii_single_line_into(input: &str, cap: usize, out: &mut String) {
    let bytes = input.as_bytes();
    if bytes.len() <= cap && is_clean_single_line_ascii(bytes) {
        out.push_str(input);
        return;
    }
    let mut buf = [0u8; ASCII_SCRATCH_BYTES];
    let mut len = 0usize;
    let mut pending_space = false;
    for &b in bytes {
        if is_ascii_ws_byte(b) {
            if len > 0 {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            if len + 1 >= cap {
                break;
            }
            buf[len] = b' ';
            len += 1;
            pending_space = false;
        }
        if len >= cap {
            break;
        }
        buf[len] = b;
        len += 1;
    }
    if let Ok(s) = std::str::from_utf8(&buf[..len]) {
        out.push_str(s);
    }
}

/// Collapses runs of whitespace/newlines into single ASCII spaces, writing into `out`.
pub fn collapse_single_line_into(input: &str, max_u16_units: usize, out: &mut String) {
    out.clear();
    if max_u16_units <= ASCII_SCRATCH_BYTES && input.is_ascii() {
        collapse_ascii_single_line_into(input, max_u16_units, out);
        return;
    }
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
}

/// Collapses runs of whitespace/newlines into single ASCII spaces bounded to `max_u16_units`.
#[must_use]
pub fn collapse_single_line(input: &str, max_u16_units: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_u16_units));
    collapse_single_line_into(input, max_u16_units, &mut out);
    out
}

#[derive(Default)]
struct BodyNormState {
    u16_len: usize,
    pending_space: bool,
    pending_newline: bool,
}

impl BodyNormState {
    fn flush_sep(&mut self, out: &mut String, max_u16: usize) -> bool {
        if self.pending_newline || self.pending_space {
            if self.u16_len + 1 >= max_u16 {
                return false;
            }
            out.push(if self.pending_newline { '\n' } else { ' ' });
            self.u16_len += 1;
            self.pending_newline = false;
            self.pending_space = false;
        }
        true
    }
}

struct AsciiBodyBuf {
    buf: [u8; ASCII_SCRATCH_BYTES],
    len: usize,
    pending_space: bool,
    pending_nl: bool,
}

impl AsciiBodyBuf {
    const fn new() -> Self {
        Self {
            buf: [0u8; ASCII_SCRATCH_BYTES],
            len: 0,
            pending_space: false,
            pending_nl: false,
        }
    }
    #[inline]
    fn push_byte(&mut self, b: u8, cap: usize) -> bool {
        if self.pending_nl || self.pending_space {
            if self.len + 1 >= cap {
                return false;
            }
            self.buf[self.len] = if self.pending_nl { b'\n' } else { b' ' };
            self.len += 1;
            self.pending_nl = false;
            self.pending_space = false;
        }
        if self.len >= cap {
            return false;
        }
        self.buf[self.len] = b;
        self.len += 1;
        true
    }
}

fn normalize_ascii_body_into(bytes: &[u8], cap: usize, out: &mut String) {
    let mut st = AsciiBodyBuf::new();
    let mut i = 0usize;
    while let Some(&b) = bytes.get(i) {
        if b > b' ' {
            if !st.push_byte(b, cap) {
                break;
            }
        } else if matches!(b, b'\r' | b'\n') {
            if st.len > 0 {
                st.pending_nl = true;
                st.pending_space = false;
            }
            if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
        } else if is_ascii_ws_byte(b) {
            if st.len > 0 && !st.pending_nl {
                st.pending_space = true;
            }
        } else if !st.push_byte(b, cap) {
            break;
        }
        i += 1;
    }
    if let Ok(s) = std::str::from_utf8(&st.buf[..st.len]) {
        out.push_str(s);
    }
}

/// Preserves explicit line breaks between non-empty lines of notification text.
pub fn normalize_body_text_into(input: &str, max_u16_units: usize, out: &mut String) {
    out.clear();
    if max_u16_units <= ASCII_SCRATCH_BYTES && input.is_ascii() {
        normalize_ascii_body_into(input.as_bytes(), max_u16_units, out);
        return;
    }
    let mut st = BodyNormState::default();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if matches!(ch, '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}') {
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
        if !st.flush_sep(out, max_u16_units) {
            break;
        }
        let clen = ch.len_utf16();
        if st.u16_len + clen > max_u16_units {
            break;
        }
        out.push(ch);
        st.u16_len += clen;
    }
}

/// Normalizes whitespace and collapses consecutive blank lines into a single break.
#[must_use]
pub fn normalize_body_text(input: &str, max_u16_units: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_u16_units));
    normalize_body_text_into(input, max_u16_units, &mut out);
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
    if trimmed.len() > 4 && trimmed.as_bytes()[trimmed.len() - 4..].eq_ignore_ascii_case(b".exe") {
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
    let may_match_id = memchr::memchr2(b'v', b'V', app_id.as_bytes()).is_some()
        && (contains_ascii_icase(app_id, "v-notch") || contains_ascii_icase(app_id, "vnotch"));
    may_match_id || eq_icase(app_name, "v-notch") || eq_icase(app_name, "vnotch")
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

/// Inline 64-slot `SoA` ring buffer deduplicating toast notifications by ID and 8-second content hash.
#[derive(Debug, Clone)]
pub struct SeenNotificationRing {
    ids: [u32; SEEN_RING_CAPACITY],
    hashes: [u64; SEEN_RING_CAPACITY],
    timestamps_ms: [i64; SEEN_RING_CAPACITY],
    count: usize,
    write_index: usize,
    seeded_watermark_ms: i64,
}

impl Default for SeenNotificationRing {
    fn default() -> Self {
        Self::new()
    }
}

/// Reusable scratch buffers for zero-allocation [`SeenNotificationRing::evaluate_and_format_into`].
#[derive(Debug, Clone, Default)]
pub struct NotificationEvalScratch {
    /// Normalized display app name.
    pub app: String,
    /// Normalized notification title.
    pub title: String,
    /// Normalized notification body.
    pub body: String,
}

impl SeenNotificationRing {
    /// Creates an empty 64-slot deduplication ring.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            ids: [0; SEEN_RING_CAPACITY],
            hashes: [0; SEEN_RING_CAPACITY],
            timestamps_ms: [0; SEEN_RING_CAPACITY],
            count: 0,
            write_index: 0,
            seeded_watermark_ms: 0,
        }
    }

    /// Clears all ring entries and seeded timestamps.
    pub fn reset(&mut self) {
        self.ids = [0; SEEN_RING_CAPACITY];
        self.hashes = [0; SEEN_RING_CAPACITY];
        self.timestamps_ms = [0; SEEN_RING_CAPACITY];
        self.count = 0;
        self.write_index = 0;
        self.seeded_watermark_ms = 0;
    }

    /// Returns `true` when `notification_id` is already recorded in the deduplication ring.
    #[must_use]
    pub fn contains_id(&self, notification_id: u32) -> bool {
        notification_id != 0 && self.ids[..self.count].contains(&notification_id)
    }

    /// Seeds an existing OS notification ID so startup does not replay old toasts.
    pub fn seed_existing_id(&mut self, notification_id: u32, creation_unix_ms: i64) {
        if creation_unix_ms > self.seeded_watermark_ms {
            self.seeded_watermark_ms = creation_unix_ms;
        }
        if notification_id == 0 || self.ids[..self.count].contains(&notification_id) {
            return;
        }
        self.record(notification_id, 0, creation_unix_ms);
    }

    /// Evaluates, normalizes into reusable `out`, and deduplicates `input`.
    ///
    /// Returns `Some(content_hash)` when accepted, or `None` when filtered/deduplicated.
    pub fn evaluate_and_format_into(
        &mut self,
        input: NotificationEvalInput<'_>,
        out: &mut NotificationEvalScratch,
    ) -> Option<u64> {
        if is_self_notification(input.app_id, input.app_name)
            || is_stale_notification(&input)
            || (input.creation_unix_ms > 0 && input.creation_unix_ms <= self.seeded_watermark_ms)
        {
            out.app.clear();
            out.title.clear();
            out.body.clear();
            return None;
        }
        normalize_fields_into(input, out);
        if out.title.is_empty() && out.body.is_empty() {
            return None;
        }
        let content_hash = compute_notification_content_hash(&out.app, &out.title, &out.body);
        let effective_time = if input.now_unix_ms > 0 {
            input.now_unix_ms
        } else {
            input.creation_unix_ms
        };
        if self.is_duplicate(input.notification_id, content_hash, effective_time) {
            if input.notification_id != 0 && !self.contains_id(input.notification_id) {
                // Remember the rejected toast without extending the content window.
                self.record(input.notification_id, 0, effective_time);
            }
            return None;
        }
        self.record(input.notification_id, content_hash, effective_time);
        Some(content_hash)
    }

    /// Evaluates, normalizes, and deduplicates `input`, recording accepted items in the ring.
    pub fn evaluate_and_format(
        &mut self,
        input: NotificationEvalInput<'_>,
    ) -> NotificationEvalResult {
        let mut scratch = NotificationEvalScratch::default();
        let Some(content_hash) = self.evaluate_and_format_into(input, &mut scratch) else {
            return NotificationEvalResult::default();
        };
        NotificationEvalResult {
            accepted: true,
            content_hash,
            normalized_app: scratch.app,
            normalized_title: scratch.title,
            normalized_body: scratch.body,
        }
    }

    fn record(&mut self, notification_id: u32, content_hash: u64, effective_time: i64) {
        self.ids[self.write_index] = notification_id;
        self.hashes[self.write_index] = content_hash;
        self.timestamps_ms[self.write_index] = effective_time;
        self.write_index = (self.write_index + 1) % SEEN_RING_CAPACITY;
        if self.count < SEEN_RING_CAPACITY {
            self.count += 1;
        }
    }

    fn is_duplicate(&self, notification_id: u32, content_hash: u64, effective_time: i64) -> bool {
        let len = self.count;
        if notification_id != 0 && self.ids[..len].contains(&notification_id) {
            return true;
        }
        if !self.hashes[..len].contains(&content_hash) {
            return false;
        }
        for (idx, &h) in self.hashes[..len].iter().enumerate() {
            if h == content_hash
                && effective_time >= self.timestamps_ms[idx]
                && (effective_time - self.timestamps_ms[idx]) <= DUPLICATE_CONTENT_WINDOW_MS
            {
                return true;
            }
        }
        false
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
                let start = norm_title.len() - after.len();
                let keep_len = after.len();
                norm_title.drain(..start);
                norm_title.truncate(keep_len);
            }
        }
    }
}

fn normalize_fields_into(input: NotificationEvalInput<'_>, out: &mut NotificationEvalScratch) {
    collapse_single_line_into(input.app_name, MAX_APP_CHARS_U16, &mut out.app);
    if out.app.is_empty() {
        out.app = extract_friendly_app_name_from_aumid(input.app_id);
    }
    normalize_body_text_into(input.title, input.title.len(), &mut out.title);
    normalize_body_text_into(input.body, input.body.len(), &mut out.body);

    strip_app_title_prefix(&out.app, &mut out.title, &out.body);

    if out.title.is_empty() && !out.body.is_empty() {
        if let Some(nl) = out.body.find('\n') {
            out.title.push_str(&out.body[..nl]);
            out.body.drain(..=nl);
        } else {
            std::mem::swap(&mut out.title, &mut out.body);
            out.body.clear();
        }
    }

    if !out.body.is_empty() && (eq_icase(&out.body, &out.title) || eq_icase(&out.body, &out.app)) {
        out.body.clear();
    }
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
    fn long_notifications_keep_the_end_of_the_title_and_body() {
        let title = "Thông báo ".repeat(20) + "🔔";
        let body = "abcd ".repeat(100) + "last";
        let result = SeenNotificationRing::new().evaluate_and_format(NotificationEvalInput {
            notification_id: 1,
            creation_unix_ms: 1,
            now_unix_ms: 1,
            app_id: "app",
            app_name: "Mail",
            title: &title,
            body: &body,
        });
        assert_eq!(result.normalized_title, title);
        assert_eq!(result.normalized_body, body);
    }

    #[test]
    fn rejected_duplicate_stays_rejected_after_content_window() {
        let mut ring = SeenNotificationRing::new();
        let input = |id, now| NotificationEvalInput {
            notification_id: id,
            creation_unix_ms: i64::from(id) * 1000,
            now_unix_ms: now,
            app_id: "mail",
            app_name: "Mail",
            title: "Inbox",
            body: "Message",
        };
        assert!(ring.evaluate_and_format(input(1, 1000)).accepted);
        assert!(!ring.evaluate_and_format(input(2, 2000)).accepted);
        assert!(!ring.evaluate_and_format(input(2, 11000)).accepted);
        assert!(ring.evaluate_and_format(input(11, 11000)).accepted);
    }

    #[test]
    fn startup_watermark_excludes_evicted_seed_ids() {
        let mut ring = SeenNotificationRing::new();
        for id in 1..=80 {
            ring.seed_existing_id(id, 1000 + i64::from(id));
        }
        let result = ring.evaluate_and_format(NotificationEvalInput {
            notification_id: 1,
            creation_unix_ms: 1001,
            now_unix_ms: 1100,
            app_id: "mail",
            app_name: "Mail",
            title: "old",
            body: "",
        });
        assert!(!result.accepted);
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

    #[test]
    fn notification_lines_survive_normalization_and_title_promotion() {
        assert_eq!(
            normalize_body_text(" first\r\n \r\nsecond \n third\rlast ", 64),
            "first\nsecond\nthird\nlast"
        );
        let result = SeenNotificationRing::new().evaluate_and_format(NotificationEvalInput {
            notification_id: 1,
            creation_unix_ms: 1,
            now_unix_ms: 1,
            app_id: "app",
            app_name: "Mail",
            title: "Mail",
            body: "tin mới\r\nđã gửi\n\nđã nhận\u{2028}đã đọc",
        });
        assert_eq!(result.normalized_title, "tin mới");
        assert_eq!(result.normalized_body, "đã gửi\nđã nhận\nđã đọc");
    }

    #[test]
    fn multiline_toast_title_keeps_explicit_breaks() {
        let result = SeenNotificationRing::new().evaluate_and_format(NotificationEvalInput {
            notification_id: 1,
            creation_unix_ms: 1,
            now_unix_ms: 1,
            app_id: "app",
            app_name: "Mail",
            title: "Mail: first\r\nsecond\nthird",
            body: "",
        });
        assert_eq!(result.normalized_title, "first\nsecond\nthird");
    }

    #[test]
    fn vertical_tab_collapses_identically_in_ascii_and_unicode_paths() {
        assert_eq!(collapse_single_line("a\x0Bb", 64), "a b");
        assert_eq!(collapse_single_line("a\x0Bb\u{00A0}c", 64), "a b c");
        assert_eq!(normalize_body_text("a\x0Bb\nc", 64), "a b\nc");
        assert_eq!(normalize_body_text("a\x0Bb\nc\u{00A0}", 64), "a b\nc");
    }

    #[test]
    fn extract_friendly_app_name_handles_multibyte_utf8_near_exe_suffix_boundary() {
        assert_eq!(extract_friendly_app_name_from_aumid("a😀"), "a😀");
        assert_eq!(extract_friendly_app_name_from_aumid("😀.exe"), "😀");
        assert_eq!(extract_friendly_app_name_from_aumid(r"C:\Apps\a😀"), "a😀");
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn normalized_texts_never_exceed_u16_bounds(s in "\\PC*", limit in 0usize..400) {
            let line = collapse_single_line(&s, limit);
            let u16_count: usize = line.chars().map(char::len_utf16).sum();
            prop_assert!(u16_count <= limit);

            let body = normalize_body_text(&s, limit);
            let body_u16: usize = body.chars().map(char::len_utf16).sum();
            prop_assert!(body_u16 <= limit);
            prop_assert!(!body.contains("\n\n"));
            prop_assert!(!body.contains('\r'));
        }
    }
}
