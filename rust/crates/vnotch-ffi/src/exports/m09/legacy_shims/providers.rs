//! Frozen ABI 2.1 UTF-16 compatibility shims for Visibility, Launcher, App/System/Everything/WindowsSearch/LocalFile providers.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::slice_from_raw_parts;

use vnotch_core::spotlight::{
    EverythingIpcQueryHeader, ShellTargetFlags, SpotlightResultKind, VisibilityFlags,
    WSearchSqlRequest, build_wsearch_query_sql, classify_everything_item_kind,
    classify_shell_target, classify_system_action, compute_everything_final_score,
    compute_everything_search_params, extract_reply_item_offsets, is_apps_folder_target,
    is_explicit_path, is_file_name_query, is_launchable_system_ext, is_target_string_safe,
    is_unc_path, normalize_wsearch_result_path, pack_everything_ipc_query_u16,
    read_reply_item_count, sanitize_wsearch_query, score_system_command_entry, score_system_file,
    should_include, should_search,
};

use crate::abi::{VnStatus, ffi_guard};
use crate::handles::HandleRegistry;
use crate::sys::m09::dir_walk::{LocalFileSearchSession, LocalWalkRequest, split_u16_roots};
use crate::sys::m09::shell_launcher::{reveal_in_explorer_u16, scan_start_menu_u16_pairs};
use crate::sys::m09::wsearch_oledb::{
    LegacyWSearchOut, LegacyWSearchResult, execute_legacy_wsearch,
};

use super::super::pods::{
    ensure_out_ptr, read_u16_lossy_string, read_u16_view, to_status, write_out, write_out_bool,
    write_u16_out,
};

static LOCAL_SEARCHES: HandleRegistry<LocalFileSearchSession> = HandleRegistry::new();

/// Frozen ABI 2.1 `LocalFileSearchProvider::NativeResult` (`20` bytes, `Pack = 1`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct LegacyLocalNativeResult {
    /// Start offset in UTF-16 code units inside `text`.
    pub offset: i32,
    /// Path length in UTF-16 code units.
    pub length: i32,
    /// `SpotlightResultKind` discriminant.
    pub kind: i32,
    /// Ranked score.
    pub score: f64,
}
const _: () = assert!(size_of::<LegacyLocalNativeResult>() == 20);

// ---------------------------------------------------------------------------
// Visibility & Launcher shims
// ---------------------------------------------------------------------------

/// Checks whether `query` is a rooted explicit path (`vn_spotlight_visibility_is_explicit_path`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_visibility_is_explicit_path(
    query_ptr: *const u16,
    query_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let q = read_u16_lossy_string(query_ptr, query_len)?;
        write_out_bool(out_result, is_explicit_path(&q))
    })
}

/// Checks whether filesystem providers should run for `query` (`vn_spotlight_visibility_should_search`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_visibility_should_search(
    query_ptr: *const u16,
    query_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let q = read_u16_lossy_string(query_ptr, query_len)?;
        write_out_bool(out_result, should_search(&q))
    })
}

/// Checks whether `query` targets a filename extension (`vn_spotlight_visibility_is_file_name_query`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_visibility_is_file_name_query(
    query_ptr: *const u16,
    query_len: i32,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let q = read_u16_lossy_string(query_ptr, query_len)?;
        write_out_bool(out_result, is_file_name_query(&q))
    })
}

/// Evaluates filesystem item visibility (`vn_spotlight_visibility_should_include`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_visibility_should_include(
    target_ptr: *const u16,
    target_len: i32,
    query_ptr: *const u16,
    query_len: i32,
    is_folder: u8,
    is_under_hidden_root: u8,
    out_result: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let target = read_u16_lossy_string(target_ptr, target_len)?;
        let query = read_u16_lossy_string(query_ptr, query_len)?;
        let flags = VisibilityFlags {
            is_folder: is_folder != 0,
            is_under_hidden_root: is_under_hidden_root != 0,
        };
        write_out_bool(out_result, should_include(&target, &query, flags))
    })
}

/// Classifies system action target (`vn_spotlight_launcher_classify_system_action`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_launcher_classify_system_action(
    target: *const u16,
    target_len: i32,
    out_action: *mut i32,
    out_wait_ms: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let t = read_u16_lossy_string(target, target_len)?;
        let (kind, wait_ms) = classify_system_action(&t);
        write_out(out_action, kind as i32)?;
        write_out(out_wait_ms, wait_ms)
    })
}

/// Validates target string safety (`vn_spotlight_launcher_is_target_string_safe`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_launcher_is_target_string_safe(
    target: *const u16,
    target_len: i32,
    out_safe: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let t = read_u16_lossy_string(target, target_len)?;
        write_out_bool(out_safe, is_target_string_safe(&t))
    })
}

/// Checks for `shell:AppsFolder\` prefix (`vn_spotlight_launcher_is_apps_folder_target`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_launcher_is_apps_folder_target(
    target: *const u16,
    target_len: i32,
    out_is_apps_folder: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let t = read_u16_lossy_string(target, target_len)?;
        write_out_bool(out_is_apps_folder, is_apps_folder_target(&t))
    })
}

/// Opens Explorer selecting `path` (`vn_spotlight_launcher_reveal_in_explorer`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_launcher_reveal_in_explorer(
    path: *const u16,
    path_len: i32,
) -> i32 {
    ffi_guard(|| {
        if path_len <= 0 || path_len >= 32768 {
            return Err(VnStatus::InvalidArg);
        }
        let units = read_u16_view(path, path_len)?;
        let text = String::from_utf16_lossy(units);
        if !is_target_string_safe(&text) || is_unc_path(&text) {
            return Err(VnStatus::InvalidArg);
        }
        let mut wide_null = Vec::with_capacity(units.len() + 1);
        wide_null.extend_from_slice(units);
        wide_null.push(0);
        reveal_in_explorer_u16(&wide_null).map_err(|_| VnStatus::Fail)
    })
}

// ---------------------------------------------------------------------------
// AppSearch / SystemCommand / SystemFile shims
// ---------------------------------------------------------------------------

/// Classifies Start Menu / `AppsFolder` shell targets (`vn_app_search_provider_classify_target`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_app_search_provider_classify_target(
    path_ptr: *const u16,
    path_len: i32,
    app_id_ptr: *const u16,
    app_id_len: i32,
    is_unc: u8,
    exists_on_disk: u8,
    out_mode: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let path = read_u16_lossy_string(path_ptr, path_len)?;
        let app_id = read_u16_lossy_string(app_id_ptr, app_id_len)?;
        let mode = classify_shell_target(
            &path,
            &app_id,
            ShellTargetFlags {
                is_unc: is_unc != 0,
                exists_on_disk: exists_on_disk != 0,
            },
        );
        write_out(out_mode, mode as i32)
    })
}

/// Scans Start Menu `.lnk` entries into packed UTF-16 `title\0path\0` pairs (`vn_app_search_provider_scan_start_menu`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_app_search_provider_scan_start_menu(
    start_menu_ptr: *const u16,
    start_menu_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_cap < 0 || (out_cap > 0 && (out_buf.is_null() || !out_buf.is_aligned())) {
            return Err(VnStatus::InvalidArg);
        }
        write_out(out_written, 0)?;
        let root = read_u16_view(start_menu_ptr, start_menu_len)?;
        let out_slice = if out_buf.is_null() || out_cap == 0 {
            None
        } else {
            let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
            // SAFETY: Validated non-null, aligned, writable buffer for `cap` elements.
            Some(unsafe { std::slice::from_raw_parts_mut(out_buf, cap) })
        };
        let (written, fit) = scan_start_menu_u16_pairs(root, out_slice).map_err(to_status)?;
        let written_i32 = i32::try_from(written).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_written, written_i32)?;
        if written == 0 || fit {
            Ok(())
        } else {
            Err(VnStatus::BufferTooSmall)
        }
    })
}

/// Scores a built-in system command entry (`vn_system_command_provider_score_entry`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_system_command_provider_score_entry(
    keywords_ptr: *const u16,
    keywords_len: i32,
    title_ptr: *const u16,
    title_len: i32,
    file_name_ptr: *const u16,
    file_name_len: i32,
    norm_query_ptr: *const u16,
    norm_query_len: i32,
    out_score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let kw = read_u16_lossy_string(keywords_ptr, keywords_len)?;
        let title = read_u16_lossy_string(title_ptr, title_len)?;
        let fname = read_u16_lossy_string(file_name_ptr, file_name_len)?;
        let nq = read_u16_lossy_string(norm_query_ptr, norm_query_len)?;
        write_out(
            out_score,
            score_system_command_entry(&kw, &title, &fname, &nq),
        )
    })
}

/// Checks if extension is launchable in System32 (`vn_system_file_search_is_launchable_ext`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_system_file_search_is_launchable_ext(
    ext_ptr: *const u16,
    ext_len: i32,
    out_launchable: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let ext = read_u16_lossy_string(ext_ptr, ext_len)?;
        write_out_bool(out_launchable, is_launchable_system_ext(&ext))
    })
}

/// Scores a System32 executable target (`vn_system_file_search_score`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_system_file_search_score(
    kind: i32,
    target_ptr: *const u16,
    target_len: i32,
    req_ptr: *const u16,
    req_len: i32,
    out_score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let target = read_u16_lossy_string(target_ptr, target_len)?;
        let req = read_u16_lossy_string(req_ptr, req_len)?;
        let kind_enum = SpotlightResultKind::from_i32(kind).unwrap_or(SpotlightResultKind::File);
        write_out(out_score, score_system_file(kind_enum, &target, &req))
    })
}

// ---------------------------------------------------------------------------
// Everything IPC shims
// ---------------------------------------------------------------------------

/// Computes Everything query parameters (`vn_everything_provider_compute_search_params`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_everything_provider_compute_search_params(
    query: *const u16,
    query_len: i32,
    limit: i32,
    out_max_results: *mut i32,
    out_search_flags: *mut u32,
) -> i32 {
    ffi_guard(|| {
        let q = read_u16_lossy_string(query, query_len)?;
        let (max_res, flags) = compute_everything_search_params(&q, limit);
        write_out(out_max_results, max_res)?;
        write_out(out_search_flags, flags)
    })
}

/// Classifies an Everything item kind (`vn_everything_provider_classify_item_kind`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_everything_provider_classify_item_kind(
    is_folder: u8,
    ext: *const u16,
    ext_len: i32,
    out_kind: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let ext_s = read_u16_lossy_string(ext, ext_len)?;
        let kind = classify_everything_item_kind(is_folder != 0, &ext_s);
        write_out(out_kind, kind as i32)
    })
}

/// Computes Everything final item score (`vn_everything_provider_compute_final_score`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_everything_provider_compute_final_score(
    ranker_score: f64,
    title_len: i32,
    out_score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        write_out(
            out_score,
            compute_everything_final_score(ranker_score, title_len),
        )
    })
}

/// Reads and bounds-clamps Everything reply item count (`vn_everything_provider_read_reply_item_count`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_everything_provider_read_reply_item_count(
    list_ptr: *const u8,
    byte_count: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let bytes = read_raw_bytes(list_ptr, byte_count)?;
        let count = i32::try_from(read_reply_item_count(bytes)).map_err(|_| VnStatus::Fail)?;
        write_out(out_count, count)
    })
}

/// Extracts bounded UTF-16 item offsets from Everything `WM_COPYDATA` buffer (`vn_everything_provider_extract_reply_item`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_everything_provider_extract_reply_item(
    list_ptr: *const u8,
    byte_count: i32,
    index: i32,
    out_name_offset: *mut i32,
    out_name_len: *mut i32,
    out_path_offset: *mut i32,
    out_path_len: *mut i32,
    out_is_folder: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let bytes = read_raw_bytes(list_ptr, byte_count)?;
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        let info = extract_reply_item_offsets(bytes, idx);
        write_out(out_name_offset, info.name_offset)?;
        write_out(out_name_len, info.name_len)?;
        write_out(out_path_offset, info.path_offset)?;
        write_out(out_path_len, info.path_len)?;
        write_out(out_is_folder, info.is_folder)
    })
}

/// Packs an `EVERYTHING_IPC_QUERY2` header and UTF-16 query (`vn_everything_provider_pack_ipc_query`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_everything_provider_pack_ipc_query(
    reply_hwnd: i64,
    query_id: u32,
    search_flags: u32,
    max_results: i32,
    query_ptr: *const u16,
    query_len: i32,
    out_buf: *mut u8,
    out_cap: i32,
    out_bytes: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        let units = read_u16_view(query_ptr, query_len)?;
        let needed = 20usize + (units.len() + 1) * 2;
        let needed_i32 = i32::try_from(needed).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_bytes, needed_i32)?;
        if out_buf.is_null() || out_cap < needed_i32 {
            return Err(VnStatus::BufferTooSmall);
        }
        let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `out_buf` is non-null and has capacity `cap >= needed`.
        let out_slice = unsafe { std::slice::from_raw_parts_mut(out_buf, cap) };
        let hdr = EverythingIpcQueryHeader {
            reply_hwnd,
            query_id,
            search_flags,
            max_results,
        };
        let _ = pack_everything_ipc_query_u16(hdr, units, out_slice).map_err(to_status)?;
        Ok(())
    })
}

fn read_raw_bytes<'a>(ptr: *const u8, len: i32) -> Result<&'a [u8], VnStatus> {
    if len < 0 || (len > 0 && ptr.is_null()) {
        return Err(VnStatus::InvalidArg);
    }
    if len == 0 {
        return Ok(&[]);
    }
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Caller supplies readable slice of `count` bytes.
    Ok(unsafe { &*slice_from_raw_parts(ptr, count) })
}

// ---------------------------------------------------------------------------
// Windows Search shims
// ---------------------------------------------------------------------------

/// Sanitizes a Windows Search query (`vn_windows_search_sanitize_query`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_windows_search_sanitize_query(
    query_ptr: *const u16,
    query_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let q = read_u16_lossy_string(query_ptr, query_len)?;
        let sanitized = sanitize_wsearch_query(&q);
        write_u16_out(&sanitized, out_buf, out_cap, out_len)
    })
}

/// Builds Windows Search `SystemIndex` SQL (`vn_windows_search_build_query_sql`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_windows_search_build_query_sql(
    sanitized_ptr: *const u16,
    sanitized_len: i32,
    original_ptr: *const u16,
    original_len: i32,
    scope_ptr: *const u16,
    scope_len: i32,
    is_explicit_path: u8,
    fetch: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let sanitized = read_u16_lossy_string(sanitized_ptr, sanitized_len)?;
        let original = read_u16_lossy_string(original_ptr, original_len)?;
        let scope = read_u16_lossy_string(scope_ptr, scope_len)?;
        let sql = build_wsearch_query_sql(WSearchSqlRequest {
            sanitized: &sanitized,
            original: &original,
            scope: &scope,
            is_explicit_path: is_explicit_path != 0,
            fetch,
        })
        .map_err(to_status)?;
        write_u16_out(&sql, out_buf, out_cap, out_len)
    })
}

/// Normalizes a `file:` URI or raw path returned by Windows Search (`vn_windows_search_normalize_result_path`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_windows_search_normalize_result_path(
    raw_path_ptr: *const u16,
    raw_path_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let raw = read_u16_lossy_string(raw_path_ptr, raw_path_len)?;
        let norm = normalize_wsearch_result_path(&raw);
        write_u16_out(&norm, out_buf, out_cap, out_len)
    })
}

/// Executes Windows Search SQL via OLE DB COM returning `HRESULT` (`vn_windows_search_execute`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_windows_search_execute(
    sql: *const u16,
    cancel: isize,
    output: *mut LegacyWSearchResult,
    capacity: i32,
    count: *mut i32,
) -> i32 {
    let res = catch_unwind(AssertUnwindSafe(|| {
        let out = LegacyWSearchOut {
            output,
            capacity,
            count,
        };
        // SAFETY: Caller supplies NUL-terminated SQL, valid cancel HANDLE, and writable `output[..capacity]` & `count`.
        unsafe { execute_legacy_wsearch(sql, cancel as *mut core::ffi::c_void, &out) }
    }));
    res.unwrap_or(-2_147_467_259_i32) // E_FAIL on panic
}

// ---------------------------------------------------------------------------
// LocalFileSearch shims
// ---------------------------------------------------------------------------

/// Creates a stateful [`LocalFileSearchSession`] handle (`vn_local_file_search_create`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_file_search_create(out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        ensure_out_ptr(out_handle)?;
        let h = LOCAL_SEARCHES
            .insert(LocalFileSearchSession::new())
            .map_err(to_status)?;
        write_out(out_handle, h)
    })
}

/// Cancels an active local file search (`vn_local_file_search_cancel`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_file_search_cancel(handle: i64) -> i32 {
    ffi_guard(|| {
        let session = LOCAL_SEARCHES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        session.cancel();
        Ok(())
    })
}

/// Closes a local file search handle (`vn_local_file_search_close`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_file_search_close(handle: i64) -> i32 {
    ffi_guard(|| {
        if LOCAL_SEARCHES.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

/// Runs a bounded round-robin local directory walk (`vn_local_file_search_run`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_file_search_run(
    handle: i64,
    query: *const u16,
    query_length: i32,
    roots: *const u16,
    roots_length: i32,
    hidden: *const u16,
    hidden_length: i32,
    limit: i32,
    budget_ms: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if limit <= 0 || budget_ms < 0 {
            return Err(VnStatus::InvalidArg);
        }
        write_out(out_count, 0)?;
        let session = LOCAL_SEARCHES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let q = read_u16_lossy_string(query, query_length)?;
        let root_vec = split_u16_roots(read_u16_view(roots, roots_length)?);
        let hidden_vec = split_u16_roots(read_u16_view(hidden, hidden_length)?);
        let outcome = session.run(&LocalWalkRequest {
            query: q,
            roots: root_vec,
            hidden_roots: hidden_vec,
            limit: usize::try_from(limit).map_err(|_| VnStatus::InvalidArg)?,
            budget_ms: u64::try_from(budget_ms).map_err(|_| VnStatus::InvalidArg)?,
        });
        let count_i32 = i32::try_from(outcome.items.len()).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_count, count_i32)
    })
}

/// Copies all local file search results into contiguous UTF-16 & `NativeResult` buffers (`vn_local_file_search_copy_results`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_file_search_copy_results(
    handle: i64,
    results: *mut LegacyLocalNativeResult,
    capacity: i32,
    text: *mut u16,
    text_capacity: i32,
    out_count: *mut i32,
    out_text_length: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if capacity < 0 || text_capacity < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if capacity > 0 && (results.is_null() || !results.is_aligned()) {
            return Err(VnStatus::InvalidArg);
        }
        if text_capacity > 0 && (text.is_null() || !text.is_aligned()) {
            return Err(VnStatus::InvalidArg);
        }
        let session = LOCAL_SEARCHES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let items = session.results_snapshot();
        let total_u16: usize = items.iter().map(|i| i.target.encode_utf16().count()).sum();
        let count_i32 = i32::try_from(items.len()).map_err(|_| VnStatus::LimitExceeded)?;
        let text_i32 = i32::try_from(total_u16).map_err(|_| VnStatus::LimitExceeded)?;
        write_out(out_count, count_i32)?;
        write_out(out_text_length, text_i32)?;
        if items.is_empty() {
            return Ok(());
        }
        if results.is_null()
            || text.is_null()
            || !text.is_aligned()
            || capacity < count_i32
            || text_capacity < text_i32
        {
            return Err(VnStatus::BufferTooSmall);
        }
        copy_local_results_into(&items, results, text)
    })
}

fn copy_local_results_into(
    items: &[vnotch_core::spotlight::SpotlightSearchItem],
    results: *mut LegacyLocalNativeResult,
    text: *mut u16,
) -> Result<(), VnStatus> {
    let mut offset = 0usize;
    for (i, item) in items.iter().enumerate() {
        let units: Vec<u16> = item.target.encode_utf16().collect();
        if !units.is_empty() {
            // SAFETY: `text` capacity verified `>= sum(units.len())`.
            unsafe { std::ptr::copy_nonoverlapping(units.as_ptr(), text.add(offset), units.len()) };
        }
        let pod = LegacyLocalNativeResult {
            offset: i32::try_from(offset).map_err(|_| VnStatus::LimitExceeded)?,
            length: i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)?,
            kind: item.kind as i32,
            score: item.score,
        };
        // SAFETY: `results` capacity verified `>= items.len()`.
        unsafe { results.add(i).write_unaligned(pod) };
        offset += units.len();
    }
    Ok(())
}

/// Checks whether the last local walk returned partial results (`vn_local_file_search_is_partial`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_file_search_is_partial(handle: i64, out_partial: *mut u8) -> i32 {
    ffi_guard(|| {
        let session = LOCAL_SEARCHES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        write_out_bool(out_partial, session.is_partial())
    })
}

/// Copies a single local search result path, kind, and score (`vn_local_file_search_get_result`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_local_file_search_get_result(
    handle: i64,
    index: i32,
    path: *mut u16,
    capacity: i32,
    length: *mut i32,
    kind: *mut i32,
    score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let idx = usize::try_from(index).map_err(|_| VnStatus::InvalidArg)?;
        let session = LOCAL_SEARCHES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
        let items = session.results_snapshot();
        let item = items.get(idx).ok_or(VnStatus::InvalidArg)?;
        write_out(kind, item.kind as i32)?;
        write_out(score, item.score)?;
        write_u16_out(&item.target, path, capacity, length)
    })
}
