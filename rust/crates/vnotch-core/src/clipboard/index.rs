//! In-memory deduplicating index, bounded LRU `SearchTextCache`, batch search, and prune planner.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, VecDeque};

use zeroize::Zeroizing;

use super::model::{ClipboardEntry, ClipboardKind, ClipboardLabel, EntryId};

/// Computes 64-bit FNV-1a hash (`CBF29CE484222325` offset, `1099511628211` prime).
#[must_use]
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 14_695_981_039_346_656_037_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(1_099_511_628_211_u64);
    }
    hash
}

/// Parsed category filter tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryFilter {
    /// Non-personal, non-archived items.
    All,
    /// Non-personal archived items.
    Archive,
    /// Non-personal pinned items.
    Pin,
    /// Personal vault items.
    Personal,
    /// `ClipboardKind::Text` items.
    Text,
    /// `ClipboardKind::Code` items.
    Code,
    /// `ClipboardKind::Link` items.
    Link,
    /// `ClipboardKind::Image` items.
    Image,
    /// `ClipboardKind::Color` items.
    Color,
    /// `ClipboardKind::File` items.
    File,
    /// Custom label or auto-group filter.
    CustomGroup,
}

/// Parses a category string case-insensitively (`All`, `Archive`, `Pin`/`Pinned`, etc.).
#[must_use]
pub fn parse_category_filter(category: &str) -> CategoryFilter {
    if category.is_empty() || category.eq_ignore_ascii_case("all") {
        CategoryFilter::All
    } else if category.eq_ignore_ascii_case("archive") {
        CategoryFilter::Archive
    } else if category.eq_ignore_ascii_case("pin") || category.eq_ignore_ascii_case("pinned") {
        CategoryFilter::Pin
    } else if category.eq_ignore_ascii_case("personal") {
        CategoryFilter::Personal
    } else if category.eq_ignore_ascii_case("text") {
        CategoryFilter::Text
    } else if category.eq_ignore_ascii_case("code") {
        CategoryFilter::Code
    } else if category.eq_ignore_ascii_case("link") || category.eq_ignore_ascii_case("links") {
        CategoryFilter::Link
    } else if category.eq_ignore_ascii_case("image") || category.eq_ignore_ascii_case("images") {
        CategoryFilter::Image
    } else if category.eq_ignore_ascii_case("color") || category.eq_ignore_ascii_case("colors") {
        CategoryFilter::Color
    } else if category.eq_ignore_ascii_case("file") || category.eq_ignore_ascii_case("files") {
        CategoryFilter::File
    } else {
        CategoryFilter::CustomGroup
    }
}

/// Input parameters for [`matches_parsed_category`].
#[derive(Debug, Clone, Copy)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors entry category membership flags"
)]
pub struct CategoryMatchInput {
    /// Entry belongs to Personal vault.
    pub is_personal: bool,
    /// Entry is archived.
    pub is_archived: bool,
    /// Entry is pinned.
    pub is_pinned: bool,
    /// Entry [`ClipboardKind`](super::model::ClipboardKind) discriminant.
    pub kind: i32,
    /// Include archived items for kind/group categories.
    pub include_archived: bool,
    /// Parsed category filter.
    pub filter: CategoryFilter,
}

/// Core category check (`1 = match`, `0 = no match`, `-1 = check entry.groups`).
#[must_use]
pub const fn matches_parsed_category(input: CategoryMatchInput) -> i32 {
    let flag = match input.filter {
        CategoryFilter::All => !input.is_personal && !input.is_archived,
        CategoryFilter::Archive => input.is_archived && !input.is_personal,
        CategoryFilter::Pin => input.is_pinned && !input.is_personal,
        CategoryFilter::Personal => input.is_personal,
        CategoryFilter::Text => (input.include_archived || !input.is_archived) && input.kind == 0,
        CategoryFilter::Code => (input.include_archived || !input.is_archived) && input.kind == 1,
        CategoryFilter::Link => (input.include_archived || !input.is_archived) && input.kind == 2,
        CategoryFilter::Image => (input.include_archived || !input.is_archived) && input.kind == 3,
        CategoryFilter::Color => (input.include_archived || !input.is_archived) && input.kind == 4,
        CategoryFilter::File => (input.include_archived || !input.is_archived) && input.kind == 5,
        CategoryFilter::CustomGroup => {
            return if input.include_archived || !input.is_archived {
                -1
            } else {
                0
            };
        }
    };
    if flag { 1 } else { 0 }
}

/// Evaluates whether `entry` belongs to `category`.
#[must_use]
pub fn matches_category(entry: &ClipboardEntry, category: &str, include_archived: bool) -> bool {
    let filter = parse_category_filter(category);
    let res = matches_parsed_category(CategoryMatchInput {
        is_personal: entry.is_personal,
        is_archived: entry.is_archived,
        is_pinned: entry.is_pinned,
        kind: entry.kind as i32,
        include_archived,
        filter,
    });
    if res > 0 {
        return true;
    }
    if res == 0 {
        return false;
    }
    entry.groups.iter().any(|g| equals_icase(g, category))
}

/// Case-insensitive ordinal string equality (ASCII fast-path + Unicode fallback).
#[must_use]
pub fn equals_icase(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

/// Case-insensitive ordinal substring check (ASCII fast-path + Unicode fallback).
#[must_use]
pub fn contains_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.len() < needle.len() && haystack.is_ascii() && needle.is_ascii() {
        return false;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        return contains_ascii_icase(haystack.as_bytes(), needle.as_bytes());
    }
    let h_low = haystack.to_lowercase();
    let n_low = needle.to_lowercase();
    h_low.contains(&n_low)
}

fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.len() == 1 {
        let target = needle[0].to_ascii_lowercase();
        return haystack.iter().any(|b| b.to_ascii_lowercase() == target);
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

/// Splits `query` on ASCII spaces, trims Unicode whitespace per token, up to 256 tokens.
#[must_use]
pub fn tokenize_query(query: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let bytes = query.as_bytes();
    while i < bytes.len() && tokens.len() < 256 {
        while i < bytes.len() && bytes[i] == b' ' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let mut end = i;
        while end < bytes.len() && bytes[end] != b' ' {
            end += 1;
        }
        let tok = query[i..end].trim();
        if !tok.is_empty() {
            tokens.push(tok);
        }
        i = end + 1;
    }
    tokens
}

/// Result of matching one entry against a search query & category.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SearchMatchOutcome {
    /// Entry does not match.
    NoMatch = 0,
    /// Entry matches using metadata/cached text.
    Match = 1,
    /// Non-sensitive entry matched category/prior tokens and needs full-text inspection.
    NeedsFullText = 2,
}

/// Input parameters for [`evaluate_entry_search`].
pub struct SearchEvalInput<'a> {
    /// Entry metadata.
    pub entry: &'a ClipboardEntry,
    /// Optional resolved full text (`None` when deferred).
    pub full_text: Option<&'a str>,
    /// Label catalog snapshot.
    pub labels: &'a [ClipboardLabel],
    /// Pre-tokenized query terms.
    pub tokens: &'a [&'a str],
    /// Active category string.
    pub category: &'a str,
    /// Parsed active category filter.
    pub category_filter: CategoryFilter,
    /// Whether searching the Personal vault tab.
    pub personal: bool,
}

/// Evaluates whether `input.entry` matches the active category and tokenized search query.
#[must_use]
pub fn evaluate_entry_search(input: &SearchEvalInput<'_>) -> SearchMatchOutcome {
    let e = input.entry;
    if e.is_personal != input.personal
        || !entry_in_category(e, input.category_filter, input.category, false)
    {
        return SearchMatchOutcome::NoMatch;
    }
    let mut outcome = SearchMatchOutcome::Match;
    for &token in input.tokens {
        if let Some(cat_tok) = token.strip_prefix('@') {
            if !entry_in_category(e, parse_category_filter(cat_tok), cat_tok, true) {
                return SearchMatchOutcome::NoMatch;
            }
            continue;
        }
        if entry_matches_metadata_or_group(e, input.labels, token) {
            continue;
        }
        if e.is_sensitive {
            return SearchMatchOutcome::NoMatch;
        }
        match input.full_text {
            None => outcome = SearchMatchOutcome::NeedsFullText,
            Some(ft) => {
                if !contains_icase(ft, token) {
                    return SearchMatchOutcome::NoMatch;
                }
            }
        }
    }
    outcome
}

fn entry_in_category(
    e: &ClipboardEntry,
    filter: CategoryFilter,
    raw: &str,
    include_archived: bool,
) -> bool {
    let res = matches_parsed_category(CategoryMatchInput {
        is_personal: e.is_personal,
        is_archived: e.is_archived,
        is_pinned: e.is_pinned,
        kind: e.kind as i32,
        include_archived,
        filter,
    });
    if res >= 0 {
        return res != 0;
    }
    e.groups.iter().any(|g| equals_icase(g, raw))
}

fn entry_matches_metadata_or_group(
    e: &ClipboardEntry,
    labels: &[ClipboardLabel],
    token: &str,
) -> bool {
    if !e.is_sensitive && (contains_icase(&e.title, token) || contains_icase(&e.preview, token)) {
        return true;
    }
    if contains_icase(&e.source_app, token) {
        return true;
    }
    for g in &e.groups {
        if contains_icase(g, token) {
            return true;
        }
        if let Some(lbl) = labels.iter().find(|l| equals_icase(g, &l.id))
            && contains_icase(&lbl.name, token)
        {
            return true;
        }
    }
    false
}

/// Candidate row for [`plan_prune`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneCandidate {
    /// Caller index.
    pub entry_index: i32,
    /// True if stored in Personal vault.
    pub is_personal: bool,
    /// True if pinned.
    pub is_pinned: bool,
    /// True if archived.
    pub is_archived: bool,
    /// Capture timestamp in UTC ticks.
    pub copied_utc_ticks: i64,
    /// Payload size in bytes.
    pub byte_size: i64,
}

/// Deterministic eviction plan produced by [`plan_prune`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PrunePlan {
    /// Indices of entries older than `cutoff_utc_ticks`.
    pub expired_indices: Vec<i32>,
    /// Indices of active unpinned entries sorted oldest-first for quota eviction.
    pub evict_candidate_indices: Vec<i32>,
    /// Total active unpinned byte count before eviction.
    pub total_active_bytes: i64,
}

/// Computes expired and oldest-first eviction candidate indices matching `ClipboardHistoryStore.cpp:174-249`.
#[must_use]
pub fn plan_prune(
    candidates: &[PruneCandidate],
    cutoff_utc_ticks: i64,
    max_unpinned_entries: i32,
    max_unpinned_bytes: i64,
) -> PrunePlan {
    let (expired, mut active_indices, active_bytes) =
        partition_prune_candidates(candidates, cutoff_utc_ticks);
    let active_count = i32::try_from(active_indices.len()).unwrap_or(i32::MAX);
    if expired.is_empty()
        && active_count <= max_unpinned_entries.max(0)
        && active_bytes <= max_unpinned_bytes.max(0)
    {
        return PrunePlan {
            total_active_bytes: active_bytes,
            ..PrunePlan::default()
        };
    }
    active_indices.sort_by(|&a, &b| {
        candidates[a]
            .copied_utc_ticks
            .cmp(&candidates[b].copied_utc_ticks)
            .then_with(|| a.cmp(&b))
    });
    let evict_candidate_indices = active_indices
        .into_iter()
        .map(|i| candidates[i].entry_index)
        .collect();
    PrunePlan {
        expired_indices: expired,
        evict_candidate_indices,
        total_active_bytes: active_bytes,
    }
}

fn partition_prune_candidates(
    candidates: &[PruneCandidate],
    cutoff_utc_ticks: i64,
) -> (Vec<i32>, Vec<usize>, i64) {
    let mut expired = Vec::new();
    let mut active_indices = Vec::new();
    let mut active_bytes = 0i64;
    for (idx, c) in candidates.iter().enumerate() {
        if c.is_personal || c.is_pinned || c.is_archived {
            continue;
        }
        if c.copied_utc_ticks < cutoff_utc_ticks {
            expired.push(c.entry_index);
        } else {
            active_indices.push(idx);
            active_bytes = active_bytes.saturating_add(c.byte_size.max(0));
        }
    }
    (expired, active_indices, active_bytes)
}

/// Sensitive auto-expiry action (`0 = Keep`, `1 = Protected`, `2 = Expired`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum SensitiveExpiryAction {
    /// Keep marker and entry.
    Keep = 0,
    /// Remove marker only (protected by pin/archive/personal).
    Protected = 1,
    /// Delete entry, directory, and marker.
    Expired = 2,
}

/// Input state for [`evaluate_sensitive_expiry`].
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors exact 8-flag state evaluation"
)]
pub struct SensitiveExpiryInput {
    /// Entry exists in store or on disk.
    pub has_entry: bool,
    /// Entry is pinned.
    pub is_pinned: bool,
    /// Entry is archived.
    pub is_archived: bool,
    /// Entry is personal.
    pub is_personal: bool,
    /// Personal directory exists for this GUID.
    pub has_personal_dir: bool,
    /// Marker file parsed valid UTC ticks.
    pub ticks_valid: bool,
    /// Marker UTC ticks.
    pub marker_ticks: i64,
    /// Expiry cutoff UTC ticks (`now - ttl`).
    pub expiry_cutoff_ticks: i64,
}

/// Evaluates sensitive expiry action for a marker (`ClipboardHistoryStore.cpp:251-267`).
#[must_use]
pub const fn evaluate_sensitive_expiry(input: &SensitiveExpiryInput) -> SensitiveExpiryAction {
    if (input.has_entry && (input.is_pinned || input.is_archived || input.is_personal))
        || input.has_personal_dir
    {
        return SensitiveExpiryAction::Protected;
    }
    if !input.ticks_valid || input.marker_ticks > input.expiry_cutoff_ticks {
        return SensitiveExpiryAction::Keep;
    }
    SensitiveExpiryAction::Expired
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FingerprintKey {
    personal: bool,
    value: Zeroizing<String>,
}

impl std::hash::Hash for FingerprintKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.personal.hash(state);
        self.value.as_str().hash(state);
    }
}

/// Unified in-memory clipboard entry index with fingerprint dedup and descending time order.
#[derive(Debug, Default)]
pub struct ClipboardIndex {
    entries: HashMap<EntryId, ClipboardEntry>,
    fingerprints: HashMap<FingerprintKey, Vec<EntryId>>,
    ordered: BTreeSet<(Reverse<i64>, EntryId)>,
}

impl ClipboardIndex {
    /// Creates an empty index.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of indexed entries (public + unlocked personal).
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Inserts or updates `entry`, maintaining sort order and `Zeroizing` fingerprint map.
    pub fn put(&mut self, entry: ClipboardEntry) {
        if let Some(old) = self.entries.remove(&entry.id) {
            self.ordered.remove(&(Reverse(old.copied_utc.0), old.id));
            self.unlink_fingerprint(old.is_personal, &old.fingerprint, old.id);
        }
        let id = entry.id;
        let ticks = entry.copied_utc.0;
        let fp_key = FingerprintKey {
            personal: entry.is_personal,
            value: Zeroizing::new(entry.fingerprint.clone()),
        };
        self.ordered.insert((Reverse(ticks), id));
        self.fingerprints.entry(fp_key).or_default().push(id);
        self.entries.insert(id, entry);
    }

    /// Removes `id` and returns the removed entry, scrubbing its fingerprint slot.
    pub fn remove(&mut self, id: EntryId) -> Option<ClipboardEntry> {
        let old = self.entries.remove(&id)?;
        self.ordered.remove(&(Reverse(old.copied_utc.0), old.id));
        self.unlink_fingerprint(old.is_personal, &old.fingerprint, old.id);
        Some(old)
    }

    fn unlink_fingerprint(&mut self, personal: bool, fp: &str, id: EntryId) {
        let key = FingerprintKey {
            personal,
            value: Zeroizing::new(fp.to_owned()),
        };
        if let Some(vec) = self.fingerprints.get_mut(&key) {
            vec.retain(|&x| x != id);
            if vec.is_empty() {
                self.fingerprints.remove(&key);
            }
        }
    }

    /// Looks up an entry by [`EntryId`].
    #[must_use]
    pub fn get(&self, id: EntryId) -> Option<&ClipboardEntry> {
        self.entries.get(&id)
    }

    /// Finds the newest duplicate entry matching `(fingerprint, personal)`.
    #[must_use]
    pub fn find_duplicate(&self, fingerprint: &str, personal: bool) -> Option<&ClipboardEntry> {
        let key = FingerprintKey {
            personal,
            value: Zeroizing::new(fingerprint.to_owned()),
        };
        let ids = self.fingerprints.get(&key)?;
        ids.iter()
            .filter_map(|id| self.entries.get(id))
            .max_by_key(|e| e.copied_utc.0)
    }

    /// Iterates all indexed entries in descending `(copied_utc_ticks, id)` search order.
    pub fn iter_ordered(&self) -> impl Iterator<Item = &ClipboardEntry> {
        self.ordered
            .iter()
            .filter_map(|&(_, id)| self.entries.get(&id))
    }

    /// Returns a snapshot of public (`personal == false`) or personal (`personal == true`) entries.
    #[must_use]
    pub fn snapshot(&self, personal: bool) -> Vec<ClipboardEntry> {
        self.iter_ordered()
            .filter(|e| e.is_personal == personal)
            .cloned()
            .collect()
    }

    /// Removes all `is_personal == true` entries and returns their IDs.
    pub fn clear_personal(&mut self) -> Vec<EntryId> {
        let ids: Vec<EntryId> = self
            .entries
            .values()
            .filter(|e| e.is_personal)
            .map(|e| e.id)
            .collect();
        for &id in &ids {
            let _ = self.remove(id);
        }
        ids
    }

    /// Computes non-zero category counts for public entries (`ClipboardHistoryStore.GetCategoryCounts`).
    #[must_use]
    pub fn category_counts(&self) -> Vec<(String, i32)> {
        let mut counts: HashMap<String, i32> = HashMap::new();
        for entry in self.entries.values() {
            if entry.is_personal {
                continue;
            }
            if entry.is_archived {
                inc_count(&mut counts, "Archive");
            } else {
                inc_count(&mut counts, "All");
            }
            if entry.is_pinned {
                inc_count(&mut counts, "Pin");
            }
            if !entry.is_archived {
                let kind_key = match entry.kind {
                    ClipboardKind::Text => "Text",
                    ClipboardKind::Code => "Code",
                    ClipboardKind::Link => "Links",
                    ClipboardKind::Image => "Images",
                    ClipboardKind::Color => "Colors",
                    ClipboardKind::File => "Files",
                };
                inc_count(&mut counts, kind_key);
                for g in &entry.groups {
                    inc_count_icase(&mut counts, g);
                }
            }
        }
        let mut out: Vec<(String, i32)> = counts.into_iter().collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

fn inc_count(map: &mut HashMap<String, i32>, key: &str) {
    *map.entry(key.to_owned()).or_insert(0) += 1;
}

fn inc_count_icase(map: &mut HashMap<String, i32>, key: &str) {
    if let Some(existing) = map.keys().find(|k| equals_icase(k, key)).cloned() {
        if let Some(v) = map.get_mut(&existing) {
            *v += 1;
        }
    } else {
        map.insert(key.to_owned(), 1);
    }
}

/// Bounded LRU cache for non-sensitive entry full text (`ClipboardSearchTextCache.cs` parity).
#[derive(Debug)]
pub struct SearchTextCache {
    max_characters: usize,
    max_entries: usize,
    characters: usize,
    items: HashMap<EntryId, Zeroizing<String>>,
    recent: VecDeque<EntryId>,
}

impl Default for SearchTextCache {
    fn default() -> Self {
        Self::new(2 * 1024 * 1024, 2048)
    }
}

impl SearchTextCache {
    /// Creates a bounded LRU cache with `max_characters` (UTF-16 units) and `max_entries`.
    #[must_use]
    pub fn new(max_characters: usize, max_entries: usize) -> Self {
        Self {
            max_characters,
            max_entries,
            characters: 0,
            items: HashMap::new(),
            recent: VecDeque::new(),
        }
    }

    /// Looks up cached full text without mutating LRU order.
    #[must_use]
    pub fn peek(&self, id: EntryId) -> Option<&str> {
        self.items.get(&id).map(|s| s.as_str())
    }

    /// Looks up cached full text and promotes `id` to MRU.
    pub fn try_get(&mut self, id: EntryId) -> Option<&str> {
        if !self.items.contains_key(&id) {
            return None;
        }
        self.recent.retain(|&x| x != id);
        self.recent.push_back(id);
        self.items.get(&id).map(|s| s.as_str())
    }

    /// Inserts or replaces cached text for `id`, evicting LRU entries to obey budgets.
    pub fn set(&mut self, id: EntryId, text: &str) {
        self.remove(id);
        let char_len = text.encode_utf16().count();
        if char_len > self.max_characters || self.max_entries == 0 {
            return;
        }
        while (self.characters > self.max_characters - char_len
            || self.items.len() >= self.max_entries)
            && let Some(oldest) = self.recent.front().copied()
        {
            self.remove(oldest);
        }
        self.recent.push_back(id);
        self.items.insert(id, Zeroizing::new(text.to_owned()));
        self.characters += char_len;
    }

    /// Removes `id` and zeroes its cached string.
    pub fn remove(&mut self, id: EntryId) {
        if let Some(old) = self.items.remove(&id) {
            self.recent.retain(|&x| x != id);
            self.characters = self.characters.saturating_sub(old.encode_utf16().count());
        }
    }

    /// Clears all cached strings and zeroes memory.
    pub fn clear(&mut self) {
        self.items.clear();
        self.recent.clear();
        self.characters = 0;
    }

    /// Trims cache down to `character_budget` and `entry_budget`.
    pub fn trim(&mut self, character_budget: usize, entry_budget: usize) {
        while (self.characters > character_budget || self.items.len() > entry_budget)
            && let Some(oldest) = self.recent.front().copied()
        {
            self.remove(oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::model::UtcTicks;

    #[test]
    fn fnv1a_and_index_dedup_and_cache_lru() {
        assert_eq!(format!("{:016X}", fnv1a_64(b"")), "CBF29CE484222325");
        assert_eq!(format!("{:016X}", fnv1a_64(b"a")), "AF63DC4C8601EC8C");
        assert_eq!(format!("{:016X}", fnv1a_64(b"foobar")), "85944171F73967E8");

        let id1 = EntryId::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
        let id2 = EntryId::parse_str("00000000-0000-0000-0000-000000000002").unwrap();
        let mut idx = ClipboardIndex::new();
        idx.put(ClipboardEntry {
            id: id1,
            fingerprint: "fp-alpha".to_owned(),
            copied_utc: UtcTicks(1000),
            ..ClipboardEntry::default()
        });
        idx.put(ClipboardEntry {
            id: id2,
            fingerprint: "fp-alpha".to_owned(),
            copied_utc: UtcTicks(2000),
            ..ClipboardEntry::default()
        });
        assert_eq!(idx.find_duplicate("fp-alpha", false).unwrap().id, id2);
        idx.remove(id2);
        assert_eq!(idx.find_duplicate("fp-alpha", false).unwrap().id, id1);

        let mut cache = SearchTextCache::new(10, 2);
        cache.set(id1, "12345");
        cache.set(id2, "67890");
        assert_eq!(cache.try_get(id1), Some("12345"));
        let id3 = EntryId::parse_str("00000000-0000-0000-0000-000000000003").unwrap();
        cache.set(id3, "abcde");
        assert!(cache.try_get(id2).is_none());
        assert_eq!(cache.try_get(id1), Some("12345"));
    }
}
