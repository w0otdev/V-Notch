//! YOLOX-Nano `3549x85` tensor decoding and per-class greedy NMS.

use std::cmp::Ordering;

use crate::error::VnCoreError;
use crate::imaging::CoreDetection;

/// Total anchor rows emitted by YOLOX-Nano (`52^2 + 26^2 + 13^2 = 3549`).
pub const YOLOX_ANCHORS: usize = 3549;
/// Channels per YOLOX-Nano anchor (`[cx, cy, w, h, obj, 80 classes]`).
pub const YOLOX_CHANNELS: usize = 85;

const CONFIDENCE_THRESHOLD: f32 = 0.35;
const PERSON_CONFIDENCE_THRESHOLD: f32 = 0.10;
const NMS_THRESHOLD: f32 = 0.50;
const MIN_AREA_RATIO: f32 = 0.02;
const MIN_PERSON_AREA_RATIO: f32 = 0.005;
const INLINE_DETECTION_CAP: usize = 128;

/// Counts and written slice length returned by [`parse_yolox_and_nms`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct YoloxDecodeOutcome {
    /// Detections passing confidence & area thresholds before NMS.
    pub raw_count: usize,
    /// Detections surviving per-class greedy NMS.
    pub nms_count: usize,
    /// Number of detections written into `out_detections`.
    pub written: usize,
}

/// Applies per-class greedy NMS in-place on `detections` sorted by descending confidence.
pub fn apply_nms_in_place(detections: &mut Vec<CoreDetection>) {
    let kept = apply_nms_slice_in_place(detections.as_mut_slice());
    detections.truncate(kept);
}

/// Copies `in_detections` into `out_detections` after per-class greedy NMS, returning total `nms_count`.
///
/// # Errors
/// Returns [`VnCoreError::BufferTooSmall`] if `out_detections.len() < nms_count`.
pub fn apply_nms_to_slice(
    in_detections: &[CoreDetection],
    out_detections: &mut [CoreDetection],
) -> Result<usize, VnCoreError> {
    if in_detections.is_empty() {
        return Ok(0);
    }

    let mut stack_buf = [CoreDetection::default(); INLINE_DETECTION_CAP];
    let mut heap_buf: Vec<CoreDetection> = Vec::new();
    let work: &mut [CoreDetection] = if in_detections.len() <= INLINE_DETECTION_CAP {
        stack_buf[..in_detections.len()].copy_from_slice(in_detections);
        &mut stack_buf[..in_detections.len()]
    } else {
        heap_buf.extend_from_slice(in_detections);
        heap_buf.as_mut_slice()
    };

    let kept = apply_nms_slice_in_place(work);
    let required = u32::try_from(kept).unwrap_or(u32::MAX);
    if out_detections.len() < kept {
        return Err(VnCoreError::BufferTooSmall { required });
    }
    out_detections[..kept].copy_from_slice(&work[..kept]);
    Ok(kept)
}

/// Decodes YOLOX-Nano `3549x85` output tensor and runs per-class greedy NMS.
///
/// Always populates `raw_count` and `nms_count` in [`YoloxDecodeOutcome`]; callers check
/// `outcome.written < outcome.nms_count` for `VN_ERR_BUFFER_TOO_SMALL`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if dimensions, `scale`, or tensor length are invalid.
pub fn parse_yolox_and_nms(
    buffer: &[f32],
    img_dims: [i32; 2],
    scale: f32,
    out_detections: &mut [CoreDetection],
) -> Result<YoloxDecodeOutcome, VnCoreError> {
    let [img_width, img_height] = img_dims;
    if img_width <= 0
        || img_height <= 0
        || !scale.is_finite()
        || scale <= 0.0
        || buffer.len() < YOLOX_ANCHORS * YOLOX_CHANNELS
    {
        return Err(VnCoreError::InvalidArg("invalid YOLOX decode inputs"));
    }

    let mut stack_buf = [CoreDetection::default(); INLINE_DETECTION_CAP];
    let mut stack_len = 0usize;
    let mut overflow: Vec<CoreDetection> = Vec::new();
    decode_all_anchors(
        buffer,
        (img_dims, scale),
        &mut stack_buf,
        (&mut stack_len, &mut overflow),
    );

    let work: &mut [CoreDetection] = if overflow.is_empty() {
        &mut stack_buf[..stack_len]
    } else {
        overflow.as_mut_slice()
    };
    let raw_count = work.len();
    let nms_count = apply_nms_slice_in_place(work);
    let written = copy_nms_output(&work[..nms_count], out_detections);
    Ok(YoloxDecodeOutcome {
        raw_count,
        nms_count,
        written,
    })
}

fn copy_nms_output(src: &[CoreDetection], dst: &mut [CoreDetection]) -> usize {
    if dst.len() >= src.len() {
        dst[..src.len()].copy_from_slice(src);
        src.len()
    } else {
        0
    }
}

fn decode_all_anchors(
    buffer: &[f32],
    decode_ctx: ([i32; 2], f32),
    stack_buf: &mut [CoreDetection; INLINE_DETECTION_CAP],
    out_state: (&mut usize, &mut Vec<CoreDetection>),
) {
    let (img_dims, scale) = decode_ctx;
    let (stack_len, overflow) = out_state;
    let mut prediction = 0usize;
    for stride in [8i32, 16, 32] {
        let grid_size = 416 / stride;
        for y in 0..grid_size {
            for x in 0..grid_size {
                if let Some(det) = try_extract_prediction(
                    &buffer[prediction * YOLOX_CHANNELS..(prediction + 1) * YOLOX_CHANNELS],
                    img_dims,
                    scale,
                    [x, y, stride],
                ) {
                    push_detection(det, stack_buf, stack_len, overflow);
                }
                prediction += 1;
            }
        }
    }
}

#[inline]
fn push_detection(
    det: CoreDetection,
    stack_buf: &mut [CoreDetection; INLINE_DETECTION_CAP],
    stack_len: &mut usize,
    overflow: &mut Vec<CoreDetection>,
) {
    if !overflow.is_empty() {
        overflow.push(det);
    } else if *stack_len < INLINE_DETECTION_CAP {
        stack_buf[*stack_len] = det;
        *stack_len += 1;
    } else {
        overflow.extend_from_slice(stack_buf);
        overflow.push(det);
    }
}

fn apply_nms_slice_in_place(detections: &mut [CoreDetection]) -> usize {
    if detections.len() <= 1 {
        return detections.len();
    }
    detections.sort_by(|a, b| compare_confidence_desc(a.confidence, b.confidence));

    let mut kept = 0usize;
    for i in 0..detections.len() {
        let cand = detections[i];
        let suppressed = detections[..kept]
            .iter()
            .any(|k| k.class_id == cand.class_id && iou(k, &cand) > NMS_THRESHOLD);
        if !suppressed {
            detections[kept] = cand;
            kept += 1;
        }
    }
    kept
}

#[inline]
fn compare_confidence_desc(a: f32, b: f32) -> Ordering {
    match (a.is_finite(), b.is_finite()) {
        (false, false) => Ordering::Equal,
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (true, true) => b.partial_cmp(&a).unwrap_or(Ordering::Equal),
    }
}

fn try_extract_prediction(
    row: &[f32],
    img_dims: [i32; 2],
    scale: f32,
    grid: [i32; 3],
) -> Option<CoreDetection> {
    let [center_x, center_y, raw_w, raw_h, objectness] = [row[0], row[1], row[2], row[3], row[4]];
    if !center_x.is_finite()
        || !center_y.is_finite()
        || !raw_w.is_finite()
        || !raw_h.is_finite()
        || !objectness.is_finite()
        || !(PERSON_CONFIDENCE_THRESHOLD..=1.0).contains(&objectness)
    {
        return None;
    }

    let (max_class_score, max_class_id) = best_class(&row[5..85])?;
    let confidence = max_class_score * objectness;
    let threshold = if max_class_id == 0 {
        PERSON_CONFIDENCE_THRESHOLD
    } else {
        CONFIDENCE_THRESHOLD
    };
    if !confidence.is_finite() || confidence < threshold {
        return None;
    }

    decode_box(
        [center_x, center_y, raw_w, raw_h],
        img_dims,
        grid,
        (scale, confidence, max_class_id),
    )
}

#[inline]
fn best_class(scores: &[f32]) -> Option<(f32, i32)> {
    let mut best = 0.0f32;
    let mut best_id = -1i32;
    for (idx, &score) in scores.iter().enumerate() {
        if score.is_finite() && score > best && score <= 1.0 {
            best = score;
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_possible_wrap,
                reason = "idx in 0..80"
            )]
            {
                best_id = idx as i32;
            }
        }
    }
    (best_id >= 0).then_some((best, best_id))
}

#[allow(
    clippy::cast_precision_loss,
    reason = "img_width/height, grid coords fit f32"
)]
fn decode_box(
    raw: [f32; 4],
    img_dims: [i32; 2],
    grid: [i32; 3],
    meta: (f32, f32, i32),
) -> Option<CoreDetection> {
    let (scale, confidence, class_id) = meta;
    let [grid_x, grid_y, stride] = grid;
    let stride_f = stride as f32;
    let cx = (raw[0] + grid_x as f32) * stride_f;
    let cy = (raw[1] + grid_y as f32) * stride_f;
    let w = raw[2].exp() * stride_f;
    let h = raw[3].exp() * stride_f;
    if !cx.is_finite() || !cy.is_finite() || !w.is_finite() || !h.is_finite() {
        return None;
    }

    let (max_w, max_h) = (img_dims[0] as f32, img_dims[1] as f32);
    let (left_raw, top_raw) = ((cx - w / 2.0) / scale, (cy - h / 2.0) / scale);
    let (right_raw, bottom_raw) = ((cx + w / 2.0) / scale, (cy + h / 2.0) / scale);
    if !left_raw.is_finite()
        || !top_raw.is_finite()
        || !right_raw.is_finite()
        || !bottom_raw.is_finite()
    {
        return None;
    }

    let (x1, y1) = (left_raw.clamp(0.0, max_w), top_raw.clamp(0.0, max_h));
    let (x2, y2) = (right_raw.clamp(0.0, max_w), bottom_raw.clamp(0.0, max_h));
    is_valid_decoded_box([x1, y1, x2, y2], [max_w, max_h], class_id).then_some(CoreDetection {
        x1,
        y1,
        x2,
        y2,
        confidence,
        class_id,
    })
}

fn is_valid_decoded_box(coords: [f32; 4], max_dims: [f32; 2], class_id: i32) -> bool {
    let [x1, y1, x2, y2] = coords;
    let [max_w, max_h] = max_dims;
    let area_ratio = ((x2 - x1) * (y2 - y1)) / (max_w * max_h);
    let min_ratio = if class_id == 0 {
        MIN_PERSON_AREA_RATIO
    } else {
        MIN_AREA_RATIO
    };
    area_ratio.is_finite() && area_ratio >= min_ratio && (x2 - x1) >= 5.0 && (y2 - y1) >= 5.0
}

fn iou(a: &CoreDetection, b: &CoreDetection) -> f32 {
    if !a.x1.is_finite()
        || !a.y1.is_finite()
        || !a.x2.is_finite()
        || !a.y2.is_finite()
        || !b.x1.is_finite()
        || !b.y1.is_finite()
        || !b.x2.is_finite()
        || !b.y2.is_finite()
    {
        return 0.0;
    }
    let inter_w = (a.x2.min(b.x2) - a.x1.max(b.x1)).max(0.0);
    let inter_h = (a.y2.min(b.y2) - a.y1.max(b.y1)).max(0.0);
    let inter_area = inter_w * inter_h;
    let area_a = (a.x2 - a.x1).max(0.0) * (a.y2 - a.y1).max(0.0);
    let area_b = (b.x2 - b.x1).max(0.0) * (b.y2 - b.y1).max(0.0);
    let denom = area_a + area_b - inter_area + 1e-6;
    if denom > 0.0 && denom.is_finite() {
        inter_area / denom
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn nms_suppresses_overlapping_same_class_and_keeps_other_class() {
        let mut buf = vec![0.0f32; YOLOX_ANCHORS * YOLOX_CHANNELS];
        let a = 3425 * YOLOX_CHANNELS;
        buf[a + 4] = 0.9;
        buf[a + 5] = 0.9;
        let b = 2872 * YOLOX_CHANNELS;
        buf[b + 2] = std::f32::consts::LN_2;
        buf[b + 3] = std::f32::consts::LN_2;
        buf[b + 4] = 0.5;
        buf[b + 5] = 0.8;
        let c = 3420 * YOLOX_CHANNELS;
        buf[c + 2] = 1.0;
        buf[c + 3] = 1.0;
        buf[c + 4] = 0.8;
        buf[c + 5 + 16] = 0.9;

        let mut out = [CoreDetection::default(); 8];
        let res = parse_yolox_and_nms(&buf, [416, 208], 1.0, &mut out).unwrap();
        assert_eq!(res.raw_count, 3);
        assert_eq!(res.nms_count, 2);
        assert_eq!(out[0].class_id, 0);
        assert_eq!(out[1].class_id, 16);
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn nms_is_idempotent_and_monotonic(
            coords in prop::collection::vec((0.0f32..100.0, 0.0f32..100.0, 5.0f32..50.0, 5.0f32..50.0, 0.1f32..1.0, 0i32..5), 0..32)
        ) {
            let dets: Vec<CoreDetection> = coords.into_iter().map(|(x, y, w, h, conf, cls)| CoreDetection {
                x1: x, y1: y, x2: x + w, y2: y + h, confidence: conf, class_id: cls,
            }).collect();
            let mut once = vec![CoreDetection::default(); dets.len()];
            let n1 = apply_nms_to_slice(&dets, &mut once).unwrap();
            let mut twice = vec![CoreDetection::default(); n1];
            let n2 = apply_nms_to_slice(&once[..n1], &mut twice).unwrap();
            prop_assert_eq!(n1, n2);
            for w in once[..n1].windows(2) {
                prop_assert!(w[0].confidence >= w[1].confidence);
            }
        }
    }
}
