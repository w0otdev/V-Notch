//! Bounded `DirectoryCache` Win32 probe (`FindFirstChangeNotificationW`) and round-robin `LocalDirectoryWalk`.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use vnotch_core::spotlight::{
    CachedDirectoryEntry, DirChangeProbe, DirectoryCache, LOCAL_WALK_ENTRIES_PER_TURN,
    LOCAL_WALK_MAX_RESULTS, MAX_SINGLE_DIR_BYTES, RankerInput, ScanDirContext, SpotlightSearchItem,
    classify_local_entry_kind, estimate_entries_bytes, get_file_name, is_explicit_path,
    is_under_any_hidden_root, scan_cached_entries, score_search_item, should_include, trim_quotes,
};
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FIND_FIRST_EX_LARGE_FETCH, FindClose,
    FindCloseChangeNotification, FindExInfoBasic, FindExSearchNameMatch,
    FindFirstChangeNotificationW, FindFirstFileExW, FindNextChangeNotification, FindNextFileW,
    GetDriveTypeW, GetFileAttributesW, GetFullPathNameW, GetLogicalDriveStringsW,
    GetVolumePathNameW, WIN32_FIND_DATAW,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

use crate::sys::m03::to_wide_null;

const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const MAX_LOCAL_WALK_DEPTH: usize = 32;
const MAX_LOCAL_BUDGET_MS: u64 = 5000;

/// Per-directory Win32 change-notification state owned by [`Win32DirChangeProbe`].
#[derive(Default)]
pub struct Win32DirWatchState {
    handle: isize,
    last_checked: Option<Instant>,
}

impl Drop for Win32DirWatchState {
    fn drop(&mut self) {
        if self.handle != 0 && self.handle != INVALID_HANDLE_VALUE as isize {
            // SAFETY: `self.handle` came from `FindFirstChangeNotificationW`.
            unsafe {
                let _ = FindCloseChangeNotification(self.handle as HANDLE);
            }
        }
    }
}

/// Win32 [`DirChangeProbe`] backed by `FindFirstChangeNotificationW` + `3000 ms` reconciliation.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32DirChangeProbe;

impl DirChangeProbe for Win32DirChangeProbe {
    type State = Win32DirWatchState;

    fn has_changed(&self, state: &mut Self::State, path: &str, reconcile_ms: u64) -> bool {
        let now = Instant::now();
        let interval = Duration::from_millis(reconcile_ms.max(1));
        if state.handle == 0 || state.handle == INVALID_HANDLE_VALUE as isize {
            if state
                .last_checked
                .is_some_and(|prev| now.saturating_duration_since(prev) < interval)
            {
                return false;
            }
            state.last_checked = Some(now);
            state.handle = open_change_handle(path);
            return state.handle != 0;
        }
        if state
            .last_checked
            .is_some_and(|prev| now.saturating_duration_since(prev) < interval)
        {
            return false;
        }
        state.last_checked = Some(now);
        poll_change_handle(state)
    }
}

fn open_change_handle(path: &str) -> isize {
    let Ok(wide) = to_wide_null(path) else {
        return 0;
    };
    let mask = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_LAST_WRITE;
    // SAFETY: `wide` is NUL-terminated UTF-16 directory path.
    let raw = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 0, mask) };
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        0
    } else {
        raw as isize
    }
}

fn poll_change_handle(state: &mut Win32DirWatchState) -> bool {
    let handle = state.handle as HANDLE;
    // SAFETY: `handle` is an active change-notification handle owned by `state`.
    let signaled = unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0;
    if signaled {
        // SAFETY: Re-arms the change notification; closes on failure so next probe re-opens.
        let ok = unsafe { FindNextChangeNotification(handle) };
        if ok == 0 {
            // SAFETY: `handle` is an active change-notification handle owned by `state`.
            unsafe {
                let _ = FindCloseChangeNotification(handle);
            }
            state.handle = 0;
        }
        return true;
    }
    false
}

pub(super) type WalkCache = Mutex<DirectoryCache<Win32DirChangeProbe>>;

pub(super) fn shared_dir_cache() -> Arc<WalkCache> {
    static SHARED: Mutex<Weak<WalkCache>> = Mutex::new(Weak::new());
    let mut shared = SHARED.lock();
    if let Some(cache) = shared.upgrade() {
        return cache;
    }
    let cache = Arc::new(Mutex::new(DirectoryCache::new(Win32DirChangeProbe)));
    *shared = Arc::downgrade(&cache);
    cache
}

/// Parameters controlling a bounded round-robin local directory walk.
#[derive(Debug, Clone)]
pub struct LocalWalkRequest {
    /// Raw search query.
    pub query: String,
    /// Explicit root directories (`empty` = ready fixed/removable drives).
    pub roots: Vec<String>,
    /// Excluded OS/user directories.
    pub hidden_roots: Vec<String>,
    /// Maximum ranked results returned (clamped to `1..=200`).
    pub limit: usize,
    /// Wall-clock time budget in milliseconds (clamped to `0..=5000`).
    pub budget_ms: u64,
}

/// Output snapshot produced by [`LocalFileSearchSession::run`].
#[derive(Debug, Clone)]
pub struct LocalWalkOutcome {
    /// Ranked matches up to `limit`.
    pub items: Vec<SpotlightSearchItem>,
    /// `true` if aborted early by budget, cancellation, or result capacity.
    pub partial: bool,
}

/// Cancellable stateful local file search session (shared by ABI 2.2 engine and ABI 2.1 shims).
pub struct LocalFileSearchSession {
    cancelled: AtomicBool,
    cache: Arc<WalkCache>,
}

impl Default for LocalFileSearchSession {
    fn default() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            cache: shared_dir_cache(),
        }
    }
}

impl LocalFileSearchSession {
    /// Creates an idle [`LocalFileSearchSession`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks any in-flight search as cancelled.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Runs a synchronous round-robin directory walk.
    #[must_use]
    pub fn run(&self, req: &LocalWalkRequest) -> LocalWalkOutcome {
        if self.cancelled.load(Ordering::Acquire) {
            return LocalWalkOutcome {
                items: Vec::new(),
                partial: false,
            };
        }
        execute_cached_walk(req, &self.cancelled, &self.cache)
    }
}

/// Runs a bounded round-robin walk sharing directory watches with active searches.
#[must_use]
pub fn execute_local_walk(req: &LocalWalkRequest, cancelled: &AtomicBool) -> LocalWalkOutcome {
    execute_cached_walk(req, cancelled, &shared_dir_cache())
}

pub(super) fn execute_cached_walk(
    req: &LocalWalkRequest,
    cancelled: &AtomicBool,
    cache: &WalkCache,
) -> LocalWalkOutcome {
    let trimmed = trim_quotes(&req.query).replace('/', "\\");
    if trimmed.len() < 2 || trimmed.len() > 256 || trimmed.starts_with("\\\\") {
        return empty_walk();
    }
    if cancelled.load(Ordering::Acquire) {
        return LocalWalkOutcome {
            items: Vec::new(),
            partial: true,
        };
    }
    let cap = req.limit.clamp(1, LOCAL_WALK_MAX_RESULTS);
    let explicit = is_explicit_path(&trimmed);
    let roots = match resolve_walk_roots(&trimmed, explicit, &req.roots, &req.hidden_roots) {
        RootDecision::SingleFile(item) => {
            return LocalWalkOutcome {
                items: item.into_iter().collect(),
                partial: false,
            };
        }
        RootDecision::Roots(r) => r,
    };
    let mut queues: Vec<VecDeque<(String, usize)>> = roots
        .into_iter()
        .map(|r| VecDeque::from([(r, 0usize)]))
        .collect();
    run_round_robin(
        &mut queues,
        &WalkTurnCtx {
            req,
            cache,
            query: &trimmed,
            cap,
            cancelled,
        },
    )
}

struct WalkTurnCtx<'a> {
    req: &'a LocalWalkRequest,
    cache: &'a WalkCache,
    query: &'a str,
    cap: usize,
    cancelled: &'a AtomicBool,
}

enum RootDecision {
    SingleFile(Option<SpotlightSearchItem>),
    Roots(Vec<String>),
}

fn empty_walk() -> LocalWalkOutcome {
    LocalWalkOutcome {
        items: Vec::new(),
        partial: false,
    }
}

fn resolve_walk_roots(
    query: &str,
    explicit: bool,
    configured_roots: &[String],
    hidden_roots: &[String],
) -> RootDecision {
    if explicit {
        return resolve_explicit_root(query, hidden_roots);
    }
    let raw = if configured_roots.is_empty() {
        enumerate_local_drives()
    } else {
        configured_roots.to_vec()
    };
    let filtered = raw
        .into_iter()
        .filter(|r| {
            is_ready_local_root(r)
                && should_include(
                    r,
                    query,
                    vnotch_core::spotlight::VisibilityFlags {
                        is_folder: true,
                        is_under_hidden_root: is_under_any_hidden_root(r, hidden_roots),
                    },
                )
        })
        .collect();
    RootDecision::Roots(filtered)
}

fn resolve_explicit_root(query: &str, hidden_roots: &[String]) -> RootDecision {
    let Some(full) = full_path_utf8(query) else {
        return RootDecision::Roots(Vec::new());
    };
    let attrs = file_attributes(&full);
    if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0 {
        return RootDecision::SingleFile(build_single_file_item(&full, hidden_roots));
    }
    let root = if attrs != INVALID_FILE_ATTRIBUTES {
        full
    } else if let Some(idx) = full.rfind('\\') {
        full[..=idx].to_owned()
    } else {
        return RootDecision::Roots(Vec::new());
    };
    if is_ready_local_root(&root) {
        RootDecision::Roots(vec![root])
    } else {
        RootDecision::Roots(Vec::new())
    }
}

fn build_single_file_item(full: &str, hidden_roots: &[String]) -> Option<SpotlightSearchItem> {
    let visible = should_include(
        full,
        full,
        vnotch_core::spotlight::VisibilityFlags {
            is_folder: false,
            is_under_hidden_root: is_under_any_hidden_root(full, hidden_roots),
        },
    );
    if !visible {
        return None;
    }
    let name = get_file_name(full);
    let kind = classify_local_entry_kind(false, name);
    let score = score_search_item(
        RankerInput {
            display_title: name,
            raw_title: name,
            subtitle: full,
            display_subtitle: full,
            target: full,
            kind,
        },
        full,
    );
    if score <= 0.0 {
        return None;
    }
    let mut item =
        SpotlightSearchItem::new(format!("file:{full}"), kind, name, full).with_subtitle(full);
    item.score = score;
    Some(item)
}

fn run_round_robin(
    queues: &mut [VecDeque<(String, usize)>],
    ctx: &WalkTurnCtx<'_>,
) -> LocalWalkOutcome {
    let deadline =
        Instant::now() + Duration::from_millis(ctx.req.budget_ms.min(MAX_LOCAL_BUDGET_MS));
    let mut items = Vec::with_capacity(ctx.cap.min(64));
    let mut partial = false;

    loop {
        let mut any_work = false;
        for q in queues.iter_mut() {
            if q.is_empty() {
                continue;
            }
            any_work = true;
            if ctx.cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
                partial = true;
                break;
            }
            if !step_volume_queue(q, ctx, deadline, &mut items) {
                partial = true;
                break;
            }
            if items.len() >= ctx.cap {
                partial = queues.iter().any(|x| !x.is_empty());
                break;
            }
        }
        if partial || !any_work || items.len() >= ctx.cap {
            break;
        }
    }
    dedup_and_sort_items(&mut items, ctx.cap);
    LocalWalkOutcome { items, partial }
}

#[expect(
    clippy::too_many_lines,
    reason = "Check deadlines alongside volume queue mutations"
)]
fn step_volume_queue(
    queue: &mut VecDeque<(String, usize)>,
    ctx: &WalkTurnCtx<'_>,
    deadline: Instant,
    items: &mut Vec<SpotlightSearchItem>,
) -> bool {
    let mut processed = 0usize;
    while processed < LOCAL_WALK_ENTRIES_PER_TURN {
        let Some((dir, depth)) = queue.pop_front() else {
            break;
        };
        let mut scan = |entries: &[CachedDirectoryEntry]| {
            processed += entries.len().max(1);
            let mut subdirs = Vec::new();
            if !scan_cached_entries(
                ScanDirContext {
                    directory: &dir,
                    entries,
                    query: ctx.query,
                    hidden_roots: &ctx.req.hidden_roots,
                    cancelled: Some(ctx.cancelled),
                    deadline: Some(deadline),
                },
                &mut subdirs,
                items,
            ) {
                return false;
            }
            if depth < MAX_LOCAL_WALK_DEPTH {
                if queue.len() + subdirs.len() > 8192 {
                    return false;
                }
                queue.extend(subdirs.into_iter().map(|sub| (sub, depth + 1)));
            }
            // Keep ranking the entire directory, even if a later batch has the best hit.
            if items.len() > ctx.cap + LOCAL_WALK_ENTRIES_PER_TURN {
                dedup_and_sort_items(items, ctx.cap);
            }
            true
        };
        let ticket = ctx.cache.lock().read(&dir);
        if let Some(entries) = &ticket.entries {
            if !entries.chunks(LOCAL_WALK_ENTRIES_PER_TURN).all(&mut scan) {
                return false;
            }
            if entries.is_empty() {
                processed += 1;
            }
            if items.len() >= ctx.cap {
                break;
            }
            continue;
        }
        let mut cached = Some(Vec::new());
        let mut bytes = 0;
        let Some(complete) = enumerate_directory(&dir, ctx.cancelled, deadline, |batch| {
            if !scan(&batch) {
                return false;
            }
            bytes += estimate_entries_bytes(&batch);
            if bytes > MAX_SINGLE_DIR_BYTES {
                cached = None;
            } else if let Some(entries) = &mut cached {
                entries.extend(batch);
            }
            true
        }) else {
            processed += 1;
            continue;
        };
        if !complete {
            return false;
        }
        if let Some(entries) = cached {
            if entries.is_empty() {
                processed += 1;
            }
            ctx.cache.lock().publish_arc(&ticket, Arc::new(entries));
        }
        if items.len() >= ctx.cap {
            break;
        }
    }
    true
}

struct FindGuard(HANDLE);

impl Drop for FindGuard {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: Owned handle from `FindFirstFileExW`.
            unsafe {
                let _ = FindClose(self.0);
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "Keep the search handle and callback in one enumeration"
)]
fn enumerate_directory(
    dir: &str,
    cancelled: &AtomicBool,
    deadline: Instant,
    mut scan: impl FnMut(Vec<CachedDirectoryEntry>) -> bool,
) -> Option<bool> {
    let stopped = || cancelled.load(Ordering::Acquire) || Instant::now() >= deadline;
    if stopped() {
        return Some(false);
    }
    let clean = dir.trim_end_matches(['\\', '/']);
    let Ok(pattern) = to_wide_null(&format!("{clean}\\*")) else {
        return None;
    };
    let mut fd = WIN32_FIND_DATAW::default();
    // SAFETY: `pattern` is NUL-terminated UTF-16; `fd` is stack-allocated.
    let raw = unsafe {
        FindFirstFileExW(
            pattern.as_ptr(),
            FindExInfoBasic,
            (&raw mut fd).cast::<c_void>(),
            FindExSearchNameMatch,
            null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return None;
    }
    let guard = FindGuard(raw);
    let mut entries = Vec::with_capacity(LOCAL_WALK_ENTRIES_PER_TURN);
    loop {
        if stopped() {
            return Some(false);
        }
        let len = fd
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(fd.cFileName.len());
        let name = String::from_utf16_lossy(&fd.cFileName[..len]);
        if !name.is_empty() && name != "." && name != ".." {
            entries.push(CachedDirectoryEntry::new(name, fd.dwFileAttributes));
        }
        if entries.len() == LOCAL_WALK_ENTRIES_PER_TURN {
            if !scan(entries) {
                return Some(false);
            }
            entries = Vec::with_capacity(LOCAL_WALK_ENTRIES_PER_TURN);
        }
        // SAFETY: `guard.0` is an active find handle; `fd` is writable.
        if unsafe { FindNextFileW(guard.0, &raw mut fd) } == 0 {
            // SAFETY: Read the calling thread’s error before any other Win32 call.
            let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
            return Some(
                (entries.is_empty() || scan(entries))
                    && error == windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES,
            );
        }
    }
}

fn cmp_target_icase(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (&ba, &bb) in a.as_bytes().iter().zip(b.as_bytes()) {
            let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        return a.len().cmp(&b.len());
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

fn dedup_and_sort_items(items: &mut Vec<SpotlightSearchItem>, cap: usize) {
    items.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| cmp_target_icase(&a.target, &b.target))
    });
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    items.retain(|item| {
        let key = if item
            .target
            .bytes()
            .any(|b| b.is_ascii_uppercase() || b >= 0x80)
        {
            item.target.to_lowercase()
        } else {
            item.target.clone()
        };
        seen.insert(key)
    });
    items.truncate(cap);
}

fn full_path_utf8(path: &str) -> Option<String> {
    let wide = to_wide_null(path).ok()?;
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated UTF-16; `buf` receives full path length.
    let len = unsafe { GetFullPathNameW(wide.as_ptr(), 1024, buf.as_mut_ptr(), null_mut()) };
    if len == 0 {
        return None;
    }
    if len >= 1024 {
        buf.resize(len as usize + 1, 0);
        // SAFETY: `buf` resized to exact required capacity `len + 1`.
        let len2 =
            unsafe { GetFullPathNameW(wide.as_ptr(), len + 1, buf.as_mut_ptr(), null_mut()) };
        if len2 == 0 || len2 > len {
            return None;
        }
        return Some(String::from_utf16_lossy(&buf[..len2 as usize]));
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

fn file_attributes(path: &str) -> u32 {
    let Ok(wide) = to_wide_null(path) else {
        return INVALID_FILE_ATTRIBUTES;
    };
    // SAFETY: `wide` is NUL-terminated UTF-16.
    unsafe { GetFileAttributesW(wide.as_ptr()) }
}

fn enumerate_local_drives() -> Vec<String> {
    let mut buf = [0u16; 256];
    // SAFETY: `buf` has 256 UTF-16 slots for null-delimited drive roots.
    let len = unsafe { GetLogicalDriveStringsW(256, buf.as_mut_ptr()) } as usize;
    if len == 0 || len >= buf.len() {
        return Vec::new();
    }
    split_u16_roots(&buf[..len])
}

/// Splits NUL/semicolon/newline-delimited UTF-16 root strings into distinct UTF-8 paths.
#[must_use]
pub fn split_u16_roots(raw: &[u16]) -> Vec<String> {
    let mut roots = Vec::new();
    for part in raw.split(|&c| {
        c == 0 || c == u16::from(b';') || c == u16::from(b'\n') || c == u16::from(b'\r')
    }) {
        if !part.is_empty() {
            let s = String::from_utf16_lossy(part).trim().to_owned();
            if !s.is_empty() && !roots.iter().any(|r: &String| r.eq_ignore_ascii_case(&s)) {
                roots.push(s);
            }
        }
    }
    roots
}

fn is_ready_local_root(root: &str) -> bool {
    let Ok(wide) = to_wide_null(root) else {
        return false;
    };
    let mut vol = [0u16; 512];
    // SAFETY: `wide` is NUL-terminated UTF-16; `vol` receives volume mount root.
    if unsafe { GetVolumePathNameW(wide.as_ptr(), vol.as_mut_ptr(), 512) } == 0 {
        return false;
    }
    // SAFETY: `vol` is NUL-terminated volume path written by `GetVolumePathNameW`.
    let drive_type = unsafe { GetDriveTypeW(vol.as_ptr()) };
    if drive_type != DRIVE_FIXED && drive_type != DRIVE_REMOVABLE {
        return false;
    }
    let attrs = file_attributes(root);
    attrs != INVALID_FILE_ATTRIBUTES
        && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
        && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_sessions_share_directory_watches_until_the_walk_finishes() {
        let first = LocalFileSearchSession::new();
        let second = LocalFileSearchSession::new();
        let walk = Arc::clone(&second.cache);
        assert!(Arc::ptr_eq(&first.cache, &walk));
        drop((first, second));
        assert!(Arc::ptr_eq(&walk, &shared_dir_cache()));
    }

    #[test]
    fn cancelled_enumeration_never_yields_a_publishable_directory() {
        let stopped = AtomicBool::new(true);
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut called = false;
        let result = enumerate_directory(".", &stopped, deadline, |_| {
            called = true;
            false
        });
        assert_eq!(result, Some(false));
        assert!(!called);
    }
}
