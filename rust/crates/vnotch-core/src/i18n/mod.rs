//! Localization catalog, fallback chain, JSON merging, and cross-language search index.

use std::borrow::Borrow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::hash::{BuildHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parking_lot::{Mutex, RwLock};
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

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

/// Compact string storing static embedded slices without heap allocation and owned strings as `Box<str>`.
#[derive(Clone, Debug)]
enum LocaleStr {
    Borrowed(&'static str),
    Owned(Box<str>),
}

impl LocaleStr {
    #[inline]
    fn as_str(&self) -> &str {
        match self {
            Self::Borrowed(s) => s,
            Self::Owned(s) => s,
        }
    }
}

impl Borrow<str> for LocaleStr {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl PartialEq for LocaleStr {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for LocaleStr {}

impl Hash for LocaleStr {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

#[derive(Clone)]
struct LocaleMetadata {
    name: LocaleStr,
    culture: LocaleStr,
}

#[inline]
fn find_embedded_locale(code: &str) -> Option<&'static defaults::EmbeddedLocaleEntry> {
    defaults::EMBEDDED_LOCALES
        .iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(code))
}

#[inline]
fn with_ascii_lower<R>(s: &str, f: impl FnOnce(&str) -> R) -> R {
    let bytes = s.as_bytes();
    if bytes.len() <= 32 {
        let mut buf = [0u8; 32];
        for (dst, &b) in buf.iter_mut().zip(bytes) {
            *dst = b.to_ascii_lowercase();
        }
        if let Ok(lower) = std::str::from_utf8(&buf[..bytes.len()]) {
            return f(lower);
        }
    }
    let owned = s.to_ascii_lowercase();
    f(&owned)
}

const FX_HASH_K: u64 = 0x517c_c1b7_2722_0a95;

#[derive(Debug, Clone, Default)]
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

type CompactLocaleMap = HashMap<LocaleStr, LocaleStr, FastBuildHasher>;

static EMBEDDED_LOCALE_CACHE: OnceLock<Mutex<HashMap<Box<str>, Arc<CompactLocaleMap>>>> =
    OnceLock::new();

fn embedded_locale_cache() -> &'static Mutex<HashMap<Box<str>, Arc<CompactLocaleMap>>> {
    EMBEDDED_LOCALE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[inline]
fn initial_locale_capacity() -> usize {
    defaults::embedded_key_count().max(64)
}

fn get_cached_embedded_locale(code: &str) -> Option<Arc<CompactLocaleMap>> {
    EMBEDDED_LOCALE_CACHE
        .get()
        .and_then(|cache| cache.lock().get(code).cloned())
}

fn get_or_load_embedded_locale(
    embedded: &'static defaults::EmbeddedLocaleEntry,
) -> Arc<CompactLocaleMap> {
    let cache = embedded_locale_cache();
    if let Some(existing) = cache.lock().get(embedded.code) {
        return Arc::clone(existing);
    }
    let mut dict =
        CompactLocaleMap::with_capacity_and_hasher(initial_locale_capacity(), FastBuildHasher);
    defaults::for_each_built_in_default(embedded.code, |k, v| {
        dict.insert(LocaleStr::Borrowed(k), LocaleStr::Borrowed(v));
    });
    let mut inflate_scratch = Vec::new();
    load_embedded_locale_into(embedded, &mut dict, &mut inflate_scratch);
    dict.shrink_to_fit();
    let built = Arc::new(dict);
    let mut guard = cache.lock();
    Arc::clone(
        guard
            .entry(Box::from(embedded.code))
            .or_insert_with(|| Arc::clone(&built)),
    )
}

fn load_locale_arc(lower_code: &str, external: &ExternalLocales) -> Arc<CompactLocaleMap> {
    let has_external = !external.sources.is_empty() && external.sources.contains_key(lower_code);
    if !has_external && let Some(embedded) = find_embedded_locale(lower_code) {
        return get_or_load_embedded_locale(embedded);
    }
    let mut dict = load_locale_strings(lower_code, external);
    dict.shrink_to_fit();
    Arc::new(dict)
}

/// Immutable active locale snapshot keeping `"en"` fallback and optional active overlay without cloning `"en"`.
struct LocaleCatalog {
    fallback: Arc<CompactLocaleMap>,
    active_code: LocaleStr,
    active: Option<Arc<CompactLocaleMap>>,
}

impl LocaleCatalog {
    #[inline]
    fn lookup<'a>(&'a self, key: &'a str) -> &'a str {
        if let Some(active) = self.active.as_deref()
            && let Some(val) = active.get(key)
        {
            return val.as_str();
        }
        self.fallback.get(key).map_or(key, LocaleStr::as_str)
    }
}

/// External directory overrides/additions only (zero heap allocations when `external_dirs` is empty).
#[derive(Default)]
struct ExternalLocales {
    sources: HashMap<Box<str>, Vec<PathBuf>>,
    canonical_codes: HashMap<Box<str>, Box<str>>,
    metadata: HashMap<Box<str>, LocaleMetadata>,
}

impl ExternalLocales {
    fn has_locale(&self, lower_code: &str) -> bool {
        find_embedded_locale(lower_code).is_some()
            || (!self.sources.is_empty() && self.sources.contains_key(lower_code))
    }

    fn resolve_canonical(&self, trimmed: &str) -> Option<LocaleStr> {
        if let Some(entry) = find_embedded_locale(trimmed) {
            return Some(LocaleStr::Borrowed(entry.code));
        }
        if self.canonical_codes.is_empty() {
            return None;
        }
        with_ascii_lower(trimmed, |lower| {
            self.canonical_codes
                .get(lower)
                .map(|code| LocaleStr::Owned(code.clone()))
        })
    }

    fn metadata_for(&self, lower_code: &str) -> Option<(&str, &str)> {
        if !self.metadata.is_empty()
            && let Some(ext) = self.metadata.get(lower_code)
        {
            return Some((ext.name.as_str(), ext.culture.as_str()));
        }
        find_embedded_locale(lower_code).and_then(|entry| entry.meta)
    }
}

struct LocaleState {
    external: ExternalLocales,
    catalog: Arc<LocaleCatalog>,
    reverse_index: Option<Arc<TranslationIndex>>,
    generation: u64,
}

/// Thread-safe localization engine with immutable `Arc` snapshots and inactive-locale eviction.
pub struct LocaleService {
    state: RwLock<LocaleState>,
}

impl LocaleService {
    /// Creates a localization service with built-in embedded locales and optional external directories.
    #[must_use]
    pub fn new(external_dirs: &[PathBuf]) -> Self {
        let mut external = ExternalLocales::default();
        for dir in external_dirs {
            discover_external_dir(dir, &mut external);
        }

        let en_table = load_locale_arc(FALLBACK_LANGUAGE, &external);
        let catalog = Arc::new(LocaleCatalog {
            fallback: en_table,
            active_code: LocaleStr::Borrowed(FALLBACK_LANGUAGE),
            active: None,
        });

        Self {
            state: RwLock::new(LocaleState {
                external,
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
        self.state.read().catalog.active_code.as_str().to_owned()
    }

    /// Returns the active locale's culture tag without reloading the catalog.
    #[must_use]
    pub fn current_culture(&self) -> String {
        let state = self.state.read();
        resolve_culture_in(&state.external, state.catalog.active_code.as_str())
    }

    /// Resolves `language` case-insensitively to its canonical registered code (or `"en"` fallback).
    #[must_use]
    pub fn canonical_language(&self, language: &str) -> String {
        let trimmed = language.trim();
        let guard = self.state.read();
        guard
            .external
            .resolve_canonical(trimmed)
            .map_or_else(|| FALLBACK_LANGUAGE.to_owned(), |c| c.as_str().to_owned())
    }

    /// Returns sorted keys present for `language` (empty when unregistered).
    #[must_use]
    pub fn keys_for_language(&self, language: &str) -> Vec<String> {
        let trimmed = language.trim();
        let guard = self.state.read();
        with_ascii_lower(trimmed, |lower| {
            if !guard.external.has_locale(lower) {
                return Vec::new();
            }
            let has_external =
                !guard.external.sources.is_empty() && guard.external.sources.contains_key(lower);
            let mut keys: Vec<String> = if !has_external
                && let Some(embedded) = find_embedded_locale(lower)
                && let Some(cached) = get_cached_embedded_locale(embedded.code)
            {
                cached.keys().map(|k| k.as_str().to_owned()).collect()
            } else {
                let table = load_locale_strings(lower, &guard.external);
                table.keys().map(|k| k.as_str().to_owned()).collect()
            };
            keys.sort();
            keys
        })
    }

    /// Discovers and merges valid external `*.json` (`<= 2 MiB`) locale files from `dir` in-place under lock.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `dir` is empty.
    pub fn discover_dir(&self, dir: &Path) -> Result<(), VnCoreError> {
        if dir.as_os_str().is_empty() {
            return Err(VnCoreError::InvalidArg("locale directory cannot be empty"));
        }
        let mut incoming = ExternalLocales::default();
        discover_external_dir(dir, &mut incoming);
        if incoming.sources.is_empty() {
            return Ok(());
        }
        let mut guard = self.state.write();
        merge_external_locales(&mut guard.external, incoming);
        rebuild_active_catalog(&mut guard);
        Ok(())
    }

    /// Switches active language (falling back to `"en"` if unknown), evicting inactive locales,
    /// and returns the resolved culture string (e.g. `"vi-VN"`).
    pub fn set_language(&self, language: &str) -> String {
        let mut guard = self.state.write();
        let next = guard
            .external
            .resolve_canonical(language)
            .unwrap_or(LocaleStr::Borrowed(FALLBACK_LANGUAGE));

        if !guard
            .catalog
            .active_code
            .as_str()
            .eq_ignore_ascii_case(next.as_str())
        {
            let active = build_active_overlay(next.as_str(), &guard.external);
            guard.catalog = Arc::new(LocaleCatalog {
                fallback: Arc::clone(&guard.catalog.fallback),
                active_code: next.clone(),
                active,
            });
            guard.generation = guard.generation.wrapping_add(1);
            guard.reverse_index = None;
        }
        resolve_culture_in(&guard.external, next.as_str())
    }

    /// Looks up `key` in the active language, falling back to `"en"`, then `key` itself.
    #[must_use]
    pub fn get(&self, key: &str) -> String {
        self.get_with(key, str::to_owned)
    }

    /// Borrows the resolved localization string under a brief shared read lock without cloning.
    pub fn get_with<R>(&self, key: &str, f: impl FnOnce(&str) -> R) -> R {
        let guard = self.state.read();
        f(guard.catalog.lookup(key))
    }

    /// Returns available languages in preferred display order followed by community locales.
    #[must_use]
    pub fn available_languages(&self) -> Vec<LanguageEntry> {
        let guard = self.state.read();
        let ext = &guard.external;
        let mut out = Vec::with_capacity(DEFAULT_LANGUAGE_ORDER.len() + ext.sources.len());

        for &code in DEFAULT_LANGUAGE_ORDER {
            if ext.has_locale(code) {
                out.push(make_language_entry_in(ext, code));
            }
        }

        if !ext.canonical_codes.is_empty() {
            let mut extras: Vec<(&str, &str)> = ext
                .canonical_codes
                .iter()
                .filter(|(lower, _)| {
                    !DEFAULT_LANGUAGE_ORDER
                        .iter()
                        .any(|&c| c.eq_ignore_ascii_case(lower))
                })
                .map(|(lower, code)| (lower.as_ref(), code.as_ref()))
                .collect();
            extras.sort_unstable_by(|a, b| a.0.cmp(b.0));
            for (lower, _) in extras {
                out.push(make_language_entry_in(ext, lower));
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
        let ext = &guard.external;
        let ordered_codes = collect_ordered_locale_codes(ext);
        let mut table =
            CompactLocaleMap::with_capacity_and_hasher(initial_locale_capacity(), FastBuildHasher);
        let mut inflate_scratch = Vec::new();
        let mut builder = TranslationIndexBuilder::new();
        for code in &ordered_codes {
            load_locale_strings_into(code.as_str(), ext, &mut table, &mut inflate_scratch);
            builder.ingest_table(&mut table);
        }
        builder.finish()
    }
}

struct TranslationIndexBuilder {
    pool: Vec<Box<str>>,
    folded: Vec<Box<str>>,
    pool_ids: HashMap<LocaleStr, u32, FastBuildHasher>,
    by_key: HashMap<LocaleStr, Vec<u32>, FastBuildHasher>,
}

impl TranslationIndexBuilder {
    fn new() -> Self {
        let initial_cap = initial_locale_capacity().max(256);
        Self {
            pool: Vec::with_capacity(initial_cap),
            folded: Vec::with_capacity(initial_cap),
            pool_ids: HashMap::with_capacity_and_hasher(initial_cap, FastBuildHasher),
            by_key: HashMap::with_capacity_and_hasher(initial_cap, FastBuildHasher),
        }
    }

    fn ingest_table(&mut self, table: &mut CompactLocaleMap) {
        for (key, value) in table.drain() {
            let val_str = value.as_str();
            if val_str.trim().is_empty() {
                continue;
            }
            let id = if let Some(&existing) = self.pool_ids.get(val_str) {
                existing
            } else {
                let next_id = u32::try_from(self.pool.len()).unwrap_or(u32::MAX);
                self.pool.push(Box::from(val_str));
                self.folded.push(fold_lowercase_box(val_str));
                self.pool_ids.insert(value, next_id);
                next_id
            };
            let list = if let Some(existing) = self.by_key.get_mut(key.as_str()) {
                existing
            } else {
                self.by_key.entry(key).or_default()
            };
            if !list
                .iter()
                .any(|&other| self.folded[other as usize] == self.folded[id as usize])
            {
                list.push(id);
            }
        }
    }

    fn finish(self) -> TranslationIndex {
        drop(self.pool_ids);
        let mut sorted_groups: Vec<(LocaleStr, Vec<u32>)> = self.by_key.into_iter().collect();
        sorted_groups.sort_unstable_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        finalize_translation_index(
            self.pool,
            &self.folded,
            sorted_groups.into_iter().map(|(_, g)| g),
        )
    }
}

fn collect_ordered_locale_codes(ext: &ExternalLocales) -> Vec<LocaleStr> {
    let mut ordered = Vec::with_capacity(DEFAULT_LANGUAGE_ORDER.len() + ext.sources.len());
    let mut seen: HashSet<&str> = HashSet::new();
    for &code in DEFAULT_LANGUAGE_ORDER {
        if ext.has_locale(code) && seen.insert(code) {
            ordered.push(LocaleStr::Borrowed(code));
        }
    }
    if !ext.sources.is_empty() {
        let mut rest: Vec<Box<str>> = ext
            .sources
            .keys()
            .filter(|k| !seen.contains(k.as_ref()))
            .cloned()
            .collect();
        rest.sort();
        ordered.extend(rest.into_iter().map(LocaleStr::Owned));
    }
    ordered
}

fn merge_external_locales(dst: &mut ExternalLocales, src: ExternalLocales) {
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
    let fallback = load_locale_arc(FALLBACK_LANGUAGE, &guard.external);
    let active_code = guard.catalog.active_code.clone();
    let active = build_active_overlay(active_code.as_str(), &guard.external);
    guard.catalog = Arc::new(LocaleCatalog {
        fallback,
        active_code,
        active,
    });
    guard.generation = guard.generation.wrapping_add(1);
    guard.reverse_index = None;
}

fn build_active_overlay(code: &str, external: &ExternalLocales) -> Option<Arc<CompactLocaleMap>> {
    if code.eq_ignore_ascii_case(FALLBACK_LANGUAGE) {
        return None;
    }
    Some(with_ascii_lower(code, |lower| {
        load_locale_arc(lower, external)
    }))
}

fn resolve_culture_in(external: &ExternalLocales, code: &str) -> String {
    with_ascii_lower(code, |lower| {
        if let Some((_, culture)) = external.metadata_for(lower)
            && !culture.trim().is_empty()
        {
            return culture.to_owned();
        }
        resolve_default_culture(code).to_owned()
    })
}

fn make_language_entry_in(ext: &ExternalLocales, lower_key: &str) -> LanguageEntry {
    let code = if let Some(entry) = find_embedded_locale(lower_key) {
        entry.code.to_owned()
    } else {
        ext.canonical_codes
            .get(lower_key)
            .map_or_else(|| lower_key.to_owned(), |c| c.as_ref().to_owned())
    };
    let name = ext
        .metadata_for(lower_key)
        .map(|(name, _)| name.trim())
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

fn insert_compact_entry(target: &mut CompactLocaleMap, key: LocaleStr, text: LocaleStr) {
    match target.entry(key) {
        Entry::Occupied(mut occupied) => {
            if !text.as_str().trim().is_empty() {
                occupied.insert(text);
            }
        }
        Entry::Vacant(vacant) => {
            vacant.insert(text);
        }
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

fn merge_external_locale_json_atomic(
    target: &mut CompactLocaleMap,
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
        insert_compact_entry(
            target,
            LocaleStr::Owned(key.into_boxed_str()),
            LocaleStr::Owned(text.into_boxed_str()),
        );
    }
    Ok(())
}

fn fold_lowercase_box(value: &str) -> Box<str> {
    if value.is_ascii() {
        if !value.bytes().any(|b| b.is_ascii_uppercase()) {
            return Box::from(value);
        }
        let mut out = String::with_capacity(value.len());
        for b in value.bytes() {
            out.push(char::from(b.to_ascii_lowercase()));
        }
        return out.into_boxed_str();
    }
    value.to_lowercase().into_boxed_str()
}

/// Builds a case-insensitive reverse translation index across multiple locale tables.
#[must_use]
pub fn build_translation_index<S: BuildHasher>(
    tables: &[&HashMap<String, String, S>],
) -> TranslationIndex {
    let mut pool: Vec<Box<str>> = Vec::new();
    let mut pool_ids: HashMap<&str, u32, FastBuildHasher> = HashMap::with_hasher(FastBuildHasher);
    let mut folded: Vec<Box<str>> = Vec::new();
    let mut by_key: HashMap<&str, Vec<u32>, FastBuildHasher> =
        HashMap::with_hasher(FastBuildHasher);
    for table in tables {
        for (key, value) in *table {
            if value.trim().is_empty() {
                continue;
            }
            let id = *pool_ids.entry(value.as_str()).or_insert_with(|| {
                pool.push(Box::from(value.as_str()));
                folded.push(fold_lowercase_box(value.as_str()));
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
    let mut sorted_groups: Vec<(&str, Vec<u32>)> = by_key.into_iter().collect();
    sorted_groups.sort_unstable_by(|a, b| a.0.cmp(b.0));
    finalize_translation_index(pool, &folded, sorted_groups.into_iter().map(|(_, g)| g))
}

fn finalize_translation_index(
    pool: Vec<Box<str>>,
    folded: &[Box<str>],
    groups: impl Iterator<Item = Vec<u32>>,
) -> TranslationIndex {
    let mut index = TranslationIndex {
        pool,
        lists: Vec::with_capacity(initial_locale_capacity()),
        by_norm: HashMap::with_capacity_and_hasher(folded.len(), FastBuildHasher),
    };
    for group in groups {
        index.add_group(&group, folded);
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
    by_norm: HashMap<Box<str>, u32, FastBuildHasher>,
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
    let lookup = |norm: &str| match index.by_norm.get(norm) {
        Some(&list_id) if !index.lists[list_id as usize].is_empty() => index.lists
            [list_id as usize]
            .iter()
            .map(|&id| index.pool[id as usize].to_string())
            .collect(),
        _ => vec![text.to_owned()],
    };
    if text.is_ascii() {
        with_ascii_lower(text, lookup)
    } else {
        let norm = text.to_lowercase();
        lookup(&norm)
    }
}

fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)
}

struct OwnedMetaObject(Option<LocaleStr>, Option<LocaleStr>);

struct OwnedMetaObjectVisitor;

impl<'de> Visitor<'de> for OwnedMetaObjectVisitor {
    type Value = OwnedMetaObject;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("locale _metadata value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let (mut name, mut culture) = (None, None);
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "name" => {
                    name = map
                        .next_value::<MaybeString>()?
                        .0
                        .map(|s| LocaleStr::Owned(s.into_boxed_str()));
                }
                "culture" => {
                    culture = map
                        .next_value::<MaybeString>()?
                        .0
                        .map(|s| LocaleStr::Owned(s.into_boxed_str()));
                }
                _ => {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(OwnedMetaObject(name, culture))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(OwnedMetaObject(None, None))
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(OwnedMetaObject(None, None))
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(OwnedMetaObject(None, None))
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(OwnedMetaObject(None, None))
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(OwnedMetaObject(None, None))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(OwnedMetaObject(None, None))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(OwnedMetaObject(None, None))
    }
}

impl<'de> Deserialize<'de> for OwnedMetaObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(OwnedMetaObjectVisitor)
    }
}

#[derive(Deserialize)]
struct ExternalMetadataEnvelope {
    #[serde(default, rename = "_metadata")]
    metadata: Option<OwnedMetaObject>,
}

fn parse_external_locale_metadata(
    utf8_json: &[u8],
) -> Option<(Option<LocaleStr>, Option<LocaleStr>)> {
    let payload = strip_utf8_bom(utf8_json);
    let envelope: ExternalMetadataEnvelope = serde_json::from_slice(payload).ok()?;
    match envelope.metadata {
        Some(OwnedMetaObject(name, culture)) => Some((name, culture)),
        None => Some((None, None)),
    }
}

fn build_locale_metadata(
    code: &str,
    name: Option<LocaleStr>,
    culture: Option<LocaleStr>,
) -> Option<LocaleMetadata> {
    let has_name = name.as_ref().is_some_and(|n| !n.as_str().trim().is_empty());
    let has_culture = culture
        .as_ref()
        .is_some_and(|c| !c.as_str().trim().is_empty());
    if !has_name && !has_culture {
        return None;
    }
    Some(LocaleMetadata {
        name: name.unwrap_or_else(|| LocaleStr::Owned(Box::from(code))),
        culture: culture.unwrap_or(LocaleStr::Borrowed("en-US")),
    })
}

fn register_external_source(
    code: &str,
    path: PathBuf,
    bytes: &[u8],
    external: &mut ExternalLocales,
) {
    let Some((name, culture)) = parse_external_locale_metadata(bytes) else {
        return;
    };
    let lower: Box<str> = code.to_ascii_lowercase().into_boxed_str();
    if find_embedded_locale(&lower).is_none() {
        external
            .canonical_codes
            .entry(lower.clone())
            .or_insert_with(|| Box::from(code));
    }
    external
        .sources
        .entry(lower.clone())
        .or_default()
        .push(path);
    if let Some(meta) = build_locale_metadata(code, name, culture) {
        external.metadata.insert(lower, meta);
    }
}

fn discover_external_dir(dir: &Path, external: &mut ExternalLocales) {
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
            register_external_source(&code, path, &bytes, external);
        }
    }
}

fn load_locale_strings(lower_code: &str, external: &ExternalLocales) -> CompactLocaleMap {
    let mut dict =
        CompactLocaleMap::with_capacity_and_hasher(initial_locale_capacity(), FastBuildHasher);
    let mut inflate_scratch = Vec::new();
    load_locale_strings_into(lower_code, external, &mut dict, &mut inflate_scratch);
    dict
}

fn load_embedded_locale_into(
    embedded: &'static defaults::EmbeddedLocaleEntry,
    dict: &mut CompactLocaleMap,
    inflate_scratch: &mut Vec<u8>,
) {
    match embedded.payload {
        defaults::EmbeddedLocalePayload::StaticEn => {
            defaults::for_each_embedded_en(|k, v| {
                insert_compact_entry(dict, LocaleStr::Borrowed(k), LocaleStr::Borrowed(v));
            });
        }
        defaults::EmbeddedLocalePayload::Deflated {
            bytes,
            uncompressed_len,
        } => {
            defaults::for_each_embedded_deflated(
                bytes,
                uncompressed_len,
                inflate_scratch,
                |k, v| {
                    insert_compact_entry(
                        dict,
                        LocaleStr::Borrowed(k),
                        LocaleStr::Owned(Box::from(v)),
                    );
                },
            );
        }
    }
}

fn load_locale_strings_into(
    lower_code: &str,
    external: &ExternalLocales,
    dict: &mut CompactLocaleMap,
    inflate_scratch: &mut Vec<u8>,
) {
    dict.clear();
    defaults::for_each_built_in_default(lower_code, |k, v| {
        dict.insert(LocaleStr::Borrowed(k), LocaleStr::Borrowed(v));
    });
    if let Some(embedded) = find_embedded_locale(lower_code) {
        load_embedded_locale_into(embedded, dict, inflate_scratch);
    }
    if !external.sources.is_empty()
        && let Some(paths) = external.sources.get(lower_code)
    {
        for path in paths {
            if is_valid_external_locale_file(path)
                && let Ok(bytes) = fs::read(path)
            {
                let _ = merge_external_locale_json_atomic(dict, &bytes);
            }
        }
    }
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

    #[cfg(not(miri))]
    fn count_borrowed_entries(map: &CompactLocaleMap) -> (usize, usize) {
        let keys = map
            .keys()
            .filter(|k| matches!(k, LocaleStr::Borrowed(_)))
            .count();
        let vals = map
            .values()
            .filter(|v| matches!(v, LocaleStr::Borrowed(_)))
            .count();
        (keys, vals)
    }

    #[cfg(not(miri))]
    fn assert_embedded_entry_matches_disk_json(
        locales_dir: &Path,
        entry: &defaults::EmbeddedLocaleEntry,
    ) {
        let raw = fs::read(locales_dir.join(format!("{}.json", entry.code))).unwrap();
        let parsed_meta = parse_external_locale_metadata(&raw)
            .and_then(|(n, c)| build_locale_metadata(entry.code, n, c));
        let expected_meta = parsed_meta
            .as_ref()
            .map(|m| (m.name.as_str(), m.culture.as_str()));
        assert_eq!(
            entry.meta, expected_meta,
            "metadata mismatch for {}",
            entry.code
        );

        let mut expected_map: HashMap<String, String> = HashMap::new();
        defaults::for_each_built_in_default(entry.code, |k, v| {
            expected_map.insert(k.to_owned(), v.to_owned());
        });
        merge_locale_json(&mut expected_map, &raw).unwrap();

        let loaded = load_locale_strings(entry.code, &ExternalLocales::default());
        assert_eq!(
            loaded.len(),
            expected_map.len(),
            "entry count mismatch for {}",
            entry.code
        );
        for (k, expected_val) in &expected_map {
            let actual = loaded
                .get(k.as_str())
                .map_or("<missing>", LocaleStr::as_str);
            assert_eq!(
                actual,
                expected_val.as_str(),
                "value mismatch for {}/{k}",
                entry.code
            );
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn fast_embedded_metadata_matches_full_parse_and_borrows_static_strings() {
        let locales_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("Locales");
        for entry in defaults::EMBEDDED_LOCALES {
            assert_embedded_entry_matches_disk_json(&locales_dir, entry);
        }

        let svc = LocaleService::new(&[]);
        {
            let state = svc.state.read();
            assert_eq!(state.external.sources.capacity(), 0);
            assert_eq!(state.external.canonical_codes.capacity(), 0);
            assert_eq!(state.external.metadata.capacity(), 0);
            assert!(state.catalog.active.is_none());

            let total = state.catalog.fallback.len();
            let (borrowed_keys, borrowed_vals) = count_borrowed_entries(&state.catalog.fallback);
            assert_eq!(
                borrowed_keys, total,
                "all embedded keys should be zero-copy"
            );
            assert_eq!(
                borrowed_vals, total,
                "all embedded 'en' values should be zero-copy"
            );
        }

        let _ = svc.set_language("vi");
        let state = svc.state.read();
        let active = state.catalog.active.as_ref().unwrap();
        let (borrowed_vi_keys, _) = count_borrowed_entries(active);
        assert_eq!(borrowed_vi_keys, active.len());
    }

    #[cfg(not(miri))]
    #[test]
    fn multiple_locale_services_share_cached_embedded_maps_and_isolate_external_overrides() {
        let svc_a = LocaleService::new(&[]);
        let svc_b = LocaleService::new(&[]);
        assert!(Arc::ptr_eq(
            &svc_a.state.read().catalog.fallback,
            &svc_b.state.read().catalog.fallback,
        ));

        let _ = svc_a.set_language("vi");
        let _ = svc_b.set_language("vi");
        {
            let a = svc_a.state.read();
            let b = svc_b.state.read();
            assert!(Arc::ptr_eq(
                a.catalog.active.as_ref().unwrap(),
                b.catalog.active.as_ref().unwrap(),
            ));
        }

        let dir = std::env::temp_dir().join("vnotch-core-locale-shared-cache-override-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("vi.json"), r#"{"common.close":"CustomClose"}"#).unwrap();

        let svc_ext = LocaleService::new(std::slice::from_ref(&dir));
        let _ = svc_ext.set_language("vi");
        assert_eq!(svc_ext.get("common.close"), "CustomClose");
        assert_ne!(svc_a.get("common.close"), "CustomClose");
        assert!(!Arc::ptr_eq(
            svc_a.state.read().catalog.active.as_ref().unwrap(),
            svc_ext.state.read().catalog.active.as_ref().unwrap(),
        ));
        assert!(Arc::ptr_eq(
            &svc_a.state.read().catalog.fallback,
            &svc_ext.state.read().catalog.fallback,
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
