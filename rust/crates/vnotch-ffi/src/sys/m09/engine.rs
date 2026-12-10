//! Persistent `SpotlightSearchEngine` orchestrating `LatestQuery` single-flight generation,
//! immediate + 75 ms deferred/fallback providers, preferences, and launch usage boosts.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::seam::Clock as _;
use vnotch_core::settings::normalize;
use vnotch_core::spotlight::{
    AppSearchIndex, HistoryFilterContext, LocaleNumberFormat, PreparedSpotlightQuery,
    SYSTEM_CATALOG_ENTRIES, SpotlightPreferencesModel, SpotlightResultKind, SpotlightSearchItem,
    SpotlightUsageModel, VisibilityFlags, build_everything_query, build_windows_scope,
    classify_everything_item_kind, compute_everything_final_score,
    compute_everything_search_params, compute_preference_score, get_extension, get_file_name,
    is_explicit_path, is_unc_path, merge_provider_batches_with_cmp, normalize_wsearch_result_path,
    score_system_command_entry, should_include, should_search, try_evaluate_calculator,
    try_normalize_search_input,
};

const SPOTLIGHT_DEFER_DELAY_MS: u64 = 75;

use crate::events::EventQueue;
use crate::sys::m03::{Win32Clock, Win32FileReplacer};

use super::dir_walk::{LocalWalkRequest, execute_local_walk};
use super::events::SpotlightEvent;
use super::everything_ipc::EverythingIpcClient;
use super::shared_tokio_runtime;
use super::shell_launcher::{
    build_app_catalog, compare_strings_linguistic_icase, execute_target,
    is_allowed_launcher_target, resolve_start_menu_roots,
};
use super::wsearch_oledb::WSearchClient;

/// Initial configuration DTO parsed from `prefs_json_utf8` in `vn_spotlight_engine_create/update_prefs`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfigDto {
    /// Localized decimal separator (`"."` default).
    #[serde(default)]
    pub decimal_separator: Option<String>,
    /// Localized negative sign (`"-"` default).
    #[serde(default)]
    pub negative_sign: Option<String>,
    /// Optional preferences JSON file path for persistence commands.
    #[serde(default)]
    pub prefs_path: Option<String>,
    /// Optional usage history JSON file path for persistence commands.
    #[serde(default)]
    pub usage_path: Option<String>,
    /// Extra excluded OS hidden roots (alongside Windows/ProgramData defaults).
    #[serde(default)]
    pub hidden_roots: Vec<String>,
    /// Optional inline preferences JSON object (`apps`, `excludedFolders`).
    #[serde(default)]
    pub preferences: Option<serde_json::Value>,
    /// False skips persisted state when recovering from invalid saved data.
    pub load_persisted_state: Option<bool>,
    /// Optional inline usage JSON object.
    #[serde(default)]
    pub usage: Option<serde_json::Value>,
}

/// Command payload for `vn_spotlight_engine_prefs_command`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrefsCommandPayload {
    /// Application item for `SetApp` (`op = 1`).
    #[serde(default)]
    pub item: Option<SpotlightSearchItem>,
    /// Pin state for `SetApp` (`op = 1`).
    #[serde(default)]
    pub pinned: bool,
    /// Alias text for `SetApp` (`op = 1`).
    #[serde(default)]
    pub alias: String,
    /// Folder list for `SetExcludedFolders` (`op = 2`).
    #[serde(default)]
    pub folders: Vec<String>,
    /// Single folder for `Add/RemoveExcludedFolder` (`op = 3/4`).
    #[serde(default)]
    pub folder: String,
}

/// Launch record DTO passed to `vn_spotlight_engine_record_launch`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordLaunchDto {
    /// Launched item.
    pub item: SpotlightSearchItem,
    /// Query text active at launch time.
    #[serde(default)]
    pub query: String,
}

/// Usage statistics DTO returned by `vn_spotlight_engine_usage_command`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageStatsDto {
    /// Total stored usage entries.
    pub count: usize,
    /// Whether launch history tracking is enabled.
    pub enabled: bool,
}

struct EngineState {
    prefs: SpotlightPreferencesModel,
    usage: SpotlightUsageModel,
    locale: LocaleNumberFormat,
    prefs_path: Option<PathBuf>,
    usage_path: Option<PathBuf>,
    hidden_roots: Vec<String>,
    start_menu_root: String,
    common_start_menu_root: String,
    system_targets: Vec<String>,
}

struct ParsedEngineConfig {
    state: EngineState,
    has_preferences: bool,
    has_usage: bool,
}

/// Persistent Spotlight search orchestrator (`SpotlightSearchEngine`).
pub struct SpotlightSearchEngine {
    queue: Arc<EventQueue<SpotlightEvent>>,
    everything: Arc<EverythingIpcClient>,
    wsearch: Arc<WSearchClient>,
    app_index: RwLock<Option<Arc<AppSearchIndex>>>,
    state: RwLock<EngineState>,
    generation: AtomicU64,
    active_cancel: Mutex<Option<Arc<AtomicBool>>>,
    active_watch: Mutex<Option<watch::Sender<bool>>>,
}

impl SpotlightSearchEngine {
    /// Creates a new Spotlight engine bound to `queue` and optional `prefs_json`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed config JSON or [`VnCoreError::Failure`] on IPC init failure.
    pub fn new(
        queue: Arc<EventQueue<SpotlightEvent>>,
        prefs_json: &str,
    ) -> Result<Self, VnCoreError> {
        let everything = Arc::new(EverythingIpcClient::new()?);
        let parsed = build_initial_state(prefs_json, true)?;
        Ok(Self {
            queue,
            everything,
            wsearch: Arc::new(WSearchClient::default()),
            app_index: RwLock::new(None),
            state: RwLock::new(parsed.state),
            generation: AtomicU64::new(0),
            active_cancel: Mutex::new(None),
            active_watch: Mutex::new(None),
        })
    }

    /// Warms up the Start Menu / `shell:AppsFolder` index in the background.
    pub fn warmup(&self) {
        if self.app_index.read().is_some() {
            return;
        }
        let catalog = build_app_catalog();
        *self.app_index.write() = Some(Arc::new(AppSearchIndex::new(catalog)));
    }

    /// Updates locale number format, excluded roots, and preferences from UTF-8 JSON.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed JSON.
    pub fn update_prefs(&self, prefs_json: &str) -> Result<(), VnCoreError> {
        let parsed = build_initial_state(prefs_json, false)?;
        let mut guard = self.state.write();
        guard.locale = parsed.state.locale;
        if parsed.state.prefs_path.is_some() {
            guard.prefs_path = parsed.state.prefs_path;
        }
        if parsed.state.usage_path.is_some() {
            guard.usage_path = parsed.state.usage_path;
        }
        guard.hidden_roots = parsed.state.hidden_roots;
        if parsed.has_preferences {
            guard.prefs = parsed.state.prefs;
        }
        if parsed.has_usage {
            guard.usage = parsed.state.usage;
        }
        Ok(())
    }

    /// Executes a preferences command (`0=GetSnapshot, 1=SetApp, 2=SetExcluded, 3=AddExcluded, 4=RemoveExcluded, 5=Flush`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
    pub fn prefs_command(&self, op: u32, payload_json: &str) -> Result<String, VnCoreError> {
        let mut guard = self.state.write();
        apply_prefs_op(&mut guard, op, payload_json)?;
        serde_json::to_string(guard.prefs.state())
            .map_err(|e| VnCoreError::Failure(format!("prefs serialize failed: {e}")))
    }

    /// Executes a usage command (`0=GetStats, 1=SetEnabled, 2=ClearHistory, 3=Flush`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
    pub fn usage_command(&self, op: u32, enabled: bool) -> Result<String, VnCoreError> {
        let mut guard = self.state.write();
        match op {
            0 => {}
            1 => guard.usage.enabled = enabled,
            2 => {
                if let Some(path) = &guard.usage_path {
                    match std::fs::remove_file(path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(VnCoreError::Failure(format!("clear usage: {e}"))),
                    }
                }
                guard.usage.clear();
            }
            3 => {
                if let Some(path) = &guard.usage_path {
                    guard.usage.save_to_path(path, &Win32FileReplacer)?;
                }
            }
            _ => return Err(VnCoreError::InvalidArg("unknown usage op")),
        }
        let stats = UsageStatsDto {
            count: guard.usage.len(),
            enabled: guard.usage.enabled,
        };
        serde_json::to_string(&stats)
            .map_err(|e| VnCoreError::Failure(format!("usage serialize failed: {e}")))
    }

    /// Records a launched item and query association into the in-memory usage model.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed JSON.
    pub fn record_launch(&self, launch_json: &str) -> Result<(), VnCoreError> {
        let dto: RecordLaunchDto = serde_json::from_str(launch_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid record_launch JSON"))?;
        let now_ticks = Win32Clock.utc_ticks();
        self.state
            .write()
            .usage
            .record_launch(&dto.item, &dto.query, now_ticks);
        Ok(())
    }

    /// Cancels any active in-flight search query generation.
    pub fn cancel_query(&self) {
        if let Some(flag) = self.active_cancel.lock().take() {
            flag.store(true, Ordering::Release);
        }
        if let Some(tx) = self.active_watch.lock().take() {
            let _ = tx.send(true);
        }
    }

    /// Submits a new query using `LatestQuery` single-flight generation cancellation and async provider fan-out.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if runtime scheduling fails.
    pub fn submit_query(self: &Arc<Self>, query: &str, limit: i32) -> Result<u64, VnCoreError> {
        self.cancel_query();
        let query_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let Some((norm_q, cap)) = try_normalize_search_input(query, limit) else {
            self.emit_update(query_gen, true, Vec::new());
            return Ok(query_gen);
        };
        let (norm_owned, raw_owned) = (norm_q.to_owned(), query.to_owned());
        let immediate = self.run_immediate_providers(&raw_owned, &norm_owned, cap);
        let needs_deferred = should_search(&raw_owned);
        if needs_deferred {
            self.emit_update(query_gen, false, immediate.clone());
            self.schedule_deferred(query_gen, (raw_owned, norm_owned), (cap, immediate))?;
        } else {
            self.emit_update(query_gen, true, immediate);
        }
        Ok(query_gen)
    }

    fn emit_update(&self, generation: u64, is_final: bool, items: Vec<SpotlightSearchItem>) {
        let _ = self.queue.push(SpotlightEvent::SpotlightUpdate {
            generation,
            is_final,
            items,
        });
    }

    fn schedule_deferred(
        self: &Arc<Self>,
        generation: u64,
        (raw_query, norm_query): (String, String),
        (cap, immediate): (usize, Vec<SpotlightSearchItem>),
    ) -> Result<(), VnCoreError> {
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let (watch_tx, watch_rx) = watch::channel(false);
        *self.active_cancel.lock() = Some(Arc::clone(&cancel_flag));
        *self.active_watch.lock() = Some(watch_tx);
        self.spawn_deferred_phase(DeferredParams {
            generation,
            raw_query,
            norm_query,
            cap,
            immediate,
            cancel_flag,
            watch_rx,
        })
    }

    /// Executes or reveals `target` and returns its [`vnotch_core::spotlight::SystemActionKind`].
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
    pub fn execute_target_path(&self, target: &str, reveal: bool) -> Result<i32, VnCoreError> {
        execute_target(target, reveal).map(|k| k as i32)
    }

    /// Probes backend availability (`(wsearch_available, everything_available)`).
    #[must_use]
    pub fn availability_status(&self) -> (bool, bool) {
        (self.wsearch.is_available(), self.everything.is_available())
    }

    fn spawn_deferred_phase(self: &Arc<Self>, params: DeferredParams) -> Result<(), VnCoreError> {
        let rt = shared_tokio_runtime()?;
        let engine = Arc::clone(self);
        let _handle = rt.spawn(async move {
            engine.execute_deferred_phase(params).await;
        });
        Ok(())
    }

    async fn execute_deferred_phase(&self, mut params: DeferredParams) {
        let sleep = tokio::time::sleep(Duration::from_millis(SPOTLIGHT_DEFER_DELAY_MS));
        tokio::select! {
            () = sleep => {}
            _ = params.watch_rx.changed() => { return; }
        }
        if self.is_stale_deferred(&params) {
            return;
        }
        let hidden = self.state.read().hidden_roots.clone();
        let file_items = self
            .query_file_providers_progressive(&params, &hidden)
            .await;
        if self.is_stale_deferred(&params) {
            return;
        }
        let merged = self.apply_boosts_and_merge(
            vec![params.immediate, file_items],
            &params.norm_query,
            params.cap,
        );
        self.emit_update(params.generation, true, merged);
    }

    fn is_stale_deferred(&self, params: &DeferredParams) -> bool {
        params.cancel_flag.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != params.generation
    }

    fn emit_partial_everything(&self, params: &DeferredParams, ev_items: &[SpotlightSearchItem]) {
        if ev_items.is_empty() || self.is_stale_deferred(params) {
            return;
        }
        let partial = self.apply_boosts_and_merge(
            vec![params.immediate.clone(), ev_items.to_vec()],
            &params.norm_query,
            params.cap,
        );
        self.emit_update(params.generation, false, partial);
    }

    async fn query_file_providers_progressive(
        &self,
        params: &DeferredParams,
        hidden_roots: &[String],
    ) -> Vec<SpotlightSearchItem> {
        let query = params.raw_query.as_str();
        let (max_results, search_flags) =
            compute_everything_search_params(query, i32::try_from(params.cap).unwrap_or(20));
        let ev_query = build_everything_query(query, hidden_roots);
        let scope = build_windows_scope(query, hidden_roots);
        let fetch = i32::try_from((params.cap * 4).clamp(20, 200)).unwrap_or(40);
        let ole_params = super::wsearch_oledb::WSearchQueryParams {
            query,
            scope_clause: &scope,
            is_explicit_path: is_explicit_path(query),
            fetch_limit: fetch,
        };
        let wsearch_fut = self
            .wsearch
            .search(&ole_params, Arc::clone(&params.cancel_flag));
        tokio::pin!(wsearch_fut);
        let ev_res = self
            .everything
            .query_default(&ev_query, search_flags, max_results)
            .await;
        if self.is_stale_deferred(params) {
            return Vec::new();
        }
        if let Ok(rows) = ev_res {
            let mut combined = Vec::new();
            collect_everything_items(rows, query, hidden_roots, &mut combined);
            self.emit_partial_everything(params, &combined);
            if let Ok(ws_rows) = wsearch_fut.await {
                collect_wsearch_items(ws_rows, query, hidden_roots, &mut combined);
            }
            return combined;
        }
        collect_fallback_files(params, hidden_roots, wsearch_fut).await
    }

    fn run_immediate_providers(
        &self,
        raw_query: &str,
        norm_query: &str,
        cap: usize,
    ) -> Vec<SpotlightSearchItem> {
        let state = self.state.read();
        let mut batches = Vec::with_capacity(5);
        if let Some(calc) = try_evaluate_calculator(raw_query, &state.locale) {
            let expr = raw_query.trim();
            let mut item = SpotlightSearchItem::new(
                format!("calc:{expr}"),
                SpotlightResultKind::Calculation,
                calc.display.clone(),
                calc.display,
            )
            .with_subtitle(format!("{expr} ="));
            item.score = 1100.0;
            batches.push(vec![item]);
        }
        batches.push(score_system_commands(norm_query, &state.system_targets));
        let index = self.app_index.read().clone();
        if let Some(idx) = index {
            batches.push(idx.search_with_cmp(raw_query, cap, compare_strings_linguistic_icase));
        }
        batches.push(state.prefs.search(raw_query, is_allowed_launcher_target));
        let ctx = HistoryFilterContext {
            start_menu_root: &state.start_menu_root,
            common_start_menu_root: &state.common_start_menu_root,
            is_valid_target: |item: &SpotlightSearchItem| is_allowed_launcher_target(&item.target),
        };
        batches.push(
            state
                .usage
                .get_remembered_items(raw_query, &state.prefs, &ctx),
        );
        drop(state);
        self.apply_boosts_and_merge(batches, norm_query, cap)
    }

    fn apply_boosts_and_merge(
        &self,
        mut batches: Vec<Vec<SpotlightSearchItem>>,
        norm_query: &str,
        cap: usize,
    ) -> Vec<SpotlightSearchItem> {
        let state = self.state.read();
        let now_ticks = Win32Clock.utc_ticks();
        for batch in &mut batches {
            batch.retain(|item| !state.prefs.is_excluded(&item.target));
            for item in batch.iter_mut() {
                let alias = state.prefs.get_alias(&item.target);
                let norm_alias = if alias.is_empty() {
                    Cow::Borrowed("")
                } else {
                    Cow::Owned(normalize(alias, None))
                };
                let pinned = state.prefs.is_pinned(&item.target);
                item.is_pinned = pinned;
                item.score = compute_preference_score(item.score, norm_query, &norm_alias, pinned);
                item.score += state
                    .usage
                    .get_boost_normalized(&item.id, norm_query, now_ticks);
            }
        }
        merge_provider_batches_with_cmp(&batches, cap, compare_strings_linguistic_icase)
    }
}

async fn collect_fallback_files<F>(
    params: &DeferredParams,
    hidden_roots: &[String],
    wsearch_fut: F,
) -> Vec<SpotlightSearchItem>
where
    F: std::future::Future<Output = Result<Vec<super::wsearch_oledb::WSearchRawRow>, VnCoreError>>,
{
    let query = params.raw_query.as_str();
    let (wsearch_outcome, walk_items) = tokio::join!(
        wsearch_fut,
        run_local_walk_fallback(query, hidden_roots, params.cap, &params.cancel_flag)
    );
    let mut combined = Vec::new();
    if let Ok(rows) = wsearch_outcome {
        collect_wsearch_items(rows, query, hidden_roots, &mut combined);
    }
    combined.extend(walk_items);
    combined
}

async fn run_local_walk_fallback(
    query: &str,
    hidden_roots: &[String],
    cap: usize,
    cancelled: &Arc<AtomicBool>,
) -> Vec<SpotlightSearchItem> {
    let local_req = LocalWalkRequest {
        query: query.to_owned(),
        roots: Vec::new(),
        hidden_roots: hidden_roots.to_vec(),
        limit: cap.saturating_mul(2).max(20),
        budget_ms: 1500,
    };
    let walk_cancel = Arc::clone(cancelled);
    tokio::task::spawn_blocking(move || execute_local_walk(&local_req, &walk_cancel))
        .await
        .map_or_else(|_| Vec::new(), |o| o.items)
}

impl Drop for SpotlightSearchEngine {
    fn drop(&mut self) {
        self.cancel_query();
    }
}

struct DeferredParams {
    generation: u64,
    raw_query: String,
    norm_query: String,
    cap: usize,
    immediate: Vec<SpotlightSearchItem>,
    cancel_flag: Arc<AtomicBool>,
    watch_rx: watch::Receiver<bool>,
}

fn build_initial_state(
    prefs_json: &str,
    load_files: bool,
) -> Result<ParsedEngineConfig, VnCoreError> {
    let mut dto: EngineConfigDto = if prefs_json.trim().is_empty() {
        EngineConfigDto::default()
    } else {
        serde_json::from_str(prefs_json)
            .map_err(|_| VnCoreError::InvalidArg("malformed engine config JSON"))?
    };
    if load_files && dto.load_persisted_state != Some(false) {
        if dto.preferences.is_none() {
            dto.preferences = read_config_file(dto.prefs_path.as_deref());
        }
        if dto.usage.is_none() {
            dto.usage = read_config_file(dto.usage_path.as_deref());
        }
    }
    state_from_config(dto)
}

fn state_from_config(dto: EngineConfigDto) -> Result<ParsedEngineConfig, VnCoreError> {
    let env_lookup = |k: &str| std::env::var(k).ok();
    let prefs = dto.preferences.as_ref().map_or_else(
        || Ok(SpotlightPreferencesModel::new()),
        |v| SpotlightPreferencesModel::from_json_str(&v.to_string(), env_lookup),
    )?;
    let usage = dto.usage.as_ref().map_or_else(
        || Ok(SpotlightUsageModel::new()),
        |v| SpotlightUsageModel::from_json_str(&v.to_string()),
    )?;
    let (start_menu_root, common_start_menu_root) = resolve_start_menu_roots();
    Ok(ParsedEngineConfig {
        state: EngineState {
            prefs,
            usage,
            locale: LocaleNumberFormat {
                decimal_separator: dto.decimal_separator.unwrap_or_else(|| ".".to_owned()),
                negative_sign: dto.negative_sign.unwrap_or_else(|| "-".to_owned()),
            },
            prefs_path: dto.prefs_path.map(PathBuf::from),
            usage_path: dto.usage_path.map(PathBuf::from),
            hidden_roots: merge_hidden_roots(dto.hidden_roots),
            start_menu_root,
            common_start_menu_root,
            system_targets: resolve_system_targets(),
        },
        has_preferences: dto.preferences.is_some(),
        has_usage: dto.usage.is_some(),
    })
}

fn read_config_file(path: Option<&str>) -> Option<serde_json::Value> {
    use std::io::Read as _;
    const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;
    let file = std::fs::File::open(path?).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return None;
    }
    serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).ok()
}

fn merge_hidden_roots(extra_roots: Vec<String>) -> Vec<String> {
    let mut hidden_roots = default_hidden_roots();
    for extra in extra_roots {
        if !extra.trim().is_empty() && !hidden_roots.iter().any(|h| h.eq_ignore_ascii_case(&extra))
        {
            hidden_roots.push(extra);
        }
    }
    hidden_roots
}

fn default_hidden_roots() -> Vec<String> {
    let folders = crate::sys::setup_fs::query_known_setup_folders();
    let mut seen = HashSet::new();
    [
        folders.windows,
        folders.program_files,
        folders.program_files_x86,
        folders.program_data,
        folders.local_app_data,
        folders.roaming_app_data,
    ]
    .into_iter()
    .map(|path| path.trim_end_matches(['\\', '/']).to_owned())
    .filter(|path| !path.trim().is_empty() && seen.insert(path.to_lowercase()))
    .collect()
}

fn resolve_system_targets() -> Vec<String> {
    let win_dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    let sys32_dir = format!("{win_dir}\\System32");
    SYSTEM_CATALOG_ENTRIES
        .iter()
        .map(|entry| entry.resolve_target(&win_dir, &sys32_dir))
        .collect()
}

fn score_system_commands(norm_query: &str, targets: &[String]) -> Vec<SpotlightSearchItem> {
    let mut out = Vec::new();
    for (entry, target) in SYSTEM_CATALOG_ENTRIES.iter().zip(targets.iter()) {
        let file_name = get_file_name(target);
        let score = score_system_command_entry(entry.keywords, "", file_name, norm_query);
        if score > 0.0 {
            let mut item = SpotlightSearchItem::new(
                format!("sys:{}", entry.key),
                entry.kind,
                format!("spotlight.system.{}", entry.key),
                target.clone(),
            )
            .with_subtitle("spotlight.kind.system");
            item.score = score;
            out.push(item);
        }
    }
    out
}

fn collect_everything_items(
    rows: Vec<vnotch_core::spotlight::EverythingReplyRow>,
    query: &str,
    hidden_roots: &[String],
    out: &mut Vec<SpotlightSearchItem>,
) {
    let prepared = PreparedSpotlightQuery::new(query);
    let mut seen = HashSet::new();
    for row in rows {
        let target = if row.parent.is_empty() {
            row.name.clone()
        } else {
            format!("{}\\{}", row.parent.trim_end_matches(['\\', '/']), row.name)
        };
        if !seen.insert(target.to_lowercase()) || is_unc_path(&target) {
            continue;
        }
        let under_hidden = vnotch_core::spotlight::is_under_any_hidden_root(&target, hidden_roots);
        if !should_include(
            &target,
            query,
            VisibilityFlags {
                is_folder: row.is_folder,
                is_under_hidden_root: under_hidden,
            },
        ) {
            continue;
        }
        let ext = get_extension(&row.name);
        let kind = classify_everything_item_kind(row.is_folder, ext);
        let mut item = SpotlightSearchItem::new(format!("file:{target}"), kind, &row.name, &target)
            .with_subtitle(&row.parent);
        let ranker_score = prepared
            .as_ref()
            .map_or(0.0, |p| p.score_item_with_presentation(&item));
        let title_len = i32::try_from(row.name.len()).unwrap_or(i32::MAX);
        item.score = compute_everything_final_score(ranker_score, title_len);
        if item.score > 0.0 {
            out.push(item);
        }
    }
}

fn collect_wsearch_items(
    rows: Vec<super::wsearch_oledb::WSearchRawRow>,
    query: &str,
    hidden_roots: &[String],
    out: &mut Vec<SpotlightSearchItem>,
) {
    let prepared = PreparedSpotlightQuery::new(query);
    for row in rows {
        let target = normalize_wsearch_result_path(&row.path);
        if target.is_empty() || is_unc_path(&target) {
            continue;
        }
        let under_hidden = vnotch_core::spotlight::is_under_any_hidden_root(&target, hidden_roots);
        if !should_include(
            &target,
            query,
            VisibilityFlags {
                is_folder: row.is_folder,
                is_under_hidden_root: under_hidden,
            },
        ) {
            continue;
        }
        let kind = if row.is_folder {
            SpotlightResultKind::Folder
        } else {
            SpotlightResultKind::File
        };
        let mut item = SpotlightSearchItem::new(format!("file:{target}"), kind, &row.name, &target)
            .with_subtitle(&target);
        item.score = prepared
            .as_ref()
            .map_or(0.0, |p| p.score_item_with_presentation(&item));
        if item.score > 0.0 {
            out.push(item);
        }
    }
}

fn apply_prefs_op(state: &mut EngineState, op: u32, payload_json: &str) -> Result<(), VnCoreError> {
    let env_lookup = |k: &str| std::env::var(k).ok();
    let parse_cmd = || {
        serde_json::from_str::<PrefsCommandPayload>(payload_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid prefs command payload"))
    };
    match op {
        0 => {}
        1 => {
            let cmd = parse_cmd()?;
            let item = cmd.item.ok_or(VnCoreError::InvalidArg("missing item"))?;
            state.prefs.set_app(&item, cmd.pinned, &cmd.alias);
        }
        2 => state
            .prefs
            .set_excluded_folders(&parse_cmd()?.folders, env_lookup)?,
        3 => state
            .prefs
            .add_excluded_folder(&parse_cmd()?.folder, env_lookup)?,
        4 => {
            let _ = state
                .prefs
                .remove_excluded_folder(&parse_cmd()?.folder, env_lookup)?;
        }
        5 => {
            if let Some(path) = &state.prefs_path {
                state.prefs.save_to_path(path, &Win32FileReplacer)?;
            }
        }
        _ => return Err(VnCoreError::InvalidArg("unknown prefs op")),
    }
    Ok(())
}
