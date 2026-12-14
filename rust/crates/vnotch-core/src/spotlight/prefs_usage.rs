//! Spotlight preferences (pinned apps, aliases, excluded folders) and launch usage history store.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;
use crate::seam::FileReplacer;
use crate::settings::search::normalize;

use super::catalog::{SpotlightResultKind, is_known_system_target};
use super::ranker::{PreparedSpotlightQuery, SpotlightSearchItem};
use super::visibility::{
    HIDDEN_EXTENSIONS, VisibilityFlags, equals_icase, get_extension, is_path_fully_qualified,
    is_unc_path, normalize_slashes, should_include, starts_with_icase,
};

/// Maximum pinned applications allowed (`SpotlightPreferences.MaxPinnedApps`).
pub const MAX_PINNED_APPS: usize = 10;
/// Maximum stored alias length in characters (`SpotlightPreferences.cs:183`).
pub const MAX_ALIAS_LEN: usize = 80;
/// Maximum launch history entries retained (`SpotlightUsageStore.MaxEntries`).
pub const MAX_USAGE_ENTRIES: usize = 100;
/// Maximum remembered query strings per launch history entry.
pub const MAX_REMEMBERED_QUERIES: usize = 20;

const TICKS_PER_DAY: f64 = 864_000_000_000.0;
const COUNT_BOOST_CAP: f64 = 90.0;
const COUNT_BOOST_FACTOR: f64 = 22.0;

/// One pinned/aliased application entry persisted in `.preferences.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AppPreference {
    /// Item ID.
    #[serde(default)]
    pub id: String,
    /// Display title.
    #[serde(default)]
    pub title: String,
    /// Launch target path or `shell:AppsFolder\...`.
    #[serde(default)]
    pub target: String,
    /// Optional icon path.
    #[serde(default)]
    pub icon_path: Option<String>,
    /// User-assigned search alias (<= 80 chars).
    #[serde(default)]
    pub alias: String,
    /// Whether the app is pinned.
    #[serde(default)]
    pub pinned: bool,
}

/// Persisted JSON root for `SpotlightPreferences`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SpotlightPreferencesState {
    /// Pinned and aliased application entries.
    #[serde(default)]
    pub apps: Vec<AppPreference>,
    /// Normalized excluded folder paths.
    #[serde(default)]
    pub excluded_folders: Vec<String>,
}

/// Returns `true` when `folder` is non-empty and free of Windows invalid path characters.
#[must_use]
pub fn has_valid_folder_syntax(folder: &str) -> bool {
    if folder.is_empty() {
        return false;
    }
    !folder
        .chars()
        .any(|c| (c as u32) < 32 || matches!(c, '"' | '<' | '>' | '|' | '*' | '?'))
}

/// Returns `true` when `path` equals `folder` or is a descendant of `folder` (case-insensitive).
#[must_use]
pub fn is_path_under_folder(path: &str, folder: &str) -> bool {
    if path.is_empty() || folder.is_empty() {
        return false;
    }
    if equals_icase(path, folder) {
        return true;
    }
    if folder.ends_with(['\\', '/']) {
        return starts_with_icase(path, folder);
    }
    if path.len() > folder.len() && starts_with_icase(path, folder) {
        return matches!(path.as_bytes().get(folder.len()), Some(b'\\' | b'/'));
    }
    false
}

/// Computes preference score with alias match and pin bonus (`SpotlightPreferences.cpp`).
#[must_use]
pub fn compute_preference_score(
    base_score: f64,
    norm_query: &str,
    norm_alias: &str,
    is_pinned: bool,
) -> f64 {
    let mut score = if norm_query.is_empty() {
        if is_pinned { 1000.0 } else { 0.0 }
    } else {
        base_score
    };
    if !norm_query.is_empty() && !norm_alias.is_empty() && norm_alias.starts_with(norm_query) {
        let alias_boost = if norm_alias == norm_query {
            2000.0
        } else {
            1100.0
        };
        score = score.max(alias_boost);
    }
    if score > 0.0 && is_pinned {
        score + 150.0
    } else {
        score
    }
}

/// Expands `%VAR%` environment placeholders using `lookup_env` and validates folder syntax.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` when `folder` is not fully qualified or has invalid syntax.
pub fn normalize_excluded_folder<F>(folder: &str, lookup_env: F) -> Result<String, VnCoreError>
where
    F: Fn(&str) -> Option<String>,
{
    let expanded = expand_env_vars(folder.trim(), lookup_env);
    if !is_path_fully_qualified(&expanded) || !has_valid_folder_syntax(&expanded) {
        return Err(VnCoreError::InvalidArg("invalid excluded folder path"));
    }
    let normalized = normalize_slashes(&expanded);
    Ok(trim_trailing_dir_sep(&normalized).to_owned())
}

fn expand_env_vars<F>(input: &str, lookup_env: F) -> String
where
    F: Fn(&str) -> Option<String>,
{
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let var_name = &after[..end];
        if !var_name.is_empty()
            && let Some(val) = lookup_env(var_name)
        {
            out.push_str(&val);
        } else {
            out.push('%');
            out.push_str(var_name);
            out.push('%');
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

fn trim_trailing_dir_sep(path: &str) -> &str {
    if path.len() <= 3 && path.as_bytes().get(1) == Some(&b':') {
        return path;
    }
    path.trim_end_matches(['\\', '/'])
}

/// In-memory Spotlight preferences model with atomic JSON persistence.
#[derive(Debug, Clone, Default)]
pub struct SpotlightPreferencesModel {
    state: SpotlightPreferencesState,
}

impl SpotlightPreferencesModel {
    /// Creates an empty preferences model.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads and sanitizes preferences from JSON bytes.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` on malformed JSON.
    pub fn from_json_str<F>(json: &str, lookup_env: F) -> Result<Self, VnCoreError>
    where
        F: Fn(&str) -> Option<String> + Copy,
    {
        let mut parsed: SpotlightPreferencesState = serde_json::from_str(json)
            .map_err(|_| VnCoreError::InvalidArg("malformed preferences JSON"))?;
        parsed.apps.retain(|a| !a.target.trim().is_empty());
        let mut pinned_count = 0usize;
        for app in &mut parsed.apps {
            if app.pinned {
                pinned_count += 1;
                if pinned_count > MAX_PINNED_APPS {
                    app.pinned = false;
                }
            }
        }
        let mut cleaned_folders = Vec::with_capacity(parsed.excluded_folders.len());
        let mut seen = HashSet::new();
        for folder in &parsed.excluded_folders {
            if folder.trim().is_empty() {
                continue;
            }
            if let Ok(norm) = normalize_excluded_folder(folder, lookup_env)
                && seen.insert(norm.to_ascii_lowercase())
            {
                cleaned_folders.push(norm);
            }
        }
        parsed.excluded_folders = cleaned_folders;
        Ok(Self { state: parsed })
    }

    /// Returns an immutable snapshot of the state.
    #[must_use]
    pub fn state(&self) -> &SpotlightPreferencesState {
        &self.state
    }

    /// Returns `true` when `target` is pinned.
    #[must_use]
    pub fn is_pinned(&self, target: &str) -> bool {
        self.state
            .apps
            .iter()
            .any(|a| a.pinned && equals_icase(&a.target, target))
    }

    /// Returns the stored alias for `target`, or `""`.
    #[must_use]
    pub fn get_alias(&self, target: &str) -> &str {
        self.state
            .apps
            .iter()
            .find(|a| equals_icase(&a.target, target))
            .map_or("", |a| a.alias.as_str())
    }

    /// Sets or removes pin/alias metadata for an application item (enforcing pin cap 10 & alias cap 80).
    pub fn set_app(&mut self, item: &SpotlightSearchItem, pinned: bool, alias: &str) -> bool {
        if item.kind != SpotlightResultKind::Application {
            return false;
        }
        let mut pinned_count = 0usize;
        let mut already_pinned = false;
        for app in &self.state.apps {
            if app.pinned {
                pinned_count += 1;
                if equals_icase(&app.target, &item.target) {
                    already_pinned = true;
                }
            }
        }
        if pinned && !already_pinned && pinned_count >= MAX_PINNED_APPS {
            return false;
        }
        self.state
            .apps
            .retain(|a| !equals_icase(&a.target, &item.target));
        let trimmed_alias = alias.trim();
        if pinned || !trimmed_alias.is_empty() {
            let capped: String = trimmed_alias.chars().take(MAX_ALIAS_LEN).collect();
            self.state.apps.push(AppPreference {
                id: item.id.clone(),
                title: item.title.clone(),
                target: item.target.clone(),
                icon_path: item.icon_path.clone(),
                alias: capped,
                pinned,
            });
        }
        true
    }

    /// Atomically validates and replaces excluded folders (deduping case-insensitively).
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if any folder path fails validation (leaving state unchanged).
    pub fn set_excluded_folders<F>(
        &mut self,
        folders: &[String],
        lookup_env: F,
    ) -> Result<(), VnCoreError>
    where
        F: Fn(&str) -> Option<String> + Copy,
    {
        let mut normalized = Vec::new();
        let mut seen = HashSet::new();
        for raw in folders {
            if raw.trim().is_empty() {
                continue;
            }
            let norm = normalize_excluded_folder(raw, lookup_env)?;
            if seen.insert(norm.to_ascii_lowercase()) {
                normalized.push(norm);
            }
        }
        self.state.excluded_folders = normalized;
        Ok(())
    }

    /// Adds a single excluded folder if not already present.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `folder` has invalid syntax or is not rooted.
    pub fn add_excluded_folder<F>(&mut self, folder: &str, lookup_env: F) -> Result<(), VnCoreError>
    where
        F: Fn(&str) -> Option<String>,
    {
        if folder.trim().is_empty() {
            return Ok(());
        }
        let norm = normalize_excluded_folder(folder, lookup_env)?;
        if !self
            .state
            .excluded_folders
            .iter()
            .any(|f| equals_icase(f, &norm))
        {
            self.state.excluded_folders.push(norm);
        }
        Ok(())
    }

    /// Removes `folder` from excluded folders, returning `true` if removed.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `folder` is non-empty and invalid.
    pub fn remove_excluded_folder<F>(
        &mut self,
        folder: &str,
        lookup_env: F,
    ) -> Result<bool, VnCoreError>
    where
        F: Fn(&str) -> Option<String>,
    {
        if folder.trim().is_empty() {
            return Ok(false);
        }
        let norm = normalize_excluded_folder(folder, lookup_env)?;
        let before = self.state.excluded_folders.len();
        self.state
            .excluded_folders
            .retain(|f| !equals_icase(f, &norm));
        Ok(self.state.excluded_folders.len() < before)
    }

    /// Returns `true` when `target` is rooted under any configured excluded folder.
    #[must_use]
    pub fn is_excluded(&self, target: &str) -> bool {
        if self.state.excluded_folders.is_empty() || !is_path_fully_qualified(target) {
            return false;
        }
        let norm = normalize_slashes(target);
        let clean = trim_trailing_dir_sep(&norm);
        self.state
            .excluded_folders
            .iter()
            .any(|folder| is_path_under_folder(clean, folder))
    }

    /// Searches pinned/aliased applications against `query`.
    #[must_use]
    pub fn search<F>(&self, query: &str, target_exists: F) -> Vec<SpotlightSearchItem>
    where
        F: Fn(&str) -> bool,
    {
        if self.state.apps.is_empty() {
            return Vec::new();
        }
        let prepared = PreparedSpotlightQuery::new(query);
        let mut results = Vec::new();
        for app in &self.state.apps {
            if let Some(item) = self.score_pref_app(app, prepared.as_ref(), &target_exists) {
                results.push(item);
            }
        }
        results
    }

    fn score_pref_app<F>(
        &self,
        app: &AppPreference,
        prepared: Option<&PreparedSpotlightQuery>,
        target_exists: &F,
    ) -> Option<SpotlightSearchItem>
    where
        F: Fn(&str) -> bool,
    {
        let norm_q = prepared.map_or("", PreparedSpotlightQuery::norm_query);
        let mut item = SpotlightSearchItem::new(
            app.id.clone(),
            SpotlightResultKind::Application,
            app.title.clone(),
            app.target.clone(),
        )
        .with_subtitle("spotlight.kind.application");
        item.icon_path.clone_from(&app.icon_path);
        item.is_pinned = app.pinned;

        let norm_alias = if app.alias.is_empty() {
            String::new()
        } else {
            normalize(&app.alias, None)
        };
        let base = prepared.map_or(0.0, |q| q.score_item_with_presentation(&item));
        let score = compute_preference_score(base, norm_q, &norm_alias, app.pinned);
        if score > 0.0
            && !self.is_excluded(&item.target)
            && !is_unc_path(&item.target)
            && target_exists(&item.target)
        {
            item.score = score;
            Some(item)
        } else {
            None
        }
    }

    /// Serializes and atomically writes preferences JSON to `path`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on serialization or filesystem failure.
    pub fn save_to_path(
        &self,
        path: &Path,
        replacer: &dyn FileReplacer,
    ) -> Result<(), VnCoreError> {
        let json = serde_json::to_string(&self.state)
            .map_err(|e| VnCoreError::Failure(format!("failed to serialize preferences: {e}")))?;
        write_atomic_json(path, &json, replacer)
    }
}

/// Computes launch recency/frequency/remembered boost (`SpotlightUsageStore.cpp`).
#[must_use]
pub fn compute_usage_boost(
    count: i32,
    last_launched_utc_ticks: i64,
    now_utc_ticks: i64,
    remembered: bool,
) -> f64 {
    let safe_count = count.max(0);
    let count_boost =
        (COUNT_BOOST_FACTOR * (1.0 + f64::from(safe_count)).log2()).min(COUNT_BOOST_CAP);
    let mut recency_boost = 0.0;
    if safe_count > 0 {
        let age_days = if now_utc_ticks > last_launched_utc_ticks {
            let elapsed = now_utc_ticks.abs_diff(last_launched_utc_ticks);
            #[allow(
                clippy::cast_precision_loss,
                reason = "Elapsed 100ns ticks fit cleanly within f64 precision for day-scale recency"
            )]
            let days = (elapsed as f64) / TICKS_PER_DAY;
            days
        } else {
            0.0
        };
        recency_boost = if age_days < 1.0 {
            35.0
        } else if age_days < 3.0 {
            25.0
        } else if age_days < 7.0 {
            15.0
        } else if age_days < 30.0 {
            5.0
        } else {
            0.0
        };
    }
    count_boost + recency_boost + if remembered { 350.0 } else { 0.0 }
}

/// Returns `true` when an application history target belongs to `shell:AppsFolder\` or Start Menu.
#[must_use]
pub fn is_allowed_app_history_target(
    target: &str,
    start_menu_root: &str,
    common_start_menu_root: &str,
) -> bool {
    if starts_with_icase(target, "shell:AppsFolder\\") {
        return true;
    }
    let check_root = |root: &str| {
        !root.is_empty()
            && target.len() > root.len()
            && starts_with_icase(target, root)
            && target.as_bytes().get(root.len()) == Some(&b'\\')
    };
    check_root(start_menu_root) || check_root(common_start_menu_root)
}

/// Persisted launch record inside `spotlight-usage.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UsageEntry {
    /// Remembered normalized queries (most recent first, capped at `20`).
    #[serde(default)]
    pub queries: Vec<String>,
    /// Result kind.
    pub kind: SpotlightResultKind,
    /// Item title.
    #[serde(default)]
    pub title: String,
    /// Item subtitle.
    #[serde(default)]
    pub subtitle: String,
    /// Item target.
    #[serde(default)]
    pub target: String,
    /// Optional icon path.
    #[serde(default)]
    pub icon_path: Option<String>,
    /// Launch count.
    #[serde(default)]
    pub count: i32,
    /// Last launched UTC timestamp in .NET `DateTime.Ticks`.
    #[serde(default)]
    pub last_launched_utc_ticks: i64,
}

/// In-memory Spotlight launch usage store (`MAX_ENTRIES = 100`).
#[derive(Debug, Clone)]
pub struct SpotlightUsageModel {
    entries: HashMap<String, UsageEntry>,
    /// Whether usage tracking and boosts are enabled.
    pub enabled: bool,
}

impl Default for SpotlightUsageModel {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            enabled: true,
        }
    }
}

impl SpotlightUsageModel {
    /// Creates an empty enabled usage model.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads entries from JSON bytes.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` on malformed JSON.
    pub fn from_json_str(json: &str) -> Result<Self, VnCoreError> {
        let entries: HashMap<String, UsageEntry> = serde_json::from_str(json)
            .map_err(|_| VnCoreError::InvalidArg("malformed usage store JSON"))?;
        Ok(Self {
            entries,
            enabled: true,
        })
    }

    /// Returns stored entry count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Records a launch for `item` and reassigns `query` ownership to `item.id`.
    pub fn record_launch(&mut self, item: &SpotlightSearchItem, query: &str, now_utc_ticks: i64) {
        if !self.enabled
            || matches!(
                item.kind,
                SpotlightResultKind::Calculation | SpotlightResultKind::SystemAction
            )
        {
            return;
        }
        let queries = self.reassign_remembered_query(&item.id, query);
        let prev_count = self.entries.get(&item.id).map_or(0, |e| e.count);
        self.entries.insert(
            item.id.clone(),
            UsageEntry {
                queries,
                kind: item.kind,
                title: item.title.clone(),
                subtitle: item.subtitle.clone(),
                target: item.target.clone(),
                icon_path: item.icon_path.clone(),
                count: prev_count.saturating_add(1),
                last_launched_utc_ticks: now_utc_ticks,
            },
        );
        self.trim_entries();
    }

    fn reassign_remembered_query(&mut self, item_id: &str, query: &str) -> Vec<String> {
        let scrubbed = crate::security::scrubber::scrub(query);
        let mut norm_q = normalize(&scrubbed, None);
        if norm_q.len() > 256 {
            norm_q = norm_q.chars().take(256).collect();
        }
        let mut queries = self
            .entries
            .get(item_id)
            .map_or_default(|e| e.queries.clone());
        if !norm_q.is_empty() {
            for entry in self.entries.values_mut() {
                entry.queries.retain(|q| q != &norm_q);
            }
            queries.retain(|q| q != &norm_q);
            queries.insert(0, norm_q);
            queries.truncate(MAX_REMEMBERED_QUERIES);
        }
        queries
    }

    fn trim_entries(&mut self) {
        if self.entries.len() <= MAX_USAGE_ENTRIES {
            return;
        }
        let mut by_age: Vec<(String, i64)> = self
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.last_launched_utc_ticks))
            .collect();
        by_age.sort_by_key(|(_, ticks)| *ticks);
        let to_remove = self.entries.len() - MAX_USAGE_ENTRIES;
        for (key, _) in by_age.into_iter().take(to_remove) {
            self.entries.remove(&key);
        }
    }

    /// Clears all launch history entries.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Computes normalized usage boost for `(id, norm_query)` at `now_utc_ticks`.
    #[must_use]
    pub fn get_boost_normalized(&self, id: &str, norm_query: &str, now_utc_ticks: i64) -> f64 {
        if !self.enabled {
            return 0.0;
        }
        let Some(entry) = self.entries.get(id) else {
            return 0.0;
        };
        let remembered = !norm_query.is_empty() && entry.queries.iter().any(|q| q == norm_query);
        compute_usage_boost(
            entry.count,
            entry.last_launched_utc_ticks,
            now_utc_ticks,
            remembered,
        )
    }

    /// Returns remembered items matching `query` that pass visibility and target checks.
    #[must_use]
    pub fn get_remembered_items<F>(
        &self,
        query: &str,
        prefs: &SpotlightPreferencesModel,
        ctx: &HistoryFilterContext<'_, F>,
    ) -> Vec<SpotlightSearchItem>
    where
        F: Fn(&SpotlightSearchItem) -> bool,
    {
        if !self.enabled || query.trim().is_empty() {
            return Vec::new();
        }
        let Some(prepared) = PreparedSpotlightQuery::new(query) else {
            return Vec::new();
        };
        let norm_q = prepared.norm_query();
        let mut out = Vec::new();
        for (id, entry) in &self.entries {
            if !entry.queries.iter().any(|q| q == norm_q) {
                continue;
            }
            let mut item = SpotlightSearchItem::new(
                id.clone(),
                entry.kind,
                entry.title.clone(),
                entry.target.clone(),
            )
            .with_subtitle(entry.subtitle.clone());
            item.icon_path.clone_from(&entry.icon_path);
            item.score = prepared.score_item_with_presentation(&item).max(1500.0);
            if !prefs.is_excluded(&item.target)
                && (ctx.is_valid_target)(&item)
                && should_show_history_item(&item, query, prefs, ctx)
            {
                out.push(item);
            }
        }
        out
    }

    /// Serializes entries to JSON and writes atomically to `path`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on serialization or I/O error.
    pub fn save_to_path(
        &self,
        path: &Path,
        replacer: &dyn FileReplacer,
    ) -> Result<(), VnCoreError> {
        let json = serde_json::to_string(&self.entries)
            .map_err(|e| VnCoreError::Failure(format!("failed to serialize usage store: {e}")))?;
        write_atomic_json(path, &json, replacer)
    }
}

/// Environment context for filtering remembered Spotlight history entries.
pub struct HistoryFilterContext<'a, F> {
    /// Start Menu folder path.
    pub start_menu_root: &'a str,
    /// Common Start Menu folder path.
    pub common_start_menu_root: &'a str,
    /// Target validity predicate (existence on disk / known system target).
    pub is_valid_target: F,
}

fn should_show_history_item<F>(
    item: &SpotlightSearchItem,
    query: &str,
    prefs: &SpotlightPreferencesModel,
    ctx: &HistoryFilterContext<'_, F>,
) -> bool {
    if item.kind == SpotlightResultKind::SystemAction {
        return false;
    }
    if item.kind == SpotlightResultKind::File {
        let ext = get_extension(&item.target);
        if !HIDDEN_EXTENSIONS.iter().any(|&h| equals_icase(ext, h)) {
            return true;
        }
    }
    if is_known_system_target(item.kind, &item.target)
        || prefs.is_pinned(&item.target)
        || !prefs.get_alias(&item.target).trim().is_empty()
    {
        return true;
    }
    if item.kind == SpotlightResultKind::Application
        && is_allowed_app_history_target(
            &item.target,
            ctx.start_menu_root,
            ctx.common_start_menu_root,
        )
    {
        return true;
    }
    should_include(
        &item.target,
        query,
        VisibilityFlags {
            is_folder: item.kind == SpotlightResultKind::Folder,
            is_under_hidden_root: false,
        },
    )
}

fn write_atomic_json(
    path: &Path,
    json: &str,
    replacer: &dyn FileReplacer,
) -> Result<(), VnCoreError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| VnCoreError::Failure(format!("failed to create directory: {e}")))?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, json.as_bytes())
        .map_err(|e| VnCoreError::Failure(format!("failed to write temp JSON: {e}")))?;
    let tmp_str = tmp.to_string_lossy();
    let dst_str = path.to_string_lossy();
    let res = replacer.replace_file(&tmp_str, &dst_str);
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_enforce_pin_cap_10_and_alias_80() {
        let mut prefs = SpotlightPreferencesModel::new();
        let file = SpotlightSearchItem::new(
            "file:1",
            SpotlightResultKind::File,
            "doc",
            r"C:\docs\doc.txt",
        );
        assert!(!prefs.set_app(&file, true, "doc"));
        for i in 0..MAX_PINNED_APPS {
            let app = SpotlightSearchItem::new(
                format!("app:{i}"),
                SpotlightResultKind::Application,
                format!("App {i}"),
                format!(r"C:\Apps\app{i}.exe"),
            );
            let alias = if i == 0 {
                format!("  {}  ", "z".repeat(95))
            } else {
                format!("a{i}")
            };
            assert!(prefs.set_app(&app, true, &alias));
        }
        let extra = SpotlightSearchItem::new(
            "app:10",
            SpotlightResultKind::Application,
            "App 10",
            r"C:\Apps\app10.exe",
        );
        assert!(!prefs.set_app(&extra, true, "a10"));
        assert!(prefs.set_app(&extra, false, "custom10"));
        assert_eq!(prefs.get_alias(r"C:\Apps\app0.exe").len(), 80);
    }

    #[test]
    fn preferences_reject_relative_excluded_folder() {
        let mut prefs = SpotlightPreferencesModel::new();
        assert!(
            prefs
                .set_excluded_folders(&["relative\\path".to_owned()], |_| None)
                .is_err()
        );
    }

    #[test]
    fn usage_store_computes_boost_and_trims_at_100() {
        const DAY: i64 = 864_000_000_000;
        let mut store = SpotlightUsageModel::new();
        let item1 = SpotlightSearchItem::new(
            "file:1",
            SpotlightResultKind::File,
            "report.txt",
            r"C:\Docs\report.txt",
        );
        let mut now = 1_000_000_000_000_000i64;
        store.record_launch(&item1, "rep", now);
        assert!((store.get_boost_normalized("file:1", "rep", now) - 407.0).abs() < 1e-6);

        now += 40 * DAY;
        assert!((store.get_boost_normalized("file:1", "rep", now) - 372.0).abs() < 1e-6);

        for i in 0..105 {
            now += 1_000_000;
            let f = SpotlightSearchItem::new(
                format!("file:f{i:03}"),
                SpotlightResultKind::File,
                format!("f{i:03}.txt"),
                format!(r"C:\Docs\f{i:03}.txt"),
            );
            store.record_launch(&f, &format!("q{i}"), now);
        }
        assert_eq!(store.len(), MAX_USAGE_ENTRIES);
    }

    #[test]
    fn usage_store_scrubs_secrets_from_remembered_queries() {
        let mut store = SpotlightUsageModel::new();
        let item = SpotlightSearchItem::new(
            "app:term",
            SpotlightResultKind::Application,
            "Terminal",
            r"C:\Windows\System32\wt.exe",
        );
        let secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";
        store.record_launch(&item, &format!("wt {secret}"), 1_000_000_000_000_000);
        let json = serde_json::to_string(&store.entries).unwrap();
        assert!(!json.contains(secret));
        assert!(json.contains("redacted"));
    }
}
