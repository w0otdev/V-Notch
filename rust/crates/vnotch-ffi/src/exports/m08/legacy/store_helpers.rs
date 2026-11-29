//! Frozen ABI 2.1 shims for clipboard store helpers, passcode/blob/vault math, selection, and tray math.
#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures"
)]

use std::ptr;
use std::slice;

use vnotch_core::clipboard::archive::{ArchiveStepInput, validate_archive_extract_step};
use vnotch_core::clipboard::blob::{
    build_public_blob_nonce_aad, compute_public_blob_geometry, is_vault_stream_magic,
    validate_encrypted_attachment_length,
};
use vnotch_core::clipboard::classifier::{is_screenshot_file_name, is_screenshot_source_app};
use vnotch_core::clipboard::index::{
    CategoryMatchInput, PruneCandidate, SearchEvalInput, SearchMatchOutcome, SensitiveExpiryAction,
    SensitiveExpiryInput, evaluate_entry_search, evaluate_sensitive_expiry,
    matches_parsed_category, parse_category_filter, plan_prune, tokenize_query,
};
use vnotch_core::clipboard::model::{ClipboardEntry, ClipboardKind, ClipboardLabel, EntryId};
use vnotch_core::clipboard::presentation::compute_age_bucket;
use vnotch_core::clipboard::selection::{
    LassoRangeInput, SelectActionInput, clamp_include_range, compute_lasso_range,
    compute_scroll_speed, filter_ordered_indices, merge_optimistic_order, resolve_select_action,
};
use vnotch_core::clipboard::tray_ui::compute_reconcile_diff;
use vnotch_core::clipboard::vault::try_copy_passcode_digits_u16;

use super::{borrow_u16_slice, borrow_utf16_as_string, write_u16_out, write_val};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m08::fs_win32::equals_u16_icase;

/// Packed entry metadata matching `VnClipboardEntryCategoryMeta`.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct LegacyCategoryMeta {
    /// Non-zero when stored in personal vault.
    pub is_personal: u8,
    /// Non-zero when archived.
    pub is_archived: u8,
    /// Non-zero when pinned.
    pub is_pinned: u8,
    /// `ClipboardKind` byte discriminant.
    pub kind: u8,
}

/// Packed category counts matching `VnClipboardCategoryCountsOut`.
#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
pub struct LegacyCategoryCountsOut {
    /// Unarchived public entries count.
    pub all_count: i32,
    /// Archived public entries count.
    pub archive_count: i32,
    /// Pinned public entries count.
    pub pin_count: i32,
    /// Text entries count.
    pub text_count: i32,
    /// Code entries count.
    pub code_count: i32,
    /// Link entries count.
    pub links_count: i32,
    /// Image entries count.
    pub images_count: i32,
    /// Color entries count.
    pub colors_count: i32,
    /// File entries count.
    pub files_count: i32,
}

/// Packed prune candidate matching `VnClipboardPruneCandidate`.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct LegacyPruneCandidate {
    /// Caller index of the entry.
    pub entry_index: i32,
    /// Non-zero when personal.
    pub is_personal: u8,
    /// Non-zero when pinned.
    pub is_pinned: u8,
    /// Non-zero when archived.
    pub is_archived: u8,
    /// Copy timestamp in UTC ticks.
    pub copied_utc_ticks: i64,
    /// Payload size in bytes.
    pub byte_size: i64,
}

/// Packed UTF-16 pool slice matching `SearchSlice`.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct LegacySearchSlice {
    /// Start offset in UTF-16 code units.
    pub offset: i32,
    /// Slice length in UTF-16 code units.
    pub length: i32,
}

/// Packed search entry row matching `SearchEntry`.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct LegacySearchEntry {
    /// Title slice.
    pub title: LegacySearchSlice,
    /// Preview slice.
    pub preview: LegacySearchSlice,
    /// Source app slice.
    pub source: LegacySearchSlice,
    /// Cached full-text slice.
    pub full_text: LegacySearchSlice,
    /// Start index in groups array.
    pub group_start: i32,
    /// Number of groups.
    pub group_count: i32,
    /// `ClipboardKind` integer discriminant.
    pub kind: i32,
    /// Non-zero when personal.
    pub personal: u8,
    /// Non-zero when archived.
    pub archived: u8,
    /// Non-zero when pinned.
    pub pinned: u8,
    /// Non-zero when sensitive.
    pub sensitive: u8,
}

/// Packed label slice matching `SearchLabel`.
#[repr(C, packed(1))]
#[derive(Clone, Copy)]
pub struct LegacySearchLabel {
    /// Label ID slice.
    pub id: LegacySearchSlice,
    /// Label display name slice.
    pub name: LegacySearchSlice,
}

fn borrow_u8_slice<'a>(ptr: *const u8, len: i32) -> Result<&'a [u8], VnStatus> {
    if len < 0 || (len > 0 && ptr.is_null()) {
        return Err(VnStatus::InvalidArg);
    }
    if len == 0 {
        return Ok(&[]);
    }
    // SAFETY: Caller guarantees `ptr` is valid for `len` readable bytes.
    Ok(unsafe { slice::from_raw_parts(ptr, len.cast_unsigned() as usize) })
}

/// Evaluates whether a clipboard entry matches category filter (`vn_clipboard_store_matches_category_core`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_matches_category_core(
    is_personal: u8,
    is_archived: u8,
    is_pinned: u8,
    kind: i32,
    include_archived: u8,
    category: *const u16,
    category_len: i32,
    out_result: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_result, 0)?;
        let cat = borrow_utf16_as_string(category, category_len)?;
        let res = matches_parsed_category(CategoryMatchInput {
            is_personal: is_personal != 0,
            is_archived: is_archived != 0,
            is_pinned: is_pinned != 0,
            kind,
            include_archived: include_archived != 0,
            filter: parse_category_filter(&cat),
        });
        write_val(out_result, res)
    })
}

/// Checks if a filename looks like an OS screenshot file (`vn_clipboard_store_is_screenshot_file_name`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_is_screenshot_file_name(
    name: *const u16,
    name_len: i32,
    out_is_screenshot: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_is_screenshot, 0)?;
        let s = borrow_utf16_as_string(name, name_len)?;
        write_val(out_is_screenshot, u8::from(is_screenshot_file_name(&s)))
    })
}

/// Checks if a source app is a Windows screenshot utility (`vn_clipboard_store_is_screenshot_source_app`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_is_screenshot_source_app(
    source_app: *const u16,
    source_app_len: i32,
    out_is_screenshot_app: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_is_screenshot_app, 0)?;
        let s = borrow_utf16_as_string(source_app, source_app_len)?;
        write_val(
            out_is_screenshot_app,
            u8::from(is_screenshot_source_app(&s)),
        )
    })
}

/// Checks whether a Win32 HRESULT is a sharing/lock violation (`vn_clipboard_store_is_sharing_violation_hresult`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_is_sharing_violation_hresult(
    hresult: i32,
    out_is_sharing_violation: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let code = hresult & 0xFFFF;
        write_val(out_is_sharing_violation, u8::from(code == 32 || code == 33))
    })
}

/// Accumulates category pill counts (`vn_clipboard_store_accumulate_category_counts`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_accumulate_category_counts(
    entries: *const LegacyCategoryMeta,
    entry_count: i32,
    out_counts: *mut LegacyCategoryCountsOut,
) -> i32 {
    ffi_guard(|| {
        write_val(out_counts, LegacyCategoryCountsOut::default())?;
        if entry_count < 0 || (entry_count > 0 && entries.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        let mut counts = LegacyCategoryCountsOut::default();
        if entry_count > 0 {
            // SAFETY: Caller passed `entries` valid for `entry_count` items.
            let slice =
                unsafe { slice::from_raw_parts(entries, entry_count.cast_unsigned() as usize) };
            accumulate_meta_slice(slice, &mut counts);
        }
        write_val(out_counts, counts)
    })
}

fn accumulate_meta_slice(slice: &[LegacyCategoryMeta], counts: &mut LegacyCategoryCountsOut) {
    for e in slice {
        if e.is_personal != 0 {
            continue;
        }
        if e.is_archived != 0 {
            counts.archive_count += 1;
        } else {
            counts.all_count += 1;
        }
        if e.is_pinned != 0 {
            counts.pin_count += 1;
        }
        if e.is_archived == 0 {
            match e.kind {
                0 => counts.text_count += 1,
                1 => counts.code_count += 1,
                2 => counts.links_count += 1,
                3 => counts.images_count += 1,
                4 => counts.colors_count += 1,
                5 => counts.files_count += 1,
                _ => {}
            }
        }
    }
}

/// Case-insensitive ordinal UTF-16 string equality (`vn_clipboard_store_equals_icase`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_equals_icase(
    a: *const u16,
    a_len: i32,
    b: *const u16,
    b_len: i32,
    out_equals: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_equals, 0)?;
        let sa = borrow_u16_slice(a, a_len)?;
        let sb = borrow_u16_slice(b, b_len)?;
        write_val(out_equals, u8::from(equals_u16_icase(sa, sb)))
    })
}

/// Plans expired and over-quota eviction indices (`vn_clipboard_store_plan_prune`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_plan_prune(
    candidates: *const LegacyPruneCandidate,
    candidate_count: i32,
    cutoff_utc_ticks: i64,
    max_unpinned_entries: i32,
    max_unpinned_bytes: i64,
    out_ordered_indices: *mut i32,
    max_indices: i32,
    out_expired_count: *mut i32,
    out_evict_candidate_count: *mut i32,
    out_total_active_bytes: *mut i64,
) -> i32 {
    ffi_guard(|| {
        write_val(out_expired_count, 0)?;
        write_val(out_evict_candidate_count, 0)?;
        write_val(out_total_active_bytes, 0)?;
        if candidate_count < 0
            || max_indices < 0
            || (candidate_count > 0 && candidates.is_null())
            || (max_indices > 0 && out_ordered_indices.is_null())
        {
            return Err(VnStatus::InvalidArg);
        }
        let raw = if candidate_count == 0 {
            &[][..]
        } else {
            // SAFETY: Caller passed `candidates` valid for `candidate_count` elements.
            unsafe { slice::from_raw_parts(candidates, candidate_count.cast_unsigned() as usize) }
        };
        let mapped = map_prune_candidates(raw);
        let plan = plan_prune(
            &mapped,
            cutoff_utc_ticks,
            max_unpinned_entries,
            max_unpinned_bytes,
        );
        copy_prune_plan(
            &plan,
            out_ordered_indices,
            max_indices.cast_unsigned() as usize,
            (
                out_expired_count,
                out_evict_candidate_count,
                out_total_active_bytes,
            ),
        )
    })
}

fn map_prune_candidates(raw: &[LegacyPruneCandidate]) -> Vec<PruneCandidate> {
    raw.iter()
        .map(|c| PruneCandidate {
            entry_index: c.entry_index,
            is_personal: c.is_personal != 0,
            is_pinned: c.is_pinned != 0,
            is_archived: c.is_archived != 0,
            copied_utc_ticks: c.copied_utc_ticks,
            byte_size: c.byte_size,
        })
        .collect()
}

fn copy_prune_plan(
    plan: &vnotch_core::clipboard::index::PrunePlan,
    out_ordered_indices: *mut i32,
    max_indices: usize,
    outs: (*mut i32, *mut i32, *mut i64),
) -> Result<(), VnStatus> {
    let (out_expired_count, out_evict_candidate_count, out_total_active_bytes) = outs;
    let expired_n = plan.expired_indices.len();
    let evict_n = plan.evict_candidate_indices.len();
    let total_needed = expired_n + evict_n;
    if max_indices < total_needed {
        return Err(VnStatus::BufferTooSmall);
    }
    if total_needed > 0 {
        if out_ordered_indices.is_null() || !out_ordered_indices.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_ordered_indices` is non-null, aligned, and has capacity `max_indices >= total_needed`.
        let out = unsafe { slice::from_raw_parts_mut(out_ordered_indices, total_needed) };
        out[..expired_n].copy_from_slice(&plan.expired_indices);
        out[expired_n..total_needed].copy_from_slice(&plan.evict_candidate_indices);
    }
    write_val(
        out_expired_count,
        i32::try_from(expired_n).unwrap_or(i32::MAX),
    )?;
    write_val(
        out_evict_candidate_count,
        i32::try_from(evict_n).unwrap_or(i32::MAX),
    )?;
    write_val(out_total_active_bytes, plan.total_active_bytes)
}

/// Evaluates sensitive-entry TTL expiry action (`vn_clipboard_store_evaluate_sensitive_expiry`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_evaluate_sensitive_expiry(
    has_entry: u8,
    is_pinned: u8,
    is_archived: u8,
    is_personal: u8,
    has_personal_dir: u8,
    ticks_valid: u8,
    marker_ticks: i64,
    expiry_cutoff_ticks: i64,
    out_action: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let action: SensitiveExpiryAction = evaluate_sensitive_expiry(&SensitiveExpiryInput {
            has_entry: has_entry != 0,
            is_pinned: is_pinned != 0,
            is_archived: is_archived != 0,
            is_personal: is_personal != 0,
            has_personal_dir: has_personal_dir != 0,
            ticks_valid: ticks_valid != 0,
            marker_ticks,
            expiry_cutoff_ticks,
        });
        write_val(out_action, action as i32)
    })
}

/// Checks `VNC1` / `VCF1` stream header magic (`vn_clipboard_store_is_vault_stream_magic`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_is_vault_stream_magic(
    magic: *const u8,
    magic_len: i32,
    out_is_magic: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_is_magic, 0)?;
        let bytes = borrow_u8_slice(magic, magic_len)?;
        write_val(out_is_magic, u8::from(is_vault_stream_magic(bytes)))
    })
}

/// Formats uppercase hex with prefix into UTF-16 output buffer (`vn_clipboard_store_format_prefixed_sha256_hex`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_format_prefixed_sha256_hex(
    prefix: *const u16,
    prefix_len: i32,
    hash_bytes: *const u8,
    hash_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let pref = borrow_utf16_as_string(prefix, prefix_len)?;
        let bytes = borrow_u8_slice(hash_bytes, hash_len)?;
        let mut s = String::with_capacity(pref.len() + bytes.len() * 2);
        s.push_str(&pref);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(s, "{b:02X}");
        }
        write_u16_out(&s, out_buf, out_cap, out_written)
    })
}

/// Constant-time signature equality check (`vn_clipboard_store_are_signatures_equal`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_are_signatures_equal(
    sig_a: *const u16,
    len_a: i32,
    sig_b: *const u16,
    len_b: i32,
    out_equal: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_equal, 0)?;
        let a = borrow_u16_slice(sig_a, len_a)?;
        let b = borrow_u16_slice(sig_b, len_b)?;
        if a.len() != b.len() {
            return Ok(());
        }
        let mut diff = 0u16;
        for (x, y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        write_val(out_equal, u8::from(diff == 0))
    })
}

/// Checks if an image entry is a better 2-second duplicate screenshot candidate.
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_is_probable_duplicate_image_candidate(
    kind: i32,
    is_personal: u8,
    capture_ticks: i64,
    entry_ticks: i64,
    best_ticks: i64,
    has_best: u8,
    out_is_better: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let better = kind == 3
            && is_personal == 0
            && capture_ticks.abs_diff(entry_ticks) < 20_000_000
            && (has_best == 0 || entry_ticks > best_ticks);
        write_val(out_is_better, u8::from(better))
    })
}

/// Checks whether an export directory is protected by an active lease path (`vn_clipboard_store_is_export_path_protected`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_is_export_path_protected(
    directory: *const u16,
    directory_len: i32,
    active_lease: *const u16,
    active_lease_len: i32,
    dir_sep: u16,
    out_protected: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_protected, 0)?;
        let dir = borrow_utf16_as_string(directory, directory_len)?;
        let lease = borrow_utf16_as_string(active_lease, active_lease_len)?;
        let sep = char::from_u32(u32::from(dir_sep)).unwrap_or('\\');
        let dir_low = dir.to_lowercase();
        let lease_low = lease.to_lowercase();
        let is_sep = |s: &str, idx: usize| {
            s.as_bytes()
                .get(idx)
                .is_some_and(|&b| b == b'\\' || b == b'/' || u32::from(b) == sep as u32)
        };
        let protected = dir_low == lease_low
            || (lease_low.len() > dir_low.len()
                && lease_low.starts_with(&dir_low)
                && is_sep(&lease_low, dir_low.len()))
            || (dir_low.len() > lease_low.len()
                && dir_low.starts_with(&lease_low)
                && is_sep(&dir_low, lease_low.len()));
        write_val(out_protected, u8::from(protected))
    })
}

/// Validates ZIP extraction path safety and quota bounds (`vn_clipboard_store_validate_archive_extract_step`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_validate_archive_extract_step(
    entry_index: i32,
    max_entries: i32,
    declared_length: i64,
    accumulated_bytes: i64,
    max_total_bytes: i64,
    root_prefix: *const u16,
    root_prefix_len: i32,
    resolved_path: *const u16,
    resolved_path_len: i32,
    out_is_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_is_valid, 0)?;
        let root_s = borrow_utf16_as_string(root_prefix, root_prefix_len)?;
        let res_s = borrow_utf16_as_string(resolved_path, resolved_path_len)?;
        let ok = validate_archive_extract_step(ArchiveStepInput {
            entry_index,
            max_entries,
            declared_length,
            accumulated_bytes,
            max_total_bytes,
            root_prefix: &root_s,
            resolved_path: &res_s,
        });
        write_val(out_is_valid, u8::from(ok))
    })
}

/// Batch search evaluator matching `ClipboardHistoryStore.Search.cs` (`vn_clipboard_store_filter_entries_batch`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_store_filter_entries_batch(
    entries: *const LegacySearchEntry,
    count: i32,
    groups: *const LegacySearchSlice,
    group_count: i32,
    labels: *const LegacySearchLabel,
    label_count: i32,
    pool: *const u16,
    pool_length: i32,
    query: *const u16,
    query_length: i32,
    category: *const u16,
    category_length: i32,
    personal: u8,
    matches: *mut u8,
    capacity: i32,
) -> i32 {
    ffi_guard(|| {
        if count < 0 || group_count < 0 || label_count < 0 || pool_length < 0 || capacity < count {
            return Err(VnStatus::InvalidArg);
        }
        if count == 0 {
            return Ok(());
        }
        if entries.is_null() || !entries.is_aligned() || matches.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let pool_u16 = borrow_u16_slice(pool, pool_length)?;
        let query_s = borrow_utf16_as_string(query, query_length)?;
        let cat_s = borrow_utf16_as_string(category, category_length)?;
        let n_entries = count.cast_unsigned() as usize;
        // SAFETY: Validated non-null aligned pointers and non-negative counts above.
        let entry_rows = unsafe { slice::from_raw_parts(entries, n_entries) };
        let group_rows = borrow_opt_slice(groups, group_count)?;
        let label_rows = borrow_opt_slice(labels, label_count)?;
        // SAFETY: `matches` is valid for `capacity >= count` mutable bytes.
        let out = unsafe { slice::from_raw_parts_mut(matches, n_entries) };
        eval_filter_batch(
            (entry_rows, group_rows, label_rows),
            pool_u16,
            (&query_s, &cat_s, personal != 0),
            out,
        )
    })
}

fn borrow_opt_slice<'a, T>(ptr: *const T, count: i32) -> Result<&'a [T], VnStatus> {
    if count == 0 {
        Ok(&[])
    } else if ptr.is_null() || !ptr.is_aligned() {
        Err(VnStatus::InvalidArg)
    } else {
        // SAFETY: Validated non-null aligned pointer with non-negative `count`.
        Ok(unsafe { slice::from_raw_parts(ptr, count.cast_unsigned() as usize) })
    }
}

fn eval_filter_batch(
    rows: (
        &[LegacySearchEntry],
        &[LegacySearchSlice],
        &[LegacySearchLabel],
    ),
    pool_u16: &[u16],
    q: (&str, &str, bool),
    out: &mut [u8],
) -> Result<(), VnStatus> {
    let (entry_rows, group_rows, label_rows) = rows;
    let (query_s, cat_s, personal) = q;
    let parsed_labels: Vec<ClipboardLabel> = label_rows
        .iter()
        .map(|l| ClipboardLabel {
            id: slice_pool_str(pool_u16, l.id).unwrap_or_default(),
            name: slice_pool_str(pool_u16, l.name).unwrap_or_default(),
        })
        .collect();
    let tokens = tokenize_query(query_s);
    let cat_filter = parse_category_filter(cat_s);
    for (idx, row) in entry_rows.iter().enumerate() {
        let entry = build_search_entry(pool_u16, group_rows, row)?;
        let full_text = slice_pool_opt_str(pool_u16, row.full_text)?;
        let outcome = evaluate_entry_search(&SearchEvalInput {
            entry: &entry,
            full_text: full_text.as_deref(),
            labels: &parsed_labels,
            tokens: &tokens,
            category: cat_s,
            category_filter: cat_filter,
            personal,
        });
        out[idx] = match outcome {
            SearchMatchOutcome::Match => 1,
            SearchMatchOutcome::NoMatch => 0,
            SearchMatchOutcome::NeedsFullText => 2,
        };
    }
    Ok(())
}

fn slice_pool_opt_str(pool: &[u16], s: LegacySearchSlice) -> Result<Option<String>, VnStatus> {
    if s.length == -1 {
        return Ok(None);
    }
    slice_pool_str(pool, s).map(Some)
}

fn build_search_entry(
    pool_u16: &[u16],
    group_rows: &[LegacySearchSlice],
    row: &LegacySearchEntry,
) -> Result<ClipboardEntry, VnStatus> {
    Ok(ClipboardEntry {
        id: EntryId::default(),
        kind: ClipboardKind::try_from(row.kind).unwrap_or(ClipboardKind::Text),
        title: slice_pool_str(pool_u16, row.title)?,
        preview: slice_pool_str(pool_u16, row.preview)?,
        source_app: slice_pool_str(pool_u16, row.source)?,
        groups: extract_entry_groups(pool_u16, group_rows, row)?,
        is_personal: row.personal != 0,
        is_archived: row.archived != 0,
        is_pinned: row.pinned != 0,
        is_sensitive: row.sensitive != 0,
        ..ClipboardEntry::default()
    })
}

fn slice_pool_str(pool: &[u16], s: LegacySearchSlice) -> Result<String, VnStatus> {
    if s.length == 0 {
        return Ok(String::new());
    }
    let off = usize::try_from(s.offset).map_err(|_| VnStatus::InvalidArg)?;
    let len = usize::try_from(s.length).map_err(|_| VnStatus::InvalidArg)?;
    let end = off.checked_add(len).ok_or(VnStatus::InvalidArg)?;
    let sub = pool.get(off..end).ok_or(VnStatus::InvalidArg)?;
    Ok(String::from_utf16_lossy(sub))
}

fn extract_entry_groups(
    pool: &[u16],
    group_rows: &[LegacySearchSlice],
    row: &LegacySearchEntry,
) -> Result<Vec<String>, VnStatus> {
    if row.group_count <= 0 {
        return Ok(Vec::new());
    }
    let gs = usize::try_from(row.group_start).map_err(|_| VnStatus::InvalidArg)?;
    let gc = usize::try_from(row.group_count).map_err(|_| VnStatus::InvalidArg)?;
    let end = gs.checked_add(gc).ok_or(VnStatus::InvalidArg)?;
    let slice = group_rows.get(gs..end).ok_or(VnStatus::InvalidArg)?;
    slice.iter().map(|s| slice_pool_str(pool, *s)).collect()
}

/// Validates and copies 6-digit PIN UTF-16 code units (`vn_clipboard_passcode_try_copy_digits`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_passcode_try_copy_digits(
    unicode_ptr: *const u16,
    pin_len: i32,
    out_digits: *mut u8,
    dest_len: i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_val(out_ok, 0)?;
        if !out_digits.is_null() && dest_len > 0 {
            // SAFETY: `out_digits` is non-null with `dest_len` writable bytes.
            unsafe { ptr::write_bytes(out_digits, 0, dest_len.cast_unsigned() as usize) };
        }
        if pin_len != 6 || dest_len != 6 || unicode_ptr.is_null() || out_digits.is_null() {
            return Ok(());
        }
        let u16s = borrow_u16_slice(unicode_ptr, pin_len)?;
        // SAFETY: `out_digits` is valid for `dest_len == 6` bytes.
        let dst = unsafe { slice::from_raw_parts_mut(out_digits, 6) };
        let ok = try_copy_passcode_digits_u16(u16s, dst);
        write_val(out_ok, u8::from(ok))
    })
}

/// Builds 12-byte nonce and 33-byte AAD for `VNPBLOB1` (`vn_clipboard_blob_build_nonce_aad`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_blob_build_nonce_aad(
    stream_id_ptr: *const u8,
    stream_id_len: i32,
    chunk_index: u64,
    plain_len: i32,
    is_final: u8,
    out_nonce: *mut u8,
    nonce_cap: i32,
    out_aad: *mut u8,
    aad_cap: i32,
) -> i32 {
    ffi_guard(|| {
        let sid_bytes = borrow_u8_slice(stream_id_ptr, stream_id_len)?;
        let sid: [u8; 12] = sid_bytes.try_into().map_err(|_| VnStatus::InvalidArg)?;
        if nonce_cap < 12 || aad_cap < 33 {
            return Err(VnStatus::InvalidArg);
        }
        if out_nonce.is_null() || out_aad.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (nonce, aad) = build_public_blob_nonce_aad(&sid, chunk_index, plain_len, is_final != 0);
        // SAFETY: Validated non-null pointers with capacities `>= 12` and `>= 33`.
        unsafe {
            ptr::copy_nonoverlapping(nonce.as_ptr(), out_nonce, 12);
            ptr::copy_nonoverlapping(aad.as_ptr(), out_aad, 33);
        }
        Ok(())
    })
}

/// Computes `VNPBLOB1` geometry (`vn_clipboard_blob_compute_geometry`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_blob_compute_geometry(
    file_len: i64,
    out_total_chunks: *mut i64,
    out_last_plain_len: *mut i32,
    out_plain_length: *mut i64,
    out_error_kind: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let geo = compute_public_blob_geometry(file_len);
        write_val(out_total_chunks, geo.total_chunks)?;
        write_val(out_last_plain_len, geo.last_plain_len)?;
        write_val(out_plain_length, geo.plain_length)?;
        write_val(out_error_kind, geo.error_kind)
    })
}

/// Validates personal vault `VNC1` attachment stream byte length (`vn_clipboard_vault_validate_encrypted_attachment_length`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_vault_validate_encrypted_attachment_length(
    plain_length: i64,
    stream_length: i64,
    chunk_size: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let valid = validate_encrypted_attachment_length(plain_length, stream_length, chunk_size);
        write_val(out_valid, u8::from(valid))
    })
}

/// Clamps selection range (`vn_clipboard_selection_clamp_range`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_selection_clamp_range(
    item_count: i32,
    first: i32,
    last: i32,
    out_start: *mut i32,
    out_end: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let (s, e) = clamp_include_range(item_count, first, last);
        write_val(out_start, s)?;
        write_val(out_end, e)
    })
}

/// Resolves pointer click selection action (`vn_clipboard_selection_resolve_action`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_selection_resolve_action(
    shift: u8,
    has_anchor: u8,
    anchor_index: i32,
    item_index: i32,
    control: u8,
    already_in_targets: u8,
    out_action: *mut i32,
    out_start: *mut i32,
    out_end: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let res = resolve_select_action(SelectActionInput {
            shift: shift != 0,
            has_anchor: has_anchor != 0,
            anchor_index,
            item_index,
            control: control != 0,
            already_in_targets: already_in_targets != 0,
        });
        write_val(out_action, res.action as i32)?;
        write_val(out_start, res.start)?;
        write_val(out_end, res.end)
    })
}

/// Computes horizontal edge auto-scroll speed (`vn_clipboard_selection_scroll_speed`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_selection_scroll_speed(
    x: f64,
    width: f64,
    out_speed: *mut f64,
) -> i32 {
    ffi_guard(|| write_val(out_speed, compute_scroll_speed(x, width)))
}

/// Computes lasso selection hit range (`vn_clipboard_selection_compute_lasso_range`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_selection_compute_lasso_range(
    card_count: i32,
    ref_index: i32,
    container_width: f64,
    margin_left: f64,
    margin_right: f64,
    origin_x: f64,
    origin_y: f64,
    container_height: f64,
    scroll_offset: f64,
    rect_left: f64,
    rect_top: f64,
    rect_right: f64,
    rect_bottom: f64,
    row_top: f64,
    row_bottom: f64,
    swept: u8,
    out_first: *mut i32,
    out_last: *mut i32,
    out_hits_row: *mut u8,
    out_expand_vertical: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let res = compute_lasso_range(LassoRangeInput {
            card_count,
            ref_index,
            container_width,
            margin_left,
            margin_right,
            origin_x,
            origin_y,
            container_height,
            scroll_offset,
            rect_left,
            rect_top,
            rect_right,
            rect_bottom,
            row_top,
            row_bottom,
            swept: swept != 0,
        });
        write_val(out_first, res.first)?;
        write_val(out_last, res.last)?;
        write_val(out_hits_row, u8::from(res.hits_row))?;
        write_val(out_expand_vertical, u8::from(res.expand_vertical))
    })
}

/// Filters and deduplicates selected indices (`vn_clipboard_selection_filter_ordered_indices`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_selection_filter_ordered_indices(
    selected_indices: *const i32,
    selected_count: i32,
    card_count: i32,
    scratch_mask: *mut u8,
    out_ordered_indices: *mut i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_count, 0)?;
        if selected_count < 0 || card_count < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let n_sel = selected_count.cast_unsigned() as usize;
        let n_cards = card_count.cast_unsigned() as usize;
        let sel = if n_sel == 0 {
            &[][..]
        } else if selected_indices.is_null() || !selected_indices.is_aligned() {
            return Err(VnStatus::InvalidArg);
        } else {
            // SAFETY: Caller passed non-null, 4-byte aligned `selected_indices` valid for `selected_count` elements.
            unsafe { slice::from_raw_parts(selected_indices, n_sel) }
        };
        let (mask, out) = if n_cards == 0 {
            (&mut [][..], &mut [][..])
        } else if scratch_mask.is_null()
            || out_ordered_indices.is_null()
            || !out_ordered_indices.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        } else {
            // SAFETY: Caller allocated `scratch_mask` and 4-byte aligned `out_ordered_indices` of length `card_count`.
            unsafe {
                (
                    slice::from_raw_parts_mut(scratch_mask, n_cards),
                    slice::from_raw_parts_mut(out_ordered_indices, n_cards),
                )
            }
        };
        let written = filter_ordered_indices(sel, n_cards, mask, out);
        write_val(out_count, i32::try_from(written).unwrap_or(i32::MAX))
    })
}

/// Merges optimistic selection order with desired order (`vn_clipboard_selection_merge_optimistic_order`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_selection_merge_optimistic_order(
    desired_count: i32,
    optimistic_to_desired_index: *const i32,
    optimistic_count: i32,
    scratch_taken_mask: *mut u8,
    out_merged_desired_indices: *mut i32,
    out_merged_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_merged_count, 0)?;
        if desired_count < 0 || optimistic_count < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let n_des = desired_count.cast_unsigned() as usize;
        let n_opt = optimistic_count.cast_unsigned() as usize;
        let opt = if n_opt == 0 {
            &[][..]
        } else if optimistic_to_desired_index.is_null() || !optimistic_to_desired_index.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        } else {
            // SAFETY: Caller passed non-null, 4-byte aligned `optimistic_to_desired_index` valid for `optimistic_count`.
            unsafe { slice::from_raw_parts(optimistic_to_desired_index, n_opt) }
        };
        let (mask, out) = if n_des == 0 {
            (&mut [][..], &mut [][..])
        } else if scratch_taken_mask.is_null()
            || out_merged_desired_indices.is_null()
            || !out_merged_desired_indices.is_aligned()
        {
            return Err(VnStatus::InvalidArg);
        } else {
            // SAFETY: Caller allocated `scratch_taken_mask` and 4-byte aligned `out_merged_desired_indices` of length `desired_count`.
            unsafe {
                (
                    slice::from_raw_parts_mut(scratch_taken_mask, n_des),
                    slice::from_raw_parts_mut(out_merged_desired_indices, n_des),
                )
            }
        };
        let written = merge_optimistic_order(n_des, opt, mask, out);
        write_val(out_merged_count, i32::try_from(written).unwrap_or(i32::MAX))
    })
}

/// Computes tray reconcile survivor mask and change count (`vn_clipboard_tray_compute_reconcile_diff`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_tray_compute_reconcile_diff(
    desired_to_existing_index: *const i32,
    desired_count: i32,
    out_existing_survivor_mask: *mut u8,
    existing_count: i32,
    out_changes: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_val(out_changes, 0)?;
        if desired_count < 0 || existing_count < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let desired = if desired_count == 0 {
            &[][..]
        } else if desired_to_existing_index.is_null() || !desired_to_existing_index.is_aligned() {
            return Err(VnStatus::InvalidArg);
        } else {
            // SAFETY: Caller passed non-null, 4-byte aligned `desired_to_existing_index` valid for `desired_count` elements.
            unsafe {
                slice::from_raw_parts(
                    desired_to_existing_index,
                    desired_count.cast_unsigned() as usize,
                )
            }
        };
        let mask = if existing_count == 0 {
            &mut [][..]
        } else if out_existing_survivor_mask.is_null() {
            return Err(VnStatus::InvalidArg);
        } else {
            // SAFETY: Caller allocated `out_existing_survivor_mask` of length `existing_count`.
            unsafe {
                slice::from_raw_parts_mut(
                    out_existing_survivor_mask,
                    existing_count.cast_unsigned() as usize,
                )
            }
        };
        write_val(out_changes, compute_reconcile_diff(desired, mask))
    })
}

/// Computes relative age bucket and scalar magnitude (`vn_clipboard_card_compute_age_bucket`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_clipboard_card_compute_age_bucket(
    now_utc_ticks: i64,
    copied_utc_ticks: i64,
    out_bucket: *mut i32,
    out_value: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let (bucket, value) = compute_age_bucket(now_utc_ticks, copied_utc_ticks);
        write_val(out_bucket, bucket)?;
        write_val(out_value, value)
    })
}
