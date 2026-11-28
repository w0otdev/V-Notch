//! Stateful clipboard history store: persistence, dedup, retention, personal vault moves, labels & search.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aes_gcm::{Aes256Gcm, KeyInit};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::VnCoreError;
use crate::seam::{Clock, FileReparseInspector, FileReplacer, SecretProtector};

use super::archive::{
    ScannedEntry, extract_archive_directory, metadata_modified_unix_secs, pack_directory_entries,
};
use super::blob::{
    PublicBlobReader, create_temp_file_near, load_or_create_public_blob_key,
    write_public_blob_bytes,
};
use super::classifier::{classify_groups, detect_kind, is_image_path};
use super::index::{
    CategoryFilter, ClipboardIndex, PruneCandidate, SearchEvalInput, SearchMatchOutcome,
    SearchTextCache, SensitiveExpiryAction, SensitiveExpiryInput, evaluate_entry_search,
    evaluate_sensitive_expiry, matches_category, parse_category_filter, plan_prune, tokenize_query,
};
use super::model::{
    ClipboardCapture, ClipboardContent, ClipboardEntry, ClipboardFile, ClipboardImportResult,
    ClipboardKind, ClipboardLabel, ClipboardPolicy, ClipboardSearchCard, ClipboardSearchPage,
    ClipboardUnlockResult, EntryId, UtcTicks, prefix_utf16_chars,
};
use super::presentation::compute_card_presentation;
use super::preview::{create_attachment_preview_png, hash_encoded_image_sha256};
use super::record_log::{RecordLog, RecordReadStatus};
use super::sensitive::{DETECTOR_VERSION, analyze, is_sensitive_file_name};
use super::ssrf::{is_cloud_placeholder_tag, is_local_import_path};
use super::vault::{ClipboardVault, atomic_write_bytes};

const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SECOND;
const SCREENSHOT_DEDUP_TICKS: i64 = 2 * TICKS_PER_SECOND;
const DEFAULT_PREVIEW_CACHE_ITEMS: usize = 24;
const DEFAULT_PREVIEW_CACHE_BYTES: usize = 4 * 1024 * 1024;
const FILE_ATTR_REPARSE_POINT: u32 = 0x400;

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
}

struct DedupQuery<'a> {
    capture: &'a ClipboardCapture,
    kind: ClipboardKind,
    fingerprint: &'a str,
    to_personal: bool,
    now_ticks: i64,
}

struct AttachTarget<'a> {
    files_dir: &'a Path,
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
    max_entries: usize,
    reparse: Option<&'a dyn FileReparseInspector>,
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

    fn get(&mut self, id: EntryId, personal: bool) -> Option<&[u8]> {
        let key = (id, personal);
        if !self.entries.contains_key(&key) {
            return None;
        }
        self.order.retain(|&k| k != key);
        self.order.push_back(key);
        self.entries.get(&key).map(Vec::as_slice)
    }

    fn insert(&mut self, id: EntryId, personal: bool, bytes: Vec<u8>) {
        self.remove(id, personal);
        if bytes.len() > self.max_bytes || self.max_items == 0 {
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
        if let Some(removed) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(removed.len());
            self.order.retain(|&k| k != key);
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

    fn evict_until(&mut self, max_items: usize, max_bytes: usize) {
        while (self.entries.len() > max_items || self.current_bytes > max_bytes)
            && let Some((id, personal)) = self.order.front().copied()
        {
            self.remove(id, personal);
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
    index: ClipboardIndex,
    search_cache: SearchTextCache,
    preview_cache: PreviewLruCache,
    labels: Vec<ClipboardLabel>,
    category_order: Vec<String>,
}

impl ClipboardStore {
    /// Creates an uninitialized [`ClipboardStore`] rooted at `root`.
    #[must_use]
    pub fn new(root: PathBuf, policy: ClipboardPolicy, deps: ClipboardStoreDeps) -> Self {
        let personal_dir = root.join("personal");
        let record_log = RecordLog::new(
            root.clone(),
            Arc::clone(&deps.protector),
            deps.replacer.clone(),
        );
        let vault = ClipboardVault::new(
            &personal_dir,
            Arc::clone(&deps.clock),
            Arc::clone(&deps.protector),
        );
        Self {
            root,
            policy,
            clock: deps.clock,
            protector: deps.protector,
            reparse: deps.reparse,
            record_log,
            vault,
            index: ClipboardIndex::new(),
            search_cache: SearchTextCache::default(),
            preview_cache: PreviewLruCache::new(
                DEFAULT_PREVIEW_CACHE_ITEMS,
                DEFAULT_PREVIEW_CACHE_BYTES,
            ),
            labels: Vec::new(),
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
            .map_err(|e| VnCoreError::Failure(format!("create public dir: {e}")))?;
        fs::create_dir_all(self.personal_dir())
            .map_err(|e| VnCoreError::Failure(format!("create personal dir: {e}")))?;
        self.load_labels_from_disk()?;
        self.load_category_order_from_disk()?;
        self.reconcile_interrupted_moves();
        self.load_entries_dir(&self.public_dir(), false);
        let _ = self.purge_expired()?;
        Ok(())
    }

    /// Returns `true` if a personal vault PIN has been configured.
    #[must_use]
    pub fn is_vault_configured(&self) -> bool {
        self.vault.is_configured()
    }

    /// Returns `true` if the personal vault is currently unlocked.
    #[must_use]
    pub fn is_vault_unlocked(&self) -> bool {
        self.vault.clone_cipher().is_ok()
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
            self.load_entries_dir(&self.personal_dir(), true);
        }
        Ok(res)
    }

    /// Locks the personal vault and scrubs personal entries and preview bytes from memory.
    pub fn lock_personal(&mut self) {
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
        self.vault.reset();
        let personal = self.personal_dir();
        if personal.exists() {
            fs::remove_dir_all(&personal)
                .map_err(|e| VnCoreError::Failure(format!("remove personal dir: {e}")))?;
        }
        fs::create_dir_all(&personal)
            .map_err(|e| VnCoreError::Failure(format!("recreate personal dir: {e}")))?;
        Ok(())
    }

    /// Executes a filtered, tokenized, paginated search and returns precomputed presentation cards.
    pub fn search_page(&mut self, req: &SearchPageRequest) -> ClipboardSearchPage {
        let filter = parse_category_filter(&req.category);
        let personal = matches!(filter, CategoryFilter::Personal);
        if personal && !self.is_vault_unlocked() {
            return ClipboardSearchPage {
                category_counts: self.index.category_counts(),
                ..ClipboardSearchPage::default()
            };
        }
        let tokens = tokenize_query(&req.query);
        let offset = usize::try_from(req.offset.max(0)).unwrap_or(0);
        let limit = usize::try_from(if req.limit <= 0 { 120 } else { req.limit }).unwrap_or(120);
        let candidates: Vec<ClipboardEntry> = self
            .index
            .iter_ordered()
            .filter(|e| {
                e.is_personal == personal
                    && matches_category(e, &req.category, req.include_archived)
            })
            .cloned()
            .collect();
        let ctx = SearchContext {
            category: &req.category,
            filter,
            personal,
            tokens: &tokens,
        };
        let (cards, has_more, next_offset) =
            self.collect_search_cards(req.now_ticks, &ctx, (&candidates, offset, limit));
        ClipboardSearchPage {
            cards,
            has_more,
            next_offset,
            category_counts: self.index.category_counts(),
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "offsets fit inside i32"
    )]
    fn collect_search_cards(
        &mut self,
        now_ticks: i64,
        ctx: &SearchContext<'_>,
        slice_page: (&[ClipboardEntry], usize, usize),
    ) -> (Vec<ClipboardSearchCard>, bool, i32) {
        let (candidates, offset, limit) = slice_page;
        let mut cards = Vec::with_capacity(limit.min(candidates.len()));
        let mut matched_idx = 0usize;
        let mut has_more = false;
        for entry in candidates {
            if !self.entry_matches_tokens(entry, ctx) {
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
                presentation: compute_card_presentation(entry, now_ticks),
                entry: entry.clone(),
            });
            matched_idx += 1;
        }
        let next_offset = if has_more {
            (offset + cards.len()) as i32
        } else {
            -1
        };
        (cards, has_more, next_offset)
    }

    fn entry_matches_tokens(&mut self, entry: &ClipboardEntry, ctx: &SearchContext<'_>) -> bool {
        if ctx.tokens.is_empty() {
            return true;
        }
        let cached = self.search_cache.try_get(entry.id).map(str::to_owned);
        let outcome = evaluate_entry_search(&SearchEvalInput {
            entry,
            full_text: cached.as_deref(),
            labels: &self.labels,
            tokens: ctx.tokens,
            category: ctx.category,
            category_filter: ctx.filter,
            personal: ctx.personal,
        });
        match outcome {
            SearchMatchOutcome::Match => true,
            SearchMatchOutcome::NoMatch => false,
            SearchMatchOutcome::NeedsFullText => self.match_disk_text_tokens(entry, ctx),
        }
    }

    fn match_disk_text_tokens(&mut self, entry: &ClipboardEntry, ctx: &SearchContext<'_>) -> bool {
        let Ok(content) = self.read_content(entry.id) else {
            return false;
        };
        self.search_cache.set(entry.id, &content.text);
        matches!(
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
        )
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
        self.import_single(capture, approval, to_personal)
    }

    fn import_separated_files(
        &mut self,
        capture: &ClipboardCapture,
        approved: bool,
    ) -> Result<ClipboardImportResult, VnCoreError> {
        let max_items = usize::try_from(self.policy.max_import_items.max(1)).unwrap_or(512);
        let paths: Vec<&str> = capture
            .file_paths
            .iter()
            .take(max_items)
            .map(String::as_str)
            .collect();
        let total_size = self.estimate_capture_size(capture, &paths)?;
        if !approved && total_size > self.policy.approval_threshold_bytes {
            return Ok(ClipboardImportResult {
                needs_approval: true,
                byte_size: total_size,
                ..ClipboardImportResult::default()
            });
        }
        let mut combined = ClipboardImportResult::default();
        for path in paths {
            let mut single = capture.clone();
            single.file_paths = vec![path.to_owned()];
            single.separate_files = false;
            let one = self.import(&single, true)?;
            combined.byte_size += one.byte_size;
            combined.imported_count += one.imported_count;
            combined.failed_count += one.failed_count;
            if let Some(entry) = one.entry {
                if combined.entry.is_none() {
                    combined.entry = Some(entry.clone());
                }
                combined.entries.push(entry);
            }
        }
        Ok(combined)
    }

    fn import_single(
        &mut self,
        capture: &ClipboardCapture,
        approval: ApprovalMode,
        to_personal: bool,
    ) -> Result<ClipboardImportResult, VnCoreError> {
        let max_items = usize::try_from(self.policy.max_import_items.max(1)).unwrap_or(512);
        let paths: Vec<&str> = capture
            .file_paths
            .iter()
            .take(max_items)
            .map(String::as_str)
            .collect();
        let byte_size = self.estimate_capture_size(capture, &paths)?;
        if byte_size == 0 && capture.image_png.is_none() && paths.is_empty() {
            return Ok(ClipboardImportResult::default());
        }
        if approval == ApprovalMode::Pending && byte_size > self.policy.approval_threshold_bytes {
            return Ok(ClipboardImportResult {
                needs_approval: true,
                byte_size,
                ..ClipboardImportResult::default()
            });
        }
        self.import_validated_single(&ValidatedSingle {
            capture,
            paths: &paths,
            byte_size,
            to_personal,
        })
    }

    fn import_validated_single(
        &mut self,
        req: &ValidatedSingle<'_>,
    ) -> Result<ClipboardImportResult, VnCoreError> {
        let kind = detect_kind(req.capture);
        let now_ticks = self.effective_ticks(req.capture.copied_utc.0);
        let fingerprint = compute_fingerprint(req.capture, kind, req.paths, req.byte_size);
        let dedup = DedupQuery {
            capture: req.capture,
            kind,
            fingerprint: &fingerprint,
            to_personal: req.to_personal,
            now_ticks,
        };
        if let Some(existing) = self.find_dedup_match(&dedup) {
            let updated = self.bump_entry_timestamp(existing, now_ticks)?;
            return Ok(ClipboardImportResult {
                entry: Some(updated.clone()),
                byte_size: updated.byte_size,
                imported_count: i32::from(!req.paths.is_empty()),
                entries: vec![updated],
                ..ClipboardImportResult::default()
            });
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
        })
    }

    fn persist_new_entry(
        &mut self,
        pending: &PendingEntry<'_>,
    ) -> Result<ClipboardImportResult, VnCoreError> {
        let entry_dir = self.entry_dir(pending.id, pending.to_personal);
        fs::create_dir_all(&entry_dir)
            .map_err(|e| VnCoreError::Failure(format!("create entry dir: {e}")))?;
        let res = self.write_new_entry_files(&entry_dir, pending);
        let (entry, imported_count, failed_count) = match res {
            Ok(ok) => ok,
            Err(err) => {
                let _ = fs::remove_dir_all(&entry_dir);
                return Err(err);
            }
        };
        if !entry.is_sensitive {
            self.search_cache.set(pending.id, &pending.capture.text);
        }
        self.index.put(entry.clone());
        let _ = self.purge_expired()?;
        Ok(ClipboardImportResult {
            entry: Some(entry.clone()),
            byte_size: entry.byte_size,
            imported_count,
            failed_count,
            entries: vec![entry],
            ..ClipboardImportResult::default()
        })
    }

    fn write_new_entry_files(
        &mut self,
        entry_dir: &Path,
        pending: &PendingEntry<'_>,
    ) -> Result<(ClipboardEntry, i32, i32), VnCoreError> {
        let (files, imported_count, failed_count, files_bytes) =
            self.store_attachments(entry_dir, pending.paths, pending.to_personal)?;
        let preview_png = resolve_preview_png(
            &self.vault,
            pending.capture,
            &files,
            &(entry_dir, pending.to_personal),
        )?;
        if let Some(png) = preview_png.as_deref() {
            self.write_preview_image(entry_dir, png, pending.to_personal)?;
        }
        let total_bytes = if files_bytes > 0 {
            files_bytes
        } else {
            pending.byte_size
        };
        let entry = build_entry_metadata(pending, &files, total_bytes);
        self.write_entry_records(entry_dir, &entry, pending.capture, &files)?;
        if let Some(png) = preview_png {
            self.preview_cache
                .insert(pending.id, pending.to_personal, png);
        }
        Ok((entry, imported_count, failed_count))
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
            if !is_local_import_path(raw) {
                return Err(VnCoreError::InvalidArg("disallowed import path"));
            }
            let p = Path::new(raw);
            self.ensure_not_cloud_placeholder(p)?;
            if let Ok(meta) = fs::metadata(p) {
                if meta.is_file() {
                    total = total.saturating_add(i64::try_from(meta.len()).unwrap_or(i64::MAX));
                } else if meta.is_dir() {
                    let max_entries =
                        usize::try_from(self.policy.max_import_contents.max(1)).unwrap_or(100_000);
                    let walked = walk_directory_entries(p, max_entries, self.reparse.as_deref())?;
                    for item in walked {
                        total = total.saturating_add(i64::try_from(item.size).unwrap_or(0));
                    }
                }
            }
        }
        Ok(total)
    }

    fn ensure_not_cloud_placeholder(&self, path: &Path) -> Result<(), VnCoreError> {
        if let Some(reparse) = &self.reparse
            && let Some(meta) = reparse.inspect_entry(path)?
            && (meta.attributes & FILE_ATTR_REPARSE_POINT) != 0
            && is_cloud_placeholder_tag(meta.reparse_tag)
        {
            return Err(VnCoreError::InvalidArg("cloud placeholder file rejected"));
        }
        Ok(())
    }

    fn store_attachments(
        &self,
        entry_dir: &Path,
        paths: &[&str],
        to_personal: bool,
    ) -> Result<(Vec<ClipboardFile>, i32, i32, i64), VnCoreError> {
        if paths.is_empty() {
            return Ok((Vec::new(), 0, 0, 0));
        }
        let files_dir = entry_dir.join("files");
        fs::create_dir_all(&files_dir)
            .map_err(|e| VnCoreError::Failure(format!("create files dir: {e}")))?;
        let mut files = Vec::new();
        let mut imported = 0i32;
        let mut failed = 0i32;
        let mut total_bytes = 0i64;
        for (idx, &raw) in paths.iter().enumerate() {
            let target = AttachTarget {
                files_dir: &files_dir,
                idx,
                src: Path::new(raw),
                to_personal,
            };
            match self.store_single_attachment(&target) {
                Ok((desc, bytes)) => {
                    files.push(desc);
                    imported += 1;
                    total_bytes = total_bytes.saturating_add(bytes);
                }
                Err(_) => failed += 1,
            }
        }
        Ok((files, imported, failed, total_bytes))
    }

    fn store_single_attachment(
        &self,
        target: &AttachTarget<'_>,
    ) -> Result<(ClipboardFile, i64), VnCoreError> {
        let meta = fs::metadata(target.src)
            .map_err(|e| VnCoreError::Failure(format!("stat attachment: {e}")))?;
        let display_name = target
            .src
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let is_dir = meta.is_dir();
        let stored_name = if is_dir {
            format!("{}.zip", target.idx)
        } else {
            format!("{}.bin", target.idx)
        };
        let dest = target.files_dir.join(&stored_name);
        let bytes = if is_dir {
            self.store_dir_attachment(target.src, &dest, target.to_personal)?
        } else {
            if target.to_personal {
                self.vault.transform_file(target.src, &dest, true)?;
            } else {
                copy_file_atomic(target.src, &dest)?;
            }
            i64::try_from(meta.len()).unwrap_or(i64::MAX)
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
        let max_items = usize::try_from(self.policy.max_import_contents.max(1)).unwrap_or(100_000);
        let max_bytes =
            u64::try_from(self.policy.max_archive_extract_bytes.max(0)).unwrap_or(u64::MAX);
        let scanned = walk_directory_entries(src, max_items, self.reparse.as_deref())?;
        if to_personal {
            let mut written = 0u64;
            self.vault.write_encrypted_file(dest, |w| {
                written = pack_directory_entries(&scanned, w, max_bytes)?;
                Ok(written)
            })?;
            return Ok(i64::try_from(written).unwrap_or(i64::MAX));
        }
        let mut writer = create_temp_file_near(dest)?;
        match pack_directory_entries(&scanned, writer.file_mut()?, max_bytes) {
            Ok(sz) => {
                writer
                    .file_mut()?
                    .sync_data()
                    .map_err(|e| VnCoreError::Failure(format!("sync zip: {e}")))?;
                writer.commit(dest)?;
                Ok(i64::try_from(sz).unwrap_or(i64::MAX))
            }
            Err(err) => {
                writer.cleanup();
                Err(err)
            }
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
            atomic_write_bytes(&entry_dir.join("image.png"), png)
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
        let entry_json = serde_json::to_vec(entry)
            .map_err(|e| VnCoreError::Failure(format!("serialize entry: {e}")))?;
        self.record_log
            .append(&entry_dir.join("entry.json"), &entry_json)?;

        let content = ClipboardContent {
            entry: entry.clone(),
            text: capture.text.clone(),
            html: capture.html.clone(),
            rtf: capture.rtf.clone(),
            files: files.to_vec(),
        };
        let content_json = serde_json::to_vec(&content)
            .map_err(|e| VnCoreError::Failure(format!("serialize content: {e}")))?;
        self.write_content_payload(entry_dir, entry.is_personal, &content_json)?;
        sync_sensitive_marker(entry_dir, entry)?;
        Ok(())
    }

    fn write_content_payload(
        &mut self,
        entry_dir: &Path,
        is_personal: bool,
        plain: &[u8],
    ) -> Result<(), VnCoreError> {
        let content_path = entry_dir.join("content.json");
        if is_personal {
            self.record_log.append(&content_path, plain)
        } else {
            let key = load_or_create_public_blob_key(&self.root, &*self.protector, true)?;
            let cipher = Aes256Gcm::new_from_slice(key.as_slice())
                .map_err(|_| VnCoreError::Failure("invalid public blob key".to_owned()))?;
            write_public_blob_bytes(&content_path, &cipher, plain)
        }
    }

    fn find_dedup_match(&self, q: &DedupQuery<'_>) -> Option<ClipboardEntry> {
        if let Some(dup) = self.index.find_duplicate(q.fingerprint, q.to_personal) {
            return Some(dup.clone());
        }
        if q.kind == ClipboardKind::Image
            && let Some(newest) = self.index.iter_ordered().find(|e| {
                e.is_personal == q.to_personal
                    && e.kind == ClipboardKind::Image
                    && (q.now_ticks - e.copied_utc.0).abs() <= SCREENSHOT_DEDUP_TICKS
                    && e.source_app.eq_ignore_ascii_case(&q.capture.source_app)
            })
        {
            return Some(newest.clone());
        }
        None
    }

    fn bump_entry_timestamp(
        &mut self,
        mut entry: ClipboardEntry,
        now_ticks: i64,
    ) -> Result<ClipboardEntry, VnCoreError> {
        entry.copied_utc = UtcTicks(now_ticks);
        let dir = self.entry_dir(entry.id, entry.is_personal);
        let json = serde_json::to_vec(&entry)
            .map_err(|e| VnCoreError::Failure(format!("serialize entry: {e}")))?;
        self.record_log.append(&dir.join("entry.json"), &json)?;
        sync_sensitive_marker(&dir, &entry)?;
        self.index.put(entry.clone());
        Ok(entry)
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

    fn save_updated_entry(&mut self, entry: &ClipboardEntry) -> Result<(), VnCoreError> {
        let dir = self.entry_dir(entry.id, entry.is_personal);
        let json = serde_json::to_vec(entry)
            .map_err(|e| VnCoreError::Failure(format!("serialize entry: {e}")))?;
        self.record_log.append(&dir.join("entry.json"), &json)?;
        sync_sensitive_marker(&dir, entry)?;
        self.index.put(entry.clone());
        Ok(())
    }

    /// Deletes an entry from index, caches, and disk.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if directory deletion fails.
    pub fn delete_entry(&mut self, id: EntryId) -> Result<bool, VnCoreError> {
        let Some(removed) = self.index.remove(id) else {
            return Ok(false);
        };
        self.search_cache.remove(id);
        self.preview_cache.remove(id, removed.is_personal);
        let dir = self.entry_dir(id, removed.is_personal);
        if dir.exists() {
            fs::remove_dir_all(&dir)
                .map_err(|e| VnCoreError::Failure(format!("delete entry dir: {e}")))?;
        }
        Ok(true)
    }

    /// Deletes all unpinned, non-archived public entries and returns deleted count.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on deletion failure.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "entry count fits in i32"
    )]
    pub fn clear_unpinned_public(&mut self) -> Result<i32, VnCoreError> {
        let ids: Vec<EntryId> = self
            .index
            .snapshot(false)
            .into_iter()
            .filter(|e| !e.is_pinned && !e.is_archived)
            .map(|e| e.id)
            .collect();
        let mut count = 0i32;
        for id in ids {
            if self.delete_entry(id)? {
                count += 1;
            }
        }
        Ok(count)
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
        let journal_bytes = serde_json::to_vec(&MovingJournal { to_personal })
            .map_err(|e| VnCoreError::Failure(format!("serialize moving journal: {e}")))?;
        let _ = fs::remove_dir_all(&dst_dir);
        fs::create_dir_all(&dst_dir)
            .map_err(|e| VnCoreError::Failure(format!("create dest move dir: {e}")))?;
        atomic_write_bytes(&dst_dir.join(".moving"), &journal_bytes)?;
        let dirs = MoveDirPair {
            src_dir: &src_dir,
            dst_dir: &dst_dir,
            to_personal,
        };
        if let Err(err) = self.write_moved_entry_files(&dirs, &mut entry, content) {
            let _ = fs::remove_dir_all(&dst_dir);
            return Err(err);
        }
        let _ = fs::remove_file(dst_dir.join(".moving"));
        let _ = fs::remove_dir_all(&src_dir);
        self.preview_cache.remove(id, !to_personal);
        self.index.put(entry.clone());
        Ok(entry)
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
        let entry_bytes = serde_json::to_vec(entry)
            .map_err(|e| VnCoreError::Failure(format!("serialize entry: {e}")))?;
        self.record_log
            .append(&dirs.dst_dir.join("entry.json"), &entry_bytes)?;
        let content_bytes = serde_json::to_vec(&content)
            .map_err(|e| VnCoreError::Failure(format!("serialize content: {e}")))?;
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
        let src_files = dirs.src_dir.join("files");
        let dst_files = dirs.dst_dir.join("files");
        fs::create_dir_all(&dst_files)
            .map_err(|e| VnCoreError::Failure(format!("create dst files: {e}")))?;
        for f in files {
            let sp = src_files.join(&f.stored_name);
            let dp = dst_files.join(&f.stored_name);
            if sp.exists() {
                self.vault.transform_file(&sp, &dp, dirs.to_personal)?;
            }
        }
        Ok(())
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
                let bytes = Zeroizing::new(
                    fs::read(&raw_path)
                        .map_err(|e| VnCoreError::Failure(format!("read image.png: {e}")))?,
                );
                let sealed = self.vault.seal(&bytes)?;
                atomic_write_bytes(&dst_dir.join("image.png.enc"), &sealed)?;
            }
        } else {
            let enc_path = src_dir.join("image.png.enc");
            if enc_path.exists() {
                let plain = self.vault.read_sealed_image(&enc_path)?;
                atomic_write_bytes(&dst_dir.join("image.png"), &plain)?;
            }
        }
        Ok(())
    }

    /// Reads full [`ClipboardContent`] (`content.json`) for `id`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if entry is missing, vault is locked, or decryption/parse fails.
    pub fn read_content(&mut self, id: EntryId) -> Result<ClipboardContent, VnCoreError> {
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
        &mut self,
        dir: &Path,
        is_personal: bool,
    ) -> Result<ClipboardContent, VnCoreError> {
        let path = dir.join("content.json");
        let plain = if is_personal {
            match self.record_log.read(&path, true)? {
                RecordReadStatus::Authenticated(b) => b,
                _ => {
                    return Err(VnCoreError::Failure(
                        "missing personal content.json".to_owned(),
                    ));
                }
            }
        } else {
            let key = load_or_create_public_blob_key(&self.root, &*self.protector, false)?;
            match PublicBlobReader::open(&path, Some(&key)) {
                Ok(mut reader) => {
                    let mut buf = Vec::new();
                    reader
                        .read_to_end(&mut buf)
                        .map_err(|e| VnCoreError::Failure(format!("read public blob: {e}")))?;
                    buf
                }
                Err(_) => match self.record_log.read(&path, false)? {
                    RecordReadStatus::Authenticated(b) => b,
                    _ => fs::read(&path)
                        .map_err(|e| VnCoreError::Failure(format!("read legacy content: {e}")))?,
                },
            }
        };
        serde_json::from_slice(&plain)
            .map_err(|e| VnCoreError::Failure(format!("parse content.json: {e}")))
    }

    /// Reads PNG preview bytes for `id` (cached in the bounded 4 MiB / 24-item LRU).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if personal vault is locked or decryption fails.
    pub fn read_preview_image(&mut self, id: EntryId) -> Result<Option<Vec<u8>>, VnCoreError> {
        let Some(entry) = self.index.get(id) else {
            return Ok(None);
        };
        let personal = entry.is_personal;
        if let Some(hit) = self.preview_cache.get(id, personal) {
            return Ok(Some(hit.to_vec()));
        }
        let dir = self.entry_dir(id, personal);
        let bytes = if personal {
            let p = dir.join("image.png.enc");
            if !p.exists() {
                return Ok(None);
            }
            self.vault.read_sealed_image(&p)?.to_vec()
        } else {
            let p = dir.join("image.png");
            if !p.exists() {
                return Ok(None);
            }
            fs::read(&p).map_err(|e| VnCoreError::Failure(format!("read image.png: {e}")))?
        };
        self.preview_cache.insert(id, personal, bytes.clone());
        Ok(Some(bytes))
    }

    /// Trims the preview image cache (e.g., on hide/memory pressure).
    pub fn trim_preview_cache(&mut self, max_items: usize, max_bytes: usize) {
        self.preview_cache.trim(max_items, max_bytes);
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
        let src = self
            .entry_dir(lookup.id, entry.is_personal)
            .join("files")
            .join(lookup.stored_name);
        let max_items = self.policy.max_import_contents.max(1);
        let max_bytes = self.policy.max_archive_extract_bytes.max(0);
        if entry.is_personal {
            if lookup.is_directory {
                let mut reader = self.vault.open_attachment_read(&src)?;
                extract_archive_directory(&mut reader, dest_path, max_bytes, max_items).map(|_| ())
            } else {
                self.vault.transform_file(&src, dest_path, false)
            }
        } else if lookup.is_directory {
            let mut file = File::open(&src)
                .map_err(|e| VnCoreError::Failure(format!("open zip attachment: {e}")))?;
            extract_archive_directory(&mut file, dest_path, max_bytes, max_items).map(|_| ())
        } else {
            copy_file_atomic(&src, dest_path)
        }
    }

    /// Enforces sensitive TTL expiry, retention days, max count, and max total byte budget.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on delete failure.
    pub fn purge_expired(&mut self) -> Result<Vec<EntryId>, VnCoreError> {
        let now_ticks = self.clock.utc_ticks();
        let mut deleted = Vec::new();
        if self.policy.auto_delete_sensitive {
            let ttl_ticks = i64::from(self.policy.sensitive_ttl_seconds.max(0)) * TICKS_PER_SECOND;
            let cutoff = now_ticks.saturating_sub(ttl_ticks);
            let public_ids: Vec<EntryId> = self
                .index
                .snapshot(false)
                .into_iter()
                .map(|e| e.id)
                .collect();
            for id in public_ids {
                if self.should_expire_sensitive(id, cutoff) && self.delete_entry(id)? {
                    deleted.push(id);
                }
            }
        }
        self.prune_retention_quotas(now_ticks, &mut deleted)?;
        Ok(deleted)
    }

    fn prune_retention_quotas(
        &mut self,
        now_ticks: i64,
        deleted: &mut Vec<EntryId>,
    ) -> Result<(), VnCoreError> {
        let snapshot = self.index.snapshot(false);
        let candidates = build_prune_candidates(&snapshot);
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
                && let Some(entry) = snapshot.get(i)
                && self.delete_entry(entry.id)?
            {
                deleted.push(entry.id);
            }
        }
        let mut active_bytes = plan.total_active_bytes;
        self.evict_excess_candidates(
            &snapshot,
            &plan.evict_candidate_indices,
            (&mut active_bytes, deleted),
        )
    }

    fn evict_excess_candidates(
        &mut self,
        snapshot: &[ClipboardEntry],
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
                && let Some(entry) = snapshot.get(i)
                && self.delete_entry(entry.id)?
            {
                active_count = active_count.saturating_sub(1);
                *active_bytes = active_bytes.saturating_sub(entry.byte_size.max(0));
                deleted.push(entry.id);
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
            .filter(|e| e.groups.iter().any(|g| g == id))
            .map(|e| e.id)
            .collect();
        for entry_id in affected {
            let _ = self.assign_label(entry_id, id, false)?;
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
        atomic_write_bytes(&self.root.join("category-order.json"), &bytes)
    }

    fn load_labels_from_disk(&mut self) -> Result<(), VnCoreError> {
        let path = self.root.join("labels.json");
        if !path.exists() {
            return Ok(());
        }
        let raw =
            fs::read(&path).map_err(|e| VnCoreError::Failure(format!("read labels.json: {e}")))?;
        self.labels = serde_json::from_slice(&raw)
            .map_err(|e| VnCoreError::Failure(format!("parse labels.json: {e}")))?;
        Ok(())
    }

    fn save_labels_to_disk(&self) -> Result<(), VnCoreError> {
        let bytes = serde_json::to_vec(&self.labels)
            .map_err(|e| VnCoreError::Failure(format!("serialize labels.json: {e}")))?;
        atomic_write_bytes(&self.root.join("labels.json"), &bytes)
    }

    fn load_category_order_from_disk(&mut self) -> Result<(), VnCoreError> {
        let path = self.root.join("category-order.json");
        if !path.exists() {
            return Ok(());
        }
        let raw = fs::read(&path)
            .map_err(|e| VnCoreError::Failure(format!("read category-order.json: {e}")))?;
        self.category_order = serde_json::from_slice(&raw)
            .map_err(|e| VnCoreError::Failure(format!("parse category-order.json: {e}")))?;
        Ok(())
    }

    fn reconcile_interrupted_moves(&self) {
        for base in [self.public_dir(), self.personal_dir()] {
            let Ok(iter) = fs::read_dir(&base) else {
                continue;
            };
            for item in iter.flatten() {
                let path = item.path();
                if path.is_dir() && path.join(".moving").exists() {
                    let _ = fs::remove_dir_all(&path);
                }
            }
        }
    }

    fn load_entries_dir(&mut self, dir: &Path, is_personal: bool) {
        let Ok(iter) = fs::read_dir(dir) else {
            return;
        };
        for item in iter.flatten() {
            let entry_dir = item.path();
            let Some(name) = entry_dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !entry_dir.is_dir() || EntryId::parse_str(name).is_none() {
                continue;
            }
            if let Ok(RecordReadStatus::Authenticated(plain)) =
                self.record_log.read(&entry_dir.join("entry.json"), true)
                && let Ok(mut entry) = serde_json::from_slice::<ClipboardEntry>(&plain)
            {
                entry.is_personal = is_personal;
                self.index.put(entry);
            }
        }
    }

    fn public_dir(&self) -> PathBuf {
        self.root.join("public")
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
}

fn resolve_preview_png(
    vault: &ClipboardVault,
    capture: &ClipboardCapture,
    files: &[ClipboardFile],
    dir_and_scope: &(&Path, bool),
) -> Result<Option<Vec<u8>>, VnCoreError> {
    if let Some(png) = &capture.image_png {
        return Ok(Some(png.clone()));
    }
    let &(entry_dir, to_personal) = dir_and_scope;
    if files.len() == 1 && !files[0].is_directory && is_image_path(&files[0].name) {
        let stored = entry_dir.join("files").join(&files[0].stored_name);
        let raw = if to_personal {
            let cipher = vault.clone_cipher()?;
            super::vault::read_vnc1_to_vec(&cipher, &stored)?
        } else {
            Zeroizing::new(
                fs::read(&stored)
                    .map_err(|e| VnCoreError::Failure(format!("read image attachment: {e}")))?,
            )
        };
        if let Ok(preview) = create_attachment_preview_png(&raw, super::preview::PREVIEW_EDGE) {
            return Ok(Some(preview));
        }
    }
    Ok(None)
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
        if let Some(png) = &capture.image_png
            && let Ok(hash) = hash_encoded_image_sha256(png)
        {
            return format!("image-v2:{}", hex_lower(&hash));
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
    hex_lower(&h.finalize())
}

fn build_prune_candidates(snapshot: &[ClipboardEntry]) -> Vec<PruneCandidate> {
    snapshot
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| {
            Some(PruneCandidate {
                entry_index: i32::try_from(idx).ok()?,
                is_personal: e.is_personal,
                is_pinned: e.is_pinned,
                is_archived: e.is_archived,
                copied_utc_ticks: e.copied_utc.0,
                byte_size: e.byte_size,
            })
        })
        .collect()
}

fn build_entry_metadata(
    pending: &PendingEntry<'_>,
    files: &[ClipboardFile],
    byte_size: i64,
) -> ClipboardEntry {
    let capture = pending.capture;
    let sens = analyze(
        &capture.text,
        &capture.source_app,
        &capture.source_executable,
    );
    let is_sensitive = sens.should_mask() || files.iter().any(|f| is_sensitive_file_name(&f.name));
    let (title, preview, masked_preview) = resolve_entry_display(capture, files, is_sensitive);
    ClipboardEntry {
        id: pending.id,
        kind: pending.kind,
        title,
        preview,
        masked_preview,
        file_count: i32::try_from(files.len()).unwrap_or(i32::MAX),
        primary_extension: primary_file_ext(files),
        fingerprint: pending.fingerprint.to_owned(),
        source_app: capture.source_app.clone(),
        source_executable: capture.source_executable.clone(),
        groups: collect_entry_group_names(pending.kind, &capture.text),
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

fn resolve_entry_display(
    capture: &ClipboardCapture,
    files: &[ClipboardFile],
    is_sensitive: bool,
) -> (String, String, String) {
    if is_sensitive {
        let m = super::sensitive::MASK.to_owned();
        return (m.clone(), m.clone(), m);
    }
    let raw_preview = if !capture.text.is_empty() {
        prefix_utf16_chars(&capture.text, 400).to_owned()
    } else if files.len() == 1 {
        files[0].name.clone()
    } else if files.len() > 1 {
        format!("{} files", files.len())
    } else {
        "Image".to_owned()
    };
    (
        prefix_utf16_chars(&raw_preview, 80).to_owned(),
        raw_preview,
        String::new(),
    )
}

fn collect_entry_group_names(kind: ClipboardKind, text: &str) -> Vec<String> {
    if !matches!(
        kind,
        ClipboardKind::Text | ClipboardKind::Code | ClipboardKind::Link
    ) {
        return Vec::new();
    }
    let mask = classify_groups(text);
    [(1, "Work"), (2, "Personal"), (4, "Code"), (8, "Links")]
        .into_iter()
        .filter(|&(bit, _)| (mask & bit) != 0)
        .map(|(_, label)| label.to_owned())
        .collect()
}

fn copy_file_atomic(src: &Path, dst: &Path) -> Result<(), VnCoreError> {
    let mut input =
        File::open(src).map_err(|e| VnCoreError::Failure(format!("open source file: {e}")))?;
    let mut writer = create_temp_file_near(dst)?;
    let copy_res = (|| -> io::Result<()> {
        io::copy(&mut input, writer.file_mut().map_err(io::Error::other)?)?;
        writer.file_mut().map_err(io::Error::other)?.sync_data()?;
        Ok(())
    })();
    if let Err(err) = copy_res {
        writer.cleanup();
        return Err(VnCoreError::Failure(format!("copy file atomic: {err}")));
    }
    writer.commit(dst)
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Deterministic recursive directory walker bounded by `max_entries` and rejecting reparse links.
fn walk_directory_entries(
    root: &Path,
    max_entries: usize,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<Vec<ScannedEntry>, VnCoreError> {
    let mut out = Vec::new();
    let ctx = WalkCtx {
        base: root,
        max_entries,
        reparse,
    };
    walk_recursive(&ctx, root, &mut out)?;
    Ok(out)
}

fn walk_recursive(
    ctx: &WalkCtx<'_>,
    dir: &Path,
    out: &mut Vec<ScannedEntry>,
) -> Result<(), VnCoreError> {
    let mut children: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| VnCoreError::Failure(format!("read_dir {}: {e}", dir.display())))?
        .filter_map(Result::ok)
        .map(|d| d.path())
        .collect();
    children.sort();
    for path in children {
        if out.len() >= ctx.max_entries {
            return Err(VnCoreError::LimitExceeded(
                "directory import exceeds max contents",
            ));
        }
        if is_reparse_or_symlink(&path, ctx.reparse)? {
            continue;
        }
        push_walked_path(ctx, &path, out)?;
    }
    Ok(())
}

fn is_reparse_or_symlink(
    path: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<bool, VnCoreError> {
    if let Some(insp) = reparse
        && let Some(meta) = insp.inspect_entry(path)?
        && (meta.attributes & FILE_ATTR_REPARSE_POINT) != 0
    {
        return Ok(true);
    }
    let meta = fs::symlink_metadata(path)
        .map_err(|e| VnCoreError::Failure(format!("stat {}: {e}", path.display())))?;
    Ok(meta.file_type().is_symlink())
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

    #[test]
    fn store_import_search_pin_personal_move_and_expiry() {
        let root = temp_store_root("lifecycle");
        let clock = Arc::new(TestClock(AtomicI64::new(639_000_000_000_000_000)));
        let deps = ClipboardStoreDeps {
            clock: clock.clone(),
            protector: Arc::new(EchoProtector),
            replacer: None,
            reparse: None,
        };
        let policy = ClipboardPolicy {
            auto_delete_sensitive: true,
            sensitive_ttl_seconds: 60,
            ..ClipboardPolicy::default()
        };
        let mut store = ClipboardStore::new(root.clone(), policy, deps);
        store.initialize().unwrap();
        let cap = ClipboardCapture {
            text: "https://example.com/docs".to_owned(),
            source_app: "Browser".to_owned(),
            ..ClipboardCapture::default()
        };
        let entry = store.import(&cap, true).unwrap().entry.unwrap();
        assert_eq!(entry.kind, ClipboardKind::Link);
        let page = store.search_page(&SearchPageRequest {
            category: "All".to_owned(),
            query: "example".to_owned(),
            now_ticks: clock.utc_ticks(),
            ..SearchPageRequest::default()
        });
        assert_eq!(page.cards.len(), 1);
        assert!(store.unlock_personal("123456", true).unwrap().succeeded());
        assert!(store.move_to_personal(entry.id).unwrap().is_personal);
        assert!(store.read_content(entry.id).is_ok());
        store.lock_personal();
        assert!(store.read_content(entry.id).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
