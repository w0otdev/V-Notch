//! Bounded `SmartCrop` FIFO crop cache, LRU inference cache, and fallback pipeline.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};

use crate::error::VnCoreError;
use crate::imaging::artwork::detect_any_frame;
use crate::imaging::{CoreDetection, CoreRect, SubjectBounds};

use super::policy::{
    build_crop_rect, find_best_subject_bounds, get_best_object_crop_rect,
    get_group_person_crop_rect, get_single_person_crop_rect, partition_hybrid_candidates,
    translate_crop_detections,
};
use super::preprocess::downscale_bgra_max_dim;
use super::saliency::{
    compute_saliency_crop_rect, compute_saliency_subject_bounds, try_detect_text_crop_rect,
};

/// Default maximum entry capacity matching `SmartThumbnailCropService.MaxInferenceCacheEntries`.
pub const DEFAULT_CACHE_CAPACITY: usize = 24;

/// Optional parent crop metadata when analyzing a cropped bitmap view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParentCropInfo {
    /// Fingerprint of the parent uncropped artwork (`0` if absent).
    pub parent_fingerprint: u64,
    /// Sub-rectangle inside the parent artwork.
    pub crop_rect: CoreRect,
}

/// Pure request parameters for [`SmartCropCacheState::hybrid_crop_from_detections`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CropRequestParams {
    /// Source image width in pixels.
    pub width: i32,
    /// Source image height in pixels.
    pub height: i32,
    /// Source image row stride in bytes.
    pub stride: i32,
    /// Target square crop edge size in pixels.
    pub target_square_size: i32,
    /// Whether YOLOX object detection is requested (`mode == 0`).
    pub use_object_detection: bool,
    /// Operation mode (`0` = `GetSmartCropRect`, `1` = `Analyze` frame/saliency).
    pub mode: u8,
}

/// Pure safe 24-entry FIFO crop cache and 24-entry LRU inference cache.
pub struct SmartCropCacheState {
    max_entries: usize,
    crop_cache: HashMap<(u64, i32, bool), CoreRect>,
    crop_order: VecDeque<(u64, i32, bool)>,
    inference_cache: HashMap<u64, (Vec<CoreDetection>, u64)>,
    access_seq: u64,
    scratch_downscale: Vec<u8>,
}

impl SmartCropCacheState {
    /// Creates an empty cache state bounded to `max_entries` (clamped to `>= 1`).
    #[must_use]
    pub fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            max_entries: cap,
            crop_cache: HashMap::with_capacity(cap),
            crop_order: VecDeque::with_capacity(cap),
            inference_cache: HashMap::with_capacity(cap),
            access_seq: 0,
            scratch_downscale: Vec::with_capacity(128 * 128 * 4),
        }
    }

    /// Clears both crop and inference caches.
    pub fn clear(&mut self) {
        self.crop_cache.clear();
        self.crop_order.clear();
        self.inference_cache.clear();
        self.access_seq = 0;
    }

    /// Looks up cached crop result for `key = (fingerprint, target_square_size, use_object_detection)`.
    #[must_use]
    pub fn get_cached_crop(&self, key: (u64, i32, bool)) -> Option<CoreRect> {
        self.crop_cache.get(&key).copied()
    }

    /// Inserts a crop result into the bounded FIFO crop cache.
    pub fn insert_crop(&mut self, key: (u64, i32, bool), rect: CoreRect) {
        match self.crop_cache.entry(key) {
            Entry::Occupied(mut e) => {
                e.insert(rect);
            }
            Entry::Vacant(e) => {
                e.insert(rect);
                self.crop_order.push_back(key);
                if self.crop_cache.len() > self.max_entries
                    && let Some(evicted) = self.crop_order.pop_front()
                {
                    self.crop_cache.remove(&evicted);
                }
            }
        }
    }

    /// Looks up cached detections for `fingerprint` (or translates from `parent` crop if cached).
    pub fn get_or_translate_cached_detections(
        &mut self,
        fingerprint: u64,
        parent: Option<ParentCropInfo>,
    ) -> Option<Vec<CoreDetection>> {
        if fingerprint == 0 {
            return None;
        }
        if let Some((dets, seq)) = self.inference_cache.get_mut(&fingerprint) {
            self.access_seq += 1;
            *seq = self.access_seq;
            return Some(dets.clone());
        }
        let parent_info = parent?;
        let (parent_dets, _) = self
            .inference_cache
            .get(&parent_info.parent_fingerprint)?
            .clone();
        if parent_dets.is_empty() {
            self.insert_inference(fingerprint, Vec::new());
            return Some(Vec::new());
        }
        let mut translated = vec![CoreDetection::default(); parent_dets.len()];
        let outcome =
            translate_crop_detections(&parent_dets, parent_info.crop_rect, &mut translated);
        translated.truncate(outcome.written);
        self.insert_inference(fingerprint, translated.clone());
        Some(translated)
    }

    /// Inserts detections into the bounded LRU inference cache.
    pub fn insert_inference(&mut self, fingerprint: u64, detections: Vec<CoreDetection>) {
        if fingerprint == 0 {
            return;
        }
        if self.inference_cache.len() >= self.max_entries
            && !self.inference_cache.contains_key(&fingerprint)
            && let Some((&oldest_key, _)) =
                self.inference_cache.iter().min_by_key(|(_, (_, seq))| *seq)
        {
            self.inference_cache.remove(&oldest_key);
        }
        self.access_seq += 1;
        self.inference_cache
            .insert(fingerprint, (detections, self.access_seq));
    }

    /// Resolves dominant subject bounds from cached detections or cold `96px` saliency analysis.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if pixel dimensions/stride are invalid.
    pub fn analyze_subject_bounds(
        &mut self,
        pixels: &[u8],
        dims: [i32; 3],
        key: (u64, Option<ParentCropInfo>),
    ) -> Result<Option<SubjectBounds>, VnCoreError> {
        let (fingerprint, parent) = key;
        let [width, height, _] = dims;
        if width < 64 || height < 64 {
            return Ok(None);
        }
        if let Some(cached) = self.get_or_translate_cached_detections(fingerprint, parent)
            && !cached.is_empty()
            && let Some(bounds) = find_best_subject_bounds(&cached, width, height)
        {
            return Ok(Some(bounds));
        }

        let [sw, sh, s_stride] =
            downscale_bgra_max_dim(pixels, dims, 96.0, &mut self.scratch_downscale)?;
        if sw < 8 || sh < 8 {
            return Ok(None);
        }
        compute_saliency_subject_bounds(&self.scratch_downscale, sw, sh, s_stride)
    }

    /// Runs frame-detection + saliency analysis (`Analyze` mode, `120px` downscale).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if pixel dimensions/stride are invalid.
    pub fn analyze_frame_or_saliency(
        &mut self,
        pixels: &[u8],
        dims: [i32; 3],
        target_square_size: i32,
    ) -> Result<Option<CoreRect>, VnCoreError> {
        let [width, height, _] = dims;
        if target_square_size <= 0 || width < 64 || height < 64 {
            return Ok(None);
        }
        let [sw, sh, s_stride] =
            downscale_bgra_max_dim(pixels, dims, 120.0, &mut self.scratch_downscale)?;
        if sw >= 8
            && sh >= 8
            && let Ok(Some(frame)) =
                detect_any_frame(&self.scratch_downscale, [sw, sh], [width, height])
            && frame.width > 0
            && frame.height > 0
        {
            return Ok(Some(frame));
        }
        if sw >= 8 && sh >= 8 {
            return compute_saliency_crop_rect(
                &self.scratch_downscale,
                [sw, sh, s_stride],
                [width, height],
                target_square_size,
            )
            .map(Some);
        }
        let crop_size = target_square_size.min(width.min(height));
        Ok(Some(CoreRect {
            x: (width - crop_size) / 2,
            y: (height - crop_size) / 2,
            width: crop_size,
            height: crop_size,
        }))
    }

    /// Computes hybrid crop rectangle from detections, falling back to `128px` text/saliency.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if pixel dimensions/stride are invalid.
    pub fn hybrid_crop_from_detections(
        &mut self,
        detections: &[CoreDetection],
        pixels: &[u8],
        params: CropRequestParams,
    ) -> Result<CoreRect, VnCoreError> {
        let dims = [params.width, params.height, params.stride];
        if detections.is_empty() {
            return self.saliency_fallback_crop(pixels, dims, (64.0, params.target_square_size));
        }

        let mut buf = vec![CoreDetection::default(); detections.len()];
        let part = partition_hybrid_candidates(detections, &mut buf)?;
        let kept = &buf[..part.kept_count];
        if part.is_person_mode {
            return person_mode_crop(kept, params);
        }
        if part.object_count > 0 {
            return get_best_object_crop_rect(
                kept,
                params.width,
                params.height,
                params.target_square_size,
            );
        }
        self.text_or_saliency_fallback(pixels, params)
    }

    fn text_or_saliency_fallback(
        &mut self,
        pixels: &[u8],
        params: CropRequestParams,
    ) -> Result<CoreRect, VnCoreError> {
        let dims = [params.width, params.height, params.stride];
        let crop_size = params
            .target_square_size
            .min(params.width.min(params.height));
        let [sw, sh, s_stride] =
            downscale_bgra_max_dim(pixels, dims, 128.0, &mut self.scratch_downscale)?;
        if sw >= 8 && sh >= 8 {
            if let Some(text_rect) = try_detect_text_crop_rect(
                &self.scratch_downscale,
                [sw, sh, s_stride],
                [params.width, params.height],
                crop_size,
            )? {
                return Ok(text_rect);
            }
            return compute_saliency_crop_rect(
                &self.scratch_downscale,
                [sw, sh, s_stride],
                [params.width, params.height],
                params.target_square_size,
            );
        }
        Ok(center_fallback_rect(params.width, params.height, crop_size))
    }

    /// Computes saliency-only crop rectangle (`64px` downscale) with center-crop fallback.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if pixel dimensions/stride are invalid.
    pub fn saliency_fallback_crop(
        &mut self,
        pixels: &[u8],
        dims: [i32; 3],
        sizing: (f64, i32),
    ) -> Result<CoreRect, VnCoreError> {
        let (max_dim, target_square_size) = sizing;
        let [width, height, _] = dims;
        let [sw, sh, s_stride] =
            downscale_bgra_max_dim(pixels, dims, max_dim, &mut self.scratch_downscale)?;
        if sw >= 8 && sh >= 8 {
            return compute_saliency_crop_rect(
                &self.scratch_downscale,
                [sw, sh, s_stride],
                [width, height],
                target_square_size,
            );
        }
        let crop_size = target_square_size.min(width.min(height));
        Ok(center_fallback_rect(width, height, crop_size))
    }
}

fn person_mode_crop(
    kept: &[CoreDetection],
    params: CropRequestParams,
) -> Result<CoreRect, VnCoreError> {
    if kept.len() == 1 {
        get_single_person_crop_rect(
            &kept[0],
            params.width,
            params.height,
            params.target_square_size,
        )
    } else {
        get_group_person_crop_rect(kept, params.width, params.height, params.target_square_size)
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "Dimensions fit f32 center computation"
)]
fn center_fallback_rect(width: i32, height: i32, crop_size: i32) -> CoreRect {
    build_crop_rect(
        [width as f32 / 2.0, height as f32 / 2.0],
        [width, height],
        crop_size,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_evicts_oldest_crop_and_lru_inference() {
        let mut state = SmartCropCacheState::new(2);
        let r1 = CoreRect {
            x: 1,
            y: 1,
            width: 10,
            height: 10,
        };
        let r2 = CoreRect {
            x: 2,
            y: 2,
            width: 10,
            height: 10,
        };
        let r3 = CoreRect {
            x: 3,
            y: 3,
            width: 10,
            height: 10,
        };
        state.insert_crop((1, 100, false), r1);
        state.insert_crop((2, 100, false), r2);
        state.insert_crop((3, 100, false), r3);
        assert_eq!(state.get_cached_crop((1, 100, false)), None);
        assert_eq!(state.get_cached_crop((2, 100, false)), Some(r2));
        assert_eq!(state.get_cached_crop((3, 100, false)), Some(r3));

        state.insert_inference(10, vec![CoreDetection::default()]);
        state.insert_inference(20, vec![CoreDetection::default()]);
        assert!(state.get_or_translate_cached_detections(10, None).is_some());
        state.insert_inference(30, vec![CoreDetection::default()]);
        assert!(state.get_or_translate_cached_detections(20, None).is_none());
        assert!(state.get_or_translate_cached_detections(10, None).is_some());

        state.insert_inference(0, vec![CoreDetection::default()]);
        assert!(state.get_or_translate_cached_detections(0, None).is_none());
    }
}
