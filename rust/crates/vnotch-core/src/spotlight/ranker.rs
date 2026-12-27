//! Spotlight item ranking, contiguous-arena `AppSearchIndex`, and top-K batch merging.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{BuildHasherDefault, Hasher};

use serde::{Deserialize, Serialize};

use crate::settings::search::{
    EMPTY_QUERY_WORD, PreparedQueryWord, QueryContext, normalize, prepare_query_words_into,
    score_with_query_words,
};

use super::catalog::SpotlightResultKind;
use super::presentation::{PresentationFlags, resolve_presentation};
use super::visibility::{get_extension, get_file_name, is_path_fully_qualified};

/// Maximum normalized query length in UTF-16/char units (`SpotlightSearchService.cpp`).
pub const MAX_SEARCH_QUERY_LEN: usize = 256;
/// Maximum results returned by Spotlight search (`SpotlightSearchService.cpp`).
pub const MAX_SEARCH_RESULTS: usize = 50;

const POPULAR_EXECUTABLES: &[&str] = &[
    "7z",
    "7z.exe",
    "7zfm",
    "7zfm.exe",
    "appwiz",
    "appwiz.cpl",
    "bash",
    "bash.exe",
    "brave",
    "brave.exe",
    "calc",
    "calc.exe",
    "chrome",
    "chrome.exe",
    "cleanmgr",
    "cleanmgr.exe",
    "cmd",
    "cmd.exe",
    "cmdkey",
    "cmdkey.exe",
    "code",
    "code.exe",
    "compmgmt",
    "compmgmt.msc",
    "control",
    "control.exe",
    "datagrip",
    "datagrip64",
    "datagrip64.exe",
    "devenv",
    "devenv.exe",
    "devmgmt",
    "devmgmt.msc",
    "discord",
    "discord.exe",
    "diskmgmt",
    "diskmgmt.msc",
    "docker",
    "docker.exe",
    "dxdiag",
    "dxdiag.exe",
    "eventvwr",
    "eventvwr.msc",
    "everything",
    "everything.exe",
    "excel",
    "excel.exe",
    "explorer",
    "explorer.exe",
    "firefox",
    "firefox.exe",
    "firewall.cpl",
    "git",
    "git.exe",
    "idea",
    "idea64",
    "idea64.exe",
    "ipconfig",
    "ipconfig.exe",
    "main.cpl",
    "msconfig",
    "msconfig.exe",
    "msedge",
    "msedge.exe",
    "mspaint",
    "mspaint.exe",
    "mstsc",
    "mstsc.exe",
    "ncpa",
    "ncpa.cpl",
    "node",
    "node.exe",
    "notepad",
    "notepad.exe",
    "opera",
    "opera.exe",
    "paint",
    "paint.exe",
    "perfmon",
    "perfmon.exe",
    "ping",
    "ping.exe",
    "powercfg.cpl",
    "powerpnt",
    "powerpnt.exe",
    "powershell",
    "powershell.exe",
    "putty",
    "putty.exe",
    "pwsh",
    "pwsh.exe",
    "pycharm",
    "pycharm64",
    "pycharm64.exe",
    "python",
    "python.exe",
    "regedit",
    "regedit.exe",
    "resmon",
    "resmon.exe",
    "rider",
    "rider64",
    "rider64.exe",
    "services",
    "services.msc",
    "snippingtool",
    "snippingtool.exe",
    "spotify",
    "spotify.exe",
    "steam",
    "steam.exe",
    "sysdm",
    "sysdm.cpl",
    "systeminfo",
    "systeminfo.exe",
    "taskkill",
    "taskkill.exe",
    "taskmgr",
    "taskmgr.exe",
    "vlc",
    "vlc.exe",
    "winscp",
    "winscp.exe",
    "winword",
    "winword.exe",
    "word",
    "wsl",
    "wsl.exe",
    "wt",
    "wt.exe",
];

const EXECUTABLE_EXTENSIONS: &[&str] = &[
    ".appref-ms",
    ".bat",
    ".cmd",
    ".com",
    ".cpl",
    ".exe",
    ".lnk",
    ".msc",
    ".ps1",
];

const ASSET_JUNK_EXTENSIONS: &[&str] = &[
    ".a",
    ".ai",
    ".asset",
    ".ax",
    ".bak",
    ".bmp",
    ".cache",
    ".chk",
    ".dat",
    ".dds",
    ".dll",
    ".dmp",
    ".drv",
    ".dylib",
    ".exp",
    ".gif",
    ".ico",
    ".ilk",
    ".jpeg",
    ".jpg",
    ".lib",
    ".log",
    ".manifest",
    ".mat",
    ".meta",
    ".nfo",
    ".o",
    ".obj",
    ".ocx",
    ".pdb",
    ".png",
    ".prefab",
    ".psd",
    ".so",
    ".svg",
    ".swp",
    ".sys",
    ".temp",
    ".tga",
    ".tif",
    ".tiff",
    ".tmp",
    ".unity",
    ".webp",
];

/// Canonical Spotlight search item carried between core, providers, and `postcard` snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpotlightSearchItem {
    /// Stable deduplication/history ID (e.g., `app:...`, `file:...`, `calc:...`).
    pub id: String,
    /// Item classification.
    pub kind: SpotlightResultKind,
    /// Raw title.
    pub title: String,
    /// Raw subtitle.
    pub subtitle: String,
    /// Launchable target path, URI, or copyable calculation value.
    pub target: String,
    /// Optional icon source path.
    pub icon_path: Option<String>,
    /// Computed relevance score.
    pub score: f64,
    /// Whether this item was surfaced via recent usage history.
    pub is_recent: bool,
    /// Whether this item is pinned by user preferences.
    pub is_pinned: bool,
}

impl SpotlightSearchItem {
    /// Creates a new item with empty subtitle, score `0.0`, and `is_recent = false, is_pinned = false`.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        kind: SpotlightResultKind,
        title: impl Into<String>,
        target: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            subtitle: String::new(),
            target: target.into(),
            icon_path: None,
            score: 0.0,
            is_recent: false,
            is_pinned: false,
        }
    }

    /// Attaches a subtitle string using builder style.
    #[must_use]
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }
}

/// Inputs required to score one Spotlight item against a query.
#[derive(Debug, Clone, Copy)]
pub struct RankerInput<'a> {
    /// Display title (usually extension-stripped for files/apps).
    pub display_title: &'a str,
    /// Raw unmodified title.
    pub raw_title: &'a str,
    /// Raw subtitle (may be a `spotlight.*` localization key).
    pub subtitle: &'a str,
    /// Resolved display subtitle used when `subtitle` starts with `"spotlight."`.
    pub display_subtitle: &'a str,
    /// Item target path or URI.
    pub target: &'a str,
    /// Item kind.
    pub kind: SpotlightResultKind,
}

/// Prepared normalized keys for one Spotlight item.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PreparedRankKeys {
    /// Normalized display title.
    pub title: String,
    /// Normalized subtitle.
    pub subtitle: String,
    /// Normalized extensionless stem when distinct from `display_title`.
    pub stem: String,
    /// Normalized filename when `target` is a fully-qualified path for apps/files.
    pub filename: String,
}

/// Returns `true` when `ext` is an executable Spotlight extension.
#[must_use]
pub fn is_executable_extension(ext: &str) -> bool {
    in_set_icase(ext, EXECUTABLE_EXTENSIONS)
}

/// Returns `true` when `input` trims to a non-empty query and positive clamped limit (`<= 50`).
#[must_use]
pub fn try_normalize_search_input(query: &str, limit: i32) -> Option<(&str, usize)> {
    let trimmed = query.trim();
    let clamped_limit = usize::try_from(limit.clamp(0, 50)).unwrap_or(0);
    if trimmed.is_empty() || clamped_limit == 0 {
        return None;
    }
    let clamped_query = clamp_chars(trimmed, MAX_SEARCH_QUERY_LEN);
    if clamped_query.is_empty() {
        return None;
    }
    Some((clamped_query, clamped_limit))
}

fn clamp_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

/// Composite sort key `(score, title, id)` for Spotlight ranking tie-breaks.
#[derive(Debug, Clone, Copy)]
pub struct SearchSortKey<'a> {
    /// Relevance score (higher ranks first).
    pub score: f64,
    /// Item title.
    pub title: &'a str,
    /// Unique item identifier.
    pub id: &'a str,
}

/// Compares two Spotlight items by `(score DESC, title ASC, id ASC)` with NaN handling.
#[must_use]
pub fn compare_search_keys(lhs: SearchSortKey<'_>, rhs: SearchSortKey<'_>) -> Ordering {
    compare_search_keys_with(lhs, rhs, cmp_icase_fallback)
}

/// Compares two Spotlight items using a caller-supplied locale-aware title comparator.
#[must_use]
pub fn compare_search_keys_with<F>(
    lhs: SearchSortKey<'_>,
    rhs: SearchSortKey<'_>,
    title_cmp: F,
) -> Ordering
where
    F: FnOnce(&str, &str) -> Ordering,
{
    match (lhs.score.is_nan(), rhs.score.is_nan()) {
        (true, true) => {}
        (false, true) => return Ordering::Less,
        (true, false) => return Ordering::Greater,
        (false, false) => {
            if rhs.score > lhs.score {
                return Ordering::Greater;
            }
            if rhs.score < lhs.score {
                return Ordering::Less;
            }
        }
    }
    if lhs.title.is_empty() || rhs.title.is_empty() {
        if lhs.title.len() != rhs.title.len() {
            return if lhs.title.is_empty() {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
    } else {
        let ord = title_cmp(lhs.title, rhs.title);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    lhs.id.cmp(rhs.id)
}

fn cmp_icase_fallback(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (&ba, &bb) in a.as_bytes().iter().zip(b.as_bytes().iter()) {
            let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
        }
        return a.len().cmp(&b.len());
    }
    let la = a.to_lowercase();
    let lb = b.to_lowercase();
    la.cmp(&lb)
}

/// Prepares normalized ranker keys matching `SpotlightRanker.cpp::prepare_keys`.
#[must_use]
pub fn prepare_rank_keys(
    display_title: &str,
    subtitle: &str,
    target: &str,
    kind: SpotlightResultKind,
) -> PreparedRankKeys {
    let title = normalize(display_title, None);
    let norm_sub = normalize(subtitle, None);
    let stem_raw = get_title_without_any_extension(display_title);
    let stem = if stem_raw == display_title {
        String::new()
    } else {
        normalize(stem_raw, None)
    };
    let filename = if matches!(
        kind,
        SpotlightResultKind::Application | SpotlightResultKind::File
    ) && is_path_fully_qualified(target)
    {
        normalize(get_file_name(target), None)
    } else {
        String::new()
    };
    PreparedRankKeys {
        title,
        subtitle: norm_sub,
        stem,
        filename,
    }
}

#[derive(Clone, Copy)]
struct LexicalSearch<'a> {
    q_ctx: &'a QueryContext<'a>,
    finder: &'a memchr::memmem::Finder<'a>,
    query_has_space: bool,
}

/// Scores normalized keys against normalized `query`.
#[must_use]
pub fn score_prepared_keys(keys: &PreparedRankKeys, norm_query: &str) -> f64 {
    let mut stack = [EMPTY_QUERY_WORD; 8];
    let mut heap = Vec::new();
    let words = prepare_query_words_into(norm_query, &mut stack, &mut heap);
    let q_ctx = QueryContext {
        norm_query,
        words,
        allow_fuzzy: true,
    };
    let finder = memchr::memmem::Finder::new(norm_query.as_bytes());
    let search = LexicalSearch {
        q_ctx: &q_ctx,
        finder: &finder,
        query_has_space: norm_query.contains(' '),
    };
    let mut scratch = Vec::with_capacity(32);
    score_prepared_slices_ctx_pruned(
        (keys.title.as_str(), keys.subtitle.as_str()),
        (keys.stem.as_str(), keys.filename.as_str()),
        (search, 0.0),
        &mut scratch,
    )
}

fn score_prepared_slices_ctx_pruned<'a>(
    primary: (&'a str, &'a str),
    (stem, filename): (&'a str, &'a str),
    (search, min_lexical): (LexicalSearch<'_>, f64),
    scratch: &mut Vec<&'a str>,
) -> f64 {
    let mut score = calculate_lexical_score_ctx_pruned(primary, search, min_lexical, scratch);
    if score >= 1000.0 {
        return score;
    }
    if !filename.is_empty() {
        score = score.max(calculate_lexical_score_ctx_pruned(
            (filename, ""),
            search,
            min_lexical.max(score),
            scratch,
        ));
        if score >= 1000.0 {
            return score;
        }
    }
    if !stem.is_empty() && stem != primary.0 {
        score = score.max(calculate_lexical_score_ctx_pruned(
            (stem, ""),
            search,
            min_lexical.max(score),
            scratch,
        ));
    }
    score
}

const SYNONYM_PROBE: &str = "hotkey audio microphone theme framerate passcode clipboard startup translate update width lyrics";

#[inline]
const fn ascii_initial_bit(b: u8) -> u64 {
    if b >= b'a' && b <= b'z' {
        1u64 << (b - b'a')
    } else if b >= b'0' && b <= b'9' {
        1u64 << (26 + (b - b'0'))
    } else {
        0
    }
}

fn compute_acronym_mask(word: &str) -> u64 {
    if !word.is_ascii() {
        return 0;
    }
    let mut mask = 0u64;
    for &b in word.as_bytes() {
        let bit = ascii_initial_bit(b);
        if bit == 0 {
            return 0;
        }
        mask |= bit;
    }
    mask
}

#[derive(Debug, Clone)]
struct PreparedWordFilter {
    finder: memchr::memmem::Finder<'static>,
    char_len: usize,
    acronym_mask: u64,
}

fn has_semantic_synonym(word: &str, scratch: &mut Vec<&str>) -> bool {
    if !word.is_ascii() || word.len() < 3 {
        return false;
    }
    let mut stack = [EMPTY_QUERY_WORD; 8];
    let mut heap = Vec::new();
    let words = prepare_query_words_into(word, &mut stack, &mut heap);
    if words.is_empty() {
        return false;
    }
    let ctx = QueryContext {
        norm_query: word,
        words,
        allow_fuzzy: false,
    };
    score_with_query_words(SYNONYM_PROBE, &ctx, scratch) > 0
}

fn make_word_filter(word: &str) -> PreparedWordFilter {
    let char_len = if word.is_ascii() {
        word.len()
    } else {
        word.chars().count()
    };
    let acronym_mask = if (2..=5).contains(&char_len) {
        compute_acronym_mask(word)
    } else {
        0
    };
    PreparedWordFilter {
        finder: memchr::memmem::Finder::new(word.as_bytes()).into_owned(),
        char_len,
        acronym_mask,
    }
}

fn build_word_filters(norm_query: &str) -> Vec<PreparedWordFilter> {
    let mut seen: Vec<&str> = Vec::new();
    let mut filters = Vec::new();
    let mut scratch = Vec::new();
    for word in norm_query.split(' ').filter(|w| !w.is_empty()) {
        if seen.contains(&word) {
            continue;
        }
        seen.push(word);
        if !has_semantic_synonym(word, &mut scratch) {
            filters.push(make_word_filter(word));
        }
        if seen.len() >= 512 {
            break;
        }
    }
    // Check non-acronym-eligible and longer needles first for fastest rejection.
    filters.sort_by(|a, b| {
        (2..=5)
            .contains(&a.char_len)
            .cmp(&(2..=5).contains(&b.char_len))
            .then_with(|| b.finder.needle().len().cmp(&a.finder.needle().len()))
    });
    filters
}

fn apply_file_kind_score_adjustment(
    score: f64,
    (name, normalized, kind): (&str, &str, SpotlightResultKind),
    query: &str,
) -> f64 {
    if kind == SpotlightResultKind::Application {
        score + f64::from(executable_bonus(name, ""))
    } else if kind == SpotlightResultKind::Folder {
        score + 50.0
    } else if normalized != query && is_asset_junk(name, "") {
        (score - 300.0).max(10.0)
    } else {
        score
    }
}

/// Pre-normalized Spotlight query reused across batch item scoring calls.
#[derive(Debug, Clone)]
pub struct PreparedSpotlightQuery {
    norm_query: String,
    multiword: bool,
    phrase_finder: memchr::memmem::Finder<'static>,
    word_filters: Vec<PreparedWordFilter>,
}

impl PreparedSpotlightQuery {
    /// Normalizes `query`, returning `None` if it normalizes to an empty string.
    #[must_use]
    pub fn new(query: &str) -> Option<Self> {
        let norm_query = normalize(query, None);
        if norm_query.is_empty() {
            return None;
        }
        let multiword = norm_query.contains(' ');
        let phrase_finder = memchr::memmem::Finder::new(norm_query.as_bytes()).into_owned();
        let word_filters = if multiword {
            build_word_filters(&norm_query)
        } else {
            Vec::new()
        };
        Some(Self {
            norm_query,
            multiword,
            phrase_finder,
            word_filters,
        })
    }

    /// Returns the normalized query string.
    #[must_use]
    pub fn norm_query(&self) -> &str {
        &self.norm_query
    }

    pub(crate) fn has_phrase_match(&self, normalized: &str) -> bool {
        self.phrase_finder.find(normalized.as_bytes()).is_some()
    }

    pub(crate) const fn is_multiword(&self) -> bool {
        self.multiword
    }

    pub(crate) fn prepare_words<'a, 's>(
        &'a self,
        stack: &'s mut [PreparedQueryWord<'a>; 8],
        heap: &'s mut Vec<PreparedQueryWord<'a>>,
    ) -> &'s [PreparedQueryWord<'a>] {
        if self.multiword {
            prepare_query_words_into(&self.norm_query, stack, heap)
        } else {
            &[]
        }
    }

    fn passes_word_filters(&self, normalized: &str) -> bool {
        if self.word_filters.is_empty() {
            return true;
        }
        let bytes = normalized.as_bytes();
        let mut word_stats: Option<(usize, u64)> = None;
        for filter in &self.word_filters {
            if filter.finder.find(bytes).is_some() {
                continue;
            }
            if !(2..=5).contains(&filter.char_len) {
                return false;
            }
            let (word_count, initial_mask) =
                *word_stats.get_or_insert_with(|| compute_word_stats(bytes));
            if word_count < filter.char_len {
                return false;
            }
            if filter.acronym_mask != 0
                && (initial_mask & filter.acronym_mask) != filter.acronym_mask
            {
                return false;
            }
        }
        true
    }

    /// Scores `item` using resolved presentation title/subtitle against this normalized query.
    #[must_use]
    pub fn score_item_with_presentation(&self, item: &SpotlightSearchItem) -> f64 {
        score_item_with_norm_query(item, &self.norm_query)
    }

    /// Scores a filesystem name without matching parent paths or fuzzy spelling.
    #[must_use]
    pub fn score_file_name(&self, name: &str, kind: SpotlightResultKind) -> f64 {
        let normalized = normalize(name, None);
        let phrase_matched = self.has_phrase_match(&normalized);
        if !phrase_matched && !self.multiword {
            return 0.0;
        }
        let mut stack = [EMPTY_QUERY_WORD; 8];
        let mut heap = Vec::new();
        let words = if phrase_matched || !self.passes_word_filters(&normalized) {
            &[]
        } else {
            self.prepare_words(&mut stack, &mut heap)
        };
        let mut scratch = Vec::new();
        self.score_normalized_file_name_with_scratch(
            (name, &normalized, kind),
            phrase_matched,
            (words, &mut scratch),
        )
    }

    fn score_lexical_file_name<'a>(
        &self,
        normalized: &'a str,
        phrase_matched: bool,
        (words, scratch): (&[PreparedQueryWord<'_>], &mut Vec<&'a str>),
    ) -> f64 {
        if phrase_matched {
            let ctx = QueryContext {
                norm_query: &self.norm_query,
                words: &[],
                allow_fuzzy: false,
            };
            let search = LexicalSearch {
                q_ctx: &ctx,
                finder: &self.phrase_finder,
                query_has_space: self.multiword,
            };
            return calculate_lexical_score_ctx_pruned((normalized, ""), search, 0.0, scratch);
        }
        if !self.multiword || words.is_empty() || !self.passes_word_filters(normalized) {
            return 0.0;
        }
        let ctx = QueryContext {
            norm_query: &self.norm_query,
            words,
            allow_fuzzy: false,
        };
        if score_with_query_words(normalized, &ctx, scratch) > 0 {
            500.0
        } else {
            0.0
        }
    }

    pub(crate) fn score_normalized_file_lexical_with_scratch<'a>(
        &self,
        normalized: &'a str,
        phrase_matched: bool,
        (words, scratch): (&[PreparedQueryWord<'_>], &mut Vec<&'a str>),
    ) -> f64 {
        let query = self.norm_query.as_str();
        if query.is_ascii()
            && query.len() < 3
            && !normalized.starts_with(query)
            && match_word_boundaries(normalized, query) == 0.0
        {
            return 0.0;
        }
        self.score_lexical_file_name(normalized, phrase_matched, (words, scratch))
    }

    pub(crate) fn adjust_file_kind_score(
        &self,
        score: f64,
        info: (&str, &str, SpotlightResultKind),
    ) -> f64 {
        apply_file_kind_score_adjustment(score, info, self.norm_query.as_str())
    }

    pub(crate) fn score_normalized_file_name_with_scratch<'a>(
        &self,
        (name, normalized, kind): (&str, &'a str, SpotlightResultKind),
        phrase_matched: bool,
        (words, scratch): (&[PreparedQueryWord<'_>], &mut Vec<&'a str>),
    ) -> f64 {
        let score = self.score_normalized_file_lexical_with_scratch(
            normalized,
            phrase_matched,
            (words, scratch),
        );
        if score <= 0.0 {
            return 0.0;
        }
        apply_file_kind_score_adjustment(score, (name, normalized, kind), self.norm_query.as_str())
    }
}

/// Computes the Spotlight ranker score for an item and raw query (`SpotlightRanker.cpp`).
#[must_use]
pub fn score_search_item(input: RankerInput<'_>, query: &str) -> f64 {
    let norm_q = normalize(query, None);
    if norm_q.is_empty() {
        return 0.0;
    }
    score_search_item_normalized(input, &norm_q)
}

fn score_search_item_normalized(input: RankerInput<'_>, norm_q: &str) -> f64 {
    let sub = if input.subtitle.starts_with("spotlight.") {
        input.display_subtitle
    } else {
        input.subtitle
    };
    let keys = prepare_rank_keys(input.display_title, sub, input.target, input.kind);
    let mut score = score_prepared_keys(&keys, norm_q);
    if score <= 0.0 {
        return 0.0;
    }
    if is_executable_or_app(input.kind, input.raw_title, input.target) {
        score += f64::from(executable_bonus(input.raw_title, input.target));
    } else if input.kind == SpotlightResultKind::Folder {
        score += 50.0;
    } else if is_asset_junk(input.raw_title, input.target) {
        score = (score - 300.0).max(10.0);
    }
    score
}

/// Scores a [`SpotlightSearchItem`] using resolved presentation title/subtitle.
#[must_use]
pub fn score_item_with_presentation(item: &SpotlightSearchItem, query: &str) -> f64 {
    let norm_q = normalize(query, None);
    if norm_q.is_empty() {
        return 0.0;
    }
    score_item_with_norm_query(item, &norm_q)
}

fn score_item_with_norm_query(item: &SpotlightSearchItem, norm_q: &str) -> f64 {
    let pres = resolve_presentation(
        super::presentation::PresentationInput {
            kind: item.kind,
            title: &item.title,
            subtitle: &item.subtitle,
            target: &item.target,
        },
        PresentationFlags::default(),
    );
    score_search_item_normalized(
        RankerInput {
            display_title: &pres.display_title,
            raw_title: &item.title,
            subtitle: &item.subtitle,
            display_subtitle: &pres.display_subtitle,
            target: &item.target,
            kind: item.kind,
        },
        norm_q,
    )
}

/// Computes executable popularity bonus (`400` popular, `300` standard).
#[must_use]
pub fn executable_bonus(raw_title: &str, target: &str) -> i32 {
    if is_popular_executable(raw_title, target) {
        400
    } else {
        300
    }
}

fn compute_word_stats(bytes: &[u8]) -> (usize, u64) {
    let (mut count, mut mask) = (0usize, 0u64);
    if let Some(&b0) = bytes.first()
        && b0 != b' '
    {
        count = 1;
        mask |= ascii_initial_bit(b0);
    }
    for sp in memchr::memchr_iter(b' ', bytes) {
        if let Some(&bn) = bytes.get(sp + 1)
            && bn != b' '
        {
            count += 1;
            mask |= ascii_initial_bit(bn);
        }
    }
    (count, mask)
}

#[cfg(test)]
fn calculate_lexical_score_ctx<'a>(
    title: &'a str,
    subtitle: &'a str,
    q_ctx: &QueryContext<'_>,
    scratch: &mut Vec<&'a str>,
) -> f64 {
    let finder = memchr::memmem::Finder::new(q_ctx.norm_query.as_bytes());
    let search = LexicalSearch {
        q_ctx,
        finder: &finder,
        query_has_space: q_ctx.norm_query.contains(' '),
    };
    calculate_lexical_score_ctx_pruned((title, subtitle), search, 0.0, scratch)
}

#[inline]
fn score_subtitle_lexical_pruned<'a>(
    subtitle: &'a str,
    search: LexicalSearch<'_>,
    min_lexical: f64,
    scratch: &mut Vec<&'a str>,
) -> f64 {
    if subtitle.is_empty() || min_lexical > 350.0 {
        return 0.0;
    }
    if search.finder.find(subtitle.as_bytes()).is_some() {
        return 350.0;
    }
    if min_lexical <= 250.0
        && !search.q_ctx.words.is_empty()
        && score_with_query_words(subtitle, search.q_ctx, scratch) > 0
    {
        return 250.0;
    }
    0.0
}

fn calculate_lexical_score_ctx_pruned<'a>(
    (title, subtitle): (&'a str, &'a str),
    search: LexicalSearch<'_>,
    min_lexical: f64,
    scratch: &mut Vec<&'a str>,
) -> f64 {
    let norm_query = search.q_ctx.norm_query;
    if title.is_empty() {
        return 0.0;
    }
    if title == norm_query {
        return 1000.0;
    }
    if title.starts_with(norm_query) {
        let diff = utf16_len(title).saturating_sub(utf16_len(norm_query));
        let penalty = i32::try_from(diff.min(100)).unwrap_or(100);
        return 900.0 - f64::from(penalty);
    }
    if min_lexical > 850.0 {
        return 0.0;
    }
    if !search.query_has_space {
        let word_score = match_word_boundaries(title, norm_query);
        if word_score > 0.0 {
            return word_score;
        }
    }
    if min_lexical <= 700.0 && search.finder.find(title.as_bytes()).is_some() {
        return 700.0;
    }
    if min_lexical <= 500.0
        && !search.q_ctx.words.is_empty()
        && score_with_query_words(title, search.q_ctx, scratch) > 0
    {
        return 500.0;
    }
    score_subtitle_lexical_pruned(subtitle, search, min_lexical, scratch)
}

fn utf16_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.encode_utf16().count()
    }
}

fn match_word_boundaries(title: &str, query: &str) -> f64 {
    let bytes = title.as_bytes();
    let mut prefix_match = false;
    let mut start = 0usize;
    for sp in memchr::memchr_iter(b' ', bytes) {
        if sp > start {
            let word = &title[start..sp];
            if word == query {
                return 850.0;
            }
            if !prefix_match && word.starts_with(query) {
                prefix_match = true;
            }
        }
        start = sp + 1;
    }
    if start < bytes.len() {
        let word = &title[start..];
        if word == query {
            return 850.0;
        }
        if !prefix_match && word.starts_with(query) {
            prefix_match = true;
        }
    }
    if prefix_match { 800.0 } else { 0.0 }
}

fn is_executable_or_app(kind: SpotlightResultKind, raw_title: &str, target: &str) -> bool {
    if kind == SpotlightResultKind::Application {
        return true;
    }
    let mut ext = get_extension(raw_title);
    if ext.is_empty() && !target.is_empty() {
        ext = get_extension(target);
    }
    in_set_icase(ext, EXECUTABLE_EXTENSIONS)
}

fn is_asset_junk(raw_title: &str, target: &str) -> bool {
    let mut ext = get_extension(raw_title);
    if ext.is_empty() && !target.is_empty() {
        ext = get_extension(target);
    }
    in_set_icase(ext, ASSET_JUNK_EXTENSIONS)
}

fn is_popular_executable(raw_title: &str, target: &str) -> bool {
    if in_set_icase(raw_title, POPULAR_EXECUTABLES)
        || in_set_icase(
            get_title_without_any_extension(raw_title),
            POPULAR_EXECUTABLES,
        )
    {
        return true;
    }
    if !target.is_empty() {
        let name = get_file_name(target);
        return in_set_icase(name, POPULAR_EXECUTABLES)
            || in_set_icase(get_title_without_any_extension(name), POPULAR_EXECUTABLES);
    }
    false
}

fn cmp_ascii_icase(lhs_lower: &str, rhs: &str) -> Ordering {
    for (&a, &b) in lhs_lower.as_bytes().iter().zip(rhs.as_bytes().iter()) {
        let ord = a.cmp(&b.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    lhs_lower.len().cmp(&rhs.len())
}

fn in_set_icase(value: &str, set: &[&str]) -> bool {
    !value.is_empty()
        && value.is_ascii()
        && set
            .binary_search_by(|&item| cmp_ascii_icase(item, value))
            .is_ok()
}

fn get_title_without_any_extension(title: &str) -> &str {
    if title.trim().is_empty() {
        return "";
    }
    match title.rfind('.') {
        Some(idx) if idx > 0 => &title[..idx],
        _ => title,
    }
}

/// Byte-slice descriptor for one indexed application inside [`AppSearchIndex`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AppIndexRow {
    raw_start: usize,
    raw_len: usize,
    title_len: usize,
    subtitle_len: usize,
    stem_len: usize,
    filename_len: usize,
    bonus: i32,
}

impl AppIndexRow {
    fn raw_title<'a>(&self, arena: &'a str) -> &'a str {
        &arena[self.raw_start..self.raw_start + self.raw_len]
    }

    fn fields<'a>(&self, arena: &'a str) -> (&'a str, &'a str, &'a str, &'a str) {
        let title_start = self.raw_start + self.raw_len;
        let sub_start = title_start + self.title_len;
        let stem_start = sub_start + self.subtitle_len;
        let file_start = stem_start + self.stem_len;
        (
            &arena[title_start..sub_start],
            &arena[sub_start..stem_start],
            &arena[stem_start..file_start],
            &arena[file_start..file_start + self.filename_len],
        )
    }
}

/// Ranked application match returned by [`AppSearchIndex::search`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AppRankMatch {
    /// Composite score (`lexical + popularity bonus`).
    pub score: f64,
    /// Original index in the catalog passed to [`AppSearchIndex::new`].
    pub index: usize,
}

struct HeapMatch<'a, F> {
    score: f64,
    raw_title: &'a str,
    index: usize,
    cmp: &'a F,
}

impl<F> PartialEq for HeapMatch<'_, F> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.score.to_bits() == other.score.to_bits()
    }
}

impl<F> Eq for HeapMatch<'_, F> {}

impl<F: Fn(&str, &str) -> Ordering> PartialOrd for HeapMatch<'_, F> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<F: Fn(&str, &str) -> Ordering> Ord for HeapMatch<'_, F> {
    fn cmp(&self, other: &Self) -> Ordering {
        // `BinaryHeap` is a max-heap; putting the *worst* retained item at the top
        // gives O(N log K) top-K eviction when `better` puts best items first.
        let ord = compare_search_keys_with(
            SearchSortKey {
                score: self.score,
                title: self.raw_title,
                id: "",
            },
            SearchSortKey {
                score: other.score,
                title: other.raw_title,
                id: "",
            },
            |a, b| (self.cmp)(a, b),
        );
        if ord == Ordering::Equal {
            self.index.cmp(&other.index)
        } else {
            ord
        }
    }
}

/// Contiguous UTF-8 arena and top-K min-heap index for installed applications.
#[derive(Debug, Clone)]
pub struct AppSearchIndex {
    items: Vec<SpotlightSearchItem>,
    rows: Vec<AppIndexRow>,
    arena: String,
}

fn push_app_index_row(item: &SpotlightSearchItem, arena: &mut String) -> AppIndexRow {
    let input = super::presentation::PresentationInput {
        kind: item.kind,
        title: &item.title,
        subtitle: &item.subtitle,
        target: &item.target,
    };
    let pres = resolve_presentation(input, PresentationFlags::default());
    let sub = if item.subtitle.starts_with("spotlight.") {
        pres.display_subtitle.as_str()
    } else {
        item.subtitle.as_str()
    };
    let keys = prepare_rank_keys(&pres.display_title, sub, &item.target, item.kind);
    let raw_start = arena.len();
    arena.push_str(&item.title);
    arena.push_str(&keys.title);
    arena.push_str(&keys.subtitle);
    arena.push_str(&keys.stem);
    arena.push_str(&keys.filename);
    AppIndexRow {
        raw_start,
        raw_len: item.title.len(),
        title_len: keys.title.len(),
        subtitle_len: keys.subtitle.len(),
        stem_len: keys.stem.len(),
        filename_len: keys.filename.len(),
        bonus: executable_bonus(&item.title, &item.target),
    }
}

impl AppSearchIndex {
    /// Builds a contiguous UTF-8 arena from `apps` with zero per-query re-normalization of candidates.
    #[must_use]
    pub fn new(apps: Vec<SpotlightSearchItem>) -> Self {
        let mut rows = Vec::with_capacity(apps.len());
        let mut arena = String::with_capacity(apps.len().saturating_mul(64));
        for item in &apps {
            rows.push(push_app_index_row(item, &mut arena));
        }
        Self {
            items: apps,
            rows,
            arena,
        }
    }

    /// Returns the indexed application catalog slice.
    #[must_use]
    pub fn items(&self) -> &[SpotlightSearchItem] {
        &self.items
    }

    /// Ranks indexed apps against `query` returning up to `limit` items sorted best-first.
    #[must_use]
    pub fn search(&self, query: &str, limit: usize) -> Vec<SpotlightSearchItem> {
        self.search_with_cmp(query, limit, cmp_icase_fallback)
    }

    /// Ranks indexed apps using a custom title tie-break comparator (e.g., Win32 `CompareStringEx`).
    #[must_use]
    pub fn search_with_cmp<F>(&self, query: &str, limit: usize, cmp: F) -> Vec<SpotlightSearchItem>
    where
        F: Fn(&str, &str) -> Ordering,
    {
        let matches = self.rank_matches_with_cmp(query, limit, cmp);
        matches
            .into_iter()
            .filter_map(|m| {
                let mut item = self.items.get(m.index)?.clone();
                item.score = m.score;
                Some(item)
            })
            .collect()
    }

    /// Returns raw `(score, index)` top-K matches without cloning items.
    #[must_use]
    pub fn rank_matches_with_cmp<F>(&self, query: &str, limit: usize, cmp: F) -> Vec<AppRankMatch>
    where
        F: Fn(&str, &str) -> Ordering,
    {
        let cap = limit.min(self.rows.len());
        let norm_q = normalize(query, None);
        if cap == 0 || norm_q.is_empty() {
            return Vec::new();
        }
        let mut stack = [EMPTY_QUERY_WORD; 8];
        let mut heap = Vec::new();
        let words = prepare_query_words_into(&norm_q, &mut stack, &mut heap);
        let q_ctx = QueryContext {
            norm_query: &norm_q,
            words,
            allow_fuzzy: true,
        };
        self.score_arena_rows_top_k(cap, &q_ctx, &cmp)
    }

    #[inline]
    fn score_arena_row<'a>(
        &'a self,
        row: &AppIndexRow,
        (search, min_lexical): (LexicalSearch<'_>, f64),
        scratch: &mut Vec<&'a str>,
    ) -> f64 {
        let (title, subtitle, stem, filename) = row.fields(&self.arena);
        score_prepared_slices_ctx_pruned(
            (title, subtitle),
            (stem, filename),
            (search, min_lexical),
            scratch,
        )
    }

    fn score_arena_rows_top_k<F>(
        &self,
        cap: usize,
        q_ctx: &QueryContext<'_>,
        cmp: &F,
    ) -> Vec<AppRankMatch>
    where
        F: Fn(&str, &str) -> Ordering,
    {
        let finder = memchr::memmem::Finder::new(q_ctx.norm_query.as_bytes());
        let search = LexicalSearch {
            q_ctx,
            finder: &finder,
            query_has_space: q_ctx.norm_query.contains(' '),
        };
        let mut scratch = Vec::with_capacity(32);
        let mut heap: BinaryHeap<HeapMatch<'_, F>> = BinaryHeap::with_capacity(cap + 1);
        for (idx, row) in self.rows.iter().enumerate() {
            let bonus_f = f64::from(row.bonus);
            let worst = (heap.len() == cap)
                .then(|| heap.peek().map(|w| w.score))
                .flatten();
            let min_lex = worst.map_or(0.0, |w| (w - bonus_f).max(0.0));
            let lex = self.score_arena_row(row, (search, min_lex), &mut scratch);
            let score = lex + bonus_f;
            if lex > 0.0 && worst.is_none_or(|w| score >= w) {
                let raw_title = row.raw_title(&self.arena);
                push_top_k(
                    &mut heap,
                    cap,
                    HeapMatch {
                        score,
                        raw_title,
                        index: idx,
                        cmp,
                    },
                );
            }
        }
        heap_to_app_matches(heap)
    }
}

fn heap_to_app_matches<F: Fn(&str, &str) -> Ordering>(
    heap: BinaryHeap<HeapMatch<'_, F>>,
) -> Vec<AppRankMatch> {
    heap.into_sorted_vec()
        .into_iter()
        .map(|m| AppRankMatch {
            score: m.score,
            index: m.index,
        })
        .collect()
}

fn push_top_k<T: Ord>(heap: &mut BinaryHeap<T>, cap: usize, candidate: T) {
    if heap.len() < cap {
        heap.push(candidate);
    } else if let Some(worst) = heap.peek()
        && candidate < *worst
    {
        heap.pop();
        heap.push(candidate);
    }
}

struct MergeHeapEntry<'a, F> {
    item: &'a SpotlightSearchItem,
    cmp: &'a F,
}

impl<F> PartialEq for MergeHeapEntry<'_, F> {
    fn eq(&self, other: &Self) -> bool {
        self.item.id == other.item.id && self.item.score.to_bits() == other.item.score.to_bits()
    }
}

impl<F> Eq for MergeHeapEntry<'_, F> {}

impl<F: Fn(&str, &str) -> Ordering> PartialOrd for MergeHeapEntry<'_, F> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<F: Fn(&str, &str) -> Ordering> Ord for MergeHeapEntry<'_, F> {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_search_keys_with(
            SearchSortKey {
                score: self.item.score,
                title: &self.item.title,
                id: &self.item.id,
            },
            SearchSortKey {
                score: other.item.score,
                title: &other.item.title,
                id: &other.item.id,
            },
            |a, b| (self.cmp)(a, b),
        )
    }
}

/// Deduplicates provider batches by case-insensitive `target` and returns the top-`limit` items.
#[must_use]
pub fn merge_provider_batches(
    batches: &[Vec<SpotlightSearchItem>],
    limit: usize,
) -> Vec<SpotlightSearchItem> {
    merge_provider_batches_with_cmp(batches, limit, cmp_icase_fallback)
}

/// Deduplicates provider batches and ranks top-`limit` items using `cmp` for title tie-breaks.
#[must_use]
pub fn merge_provider_batches_with_cmp<F>(
    batches: &[Vec<SpotlightSearchItem>],
    limit: usize,
    cmp: F,
) -> Vec<SpotlightSearchItem>
where
    F: Fn(&str, &str) -> Ordering,
{
    if limit == 0 {
        return Vec::new();
    }
    let best_by_target = dedup_best_by_target(batches);
    if best_by_target.is_empty() {
        return Vec::new();
    }
    let cap = limit.min(best_by_target.len());
    let mut heap: BinaryHeap<MergeHeapEntry<'_, F>> = BinaryHeap::with_capacity(cap + 1);
    for (_, item) in best_by_target {
        push_top_k(&mut heap, cap, MergeHeapEntry { item, cmp: &cmp });
    }
    heap.into_sorted_vec()
        .into_iter()
        .map(|e| e.item.clone())
        .collect()
}

#[derive(Default)]
struct FastTargetHasher(u64);

impl Hasher for FastTargetHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        let (chunks, rem) = bytes.as_chunks::<8>();
        for &c in chunks {
            h = (h.rotate_left(5) ^ u64::from_le_bytes(c)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        for &b in rem {
            h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h;
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

#[derive(Eq)]
struct IcaseTargetKey<'a>(Cow<'a, str>);

impl PartialEq for IcaseTargetKey<'_> {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (self.0.as_ref(), other.0.as_ref());
        if a.is_ascii() && b.is_ascii() {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    }
}

impl std::hash::Hash for IcaseTargetKey<'_> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        let s = self.0.as_ref();
        if s.is_ascii() {
            let mut h = s.len() as u64;
            for &b in s.as_bytes() {
                h = (h.rotate_left(5) ^ u64::from(b.to_ascii_lowercase()))
                    .wrapping_mul(0x517c_c1b7_2722_0a95);
            }
            state.write_u64(h);
        } else {
            s.hash(state);
        }
    }
}

fn dedup_best_by_target(
    batches: &[Vec<SpotlightSearchItem>],
) -> HashMap<IcaseTargetKey<'_>, &SpotlightSearchItem, BuildHasherDefault<FastTargetHasher>> {
    let total_hint: usize = batches.iter().map(Vec::len).sum();
    let mut best_by_target: HashMap<
        IcaseTargetKey<'_>,
        &SpotlightSearchItem,
        BuildHasherDefault<FastTargetHasher>,
    > = HashMap::with_capacity_and_hasher(total_hint, BuildHasherDefault::default());
    for group in batches {
        for item in group {
            let key = target_icase_key(&item.target);
            let existing = best_by_target.entry(key).or_insert(item);
            if item.score > existing.score {
                *existing = item;
            }
        }
    }
    best_by_target
}

fn target_icase_key(s: &str) -> IcaseTargetKey<'_> {
    if s.is_ascii() {
        IcaseTargetKey(Cow::Borrowed(s))
    } else {
        IcaseTargetKey(Cow::Owned(s.to_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn file_name_ranking_prefers_exact_names_and_rejects_typos() {
        let query = PreparedSpotlightQuery::new("budget").unwrap();
        let kind = SpotlightResultKind::File;
        assert!(
            query.score_file_name("budget.pdf", kind)
                > query.score_file_name("annual budget report.pdf", kind)
        );
        assert_eq!(query.score_file_name("readme.md", kind), 0.0);
        assert_eq!(
            PreparedSpotlightQuery::new("budegt")
                .unwrap()
                .score_file_name("budget.pdf", kind),
            0.0
        );
        assert!(
            PreparedSpotlightQuery::new("2026 budget")
                .unwrap()
                .score_file_name("budget final 2026.pdf", kind)
                > 0.0
        );
    }

    #[test]
    fn short_file_queries_need_a_word_prefix_and_exact_assets_stay_findable() {
        let query = PreparedSpotlightQuery::new("at").unwrap();
        let kind = SpotlightResultKind::File;
        assert_eq!(query.score_file_name("private.txt", kind), 0.0);
        assert!(query.score_file_name("atlas.txt", kind) > 0.0);
        let exact = PreparedSpotlightQuery::new("icon.png").unwrap();
        assert_eq!(exact.score_file_name("icon.png", kind), 1000.0);
        assert!(
            PreparedSpotlightQuery::new("预算")
                .unwrap()
                .score_file_name("年度预算报告.pdf", kind)
                > 0.0
        );
        assert!(
            PreparedSpotlightQuery::new("báo cáo")
                .unwrap()
                .score_file_name("BÁO_CÁO_2026.pdf", kind)
                > 0.0
        );
    }

    #[test]
    fn app_index_500_top10_matches_baseline() {
        #[cfg(miri)]
        let (count, exact_idx, exact_id) = (16usize, 12usize, "app:012");
        #[cfg(not(miri))]
        let (count, exact_idx, exact_id) = (500usize, 420usize, "app:420");
        let apps: Vec<SpotlightSearchItem> = (0..count)
            .map(|i| {
                let title = if i == exact_idx {
                    "Alpha".to_owned()
                } else {
                    format!("AlphaApp {i:03}")
                };
                SpotlightSearchItem::new(
                    format!("app:{i:03}"),
                    SpotlightResultKind::Application,
                    title,
                    format!(r"C:\Apps\app{i:03}.exe"),
                )
                .with_subtitle("Application")
            })
            .collect();
        let idx = AppSearchIndex::new(apps);
        let top10 = idx.search("alpha", 10);
        assert_eq!(top10.len(), 10);
        assert_eq!(top10[0].id, exact_id);
        assert!((top10[0].score - 1300.0).abs() < 1e-6);
    }

    #[test]
    fn merge_dedups_by_target_case_insensitive_and_orders() {
        let mut low = SpotlightSearchItem::new(
            "a:low",
            SpotlightResultKind::File,
            "Alpha",
            r"C:\x\alpha.txt",
        );
        low.score = 500.0;
        let mut high = SpotlightSearchItem::new(
            "a:high",
            SpotlightResultKind::File,
            "Alpha",
            r"C:\X\ALPHA.TXT",
        );
        high.score = 900.0;
        let mut beta =
            SpotlightSearchItem::new("b:1", SpotlightResultKind::File, "Beta", r"C:\x\beta.txt");
        beta.score = 700.0;

        let merged = merge_provider_batches(&[vec![low, beta], vec![high]], 10);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "a:high");
        assert_eq!(merged[1].id, "b:1");
        assert_eq!(merge_provider_batches(&[vec![]], 0), Vec::new());
    }

    #[test]
    fn merge_keeps_first_target_when_scores_tie() {
        for (first_target, later_target) in [
            (r"C:\x\alpha.txt", r"C:\X\ALPHA.TXT"),
            (r"C:\x\Đèn.txt", r"c:\X\đÈN.TXT"),
        ] {
            let mut first =
                SpotlightSearchItem::new("first", SpotlightResultKind::File, "Zulu", first_target);
            first.score = 700.0;
            let mut later =
                SpotlightSearchItem::new("later", SpotlightResultKind::File, "Alpha", later_target);
            later.score = first.score;

            let merged = merge_provider_batches(&[vec![first.clone()], vec![later]], 10);
            assert_eq!(merged, vec![first]);
        }
    }

    #[test]
    fn static_lookup_tables_are_strictly_sorted_ascii_lowercase() {
        for table in [
            POPULAR_EXECUTABLES,
            EXECUTABLE_EXTENSIONS,
            ASSET_JUNK_EXTENSIONS,
        ] {
            for pair in table.windows(2) {
                assert!(pair[0].is_ascii() && pair[0].bytes().all(|b| !b.is_ascii_uppercase()));
                assert!(pair[0] < pair[1], "unsorted pair: {pair:?}");
            }
        }
        assert!(in_set_icase("PWSH.EXE", POPULAR_EXECUTABLES));
        assert!(in_set_icase(".Exe", EXECUTABLE_EXTENSIONS));
        assert!(in_set_icase(".PNG", ASSET_JUNK_EXTENSIONS));
        assert!(!in_set_icase("pwsh\u{00E9}", POPULAR_EXECUTABLES));
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]
        #[test]
        fn ranker_never_panics_and_returns_finite_non_negative(
            title in super::super::arb_unicode_string(64),
            sub in super::super::arb_unicode_string(64),
            target in super::super::arb_unicode_string(64),
            query in super::super::arb_unicode_string(64)
        ) {
            let s = score_search_item(
                RankerInput {
                    display_title: &title,
                    raw_title: &title,
                    subtitle: &sub,
                    display_subtitle: &sub,
                    target: &target,
                    kind: SpotlightResultKind::File,
                },
                &query,
            );
            prop_assert!(s.is_finite() && s >= 0.0);
        }
    }

    #[test]
    fn reused_scratch_produces_identical_multiword_file_scores() {
        let q = PreparedSpotlightQuery::new("2026 quarterly report").unwrap();
        let names = [
            "report final quarterly 2026.pdf",
            "2026 quarterly report.pdf",
            "quarterly_budget_2026_draft.xlsx",
            "unrelated.txt",
        ];
        let norms: Vec<String> = names.iter().map(|n| normalize(n, None)).collect();
        let mut stack = [EMPTY_QUERY_WORD; 8];
        let mut heap = Vec::new();
        let words = q.prepare_words(&mut stack, &mut heap);
        let mut shared_scratch = Vec::new();
        for (name, norm) in names.iter().zip(&norms) {
            let expected = q.score_file_name(name, SpotlightResultKind::File);
            let actual = q.score_normalized_file_name_with_scratch(
                (name, norm, SpotlightResultKind::File),
                q.has_phrase_match(norm),
                (words, &mut shared_scratch),
            );
            assert!((expected - actual).abs() < 1e-9);
        }
    }

    #[test]
    fn multiword_prefilter_preserves_acronym_synonym_and_phrase_parity() {
        let cases = [
            ("2026 budget", "2026 budget.pdf", true),
            ("2026 budget", "budget final 2026.pdf", true),
            ("2026 budget", "notes.txt", false),
            ("abc 2026", "alpha beta charlie 2026.pdf", true),
            ("abc 2026", "alpha beta 2026.pdf", false),
            ("dark report", "glass report.txt", true),
            ("dark report", "notes.txt", false),
        ];
        for (query_str, file_name, should_match) in cases {
            let q = PreparedSpotlightQuery::new(query_str).unwrap();
            let norm = normalize(file_name, None);
            let mut stack = [EMPTY_QUERY_WORD; 8];
            let mut heap = Vec::new();
            let words = prepare_query_words_into(q.norm_query(), &mut stack, &mut heap);
            let ctx = QueryContext {
                norm_query: q.norm_query(),
                words,
                allow_fuzzy: false,
            };
            let mut scratch = Vec::new();
            let reference = calculate_lexical_score_ctx(&norm, "", &ctx, &mut scratch);
            let actual = q.score_file_name(file_name, SpotlightResultKind::File);
            assert!(
                (actual - reference).abs() < 1e-9,
                "query={query_str:?} file={file_name:?} actual={actual} ref={reference}"
            );
            assert_eq!(actual > 0.0, should_match);
        }
    }
}
