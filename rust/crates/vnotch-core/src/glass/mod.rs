//! Pure safe Liquid Glass CPU kernels, optical math, and scheduling policy (`#![forbid(unsafe_code)]`).

pub mod blur;
pub mod capture_math;
pub mod delta;
pub mod grain;
pub mod hash;
pub mod interaction;
pub mod optics;
pub mod policy;
pub mod refraction;
pub mod ui_batch;

pub use blur::{
    ExactByteAverage, HorizontalBlurRegion, VerticalBlurRegion, box_blur_horizontal,
    box_blur_horizontal_parallel, box_blur_vertical,
};
pub use capture_math::{
    BlendRectRequest, CaptureRect, HitPixelSummary, MagnifierCheckInput, ReceivedFrameMetrics,
    StripTtlInput, blend_premultiplied_hit, choose_strip_ttl_ms, contains_rect, copy_crop,
    cover_opaque_layer, has_usable_frame, inspect_layer_hit, is_complete_frame,
    is_uninitialized_zero_crop, moving_pad, pad_request,
};
pub use delta::{ChangedRowsSpan, UploadDeltaRequest, copy_changed_rows};
pub use grain::generate_micro_grain_pbgra32;
pub use hash::{GlassFrameHistory, avalanche64, frame_fingerprint_fnv1a, frame_hash_128};
pub use interaction::{
    CpuRimOpacities, DynamicFresnelInput, DynamicFresnelStep, GlassInteractionState,
    compute_cpu_rim_opacities, step_dynamic_fresnel,
};
pub use optics::{
    BackdropOptics, BackdropSampleRect, analyze_backdrop_samples, sample_backdrop_optics,
};
pub use policy::{
    AdapterKind, FrameIntervalInput, FrameSubmitQuery, GlassGpuRenderOutcome, GpuFrameView,
    SamplingMarginParams, choose_frame_interval_ms, choose_locked_frame_interval_ms,
    choose_processing_interval_ms, clamp_capture_origin, classify_gpu_result,
    compute_capture_interval_ms, compute_next_frame_deadline, compute_rim_width,
    compute_sampling_margin, directional_lens_width, edge_bend_gain, gaussian_box_radii,
    gpu_frame_equals, grow_pixel_buffer_capacity, is_gpu_geometry_valid, lens_profile,
    prepare_lens_constants, refraction_amplitude, score_d3d9_adapter_u16, should_submit_frame,
};
pub use refraction::{
    GlassEdge, GlassMapOpticsExt, GlassMapParams, RefractGatherConfig, RefractionLutParams,
    RoundedRectQuery, SampleCoordInput, bilerp_channel, build_refraction_lut,
    build_refraction_rows, build_refraction_rows_parallel, build_refraction_rows_parallel_with_ext,
    build_refraction_rows_with_ext, compute_squircle_lut, pack_sample_coord, refract_gather,
    refract_gather_parallel, rounded_rect_edge, rounded_rect_edge_superellipse,
    rounded_rect_inside_superellipse, smoother01, value_noise,
};
pub use ui_batch::{
    DEFAULT_GLOW_FALLOFF, NO_ATLAS, UiBatchBuilder, UiBatchStats, UiDrawBatch, UiPrimitiveInstance,
    UiPrimitiveKind, srgb_u8_to_f32,
};

#[cfg(test)]
pub(super) fn miri_safe_proptest_config() -> proptest::test_runner::Config {
    #[cfg(miri)]
    {
        proptest::test_runner::Config {
            cases: 8,
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        }
    }
    #[cfg(not(miri))]
    {
        proptest::test_runner::Config::default()
    }
}
