//! `SmartCrop` preprocessing, YOLOX-Nano decode/NMS, crop policy, saliency fallback, and cache.

pub mod cache;
pub mod policy;
pub mod preprocess;
pub mod saliency;
pub mod yolox;

pub use cache::{CropRequestParams, ParentCropInfo, SmartCropCacheState};
pub use policy::{
    HybridPartition, TranslateOutcome, find_best_subject_bounds, get_best_object_crop_rect,
    get_group_person_crop_rect, get_portrait_crop_rect, get_single_person_crop_rect,
    partition_hybrid_candidates, select_portrait_face, select_single_prominent_person,
    translate_crop_detections,
};
pub use preprocess::{
    MODEL_INPUT_SIZE, MODEL_PLANE_LEN, MODEL_TENSOR_LEN, downscale_bgra_max_dim, preprocess_bgra32,
};
pub use saliency::{
    compute_saliency_crop_rect, compute_saliency_subject_bounds, try_detect_text_crop_rect,
};
pub use yolox::{
    YOLOX_ANCHORS, YOLOX_CHANNELS, YoloxDecodeOutcome, apply_nms_in_place, apply_nms_to_slice,
    parse_yolox_and_nms,
};
