//! Persistent `SpotlightSearchEngine` orchestrating `LatestQuery` single-flight generation,
//! immediate cached results, concurrent file providers, preferences, and launch usage boosts.

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::i18n::LocaleService;
use vnotch_core::seam::Clock as _;
use vnotch_core::settings::normalize;
use vnotch_core::spotlight::{
    AppSearchIndex, HistoryFilterContext, LocaleNumberFormat, PreparedSpotlightQuery,
    SYSTEM_CATALOG_ENTRIES, SpotlightPreferencesModel, SpotlightResultKind, SpotlightSearchItem,
    SpotlightUsageModel, VisibilityFlags, build_everything_query, build_windows_scope,
    classify_everything_item_kind, compute_everything_final_score,
    compute_everything_search_params, compute_preference_score, get_extension, get_file_name,
    is_explicit_path, is_unc_path, merge_provider_batches_with_cmp, normalize_wsearch_result_path,
    score_system_command_entry, should_include, should_search, should_use_fallback,
    try_evaluate_calculator, try_normalize_search_input,
};

const LOCAL_WALK_DEFER_DELAY_MS: u64 = 75;
const FILE_QUERY_CACHE_CAP: usize = 4;
const FILE_QUERY_CACHE_ITEM_CAP: usize = 200;
const FILE_QUERY_CACHE_TTL: Duration = Duration::from_secs(2);

use crate::events::EventQueue;
use crate::sys::m03::{Win32Clock, Win32FileReplacer};

use super::dir_walk::{LocalWalkRequest, WalkCache, execute_cached_walk, shared_dir_cache};
use super::events::SpotlightEvent;
use super::everything_ipc::EverythingIpcClient;
use super::shared_tokio_runtime;
use super::shell_launcher::{
    build_app_catalog, compare_strings_linguistic_icase, execute_target,
    is_allowed_launcher_target, resolve_start_menu_roots, search_system_files,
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
    /// Optional UI language code (e.g. `"en"`, `"vi"`, `"de"`) for system command titles.
    #[serde(default)]
    pub language: Option<String>,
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
    i18n: LocaleService,
    prefs_path: Option<PathBuf>,
    usage_path: Option<PathBuf>,
    hidden_roots: Vec<String>,
    start_menu_root: String,
    common_start_menu_root: String,
    system_targets: Vec<String>,
}

struct CachedFileQuery {
    query: String,
    cap: usize,
    hidden_roots: Vec<String>,
    cached_at: Instant,
    items: Vec<SpotlightSearchItem>,
    partial: bool,
}

#[derive(Default)]
struct FileQueryCache {
    entries: VecDeque<CachedFileQuery>,
}

impl FileQueryCache {
    fn prune_expired(&mut self, now: Instant) {
        self.entries
            .retain(|entry| now.saturating_duration_since(entry.cached_at) < FILE_QUERY_CACHE_TTL);
        if self.entries.is_empty() && self.entries.capacity() > 0 {
            self.entries.shrink_to_fit();
        }
    }

    fn get(
        &mut self,
        (query, cap, hidden_roots): (&str, usize, &[String]),
        now: Instant,
    ) -> Option<(Vec<SpotlightSearchItem>, bool)> {
        self.prune_expired(now);
        self.entries
            .iter()
            .find(|entry| {
                entry.query.eq_ignore_ascii_case(query.trim())
                    && entry.cap == cap
                    && entry.hidden_roots == hidden_roots
            })
            .map(|entry| (entry.items.clone(), entry.partial))
    }

    fn insert(
        &mut self,
        (query, cap, hidden_roots): (&str, usize, &[String]),
        (items, partial): (Vec<SpotlightSearchItem>, bool),
        now: Instant,
    ) {
        self.entries.retain(|entry| {
            now.saturating_duration_since(entry.cached_at) < FILE_QUERY_CACHE_TTL
                && !(entry.query.eq_ignore_ascii_case(query.trim())
                    && entry.cap == cap
                    && entry.hidden_roots == hidden_roots)
        });
        let mut merged = merge_provider_batches_with_cmp(
            &[items],
            FILE_QUERY_CACHE_ITEM_CAP,
            compare_strings_linguistic_icase,
        );
        merged.shrink_to_fit();
        self.entries.push_back(CachedFileQuery {
            query: query.trim().to_owned(),
            cap,
            hidden_roots: hidden_roots.to_vec(),
            cached_at: now,
            items: merged,
            partial,
        });
        while self.entries.len() > FILE_QUERY_CACHE_CAP {
            self.entries.pop_front();
        }
    }
}

/// Persistent Spotlight search orchestrator (`SpotlightSearchEngine`).
pub struct SpotlightSearchEngine {
    queue: Arc<EventQueue<SpotlightEvent>>,
    everything: Arc<EverythingIpcClient>,
    wsearch: Arc<WSearchClient>,
    app_index: RwLock<Option<Arc<AppSearchIndex>>>,
    walk_cache: Arc<WalkCache>,
    file_cache: Mutex<FileQueryCache>,
    state: RwLock<EngineState>,
    generation: AtomicU64,
    partial_generation: AtomicU64,
    query_gate: Mutex<()>,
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
        let state = build_initial_state(prefs_json, true)?;
        Ok(Self {
            queue,
            everything,
            wsearch: Arc::new(WSearchClient::default()),
            app_index: RwLock::new(None),
            walk_cache: shared_dir_cache(),
            file_cache: Mutex::new(FileQueryCache::default()),
            state: RwLock::new(state),
            generation: AtomicU64::new(0),
            partial_generation: AtomicU64::new(0),
            query_gate: Mutex::new(()),
            active_cancel: Mutex::new(None),
            active_watch: Mutex::new(None),
        })
    }

    /// Warms up the Start Menu / `shell:AppsFolder` index in the background.
    pub fn warmup(&self) {
        if self.app_index.read().is_some() {
            return;
        }
        let mut catalog = build_app_catalog();
        catalog.shrink_to_fit();
        *self.app_index.write() = Some(Arc::new(AppSearchIndex::new(catalog)));
    }

    /// Updates locale number format, excluded roots, and preferences from UTF-8 JSON.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed JSON.
    pub fn update_prefs(&self, prefs_json: &str) -> Result<(), VnCoreError> {
        let dto = parse_engine_dto(prefs_json, false)?;
        let env_lookup = |k: &str| std::env::var(k).ok();
        let next_prefs = dto
            .preferences
            .as_ref()
            .map(|v| SpotlightPreferencesModel::from_json_str(&v.to_string(), env_lookup))
            .transpose()?;
        let next_usage = dto
            .usage
            .as_ref()
            .map(|v| SpotlightUsageModel::from_json_str(&v.to_string()))
            .transpose()?;
        let hidden_roots = merge_hidden_roots(dto.hidden_roots);
        let mut guard = self.state.write();
        guard.locale = LocaleNumberFormat {
            decimal_separator: dto.decimal_separator.unwrap_or_else(|| ".".to_owned()),
            negative_sign: dto.negative_sign.unwrap_or_else(|| "-".to_owned()),
        };
        if let Some(lang) = dto.language {
            guard.i18n.set_language(&lang);
        }
        if let Some(path) = dto.prefs_path {
            guard.prefs_path = Some(PathBuf::from(path));
        }
        if let Some(path) = dto.usage_path {
            guard.usage_path = Some(PathBuf::from(path));
        }
        guard.hidden_roots = hidden_roots;
        if let Some(prefs) = next_prefs {
            guard.prefs = prefs;
        }
        if let Some(usage) = next_usage {
            guard.usage = usage;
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
        let _guard = self.query_gate.lock();
        self.cancel_query_locked();
        self.file_cache.lock().prune_expired(Instant::now());
    }

    /// Cancels only the specified generation; stale iterator cleanup is a no-op.
    pub fn cancel_query_generation(&self, generation: u64) {
        let _guard = self.query_gate.lock();
        if self.generation.load(Ordering::Acquire) == generation {
            self.cancel_query_locked();
        }
    }

    fn cancel_query_locked(&self) {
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
        // Keep generation publication and both cancellation signals atomic with cancellation.
        let _guard = self.query_gate.lock();
        self.cancel_query_locked();
        let query_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        let Some((norm_q, cap)) = try_normalize_search_input(query, limit) else {
            self.file_cache.lock().prune_expired(Instant::now());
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

    /// Returns whether the completed file search for `generation` degraded to partial results.
    #[must_use]
    pub fn is_generation_partial(&self, generation: u64) -> bool {
        generation != 0 && self.partial_generation.load(Ordering::Acquire) == generation
    }

    fn spawn_deferred_phase(self: &Arc<Self>, params: DeferredParams) -> Result<(), VnCoreError> {
        let rt = shared_tokio_runtime()?;
        let engine = Arc::clone(self);
        let _handle = rt.spawn(async move {
            engine.execute_deferred_phase(params).await;
        });
        Ok(())
    }

    async fn execute_deferred_phase(&self, params: DeferredParams) {
        if self.is_stale_deferred(&params) {
            return;
        }
        let hidden = self.state.read().hidden_roots.clone();
        let cached = self
            .file_cache
            .lock()
            .get((&params.raw_query, params.cap, &hidden), Instant::now());
        if let Some((items, partial)) = cached {
            if self.is_stale_deferred(&params) {
                return;
            }
            self.emit_final_files(params, items, partial);
            return;
        }
        // Dropping obsolete provider futures releases Everything's IPC gate and
        // signals the Windows Search worker instead of waiting for its timeout.
        let mut watch_rx = params.watch_rx.clone();
        let (file_items, partial) = tokio::select! {
            result = self.query_file_providers_progressive(&params, &hidden) => result,
            _ = watch_rx.changed() => return,
        };
        if self.is_stale_deferred(&params) {
            return;
        }
        self.file_cache.lock().insert(
            (&params.raw_query, params.cap, &hidden),
            (file_items.clone(), partial),
            Instant::now(),
        );
        self.emit_final_files(params, file_items, partial);
    }

    fn is_stale_deferred(&self, params: &DeferredParams) -> bool {
        params.cancel_flag.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != params.generation
    }

    fn emit_final_files(
        &self,
        params: DeferredParams,
        items: Vec<SpotlightSearchItem>,
        partial: bool,
    ) {
        let merged = self.apply_boosts_and_merge(
            vec![params.immediate, items],
            &params.norm_query,
            params.cap,
        );
        if partial {
            self.partial_generation
                .store(params.generation, Ordering::Release);
        }
        self.emit_update(params.generation, true, merged);
    }

    fn emit_partial_files(&self, params: &DeferredParams, items: &[SpotlightSearchItem]) {
        if items.is_empty() || self.is_stale_deferred(params) {
            return;
        }
        let partial = self.apply_boosts_and_merge(
            vec![params.immediate.clone(), items.to_vec()],
            &params.norm_query,
            params.cap,
        );
        self.emit_update(params.generation, false, partial);
    }

    async fn query_file_providers_progressive(
        &self,
        params: &DeferredParams,
        hidden_roots: &[String],
    ) -> (Vec<SpotlightSearchItem>, bool) {
        let query = params.raw_query.as_str();
        let (max_results, search_flags) =
            compute_everything_search_params(query, i32::try_from(params.cap).unwrap_or(20));
        let ev_query = build_everything_query(query, hidden_roots);
        let everything = async {
            let rows = self
                .everything
                .query_default(&ev_query, search_flags, max_results)
                .await?;
            let mut items = Vec::new();
            collect_everything_items(rows, query, hidden_roots, &mut items);
            Ok(items)
        };
        collect_file_provider_results(
            everything,
            self.query_windows_files(params, hidden_roots),
            run_local_walk_fallback(params, hidden_roots, &self.walk_cache),
            |items| self.emit_partial_files(params, items),
        )
        .await
    }

    async fn query_windows_files(
        &self,
        params: &DeferredParams,
        hidden_roots: &[String],
    ) -> Result<Vec<SpotlightSearchItem>, VnCoreError> {
        let query = params.raw_query.as_str();
        let scope = build_windows_scope(query, hidden_roots);
        let ole_params = super::wsearch_oledb::WSearchQueryParams {
            query,
            scope_clause: &scope,
            is_explicit_path: is_explicit_path(query),
            fetch_limit: i32::try_from((params.cap * 4).clamp(20, 200)).unwrap_or(40),
        };
        let rows = self
            .wsearch
            .search(&ole_params, Arc::clone(&params.cancel_flag))
            .await?;
        let mut items = Vec::new();
        collect_wsearch_items(rows, query, hidden_roots, &mut items);
        Ok(items)
    }

    fn run_immediate_providers(
        &self,
        raw_query: &str,
        norm_query: &str,
        cap: usize,
    ) -> Vec<SpotlightSearchItem> {
        let state = self.state.read();
        let mut batches = Vec::with_capacity(6);
        if let Some(item) = eval_calc_item(raw_query, &state.locale) {
            batches.push(vec![item]);
        }
        batches.push(score_system_commands(
            norm_query,
            &state.system_targets,
            &state.i18n,
        ));
        batches.push(search_system_files(raw_query));
        if let Some(idx) = self.app_index.read().clone() {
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

fn eval_calc_item(raw_query: &str, locale: &LocaleNumberFormat) -> Option<SpotlightSearchItem> {
    let calc = try_evaluate_calculator(raw_query, locale)?;
    let expr = raw_query.trim();
    let mut item = SpotlightSearchItem::new(
        format!("calc:{expr}"),
        SpotlightResultKind::Calculation,
        calc.display.clone(),
        calc.display,
    )
    .with_subtitle(format!("{expr} ="));
    item.score = 1100.0;
    Some(item)
}

async fn collect_file_provider_results<E, W, L, P>(
    everything: E,
    wsearch: W,
    local_walk: L,
    mut publish: P,
) -> (Vec<SpotlightSearchItem>, bool)
where
    E: Future<Output = Result<Vec<SpotlightSearchItem>, VnCoreError>>,
    W: Future<Output = Result<Vec<SpotlightSearchItem>, VnCoreError>>,
    L: Future<Output = Vec<SpotlightSearchItem>>,
    P: FnMut(&[SpotlightSearchItem]),
{
    tokio::pin!(everything, wsearch, local_walk);
    let mut combined = Vec::new();
    let (mut ev_done, mut ws_done, mut walk_done) = (false, false, false);
    let (mut ev_ok, mut ws_ok, mut needs_walk) = (false, false, false);
    loop {
        let prev = combined.len();
        tokio::select! {
            res = &mut everything, if !ev_done => {
                ev_done = true;
                if let Ok(items) = res { ev_ok = true; combined.extend(items); } else { needs_walk = true; }
            }
            res = &mut wsearch, if !ws_done => {
                ws_done = true;
                if let Ok(items) = res { ws_ok = true; combined.extend(items); }
            }
            items = &mut local_walk, if needs_walk && !walk_done => { walk_done = true; combined.extend(items); }
        }
        if ev_done && ws_done && (!needs_walk || walk_done) {
            return (combined, !ev_ok || !ws_ok);
        }
        if combined.len() > prev {
            publish(&combined);
        }
    }
}

async fn run_local_walk_fallback(
    params: &DeferredParams,
    hidden_roots: &[String],
    cache: &Arc<WalkCache>,
) -> Vec<SpotlightSearchItem> {
    // Only disk traversal is debounced; indexed providers can answer immediately.
    tokio::time::sleep(Duration::from_millis(LOCAL_WALK_DEFER_DELAY_MS)).await;
    if params.cancel_flag.load(Ordering::Acquire) {
        return Vec::new();
    }
    let local_req = LocalWalkRequest {
        query: params.raw_query.clone(),
        roots: Vec::new(),
        hidden_roots: hidden_roots.to_vec(),
        limit: params.cap.saturating_mul(2).max(20),
        budget_ms: 1500,
    };
    let walk_cancel = Arc::clone(&params.cancel_flag);
    let cache = Arc::clone(cache);
    tokio::task::spawn_blocking(move || execute_cached_walk(&local_req, &walk_cancel, &cache))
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

fn parse_engine_dto(prefs_json: &str, load_files: bool) -> Result<EngineConfigDto, VnCoreError> {
    let mut dto: EngineConfigDto = if prefs_json.trim().is_empty() {
        EngineConfigDto::default()
    } else {
        serde_json::from_str(prefs_json)
            .map_err(|_| VnCoreError::InvalidArg("malformed engine config JSON"))?
    };
    if load_files && dto.load_persisted_state != Some(false) {
        if dto.preferences.is_none() {
            dto.preferences = read_config_file(dto.prefs_path.as_deref())?;
        }
        if dto.usage.is_none() {
            dto.usage = read_config_file(dto.usage_path.as_deref())?;
        }
    }
    Ok(dto)
}

fn build_initial_state(prefs_json: &str, load_files: bool) -> Result<EngineState, VnCoreError> {
    state_from_config(parse_engine_dto(prefs_json, load_files)?)
}

fn state_from_config(dto: EngineConfigDto) -> Result<EngineState, VnCoreError> {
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
    let i18n = LocaleService::new(&[]);
    if let Some(lang) = &dto.language {
        i18n.set_language(lang);
    }
    Ok(EngineState {
        prefs,
        usage,
        locale: LocaleNumberFormat {
            decimal_separator: dto.decimal_separator.unwrap_or_else(|| ".".to_owned()),
            negative_sign: dto.negative_sign.unwrap_or_else(|| "-".to_owned()),
        },
        i18n,
        prefs_path: dto.prefs_path.map(PathBuf::from),
        usage_path: dto.usage_path.map(PathBuf::from),
        hidden_roots: merge_hidden_roots(dto.hidden_roots),
        start_menu_root,
        common_start_menu_root,
        system_targets: resolve_system_targets(),
    })
}

fn read_config_file(path: Option<&str>) -> Result<Option<serde_json::Value>, VnCoreError> {
    use std::io::Read as _;
    const MAX_CONFIG_BYTES: u64 = 16 * 1024 * 1024;
    let Some(path) = path else { return Ok(None) };
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(VnCoreError::Failure(format!("open Spotlight state: {err}"))),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| VnCoreError::Failure(format!("read Spotlight state: {e}")))?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(VnCoreError::LimitExceeded(
            "Spotlight state exceeds size limit",
        ));
    }
    serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
        .map(Some)
        .map_err(|_| VnCoreError::InvalidArg("malformed Spotlight state file"))
}

fn merge_hidden_roots(extra_roots: Vec<String>) -> Vec<String> {
    let mut hidden_roots = default_hidden_roots();
    for extra in extra_roots {
        if !extra.trim().is_empty() && !hidden_roots.iter().any(|h| h.eq_ignore_ascii_case(&extra))
        {
            hidden_roots.push(extra);
        }
    }
    hidden_roots.shrink_to_fit();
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

fn score_system_commands(
    norm_query: &str,
    targets: &[String],
    i18n: &LocaleService,
) -> Vec<SpotlightSearchItem> {
    let mut out = Vec::new();
    let mut key_buf = String::with_capacity(48);
    for (entry, target) in SYSTEM_CATALOG_ENTRIES.iter().zip(targets.iter()) {
        let file_name = get_file_name(target);
        key_buf.clear();
        key_buf.push_str("spotlight.system.");
        key_buf.push_str(entry.key);
        let matched = i18n.get_with(&key_buf, |localized| {
            let title = if should_use_fallback(localized, &key_buf) {
                entry.fallback_title()
            } else {
                localized
            };
            let score = score_system_command_entry(entry.keywords, title, file_name, norm_query);
            (score > 0.0).then(|| (score, title.to_owned()))
        });
        if let Some((score, title)) = matched {
            let mut item = SpotlightSearchItem::new(
                format!("sys:{}", entry.key),
                entry.kind,
                title,
                target.clone(),
            )
            .with_subtitle("spotlight.system.tools");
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
    let Some(prepared) = PreparedSpotlightQuery::new(query) else {
        return;
    };
    let explicit = is_explicit_path(query);
    let mut seen = HashSet::new();
    for row in rows {
        let kind = classify_everything_item_kind(row.is_folder, get_extension(&row.name));
        let score = if explicit {
            0.0
        } else {
            prepared.score_file_name(&row.name, kind)
        };
        if !explicit && score <= 0.0 {
            continue;
        }
        let target = everything_row_target(&row);
        if !seen.insert(target.to_lowercase()) || is_unc_path(&target) {
            continue;
        }
        if !is_visible_file_target(&target, query, row.is_folder, hidden_roots) {
            continue;
        }
        let mut item = SpotlightSearchItem::new(format!("file:{target}"), kind, &row.name, &target)
            .with_subtitle(&row.parent);
        item.score = if explicit {
            score_explicit_everything_item(&prepared, &item, row.name.len())
        } else {
            score
        };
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
    let Some(prepared) = PreparedSpotlightQuery::new(query) else {
        return;
    };
    let explicit = is_explicit_path(query);
    for row in rows {
        let target = normalize_wsearch_result_path(&row.path);
        if target.is_empty() || is_unc_path(&target) {
            continue;
        }
        let kind = classify_everything_item_kind(row.is_folder, get_extension(&target));
        let score = if explicit {
            0.0
        } else {
            prepared.score_file_name(get_file_name(&target), kind)
        };
        if !explicit && score <= 0.0 {
            continue;
        }
        if !is_visible_file_target(&target, query, row.is_folder, hidden_roots) {
            continue;
        }
        let mut item = SpotlightSearchItem::new(format!("file:{target}"), kind, &row.name, &target)
            .with_subtitle(&target);
        item.score = if explicit {
            prepared.score_item_with_presentation(&item)
        } else {
            score
        };
        if item.score > 0.0 {
            out.push(item);
        }
    }
}

fn everything_row_target(row: &vnotch_core::spotlight::EverythingReplyRow) -> String {
    if row.parent.is_empty() {
        row.name.clone()
    } else {
        format!("{}\\{}", row.parent.trim_end_matches(['\\', '/']), row.name)
    }
}

fn is_visible_file_target(
    target: &str,
    query: &str,
    is_folder: bool,
    hidden_roots: &[String],
) -> bool {
    let under_hidden = vnotch_core::spotlight::is_under_any_hidden_root(target, hidden_roots);
    should_include(
        target,
        query,
        VisibilityFlags {
            is_folder,
            is_under_hidden_root: under_hidden,
        },
    )
}

fn score_explicit_everything_item(
    prepared: &PreparedSpotlightQuery,
    item: &SpotlightSearchItem,
    name_len: usize,
) -> f64 {
    // Visibility already checked the path prefix, even when the name does not match.
    compute_everything_final_score(
        prepared.score_item_with_presentation(item),
        i32::try_from(name_len).unwrap_or(i32::MAX),
    )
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::future::ready;

    use tokio::sync::oneshot;

    use super::*;

    #[test]
    fn unreadable_spotlight_state_cannot_become_an_empty_writable_profile() {
        let path = std::env::temp_dir().join(format!("vn-config-{}.json", std::process::id()));
        std::fs::write(&path, b"{").unwrap();
        for field in ["prefsPath", "usagePath"] {
            let config = serde_json::json!({(field): path});
            assert!(parse_engine_dto(&config.to_string(), true).is_err());
        }
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
        std::fs::remove_file(&path).unwrap();
        assert!(read_config_file(path.to_str()).unwrap().is_none());
    }

    fn file_item(name: &str) -> SpotlightSearchItem {
        let mut item = SpotlightSearchItem::new(
            name,
            SpotlightResultKind::File,
            name,
            format!(r"C:\Docs\{name}.txt"),
        );
        item.score = 500.0;
        item
    }

    #[cfg(not(miri))]
    #[test]
    fn immediate_search_finds_control_panel_applets_without_a_file_index() {
        let queue = Arc::new(EventQueue::new(16, 0, 0));
        let engine = SpotlightSearchEngine::new(queue, "{}").unwrap();
        let target = PathBuf::from(std::env::var("SystemRoot").unwrap())
            .join("System32")
            .join("ncpa.cpl");
        assert!(target.is_file());
        let target = target.to_string_lossy();
        for query in ["ncpa.cpl", "NCPA.CPL", " \"ncpa.cpl\" "] {
            let results = engine.run_immediate_providers(query, &normalize(query, None), 10);
            assert!(results.iter().any(|item| {
                item.kind == SpotlightResultKind::Application
                    && item.target.eq_ignore_ascii_case(&target)
                    && item.score > 0.0
            }));
        }
    }

    #[test]
    fn indexed_file_results_do_not_match_only_a_parent_folder_or_score_floor() {
        let mut results = Vec::new();
        collect_everything_items(
            vec![vnotch_core::spotlight::EverythingReplyRow {
                name: "notes.txt".to_owned(),
                parent: r"C:\Docs".to_owned(),
                is_folder: false,
            }],
            "unrelated",
            &[],
            &mut results,
        );
        assert_eq!(results, Vec::<SpotlightSearchItem>::new());
        collect_wsearch_items(
            vec![super::super::wsearch_oledb::WSearchRawRow {
                name: "readme.md".to_owned(),
                path: r"C:\Budget\readme.md".to_owned(),
                is_folder: false,
            }],
            "budget",
            &[],
            &mut results,
        );
        assert_eq!(results, Vec::<SpotlightSearchItem>::new());
    }

    #[test]
    fn explicit_paths_remain_searchable_even_under_hidden_roots() {
        let target = r"C:\Docs\notes.txt";
        let hidden_roots = vec![r"C:\Docs".to_owned()];
        let mut results = Vec::new();
        collect_everything_items(
            vec![vnotch_core::spotlight::EverythingReplyRow {
                name: "notes.txt".to_owned(),
                parent: r"C:\Docs".to_owned(),
                is_folder: false,
            }],
            target,
            &hidden_roots,
            &mut results,
        );
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].target, target);
        assert!(results[0].score > 0.0);
    }

    #[cfg(not(miri))]
    #[test]
    fn stale_generation_cannot_cancel_the_current_search() {
        let queue = Arc::new(EventQueue::new(16, 0, 0));
        let engine = Arc::new(SpotlightSearchEngine::new(queue, "{}").unwrap());
        let first = engine.submit_query("1+1", 10).unwrap();
        let second = engine.submit_query("2+2", 10).unwrap();
        let flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = watch::channel(false);
        *engine.active_cancel.lock() = Some(Arc::clone(&flag));
        *engine.active_watch.lock() = Some(tx);

        engine.cancel_query_generation(first);
        assert!(!flag.load(Ordering::Acquire));
        assert!(!*rx.borrow());
        engine.cancel_query_generation(second);
        assert!(flag.load(Ordering::Acquire));
        assert!(*rx.borrow());
    }

    #[cfg(not(miri))]
    #[tokio::test]
    async fn a_fresh_cached_query_finishes_with_cached_results() {
        let queue = Arc::new(EventQueue::new(16, 0, 0));
        let engine = SpotlightSearchEngine::new(Arc::clone(&queue), "{}").unwrap();
        let query = "vnotch-cache-regression-9a7f";
        let cached = file_item("cached-only-result");
        let hidden_roots = engine.state.read().hidden_roots.clone();
        engine.file_cache.lock().insert(
            (query, 10, &hidden_roots),
            (vec![cached.clone()], false),
            Instant::now(),
        );
        let (_watch_tx, watch_rx) = watch::channel(false);
        engine
            .execute_deferred_phase(DeferredParams {
                generation: 0,
                raw_query: query.to_owned(),
                norm_query: normalize(query, None),
                cap: 10,
                immediate: Vec::new(),
                cancel_flag: Arc::new(AtomicBool::new(false)),
                watch_rx,
            })
            .await;
        let mut events = Vec::new();
        let _ = queue.drain_into(&mut events, 16);
        assert!(events.iter().any(|event| matches!(event,
            SpotlightEvent::SpotlightUpdate { is_final: true, items, .. }
                if items.iter().any(|item| item.id == cached.id)
        )));
    }

    #[test]
    fn file_cache_expires_and_respects_query_limit_and_hidden_roots() {
        let now = Instant::now();
        let mut cache = FileQueryCache::default();
        let items = vec![file_item("report")];
        cache.insert(("report", 10, &[]), (items.clone(), false), now);

        assert_eq!(
            cache.get(("report", 10, &[]), now),
            Some((items.clone(), false))
        );
        assert_eq!(cache.get((" REPORT ", 10, &[]), now), Some((items, false)));
        assert!(cache.get(("reports", 10, &[]), now).is_none());
        assert!(cache.get(("report", 20, &[]), now).is_none());
        assert!(
            cache
                .get(("report", 10, &[r"C:\Docs".to_owned()]), now)
                .is_none()
        );
        assert!(
            cache
                .get(("report", 10, &[]), now + FILE_QUERY_CACHE_TTL)
                .is_none()
        );
    }

    #[test]
    fn file_cache_replaces_results_and_bounds_queries_and_items() {
        let now = Instant::now();
        let mut cache = FileQueryCache::default();
        for i in 0..=FILE_QUERY_CACHE_CAP {
            cache.insert(
                (&format!("query{i}"), 10, &[]),
                (vec![file_item("old")], false),
                now,
            );
        }
        assert_eq!(cache.entries.len(), FILE_QUERY_CACHE_CAP);
        assert!(cache.get(("query0", 10, &[]), now).is_none());

        let latest = format!("query{FILE_QUERY_CACHE_CAP}");
        let mut best = file_item("best");
        best.score = 1000.0;
        let mut items: Vec<_> = (0..=FILE_QUERY_CACHE_ITEM_CAP)
            .map(|i| file_item(&format!("report{i}")))
            .collect();
        items.push(best.clone());
        cache.insert((&latest, 10, &[]), (items, false), now);
        let (cached, partial) = cache.get((&latest, 10, &[]), now).unwrap();
        assert!(!partial);
        assert_eq!(cache.entries.len(), FILE_QUERY_CACHE_CAP);
        assert_eq!(cached.len(), FILE_QUERY_CACHE_ITEM_CAP);
        assert_eq!(cached[0], best);
        assert!(cached.iter().all(|item| item.id != "old"));
    }

    #[tokio::test]
    async fn either_indexed_provider_publishes_before_the_slower_provider_finishes() {
        for everything_first in [true, false] {
            let (tx, rx) = oneshot::channel();
            let mut tx = Some(tx);
            let walk_started = Cell::new(false);
            let fast = ready(Ok(vec![file_item("fast")]));
            let slow = async { rx.await.unwrap() };
            let walk = async {
                walk_started.set(true);
                Vec::new()
            };
            let publish = |items: &[SpotlightSearchItem]| {
                assert_eq!(items, &[file_item("fast")]);
                assert!(tx.take().unwrap().send(Ok(vec![file_item("slow")])).is_ok());
            };
            let (combined, partial) = if everything_first {
                collect_file_provider_results(fast, slow, walk, publish).await
            } else {
                collect_file_provider_results(slow, fast, walk, publish).await
            };
            assert_eq!(combined, vec![file_item("fast"), file_item("slow")]);
            assert!(!partial);
            assert!(!walk_started.get());
        }
    }

    #[tokio::test]
    async fn windows_search_publishes_before_a_slow_local_fallback() {
        let (tx, rx) = oneshot::channel();
        let mut tx = Some(tx);
        let (combined, partial) = collect_file_provider_results(
            ready(Err(VnCoreError::TimedOut("everything unavailable"))),
            ready(Ok(vec![file_item("indexed")])),
            async { rx.await.unwrap() },
            |items| {
                assert_eq!(items, &[file_item("indexed")]);
                assert!(tx.take().unwrap().send(vec![file_item("local")]).is_ok());
            },
        )
        .await;
        assert_eq!(combined, vec![file_item("indexed"), file_item("local")]);
        assert!(partial);
    }

    #[tokio::test]
    async fn local_fallback_publishes_before_a_slow_windows_search() {
        let (tx, rx) = oneshot::channel();
        let mut tx = Some(tx);
        let (combined, partial) = collect_file_provider_results(
            ready(Err(VnCoreError::TimedOut("everything unavailable"))),
            async { rx.await.unwrap() },
            ready(vec![file_item("local")]),
            |items| {
                assert_eq!(items, &[file_item("local")]);
                assert!(
                    tx.take()
                        .unwrap()
                        .send(Ok(vec![file_item("indexed")]))
                        .is_ok()
                );
            },
        )
        .await;
        assert_eq!(combined, vec![file_item("local"), file_item("indexed")]);
        assert!(partial);
    }

    #[tokio::test]
    async fn successful_empty_everything_does_not_start_a_disk_walk() {
        let walk_started = Cell::new(false);
        let (combined, partial) = collect_file_provider_results(
            ready(Ok(Vec::new())),
            ready(Ok(Vec::new())),
            async {
                walk_started.set(true);
                Vec::new()
            },
            |_| {},
        )
        .await;
        assert_eq!(combined, Vec::<SpotlightSearchItem>::new());
        assert!(!partial);
        assert!(!walk_started.get());
    }

    #[test]
    fn system_commands_resolve_localized_titles_and_match_localized_queries() {
        let targets = resolve_system_targets();
        let i18n = LocaleService::new(&[]);
        i18n.set_language("vi");
        let items = score_system_commands(&normalize("khởi động lại", None), &targets, &i18n);
        let restart = items.iter().find(|item| item.id == "sys:restart").unwrap();
        assert!(!restart.title.starts_with("spotlight.system."));
        assert_eq!(restart.title, i18n.get("spotlight.system.restart"));
    }
}
