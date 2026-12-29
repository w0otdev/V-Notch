//! Stateful clipboard history store: persistence, dedup, retention, personal vault moves, labels & search.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aes_gcm::{Aes256Gcm, KeyInit};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

use crate::error::VnCoreError;
use crate::seam::{Clock, FileReparseInspector, FileReplacer, SecretProtector};
use crate::security::paths::{SafeDeleteMode, safe_delete_path};

use super::archive::{
    HashingWriter, ScannedEntry, extract_archive_directory_with_reparse,
    metadata_modified_unix_secs, pack_directory_entries,
};
use super::blob::{
    PUBLIC_BLOB_MAGIC, PublicBlobReader, copy_file_to_public_blob, copy_public_blob_to_plain_file,
    load_or_create_public_blob_key, read_public_blob_to_vec, write_public_blob_bytes,
    write_public_blob_with,
};
use super::classifier::{
    classify_group_names, detect_kind, is_image_path, is_screenshot_file_name,
    is_screenshot_source_app, try_extract_hex_color,
};
use super::index::{
    CategoryFilter, ClipboardIndex, PruneCandidate, SearchEvalInput, SearchMatchOutcome,
    SearchTextCache, SensitiveExpiryAction, SensitiveExpiryInput, evaluate_entry_search,
    evaluate_sensitive_expiry, matches_entry_category, parse_category_filter, plan_prune,
    tokenize_query,
};
use super::model::{
    ClipboardCapture, ClipboardContent, ClipboardEntry, ClipboardFile, ClipboardImportResult,
    ClipboardKind, ClipboardLabel, ClipboardPolicy, ClipboardSearchCard, ClipboardSearchPage,
    ClipboardUnlockResult, EntryId, UtcTicks, prefix_utf16_chars,
};
use super::presentation::compute_card_presentation;
use super::preview::{create_attachment_preview_png, hash_encoded_image_sha256};
use super::record_log::{RecordLog, RecordReadStatus};
use super::sensitive::{DETECTOR_VERSION, analyze, create_layout_mask, is_sensitive_file_name};
use super::ssrf::{is_cloud_placeholder_tag, is_local_import_path};
use super::tray_ui::{extract_executable_stem, is_system_clipboard_host};
use super::vault::{ClipboardVault, PreparedUnlock, UnlockSnapshot, atomic_write_bytes};

const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SECOND;
const SCREENSHOT_DEDUP_TICKS: i64 = 2 * TICKS_PER_SECOND;
const MAX_BACKFILL_BYTES: usize = 2 * 1024 * 1024;
const MAX_BACKFILL_ITEMS: usize = 2048;

#[derive(Default)]
struct SearchBackfill {
    entries: Vec<(EntryId, String)>,
    bytes: usize,
}

impl SearchBackfill {
    fn push(&mut self, id: EntryId, text: String) {
        if self.entries.len() < MAX_BACKFILL_ITEMS
            && text.capacity() <= MAX_BACKFILL_BYTES - self.bytes
        {
            self.bytes += text.capacity();
            self.entries.push((id, text));
        }
    }
}

const DEFAULT_PREVIEW_CACHE_ITEMS: usize = 24;
const DEFAULT_PREVIEW_CACHE_BYTES: usize = 4 * 1024 * 1024;
const FILE_ATTR_REPARSE_POINT: u32 = 0x400;
const DEHYDRATED_ATTR_MASK: u32 = 0x0044_1000;
const MAX_SCREENSHOT_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Dependencies injected into [`ClipboardStore`].
#[derive(Clone)]
pub struct ClipboardStoreDeps {
    /// Clock seam.
    pub clock: Arc<dyn Clock>,
    /// DPAPI / secret protector seam.
    pub protector: Arc<dyn SecretProtector>,
    /// Optional atomic file-replacer seam (`ReplaceFileW`).
    pub replacer: Option<Arc<dyn FileReplacer>>,
    /// Optional reparse-point inspector seam (`FindFirstFileW`).
    pub reparse: Option<Arc<dyn FileReparseInspector>>,
}

/// Paginated search request evaluated against [`ClipboardStore`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchPageRequest {
    /// Category or custom label ID (`"All"`, `"Pin"`, `"Archive"`, `"Personal"`, `"Text"`, ...).
    pub category: String,
    /// Whitespace-separated search query.
    pub query: String,
    /// Starting result offset.
    pub offset: i32,
    /// Maximum cards to return in this page (`0` = default 120).
    pub limit: i32,
    /// Current UTC ticks for age-bucket computation.
    pub now_ticks: i64,
    /// Whether `"All"` includes archived entries (typically false).
    pub include_archived: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApprovalMode {
    Pending,
    Approved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PruneMode {
    Immediate,
    Deferred { imported_bytes: i64 },
}

/// Batch mutation payload applied under one writer lock, committing each entry independently (`op == 10`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BatchEntryUpdate {
    /// Target entry IDs.
    pub ids: Vec<EntryId>,
    /// Optional pin state override.
    pub pinned: Option<bool>,
    /// Optional archive state override.
    pub archived: Option<bool>,
    /// Optional full group replacement list.
    pub replace_groups: Option<Vec<String>>,
    /// Optional single group/label ID to add.
    pub add_group: Option<String>,
    /// When `true`, demotes matching Personal entries to public storage atomically with updates.
    #[serde(default)]
    pub demote_personal: bool,
}

struct SearchContext<'a> {
    category: &'a str,
    filter: CategoryFilter,
    personal: bool,
    tokens: &'a [&'a str],
}

struct ValidatedSingle<'a> {
    capture: &'a ClipboardCapture,
    paths: &'a [&'a str],
    byte_size: i64,
    to_personal: bool,
    prune_mode: PruneMode,
}

struct PendingEntry<'a> {
    id: EntryId,
    capture: &'a ClipboardCapture,
    kind: ClipboardKind,
    paths: &'a [&'a str],
    byte_size: i64,
    fingerprint: &'a str,
    to_personal: bool,
    now_ticks: i64,
    prune_mode: PruneMode,
}

struct DedupQuery<'a> {
    capture: &'a ClipboardCapture,
    kind: ClipboardKind,
    fingerprint: &'a str,
    paths: &'a [&'a str],
    to_personal: bool,
    now_ticks: i64,
}

struct AttachTarget<'a> {
    entry_dir: &'a Path,
    idx: usize,
    src: &'a Path,
    to_personal: bool,
}

struct MoveDirPair<'a> {
    src_dir: &'a Path,
    dst_dir: &'a Path,
    to_personal: bool,
}

struct WalkCtx<'a> {
    base: &'a Path,
    exclude_norm: Option<String>,
    max_entries: usize,
    reparse: Option<&'a dyn FileReparseInspector>,
}

struct StoredAttachments<'a> {
    files: Vec<ClipboardFile>,
    imported_paths: Vec<&'a str>,
    imported_count: i32,
    failed_count: i32,
    total_bytes: i64,
}

struct PersistedEntryOutcome {
    entry: ClipboardEntry,
    imported_count: i32,
    failed_count: i32,
}

enum WrittenEntryOutcome {
    Persisted(Box<PersistedEntryOutcome>),
    Duplicate(Box<ClipboardImportResult>),
    AllAttachmentsFailed { failed_count: i32 },
}

fn is_safe_attachment_name(name: &str) -> bool {
    let Some((stem, ext)) = name.split_once('.') else {
        return false;
    };
    !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit()) && (ext == "bin" || ext == "zip")
}

/// Metadata for materializing an attachment via [`ClipboardStore::materialize_attachment_to`].
#[derive(Debug, Clone, Copy)]
pub struct AttachmentLookup<'a> {
    /// Entry identifier.
    pub id: EntryId,
    /// Relative stored attachment filename (`0.bin` / `0.zip`).
    pub stored_name: &'a str,
    /// True if stored attachment is a zipped directory.
    pub is_directory: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MovingJournal {
    to_personal: bool,
}

/// Bounded LRU preview image cache (4 MiB / 24 items default).
#[derive(Debug)]
struct PreviewLruCache {
    max_items: usize,
    max_bytes: usize,
    current_bytes: usize,
    entries: HashMap<(EntryId, bool), Vec<u8>>,
    order: VecDeque<(EntryId, bool)>,
}

impl PreviewLruCache {
    fn new(max_items: usize, max_bytes: usize) -> Self {
        Self {
            max_items,
            max_bytes,
            current_bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn peek(&self, id: EntryId, personal: bool) -> Option<&[u8]> {
        self.entries.get(&(id, personal)).map(Vec::as_slice)
    }

    fn insert(&mut self, id: EntryId, personal: bool, mut bytes: Vec<u8>) {
        self.remove(id, personal);
        if bytes.len() > self.max_bytes || self.max_items == 0 {
            if personal {
                bytes.zeroize();
            }
            return;
        }
        self.evict_until(
            self.max_items.saturating_sub(1),
            self.max_bytes - bytes.len(),
        );
        let key = (id, personal);
        self.current_bytes += bytes.len();
        self.order.push_back(key);
        self.entries.insert(key, bytes);
    }

    fn remove(&mut self, id: EntryId, personal: bool) {
        let key = (id, personal);
        if let Some(mut removed) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(removed.len());
            self.order.retain(|&k| k != key);
            if personal {
                removed.zeroize();
            }
        }
    }

    fn clear_personal(&mut self) {
        let keys: Vec<(EntryId, bool)> = self.order.iter().copied().filter(|&(_, p)| p).collect();
        for (id, personal) in keys {
            self.remove(id, personal);
        }
    }

    fn trim(&mut self, max_items: usize, max_bytes: usize) {
        self.max_items = max_items;
        self.max_bytes = max_bytes;
        self.evict_until(max_items, max_bytes);
    }

    fn evict_to(&mut self, keep_items: usize, keep_bytes: usize) {
        self.evict_until(keep_items, keep_bytes);
        if self.entries.len() <= 4 {
            self.entries.shrink_to_fit();
            self.order.shrink_to_fit();
        }
    }

    fn evict_until(&mut self, max_items: usize, max_bytes: usize) {
        while (self.entries.len() > max_items || self.current_bytes > max_bytes)
            && let Some((id, personal)) = self.order.front().copied()
        {
            self.remove(id, personal);
        }
    }
}

impl Drop for PreviewLruCache {
    fn drop(&mut self) {
        for ((_, personal), buf) in &mut self.entries {
            if *personal {
                buf.zeroize();
            }
        }
    }
}

/// Core stateful clipboard history store backed by `VNCLOG1`, `VNPBLOB1`, and `VNC1`.
pub struct ClipboardStore {
    root: PathBuf,
    policy: ClipboardPolicy,
    clock: Arc<dyn Clock>,
    protector: Arc<dyn SecretProtector>,
    reparse: Option<Arc<dyn FileReparseInspector>>,
    record_log: RecordLog,
    vault: ClipboardVault,
    public_blob_cipher: parking_lot::Mutex<Option<Aes256Gcm>>,
    encrypt_history_files: bool,
    index: ClipboardIndex,
    unreadable: Vec<(EntryId, bool)>,
    search_cache: SearchTextCache,
    preview_cache: PreviewLruCache,
    labels: Vec<ClipboardLabel>,
    pending_deleted_labels: Vec<String>,
    category_order: Vec<String>,
}

impl ClipboardStore {
    /// Creates an uninitialized [`ClipboardStore`] rooted at `root`.
    #[must_use]
    pub fn new(root: PathBuf, policy: ClipboardPolicy, deps: ClipboardStoreDeps) -> Self {
        let record_log = RecordLog::new(
            root.clone(),
            Arc::clone(&deps.protector),
            deps.replacer.clone(),
        );
        let vault =
            ClipboardVault::new(&root, Arc::clone(&deps.clock), Arc::clone(&deps.protector));
        Self {
            root,
            policy,
            clock: deps.clock,
            protector: deps.protector,
            reparse: deps.reparse,
            record_log,
            vault,
            public_blob_cipher: parking_lot::Mutex::new(None),
            encrypt_history_files: false,
            index: ClipboardIndex::new(),
            unreadable: Vec::new(),
            search_cache: SearchTextCache::default(),
            preview_cache: PreviewLruCache::new(
                DEFAULT_PREVIEW_CACHE_ITEMS,
                DEFAULT_PREVIEW_CACHE_BYTES,
            ),
            labels: Vec::new(),
            pending_deleted_labels: Vec::new(),
            category_order: Vec::new(),
        }
    }

    /// Returns the store root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns active policy knobs.
    #[must_use]
    pub const fn policy(&self) -> &ClipboardPolicy {
        &self.policy
    }

    /// Updates policy knobs in memory.
    pub fn set_policy(&mut self, policy: ClipboardPolicy) {
        self.policy = policy;
    }

    /// Ensures directories, loads metadata/public index, recovers interrupted moves, and prunes.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on filesystem initialization failure.
    pub fn initialize(&mut self) -> Result<(), VnCoreError> {
        fs::create_dir_all(self.public_dir())
            .map_err(|e| VnCoreError::Failure(format!("create items dir: {e}")))?;
        fs::create_dir_all(self.personal_dir())
            .map_err(|e| VnCoreError::Failure(format!("create personal dir: {e}")))?;
        self.record_log.warm_cipher_if_present();
        self.load_labels_from_disk()?;
        self.load_pending_deleted_labels_from_disk()?;
        self.load_category_order_from_disk()?;
        self.reconcile_interrupted_moves()?;
        self.load_entries_dir(&self.public_dir(), false)?;
        let _ = self.purge_expired()?;
        Ok(())
    }

    /// Protects local metadata and upgrades existing ordinary history in place.
    /// Each replacement is atomic so a later pass can resume after interruption.
    ///
    /// # Errors
    /// Returns an error if a history file cannot be inspected or encrypted.
    pub fn set_history_encryption(&mut self, enabled: bool) -> Result<(), VnCoreError> {
        self.encrypt_history_files = enabled;
        if !enabled {
            return Ok(());
        }
        validate_reparse_entry(&self.root, self.reparse.as_deref())?;
        for name in [
            "labels.json",
            "category-order.json",
            "pending-deleted-labels.json",
        ] {
            let path = self.root.join(name);
            if path.try_exists().map_err(history_io_error)? {
                self.encrypt_legacy_blob(&path)?;
            }
        }
        let items = self.public_dir();
        validate_reparse_entry(&items, self.reparse.as_deref())?;
        for item in fs::read_dir(items).map_err(history_io_error)? {
            let item = item.map_err(history_io_error)?;
            if EntryId::parse_str(&item.file_name().to_string_lossy()).is_none() {
                continue;
            }
            let dir = item.path();
            validate_reparse_entry(&dir, self.reparse.as_deref())?;
            if item.file_type().map_err(history_io_error)?.is_dir() {
                self.encrypt_legacy_entry(&dir)?;
            }
        }
        Ok(())
    }

    fn encrypt_legacy_entry(&mut self, dir: &Path) -> Result<(), VnCoreError> {
        for file in fs::read_dir(dir).map_err(history_io_error)? {
            let file = file.map_err(history_io_error)?;
            let path = file.path();
            match file.file_name().to_str() {
                Some("entry.json" | "content.json") => {
                    validate_reparse_entry(&path, self.reparse.as_deref())?;
                    self.record_log.migrate(&path)?;
                }
                Some(name) if name == "image.png" || is_safe_attachment_name(name) => {
                    self.encrypt_legacy_blob(&path)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn encrypt_legacy_blob(&self, path: &Path) -> Result<(), VnCoreError> {
        validate_reparse_entry(path, self.reparse.as_deref())?;
        if !has_blob_header(path)? {
            let cipher = self.public_blob_cipher(true)?;
            copy_file_to_public_blob(path, path, &cipher)?;
        }
        Ok(())
    }

    /// Returns `true` if the personal vault is currently unlocked.
    #[must_use]
    pub fn is_vault_unlocked(&self) -> bool {
        self.vault.is_unlocked()
    }

    /// Captures vault config and rate-limit state so PBKDF2 can run outside store locks.
    #[must_use]
    pub fn snapshot_unlock_inputs(&self) -> UnlockSnapshot {
        self.vault.snapshot_unlock_inputs()
    }

    /// Commits a pre-derived unlock outcome under the store write lock and loads personal items.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if personal entry loading fails after unlock.
    pub fn commit_prepared_unlock(
        &mut self,
        prepared: PreparedUnlock,
    ) -> Result<ClipboardUnlockResult, VnCoreError> {
        let res = self.vault.commit_prepared_unlock(prepared);
        if res.succeeded() {
            self.load_unlocked_entries()?;
        }
        Ok(res)
    }

    /// Unlocks (or initializes when `create_if_missing == true`) the personal vault and indexes entries.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if loading personal entries fails after unlock.
    pub fn unlock_personal(
        &mut self,
        pin: &str,
        create_if_missing: bool,
    ) -> Result<ClipboardUnlockResult, VnCoreError> {
        let res = self.vault.unlock(pin, create_if_missing);
        if res.succeeded() {
            self.load_unlocked_entries()?;
        }
        Ok(res)
    }

    fn load_unlocked_entries(&mut self) -> Result<(), VnCoreError> {
        let result = self
            .load_entries_dir(&self.personal_dir(), true)
            .and_then(|()| self.reconcile_pending_deleted_labels());
        if result.is_err() {
            self.lock_personal();
        }
        result
    }

    /// Locks the personal vault and scrubs personal entries and preview bytes from memory.
    pub fn lock_personal(&mut self) {
        self.unreadable.retain(|&(_, personal)| !personal);
        let removed_ids = self.index.clear_personal();
        for id in removed_ids {
            self.search_cache.remove(id);
        }
        self.preview_cache.clear_personal();
        self.vault.lock();
    }

    /// Locks and deletes all personal vault data on disk (`personal/`).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if deleting or recreating the personal directory fails.
    pub fn reset_personal(&mut self) -> Result<(), VnCoreError> {
        self.lock_personal();
        self.vault.reset()?;
        self.pending_deleted_labels.clear();
        self.save_pending_deleted_labels_to_disk()?;
        let personal = self.personal_dir();
        if personal.exists() {
            if let Some(inspector) = self.reparse.as_deref() {
                safe_delete_path(&personal, SafeDeleteMode::Directory, &[], inspector)?;
            } else {
                fs::remove_dir_all(&personal)
                    .map_err(|e| VnCoreError::Failure(format!("remove personal dir: {e}")))?;
            }
        }
        fs::create_dir_all(&personal)
            .map_err(|e| VnCoreError::Failure(format!("recreate personal dir: {e}")))?;
        Ok(())
    }

    /// Current counts maintained by the clipboard index.
    pub fn category_counts(&self) -> Vec<(String, i32)> {
        self.index.category_counts()
    }

    /// Metadata-only snapshot. Preserve the legacy per-category limits and
    /// prefer active entries on timestamp ties, as the managed stable sort did.
    pub fn snapshot_entries(&self, personal: bool) -> Vec<&ClipboardEntry> {
        const LIMIT: usize = 100_000;
        if personal {
            if !self.is_vault_unlocked() {
                return Vec::new();
            }
            return self
                .index
                .iter_ordered()
                .filter(|e| e.is_personal)
                .take(LIMIT)
                .collect();
        }
        let public = || self.index.iter_ordered().filter(|e| !e.is_personal);
        let mut active = public().filter(|e| !e.is_archived).take(LIMIT).peekable();
        let mut archived = public().filter(|e| e.is_archived).take(LIMIT).peekable();
        std::iter::from_fn(|| match (active.peek(), archived.peek()) {
            (Some(a), Some(b)) if a.copied_utc < b.copied_utc => archived.next(),
            (Some(_), _) => active.next(),
            _ => archived.next(),
        })
        .collect()
    }

    /// IDs presented in an empty-tray confirmation, in public history order.
    pub fn empty_tray_ids(&self, active_limit: usize) -> Vec<EntryId> {
        self.index
            .iter_ordered()
            .filter(|e| !e.is_personal && !e.is_archived)
            .take(active_limit)
            .filter(|e| !e.is_pinned)
            .map(|e| e.id)
            .collect()
    }

    /// Rechecks protection while the writer owns the store.
    pub fn can_empty_tray_entry(&self, id: EntryId) -> bool {
        self.index
            .get(id)
            .is_some_and(|e| !e.is_personal && !e.is_archived && !e.is_pinned)
    }

    /// Executes a filtered, tokenized, paginated search and returns precomputed presentation cards.
    pub fn search_page(&mut self, req: &SearchPageRequest) -> ClipboardSearchPage {
        let Ok((page, backfill)) = self.search_page_cancellable(req, || false) else {
            return ClipboardSearchPage::default();
        };
        self.absorb_search_cache_backfill(backfill);
        page
    }

    /// Inserts disk-loaded search text misses into the bounded `SearchTextCache`.
    pub fn absorb_search_cache_backfill(&mut self, backfill: Vec<(EntryId, String)>) {
        let unlocked = self.is_vault_unlocked();
        for (id, text) in backfill {
            if self
                .index
                .get(id)
                .is_some_and(|e| !e.is_sensitive && (!e.is_personal || unlocked))
            {
                self.search_cache.set(id, &text);
            }
        }
    }

    /// Executes search under a shared `&self` borrow with per-batch cancellation checks.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Cancelled`] if `should_cancel` returns `true`.
    pub fn search_page_cancellable<F>(
        &self,
        req: &SearchPageRequest,
        mut should_cancel: F,
    ) -> Result<(ClipboardSearchPage, Vec<(EntryId, String)>), VnCoreError>
    where
        F: FnMut() -> bool,
    {
        let filter = parse_category_filter(&req.category);
        let personal = matches!(filter, CategoryFilter::Personal);
        if personal && !self.is_vault_unlocked() {
            let page = ClipboardSearchPage {
                category_counts: self.index.category_counts(),
                ..ClipboardSearchPage::default()
            };
            return Ok((page, Vec::new()));
        }
        let tokens = tokenize_query(&req.query);
        let ctx = SearchContext {
            category: &req.category,
            filter,
            personal,
            tokens: &tokens,
        };
        let mut backfill = SearchBackfill::default();
        let (cards, has_more, next_offset) =
            self.collect_search_cards_shared(req, &ctx, (&mut should_cancel, &mut backfill))?;
        let category_counts = self.index.category_counts();
        Ok((
            ClipboardSearchPage {
                cards,
                has_more,
                next_offset,
                category_counts,
            },
            backfill.entries,
        ))
    }

    fn ordered_category_matches<'a>(
        &'a self,
        req: &'a SearchPageRequest,
        ctx: &'a SearchContext<'_>,
    ) -> impl Iterator<Item = &'a ClipboardEntry> {
        self.index.iter_ordered().filter(|e| {
            e.is_personal == ctx.personal
                && matches_entry_category(e, ctx.filter, &req.category, req.include_archived)
        })
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "offsets fit inside i32"
    )]
    fn collect_search_cards_shared<F>(
        &self,
        req: &SearchPageRequest,
        ctx: &SearchContext<'_>,
        (should_cancel, backfill): (&mut F, &mut SearchBackfill),
    ) -> Result<(Vec<ClipboardSearchCard>, bool, i32), VnCoreError>
    where
        F: FnMut() -> bool,
    {
        const PREEMPT_BATCH: usize = 32;
        let offset = usize::try_from(req.offset.max(0)).unwrap_or(0);
        let limit = usize::try_from(if req.limit <= 0 { 120 } else { req.limit }).unwrap_or(120);
        let (mut cards, mut matched_idx, mut has_more) = (
            Vec::with_capacity(limit.min(self.index.len())),
            0usize,
            false,
        );
        for (idx, entry) in self.ordered_category_matches(req, ctx).enumerate() {
            if idx % PREEMPT_BATCH == 0 && should_cancel() {
                return Err(VnCoreError::Cancelled);
            }
            if !self.entry_matches_tokens_shared(entry, ctx, backfill) {
                continue;
            }
            if matched_idx < offset {
                matched_idx += 1;
                continue;
            }
            if cards.len() >= limit {
                has_more = true;
                break;
            }
            cards.push(ClipboardSearchCard {
                presentation: compute_card_presentation(entry, req.now_ticks),
                entry: entry.clone(),
            });
            matched_idx += 1;
        }
        let next_offset = if has_more {
            (offset + cards.len()) as i32
        } else {
            -1
        };
        Ok((cards, has_more, next_offset))
    }

    fn entry_matches_tokens_shared(
        &self,
        entry: &ClipboardEntry,
        ctx: &SearchContext<'_>,
        backfill: &mut SearchBackfill,
    ) -> bool {
        if ctx.tokens.is_empty() {
            return true;
        }
        let cached = self.search_cache.peek(entry.id);
        let outcome = evaluate_entry_search(&SearchEvalInput {
            entry,
            full_text: cached,
            labels: &self.labels,
            tokens: ctx.tokens,
            category: ctx.category,
            category_filter: ctx.filter,
            personal: ctx.personal,
        });
        match outcome {
            SearchMatchOutcome::Match => true,
            SearchMatchOutcome::NoMatch => false,
            SearchMatchOutcome::NeedsFullText => {
                self.match_disk_text_tokens_shared(entry, ctx, backfill)
            }
        }
    }

    fn match_disk_text_tokens_shared(
        &self,
        entry: &ClipboardEntry,
        ctx: &SearchContext<'_>,
        backfill: &mut SearchBackfill,
    ) -> bool {
        let Ok(content) = self.read_content(entry.id) else {
            return false;
        };
        let matched = matches!(
            evaluate_entry_search(&SearchEvalInput {
                entry,
                full_text: Some(content.text.as_str()),
                labels: &self.labels,
                tokens: ctx.tokens,
                category: ctx.category,
                category_filter: ctx.filter,
                personal: ctx.personal,
            }),
            SearchMatchOutcome::Match
        );
        if !entry.is_sensitive {
            backfill.push(entry.id, content.text);
        }
        matched
    }

    /// Captures and persists a clipboard payload (with dedup, sensitive scan, and approval check).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on unauthorized personal capture, invalid paths, or persistence error.
    pub fn import(
        &mut self,
        capture: &ClipboardCapture,
        approved: bool,
    ) -> Result<ClipboardImportResult, VnCoreError> {
        self.import_with_evictions(capture, approved)
            .map(|(r, _)| r)
    }

    /// Captures and persists a clipboard payload, returning `(result, evicted_entry_ids)`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on unauthorized personal capture, invalid paths, or persistence error.
    pub fn import_with_evictions(
        &mut self,
        capture: &ClipboardCapture,
        approved: bool,
    ) -> Result<(ClipboardImportResult, Vec<EntryId>), VnCoreError> {
        let max_items = usize::try_from(self.policy.max_import_items.max(1)).unwrap_or(512);
        if capture.file_paths.len() > max_items {
            return Err(VnCoreError::LimitExceeded(
                "clipboard import exceeds max item limit",
            ));
        }
        for path in &capture.file_paths {
            if !is_local_import_path(path) {
                return Err(VnCoreError::InvalidArg(
                    "only local paths can be saved in history",
                ));
            }
        }
        let to_personal = capture
            .target_category
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("Personal"));
        if to_personal && !self.is_vault_unlocked() {
            return Err(VnCoreError::Unauthorized("Personal vault is locked"));
        }
        if capture.separate_files && capture.file_paths.len() > 1 {
            return self.import_separated_files(capture, approved);
        }
        let approval = if approved {
            ApprovalMode::Approved
        } else {
            ApprovalMode::Pending
        };
        self.import_single(capture, (approval, to_personal, PruneMode::Immediate))
    }

    // Approval permits a large copy, but cannot make an unpinned item fit.
    fn check_import_quota(
        &self,
        capture: &ClipboardCapture,
        bytes: i64,
        count: usize,
    ) -> Result<(), VnCoreError> {
        let target = capture.target_category.as_deref().unwrap_or_default();
        if target.eq_ignore_ascii_case("Personal") || matches!(target, "Pin" | "Archive") {
            return Ok(());
        }
        if bytes > self.policy.max_unpinned_bytes.max(0)
            || i32::try_from(count).unwrap_or(i32::MAX) > self.policy.max_unpinned_entries
        {
            return Err(VnCoreError::LimitExceeded("clipboard history quota"));
        }
        Ok(())
    }

    fn apply_import_target(
        &self,
        entry: &mut ClipboardEntry,
        capture: &ClipboardCapture,
    ) -> Result<(), VnCoreError> {
        match capture.target_category.as_deref() {
            Some("Pin") => entry.is_pinned = true,
            Some("Archive") => entry.is_archived = true,
            Some("All") => entry.is_archived = false,
            Some(label) if super::categories::is_label(label) => {
                let valid = self.filter_valid_groups(&[label.to_owned()]);
                let label = valid
                    .first()
                    .ok_or(VnCoreError::InvalidArg("missing target label"))?;
                entry.is_archived = false;
                if !entry.groups.iter().any(|g| g.eq_ignore_ascii_case(label)) {
                    entry.groups.push(label.clone());
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn import_separated_files(
        &mut self,
        capture: &ClipboardCapture,
        approved: bool,
    ) -> Result<(ClipboardImportResult, Vec<EntryId>), VnCoreError> {
        let paths: Vec<&str> = capture.file_paths.iter().map(String::as_str).collect();
        let total_size = self.estimate_capture_size(capture, &paths)?;
        self.check_import_quota(capture, total_size, paths.len())?;
        if !approved && total_size > self.policy.approval_threshold_bytes {
            let res = ClipboardImportResult {
                needs_approval: true,
                byte_size: total_size,
                ..ClipboardImportResult::default()
            };
            return Ok((res, Vec::new()));
        }
        let to_personal = capture
            .target_category
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("Personal"));
        let mut combined = self.store_separate_files(capture, to_personal)?;
        let evicted = self.purge_expired()?;
        combined.entries.retain(|entry| {
            let retained = self.index.get(entry.id).is_some();
            if !retained {
                combined.imported_count = combined.imported_count.saturating_sub(1).max(0);
                combined.failed_count += 1;
            }
            retained
        });
        combined.entry = combined.entries.first().cloned();
        Ok((combined, evicted))
    }

    fn store_separate_files(
        &mut self,
        capture: &ClipboardCapture,
        to_personal: bool,
    ) -> Result<ClipboardImportResult, VnCoreError> {
        let mut combined = ClipboardImportResult::default();
        let mut first_error = None;
        let mut single = capture.clone();
        single.separate_files = false;
        for path in &capture.file_paths {
            single.file_paths.clear();
            single.file_paths.push(path.clone());
            let mode = PruneMode::Deferred {
                imported_bytes: combined.byte_size,
            };
            let options = (ApprovalMode::Approved, to_personal, mode);
            let (one, _) = match self.import_single(&single, options) {
                Ok(result) => result,
                Err(error) => {
                    first_error.get_or_insert(error);
                    combined.failed_count += 1;
                    continue;
                }
            };
            combined.byte_size = combined.byte_size.saturating_add(one.byte_size);
            combined.imported_count += one.imported_count;
            combined.failed_count += one.failed_count;
            if let Some(entry) = one.entry {
                combined.entries.push(entry);
            }
        }
        if combined.entries.is_empty()
            && let Some(error) = first_error
        {
            return Err(error);
        }
        Ok(combined)
    }

    fn import_single(
        &mut self,
        capture: &ClipboardCapture,
        (approval, to_personal, prune_mode): (ApprovalMode, bool, PruneMode),
    ) -> Result<(ClipboardImportResult, Vec<EntryId>), VnCoreError> {
        let paths: Vec<&str> = capture.file_paths.iter().map(String::as_str).collect();
        let byte_size = self.estimate_capture_size(capture, &paths)?;
        if byte_size == 0 && capture.image_png.is_none() && paths.is_empty() {
            return Ok((ClipboardImportResult::default(), Vec::new()));
        }
        self.check_import_quota(capture, byte_size, 1)?;
        if approval == ApprovalMode::Pending && byte_size > self.policy.approval_threshold_bytes {
            return Ok((
                ClipboardImportResult {
                    needs_approval: true,
                    byte_size,
                    ..ClipboardImportResult::default()
                },
                Vec::new(),
            ));
        }
        self.import_validated_single(&ValidatedSingle {
            capture,
            paths: &paths,
            byte_size,
            to_personal,
            prune_mode,
        })
    }

    fn import_validated_single(
        &mut self,
        req: &ValidatedSingle<'_>,
    ) -> Result<(ClipboardImportResult, Vec<EntryId>), VnCoreError> {
        let kind = detect_kind(req.capture);
        let now_ticks = self.effective_ticks(req.capture.copied_utc.0);
        let fingerprint = compute_fingerprint(req.capture, kind, req.paths, req.byte_size);
        let dedup = DedupQuery {
            capture: req.capture,
            kind,
            fingerprint: &fingerprint,
            paths: req.paths,
            to_personal: req.to_personal,
            now_ticks,
        };
        if let Some(existing) = self.find_dedup_match(&dedup, req.paths) {
            let result = self.commit_duplicate_import(
                existing,
                &dedup,
                (i32::from(!req.paths.is_empty()), 0),
            )?;
            return Ok((result, Vec::new()));
        }
        self.persist_new_entry(&PendingEntry {
            id: EntryId::new_random()?,
            capture: req.capture,
            kind,
            paths: req.paths,
            byte_size: req.byte_size,
            fingerprint: &fingerprint,
            to_personal: req.to_personal,
            now_ticks,
            prune_mode: req.prune_mode,
        })
    }

    fn persist_new_entry(
        &mut self,
        pending: &PendingEntry<'_>,
    ) -> Result<(ClipboardImportResult, Vec<EntryId>), VnCoreError> {
        let entry_dir = self.entry_dir(pending.id, pending.to_personal);
        fs::create_dir_all(&entry_dir)
            .map_err(|e| VnCoreError::Failure(format!("create entry dir: {e}")))?;
        let outcome = match self.write_new_entry_files(&entry_dir, pending) {
            Ok(ok) => ok,
            Err(err) => {
                let _ = fs::remove_dir_all(&entry_dir);
                return Err(err);
            }
        };
        let persisted = match outcome {
            WrittenEntryOutcome::Persisted(p) => *p,
            WrittenEntryOutcome::Duplicate(result) => {
                fs::remove_dir_all(&entry_dir).map_err(|e| {
                    VnCoreError::Failure(format!("discard duplicate attachments: {e}"))
                })?;
                return Ok((*result, Vec::new()));
            }
            WrittenEntryOutcome::AllAttachmentsFailed { failed_count } => {
                let _ = fs::remove_dir_all(&entry_dir);
                return Ok((
                    ClipboardImportResult {
                        failed_count,
                        ..ClipboardImportResult::default()
                    },
                    Vec::new(),
                ));
            }
        };
        self.record_persisted_entry(pending, persisted)
    }

    fn record_persisted_entry(
        &mut self,
        pending: &PendingEntry<'_>,
        persisted: PersistedEntryOutcome,
    ) -> Result<(ClipboardImportResult, Vec<EntryId>), VnCoreError> {
        let entry = persisted.entry;
        if !entry.is_sensitive {
            self.search_cache.set(pending.id, &pending.capture.text);
        }
        self.index.put(entry.clone());
        let evicted = if pending.prune_mode == PruneMode::Immediate {
            self.purge_expired()?
        } else {
            Vec::new()
        };
        if evicted.contains(&entry.id) {
            return Ok((
                ClipboardImportResult {
                    failed_count: persisted.failed_count + persisted.imported_count.max(1),
                    ..Default::default()
                },
                evicted,
            ));
        }
        Ok((
            ClipboardImportResult {
                entry: Some(entry.clone()),
                byte_size: entry.byte_size,
                imported_count: persisted.imported_count,
                failed_count: persisted.failed_count,
                entries: vec![entry],
                ..ClipboardImportResult::default()
            },
            evicted,
        ))
    }

    fn write_new_entry_files(
        &mut self,
        entry_dir: &Path,
        pending: &PendingEntry<'_>,
    ) -> Result<WrittenEntryOutcome, VnCoreError> {
        let att = self.store_attachments(entry_dir, pending.paths, pending.to_personal)?;
        if !pending.paths.is_empty() && att.imported_count == 0 && att.failed_count > 0 {
            return Ok(WrittenEntryOutcome::AllAttachmentsFailed {
                failed_count: att.failed_count,
            });
        }
        let fingerprint = if att.files.is_empty() {
            pending.fingerprint.to_owned()
        } else {
            self.attachment_fingerprint(entry_dir, pending, &att)?
        };
        let pending = &PendingEntry {
            fingerprint: &fingerprint,
            ..*pending
        };
        if let Some(result) = self.commit_attachment_duplicate(pending, &att)? {
            return Ok(WrittenEntryOutcome::Duplicate(Box::new(result)));
        }
        let preview_png = self.resolve_preview_png(
            pending.capture,
            &att.files,
            &(entry_dir, pending.to_personal),
        )?;
        if let Some(png) = preview_png.as_deref() {
            self.write_preview_image(entry_dir, png, pending.to_personal)?;
        }
        let entry = self.finalize_entry_write(entry_dir, pending, (&att, preview_png))?;
        Ok(WrittenEntryOutcome::Persisted(Box::new(
            PersistedEntryOutcome {
                entry,
                imported_count: att.imported_count,
                failed_count: att.failed_count,
            },
        )))
    }

    fn commit_attachment_duplicate(
        &mut self,
        pending: &PendingEntry<'_>,
        att: &StoredAttachments<'_>,
    ) -> Result<Option<ClipboardImportResult>, VnCoreError> {
        if att.files.is_empty() {
            return Ok(None);
        }
        let Some(existing) = self
            .index
            .find_duplicate(pending.fingerprint, pending.to_personal)
            .cloned()
        else {
            return Ok(None);
        };
        let query = DedupQuery {
            capture: pending.capture,
            kind: pending.kind,
            fingerprint: pending.fingerprint,
            paths: pending.paths,
            to_personal: pending.to_personal,
            now_ticks: pending.now_ticks,
        };
        self.commit_duplicate_import(existing, &query, (att.imported_count, att.failed_count))
            .map(Some)
    }

    fn attachment_fingerprint(
        &self,
        entry_dir: &Path,
        pending: &PendingEntry<'_>,
        att: &StoredAttachments<'_>,
    ) -> Result<String, VnCoreError> {
        let mut hash = Sha256::new();
        hash.update(compute_fingerprint(
            pending.capture,
            ClipboardKind::File,
            &att.imported_paths,
            att.total_bytes,
        ));
        hash.update(Sha256::digest(pending.capture.rtf.as_bytes()));
        if let Some(png) = &pending.capture.image_png {
            hash.update(Sha256::digest(png));
        }
        // Read the encrypted snapshot through the same readers as export. A source can change during import.
        for file in &att.files {
            hash.update([u8::from(file.is_directory)]);
            let mut sink = std::io::sink();
            let mut content = HashingWriter::new(&mut sink);
            if pending.to_personal {
                let path = entry_dir.join(format!("{}.enc", file.stored_name));
                copy_zeroized_stream(&mut self.vault.open_attachment_read(&path)?, &mut content)?;
            } else {
                let key = self.optional_public_blob_key()?;
                let path = entry_dir.join(&file.stored_name);
                copy_zeroized_stream(
                    &mut PublicBlobReader::open(&path, key.as_deref())?,
                    &mut content,
                )?;
            }
            hash.update(content.finalize_hash());
        }
        Ok(format!("files-v2:{}", hex_upper(&hash.finalize())))
    }

    fn finalize_entry_write(
        &mut self,
        entry_dir: &Path,
        pending: &PendingEntry<'_>,
        att_and_preview: (&StoredAttachments<'_>, Option<Vec<u8>>),
    ) -> Result<ClipboardEntry, VnCoreError> {
        let (att, preview_png) = att_and_preview;
        let mut kind = pending.kind;
        if kind == ClipboardKind::Image && !att.files.is_empty() && preview_png.is_none() {
            kind = ClipboardKind::File;
        }
        let total_bytes = if att.total_bytes > 0 {
            att.total_bytes
        } else {
            pending.byte_size
        };
        let effective_pending = PendingEntry { kind, ..*pending };
        // File size can change between the approval prompt and the actual copy.
        let prior_bytes = match pending.prune_mode {
            PruneMode::Deferred { imported_bytes } => imported_bytes,
            PruneMode::Immediate => 0,
        };
        self.check_import_quota(pending.capture, prior_bytes.saturating_add(total_bytes), 1)?;
        let mut entry = build_entry_metadata(&effective_pending, &att.files, total_bytes);
        self.apply_import_target(&mut entry, pending.capture)?;
        self.write_entry_records(entry_dir, &entry, pending.capture, &att.files)?;
        if let Some(png) = preview_png {
            self.preview_cache
                .insert(pending.id, pending.to_personal, png);
        }
        Ok(entry)
    }

    fn effective_ticks(&self, capture_ticks: i64) -> i64 {
        if capture_ticks > 0 {
            capture_ticks
        } else {
            self.clock.utc_ticks()
        }
    }

    fn estimate_capture_size(
        &self,
        capture: &ClipboardCapture,
        paths: &[&str],
    ) -> Result<i64, VnCoreError> {
        let mut total = i64::try_from(capture.text.len())
            .unwrap_or(i64::MAX)
            .saturating_add(i64::try_from(capture.html.len()).unwrap_or(0))
            .saturating_add(i64::try_from(capture.rtf.len()).unwrap_or(0))
            .saturating_add(
                capture
                    .image_png
                    .as_ref()
                    .map_or(0, |v| i64::try_from(v.len()).unwrap_or(i64::MAX)),
            );
        for &raw in paths {
            total = total.saturating_add(self.estimate_local_path_size(raw)?);
        }
        Ok(total)
    }

    fn estimate_local_path_size(&self, raw: &str) -> Result<i64, VnCoreError> {
        if !is_local_import_path(raw) {
            return Err(VnCoreError::InvalidArg("disallowed import path"));
        }
        let p = Path::new(raw);
        validate_reparse_entry(p, self.reparse.as_deref())?;
        let Ok(meta) = fs::symlink_metadata(p) else {
            return Ok(0);
        };
        if meta.file_type().is_symlink() {
            return Err(VnCoreError::InvalidArg(
                "symbolic links and junctions cannot be archived",
            ));
        }
        validate_reparse_entry(p, self.reparse.as_deref())?;
        if meta.is_file() {
            return Ok(i64::try_from(meta.len()).unwrap_or(i64::MAX));
        }
        if meta.is_dir() {
            let max_entries =
                usize::try_from(self.policy.max_import_contents.max(1)).unwrap_or(100_000);
            let walked =
                walk_directory_entries(p, max_entries, self.reparse.as_deref(), Some(&self.root))?;
            let mut sum = 0i64;
            for item in walked {
                sum = sum.saturating_add(i64::try_from(item.size).unwrap_or(0));
            }
            return Ok(sum);
        }
        Ok(0)
    }

    fn store_attachments<'a>(
        &self,
        entry_dir: &Path,
        paths: &[&'a str],
        to_personal: bool,
    ) -> Result<StoredAttachments<'a>, VnCoreError> {
        let mut out = StoredAttachments {
            files: Vec::new(),
            imported_paths: Vec::new(),
            imported_count: 0,
            failed_count: 0,
            total_bytes: 0,
        };
        for (idx, &raw) in paths.iter().enumerate() {
            let target = AttachTarget {
                entry_dir,
                idx,
                src: Path::new(raw),
                to_personal,
            };
            match self.store_single_attachment(&target) {
                Ok((desc, bytes)) => {
                    out.files.push(desc);
                    out.imported_paths.push(raw);
                    out.imported_count += 1;
                    out.total_bytes = out.total_bytes.saturating_add(bytes);
                }
                Err(err @ (VnCoreError::LimitExceeded(_) | VnCoreError::Unauthorized(_))) => {
                    return Err(err);
                }
                Err(_) => out.failed_count += 1,
            }
        }
        Ok(out)
    }

    fn store_single_attachment(
        &self,
        target: &AttachTarget<'_>,
    ) -> Result<(ClipboardFile, i64), VnCoreError> {
        validate_reparse_entry(target.src, self.reparse.as_deref())?;
        let meta = fs::symlink_metadata(target.src)
            .map_err(|e| VnCoreError::Failure(format!("stat attachment: {e}")))?;
        if meta.file_type().is_symlink() {
            return Err(VnCoreError::InvalidArg(
                "symbolic links and junctions cannot be archived",
            ));
        }
        validate_reparse_entry(target.src, self.reparse.as_deref())?;
        let is_dir = meta.is_dir();
        let (display_name, stored_name, disk_name) = attachment_names(target, is_dir);
        let dest = target.entry_dir.join(disk_name);
        let bytes = if is_dir {
            self.store_dir_attachment(target.src, &dest, target.to_personal)?
        } else if target.to_personal {
            self.vault.transform_file(target.src, &dest, true)?;
            i64::try_from(meta.len()).unwrap_or(i64::MAX)
        } else {
            let cipher = self.public_blob_cipher(true)?;
            let written = copy_file_to_public_blob(target.src, &dest, &cipher)?;
            i64::try_from(written).unwrap_or(i64::MAX)
        };
        Ok((
            ClipboardFile {
                name: display_name,
                stored_name,
                is_directory: is_dir,
            },
            bytes,
        ))
    }

    fn store_dir_attachment(
        &self,
        src: &Path,
        dest: &Path,
        to_personal: bool,
    ) -> Result<i64, VnCoreError> {
        validate_reparse_entry(src, self.reparse.as_deref())?;
        let max_items = usize::try_from(self.policy.max_import_contents.max(1)).unwrap_or(100_000);
        let max_bytes =
            u64::try_from(self.policy.max_archive_extract_bytes.max(0)).unwrap_or(u64::MAX);
        let scanned =
            walk_directory_entries(src, max_items, self.reparse.as_deref(), Some(&self.root))?;
        if to_personal {
            let mut written = 0u64;
            self.vault.write_encrypted_file(dest, |w| {
                written = pack_directory_entries(&scanned, w, max_bytes)?;
                Ok(written)
            })?;
            return Ok(i64::try_from(written).unwrap_or(i64::MAX));
        }
        let cipher = self.public_blob_cipher(true)?;
        let written = write_public_blob_with(dest, &cipher, |w| {
            pack_directory_entries(&scanned, w, max_bytes)
        })?;
        Ok(i64::try_from(written).unwrap_or(i64::MAX))
    }

    fn public_blob_cipher(&self, allow_create: bool) -> Result<Aes256Gcm, VnCoreError> {
        if let Some(cached) = self.public_blob_cipher.lock().clone() {
            return Ok(cached);
        }
        let key = load_or_create_public_blob_key(&self.root, &*self.protector, allow_create)?;
        let cipher = Aes256Gcm::new_from_slice(key.as_slice())
            .map_err(|_| VnCoreError::Failure("invalid public blob key".to_owned()))?;
        *self.public_blob_cipher.lock() = Some(cipher.clone());
        Ok(cipher)
    }

    fn optional_public_blob_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>, VnCoreError> {
        if self.root.join(".public-blob-key.dpapi").exists() {
            Ok(Some(load_or_create_public_blob_key(
                &self.root,
                &*self.protector,
                false,
            )?))
        } else {
            Ok(None)
        }
    }

    fn write_preview_image(
        &self,
        entry_dir: &Path,
        png: &[u8],
        to_personal: bool,
    ) -> Result<(), VnCoreError> {
        if to_personal {
            let sealed = self.vault.seal(png)?;
            atomic_write_bytes(&entry_dir.join("image.png.enc"), &sealed)
        } else {
            let cipher = self.public_blob_cipher(true)?;
            write_public_blob_bytes(&entry_dir.join("image.png"), &cipher, png)
        }
    }

    #[allow(clippy::too_many_arguments, reason = "Internal entry record writer")]
    fn write_entry_records(
        &mut self,
        entry_dir: &Path,
        entry: &ClipboardEntry,
        capture: &ClipboardCapture,
        files: &[ClipboardFile],
    ) -> Result<(), VnCoreError> {
        #[derive(Serialize)]
        #[serde(rename_all = "PascalCase")]
        struct ClipboardContentRef<'a> {
            entry: &'a ClipboardEntry,
            text: &'a str,
            html: &'a str,
            rtf: &'a str,
            files: &'a [ClipboardFile],
        }
        self.write_entry_doc(entry_dir, entry)?;
        let content = ClipboardContentRef {
            entry,
            text: &capture.text,
            html: &capture.html,
            rtf: &capture.rtf,
            files,
        };
        let content_json = Zeroizing::new(
            serde_json::to_vec(&content)
                .map_err(|e| VnCoreError::Failure(format!("serialize content: {e}")))?,
        );
        self.write_content_payload(entry_dir, entry.is_personal, &content_json)?;
        sync_sensitive_marker(entry_dir, entry)?;
        Ok(())
    }

    fn write_entry_doc(
        &mut self,
        entry_dir: &Path,
        entry: &ClipboardEntry,
    ) -> Result<(), VnCoreError> {
        let entry_json = Zeroizing::new(
            serde_json::to_vec(entry)
                .map_err(|e| VnCoreError::Failure(format!("serialize entry: {e}")))?,
        );
        if entry.is_personal {
            self.vault
                .write_encrypted_bytes(&entry_dir.join("entry.json.enc"), &entry_json)
        } else {
            self.record_log
                .append(&entry_dir.join("entry.json"), &entry_json)
        }
    }

    fn write_content_payload(
        &mut self,
        entry_dir: &Path,
        is_personal: bool,
        plain: &[u8],
    ) -> Result<(), VnCoreError> {
        if is_personal {
            self.vault
                .write_encrypted_bytes(&entry_dir.join("content.json.enc"), plain)
        } else {
            self.record_log
                .append(&entry_dir.join("content.json"), plain)
        }
    }

    fn find_dedup_match(&self, q: &DedupQuery<'_>, paths: &[&str]) -> Option<ClipboardEntry> {
        if paths.is_empty()
            && let Some(dup) = self.index.find_duplicate(q.fingerprint, q.to_personal)
        {
            return Some(dup.clone());
        }
        if q.kind == ClipboardKind::Image && !q.to_personal && paths.len() <= 1 {
            return self.find_probable_screenshot_match(q, paths);
        }
        None
    }

    fn find_probable_screenshot_match(
        &self,
        q: &DedupQuery<'_>,
        paths: &[&str],
    ) -> Option<ClipboardEntry> {
        let recent = self
            .index
            .iter_ordered()
            .filter(|e| {
                e.kind == ClipboardKind::Image
                    && !e.is_personal
                    && q.now_ticks.abs_diff(e.copied_utc.0) < SCREENSHOT_DEDUP_TICKS.cast_unsigned()
            })
            .max_by_key(|e| e.copied_utc.0)?
            .clone();
        let screenshot_app = !recent.source_app.is_empty()
            && recent.source_app == q.capture.source_app
            && is_screenshot_source_app(&recent.source_app);
        let screenshot_file = paths.len() == 1
            && Path::new(paths[0])
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(is_screenshot_file_name);
        if !(screenshot_file || recent.title == "Screenshot" || screenshot_app) {
            return None;
        }
        let content = self.read_content(recent.id).ok()?;
        if content.files.len() > 1 || (!paths.is_empty() && !content.files.is_empty()) {
            return None;
        }
        let incoming = resolve_incoming_image_fingerprint(q)?;
        let existing = self.resolve_existing_image_fingerprint(&recent, &content.files)?;
        constant_time_str_eq(&existing, &incoming).then_some(recent)
    }

    fn resolve_existing_image_fingerprint(
        &self,
        recent: &ClipboardEntry,
        files: &[ClipboardFile],
    ) -> Option<String> {
        if recent.fingerprint.starts_with("image-v2:") {
            return Some(recent.fingerprint.clone());
        }
        let entry_dir = self.entry_dir(recent.id, recent.is_personal);
        let key = self.optional_public_blob_key().ok()?;
        if let Some(file) = files
            .first()
            .filter(|f| !f.is_directory && is_image_path(&f.name))
            && let Ok(raw) =
                read_public_blob_to_vec(&entry_dir.join(&file.stored_name), key.as_deref())
            && let Ok(hash) = hash_encoded_image_sha256(&raw)
        {
            return Some(format!("image-v2:{}", hex_upper(&hash)));
        }
        let preview = read_public_blob_to_vec(&entry_dir.join("image.png"), key.as_deref()).ok()?;
        let hash = hash_encoded_image_sha256(&preview).ok()?;
        Some(format!("image-v2:{}", hex_upper(&hash)))
    }

    fn commit_duplicate_import(
        &mut self,
        mut entry: ClipboardEntry,
        q: &DedupQuery<'_>,
        counts: (i32, i32),
    ) -> Result<ClipboardImportResult, VnCoreError> {
        if entry.is_personal && !self.is_vault_unlocked() {
            return Err(VnCoreError::Unauthorized("Personal vault is locked"));
        }
        let incoming_sensitive = q.paths.iter().any(|p| is_sensitive_file_name(p))
            || is_capture_sensitive(q.capture, &[]);
        let duplicate_sensitive = entry.is_sensitive || incoming_sensitive;
        entry.copied_utc = UtcTicks(q.now_ticks);
        entry.is_sensitive = duplicate_sensitive;
        if duplicate_sensitive {
            let mask = super::sensitive::MASK.to_owned();
            entry.title.clone_from(&mask);
            entry.preview.clone_from(&mask);
            entry.masked_preview = mask;
            self.search_cache.remove(entry.id);
        } else {
            entry.masked_preview.clear();
            if q.kind == ClipboardKind::Color
                && let Some(hex) = try_extract_hex_color(&q.capture.text)
            {
                entry.kind = q.kind;
                entry.preview = hex;
            }
        }
        self.apply_import_target(&mut entry, q.capture)?;
        merge_duplicate_source(&mut entry, q);
        entry.sensitivity_version = DETECTOR_VERSION;
        self.save_updated_entry(&entry)?;
        Ok(duplicate_import_result(entry, counts))
    }

    /// Toggles pin state and persists `entry.json` + `.sensitive.utc`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on persistence failure.
    pub fn set_pinned(
        &mut self,
        id: EntryId,
        pinned: bool,
    ) -> Result<Option<ClipboardEntry>, VnCoreError> {
        let Some(mut entry) = self.index.get(id).cloned() else {
            return Ok(None);
        };
        entry.is_pinned = pinned;
        self.save_updated_entry(&entry)?;
        Ok(Some(entry))
    }

    /// Toggles archive state and persists `entry.json` + `.sensitive.utc`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on persistence failure.
    pub fn set_archived(
        &mut self,
        id: EntryId,
        archived: bool,
    ) -> Result<Option<ClipboardEntry>, VnCoreError> {
        let Some(mut entry) = self.index.get(id).cloned() else {
            return Ok(None);
        };
        entry.is_archived = archived;
        self.save_updated_entry(&entry)?;
        Ok(Some(entry))
    }

    /// Replaces an entry's valid group/label IDs and persists `entry.json(.enc)`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on persistence failure or locked personal entry.
    pub fn set_groups(
        &mut self,
        id: EntryId,
        groups: &[String],
    ) -> Result<Option<ClipboardEntry>, VnCoreError> {
        let Some(mut entry) = self.index.get(id).cloned() else {
            return Ok(None);
        };
        if entry.is_personal && !self.is_vault_unlocked() {
            return Err(VnCoreError::Unauthorized("Personal vault is locked"));
        }
        entry.groups = self.filter_valid_groups(groups);
        self.save_updated_entry(&entry)?;
        Ok(Some(entry))
    }

    fn filter_valid_groups(&self, candidate_groups: &[String]) -> Vec<String> {
        let mut filtered = Vec::with_capacity(candidate_groups.len());
        for g in candidate_groups {
            let valid = super::classifier::GROUP_NAMES
                .iter()
                .any(|d| d.eq_ignore_ascii_case(g))
                || self.labels.iter().any(|l| l.id.eq_ignore_ascii_case(g));
            let seen = filtered
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(g));
            if valid && !seen {
                filtered.push(g.clone());
            }
        }
        filtered
    }

    fn save_updated_entry(&mut self, entry: &ClipboardEntry) -> Result<(), VnCoreError> {
        let dir = self.entry_dir(entry.id, entry.is_personal);
        self.write_entry_doc(&dir, entry)?;
        // The document has already committed, even if the auxiliary marker fails.
        self.index.put(entry.clone());
        sync_sensitive_marker(&dir, entry)
    }

    /// Looks up a single entry by ID (hiding Personal entries while locked).
    #[must_use]
    pub fn get_entry(&self, id: EntryId) -> Option<ClipboardEntry> {
        self.index
            .get(id)
            .filter(|e| !e.is_personal || self.is_vault_unlocked())
            .cloned()
    }

    /// Deletes an entry from index, caches, and disk.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if directory deletion fails.
    pub fn delete_entry(&mut self, id: EntryId) -> Result<bool, VnCoreError> {
        let pending_name = format!("delete-{}", id.to_n_string());
        if let Some(personal) = self.index.get(id).map(|entry| entry.is_personal) {
            let dir = self.entry_dir(id, personal);
            let pending = dir.with_file_name(&pending_name);
            match fs::rename(&dir, &pending) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(VnCoreError::Failure(format!(
                        "stage entry for deletion: {e}"
                    )));
                }
            }
            let _ = self.index.remove(id);
            self.search_cache.remove(id);
            self.preview_cache.remove(id, personal);
            remove_pending_delete(&pending, self.reparse.as_deref())?;
            return Ok(true);
        }
        for base in [self.public_dir(), self.personal_dir()] {
            if remove_pending_delete(&base.join(&pending_name), self.reparse.as_deref())? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Deletes multiple entries in one pass and returns the IDs that were removed.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if directory deletion fails.
    pub fn delete_entries(&mut self, ids: &[EntryId]) -> Result<Vec<EntryId>, VnCoreError> {
        let (deleted, result) = self.delete_batch_report(ids, false);
        result.map(|()| deleted)
    }

    /// Reports committed removals even when another item or final cleanup fails.
    pub fn delete_batch_report(
        &mut self,
        ids: &[EntryId],
        preserve_protected: bool,
    ) -> (Vec<EntryId>, Result<(), VnCoreError>) {
        let mut deleted = Vec::with_capacity(ids.len());
        let mut result = Ok(());
        for &id in ids {
            let existed = self.index.get(id).is_some();
            if preserve_protected && existed && !self.can_empty_tray_entry(id) {
                continue;
            }
            match self.delete_entry(id) {
                Ok(true) => deleted.push(id),
                Ok(false) => {}
                Err(error) => {
                    if existed && self.index.get(id).is_none() {
                        deleted.push(id);
                    }
                    result = result.and(Err(error));
                }
            }
        }
        (deleted, result)
    }

    /// Deletes selected tray entries while preserving pinned, archived and personal entries.
    /// # Errors
    /// Returns a persistence failure from the same serialized write transaction.
    pub fn delete_unprotected_entries(
        &mut self,
        ids: &[EntryId],
    ) -> Result<Vec<EntryId>, VnCoreError> {
        let (deleted, result) = self.delete_batch_report(ids, true);
        result.map(|()| deleted)
    }

    /// Applies all requested edits per entry and continues after individual failures.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on persistence failure or locked personal entry group edit.
    pub fn update_entries_batch(&mut self, req: &BatchEntryUpdate) -> Result<u32, VnCoreError> {
        let filtered_groups = req
            .replace_groups
            .as_deref()
            .map(|g| self.filter_valid_groups(g));
        let valid_add_group = req
            .add_group
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .and_then(|l| self.filter_valid_groups(&[l.to_owned()]).into_iter().next());
        let mut mutated = 0u32;
        let group_patch = (filtered_groups.as_deref(), valid_add_group.as_deref());
        let mut result = Ok(());
        for &id in &req.ids {
            match self.apply_single_batch_item(id, req, group_patch) {
                Ok(true) => mutated = mutated.saturating_add(1),
                Ok(false) => {}
                Err(error) => result = result.and(Err(error)),
            }
        }
        result.map(|()| mutated)
    }

    fn apply_single_batch_item(
        &mut self,
        id: EntryId,
        req: &BatchEntryUpdate,
        group_patch: (Option<&[String]>, Option<&str>),
    ) -> Result<bool, VnCoreError> {
        let (filtered_groups, valid_add_group) = group_patch;
        let Some(mut entry) = self.index.get(id).cloned() else {
            return Ok(false);
        };
        if (filtered_groups.is_some() || valid_add_group.is_some() || req.demote_personal)
            && entry.is_personal
            && !self.is_vault_unlocked()
        {
            return Err(VnCoreError::Unauthorized("Personal vault is locked"));
        }
        if req.demote_personal && entry.is_personal {
            let _ = self.move_entry_scope_with_patch(id, false, |staged| {
                let _ = apply_batch_entry_fields(staged, req, filtered_groups, valid_add_group);
            })?;
            return Ok(true);
        }
        let dirty = apply_batch_entry_fields(&mut entry, req, filtered_groups, valid_add_group);
        if dirty {
            self.save_updated_entry(&entry)?;
        }
        Ok(dirty)
    }

    /// Deletes all unpinned, non-archived public entries and returns deleted IDs.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on deletion failure.
    pub fn clear_unpinned_public_ids(&mut self) -> Result<Vec<EntryId>, VnCoreError> {
        let ids = self.clear_public_candidates()?;
        self.delete_entries(&ids)
    }

    /// Collect ordinary items and interrupted cleanup operations under the writer lock.
    /// # Errors
    /// Returns an error when the public directory cannot be listed.
    pub fn clear_public_candidates(&self) -> Result<Vec<EntryId>, VnCoreError> {
        let mut ids = self.empty_tray_ids(usize::MAX);
        let entries = fs::read_dir(self.public_dir())
            .map_err(|e| VnCoreError::Failure(format!("list pending clipboard deletions: {e}")))?;
        for entry in entries {
            let entry =
                entry.map_err(|e| VnCoreError::Failure(format!("list clipboard entry: {e}")))?;
            if let Some(id) = pending_delete_id(&entry.path()) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Moves a public entry into the unlocked Personal encrypted vault (`VNC1` + `image.png.enc`).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked, entry missing, or move fails.
    pub fn move_to_personal(&mut self, id: EntryId) -> Result<ClipboardEntry, VnCoreError> {
        self.move_entry_scope(id, true)
    }

    /// Moves a Personal vault entry back to public storage (decrypting attachments).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked, entry missing, or move fails.
    pub fn move_to_public(&mut self, id: EntryId) -> Result<ClipboardEntry, VnCoreError> {
        self.move_entry_scope(id, false)
    }

    fn move_entry_scope(
        &mut self,
        id: EntryId,
        to_personal: bool,
    ) -> Result<ClipboardEntry, VnCoreError> {
        self.move_entry_scope_with_patch(id, to_personal, |_| {})
    }

    fn move_entry_scope_with_patch<F>(
        &mut self,
        id: EntryId,
        to_personal: bool,
        patch_entry: F,
    ) -> Result<ClipboardEntry, VnCoreError>
    where
        F: FnOnce(&mut ClipboardEntry),
    {
        if !self.is_vault_unlocked() {
            return Err(VnCoreError::Unauthorized("Personal vault is locked"));
        }
        let Some(mut entry) = self.index.get(id).cloned() else {
            return Err(VnCoreError::InvalidArg("entry not found"));
        };
        if entry.is_personal == to_personal {
            return Ok(entry);
        }
        let src_dir = self.entry_dir(id, entry.is_personal);
        let dst_dir = self.entry_dir(id, to_personal);
        let content = self.read_content_from_dir(&src_dir, entry.is_personal)?;
        let stage_dir = self.prepare_move_stage(id, to_personal)?;
        patch_entry(&mut entry);
        self.write_and_commit_move(
            &MovePaths {
                src: &src_dir,
                dst: &dst_dir,
                stage: &stage_dir,
            },
            (&mut entry, content, to_personal),
        )?;
        self.preview_cache.remove(id, !to_personal);
        self.index.put(entry.clone());
        Ok(entry)
    }

    fn write_and_commit_move(
        &mut self,
        paths: &MovePaths<'_>,
        (entry, content, to_personal): (&mut ClipboardEntry, ClipboardContent, bool),
    ) -> Result<(), VnCoreError> {
        let dirs = MoveDirPair {
            src_dir: paths.src,
            dst_dir: paths.stage,
            to_personal,
        };
        if let Err(err) = self.write_moved_entry_files(&dirs, entry, content) {
            let _ = remove_tree_for_store(paths.stage, self.reparse.as_deref());
            return Err(err);
        }
        let _ = fs::remove_file(paths.stage.join(".moving"));
        commit_staged_move(
            paths,
            (&self.root.join("staging"), to_personal),
            self.reparse.as_deref(),
        )
    }

    fn prepare_move_stage(&self, id: EntryId, to_personal: bool) -> Result<PathBuf, VnCoreError> {
        let stage_dir = self
            .root
            .join("staging")
            .join(format!("move-{}", id.to_n_string()));
        let _ = remove_tree_for_store(&stage_dir, self.reparse.as_deref());
        fs::create_dir_all(&stage_dir)
            .map_err(|e| VnCoreError::Failure(format!("create dest move dir: {e}")))?;
        let journal_bytes = serde_json::to_vec(&MovingJournal { to_personal })
            .map_err(|e| VnCoreError::Failure(format!("serialize moving journal: {e}")))?;
        atomic_write_bytes(&stage_dir.join(".moving"), &journal_bytes)?;
        Ok(stage_dir)
    }

    fn write_moved_entry_files(
        &mut self,
        dirs: &MoveDirPair<'_>,
        entry: &mut ClipboardEntry,
        mut content: ClipboardContent,
    ) -> Result<(), VnCoreError> {
        self.copy_attachments_between(dirs, &content.files)?;
        self.copy_preview_between(dirs.src_dir, dirs.dst_dir, dirs.to_personal)?;
        entry.is_personal = dirs.to_personal;
        content.entry = entry.clone();
        self.write_entry_doc(dirs.dst_dir, entry)?;
        let content_bytes = Zeroizing::new(
            serde_json::to_vec(&content)
                .map_err(|e| VnCoreError::Failure(format!("serialize content: {e}")))?,
        );
        self.write_content_payload(dirs.dst_dir, dirs.to_personal, &content_bytes)?;
        sync_sensitive_marker(dirs.dst_dir, entry)
    }

    fn copy_attachments_between(
        &self,
        dirs: &MoveDirPair<'_>,
        files: &[ClipboardFile],
    ) -> Result<(), VnCoreError> {
        if files.is_empty() {
            return Ok(());
        }
        let pub_key = if !dirs.to_personal || self.root.join(".public-blob-key.dpapi").exists() {
            Some(load_or_create_public_blob_key(
                &self.root,
                &*self.protector,
                !dirs.to_personal,
            )?)
        } else {
            None
        };
        for f in files {
            self.copy_one_attachment_between(dirs, f, pub_key.as_deref())?;
        }
        Ok(())
    }

    fn copy_one_attachment_between(
        &self,
        dirs: &MoveDirPair<'_>,
        f: &ClipboardFile,
        pub_key: Option<&[u8; 32]>,
    ) -> Result<(), VnCoreError> {
        let (src_name, dst_name) = if dirs.to_personal {
            (f.stored_name.clone(), format!("{}.enc", f.stored_name))
        } else {
            (format!("{}.enc", f.stored_name), f.stored_name.clone())
        };
        let (sp, dp) = (dirs.src_dir.join(src_name), dirs.dst_dir.join(dst_name));
        if !sp.exists() {
            return Ok(());
        }
        if dirs.to_personal {
            let mut reader = PublicBlobReader::open(&sp, pub_key)?;
            return self
                .vault
                .write_encrypted_file(&dp, |out| copy_zeroized_stream(&mut reader, out));
        }
        let key =
            pub_key.ok_or_else(|| VnCoreError::Failure("missing public blob key".to_owned()))?;
        let pub_cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|_| VnCoreError::Failure("invalid public blob key".to_owned()))?;
        let mut reader = self.vault.open_attachment_read(&sp)?;
        write_public_blob_with(&dp, &pub_cipher, |out| {
            copy_zeroized_stream(&mut reader, out)
        })
        .map(|_| ())
    }

    fn copy_preview_between(
        &self,
        src_dir: &Path,
        dst_dir: &Path,
        to_personal: bool,
    ) -> Result<(), VnCoreError> {
        if to_personal {
            let raw_path = src_dir.join("image.png");
            if raw_path.exists() {
                let key = self.optional_public_blob_key()?;
                let bytes = read_public_blob_to_vec(&raw_path, key.as_deref())?;
                let sealed = self.vault.seal(&bytes)?;
                atomic_write_bytes(&dst_dir.join("image.png.enc"), &sealed)?;
            }
        } else {
            let enc_path = src_dir.join("image.png.enc");
            if enc_path.exists() {
                let plain = self.vault.read_encrypted_bytes(&enc_path)?;
                let cipher = self.public_blob_cipher(true)?;
                write_public_blob_bytes(&dst_dir.join("image.png"), &cipher, &plain)?;
            }
        }
        Ok(())
    }

    /// Reads full [`ClipboardContent`] (`content.json` / `content.json.enc`) for `id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if entry is missing, vault is locked, or decryption/parse fails.
    pub fn read_content(&self, id: EntryId) -> Result<ClipboardContent, VnCoreError> {
        let Some(entry) = self.index.get(id).cloned() else {
            return Err(VnCoreError::InvalidArg("entry not found"));
        };
        if entry.is_personal && !self.is_vault_unlocked() {
            return Err(VnCoreError::Unauthorized("Personal vault is locked"));
        }
        let dir = self.entry_dir(id, entry.is_personal);
        self.read_content_from_dir(&dir, entry.is_personal)
    }

    fn read_content_from_dir(
        &self,
        dir: &Path,
        is_personal: bool,
    ) -> Result<ClipboardContent, VnCoreError> {
        let plain = if is_personal {
            self.vault
                .read_encrypted_bytes(&dir.join("content.json.enc"))?
        } else {
            let path = dir.join("content.json");
            let bytes = match self.record_log.read_shared(&path)? {
                RecordReadStatus::Authenticated(b) => b,
                RecordReadStatus::LegacyPlaintext => fs::read(&path)
                    .map_err(|e| VnCoreError::Failure(format!("read legacy content: {e}")))?,
                RecordReadStatus::NotFound => {
                    return Err(VnCoreError::Failure("missing content.json".to_owned()));
                }
            };
            Zeroizing::new(bytes)
        };
        serde_json::from_slice(&plain)
            .map_err(|e| VnCoreError::Failure(format!("parse content.json: {e}")))
    }

    /// Reads PNG preview bytes for `id` under a shared `&self` borrow (no cache mutation).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if personal vault is locked or decryption fails.
    pub fn read_preview_image_shared(&self, id: EntryId) -> Result<Option<Vec<u8>>, VnCoreError> {
        let Some(entry) = self.index.get(id) else {
            return Ok(None);
        };
        let personal = entry.is_personal;
        if let Some(hit) = self.preview_cache.peek(id, personal) {
            return Ok(Some(hit.to_vec()));
        }
        let dir = self.entry_dir(id, personal);
        if personal {
            let p = dir.join("image.png.enc");
            if !p.exists() {
                return Ok(None);
            }
            Ok(Some(self.vault.read_encrypted_bytes(&p)?.to_vec()))
        } else {
            let p = dir.join("image.png");
            if !p.exists() {
                return Ok(None);
            }
            let key = self.optional_public_blob_key()?;
            Ok(Some(read_public_blob_to_vec(&p, key.as_deref())?.to_vec()))
        }
    }

    /// Materializes `image.png` / `image.png.enc` for an entry to `dest_path`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if missing, vault is locked, or decryption/write fails.
    pub fn materialize_preview_png_to(
        &self,
        id: EntryId,
        dest_path: &Path,
    ) -> Result<bool, VnCoreError> {
        let Some(entry) = self.index.get(id) else {
            return Err(VnCoreError::InvalidArg("entry not found"));
        };
        let dir = self.entry_dir(id, entry.is_personal);
        if entry.is_personal {
            let p = dir.join("image.png.enc");
            if !p.exists() {
                return Ok(false);
            }
            let plain = self.vault.read_encrypted_bytes(&p)?;
            atomic_write_bytes(dest_path, &plain)?;
            Ok(true)
        } else {
            let p = dir.join("image.png");
            if !p.exists() {
                return Ok(false);
            }
            let key = self.optional_public_blob_key()?;
            let _ = copy_public_blob_to_plain_file(&p, dest_path, key.as_deref())?;
            Ok(true)
        }
    }

    /// Trims the preview image cache policy limits.
    pub fn trim_preview_cache(&mut self, max_items: usize, max_bytes: usize) {
        self.preview_cache.trim(max_items, max_bytes);
    }

    /// Evicts preview and search-text caches down to a compact warm tail without lowering future capacity.
    pub fn trim_memory_caches(&mut self) {
        self.preview_cache.evict_to(4, 512 * 1024);
        self.search_cache.trim(64 * 1024, 64);
    }

    /// Populates `preview_cache` for `id` if the entry still exists in the matching unlocked scope.
    pub fn absorb_preview_cache(&mut self, id: EntryId, personal: bool, bytes: Vec<u8>) {
        let unlocked = self.is_vault_unlocked();
        if self
            .index
            .get(id)
            .is_some_and(|e| e.is_personal == personal && (!personal || unlocked))
        {
            self.preview_cache.insert(id, personal, bytes);
        }
    }

    /// Materializes a stored file or zipped directory attachment to `dest_path`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on locked personal vault, missing file, or extraction limit failure.
    pub fn materialize_attachment_to(
        &self,
        lookup: &AttachmentLookup<'_>,
        dest_path: &Path,
    ) -> Result<(), VnCoreError> {
        let Some(entry) = self.index.get(lookup.id) else {
            return Err(VnCoreError::InvalidArg("entry not found"));
        };
        let src = self.resolve_attachment_source(lookup, entry)?;
        if lookup.is_directory {
            return self.materialize_directory_attachment(&src, dest_path, entry.is_personal);
        }
        if entry.is_personal {
            self.vault.transform_file(&src, dest_path, false)
        } else {
            let key = self.optional_public_blob_key()?;
            copy_public_blob_to_plain_file(&src, dest_path, key.as_deref()).map(|_| ())
        }
    }

    fn materialize_directory_attachment(
        &self,
        src: &Path,
        dest_path: &Path,
        is_personal: bool,
    ) -> Result<(), VnCoreError> {
        let max_items = self.policy.max_import_contents.max(1);
        let max_bytes = self.policy.max_archive_extract_bytes.max(0);
        if is_personal {
            let mut reader = self.vault.open_attachment_read(src)?;
            extract_archive_directory_with_reparse(
                &mut reader,
                dest_path,
                (max_bytes, max_items),
                self.reparse.as_deref(),
            )
            .map(|_| ())
        } else {
            let key = self.optional_public_blob_key()?;
            let mut reader = PublicBlobReader::open(src, key.as_deref())?;
            extract_archive_directory_with_reparse(
                &mut reader,
                dest_path,
                (max_bytes, max_items),
                self.reparse.as_deref(),
            )
            .map(|_| ())
        }
    }

    fn resolve_attachment_source(
        &self,
        lookup: &AttachmentLookup<'_>,
        entry: &ClipboardEntry,
    ) -> Result<PathBuf, VnCoreError> {
        if !is_safe_attachment_name(lookup.stored_name) {
            return Err(VnCoreError::InvalidArg("invalid attachment name"));
        }
        let entry_dir = self.entry_dir(lookup.id, entry.is_personal);
        let disk_name = if entry.is_personal {
            format!("{}.enc", lookup.stored_name)
        } else {
            lookup.stored_name.to_owned()
        };
        Ok(entry_dir.join(disk_name))
    }

    /// Enforces sensitive TTL expiry, retention days, max count, and max total byte budget.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on delete failure.
    pub fn purge_expired(&mut self) -> Result<Vec<EntryId>, VnCoreError> {
        let now_ticks = self.clock.utc_ticks();
        self.purge_expired_at(now_ticks)
    }

    /// Enforces expiry/retention using an explicit UTC tick cutoff (`<= 0` falls back to clock).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on delete failure.
    pub fn purge_expired_at(&mut self, now_utc_ticks: i64) -> Result<Vec<EntryId>, VnCoreError> {
        let now_ticks = self.effective_ticks(now_utc_ticks);
        let mut deleted = self.expire_sensitive_at(now_ticks)?;
        self.prune_retention_quotas(now_ticks, &mut deleted)?;
        Ok(deleted)
    }

    /// Expires only sensitive entries on the short retention timer.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if a deletion fails.
    pub fn expire_sensitive_at(&mut self, now_utc_ticks: i64) -> Result<Vec<EntryId>, VnCoreError> {
        let now_ticks = self.effective_ticks(now_utc_ticks);
        let mut deleted = Vec::new();
        if self.policy.auto_delete_sensitive {
            let ttl_ticks = i64::from(self.policy.sensitive_ttl_seconds.max(0)) * TICKS_PER_SECOND;
            let cutoff = now_ticks.saturating_sub(ttl_ticks);
            let sensitive_ids: Vec<EntryId> = self
                .index
                .iter_ordered()
                .filter(|e| !e.is_personal && e.is_sensitive)
                .map(|e| e.id)
                .collect();
            for id in sensitive_ids {
                if self.should_expire_sensitive(id, cutoff) && self.delete_entry(id)? {
                    deleted.push(id);
                }
            }
        }
        Ok(deleted)
    }

    fn prune_retention_quotas(
        &mut self,
        now_ticks: i64,
        deleted: &mut Vec<EntryId>,
    ) -> Result<(), VnCoreError> {
        let (id_sizes, candidates) = self.collect_public_prune_candidates();
        let cutoff_ticks =
            now_ticks.saturating_sub(i64::from(self.policy.retention_days.max(0)) * TICKS_PER_DAY);
        let plan = plan_prune(
            &candidates,
            cutoff_ticks,
            self.policy.max_unpinned_entries,
            self.policy.max_unpinned_bytes,
        );
        for idx in plan.expired_indices {
            if let Ok(i) = usize::try_from(idx)
                && let Some(&(id, _)) = id_sizes.get(i)
                && self.delete_entry(id)?
            {
                deleted.push(id);
            }
        }
        let mut active_bytes = plan.total_active_bytes;
        self.evict_excess_candidates(
            &id_sizes,
            &plan.evict_candidate_indices,
            (&mut active_bytes, deleted),
        )
    }

    fn collect_public_prune_candidates(&self) -> (Vec<(EntryId, i64)>, Vec<PruneCandidate>) {
        let mut id_sizes = Vec::with_capacity(self.index.len());
        let mut candidates = Vec::with_capacity(self.index.len());
        for (idx, e) in self
            .index
            .iter_ordered()
            .filter(|e| !e.is_personal)
            .enumerate()
        {
            let Ok(entry_index) = i32::try_from(idx) else {
                break;
            };
            id_sizes.push((e.id, e.byte_size));
            candidates.push(PruneCandidate {
                entry_index,
                is_personal: false,
                is_pinned: e.is_pinned,
                is_archived: e.is_archived,
                copied_utc_ticks: e.copied_utc.0,
                byte_size: e.byte_size,
            });
        }
        (id_sizes, candidates)
    }

    fn evict_excess_candidates(
        &mut self,
        id_sizes: &[(EntryId, i64)],
        evict_indices: &[i32],
        state: (&mut i64, &mut Vec<EntryId>),
    ) -> Result<(), VnCoreError> {
        let (active_bytes, deleted) = state;
        let mut active_count = i32::try_from(evict_indices.len()).unwrap_or(i32::MAX);
        let max_entries = self.policy.max_unpinned_entries.max(0);
        let max_bytes = self.policy.max_unpinned_bytes.max(0);
        for &idx in evict_indices {
            if active_count <= max_entries && *active_bytes <= max_bytes {
                break;
            }
            if let Ok(i) = usize::try_from(idx)
                && let Some(&(id, byte_size)) = id_sizes.get(i)
                && self.delete_entry(id)?
            {
                active_count = active_count.saturating_sub(1);
                *active_bytes = active_bytes.saturating_sub(byte_size.max(0));
                deleted.push(id);
            }
        }
        Ok(())
    }

    fn should_expire_sensitive(&self, id: EntryId, cutoff: i64) -> bool {
        let marker = self.entry_dir(id, false).join(".sensitive.utc");
        let Ok(raw) = fs::read_to_string(&marker) else {
            return false;
        };
        let parsed = raw.trim().parse::<i64>();
        let entry = self.index.get(id);
        let action = evaluate_sensitive_expiry(&SensitiveExpiryInput {
            has_entry: entry.is_some(),
            is_pinned: entry.is_some_and(|e| e.is_pinned),
            is_archived: entry.is_some_and(|e| e.is_archived),
            is_personal: entry.is_some_and(|e| e.is_personal),
            has_personal_dir: self.entry_dir(id, true).exists(),
            ticks_valid: parsed.is_ok(),
            marker_ticks: parsed.unwrap_or(0),
            expiry_cutoff_ticks: cutoff,
        });
        match action {
            SensitiveExpiryAction::Protected => {
                let _ = fs::remove_file(&marker);
                false
            }
            SensitiveExpiryAction::Keep => false,
            SensitiveExpiryAction::Expired => true,
        }
    }

    /// Returns custom labels.
    #[must_use]
    pub fn labels(&self) -> &[ClipboardLabel] {
        &self.labels
    }

    /// Creates and persists a new custom label (`label:<32-hex>`).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on empty name or persistence failure.
    pub fn create_label(&mut self, name: &str) -> Result<ClipboardLabel, VnCoreError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(VnCoreError::InvalidArg("label name is empty"));
        }
        let id = format!("label:{}", EntryId::new_random()?.to_n_string());
        let label = ClipboardLabel {
            id,
            name: trimmed.to_owned(),
        };
        self.labels.push(label.clone());
        self.save_labels_to_disk()?;
        Ok(label)
    }

    /// Renames a custom label and persists `labels.json`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on persistence failure.
    pub fn rename_label(&mut self, id: &str, name: &str) -> Result<bool, VnCoreError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(VnCoreError::InvalidArg("label name is empty"));
        }
        let Some(lbl) = self.labels.iter_mut().find(|l| l.id == id) else {
            return Ok(false);
        };
        trimmed.clone_into(&mut lbl.name);
        self.save_labels_to_disk()?;
        Ok(true)
    }

    /// Deletes a custom label and removes it from any tagged entries.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on persistence failure.
    pub fn delete_label(&mut self, id: &str) -> Result<bool, VnCoreError> {
        let before = self.labels.len();
        self.labels.retain(|l| l.id != id);
        if self.labels.len() == before {
            return Ok(false);
        }
        self.save_labels_to_disk()?;
        let affected: Vec<EntryId> = self
            .index
            .iter_ordered()
            .filter(|e| e.groups.iter().any(|g| g.eq_ignore_ascii_case(id)))
            .map(|e| e.id)
            .collect();
        for entry_id in affected {
            let _ = self.assign_label(entry_id, id, false)?;
        }
        if !self.is_vault_unlocked() {
            if !self
                .pending_deleted_labels
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(id))
            {
                self.pending_deleted_labels.push(id.to_owned());
                self.save_pending_deleted_labels_to_disk()?;
            }
        } else if self
            .pending_deleted_labels
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(id))
        {
            self.pending_deleted_labels
                .retain(|existing| !existing.eq_ignore_ascii_case(id));
            self.save_pending_deleted_labels_to_disk()?;
        }
        Ok(true)
    }

    /// Assigns or unassigns a label/group on `entry_id` and persists `entry.json`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on persistence failure.
    pub fn assign_label(
        &mut self,
        entry_id: EntryId,
        label_id: &str,
        assigned: bool,
    ) -> Result<bool, VnCoreError> {
        let Some(mut entry) = self.index.get(entry_id).cloned() else {
            return Ok(false);
        };
        if assigned {
            if !entry
                .groups
                .iter()
                .any(|g| g.eq_ignore_ascii_case(label_id))
            {
                entry.groups.push(label_id.to_owned());
            }
        } else {
            entry.groups.retain(|g| !g.eq_ignore_ascii_case(label_id));
        }
        self.save_updated_entry(&entry)?;
        Ok(true)
    }

    /// Returns persisted category chip order.
    #[must_use]
    pub fn category_order(&self) -> &[String] {
        &self.category_order
    }

    /// Persists category chip order to `category-order.json`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on I/O failure.
    pub fn set_category_order(&mut self, order: Vec<String>) -> Result<(), VnCoreError> {
        self.category_order = order;
        let bytes = serde_json::to_vec(&self.category_order)
            .map_err(|e| VnCoreError::Failure(format!("serialize category order: {e}")))?;
        self.write_history_metadata(&self.root.join("category-order.json"), &bytes)
    }

    fn write_history_metadata(&self, path: &Path, bytes: &[u8]) -> Result<(), VnCoreError> {
        // Previously protected files stay encrypted even after the option is disabled.
        if self.encrypt_history_files
            || (path.try_exists().map_err(history_io_error)? && has_blob_header(path)?)
        {
            write_public_blob_bytes(path, &self.public_blob_cipher(true)?, bytes)
        } else {
            atomic_write_bytes(path, bytes)
        }
    }

    fn read_history_metadata(&self, path: &Path) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
        let key = if has_blob_header(path)? {
            self.optional_public_blob_key()?
        } else {
            None
        };
        read_public_blob_to_vec(path, key.as_deref())
    }

    fn load_labels_from_disk(&mut self) -> Result<(), VnCoreError> {
        let path = self.root.join("labels.json");
        if !path.exists() {
            return Ok(());
        }
        let raw = self.read_history_metadata(&path)?;
        self.labels = serde_json::from_slice(&raw)
            .map_err(|e| VnCoreError::Failure(format!("parse labels.json: {e}")))?;
        Ok(())
    }

    fn save_labels_to_disk(&self) -> Result<(), VnCoreError> {
        let bytes = serde_json::to_vec(&self.labels)
            .map_err(|e| VnCoreError::Failure(format!("serialize labels.json: {e}")))?;
        self.write_history_metadata(&self.root.join("labels.json"), &bytes)
    }

    fn load_category_order_from_disk(&mut self) -> Result<(), VnCoreError> {
        let path = self.root.join("category-order.json");
        if !path.is_file() {
            return Ok(());
        }
        let raw = self.read_history_metadata(&path)?;
        if let Ok(Some(items)) = serde_json::from_slice::<Option<Vec<Option<String>>>>(&raw) {
            self.category_order = items.into_iter().flatten().collect();
        }
        Ok(())
    }

    fn load_pending_deleted_labels_from_disk(&mut self) -> Result<(), VnCoreError> {
        let path = self.root.join("pending-deleted-labels.json");
        if !path.exists() {
            return Ok(());
        }
        let raw = self.read_history_metadata(&path)?;
        self.pending_deleted_labels = serde_json::from_slice(&raw)
            .map_err(|e| VnCoreError::Failure(format!("parse pending-deleted-labels.json: {e}")))?;
        Ok(())
    }

    fn save_pending_deleted_labels_to_disk(&self) -> Result<(), VnCoreError> {
        let path = self.root.join("pending-deleted-labels.json");
        if self.pending_deleted_labels.is_empty() {
            match fs::remove_file(&path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => {
                    return Err(VnCoreError::Failure(format!(
                        "remove pending-deleted-labels.json: {e}"
                    )));
                }
            }
        }
        let bytes = serde_json::to_vec(&self.pending_deleted_labels).map_err(|e| {
            VnCoreError::Failure(format!("serialize pending-deleted-labels.json: {e}"))
        })?;
        self.write_history_metadata(&path, &bytes)
    }

    fn reconcile_pending_deleted_labels(&mut self) -> Result<(), VnCoreError> {
        if self.pending_deleted_labels.is_empty() {
            return Ok(());
        }
        let pending = self.pending_deleted_labels.clone();
        let personal_ids: Vec<EntryId> = self
            .index
            .iter_ordered()
            .filter(|e| e.is_personal)
            .filter(|e| {
                e.groups
                    .iter()
                    .any(|g| pending.iter().any(|del| g.eq_ignore_ascii_case(del)))
            })
            .map(|e| e.id)
            .collect();
        for id in personal_ids {
            if let Some(mut entry) = self.index.get(id).cloned() {
                entry
                    .groups
                    .retain(|g| !pending.iter().any(|del| g.eq_ignore_ascii_case(del)));
                self.save_updated_entry(&entry)?;
            }
        }
        if self.unreadable.iter().any(|&(_, personal)| personal) {
            return Ok(());
        }
        self.pending_deleted_labels.clear();
        self.save_pending_deleted_labels_to_disk()
    }

    fn has_verified_personal_entry(&self, personal_entry_dir: &Path, id: EntryId) -> bool {
        if !self.is_vault_unlocked() {
            return false;
        }
        self.vault
            .read_encrypted_bytes(&personal_entry_dir.join("entry.json.enc"))
            .ok()
            .and_then(|plain| serde_json::from_slice::<ClipboardEntry>(&plain).ok())
            .is_some_and(|e| e.id == id && e.is_personal)
    }

    fn reconcile_interrupted_moves(&self) -> Result<(), VnCoreError> {
        let items_root = self.public_dir();
        let personal_root = self.personal_dir();
        for base in [&items_root, &personal_root] {
            let Ok(iter) = fs::read_dir(base) else {
                continue;
            };
            for item in iter.flatten() {
                let path = item.path();
                if pending_delete_id(&path).is_some() {
                    remove_pending_delete_tolerant(&path, self.reparse.as_deref())?;
                } else if path.is_dir() && path.join(".moving").exists() {
                    remove_dir_tolerant(&path, self.reparse.as_deref())?;
                }
            }
        }
        self.reconcile_staging_dir(&items_root, &personal_root)?;
        self.reconcile_personal_move_duplicates(&items_root, &personal_root)
    }

    fn reconcile_personal_move_duplicates(
        &self,
        items_root: &Path,
        personal_root: &Path,
    ) -> Result<(), VnCoreError> {
        let staging_dir = self.root.join("staging");
        let Ok(iter) = fs::read_dir(personal_root) else {
            return Ok(());
        };
        for item in iter.flatten() {
            let path = item.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if path.is_dir()
                && !path.join(".moving").exists()
                && let Some(dir_id) = EntryId::parse_str(name)
            {
                let marker = staging_dir.join(format!("committed-personal-{name}"));
                let dup_public = items_root.join(name);
                if dup_public.is_dir()
                    && (marker.is_file() || self.has_verified_personal_entry(&path, dir_id))
                {
                    remove_dir_tolerant(&dup_public, self.reparse.as_deref())?;
                }
                if marker.is_file()
                    && let Err(e) = fs::remove_file(&marker)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(VnCoreError::Failure(format!(
                        "remove move commit marker: {e}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn reconcile_staging_dir(
        &self,
        items_root: &Path,
        personal_root: &Path,
    ) -> Result<(), VnCoreError> {
        let Ok(iter) = fs::read_dir(self.root.join("staging")) else {
            return Ok(());
        };
        for item in iter.flatten() {
            let path = item.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !path.is_dir() {
                continue;
            }
            if let Some((orig, other)) = resolve_staging_trash_pair(name, items_root, personal_root)
            {
                if (!other.is_dir() || other.join(".moving").exists()) && !orig.exists() {
                    let _ = fs::rename(&path, &orig);
                } else {
                    remove_dir_tolerant(&path, self.reparse.as_deref())?;
                }
            } else if name.starts_with("move-")
                || name.starts_with("src-trash-")
                || name.starts_with("dst-trash-")
            {
                remove_dir_tolerant(&path, self.reparse.as_deref())?;
            }
        }
        Ok(())
    }

    fn load_entries_dir(&mut self, dir: &Path, personal: bool) -> Result<(), VnCoreError> {
        let listing = fs::read_dir(dir)
            .map_err(|e| VnCoreError::Failure(format!("open clipboard history: {e}")))?;
        self.unreadable.retain(|&(_, scope)| scope != personal);
        for item in listing {
            let item =
                item.map_err(|e| VnCoreError::Failure(format!("list clipboard history: {e}")))?;
            let Some(id) = item.file_name().to_str().and_then(EntryId::parse_str) else {
                continue;
            };
            self.load_or_defer_entry(id, personal, &item.path());
        }
        Ok(())
    }

    fn load_or_defer_entry(&mut self, id: EntryId, personal: bool, dir: &Path) {
        match self.read_history_entry(dir, personal) {
            Ok(entry) if entry.id == id && entry.is_personal == personal => self.index.put(entry),
            _ => self.unreadable.push((id, personal)),
        }
    }

    fn read_history_entry(
        &self,
        dir: &Path,
        personal: bool,
    ) -> Result<ClipboardEntry, VnCoreError> {
        let bytes = if personal {
            self.vault
                .read_encrypted_bytes(&dir.join("entry.json.enc"))?
        } else {
            let path = dir.join("entry.json");
            Zeroizing::new(match self.record_log.read_shared(&path)? {
                RecordReadStatus::Authenticated(data) => data,
                RecordReadStatus::LegacyPlaintext => fs::read(path)
                    .map_err(|e| VnCoreError::Failure(format!("read clipboard record: {e}")))?,
                RecordReadStatus::NotFound => {
                    return Err(VnCoreError::InvalidArg("missing clipboard record"));
                }
            })
        };
        serde_json::from_slice(&bytes)
            .map_err(|e| VnCoreError::Failure(format!("parse clipboard record: {e}")))
    }

    /// Retry only the missing records. True means that some are still unavailable.
    /// # Errors
    /// Returns an error if reconciling deleted personal labels fails.
    pub fn retry_unreadable_entries(&mut self) -> Result<bool, VnCoreError> {
        for (id, personal) in std::mem::take(&mut self.unreadable) {
            self.load_or_defer_entry(id, personal, &self.entry_dir(id, personal));
        }
        if self.is_vault_unlocked() {
            self.reconcile_pending_deleted_labels()?;
        }
        Ok(!self.unreadable.is_empty())
    }

    /// Whether a refresh needs to retry any records.
    #[must_use]
    pub fn has_unreadable_entries(&self) -> bool {
        !self.unreadable.is_empty()
    }

    fn public_dir(&self) -> PathBuf {
        self.root.join("items")
    }

    fn personal_dir(&self) -> PathBuf {
        self.root.join("personal")
    }

    fn entry_dir(&self, id: EntryId, is_personal: bool) -> PathBuf {
        let base = if is_personal {
            self.personal_dir()
        } else {
            self.public_dir()
        };
        base.join(id.to_n_string())
    }
    fn resolve_preview_png(
        &self,
        capture: &ClipboardCapture,
        files: &[ClipboardFile],
        dir_and_scope: &(&Path, bool),
    ) -> Result<Option<Vec<u8>>, VnCoreError> {
        if let Some(png) = &capture.image_png {
            return Ok(Some(png.clone()));
        }
        let &(entry_dir, to_personal) = dir_and_scope;
        for file in files {
            if file.is_directory || !is_image_path(&file.name) {
                continue;
            }
            let raw =
                self.read_stored_attachment_bytes(entry_dir, &file.stored_name, to_personal)?;
            if let Ok(preview) = create_attachment_preview_png(&raw, super::preview::PREVIEW_EDGE) {
                return Ok(Some(preview));
            }
        }
        Ok(None)
    }

    fn read_stored_attachment_bytes(
        &self,
        entry_dir: &Path,
        stored_name: &str,
        to_personal: bool,
    ) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
        if to_personal {
            let stored = entry_dir.join(format!("{stored_name}.enc"));
            let cipher = self.vault.clone_cipher()?;
            super::vault::read_vnc1_to_vec(&cipher, &stored)
        } else {
            let stored = entry_dir.join(stored_name);
            let key = self.optional_public_blob_key()?;
            read_public_blob_to_vec(&stored, key.as_deref())
        }
    }
}

fn history_io_error(error: impl std::fmt::Display) -> VnCoreError {
    VnCoreError::Failure(format!("inspect clipboard history file: {error}"))
}

fn has_blob_header(path: &Path) -> Result<bool, VnCoreError> {
    let mut file = fs::File::open(path).map_err(history_io_error)?;
    let mut magic = [0_u8; PUBLIC_BLOB_MAGIC.len()];
    match file.read_exact(&mut magic) {
        Ok(()) => Ok(magic == PUBLIC_BLOB_MAGIC),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(history_io_error(error)),
    }
}

fn resolve_incoming_image_fingerprint(q: &DedupQuery<'_>) -> Option<String> {
    if q.fingerprint.starts_with("image-v2:") {
        return Some(q.fingerprint.to_owned());
    }
    let &[path] = q.paths else {
        return None;
    };
    if !is_image_path(path) {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    if meta.len() > MAX_SCREENSHOT_FILE_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let hash = hash_encoded_image_sha256(&bytes).ok()?;
    Some(format!("image-v2:{}", hex_upper(&hash)))
}

fn attachment_names(target: &AttachTarget<'_>, is_dir: bool) -> (String, String, String) {
    let display_name = target
        .src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_owned();
    let stored_name = if is_dir {
        format!("{}.zip", target.idx)
    } else {
        format!("{}.bin", target.idx)
    };
    let disk_name = if target.to_personal {
        format!("{stored_name}.enc")
    } else {
        stored_name.clone()
    };
    (display_name, stored_name, disk_name)
}

fn copy_zeroized_stream(
    reader: &mut dyn Read,
    out: &mut dyn std::io::Write,
) -> Result<u64, VnCoreError> {
    let mut buf = Zeroizing::new(vec![0u8; 64 * 1024]);
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| VnCoreError::Failure(format!("read encrypted stream: {e}")))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .map_err(|e| VnCoreError::Failure(format!("write encrypted stream: {e}")))?;
        total = total.saturating_add(n as u64);
    }
    Ok(total)
}

fn sync_sensitive_marker(entry_dir: &Path, entry: &ClipboardEntry) -> Result<(), VnCoreError> {
    let marker = entry_dir.join(".sensitive.utc");
    if entry.is_sensitive && !entry.is_personal && !entry.is_pinned && !entry.is_archived {
        let bytes = entry.copied_utc.0.to_string();
        atomic_write_bytes(&marker, bytes.as_bytes())?;
    } else if marker.exists() {
        let _ = fs::remove_file(&marker);
    }
    Ok(())
}

fn compute_fingerprint(
    capture: &ClipboardCapture,
    kind: ClipboardKind,
    paths: &[&str],
    byte_size: i64,
) -> String {
    if kind == ClipboardKind::Image {
        if let Some(fp) = &capture.image_pixel_fingerprint {
            return fp.clone();
        }
        if let Some(png) = &capture.image_png {
            if let Ok(hash) = hash_encoded_image_sha256(png) {
                return format!("image-v2:{}", hex_upper(&hash));
            }
            let raw_hash: [u8; 32] = Sha256::digest(png).into();
            return format!("image-raw:{}", hex_upper(&raw_hash));
        }
    }
    let mut h = Sha256::new();
    h.update((kind as i32).to_le_bytes());
    h.update(capture.text.as_bytes());
    h.update([0]);
    h.update(capture.html.as_bytes());
    h.update([0]);
    h.update(byte_size.to_le_bytes());
    for p in paths {
        h.update(p.as_bytes());
        h.update([0]);
    }
    hex_upper(&h.finalize())
}

fn is_capture_sensitive(capture: &ClipboardCapture, files: &[ClipboardFile]) -> bool {
    files.iter().any(|f| is_sensitive_file_name(&f.name))
        || [&capture.text, &capture.html, &capture.rtf]
            .into_iter()
            .any(|field| {
                analyze(field, &capture.source_app, &capture.source_executable).should_mask()
            })
}

fn is_screenshot_capture(capture: &ClipboardCapture) -> bool {
    is_screenshot_source_app(&capture.source_app)
        || is_screenshot_source_app(extract_executable_stem(capture.source_executable.trim()))
}

fn sanitize_capture_source(capture: &ClipboardCapture) -> (String, String) {
    if is_system_clipboard_host(&capture.source_app, &capture.source_executable) {
        (String::new(), String::new())
    } else {
        (
            capture.source_app.clone(),
            capture.source_executable.clone(),
        )
    }
}

fn merge_duplicate_source(entry: &mut ClipboardEntry, q: &DedupQuery<'_>) {
    let incoming_shot_file = q.paths.len() == 1
        && Path::new(q.paths[0])
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_screenshot_file_name);
    if !entry.is_sensitive
        && entry.kind == ClipboardKind::Image
        && entry.title == "Image"
        && (is_screenshot_capture(q.capture) || incoming_shot_file)
    {
        "Screenshot".clone_into(&mut entry.title);
    }
    if is_system_clipboard_host(&q.capture.source_app, &q.capture.source_executable) {
        if is_system_clipboard_host(&entry.source_app, &entry.source_executable) {
            entry.source_app.clear();
            entry.source_executable.clear();
        }
        return;
    }
    if !q.capture.source_app.is_empty() {
        entry.source_app.clone_from(&q.capture.source_app);
    }
    if !q.capture.source_executable.is_empty() {
        entry
            .source_executable
            .clone_from(&q.capture.source_executable);
    }
}

fn build_entry_metadata(
    pending: &PendingEntry<'_>,
    files: &[ClipboardFile],
    byte_size: i64,
) -> ClipboardEntry {
    let capture = pending.capture;
    let is_sensitive = is_capture_sensitive(capture, files);
    let resolved_title = resolve_import_title(files, pending.kind, capture);
    let (title, preview, masked_preview) =
        resolve_entry_display(&resolved_title, pending.kind, capture, is_sensitive);
    let (source_app, source_executable) = sanitize_capture_source(capture);
    ClipboardEntry {
        id: pending.id,
        kind: pending.kind,
        title,
        preview,
        masked_preview,
        file_count: i32::try_from(files.len()).unwrap_or(i32::MAX),
        primary_extension: primary_file_ext(files),
        fingerprint: pending.fingerprint.to_owned(),
        source_app,
        source_executable,
        groups: collect_entry_group_names(&capture.text, &resolved_title, !files.is_empty()),
        copied_utc: UtcTicks(pending.now_ticks),
        byte_size,
        is_sensitive,
        sensitivity_version: DETECTOR_VERSION,
        is_pinned: false,
        is_personal: pending.to_personal,
        is_archived: false,
    }
}

fn primary_file_ext(files: &[ClipboardFile]) -> String {
    if files.len() == 1 && !files[0].is_directory {
        Path::new(&files[0].name)
            .extension()
            .and_then(|e| e.to_str())
            .map_or_else(String::new, |e| format!(".{}", e.to_ascii_lowercase()))
    } else {
        String::new()
    }
}

fn resolve_import_title<'a>(
    files: &'a [ClipboardFile],
    kind: ClipboardKind,
    capture: &'a ClipboardCapture,
) -> std::borrow::Cow<'a, str> {
    if files.is_empty() {
        return if kind == ClipboardKind::Image {
            let label = if is_screenshot_capture(capture) {
                "Screenshot"
            } else {
                "Image"
            };
            std::borrow::Cow::Borrowed(label)
        } else {
            std::borrow::Cow::Borrowed(capture.text.trim())
        };
    }
    if files.len() == 1 {
        let is_shot = is_screenshot_file_name(&files[0].name)
            || (kind == ClipboardKind::Image && is_screenshot_capture(capture));
        return if is_shot {
            std::borrow::Cow::Borrowed("Screenshot")
        } else {
            std::borrow::Cow::Borrowed(files[0].name.as_str())
        };
    }
    let mut joined = String::new();
    for (idx, f) in files.iter().enumerate() {
        if idx > 0 {
            joined.push_str(", ");
        }
        joined.push_str(&f.name);
    }
    std::borrow::Cow::Owned(joined)
}

fn resolve_entry_display(
    resolved_title: &str,
    kind: ClipboardKind,
    capture: &ClipboardCapture,
    is_sensitive: bool,
) -> (String, String, String) {
    let mut preview = prefix_utf16_chars(resolved_title, 1024).to_owned();
    if kind == ClipboardKind::Color
        && let Some(hex) = try_extract_hex_color(&capture.text)
    {
        preview = hex;
    }
    if is_sensitive {
        let mask = super::sensitive::MASK.to_owned();
        return (mask.clone(), mask, create_layout_mask(&preview).to_owned());
    }
    let display_title = prefix_utf16_chars(resolved_title, 120).to_owned();
    (display_title, preview, String::new())
}

fn collect_entry_group_names(text: &str, title: &str, include_title: bool) -> Vec<String> {
    let names = if include_title {
        let mut combined = String::with_capacity(text.len().min(65_536) + 1 + title.len());
        let prefix = if text.len() <= 65_536 {
            text
        } else {
            &text[..text.floor_char_boundary(65_536)]
        };
        combined.push_str(prefix);
        combined.push(' ');
        combined.push_str(title);
        classify_group_names(&combined)
    } else {
        classify_group_names(text)
    };
    names.into_iter().map(str::to_owned).collect()
}

fn constant_time_str_eq(a: &str, b: &str) -> bool {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hex_upper(bytes: &[u8]) -> String {
    crate::encode_hex_upper(bytes)
}

fn duplicate_import_result(entry: ClipboardEntry, counts: (i32, i32)) -> ClipboardImportResult {
    ClipboardImportResult {
        byte_size: entry.byte_size,
        entry: Some(entry.clone()),
        entries: vec![entry],
        imported_count: counts.0,
        failed_count: counts.1,
        ..ClipboardImportResult::default()
    }
}

fn pending_delete_id(path: &Path) -> Option<EntryId> {
    EntryId::parse_str(path.file_name()?.to_str()?.strip_prefix("delete-")?)
}

enum RemoveTreeError {
    Missing,
    Locked,
    Failure(VnCoreError),
}

fn is_sharing_or_lock_error(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(err.raw_os_error(), Some(32 | 33))
}

fn remove_pending_delete(
    path: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<bool, VnCoreError> {
    match remove_tree_for_store(path, reparse) {
        Ok(()) => Ok(true),
        Err(RemoveTreeError::Missing) => Ok(false),
        Err(RemoveTreeError::Locked) => Err(VnCoreError::Failure(format!(
            "delete staged clipboard entry is locked: {}",
            path.display()
        ))),
        Err(RemoveTreeError::Failure(err)) => Err(err),
    }
}

fn remove_pending_delete_tolerant(
    path: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), VnCoreError> {
    match remove_tree_for_store(path, reparse) {
        Ok(()) | Err(RemoveTreeError::Missing | RemoveTreeError::Locked) => Ok(()),
        Err(RemoveTreeError::Failure(err)) => Err(err),
    }
}

fn remove_dir_tolerant(
    path: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), VnCoreError> {
    match remove_tree_for_store(path, reparse) {
        Ok(()) | Err(RemoveTreeError::Missing | RemoveTreeError::Locked) => Ok(()),
        Err(RemoveTreeError::Failure(err)) => Err(err),
    }
}

fn remove_tree_for_store(
    path: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), RemoveTreeError> {
    if let Some(inspector) = reparse {
        return safe_delete_path(path, SafeDeleteMode::Directory, &[], inspector)
            .map_err(RemoveTreeError::Failure);
    }
    fs::remove_dir_all(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            RemoveTreeError::Missing
        } else if is_sharing_or_lock_error(&e) {
            RemoveTreeError::Locked
        } else {
            RemoveTreeError::Failure(VnCoreError::Failure(format!(
                "remove clipboard directory {}: {e}",
                path.display()
            )))
        }
    })
}

fn apply_batch_entry_fields(
    entry: &mut ClipboardEntry,
    req: &BatchEntryUpdate,
    filtered_groups: Option<&[String]>,
    valid_add_group: Option<&str>,
) -> bool {
    let mut dirty = false;
    if let Some(p) = req.pinned.filter(|&p| entry.is_pinned != p) {
        entry.is_pinned = p;
        dirty = true;
    }
    if let Some(a) = req.archived.filter(|&a| entry.is_archived != a) {
        entry.is_archived = a;
        dirty = true;
    }
    if let Some(groups) = filtered_groups.filter(|&g| entry.groups != g) {
        entry.groups = groups.to_vec();
        dirty = true;
    }
    if let Some(label) = valid_add_group
        && !entry.groups.iter().any(|g| g.eq_ignore_ascii_case(label))
    {
        entry.groups.push(label.to_owned());
        dirty = true;
    }
    dirty
}

fn resolve_staging_trash_pair(
    name: &str,
    items_root: &Path,
    personal_root: &Path,
) -> Option<(PathBuf, PathBuf)> {
    if let Some(id_str) = name.strip_prefix("src-trash-items-")
        && EntryId::parse_str(id_str).is_some()
    {
        return Some((items_root.join(id_str), personal_root.join(id_str)));
    }
    if let Some(id_str) = name.strip_prefix("src-trash-personal-")
        && EntryId::parse_str(id_str).is_some()
    {
        return Some((personal_root.join(id_str), items_root.join(id_str)));
    }
    None
}

struct MovePaths<'a> {
    src: &'a Path,
    dst: &'a Path,
    stage: &'a Path,
}

fn clear_move_trash_dirs(
    src_trash: &Path,
    dst_trash: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), VnCoreError> {
    for trash in [src_trash, dst_trash] {
        match remove_tree_for_store(trash, reparse) {
            Ok(()) | Err(RemoveTreeError::Missing) => {}
            Err(RemoveTreeError::Locked) => {
                return Err(VnCoreError::Failure(format!(
                    "staged move directory is locked: {}",
                    trash.display()
                )));
            }
            Err(RemoveTreeError::Failure(err)) => return Err(err),
        }
    }
    Ok(())
}

fn commit_staged_move(
    paths: &MovePaths<'_>,
    (staging_root, to_personal): (&Path, bool),
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), VnCoreError> {
    let raw_name = paths
        .stage
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("m");
    let id_suffix = raw_name.strip_prefix("move-").unwrap_or(raw_name);
    let src_scope = if to_personal { "items" } else { "personal" };
    let src_trash = staging_root.join(format!("src-trash-{src_scope}-{id_suffix}"));
    let dst_trash = staging_root.join(format!("dst-trash-{id_suffix}"));
    clear_move_trash_dirs(&src_trash, &dst_trash, reparse)?;
    if let Err(err) = fs::rename(paths.src, &src_trash) {
        let _ = remove_tree_for_store(paths.stage, reparse);
        return Err(VnCoreError::Failure(format!(
            "remove source move dir: {err}"
        )));
    }
    let commit_marker =
        to_personal.then(|| staging_root.join(format!("committed-personal-{id_suffix}")));
    let had_dst = paths.dst.exists() && fs::rename(paths.dst, &dst_trash).is_ok();
    swap_stage_into_dest(paths, had_dst.then_some(&dst_trash), &src_trash, reparse)?;
    if let Some(marker) = &commit_marker {
        let _ = atomic_write_bytes(marker, b"1");
    }
    let _ = remove_tree_for_store(&src_trash, reparse);
    let _ = remove_tree_for_store(&dst_trash, reparse);
    if let Some(marker) = &commit_marker {
        let _ = fs::remove_file(marker);
    }
    Ok(())
}

fn swap_stage_into_dest(
    paths: &MovePaths<'_>,
    dst_trash: Option<&PathBuf>,
    src_trash: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), VnCoreError> {
    if let Some(parent) = paths.dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(err) = fs::rename(paths.stage, paths.dst) {
        if let Some(dt) = dst_trash {
            let _ = fs::rename(dt, paths.dst);
        }
        let _ = fs::rename(src_trash, paths.src);
        let _ = remove_tree_for_store(paths.stage, reparse);
        return Err(VnCoreError::Failure(format!("commit dest move dir: {err}")));
    }
    Ok(())
}

fn normalize_walk_path(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let lossy = canon.to_string_lossy();
    let trimmed = lossy.strip_prefix(r"\\?\").unwrap_or(&lossy);
    trimmed
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

fn should_skip_walk_path(ctx: &WalkCtx<'_>, candidate: &Path) -> bool {
    let Some(excl) = ctx.exclude_norm.as_deref() else {
        return false;
    };
    let cand = normalize_walk_path(candidate);
    cand == excl
        || cand
            .strip_prefix(excl)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Deterministic recursive directory walker bounded by `max_entries` and rejecting reparse links.
fn walk_directory_entries(
    root: &Path,
    max_entries: usize,
    reparse: Option<&dyn FileReparseInspector>,
    exclude_root: Option<&Path>,
) -> Result<Vec<ScannedEntry>, VnCoreError> {
    let mut out = Vec::new();
    let ctx = WalkCtx {
        base: root,
        exclude_norm: exclude_root.map(normalize_walk_path),
        max_entries,
        reparse,
    };
    if should_skip_walk_path(&ctx, root) {
        return Ok(out);
    }
    validate_reparse_entry(root, reparse)?;
    walk_recursive(&ctx, root, &mut out)?;
    Ok(out)
}

fn walk_recursive(
    ctx: &WalkCtx<'_>,
    dir: &Path,
    out: &mut Vec<ScannedEntry>,
) -> Result<(), VnCoreError> {
    let mut children = Vec::new();
    for child in fs::read_dir(dir)
        .map_err(|e| VnCoreError::Failure(format!("read_dir {}: {e}", dir.display())))?
    {
        let child = child
            .map_err(|e| VnCoreError::Failure(format!("read entry {}: {e}", dir.display())))?;
        children.push(child.path());
    }
    children.sort();
    for path in children {
        if should_skip_walk_path(ctx, &path) {
            continue;
        }
        if out.len() >= ctx.max_entries {
            return Err(VnCoreError::LimitExceeded(
                "directory import exceeds max contents",
            ));
        }
        validate_reparse_entry(&path, ctx.reparse)?;
        push_walked_path(ctx, &path, out)?;
    }
    Ok(())
}

fn validate_reparse_entry(
    path: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), VnCoreError> {
    if let Some(insp) = reparse
        && let Some(meta) = insp.inspect_entry(path)?
        && (meta.attributes & FILE_ATTR_REPARSE_POINT) != 0
    {
        if !is_cloud_placeholder_tag(meta.reparse_tag) {
            return Err(VnCoreError::InvalidArg(
                "symbolic links and junctions cannot be archived",
            ));
        }
        if (meta.attributes & DEHYDRATED_ATTR_MASK) != 0 {
            return Err(VnCoreError::InvalidArg(
                "dehydrated cloud placeholder rejected",
            ));
        }
        return Ok(());
    }
    if let Ok(sym) = fs::symlink_metadata(path)
        && sym.file_type().is_symlink()
    {
        return Err(VnCoreError::InvalidArg(
            "symbolic links and junctions cannot be archived",
        ));
    }
    Ok(())
}

fn push_walked_path(
    ctx: &WalkCtx<'_>,
    path: &Path,
    out: &mut Vec<ScannedEntry>,
) -> Result<(), VnCoreError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| VnCoreError::Failure(format!("stat {}: {e}", path.display())))?;
    let rel = path
        .strip_prefix(ctx.base)
        .map_err(|_| VnCoreError::InvalidArg("relative path strip failed"))?
        .to_string_lossy()
        .replace('\\', "/");
    let modified = metadata_modified_unix_secs(&meta);
    if meta.is_dir() {
        out.push(ScannedEntry {
            path: path.to_path_buf(),
            relative_name: rel,
            is_dir: true,
            size: 0,
            modified_unix_secs: modified,
        });
        walk_recursive(ctx, path, out)?;
    } else if meta.is_file() {
        out.push(ScannedEntry {
            path: path.to_path_buf(),
            relative_name: rel,
            is_dir: false,
            size: meta.len(),
            modified_unix_secs: modified,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;

    struct TestClock(AtomicI64);
    impl Clock for TestClock {
        fn monotonic_ms(&self) -> u64 {
            1000
        }
        fn utc_ticks(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct EchoProtector;
    impl SecretProtector for EchoProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0xA5).collect())
        }
        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0xA5).collect())
        }
    }

    fn temp_store_root(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        let n = EntryId::new_random().unwrap().to_n_string();
        p.push(format!("vnotch_m08_store_{tag}_{n}"));
        p
    }

    fn make_test_store(root: PathBuf, policy: ClipboardPolicy) -> (ClipboardStore, Arc<TestClock>) {
        let clock = Arc::new(TestClock(AtomicI64::new(639_000_000_000_000_000)));
        let deps = ClipboardStoreDeps {
            clock: clock.clone(),
            protector: Arc::new(EchoProtector),
            replacer: None,
            reparse: None,
        };
        let mut store = ClipboardStore::new(root, policy, deps);
        store.initialize().unwrap();
        (store, clock)
    }

    #[test]
    fn search_backfill_bounds_retained_capacity_and_entry_count() {
        let mut fill = SearchBackfill::default();
        fill.push(
            EntryId([0; 16]),
            String::with_capacity(MAX_BACKFILL_BYTES + 1),
        );
        assert_eq!(fill.entries, []);
        for _ in 0..=MAX_BACKFILL_ITEMS {
            fill.push(EntryId([1; 16]), String::from("hit"));
        }
        assert_eq!(fill.entries.len(), MAX_BACKFILL_ITEMS);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn separated_files_keep_labels_after_approval_and_reject_oversized_batches() {
        let root = temp_store_root("approval-label");
        let (mut store, _) = make_test_store(
            root.clone(),
            ClipboardPolicy {
                max_unpinned_bytes: 8,
                approval_threshold_bytes: 3,
                ..Default::default()
            },
        );
        let label = store.create_label("Work").unwrap();
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        fs::write(&a, b"abcd").unwrap();
        fs::write(&b, b"efgh").unwrap();
        let capture = ClipboardCapture {
            file_paths: vec![
                a.to_string_lossy().into_owned(),
                b.to_string_lossy().into_owned(),
            ],
            target_category: Some(label.id.clone()),
            separate_files: true,
            ..Default::default()
        };
        assert!(store.import(&capture, false).unwrap().needs_approval);
        let res = store.import(&capture, true).unwrap();
        assert_eq!(res.entries.len(), 2);
        assert!(res.entries.iter().all(|e| e.groups.contains(&label.id)));
        fs::write(&a, b"abcde").unwrap();
        assert!(matches!(
            store.import(&capture, true),
            Err(VnCoreError::LimitExceeded(_))
        ));
        assert!(res.entries.iter().all(|e| store.get_entry(e.id).is_some()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn approved_import_respects_quota_and_applies_target_before_pruning() {
        let root = temp_store_root("import-quota");
        let (mut store, _) = make_test_store(
            root.clone(),
            ClipboardPolicy {
                max_unpinned_bytes: 8,
                approval_threshold_bytes: 4,
                ..ClipboardPolicy::default()
            },
        );
        let mut capture = ClipboardCapture {
            text: "old".into(),
            ..Default::default()
        };
        let old = store.import(&capture, true).unwrap().entry.unwrap();
        capture.text = "oversized".into();
        assert!(matches!(
            store.import(&capture, true),
            Err(VnCoreError::LimitExceeded(_))
        ));
        assert!(store.get_entry(old.id).is_some());
        capture.target_category = Some("Pin".into());
        assert!(store.import(&capture, false).unwrap().needs_approval);
        let pinned = store.import(&capture, true).unwrap().entry.unwrap();
        assert!(store.get_entry(pinned.id).unwrap().is_pinned);
        assert!(store.get_entry(old.id).is_some());
        capture.target_category = Some("Archive".into());
        assert!(
            store
                .import(&capture, true)
                .unwrap()
                .entry
                .unwrap()
                .is_archived
        );
        let _ = fs::remove_dir_all(root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_import_limits_and_sensitive_scans() {
        let root = temp_store_root("limits");
        let policy = ClipboardPolicy {
            max_import_items: 2,
            ..ClipboardPolicy::default()
        };
        let (mut store, _) = make_test_store(root.clone(), policy);
        let too_many = ClipboardCapture {
            file_paths: vec![r"C:\a.txt".into(), r"C:\b.txt".into(), r"C:\c.txt".into()],
            ..ClipboardCapture::default()
        };
        assert!(matches!(
            store.import(&too_many, true),
            Err(VnCoreError::LimitExceeded(_))
        ));
        let html_sens = ClipboardCapture {
            text: "benign".into(),
            html: "password=SuperSecretValue1234!".into(),
            ..ClipboardCapture::default()
        };
        let sens = store.import(&html_sens, true).unwrap().entry.unwrap();
        assert!(sens.is_sensitive && sens.masked_preview == super::super::sensitive::MASK);
        let rtf_sens = ClipboardCapture {
            text: "benign".into(),
            rtf: r"{\rtf1 ghp_1234567890abcdefghijklmnopqrstuvwxyz}".into(),
            ..ClipboardCapture::default()
        };
        assert!(
            store
                .import(&rtf_sens, true)
                .unwrap()
                .entry
                .unwrap()
                .is_sensitive
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_import_title_and_preview_caps() {
        let root = temp_store_root("caps");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let capped = store
            .import(
                &ClipboardCapture {
                    text: "x".repeat(1500),
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        assert_eq!(
            (
                capped.title.encode_utf16().count(),
                capped.preview.encode_utf16().count()
            ),
            (120, 1024)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_import_search_and_auto_groups() {
        let root = temp_store_root("search");
        let (mut store, clock) = make_test_store(root.clone(), ClipboardPolicy::default());
        let cap = ClipboardCapture {
            text: "https://example.com/project".to_owned(),
            source_app: "Browser".to_owned(),
            image_png: Some(vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4]),
            ..ClipboardCapture::default()
        };
        let entry = store.import(&cap, true).unwrap().entry.unwrap();
        assert!(entry.kind == ClipboardKind::Image && entry.groups.iter().any(|g| g == "Work"));
        let pub_img = root
            .join("items")
            .join(entry.id.to_n_string())
            .join("image.png");
        assert!(fs::read(pub_img).unwrap().starts_with(b"VNPBLOB1"));
        let req = SearchPageRequest {
            category: "All".into(),
            query: "example".into(),
            now_ticks: clock.utc_ticks(),
            ..SearchPageRequest::default()
        };
        assert_eq!(store.search_page(&req).cards.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_personal_move_and_lock() {
        let root = temp_store_root("personal");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let cap = ClipboardCapture {
            text: "secret personal note".to_owned(),
            ..ClipboardCapture::default()
        };
        let entry = store.import(&cap, true).unwrap().entry.unwrap();
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        assert!(root.join("personal-key.json").is_file());
        assert!(store.move_to_personal(entry.id).unwrap().is_personal);
        let p_dir = root.join("personal").join(entry.id.to_n_string());
        assert!(
            fs::read(p_dir.join("entry.json.enc"))
                .unwrap()
                .starts_with(b"VNC1")
        );
        assert!(
            fs::read(p_dir.join("content.json.enc"))
                .unwrap()
                .starts_with(b"VNC1")
        );
        assert!(!p_dir.join("entry.json").exists() && store.read_content(entry.id).is_ok());
        store.lock_personal();
        assert!(store.read_content(entry.id).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_file_vnpblob1_and_personal_vault_roundtrip() {
        let root = temp_store_root("files");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let src_dir = root.join("src_files");
        fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("notes.txt");
        fs::write(&src_file, b"file payload vnpblob1").unwrap();
        let cap = ClipboardCapture {
            file_paths: vec![src_file.to_string_lossy().into_owned()],
            ..ClipboardCapture::default()
        };
        let f_entry = store.import(&cap, true).unwrap().entry.unwrap();
        let pub_blob = root
            .join("items")
            .join(f_entry.id.to_n_string())
            .join("0.bin");
        assert!(fs::read(&pub_blob).unwrap().starts_with(b"VNPBLOB1"));
        let exported_pub = root.join("exported_pub.txt");
        let lookup = AttachmentLookup {
            id: f_entry.id,
            stored_name: "0.bin",
            is_directory: false,
        };
        store
            .materialize_attachment_to(&lookup, &exported_pub)
            .unwrap();
        assert_eq!(fs::read(&exported_pub).unwrap(), b"file payload vnpblob1");
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        assert!(store.move_to_personal(f_entry.id).unwrap().is_personal);
        let enc_blob = root
            .join("personal")
            .join(f_entry.id.to_n_string())
            .join("0.bin.enc");
        assert!(fs::read(&enc_blob).unwrap().starts_with(b"VNC1"));
        assert!(!store.move_to_public(f_entry.id).unwrap().is_personal && pub_blob.is_file());
        let _ = fs::remove_dir_all(&root);
    }

    fn make_solid_png_2x2() -> Vec<u8> {
        use super::super::preview::{BgraImageDims, encode_bgra32_to_png};
        let bgra = [
            10, 20, 200, 255, 30, 40, 210, 255, 50, 60, 220, 255, 70, 80, 230, 255,
        ];
        encode_bgra32_to_png(
            &bgra,
            BgraImageDims {
                width: 2,
                height: 2,
                stride: 8,
            },
            1024 * 1024,
        )
        .unwrap()
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn screenshot_dedup_bitmap_then_png() {
        let png = make_solid_png_2x2();
        let root = temp_store_root("ss_order1");
        let (mut store, clock) = make_test_store(root.clone(), ClipboardPolicy::default());
        fs::create_dir_all(&root).unwrap();
        let file = root.join("{11111111-2222-3333-4444-555555555555}.png");
        fs::write(&file, &png).unwrap();
        let e1 = store
            .import(
                &ClipboardCapture {
                    image_png: Some(png),
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        clock.0.fetch_add(TICKS_PER_SECOND / 2, Ordering::SeqCst);
        let d1 = store
            .import(
                &ClipboardCapture {
                    file_paths: vec![file.to_string_lossy().into_owned()],
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        assert_eq!(e1.id, d1.id);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn screenshot_dedup_png_then_bitmap() {
        let png = make_solid_png_2x2();
        let root = temp_store_root("ss_order2");
        let (mut store, clock) = make_test_store(root.clone(), ClipboardPolicy::default());
        fs::create_dir_all(&root).unwrap();
        let file = root.join("{11111111-2222-3333-4444-555555555555}.png");
        fs::write(&file, &png).unwrap();
        let e2 = store
            .import(
                &ClipboardCapture {
                    file_paths: vec![file.to_string_lossy().into_owned()],
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        clock.0.fetch_add(TICKS_PER_SECOND / 2, Ordering::SeqCst);
        let d2 = store
            .import(
                &ClipboardCapture {
                    image_png: Some(png),
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        assert_eq!(e2.id, d2.id);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn duplicate_sensitivity_upgrades_entry() {
        let root = temp_store_root("dup_sens");
        let (mut store, clock) = make_test_store(root.clone(), ClipboardPolicy::default());
        let first = store
            .import(
                &ClipboardCapture {
                    text: "dup_note".to_owned(),
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        assert!(!first.is_sensitive);
        clock.0.fetch_add(TICKS_PER_SECOND, Ordering::SeqCst);
        let dup = store
            .import(
                &ClipboardCapture {
                    text: "dup_note".to_owned(),
                    source_app: "KeePass".to_owned(),
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        assert_eq!(dup.id, first.id);
        assert!(dup.is_sensitive && dup.title == super::super::sensitive::MASK);
        assert_eq!(dup.masked_preview, super::super::sensitive::MASK);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn corrupt_image_attachment_falls_back_to_file() {
        let root = temp_store_root("corrupt_fb");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let corrupt_png = root.join("broken.png");
        fs::write(&corrupt_png, b"not-a-valid-png").unwrap();
        let fb = store
            .import(
                &ClipboardCapture {
                    file_paths: vec![corrupt_png.to_string_lossy().into_owned()],
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        assert_eq!(fb.kind, ClipboardKind::File);
        let _ = fs::remove_dir_all(&root);
    }

    struct MapReparse(HashMap<PathBuf, crate::seam::FileEntryMeta>);
    impl FileReparseInspector for MapReparse {
        fn inspect_entry(
            &self,
            path: &Path,
        ) -> Result<Option<crate::seam::FileEntryMeta>, VnCoreError> {
            Ok(self.0.get(path).copied())
        }
    }

    fn setup_reparse_fixture(root: &Path) -> (ClipboardStore, PathBuf, PathBuf, PathBuf) {
        use crate::seam::FileEntryMeta;
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        let (ok_p, off_p, sym_p) = (src.join("ok.txt"), src.join("off.txt"), src.join("sym.txt"));
        for p in [&ok_p, &off_p, &sym_p] {
            fs::write(p, b"data").unwrap();
        }
        let meta = |attributes, reparse_tag| FileEntryMeta {
            attributes,
            reparse_tag,
        };
        let map = HashMap::from([
            (ok_p.clone(), meta(FILE_ATTR_REPARSE_POINT, 0x9000_001A)),
            (
                off_p.clone(),
                meta(FILE_ATTR_REPARSE_POINT | DEHYDRATED_ATTR_MASK, 0x9000_001A),
            ),
            (sym_p.clone(), meta(FILE_ATTR_REPARSE_POINT, 0xA000_000C)),
        ]);
        let mut store = ClipboardStore::new(
            root.to_path_buf(),
            ClipboardPolicy::default(),
            ClipboardStoreDeps {
                clock: Arc::new(TestClock(AtomicI64::new(639_000_000_000_000_000))),
                protector: Arc::new(EchoProtector),
                replacer: None,
                reparse: Some(Arc::new(MapReparse(map))),
            },
        );
        store.initialize().unwrap();
        (store, ok_p, off_p, sym_p)
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn reparse_hydrated_cloud_kept_and_disallowed_rejected() {
        let root = temp_store_root("reparse");
        let (mut store, hydrated, dehydrated, symlink) = setup_reparse_fixture(&root);
        let cap = |p: &Path| ClipboardCapture {
            file_paths: vec![p.to_string_lossy().into_owned()],
            ..ClipboardCapture::default()
        };
        assert!(store.import(&cap(&hydrated), true).is_ok());
        assert!(matches!(
            store.import(&cap(&dehydrated), true),
            Err(VnCoreError::InvalidArg(_))
        ));
        assert!(matches!(
            store.import(&cap(&symlink), true),
            Err(VnCoreError::InvalidArg(_))
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn failed_attachment_returns_none_without_phantom_entry() {
        let root = temp_store_root("only_bad_att");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let only_bad = ClipboardCapture {
            file_paths: vec![root.join("missing.bin").to_string_lossy().into_owned()],
            ..ClipboardCapture::default()
        };
        let bad_res = store.import(&only_bad, true).unwrap();
        assert!(bad_res.entry.is_none() && bad_res.failed_count == 1);
        assert_eq!(store.index.snapshot(false), []);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn partial_attachment_deduplicates_cleanly() {
        let root = temp_store_root("partial_att");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        let (f1, missing, f2) = (
            src.join("a.txt"),
            src.join("missing.bin"),
            src.join("b.txt"),
        );
        fs::write(&f1, b"alpha").unwrap();
        fs::write(&f2, b"beta").unwrap();
        let partial = ClipboardCapture {
            file_paths: vec![
                f1.to_string_lossy().into_owned(),
                missing.to_string_lossy().into_owned(),
                f2.to_string_lossy().into_owned(),
            ],
            ..ClipboardCapture::default()
        };
        let p_res = store.import(&partial, true).unwrap();
        assert_eq!((p_res.imported_count, p_res.failed_count), (2, 1));
        let repeat = store
            .import(
                &ClipboardCapture {
                    file_paths: vec![
                        f1.to_string_lossy().into_owned(),
                        f2.to_string_lossy().into_owned(),
                    ],
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap();
        assert_eq!(repeat.entry.unwrap().id, p_res.entry.unwrap().id);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_image_png_produces_distinct_raw_fingerprints() {
        let c1 = ClipboardCapture {
            image_png: Some(b"bad-png-one".to_vec()),
            ..ClipboardCapture::default()
        };
        let c2 = ClipboardCapture {
            image_png: Some(b"bad-png-two".to_vec()),
            ..ClipboardCapture::default()
        };
        let fp1 = compute_fingerprint(&c1, ClipboardKind::Image, &[], 11);
        let fp2 = compute_fingerprint(&c2, ClipboardKind::Image, &[], 11);
        let suffix = fp1.strip_prefix("image-raw:").unwrap();
        assert_eq!(suffix.len(), 64);
        assert!(
            suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'A'..=b'F'))
        );
        assert!(fp2.starts_with("image-raw:") && fp1 != fp2);
    }

    #[cfg(windows)]
    #[cfg_attr(miri, ignore)]
    #[test]
    fn move_to_personal_locked_source_rolls_back_without_duplicating() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = temp_store_root("move_rollback");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        let cap = ClipboardCapture {
            text: "locked source rollback".to_owned(),
            ..ClipboardCapture::default()
        };
        let entry = store.import(&cap, true).unwrap().entry.unwrap();
        let (pub_dir, pers_dir) = (
            store.entry_dir(entry.id, false),
            store.entry_dir(entry.id, true),
        );
        fs::create_dir_all(&pers_dir).unwrap();
        let remnant = pers_dir.join("stale.bin");
        fs::write(&remnant, b"previous incomplete move").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(pub_dir.join("entry.json"))
            .unwrap();
        assert!(matches!(
            store.move_to_personal(entry.id),
            Err(VnCoreError::Failure(_))
        ));
        assert!(pub_dir.is_dir() && fs::read(&remnant).unwrap() == b"previous incomplete move");
        assert!(!store.index.get(entry.id).unwrap().is_personal);
        drop(lock);
        assert!(store.move_to_personal(entry.id).unwrap().is_personal);
        assert!(!pub_dir.exists() && !remnant.exists());
        assert_eq!(fs::read_dir(root.join("staging")).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn parent_folder_import_excludes_store_root_and_bad_category_order_falls_back() {
        let parent = temp_store_root("parent_excl");
        let hist = parent.join("history");
        fs::create_dir_all(&hist).unwrap();
        fs::write(hist.join("category-order.json"), b"{ malformed").unwrap();
        fs::write(parent.join("keep.txt"), b"ok").unwrap();
        let (mut store, _) = make_test_store(hist.clone(), ClipboardPolicy::default());
        assert_eq!(store.category_order(), &[] as &[String]);
        assert_eq!(
            fs::read(hist.join("category-order.json")).unwrap(),
            b"{ malformed"
        );

        let cap = ClipboardCapture {
            file_paths: vec![parent.to_string_lossy().into_owned()],
            ..ClipboardCapture::default()
        };
        let entry = store.import(&cap, true).unwrap().entry.unwrap();
        let out_dir = parent.join("exported");
        let content = store.read_content(entry.id).unwrap();
        let lookup = AttachmentLookup {
            id: entry.id,
            stored_name: &content.files[0].stored_name,
            is_directory: true,
        };
        store.materialize_attachment_to(&lookup, &out_dir).unwrap();
        assert!(out_dir.join("keep.txt").is_file() && !out_dir.join("history").exists());
        let _ = fs::remove_dir_all(&parent);
    }

    fn sample_2x1_png() -> Vec<u8> {
        crate::clipboard::preview::encode_bgra32_to_png(
            &[10u8, 20, 30, 255, 40, 50, 60, 255],
            crate::clipboard::preview::BgraImageDims {
                width: 2,
                height: 1,
                stride: 8,
            },
            1024 * 1024,
        )
        .unwrap()
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn screenshot_dedup_uppercase_pixel_fingerprint_then_png_file() {
        let root = temp_store_root("upper_fp");
        let (mut store, clock) = make_test_store(root.clone(), ClipboardPolicy::default());
        let png = sample_2x1_png();
        let fp = format!(
            "image-v2:{}",
            hex_upper(&hash_encoded_image_sha256(&png).unwrap())
        );
        let first_cap = ClipboardCapture {
            image_png: Some(png.clone()),
            image_pixel_fingerprint: Some(fp),
            source_app: "SnippingTool".to_owned(),
            ..ClipboardCapture::default()
        };
        let first = store.import(&first_cap, true).unwrap().entry.unwrap();
        let png_path = root.join("{11111111-2222-3333-4444-555555555555}.png");
        fs::write(&png_path, &png).unwrap();
        clock.0.fetch_add(TICKS_PER_SECOND, Ordering::SeqCst);
        let next_cap = ClipboardCapture {
            file_paths: vec![png_path.to_string_lossy().into_owned()],
            source_app: "explorer".to_owned(),
            ..ClipboardCapture::default()
        };
        let second = store.import(&next_cap, true).unwrap().entry.unwrap();
        assert_eq!(second.id, first.id);
        let _ = fs::remove_dir_all(&root);
    }

    fn svchost_capture(image_png: Option<Vec<u8>>, file_paths: Vec<String>) -> ClipboardCapture {
        ClipboardCapture {
            image_png,
            file_paths,
            source_app: "svchost".into(),
            source_executable: r"C:\Windows\System32\svchost.exe".into(),
            ..ClipboardCapture::default()
        }
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn svchost_screenshot_sanitizes_source_deduplicates_and_searches() {
        let root = temp_store_root("svchost_shot");
        let (mut store, clock) = make_test_store(root.clone(), ClipboardPolicy::default());
        let png = sample_2x1_png();
        let first = store
            .import(&svchost_capture(Some(png.clone()), Vec::new()), true)
            .unwrap()
            .entry
            .unwrap();
        assert_eq!(first.title, "Screenshot");
        assert!(first.source_app.is_empty() && first.source_executable.is_empty());
        let shot_path = root.join("{11111111-2222-3333-4444-555555555555}.png");
        fs::write(&shot_path, &png).unwrap();
        clock.0.fetch_add(TICKS_PER_SECOND, Ordering::SeqCst);
        let paths = vec![shot_path.to_string_lossy().into_owned()];
        let dup = store
            .import(&svchost_capture(None, paths), true)
            .unwrap()
            .entry
            .unwrap();
        assert_eq!(dup.id, first.id);
        assert_eq!(dup.source_app, "");
        let mut count = |q: &str| {
            let req = SearchPageRequest {
                category: "All".into(),
                query: q.into(),
                now_ticks: clock.utc_ticks(),
                ..SearchPageRequest::default()
            };
            store.search_page(&req).cards.len()
        };
        assert_eq!(
            (count("screenshot"), count("host"), count("svchost")),
            (1, 0, 0)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn reconcile_interrupted_moves_restores_staged_src_trash_on_reload() {
        let root = temp_store_root("reconcile_staging");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let cap = ClipboardCapture {
            text: "survives crash".to_owned(),
            ..ClipboardCapture::default()
        };
        let entry = store.import(&cap, true).unwrap().entry.unwrap();
        let id_n = entry.id.to_n_string();
        let staging = root.join("staging");
        fs::create_dir_all(staging.join(format!("move-{id_n}"))).unwrap();
        fs::rename(
            store.entry_dir(entry.id, false),
            staging.join(format!("src-trash-items-{id_n}")),
        )
        .unwrap();
        drop(store);

        let (reopened, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        assert_eq!(reopened.index.snapshot(false).len(), 1);
        assert_eq!(
            reopened.read_content(entry.id).unwrap().text,
            "survives crash"
        );
        assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    fn import_text_entry(
        store: &mut ClipboardStore,
        text: &str,
        target: Option<&str>,
    ) -> ClipboardEntry {
        store
            .import(
                &ClipboardCapture {
                    text: text.to_owned(),
                    target_category: target.map(str::to_owned),
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap()
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "Keep both encryption passes on one history fixture"
    )]
    fn encrypt_existing_history_files_preserves_payloads_and_skips_ciphertext() {
        let root = temp_store_root("history_encryption");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let entry = import_text_entry(&mut store, "local note", None);
        let dir = store.entry_dir(entry.id, false);
        let content = store.read_content(entry.id).unwrap();
        for (name, bytes) in [
            ("entry.json", serde_json::to_vec(&entry).unwrap()),
            ("content.json", serde_json::to_vec(&content).unwrap()),
            ("image.png", b"preview".to_vec()),
            ("0.bin", b"attachment".to_vec()),
            ("1.zip", b"folder".to_vec()),
        ] {
            fs::write(dir.join(name), bytes).unwrap();
        }
        let label = store.create_label("local label").unwrap();
        store.set_history_encryption(true).unwrap();
        store.set_category_order(vec![label.id.clone()]).unwrap();
        for name in ["entry.json", "content.json"] {
            assert!(fs::read(dir.join(name)).unwrap().starts_with(b"VNCLOG1"));
        }
        let key = store.optional_public_blob_key().unwrap().unwrap();
        for (name, plain) in [
            ("image.png", "preview"),
            ("0.bin", "attachment"),
            ("1.zip", "folder"),
        ] {
            let path = dir.join(name);
            assert!(fs::read(&path).unwrap().starts_with(b"VNPBLOB1"));
            let data = read_public_blob_to_vec(&path, Some(&key)).unwrap();
            assert_eq!(data.as_slice(), plain.as_bytes());
        }
        for name in ["labels.json", "category-order.json"] {
            assert!(fs::read(root.join(name)).unwrap().starts_with(b"VNPBLOB1"));
        }
        let prior = fs::read(dir.join("0.bin")).unwrap();
        drop(store);
        let (mut reopened, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        reopened.set_history_encryption(true).unwrap();
        reopened.set_history_encryption(false).unwrap();
        assert_eq!(fs::read(dir.join("0.bin")).unwrap(), prior);
        assert_eq!(reopened.read_content(entry.id).unwrap(), content);
        assert_eq!(reopened.labels()[0].name, "local label");
        assert_eq!(reopened.category_order(), &[label.id]);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn shortening_history_retention_preserves_pins_archives_and_private_items() {
        let root = temp_store_root("history_retention");
        let (mut store, clock) = make_test_store(root.clone(), ClipboardPolicy::default());
        let regular = import_text_entry(&mut store, "ordinary", None);
        let pinned = import_text_entry(&mut store, "pinned", None);
        let archived = import_text_entry(&mut store, "archived", None);
        store.set_pinned(pinned.id, true).unwrap();
        store.set_archived(archived.id, true).unwrap();
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        let private = import_text_entry(&mut store, "private", Some("Personal"));
        let later = clock.utc_ticks() + 2 * TICKS_PER_DAY;
        assert_eq!(store.purge_expired_at(later).unwrap(), []);
        store.set_policy(ClipboardPolicy {
            retention_days: 1,
            ..ClipboardPolicy::default()
        });
        assert_eq!(store.purge_expired_at(later).unwrap(), vec![regular.id]);
        for id in [pinned.id, archived.id, private.id] {
            assert!(store.get_entry(id).is_some());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn get_entry_and_clear_unpinned_public_ids_respect_lock_and_pin() {
        let root = temp_store_root("get_and_clear_ids");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        let pub_unpinned = import_text_entry(&mut store, "pub_unpinned", None);
        let pub_pinned = import_text_entry(&mut store, "pub_pinned", None);
        let _ = store.set_pinned(pub_pinned.id, true).unwrap();
        let personal = import_text_entry(&mut store, "secret_item", Some("Personal"));
        assert_eq!(
            store.get_entry(pub_unpinned.id).unwrap().id,
            pub_unpinned.id
        );
        assert_eq!(store.get_entry(personal.id).unwrap().id, personal.id);
        assert!(store.get_entry(EntryId::new_random().unwrap()).is_none());

        store.lock_personal();
        assert!(store.get_entry(personal.id).is_none());
        let cleared = store.clear_unpinned_public_ids().unwrap();
        assert_eq!(cleared, vec![pub_unpinned.id]);
        assert!(store.get_entry(pub_unpinned.id).is_none());
        assert!(store.get_entry(pub_pinned.id).is_some());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn selected_tray_clear_keeps_protected_entries() {
        let root = temp_store_root("selected_tray_clear");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        let public = import_text_entry(&mut store, "clear me", None);
        let pinned = import_text_entry(&mut store, "keep pinned", None);
        let archived = import_text_entry(&mut store, "keep archived", None);
        let personal = import_text_entry(&mut store, "keep personal", Some("Personal"));
        store.set_pinned(pinned.id, true).unwrap();
        store.set_archived(archived.id, true).unwrap();
        let removed = store
            .delete_unprotected_entries(&[
                public.id,
                pinned.id,
                archived.id,
                personal.id,
                public.id,
            ])
            .unwrap();
        assert_eq!(removed, vec![public.id]);
        assert!(store.get_entry(pinned.id).is_some());
        assert!(store.get_entry(archived.id).is_some());
        assert!(store.get_entry(personal.id).is_some());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn failed_batch_item_does_not_skip_later_entries() {
        let root = temp_store_root("partial_batch");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let first = import_text_entry(&mut store, "first", None);
        let last = import_text_entry(&mut store, "last", None);
        let dir = store.entry_dir(first.id, false);
        let record = dir.join("entry.json");
        fs::remove_file(&record).unwrap();
        fs::create_dir(&record).unwrap();
        let ids = vec![first.id, last.id];
        assert!(
            store
                .update_entries_batch(&BatchEntryUpdate {
                    ids: ids.clone(),
                    pinned: Some(true),
                    ..Default::default()
                })
                .is_err()
        );
        assert!(!store.get_entry(first.id).unwrap().is_pinned);
        assert!(store.get_entry(last.id).unwrap().is_pinned);
        let blocked = dir.with_file_name(format!("delete-{}", first.id.to_n_string()));
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("busy"), b"x").unwrap();
        let (deleted, result) = store.delete_batch_report(&ids, false);
        assert!(result.is_err());
        assert_eq!(deleted, [last.id]);
        assert!(store.get_entry(first.id).is_some());
        assert!(store.get_entry(last.id).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn unreadable_record_is_reported_and_retried_without_hiding_siblings() {
        let root = temp_store_root("partial_history");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let a = import_text_entry(&mut store, "a", None);
        let b = import_text_entry(&mut store, "b", None);
        let file = store.entry_dir(a.id, false).join("entry.json");
        let saved = fs::read(&file).unwrap();
        fs::write(&file, b"{").unwrap();
        drop(store);
        let (mut reopened, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        assert!(reopened.get_entry(b.id).is_some());
        assert!(reopened.retry_unreadable_entries().unwrap());
        fs::write(&file, saved).unwrap();
        assert!(!reopened.retry_unreadable_entries().unwrap());
        assert!(reopened.get_entry(a.id).is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn batch_update_delete_and_memory_trim_preserve_capacity() {
        let root = temp_store_root("batch_ops_trim");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        let lbl = store.create_label("Sprint").unwrap();
        let e1 = import_text_entry(&mut store, "alpha", None);
        let e2 = import_text_entry(&mut store, "beta", None);
        let mutated = store
            .update_entries_batch(&BatchEntryUpdate {
                ids: vec![e1.id, e2.id],
                pinned: Some(true),
                archived: None,
                replace_groups: None,
                add_group: Some(lbl.id.clone()),
                demote_personal: false,
            })
            .unwrap();
        assert_eq!(mutated, 2);
        assert!(store.get_entry(e1.id).unwrap().is_pinned);
        assert_eq!(store.get_entry(e2.id).unwrap().groups, vec![lbl.id]);
        store.trim_memory_caches();
        assert_eq!(store.preview_cache.max_items, DEFAULT_PREVIEW_CACHE_ITEMS);
        let deleted = store.delete_entries(&[e1.id, e2.id]).unwrap();
        assert_eq!(deleted.len(), 2);
        assert_eq!(store.index.len(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn batch_group_filtering_and_label_purge_on_unlock() {
        let root = temp_store_root("batch_label_purge");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        let lbl = store.create_label("Keep").unwrap();
        let p_entry = import_text_entry(&mut store, "personal secret", Some("Personal"));
        assert_eq!(
            store
                .update_entries_batch(&BatchEntryUpdate {
                    ids: vec![p_entry.id],
                    add_group: Some(lbl.id.clone()),
                    ..BatchEntryUpdate::default()
                })
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .update_entries_batch(&BatchEntryUpdate {
                    ids: vec![p_entry.id],
                    add_group: Some("invalid-group-name".to_owned()),
                    ..BatchEntryUpdate::default()
                })
                .unwrap(),
            0
        );
        store.lock_personal();
        assert!(store.delete_label(&lbl.id).unwrap());
        assert!(store.unlock_personal("123456", false).unwrap().succeeded());
        assert_eq!(
            store.get_entry(p_entry.id).unwrap().groups,
            Vec::<String>::new()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn batch_demote_personal_and_reconcile_requires_marker_or_verification() {
        let root = temp_store_root("demote_reconcile");
        let (mut store, _) = make_test_store(root.clone(), ClipboardPolicy::default());
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        let p_entry = import_text_entry(&mut store, "personal secret", Some("Personal"));
        assert_eq!(
            store
                .update_entries_batch(&BatchEntryUpdate {
                    ids: vec![p_entry.id],
                    pinned: Some(true),
                    add_group: Some("Work".to_owned()),
                    demote_personal: true,
                    ..BatchEntryUpdate::default()
                })
                .unwrap(),
            1
        );
        let demoted = store.get_entry(p_entry.id).unwrap();
        assert!(!demoted.is_personal && demoted.is_pinned);
        assert!(demoted.groups.iter().any(|g| g == "Work"));
        assert!(store.public_dir().join(p_entry.id.to_n_string()).is_dir());

        let stray_personal = store.personal_dir().join(p_entry.id.to_n_string());
        fs::create_dir_all(&stray_personal).unwrap();
        store.lock_personal();
        store.reconcile_interrupted_moves().unwrap();
        assert!(store.public_dir().join(p_entry.id.to_n_string()).is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn store_dir_attachment_captures_into_personal_vault_cleanly() {
        let parent = temp_store_root("personal_dir_att");
        let (mut store, _) = make_test_store(parent.join("store"), ClipboardPolicy::default());
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        let src_dir = parent.join("bundle");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("note.txt"), b"vault dir file").unwrap();
        let cap = ClipboardCapture {
            file_paths: vec![src_dir.to_string_lossy().into_owned()],
            target_category: Some("Personal".to_owned()),
            ..ClipboardCapture::default()
        };
        let imported = store.import(&cap, true).unwrap().entry.unwrap();
        assert!(imported.is_personal && imported.file_count == 1);
        let restored = parent.join("restored");
        let lookup = AttachmentLookup {
            id: imported.id,
            stored_name: "0.zip",
            is_directory: true,
        };
        store.materialize_attachment_to(&lookup, &restored).unwrap();
        assert_eq!(
            fs::read(restored.join("note.txt")).unwrap(),
            b"vault dir file"
        );
        let _ = fs::remove_dir_all(&parent);
    }
}
