//! Frozen legacy C++ ABI 2.1 compatibility shims for Controls, Markdown, and Catalog
//! (`Tests/MigrationBaseline/M01_FoundationBaselineTests.cs`).

use std::ptr;
use std::slice;

use vnotch_core::foundation::catalog::{
    CatalogKind, CatalogQuery, MAX_CATALOG_JSON_BYTES, catalog_select, youtube_extract_api_key,
};
use vnotch_core::foundation::controls::{
    CALENDAR_CELL_WIDTH, CALENDAR_HIGHLIGHT_DIAMETER, CALENDAR_TOTAL_DAYS, ClockTickSegment,
    ElasticSliderLayoutInput, ElasticSliderMouseInput, ProgressInterpolateInput, WordClockInput,
    analog_clock_calculate_face_radius, analog_clock_compute_hand_angles,
    analog_clock_compute_ticks, calendar_center_index_from_strip_x, calendar_clamp_index,
    calendar_compute_scroll_step, calendar_highlight_x_for_index, calendar_strip_x_for_index,
    elastic_slider_compute_indicator_layout, elastic_slider_compute_metrics,
    elastic_slider_eval_mouse, highlighted_text_fill_mask_utf16, progress_format_time,
    progress_interpolate_ticks, timer_compute_adjust_ticks, timer_compute_progress,
    timer_format_remaining, timer_parse_custom_time, word_clock_format_time,
};
use vnotch_core::foundation::markdown::{
    MarkdownBoundarySummary, MarkdownWordSlice, markdown_close_stream_spans_utf16,
    markdown_reveal_prefix_utf16, markdown_scan_span_boundaries_utf16,
    markdown_scan_word_spans_utf16,
};

use super::{
    read_pod, read_slice, read_utf16_string, write_pod, write_slice_mut, write_utf16_exact,
    write_utf16_truncating,
};
use crate::abi::{VnStatus, ffi_guard};

// ---------------------------------------------------------------------------
// Frozen Packed ABI 2.1 Structs
// ---------------------------------------------------------------------------

/// Packed ABI 2.1 analog clock tick segment (`33` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnClockTickSegment {
    /// Inner endpoint X.
    pub x1: f64,
    /// Inner endpoint Y.
    pub y1: f64,
    /// Outer endpoint X.
    pub x2: f64,
    /// Outer endpoint Y.
    pub y2: f64,
    /// Non-zero for 12-hour major ticks.
    pub is_major: u8,
}

/// Packed ABI 2.1 Markdown word slice (`8` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMarkdownWordSlice {
    /// Start offset in UTF-16 code units.
    pub start: i32,
    /// Length in UTF-16 code units.
    pub length: i32,
}

/// Packed ABI 2.1 Markdown streaming boundary summary (`10` bytes).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMarkdownBoundarySummary {
    /// Non-zero if a fenced code block is unclosed.
    pub has_unclosed_fence: u8,
    /// Opening fence character (backtick or tilde).
    pub fence_char: u8,
    /// Fence delimiter count.
    pub fence_count: u8,
    /// Non-zero if inline code backticks are unclosed.
    pub has_unclosed_inline_code: u8,
    /// Inline code tick count.
    pub inline_code_ticks: u8,
    /// Non-zero if bold delimiter is unclosed.
    pub has_unclosed_bold: u8,
    /// Bold delimiter byte.
    pub bold_char: u8,
    /// Non-zero if italic delimiter is unclosed.
    pub has_unclosed_italic: u8,
    /// Italic delimiter byte.
    pub italic_char: u8,
    /// Non-zero if bold wraps italic.
    pub bold_outer: u8,
}

const _: () = assert!(size_of::<VnClockTickSegment>() == 33);
const _: () = assert!(size_of::<VnMarkdownWordSlice>() == 8);
const _: () = assert!(size_of::<VnMarkdownBoundarySummary>() == 10);

fn write_utf16_with_required(
    text: &str,
    out_buf: *mut u16,
    cap: i32,
    out_written: *mut i32,
) -> Result<(), VnStatus> {
    if out_written.is_null() || cap < 0 {
        return Err(VnStatus::InvalidArg);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let needed = i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_written` checked non-null above.
    unsafe { ptr::write(out_written, needed) };
    let cap_u = usize::try_from(cap).map_err(|_| VnStatus::InvalidArg)?;
    if units.len() > cap_u {
        return Err(VnStatus::BufferTooSmall);
    }
    if cap_u > 0 && out_buf.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    if !units.is_empty() {
        // SAFETY: `out_buf` validated non-null and `cap_u >= units.len()`.
        let dst = unsafe { slice::from_raw_parts_mut(out_buf, cap_u) };
        dst[..units.len()].copy_from_slice(&units);
        if units.len() < cap_u {
            dst[units.len()] = 0;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Word Clock, Progress & Timer ABI 2.1 Shims
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 UTF-16 word clock formatter (`vn_word_clock_format_time`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_word_clock_format_time(
    lang: *const u16,
    lang_len: i32,
    hour24: i32,
    minute: i32,
    prefix: *const u16,
    prefix_len: i32,
    oclock: *const u16,
    oclock_len: i32,
    out_buf: *mut u16,
    cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: UTF-16 slices checked for null when length > 0 inside `read_utf16_string`.
        let lang_s = unsafe { read_utf16_string(lang, lang_len) }?;
        // SAFETY: Same invariant for `prefix`.
        let pref_s = unsafe { read_utf16_string(prefix, prefix_len) }?;
        // SAFETY: Same invariant for `oclock`.
        let oc_s = unsafe { read_utf16_string(oclock, oclock_len) }?;
        let formatted = word_clock_format_time(&WordClockInput {
            lang: &lang_s,
            hour24,
            minute,
            prefix: &pref_s,
            oclock: &oc_s,
        });
        write_utf16_exact(&formatted, out_buf, cap, out_len)
    })
}

/// Legacy ABI 2.1 progress tick interpolator (`vn_progress_interpolate_ticks`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_progress_interpolate_ticks(
    last_position_ticks: i64,
    duration_ticks: i64,
    elapsed_ticks: i64,
    playback_rate: f64,
    is_playing: u8,
    is_throttled: u8,
    is_web_or_youtube: u8,
    out_display_ticks: *mut i64,
    out_ratio: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_display_ticks.is_null() || out_ratio.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (ticks, ratio) = progress_interpolate_ticks(&ProgressInterpolateInput {
            last_position_ticks,
            duration_ticks,
            elapsed_ticks,
            playback_rate,
            is_playing: is_playing != 0,
            is_throttled: is_throttled != 0,
            is_web_or_youtube: is_web_or_youtube != 0,
        });
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_display_ticks, ticks);
            ptr::write(out_ratio, ratio);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 progress UTF-16 time formatter (`vn_progress_format_time`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_progress_format_time(
    time_ticks: i64,
    out_buf: *mut u16,
    buf_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let formatted = progress_format_time(time_ticks);
        write_utf16_truncating(&formatted, out_buf, buf_cap, out_len)
    })
}

/// Legacy ABI 2.1 custom timer UTF-16 parser (`vn_timer_parse_custom_time`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_timer_parse_custom_time(
    input: *const u16,
    input_len: i32,
    out_ticks: *mut i64,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_ticks.is_null() || out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_utf16_string`.
        let text = unsafe { read_utf16_string(input, input_len) }?;
        let parsed = timer_parse_custom_time(&text);
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_ticks, parsed.unwrap_or(0));
            ptr::write(out_valid, u8::from(parsed.is_some()));
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 remaining timer UTF-16 formatter (`vn_timer_format_remaining`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_timer_format_remaining(
    remaining_ticks: i64,
    out_buf: *mut u16,
    buf_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        let formatted = timer_format_remaining(remaining_ticks);
        write_utf16_truncating(&formatted, out_buf, buf_cap, out_len)
    })
}

/// Legacy ABI 2.1 timer step adjuster (`vn_timer_compute_adjust_ticks`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_timer_compute_adjust_ticks(
    current_duration_ticks: i64,
    direction: i32,
    out_next_ticks: *mut i64,
    out_changed: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_next_ticks.is_null() || out_changed.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (next, changed) = timer_compute_adjust_ticks(current_duration_ticks, direction);
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_next_ticks, next);
            ptr::write(out_changed, u8::from(changed));
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 timer progress evaluator (`vn_timer_compute_progress`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_timer_compute_progress(
    duration_ticks: i64,
    remaining_ticks: i64,
    out_progress: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_progress.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let progress = timer_compute_progress(duration_ticks, remaining_ticks);
        // SAFETY: `out_progress` checked non-null.
        unsafe { ptr::write(out_progress, progress) };
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Calendar, Analog Clock, Elastic Slider & Highlighted Text ABI 2.1 Shims
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 calendar geometry getter (`vn_calendar_get_geometry`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_calendar_get_geometry(
    total_days: *mut i32,
    cell_width: *mut f64,
    highlight_diameter: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if total_days.is_null() || cell_width.is_null() || highlight_diameter.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: All three output pointers checked non-null above.
        unsafe {
            ptr::write(total_days, CALENDAR_TOTAL_DAYS);
            ptr::write(cell_width, CALENDAR_CELL_WIDTH);
            ptr::write(highlight_diameter, CALENDAR_HIGHLIGHT_DIAMETER);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 calendar index clamp (`vn_calendar_clamp_index`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_calendar_clamp_index(idx: i32, out_clamped: *mut i32) -> i32 {
    ffi_guard(|| {
        if out_clamped.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_clamped` checked non-null.
        unsafe { ptr::write(out_clamped, calendar_clamp_index(idx)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 calendar strip center index (`vn_calendar_center_index_from_strip_x`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_calendar_center_index_from_strip_x(
    strip_x: f64,
    out_center_idx: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_center_idx.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_center_idx` checked non-null.
        unsafe { ptr::write(out_center_idx, calendar_center_index_from_strip_x(strip_x)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 calendar highlight X (`vn_calendar_highlight_x_for_index`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_calendar_highlight_x_for_index(
    center_idx: i32,
    out_highlight_x: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_highlight_x.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_highlight_x` checked non-null.
        unsafe { ptr::write(out_highlight_x, calendar_highlight_x_for_index(center_idx)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 calendar strip X (`vn_calendar_strip_x_for_index`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_calendar_strip_x_for_index(
    center_idx: i32,
    out_strip_x: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_strip_x.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_strip_x` checked non-null.
        unsafe { ptr::write(out_strip_x, calendar_strip_x_for_index(center_idx)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 calendar wheel scroll step (`vn_calendar_compute_scroll_step`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_calendar_compute_scroll_step(
    accumulator: f64,
    delta: i32,
    current_center_idx: i32,
    out_remaining: *mut f64,
    out_new_idx: *mut i32,
    out_old_idx: *mut i32,
    out_step_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_remaining.is_null()
            || out_new_idx.is_null()
            || out_old_idx.is_null()
            || out_step_count.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        let step = calendar_compute_scroll_step(accumulator, delta, current_center_idx);
        // SAFETY: All four out pointers checked non-null above.
        unsafe {
            ptr::write(out_remaining, step.remaining);
            ptr::write(out_new_idx, step.new_idx);
            ptr::write(out_old_idx, step.old_idx);
            ptr::write(out_step_count, step.step_count);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 analog clock face radius (`vn_analog_clock_calculate_face_radius`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_analog_clock_calculate_face_radius(
    width: f64,
    height: f64,
    face_padding: f64,
    out_radius: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_radius.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_radius` checked non-null.
        unsafe {
            ptr::write(
                out_radius,
                analog_clock_calculate_face_radius(width, height, face_padding),
            );
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 analog clock hand angles (`vn_analog_clock_compute_hand_angles`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_analog_clock_compute_hand_angles(
    hour: i32,
    minute: i32,
    second: i32,
    millisecond: i32,
    out_hour_angle: *mut f64,
    out_minute_angle: *mut f64,
    out_second_angle: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_hour_angle.is_null() || out_minute_angle.is_null() || out_second_angle.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let (h, m, s) = analog_clock_compute_hand_angles(hour, minute, second, millisecond);
        // SAFETY: All three out pointers checked non-null above.
        unsafe {
            ptr::write(out_hour_angle, h);
            ptr::write(out_minute_angle, m);
            ptr::write(out_second_angle, s);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 analog clock ticks (`vn_analog_clock_compute_ticks`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_analog_clock_compute_ticks(
    center_x: f64,
    center_y: f64,
    radius: f64,
    out_segments: *mut VnClockTickSegment,
    segment_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_segments.is_null() || out_written.is_null() || segment_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        if segment_cap < 60 {
            // SAFETY: `out_written` checked non-null.
            unsafe { ptr::write(out_written, 0) };
            return Err(VnStatus::BufferTooSmall);
        }
        let mut segs = [ClockTickSegment::default(); 60];
        let _ = analog_clock_compute_ticks(center_x, center_y, radius, &mut segs)
            .map_err(|e| VnStatus::from(&e))?;
        for (idx, seg) in segs.into_iter().enumerate() {
            let packed = VnClockTickSegment {
                x1: seg.x1,
                y1: seg.y1,
                x2: seg.x2,
                y2: seg.y2,
                is_major: u8::from(seg.is_major),
            };
            // SAFETY: `out_segments` non-null with `segment_cap >= 60`; `write_unaligned` handles `Pack = 1`.
            unsafe { out_segments.add(idx).write_unaligned(packed) };
        }
        // SAFETY: `out_written` checked non-null.
        unsafe { ptr::write(out_written, 60) };
        Ok(())
    })
}

/// Legacy ABI 2.1 elastic slider metrics (`vn_elastic_slider_compute_metrics`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_elastic_slider_compute_metrics(
    value: f64,
    min_val: f64,
    max_val: f64,
    tick_freq: f64,
    out_fraction: *mut f64,
    out_effective_step: *mut f64,
    out_tick_count: *mut i32,
    out_snapped_value: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_fraction.is_null()
            || out_effective_step.is_null()
            || out_tick_count.is_null()
            || out_snapped_value.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        let metrics = elastic_slider_compute_metrics(value, min_val, max_val, tick_freq);
        // SAFETY: All four out pointers checked non-null above.
        unsafe {
            ptr::write(out_fraction, metrics.fraction);
            ptr::write(out_effective_step, metrics.effective_step);
            ptr::write(out_tick_count, metrics.tick_count);
            ptr::write(out_snapped_value, metrics.snapped_value);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 elastic slider indicator layout (`vn_elastic_slider_compute_indicator_layout`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_elastic_slider_compute_indicator_layout(
    value: f64,
    min_val: f64,
    max_val: f64,
    width: f64,
    track_edge_pad: f64,
    indicator_width: f64,
    out_target_left: *mut f64,
    out_fill_width: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_target_left.is_null() || out_fill_width.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let layout = elastic_slider_compute_indicator_layout(&ElasticSliderLayoutInput {
            value,
            min_val,
            max_val,
            width,
            track_edge_pad,
            indicator_width,
        })
        .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_target_left, layout.target_left);
            ptr::write(out_fill_width, layout.fill_width);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 elastic slider mouse evaluation (`vn_elastic_slider_eval_mouse`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_elastic_slider_eval_mouse(
    mouse_x: f64,
    width: f64,
    track_edge_pad: f64,
    min_val: f64,
    max_val: f64,
    tick_freq: f64,
    out_drag_overflow: *mut f64,
    out_clamped_fraction: *mut f64,
    out_snapped_value: *mut f64,
    out_overscroll_dir: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_drag_overflow.is_null()
            || out_clamped_fraction.is_null()
            || out_snapped_value.is_null()
            || out_overscroll_dir.is_null()
        {
            return Err(VnStatus::InvalidArg);
        }
        let eval = elastic_slider_eval_mouse(&ElasticSliderMouseInput {
            mouse_x,
            width,
            track_edge_pad,
            min_val,
            max_val,
            tick_freq,
        })
        .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_drag_overflow, eval.drag_overflow);
            ptr::write(out_clamped_fraction, eval.clamped_fraction);
            ptr::write(out_snapped_value, eval.snapped_value);
            ptr::write(out_overscroll_dir, eval.overscroll_dir);
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 highlighted text UTF-16 mask (`vn_highlighted_text_fill_mask`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_highlighted_text_fill_mask(
    text_ptr: *const u16,
    text_len: i32,
    query_ptr: *const u16,
    query_len: i32,
    out_mask: *mut u8,
    mask_cap: i32,
    out_matched: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if text_len < 0 || query_len < 0 || mask_cap < 0 || out_matched.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        if mask_cap < text_len {
            return Err(VnStatus::BufferTooSmall);
        }
        // SAFETY: Validated against `text_len`.
        let text = unsafe { read_slice(text_ptr, text_len) }?;
        // SAFETY: Validated against `query_len`.
        let query = unsafe { read_slice(query_ptr, query_len) }?;
        let mask_slice = if text_len == 0 {
            &mut []
        } else {
            // SAFETY: Validated non-null against `mask_cap >= text_len`.
            unsafe { write_slice_mut(out_mask, mask_cap) }?
        };
        let matched = highlighted_text_fill_mask_utf16(text, query, mask_slice)
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_matched` checked non-null.
        unsafe { ptr::write(out_matched, u8::from(matched)) };
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Markdown & Catalog ABI 2.1 Shims
// ---------------------------------------------------------------------------

/// Legacy ABI 2.1 Markdown word span scanner (`vn_markdown_scan_word_spans`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_markdown_scan_word_spans(
    text_ptr: *const u16,
    text_len: i32,
    out_spans: *mut VnMarkdownWordSlice,
    span_cap: i32,
    out_written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_written.is_null() || text_len < 0 || span_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated against `text_len`.
        let text = unsafe { read_slice(text_ptr, text_len) }?;
        let total = markdown_scan_word_spans_utf16(text, None);
        let total_i32 = i32::try_from(total).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_written` checked non-null.
        unsafe { ptr::write(out_written, total_i32) };
        if out_spans.is_null() {
            return if span_cap == 0 {
                Ok(())
            } else {
                Err(VnStatus::InvalidArg)
            };
        }
        let cap = usize::try_from(span_cap).map_err(|_| VnStatus::InvalidArg)?;
        if cap < total {
            return Err(VnStatus::BufferTooSmall);
        }
        let mut buf = vec![MarkdownWordSlice::default(); total];
        let _ = markdown_scan_word_spans_utf16(text, Some(&mut buf));
        for (idx, item) in buf.into_iter().enumerate() {
            // SAFETY: `out_spans` non-null with `cap >= total`; `write_unaligned` handles `Pack = 1`.
            unsafe {
                out_spans.add(idx).write_unaligned(VnMarkdownWordSlice {
                    start: item.start,
                    length: item.len,
                });
            }
        }
        Ok(())
    })
}

/// Legacy ABI 2.1 Markdown prefix reveal length (`vn_markdown_reveal_prefix`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_reveal_prefix(
    text: *const u16,
    length: i32,
    words: i32,
    end: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if end.is_null() || length < 0 || words <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated against `length`.
        let units = unsafe { read_slice(text, length) }?;
        let n_words = usize::try_from(words).map_err(|_| VnStatus::InvalidArg)?;
        let pos = markdown_reveal_prefix_utf16(units, n_words).map_err(|e| VnStatus::from(&e))?;
        let pos_i32 = i32::try_from(pos).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `end` checked non-null above.
        unsafe { ptr::write(end, pos_i32) };
        Ok(())
    })
}

/// Legacy ABI 2.1 Markdown streaming boundary scanner (`vn_markdown_scan_span_boundaries`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_scan_span_boundaries(
    text_ptr: *const u16,
    text_len: i32,
    out_summary: *mut VnMarkdownBoundarySummary,
) -> i32 {
    ffi_guard(|| {
        if out_summary.is_null() || text_len < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated against `text_len`.
        let units = unsafe { read_slice(text_ptr, text_len) }?;
        let sum = markdown_scan_span_boundaries_utf16(units);
        let packed = VnMarkdownBoundarySummary {
            has_unclosed_fence: sum.has_unclosed_fence,
            fence_char: sum.fence_char,
            fence_count: sum.fence_count,
            has_unclosed_inline_code: sum.has_unclosed_inline_code,
            inline_code_ticks: sum.inline_code_ticks,
            has_unclosed_bold: sum.has_unclosed_bold,
            bold_char: sum.bold_char,
            has_unclosed_italic: sum.has_unclosed_italic,
            italic_char: sum.italic_char,
            bold_outer: sum.bold_outer,
        };
        // SAFETY: `write_pod` handles packed unaligned output cleanly.
        unsafe { write_pod(out_summary, packed) }
    })
}

/// Legacy ABI 2.1 Markdown stream closer (`vn_ai_markdown_close_stream_spans`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_ai_markdown_close_stream_spans(
    md: *const u16,
    len: i32,
    summary: *const VnMarkdownBoundarySummary,
    out_insert_pos: *mut i32,
    out_closer: *mut u16,
    cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_insert_pos.is_null()
            || out_closer.is_null()
            || out_len.is_null()
            || len < 0
            || cap <= 0
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `summary` non-null and reads `Pack = 1`.
        let s = unsafe { read_pod(summary) }?;
        // SAFETY: Validated against `len`.
        let units = unsafe { read_slice(md, len) }?;
        // SAFETY: Output validated against `cap > 0`.
        let dst = unsafe { write_slice_mut(out_closer, cap) }?;
        let core_sum = MarkdownBoundarySummary {
            has_unclosed_fence: s.has_unclosed_fence,
            fence_char: s.fence_char,
            fence_count: s.fence_count,
            has_unclosed_inline_code: s.has_unclosed_inline_code,
            inline_code_ticks: s.inline_code_ticks,
            has_unclosed_bold: s.has_unclosed_bold,
            bold_char: s.bold_char,
            has_unclosed_italic: s.has_unclosed_italic,
            italic_char: s.italic_char,
            bold_outer: s.bold_outer,
        };
        let (insert_pos, written) = markdown_close_stream_spans_utf16(units, &core_sum, dst)
            .map_err(|e| VnStatus::from(&e))?;
        let pos_i32 = i32::try_from(insert_pos).map_err(|_| VnStatus::LimitExceeded)?;
        let len_i32 = i32::try_from(written).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: Output pointers checked non-null above.
        unsafe {
            ptr::write(out_insert_pos, pos_i32);
            ptr::write(out_len, len_i32);
        }
        Ok(())
    })
}

unsafe fn run_catalog_select(
    in_bytes: (*const u8, i32, i32, *const u8, i32, i64, i64),
    queries: (*const u16, i32, *const u16, i32, *const u16, i32),
    out_text: (*mut u16, i32, *mut i32, *mut u16, i32, *mut i32),
    out_meta: (*mut i64, *mut i32, *mut i32),
) -> Result<(), VnStatus> {
    validate_and_reset_catalog_meta_ptrs(out_text.2, out_text.5, out_meta)?;
    let (bytes, length, kind, context_bytes, context_length, target_ms, context_id) = in_bytes;
    let (title, title_length, artist_ptr, artist_length, album, album_length) = queries;
    let cat_kind = validate_catalog_select_args(
        (bytes, length, kind, context_bytes, context_length),
        out_text,
    )?;
    // SAFETY: Input buffer lengths validated up front; query strings checked by `read_utf16_string`.
    let sel = match unsafe {
        catalog_select(
            read_slice(bytes, length)?,
            cat_kind,
            &CatalogQuery {
                title: &read_utf16_string(title, title_length)?,
                artist: &read_utf16_string(artist_ptr, artist_length)?,
                album: &read_utf16_string(album, album_length)?,
                target_ms,
                context_bytes: read_slice(context_bytes, context_length)?,
                context_id,
            },
        )
    } {
        Ok(sel) => sel,
        Err(vnotch_core::VnCoreError::Failure(_)) => catalog_malformed_fallback(cat_kind),
        Err(err) => return Err(VnStatus::from(&err)),
    };
    // SAFETY: Caller guarantees non-null output pointers when valid.
    unsafe { write_catalog_shim_outputs(&sel, out_text, out_meta) }
}

fn validate_catalog_select_args(
    in_bufs: (*const u8, i32, i32, *const u8, i32),
    out_text: (*mut u16, i32, *mut i32, *mut u16, i32, *mut i32),
) -> Result<CatalogKind, VnStatus> {
    let (bytes, length, kind, context_bytes, context_length) = in_bufs;
    let (output, capacity, _, key, key_capacity, _) = out_text;
    let len_usize = usize::try_from(length).map_err(|_| VnStatus::InvalidArg)?;
    let ctx_usize = usize::try_from(context_length).map_err(|_| VnStatus::InvalidArg)?;
    if bytes.is_null()
        || len_usize == 0
        || len_usize > MAX_CATALOG_JSON_BYTES
        || ctx_usize > MAX_CATALOG_JSON_BYTES
        || (ctx_usize > 0 && context_bytes.is_null())
        || capacity < 0
        || key_capacity < 0
        || (capacity > 0 && output.is_null())
        || (key_capacity > 0 && key.is_null())
    {
        return Err(VnStatus::InvalidArg);
    }
    CatalogKind::try_from(kind).map_err(|e| VnStatus::from(&e))
}

fn validate_and_reset_catalog_meta_ptrs(
    written: *mut i32,
    key_written: *mut i32,
    out_meta: (*mut i64, *mut i32, *mut i32),
) -> Result<(), VnStatus> {
    let (numeric_id, api_code, best_score) = out_meta;
    if [written, key_written, api_code, best_score]
        .iter()
        .any(|p| p.is_null())
        || numeric_id.is_null()
    {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Output metadata pointers validated non-null above; match `CatalogParser.cpp:133`.
    unsafe {
        ptr::write(written, 0);
        ptr::write(key_written, 0);
        ptr::write(numeric_id, 0);
        ptr::write(api_code, 0);
        ptr::write(best_score, i32::MIN);
    }
    Ok(())
}

fn catalog_malformed_fallback(
    kind: CatalogKind,
) -> vnotch_core::foundation::catalog::CatalogSelection {
    vnotch_core::foundation::catalog::CatalogSelection {
        score: if matches!(
            kind,
            CatalogKind::ItunesArtists | CatalogKind::DeezerArtists
        ) {
            0
        } else {
            i32::MIN
        },
        ..Default::default()
    }
}

unsafe fn write_catalog_shim_outputs(
    sel: &vnotch_core::foundation::catalog::CatalogSelection,
    out_text: (*mut u16, i32, *mut i32, *mut u16, i32, *mut i32),
    out_meta: (*mut i64, *mut i32, *mut i32),
) -> Result<(), VnStatus> {
    let (output, capacity, written, key, key_capacity, key_written) = out_text;
    let (numeric_id, api_code, best_score) = out_meta;
    // SAFETY: Output metadata pointers validated non-null by `validate_and_reset_catalog_meta_ptrs`.
    unsafe {
        ptr::write(numeric_id, sel.id);
        ptr::write(api_code, sel.api_code);
        ptr::write(best_score, sel.score);
    }
    let r1 = write_utf16_with_required(&sel.text, output, capacity, written);
    let r2 = write_utf16_with_required(&sel.key, key, key_capacity, key_written);
    r1.and(r2)
}

/// Legacy ABI 2.1 catalog candidate selector (`vn_catalog_select_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_catalog_select_utf8(
    bytes: *const u8,
    length: i32,
    kind: i32,
    title: *const u16,
    title_length: i32,
    artist_ptr: *const u16,
    artist_length: i32,
    album: *const u16,
    album_length: i32,
    target_ms: i64,
    context_bytes: *const u8,
    context_length: i32,
    context_id: i64,
    output: *mut u16,
    capacity: i32,
    written: *mut i32,
    key: *mut u16,
    key_capacity: i32,
    key_written: *mut i32,
    numeric_id: *mut i64,
    api_code: *mut i32,
    best_score: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Caller guarantees all pointer arguments satisfy ABI 2.1 slice/out contracts.
        unsafe {
            run_catalog_select(
                (
                    bytes,
                    length,
                    kind,
                    context_bytes,
                    context_length,
                    target_ms,
                    context_id,
                ),
                (
                    title,
                    title_length,
                    artist_ptr,
                    artist_length,
                    album,
                    album_length,
                ),
                (output, capacity, written, key, key_capacity, key_written),
                (numeric_id, api_code, best_score),
            )
        }
    })
}

/// Legacy ABI 2.1 `YouTube` API key extractor (`vn_youtube_extract_api_key_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "Frozen legacy C++ ABI 2.1 shim")]
pub unsafe extern "system" fn vn_youtube_extract_api_key_utf8(
    bytes: *const u8,
    length: i32,
    output: *mut u16,
    capacity: i32,
    written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if written.is_null() || length < 0 || capacity < 0 || (capacity > 0 && output.is_null()) {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated against `length`.
        let html = unsafe { read_slice(bytes, length) }?;
        let found = youtube_extract_api_key(html).map_err(|e| VnStatus::from(&e))?;
        write_utf16_with_required(found.as_deref().unwrap_or(""), output, capacity, written)
    })
}
