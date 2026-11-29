//! Translation options, cache eligibility predicates, and bounded TTL LRU cache.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

/// Translation engine tuning options matching `TranslationOptions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationOptions {
    /// Idle minutes before releasing loaded weights (`0` disables idle unload).
    pub model_idle_minutes: i32,
    /// Result cache TTL in minutes.
    pub cache_minutes: i32,
    /// Maximum number of cached translations (`<= 0` disables caching).
    pub cache_entries: i32,
    /// Number of transformer layers offloaded to GPU (`0` = CPU only).
    pub gpu_layers: i32,
    /// Generation CPU thread count (`0` = auto).
    pub threads: i32,
    /// Prompt-eval CPU batch thread count (`0` = auto).
    pub batch_threads: i32,
    /// KV cache context length in tokens.
    pub context_size: i32,
    /// Batch size in tokens.
    pub batch_size: i32,
    /// Maximum output tokens per translation.
    pub output_tokens: i32,
    /// Sampling temperature * 100 (e.g., `20` = `0.20`).
    pub temperature_percent: i32,
    /// Top-p * 100 (e.g., `80` = `0.80`).
    pub top_p_percent: i32,
    /// Top-k sampling limit.
    pub top_k: i32,
    /// Request timeout in seconds.
    pub timeout_seconds: i32,
    /// Whether natural humanizer prompt rules are enabled.
    pub enable_humanizer: bool,
}

impl Default for TranslationOptions {
    fn default() -> Self {
        Self {
            model_idle_minutes: 5,
            cache_minutes: 30,
            cache_entries: 128,
            gpu_layers: 36,
            threads: 0,
            batch_threads: 0,
            context_size: 2048,
            batch_size: 512,
            output_tokens: 768,
            temperature_percent: 20,
            top_p_percent: 80,
            top_k: 20,
            timeout_seconds: 90,
            enable_humanizer: true,
        }
    }
}

/// Returns `true` if cached translation results remain valid across an options update.
#[must_use]
pub const fn can_reuse_cached_results(
    current: &TranslationOptions,
    previous: &TranslationOptions,
) -> bool {
    current.cache_minutes == previous.cache_minutes
        && current.cache_entries == previous.cache_entries
        && current.context_size == previous.context_size
        && current.output_tokens == previous.output_tokens
        && current.temperature_percent == previous.temperature_percent
        && current.top_p_percent == previous.top_p_percent
        && current.top_k == previous.top_k
        && current.enable_humanizer == previous.enable_humanizer
}

/// Inputs for [`should_cache_result`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheEligibilityInput {
    /// Whether numeric and protected literals matched.
    pub literals_preserved: bool,
    /// Whether named weekdays matched.
    pub weekdays_preserved: bool,
    /// Configured LRU cache capacity.
    pub cache_entries: i32,
}

/// Returns `true` if a completed translation should be stored in the LRU cache.
#[must_use]
pub const fn should_cache_result(input: CacheEligibilityInput) -> bool {
    input.literals_preserved && input.weekdays_preserved && input.cache_entries > 0
}

/// Returns `true` if a cache entry with `expires_utc_ticks` has expired at `now_utc_ticks`.
#[must_use]
pub const fn is_cache_entry_expired(expires_utc_ticks: i64, now_utc_ticks: i64) -> bool {
    expires_utc_ticks <= now_utc_ticks
}

/// Composite lookup key for [`TranslationLruCache`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TranslationCacheKey {
    /// Active model identifier.
    pub model_id: String,
    /// Source language code (or `"auto"`).
    pub source_language: String,
    /// Target language code.
    pub target_language: String,
    /// Sanitized input text.
    pub text: String,
}

/// Value payload inserted into [`TranslationLruCache`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheInsertValue {
    /// Final translated text.
    pub translated_text: String,
    /// Resolved or detected source language code, if known.
    pub detected_language: Option<String>,
}

/// Cached translation entry stored in [`TranslationLruCache`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedTranslation {
    /// Final translated text.
    pub translated_text: String,
    /// Resolved or detected source language code, if known.
    pub detected_language: Option<String>,
    /// Expiration timestamp in .NET `DateTime.Ticks`.
    pub expires_utc_ticks: i64,
}

/// Bounded TTL LRU cache matching `LocalTranslationService` (`128` entries, `30m` default TTL).
#[derive(Debug)]
pub struct TranslationLruCache {
    max_entries: usize,
    ttl_ticks: i64,
    map: HashMap<TranslationCacheKey, CachedTranslation>,
    order: VecDeque<TranslationCacheKey>,
}

impl TranslationLruCache {
    const TICKS_PER_MINUTE: i64 = 600_000_000;

    /// Creates a new LRU cache with `max_entries` capacity and `ttl_minutes` expiration.
    #[must_use]
    pub fn new(max_entries: i32, ttl_minutes: i32) -> Self {
        let cap = usize::try_from(max_entries.max(0)).unwrap_or(0);
        let ttl = i64::from(ttl_minutes.max(0)).saturating_mul(Self::TICKS_PER_MINUTE);
        Self {
            max_entries: cap,
            ttl_ticks: ttl,
            map: HashMap::with_capacity(cap.min(256)),
            order: VecDeque::with_capacity(cap.min(256)),
        }
    }

    /// Clears all entries and updates capacity/TTL.
    pub fn reconfigure(&mut self, max_entries: i32, ttl_minutes: i32) {
        self.clear();
        self.max_entries = usize::try_from(max_entries.max(0)).unwrap_or(0);
        self.ttl_ticks = i64::from(ttl_minutes.max(0)).saturating_mul(Self::TICKS_PER_MINUTE);
    }

    /// Removes all cached entries.
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    /// Looks up `key` at `now_utc_ticks`, refreshing LRU position on non-expired hit.
    pub fn get(
        &mut self,
        key: &TranslationCacheKey,
        now_utc_ticks: i64,
    ) -> Option<CachedTranslation> {
        let entry = self.map.get(key)?.clone();
        if is_cache_entry_expired(entry.expires_utc_ticks, now_utc_ticks) {
            self.map.remove(key);
            if let Some(pos) = self.order.iter().position(|k| k == key) {
                self.order.remove(pos);
            }
            return None;
        }
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.clone());
        }
        Some(entry)
    }

    /// Inserts or updates `key` with TTL relative to `now_utc_ticks`, evicting LRU if full.
    pub fn insert(
        &mut self,
        key: TranslationCacheKey,
        value: CacheInsertValue,
        now_utc_ticks: i64,
    ) {
        if self.max_entries == 0 || self.ttl_ticks <= 0 {
            return;
        }
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        } else {
            while self.map.len() >= self.max_entries {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.map.remove(&oldest);
            }
        }
        let expires = now_utc_ticks.saturating_add(self.ttl_ticks);
        self.order.push_back(key.clone());
        self.map.insert(
            key,
            CachedTranslation {
                translated_text: value.translated_text,
                detected_language: value.detected_language,
                expires_utc_ticks: expires,
            },
        );
    }

    /// Returns the number of currently stored entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Returns `true` when the cache has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}
