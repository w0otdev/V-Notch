//! `SmartCrop` detection filtering, coordinate translation, hybrid partitioning, and crop rect math.

use crate::error::VnCoreError;
use crate::imaging::{CoreDetection, CoreRect, SubjectBounds};

const SUBJECT_MARGIN_RATIO: f32 = 0.15;
const MIN_CROP_RATIO: f32 = 0.45;

/// Partition counts returned by [`partition_hybrid_candidates`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HybridPartition {
    /// Total person detections (`class_id == 0`) in source.
    pub person_count: usize,
    /// Total non-person detections (`class_id != 0`) in source.
    pub object_count: usize,
    /// Number of candidate detections written to the output buffer.
    pub kept_count: usize,
    /// True when prominent-person mode is active.
    pub is_person_mode: bool,
}

/// Output counts returned by [`translate_crop_detections`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TranslateOutcome {
    /// Number of detections successfully written into `out_dst`.
    pub written: usize,
    /// True if `out_dst` ran out of capacity before all valid boxes were written.
    pub buffer_too_small: bool,
}

/// Returns priority multiplier for COCO `class_id` (persons > animals > common objects).
#[inline]
#[must_use]
pub const fn class_priority(class_id: i32) -> f32 {
    if class_id == 0 {
        5.0
    } else if class_id >= 14 && class_id <= 23 {
        2.5
    } else if class_id == 39 || (class_id >= 41 && class_id <= 79) {
        2.0
    } else {
        1.0
    }
}

/// Selects the unique prominent person detection (`>= 50%` of best person confidence), if exactly one exists.
#[must_use]
pub fn select_single_prominent_person(detections: &[CoreDetection]) -> Option<CoreDetection> {
    let mut best_confidence: Option<f32> = None;
    for d in detections.iter().filter(|d| d.class_id == 0) {
        match best_confidence {
            None => {
                best_confidence = Some(d.confidence);
                if d.confidence.is_nan() {
                    break;
                }
            }
            Some(_) if d.confidence.is_nan() => {
                best_confidence = Some(d.confidence);
                break;
            }
            Some(best) if d.confidence > best => {
                best_confidence = Some(d.confidence);
            }
            Some(_) => {}
        }
    }

    let best = best_confidence?;
    let min_confidence = best * 0.5;
    let mut match_count = 0usize;
    let mut chosen = CoreDetection::default();

    for d in detections.iter().filter(|d| d.class_id == 0) {
        if d.confidence.is_nan() || min_confidence.is_nan() || d.confidence < min_confidence {
            continue;
        }
        match_count += 1;
        if match_count > 1 {
            return None;
        }
        chosen = *d;
    }

    (match_count == 1).then_some(chosen)
}

#[inline]
fn clamp_f32_preserve_nan(v: f32, lo: f32, hi: f32) -> f32 {
    if v.is_nan() {
        v
    } else if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// Translates `src` detections into coordinates relative to `crop`, clipping to `[0, crop.width/height]`.
#[allow(clippy::cast_precision_loss, reason = "Crop dimensions fit f32")]
#[must_use]
pub fn translate_crop_detections(
    src: &[CoreDetection],
    crop: CoreRect,
    out_dst: &mut [CoreDetection],
) -> TranslateOutcome {
    if src.is_empty() || crop.width <= 0 || crop.height <= 0 {
        return TranslateOutcome::default();
    }
    let fx = crop.x as f32;
    let fy = crop.y as f32;
    let fw = crop.width as f32;
    let fh = crop.height as f32;

    let mut written = 0usize;
    for &item in src {
        let mut t = item;
        t.x1 = clamp_f32_preserve_nan(t.x1 - fx, 0.0, fw);
        t.x2 = clamp_f32_preserve_nan(t.x2 - fx, 0.0, fw);
        t.y1 = clamp_f32_preserve_nan(t.y1 - fy, 0.0, fh);
        t.y2 = clamp_f32_preserve_nan(t.y2 - fy, 0.0, fh);
        if !t.x1.is_nan()
            && !t.x2.is_nan()
            && !t.y1.is_nan()
            && !t.y2.is_nan()
            && t.x2 > t.x1
            && t.y2 > t.y1
        {
            if written >= out_dst.len() {
                return TranslateOutcome {
                    written,
                    buffer_too_small: true,
                };
            }
            out_dst[written] = t;
            written += 1;
        }
    }
    TranslateOutcome {
        written,
        buffer_too_small: false,
    }
}

/// Partitions `src` into person-mode (a dominant portrait or similarly confident peers) or objects.
///
/// # Errors
/// Returns [`VnCoreError::BufferTooSmall`] if `out_candidates.len() < src.len()`.
pub fn partition_hybrid_candidates(
    src: &[CoreDetection],
    out_candidates: &mut [CoreDetection],
) -> Result<HybridPartition, VnCoreError> {
    if src.is_empty() {
        return Ok(HybridPartition::default());
    }
    if out_candidates.len() < src.len() {
        return Err(VnCoreError::BufferTooSmall {
            required: u32::try_from(src.len()).unwrap_or(u32::MAX),
        });
    }

    let person_count = copy_matching_class(src, out_candidates, true);
    let object_count = src.len() - person_count;
    if person_count >= 1 {
        let kept_count = filter_top_persons(&mut out_candidates[..person_count]);
        return Ok(HybridPartition {
            person_count,
            object_count,
            kept_count,
            is_person_mode: true,
        });
    }

    let written = copy_matching_class(src, out_candidates, false);
    Ok(HybridPartition {
        person_count: 0,
        object_count,
        kept_count: written,
        is_person_mode: false,
    })
}

fn copy_matching_class(
    src: &[CoreDetection],
    dst: &mut [CoreDetection],
    want_person: bool,
) -> usize {
    let mut written = 0usize;
    for &d in src {
        if (d.class_id == 0) == want_person {
            dst[written] = d;
            written += 1;
        }
    }
    written
}

fn filter_top_persons(persons: &mut [CoreDetection]) -> usize {
    if let Some(largest_index) = dominant_portrait_index(persons) {
        persons[0] = persons[largest_index];
        return 1;
    }

    let mut best_confidence = persons[0].confidence;
    if !best_confidence.is_nan() {
        for p in &persons[1..] {
            if p.confidence.is_nan() {
                best_confidence = p.confidence;
                break;
            }
            if p.confidence > best_confidence {
                best_confidence = p.confidence;
            }
        }
    }

    let min_confidence = best_confidence * 0.5;
    let mut kept = 0usize;
    for i in 0..persons.len() {
        let c = persons[i].confidence;
        let less_than = !c.is_nan() && !min_confidence.is_nan() && c < min_confidence;
        if !less_than {
            persons[kept] = persons[i];
            kept += 1;
        }
    }
    kept
}

fn dominant_portrait_index(persons: &[CoreDetection]) -> Option<usize> {
    let area = |p: &CoreDetection| (p.x2 - p.x1).max(0.0) * (p.y2 - p.y1).max(0.0);
    if let Some((largest_index, largest)) = persons
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| area(a).total_cmp(&area(b)))
    {
        let largest_area = area(largest);
        // Collage thumbnails repeat the singer at smaller scales; keep the main portrait centered.
        if largest_area.is_finite()
            && largest_area > 0.0
            && persons
                .iter()
                .enumerate()
                .all(|(index, person)| index == largest_index || area(person) <= largest_area * 0.5)
        {
            return Some(largest_index);
        }
    }

    None
}

/// Selects the largest face box whose scaled center falls inside `person`.
#[must_use]
pub fn select_portrait_face(
    face_boxes: &[CoreRect],
    scale: f64,
    person: &CoreDetection,
) -> Option<CoreDetection> {
    if face_boxes.is_empty() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }

    let mut best: Option<CoreDetection> = None;
    let mut best_area = 0.0f32;
    for b in face_boxes {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "Scaled coordinates fit f32"
        )]
        let cand = CoreDetection {
            x1: (f64::from(b.x) / scale) as f32,
            y1: (f64::from(b.y) / scale) as f32,
            x2: ((i64::from(b.x) + i64::from(b.width)) as f64 / scale) as f32,
            y2: ((i64::from(b.y) + i64::from(b.height)) as f64 / scale) as f32,
            confidence: 0.0,
            class_id: 0,
        };
        let cx = f32::midpoint(cand.x1, cand.x2);
        let cy = f32::midpoint(cand.y1, cand.y2);
        let area = (cand.x2 - cand.x1) * (cand.y2 - cand.y1);
        if cx.is_nan() || cy.is_nan() || area.is_nan() {
            continue;
        }
        let outside_person = cx < person.x1 || cx > person.x2 || cy < person.y1 || cy > person.y2;
        if outside_person || area <= best_area {
            continue;
        }
        best_area = area;
        best = Some(cand);
    }
    best
}

/// Finds the dominant subject's normalized bounds across YOLOX detections.
#[allow(clippy::cast_precision_loss, reason = "Image dimensions fit f32")]
#[must_use]
pub fn find_best_subject_bounds(
    detections: &[CoreDetection],
    img_width: i32,
    img_height: i32,
) -> Option<SubjectBounds> {
    if detections.is_empty() || img_width <= 0 || img_height <= 0 {
        return None;
    }
    let img_area = (img_width as f32) * (img_height as f32);
    if !img_area.is_finite() || img_area <= 0.0 {
        return None;
    }

    let mut candidates = vec![CoreDetection::default(); detections.len()];
    let partition = partition_hybrid_candidates(detections, &mut candidates).ok()?;
    let mut best: Option<&CoreDetection> = None;
    let mut best_score = -f32::MAX;
    for d in &candidates[..partition.kept_count] {
        if let Some(score) = score_subject_detection(d, img_width, img_height, img_area)
            && score > best_score
        {
            best_score = score;
            best = Some(d);
        }
    }

    let b = best?;
    let w_f = img_width as f32;
    let h_f = img_height as f32;
    let cy = if b.class_id == 0 {
        (b.y1 + (b.y2 - b.y1) * 0.12) / h_f
    } else {
        f32::midpoint(b.y1, b.y2) / h_f
    };
    Some(SubjectBounds {
        center_x: f32::midpoint(b.x1, b.x2) / w_f,
        center_y: cy,
        width: (b.x2 - b.x1) / w_f,
        height: (b.y2 - b.y1) / h_f,
        confidence: b.confidence,
        class_id: b.class_id,
    })
}

fn score_subject_detection(
    d: &CoreDetection,
    img_width: i32,
    img_height: i32,
    img_area: f32,
) -> Option<f32> {
    if !d.x1.is_finite()
        || !d.y1.is_finite()
        || !d.x2.is_finite()
        || !d.y2.is_finite()
        || !d.confidence.is_finite()
    {
        return None;
    }
    let area = (d.x2 - d.x1) * (d.y2 - d.y1);
    if (d.x2 - d.x1) <= 0.0 || (d.y2 - d.y1) <= 0.0 || !area.is_finite() || area <= 0.0 {
        return None;
    }
    let score = d.confidence
        * class_priority(d.class_id)
        * (area / img_area).sqrt()
        * center_weight(d, img_width, img_height);
    score.is_finite().then_some(score)
}

/// Computes a square portrait crop rectangle centered above the detected face.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `width <= 0` or `height <= 0`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Bounded dimensions"
)]
pub fn get_portrait_crop_rect(
    face: &CoreDetection,
    width: i32,
    height: i32,
) -> Result<CoreRect, VnCoreError> {
    if width <= 0 || height <= 0 {
        return Err(VnCoreError::InvalidArg(
            "portrait crop dimensions must be positive",
        ));
    }
    let face_h = if face.y1.is_finite() && face.y2.is_finite() {
        (face.y2 - face.y1).max(0.0)
    } else {
        0.0
    };
    let face_w = if face.x1.is_finite() && face.x2.is_finite() {
        (face.x2 - face.x1).max(0.0)
    } else {
        0.0
    };
    let min_dim = width.min(height).max(1) as f32;
    let raw_desired = (face_h * 2.15).max(face_w * 3.0);
    let desired = if raw_desired.is_finite() {
        raw_desired
    } else {
        min_dim
    };
    let side = desired.clamp(min_dim * MIN_CROP_RATIO, min_dim).ceil() as i32;
    let top = (if face.y1.is_finite() { face.y1 } else { 0.0 }) - face_h * 0.45;
    let cx = if face.x1.is_finite() && face.x2.is_finite() {
        f32::midpoint(face.x1, face.x2)
    } else {
        width as f32 / 2.0
    };
    Ok(build_crop_rect(
        [cx, top + side as f32 / 2.0],
        [width, height],
        side,
    ))
}

/// Computes an adaptive square crop rectangle around a single detected person.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `img_width <= 0` or `img_height <= 0`.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Bounded image dimensions and crop size"
)]
pub fn get_single_person_crop_rect(
    person: &CoreDetection,
    img_width: i32,
    img_height: i32,
    target_size: i32,
) -> Result<CoreRect, VnCoreError> {
    if img_width <= 0 || img_height <= 0 {
        return Err(VnCoreError::InvalidArg("image dimensions must be positive"));
    }
    let pw = if person.x1.is_finite() && person.x2.is_finite() {
        (person.x2 - person.x1).max(0.0)
    } else {
        0.0
    };
    let ph = if person.y1.is_finite() && person.y2.is_finite() {
        (person.y2 - person.y1).max(0.0)
    } else {
        0.0
    };
    let cx = f32::midpoint(person.x1, person.x2);
    let mut cy = f32::midpoint(person.y1, person.y2);
    // Keep the requested framing at image edges; build_crop_rect shifts it into bounds.
    let crop_size = compute_adaptive_crop_size([pw, ph], [img_width, img_height], target_size);
    if ph > crop_size as f32 && person.y1.is_finite() {
        cy = person.y1 - crop_size as f32 * 0.08 + crop_size as f32 / 2.0;
    }
    Ok(build_crop_rect(
        [cx, cy],
        [img_width, img_height],
        crop_size,
    ))
}

/// Computes an adaptive square crop rectangle framing a group of detected persons.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `persons` is empty or image dimensions are non-positive.
#[allow(clippy::cast_precision_loss, reason = "Image dimensions fit f32")]
pub fn get_group_person_crop_rect(
    persons: &[CoreDetection],
    img_width: i32,
    img_height: i32,
    target_size: i32,
) -> Result<CoreRect, VnCoreError> {
    if persons.is_empty() || img_width <= 0 || img_height <= 0 {
        return Err(VnCoreError::InvalidArg("invalid group crop inputs"));
    }
    let Some([min_x, min_y, max_x, max_y]) = group_bounding_box(persons) else {
        let fallback = compute_adaptive_crop_size([0.0, 0.0], [img_width, img_height], target_size);
        return Ok(build_crop_rect(
            [img_width as f32 / 2.0, img_height as f32 / 2.0],
            [img_width, img_height],
            fallback,
        ));
    };
    let gw = (max_x - min_x).max(0.0);
    let gh = (max_y - min_y).max(0.0);
    let crop_size = compute_adaptive_crop_size([gw, gh], [img_width, img_height], target_size);
    Ok(build_crop_rect(
        [f32::midpoint(min_x, max_x), f32::midpoint(min_y, max_y)],
        [img_width, img_height],
        crop_size,
    ))
}

fn group_bounding_box(persons: &[CoreDetection]) -> Option<[f32; 4]> {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = -f32::MAX;
    let mut max_y = -f32::MAX;
    let mut any_valid = false;
    for p in persons {
        if p.x1.is_finite() && p.y1.is_finite() && p.x2.is_finite() && p.y2.is_finite() {
            any_valid = true;
            min_x = min_x.min(p.x1);
            min_y = min_y.min(p.y1);
            max_x = max_x.max(p.x2);
            max_y = max_y.max(p.y2);
        }
    }
    any_valid.then_some([min_x, min_y, max_x, max_y])
}

/// Computes an adaptive square crop rectangle centered on the highest-scoring object.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `objects` is empty or image dimensions are non-positive.
#[allow(clippy::cast_precision_loss, reason = "Image dimensions fit f32")]
pub fn get_best_object_crop_rect(
    objects: &[CoreDetection],
    img_width: i32,
    img_height: i32,
    target_size: i32,
) -> Result<CoreRect, VnCoreError> {
    if objects.is_empty() || img_width <= 0 || img_height <= 0 {
        return Err(VnCoreError::InvalidArg("invalid object crop inputs"));
    }
    let mut best_obj = &objects[0];
    let mut best_score = -f32::MAX;
    for d in objects {
        if let Some(score) = score_object_candidate(d, img_width, img_height)
            && score > best_score
        {
            best_score = score;
            best_obj = d;
        }
    }
    let ow = if best_obj.x1.is_finite() && best_obj.x2.is_finite() {
        (best_obj.x2 - best_obj.x1).max(0.0)
    } else {
        0.0
    };
    let oh = if best_obj.y1.is_finite() && best_obj.y2.is_finite() {
        (best_obj.y2 - best_obj.y1).max(0.0)
    } else {
        0.0
    };
    let crop_size = compute_adaptive_crop_size([ow, oh], [img_width, img_height], target_size);
    Ok(build_crop_rect(
        [
            f32::midpoint(best_obj.x1, best_obj.x2),
            f32::midpoint(best_obj.y1, best_obj.y2),
        ],
        [img_width, img_height],
        crop_size,
    ))
}

fn score_object_candidate(d: &CoreDetection, img_width: i32, img_height: i32) -> Option<f32> {
    if !d.x1.is_finite()
        || !d.y1.is_finite()
        || !d.x2.is_finite()
        || !d.y2.is_finite()
        || !d.confidence.is_finite()
    {
        return None;
    }
    let score = d.confidence * center_weight(d, img_width, img_height) * class_priority(d.class_id);
    score.is_finite().then_some(score)
}

#[allow(clippy::cast_precision_loss, reason = "Dimensions fit f32")]
pub(crate) fn center_weight(d: &CoreDetection, img_width: i32, img_height: i32) -> f32 {
    if img_width <= 0 || img_height <= 0 {
        return 0.0;
    }
    let obj_center_x = f32::midpoint(d.x1, d.x2);
    let obj_center_y = f32::midpoint(d.y1, d.y2);
    let img_center_x = img_width as f32 / 2.0;
    let img_center_y = img_height as f32 / 2.0;
    let dx = (obj_center_x - img_center_x) / img_center_x;
    let dy = (obj_center_y - img_center_y) / img_center_y;
    let dist = (dx * dx + dy * dy).sqrt() / std::f32::consts::SQRT_2;
    if dist.is_finite() {
        1.0 - dist * 0.5
    } else {
        0.0
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Bounded crop size"
)]
pub(crate) fn compute_adaptive_crop_size(
    subject_size: [f32; 2],
    img_dims: [i32; 2],
    target_size: i32,
) -> i32 {
    let max_crop = img_dims[0].min(img_dims[1]).max(1);
    let safe_w = if subject_size[0].is_finite() {
        subject_size[0].max(0.0)
    } else {
        0.0
    };
    let safe_h = if subject_size[1].is_finite() {
        subject_size[1].max(0.0)
    } else {
        0.0
    };
    let desired_raw = safe_w.max(safe_h) * (1.0 + 2.0 * SUBJECT_MARGIN_RATIO);
    let desired = if desired_raw.is_finite() {
        desired_raw
    } else {
        max_crop as f32
    };
    let mut size = desired.clamp(max_crop as f32 * MIN_CROP_RATIO, max_crop as f32);
    if target_size > 0 {
        size = size.max(target_size.min(max_crop) as f32);
    }
    size.round_ties_even() as i32
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Bounded crop coordinates"
)]
pub(crate) fn build_crop_rect(center: [f32; 2], img_dims: [i32; 2], crop_size: i32) -> CoreRect {
    let w = img_dims[0].max(1);
    let h = img_dims[1].max(1);
    let size = crop_size.clamp(1, w.min(h));
    let cx = if center[0].is_finite() {
        center[0]
    } else {
        w as f32 / 2.0
    };
    let cy = if center[1].is_finite() {
        center[1]
    } else {
        h as f32 / 2.0
    };
    let raw_x = (cx - size as f32 / 2.0).clamp(0.0, (w - size) as f32);
    let raw_y = (cy - size as f32 / 2.0).clamp(0.0, (h - size) as f32);
    CoreRect {
        x: (raw_x as i32).clamp(0, w - size),
        y: (raw_y as i32).clamp(0, h - size),
        width: size,
        height: size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(x1: f32, x2: f32, confidence: f32) -> CoreDetection {
        CoreDetection {
            x1,
            y1: 20.0,
            x2,
            y2: 240.0,
            confidence,
            class_id: 0,
        }
    }

    #[test]
    fn side_portrait_keeps_context_instead_of_zooming_to_stay_centered() {
        for subject in [person(10.0, 170.0, 0.8), person(270.0, 430.0, 0.8)] {
            let crop = get_single_person_crop_rect(&subject, 440, 248, 240).unwrap();
            assert_eq!(crop.width, 248);
            assert!(f64::from(crop.x) <= f64::from(subject.x1));
            assert!(f64::from(crop.x + crop.width) >= f64::from(subject.x2));
            assert_eq!(crop.width, crop.height);
            assert!(f64::from(crop.y) <= f64::from(subject.y1));
            assert!(crop.y >= 0 && crop.y + crop.height <= 248);
        }
    }

    #[test]
    fn small_edge_person_respects_requested_crop_size_and_minimum_context() {
        for (x1, x2, at_left_edge) in [(0.0, 30.0, true), (410.0, 440.0, false)] {
            let subject = CoreDetection {
                y1: 180.0,
                y2: 220.0,
                ..person(x1, x2, 0.8)
            };
            for (target_size, expected_size) in [(240, 240), (80, 112)] {
                let crop = get_single_person_crop_rect(&subject, 440, 248, target_size).unwrap();
                assert_eq!(crop.width, expected_size);
                assert_eq!(crop.height, expected_size);
                assert_eq!(crop.x, if at_left_edge { 0 } else { 440 - expected_size });
                assert!(crop.y >= 0 && crop.y + crop.height <= 248);
            }
        }
    }

    #[test]
    fn main_portrait_wins_over_smaller_high_confidence_collage_figures() {
        let main = person(10.0, 170.0, 0.2);
        let inset = CoreDetection {
            x1: 360.0,
            y1: 120.0,
            x2: 410.0,
            y2: 240.0,
            confidence: 0.95,
            class_id: 0,
        };
        for detections in [[main, inset], [inset, main]] {
            let mut candidates = [CoreDetection::default(); 2];
            let partition = partition_hybrid_candidates(&detections, &mut candidates).unwrap();
            assert!(partition.is_person_mode);
            assert_eq!(partition.kept_count, 1);
            assert_eq!(candidates[0].x1, main.x1);
            let bounds = find_best_subject_bounds(&detections, 440, 248).unwrap();
            assert!((bounds.center_x - 90.0 / 440.0).abs() < 0.001);
        }
    }

    #[test]
    fn spotlight_prefers_a_detected_person_over_a_large_object() {
        let subject = person(270.0, 430.0, 0.2);
        let object = CoreDetection {
            x1: 0.0,
            y1: 0.0,
            x2: 440.0,
            y2: 248.0,
            confidence: 0.99,
            class_id: 62,
        };
        let bounds = find_best_subject_bounds(&[object, subject], 440, 248).unwrap();
        assert_eq!(bounds.class_id, 0);
        assert!((bounds.center_x - 350.0 / 440.0).abs() < 0.001);
    }

    #[test]
    fn similar_sized_people_keep_group_framing() {
        let people = [person(10.0, 170.0, 0.8), person(270.0, 430.0, 0.9)];
        let mut candidates = [CoreDetection::default(); 2];
        let partition = partition_hybrid_candidates(&people, &mut candidates).unwrap();
        assert_eq!(partition.kept_count, 2);
    }
}
