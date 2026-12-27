//! Localization catalog, fallback chain, JSON merging, and cross-language search index.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::VnCoreError;

pub mod defaults;

pub use defaults::{
    DEFAULT_LANGUAGE_ORDER, is_rtl_culture, resolve_default_culture, resolve_flow_direction,
};

/// Maximum external locale JSON file size accepted (`2 MiB`).
pub const MAX_EXTERNAL_LOCALE_FILE_BYTES: u64 = 2 * 1024 * 1024;
const FALLBACK_LANGUAGE: &str = "en";
const EMBEDDED_PREFIX: &str = "VNotch.Locales.";
const EMBEDDED_SUFFIX: &str = ".json";

/// Available language entry returned by [`LocaleService::available_languages`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageEntry {
    /// Short language code (e.g. `"en"`, `"vi"`).
    pub code: String,
    /// Display name from `_metadata.name` or fallback code.
    pub name: String,
}

/// Optional configuration JSON accepted by [`LocaleService::from_config_json`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LocaleConfig {
    /// Additional external directories containing `<code>.json` locale overrides.
    pub external_dirs: Vec<PathBuf>,
}

#[derive(Clone, PartialEq, Eq)]
enum LocaleSource {
    Embedded(&'static [u8]),
    ExternalFile(PathBuf),
}

#[derive(Clone)]
struct LocaleMetadata {
    name: String,
    culture: String,
}

const FX_HASH_K: u64 = 0x517c_c1b7_2722_0a95;

#[derive(Clone, Default)]
struct FastBuildHasher;

struct FastHasher(u64);

impl BuildHasher for FastBuildHasher {
    type Hasher = FastHasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        FastHasher(FX_HASH_K)
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let h = self.0 ^ (self.0 >> 32);
        h.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        let mut h = self.0;
        while let Some((chunk, rest)) = bytes.split_first_chunk::<8>() {
            h = (h.rotate_left(5) ^ u64::from_le_bytes(*chunk)).wrapping_mul(FX_HASH_K);
            bytes = rest;
        }
        if let Some((chunk, rest)) = bytes.split_first_chunk::<4>() {
            h = (h.rotate_left(5) ^ u64::from(u32::from_le_bytes(*chunk))).wrapping_mul(FX_HASH_K);
            bytes = rest;
        }
        for &b in bytes {
            h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(FX_HASH_K);
        }
        self.0 = h;
    }

    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(FX_HASH_K);
    }
}

type FastLocaleMap = HashMap<String, String, FastBuildHasher>;

/// Immutable active locale snapshot keeping `"en"` and the pre-merged active catalog in memory.
struct LocaleCatalog {
    fallback: Arc<FastLocaleMap>,
    active_code: String,
    active_merged: Arc<FastLocaleMap>,
}

struct LocaleState {
    discovered: DiscoveredLocales,
    catalog: Arc<LocaleCatalog>,
    reverse_index: Option<Arc<TranslationIndex>>,
    generation: u64,
}

struct DiscoveredLocales {
    sources: HashMap<String, Vec<LocaleSource>>,
    canonical_codes: HashMap<String, String>,
    metadata: HashMap<String, LocaleMetadata>,
}

/// Thread-safe localization engine with immutable `Arc` snapshots and inactive-locale eviction.
pub struct LocaleService {
    state: RwLock<LocaleState>,
}

impl LocaleService {
    /// Creates a localization service with built-in embedded locales and optional external directories.
    #[must_use]
    pub fn new(external_dirs: &[PathBuf]) -> Self {
        let mut discovered = DiscoveredLocales {
            sources: HashMap::new(),
            canonical_codes: HashMap::new(),
            metadata: HashMap::new(),
        };

        for &(code, bytes) in defaults::EMBEDDED_LOCALES {
            register_source(code, LocaleSource::Embedded(bytes), bytes, &mut discovered);
        }

        for dir in external_dirs {
            discover_external_dir(dir, &mut discovered);
        }

        let en_table = Arc::new(load_locale_strings(FALLBACK_LANGUAGE, &discovered.sources));
        let catalog = Arc::new(LocaleCatalog {
            active_merged: Arc::clone(&en_table),
            fallback: en_table,
            active_code: FALLBACK_LANGUAGE.to_owned(),
        });

        Self {
            state: RwLock::new(LocaleState {
                discovered,
                catalog,
                reverse_index: None,
                generation: 0,
            }),
        }
    }

    /// Parses optional UTF-8 `LocaleConfig` JSON (empty bytes selects built-in locales only).
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `config_json` is non-empty and malformed.
    pub fn from_config_json(config_json: &[u8]) -> Result<Self, VnCoreError> {
        let trimmed = strip_utf8_bom(config_json);
        let config = if trimmed.iter().all(u8::is_ascii_whitespace) {
            LocaleConfig::default()
        } else {
            serde_json::from_slice::<LocaleConfig>(trimmed)
                .map_err(|_| VnCoreError::InvalidArg("invalid locale config JSON"))?
        };
        Ok(Self::new(&config.external_dirs))
    }

    /// Returns the currently active language code.
    #[must_use]
    pub fn current_language(&self) -> String {
        self.state.read().catalog.active_code.clone()
    }

    /// Returns the active locale's culture tag without reloading the catalog.
    #[must_use]
    pub fn current_culture(&self) -> String {
        let state = self.state.read();
        resolve_culture_in(&state.discovered.metadata, &state.catalog.active_code)
    }

    /// Resolves `language` case-insensitively to its canonical registered code (or `"en"` fallback).
    #[must_use]
    pub fn canonical_language(&self, language: &str) -> String {
        let lower = language.trim().to_ascii_lowercase();
        self.state
            .read()
            .discovered
            .canonical_codes
            .get(&lower)
            .cloned()
            .unwrap_or_else(|| FALLBACK_LANGUAGE.to_owned())
    }

    /// Returns sorted keys present for `language` (empty when unregistered).
    #[must_use]
    pub fn keys_for_language(&self, language: &str) -> Vec<String> {
        let lower = language.trim().to_ascii_lowercase();
        let guard = self.state.read();
        if !guard.discovered.sources.contains_key(&lower) {
            return Vec::new();
        }
        let table = load_locale_strings(&lower, &guard.discovered.sources);
        let mut keys: Vec<String> = table.into_keys().collect();
        keys.sort();
        keys
    }

    /// Discovers and merges valid external `*.json` (`<= 2 MiB`) locale files from `dir` in-place under lock.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `dir` is empty.
    pub fn discover_dir(&self, dir: &Path) -> Result<(), VnCoreError> {
        if dir.as_os_str().is_empty() {
            return Err(VnCoreError::InvalidArg("locale directory cannot be empty"));
        }
        let mut incoming = DiscoveredLocales {
            sources: HashMap::new(),
            canonical_codes: HashMap::new(),
            metadata: HashMap::new(),
        };
        discover_external_dir(dir, &mut incoming);
        if incoming.sources.is_empty() {
            return Ok(());
        }
        let mut guard = self.state.write();
        merge_discovered_locales(&mut guard.discovered, incoming);
        rebuild_active_catalog(&mut guard);
        Ok(())
    }

    /// Switches active language (falling back to `"en"` if unknown), evicting inactive locales,
    /// and returns the resolved culture string (e.g. `"vi-VN"`).
    pub fn set_language(&self, language: &str) -> String {
        let lookup_key = language.to_ascii_lowercase();
        let mut guard = self.state.write();
        let next = guard
            .discovered
            .canonical_codes
            .get(&lookup_key)
            .cloned()
            .unwrap_or_else(|| FALLBACK_LANGUAGE.to_owned());

        if !guard.catalog.active_code.eq_ignore_ascii_case(&next) {
            let active_merged =
                build_merged_for(&next, &guard.catalog.fallback, &guard.discovered.sources);
            guard.catalog = Arc::new(LocaleCatalog {
                fallback: Arc::clone(&guard.catalog.fallback),
                active_code: next.clone(),
                active_merged,
            });
            guard.generation = guard.generation.wrapping_add(1);
            guard.reverse_index = None;
        }
        resolve_culture_in(&guard.discovered.metadata, &next)
    }

    /// Looks up `key` in the active language, falling back to `"en"`, then `key` itself.
    #[must_use]
    pub fn get(&self, key: &str) -> String {
        self.get_with(key, str::to_owned)
    }

    /// Borrows the resolved localization string under a brief shared read lock without cloning.
    pub fn get_with<R>(&self, key: &str, f: impl FnOnce(&str) -> R) -> R {
        let guard = self.state.read();
        let val = guard
            .catalog
            .active_merged
            .get(key)
            .map_or(key, String::as_str);
        f(val)
    }

    /// Returns available languages in preferred display order followed by community locales.
    #[must_use]
    pub fn available_languages(&self) -> Vec<LanguageEntry> {
        let guard = self.state.read();
        let d = &guard.discovered;
        let mut out = Vec::with_capacity(d.sources.len());
        let mut seen = HashSet::new();

        for &code in DEFAULT_LANGUAGE_ORDER {
            let key = code.to_ascii_lowercase();
            if d.sources.contains_key(&key) && seen.insert(key.clone()) {
                out.push(make_language_entry_in(d, &key));
            }
        }

        let mut extras: Vec<String> = d
            .canonical_codes
            .values()
            .filter(|c| !seen.contains(&c.to_ascii_lowercase()))
            .cloned()
            .collect();
        extras.sort_by_key(|a| a.to_ascii_lowercase());
        for code in extras {
            let key = code.to_ascii_lowercase();
            if seen.insert(key.clone()) {
                out.push(make_language_entry_in(d, &key));
            }
        }
        out
    }

    /// Returns all known translations matching `text` across all discovered locales.
    #[must_use]
    pub fn find_translations(&self, text: &str) -> Vec<String> {
        if text.trim().is_empty() {
            return Vec::new();
        }
        let index = self.get_or_build_reverse_index();
        find_translations_in_index(&index, text)
    }

    fn get_or_build_reverse_index(&self) -> Arc<TranslationIndex> {
        let epoch = {
            let guard = self.state.read();
            if let Some(existing) = guard.reverse_index.as_ref() {
                return Arc::clone(existing);
            }
            guard.generation
        };
        let built = Arc::new(self.build_full_translation_index());
        let mut guard = self.state.write();
        if guard.generation != epoch {
            return guard
                .reverse_index
                .as_ref()
                .map_or_else(|| Arc::clone(&built), Arc::clone);
        }
        Arc::clone(guard.reverse_index.get_or_insert(built))
    }

    /// Drops the reverse translation index; the next lookup rebuilds it.
    pub fn release_translation_index(&self) {
        let mut guard = self.state.write();
        guard.reverse_index = None;
        guard.generation = guard.generation.wrapping_add(1);
    }

    fn build_full_translation_index(&self) -> TranslationIndex {
        let guard = self.state.read();
        let d = &guard.discovered;
        let mut ordered_codes = Vec::with_capacity(d.sources.len());
        let mut seen = HashSet::new();
        for &code in DEFAULT_LANGUAGE_ORDER {
            let key = code.to_ascii_lowercase();
            if d.sources.contains_key(&key) && seen.insert(key.clone()) {
                ordered_codes.push(key);
            }
        }
        let mut rest: Vec<String> = d
            .sources
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        rest.sort();
        ordered_codes.extend(rest);

        let tables: Vec<FastLocaleMap> = ordered_codes
            .iter()
            .map(|c| load_locale_strings(c, &d.sources))
            .collect();
        let refs: Vec<&FastLocaleMap> = tables.iter().collect();
        build_translation_index(&refs)
    }
}

fn merge_discovered_locales(dst: &mut DiscoveredLocales, src: DiscoveredLocales) {
    for (lower, list) in src.sources {
        let entry = dst.sources.entry(lower).or_default();
        for item in list {
            if !entry.contains(&item) {
                entry.push(item);
            }
        }
    }
    for (lower, code) in src.canonical_codes {
        dst.canonical_codes.entry(lower).or_insert(code);
    }
    for (lower, meta) in src.metadata {
        dst.metadata.insert(lower, meta);
    }
}

fn rebuild_active_catalog(guard: &mut LocaleState) {
    let fallback = Arc::new(load_locale_strings(
        FALLBACK_LANGUAGE,
        &guard.discovered.sources,
    ));
    let active_code = guard.catalog.active_code.clone();
    let active_merged = build_merged_for(&active_code, &fallback, &guard.discovered.sources);
    guard.catalog = Arc::new(LocaleCatalog {
        fallback,
        active_code,
        active_merged,
    });
    guard.generation = guard.generation.wrapping_add(1);
    guard.reverse_index = None;
}

fn build_merged_for(
    code: &str,
    fallback: &Arc<FastLocaleMap>,
    sources: &HashMap<String, Vec<LocaleSource>>,
) -> Arc<FastLocaleMap> {
    if code.eq_ignore_ascii_case(FALLBACK_LANGUAGE) {
        return Arc::clone(fallback);
    }
    let mut merged = (**fallback).clone();
    merged.extend(load_locale_strings(&code.to_ascii_lowercase(), sources));
    Arc::new(merged)
}

fn resolve_culture_in(metadata: &HashMap<String, LocaleMetadata>, code: &str) -> String {
    if let Some(meta) = metadata.get(&code.to_ascii_lowercase())
        && !meta.culture.trim().is_empty()
    {
        return meta.culture.clone();
    }
    resolve_default_culture(code).to_owned()
}

fn make_language_entry_in(d: &DiscoveredLocales, lower_key: &str) -> LanguageEntry {
    let code = d
        .canonical_codes
        .get(lower_key)
        .cloned()
        .unwrap_or_else(|| lower_key.to_owned());
    let name = d
        .metadata
        .get(lower_key)
        .map(|m| m.name.trim())
        .filter(|n| !n.is_empty())
        .map_or_else(|| code.clone(), str::to_owned);
    LanguageEntry { code, name }
}

/// Extracts `(start, len)` of the locale code from `"VNotch.Locales.<code>.json"`.
#[must_use]
pub fn extract_embedded_resource_code(resource_name: &str) -> Option<(usize, usize)> {
    if resource_name.len() <= EMBEDDED_PREFIX.len() + EMBEDDED_SUFFIX.len() {
        return None;
    }
    let bytes = resource_name.as_bytes();
    if !bytes[..EMBEDDED_PREFIX.len()].eq_ignore_ascii_case(EMBEDDED_PREFIX.as_bytes())
        || !bytes[bytes.len() - EMBEDDED_SUFFIX.len()..]
            .eq_ignore_ascii_case(EMBEDDED_SUFFIX.as_bytes())
    {
        return None;
    }
    let start = EMBEDDED_PREFIX.len();
    let len = resource_name.len() - EMBEDDED_PREFIX.len() - EMBEDDED_SUFFIX.len();
    (len > 0).then_some((start, len))
}

/// Validates that an external locale file exists, is non-empty, and is `<= 2 MiB`.
#[must_use]
pub fn is_valid_external_locale_file(path: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    fs::metadata(path).is_ok_and(|meta| {
        meta.is_file() && meta.len() > 0 && meta.len() <= MAX_EXTERNAL_LOCALE_FILE_BYTES
    })
}

struct MaybeString(Option<String>);

struct MaybeStringVisitor;

impl<'de> Visitor<'de> for MaybeStringVisitor {
    type Value = MaybeString;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
        Ok(MaybeString(Some(v.to_owned())))
    }

    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
        Ok(MaybeString(Some(v)))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(MaybeString(None))
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(MaybeString(None))
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(MaybeString(None))
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(MaybeString(None))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(MaybeString(None))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(MaybeString(None))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
        Ok(MaybeString(None))
    }
}

impl<'de> Deserialize<'de> for MaybeString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(MaybeStringVisitor)
    }
}

struct LocaleMergeVisitor<'a, S>(&'a mut HashMap<String, String, S>);

impl<'de, S: BuildHasher> Visitor<'de> for LocaleMergeVisitor<'_, S> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object mapping translation keys to strings")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while let Some((key, MaybeString(maybe_text))) = map.next_entry::<String, MaybeString>()? {
            let Some(text) = maybe_text else {
                continue;
            };
            if key.is_empty() || key.starts_with('_') || key == text {
                continue;
            }
            insert_merged_entry(self.0, key, text);
        }
        Ok(())
    }
}

struct LocaleStagingVisitor<'a>(&'a mut Vec<(String, String)>);

impl<'de> Visitor<'de> for LocaleStagingVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object mapping translation keys to strings")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while let Some((key, MaybeString(maybe_text))) = map.next_entry::<String, MaybeString>()? {
            let Some(text) = maybe_text else {
                continue;
            };
            if key.is_empty() || key.starts_with('_') || key == text {
                continue;
            }
            self.0.push((key, text));
        }
        Ok(())
    }
}

fn insert_merged_entry<S: BuildHasher>(
    target: &mut HashMap<String, String, S>,
    key: String,
    text: String,
) {
    match target.entry(key) {
        Entry::Occupied(mut occupied) => {
            if !text.trim().is_empty() {
                occupied.insert(text);
            }
        }
        Entry::Vacant(vacant) => {
            vacant.insert(text);
        }
    }
}

/// Atomically merges a UTF-8 locale JSON object (with optional BOM) into `target`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on empty, non-object, or malformed JSON without mutating `target`.
pub fn merge_locale_json<S: BuildHasher>(
    target: &mut HashMap<String, String, S>,
    utf8_json: &[u8],
) -> Result<(), VnCoreError> {
    if utf8_json.is_empty() {
        return Err(VnCoreError::InvalidArg("locale JSON cannot be empty"));
    }
    let payload = strip_utf8_bom(utf8_json);
    let mut staged = Vec::new();
    let mut de = serde_json::Deserializer::from_slice(payload);
    de.deserialize_map(LocaleStagingVisitor(&mut staged))
        .map_err(|_| VnCoreError::InvalidArg("invalid locale JSON"))?;
    de.end()
        .map_err(|_| VnCoreError::InvalidArg("invalid locale JSON"))?;
    for (key, text) in staged {
        insert_merged_entry(target, key, text);
    }
    Ok(())
}

fn merge_locale_json_streaming<S: BuildHasher>(
    target: &mut HashMap<String, String, S>,
    utf8_json: &[u8],
) -> Result<(), VnCoreError> {
    if utf8_json.is_empty() {
        return Err(VnCoreError::InvalidArg("locale JSON cannot be empty"));
    }
    let payload = strip_utf8_bom(utf8_json);
    let mut de = serde_json::Deserializer::from_slice(payload);
    de.deserialize_map(LocaleMergeVisitor(target))
        .map_err(|_| VnCoreError::InvalidArg("invalid locale JSON"))?;
    de.end()
        .map_err(|_| VnCoreError::InvalidArg("invalid locale JSON"))
}

/// Builds a case-insensitive reverse translation index across multiple locale tables.
#[must_use]
pub fn build_translation_index<S: BuildHasher>(
    tables: &[&HashMap<String, String, S>],
) -> TranslationIndex {
    // Each distinct string is stored once; groups and lists hold `u32` ids so that
    // every spelling of a group shares one list instead of cloning its strings.
    let mut pool: Vec<Box<str>> = Vec::new();
    let mut pool_ids: HashMap<&str, u32> = HashMap::new();
    // All locales are compared within each key. Fold each distinct spelling once
    // instead of allocating two lowercase strings for every pair of translations.
    let mut folded: Vec<Box<str>> = Vec::new();
    let mut by_key: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for table in tables {
        for (key, value) in *table {
            if value.trim().is_empty() {
                continue;
            }
            let id = *pool_ids.entry(value.as_str()).or_insert_with(|| {
                pool.push(value.as_str().into());
                folded.push(value.to_lowercase().into());
                u32::try_from(pool.len() - 1).unwrap_or(u32::MAX)
            });
            let list = by_key.entry(key.as_str()).or_default();
            if !list
                .iter()
                .any(|&other| folded[other as usize] == folded[id as usize])
            {
                list.push(id);
            }
        }
    }
    drop(pool_ids);

    let mut index = TranslationIndex {
        pool,
        ..TranslationIndex::default()
    };
    for (_, group) in by_key {
        index.add_group(&group, &folded);
    }
    index.pool.shrink_to_fit();
    index.lists.shrink_to_fit();
    index.by_norm.shrink_to_fit();
    index
}

/// Case-insensitive reverse translation index with interned strings.
#[derive(Debug, Default)]
pub struct TranslationIndex {
    pool: Vec<Box<str>>,
    lists: Vec<Box<[u32]>>,
    by_norm: HashMap<Box<str>, u32>,
}

impl TranslationIndex {
    fn add_group(&mut self, group: &[u32], folded: &[Box<str>]) {
        let group_list = u32::try_from(self.lists.len()).unwrap_or(u32::MAX);
        self.lists.push(group.to_owned().into_boxed_slice());
        for &text_id in group {
            let norm = &folded[text_id as usize];
            let Some(list_id) = self.by_norm.get_mut(norm) else {
                self.by_norm.insert(norm.clone(), group_list);
                continue;
            };
            // Copy-on-write: other spellings may share the existing list.
            let existing = &self.lists[*list_id as usize];
            let mut merged: Vec<u32> = existing.to_vec();
            for &candidate in group {
                if !merged
                    .iter()
                    .any(|&e| folded[e as usize] == folded[candidate as usize])
                {
                    merged.push(candidate);
                }
            }
            if merged.len() != existing.len() {
                self.lists.push(merged.into_boxed_slice());
                *list_id = u32::try_from(self.lists.len() - 1).unwrap_or(u32::MAX);
            }
        }
    }
}

/// Queries a reverse index built by [`build_translation_index`].
#[must_use]
pub fn find_translations_in_index(index: &TranslationIndex, text: &str) -> Vec<String> {
    let norm = text.to_lowercase();
    match index.by_norm.get(norm.as_str()) {
        Some(&list_id) if !index.lists[list_id as usize].is_empty() => index.lists
            [list_id as usize]
            .iter()
            .map(|&id| index.pool[id as usize].to_string())
            .collect(),
        _ => vec![text.to_owned()],
    }
}

fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

#[derive(Deserialize)]
struct LocaleMetadataEnvelope {
    #[serde(default, rename = "_metadata")]
    metadata: Option<Value>,
}

fn parse_locale_metadata(utf8_json: &[u8]) -> Option<(Option<String>, Option<String>)> {
    let payload = strip_utf8_bom(utf8_json);
    let envelope: LocaleMetadataEnvelope = serde_json::from_slice(payload).ok()?;
    let Some(Value::Object(meta)) = envelope.metadata else {
        return Some((None, None));
    };
    let name = meta.get("name").and_then(Value::as_str).map(str::to_owned);
    let culture = meta
        .get("culture")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some((name, culture))
}

fn register_source(
    code: &str,
    source: LocaleSource,
    bytes: &[u8],
    discovered: &mut DiscoveredLocales,
) {
    let Some((name, culture)) = parse_locale_metadata(bytes) else {
        return;
    };
    let lower = code.to_ascii_lowercase();
    discovered
        .canonical_codes
        .entry(lower.clone())
        .or_insert_with(|| code.to_owned());
    discovered
        .sources
        .entry(lower.clone())
        .or_default()
        .push(source);
    if name.as_deref().is_some_and(|n| !n.trim().is_empty())
        || culture.as_deref().is_some_and(|c| !c.trim().is_empty())
    {
        discovered.metadata.insert(
            lower,
            LocaleMetadata {
                name: name.unwrap_or_else(|| code.to_owned()),
                culture: culture.unwrap_or_else(|| "en-US".to_owned()),
            },
        );
    }
}

fn discover_external_dir(dir: &Path, discovered: &mut DiscoveredLocales) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if !is_json || !is_valid_external_locale_file(&path) {
            continue;
        }
        let Some(code) = path.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
            continue;
        };
        if code.trim().is_empty() {
            continue;
        }
        if let Ok(bytes) = fs::read(&path) {
            register_source(&code, LocaleSource::ExternalFile(path), &bytes, discovered);
        }
    }
}

fn load_locale_strings(
    lower_code: &str,
    sources: &HashMap<String, Vec<LocaleSource>>,
) -> FastLocaleMap {
    let mut dict = FastLocaleMap::default();
    defaults::apply_built_in_defaults(lower_code, &mut dict);
    let Some(list) = sources.get(lower_code) else {
        return dict;
    };
    for source in list {
        match source {
            LocaleSource::Embedded(bytes) => {
                let _ = merge_locale_json_streaming(&mut dict, bytes);
            }
            LocaleSource::ExternalFile(path) => {
                if is_valid_external_locale_file(path)
                    && let Ok(bytes) = fs::read(path)
                {
                    let _ = merge_locale_json(&mut dict, &bytes);
                }
            }
        }
    }
    dict
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn extract_resource_code_matches_embedded_names() {
        assert_eq!(
            extract_embedded_resource_code("VNotch.Locales.vi.json"),
            Some((15, 2))
        );
        assert_eq!(
            extract_embedded_resource_code("vnotch.locales.zh-Hans.json"),
            Some((15, 7))
        );
        assert_eq!(extract_embedded_resource_code("VNotch.Locales..json"), None);
        assert_eq!(extract_embedded_resource_code("Other.en.json"), None);
    }

    #[test]
    fn reverse_index_shares_one_list_across_spellings_and_merges_copy_on_write() {
        let mut en = HashMap::new();
        en.insert("a".to_owned(), "Close".to_owned());
        en.insert("b".to_owned(), "Shut".to_owned());
        let mut vi = HashMap::new();
        vi.insert("a".to_owned(), "Đóng".to_owned());
        vi.insert("b".to_owned(), "Close".to_owned());
        vi.insert("c".to_owned(), "Open".to_owned());

        let idx = build_translation_index(&[&en, &vi]);
        // "Đóng" keeps the original group list; only "close" was widened.
        assert_eq!(
            find_translations_in_index(&idx, "đóng"),
            vec!["Close", "Đóng"]
        );
        assert_eq!(
            find_translations_in_index(&idx, "close"),
            vec!["Close", "Đóng", "Shut"]
        );
        assert_eq!(
            find_translations_in_index(&idx, "shut"),
            vec!["Shut", "Close"]
        );
        assert_eq!(find_translations_in_index(&idx, "open"), vec!["Open"]);
    }

    #[test]
    fn reverse_index_retains_first_spelling_per_key_when_unicode_values_overlap() {
        let first = HashMap::from([
            ("a".to_owned(), "ĐÓNG".to_owned()),
            ("b".to_owned(), "đóng".to_owned()),
        ]);
        let second = HashMap::from([
            ("a".to_owned(), "Đóng".to_owned()),
            ("b".to_owned(), "Закрыть".to_owned()),
        ]);
        let third = HashMap::from([
            ("a".to_owned(), "Close".to_owned()),
            ("b".to_owned(), "ЗАКРЫТЬ".to_owned()),
        ]);
        let index = build_translation_index(&[&first, &second, &third]);
        assert_eq!(
            find_translations_in_index(&index, "đóng"),
            ["ĐÓNG", "Close", "Закрыть"]
        );
        assert_eq!(
            find_translations_in_index(&index, "закрыть"),
            ["đóng", "Закрыть"]
        );
        assert_eq!(
            find_translations_in_index(&index, "CLOSE"),
            ["ĐÓNG", "Close"]
        );
    }

    #[test]
    fn reverse_index_deduplicates_case_insensitively() {
        let mut en = HashMap::new();
        en.insert("k.close".to_owned(), "Close".to_owned());
        en.insert("k.dup".to_owned(), "Close".to_owned());
        let mut vi = HashMap::new();
        vi.insert("k.close".to_owned(), "Đóng".to_owned());

        let idx = build_translation_index(&[&en, &vi]);
        assert_eq!(
            find_translations_in_index(&idx, "close"),
            vec!["Close", "Đóng"]
        );
        assert_eq!(
            find_translations_in_index(&idx, "unmatched"),
            vec!["unmatched"]
        );
    }

    #[test]
    fn invalid_merge_inputs_return_invalid_arg() {
        let mut map = HashMap::new();
        assert!(merge_locale_json(&mut map, b"").is_err());
        assert!(merge_locale_json(&mut map, b"[]").is_err());
        assert!(merge_locale_json(&mut map, b"{invalid").is_err());
    }

    #[test]
    fn merge_locale_json_is_atomic_on_midstream_malformed_json() {
        let mut map = HashMap::new();
        map.insert("existing".to_owned(), "Keep".to_owned());
        let malformed = br#"{"added.key":"Partial","existing":"Changed", bad_syntax"#;
        assert!(merge_locale_json(&mut map, malformed).is_err());
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("existing").map(String::as_str), Some("Keep"));
        assert!(!map.contains_key("added.key"));
    }

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 4,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig {
                cases: 64,
                ..ProptestConfig::default()
            }
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn merge_locale_json_never_panics_on_arbitrary_bytes(raw in prop::collection::vec(any::<u8>(), 0..256)) {
            let mut target = HashMap::new();
            let _ = merge_locale_json(&mut target, &raw);
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn discover_dir_merges_locales_keys_and_canonical_codes_in_place() {
        let dir = std::env::temp_dir().join("vnotch-core-locale-discover-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("fr-CA.json"),
            r#"{"_metadata":{"name":"Français","culture":"fr-CA"},"Custom.Hello":"Bonjour"}"#,
        )
        .unwrap();
        let max_len = usize::try_from(MAX_EXTERNAL_LOCALE_FILE_BYTES).unwrap();
        let oversized = vec![b' '; max_len + 16];
        fs::write(dir.join("huge.json"), oversized).unwrap();

        let svc = LocaleService::new(&[]);
        assert_eq!(svc.canonical_language("EN"), "en");
        assert_eq!(svc.canonical_language("missing"), "en");
        svc.discover_dir(&dir).unwrap();
        assert_eq!(svc.canonical_language("fr-ca"), "fr-CA");
        assert!(
            svc.keys_for_language("fr-ca")
                .iter()
                .any(|k| k == "Custom.Hello")
        );
        assert_eq!(svc.keys_for_language("huge"), [] as [String; 0]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(miri))]
    #[test]
    fn all_embedded_locales_match_english_keys_placeholders_and_direction() {
        let svc = LocaleService::new(&[]);
        let en_keys = svc.keys_for_language("en");
        let placeholders = |s: &str| {
            let mut out = Vec::new();
            let mut rest = s;
            while let Some((_, after)) = rest.split_once('{') {
                let Some((token, tail)) = after.split_once('}') else {
                    break;
                };
                out.push(token.to_owned());
                rest = tail;
            }
            out.sort();
            out.dedup();
            out
        };
        let en_ph: Vec<_> = en_keys.iter().map(|k| placeholders(&svc.get(k))).collect();
        assert_eq!(svc.available_languages().len(), 17);
        for &code in DEFAULT_LANGUAGE_ORDER {
            let culture = svc.set_language(code);
            assert_eq!(svc.current_culture(), culture);
            assert_eq!(is_rtl_culture(&culture), code == "ar");
            assert_eq!(svc.keys_for_language(code), en_keys, "{code}");
            for (k, expected) in en_keys.iter().zip(&en_ph) {
                assert_eq!(placeholders(&svc.get(k)), *expected, "{code}/{k}");
            }
        }
    }
}
