//! Stateful M08 clipboard store host: bounded writer worker, preemptible search, HTTP drop resolve, and Win32 seams.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{SendTimeoutError, Sender, bounded};
use parking_lot::{Mutex, RwLock};
use serde::Deserialize;
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::clipboard::model::{
    ClipboardCapture, ClipboardContent, ClipboardImportResult, ClipboardKind, ClipboardPolicy,
    ClipboardSearchPage, ClipboardUnlockResult, DEFAULT_MAX_DROP_IMAGE_BYTES, EntryId, UtcTicks,
};
use vnotch_core::clipboard::preview::{
    BgraImageDims, MAX_DROP_PIXELS, PREVIEW_EDGE, PreviewDecodeOptions,
    decode_card_thumbnail_frame, decode_preview_bgra, encode_bgra32_to_png, reencode_to_png,
};
use vnotch_core::clipboard::ssrf::{
    decode_data_uri_image, decode_html_entities, extract_download_url_image, extract_html_img_src,
    extract_source_url, is_local_import_path, strip_html_fragment_tags,
};
use vnotch_core::clipboard::store::{
    AttachmentLookup, BatchEntryUpdate, ClipboardStore, ClipboardStoreDeps, SearchPageRequest,
};
use vnotch_core::clipboard::vault::ClipboardVault;
use zeroize::{Zeroize, Zeroizing};

use super::fs_win32::{
    ExportLeaseGuard, available_disk_bytes, sweep_stale_export_leases,
    sweep_stale_export_leases_excluding,
};
use super::http::M08HttpFetcher;
use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::sys::dpapi::Win32DpapiProtector;
use crate::sys::fs::Win32ReparseInspector;
use crate::sys::m03::win32::{Win32Clock, Win32FileReplacer};

const WRITER_QUEUE_CAP: usize = 256;
const WRITER_STACK_BYTES: usize = 320 * 1024;
const EVENT_QUEUE_CAP: usize = 256;
const WRITER_DRAIN_TIMEOUT: Duration = Duration::from_secs(3);
const WRITER_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const MIN_FREE_DISK_MARGIN: u64 = 1024 * 1024;
const MAX_THUMB_CACHE_ITEMS: usize = 16;
const MAX_THUMB_CACHE_BYTES: usize = 2 * 1024 * 1024 + 512 * 1024;
const MAX_RAW_PREVIEW_ABSORB_BYTES: usize = 512 * 1024;

/// Coalesced clipboard store event POD queued via `EventQueue<VnClipboardEventPod>` (24 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VnClipboardEventPod {
    /// Event kind (`1 = entry_added`, `2 = entry_updated`, `3 = entry_deleted`, `4 = pruned`, `5 = locked`, `6 = unlocked`).
    pub kind: u32,
    /// Optional event flags (`bit 0 = is_personal`).
    pub flags: u32,
    /// Affected `EntryId` raw bytes, or all zeroes for store-wide events.
    pub entry_id: [u8; 16],
}

const _: () = assert!(std::mem::size_of::<VnClipboardEventPod>() == 24);

/// Input payload for `vn_clipboard_store_update` (JSON-serialized).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardUpdateCommand {
    /// Operation name: `"pin"`, `"unpin"`, `"archive"`, `"unarchive"`, `"movePersonal"`, `"movePublic"`,
    /// `"createLabel"`, `"renameLabel"`, `"deleteLabel"`, `"assignLabel"`, `"unassignLabel"`, `"setCategoryOrder"`.
    pub op: String,
    /// Optional entry identifier (32-char hex or GUID).
    pub entry_id: Option<String>,
    /// Optional label identifier.
    pub label_id: Option<String>,
    /// Optional label name or value.
    pub name: Option<String>,
    /// Optional explicit category order list.
    pub category_order: Option<Vec<String>>,
}

type WriteTask = Box<dyn FnOnce(&mut ClipboardStore) + Send>;

#[derive(Default)]
struct WriterRuntime {
    tx: Option<Sender<WriteTask>>,
    handle: Option<JoinHandle<()>>,
    done_rx: Option<mpsc::Receiver<()>>,
    closed: bool,
}

#[derive(Default)]
struct ExportRegistry {
    active_leases: HashMap<PathBuf, ExportLeaseGuard>,
    by_entry: HashMap<EntryId, HashSet<PathBuf>>,
}

type ThumbKey = (EntryId, bool, i32, i32);

#[derive(Default)]
struct ThumbFrameCache {
    current_bytes: usize,
    entries: HashMap<ThumbKey, Zeroizing<Vec<u8>>>,
    order: VecDeque<ThumbKey>,
}

impl ThumbFrameCache {
    fn get(&mut self, key: &ThumbKey) -> Option<Vec<u8>> {
        let bytes = self.entries.get(key)?.as_slice().to_vec();
        if self.order.back() != Some(key) {
            self.order.retain(|k| k != key);
            self.order.push_back(*key);
        }
        Some(bytes)
    }

    fn insert(&mut self, key: ThumbKey, bytes: Vec<u8>) {
        self.remove_key(&key);
        if bytes.len() > MAX_THUMB_CACHE_BYTES {
            return;
        }
        self.evict_until(
            MAX_THUMB_CACHE_ITEMS.saturating_sub(1),
            MAX_THUMB_CACHE_BYTES - bytes.len(),
        );
        self.current_bytes += bytes.len();
        self.order.push_back(key);
        self.entries.insert(key, Zeroizing::new(bytes));
    }

    fn remove_key(&mut self, key: &ThumbKey) {
        if let Some(removed) = self.entries.remove(key) {
            self.current_bytes = self.current_bytes.saturating_sub(removed.len());
            self.order.retain(|k| k != key);
        }
    }

    fn remove_entries(&mut self, ids: &[EntryId]) {
        if ids.is_empty() || self.entries.is_empty() {
            return;
        }
        let keys: Vec<ThumbKey> = self
            .order
            .iter()
            .copied()
            .filter(|(id, _, _, _)| ids.contains(id))
            .collect();
        for k in keys {
            self.remove_key(&k);
        }
        self.shrink_if_small();
    }

    fn clear_personal(&mut self) {
        let keys: Vec<ThumbKey> = self
            .order
            .iter()
            .copied()
            .filter(|&(_, personal, _, _)| personal)
            .collect();
        for k in keys {
            self.remove_key(&k);
        }
        self.shrink_if_small();
    }

    fn clear_all(&mut self) {
        self.current_bytes = 0;
        self.entries.clear();
        self.order.clear();
        self.entries.shrink_to_fit();
        self.order.shrink_to_fit();
    }

    fn evict_to(&mut self, keep_items: usize, keep_bytes: usize) {
        self.evict_until(keep_items, keep_bytes);
        self.shrink_if_small();
    }

    fn shrink_if_small(&mut self) {
        if self.entries.len() <= 4 {
            self.entries.shrink_to_fit();
            self.order.shrink_to_fit();
        }
    }

    fn evict_until(&mut self, max_items: usize, max_bytes: usize) {
        while (self.entries.len() > max_items || self.current_bytes > max_bytes)
            && let Some(oldest) = self.order.front().copied()
        {
            self.remove_key(&oldest);
        }
    }
}

const fn quantize_thumb_dim(dim: i32) -> i32 {
    let max_edge = PREVIEW_EDGE.cast_signed();
    if dim <= 0 {
        return max_edge;
    }
    let rounded = ((dim.saturating_add(15)) / 16) * 16;
    if rounded > max_edge {
        max_edge
    } else if rounded < 16 {
        16
    } else {
        rounded
    }
}

/// Thread-safe host owning a [`ClipboardStore`], bounded writer worker, HTTP fetcher, and Win32 seams.
pub struct ClipboardStoreHost {
    store: Arc<RwLock<ClipboardStore>>,
    writer: Mutex<WriterRuntime>,
    search_gen: AtomicU64,
    events: EventQueue<VnClipboardEventPod>,
    http: Option<M08HttpFetcher>,
    cancel_tx: watch::Sender<bool>,
    allow_network_artwork: AtomicBool,
    export_lease_dir: PathBuf,
    export_state: Mutex<ExportRegistry>,
    thumb_cache: Mutex<ThumbFrameCache>,
}

impl ClipboardStoreHost {
    /// Opens a [`ClipboardStoreHost`] backed by Windows DPAPI, clock, `ReplaceFileW`, and `FindFirstFileW`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] when store initialization or history migration fails.
    pub fn open(
        root: PathBuf,
        policy: ClipboardPolicy,
        allow_network_artwork: bool,
        target_hwnd: isize,
    ) -> Result<Self, VnCoreError> {
        let export_lease_dir = root.join(".export-leases");
        sweep_stale_export_leases(&export_lease_dir);
        let deps = ClipboardStoreDeps {
            clock: Arc::new(Win32Clock),
            protector: Arc::new(Win32DpapiProtector),
            replacer: Some(Arc::new(Win32FileReplacer)),
            reparse: Some(Arc::new(Win32ReparseInspector)),
        };
        let mut inner = ClipboardStore::new(root, policy, deps);
        inner.initialize()?;
        inner.trim_memory_caches();
        let store = Arc::new(RwLock::new(inner));
        let (cancel_tx, _) = watch::channel(false);
        Ok(Self {
            store,
            writer: Mutex::new(WriterRuntime::default()),
            search_gen: AtomicU64::new(0),
            events: EventQueue::new(EVENT_QUEUE_CAP, target_hwnd, WM_VNOTCH_WAKE),
            http: M08HttpFetcher::new().ok(),
            cancel_tx,
            allow_network_artwork: AtomicBool::new(allow_network_artwork),
            export_lease_dir,
            export_state: Mutex::new(ExportRegistry::default()),
            thumb_cache: Mutex::new(ThumbFrameCache::default()),
        })
    }

    /// Applies encryption to local history files on the serialized store writer.
    ///
    /// # Errors
    /// Returns the writer or migration error if protection could not be applied.
    pub fn set_history_encryption(&self, enabled: bool) -> Result<(), VnCoreError> {
        self.run_write(move |store| store.set_history_encryption(enabled))
    }

    /// Updates runtime clipboard policy knobs including `allow_network_artwork`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if the writer worker is closed.
    pub fn set_policy(&self, policy: ClipboardPolicy) -> Result<(), VnCoreError> {
        self.allow_network_artwork
            .store(policy.allow_network_artwork, Ordering::Release);
        self.run_write(move |store| {
            store.set_policy(policy);
            Ok(())
        })
    }

    fn ensure_writer_tx(&self) -> Result<Sender<WriteTask>, VnCoreError> {
        let mut guard = self.writer.lock();
        if guard.closed {
            return Err(VnCoreError::Cancelled);
        }
        if let Some(tx) = guard.tx.clone() {
            return Ok(tx);
        }
        let spawned = spawn_writer_worker(Arc::clone(&self.store))?;
        let tx = spawned.tx.clone().ok_or(VnCoreError::Cancelled)?;
        *guard = spawned;
        Ok(tx)
    }

    fn run_write<R, F>(&self, op: F) -> Result<R, VnCoreError>
    where
        R: Send + 'static,
        F: FnOnce(&mut ClipboardStore) -> Result<R, VnCoreError> + Send + 'static,
    {
        let (resp_tx, resp_rx) = mpsc::sync_channel(1);
        let job: WriteTask = Box::new(move |store| {
            let _ = resp_tx.send(op(store));
        });
        let tx = self.ensure_writer_tx()?;
        match tx.send_timeout(job, WRITER_SEND_TIMEOUT) {
            Ok(()) => resp_rx.recv().map_err(|_| {
                VnCoreError::Failure("writer worker exited unexpectedly".to_owned())
            })?,
            Err(SendTimeoutError::Timeout(_)) => Err(VnCoreError::LimitExceeded(
                "clipboard writer queue capacity (256) timed out",
            )),
            Err(SendTimeoutError::Disconnected(_)) => Err(VnCoreError::Cancelled),
        }
    }

    fn emit_event(&self, kind: u32, is_personal: bool, entry_id: Option<EntryId>) {
        let _ = self.events.push(VnClipboardEventPod {
            kind,
            flags: u32::from(is_personal),
            entry_id: entry_id.map_or([0u8; 16], |id| id.0),
        });
    }

    /// Captures a new clipboard item through the serialized writer worker.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on validation, policy, disk-space, or queue overflow errors.
    pub fn capture(
        &self,
        capture: ClipboardCapture,
        approved: bool,
    ) -> Result<ClipboardImportResult, VnCoreError> {
        let (res, evicted_ids) =
            self.run_write(move |store| store.import_with_evictions(&capture, approved))?;
        if !evicted_ids.is_empty() {
            self.thumb_cache.lock().remove_entries(&evicted_ids);
            self.release_entry_exports(&evicted_ids);
            self.emit_event(4, false, None);
        }
        if let Some(entry) = &res.entry {
            self.emit_event(1, entry.is_personal, Some(entry.id));
        }
        Ok(res)
    }

    /// Retry records missed on startup or unlock before refreshing the tray.
    /// # Errors
    /// Returns persistence errors while reconciling recovered entries.
    pub fn refresh_incomplete_history(&self) -> Result<bool, VnCoreError> {
        if !self.store.read().has_unreadable_entries() {
            return Ok(false);
        }
        let incomplete = self.run_write(ClipboardStore::retry_unreadable_entries)?;
        self.prune(false)?;
        Ok(incomplete)
    }

    /// Evaluates a paginated search with generation-counter preemption, returning `(query_id, page)`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Cancelled` if superseded by a newer search before or during evaluation.
    pub fn search(
        &self,
        req: &SearchPageRequest,
    ) -> Result<(u64, ClipboardSearchPage), VnCoreError> {
        let my_gen = self.search_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let (page, backfill) = {
            let guard = self.store.read();
            guard.search_page_cancellable(req, || {
                self.search_gen.load(Ordering::Acquire) != my_gen
            })?
        };
        if self.search_gen.load(Ordering::Acquire) != my_gen {
            return Err(VnCoreError::Cancelled);
        }
        if !backfill.is_empty()
            && let Some(mut wg) = self.store.try_write()
        {
            wg.absorb_search_cache_backfill(backfill);
        }
        Ok((my_gen, page))
    }

    /// Reads an entry's hydrated content or optionally scaled preview bytes.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if the entry does not exist or personal vault is locked.
    pub fn read_content_abi(
        &self,
        id: EntryId,
        flags: u32,
        target_size: (i32, i32),
    ) -> Result<Vec<u8>, VnCoreError> {
        if (flags & 6) == 6 && target_size.0 > 0 && target_size.1 > 0 {
            return self.read_scaled_thumb_frame(id, target_size);
        }
        if (flags & 2) != 0 {
            let (png, is_personal) = {
                let guard = self.store.read();
                let personal = guard.get_entry(id).is_some_and(|e| e.is_personal);
                let bytes = guard
                    .read_preview_image_shared(id)?
                    .ok_or(VnCoreError::InvalidArg("preview image not found"))?;
                (bytes, personal)
            };
            if target_size.0 <= 0 || target_size.1 <= 0 {
                if target_size.0 <= 0
                    && target_size.1 <= 0
                    && png.len() <= MAX_RAW_PREVIEW_ABSORB_BYTES
                    && let Some(mut wg) = self.store.try_write()
                {
                    wg.absorb_preview_cache(id, is_personal, png.clone());
                }
                return Ok(png);
            }
            return decode_optional_scaled_preview(&png, target_size);
        }
        let guard = self.store.read();
        let content: ClipboardContent = guard.read_content(id)?;
        postcard::to_allocvec(&content)
            .map_err(|e| VnCoreError::Failure(format!("postcard content: {e}")))
    }

    fn read_scaled_thumb_frame(
        &self,
        id: EntryId,
        target_size: (i32, i32),
    ) -> Result<Vec<u8>, VnCoreError> {
        let qw = quantize_thumb_dim(target_size.0);
        let qh = quantize_thumb_dim(target_size.1);
        let is_personal = self
            .store
            .read()
            .get_entry(id)
            .ok_or(VnCoreError::InvalidArg("preview entry not found"))?
            .is_personal;
        let key = (id, is_personal, qw, qh);
        if let Some(hit) = self.thumb_cache.lock().get(&key) {
            return Ok(hit);
        }
        self.decode_and_cache_thumb_frame(key)
    }

    fn decode_and_cache_thumb_frame(&self, key: ThumbKey) -> Result<Vec<u8>, VnCoreError> {
        let (id, is_personal, qw, qh) = key;
        let mut png = self
            .store
            .read()
            .read_preview_image_shared(id)?
            .ok_or(VnCoreError::InvalidArg("preview image not found"))?;
        let opts = PreviewDecodeOptions {
            target_width: qw,
            target_height: qh,
            is_personal,
        };
        let frame_res = decode_card_thumbnail_frame(&png, opts);
        if is_personal {
            png.zeroize();
        }
        let frame = frame_res?;
        let still_valid = self
            .store
            .read()
            .get_entry(id)
            .is_some_and(|e| e.is_personal == is_personal);
        if still_valid {
            self.thumb_cache.lock().insert(key, frame.clone());
        }
        Ok(frame)
    }

    /// Unlocks or initializes the personal vault with a 6-digit passcode (PBKDF2 runs lock-free).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on writer worker failure.
    pub fn unlock(
        &self,
        pin: &str,
        create_if_missing: bool,
    ) -> Result<ClipboardUnlockResult, VnCoreError> {
        let snapshot = { self.store.read().snapshot_unlock_inputs() };
        if let Some(rate_limited) = snapshot.rate_limited_result() {
            return Ok(rate_limited);
        }
        let Some(prepared) =
            ClipboardVault::derive_unlock_off_lock(&snapshot, pin, create_if_missing)
        else {
            return Ok(snapshot
                .rate_limited_result()
                .unwrap_or(ClipboardUnlockResult {
                    status: vnotch_core::clipboard::model::ClipboardUnlockStatus::InvalidPin,
                    retry_after_utc: UtcTicks(0),
                }));
        };
        let res = self.run_write(move |store| store.commit_prepared_unlock(prepared))?;
        if res.succeeded() {
            self.emit_event(6, true, None);
        }
        Ok(res)
    }

    /// Locks the personal vault immediately (or resets it when `reset_vault` is true), zeroizing keys.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if resetting fails or the store is closing.
    pub fn lock(&self, reset_vault: bool) -> Result<(), VnCoreError> {
        let personal_exports = {
            normalize_export_path(self.store.read().root())
                .join("exports")
                .join("personal")
        };
        self.release_personal_export_leases(&personal_exports);
        let tracked_ids: Vec<EntryId> = if reset_vault {
            self.export_state.lock().by_entry.keys().copied().collect()
        } else {
            Vec::new()
        };
        let orphaned_ids = self.run_write(move |store| {
            if reset_vault {
                store.reset_personal()?;
                Ok(tracked_ids
                    .into_iter()
                    .filter(|&id| store.get_entry(id).is_none())
                    .collect())
            } else {
                store.lock_personal();
                Ok(Vec::new())
            }
        })?;
        self.thumb_cache.lock().clear_personal();
        self.release_entry_exports(&orphaned_ids);
        self.emit_event(5, true, None);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn active_lease_count(&self) -> usize {
        self.export_state.lock().active_leases.len()
    }

    #[cfg(test)]
    pub(crate) fn drain_events(&self) -> Vec<VnClipboardEventPod> {
        let mut out = Vec::new();
        let _ = self.events.drain_into(&mut out, 256);
        out
    }

    fn active_export_lease_dirs(&self) -> Vec<PathBuf> {
        self.export_state
            .lock()
            .active_leases
            .keys()
            .cloned()
            .collect()
    }

    fn release_personal_export_leases(&self, personal_exports_root: &Path) {
        let norm_root = normalize_export_path(personal_exports_root);
        let mut reg = self.export_state.lock();
        clear_personal_exports_locked(&norm_root, &mut reg);
    }

    fn release_entry_exports(&self, ids: &[EntryId]) {
        if ids.is_empty() {
            return;
        }
        let mut dirs_to_remove = Vec::new();
        {
            let mut reg = self.export_state.lock();
            for id in ids {
                if let Some(dirs) = reg.by_entry.remove(id) {
                    for dir in dirs {
                        reg.active_leases.remove(&dir);
                        dirs_to_remove.push(dir);
                    }
                }
            }
        }
        for dir in dirs_to_remove {
            let _ = fs::remove_dir_all(&dir);
        }
    }

    /// Exports an attachment to `dest_path` after verifying disk space and acquiring an export lease.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on invalid path, insufficient free space, or extraction/copy error.
    pub fn export_attachment(
        &self,
        lookup: &AttachmentLookup<'_>,
        dest_path: &Path,
    ) -> Result<(), VnCoreError> {
        if !is_local_import_path(&dest_path.to_string_lossy()) {
            return Err(VnCoreError::InvalidArg(
                "export destination must be a local path",
            ));
        }
        let _lease = ExportLeaseGuard::acquire(&self.export_lease_dir)?;
        let parent = dest_path.parent().unwrap_or(dest_path);
        if parent.exists() && available_disk_bytes(parent)? < MIN_FREE_DISK_MARGIN {
            return Err(VnCoreError::LimitExceeded(
                "insufficient disk space for export",
            ));
        }
        self.store
            .read()
            .materialize_attachment_to(lookup, dest_path)
    }

    /// Deletes a single entry by ID and cleans up any per-entry export dirs/leases.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on disk/vault failure.
    pub fn delete_entry(&self, id: EntryId) -> Result<bool, VnCoreError> {
        self.delete_selected(vec![id], false)
    }

    fn delete_selected(&self, ids: Vec<EntryId>, protected: bool) -> Result<bool, VnCoreError> {
        let (deleted, result) =
            self.run_write(move |store| Ok(store.delete_batch_report(&ids, protected)))?;
        self.on_batch_deleted(&deleted);
        result.map(|()| !deleted.is_empty())
    }

    /// Deletes explicit entries (0), clears public entries (1), or deletes selected unprotected entries (2).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on invalid mode or persistence error.
    pub fn delete_batch(&self, mode: u8, ids: Vec<EntryId>) -> Result<(), VnCoreError> {
        match mode {
            0 | 2 => self.delete_selected(ids, mode == 2).map(|_| ()),
            1 => self.prune(true).map(|_| ()),
            _ => Err(VnCoreError::InvalidArg("invalid delete mode")),
        }
    }

    fn on_batch_deleted(&self, deleted: &[EntryId]) {
        if !deleted.is_empty() {
            self.thumb_cache.lock().remove_entries(deleted);
            self.release_entry_exports(deleted);
            let single_id = (deleted.len() == 1).then(|| deleted[0]);
            self.emit_event(3, false, single_id);
        }
    }

    /// Exports, releases, or keeps materialized attachment paths under `root/exports`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on invalid operation, insufficient disk space, or export error.
    pub fn export_batch(
        &self,
        op: u8,
        ids: &[EntryId],
        paths: &[String],
    ) -> Result<Vec<String>, VnCoreError> {
        let exports_root = {
            let guard = self.store.read();
            normalize_export_path(guard.root()).join("exports")
        };
        match op {
            0 => self.materialize_export_entries(&exports_root, ids),
            1 => {
                release_export_paths(&exports_root, paths, &self.export_state);
                Ok(Vec::new())
            }
            2 => {
                self.keep_export_paths(&exports_root, paths)?;
                sweep_stale_export_leases_excluding(
                    &exports_root,
                    &self.active_export_lease_dirs(),
                );
                self.prune_missing_tracked_exports();
                Ok(paths.to_vec())
            }
            _ => Err(VnCoreError::InvalidArg("invalid export op")),
        }
    }

    fn prune_missing_tracked_exports(&self) {
        let mut reg = self.export_state.lock();
        reg.by_entry.retain(|_, dirs| {
            dirs.retain(|d| d.exists());
            !dirs.is_empty()
        });
    }

    fn keep_export_paths(&self, exports_root: &Path, paths: &[String]) -> Result<(), VnCoreError> {
        let canon_root = normalize_export_path(exports_root);
        let personal_root = canon_root.join("personal");
        let mut reg = self.export_state.lock();
        let mut target_dirs = Vec::with_capacity(paths.len());
        let mut acquired = HashMap::new();
        for p in paths {
            let Some(dir) = resolve_export_lease_dir(&canon_root, Path::new(p)) else {
                continue;
            };
            if !reg.active_leases.contains_key(&dir)
                && let std::collections::hash_map::Entry::Vacant(slot) = acquired.entry(dir.clone())
            {
                let guard = if dir.starts_with(&personal_root) {
                    ExportLeaseGuard::acquire_protected_files(&dir)?
                } else {
                    ExportLeaseGuard::acquire(&self.export_lease_dir)?
                };
                slot.insert(guard);
            }
            target_dirs.push(dir);
        }
        let mut retained = HashMap::with_capacity(target_dirs.len());
        for dir in target_dirs {
            if let Some(guard) = reg
                .active_leases
                .remove(&dir)
                .or_else(|| acquired.remove(&dir))
            {
                retained.insert(dir, guard);
            }
        }
        reg.active_leases = retained;
        Ok(())
    }

    fn materialize_export_entries(
        &self,
        exports_root: &Path,
        ids: &[EntryId],
    ) -> Result<Vec<String>, VnCoreError> {
        let mut out_paths = Vec::new();
        let mut created_dirs = Vec::new();
        for &id in ids {
            let mut state = (&mut out_paths, &mut created_dirs);
            if let Err(err) = self.materialize_one_entry_dir(exports_root, id, &mut state) {
                let mut reg = self.export_state.lock();
                for (eid, dir) in created_dirs {
                    reg.active_leases.remove(&dir);
                    remove_tracked_dir(&mut reg.by_entry, eid, &dir);
                    let _ = fs::remove_dir_all(&dir);
                }
                return Err(err);
            }
        }
        Ok(out_paths)
    }

    fn materialize_one_entry_dir(
        &self,
        exports_root: &Path,
        id: EntryId,
        out: &mut (&mut Vec<String>, &mut Vec<(EntryId, PathBuf)>),
    ) -> Result<(), VnCoreError> {
        let guard = self.store.read();
        let content = guard.read_content(id)?;
        let is_personal = content.entry.is_personal;
        let scope = if is_personal { "personal" } else { "public" };
        let export_dir = normalize_export_path(
            &exports_root
                .join(scope)
                .join(EntryId::new_random()?.to_n_string()),
        );
        prepare_export_dir(&export_dir)?;
        out.1.push((id, export_dir.clone()));
        materialize_single_export(&guard, (id, &content), &export_dir, out.0)?;
        let lease = if is_personal {
            ExportLeaseGuard::acquire_protected_files(&export_dir)?
        } else {
            ExportLeaseGuard::acquire(&self.export_lease_dir)?
        };
        let mut reg = self.export_state.lock();
        reg.active_leases.insert(export_dir.clone(), lease);
        reg.by_entry.entry(id).or_default().insert(export_dir);
        Ok(())
    }

    /// Runs retention/sensitive pruning and cleans up stale export staging artifacts.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on store persistence error.
    pub fn prune(&self, clear_public_unpinned: bool) -> Result<i32, VnCoreError> {
        self.prune_at(0, clear_public_unpinned)
    }

    /// Runs expiry/retention pruning at an explicit UTC tick timestamp (`<= 0` uses current clock).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on store persistence error.
    pub fn prune_at(
        &self,
        now_utc_ticks: i64,
        clear_public_unpinned: bool,
    ) -> Result<i32, VnCoreError> {
        let exports_root = {
            let guard = self.store.read();
            normalize_export_path(guard.root()).join("exports")
        };
        let (deleted_ids, result) = self.run_write(move |store| {
            if clear_public_unpinned {
                let ids = store.clear_public_candidates()?;
                Ok(store.delete_batch_report(&ids, false))
            } else {
                Ok((store.purge_expired_at(now_utc_ticks)?, Ok(())))
            }
        })?;
        self.thumb_cache.lock().remove_entries(&deleted_ids);
        self.release_entry_exports(&deleted_ids);
        sweep_stale_export_leases(&self.export_lease_dir);
        sweep_stale_export_leases_excluding(&exports_root, &self.active_export_lease_dirs());
        self.prune_missing_tracked_exports();
        let count = i32::try_from(deleted_ids.len()).unwrap_or(i32::MAX);
        if count > 0 {
            self.emit_event(4, false, None);
        }
        result.map(|()| count)
    }

    /// Applies an ABI 2.2 `vn_clipboard_store_update` operation and returns postcard response bytes.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on invalid op, malformed postcard payload, or store persistence failure.
    pub fn update_abi(&self, cmd: AbiUpdateRequest) -> Result<Vec<u8>, VnCoreError> {
        let id = cmd.id;
        if let Some(result) = self.read_abi(&cmd) {
            return result;
        }
        if cmd.op == 15 {
            return self.apply_retention_abi(&cmd);
        }
        if cmd.op == 13 {
            return self.delete_confirmed_abi(&cmd.payload);
        }
        if cmd.op == 7 {
            let policy: ClipboardPolicy = postcard::from_bytes(&cmd.payload)
                .map_err(|_| VnCoreError::InvalidArg("invalid policy payload"))?;
            self.set_policy(policy)?;
            self.emit_event(2, false, Some(id));
            return Ok(Vec::new());
        }
        if cmd.op == 6 {
            self.thumb_cache.lock().evict_to(4, 640 * 1024);
            return self.run_write(|store| {
                store.trim_memory_caches();
                Ok(Vec::new())
            });
        }
        if cmd.op == 10 {
            return self.apply_batch_abi(&cmd.payload);
        }
        if cmd.op == 3 {
            self.thumb_cache.lock().remove_entries(&[id]);
        }
        let out = self.run_write(move |store| apply_abi_update(store, &cmd))?;
        self.emit_event(2, false, Some(id));
        Ok(out)
    }

    fn apply_batch_abi(&self, payload: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        let batch: BatchEntryUpdate = postcard::from_bytes(payload)
            .map_err(|_| VnCoreError::InvalidArg("invalid batch update payload"))?;
        let (ids, result) = self.run_write(move |store| {
            let result = store.update_entries_batch(&batch);
            Ok((batch.ids, result))
        })?;
        self.thumb_cache.lock().remove_entries(&ids);
        self.emit_event(2, false, None);
        result.map(|count| count.to_le_bytes().to_vec())
    }

    fn apply_retention_abi(&self, cmd: &AbiUpdateRequest) -> Result<Vec<u8>, VnCoreError> {
        let ticks: i64 = postcard::from_bytes(&cmd.payload)
            .map_err(|_| VnCoreError::InvalidArg("invalid retention timestamp"))?;
        let changed = if cmd.flag {
            let deleted = self.run_write(move |store| store.expire_sensitive_at(ticks))?;
            self.on_batch_deleted(&deleted);
            !deleted.is_empty()
        } else {
            self.prune_at(ticks, false)? > 0
        };
        Ok(vec![u8::from(changed)])
    }

    fn delete_confirmed_abi(&self, payload: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        let ids: Vec<EntryId> = postcard::from_bytes(payload)
            .map_err(|_| VnCoreError::InvalidArg("invalid confirmed IDs"))?;
        Ok(vec![u8::from(self.delete_selected(ids, true)?)])
    }

    fn read_abi(&self, cmd: &AbiUpdateRequest) -> Option<Result<Vec<u8>, VnCoreError>> {
        if cmd.op == 14 {
            return Some(
                postcard::to_allocvec(&self.store.read().category_counts())
                    .map_err(|e| VnCoreError::Failure(e.to_string())),
            );
        }
        if cmd.op == 11 {
            let guard = self.store.read();
            return Some(
                postcard::to_allocvec(&guard.snapshot_entries(cmd.flag))
                    .map_err(|e| VnCoreError::Failure(e.to_string())),
            );
        }
        if cmd.op == 12 {
            return Some(
                postcard::to_allocvec(&self.store.read().empty_tray_ids(100_000))
                    .map_err(|e| VnCoreError::Failure(e.to_string())),
            );
        }
        if cmd.op == 8 {
            let guard = self.store.read();
            return Some(encode_entry_opt(Ok(guard.get_entry(cmd.id))));
        }
        if cmd.op == 9 {
            let guard = self.store.read();
            return Some(
                postcard::to_allocvec(&(guard.labels(), guard.category_order()))
                    .map_err(|e| VnCoreError::Failure(e.to_string())),
            );
        }
        None
    }

    /// Resolves raw drop formats (`text`, `html`, `download_url`, `uri_list`, `image_url`, PNG/BGRA, `file_paths`)
    /// into a validated [`ClipboardCapture`].
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if SSRF/device-path/image-size/encoding checks fail.
    pub fn drop_resolve_capture(
        &self,
        req: &DropResolveInput<'_>,
    ) -> Result<ClipboardCapture, VnCoreError> {
        let mut capture = resolve_drop_text_and_paths(req, self.policy_max_items())?;
        capture.copied_utc = UtcTicks(vnotch_core::seam::Clock::utc_ticks(&Win32Clock));
        if !capture.file_paths.is_empty() {
            return Ok(capture);
        }
        if !req.raw_image_bytes.is_empty() {
            capture.image_png = Some(encode_or_validate_drop_image(req)?);
            return Ok(capture);
        }
        let max_bytes = usize::try_from(DEFAULT_MAX_DROP_IMAGE_BYTES).unwrap_or(20 * 1024 * 1024);
        if let Some(url) = pick_drop_image_url(req) {
            capture.image_png =
                Some(self.fetch_or_decode_drop_url(&url, req.allow_network, max_bytes)?);
        }
        Ok(capture)
    }

    fn fetch_or_decode_drop_url(
        &self,
        url: &str,
        allow_network: bool,
        max_bytes: usize,
    ) -> Result<Vec<u8>, VnCoreError> {
        let max_i32 = i32::try_from(max_bytes).unwrap_or(i32::MAX);
        if url.starts_with("data:") {
            let decoded = decode_data_uri_image(url, max_i32)?;
            return reencode_to_png(&decoded, MAX_DROP_PIXELS, max_bytes);
        }
        if !(allow_network && self.allow_network_artwork.load(Ordering::Acquire)) {
            return Err(VnCoreError::Unauthorized(
                "Network artwork download is disabled",
            ));
        }
        let mut cancel_rx = self.cancel_tx.subscribe();
        let fetcher = self
            .http
            .as_ref()
            .ok_or_else(|| VnCoreError::Failure("HTTP fetcher unavailable".to_owned()))?;
        let raw = fetcher.fetch_bounded(url, max_bytes, &mut cancel_rx)?;
        reencode_to_png(&raw, MAX_DROP_PIXELS, max_bytes)
    }

    fn policy_max_items(&self) -> usize {
        let guard = self.store.read();
        usize::try_from(guard.policy().max_import_items.max(1)).unwrap_or(512)
    }

    /// Applies an entry/label/category-order update command.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on malformed command arguments or store failure.
    pub fn update(&self, cmd: ClipboardUpdateCommand) -> Result<Vec<u8>, VnCoreError> {
        let out = self.run_write(move |store| apply_update_command(store, cmd))?;
        self.emit_event(2, false, None);
        Ok(out)
    }

    /// Shuts down cancellation watchers and drains the bounded writer queue up to 3 seconds.
    pub fn close(&self) {
        let _ = self.cancel_tx.send(true);
        self.thumb_cache.lock().clear_all();
        {
            let mut reg = self.export_state.lock();
            reg.active_leases.clear();
            reg.by_entry.clear();
            reg.active_leases.shrink_to_fit();
            reg.by_entry.shrink_to_fit();
        }
        let (handle, done_rx) = {
            let mut guard = self.writer.lock();
            guard.closed = true;
            drop(guard.tx.take());
            (guard.handle.take(), guard.done_rx.take())
        };
        let drained = done_rx.is_none_or(|rx| {
            rx.recv_timeout(WRITER_DRAIN_TIMEOUT) != Err(mpsc::RecvTimeoutError::Timeout)
        });
        if drained && let Some(join) = handle {
            let _ = join.join();
        }
    }
}

impl Drop for ClipboardStoreHost {
    fn drop(&mut self) {
        self.close();
    }
}

fn spawn_writer_worker(store: Arc<RwLock<ClipboardStore>>) -> Result<WriterRuntime, VnCoreError> {
    let (tx, rx) = bounded::<WriteTask>(WRITER_QUEUE_CAP);
    let (done_tx, done_rx) = mpsc::channel();
    let handle = thread::Builder::new()
        .name("vnotch-m08-writer".to_owned())
        .stack_size(WRITER_STACK_BYTES)
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                let mut guard = store.write();
                job(&mut guard);
            }
            let _ = done_tx.send(());
        })
        .map_err(|e| VnCoreError::Failure(format!("spawn writer thread: {e}")))?;
    Ok(WriterRuntime {
        tx: Some(tx),
        handle: Some(handle),
        done_rx: Some(done_rx),
        closed: false,
    })
}

fn prepare_export_dir(export_dir: &Path) -> Result<(), VnCoreError> {
    fs::create_dir_all(export_dir)
        .map_err(|e| VnCoreError::Failure(format!("create export dir: {e}")))?;
    if available_disk_bytes(export_dir)? < MIN_FREE_DISK_MARGIN {
        let _ = fs::remove_dir_all(export_dir);
        return Err(VnCoreError::LimitExceeded(
            "insufficient disk space for export",
        ));
    }
    Ok(())
}

fn unique_export_path(export_dir: &Path, raw_name: &str, is_dir: bool) -> PathBuf {
    let safe = Path::new(raw_name)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .unwrap_or("attachment");
    let first = export_dir.join(safe);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = if is_dir {
        (safe, "")
    } else if let Some((s, _)) = safe.rsplit_once('.')
        && !s.is_empty()
    {
        (s, &safe[s.len()..])
    } else {
        (safe, "")
    };
    let mut n = 2u32;
    loop {
        let cand = export_dir.join(format!("{stem} ({n}){ext}"));
        if !cand.exists() {
            return cand;
        }
        n = n.saturating_add(1);
    }
}

fn materialize_single_export(
    guard: &ClipboardStore,
    id_and_content: (EntryId, &ClipboardContent),
    export_dir: &Path,
    out_paths: &mut Vec<String>,
) -> Result<(), VnCoreError> {
    let (id, content) = id_and_content;
    for file in &content.files {
        let dest = unique_export_path(export_dir, &file.name, file.is_directory);
        guard.materialize_attachment_to(
            &AttachmentLookup {
                id,
                stored_name: &file.stored_name,
                is_directory: file.is_directory,
            },
            &dest,
        )?;
        out_paths.push(dest.to_string_lossy().into_owned());
    }
    if content.entry.kind == ClipboardKind::Image && content.files.is_empty() {
        let dest = unique_export_path(export_dir, "Image.png", false);
        if guard.materialize_preview_png_to(id, &dest)? {
            out_paths.push(dest.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

fn decode_optional_scaled_preview(
    png: &[u8],
    target_size: (i32, i32),
) -> Result<Vec<u8>, VnCoreError> {
    let (target_width, target_height) = target_size;
    if target_width <= 0 || target_height <= 0 {
        return Ok(png.to_vec());
    }
    let cap = usize::try_from(target_width)
        .unwrap_or(0)
        .saturating_mul(usize::try_from(target_height).unwrap_or(0))
        .saturating_mul(4)
        .max(4096);
    let mut bgra = vec![0u8; cap];
    let decoded = match decode_preview_bgra(
        png,
        PreviewDecodeOptions {
            target_width,
            target_height,
            is_personal: false,
        },
        &mut bgra,
    ) {
        Ok(d) => d,
        Err(err) => {
            bgra.zeroize();
            return Err(err);
        }
    };
    let used = usize::try_from(decoded.width.max(0))
        .unwrap_or(0)
        .saturating_mul(usize::try_from(decoded.height.max(0)).unwrap_or(0))
        .saturating_mul(4);
    bgra.truncate(used);
    Ok(bgra)
}

fn pick_drop_image_url(req: &DropResolveInput<'_>) -> Option<String> {
    req.image_url
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            req.download_url
                .and_then(|d| extract_download_url_image(d).map(str::to_owned))
        })
        .or_else(|| resolve_drop_image_candidate(req.text, req.html))
}

/// Request payload passed to [`ClipboardStoreHost::update_abi`].
pub struct AbiUpdateRequest {
    /// Update opcode (`0=Pin`, `1=Archive`, `2=SetGroups`, `3=MovePersonal`, `4=SetLabels`, `5=CategoryOrder`, `6=TrimCaches`, `7=SetPolicy`, `8=GetEntry`, `9=GetMetadata`, `10=BatchUpdate`, `11=Snapshot`, `12=EmptyTrayIds`, `13=DeleteConfirmed`, `14=CategoryCounts`, `15=Prune`).
    pub op: u32,
    /// Target `EntryId`.
    pub id: EntryId,
    /// Boolean modifier flag.
    pub flag: bool,
    /// Optional postcard payload.
    pub payload: Vec<u8>,
}

fn resolve_drop_image_candidate(text: Option<&str>, html: Option<&str>) -> Option<String> {
    let allow_html_img = text.is_none_or(|t| {
        let trimmed = t.trim();
        trimmed.is_empty() || reqwest::Url::parse(trimmed).is_ok()
    });
    if allow_html_img
        && let Some(h) = html
        && let Some((off, len)) = extract_html_img_src(h)
    {
        let decoded = decode_html_entities(&h[off..off + len]);
        if let Some(resolved) = resolve_img_src_against_source_url(&decoded, h) {
            return Some(resolved);
        }
    }
    text.and_then(|t| extract_download_url_image(t).map(str::to_owned))
}

fn resolve_img_src_against_source_url(candidate: &str, html: &str) -> Option<String> {
    if let Ok(parsed) = reqwest::Url::parse(candidate) {
        let scheme = parsed.scheme();
        if scheme == "http" || scheme == "https" || scheme == "data" {
            return Some(candidate.to_owned());
        }
    }
    let (off, len) = extract_source_url(html)?;
    let page = reqwest::Url::parse(html[off..off + len].trim()).ok()?;
    let joined = page.join(candidate).ok()?;
    let scheme = joined.scheme();
    (scheme == "http" || scheme == "https" || scheme == "data").then(|| joined.into())
}

fn apply_update_command(
    store: &mut ClipboardStore,
    cmd: ClipboardUpdateCommand,
) -> Result<Vec<u8>, VnCoreError> {
    match cmd.op.as_str() {
        "pin" | "unpin" | "archive" | "unarchive" | "movePersonal" | "movePublic" => {
            apply_entry_mutation(store, &cmd)
        }
        "createLabel" | "renameLabel" | "deleteLabel" | "assignLabel" | "unassignLabel" => {
            apply_label_json_command(store, &cmd)
        }
        "setCategoryOrder" => {
            let order = cmd
                .category_order
                .ok_or(VnCoreError::InvalidArg("missing categoryOrder"))?;
            store.set_category_order(order)?;
            Ok(b"true".to_vec())
        }
        _ => Err(VnCoreError::InvalidArg("unknown clipboard update op")),
    }
}

fn apply_label_json_command(
    store: &mut ClipboardStore,
    cmd: &ClipboardUpdateCommand,
) -> Result<Vec<u8>, VnCoreError> {
    let label_id = || {
        cmd.label_id
            .as_deref()
            .ok_or(VnCoreError::InvalidArg("missing labelId"))
    };
    let label_name = || {
        cmd.name
            .as_deref()
            .ok_or(VnCoreError::InvalidArg("missing label name"))
    };
    let encode =
        |r: Result<Vec<u8>, serde_json::Error>| r.map_err(|e| VnCoreError::Failure(e.to_string()));
    match cmd.op.as_str() {
        "createLabel" => encode(serde_json::to_vec(&store.create_label(label_name()?)?)),
        "renameLabel" => encode(serde_json::to_vec(
            &store.rename_label(label_id()?, label_name()?)?,
        )),
        "deleteLabel" => encode(serde_json::to_vec(&store.delete_label(label_id()?)?)),
        "assignLabel" | "unassignLabel" => {
            let entry_id = parse_entry_id_field(cmd.entry_id.as_deref())?;
            let ok = store.assign_label(entry_id, label_id()?, cmd.op == "assignLabel")?;
            encode(serde_json::to_vec(&ok))
        }
        _ => Err(VnCoreError::InvalidArg("unknown label op")),
    }
}

fn apply_entry_mutation(
    store: &mut ClipboardStore,
    cmd: &ClipboardUpdateCommand,
) -> Result<Vec<u8>, VnCoreError> {
    let id = parse_entry_id_field(cmd.entry_id.as_deref())?;
    match cmd.op.as_str() {
        "pin" | "unpin" => {
            let updated = store.set_pinned(id, cmd.op == "pin")?;
            serde_json::to_vec(&updated).map_err(|e| VnCoreError::Failure(e.to_string()))
        }
        "archive" | "unarchive" => {
            let updated = store.set_archived(id, cmd.op == "archive")?;
            serde_json::to_vec(&updated).map_err(|e| VnCoreError::Failure(e.to_string()))
        }
        "movePersonal" => {
            let updated = store.move_to_personal(id)?;
            serde_json::to_vec(&updated).map_err(|e| VnCoreError::Failure(e.to_string()))
        }
        "movePublic" => {
            let updated = store.move_to_public(id)?;
            serde_json::to_vec(&updated).map_err(|e| VnCoreError::Failure(e.to_string()))
        }
        _ => Err(VnCoreError::InvalidArg("unknown entry mutation op")),
    }
}

fn parse_entry_id_field(raw: Option<&str>) -> Result<EntryId, VnCoreError> {
    let s = raw.ok_or(VnCoreError::InvalidArg("missing entryId"))?;
    let trimmed = s.trim();
    if trimmed.len() == 32 && !trimmed.contains('-') {
        let (chunks, rem) = trimmed.as_bytes().as_chunks::<2>();
        if !rem.is_empty() {
            return Err(VnCoreError::InvalidArg("invalid hex entryId"));
        }
        let mut bytes = [0u8; 16];
        for (idx, chunk) in chunks.iter().enumerate() {
            let pair = std::str::from_utf8(chunk)
                .map_err(|_| VnCoreError::InvalidArg("invalid hex entryId"))?;
            bytes[idx] = u8::from_str_radix(pair, 16)
                .map_err(|_| VnCoreError::InvalidArg("invalid hex entryId"))?;
        }
        return Ok(EntryId(bytes));
    }
    EntryId::parse_str(trimmed).ok_or(VnCoreError::InvalidArg("invalid entryId"))
}

/// Decoded drop-resolution request inputs passed from `vn_clipboard_store_drop_resolve`.
pub struct DropResolveInput<'a> {
    /// Optional UTF-8 plain text.
    pub text: Option<&'a str>,
    /// Optional UTF-8 HTML fragment (`CF_HTML`).
    pub html: Option<&'a str>,
    /// Optional UTF-8 `DownloadURL` data object string.
    pub download_url: Option<&'a str>,
    /// Optional UTF-8 `text/uri-list` data object string.
    pub uri_list: Option<&'a str>,
    /// Optional pre-resolved image URL.
    pub image_url: Option<&'a str>,
    /// Optional raw PNG or BGRA32 image bytes.
    pub raw_image_bytes: &'a [u8],
    /// Positive width when `raw_image_bytes` contains BGRA32 pixels.
    pub raw_width: i32,
    /// Height when `raw_image_bytes` contains BGRA32 pixels.
    pub raw_height: i32,
    /// Stride in bytes when `raw_image_bytes` contains BGRA32 pixels.
    pub raw_stride: i32,
    /// Raw file drop paths validated against local-path policy and `max_import_items`.
    pub file_paths: Vec<String>,
    /// Caller `NetworkPrivacy` artwork permission snapshot.
    pub allow_network: bool,
}

#[derive(Deserialize)]
struct AbiLabelUpdate {
    op: u8,
    label_id: String,
    name: String,
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    s.strip_prefix(r"\\?\")
        .map_or_else(|| path.to_path_buf(), PathBuf::from)
}

fn normalize_export_path(path: &Path) -> PathBuf {
    if has_parent_dir_component(path) {
        return strip_verbatim_prefix(path);
    }
    if let Ok(canon) = path.canonicalize() {
        return strip_verbatim_prefix(&canon);
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        if let Ok(canon) = parent.canonicalize() {
            let mut resolved = strip_verbatim_prefix(&canon);
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        cur = parent;
    }
    strip_verbatim_prefix(path)
}

fn is_n_hex_uuid(s: &str) -> bool {
    s.len() == 32 && EntryId::parse_str(s).is_some()
}

fn resolve_export_lease_dir(canon_root: &Path, raw_path: &Path) -> Option<PathBuf> {
    if has_parent_dir_component(raw_path) {
        return None;
    }
    let candidate = normalize_export_path(raw_path);
    let rel = candidate.strip_prefix(canon_root).ok()?;
    let mut comps = rel.components();
    let Component::Normal(scope_os) = comps.next()? else {
        return None;
    };
    let scope_str = scope_os.to_str()?;
    if scope_str != "public" && scope_str != "personal" {
        return None;
    }
    let Component::Normal(uuid_os) = comps.next()? else {
        return None;
    };
    let uuid_str = uuid_os.to_str()?;
    if !is_n_hex_uuid(uuid_str) || !comps.all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(canon_root.join(scope_str).join(uuid_str))
}

fn remove_tracked_dir(by_entry: &mut HashMap<EntryId, HashSet<PathBuf>>, id: EntryId, dir: &Path) {
    if let Some(dirs) = by_entry.get_mut(&id) {
        dirs.remove(dir);
        if dirs.is_empty() {
            by_entry.remove(&id);
        }
    }
}

fn remove_tracked_dir_anywhere(by_entry: &mut HashMap<EntryId, HashSet<PathBuf>>, dir: &Path) {
    by_entry.retain(|_, dirs| {
        dirs.remove(dir);
        !dirs.is_empty()
    });
}

fn clear_personal_exports_locked(personal_root: &Path, reg: &mut ExportRegistry) {
    let personal_dirs: Vec<PathBuf> = reg
        .active_leases
        .keys()
        .filter(|dir| dir.starts_with(personal_root))
        .cloned()
        .collect();
    for dir in personal_dirs {
        reg.active_leases.remove(&dir);
        let _ = fs::remove_dir_all(&dir);
    }
    reg.by_entry.retain(|_, dirs| {
        dirs.retain(|d| !d.starts_with(personal_root));
        !dirs.is_empty()
    });
    let _ = fs::remove_dir_all(personal_root);
}

fn has_parent_dir_component(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::ParentDir))
}

fn delete_personal_export_target(personal_root: &Path, raw: &Path, lease_dir: &Path) {
    let norm = normalize_export_path(raw);
    if !has_parent_dir_component(&norm) && norm.starts_with(personal_root) && norm != personal_root
    {
        if norm.is_dir() {
            let _ = fs::remove_dir_all(&norm);
        } else if norm.is_file() {
            let _ = fs::remove_file(&norm);
        }
    }
    if !has_parent_dir_component(lease_dir)
        && lease_dir.starts_with(personal_root)
        && lease_dir != personal_root
    {
        let _ = fs::remove_dir_all(lease_dir);
    }
}

fn release_export_paths(
    exports_root: &Path,
    paths: &[String],
    export_state: &Mutex<ExportRegistry>,
) {
    let canon_root = normalize_export_path(exports_root);
    let personal_root = canon_root.join("personal");
    let mut reg = export_state.lock();
    if paths.is_empty() {
        clear_personal_exports_locked(&personal_root, &mut reg);
        return;
    }
    for p in paths {
        let raw = Path::new(p);
        let Some(lease_dir) = resolve_export_lease_dir(&canon_root, raw) else {
            continue;
        };
        reg.active_leases.remove(&lease_dir);
        if lease_dir.starts_with(&personal_root) {
            remove_tracked_dir_anywhere(&mut reg.by_entry, &lease_dir);
            delete_personal_export_target(&personal_root, raw, &lease_dir);
        }
    }
}

fn encode_entry_opt(
    res: Result<Option<vnotch_core::clipboard::model::ClipboardEntry>, VnCoreError>,
) -> Result<Vec<u8>, VnCoreError> {
    postcard::to_allocvec(&res?).map_err(|e| VnCoreError::Failure(e.to_string()))
}

fn move_entry_abi(
    store: &mut ClipboardStore,
    id: EntryId,
    to_personal: bool,
) -> Result<Vec<u8>, VnCoreError> {
    let entry = if to_personal {
        store.move_to_personal(id)?
    } else {
        store.move_to_public(id)?
    };
    postcard::to_allocvec(&entry).map_err(|e| VnCoreError::Failure(e.to_string()))
}

fn apply_abi_update(
    store: &mut ClipboardStore,
    cmd: &AbiUpdateRequest,
) -> Result<Vec<u8>, VnCoreError> {
    match cmd.op {
        0 => encode_entry_opt(store.set_pinned(cmd.id, cmd.flag)),
        1 => encode_entry_opt(store.set_archived(cmd.id, cmd.flag)),
        2 => {
            let groups: Vec<String> = postcard::from_bytes(&cmd.payload)
                .map_err(|_| VnCoreError::InvalidArg("invalid groups payload"))?;
            encode_entry_opt(store.set_groups(cmd.id, &groups))
        }
        3 => move_entry_abi(store, cmd.id, cmd.flag),
        4 => apply_abi_label_update(store, cmd.id, cmd.flag, &cmd.payload),
        5 => {
            let order: Vec<String> = postcard::from_bytes(&cmd.payload)
                .map_err(|_| VnCoreError::InvalidArg("invalid category order payload"))?;
            store.set_category_order(order)?;
            Ok(Vec::new())
        }
        6 => {
            store.trim_memory_caches();
            Ok(Vec::new())
        }
        7 => {
            let policy: ClipboardPolicy = postcard::from_bytes(&cmd.payload)
                .map_err(|_| VnCoreError::InvalidArg("invalid policy payload"))?;
            store.set_policy(policy);
            Ok(Vec::new())
        }
        _ => Err(VnCoreError::InvalidArg("unknown clipboard update op")),
    }
}

fn apply_abi_label_update(
    store: &mut ClipboardStore,
    id: EntryId,
    flag: bool,
    payload: &[u8],
) -> Result<Vec<u8>, VnCoreError> {
    let cmd: AbiLabelUpdate = postcard::from_bytes(payload)
        .map_err(|_| VnCoreError::InvalidArg("invalid label payload"))?;
    match cmd.op {
        0 => postcard::to_allocvec(&store.create_label(&cmd.name)?)
            .map_err(|e| VnCoreError::Failure(e.to_string())),
        1 => postcard::to_allocvec(&store.rename_label(&cmd.label_id, &cmd.name)?)
            .map_err(|e| VnCoreError::Failure(e.to_string())),
        2 => postcard::to_allocvec(&store.delete_label(&cmd.label_id)?)
            .map_err(|e| VnCoreError::Failure(e.to_string())),
        3 => postcard::to_allocvec(&store.assign_label(id, &cmd.label_id, flag)?)
            .map_err(|e| VnCoreError::Failure(e.to_string())),
        _ => Err(VnCoreError::InvalidArg("unknown label op")),
    }
}

fn resolve_drop_text_and_paths(
    req: &DropResolveInput<'_>,
    max_items: usize,
) -> Result<ClipboardCapture, VnCoreError> {
    if req.file_paths.len() > max_items {
        return Err(VnCoreError::LimitExceeded(
            "drop exceeds maximum import items",
        ));
    }
    if req.file_paths.iter().any(|p| !is_local_import_path(p)) {
        return Err(VnCoreError::InvalidArg("only local paths can be dropped"));
    }
    let mut text = req.text.map_or_else(String::new, str::to_owned);
    if text.trim().is_empty()
        && let Some(html) = req.html
    {
        let stripped = decode_html_entities(&strip_html_fragment_tags(html));
        let trimmed = stripped.trim();
        if !trimmed.is_empty() {
            trimmed.clone_into(&mut text);
        } else if let Some((off, len)) = extract_source_url(html) {
            html[off..off + len].clone_into(&mut text);
        }
    }
    if text.trim().is_empty()
        && let Some(uris) = req.uri_list
        && let Some(first) = uris
            .lines()
            .find(|line| !line.trim_start().starts_with('#') && !line.trim().is_empty())
    {
        first.trim().clone_into(&mut text);
    }
    Ok(ClipboardCapture {
        text,
        html: req.html.map_or_else(String::new, str::to_owned),
        file_paths: req.file_paths.clone(),
        ..ClipboardCapture::default()
    })
}

fn encode_or_validate_drop_image(req: &DropResolveInput<'_>) -> Result<Vec<u8>, VnCoreError> {
    let max_bytes = usize::try_from(DEFAULT_MAX_DROP_IMAGE_BYTES).unwrap_or(20 * 1024 * 1024);
    if req.raw_image_bytes.len() > max_bytes {
        return Err(VnCoreError::LimitExceeded("drop image exceeds 20 MiB"));
    }
    if req.raw_width > 0 && req.raw_height > 0 {
        let w = u32::try_from(req.raw_width).map_err(|_| VnCoreError::InvalidArg("width"))?;
        let h = u32::try_from(req.raw_height).map_err(|_| VnCoreError::InvalidArg("height"))?;
        let stride = usize::try_from(req.raw_stride.max(0))
            .map_err(|_| VnCoreError::InvalidArg("stride"))?;
        return encode_bgra32_to_png(
            req.raw_image_bytes,
            BgraImageDims {
                width: w,
                height: h,
                stride,
            },
            max_bytes,
        );
    }
    reencode_to_png(req.raw_image_bytes, MAX_DROP_PIXELS, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_export_lease_dir_canonicalizes_ancestors_across_missing_dirs() {
        let Ok(uid) = EntryId::new_random() else {
            return;
        };
        let uuid_hex = uid.to_n_string();
        let root = std::env::temp_dir().join(format!("vnotch_norm_export_{uuid_hex}"));
        let _ = fs::remove_dir_all(&root);
        assert!(fs::create_dir_all(&root).is_ok());
        let canon_exports = normalize_export_path(&root).join("exports");

        let alt_root = PathBuf::from(root.to_string_lossy().to_ascii_lowercase());
        let missing_personal = alt_root
            .join("exports")
            .join("personal")
            .join(&uuid_hex)
            .join("missing.txt");
        let resolved = resolve_export_lease_dir(&canon_exports, &missing_personal);
        assert_eq!(
            resolved,
            Some(canon_exports.join("personal").join(&uuid_hex))
        );

        let traversal = root
            .join("exports")
            .join("personal")
            .join(&uuid_hex)
            .join("..")
            .join("missing.txt");
        assert_eq!(resolve_export_lease_dir(&canon_exports, &traversal), None);
        let _ = fs::remove_dir_all(&root);
    }

    fn capture_thumbnail_fixture(host: &ClipboardStoreHost) -> EntryId {
        let png = encode_bgra32_to_png(
            &vec![180u8; 64 * 64 * 4],
            BgraImageDims {
                width: 64,
                height: 64,
                stride: 64 * 4,
            },
            1024 * 1024,
        )
        .unwrap();
        let img = host
            .capture(
                ClipboardCapture {
                    image_png: Some(png),
                    ..ClipboardCapture::default()
                },
                true,
            )
            .unwrap()
            .entry
            .unwrap();
        img.id
    }

    #[test]
    fn scaled_thumb_frame_cache_and_batch_update_abi_roundtrip() {
        let uid = EntryId::new_random().unwrap();
        let root = std::env::temp_dir().join(format!("vnotch_m08_thumb_{}", uid.to_n_string()));
        let _ = fs::remove_dir_all(&root);
        let host =
            ClipboardStoreHost::open(root.clone(), ClipboardPolicy::default(), false, 0).unwrap();
        let image_id = capture_thumbnail_fixture(&host);
        let frame1 = host.read_content_abi(image_id, 6, (48, 48)).unwrap();
        let frame2 = host.read_content_abi(image_id, 6, (48, 48)).unwrap();
        assert_eq!(frame1, frame2);
        let batch = postcard::to_allocvec(&BatchEntryUpdate {
            ids: vec![image_id],
            pinned: Some(true),
            ..BatchEntryUpdate::default()
        })
        .unwrap();
        let out = host
            .update_abi(AbiUpdateRequest {
                op: 10,
                id: EntryId::default(),
                flag: false,
                payload: batch,
            })
            .unwrap();
        assert_eq!(u32::from_le_bytes(out.try_into().unwrap()), 1);
        let _ = host
            .update_abi(AbiUpdateRequest {
                op: 6,
                id: EntryId::default(),
                flag: false,
                payload: Vec::new(),
            })
            .unwrap();
        host.delete_batch(0, vec![image_id]).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn batch_entry_update_postcard_decodes_trailing_demote_personal_bool() {
        // Matches M08Postcard.EncodeBatchEntryUpdate([], null, null, null, null, demotePersonal: true).
        let wire = [0u8, 0, 0, 0, 0, 1];
        let decoded: BatchEntryUpdate = postcard::from_bytes(&wire).unwrap();
        assert!(matches!(decoded.ids.as_slice(), []));
        assert!(decoded.demote_personal);

        let batch = postcard::to_allocvec(&BatchEntryUpdate {
            demote_personal: true,
            ..BatchEntryUpdate::default()
        })
        .unwrap();
        assert_eq!(batch, wire);
    }
}
