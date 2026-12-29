//! In-memory deduplicating index, bounded LRU `SearchTextCache`, batch search, and prune planner.

use std::borrow::Borrow;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

use zeroize::{Zeroize, Zeroizing};

use super::model::{ClipboardEntry, ClipboardKind, ClipboardLabel, EntryId};
use super::tray_ui::{is_screenshot_entry, is_system_clipboard_host};

/// Fast non-cryptographic 64-bit Fx-style hasher for internal `EntryId`/fingerprint maps.
#[derive(Default)]
struct FastFxHasher(u64);

impl FastFxHasher {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    #[inline]
    fn add_word(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(Self::K);
    }
}

impl Hasher for FastFxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rem) = bytes.as_chunks::<8>();
        for &c in chunks {
            self.add_word(u64::from_le_bytes(c));
        }
        if !rem.is_empty() {
            let mut tail = 0u64;
            for (i, &b) in rem.iter().enumerate() {
                tail |= u64::from(b) << (i * 8);
            }
            self.add_word(tail);
        }
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add_word(i);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add_word(i as u64);
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastFxHasher>>;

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
    matches_entry_category(
        entry,
        parse_category_filter(category),
        category,
        include_archived,
    )
}

pub(crate) fn matches_entry_category(
    entry: &ClipboardEntry,
    filter: CategoryFilter,
    category: &str,
    include_archived: bool,
) -> bool {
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

/// Case-insensitive ordinal substring check (zero-alloc ASCII SIMD + zero-alloc Unicode folding).
#[must_use]
pub fn contains_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.is_ascii() {
        return haystack.len() >= needle.len()
            && contains_ascii_icase(haystack.as_bytes(), needle.as_bytes());
    }
    contains_unicode_icase(haystack, needle)
}

fn contains_unicode_icase(haystack: &str, needle: &str) -> bool {
    let mut folded = ['\0'; 64];
    let mut len = 0usize;
    for ch in needle.chars().flat_map(char::to_lowercase) {
        if len >= folded.len() {
            return haystack.to_lowercase().contains(&needle.to_lowercase());
        }
        folded[len] = ch;
        len += 1;
    }
    if len == 0 {
        return true;
    }
    let target = &folded[..len];
    haystack.char_indices().any(|(idx, ch)| {
        ch.to_lowercase().next() == Some(target[0]) && starts_with_folded(&haystack[idx..], target)
    })
}

fn starts_with_folded(s: &str, target: &[char]) -> bool {
    let mut iter = s.chars().flat_map(char::to_lowercase);
    for &expected in target {
        if iter.next() != Some(expected) {
            return false;
        }
    }
    true
}

fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    let nlen = needle.len();
    if nlen == 1 {
        let target = needle[0].to_ascii_lowercase();
        let upper = needle[0].to_ascii_uppercase();
        return memchr::memchr2(target, upper, haystack).is_some();
    }
    let n0_lo = needle[0].to_ascii_lowercase();
    let n0_hi = needle[0].to_ascii_uppercase();
    let last_off = nlen - 1;
    let last_byte = needle[last_off];
    let mid = &needle[1..last_off];
    let mut pos = 0usize;
    while pos + nlen <= haystack.len() {
        let Some(rel) = memchr::memchr2(n0_lo, n0_hi, &haystack[pos..=haystack.len() - nlen])
        else {
            return false;
        };
        let start = pos + rel;
        if haystack[start + last_off].eq_ignore_ascii_case(&last_byte)
            && haystack[start + 1..start + last_off].eq_ignore_ascii_case(mid)
        {
            return true;
        }
        pos = start + 1;
    }
    false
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
    if !e.is_sensitive && is_screenshot_entry(e) && contains_icase("Screenshot", token) {
        return true;
    }
    if !is_system_clipboard_host(&e.source_app, &e.source_executable)
        && contains_icase(&e.source_app, token)
    {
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

#[derive(Debug, Clone)]
struct SecretFp(Zeroizing<String>);

impl PartialEq for SecretFp {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Eq for SecretFp {}

impl std::hash::Hash for SecretFp {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.as_str().hash(state);
    }
}

impl Borrow<str> for SecretFp {
    fn borrow(&self) -> &str {
        self.0.as_str()
    }
}

/// Unified in-memory clipboard entry index with fingerprint dedup, descending time order, and `O(1)` category counts.
#[derive(Debug, Default)]
pub struct ClipboardIndex {
    entries: FastMap<EntryId, ClipboardEntry>,
    fingerprints: [FastMap<SecretFp, Vec<EntryId>>; 2],
    ordered: BTreeSet<(Reverse<i64>, EntryId)>,
    counts: FastMap<String, i32>,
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

    /// Inserts or updates `entry`, maintaining sort order, incremental category counts, and `Zeroizing` fingerprint map.
    pub fn put(&mut self, entry: ClipboardEntry) {
        if let Some(old) = self.entries.remove(&entry.id) {
            self.ordered.remove(&(Reverse(old.copied_utc.0), old.id));
            self.unlink_fingerprint(old.is_personal, &old.fingerprint, old.id);
            adjust_entry_counts(&mut self.counts, &old, -1);
        }
        adjust_entry_counts(&mut self.counts, &entry, 1);
        let id = entry.id;
        let ticks = entry.copied_utc.0;
        let bucket = usize::from(entry.is_personal);
        self.ordered.insert((Reverse(ticks), id));
        if let Some(vec) = self.fingerprints[bucket].get_mut(entry.fingerprint.as_str()) {
            vec.push(id);
        } else {
            let fp_key = SecretFp(Zeroizing::new(entry.fingerprint.clone()));
            self.fingerprints[bucket].insert(fp_key, vec![id]);
        }
        self.entries.insert(id, entry);
    }

    /// Removes `id` and returns the removed entry, updating counts and scrubbing its fingerprint slot.
    pub fn remove(&mut self, id: EntryId) -> Option<ClipboardEntry> {
        let old = self.entries.remove(&id)?;
        self.ordered.remove(&(Reverse(old.copied_utc.0), old.id));
        self.unlink_fingerprint(old.is_personal, &old.fingerprint, old.id);
        adjust_entry_counts(&mut self.counts, &old, -1);
        Some(old)
    }

    fn unlink_fingerprint(&mut self, personal: bool, fp: &str, id: EntryId) {
        let bucket = &mut self.fingerprints[usize::from(personal)];
        let remove_key = if let Some(vec) = bucket.get_mut(fp) {
            vec.retain(|&x| x != id);
            vec.is_empty()
        } else {
            false
        };
        if remove_key {
            bucket.remove(fp);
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
        let ids = self.fingerprints[usize::from(personal)].get(fingerprint)?;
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

    /// Returns sorted non-zero category counts for public entries in `O(K log K)` from incremental state.
    #[must_use]
    pub fn category_counts(&self) -> Vec<(String, i32)> {
        let mut out: Vec<(String, i32)> = self
            .counts
            .iter()
            .filter(|&(_, &v)| v > 0)
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

const fn kind_count_key(kind: ClipboardKind) -> &'static str {
    match kind {
        ClipboardKind::Text => "Text",
        ClipboardKind::Code => "Code",
        ClipboardKind::Link => "Links",
        ClipboardKind::Image => "Images",
        ClipboardKind::Color => "Colors",
        ClipboardKind::File => "Files",
    }
}

fn adjust_entry_counts(counts: &mut FastMap<String, i32>, entry: &ClipboardEntry, delta: i32) {
    if entry.is_personal {
        return;
    }
    let root_key = if entry.is_archived { "Archive" } else { "All" };
    adjust_exact_count(counts, root_key, delta);
    if entry.is_pinned {
        adjust_exact_count(counts, "Pin", delta);
    }
    if !entry.is_archived {
        adjust_exact_count(counts, kind_count_key(entry.kind), delta);
        for g in &entry.groups {
            adjust_icase_count(counts, g, delta);
        }
    }
}

fn adjust_exact_count(map: &mut FastMap<String, i32>, key: &str, delta: i32) {
    if let Some(v) = map.get_mut(key) {
        *v += delta;
        if *v <= 0 {
            map.remove(key);
        }
    } else if delta > 0 {
        map.insert(key.to_owned(), delta);
    }
}

fn adjust_icase_count(map: &mut FastMap<String, i32>, key: &str, delta: i32) {
    if map.contains_key(key) {
        adjust_exact_count(map, key, delta);
        return;
    }
    let existing = map.keys().find(|k| equals_icase(k, key)).cloned();
    if let Some(found) = existing {
        adjust_exact_count(map, &found, delta);
    } else if delta > 0 {
        map.insert(key.to_owned(), delta);
    }
}

#[derive(Debug)]
struct CacheNode {
    id: EntryId,
    text: Zeroizing<String>,
    char_len: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Bounded `O(1)` LRU cache for non-sensitive entry full text (`ClipboardSearchTextCache.cs` parity).
#[derive(Debug)]
pub struct SearchTextCache {
    max_characters: usize,
    max_entries: usize,
    characters: usize,
    map: FastMap<EntryId, usize>,
    nodes: Vec<CacheNode>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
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
            map: FastMap::default(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    /// Looks up cached full text without mutating LRU order.
    #[must_use]
    pub fn peek(&self, id: EntryId) -> Option<&str> {
        let &idx = self.map.get(&id)?;
        Some(self.nodes[idx].text.as_str())
    }

    /// Looks up cached full text and promotes `id` to MRU in `O(1)`.
    pub fn try_get(&mut self, id: EntryId) -> Option<&str> {
        let &idx = self.map.get(&id)?;
        self.move_to_tail(idx);
        Some(self.nodes[idx].text.as_str())
    }

    /// Inserts or replaces cached text for `id`, evicting LRU entries to obey budgets.
    pub fn set(&mut self, id: EntryId, text: &str) {
        self.remove(id);
        let char_len = if text.is_ascii() {
            text.len()
        } else {
            text.encode_utf16().count()
        };
        if char_len > self.max_characters || self.max_entries == 0 {
            return;
        }
        while (self.characters > self.max_characters - char_len
            || self.map.len() >= self.max_entries)
            && let Some(oldest_idx) = self.head
        {
            let oldest_id = self.nodes[oldest_idx].id;
            self.remove(oldest_id);
        }
        self.push_tail_node(id, text, char_len);
    }

    fn push_tail_node(&mut self, id: EntryId, text: &str, char_len: usize) {
        let node = CacheNode {
            id,
            text: Zeroizing::new(text.to_owned()),
            char_len,
            prev: self.tail,
            next: None,
        };
        let idx = if let Some(slot) = self.free.pop() {
            self.nodes[slot] = node;
            slot
        } else {
            let slot = self.nodes.len();
            self.nodes.push(node);
            slot
        };
        if let Some(t) = self.tail {
            self.nodes[t].next = Some(idx);
        } else {
            self.head = Some(idx);
        }
        self.tail = Some(idx);
        self.map.insert(id, idx);
        self.characters += char_len;
    }

    /// Removes `id` and zeroes its cached string in `O(1)`.
    pub fn remove(&mut self, id: EntryId) {
        let Some(idx) = self.map.remove(&id) else {
            return;
        };
        self.unlink(idx);
        self.characters = self.characters.saturating_sub(self.nodes[idx].char_len);
        self.nodes[idx].text.zeroize();
        self.nodes[idx].char_len = 0;
        self.free.push(idx);
    }

    /// Clears all cached strings and zeroes memory.
    pub fn clear(&mut self) {
        self.map.clear();
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
        self.characters = 0;
    }

    /// Trims cache down to `character_budget` and `entry_budget`, compacting arena storage when sparse.
    pub fn trim(&mut self, character_budget: usize, entry_budget: usize) {
        while (self.characters > character_budget || self.map.len() > entry_budget)
            && let Some(oldest_idx) = self.head
        {
            let oldest_id = self.nodes[oldest_idx].id;
            self.remove(oldest_id);
        }
        if self.map.is_empty() {
            self.clear();
            self.map.shrink_to_fit();
            self.nodes.shrink_to_fit();
            self.free.shrink_to_fit();
        } else if self.free.len() > self.map.len() + 32 {
            self.compact_storage();
        }
    }

    fn compact_storage(&mut self) {
        let mut compact_nodes = Vec::with_capacity(self.map.len());
        let mut compact_map =
            FastMap::with_capacity_and_hasher(self.map.len(), BuildHasherDefault::default());
        let mut cur = self.head;
        while let Some(idx) = cur {
            let next = self.nodes[idx].next;
            let new_idx = compact_nodes.len();
            let prev = new_idx.checked_sub(1);
            let id = self.nodes[idx].id;
            let text = std::mem::take(&mut self.nodes[idx].text);
            let char_len = self.nodes[idx].char_len;
            compact_nodes.push(CacheNode {
                id,
                text,
                char_len,
                prev,
                next: None,
            });
            if let Some(p) = prev {
                compact_nodes[p].next = Some(new_idx);
            }
            compact_map.insert(id, new_idx);
            cur = next;
        }
        self.head = (!compact_nodes.is_empty()).then_some(0);
        self.tail = compact_nodes.len().checked_sub(1);
        self.nodes = compact_nodes;
        self.map = compact_map;
        self.free.clear();
        self.free.shrink_to_fit();
    }

    fn unlink(&mut self, idx: usize) {
        let prev = self.nodes[idx].prev.take();
        let next = self.nodes[idx].next.take();
        match prev {
            Some(p) => self.nodes[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].prev = prev,
            None => self.tail = prev,
        }
    }

    fn move_to_tail(&mut self, idx: usize) {
        if self.tail == Some(idx) {
            return;
        }
        self.unlink(idx);
        let old_tail = self.tail;
        self.nodes[idx].prev = old_tail;
        self.nodes[idx].next = None;
        if let Some(t) = old_tail {
            self.nodes[t].next = Some(idx);
        } else {
            self.head = Some(idx);
        }
        self.tail = Some(idx);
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

    #[test]
    fn unicode_contains_icase_and_incremental_counts_and_arena_trim() {
        assert!(contains_icase("Khay tệp V-Notch mượt hơn", "KHAY TỆP"));
        assert!(contains_icase("Khay tệp V-Notch mượt hơn", "v-notch"));
        assert!(contains_icase("Khay tệp V-Notch mượt hơn", "MƯỢT"));
        assert!(!contains_icase("Khay tệp", "không có"));

        let id1 = EntryId::parse_str("00000000-0000-0000-0000-000000000011").unwrap();
        let mut idx = ClipboardIndex::new();
        idx.put(ClipboardEntry {
            id: id1,
            kind: ClipboardKind::File,
            is_pinned: true,
            groups: vec!["Docs".to_owned()],
            ..ClipboardEntry::default()
        });
        assert_eq!(
            idx.category_counts(),
            vec![
                ("All".to_owned(), 1),
                ("Docs".to_owned(), 1),
                ("Files".to_owned(), 1),
                ("Pin".to_owned(), 1),
            ]
        );
        idx.remove(id1);
        assert_eq!(idx.category_counts().len(), 0);

        let mut cache = SearchTextCache::new(1024, 128);
        for i in 0..80u8 {
            cache.set(EntryId([i; 16]), "hello");
        }
        cache.trim(32, 4);
        assert!(cache.try_get(EntryId([79; 16])).is_some());
    }
}
