//! M01 Foundation C ABI 2.2 exports.

#[path = "m01_v2_motion.rs"]
mod v2_motion;

pub use v2_motion::*;

use std::ptr::{self, NonNull};
use std::slice;

use parking_lot::Mutex;
use vnotch_core::foundation::catalog::catalog_select_json_bytes;
use vnotch_core::foundation::markdown::{
    MarkdownBoundarySummary, MarkdownOptions, MarkdownWordSlice, markdown_build_ir,
    markdown_close_stream_spans_utf16, markdown_plain_preview, markdown_reveal_prefix_utf16,
    markdown_scan_span_boundaries_utf8, markdown_scan_word_spans_utf8, markdown_stream_step_utf8,
};
use vnotch_core::foundation::math::{bezier_samples, karaoke_progress};
use vnotch_core::foundation::numberflow::{
    NumberFlowKind, NumberFlowPart, number_flow_destination, number_flow_split_into,
};
use vnotch_core::foundation::orb::{
    ORB_DOT_CAPACITY, OrbDot, OrbFrameKind, OrbSequence, orb_agent_transition_ease, orb_write_frame,
};
use vnotch_core::foundation::visualizer::{
    VisualizerMorphInput, VisualizerStepInput, visualizer_compute_morph_quads, visualizer_step_bars,
};

use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::handles::HandleRegistry;

static ORB_SEQUENCES: HandleRegistry<Mutex<OrbSequence>> = HandleRegistry::new();

// ---------------------------------------------------------------------------
// ABI 2.2 Naturally Aligned #[repr(C)] PODs & Request Structs
// ---------------------------------------------------------------------------

/// Request POD for `vn_foundation_bezier_samples` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnBezierSamplesRequest {
    /// First cubic-bezier control point X.
    pub p1: f64,
    /// Second cubic-bezier control point X.
    pub p2: f64,
    /// Number of equal intervals (`intervals + 1` output samples).
    pub intervals: i32,
    /// Capacity of `out_values` in `f64` elements.
    pub cap: i32,
}

/// Request POD for `vn_foundation_karaoke_progress` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnKaraokeProgressRequest {
    /// Current playback position.
    pub pos: f64,
    /// Pointer to `count` word start positions.
    pub starts: *const f64,
    /// Pointer to `count` word end positions.
    pub ends: *const f64,
    /// Number of word intervals.
    pub count: i32,
    /// Explicit alignment padding (`0`).
    pub pad0: i32,
}

/// Projected 2D orb dot POD (`size_of == 48`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnOrbDotPod {
    /// X coordinate in DIPs.
    pub x: f64,
    /// Y coordinate in DIPs.
    pub y: f64,
    /// Z depth coordinate.
    pub z: f64,
    /// Dot radius in DIPs.
    pub radius: f64,
    /// Ink darkness `[0.0, 1.0]`.
    pub ink: f64,
    /// Dot opacity `[0.0, 1.0]`.
    pub alpha: f64,
}

/// Request POD for `vn_orb_write_frame` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnOrbFrameRequest {
    /// Orb state (`0=Working..6=AgentSolving`).
    pub state: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
    /// Canvas size in DIPs.
    pub size: f64,
    /// Elapsed animation time in seconds.
    pub seconds: f64,
}

/// `NumberFlow` part token POD (`size_of == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnNumberFlowPartPod {
    /// Token kind (`0=Static, 1=Integer, 2=Fraction, 3=Separator`).
    pub kind: u8,
    /// Digit wheel radix (`6` or `10`).
    pub radix: u8,
    /// Digit value `0..=9` or `-1` if non-digit.
    pub digit: i8,
    /// Directional trend `-1`, `0`, or `+1`.
    pub trend: i8,
    /// Number group index.
    pub group: u16,
    /// Place-value or sub-index slot.
    pub slot: u16,
    /// UTF-16 code unit offset in input text.
    pub char_index: i32,
    /// Unicode scalar value.
    pub codepoint: u32,
}

/// Request POD for `vn_number_flow_split_utf8` (`size_of == 32`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnNumberFlowSplitRequest {
    /// UTF-8 current text pointer.
    pub text: *const u8,
    /// UTF-8 previous text pointer.
    pub prev: *const u8,
    /// Byte length of `text`.
    pub text_len: u32,
    /// Byte length of `prev`.
    pub prev_len: u32,
    /// Decimal separator Unicode scalar codepoint (e.g., `'.' as u32`).
    pub decimal_sep_codepoint: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}

/// Request POD for `vn_number_flow_destination` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnNumberFlowDestRequest {
    /// Current wheel value.
    pub current: f64,
    /// Target digit.
    pub digit: i32,
    /// Trend (`-1`, `0`, `+1`).
    pub trend: i32,
    /// Radix (`6` or `10`).
    pub radix: i32,
    /// Explicit alignment padding (`0`).
    pub pad0: i32,
}

/// Request POD for `vn_markdown_stream_step_utf8` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMarkdownStreamStepRequest {
    /// UTF-8 tail Markdown pointer.
    pub tail_md: *const u8,
    /// Byte length of `tail_md`.
    pub tail_len: u32,
    /// Number of words to reveal per step.
    pub reveal_words: u32,
    /// Option flags (`bit0=https_only, bit1=soft_break_as_space, bit2=stream_close_spans`).
    pub flags: u32,
    /// Explicit alignment padding (`0`).
    pub pad0: u32,
}

/// Output POD for `vn_markdown_stream_step_utf8` (`size_of == 24`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMarkdownStreamStepOut {
    /// Bytes revealed inside `tail_md`.
    pub revealed_bytes: u32,
    /// Prefix bytes safe to commit permanently.
    pub commit_bytes: u32,
    /// `postcard`-encoded IR bytes (freed via `vn_free_bytes`).
    pub postcard_ir: VnOwnedBytes,
}

/// Naturally aligned UTF-8 word span (`size_of == 8`, `align_of == 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnMarkdownWordSliceV2 {
    /// Start byte offset in UTF-8 input.
    pub start: i32,
    /// Byte length including trailing whitespace.
    pub len: i32,
}

/// Caller-supplied span buffer descriptor for `vn_markdown_scan_word_spans_utf8_v2` (`size_of == 16`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMarkdownWordSpansOutV2 {
    /// Caller buffer for word spans (nullable when `cap == 0`).
    pub spans: *mut VnMarkdownWordSliceV2,
    /// Element capacity of `spans`.
    pub cap: u32,
    /// Total word spans scanned (written before `BufferTooSmall`).
    pub written: u32,
}

/// Naturally aligned Markdown boundary summary (`size_of == 12`, `align_of == 1`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnMarkdownBoundarySummaryV2 {
    /// Non-zero when a fenced code block is open.
    pub has_unclosed_fence: u8,
    /// Fence delimiter byte.
    pub fence_char: u8,
    /// Fence delimiter count.
    pub fence_count: u8,
    /// Non-zero when inline code backticks are open.
    pub has_unclosed_inline_code: u8,
    /// Number of inline code ticks.
    pub inline_code_ticks: u8,
    /// Non-zero when bold (`**`/`__`) is open.
    pub has_unclosed_bold: u8,
    /// Bold delimiter byte.
    pub bold_char: u8,
    /// Non-zero when italic (`*`/`_`) is open.
    pub has_unclosed_italic: u8,
    /// Italic delimiter byte.
    pub italic_char: u8,
    /// Non-zero when bold was opened before italic.
    pub bold_outer: u8,
    /// Explicit tail alignment padding (`0`).
    pub reserved: [u8; 2],
}

/// Request POD for `vn_ai_markdown_close_stream_spans_v2` (`size_of == 24`, `align_of == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMarkdownCloseSpansRequest {
    /// UTF-16 Markdown code units pointer (`nullable` when `len == 0`).
    pub md: *const u16,
    /// Number of UTF-16 code units in `md`.
    pub len: i32,
    /// Streaming boundary summary from `vn_markdown_scan_span_boundaries_utf8_v2`.
    pub summary: VnMarkdownBoundarySummaryV2,
}

/// Output POD for `vn_ai_markdown_close_stream_spans_v2` (`size_of == 8`, `align_of == 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnMarkdownCloseSpansOut {
    /// UTF-16 insertion offset inside `md`.
    pub insert_pos: i32,
    /// Number of UTF-16 code units written into `out_closer`.
    pub written_len: i32,
}

/// Request POD for `vn_visualizer_step_v2` (`size_of == 80`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVisualizerStepRequest {
    /// Pointer to `bar_count` current heights (`nullable`).
    pub current_heights: *const f64,
    /// Pointer to `bar_count` smoothed heights (`nullable`).
    pub smoothed_heights: *const f64,
    /// Pointer to `bar_count` draw heights (`nullable`).
    pub draw_heights: *const f64,
    /// Canvas width in DIPs.
    pub width: f64,
    /// Canvas height in DIPs.
    pub height: f64,
    /// Horizontal DPI scale factor.
    pub dpi_scale_x: f64,
    /// Vertical DPI scale factor.
    pub dpi_scale_y: f64,
    /// Current opacity `[0.0, 1.0]`.
    pub current_opacity: f64,
    /// Icon morph blend `[0.0, 1.0]`.
    pub icon_mix: f64,
    /// Number of visualizer bars.
    pub bar_count: i32,
    /// Explicit alignment padding (`0`).
    pub pad0: i32,
}

/// Output POD for `vn_visualizer_step_v2` (`size_of == 40`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnVisualizerStepOut {
    /// Bar corner radius in DIPs.
    pub corner_radius: f64,
    /// Interpolated frame opacity.
    pub frame_opacity: f64,
    /// Icon morph layer opacity.
    pub morph_opacity: f64,
    /// Bars layer opacity.
    pub bars_opacity: f64,
    /// Non-zero if smoothed heights settled.
    pub draw_settled: u8,
    /// Explicit tail padding.
    pub reserved: [u8; 7],
}

/// Request POD for `vn_visualizer_morph_quads_v2` (`size_of == 48`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnVisualizerMorphRequest {
    /// Canvas width in DIPs.
    pub width: f64,
    /// Canvas height in DIPs.
    pub height: f64,
    /// Play triangle morph mix `[0.0, 1.0]`.
    pub play_mix: f64,
    /// Checkmark morph mix `[0.0, 1.0]`.
    pub check_mix: f64,
    /// Overall icon morph mix `[0.0, 1.0]`.
    pub icon_mix: f64,
    /// Number of visualizer bars.
    pub bar_count: i32,
    /// Output capacity in `f64` elements (`>= bar_count * 8`).
    pub out_cap_doubles: i32,
}

const _: () = assert!(size_of::<VnBezierSamplesRequest>() == 24);
const _: () = assert!(size_of::<VnKaraokeProgressRequest>() == 32);
const _: () = assert!(size_of::<VnOrbDotPod>() == 48);
const _: () = assert!(size_of::<VnOrbFrameRequest>() == 24);
const _: () = assert!(size_of::<VnNumberFlowPartPod>() == 16);
const _: () = assert!(size_of::<VnNumberFlowSplitRequest>() == 32);
const _: () = assert!(size_of::<VnNumberFlowDestRequest>() == 24);
const _: () = assert!(size_of::<VnMarkdownStreamStepRequest>() == 24);
const _: () = assert!(size_of::<VnMarkdownStreamStepOut>() == 24);
const _: () =
    assert!(size_of::<VnMarkdownWordSliceV2>() == 8 && align_of::<VnMarkdownWordSliceV2>() == 4);
const _: () = assert!(
    size_of::<VnMarkdownWordSpansOutV2>() == 16 && align_of::<VnMarkdownWordSpansOutV2>() == 8
);
const _: () = assert!(
    size_of::<VnMarkdownBoundarySummaryV2>() == 12
        && align_of::<VnMarkdownBoundarySummaryV2>() == 1
);
const _: () = assert!(
    size_of::<VnMarkdownCloseSpansRequest>() == 24
        && align_of::<VnMarkdownCloseSpansRequest>() == 8
);
const _: () = assert!(
    size_of::<VnMarkdownCloseSpansOut>() == 8 && align_of::<VnMarkdownCloseSpansOut>() == 4
);
const _: () = assert!(size_of::<VnVisualizerStepRequest>() == 80);
const _: () = assert!(size_of::<VnVisualizerStepOut>() == 40);
const _: () = assert!(size_of::<VnVisualizerMorphRequest>() == 48);

// ---------------------------------------------------------------------------
// Internal Pointer / Slice Validation Helpers
// ---------------------------------------------------------------------------

pub(super) unsafe fn read_pod<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `ptr` points to a readable, initialized `T` for the FFI call.
    Ok(unsafe { ptr.read_unaligned() })
}

pub(super) unsafe fn write_pod<T: Copy>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `ptr` points to writable memory of size `size_of::<T>()`.
    unsafe { ptr.write_unaligned(value) };
    Ok(())
}

pub(super) unsafe fn read_slice<'a, T>(ptr: *const T, len: i32) -> Result<&'a [T], VnStatus> {
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    if count == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `[ptr, ptr + count)` is valid and properly aligned for reads.
    Ok(unsafe { slice::from_raw_parts(ptr, count) })
}

pub(super) unsafe fn read_slice_u32<'a, T>(ptr: *const T, len: u32) -> Result<&'a [T], VnStatus> {
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    if count == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `[ptr, ptr + count)` is valid for reads.
    Ok(unsafe { slice::from_raw_parts(ptr, count) })
}

pub(super) unsafe fn write_slice_mut<'a, T>(
    ptr: *mut T,
    len: i32,
) -> Result<&'a mut [T], VnStatus> {
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    if count == 0 {
        return Ok(&mut []);
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `[ptr, ptr + count)` is exclusively writable and properly aligned.
    Ok(unsafe { slice::from_raw_parts_mut(ptr, count) })
}

pub(super) unsafe fn read_utf8<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    // SAFETY: `read_slice_u32` enforces non-null when `len > 0`.
    let bytes = unsafe { read_slice_u32(ptr, len) }?;
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

pub(super) fn write_utf8_exact(
    text: &str,
    out_buf: *mut u8,
    cap: u32,
    out_len: *mut u32,
) -> Result<(), VnStatus> {
    if out_len.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let needed = u32::try_from(text.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` checked non-null above.
    unsafe { ptr::write(out_len, needed) };
    if cap < needed {
        return Err(VnStatus::BufferTooSmall);
    }
    if text.is_empty() {
        return Ok(());
    }
    if out_buf.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_buf` is non-null and `cap >= needed`, so `[out_buf, out_buf + needed)` is writable.
    unsafe { ptr::copy_nonoverlapping(text.as_ptr(), out_buf, text.len()) };
    Ok(())
}

fn os_random_seed() -> Result<i32, VnStatus> {
    #[cfg(miri)]
    {
        Ok(0x564E_0420)
    }
    #[cfg(not(miri))]
    {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };
        let mut buf = [0u8; 4];
        // SAFETY: Passing `NULL` algorithm handle with `BCRYPT_USE_SYSTEM_PREFERRED_RNG` and a 4-byte stack buffer.
        let status = unsafe {
            BCryptGenRandom(
                ptr::null_mut(),
                buf.as_mut_ptr(),
                4,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status != 0 {
            return Err(VnStatus::Fail);
        }
        Ok(i32::from_le_bytes(buf))
    }
}

// ---------------------------------------------------------------------------
// ABI 2.2 Foundation Math, Orb, NumberFlow, Markdown, Catalog & Visualizer
// ---------------------------------------------------------------------------

/// Computes cubic-bezier easing LUT (`vn_foundation_bezier_samples`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_foundation_bezier_samples(
    req: *const VnBezierSamplesRequest,
    out_values: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req` non-null and reads initialized struct.
        let r = unsafe { read_pod(req) }?;
        if r.intervals <= 0 || out_values.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let intervals = usize::try_from(r.intervals).map_err(|_| VnStatus::InvalidArg)?;
        let cap = usize::try_from(r.cap).map_err(|_| VnStatus::InvalidArg)?;
        if cap <= intervals {
            return Err(VnStatus::BufferTooSmall);
        }
        // SAFETY: `out_values` checked non-null and has at least `cap` f64 elements.
        let dst = unsafe { slice::from_raw_parts_mut(out_values, cap) };
        bezier_samples(r.p1, r.p2, intervals, dst).map_err(|e| VnStatus::from(&e))
    })
}

/// Computes per-word karaoke progress (`vn_foundation_karaoke_progress`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_foundation_karaoke_progress(
    req: *const VnKaraokeProgressRequest,
    out_progress: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req` non-null.
        let r = unsafe { read_pod(req) }?;
        if r.count <= 0 || r.starts.is_null() || r.ends.is_null() || out_progress.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Pointers checked non-null above for `r.count > 0`.
        let starts = unsafe { read_slice(r.starts, r.count) }?;
        // SAFETY: Pointers checked non-null above for `r.count > 0`.
        let ends = unsafe { read_slice(r.ends, r.count) }?;
        // SAFETY: Pointer checked non-null above for `r.count > 0`.
        let dst = unsafe { write_slice_mut(out_progress, r.count) }?;
        karaoke_progress(r.pos, starts, ends, dst).map_err(|e| VnStatus::from(&e))
    })
}

/// Writes one Thinking/Agent orb dot frame (`vn_orb_write_frame`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_orb_write_frame(
    req: *const VnOrbFrameRequest,
    out_dots: *mut VnOrbDotPod,
    dot_cap: i32,
    out_count: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_count.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_count` checked non-null above; zero stale output on error.
        unsafe { ptr::write(out_count, 0) };
        if dot_cap < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req` non-null.
        let r = unsafe { read_pod(req) }?;
        let kind = OrbFrameKind::try_from(r.state).map_err(|e| VnStatus::from(&e))?;
        let mut scratch = [OrbDot::default(); ORB_DOT_CAPACITY];
        let count = orb_write_frame(kind, r.size, r.seconds, &mut scratch)
            .map_err(|e| VnStatus::from(&e))?;
        let needed = i32::try_from(count).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_count` checked non-null above.
        unsafe { ptr::write(out_count, needed) };
        if dot_cap < needed {
            return Err(VnStatus::BufferTooSmall);
        }
        // SAFETY: `dot_cap >= needed == count`; helper checks `out_dots` when non-empty.
        unsafe { write_orb_dots_out(&scratch[..count], out_dots) }
    })
}

unsafe fn write_orb_dots_out(src: &[OrbDot], out_dots: *mut VnOrbDotPod) -> Result<(), VnStatus> {
    if src.is_empty() {
        return Ok(());
    }
    if out_dots.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `out_dots` is non-null and caller provided `dot_cap >= src.len()` writable entries.
    let dst = unsafe { slice::from_raw_parts_mut(out_dots, src.len()) };
    for (slot, dot) in dst.iter_mut().zip(src) {
        *slot = VnOrbDotPod {
            x: dot.x,
            y: dot.y,
            z: dot.z,
            radius: dot.radius,
            ink: dot.ink,
            alpha: dot.alpha,
        };
    }
    Ok(())
}

/// Evaluates Agent orb morph transition easing (`vn_orb_agent_transition_ease`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_orb_agent_transition_ease(
    progress: f64,
    out_eased: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_eased.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_eased` checked non-null above.
        unsafe { ptr::write(out_eased, orb_agent_transition_ease(progress)) };
        Ok(())
    })
}

/// Creates a stateful shuffled-bag orb sequence handle (`vn_orb_sequence_create`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_orb_sequence_create(
    has_seed: u8,
    seed: i32,
    out_handle: *mut i64,
) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let seq = if has_seed != 0 {
            OrbSequence::with_dotnet_seed(seed)
        } else {
            OrbSequence::with_dotnet_seed(os_random_seed()?)
        };
        let handle = ORB_SEQUENCES
            .insert(Mutex::new(seq))
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` checked non-null above.
        unsafe { ptr::write(out_handle, handle) };
        Ok(())
    })
}

/// Clones an existing orb sequence handle (`vn_orb_sequence_clone`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_orb_sequence_clone(handle: i64, out_handle: *mut i64) -> i32 {
    ffi_guard(|| {
        if out_handle.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(seq) = ORB_SEQUENCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let cloned = seq.lock().clone();
        let new_handle = ORB_SEQUENCES
            .insert(Mutex::new(cloned))
            .map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_handle` checked non-null above.
        unsafe { ptr::write(out_handle, new_handle) };
        Ok(())
    })
}

/// Advances the orb sequence and returns the next state code (`vn_orb_sequence_next`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_orb_sequence_next(handle: i64, out_state: *mut u32) -> i32 {
    ffi_guard(|| {
        if out_state.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let Some(seq) = ORB_SEQUENCES.acquire(handle) else {
            return Err(VnStatus::InvalidArg);
        };
        let state = seq.lock().next_state() as u32;
        // SAFETY: `out_state` checked non-null above.
        unsafe { ptr::write(out_state, state) };
        Ok(())
    })
}

/// Destroys an orb sequence handle (`vn_orb_sequence_destroy`).
#[unsafe(no_mangle)]
pub extern "system" fn vn_orb_sequence_destroy(handle: i64) -> i32 {
    ffi_guard(|| {
        if ORB_SEQUENCES.remove(handle) {
            Ok(())
        } else {
            Err(VnStatus::InvalidArg)
        }
    })
}

const NUMBER_FLOW_STACK_CAP: usize = 64;

const EMPTY_NF_PART: NumberFlowPart = NumberFlowPart {
    kind: NumberFlowKind::Static,
    radix: 10,
    digit: -1,
    trend: 0,
    group: 0,
    slot: 0,
    char_index: 0,
    codepoint: '\0',
};

/// Tokenizes `NumberFlow` UTF-8 text against `prev` (`vn_number_flow_split_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_number_flow_split_utf8(
    req: *const VnNumberFlowSplitRequest,
    out_parts: *mut VnNumberFlowPartPod,
    cap: u32,
    out_count: *mut u32,
) -> i32 {
    ffi_guard(|| {
        if out_count.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req` non-null.
        let r = unsafe { read_pod(req) }?;
        let sep = char::from_u32(r.decimal_sep_codepoint).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: Validated inside `read_utf8`.
        let text = unsafe { read_utf8(r.text, r.text_len) }?;
        // SAFETY: Validated inside `read_utf8`.
        let prev = unsafe { read_utf8(r.prev, r.prev_len) }?;

        let mut stack = [EMPTY_NF_PART; NUMBER_FLOW_STACK_CAP];
        let mut overflow: Option<Vec<NumberFlowPart>> = None;
        let mut total = 0usize;
        number_flow_split_into(text, prev, sep, |part| {
            if let Some(vec) = overflow.as_mut() {
                vec.push(part);
            } else if total < NUMBER_FLOW_STACK_CAP {
                stack[total] = part;
            } else {
                let mut vec = Vec::with_capacity(NUMBER_FLOW_STACK_CAP * 2);
                vec.extend_from_slice(&stack);
                vec.push(part);
                overflow = Some(vec);
            }
            total += 1;
        });

        let parts = overflow.as_deref().unwrap_or_else(|| &stack[..total]);
        let needed = u32::try_from(parts.len()).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `out_count` checked non-null above.
        unsafe { ptr::write(out_count, needed) };
        if cap < needed {
            return Err(VnStatus::BufferTooSmall);
        }
        // SAFETY: `cap >= needed == parts.len()`; helper checks non-null when non-empty.
        unsafe { write_number_flow_parts(parts, out_parts) }
    })
}

unsafe fn write_number_flow_parts(
    parts: &[NumberFlowPart],
    out_parts: *mut VnNumberFlowPartPod,
) -> Result<(), VnStatus> {
    if parts.is_empty() {
        return Ok(());
    }
    let Some(ptr) = NonNull::new(out_parts) else {
        return Err(VnStatus::InvalidArg);
    };
    // SAFETY: `ptr` is non-null and caller provided `cap >= parts.len()` writable POD slots.
    let dst = unsafe { slice::from_raw_parts_mut(ptr.as_ptr(), parts.len()) };
    for (slot, part) in dst.iter_mut().zip(parts) {
        *slot = VnNumberFlowPartPod {
            kind: part.kind as u8,
            radix: part.radix,
            digit: part.digit,
            trend: part.trend,
            group: part.group,
            slot: part.slot,
            char_index: part.char_index,
            codepoint: u32::from(part.codepoint),
        };
    }
    Ok(())
}

/// Computes `NumberFlow` digit wheel destination (`vn_number_flow_destination`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_number_flow_destination(
    req: *const VnNumberFlowDestRequest,
    out_target: *mut f64,
) -> i32 {
    ffi_guard(|| {
        if out_target.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req` non-null.
        let r = unsafe { read_pod(req) }?;
        let dest = number_flow_destination(r.current, r.digit, r.trend, r.radix);
        // SAFETY: `out_target` checked non-null above.
        unsafe { ptr::write(out_target, dest) };
        Ok(())
    })
}

/// Parses UTF-8 Markdown into `postcard`-encoded flat IR (`vn_markdown_parse_ir_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_parse_ir_utf8(
    md: *const u8,
    md_len: u32,
    flags: u32,
    out_postcard_ir: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_postcard_ir.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_utf8`.
        let text = unsafe { read_utf8(md, md_len) }?;
        let opts = MarkdownOptions::from_flags(flags);
        let ir = markdown_build_ir(text, opts).map_err(|e| VnStatus::from(&e))?;
        let owned = VnOwnedBytes::from_vec(ir).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_postcard_ir` checked non-null above.
        unsafe { ptr::write(out_postcard_ir, owned) };
        Ok(())
    })
}

/// Advances streaming Markdown reveal and builds tail `postcard` IR (`vn_markdown_stream_step_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_stream_step_utf8(
    req: *const VnMarkdownStreamStepRequest,
    out_step: *mut VnMarkdownStreamStepOut,
) -> i32 {
    ffi_guard(|| {
        if out_step.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req` non-null.
        let r = unsafe { read_pod(req) }?;
        // SAFETY: Validated inside `read_utf8`.
        let tail = unsafe { read_utf8(r.tail_md, r.tail_len) }?;
        let opts = MarkdownOptions::from_flags(r.flags);
        let step = markdown_stream_step_utf8(tail, r.reveal_words as usize, opts)
            .map_err(|e| VnStatus::from(&e))?;
        let ir = VnOwnedBytes::from_vec(step.postcard_ir).map_err(|e| VnStatus::from(&e))?;
        let out = VnMarkdownStreamStepOut {
            revealed_bytes: step.revealed_bytes,
            commit_bytes: step.commit_bytes,
            postcard_ir: ir,
        };
        // SAFETY: `out_step` checked non-null above.
        unsafe { ptr::write(out_step, out) };
        Ok(())
    })
}

/// Strips Markdown formatting to plain UTF-8 preview (`vn_markdown_plain_preview_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_plain_preview_utf8(
    md: *const u8,
    md_len: u32,
    out_utf8: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_utf8.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_utf8`.
        let text = unsafe { read_utf8(md, md_len) }?;
        let preview = markdown_plain_preview(text);
        let owned = VnOwnedBytes::from_string(preview).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_utf8` checked non-null above.
        unsafe { ptr::write(out_utf8, owned) };
        Ok(())
    })
}

fn write_markdown_word_spans(
    text: &str,
    out_hdr: &mut VnMarkdownWordSpansOutV2,
) -> Result<(), VnStatus> {
    let total = markdown_scan_word_spans_utf8(text, None);
    let total_u32 = u32::try_from(total).map_err(|_| VnStatus::LimitExceeded)?;
    out_hdr.written = total_u32;
    if out_hdr.spans.is_null() {
        return (out_hdr.cap == 0).then_some(()).ok_or(VnStatus::InvalidArg);
    }
    if !out_hdr.spans.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    if out_hdr.cap < total_u32 {
        return Err(VnStatus::BufferTooSmall);
    }
    let mut buf = vec![MarkdownWordSlice::default(); total];
    let _ = markdown_scan_word_spans_utf8(text, Some(&mut buf));
    // SAFETY: `out_hdr.spans` is non-null, aligned, and has `cap >= total`.
    let dst = unsafe { slice::from_raw_parts_mut(out_hdr.spans, total) };
    for (slot, item) in dst.iter_mut().zip(buf) {
        *slot = VnMarkdownWordSliceV2 {
            start: item.start,
            len: item.len,
        };
    }
    Ok(())
}

/// Scans UTF-8 Markdown word spans into a caller-supplied buffer (`vn_markdown_scan_word_spans_utf8_v2`).
///
/// # Safety
/// `md` must be readable for `md_len` UTF-8 bytes, and `io_out` must point to a valid aligned [`VnMarkdownWordSpansOutV2`].
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_scan_word_spans_utf8_v2(
    md: *const u8,
    md_len: u32,
    io_out: *mut VnMarkdownWordSpansOutV2,
) -> i32 {
    ffi_guard(|| {
        if io_out.is_null() || !io_out.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `io_out` is verified non-null and aligned.
        let mut out_hdr = unsafe { ptr::read(io_out) };
        // SAFETY: Validated inside `read_utf8`.
        let text = unsafe { read_utf8(md, md_len) }?;
        let res = write_markdown_word_spans(text, &mut out_hdr);
        // SAFETY: `io_out` is verified non-null and aligned.
        unsafe { ptr::write(io_out, out_hdr) };
        res
    })
}

/// Scans UTF-8 Markdown streaming span boundaries (`vn_markdown_scan_span_boundaries_utf8_v2`).
///
/// # Safety
/// `md` must be readable for `md_len` UTF-8 bytes and `out_summary` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_scan_span_boundaries_utf8_v2(
    md: *const u8,
    md_len: u32,
    out_summary: *mut VnMarkdownBoundarySummaryV2,
) -> i32 {
    ffi_guard(|| {
        if out_summary.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_utf8`.
        let text = unsafe { read_utf8(md, md_len) }?;
        let sum = markdown_scan_span_boundaries_utf8(text);
        let pod = VnMarkdownBoundarySummaryV2 {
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
            reserved: [0; 2],
        };
        // SAFETY: `out_summary` verified non-null (`align_of == 1`).
        unsafe { ptr::write(out_summary, pod) };
        Ok(())
    })
}

/// Computes UTF-16 prefix length covering `words` words (`vn_markdown_reveal_prefix`).
///
/// # Safety
/// `text` must be readable for `length` UTF-16 units when `length > 0`; `end` must be non-null and 4-byte aligned.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_markdown_reveal_prefix(
    text: *const u16,
    length: i32,
    words: i32,
    end: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if end.is_null() || !end.is_aligned() || length < 0 || words <= 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated against `length`.
        let units = unsafe { read_slice(text, length) }?;
        let n_words = usize::try_from(words).map_err(|_| VnStatus::InvalidArg)?;
        let pos = markdown_reveal_prefix_utf16(units, n_words).map_err(|e| VnStatus::from(&e))?;
        let pos_i32 = i32::try_from(pos).map_err(|_| VnStatus::LimitExceeded)?;
        // SAFETY: `end` checked non-null and aligned above.
        unsafe { ptr::write(end, pos_i32) };
        Ok(())
    })
}

fn to_core_boundary_summary(s: VnMarkdownBoundarySummaryV2) -> MarkdownBoundarySummary {
    MarkdownBoundarySummary {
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
    }
}

/// Closes unclosed Markdown streaming spans (`vn_ai_markdown_close_stream_spans_v2`).
///
/// # Safety
/// `req` and `out_res` must be non-null and naturally aligned; `r.md` must be non-null and readable for `r.len` UTF-16 units; `out_closer` must be writable for `cap` UTF-16 units.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_ai_markdown_close_stream_spans_v2(
    req: *const VnMarkdownCloseSpansRequest,
    out_closer: *mut u16,
    cap: i32,
    out_res: *mut VnMarkdownCloseSpansOut,
) -> i32 {
    ffi_guard(|| {
        if req.is_null()
            || !req.is_aligned()
            || out_closer.is_null()
            || !out_closer.is_aligned()
            || out_res.is_null()
            || !out_res.is_aligned()
            || cap <= 0
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `req` validated non-null and aligned above.
        let r = unsafe { ptr::read(req) };
        if r.md.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated non-null `r.md` against `r.len`.
        let units = unsafe { read_slice(r.md, r.len) }?;
        // SAFETY: `out_closer` validated non-null, aligned, and `cap > 0`.
        let dst = unsafe { write_slice_mut(out_closer, cap) }?;
        let core_sum = to_core_boundary_summary(r.summary);
        let (insert_pos, written) = markdown_close_stream_spans_utf16(units, &core_sum, dst)
            .map_err(|e| VnStatus::from(&e))?;
        let out = VnMarkdownCloseSpansOut {
            insert_pos: i32::try_from(insert_pos).map_err(|_| VnStatus::LimitExceeded)?,
            written_len: i32::try_from(written).map_err(|_| VnStatus::LimitExceeded)?,
        };
        // SAFETY: `out_res` checked non-null and aligned above.
        unsafe { ptr::write(out_res, out) };
        Ok(())
    })
}

/// Selects best catalog match from coarse UTF-8 JSON DTO (`vn_foundation_catalog_select_utf8`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_foundation_catalog_select_utf8(
    req_json: *const u8,
    req_len: u32,
    out_result_json: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        if out_result_json.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Validated inside `read_slice_u32`.
        let bytes = unsafe { read_slice_u32(req_json, req_len) }?;
        let result_json = catalog_select_json_bytes(bytes).map_err(|e| VnStatus::from(&e))?;
        let owned = VnOwnedBytes::from_vec(result_json).map_err(|e| VnStatus::from(&e))?;
        // SAFETY: `out_result_json` checked non-null above.
        unsafe { ptr::write(out_result_json, owned) };
        Ok(())
    })
}

/// Reads an optional `f64` input slice when `ptr` is non-null.
///
/// # Safety
/// Caller must ensure `ptr` is valid for `len` `f64` elements when non-null.
pub(super) unsafe fn read_opt_f64_slice<'a>(
    ptr: *const f64,
    len: i32,
) -> Result<Option<&'a [f64]>, VnStatus> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: Caller guarantees `ptr` points to `len` readable `f64` elements.
    Ok(Some(unsafe { read_slice(ptr, len) }?))
}

/// Writes an optional `f64` output slice when `ptr` is non-null.
///
/// # Safety
/// Caller must ensure `ptr` is valid for `cap` writable `f64` elements when non-null.
pub(super) unsafe fn write_opt_f64_slice<'a>(
    ptr: *mut f64,
    cap: i32,
) -> Result<Option<&'a mut [f64]>, VnStatus> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: Caller guarantees `ptr` points to `cap` writable `f64` elements.
    Ok(Some(unsafe { write_slice_mut(ptr, cap) }?))
}

/// Reads an optional 6-element affine matrix, defaulting to identity when null.
///
/// # Safety
/// Caller must ensure `matrix6` is valid for 6 `f64` reads when non-null.
pub(super) unsafe fn read_opt_matrix6(matrix6: *const f64) -> [f64; 6] {
    if matrix6.is_null() {
        return [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    }
    // SAFETY: Caller guarantees non-null `matrix6` points to 6 readable `f64` elements.
    let m = unsafe { std::slice::from_raw_parts(matrix6, 6) };
    [m[0], m[1], m[2], m[3], m[4], m[5]]
}

/// Reads an optional `(x, y)` point array when pointer is non-null and `point_count > 0`.
///
/// # Safety
/// Caller must ensure `ptr` is valid for `2 * point_count` `f64` elements when non-null.
pub(super) unsafe fn read_opt_xy_points<'a>(
    ptr: *const f64,
    point_count: i32,
) -> Result<Option<&'a [f64]>, VnStatus> {
    if ptr.is_null() || point_count <= 0 {
        return Ok(None);
    }
    let len = point_count.checked_mul(2).ok_or(VnStatus::InvalidArg)?;
    // SAFETY: Caller guarantees `ptr` points to `2 * point_count` readable `f64` elements.
    Ok(Some(unsafe { read_slice(ptr, len) }?))
}

/// # Safety
/// Input/output array pointers inside `req` and `out_bar_rects_xywh` must be valid when non-null.
unsafe fn run_visualizer_step_v2(
    r: &VnVisualizerStepRequest,
    out_bar_rects_xywh: *mut f64,
    cap_doubles: i32,
) -> Result<VnVisualizerStepOut, VnStatus> {
    let bar_count = usize::try_from(r.bar_count).map_err(|_| VnStatus::InvalidArg)?;
    if bar_count == 0 {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Optional input/output slices validated against `r.bar_count` / `cap_doubles`.
    let (cur, smo, draw, out_rects) = unsafe {
        (
            read_opt_f64_slice(r.current_heights, r.bar_count)?,
            read_opt_f64_slice(r.smoothed_heights, r.bar_count)?,
            read_opt_f64_slice(r.draw_heights, r.bar_count)?,
            write_opt_f64_slice(out_bar_rects_xywh, cap_doubles)?,
        )
    };
    let in_req = VisualizerStepInput {
        current_heights: cur,
        smoothed_heights: smo,
        draw_heights: draw,
        bar_count,
        width: r.width,
        height: r.height,
        dpi_scale_x: r.dpi_scale_x,
        dpi_scale_y: r.dpi_scale_y,
        current_opacity: r.current_opacity,
        icon_mix: r.icon_mix,
    };
    let state = visualizer_step_bars(&in_req, out_rects).map_err(|e| VnStatus::from(&e))?;
    Ok(VnVisualizerStepOut {
        corner_radius: state.corner_radius,
        frame_opacity: state.frame_opacity,
        morph_opacity: state.morph_opacity,
        bars_opacity: state.bars_opacity,
        draw_settled: u8::from(state.draw_settled),
        reserved: [0; 7],
    })
}

/// Steps visualizer bars using coarse ABI 2.2 PODs (`vn_visualizer_step_v2`).
///
/// # Safety
/// `req`, `out_state`, and any non-null buffer pointers must be valid for the specified counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_visualizer_step_v2(
    req: *const VnVisualizerStepRequest,
    out_bar_rects_xywh: *mut f64,
    cap_doubles: i32,
    out_state: *mut VnVisualizerStepOut,
) -> i32 {
    ffi_guard(|| {
        if out_state.is_null() || cap_doubles < 0 {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `read_pod` checks `req` non-null.
        let r = unsafe { read_pod(req) }?;
        // SAFETY: Caller guarantees buffer pointers inside `r` and `out_bar_rects_xywh` are valid.
        let out = unsafe { run_visualizer_step_v2(&r, out_bar_rects_xywh, cap_doubles) }?;
        // SAFETY: `out_state` checked non-null above.
        unsafe { ptr::write(out_state, out) };
        Ok(())
    })
}

/// Computes morphed 4-corner quad coordinates using ABI 2.2 POD (`vn_visualizer_morph_quads_v2`).
///
/// # Safety
/// All non-null pointer arguments must be valid for reads/writes of the documented element counts.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn vn_visualizer_morph_quads_v2(
    req: *const VnVisualizerMorphRequest,
    bar_rects_xywh: *const f64,
    out_quad_points_xy: *mut f64,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: `read_pod` checks `req` non-null.
        let r = unsafe { read_pod(req) }?;
        let bar_count = usize::try_from(r.bar_count).map_err(|_| VnStatus::InvalidArg)?;
        if bar_count == 0 || bar_rects_xywh.is_null() || out_quad_points_xy.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let rect_len = r.bar_count.checked_mul(4).ok_or(VnStatus::InvalidArg)?;
        // SAFETY: `bar_rects_xywh` checked non-null for `rect_len` elements.
        let rects = unsafe { read_slice(bar_rects_xywh, rect_len) }?;
        // SAFETY: `out_quad_points_xy` checked non-null for `r.out_cap_doubles` elements.
        let dst = unsafe { write_slice_mut(out_quad_points_xy, r.out_cap_doubles) }?;
        visualizer_compute_morph_quads(
            &VisualizerMorphInput {
                bar_count,
                width: r.width,
                height: r.height,
                play_mix: r.play_mix,
                check_mix: r.check_mix,
                icon_mix: r.icon_mix,
            },
            rects,
            dst,
        )
        .map_err(|e| VnStatus::from(&e))
    })
}

#[cfg(test)]
mod tests {
    use vnotch_core::foundation::orb::ORB_DOT_CAPACITY;

    use super::*;
    use crate::abi::vn_free_bytes;

    #[test]
    fn ffi_rejects_null_and_buffer_too_small() {
        let bad_req = VnBezierSamplesRequest {
            p1: 0.4,
            p2: 0.6,
            intervals: 8,
            cap: 4,
        };
        let mut buf = [0.0f64; 4];
        // SAFETY: Null pointers and short buffers are rejected without dereferencing past `cap`.
        unsafe {
            assert_eq!(
                vn_foundation_bezier_samples(ptr::null(), ptr::null_mut()),
                VnStatus::InvalidArg as i32
            );
            assert_eq!(
                vn_foundation_bezier_samples(&raw const bad_req, buf.as_mut_ptr()),
                VnStatus::BufferTooSmall as i32
            );
        }
    }

    #[test]
    fn ffi_rejects_invalid_utf8_and_negative_lengths() {
        let invalid_utf8 = [0xFFu8, 0xFEu8];
        let mut owned = VnOwnedBytes::empty();
        // SAFETY: Output pointers are valid; invalid UTF-8 and null payloads are rejected.
        unsafe {
            assert_eq!(
                vn_markdown_parse_ir_utf8(invalid_utf8.as_ptr(), 2, 0, &raw mut owned),
                VnStatus::InvalidArg as i32
            );
            assert_eq!(
                vn_foundation_catalog_select_utf8(ptr::null(), 0, &raw mut owned),
                VnStatus::InvalidArg as i32
            );
        }
    }

    #[test]
    fn owned_bytes_markdown_ir_and_preview_roundtrip() {
        let md = b"Hello **world**";
        let mut ir = VnOwnedBytes::empty();
        // SAFETY: Valid input slice and initialized output struct.
        let rc = unsafe { vn_markdown_parse_ir_utf8(md.as_ptr(), 15, 0, &raw mut ir) };
        assert_eq!(rc, VnStatus::Ok as i32);
        // SAFETY: `ir` holds valid Rust-allocated bytes returned above.
        let ir_bytes = unsafe { slice::from_raw_parts(ir.ptr, ir.len as usize) };
        assert_eq!(
            ir_bytes,
            &markdown_build_ir("Hello **world**", MarkdownOptions::default()).unwrap()[..]
        );
        assert_eq!(vn_free_bytes(ir.ptr, ir.len), VnStatus::Ok as i32);

        let mut preview = VnOwnedBytes::empty();
        // SAFETY: Valid UTF-8 input slice and output `VnOwnedBytes`.
        let rc_p = unsafe { vn_markdown_plain_preview_utf8(md.as_ptr(), 15, &raw mut preview) };
        assert_eq!(rc_p, VnStatus::Ok as i32);
        // SAFETY: `preview` points to `preview.len` valid UTF-8 bytes.
        let preview_slice = unsafe { slice::from_raw_parts(preview.ptr, preview.len as usize) };
        assert_eq!(std::str::from_utf8(preview_slice).unwrap(), "Hello world");
        assert_eq!(vn_free_bytes(preview.ptr, preview.len), VnStatus::Ok as i32);
    }

    #[test]
    fn owned_bytes_markdown_link_images_flag_roundtrip() {
        let img_md = "![Shot](https://example.com/shot.png)";
        let mut img_ir = VnOwnedBytes::empty();
        // SAFETY: Valid input slice and output `VnOwnedBytes`.
        let img_rc = unsafe {
            vn_markdown_parse_ir_utf8(
                img_md.as_ptr(),
                u32::try_from(img_md.len()).unwrap(),
                8,
                &raw mut img_ir,
            )
        };
        assert_eq!(img_rc, VnStatus::Ok as i32);
        // SAFETY: `img_ir` holds valid postcard bytes returned above.
        let got = unsafe { slice::from_raw_parts(img_ir.ptr, img_ir.len as usize) };
        let expected = markdown_build_ir(img_md, MarkdownOptions::from_flags(8)).unwrap();
        assert_eq!(got, &expected[..]);
        assert_eq!(vn_free_bytes(img_ir.ptr, img_ir.len), VnStatus::Ok as i32);
    }

    #[test]
    fn owned_bytes_stream_step_and_catalog_select_roundtrip() {
        let step_md = b"First.\n\nSecond **open";
        let req = VnMarkdownStreamStepRequest {
            tail_md: step_md.as_ptr(),
            tail_len: 21,
            reveal_words: 3,
            flags: 4,
            pad0: 0,
        };
        let mut step_out = VnMarkdownStreamStepOut {
            revealed_bytes: 0,
            commit_bytes: 0,
            postcard_ir: VnOwnedBytes::empty(),
        };
        // SAFETY: Valid `req` and `step_out`.
        let step_rc = unsafe { vn_markdown_stream_step_utf8(&raw const req, &raw mut step_out) };
        assert_eq!(step_rc, VnStatus::Ok as i32);
        assert!(step_out.revealed_bytes > 0);
        let ir = step_out.postcard_ir;
        assert_eq!(vn_free_bytes(ir.ptr, ir.len), VnStatus::Ok as i32);

        let cat_req = br#"{"kind":0,"json":"{\"uri\":\"spotify:track:4cOdK2wGLETKBW3PvgPWqT\",\"name\":\"Never Gonna Give You Up\",\"artists\":[{\"name\":\"Rick Astley\"}],\"durationMs\":213000}","title":"Never Gonna Give You Up","artist":"Rick Astley","target_ms":213000}"#;
        let mut cat_out = VnOwnedBytes::empty();
        let cat_len = u32::try_from(cat_req.len()).unwrap();
        // SAFETY: Valid UTF-8 catalog request JSON and `cat_out`.
        let cat_rc = unsafe {
            vn_foundation_catalog_select_utf8(cat_req.as_ptr(), cat_len, &raw mut cat_out)
        };
        assert_eq!(cat_rc, VnStatus::Ok as i32);
        // SAFETY: `cat_out` holds valid UTF-8 JSON bytes.
        let cat_slice = unsafe { slice::from_raw_parts(cat_out.ptr, cat_out.len as usize) };
        assert!(
            std::str::from_utf8(cat_slice)
                .unwrap()
                .contains("4cOdK2wGLETKBW3PvgPWqT")
        );
        assert_eq!(vn_free_bytes(cat_out.ptr, cat_out.len), VnStatus::Ok as i32);
    }

    #[test]
    fn markdown_v2_word_spans_and_boundaries_work_under_miri() {
        let md = b"  **hello world";
        let mut out_probe = VnMarkdownWordSpansOutV2 {
            spans: ptr::null_mut(),
            cap: 0,
            written: 0,
        };
        // SAFETY: Valid UTF-8 slice and aligned out header.
        let rc_probe =
            unsafe { vn_markdown_scan_word_spans_utf8_v2(md.as_ptr(), 15, &raw mut out_probe) };
        assert_eq!((rc_probe, out_probe.written), (0, 2));

        let mut spans = [VnMarkdownWordSliceV2::default(); 2];
        let mut out_fill = VnMarkdownWordSpansOutV2 {
            spans: spans.as_mut_ptr(),
            cap: 2,
            written: 0,
        };
        // SAFETY: Valid UTF-8 slice and aligned span buffer of capacity 2.
        let rc_fill =
            unsafe { vn_markdown_scan_word_spans_utf8_v2(md.as_ptr(), 15, &raw mut out_fill) };
        assert_eq!((rc_fill, out_fill.written), (0, 2));
        assert_eq!(
            spans,
            [
                VnMarkdownWordSliceV2 { start: 2, len: 8 },
                VnMarkdownWordSliceV2 { start: 10, len: 5 }
            ]
        );

        let mut summary = VnMarkdownBoundarySummaryV2::default();
        // SAFETY: Valid UTF-8 slice and writable summary pointer.
        let rc_sum =
            unsafe { vn_markdown_scan_span_boundaries_utf8_v2(md.as_ptr(), 15, &raw mut summary) };
        assert_eq!(
            (rc_sum, summary.has_unclosed_bold, summary.bold_char),
            (0, 1, b'*')
        );
    }

    #[test]
    fn motion_v2_menu_and_nav_springs_work_under_miri() {
        let mut pill = VnNavPillSpringStateV2 {
            top: 0.0,
            bottom: 36.0,
            top_velocity: 0.0,
            bottom_velocity: 0.0,
            width_scale: 1.0,
            width_velocity: 0.0,
        };
        let req = VnMenuNavPillStepRequest {
            target_y: 72.0,
            item_height: 36.0,
            elapsed_seconds: 0.016,
            reduced_motion: 1,
            reserved: [0; 7],
        };
        let (mut vis, mut settled) = (VnNavPillVisualV2::default(), 0u8);
        let rc = vn_animation_step_menu_highlight_v2(
            &raw mut pill,
            &raw const req,
            &raw mut vis,
            &raw mut settled,
        );
        assert_eq!((rc, settled), (0, 1));
        assert!((pill.top - 72.0).abs() < 1e-9);
        let rc2 = vn_animation_step_nav_pill_v2(
            &raw mut pill,
            &raw const req,
            &raw mut vis,
            &raw mut settled,
        );
        assert_eq!((rc2, settled), (0, 1));
    }

    #[test]
    fn motion_v2_surface_and_hover_springs_work_under_miri() {
        let mut surf = VnMenuSurfaceMotionStateV2 {
            scale_x: 0.9,
            scale_y: 0.9,
            opacity: 0.5,
            ..VnMenuSurfaceMotionStateV2::default()
        };
        let mut settled = 0u8;
        assert_eq!(
            vn_animation_step_menu_surface_v2(&raw mut surf, 0.016, 1, &raw mut settled),
            0
        );
        assert_eq!(settled, 1);
        assert!((surf.opacity - 1.0).abs() < 1e-9);

        let mut hover = VnNavHoverSpringStateV2::default();
        let h_req = VnNavHoverStepRequest {
            target_y: 48.0,
            elapsed_seconds: 0.016,
            visible: 1,
            selected: 0,
            reduced_motion: 1,
            reserved: [0; 5],
        };
        assert_eq!(
            vn_animation_step_nav_hover_v2(&raw mut hover, &raw const h_req, &raw mut settled),
            0
        );
        assert_eq!(settled, 1);
        assert!((hover.y - 48.0).abs() < 1e-9);
    }

    #[test]
    fn motion_v2_scroll_and_volume_work_under_miri() {
        let s_req = VnSmoothScrollStepRequest {
            current_offset: 0.0,
            target_offset: 100.0,
            velocity: 0.0,
            max_scroll: 500.0,
            friction: 0.9,
            min_velocity: 0.05,
            dt_seconds: 0.016,
        };
        let mut s_out = VnSmoothScrollStepOut::default();
        assert_eq!(
            vn_ui_smooth_scroll_step_v2(&raw const s_req, &raw mut s_out),
            0
        );
        assert!(s_out.next_offset > 0.0);

        let (mut fill, mut over) = (0.0, VnVolumeHudOverscrollOutV2::default());
        assert_eq!(
            vn_animation_compute_volume_fill_width_v2(200.0, 0.5, &raw mut fill),
            0
        );
        assert!((fill - 100.0).abs() < 1e-12);
        assert_eq!(
            vn_animation_compute_volume_overscroll_spring_v2(1.0, 0.1, &raw mut over),
            0
        );
        assert!(over.scale_x > 1.0);
    }

    #[test]
    fn motion_v2_blur_cascade_works_under_miri() {
        let b_req = VnProgressiveBlurCascadeRequest {
            item_count: 2,
            base_delay_ms: 10,
            direction: 1,
            is_menu_list: 0,
            reserved: [0; 3],
        };
        let (mut b_steps, mut written) = ([VnProgressiveBlurStepV2::default(); 2], 0i32);
        let rc =
            // SAFETY: Valid aligned arrays of capacity 2.
            unsafe {
                vn_ui_compute_progressive_blur_cascade_v2(
                    &raw const b_req,
                    b_steps.as_mut_ptr(),
                    2,
                    &raw mut written,
                )
            };
        assert_eq!((rc, written, b_steps[0].delay_ms), (0, 2, 10));
    }

    #[test]
    fn motion_v2_null_trailing_output_leaves_springs_untouched_under_miri() {
        use std::ptr::null_mut;

        let invalid = VnStatus::InvalidArg as i32;
        let mut pill = VnNavPillSpringStateV2 {
            top: 12.0,
            bottom: 48.0,
            top_velocity: 0.0,
            bottom_velocity: 0.0,
            width_scale: 1.0,
            width_velocity: 0.0,
        };
        let req = VnMenuNavPillStepRequest {
            target_y: 99.0,
            item_height: 36.0,
            elapsed_seconds: 0.016,
            reduced_motion: 1,
            reserved: [0; 7],
        };
        let mut vis = VnNavPillVisualV2::default();
        assert_eq!(
            vn_animation_step_nav_pill_v2(&raw mut pill, &raw const req, null_mut(), null_mut()),
            invalid
        );
        assert_eq!(
            vn_animation_step_nav_pill_v2(&raw mut pill, &raw const req, &raw mut vis, null_mut()),
            invalid
        );
        assert!((pill.top - 12.0).abs() < 1e-12);
    }

    #[test]
    fn motion_v2_null_trailing_output_leaves_surface_and_hover_untouched_under_miri() {
        use std::ptr::null_mut;

        let invalid = VnStatus::InvalidArg as i32;
        let mut surf = VnMenuSurfaceMotionStateV2 {
            opacity: 0.25,
            ..VnMenuSurfaceMotionStateV2::default()
        };
        assert_eq!(
            vn_animation_step_menu_surface_v2(&raw mut surf, 0.016, 1, null_mut()),
            invalid
        );
        assert!((surf.opacity - 0.25).abs() < 1e-12);

        let mut hover = VnNavHoverSpringStateV2 {
            y: 33.0,
            ..VnNavHoverSpringStateV2::default()
        };
        let h_req = VnNavHoverStepRequest {
            target_y: 88.0,
            elapsed_seconds: 0.016,
            visible: 1,
            selected: 1,
            reduced_motion: 1,
            reserved: [0; 5],
        };
        assert_eq!(
            vn_animation_step_nav_hover_v2(&raw mut hover, &raw const h_req, null_mut()),
            invalid
        );
        assert!((hover.y - 33.0).abs() < 1e-12);
    }

    #[test]
    fn motion_v2_null_trailing_output_leaves_blur_untouched_under_miri() {
        use std::ptr::null_mut;

        let b_req = VnProgressiveBlurCascadeRequest {
            item_count: 1,
            base_delay_ms: 10,
            direction: 1,
            is_menu_list: 0,
            reserved: [0; 3],
        };
        let mut b_steps = [VnProgressiveBlurStepV2::default(); 1];
        // SAFETY: `b_steps` has capacity 1; testing null `out_written` rejection before mutating `b_steps`.
        let rc = unsafe {
            vn_ui_compute_progressive_blur_cascade_v2(
                &raw const b_req,
                b_steps.as_mut_ptr(),
                1,
                null_mut(),
            )
        };
        assert_eq!((rc, b_steps[0].delay_ms), (VnStatus::InvalidArg as i32, 0));
    }

    #[test]
    fn orb_sequence_handle_lifecycle_and_golden_seed_420_match() {
        let (mut h, mut clone_h) = (0i64, 0i64);
        // SAFETY: Valid output handle pointers.
        let create_rc = unsafe { vn_orb_sequence_create(1, 420, &raw mut h) };
        assert_eq!(create_rc, VnStatus::Ok as i32);
        // SAFETY: Valid live handle and output pointer.
        let clone_rc = unsafe { vn_orb_sequence_clone(h, &raw mut clone_h) };
        assert_eq!(clone_rc, VnStatus::Ok as i32);

        let (mut actual, mut cloned_seq) = ([0u32; 12], [0u32; 12]);
        for i in 0..12 {
            // SAFETY: Valid output pointers.
            let rc1 = unsafe { vn_orb_sequence_next(h, &raw mut actual[i]) };
            // SAFETY: Valid output pointers.
            let rc2 = unsafe { vn_orb_sequence_next(clone_h, &raw mut cloned_seq[i]) };
            assert_eq!((rc1, rc2), (0, 0));
        }
        assert_eq!(actual, [3, 4, 5, 6, 3, 6, 4, 5, 3, 6, 5, 4]);
        assert_eq!(actual, cloned_seq);
        assert_eq!(vn_orb_sequence_destroy(h), 0);
        assert_eq!(vn_orb_sequence_destroy(clone_h), 0);
        let mut stale_state = 0u32;
        // SAFETY: Valid output pointer; stale handle must return InvalidArg.
        let stale_rc = unsafe { vn_orb_sequence_next(h, &raw mut stale_state) };
        assert_eq!(stale_rc, VnStatus::InvalidArg as i32);
    }

    #[test]
    fn abi_math_and_orb_and_numberflow_roundtrips() {
        let bez_req = VnBezierSamplesRequest {
            p1: 0.42,
            p2: 0.58,
            intervals: 8,
            cap: 9,
        };
        let mut bez_v2 = [0.0f64; 9];
        // SAFETY: Valid aligned POD and 9-element buffer.
        let rc_b = unsafe { vn_foundation_bezier_samples(&raw const bez_req, bez_v2.as_mut_ptr()) };
        assert_eq!(rc_b, 0);
        assert_eq!((bez_v2[0], bez_v2[8]), (0.0, 1.0));

        let (starts, ends) = ([0.0f64, 1.0, 2.0], [0.8f64, 1.8, 2.8]);
        let mut kp_v2 = [0.0f64; 3];
        let kp_req = VnKaraokeProgressRequest {
            pos: 1.4,
            starts: starts.as_ptr(),
            ends: ends.as_ptr(),
            count: 3,
            pad0: 0,
        };
        // SAFETY: Valid slices of length 3.
        let rc_k = unsafe { vn_foundation_karaoke_progress(&raw const kp_req, kp_v2.as_mut_ptr()) };
        assert_eq!(rc_k, 0);
        assert!((kp_v2[0] - -2.0).abs() < 1e-12 && (kp_v2[1] - 0.5).abs() < 1e-12);
    }

    #[test]
    fn abi_orb_frame_roundtrip() {
        let orb_req = VnOrbFrameRequest {
            state: 6,
            pad0: 0,
            size: 120.0,
            seconds: 1.25,
        };
        let mut dots = [VnOrbDotPod::default(); ORB_DOT_CAPACITY];
        let mut dot_count = 0i32;
        // SAFETY: Valid POD request and `ORB_DOT_CAPACITY`-element dot buffer.
        let orb_rc = unsafe {
            vn_orb_write_frame(
                &raw const orb_req,
                dots.as_mut_ptr(),
                i32::try_from(ORB_DOT_CAPACITY).unwrap(),
                &raw mut dot_count,
            )
        };
        assert_eq!(orb_rc, 0);
        assert!(dot_count > 0 && dot_count <= i32::try_from(ORB_DOT_CAPACITY).unwrap());
    }

    #[test]
    fn abi_numberflow_roundtrip() {
        let (text, prev_txt) = (b"1,234", b"1,233");
        let nf_req = VnNumberFlowSplitRequest {
            text: text.as_ptr(),
            prev: prev_txt.as_ptr(),
            text_len: 5,
            prev_len: 5,
            decimal_sep_codepoint: u32::from(b'.'),
            pad0: 0,
        };
        let mut nf_parts = [VnNumberFlowPartPod::default(); 8];
        let mut nf_count = 0u32;
        // SAFETY: Valid UTF-8 slices and output buffer.
        let nf_rc = unsafe {
            vn_number_flow_split_utf8(
                &raw const nf_req,
                nf_parts.as_mut_ptr(),
                8,
                &raw mut nf_count,
            )
        };
        assert_eq!((nf_rc, nf_count), (0, 5));
    }

    #[test]
    fn abi_visualizer_v2_step_succeeds() {
        let cur = [0.2f64, 0.5, 0.8, 0.4];
        let mut rects_v2 = [0.0f64; 16];
        let vis_req = VnVisualizerStepRequest {
            current_heights: cur.as_ptr(),
            smoothed_heights: cur.as_ptr(),
            draw_heights: cur.as_ptr(),
            width: 100.0,
            height: 30.0,
            dpi_scale_x: 1.0,
            dpi_scale_y: 1.0,
            current_opacity: 1.0,
            icon_mix: 0.0,
            bar_count: 4,
            pad0: 0,
        };
        let mut vis_out = VnVisualizerStepOut::default();
        // SAFETY: Valid POD request and output buffers.
        let v2_rc = unsafe {
            vn_visualizer_step_v2(
                &raw const vis_req,
                rects_v2.as_mut_ptr(),
                16,
                &raw mut vis_out,
            )
        };
        assert_eq!(v2_rc, 0);
        assert!(vis_out.corner_radius > 0.0);
    }

    #[test]
    fn orb_write_frame_reports_needed_count_on_small_cap() {
        let req = VnOrbFrameRequest {
            state: 0,
            pad0: 0,
            size: 120.0,
            seconds: 1.0,
        };
        let mut one_dot = [VnOrbDotPod::default(); 1];
        let mut out_count = 999i32;
        // SAFETY: Valid request pointer, 1-element output slice, and out_count pointer.
        let rc = unsafe {
            vn_orb_write_frame(&raw const req, one_dot.as_mut_ptr(), 1, &raw mut out_count)
        };
        assert_eq!((rc, out_count), (-2, 39));
    }

    #[test]
    fn orb_write_frame_handles_huge_cap_without_oom() {
        let req = VnOrbFrameRequest {
            state: 1,
            pad0: 0,
            size: 120.0,
            seconds: 1.0,
        };
        let mut full = [VnOrbDotPod::default(); ORB_DOT_CAPACITY];
        let mut out_count = 0i32;
        // SAFETY: Valid composing request (208 dots), bounded buffer, huge caller cap (never OOMs).
        let rc = unsafe {
            vn_orb_write_frame(
                &raw const req,
                full.as_mut_ptr(),
                i32::MAX,
                &raw mut out_count,
            )
        };
        assert_eq!((rc, out_count), (0, 208));
    }

    #[test]
    fn dust_v2_init_persists_rng_and_active_count() {
        let mut init_req = VnDustInitRequest {
            width: 240.0,
            height: 40.0,
            rng_state: 42,
            r2_sequence: 0,
        };
        let mut particles = [VnDustParticleV2::default(); 200];
        let mut active = 0i32;
        // SAFETY: Valid mutable request, 200-particle buffer, and active scalar pointer.
        let rc = unsafe {
            vn_dust_init_v2(
                &raw mut init_req,
                particles.as_mut_ptr(),
                200,
                &raw mut active,
            )
        };
        assert_eq!((rc, active, init_req.r2_sequence), (0, 180, 180));
        assert_ne!(init_req.rng_state, 42);
    }

    fn test_dust_step_req(
        opacity: f64,
        is_dissolving: u8,
        rng_state: u32,
        r2_sequence: i32,
    ) -> VnDustStepRequest {
        VnDustStepRequest {
            width: 240.0,
            height: 40.0,
            dt: 1.0 / 60.0,
            speed: 1.0,
            opacity,
            burst_x: 120.0,
            burst_y: 20.0,
            burst_strength: 1.0,
            rng_state,
            r2_sequence,
            flags: 1,
            is_dissolving,
            reserved: 0,
        }
    }

    #[test]
    fn dust_v2_step_applies_burst_and_chunks_over_180() {
        let mut init_req = VnDustInitRequest {
            width: 240.0,
            height: 40.0,
            rng_state: 42,
            r2_sequence: 0,
        };
        let (mut p1, mut active) = ([VnDustParticleV2::default(); 200], 0i32);
        // SAFETY: Valid init buffers.
        let rc_init =
            unsafe { vn_dust_init_v2(&raw mut init_req, p1.as_mut_ptr(), 200, &raw mut active) };
        assert_eq!(rc_init, 0);
        let mut p2 = p1;
        let mut s1 = test_dust_step_req(1.0, 0, init_req.rng_state, init_req.r2_sequence);
        let mut s2 = VnDustStepRequest {
            burst_strength: 2.0,
            ..s1
        };
        // SAFETY: Valid mutable request and 200-particle slices (> 180 tests stack chunking).
        let rc1 =
            unsafe { vn_dust_step_frame_v2(&raw mut s1, p1.as_mut_ptr(), 200, &raw mut active) };
        // SAFETY: Valid mutable request and 200-particle slices.
        let rc2 =
            unsafe { vn_dust_step_frame_v2(&raw mut s2, p2.as_mut_ptr(), 200, &raw mut active) };
        assert_eq!((rc1, rc2, active), (0, 0, 200));
        assert_ne!(s1.rng_state, init_req.rng_state);
        assert!(p2[0].vx.hypot(p2[0].vy) > p1[0].vx.hypot(p1[0].vy) * 1.4);
    }

    #[test]
    fn dust_v2_step_respects_explicit_is_dissolving_zero_at_zero_opacity() {
        let mut base_p = VnDustParticleV2 {
            x: 50.0,
            y: 20.0,
            vx: 10.0,
            base_radius: 1.0,
            radius: 1.0,
            life: 0.2,
            life_speed: 1.0,
            ..VnDustParticleV2::default()
        };
        base_p.peak_alpha = 0.8;
        let (mut p_reform, mut p_dissolve, mut active) = ([base_p], [base_p], 0i32);
        let mut r_reform = VnDustStepRequest {
            flags: 0,
            ..test_dust_step_req(0.0, 0, 42, 0)
        };
        let mut r_dissolve = VnDustStepRequest {
            is_dissolving: 1,
            ..r_reform
        };
        // SAFETY: Valid single-element particle arrays and mutable requests.
        let (rc_r, rc_d) = unsafe {
            (
                vn_dust_step_frame_v2(&raw mut r_reform, p_reform.as_mut_ptr(), 1, &raw mut active),
                vn_dust_step_frame_v2(
                    &raw mut r_dissolve,
                    p_dissolve.as_mut_ptr(),
                    1,
                    &raw mut active,
                ),
            )
        };
        assert_eq!((rc_r, rc_d), (0, 0));
        assert!(p_reform[0].life > base_p.life && (p_reform[0].vx - base_p.vx).abs() < 1e-6);
        assert!((p_dissolve[0].life - base_p.life).abs() < 1e-6 && p_dissolve[0].vx < base_p.vx);
    }

    fn test_spring_state(playback_rate: f64, elapsed_ms: f64) -> VnProgressSpringStateV2 {
        VnProgressSpringStateV2 {
            display_ratio: 0.0,
            target_ratio: 1.0,
            spring_target_ratio: 1.0,
            velocity: 0.0,
            playback_rate,
            elapsed_ms,
            settle_frames: 0,
            pad0: 0,
        }
    }

    #[test]
    fn progress_spring_v2_threads_playback_rate_and_elapsed_timeout() {
        let (mut s_slow, mut s_fast, mut s_to) = (
            test_spring_state(1.0, 16.0),
            test_spring_state(2.0, 16.0),
            test_spring_state(1.0, 2500.0),
        );
        let mut active = 0u8;
        // SAFETY: Valid mutable spring states and active pointer.
        unsafe {
            assert_eq!(
                vn_progress_spring_step_v2(&raw mut s_slow, 1.0, 0.016, &raw mut active),
                0
            );
            assert_eq!(
                vn_progress_spring_step_v2(&raw mut s_fast, 1.0, 0.016, &raw mut active),
                0
            );
            assert_eq!(
                vn_progress_spring_step_v2(&raw mut s_to, 1.0, 0.016, &raw mut active),
                0
            );
        }
        assert!(s_fast.display_ratio > s_slow.display_ratio);
        assert_eq!(active, 0);
        assert!((s_to.display_ratio - 1.0).abs() < 1e-12);
    }

    #[test]
    fn progress_spring_v2_handles_unaligned_caller_buffer() {
        let mut raw = [0u8; size_of::<VnProgressSpringStateV2>() + 1];
        #[allow(
            clippy::cast_ptr_alignment,
            reason = "Intentional misaligned test pointer for unaligned POD handling"
        )]
        // SAFETY: `raw.as_mut_ptr().add(1)` has `size_of::<VnProgressSpringStateV2>()` bytes in-bounds.
        let unaligned: *mut VnProgressSpringStateV2 =
            unsafe { raw.as_mut_ptr().add(1).cast::<VnProgressSpringStateV2>() };
        // SAFETY: `unaligned` points to writable `size_of::<VnProgressSpringStateV2>()` bytes.
        unsafe { ptr::write_unaligned(unaligned, test_spring_state(1.0, 16.0)) };
        let mut active = 0u8;
        // SAFETY: `unaligned` and `active` are valid; FFI handles unaligned POD read/write safely.
        let rc = unsafe { vn_progress_spring_step_v2(unaligned, 1.0, 0.016, &raw mut active) };
        // SAFETY: `unaligned` remains initialized after `vn_progress_spring_step_v2`.
        let out = unsafe { ptr::read_unaligned(unaligned) };
        assert_eq!((rc, active), (0, 1));
        assert!(out.display_ratio > 0.0);
    }

    #[test]
    fn promoted_and_v2_clock_exports_roundtrip_under_miri() {
        let mut radius = 0.0f64;
        // SAFETY: Valid aligned scalar out pointer.
        let rc_r =
            unsafe { vn_analog_clock_calculate_face_radius(100.0, 80.0, 6.0, &raw mut radius) };
        assert_eq!(rc_r, 0);
        assert!((radius - 34.0).abs() < 1e-12);

        let clock_req = VnClockHandAnglesRequest {
            hour: 3,
            minute: 0,
            second: 0,
            millisecond: 0,
        };
        let mut clock_out = VnClockHandAnglesOut::default();
        // SAFETY: Valid aligned POD request and output.
        let rc_c = unsafe {
            vn_analog_clock_compute_hand_angles_v2(&raw const clock_req, &raw mut clock_out)
        };
        assert_eq!(rc_c, 0);
        assert!((clock_out.hour_angle - 90.0).abs() < 1e-12);

        let (mut r, mut g, mut b) = (0u8, 0u8, 0u8);
        // SAFETY: Valid scalar out pointers.
        let rc_p = unsafe {
            vn_animation_compute_update_pulse_rgb(0.0, &raw mut r, &raw mut g, &raw mut b)
        };
        assert_eq!(rc_p, 0);
    }

    #[test]
    fn v2_slider_overscroll_and_metrics_roundtrip_under_miri() {
        let over_req = VnElasticSliderOverscrollRequest {
            overflow_px: 12.0,
            usable_width: 100.0,
            reduced_motion: 0,
            pad0: [0; 7],
        };
        let mut over_out = VnElasticSliderOverscrollOut::default();
        // SAFETY: Valid aligned PODs.
        let rc_o = unsafe {
            vn_animation_compute_elastic_slider_overscroll_v2(
                &raw const over_req,
                &raw mut over_out,
            )
        };
        assert_eq!(rc_o, 0);
        assert!(over_out.scale_x > 1.0 && over_out.scale_y < 1.0);

        let met_req = VnElasticSliderMetricsRequest {
            value: 50.0,
            min_val: 0.0,
            max_val: 100.0,
            tick_freq: 10.0,
        };
        let mut met_out = VnElasticSliderMetricsOut::default();
        // SAFETY: Valid aligned PODs.
        let rc_m =
            unsafe { vn_elastic_slider_compute_metrics_v2(&raw const met_req, &raw mut met_out) };
        assert_eq!(rc_m, 0);
        assert!((met_out.fraction - 0.5).abs() < 1e-12 && met_out.tick_count == 10);
    }

    #[test]
    fn v2_slider_layout_roundtrip_under_miri() {
        let lay_req = VnElasticSliderLayoutRequest {
            value: 50.0,
            min_val: 0.0,
            max_val: 100.0,
            width: 220.0,
            track_edge_pad: 10.0,
            indicator_width: 20.0,
        };
        let mut lay_out = VnElasticSliderLayoutOut::default();
        // SAFETY: Valid aligned PODs.
        let rc_l = unsafe {
            vn_elastic_slider_compute_indicator_layout_v2(&raw const lay_req, &raw mut lay_out)
        };
        assert_eq!(rc_l, 0);
        assert!(lay_out.fill_width > 0.0);
    }

    #[test]
    fn promoted_and_v2_progress_and_card_delay_roundtrip_under_miri() {
        let prog_req = VnProgressInterpolateRequest {
            last_position_ticks: 10_000_000,
            duration_ticks: 100_000_000,
            elapsed_ticks: 10_000_000,
            playback_rate: 1.0,
            is_playing: 1,
            is_throttled: 0,
            is_web_or_youtube: 0,
            pad0: [0; 5],
        };
        let mut prog_out = VnProgressInterpolateOut::default();
        // SAFETY: Valid aligned PODs.
        let rc_i =
            unsafe { vn_progress_interpolate_ticks_v2(&raw const prog_req, &raw mut prog_out) };
        assert_eq!((rc_i, prog_out.display_ticks), (0, 20_000_000));

        let mut card_delay = -1i32;
        // SAFETY: Valid aligned scalar out pointer.
        let rc_d = unsafe { vn_clipboard_motion_card_delay(2, 5, 10, &raw mut card_delay) };
        assert_eq!(rc_d, 0);
        assert!(card_delay >= 10);
    }

    #[test]
    fn promoted_and_v2_markdown_exports_roundtrip_under_miri() {
        let md_u16: Vec<u16> = "**bold".encode_utf16().collect();
        let md_len = i32::try_from(md_u16.len()).unwrap();
        let mut reveal_end = 0i32;
        // SAFETY: Valid UTF-16 slice and aligned out pointer.
        let rc_rev =
            unsafe { vn_markdown_reveal_prefix(md_u16.as_ptr(), md_len, 1, &raw mut reveal_end) };
        assert_eq!((rc_rev, reveal_end), (0, 6));

        let mut summary = VnMarkdownBoundarySummaryV2::default();
        let md_u8 = b"**bold";
        // SAFETY: Valid UTF-8 slice and writable summary.
        let rc_s = unsafe {
            vn_markdown_scan_span_boundaries_utf8_v2(md_u8.as_ptr(), 6, &raw mut summary)
        };
        assert_eq!(rc_s, 0);
        let close_req = VnMarkdownCloseSpansRequest {
            md: md_u16.as_ptr(),
            len: md_len,
            summary,
        };
        let mut closer = [0u16; 16];
        let mut close_out = VnMarkdownCloseSpansOut::default();
        // SAFETY: Valid request, UTF-16 buffer, and aligned output POD.
        let rc_c = unsafe {
            vn_ai_markdown_close_stream_spans_v2(
                &raw const close_req,
                closer.as_mut_ptr(),
                16,
                &raw mut close_out,
            )
        };
        assert_eq!((rc_c, close_out.written_len), (0, 2));
        assert_eq!(String::from_utf16_lossy(&closer[..2]), "**");
    }

    #[test]
    fn v2_close_stream_spans_rejects_null_md_under_miri() {
        let req = VnMarkdownCloseSpansRequest {
            md: ptr::null(),
            len: 0,
            summary: VnMarkdownBoundarySummaryV2::default(),
        };
        let mut closer = [0u16; 8];
        let mut out = VnMarkdownCloseSpansOut::default();
        // SAFETY: Request, output slice, and result POD are valid and aligned; testing null `r.md` guard.
        let rc = unsafe {
            vn_ai_markdown_close_stream_spans_v2(
                &raw const req,
                closer.as_mut_ptr(),
                8,
                &raw mut out,
            )
        };
        assert_eq!(rc, -1);
    }

    fn run_highlight_mask(text: &str, query: &str, cap: u32, buf: &mut [u8]) -> (i32, u8, u32) {
        let (mut matched, mut written) = (0u8, 0u32);
        let req = VnHighlightMaskRequest {
            text: text.as_ptr(),
            query: query.as_ptr(),
            text_len: u32::try_from(text.len()).unwrap(),
            query_len: u32::try_from(query.len()).unwrap(),
            mask_cap: cap,
            pad0: 0,
        };
        // SAFETY: Valid UTF-8 request and mask/scalar out buffers (`buf` sized >= output written).
        let rc = unsafe {
            vn_highlighted_text_fill_mask_utf8(
                &raw const req,
                buf.as_mut_ptr(),
                &raw mut matched,
                &raw mut written,
            )
        };
        (rc, matched, written)
    }

    #[test]
    fn highlight_mask_utf8_uses_utf16_units_for_non_ascii_and_large_cap() {
        let mut mask = [0u8; 4];
        assert_eq!(run_highlight_mask("Đen", "Đen", 2, &mut mask), (-2, 0, 3));
        assert_eq!(run_highlight_mask("Đen", "Đen", 3, &mut mask), (0, 1, 3));
        assert_eq!(&mask[..3], &[1u8, 1, 1]);
        mask.fill(0);
        assert_eq!(
            run_highlight_mask("🎵a", "a", u32::MAX, &mut mask),
            (0, 1, 3)
        );
        assert_eq!(&mask[..3], &[0u8, 0, 1]);
    }

    #[test]
    fn morph_compute_points_v2_reads_sample_count_and_checks_cap() {
        let (mut out_xy, mut out_pts) = ([0.0f64; 20], 99i32);
        let base = VnMorphComputePointsRequest {
            from_xy: ptr::null(),
            to_xy: ptr::null(),
            center_x: 20.0,
            center_y: 20.0,
            progress: 0.5,
            from_point_count: 0,
            to_point_count: 0,
            sample_count: 0,
            pad0: 0,
        };
        let ok_req = VnMorphComputePointsRequest {
            sample_count: 8,
            ..base
        };
        // SAFETY: Valid request pointers, output buffer, and count pointer.
        let rcs = unsafe {
            let p = out_xy.as_mut_ptr();
            let c = &raw mut out_pts;
            (
                vn_morph_settings_icon_compute_points_v2(&raw const base, p, 20, c),
                vn_morph_settings_icon_compute_points_v2(&raw const ok_req, p, 14, c),
                vn_morph_settings_icon_compute_points_v2(&raw const ok_req, p, 20, c),
            )
        };
        assert_eq!((rcs, out_pts), ((-1, -2, 0), 8));
    }

    #[test]
    fn number_flow_split_utf8_overflow_over_64_parts_succeeds() {
        let long_text = "1".repeat(80);
        let req = VnNumberFlowSplitRequest {
            text: long_text.as_ptr(),
            prev: ptr::null(),
            text_len: u32::try_from(long_text.len()).unwrap(),
            prev_len: 0,
            decimal_sep_codepoint: u32::from('.'),
            pad0: 0,
        };
        let mut out_parts = [VnNumberFlowPartPod::default(); 96];
        let mut count = 0u32;
        // SAFETY: Valid UTF-8 request and 96-element output slice.
        let rc = unsafe {
            vn_number_flow_split_utf8(&raw const req, out_parts.as_mut_ptr(), 96, &raw mut count)
        };
        assert_eq!((rc, count), (0, 80));
        assert_eq!((out_parts[0].slot, out_parts[79].slot), (79, 0));
    }
}
