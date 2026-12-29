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

fn copy_changed_rows_contiguous(
    source: &[u8],
    destination: &mut [u8],
    row_bytes: usize,
    height: usize,
) -> ChangedRowsSpan {
    let total = height * row_bytes;
    let src_rows = source[..total].chunks_exact(row_bytes);
    let dst_rows = destination[..total].chunks_exact(row_bytes);
    let Some(top) = src_rows
        .clone()
        .zip(dst_rows.clone())
        .position(|(s, d)| s != d)
    else {
        return ChangedRowsSpan::default();
    };
    let bottom = src_rows
        .zip(dst_rows)
        .skip(top + 1)
        .rposition(|(s, d)| s != d)
        .map_or(top + 1, |rel| top + 2 + rel);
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
