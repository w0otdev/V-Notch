//! Changed-row span detection and incremental upload copy (`GlassUploadDelta`).

use crate::error::VnCoreError;

/// Inclusive-start, exclusive-end row range `[top, bottom)` modified during upload delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChangedRowsSpan {
    /// First modified row index (`0` when unchanged).
    pub top: i32,
    /// Exclusive end row index (`0` when unchanged).
    pub bottom: i32,
}

/// Stride and geometry descriptor for [`copy_changed_rows`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadDeltaRequest {
    /// Source row stride in bytes (`>= row_bytes`).
    pub source_stride: i32,
    /// Destination row stride in bytes (`>= row_bytes`).
    pub destination_stride: i32,
    /// Active pixel bytes per row (`>= 0`).
    pub row_bytes: i32,
    /// Row count (`>= 0`).
    pub height: i32,
}

struct DeltaLayout {
    src_stride: usize,
    dst_stride: usize,
    row_bytes: usize,
    height: usize,
}

fn validate_delta_layout(
    src_len: usize,
    dst_len: usize,
    req: UploadDeltaRequest,
) -> Result<DeltaLayout, VnCoreError> {
    if req.row_bytes < 0
        || req.height < 0
        || req.source_stride < req.row_bytes
        || req.destination_stride < req.row_bytes
    {
        return Err(VnCoreError::InvalidArg(
            "invalid upload delta strides or dimensions",
        ));
    }
    let row_bytes = usize::try_from(req.row_bytes).unwrap_or(0);
    let height = usize::try_from(req.height).unwrap_or(0);
    let src_stride = usize::try_from(req.source_stride).unwrap_or(0);
    let dst_stride = usize::try_from(req.destination_stride).unwrap_or(0);
    if row_bytes > 0 && height > 0 {
        let min_src = (height - 1)
            .checked_mul(src_stride)
            .and_then(|o| o.checked_add(row_bytes))
            .ok_or(VnCoreError::InvalidArg("source stride overflow"))?;
        let min_dst = (height - 1)
            .checked_mul(dst_stride)
            .and_then(|o| o.checked_add(row_bytes))
            .ok_or(VnCoreError::InvalidArg("destination stride overflow"))?;
        if src_len < min_src || dst_len < min_dst {
            return Err(VnCoreError::InvalidArg(
                "upload delta slice smaller than height * stride",
            ));
        }
    }
    Ok(DeltaLayout {
        src_stride,
        dst_stride,
        row_bytes,
        height,
    })
}

#[inline]
fn chunk64_differs(a: &[u8; 64], b: &[u8; 64]) -> bool {
    let (ac, _) = a.as_chunks::<8>();
    let (bc, _) = b.as_chunks::<8>();
    let d0 = (u64::from_ne_bytes(ac[0]) ^ u64::from_ne_bytes(bc[0]))
        | (u64::from_ne_bytes(ac[1]) ^ u64::from_ne_bytes(bc[1]));
    let d1 = (u64::from_ne_bytes(ac[2]) ^ u64::from_ne_bytes(bc[2]))
        | (u64::from_ne_bytes(ac[3]) ^ u64::from_ne_bytes(bc[3]));
    let d2 = (u64::from_ne_bytes(ac[4]) ^ u64::from_ne_bytes(bc[4]))
        | (u64::from_ne_bytes(ac[5]) ^ u64::from_ne_bytes(bc[5]));
    let d3 = (u64::from_ne_bytes(ac[6]) ^ u64::from_ne_bytes(bc[6]))
        | (u64::from_ne_bytes(ac[7]) ^ u64::from_ne_bytes(bc[7]));
    (d0 | d1 | d2 | d3) != 0
}

#[inline]
fn find_first_diff_byte(a: &[u8], b: &[u8]) -> Option<usize> {
    let (a_chunks, a_rem) = a.as_chunks::<64>();
    let (b_chunks, b_rem) = b.as_chunks::<64>();
    for (idx, (ac, bc)) in a_chunks.iter().zip(b_chunks).enumerate() {
        if chunk64_differs(ac, bc) {
            let rel = ac.iter().zip(bc).position(|(x, y)| x != y)?;
            return Some(idx * 64 + rel);
        }
    }
    let rem_rel = a_rem.iter().zip(b_rem).position(|(x, y)| x != y)?;
    Some(a_chunks.len() * 64 + rem_rel)
}

#[inline]
fn find_last_diff_byte(a: &[u8], b: &[u8]) -> Option<usize> {
    let (a_chunks, a_rem) = a.as_chunks::<64>();
    let (b_chunks, b_rem) = b.as_chunks::<64>();
    if a_rem != b_rem {
        let rel = a_rem.iter().zip(b_rem).rposition(|(x, y)| x != y)?;
        return Some(a_chunks.len() * 64 + rel);
    }
    for (idx, (ac, bc)) in a_chunks.iter().zip(b_chunks).enumerate().rev() {
        if chunk64_differs(ac, bc) {
            let rel = ac.iter().zip(bc).rposition(|(x, y)| x != y)?;
            return Some(idx * 64 + rel);
        }
    }
    None
}

fn copy_changed_rows_contiguous(
    source: &[u8],
    destination: &mut [u8],
    row_bytes: usize,
    height: usize,
) -> ChangedRowsSpan {
    let total = height * row_bytes;
    let Some(first_diff) = find_first_diff_byte(&source[..total], &destination[..total]) else {
        return ChangedRowsSpan::default();
    };
    let top = first_diff / row_bytes;
    let tail_start = (top + 1) * row_bytes;
    let bottom = find_last_diff_byte(&source[tail_start..total], &destination[tail_start..total])
        .map_or(top + 1, |rel| (tail_start + rel) / row_bytes + 1);
    let start = top * row_bytes;
    let end = bottom * row_bytes;
    destination[start..end].copy_from_slice(&source[start..end]);
    ChangedRowsSpan {
        top: i32::try_from(top).unwrap_or(i32::MAX),
        bottom: i32::try_from(bottom).unwrap_or(i32::MAX),
    }
}

/// Finds the minimal dirty row span `[top, bottom)` between `source` and `destination`,
/// copies only that span into `destination`, and returns `(top, bottom)`.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on negative sizes, strides `< row_bytes`, or short slices.
pub fn copy_changed_rows(
    source: &[u8],
    destination: &mut [u8],
    req: UploadDeltaRequest,
) -> Result<ChangedRowsSpan, VnCoreError> {
    let layout = validate_delta_layout(source.len(), destination.len(), req)?;
    if layout.row_bytes == 0 || layout.height == 0 {
        return Ok(ChangedRowsSpan::default());
    }
    if layout.src_stride == layout.row_bytes && layout.dst_stride == layout.row_bytes {
        return Ok(copy_changed_rows_contiguous(
            source,
            destination,
            layout.row_bytes,
            layout.height,
        ));
    }

    let rows_differ = |y: usize| -> bool {
        let s_off = y * layout.src_stride;
        let d_off = y * layout.dst_stride;
        source[s_off..s_off + layout.row_bytes] != destination[d_off..d_off + layout.row_bytes]
    };

    let Some(top) = (0..layout.height).find(|&y| rows_differ(y)) else {
        return Ok(ChangedRowsSpan::default());
    };
    let bottom = (top + 1..layout.height)
        .rev()
        .find(|&y| rows_differ(y))
        .map_or(top + 1, |y| y + 1);

    for y in top..bottom {
        let s_off = y * layout.src_stride;
        let d_off = y * layout.dst_stride;
        destination[d_off..d_off + layout.row_bytes]
            .copy_from_slice(&source[s_off..s_off + layout.row_bytes]);
    }

    Ok(ChangedRowsSpan {
        top: i32::try_from(top).unwrap_or(i32::MAX),
        bottom: i32::try_from(bottom).unwrap_or(i32::MAX),
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::glass::miri_safe_proptest_config;

    #[test]
    fn contiguous_changed_rows_matches_row_scan_exact_spans() {
        for row_bytes in [1usize, 13, 64, 65, 256] {
            let height = 9;
            let total = row_bytes * height;
            let src = vec![0x3Cu8; total];
            let mut dst = src.clone();
            let req = UploadDeltaRequest {
                source_stride: i32::try_from(row_bytes).unwrap(),
                destination_stride: i32::try_from(row_bytes).unwrap(),
                row_bytes: i32::try_from(row_bytes).unwrap(),
                height: i32::try_from(height).unwrap(),
            };
            assert_eq!(
                copy_changed_rows(&src, &mut dst, req).unwrap(),
                ChangedRowsSpan::default()
            );
            for (r0, r1) in [(0, 0), (8, 8), (2, 2), (1, 7), (0, 8)] {
                let mut d = src.clone();
                d[r0 * row_bytes] ^= 0xFF;
                d[r1 * row_bytes + row_bytes - 1] ^= 0x01;
                let span = copy_changed_rows(&src, &mut d, req).unwrap();
                assert_eq!(
                    span,
                    ChangedRowsSpan {
                        top: i32::try_from(r0).unwrap(),
                        bottom: i32::try_from(r1 + 1).unwrap(),
                    }
                );
                assert_eq!(d, src);
            }
        }
    }

    #[test]
    fn contiguous_changed_rows_handles_multi_block_boundaries() {
        let (row_bytes, height) = (2048usize, 40usize);
        let src = vec![0x5Au8; row_bytes * height];
        let req = UploadDeltaRequest {
            source_stride: 2048,
            destination_stride: 2048,
            row_bytes: 2048,
            height: 40,
        };
        for (r0, r1) in [(0, 0), (15, 16), (16, 31), (17, 39), (39, 39), (32, 35)] {
            let mut dst = src.clone();
            dst[r0 * row_bytes + 3] ^= 1;
            dst[r1 * row_bytes + row_bytes - 1] ^= 1;
            let span = copy_changed_rows(&src, &mut dst, req).unwrap();
            assert_eq!(
                span,
                ChangedRowsSpan {
                    top: i32::try_from(r0).unwrap(),
                    bottom: i32::try_from(r1 + 1).unwrap(),
                }
            );
            assert_eq!(dst, src);
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn copy_changed_rows_makes_active_bytes_equal(
            row_bytes in 1usize..=24,
            src_pad in 0usize..=8,
            dst_pad in 0usize..=8,
            height in 1usize..=12,
            mut src in prop::collection::vec(any::<u8>(), 32 * 12),
            mut dst in prop::collection::vec(any::<u8>(), 32 * 12),
        ) {
            let src_stride = row_bytes + src_pad;
            let dst_stride = row_bytes + dst_pad;
            src.truncate(height * src_stride);
            dst.truncate(height * dst_stride);
            let req = UploadDeltaRequest {
                source_stride: i32::try_from(src_stride).unwrap(),
                destination_stride: i32::try_from(dst_stride).unwrap(),
                row_bytes: i32::try_from(row_bytes).unwrap(),
                height: i32::try_from(height).unwrap(),
            };
            let span = copy_changed_rows(&src, &mut dst, req).unwrap();
            prop_assert!(span.top >= 0 && span.bottom >= span.top && span.bottom <= req.height);
            for y in 0..height {
                let s = &src[y * src_stride..y * src_stride + row_bytes];
                let d = &dst[y * dst_stride..y * dst_stride + row_bytes];
                prop_assert_eq!(d, s);
            }
        }
    }
}
