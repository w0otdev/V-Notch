//! Pure safe rectangle, frame validation, and pixel blending helpers for Magnifier & `BackdropComposite`.

/// Integer screen-space rectangle (`left`, `top`, `right`, `bottom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaptureRect {
    /// Left edge X.
    pub left: i32,
    /// Top edge Y.
    pub top: i32,
    /// Exclusive right edge X.
    pub right: i32,
    /// Exclusive bottom edge Y.
    pub bottom: i32,
}

impl CaptureRect {
    /// Creates a `CaptureRect` from origin `(x, y)` and dimensions `(w, h)`.
    #[must_use]
    pub const fn from_xywh(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x.saturating_add(width),
            bottom: y.saturating_add(height),
        }
    }

    /// Returns width (`max(0, right - left)`).
    #[must_use]
    pub const fn width(self) -> i32 {
        let w = self.right - self.left;
        if w > 0 { w } else { 0 }
    }

    /// Returns height (`max(0, bottom - top)`).
    #[must_use]
    pub const fn height(self) -> i32 {
        let h = self.bottom - self.top;
        if h > 0 { h } else { 0 }
    }

    /// Returns `true` if `self` is non-empty (`right > left && bottom > top`).
    #[must_use]
    pub const fn is_non_empty(self) -> bool {
        self.right > self.left && self.bottom > self.top
    }

    /// Returns the intersection of two rectangles if non-empty.
    #[must_use]
    pub fn intersect(self, other: Self) -> Option<Self> {
        let r = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        r.is_non_empty().then_some(r)
    }

    /// Returns the bounding union of two non-empty rectangles.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        if !self.is_non_empty() {
            return other;
        }
        if !other.is_non_empty() {
            return self;
        }
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// Metrics passed to [`is_complete_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceivedFrameMetrics {
    /// Requested width in pixels.
    pub requested_width: i32,
    /// Requested height in pixels.
    pub requested_height: i32,
    /// Received width in pixels.
    pub received_width: i32,
    /// Received height in pixels.
    pub received_height: i32,
    /// Received stride in bytes.
    pub received_stride: i32,
    /// Total buffer byte length.
    pub buffer_length: i32,
}

/// Checks whether a Magnifier callback frame buffer covers `(requested_width, requested_height)`.
#[must_use]
pub fn is_complete_frame(m: ReceivedFrameMetrics) -> bool {
    if m.requested_width <= 0
        || m.requested_height <= 0
        || m.received_width < m.requested_width
        || m.received_height < m.requested_height
    {
        return false;
    }
    let row_bytes = i64::from(m.requested_width) * 4;
    if i64::from(m.received_stride) < row_bytes {
        return false;
    }
    let required = (i64::from(m.requested_height) - 1) * i64::from(m.received_stride) + row_bytes;
    required <= i64::from(m.buffer_length)
}

/// Returns `true` when `outer` contains `inner` completely (`outer` non-empty).
#[must_use]
pub const fn contains_rect(outer: CaptureRect, inner: CaptureRect) -> bool {
    outer.is_non_empty()
        && inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

/// Adaptive padding for moving Magnifier crops (`[96, 192]`).
#[must_use]
pub fn moving_pad(width: i32, height: i32) -> i32 {
    (width.max(height) / 5).clamp(96, 192)
}

/// Clamps and pads `req` inside `virtual_screen`.
#[must_use]
pub fn pad_request(req: CaptureRect, pad: i32, virtual_screen: CaptureRect) -> CaptureRect {
    let left = virtual_screen.left.max(req.left.saturating_sub(pad));
    let top = virtual_screen.top.max(req.top.saturating_sub(pad));
    let right = virtual_screen.right.min(req.right.saturating_add(pad));
    let bottom = virtual_screen.bottom.min(req.bottom.saturating_add(pad));
    CaptureRect {
        left,
        top,
        right: left.saturating_add((right - left).max(1)),
        bottom: top.saturating_add((bottom - top).max(1)),
    }
}

/// Samples a 6x6 grid inside `req` to detect all-zero uninitialized DWM frames.
#[must_use]
pub fn is_uninitialized_zero_crop(
    completed: &[u8],
    completed_rect: CaptureRect,
    req: CaptureRect,
) -> bool {
    let cw = completed_rect.width();
    let ch = completed_rect.height();
    if cw <= 0 || ch <= 0 {
        return true;
    }
    let needed = usize::try_from(i64::from(cw) * i64::from(ch) * 4).unwrap_or(usize::MAX);
    if completed.len() < needed {
        return true;
    }
    let rw = req.width();
    let rh = req.height();
    let stride_px = usize::try_from(cw).unwrap_or(1);

    for row in 0..6i32 {
        let sample_y = (req.top - completed_rect.top + (rh - 1) * row / 5).clamp(0, ch - 1);
        let row_idx = usize::try_from(sample_y).unwrap_or(0);
        for col in 0..6i32 {
            let sample_x = (req.left - completed_rect.left + (rw - 1) * col / 5).clamp(0, cw - 1);
            let col_idx = usize::try_from(sample_x).unwrap_or(0);
            let off = (row_idx * stride_px + col_idx) * 4;
            if completed[off] | completed[off + 1] | completed[off + 2] | completed[off + 3] != 0 {
                return false;
            }
        }
    }
    true
}

/// Inputs for [`has_usable_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MagnifierCheckInput {
    /// Requested screen rectangle.
    pub req: CaptureRect,
    /// Virtual desktop rectangle.
    pub virtual_screen: CaptureRect,
    /// Cached completed frame rectangle.
    pub completed_rect: CaptureRect,
    /// Whether a completed frame is stored.
    pub has_completed: bool,
    /// Filter version active when frame was captured.
    pub completed_filter_version: i32,
    /// Current filter version.
    pub current_filter_version: i32,
    /// Age of frame in milliseconds (`now - completed_tick`).
    pub age_ms: i64,
    /// Freshness threshold (`500 ms`).
    pub fresh_ms: i64,
}

/// Checks whether the cached Magnifier frame covers `req`, matches filters, is fresh, and is non-zero.
#[must_use]
pub fn has_usable_frame(completed: &[u8], input: &MagnifierCheckInput) -> bool {
    let vx = input.virtual_screen.left;
    let vy = input.virtual_screen.top;
    let vr = i64::from(input.virtual_screen.right);
    let vb = i64::from(input.virtual_screen.bottom);
    if input.req.left.max(vx) < input.completed_rect.left
        || input.req.top.max(vy) < input.completed_rect.top
        || i64::from(input.req.right).min(vr) > i64::from(input.completed_rect.right)
        || i64::from(input.req.bottom).min(vb) > i64::from(input.completed_rect.bottom)
    {
        return false;
    }
    input.has_completed
        && input.completed_filter_version == input.current_filter_version
        && input.age_ms <= input.fresh_ms
        && !is_uninitialized_zero_crop(completed, input.completed_rect, input.req)
}

/// Copies a BGRA8 crop from `completed` (`completed_rect`) into `destination` (`req`),
/// clamping edge pixels when extending beyond `completed_rect`.
pub fn copy_crop(
    completed: &[u8],
    completed_rect: CaptureRect,
    req: CaptureRect,
    destination: &mut [u8],
) -> bool {
    let (cw, ch) = (completed_rect.width(), completed_rect.height());
    let (rw, rh) = (req.width(), req.height());
    if cw <= 0 || ch <= 0 || rw <= 0 || rh <= 0 {
        return false;
    }
    let cols_src = usize::try_from(cw).unwrap_or(0);
    let cols_dst = usize::try_from(rw).unwrap_or(0);
    let rows_dst = usize::try_from(rh).unwrap_or(0);
    let src_needed = cols_src
        .saturating_mul(usize::try_from(ch).unwrap_or(0))
        .saturating_mul(4);
    let dst_needed = cols_dst.saturating_mul(rows_dst).saturating_mul(4);
    if completed.len() < src_needed || destination.len() < dst_needed {
        return false;
    }

    let offset_x = i64::from(req.left) - i64::from(completed_rect.left);
    let offset_y = i64::from(req.top) - i64::from(completed_rect.top);
    let max_row = i64::from(ch - 1);
    let max_col = i64::from(cw - 1);
    let src_stride = cols_src * 4;
    let dst_stride = cols_dst * 4;

    for row in 0..rows_dst {
        let sy = usize::try_from((offset_y + i64::try_from(row).unwrap_or(0)).clamp(0, max_row))
            .unwrap_or(0);
        let src_row = &completed[sy * src_stride..(sy + 1) * src_stride];
        let dst_row = &mut destination[row * dst_stride..(row + 1) * dst_stride];
        copy_crop_row(src_row, dst_row, offset_x, (rw, cw, max_col));
    }
    true
}

fn copy_crop_row(src_row: &[u8], dst_row: &mut [u8], offset_x: i64, bounds: (i32, i32, i64)) {
    let (rw, cw, max_col) = bounds;
    if offset_x >= 0 && offset_x + i64::from(rw) <= i64::from(cw) {
        let sx = usize::try_from(offset_x).unwrap_or(0) * 4;
        dst_row.copy_from_slice(&src_row[sx..sx + dst_row.len()]);
        return;
    }
    for (col_idx, px_dst) in dst_row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let sx =
            usize::try_from((offset_x + i64::try_from(col_idx).unwrap_or(0)).clamp(0, max_col))
                .unwrap_or(0)
                * 4;
        px_dst.copy_from_slice(&src_row[sx..sx + 4]);
    }
}

fn push_non_empty_rect(
    next: &mut Vec<CaptureRect>,
    overflow: &mut bool,
    r: CaptureRect,
    max_rects: usize,
) {
    if !r.is_non_empty() || *overflow {
        return;
    }
    if next.len() >= max_rects {
        *overflow = true;
        return;
    }
    next.push(r);
}

fn split_rect_around_hit(
    next: &mut Vec<CaptureRect>,
    overflow: &mut bool,
    rects: (CaptureRect, CaptureRect),
    max_rects: usize,
) {
    let (r, hit) = rects;
    let top = CaptureRect {
        bottom: hit.top,
        ..r
    };
    let bot = CaptureRect {
        top: hit.bottom,
        ..r
    };
    let left = CaptureRect {
        top: hit.top,
        right: hit.left,
        bottom: hit.bottom,
        ..r
    };
    let right = CaptureRect {
        left: hit.right,
        top: hit.top,
        bottom: hit.bottom,
        ..r
    };
    for piece in [top, bot, left, right] {
        push_non_empty_rect(next, overflow, piece, max_rects);
    }
}

/// Subtracts an opaque `frame` rectangle from an uncovered rectangle list (`BackdropLayers::CoverOpaqueLayer`).
pub fn cover_opaque_layer(
    uncovered: &mut Vec<CaptureRect>,
    overflow: &mut bool,
    frame: CaptureRect,
    max_rects: usize,
) {
    if *overflow {
        return;
    }
    let mut next = Vec::with_capacity(uncovered.len().min(max_rects));
    for &r in uncovered.iter() {
        if let Some(hit) = r.intersect(frame) {
            split_rect_around_hit(&mut next, overflow, (r, hit), max_rects);
        } else {
            push_non_empty_rect(&mut next, overflow, r, max_rects);
        }
    }
    if !*overflow {
        *uncovered = next;
    }
}

/// Alpha summary of a captured window hit region (`InspectLayerHit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HitPixelSummary {
    /// At least one non-zero pixel exists.
    pub any_pixel: bool,
    /// Alpha blending is needed (semi-transparent or mixed alpha/zero pixels).
    pub needs_blend: bool,
    /// Every pixel is fully opaque (`alpha == 255`).
    pub all_opaque: bool,
}

#[inline]
fn row_all_opaque(row: &[u32]) -> bool {
    let (chunks, rem) = row.as_chunks::<8>();
    for c in chunks {
        if (c[0] & c[1] & c[2] & c[3] & c[4] & c[5] & c[6] & c[7]) < 0xFF00_0000 {
            return false;
        }
    }
    rem.iter().all(|&px| px >= 0xFF00_0000)
}

#[inline]
fn row_all_zero(row: &[u32]) -> bool {
    let (chunks, rem) = row.as_chunks::<8>();
    for c in chunks {
        if (c[0] | c[1] | c[2] | c[3] | c[4] | c[5] | c[6] | c[7]) != 0 {
            return false;
        }
    }
    rem.iter().all(|&px| px == 0)
}

#[inline]
fn row_has_nonzero_alpha(row: &[u32]) -> bool {
    let (chunks, rem) = row.as_chunks::<8>();
    for c in chunks {
        if ((c[0] | c[1] | c[2] | c[3] | c[4] | c[5] | c[6] | c[7]) & 0xFF00_0000) != 0 {
            return true;
        }
    }
    rem.iter().any(|&px| (px & 0xFF00_0000) != 0)
}

fn inspect_layer_hit_general(
    wpx: &[u32],
    stride_px: usize,
    hw: usize,
    hh: usize,
) -> HitPixelSummary {
    let (mut any_pixel, mut all_opaque, mut saw_alpha, mut saw_zero_alpha) =
        (false, true, false, false);
    for row in 0..hh {
        for &px in &wpx[row * stride_px..row * stride_px + hw] {
            let alpha = px >> 24;
            let zero_alpha = px == 0 || alpha == 0;
            saw_zero_alpha |= zero_alpha;
            saw_alpha |= !zero_alpha;
            any_pixel |= px != 0;
            all_opaque &= px != 0 || alpha == 255;
            if (zero_alpha && saw_alpha) || (!zero_alpha && (alpha < 255 || saw_zero_alpha)) {
                return HitPixelSummary {
                    any_pixel,
                    needs_blend: true,
                    all_opaque: false,
                };
            }
        }
    }
    HitPixelSummary {
        any_pixel,
        needs_blend: false,
        all_opaque,
    }
}

fn inspect_zero_prefix(wpx: &[u32], stride_px: usize, hw: usize, hh: usize) -> HitPixelSummary {
    for row in 0..hh {
        let slice = &wpx[row * stride_px..row * stride_px + hw];
        if !row_all_zero(slice) {
            let needs_blend =
                (row..hh).any(|r| row_has_nonzero_alpha(&wpx[r * stride_px..r * stride_px + hw]));
            return HitPixelSummary {
                any_pixel: true,
                needs_blend,
                all_opaque: false,
            };
        }
    }
    HitPixelSummary {
        any_pixel: false,
        needs_blend: false,
        all_opaque: false,
    }
}

/// Inspects `hw x hh` BGRA8 pixels in `wpx` (`stride_px` pixels per row) for alpha coverage.
#[must_use]
pub fn inspect_layer_hit(wpx: &[u32], stride_px: usize, hw: usize, hh: usize) -> HitPixelSummary {
    if hw == 0 || hh == 0 {
        return HitPixelSummary {
            any_pixel: false,
            needs_blend: false,
            all_opaque: true,
        };
    }
    let first = wpx[0];
    if first >= 0xFF00_0000 {
        let all_opaque =
            (0..hh).all(|row| row_all_opaque(&wpx[row * stride_px..row * stride_px + hw]));
        return HitPixelSummary {
            any_pixel: true,
            needs_blend: !all_opaque,
            all_opaque,
        };
    }
    if first == 0 {
        return inspect_zero_prefix(wpx, stride_px, hw, hh);
    }
    inspect_layer_hit_general(wpx, stride_px, hw, hh)
}

#[inline]
const fn blend_premul_channel(src_ch: u32, dst_ch: u32, inv_alpha: u32) -> u32 {
    let t = dst_ch * inv_alpha + 128;
    let sum = src_ch + ((t + (t >> 8)) >> 8);
    if sum < 255 { sum } else { 255 }
}

/// Geometry descriptor for [`blend_premultiplied_hit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlendRectRequest {
    /// Source stride in `u32` pixels.
    pub src_stride_px: usize,
    /// Destination stride in `u32` pixels.
    pub dst_stride_px: usize,
    /// Destination X offset in pixels.
    pub dst_x: usize,
    /// Destination Y offset in pixels.
    pub dst_y: usize,
    /// Hit rectangle width in pixels.
    pub hw: usize,
    /// Hit rectangle height in pixels.
    pub hh: usize,
}

/// Blends a premultiplied BGRA8 hit region (`src`) over `dst`, forcing opaque alpha (`0xFF`).
pub fn blend_premultiplied_hit(src: &[u32], dst: &mut [u32], req: BlendRectRequest) {
    for row in 0..req.hh {
        let src_row = &src[row * req.src_stride_px..row * req.src_stride_px + req.hw];
        let dst_off = (req.dst_y + row) * req.dst_stride_px + req.dst_x;
        let dst_row = &mut dst[dst_off..dst_off + req.hw];
        for col in 0..req.hw {
            let sp = src_row[col];
            if sp == 0 {
                dst_row[col] |= 0xFF00_0000;
                continue;
            }
            let alpha = sp >> 24;
            if alpha == 255 {
                dst_row[col] = sp;
                continue;
            }
            let inv = 255 - alpha;
            let tp = dst_row[col];
            let red = blend_premul_channel((sp >> 16) & 0xFF, (tp >> 16) & 0xFF, inv);
            let green = blend_premul_channel((sp >> 8) & 0xFF, (tp >> 8) & 0xFF, inv);
            let blue = blend_premul_channel(sp & 0xFF, tp & 0xFF, inv);
            dst_row[col] = 0xFF00_0000 | (red << 16) | (green << 8) | blue;
        }
    }
}

/// Metrics used by [`choose_strip_ttl_ms`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StripTtlInput {
    /// No dynamic window layers were composited (desktop wallpaper only).
    pub static_only: bool,
    /// At least one live WGC window layer participated.
    pub any_live_wgc: bool,
    /// At least one `PW_RENDERFULLCONTENT` window print participated.
    pub any_full_print: bool,
}

/// Selects strip cache TTL in milliseconds (`BackdropComposite::ChooseStripTtlMs`).
#[must_use]
pub const fn choose_strip_ttl_ms(input: StripTtlInput) -> i64 {
    if input.static_only {
        80
    } else if input.any_live_wgc {
        16
    } else if input.any_full_print {
        66
    } else {
        16
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    #[test]
    fn complete_frame_matches_baseline_edge_cases() {
        let case = |rw, rh, w, h, s, len| {
            is_complete_frame(ReceivedFrameMetrics {
                requested_width: rw,
                requested_height: rh,
                received_width: w,
                received_height: h,
                received_stride: s,
                buffer_length: len,
            })
        };
        assert!(case(10, 10, 10, 10, 40, 400));
        assert!(!case(10, 10, 10, 10, 40, 399));
        assert!(!case(10, 10, 9, 10, 40, 400));
        assert!(!case(10, 10, 10, 10, 36, 400));
        assert!(case(10, 10, 10, 10, 44, 440));
    }

    #[test]
    fn inspect_layer_hit_handles_gdi_opaque_zero_alpha_and_mixed_alpha() {
        let hit = |any_pixel, needs_blend, all_opaque| HitPixelSummary {
            any_pixel,
            needs_blend,
            all_opaque,
        };
        assert_eq!(
            inspect_layer_hit(&[0x0012_3456u32; 4], 2, 2, 2),
            hit(true, false, true)
        );
        assert_eq!(
            inspect_layer_hit(&[0u32; 4], 2, 2, 2),
            hit(false, false, false)
        );
        assert_eq!(
            inspect_layer_hit(&[0xFF00_0000u32; 4], 2, 2, 2),
            hit(true, false, true)
        );
        assert_eq!(
            inspect_layer_hit(&[0x0012_3456u32, 0x8012_3456u32, 0, 0], 2, 2, 2),
            hit(true, true, false)
        );
    }

    #[test]
    fn blend_premul_channel_shift_add_matches_exact_division_exhaustively() {
        for dst_ch in 0..=255u32 {
            for inv_alpha in 0..=255u32 {
                let t = dst_ch * inv_alpha + 128;
                let fast = (t + (t >> 8)) >> 8;
                let exact = (dst_ch * inv_alpha + 127) / 255;
                assert_eq!(fast, exact, "dst_ch={dst_ch} inv_alpha={inv_alpha}");
                assert_eq!(
                    blend_premul_channel(100, dst_ch, inv_alpha),
                    (100 + exact).min(255)
                );
            }
        }
    }

    #[test]
    fn inspect_layer_hit_fast_paths_match_reference_state_machine() {
        let classes = [0u32, 0x0012_3456, 0x7F11_2233, 0xFF44_5566];
        assert_eq!(
            inspect_layer_hit(&[], 0, 0, 0),
            inspect_layer_hit_general(&[], 0, 0, 0)
        );
        assert_eq!(
            inspect_layer_hit(&[0], 1, 0, 1),
            inspect_layer_hit_general(&[0], 1, 0, 1)
        );
        for &fill in &classes {
            for &patch in &classes {
                for pos in [0usize, 1, 7, 8, 9, 17, 19] {
                    let mut buf = vec![fill; 3 * 12];
                    let (row, col) = (pos / 10, pos % 10);
                    if row < 3 {
                        buf[row * 12 + col] = patch;
                    }
                    assert_eq!(
                        inspect_layer_hit(&buf, 12, 10, 3),
                        inspect_layer_hit_general(&buf, 12, 10, 3)
                    );
                }
            }
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn inspect_layer_hit_matches_reference_for_random_buffers(
            hw in 0usize..=18,
            hh in 0usize..=5,
            pad in 0usize..=4,
            kinds in prop::collection::vec(0u8..4, 18 * 5),
        ) {
            let stride = hw + pad;
            let palette = [0u32, 0x00AA_BBCC, 0x8012_3456, 0xFF01_0203];
            let mut buf = vec![0x7777_7777u32; hh * stride];
            for r in 0..hh {
                for c in 0..hw {
                    buf[r * stride + c] = palette[usize::from(kinds[r * hw + c])];
                }
            }
            prop_assert_eq!(
                inspect_layer_hit(&buf, stride, hw, hh),
                inspect_layer_hit_general(&buf, stride, hw, hh)
            );
        }

        #[test]
        fn pad_request_always_remains_within_virtual_screen_when_req_inside(
            rx in 0i32..400,
            ry in 0i32..300,
            rw in 1i32..200,
            rh in 1i32..200,
            pad in 0i32..200,
        ) {
            let vs = CaptureRect::from_xywh(0, 0, 1920, 1080);
            let req = CaptureRect::from_xywh(rx, ry, rw, rh);
            let padded = pad_request(req, pad, vs);
            prop_assert!(contains_rect(vs, padded));
            prop_assert!(contains_rect(padded, req));
        }
    }
}
