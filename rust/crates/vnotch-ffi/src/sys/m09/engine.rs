//! Persistent `SpotlightSearchEngine` orchestrating `LatestQuery` single-flight generation,
//! immediate + 75 ms deferred/fallback providers, preferences, and launch usage boosts.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::seam::Clock as _;
use vnotch_core::spotlight::{
    AppSearchIndex, HistoryFilterContext, LocaleNumberFormat, SYSTEM_CATALOG_ENTRIES,
    SpotlightPreferencesModel, SpotlightResultKind, SpotlightSearchItem, SpotlightUsageModel,
    VisibilityFlags, build_everything_query, build_windows_scope, classify_everything_item_kind,
    compute_everything_final_score, compute_everything_search_params, compute_preference_score,
    get_extension, get_file_name, is_explicit_path, is_known_system_target, is_unc_path,
    merge_provider_batches_with_cmp, normalize_wsearch_result_path, score_item_with_presentation,
    score_system_command_entry, should_include, should_search, try_evaluate_calculator,
    try_normalize_search_input,
};

const SPOTLIGHT_DEFER_DELAY_MS: u64 = 75;

use crate::events::EventQueue;
use crate::sys::m03::{Win32Clock, Win32FileReplacer};

use super::dir_walk::{LocalFileSearchSession, LocalWalkRequest, execute_local_walk};
use super::events::SpotlightEvent;
use super::everything_ipc::EverythingIpcClient;
use super::shared_tokio_runtime;
use super::shell_launcher::{build_app_catalog, compare_strings_linguistic_icase, execute_target};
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
}

/// Persistent Spotlight search orchestrator (`SpotlightSearchEngine`).
pub struct SpotlightSearchEngine {
    queue: Arc<EventQueue<SpotlightEvent>>,
    everything: Arc<EverythingIpcClient>,
    wsearch: Arc<WSearchClient>,
    local_session: Arc<LocalFileSearchSession>,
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
        let engine_state = build_initial_state(prefs_json)?;
        Ok(Self {
            queue,
            everything,
            wsearch: Arc::new(WSearchClient::default()),
            local_session: Arc::new(LocalFileSearchSession::new()),
            app_index: RwLock::new(None),
            state: RwLock::new(engine_state),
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
        let next = build_initial_state(prefs_json)?;
        let mut guard = self.state.write();
        guard.locale = next.locale;
        if next.prefs_path.is_some() {
            guard.prefs_path = next.prefs_path;
        }
        if next.usage_path.is_some() {
            guard.usage_path = next.usage_path;
        }
        if !next.hidden_roots.is_empty() {
            guard.hidden_roots = next.hidden_roots;
        }
        if !next.prefs.state().apps.is_empty() || !next.prefs.state().excluded_folders.is_empty() {
            guard.prefs = next.prefs;
        }
        Ok(())
    }

    /// Executes a preferences command (`0=GetSnapshot, 1=SetApp, 2=SetExcluded, 3=AddExcluded, 4=RemoveExcluded, 5=Flush`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
    pub fn prefs_command(&self, op: u32, payload_json: &str) -> Result<String, VnCoreError> {
        let mut guard = self.state.write();
        let env_lookup = |k: &str| std::env::var(k).ok();
        match op {
            0 => {}
            1 => {
                let cmd: PrefsCommandPayload = serde_json::from_str(payload_json)
                    .map_err(|_| VnCoreError::InvalidArg("invalid SetApp payload"))?;
                let item = cmd.item.ok_or(VnCoreError::InvalidArg("missing item"))?;
                guard.prefs.set_app(&item, cmd.pinned, &cmd.alias);
            }
            2 => {
                let cmd: PrefsCommandPayload = serde_json::from_str(payload_json)
                    .map_err(|_| VnCoreError::InvalidArg("invalid SetExcluded payload"))?;
                guard.prefs.set_excluded_folders(&cmd.folders, env_lookup)?;
            }
            3 => {
                let cmd: PrefsCommandPayload = serde_json::from_str(payload_json)
                    .map_err(|_| VnCoreError::InvalidArg("invalid AddExcluded payload"))?;
                guard.prefs.add_excluded_folder(&cmd.folder, env_lookup)?;
            }
            4 => {
                let cmd: PrefsCommandPayload = serde_json::from_str(payload_json)
                    .map_err(|_| VnCoreError::InvalidArg("invalid RemoveExcluded payload"))?;
                let _ = guard
                    .prefs
                    .remove_excluded_folder(&cmd.folder, env_lookup)?;
            }
            5 => {
                if let Some(path) = &guard.prefs_path {
                    guard.prefs.save_to_path(path, &Win32FileReplacer)?;
                }
            }
            _ => return Err(VnCoreError::InvalidArg("unknown prefs op")),
        }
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
            2 => guard.usage.clear(),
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
        self.local_session.cancel();
    }

    /// Submits a new query using `LatestQuery` single-flight generation cancellation and async provider fan-out.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if runtime scheduling fails.
    pub fn submit_query(self: &Arc<Self>, query: &str, limit: i32) -> Result<u64, VnCoreError> {
        self.cancel_query();
        let query_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let Some((norm_q, cap)) = try_normalize_search_input(query, limit) else {
            let _ = self.queue.push(SpotlightEvent::SpotlightUpdate {
                generation: query_gen,
                is_final: true,
                items: Vec::new(),
            });
            return Ok(query_gen);
        };
        let norm_owned = norm_q.to_owned();
        let raw_owned = query.to_owned();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let (watch_tx, watch_rx) = watch::channel(false);
        *self.active_cancel.lock() = Some(Arc::clone(&cancel_flag));
        *self.active_watch.lock() = Some(watch_tx);

        let immediate = self.run_immediate_providers(&raw_owned, &norm_owned, cap);
        let needs_deferred = should_search(&raw_owned);
        let _ = self.queue.push(SpotlightEvent::SpotlightUpdate {
            generation: query_gen,
            is_final: !needs_deferred,
            items: immediate.clone(),
        });
        if needs_deferred {
            self.spawn_deferred_phase(DeferredParams {
                generation: query_gen,
                raw_query: raw_owned,
                norm_query: norm_owned,
                cap,
                immediate,
                cancel_flag,
                watch_rx,
            })?;
        }
        Ok(query_gen)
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
        if params.cancel_flag.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != params.generation
        {
            return;
        }
        let hidden = self.state.read().hidden_roots.clone();
        let file_items = self.query_file_providers(&params, &hidden).await;
        if params.cancel_flag.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != params.generation
        {
            return;
        }
        let merged = self.apply_boosts_and_merge(
            vec![params.immediate, file_items],
            &params.norm_query,
            params.cap,
        );
        let _ = self.queue.push(SpotlightEvent::SpotlightUpdate {
            generation: params.generation,
            is_final: true,
            items: merged,
        });
    }

    async fn query_file_providers(
        &self,
        params: &DeferredParams,
        hidden_roots: &[String],
    ) -> Vec<SpotlightSearchItem> {
        let mut combined = self
            .query_everything_and_wsearch(params, hidden_roots)
            .await;
        if combined.is_empty() && !params.cancel_flag.load(Ordering::Acquire) {
            combined = run_local_walk_fallback(
                &params.raw_query,
                hidden_roots,
                params.cap,
                &params.cancel_flag,
            )
            .await;
        }
        combined
    }

    async fn query_everything_and_wsearch(
        &self,
        params: &DeferredParams,
        hidden_roots: &[String],
    ) -> Vec<SpotlightSearchItem> {
        let query = params.raw_query.as_str();
        let cap = params.cap;
        let (max_results, search_flags) =
            compute_everything_search_params(query, i32::try_from(cap).unwrap_or(20));
        let ev_query = build_everything_query(query, hidden_roots);
        let scope = build_windows_scope(query, hidden_roots);
        let explicit = is_explicit_path(query);
        let fetch = i32::try_from((cap * 4).clamp(20, 200)).unwrap_or(40);
        let ws_req = super::wsearch_oledb::WSearchQueryParams {
            query,
            scope_clause: &scope,
            is_explicit_path: explicit,
            fetch_limit: fetch,
        };
        let (ev_res, wsearch_res) = tokio::join!(
            self.everything
                .query_default(&ev_query, search_flags, max_results),
            self.wsearch
                .search(&ws_req, Arc::clone(&params.cancel_flag))
        );
        if params.cancel_flag.load(Ordering::Acquire) {
            return Vec::new();
        }
        let mut combined = Vec::new();
        if let Ok(rows) = ev_res {
            collect_everything_items(rows, query, hidden_roots, &mut combined);
        }
        if let Ok(rows) = wsearch_res {
            collect_wsearch_items(rows, query, hidden_roots, &mut combined);
        }
        combined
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
            let mut item = SpotlightSearchItem::new(
                format!("calc:{}", calc.display),
                SpotlightResultKind::Calculation,
                calc.display.clone(),
                calc.display,
            )
            .with_subtitle("spotlight.kind.calculator");
            item.score = 10_000.0;
            batches.push(vec![item]);
        }
        batches.push(score_system_commands(norm_query));
        let index = self.app_index.read().clone();
        if let Some(idx) = index {
            batches.push(idx.search_with_cmp(raw_query, cap, compare_strings_linguistic_icase));
        }
        batches.push(state.prefs.search(raw_query, is_valid_local_target_str));
        let ctx = HistoryFilterContext {
            start_menu_root: "",
            common_start_menu_root: "",
            is_valid_target: |item: &SpotlightSearchItem| {
                is_known_system_target(item.kind, &item.target)
                    || is_valid_local_target_str(&item.target)
            },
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
                let pinned = state.prefs.is_pinned(&item.target);
                item.is_pinned = pinned;
                item.score = compute_preference_score(item.score, norm_query, alias, pinned);
                item.score += state
                    .usage
                    .get_boost_normalized(&item.id, norm_query, now_ticks);
            }
        }
        merge_provider_batches_with_cmp(&batches, cap, compare_strings_linguistic_icase)
    }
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

fn build_initial_state(prefs_json: &str) -> Result<EngineState, VnCoreError> {
    let dto: EngineConfigDto = if prefs_json.trim().is_empty() {
        EngineConfigDto::default()
    } else {
        serde_json::from_str(prefs_json)
            .map_err(|_| VnCoreError::InvalidArg("malformed engine config JSON"))?
    };
    let env_lookup = |k: &str| std::env::var(k).ok();
    let prefs = match &dto.preferences {
        Some(v) => SpotlightPreferencesModel::from_json_str(&v.to_string(), env_lookup)?,
        None => SpotlightPreferencesModel::new(),
    };
    let usage = match &dto.usage {
        Some(v) => SpotlightUsageModel::from_json_str(&v.to_string())?,
        None => SpotlightUsageModel::new(),
    };
    let mut hidden_roots = default_hidden_roots();
    for extra in dto.hidden_roots {
        if !extra.trim().is_empty() && !hidden_roots.iter().any(|h| h.eq_ignore_ascii_case(&extra))
        {
            hidden_roots.push(extra);
        }
    }
    Ok(EngineState {
        prefs,
        usage,
        locale: LocaleNumberFormat {
            decimal_separator: dto.decimal_separator.unwrap_or_else(|| ".".to_owned()),
            negative_sign: dto.negative_sign.unwrap_or_else(|| "-".to_owned()),
        },
        prefs_path: dto.prefs_path.map(PathBuf::from),
        usage_path: dto.usage_path.map(PathBuf::from),
        hidden_roots,
    })
}

fn default_hidden_roots() -> Vec<String> {
    let mut out = Vec::new();
    for key in ["SystemRoot", "ProgramData"] {
        if let Ok(val) = std::env::var(key)
            && !val.trim().is_empty()
        {
            out.push(val);
        }
    }
    out
}

fn score_system_commands(norm_query: &str) -> Vec<SpotlightSearchItem> {
    let win_dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_owned());
    let sys32_dir = format!("{win_dir}\\System32");
    let mut out = Vec::new();
    for entry in SYSTEM_CATALOG_ENTRIES {
        let target = entry.resolve_target(&win_dir, &sys32_dir);
        let file_name = get_file_name(&target);
        let score = score_system_command_entry(entry.keywords, "", file_name, norm_query);
        if score > 0.0 {
            let mut item = SpotlightSearchItem::new(
                format!("sys:{}", entry.key),
                entry.kind,
                format!("spotlight.system.{}", entry.key),
                target,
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
        let ranker_score = score_item_with_presentation(&item, query);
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
        item.score = score_item_with_presentation(&item, query);
        if item.score > 0.0 {
            out.push(item);
        }
    }
}

fn is_valid_local_target_str(target: &str) -> bool {
    target.starts_with("shell:") || target.starts_with("ms-settings:") || Path::new(target).exists()
}
