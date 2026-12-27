//! Bounded O(1)-LRU directory cache and local filesystem walk primitives (`LocalDirectoryWalk`).

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::settings::search::{EMPTY_QUERY_WORD, PreparedQueryWord, normalize};

use super::catalog::SpotlightResultKind;
use super::ranker::{PreparedSpotlightQuery, RankerInput, SpotlightSearchItem, score_search_item};
use super::visibility::{
    VisibilityFlags, get_extension, is_explicit_path, is_under_any_hidden_root, should_include,
    starts_with_icase,
};

/// Maximum cached directories (`LocalDirectoryWalk.h`).
pub const MAX_DIR_CACHE_SLOTS: usize = 512;
/// Maximum total memory footprint across all cached directory slots (`8 MiB`).
pub const MAX_DIR_CACHE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum byte footprint for a single cached directory (`4 MiB`).
pub const MAX_SINGLE_DIR_BYTES: usize = 4 * 1024 * 1024;
/// Reconciliation period before re-checking directory change stamps (`3000 ms`).
pub const DIR_CHANGE_RECONCILE_MS: u64 = 3000;
/// Maximum entries scanned per volume turn (`LocalFileSearchProvider.cpp`).
pub const LOCAL_WALK_ENTRIES_PER_TURN: usize = 64;
/// Maximum local file search results retained (`LocalFileSearchProvider.cpp`).
pub const LOCAL_WALK_MAX_RESULTS: usize = 200;

/// Single cached directory child entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedDirectoryEntry {
    /// Filename (without parent path).
    pub name: String,
    /// Pre-normalized search string for fast substring matching.
    pub normalized: String,
    /// Win32 file attribute bitmask (`FILE_ATTRIBUTE_*`).
    pub attributes: u32,
}

impl CachedDirectoryEntry {
    /// Creates an entry with pre-normalized search key.
    #[must_use]
    pub fn new(name: impl Into<String>, attributes: u32) -> Self {
        let name = name.into();
        let normalized = normalize(&name, None);
        Self {
            name,
            normalized,
            attributes,
        }
    }
}

/// Narrow OS seam for directory change notification checks (`FindFirstChangeNotificationW`).
pub trait DirChangeProbe: Send + Sync {
    /// Opaque watcher state token maintained per cached directory slot.
    type State: Send + Sync + Default;

    /// Returns `true` if `path` changed (or reconciliation period `reconcile_ms` elapsed).
    fn has_changed(&self, state: &mut Self::State, path: &str, reconcile_ms: u64) -> bool;
}

/// Pure in-memory no-op change probe for deterministic unit tests and benchmarks.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopDirChangeProbe;

impl DirChangeProbe for NoopDirChangeProbe {
    type State = ();

    fn has_changed(&self, _state: &mut Self::State, _path: &str, _reconcile_ms: u64) -> bool {
        false
    }
}

/// Cache lookup snapshot returned to an active directory enumeration.
#[derive(Debug)]
pub struct DirectoryCacheTicket {
    /// Canonical cache key.
    pub path: Arc<str>,
    /// Cached entries if hit and valid.
    pub entries: Option<Arc<Vec<CachedDirectoryEntry>>>,
    /// Slot generation when ticket was issued.
    pub generation: u64,
}

struct DirCacheSlot<S> {
    key: Arc<str>,
    change_state: S,
    entries: Option<Arc<Vec<CachedDirectoryEntry>>>,
    generation: u64,
    lru_tick: u64,
    bytes: usize,
}

/// Bounded `512`-slot / `8 MiB` directory cache with O(1) amortized LRU eviction.
pub struct DirectoryCache<P: DirChangeProbe> {
    probe: P,
    slots: HashMap<Arc<str>, DirCacheSlot<P::State>>,
    lru_queue: VecDeque<(Arc<str>, u64)>,
    next_tick: u64,
    total_bytes: usize,
}

impl<P: DirChangeProbe> DirectoryCache<P> {
    /// Creates an empty directory cache backed by `probe`.
    #[must_use]
    pub fn new(probe: P) -> Self {
        Self {
            probe,
            slots: HashMap::new(),
            lru_queue: VecDeque::new(),
            next_tick: 0,
            total_bytes: 0,
        }
    }

    /// Returns current slot count.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Returns tracked cache footprint in bytes.
    #[must_use]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Reads or initializes a slot for `path`, checking OS change notifications and updating LRU.
    pub fn read(&mut self, path: &str) -> DirectoryCacheTicket {
        self.next_tick = self.next_tick.wrapping_add(1);
        let tick = self.next_tick;
        let (key, changed) = self.touch_or_insert_slot(path, tick);
        self.lru_queue.push_back((Arc::clone(&key), tick));
        if changed && let Some(slot) = self.slots.get_mut(key.as_ref()) {
            self.total_bytes = self.total_bytes.saturating_sub(slot.bytes);
            slot.bytes = 0;
            slot.entries = None;
            slot.generation = slot.generation.wrapping_add(1);
        }
        self.trim();
        let (entries, generation) = self.slots.get(key.as_ref()).map_or((None, 0), |s| {
            (s.entries.as_ref().map(Arc::clone), s.generation)
        });
        DirectoryCacheTicket {
            path: key,
            entries,
            generation,
        }
    }

    fn touch_or_insert_slot(&mut self, path: &str, tick: u64) -> (Arc<str>, bool) {
        if let Some(slot) = self.slots.get_mut(path) {
            slot.lru_tick = tick;
            let key = Arc::clone(&slot.key);
            let changed =
                self.probe
                    .has_changed(&mut slot.change_state, path, DIR_CHANGE_RECONCILE_MS);
            return (key, changed);
        }
        let key: Arc<str> = Arc::from(path);
        let mut slot = DirCacheSlot {
            key: Arc::clone(&key),
            change_state: P::State::default(),
            entries: None,
            generation: 0,
            lru_tick: tick,
            bytes: 0,
        };
        let changed = self
            .probe
            .has_changed(&mut slot.change_state, path, DIR_CHANGE_RECONCILE_MS);
        self.slots.insert(Arc::clone(&key), slot);
        (key, changed)
    }

    /// Publishes enumerated `entries` if `ticket` is still live at the same generation.
    pub fn publish(&mut self, ticket: &DirectoryCacheTicket, entries: Vec<CachedDirectoryEntry>) {
        self.publish_arc(ticket, Arc::new(entries));
    }

    /// Publishes an existing `Arc<Vec<CachedDirectoryEntry>>` without deep-cloning entries.
    pub fn publish_arc(
        &mut self,
        ticket: &DirectoryCacheTicket,
        entries: Arc<Vec<CachedDirectoryEntry>>,
    ) {
        let Some(slot) = self.slots.get_mut(&ticket.path) else {
            return;
        };
        if self.probe.has_changed(
            &mut slot.change_state,
            &ticket.path,
            DIR_CHANGE_RECONCILE_MS,
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(slot.bytes);
            slot.bytes = 0;
            slot.entries = None;
            slot.generation = slot.generation.wrapping_add(1);
            return;
        }
        if slot.generation != ticket.generation {
            return;
        }
        let bytes = estimate_entries_bytes(&entries);
        if bytes > MAX_SINGLE_DIR_BYTES {
            return;
        }
        self.total_bytes = self.total_bytes.saturating_sub(slot.bytes);
        slot.bytes = bytes;
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        slot.entries = Some(entries);
        self.trim();
    }

    fn trim(&mut self) {
        while self.slots.len() > MAX_DIR_CACHE_SLOTS || self.total_bytes > MAX_DIR_CACHE_BYTES {
            let Some((key, tick)) = self.lru_queue.pop_front() else {
                break;
            };
            if self
                .slots
                .get(&key)
                .is_some_and(|slot| slot.lru_tick == tick)
                && let Some(evicted) = self.slots.remove(&key)
            {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.bytes);
            }
        }
        if self.lru_queue.len() > self.slots.len().saturating_mul(4).max(64) {
            self.compact_lru_queue();
        }
    }

    fn compact_lru_queue(&mut self) {
        let slots = &self.slots;
        self.lru_queue
            .retain(|(key, tick)| slots.get(key).is_some_and(|s| s.lru_tick == *tick));
    }
}

/// Estimates cache slot memory matching `LocalDirectoryWalk.h:57-58`.
#[must_use]
pub fn estimate_entries_bytes(entries: &[CachedDirectoryEntry]) -> usize {
    let base = size_of::<Vec<CachedDirectoryEntry>>() + std::mem::size_of_val(entries);
    let strings: usize = entries
        .iter()
        .map(|e| 2 * (e.name.capacity() + e.normalized.capacity()))
        .sum();
    base + strings
}

const FILE_ATTRIBUTE_HIDDEN: u32 = 0x02;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x04;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Input context for [`scan_cached_entries`].
#[derive(Debug, Clone, Copy)]
pub struct ScanDirContext<'a> {
    /// Directory path whose children are in `entries`.
    pub directory: &'a str,
    /// Cached directory entries.
    pub entries: &'a [CachedDirectoryEntry],
    /// Raw Spotlight query string.
    pub query: &'a str,
    /// Excluded OS hidden root directories.
    pub hidden_roots: &'a [String],
    /// Optional cooperative cancellation flag polled periodically.
    pub cancelled: Option<&'a AtomicBool>,
    /// Optional monotonic deadline polled periodically.
    pub deadline: Option<Instant>,
}

impl ScanDirContext<'_> {
    fn should_stop(&self) -> bool {
        self.cancelled.is_some_and(|c| c.load(Ordering::Acquire))
            || self.deadline.is_some_and(|d| Instant::now() >= d)
    }
}

/// Evaluates cached directory entries for matches without allocating paths for non-matching files.
///
/// Returns `true` if all entries were scanned, or `false` if interrupted by cancellation or deadline.
pub fn scan_cached_entries(
    ctx: ScanDirContext<'_>,
    out_subdirs: &mut Vec<String>,
    out_matches: &mut Vec<SpotlightSearchItem>,
) -> bool {
    let prepared = PreparedSpotlightQuery::new(ctx.query);
    let explicit = is_explicit_path(ctx.query);
    if !explicit && prepared.is_none() {
        return true;
    }
    let mut word_stack = [EMPTY_QUERY_WORD; 8];
    let mut word_heap = Vec::new();
    let words = prepared.as_ref().map_or([].as_slice(), |q| {
        q.prepare_words(&mut word_stack, &mut word_heap)
    });
    let mut scratch = Vec::new();
    let mut state = ScanAccum {
        prepared: prepared.as_ref(),
        words,
        explicit,
        subdirs: out_subdirs,
        matches: out_matches,
        scratch: &mut scratch,
    };
    for (idx, entry) in ctx.entries.iter().enumerate() {
        if idx.trailing_zeros() >= 6 && ctx.should_stop() {
            return false;
        }
        scan_single_cached_entry(&ctx, entry, &mut state);
    }
    true
}

struct ScanAccum<'a, 'q, 's> {
    prepared: Option<&'q PreparedSpotlightQuery>,
    words: &'q [PreparedQueryWord<'q>],
    explicit: bool,
    subdirs: &'s mut Vec<String>,
    matches: &'s mut Vec<SpotlightSearchItem>,
    scratch: &'s mut Vec<&'a str>,
}

fn record_visible_cached_entry(
    full_path: String,
    name: &str,
    (score, is_folder, kind): (f64, bool, SpotlightResultKind),
    accum: &mut ScanAccum<'_, '_, '_>,
) {
    if score > 0.0 {
        if is_folder {
            accum.subdirs.push(full_path.clone());
        }
        push_ranked_local_match(
            accum.matches,
            LocalMatchInfo {
                full_path: &full_path,
                name,
                score,
                kind,
            },
        );
    } else if is_folder {
        accum.subdirs.push(full_path);
    }
}

fn scan_single_cached_entry<'a>(
    ctx: &ScanDirContext<'a>,
    entry: &'a CachedDirectoryEntry,
    accum: &mut ScanAccum<'a, '_, '_>,
) {
    if entry.name == "." || entry.name == ".." || should_skip_entry(entry, accum.explicit) {
        return;
    }
    let is_folder = (entry.attributes & FILE_ATTRIBUTE_DIRECTORY) != 0;
    let lexical_score = cached_file_lexical_score(entry, accum);
    if !accum.explicit && !is_folder && lexical_score <= 0.0 {
        return;
    }
    let kind = classify_local_entry_kind(is_folder, &entry.name);
    let name_score = if lexical_score > 0.0 {
        accum.prepared.map_or(0.0, |q| {
            q.adjust_file_kind_score(lexical_score, (&entry.name, &entry.normalized, kind))
        })
    } else {
        0.0
    };
    let Some(full_path) = visible_entry_path(ctx, &entry.name, is_folder) else {
        return;
    };
    let score = if accum.explicit && starts_with_icase(&full_path, ctx.query) {
        score_explicit_cached_entry(ctx, entry, &full_path, kind)
    } else {
        name_score
    };
    record_visible_cached_entry(full_path, &entry.name, (score, is_folder, kind), accum);
}

fn cached_file_lexical_score<'a>(
    entry: &'a CachedDirectoryEntry,
    accum: &mut ScanAccum<'a, '_, '_>,
) -> f64 {
    if accum.explicit {
        return 0.0;
    }
    let Some(query) = accum.prepared else {
        return 0.0;
    };
    let phrase_matched = query.has_phrase_match(&entry.normalized);
    if !phrase_matched && !query.is_multiword() {
        return 0.0;
    }
    query.score_normalized_file_lexical_with_scratch(
        &entry.normalized,
        phrase_matched,
        (accum.words, accum.scratch),
    )
}

fn score_explicit_cached_entry(
    ctx: &ScanDirContext<'_>,
    entry: &CachedDirectoryEntry,
    full_path: &str,
    kind: SpotlightResultKind,
) -> f64 {
    score_search_item(
        RankerInput {
            display_title: &entry.name,
            raw_title: &entry.name,
            subtitle: full_path,
            display_subtitle: full_path,
            target: full_path,
            kind,
        },
        ctx.query,
    )
}

fn visible_entry_path(
    ctx: &ScanDirContext<'_>,
    entry_name: &str,
    is_folder: bool,
) -> Option<String> {
    let full_path = join_dir_child(ctx.directory, entry_name);
    let flags = VisibilityFlags {
        is_folder,
        is_under_hidden_root: is_under_any_hidden_root(&full_path, ctx.hidden_roots),
    };
    should_include(&full_path, ctx.query, flags).then_some(full_path)
}

const fn should_skip_entry(entry: &CachedDirectoryEntry, explicit: bool) -> bool {
    if (entry.attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return true;
    }
    if !explicit && (entry.attributes & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM)) != 0 {
        return true;
    }
    false
}

#[derive(Clone, Copy)]
struct LocalMatchInfo<'a> {
    full_path: &'a str,
    name: &'a str,
    score: f64,
    kind: SpotlightResultKind,
}

fn push_ranked_local_match(out_matches: &mut Vec<SpotlightSearchItem>, info: LocalMatchInfo<'_>) {
    let score = info.score;
    if score <= 0.0 {
        return;
    }
    let prefix = match info.kind {
        SpotlightResultKind::Folder => "folder",
        SpotlightResultKind::Application => "app",
        _ => "file",
    };
    let mut item = SpotlightSearchItem::new(
        format!("{prefix}:{}", info.full_path),
        info.kind,
        info.name,
        info.full_path,
    )
    .with_subtitle(info.full_path);
    item.icon_path = Some(info.full_path.to_owned());
    item.score = score;
    out_matches.push(item);
}

/// Classifies a local filesystem entry into `Folder`, `Application`, or `File`.
#[must_use]
pub fn classify_local_entry_kind(is_folder: bool, name: &str) -> SpotlightResultKind {
    if is_folder {
        return SpotlightResultKind::Folder;
    }
    if super::ranker::is_executable_extension(get_extension(name)) {
        return SpotlightResultKind::Application;
    }
    SpotlightResultKind::File
}

fn join_dir_child(dir: &str, name: &str) -> String {
    let needs_sep = !dir.ends_with('\\');
    let mut out = String::with_capacity(dir.len() + usize::from(needs_sep) + name.len());
    out.push_str(dir);
    if needs_sep {
        out.push('\\');
    }
    out.push_str(name);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_file_search_matches_all_words_and_filters_short_substrings() {
        let entries = vec![
            CachedDirectoryEntry::new("budget final 2026.pdf", 0),
            CachedDirectoryEntry::new("private.txt", 0),
            CachedDirectoryEntry::new("atlas.txt", 0),
        ];
        for (query, expected) in [
            ("2026 budget", "budget final 2026.pdf"),
            ("at", "atlas.txt"),
        ] {
            let mut subdirs = Vec::new();
            let mut matches = Vec::new();
            assert!(scan_cached_entries(
                ScanDirContext {
                    directory: r"C:\Docs",
                    entries: &entries,
                    query,
                    hidden_roots: &[],
                    cancelled: None,
                    deadline: None,
                },
                &mut subdirs,
                &mut matches,
            ));
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].title, expected);
        }
    }

    #[test]
    fn dir_cache_enforces_512_slot_cap_and_o1_lru_eviction() {
        let mut cache = DirectoryCache::new(NoopDirChangeProbe);
        for i in 0..600 {
            let path = format!(r"C:\Dir{i:03}");
            let ticket = cache.read(&path);
            cache.publish(
                &ticket,
                vec![CachedDirectoryEntry::new(format!("file_{i}.txt"), 0)],
            );
        }
        assert!(cache.slot_count() <= MAX_DIR_CACHE_SLOTS);
        assert!(cache.read(r"C:\Dir000").entries.is_none());
        assert!(cache.read(r"C:\Dir599").entries.is_some());
    }

    #[test]
    fn dir_cache_lru_order_retains_touched_slot_and_reuses_arc_key() {
        let mut cache = DirectoryCache::new(NoopDirChangeProbe);
        for i in 0..MAX_DIR_CACHE_SLOTS {
            let path = format!(r"C:\Lru{i:03}");
            let ticket = cache.read(&path);
            cache.publish(
                &ticket,
                vec![CachedDirectoryEntry::new(format!("doc_{i}.txt"), 0)],
            );
        }
        let first_hit = cache.read(r"C:\Lru000");
        let second_hit = cache.read(r"C:\Lru000");
        assert!(first_hit.entries.is_some());
        assert!(Arc::ptr_eq(&first_hit.path, &second_hit.path));

        let extra_ticket = cache.read(r"C:\LruExtra");
        cache.publish(
            &extra_ticket,
            vec![CachedDirectoryEntry::new("extra.txt", 0)],
        );
        assert_eq!(cache.slot_count(), MAX_DIR_CACHE_SLOTS);
        assert!(cache.read(r"C:\Lru000").entries.is_some());
        assert!(cache.read(r"C:\LruExtra").entries.is_some());
        assert!(cache.read(r"C:\Lru001").entries.is_none());
    }

    #[test]
    fn scan_cached_entries_filters_hidden_and_matches_budget() {
        let entries = vec![
            CachedDirectoryEntry::new("quarterly_budget.txt", 0),
            CachedDirectoryEntry::new("helper.dll", 0),
            CachedDirectoryEntry::new("notes.md", 0),
            CachedDirectoryEntry::new(".git", FILE_ATTRIBUTE_DIRECTORY),
        ];
        let mut subdirs = Vec::new();
        let mut matches = Vec::new();
        let completed = scan_cached_entries(
            ScanDirContext {
                directory: r"C:\Docs",
                entries: &entries,
                query: "budget",
                hidden_roots: &[],
                cancelled: None,
                deadline: None,
            },
            &mut subdirs,
            &mut matches,
        );
        assert!(completed);
        assert_eq!(subdirs, Vec::<String>::new());
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].target, r"C:\Docs\quarterly_budget.txt");
    }

    #[test]
    fn scan_cached_entries_aborts_on_cancellation_and_deadline() {
        let entries: Vec<CachedDirectoryEntry> = (0..128)
            .map(|i| CachedDirectoryEntry::new(format!("budget_{i}.txt"), 0))
            .collect();
        let cancel = AtomicBool::new(true);
        let mut subdirs = Vec::new();
        let mut matches = Vec::new();
        let completed_cancel = scan_cached_entries(
            ScanDirContext {
                directory: r"C:\Docs",
                entries: &entries,
                query: "budget",
                hidden_roots: &[],
                cancelled: Some(&cancel),
                deadline: None,
            },
            &mut subdirs,
            &mut matches,
        );
        assert!(!completed_cancel);
        assert_eq!(matches.len(), 0);

        let completed_deadline = scan_cached_entries(
            ScanDirContext {
                directory: r"C:\Docs",
                entries: &entries,
                query: "budget",
                hidden_roots: &[],
                cancelled: None,
                deadline: Some(Instant::now()),
            },
            &mut subdirs,
            &mut matches,
        );
        assert!(!completed_deadline);
    }
}
