//! Settings search normalization, synonym/acronym/fuzzy scoring, and batch ranking.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use super::normalize::trim_unicode_whitespace;
use super::unicode_tables::{is_combining_mark, is_letter_or_digit, push_compat_folded};
use crate::error::VnCoreError;
use crate::seam::UnicodeNormalizer;

/// Maximum rows retained in `evaluate_batch` (`local_matches[512]`).
pub const MAX_BATCH_MATCHES: usize = 512;
const MAX_WORDS: usize = 512;
const MAX_LEVENSHTEIN_WORD_LEN: usize = 62;
// A field scores at most 912; description/context can only break ties between title scores.
const TITLE_SCORE_WEIGHT: i32 = 1024;

/// Pure-Rust compatibility + lowercase normalizer fallback used when no OS seam is supplied.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultUnicodeNormalizer;

impl UnicodeNormalizer for DefaultUnicodeNormalizer {
    fn nfkd_lowercase(&self, input: &str) -> Result<String, VnCoreError> {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            push_compat_folded(ch, &mut out);
        }
        Ok(out)
    }
}

/// Byte-offset span within a normalized UTF-8 arena for one settings row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchRowSpan {
    /// Byte offset of normalized title in arena.
    pub title_offset: usize,
    /// Byte length of normalized title in arena.
    pub title_len: usize,
    /// Byte offset of normalized content in arena.
    pub content_offset: usize,
    /// Byte length of normalized content in arena.
    pub content_len: usize,
    /// Byte offset of normalized `"section content"` in arena.
    pub combined_offset: usize,
    /// Byte length of normalized `"section content"` in arena.
    pub combined_len: usize,
}

/// One matched row index and computed relevance score.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatchResult {
    /// Zero-based index of the matched row.
    pub row_index: usize,
    /// Composite relevance score (`> 0`).
    pub score: i32,
}

/// Batch evaluation result including total capped matches (`<= 512`) and ranked entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchBatchOutcome {
    /// Ranked matches sorted by `score DESC, row_index ASC` (capped at `512`).
    pub matches: Vec<SearchMatchResult>,
}

/// Normalizes `input` into lowercase ASCII/alphanumeric/Unicode words separated by single spaces.
#[must_use]
pub fn normalize(input: &str, normalizer: Option<&dyn UnicodeNormalizer>) -> String {
    if trim_unicode_whitespace(input).is_empty() {
        return String::new();
    }
    if input.is_ascii() {
        return normalize_ascii(input);
    }
    let fallback = DefaultUnicodeNormalizer;
    let decomposed = normalizer
        .unwrap_or(&fallback)
        .nfkd_lowercase(input)
        .unwrap_or_else(|_| fallback.nfkd_lowercase(input).unwrap_or_default());
    filter_normalized_chars(&decomposed)
}

fn normalize_ascii(input: &str) -> String {
    let mut res = String::with_capacity(input.len());
    let mut prev_sep = true;
    for b in input.bytes() {
        let low = b.to_ascii_lowercase();
        if low.is_ascii_lowercase() || low.is_ascii_digit() {
            res.push(low as char);
            prev_sep = false;
        } else if !prev_sep {
            res.push(' ');
            prev_sep = true;
        }
    }
    if res.ends_with(' ') {
        res.pop();
    }
    res
}

fn filter_normalized_chars(decomposed: &str) -> String {
    let mut res = String::with_capacity(decomposed.len());
    let mut prev_sep = true;
    for ch in decomposed.chars() {
        if is_combining_mark(ch) {
            continue;
        }
        let norm_ch = if ch == 'đ' || ch == 'Đ' { 'd' } else { ch };
        if is_letter_or_digit(norm_ch) {
            res.push(norm_ch);
            prev_sep = false;
        } else if !prev_sep {
            res.push(' ');
            prev_sep = true;
        }
    }
    if res.ends_with(' ') {
        res.pop();
    }
    res
}

/// Normalizes `(title, content, section)` into a single contiguous arena buffer and span.
#[must_use]
pub fn normalize_row(
    title: &str,
    content: &str,
    section: &str,
    normalizer: Option<&dyn UnicodeNormalizer>,
) -> (String, SearchRowSpan) {
    let nt = normalize(title, normalizer);
    let nc = normalize(content, normalizer);
    let ns = normalize(section, normalizer);
    let total = nt.len() + nc.len() + ns.len() + 1 + nc.len();
    let mut arena = String::with_capacity(total);
    let title_offset = 0;
    arena.push_str(&nt);
    let content_offset = arena.len();
    arena.push_str(&nc);
    let combined_offset = arena.len();
    arena.push_str(&ns);
    arena.push(' ');
    arena.push_str(&nc);
    let span = SearchRowSpan {
        title_offset,
        title_len: nt.len(),
        content_offset,
        content_len: nc.len(),
        combined_offset,
        combined_len: ns.len() + 1 + nc.len(),
    };
    (arena, span)
}

/// Borrowed normalized text slices for scoring one settings row.
#[derive(Debug, Clone, Copy)]
pub struct NormalizedRow<'a> {
    /// Normalized row title.
    pub title: &'a str,
    /// Normalized row content/description.
    pub content: &'a str,
    /// Normalized `"section content"` text.
    pub combined: &'a str,
}

/// Scores a single normalized source string against a normalized query.
#[must_use]
pub fn get_normalized_score(norm_source: &str, norm_query: &str, allow_fuzzy: bool) -> i32 {
    if norm_source.is_empty() || norm_query.is_empty() {
        return 0;
    }
    let mut stack = [EMPTY_QUERY_WORD; 8];
    let mut heap = Vec::new();
    let query_words = prepare_query_words_into(norm_query, &mut stack, &mut heap);
    if query_words.is_empty() {
        return 0;
    }
    let mut source_words = Vec::with_capacity(32);
    let q_ctx = QueryContext {
        norm_query,
        words: query_words,
        allow_fuzzy,
    };
    score_with_query_words(norm_source, &q_ctx, &mut source_words)
}

/// Scores one normalized settings row (`title`, `content`, `combined`) against `norm_query`.
#[must_use]
pub fn score_row(row: NormalizedRow<'_>, norm_query: &str, allow_fuzzy: bool) -> i32 {
    if norm_query.is_empty() {
        return 0;
    }
    let mut stack = [EMPTY_QUERY_WORD; 8];
    let mut heap = Vec::new();
    let query_words = prepare_query_words_into(norm_query, &mut stack, &mut heap);
    if query_words.is_empty() {
        return 0;
    }
    let mut scratch = Vec::with_capacity(32);
    let q_ctx = QueryContext {
        norm_query,
        words: query_words,
        allow_fuzzy,
    };
    score_row_with_query_words(row, &q_ctx, &mut scratch)
}

/// Returns `true` when raw `source` matches raw `query` (with fuzzy fallback enabled).
#[must_use]
pub fn is_match(source: &str, query: &str, normalizer: Option<&dyn UnicodeNormalizer>) -> bool {
    let ns = normalize(source, normalizer);
    let nq = normalize(query, normalizer);
    get_normalized_score(&ns, &nq, true) > 0
}

/// Prefers literal title matches, then broader exact matches, then fuzzy titles/content.
/// Returns up to `512` rows from the strongest available match tier.
#[must_use]
pub fn evaluate_batch(
    arena: &str,
    rows: &[SearchRowSpan],
    raw_query: &str,
    normalizer: Option<&dyn UnicodeNormalizer>,
) -> SearchBatchOutcome {
    if rows.is_empty() || raw_query.is_empty() {
        return SearchBatchOutcome {
            matches: Vec::new(),
        };
    }
    if is_already_normalized_ascii(raw_query) {
        return evaluate_with_normalized_query(arena, rows, raw_query);
    }
    let norm_query = normalize(raw_query, normalizer);
    if norm_query.is_empty() {
        return SearchBatchOutcome {
            matches: Vec::new(),
        };
    }
    evaluate_with_normalized_query(arena, rows, &norm_query)
}

fn is_already_normalized_ascii(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes[0] == b' ' || bytes[bytes.len() - 1] == b' ' {
        return false;
    }
    let mut prev_space = false;
    for &b in bytes {
        if b == b' ' {
            if prev_space {
                return false;
            }
            prev_space = true;
        } else if b.is_ascii_lowercase() || b.is_ascii_digit() {
            prev_space = false;
        } else {
            return false;
        }
    }
    true
}

fn evaluate_with_normalized_query(
    arena: &str,
    rows: &[SearchRowSpan],
    norm_query: &str,
) -> SearchBatchOutcome {
    let mut stack_words = [EMPTY_QUERY_WORD; 8];
    let mut heap_words = Vec::new();
    let words = prepare_query_words_into(norm_query, &mut stack_words, &mut heap_words);
    if words.is_empty() {
        return SearchBatchOutcome {
            matches: Vec::new(),
        };
    }
    SearchBatchOutcome {
        matches: run_exact_then_fuzzy(arena, rows, norm_query, words),
    }
}

pub(crate) const EMPTY_QUERY_WORD: PreparedQueryWord<'static> = PreparedQueryWord {
    word: "",
    char_len: 0,
    unsegmented: false,
    first_char: None,
    synonym_mask: 0,
    synonym_first_bytes: 0,
    synonym_len_mask: 0,
};

pub(crate) fn prepare_query_words_into<'a, 's>(
    norm_query: &'a str,
    stack: &'s mut [PreparedQueryWord<'a>; 8],
    heap: &'s mut Vec<PreparedQueryWord<'a>>,
) -> &'s [PreparedQueryWord<'a>] {
    let mut count = 0usize;
    for word in norm_query.split(' ') {
        if word.is_empty() {
            continue;
        }
        let duplicate = if heap.is_empty() {
            stack[..count].iter().any(|w| w.word == word)
        } else {
            heap.iter().any(|w| w.word == word)
        };
        if duplicate {
            continue;
        }
        let prepared = build_prepared_word(word);
        if heap.is_empty() && count < stack.len() {
            stack[count] = prepared;
            count += 1;
        } else {
            if heap.is_empty() {
                heap.extend_from_slice(&stack[..count]);
            }
            if heap.len() >= MAX_WORDS {
                break;
            }
            heap.push(prepared);
        }
    }
    if heap.is_empty() {
        &stack[..count]
    } else {
        heap.as_slice()
    }
}

fn build_prepared_word(word: &str) -> PreparedQueryWord<'_> {
    let q_len = char_len(word);
    let synonym_mask = compute_synonym_mask(word, q_len);
    let (synonym_first_bytes, synonym_len_mask) = combined_synonym_filters(synonym_mask);
    PreparedQueryWord {
        word,
        char_len: q_len,
        unsegmented: all_unsegmented_script(word),
        first_char: word.chars().next(),
        synonym_mask,
        synonym_first_bytes,
        synonym_len_mask,
    }
}

fn compute_synonym_mask(query_word: &str, q_len: usize) -> u16 {
    if q_len < 3 {
        return 0;
    }
    let mut mask = 0u16;
    for (idx, group) in SYNONYM_GROUPS.iter().enumerate() {
        if group
            .iter()
            .any(|&term| term == query_word || (q_len >= 4 && term.starts_with(query_word)))
        {
            mask |= 1u16 << idx;
        }
    }
    mask
}

struct BatchEvalState<'a, 'q> {
    exact_ctx: QueryContext<'q>,
    fuzzy_ctx: QueryContext<'q>,
    scratch: Vec<&'a str>,
    title_matches: TopMatches,
    exact_matches: TopMatches,
    fuzzy_title_matches: TopMatches,
    fuzzy_matches: TopMatches,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorstMatch(SearchMatchResult);

impl Ord for WorstMatch {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .0
            .score
            .cmp(&self.0.score)
            .then_with(|| self.0.row_index.cmp(&other.0.row_index))
    }
}

impl PartialOrd for WorstMatch {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct TopMatches {
    heap: BinaryHeap<WorstMatch>,
    cap: usize,
}

impl TopMatches {
    fn with_capacity(cap: usize, initial_capacity: usize) -> Self {
        Self {
            heap: BinaryHeap::with_capacity(initial_capacity.min(cap)),
            cap,
        }
    }

    fn is_empty(&self) -> bool {
        self.heap.is_empty()
    }

    fn push(&mut self, candidate: SearchMatchResult) {
        let candidate = WorstMatch(candidate);
        if self.heap.len() < self.cap {
            self.heap.push(candidate);
        } else if self.heap.peek().is_some_and(|worst| candidate < *worst) {
            // The worst retained row stays at the root, keeping capped insertion at O(log K).
            self.heap.pop();
            self.heap.push(candidate);
        }
    }

    fn into_sorted_vec(self) -> Vec<SearchMatchResult> {
        let mut matches: Vec<SearchMatchResult> = self.heap.into_iter().map(|m| m.0).collect();
        matches.sort_unstable_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.row_index.cmp(&b.row_index))
        });
        matches
    }
}

fn run_exact_then_fuzzy(
    arena: &str,
    rows: &[SearchRowSpan],
    norm_query: &str,
    words: &[PreparedQueryWord<'_>],
) -> Vec<SearchMatchResult> {
    let exact_ctx = QueryContext {
        norm_query,
        words,
        allow_fuzzy: false,
    };
    let mut st = BatchEvalState {
        exact_ctx,
        fuzzy_ctx: QueryContext {
            allow_fuzzy: true,
            ..exact_ctx
        },
        scratch: Vec::with_capacity(64),
        title_matches: TopMatches::with_capacity(MAX_BATCH_MATCHES, 32),
        exact_matches: TopMatches::with_capacity(
            MAX_BATCH_MATCHES,
            rows.len().min(MAX_BATCH_MATCHES),
        ),
        fuzzy_title_matches: TopMatches::with_capacity(MAX_BATCH_MATCHES, 32),
        fuzzy_matches: TopMatches::with_capacity(MAX_BATCH_MATCHES, 32),
    };
    for (idx, span) in rows.iter().enumerate() {
        eval_single_row(idx, span_row(arena, span), &mut st);
    }
    if !st.title_matches.is_empty() {
        st.title_matches.into_sorted_vec()
    } else if !st.exact_matches.is_empty() {
        st.exact_matches.into_sorted_vec()
    } else if !st.fuzzy_title_matches.is_empty() {
        st.fuzzy_title_matches.into_sorted_vec()
    } else {
        st.fuzzy_matches.into_sorted_vec()
    }
}

fn span_row<'a>(arena: &'a str, span: &SearchRowSpan) -> NormalizedRow<'a> {
    NormalizedRow {
        title: slice_arena(arena, span.title_offset, span.title_len),
        content: slice_arena(arena, span.content_offset, span.content_len),
        combined: slice_arena(arena, span.combined_offset, span.combined_len),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PreparedQueryWord<'a> {
    word: &'a str,
    char_len: usize,
    unsegmented: bool,
    first_char: Option<char>,
    synonym_mask: u16,
    synonym_first_bytes: u32,
    synonym_len_mask: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct QueryContext<'a> {
    pub(crate) norm_query: &'a str,
    pub(crate) words: &'a [PreparedQueryWord<'a>],
    pub(crate) allow_fuzzy: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchField {
    // Spotlight also uses the general scorer and keeps its existing topic matching.
    General,
    Title,
    Content,
}

fn eval_single_row<'a>(idx: usize, row: NormalizedRow<'a>, st: &mut BatchEvalState<'a, '_>) {
    st.scratch.clear();
    let t_end = push_split_spaces(row.title, &mut st.scratch);
    let c_end = push_split_spaces(row.content, &mut st.scratch);
    let direct_exact = compute_direct_score(
        (row.title, &st.scratch[..t_end]),
        (row.content, &st.scratch[t_end..c_end]),
        &st.exact_ctx,
    );
    let m_end = if direct_exact < TITLE_SCORE_WEIGHT {
        push_split_spaces(row.combined, &mut st.scratch)
    } else {
        c_end
    };
    let exact_score = combine_with_combined(
        direct_exact,
        row.combined,
        &st.scratch[..m_end],
        &st.exact_ctx,
    );
    if exact_score > 0 {
        // A name match should not pull in every description mentioning the same UI surface.
        if st
            .exact_ctx
            .words
            .iter()
            .all(|&word| best_direct_word_score(&st.scratch[..t_end], word, false) > 0)
        {
            push_match(&mut st.title_matches, idx, exact_score);
        }
        push_match(&mut st.exact_matches, idx, exact_score);
        return;
    }
    if st.exact_matches.is_empty() {
        eval_fuzzy_row(idx, row, (t_end, c_end, m_end), st);
    }
}

fn eval_fuzzy_row(
    idx: usize,
    row: NormalizedRow<'_>,
    (t_end, c_end, m_end): (usize, usize, usize),
    st: &mut BatchEvalState<'_, '_>,
) {
    let direct_fuzzy = compute_direct_score(
        (row.title, &st.scratch[..t_end]),
        (row.content, &st.scratch[t_end..c_end]),
        &st.fuzzy_ctx,
    );
    let fuzzy_score = combine_with_combined(
        direct_fuzzy,
        row.combined,
        &st.scratch[..m_end],
        &st.fuzzy_ctx,
    );
    if fuzzy_score > 0 {
        if score_word_slice(
            row.title,
            &st.scratch[..t_end],
            &st.fuzzy_ctx,
            SearchField::Title,
        ) > 0
        {
            push_match(&mut st.fuzzy_title_matches, idx, fuzzy_score);
        }
        push_match(&mut st.fuzzy_matches, idx, fuzzy_score);
    }
}

fn push_match(out: &mut TopMatches, row_index: usize, score: i32) {
    out.push(SearchMatchResult { row_index, score });
}

fn slice_arena(arena: &str, offset: usize, len: usize) -> &str {
    let Some(end) = offset.checked_add(len) else {
        return "";
    };
    if len == 0 || end > arena.len() {
        return "";
    }
    arena.get(offset..end).unwrap_or("")
}

fn compute_direct_score(
    title: (&str, &[&str]),
    content: (&str, &[&str]),
    q_ctx: &QueryContext<'_>,
) -> i32 {
    let title_score = if title.1.is_empty() {
        0
    } else {
        score_word_slice(title.0, title.1, q_ctx, SearchField::Title)
    };
    let content_score = if content.1.is_empty() {
        0
    } else {
        score_word_slice(content.0, content.1, q_ctx, SearchField::Content)
    };
    if title_score > 0 || content_score > 0 {
        title_score * TITLE_SCORE_WEIGHT + content_score + 1
    } else {
        0
    }
}

fn combine_with_combined(
    direct: i32,
    combined_str: &str,
    combined_words: &[&str],
    q_ctx: &QueryContext<'_>,
) -> i32 {
    if combined_words.is_empty() || direct >= TITLE_SCORE_WEIGHT {
        return direct;
    }
    let combined_score =
        score_word_slice(combined_str, combined_words, q_ctx, SearchField::Content);
    direct.max(combined_score)
}

fn score_row_with_query_words<'a>(
    row: NormalizedRow<'a>,
    q_ctx: &QueryContext<'_>,
    scratch: &mut Vec<&'a str>,
) -> i32 {
    scratch.clear();
    let t_end = push_split_spaces(row.title, scratch);
    let c_end = push_split_spaces(row.content, scratch);
    let direct = compute_direct_score(
        (row.title, &scratch[..t_end]),
        (row.content, &scratch[t_end..c_end]),
        q_ctx,
    );
    if direct >= TITLE_SCORE_WEIGHT {
        return direct;
    }
    let m_end = push_split_spaces(row.combined, scratch);
    combine_with_combined(direct, row.combined, &scratch[..m_end], q_ctx)
}

pub(crate) fn score_with_query_words<'a>(
    norm_source: &'a str,
    q_ctx: &QueryContext<'_>,
    source_words: &mut Vec<&'a str>,
) -> i32 {
    source_words.clear();
    push_split_spaces(norm_source, source_words);
    if source_words.is_empty() {
        return 0;
    }
    score_word_slice(norm_source, source_words, q_ctx, SearchField::General)
}

fn push_split_spaces<'a>(text: &'a str, out: &mut Vec<&'a str>) -> usize {
    if text.is_empty() {
        return out.len();
    }
    let base = out.len();
    let bytes = text.as_bytes();
    let mut start = 0usize;
    for idx in memchr::memchr_iter(b' ', bytes) {
        if idx > start {
            if (out.len() - base) >= MAX_WORDS {
                return out.len();
            }
            out.push(&text[start..idx]);
        }
        start = idx + 1;
    }
    if bytes.len() > start && (out.len() - base) < MAX_WORDS {
        out.push(&text[start..]);
    }
    out.len()
}

fn score_word_slice(
    norm_source: &str,
    source_words: &[&str],
    q_ctx: &QueryContext<'_>,
    field: SearchField,
) -> i32 {
    if q_ctx.words.len() == 1 {
        let (word_score, _) =
            word_match_score(source_words, q_ctx.words[0], q_ctx.allow_fuzzy, field);
        if word_score == 0 {
            return 0;
        }
        let exact_bonus = if word_score >= 450 { 60 } else { 0 };
        return word_score + (word_score / 2) + exact_bonus;
    }
    let (mut weakest, mut total_score, mut exact_matches, mut fuzzy_matches) = (1000, 0, 0, 0);
    for &qw in q_ctx.words {
        let (word_score, is_fuzzy) = word_match_score(source_words, qw, q_ctx.allow_fuzzy, field);
        if word_score == 0 || (is_fuzzy && fuzzy_matches >= 1) {
            return 0;
        }
        fuzzy_matches += i32::from(is_fuzzy);
        exact_matches += i32::from(word_score >= 450);
        weakest = weakest.min(word_score);
        total_score += word_score;
    }
    let q_count = i32::try_from(q_ctx.words.len()).unwrap_or(i32::MAX);
    let phrase_bonus = if norm_source.contains(q_ctx.norm_query) {
        95
    } else {
        0
    };
    weakest + ((total_score / q_count) / 2) + ((60 * exact_matches) / q_count) + phrase_bonus
}

fn word_match_score(
    source_words: &[&str],
    qw: PreparedQueryWord<'_>,
    allow_fuzzy: bool,
    field: SearchField,
) -> (i32, bool) {
    let best = best_direct_word_score(source_words, qw, field == SearchField::General);
    if best > 0 {
        return (best, false);
    }
    if matches!(field, SearchField::General | SearchField::Title)
        && matches_acronym_initials(source_words, qw)
    {
        return (210, false);
    }
    let synonym_match = if field == SearchField::General {
        matches_semantic_synonym(source_words, qw)
    } else {
        matches_settings_synonym(source_words, qw.word)
    };
    if synonym_match {
        return (185, false);
    }
    if allow_fuzzy {
        return fuzzy_word_score(source_words, qw);
    }
    (0, false)
}

fn word_contains_fast(haystack: &str, needle: &str) -> bool {
    if !needle.is_ascii() {
        return haystack.contains(needle);
    }
    let nb = needle.as_bytes();
    let hb = haystack.as_bytes();
    if nb.is_empty() {
        return true;
    }
    if hb.len() < nb.len() {
        return false;
    }
    let first = nb[0];
    if nb.len() == 1 {
        return memchr::memchr(first, hb).is_some();
    }
    let limit = hb.len() - nb.len() + 1;
    let mut pos = 0usize;
    while let Some(rel) = memchr::memchr(first, &hb[pos..limit]) {
        let start = pos + rel;
        if hb[start..start + nb.len()] == *nb {
            return true;
        }
        pos = start + 1;
    }
    false
}

fn best_direct_word_score(
    source_words: &[&str],
    qw: PreparedQueryWord<'_>,
    allow_short_substrings: bool,
) -> i32 {
    let query_word = qw.word;
    let qw_bytes = query_word.len();
    let qw_len = qw.char_len;
    // Keep compound-word searches while rejecting short fragments such as "pin" in "mapping".
    let min_substring_len = if allow_short_substrings { 3 } else { 5 };
    let mut best = 0;
    for (idx, &sw) in source_words.iter().enumerate() {
        if sw.len() < qw_bytes {
            continue;
        }
        let pos_bonus = match idx {
            0 => 45,
            1 => 30,
            2 => 15,
            _ => 0,
        };
        if sw == query_word {
            return 460 + pos_bonus;
        } else if qw.unsegmented && sw.contains(query_word) {
            best = best.max(300 + pos_bonus);
        } else if sw.starts_with(query_word) {
            let sw_len = char_len(sw).max(1);
            let cov = i32::try_from((qw_len * 70) / sw_len).unwrap_or(70);
            best = best.max(320 + cov + pos_bonus);
        } else if qw_len >= min_substring_len && word_contains_fast(sw, query_word) {
            let sw_len = char_len(sw).max(1);
            let cov = i32::try_from((qw_len * 45) / sw_len).unwrap_or(45);
            best = best.max(230 + cov + (pos_bonus / 2));
        }
    }
    best
}

fn fuzzy_word_score(source_words: &[&str], qw: PreparedQueryWord<'_>) -> (i32, bool) {
    let qw_len = qw.char_len;
    if qw_len < 4 {
        return (0, false);
    }
    let Some(q_first) = qw.first_char else {
        return (0, false);
    };
    for &sw in source_words {
        if sw.len() < 4 || !sw.starts_with(q_first) {
            continue;
        }
        let sw_len = char_len(sw);
        if sw_len < 4 {
            continue;
        }
        if qw_len.abs_diff(sw_len) <= 1 && is_edit_distance_one(qw.word, sw) {
            return (120, true);
        }
        if qw_len >= 5 && sw_len > qw_len {
            let prefix = slice_prefix_chars(sw, qw_len);
            if is_edit_distance_one(qw.word, prefix) {
                return (110, true);
            }
        }
    }
    (0, false)
}

fn is_edit_distance_one(a: &str, b: &str) -> bool {
    let (a_len, b_len) = (char_len(a), char_len(b));
    if a_len > MAX_LEVENSHTEIN_WORD_LEN
        || b_len > MAX_LEVENSHTEIN_WORD_LEN
        || a_len.abs_diff(b_len) > 1
    {
        return false;
    }
    if a.is_ascii() && b.is_ascii() {
        return is_edit_distance_one_bytes(a.as_bytes(), b.as_bytes());
    }
    if a_len == b_len {
        return is_sub_or_transpose_chars(a, b);
    }
    if a_len < b_len {
        is_single_insert_chars(a, b)
    } else {
        is_single_insert_chars(b, a)
    }
}

fn is_edit_distance_one_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() == b.len() {
        let mut diff = 0usize;
        let (mut i0, mut i1) = (0usize, 0usize);
        for (idx, (&ba, &bb)) in a.iter().zip(b.iter()).enumerate() {
            if ba != bb {
                if diff == 0 {
                    i0 = idx;
                } else if diff == 1 {
                    i1 = idx;
                } else {
                    return false;
                }
                diff += 1;
            }
        }
        return diff == 1 || (diff == 2 && i1 == i0 + 1 && a[i0] == b[i1] && a[i1] == b[i0]);
    }
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    let (mut si, mut li, mut skipped) = (0usize, 0usize, false);
    while si < short.len() {
        if short[si] == long[li] {
            si += 1;
            li += 1;
        } else if !skipped {
            skipped = true;
            li += 1;
        } else {
            return false;
        }
    }
    true
}

fn is_sub_or_transpose_chars(a: &str, b: &str) -> bool {
    let mut diffs = [0usize; 2];
    let mut diff_count = 0usize;
    let mut a_pair = ('\0', '\0');
    let mut b_pair = ('\0', '\0');
    for (idx, (ca, cb)) in a.chars().zip(b.chars()).enumerate() {
        if ca != cb {
            if diff_count >= 2 {
                return false;
            }
            diffs[diff_count] = idx;
            if diff_count == 0 {
                a_pair.0 = ca;
                b_pair.0 = cb;
            } else {
                a_pair.1 = ca;
                b_pair.1 = cb;
            }
            diff_count += 1;
        }
    }
    diff_count == 1
        || (diff_count == 2
            && diffs[1] == diffs[0] + 1
            && a_pair.0 == b_pair.1
            && a_pair.1 == b_pair.0)
}

fn is_single_insert_chars(short: &str, long: &str) -> bool {
    let mut li = long.chars();
    let mut skipped = false;
    for cs in short.chars() {
        let Some(mut cl) = li.next() else {
            return false;
        };
        if cs != cl {
            if skipped {
                return false;
            }
            skipped = true;
            let Some(next_cl) = li.next() else {
                return false;
            };
            cl = next_cl;
            if cs != cl {
                return false;
            }
        }
    }
    true
}

fn char_len(s: &str) -> usize {
    if s.is_ascii() {
        s.len()
    } else {
        s.chars().count()
    }
}

fn slice_prefix_chars(s: &str, max_chars: usize) -> &str {
    if s.is_ascii() {
        return &s[..max_chars.min(s.len())];
    }
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

const fn is_unsegmented_script_char(ch: char) -> bool {
    let c = ch as u32;
    matches!(
        c,
        0x3040..=0x30FF
            | 0x3400..=0x9FFF
            | 0x1100..=0x11FF
            | 0x0E00..=0x0EFF
            | 0x1000..=0x109F
            | 0x1780..=0x17FF
    )
}

fn all_unsegmented_script(word: &str) -> bool {
    !word.is_empty() && word.chars().all(is_unsegmented_script_char)
}

fn matches_acronym_initials(source_words: &[&str], qw: PreparedQueryWord<'_>) -> bool {
    let q_len = qw.char_len;
    if !(2..=5).contains(&q_len) || source_words.len() < q_len {
        return false;
    }
    if qw.word.is_ascii() {
        let qb = qw.word.as_bytes();
        return source_words.windows(q_len).any(|window| {
            window
                .iter()
                .zip(qb)
                .all(|(sw, &b)| sw.as_bytes().first() == Some(&b))
        });
    }
    source_words.windows(q_len).any(|window| {
        window
            .iter()
            .zip(qw.word.chars())
            .all(|(sw, qc)| sw.starts_with(qc))
    })
}

// Equivalent setting names only: related features (camera/microphone, width/height) differ.
const SETTINGS_SYNONYM_GROUPS: &[&[&str]] = &[
    &["hotkey", "shortcut", "keybind"],
    &["audio", "sound"],
    &["microphone", "mic"],
    &["camera", "webcam"],
    &["theme", "skin"],
    &["fps", "framerate"],
    &["password", "passcode"],
    &["startup", "autostart", "boot"],
    &["translate", "translation"],
    &["update", "upgrade"],
    &["subtitle", "subtitles", "caption", "captions"],
    &["opacity", "transparency"],
    &["size", "dimension", "dimensions"],
    &["lyric", "lyrics"],
];

fn matches_settings_synonym(source_words: &[&str], query_word: &str) -> bool {
    SETTINGS_SYNONYM_GROUPS.iter().any(|group| {
        group.contains(&query_word) && source_words.iter().any(|word| group.contains(word))
    })
}

const SYNONYM_GROUPS: [&[&str]; 12] = [
    &[
        "hotkey", "shortcut", "keybind", "phim", "tat", "alt", "space",
    ],
    &[
        "audio",
        "sound",
        "volume",
        "speaker",
        "mixer",
        "equalizer",
        "loa",
    ],
    &[
        "microphone",
        "mic",
        "camera",
        "webcam",
        "privacy",
        "indicator",
    ],
    &[
        "theme",
        "dark",
        "skin",
        "appearance",
        "glass",
        "liquid",
        "refraction",
        "blur",
    ],
    &[
        "fps",
        "hz",
        "framerate",
        "frame",
        "smooth",
        "performance",
        "gpu",
        "hardware",
    ],
    &[
        "pin", "passcode", "password", "vault", "lock", "personal", "khoa",
    ],
    &[
        "clipboard",
        "tray",
        "shelf",
        "file",
        "history",
        "khay",
        "tep",
    ],
    &[
        "startup",
        "boot",
        "launch",
        "autostart",
        "login",
        "windows",
        "khoi",
    ],
    &[
        "translate",
        "translation",
        "language",
        "dictionary",
        "currency",
        "dich",
        "ngon",
    ],
    &[
        "update",
        "version",
        "changelog",
        "release",
        "upgrade",
        "cap",
        "nhat",
    ],
    &[
        "width",
        "height",
        "size",
        "scale",
        "dimension",
        "radius",
        "corner",
        "offset",
    ],
    &[
        "lyrics", "subtitle", "caption", "karaoke", "youtube", "spotify", "canvas",
    ],
];

const SYNONYM_FIRST_BYTE_MASKS: [u32; 12] = [
    group_first_byte_mask(SYNONYM_GROUPS[0]),
    group_first_byte_mask(SYNONYM_GROUPS[1]),
    group_first_byte_mask(SYNONYM_GROUPS[2]),
    group_first_byte_mask(SYNONYM_GROUPS[3]),
    group_first_byte_mask(SYNONYM_GROUPS[4]),
    group_first_byte_mask(SYNONYM_GROUPS[5]),
    group_first_byte_mask(SYNONYM_GROUPS[6]),
    group_first_byte_mask(SYNONYM_GROUPS[7]),
    group_first_byte_mask(SYNONYM_GROUPS[8]),
    group_first_byte_mask(SYNONYM_GROUPS[9]),
    group_first_byte_mask(SYNONYM_GROUPS[10]),
    group_first_byte_mask(SYNONYM_GROUPS[11]),
];

const fn group_first_byte_mask(group: &[&str]) -> u32 {
    let mut mask = 0u32;
    let mut i = 0;
    while i < group.len() {
        let bytes = group[i].as_bytes();
        if !bytes.is_empty() && bytes[0] >= b'a' && bytes[0] <= b'z' {
            mask |= 1u32 << (bytes[0] - b'a');
        }
        i += 1;
    }
    mask
}

const SYNONYM_LEN_MASKS: [u32; 12] = [
    group_len_mask(SYNONYM_GROUPS[0]),
    group_len_mask(SYNONYM_GROUPS[1]),
    group_len_mask(SYNONYM_GROUPS[2]),
    group_len_mask(SYNONYM_GROUPS[3]),
    group_len_mask(SYNONYM_GROUPS[4]),
    group_len_mask(SYNONYM_GROUPS[5]),
    group_len_mask(SYNONYM_GROUPS[6]),
    group_len_mask(SYNONYM_GROUPS[7]),
    group_len_mask(SYNONYM_GROUPS[8]),
    group_len_mask(SYNONYM_GROUPS[9]),
    group_len_mask(SYNONYM_GROUPS[10]),
    group_len_mask(SYNONYM_GROUPS[11]),
];

const fn group_len_mask(group: &[&str]) -> u32 {
    let mut mask = 0u32;
    let mut i = 0;
    while i < group.len() {
        let len = group[i].len();
        if len < 32 {
            mask |= 1u32 << len;
        }
        i += 1;
    }
    mask
}

const fn combined_synonym_filters(mut rem: u16) -> (u32, u32) {
    let (mut first_bytes, mut len_mask) = (0u32, 0u32);
    while rem != 0 {
        let idx = rem.trailing_zeros() as usize;
        rem &= rem - 1;
        if idx < SYNONYM_GROUPS.len() {
            first_bytes |= SYNONYM_FIRST_BYTE_MASKS[idx];
            len_mask |= SYNONYM_LEN_MASKS[idx];
        }
    }
    (first_bytes, len_mask)
}

fn matches_semantic_synonym(source_words: &[&str], qw: PreparedQueryWord<'_>) -> bool {
    if qw.synonym_mask == 0 {
        return false;
    }
    source_words.iter().any(|&sw| {
        sw.len() < 32
            && (qw.synonym_len_mask & (1u32 << sw.len())) != 0
            && sw.as_bytes().first().is_some_and(|&b| {
                b.is_ascii_lowercase() && (qw.synonym_first_bytes & (1u32 << (b - b'a'))) != 0
            })
            && synonym_group_contains(sw, qw.synonym_mask)
    })
}

fn synonym_group_contains(sw: &str, mut rem: u16) -> bool {
    while rem != 0 {
        let idx = rem.trailing_zeros() as usize;
        rem &= rem - 1;
        if let Some(group) = SYNONYM_GROUPS.get(idx)
            && group.contains(&sw)
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn normalization_handles_ascii_and_vietnamese() {
        assert_eq!(normalize("", None), "");
        assert_eq!(normalize("   \t\r\n  ", None), "");
        assert_eq!(normalize("---!!!***", None), "");
        assert_eq!(
            normalize("Liquid Glass — Blur & Opacity!", None),
            "liquid glass blur opacity"
        );
        assert_eq!(normalize("Độ mờ Kính Lỏng", None), "do mo kinh long");
        assert_eq!(
            normalize("ĐƯỜNG DẪN TIẾNG VIỆT", None),
            "duong dan tieng viet"
        );
        assert_eq!(normalize("ﬁle café 240Hz", None), "file cafe 240hz");
    }

    #[test]
    fn evaluate_batch_caps_at_512_matches() {
        let row_arena = "blur";
        let rows = vec![
            SearchRowSpan {
                title_offset: 0,
                title_len: 4,
                content_offset: 0,
                content_len: 4,
                combined_offset: 0,
                combined_len: 4,
            };
            1024
        ];
        let out = evaluate_batch(row_arena, &rows, "blur", None);
        assert_eq!(out.matches.len(), 512);
        assert_eq!(out.matches[0].row_index, 0);
        assert_eq!(out.matches[7].row_index, 7);
    }

    fn search_rows(rows: &[(&str, &str, &str)], query: &str) -> Vec<usize> {
        let mut arena = String::new();
        let mut spans = Vec::new();
        for &(title, content, section) in rows {
            let (text, mut span) = normalize_row(title, content, section, None);
            let offset = arena.len();
            span.title_offset += offset;
            span.content_offset += offset;
            span.combined_offset += offset;
            arena.push_str(&text);
            spans.push(span);
        }
        evaluate_batch(&arena, &spans, query, None)
            .matches
            .iter()
            .map(|entry| entry.row_index)
            .collect()
    }

    const EXPAND_SEARCH_ROWS: &[(&str, &str, &str)] = &[
        (
            "Battery source",
            "Choose which battery appears in the expanded notch",
            "Devices",
        ),
        (
            "Enable weather",
            "Show current weather in the expanded notch",
            "System",
        ),
        (
            "Show Spotify lyrics",
            "Display synced lyrics inside the expanded notch",
            "Advanced",
        ),
        (
            "Expand on hover",
            "Expand the notch automatically when hovering near it",
            "Behavior",
        ),
        (
            "Expand Delay",
            "How long to wait before the notch expands",
            "Behavior",
        ),
        (
            "Reopen last view on expand",
            "Restore the last opened view",
            "Behavior",
        ),
        (
            "Expanded widget",
            "Choose which widget shows in the expanded notch",
            "Appearance",
        ),
    ];

    #[test]
    fn expand_search_excludes_incidental_description_matches() {
        for query in ["expand", "expnad"] {
            let mut matches = search_rows(EXPAND_SEARCH_ROWS, query);
            matches.sort_unstable();
            assert_eq!(matches, [3, 4, 5, 6], "query={query}");
        }
    }

    #[test]
    fn literal_titles_take_priority_over_broad_synonyms_and_sections() {
        let rows = [
            ("Height", "Adjust the height", "Appearance"),
            ("Width", "Adjust the width", "Appearance"),
            ("Corner radius", "Round the corners", "Appearance"),
        ];
        assert_eq!(search_rows(&rows, "width"), [1]);
        assert_eq!(search_rows(&rows, "height"), [0]);
    }

    #[test]
    fn title_matches_survive_a_full_batch_of_description_matches() {
        let mut rows = vec![
            (
                "Battery source",
                "Show battery in the expanded notch",
                "Devices"
            );
            MAX_BATCH_MATCHES
        ];
        rows.push(("Expand on hover", "Open the notch", "Behavior"));
        for query in ["expand", "expnad"] {
            assert_eq!(search_rows(&rows, query), [MAX_BATCH_MATCHES]);
        }
    }

    #[test]
    fn search_falls_back_to_descriptions_options_and_sections() {
        let rows = [
            (
                "Expanded widget",
                "Choose a widget Clock Calendar",
                "Appearance",
            ),
            (
                "Enable weather",
                "Enter a city name for the forecast",
                "System",
            ),
        ];
        for query in ["clock", "appearance clock", "widget clock"] {
            assert_eq!(search_rows(&rows, query), [0], "query={query}");
        }
        assert_eq!(search_rows(&rows, "forecast"), [1]);
        assert_eq!(search_rows(&rows, "widget battery"), [] as [usize; 0]);
    }

    #[test]
    fn localized_title_matches_still_ignore_diacritics_and_word_order() {
        let rows = [
            ("Thời tiết", "Hiển thị trong notch mở rộng", "Hệ thống"),
            ("Mở rộng khi di chuột", "Tự động mở notch", "Hành vi"),
            ("アニメーション速度", "ノッチの動作速度を設定します", "一般"),
        ];
        assert_eq!(search_rows(&rows, "rong mo"), [1]);
        assert_eq!(search_rows(&rows, "速度"), [2]);
    }

    #[test]
    fn settings_reject_related_topics_and_accidental_word_fragments() {
        for (title, query) in [
            ("Microphone", "camera"),
            ("Height", "width"),
            ("History", "clipboard"),
            ("Language", "translate"),
            ("Spotify", "lyrics"),
            ("Password", "pin"),
            ("Separate", "rate"),
            ("Mapping", "pin"),
            ("Update", "cap"),
        ] {
            assert!(
                search_rows(&[(title, title, "Settings")], query).is_empty(),
                "{title}: {query}"
            );
        }
    }

    #[test]
    fn section_qualified_queries_still_require_the_setting_keyword() {
        let rows = [
            ("Width", "Adjust the width", "Appearance"),
            ("Height", "Adjust the height", "Appearance"),
            ("Blur", "Change blur intensity", "Appearance"),
        ];
        for query in ["appearance width", "width appearance"] {
            assert_eq!(search_rows(&rows, query), [0], "query={query}");
        }
        assert_eq!(search_rows(&rows, "appearance height"), [1]);
        assert_eq!(search_rows(&rows, "appearance blur"), [2]);
        assert_eq!(search_rows(&rows, "appearance camera"), [] as [usize; 0]);
    }

    #[test]
    fn settings_keep_precise_aliases_and_title_acronyms() {
        for (title, query) in [
            ("Hotkey", "shortcut"),
            ("Webcam", "camera"),
            ("Opacity", "transparency"),
            ("Subtitles", "captions"),
            ("Hide on fullscreen", "screen"),
            ("Liquid Glass Blur", "lgb"),
        ] {
            assert_eq!(
                search_rows(&[(title, title, "Settings")], query),
                [0],
                "{title}: {query}"
            );
        }
        assert_eq!(
            search_rows(&[("Weather", "Show current weather", "System")], "sc"),
            [] as [usize; 0]
        );
    }

    #[test]
    fn general_search_keeps_its_existing_topic_and_substring_matching() {
        assert!(get_normalized_score("microphone", "camera", false) > 0);
        assert!(get_normalized_score("separate", "rate", false) > 0);
    }

    #[test]
    fn multiword_queries_can_span_title_description_and_section_with_one_typo() {
        let rows = [
            ("Opacity", "Adjust transparency", "Appearance"),
            ("Width", "Horizontal size", "Appearance"),
            ("Microphone", "Input volume", "Privacy"),
        ];
        for query in [
            "appearance opactiy",
            "opactiy appearance",
            "appearnace opacity",
        ] {
            assert_eq!(search_rows(&rows, query), [0], "query={query}");
        }
        for query in ["width horizontal", "appearance horizontal width"] {
            assert_eq!(search_rows(&rows, query), [1], "query={query}");
        }
        for query in ["appearnace opactiy", "appearance unknown", "width opactiy"] {
            assert!(search_rows(&rows, query).is_empty(), "query={query}");
        }
    }

    #[test]
    fn exact_title_ranks_above_prefix_despite_description_matches() {
        let rows = [
            ("Clockwise animation", "Clockwise motion", "Appearance"),
            ("Clock", "Choose a style", "Appearance"),
        ];
        assert_eq!(search_rows(&rows, "clock"), [1, 0]);
    }

    #[test]
    fn batch_limit_keeps_the_best_matches_and_preserves_tie_order() {
        let mut rows =
            vec![("Clockwise animation", "Clockwise motion", "Appearance"); MAX_BATCH_MATCHES];
        rows.push(("Clock", "Choose a style", "Appearance"));
        let matches = search_rows(&rows, "clock");
        assert_eq!(matches.len(), MAX_BATCH_MATCHES);
        assert_eq!(matches[0], MAX_BATCH_MATCHES);
        assert_eq!(
            &matches[1..],
            (0..MAX_BATCH_MATCHES - 1).collect::<Vec<_>>()
        );
    }

    fn miri_config() -> ProptestConfig {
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

    proptest! {
        #![proptest_config(miri_config())]

        #[test]
        fn normalize_output_never_has_leading_trailing_or_double_spaces(s in "\\PC{0,64}") {
            let norm = normalize(&s, None);
            prop_assert!(!norm.starts_with(' '));
            prop_assert!(!norm.ends_with(' '));
            prop_assert!(!norm.contains("  "));
        }
    }
}
