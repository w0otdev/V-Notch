//! Native Win32 background temporary-artifact sweeper and ref-counted path lease table (`AppFileCleanupService`).

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::setup::cleanup::{
    CleanupCandidateMetrics, CleanupPolicySpec, CleanupSweepRequest, is_path_relation_protected,
    should_delete_candidate,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, GetFullPathNameW,
};

use super::setup_fs::delete_entry_by_handle;

static ACTIVE_LEASES: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

/// Protects a live native operation's files until completion or unwinding.
pub struct CleanupLease(String);

impl CleanupLease {
    /// Acquires protection before an operation creates its temporary files.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the path cannot be normalized and protected.
    pub fn acquire(path: &Path) -> Result<Self, VnCoreError> {
        let path = path.to_string_lossy().into_owned();
        if !manage_cleanup_lease(0, &path) {
            return Err(VnCoreError::Failure(
                "cleanup lease path could not be normalized".to_owned(),
            ));
        }
        Ok(Self(path))
    }
}

impl Drop for CleanupLease {
    fn drop(&mut self) {
        let _ = manage_cleanup_lease(1, &self.0);
    }
}

/// Resolves `raw` via Win32 `GetFullPathNameW` and trims trailing directory separators (except drive roots).
#[must_use]
pub fn normalize_win32_full_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    let wide: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated; probing buffer size with `0` capacity.
    let needed = unsafe { GetFullPathNameW(wide.as_ptr(), 0, ptr::null_mut(), ptr::null_mut()) };
    if needed == 0 {
        return None;
    }
    let mut buf = vec![0u16; (needed as usize).saturating_add(1)];
    // SAFETY: `buf` has capacity `needed + 1` UTF-16 code units.
    let written = unsafe {
        GetFullPathNameW(
            wide.as_ptr(),
            u32::try_from(buf.len()).unwrap_or(u32::MAX),
            buf.as_mut_ptr(),
            ptr::null_mut(),
        )
    };
    if written == 0 || (written as usize) >= buf.len() {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..written as usize]);
    Some(trim_non_root_sep(&full))
}

fn trim_non_root_sep(full: &str) -> String {
    let bytes = full.as_bytes();
    if bytes.len() <= 3 && bytes.get(1) == Some(&b':') {
        return full.to_owned();
    }
    full.trim_end_matches(['\\', '/']).to_owned()
}

fn is_drive_root_or_unc(norm: &str) -> bool {
    if norm.starts_with("\\\\") || norm.starts_with("//") {
        return true;
    }
    let b = norm.as_bytes();
    (b.len() == 2 && b[1] == b':')
        || (b.len() == 3 && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
}

/// Manages active path protection leases (`0 = Acquire`, `1 = Release`, `2 = IsProtected`).
#[must_use]
pub fn manage_cleanup_lease(op: u32, raw_path: &str) -> bool {
    let Some(norm) = normalize_win32_full_path(raw_path) else {
        return false;
    };
    match op {
        0 => {
            acquire_lease(&norm);
            true
        }
        1 => {
            release_lease(&norm);
            false
        }
        2 => is_norm_protected(&norm),
        _ => false,
    }
}

fn acquire_lease(norm: &str) {
    let mut guard = ACTIVE_LEASES.lock();
    if let Some((_, count)) = guard.iter_mut().find(|(p, _)| p.eq_ignore_ascii_case(norm)) {
        *count = count.saturating_add(1);
    } else {
        guard.push((norm.to_owned(), 1));
    }
}

fn release_lease(norm: &str) {
    let mut guard = ACTIVE_LEASES.lock();
    if let Some(idx) = guard.iter().position(|(p, _)| p.eq_ignore_ascii_case(norm)) {
        if guard[idx].1 <= 1 {
            guard.swap_remove(idx);
        } else {
            guard[idx].1 -= 1;
        }
    }
}

fn is_norm_protected(norm: &str) -> bool {
    let guard = ACTIVE_LEASES.lock();
    guard
        .iter()
        .any(|(active, _)| is_path_relation_protected(norm, active))
}

/// Validates that `path` lies inside non-UNC non-drive-root `root` with zero reparse points on any ancestor.
#[must_use]
pub fn is_safe_cleanup_path(raw_root: &str, raw_path: &str) -> bool {
    let (Some(root), Some(path)) = (
        normalize_win32_full_path(raw_root),
        normalize_win32_full_path(raw_path),
    ) else {
        return false;
    };
    is_safe_norm_path(&root, &path)
}

fn is_safe_norm_path(root: &str, path: &str) -> bool {
    if is_drive_root_or_unc(root) || !is_within_norm_root(root, path) {
        return false;
    }
    let mut cur = Some(Path::new(path));
    while let Some(p) = cur {
        let Ok(meta) = fs::symlink_metadata(p) else {
            return false;
        };
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return false;
        }
        cur = p.parent().filter(|parent| !parent.as_os_str().is_empty());
    }
    true
}

fn is_within_norm_root(root: &str, path: &str) -> bool {
    if path.eq_ignore_ascii_case(root) {
        return true;
    }
    path.len() > root.len() + 1
        && path
            .get(..root.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(root))
        && matches!(path.as_bytes()[root.len()], b'\\' | b'/')
}

struct ScanBudget {
    limit: usize,
    deadline: Instant,
    visited: usize,
}

impl ScanBudget {
    fn new(limit: usize, duration_ms: u64) -> Self {
        Self {
            limit,
            deadline: Instant::now() + Duration::from_millis(duration_ms.max(1)),
            visited: 0,
        }
    }

    fn available(&self) -> bool {
        self.visited < self.limit && Instant::now() < self.deadline
    }

    fn visit(&mut self) -> bool {
        if !self.available() {
            return false;
        }
        self.visited += 1;
        self.visited <= self.limit
    }
}

#[derive(Clone)]
struct FileStamp {
    norm: String,
    bytes: i64,
    creation_ft: i64,
    write_ft: i64,
}

struct CandidateSnapshot {
    norm_path: String,
    files: Vec<FileStamp>,
    dirs: Vec<String>,
    last_activity_ft: i64,
    bytes: i64,
    order: usize,
}

/// Executes a bounded policy sweep, returning `(files_deleted, bytes_deleted)`.
#[must_use]
pub fn execute_cleanup_sweep(req: &CleanupSweepRequest) -> (i32, i64) {
    let mut budget = ScanBudget::new(req.entry_limit, req.time_limit_ms);
    let mut deleted = 0i32;
    let mut reclaimed = 0i64;
    for policy in &req.policies {
        if !budget.available() {
            break;
        }
        let (d, r) = sweep_single_policy(policy, req.now_file_time, &mut budget);
        deleted = deleted.saturating_add(d);
        reclaimed = reclaimed.saturating_add(r);
    }
    (deleted, reclaimed)
}

fn sweep_single_policy(
    policy: &CleanupPolicySpec,
    now_ft: i64,
    budget: &mut ScanBudget,
) -> (i32, i64) {
    let Some(root) = normalize_win32_full_path(&policy.root) else {
        return (0, 0);
    };
    if !is_safe_norm_path(&root, &root) || !Path::new(&root).is_dir() {
        return (0, 0);
    }
    let (mut candidates, mut total_bytes) = collect_policy_candidates(&root, policy, budget);
    candidates.sort_by(|a, b| {
        a.last_activity_ft
            .cmp(&b.last_activity_ft)
            .then_with(|| a.order.cmp(&b.order))
    });
    let mut deleted = 0i32;
    let mut reclaimed = 0i64;
    for cand in &candidates {
        if !budget.available() {
            break;
        }
        if !should_evict_candidate(&root, policy, cand, (now_ft, total_bytes)) {
            continue;
        }
        let (d, r) = delete_candidate_entries(&root, cand, budget);
        deleted = deleted.saturating_add(d);
        reclaimed = reclaimed.saturating_add(r);
        total_bytes = total_bytes.saturating_sub(r);
    }
    (deleted, reclaimed)
}

fn should_evict_candidate(
    root: &str,
    policy: &CleanupPolicySpec,
    cand: &CandidateSnapshot,
    now_and_total: (i64, i64),
) -> bool {
    let metrics = CleanupCandidateMetrics {
        age_ticks: now_and_total.0.saturating_sub(cand.last_activity_ft),
        min_age_ticks: policy.min_age_ticks,
        retention_ticks: policy.retention_ticks,
        total_bytes: now_and_total.1,
        max_bytes: policy.max_bytes,
    };
    should_delete_candidate(metrics)
        && !is_norm_protected(&cand.norm_path)
        && is_candidate_unchanged(root, cand)
}

fn collect_policy_candidates(
    root: &str,
    policy: &CleanupPolicySpec,
    budget: &mut ScanBudget,
) -> (Vec<CandidateSnapshot>, i64) {
    let Ok(entries) = fs::read_dir(root) else {
        return (Vec::new(), 0);
    };
    let mut candidates = Vec::new();
    let mut total = 0i64;
    let mut order = 0usize;
    for entry in entries.flatten() {
        if !budget.visit() {
            break;
        }
        if let Some(snap) = inspect_top_entry(root, policy, (&entry.path(), order), budget) {
            total = total.saturating_add(snap.bytes);
            candidates.push(snap);
            order += 1;
        }
    }
    (candidates, total)
}

fn inspect_top_entry(
    root: &str,
    policy: &CleanupPolicySpec,
    entry_and_order: (&Path, usize),
    budget: &mut ScanBudget,
) -> Option<CandidateSnapshot> {
    let (entry_path, order) = entry_and_order;
    let name = entry_path.file_name()?.to_str()?;
    if !policy.matches_name(name) {
        return None;
    }
    let norm = normalize_win32_full_path(entry_path.to_str()?)?;
    if is_norm_protected(&norm) || !is_safe_norm_path(root, &norm) {
        return None;
    }
    let meta = fs::symlink_metadata(&norm).ok()?;
    let is_dir = (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0;
    if is_dir != policy.directories {
        return None;
    }
    read_candidate_snapshot(root, &norm, order, budget)
}

fn read_candidate_snapshot(
    root: &str,
    start_norm: &str,
    order: usize,
    budget: &mut ScanBudget,
) -> Option<CandidateSnapshot> {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut pending = vec![PathBuf::from(start_norm)];
    let mut last_activity = i64::MIN;
    let mut bytes = 0i64;
    while let Some(cur) = pending.pop() {
        let cur_norm = normalize_win32_full_path(cur.to_str()?)?;
        if !budget.visit() || !is_safe_norm_path(root, &cur_norm) {
            return None;
        }
        let meta = fs::symlink_metadata(&cur_norm).ok()?;
        last_activity = last_activity.max(meta_activity_ft(&meta));
        if (meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY) != 0 {
            dirs.push(cur_norm.clone());
            push_dir_children(&cur_norm, &mut pending, budget)?;
        } else {
            let len = i64::try_from(meta.file_size()).ok()?;
            bytes = bytes.checked_add(len)?;
            files.push(build_file_stamp(cur_norm, len, &meta));
        }
    }
    Some(CandidateSnapshot {
        norm_path: start_norm.to_owned(),
        files,
        dirs,
        last_activity_ft: last_activity,
        bytes,
        order,
    })
}

fn push_dir_children(
    dir_norm: &str,
    pending: &mut Vec<PathBuf>,
    budget: &mut ScanBudget,
) -> Option<()> {
    let entries = fs::read_dir(dir_norm).ok()?;
    for child in entries {
        let child_entry = child.ok()?;
        if !budget.visit() {
            return None;
        }
        pending.push(child_entry.path());
    }
    Some(())
}

fn meta_activity_ft(meta: &fs::Metadata) -> i64 {
    let c = i64::try_from(meta.creation_time()).unwrap_or(i64::MAX);
    let w = i64::try_from(meta.last_write_time()).unwrap_or(i64::MAX);
    c.max(w)
}

fn build_file_stamp(norm: String, bytes: i64, meta: &fs::Metadata) -> FileStamp {
    FileStamp {
        norm,
        bytes,
        creation_ft: i64::try_from(meta.creation_time()).unwrap_or(i64::MAX),
        write_ft: i64::try_from(meta.last_write_time()).unwrap_or(i64::MAX),
    }
}

fn is_file_unchanged(root: &str, prev: &FileStamp) -> bool {
    if !is_safe_norm_path(root, &prev.norm) {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(&prev.norm) else {
        return false;
    };
    i64::try_from(meta.file_size()).ok() == Some(prev.bytes)
        && i64::try_from(meta.creation_time()).unwrap_or(i64::MAX) == prev.creation_ft
        && i64::try_from(meta.last_write_time()).unwrap_or(i64::MAX) == prev.write_ft
}

fn is_candidate_unchanged(root: &str, cand: &CandidateSnapshot) -> bool {
    cand.files.iter().all(|f| is_file_unchanged(root, f))
        && cand.dirs.iter().all(|d| is_safe_norm_path(root, d))
}

fn delete_candidate_entries(
    root: &str,
    cand: &CandidateSnapshot,
    budget: &ScanBudget,
) -> (i32, i64) {
    let mut deleted = 0i32;
    let mut reclaimed = 0i64;
    for file in &cand.files {
        if !budget.available()
            || is_norm_protected(&cand.norm_path)
            || !is_file_unchanged(root, file)
        {
            break;
        }
        if matches!(
            delete_entry_by_handle(Path::new(&file.norm), false),
            Ok(true)
        ) {
            deleted = deleted.saturating_add(1);
            reclaimed = reclaimed.saturating_add(file.bytes);
        }
    }
    for dir in cand.dirs.iter().rev() {
        if !budget.available() || is_norm_protected(&cand.norm_path) {
            break;
        }
        if is_safe_norm_path(root, dir) {
            let _ = delete_entry_by_handle(Path::new(dir), true);
        }
    }
    (deleted, reclaimed)
}
