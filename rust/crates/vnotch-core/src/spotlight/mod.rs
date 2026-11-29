//! Safe Spotlight search, calculator, ranking, AI protocol, and encrypted chat storage (`M09`).

pub mod ai;
pub mod calculator;
pub mod catalog;
pub mod chat;
pub mod dir_cache;
pub mod everything;
pub mod launcher;
pub mod layout;
pub mod prefs_usage;
pub mod presentation;
pub mod ranker;
pub mod visibility;
pub mod wsearch;

pub use ai::{
    AiHttpRequestSpec, AiProvider, AiRequestParams, AiUsageSnapshot, FastDeltaOutcome,
    MAX_EMITTED_DELTA_CHARS, MAX_STREAM_RESPONSE_CHARS, SseDataLine, SseDecodedEvent,
    SseStreamDecoder, build_ai_request_spec, extract_json_delta_fast, extract_response_text,
    format_deepseek_balance, format_model_name, parse_sse_data_line, parse_stream_error_value,
    resolve_provider_error, resolve_stream_error, validate_api_key,
};
pub use calculator::{
    CalculatorResult, LocaleNumberFormat, format_calc_value, try_evaluate_calculator,
    try_evaluate_canonical,
};
pub use catalog::{
    CatalogTargetTemplate, LAUNCHABLE_SYSTEM_EXTENSIONS, SYSTEM_CATALOG_ENTRIES,
    SpotlightResultKind, SystemCatalogEntry, extract_fallback_len, find_system_entry_by_target,
    is_known_system_target, is_launchable_system_ext, is_launchable_system_file,
    requires_system_confirmation, score_normalized_command_term, score_system_command_entry,
    score_system_file, should_use_fallback,
};
pub use chat::{
    CHAT_CHUNK_SIZE, ChatPage, ChatRecoveryIssue, ChatSaveQueue, ChatSummary, EncryptedChatStore,
    MAX_CHAT_SAVE_QUEUE, MAX_CONTEXT_CHARS, MAX_CONTEXT_MESSAGES, SpotlightAiMessage,
    SpotlightSavedChat, parse_iso8601_utc_to_dotnet_ticks, parse_legacy_spotlight_chats_payload,
    prune_chat_request_context, sha256_upper_hex, spotlight_saved_chat_title, validate_guid_n,
};
pub use dir_cache::{
    CachedDirectoryEntry, DIR_CHANGE_RECONCILE_MS, DirChangeProbe, DirectoryCache,
    DirectoryCacheTicket, LOCAL_WALK_ENTRIES_PER_TURN, LOCAL_WALK_MAX_RESULTS, MAX_DIR_CACHE_BYTES,
    MAX_DIR_CACHE_SLOTS, MAX_SINGLE_DIR_BYTES, NoopDirChangeProbe, ScanDirContext,
    classify_local_entry_kind, estimate_entries_bytes, scan_cached_entries,
};
pub use everything::{
    EVERYTHING_IPC_MATCHPATH, EVERYTHING_ITEM_BYTES, EVERYTHING_ITEM_FOLDER_FLAG,
    EVERYTHING_LIST_HEADER_BYTES, EVERYTHING_LIST_NUM_ITEMS_OFFSET, EVERYTHING_MAX_PARSED_ITEMS,
    EVERYTHING_QUERY_HEADER_BYTES, EverythingIpcQueryHeader, EverythingReplyItemOffsets,
    EverythingReplyRow, classify_everything_item_kind, compute_everything_final_score,
    compute_everything_search_params, extract_reply_item_offsets, pack_everything_ipc_query_u16,
    pack_everything_ipc_query_vec, parse_everything_reply_bytes, read_reply_item_count,
};
pub use launcher::{
    ShellTargetFlags, ShellTargetMode, SystemActionKind, classify_shell_target,
    classify_system_action, is_apps_folder_target, is_target_string_safe, resolve_shell_target,
};
pub use layout::{
    DEFAULT_MEASURE_WIDTH, LayoutMargins, calculate_entrance_size, resolve_measure_width,
};
pub use prefs_usage::{
    AppPreference, HistoryFilterContext, MAX_ALIAS_LEN, MAX_PINNED_APPS, MAX_REMEMBERED_QUERIES,
    MAX_USAGE_ENTRIES, SpotlightPreferencesModel, SpotlightPreferencesState, SpotlightUsageModel,
    UsageEntry, compute_preference_score, compute_usage_boost, has_valid_folder_syntax,
    is_allowed_app_history_target, is_path_under_folder, normalize_excluded_folder,
};
pub use presentation::{
    PresentationFlags, PresentationInput, SpotlightPresentation, resolve_presentation,
};
pub use ranker::{
    AppRankMatch, AppSearchIndex, MAX_SEARCH_QUERY_LEN, MAX_SEARCH_RESULTS, PreparedRankKeys,
    RankerInput, SearchSortKey, SpotlightSearchItem, compare_search_keys, compare_search_keys_with,
    executable_bonus, is_executable_extension, merge_provider_batches,
    merge_provider_batches_with_cmp, prepare_rank_keys, score_item_with_presentation,
    score_prepared_keys, score_search_item, try_normalize_search_input,
};
pub use visibility::{
    HIDDEN_DIRECTORIES, HIDDEN_EXTENSIONS, VisibilityFlags, build_everything_query,
    build_windows_scope, get_extension, get_file_name, get_stem, is_explicit_path,
    is_file_name_query, is_path_fully_qualified, is_unc_path, is_under_any_hidden_root,
    should_include, should_search, trim_quotes,
};
pub use wsearch::{
    WSearchSqlRequest, build_wsearch_query_sql, escape_like_pattern, normalize_wsearch_result_path,
    sanitize_scope_clause, sanitize_wsearch_query,
};

/// Completeness status reported by file search providers (`SearchCompleteness`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SearchCompleteness {
    /// Provider finished exhaustively within budget.
    Complete = 0,
    /// Provider hit time budget or returned partial results.
    Partial = 1,
    /// Provider daemon/service was unavailable or timed out.
    Unavailable = 2,
}

#[cfg(test)]
pub(super) fn miri_safe_proptest_config() -> proptest::test_runner::Config {
    #[cfg(miri)]
    {
        proptest::test_runner::Config {
            cases: 4,
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        }
    }
    #[cfg(not(miri))]
    {
        proptest::test_runner::Config::default()
    }
}

#[cfg(test)]
pub(super) fn arb_unicode_string(
    max_len: usize,
) -> impl proptest::strategy::Strategy<Value = String> {
    use proptest::prelude::*;
    #[cfg(miri)]
    let cap = max_len.min(16);
    #[cfg(not(miri))]
    let cap = max_len;
    proptest::collection::vec(any::<char>(), 0..=cap).prop_map(|cs| cs.into_iter().collect())
}

/// Role of a file search provider in Spotlight orchestration (`FileSearchRole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSearchRole {
    /// Non-file provider (calculator, apps, system commands).
    None,
    /// Authoritative fast index (Everything); if `Complete`, skips `Fallback`.
    AuthoritativeIndex,
    /// Supplemental OS index (Windows Search).
    Supplemental,
    /// Disk walk fallback (`LocalFileSearchProvider`).
    Fallback,
}
