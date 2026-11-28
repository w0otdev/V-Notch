//! Frozen ABI 2.1 UTF-16 compatibility shims for Calculator, Search, Ranker, Prefs, Usage, Catalog, and Layout.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::mem::size_of;

use vnotch_core::settings::search::normalize;
use vnotch_core::spotlight::ranker::PreparedRankKeys;
use vnotch_core::spotlight::{
    LayoutMargins, RankerInput, SearchSortKey, SpotlightResultKind, calculate_entrance_size,
    compare_search_keys_with, compute_preference_score, compute_usage_boost, executable_bonus,
    extract_fallback_len, has_valid_folder_syntax, is_allowed_app_history_target,
    is_path_under_folder, prepare_rank_keys, resolve_measure_width, score_prepared_keys,
    score_search_item, should_use_fallback, try_evaluate_canonical, try_normalize_search_input,
};

use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m09::shell_launcher::compare_strings_linguistic_icase;

use super::super::pods::{read_u16_lossy_string, read_u16_view, write_out, write_out_bool};

/// Frozen ABI 2.1 `VnAppRankRow` (`28` bytes, natural 4-byte alignment).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VnAppRankRow {
    /// Start offset in UTF-16 code units inside `arena`.
    pub offset: i32,
    /// Raw title length in UTF-16 code units.
    pub raw_title: i32,
    /// Normalized title length in UTF-16 code units.
    pub title: i32,
    /// Normalized subtitle length in UTF-16 code units.
    pub subtitle: i32,
    /// Normalized stem length in UTF-16 code units.
    pub stem: i32,
    /// Normalized executable filename length in UTF-16 code units.
    pub filename: i32,
    /// Precomputed executable bonus (`300` or `400`).
    pub bonus: i32,
}
const _: () = assert!(size_of::<VnAppRankRow>() == 28);

/// Frozen ABI 2.1 `VnAppRankMatch` (`16` bytes, natural 8-byte alignment).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VnAppRankMatch {
    /// Computed relevance score (`lexical + bonus`).
    pub score: f64,
    /// Matched index into `rows`.
    pub index: i32,
    /// Reserved zero padding.
    pub reserved: i32,
}
const _: () = assert!(size_of::<VnAppRankMatch>() == 16);

/// Evaluates a canonical calculator expression (`vn_calculator_try_evaluate`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_calculator_try_evaluate(
    query_ptr: *const u16,
    query_len: i32,
    out_value: *mut f64,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let query = read_u16_lossy_string(query_ptr, query_len)?;
        if let Some(v) = try_evaluate_canonical(&query) {
            write_out(out_value, v)?;
            write_out_bool(out_valid, true)
        } else {
            write_out(out_value, 0.0)?;
            write_out_bool(out_valid, false)
        }
    })
}

/// Validates and trims Spotlight query input returning UTF-16 offsets (`vn_spotlight_search_try_normalize_input`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_search_try_normalize_input(
    query_ptr: *const u16,
    query_len: i32,
    limit: i32,
    out_valid: *mut u8,
    out_start: *mut i32,
    out_len: *mut i32,
    out_limit: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let query = read_u16_lossy_string(query_ptr, query_len)?;
        let raw_units = read_u16_view(query_ptr, query_len)?;
        let Some((trimmed, clamped)) = try_normalize_search_input(&query, limit) else {
            write_out_bool(out_valid, false)?;
            write_out(out_start, 0)?;
            write_out(out_len, 0)?;
            return write_out(out_limit, 0);
        };
        let lead_ws = raw_units.iter().take_while(|&&c| u16_is_ws(c)).count();
        let trimmed_u16 = trimmed.encode_utf16().count();
        write_out_bool(out_valid, true)?;
        write_out(
            out_start,
            i32::try_from(lead_ws).map_err(|_| VnStatus::LimitExceeded)?,
        )?;
        write_out(
            out_len,
            i32::try_from(trimmed_u16).map_err(|_| VnStatus::LimitExceeded)?,
        )?;
        write_out(
            out_limit,
            i32::try_from(clamped).map_err(|_| VnStatus::LimitExceeded)?,
        )
    })
}

const fn u16_is_ws(c: u16) -> bool {
    matches!(c, 0x09..=0x0D | 0x20 | 0x85 | 0xA0 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000)
}

/// Compares two search keys with Win32 `CompareStringEx` (`vn_spotlight_search_compare_keys`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_search_compare_keys(
    lhs_score: f64,
    lhs_title_ptr: *const u16,
    lhs_title_len: i32,
    lhs_id_ptr: *const u16,
    lhs_id_len: i32,
    rhs_score: f64,
    rhs_title_ptr: *const u16,
    rhs_title_len: i32,
    rhs_id_ptr: *const u16,
    rhs_id_len: i32,
    out_cmp: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let ta = read_u16_lossy_string(lhs_title_ptr, lhs_title_len)?;
        let ia = read_u16_lossy_string(lhs_id_ptr, lhs_id_len)?;
        let tb = read_u16_lossy_string(rhs_title_ptr, rhs_title_len)?;
        let ib = read_u16_lossy_string(rhs_id_ptr, rhs_id_len)?;
        let ord = compare_search_keys_with(
            SearchSortKey {
                score: lhs_score,
                title: &ta,
                id: &ia,
            },
            SearchSortKey {
                score: rhs_score,
                title: &tb,
                id: &ib,
            },
            compare_strings_linguistic_icase,
        );
        let code = match ord {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        };
        write_out(out_cmp, code)
    })
}

/// Scores a single Spotlight search item (`vn_spotlight_ranker_score`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_ranker_score(
    display_title_ptr: *const u16,
    display_title_len: i32,
    raw_title_ptr: *const u16,
    raw_title_len: i32,
    subtitle_ptr: *const u16,
    subtitle_len: i32,
    display_subtitle_ptr: *const u16,
    display_subtitle_len: i32,
    target_ptr: *const u16,
    target_len: i32,
    kind: i32,
    query_ptr: *const u16,
    query_len: i32,
    out_score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let disp_title = read_u16_lossy_string(display_title_ptr, display_title_len)?;
        let raw_title = read_u16_lossy_string(raw_title_ptr, raw_title_len)?;
        let subtitle = read_u16_lossy_string(subtitle_ptr, subtitle_len)?;
        let disp_sub = read_u16_lossy_string(display_subtitle_ptr, display_subtitle_len)?;
        let target = read_u16_lossy_string(target_ptr, target_len)?;
        let query = read_u16_lossy_string(query_ptr, query_len)?;
        let kind_enum = SpotlightResultKind::from_i32(kind).unwrap_or(SpotlightResultKind::File);
        let score = score_search_item(
            RankerInput {
                display_title: &disp_title,
                raw_title: &raw_title,
                subtitle: &subtitle,
                display_subtitle: &disp_sub,
                target: &target,
                kind: kind_enum,
            },
            &query,
        );
        write_out(out_score, score)
    })
}

/// Prepares and normalizes an application entry into UTF-16 `buffer` (`vn_spotlight_prepare_app`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_prepare_app(
    display_ptr: *const u16,
    display_len: i32,
    raw_ptr: *const u16,
    raw_len: i32,
    subtitle_ptr: *const u16,
    subtitle_len: i32,
    target_ptr: *const u16,
    target_len: i32,
    buffer: *mut u16,
    capacity: i32,
    out_row: *mut VnAppRankRow,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if capacity < 0 || (capacity > 0 && (buffer.is_null() || !buffer.is_aligned())) {
            return Err(VnStatus::InvalidArg);
        }
        write_out(out_row, VnAppRankRow::default())?;
        write_out(out_written, 0)?;
        let display = read_u16_lossy_string(display_ptr, display_len)?;
        let raw = read_u16_lossy_string(raw_ptr, raw_len)?;
        let raw_units = read_u16_view(raw_ptr, raw_len)?;
        let subtitle = read_u16_lossy_string(subtitle_ptr, subtitle_len)?;
        let target = read_u16_lossy_string(target_ptr, target_len)?;
        let keys = prepare_rank_keys(
            &display,
            &subtitle,
            &target,
            SpotlightResultKind::Application,
        );
        write_prepared_app_arena(
            raw_units,
            &keys,
            executable_bonus(&raw, &target),
            buffer,
            capacity,
            out_row,
            out_written,
        )
    })
}

fn write_prepared_app_arena(
    raw_units: &[u16],
    keys: &PreparedRankKeys,
    bonus: i32,
    buffer: *mut u16,
    capacity: i32,
    out_row: *mut VnAppRankRow,
    out_written: *mut i32,
) -> Result<(), VnStatus> {
    let t_u16: Vec<u16> = keys.title.encode_utf16().collect();
    let s_u16: Vec<u16> = keys.subtitle.encode_utf16().collect();
    let m_u16: Vec<u16> = keys.stem.encode_utf16().collect();
    let f_u16: Vec<u16> = keys.filename.encode_utf16().collect();
    let total = raw_units.len() + t_u16.len() + s_u16.len() + m_u16.len() + f_u16.len();
    let total_i32 = i32::try_from(total).map_err(|_| VnStatus::Fail)?;
    write_out(out_written, total_i32)?;
    if capacity < total_i32 {
        return Err(VnStatus::BufferTooSmall);
    }
    let mut pos = 0usize;
    for slice in [raw_units, &t_u16, &s_u16, &m_u16, &f_u16] {
        if !slice.is_empty() {
            // SAFETY: `buffer` has `capacity >= total` writable UTF-16 elements.
            unsafe { std::ptr::copy_nonoverlapping(slice.as_ptr(), buffer.add(pos), slice.len()) };
            pos += slice.len();
        }
    }
    write_out(
        out_row,
        VnAppRankRow {
            offset: 0,
            raw_title: i32::try_from(raw_units.len()).map_err(|_| VnStatus::Fail)?,
            title: i32::try_from(t_u16.len()).map_err(|_| VnStatus::Fail)?,
            subtitle: i32::try_from(s_u16.len()).map_err(|_| VnStatus::Fail)?,
            stem: i32::try_from(m_u16.len()).map_err(|_| VnStatus::Fail)?,
            filename: i32::try_from(f_u16.len()).map_err(|_| VnStatus::Fail)?,
            bonus,
        },
    )
}

/// Ranks pre-prepared UTF-16 application rows (`vn_spotlight_rank_apps`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_rank_apps(
    rows: *const VnAppRankRow,
    count: i32,
    arena: *const u16,
    arena_len: i32,
    query: *const u16,
    query_len: i32,
    matches: *mut VnAppRankMatch,
    limit: i32,
    out_found: *mut i32,
) -> i32 {
    ffi_guard(|| {
        write_out(out_found, 0)?;
        if count < 0 || limit < 0 || (limit > 0 && (matches.is_null() || !matches.is_aligned())) {
            return Err(VnStatus::InvalidArg);
        }
        let row_slice = read_row_slice(rows, count)?;
        let arena_slice = read_u16_view(arena, arena_len)?;
        let norm_q = normalize(&read_u16_lossy_string(query, query_len)?, None);
        if limit == 0 || norm_q.is_empty() {
            return Ok(());
        }
        rank_app_rows_into(
            row_slice,
            arena_slice,
            &norm_q,
            matches,
            usize::try_from(limit).map_err(|_| VnStatus::InvalidArg)?,
            out_found,
        )
    })
}

fn read_row_slice<'a>(
    rows: *const VnAppRankRow,
    count: i32,
) -> Result<&'a [VnAppRankRow], VnStatus> {
    if count == 0 {
        return Ok(&[]);
    }
    if rows.is_null() || !rows.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    let n = usize::try_from(count).map_err(|_| VnStatus::InvalidArg)?;
    // SAFETY: Caller supplies `count` valid aligned `VnAppRankRow` elements.
    Ok(unsafe { std::slice::from_raw_parts(rows, n) })
}

struct LegacyAppMatch<'a> {
    score: f64,
    raw_title: &'a [u16],
    index: usize,
}

impl PartialEq for LegacyAppMatch<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && self.score.to_bits() == other.score.to_bits()
    }
}

impl Eq for LegacyAppMatch<'_> {}

impl PartialOrd for LegacyAppMatch<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for LegacyAppMatch<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        // Max-heap keeps the *worst* element at the top for O(log k) top-K pruning.
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| {
                let ta = String::from_utf16_lossy(self.raw_title);
                let tb = String::from_utf16_lossy(other.raw_title);
                compare_strings_linguistic_icase(&tb, &ta)
            })
            .then_with(|| other.index.cmp(&self.index))
    }
}

fn rank_app_rows_into(
    rows: &[VnAppRankRow],
    arena: &[u16],
    norm_q: &str,
    out_matches: *mut VnAppRankMatch,
    limit: usize,
    out_found: *mut i32,
) -> Result<(), VnStatus> {
    let mut heap = BinaryHeap::with_capacity(limit + 1);
    for (idx, row) in rows.iter().enumerate() {
        let (raw_slice, keys) = extract_row_fields(arena, row)?;
        let score = score_prepared_keys(&keys, norm_q);
        if score <= 0.0 {
            continue;
        }
        let item = LegacyAppMatch {
            score: score + f64::from(row.bonus),
            raw_title: raw_slice,
            index: idx,
        };
        if heap.len() < limit {
            heap.push(item);
        } else if let Some(mut top) = heap.peek_mut()
            && item < *top
        {
            *top = item;
        }
    }
    let sorted = heap.into_sorted_vec();
    let kept = sorted.len();
    for (i, m) in sorted.into_iter().enumerate() {
        let pod = VnAppRankMatch {
            score: m.score,
            index: i32::try_from(m.index).map_err(|_| VnStatus::LimitExceeded)?,
            reserved: 0,
        };
        // SAFETY: `out_matches` has capacity `limit >= kept`.
        unsafe { out_matches.add(i).write(pod) };
    }
    write_out(
        out_found,
        i32::try_from(kept).map_err(|_| VnStatus::LimitExceeded)?,
    )
}

fn extract_row_fields<'a>(
    arena: &'a [u16],
    row: &VnAppRankRow,
) -> Result<(&'a [u16], PreparedRankKeys), VnStatus> {
    let vals = [
        row.offset,
        row.raw_title,
        row.title,
        row.subtitle,
        row.stem,
        row.filename,
    ];
    if vals.iter().any(|&v| v < 0) {
        return Err(VnStatus::InvalidArg);
    }
    let start = usize::try_from(row.offset).map_err(|_| VnStatus::InvalidArg)?;
    let lens = [
        row.raw_title,
        row.title,
        row.subtitle,
        row.stem,
        row.filename,
    ]
    .map(|v| usize::try_from(v).unwrap_or(0));
    let total: usize = lens.iter().sum();
    let end = start.checked_add(total).ok_or(VnStatus::InvalidArg)?;
    if end > arena.len() {
        return Err(VnStatus::InvalidArg);
    }
    let mut pos = start;
    let take_u16 = |p: &mut usize, n: usize| -> &'a [u16] {
        let s = &arena[*p..*p + n];
        *p += n;
        s
    };
    let raw_slice = take_u16(&mut pos, lens[0]);
    let keys = PreparedRankKeys {
        title: String::from_utf16_lossy(take_u16(&mut pos, lens[1])),
        subtitle: String::from_utf16_lossy(take_u16(&mut pos, lens[2])),
        stem: String::from_utf16_lossy(take_u16(&mut pos, lens[3])),
        filename: String::from_utf16_lossy(take_u16(&mut pos, lens[4])),
    };
    Ok((raw_slice, keys))
}

/// Validates excluded folder syntax (`vn_spotlight_prefs_has_valid_folder_syntax`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_prefs_has_valid_folder_syntax(
    folder_ptr: *const u16,
    folder_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let folder = read_u16_lossy_string(folder_ptr, folder_len)?;
        write_out_bool(out_valid, has_valid_folder_syntax(&folder))
    })
}

/// Checks whether `path` is under `folder` (`vn_spotlight_prefs_is_path_under_folder`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_prefs_is_path_under_folder(
    path_ptr: *const u16,
    path_len: i32,
    folder_ptr: *const u16,
    folder_len: i32,
    out_is_under: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let path = read_u16_lossy_string(path_ptr, path_len)?;
        let folder = read_u16_lossy_string(folder_ptr, folder_len)?;
        write_out_bool(out_is_under, is_path_under_folder(&path, &folder))
    })
}

/// Computes Spotlight preference score boost (`vn_spotlight_prefs_compute_score`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_prefs_compute_score(
    base_score: f64,
    query_ptr: *const u16,
    query_len: i32,
    alias_ptr: *const u16,
    alias_len: i32,
    is_pinned: u8,
    out_score: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let query = normalize(&read_u16_lossy_string(query_ptr, query_len)?, None);
        let alias = normalize(&read_u16_lossy_string(alias_ptr, alias_len)?, None);
        write_out(
            out_score,
            compute_preference_score(base_score, &query, &alias, is_pinned != 0),
        )
    })
}

/// Computes decayed usage history score boost (`vn_spotlight_usage_compute_boost`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_usage_compute_boost(
    count: i32,
    last_launched_utc_ticks: i64,
    now_utc_ticks: i64,
    remembered: u8,
    out_boost: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let boost = compute_usage_boost(
            count,
            last_launched_utc_ticks,
            now_utc_ticks,
            remembered != 0,
        );
        write_out(out_boost, boost)
    })
}

/// Validates whether an app history target lives under Start Menu roots or `shell:AppsFolder` (`vn_spotlight_usage_is_allowed_app_history_target`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_usage_is_allowed_app_history_target(
    target_ptr: *const u16,
    target_len: i32,
    start_menu_ptr: *const u16,
    start_menu_len: i32,
    common_start_menu_ptr: *const u16,
    common_start_menu_len: i32,
    out_allowed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let target = read_u16_lossy_string(target_ptr, target_len)?;
        let sm = read_u16_lossy_string(start_menu_ptr, start_menu_len)?;
        let csm = read_u16_lossy_string(common_start_menu_ptr, common_start_menu_len)?;
        write_out_bool(
            out_allowed,
            is_allowed_app_history_target(&target, &sm, &csm),
        )
    })
}

/// Extracts fallback label prefix length (`vn_spotlight_system_catalog_extract_fallback_len`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_system_catalog_extract_fallback_len(
    keywords_ptr: *const u16,
    keywords_len: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let kw = read_u16_lossy_string(keywords_ptr, keywords_len)?;
        let prefix = &kw[..extract_fallback_len(&kw)];
        let u16_len = i32::try_from(prefix.encode_utf16().count()).map_err(|_| VnStatus::Fail)?;
        write_out(out_len, u16_len)
    })
}

/// Determines whether localized string matches its key (`vn_spotlight_system_catalog_should_use_fallback`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_system_catalog_should_use_fallback(
    text_ptr: *const u16,
    text_len: i32,
    key_ptr: *const u16,
    key_len: i32,
    out_use_fallback: *mut u8,
) -> i32 {
    ffi_guard(|| {
        let text = read_u16_lossy_string(text_ptr, text_len)?;
        let key = read_u16_lossy_string(key_ptr, key_len)?;
        write_out_bool(out_use_fallback, should_use_fallback(&text, &key))
    })
}

/// Resolves Spotlight panel measure width (`vn_spotlight_layout_resolve_measure_width`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_layout_resolve_measure_width(
    actual_width: f64,
    configured_width: f64,
    out_width: *mut f64,
) -> i32 {
    ffi_guard(|| {
        write_out(
            out_width,
            resolve_measure_width(actual_width, configured_width),
        )
    })
}

/// Calculates Spotlight entrance size (`vn_spotlight_layout_calculate_entrance_size`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_spotlight_layout_calculate_entrance_size(
    measure_width: f64,
    desired_height: f64,
    actual_height: f64,
    margin_left: f64,
    margin_top: f64,
    margin_right: f64,
    margin_bottom: f64,
    out_width: *mut f64,
    out_height: *mut f64,
) -> i32 {
    ffi_guard(|| {
        let margins = LayoutMargins {
            left: margin_left,
            top: margin_top,
            right: margin_right,
            bottom: margin_bottom,
        };
        let (w, h) = calculate_entrance_size(measure_width, desired_height, actual_height, margins);
        write_out(out_width, w)?;
        write_out(out_height, h)
    })
}
