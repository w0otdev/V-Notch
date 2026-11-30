//! C ABI 2.2 aligned PODs and frozen ABI 2.1 packed structs for M12 Glass GPU.

use core::mem::{align_of, size_of};

/// Native frame geometry + 32x4 lens constants matching `VnGpuFrame` (536 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnGpuFrame {
    /// Screen X coordinate.
    pub x: i32,
    /// Screen Y coordinate.
    pub y: i32,
    /// Frame width in pixels.
    pub width: i32,
    /// Frame height in pixels.
    pub height: i32,
    /// Blur radius/sigma parameter.
    pub blur: f32,
    /// Bitflags (`bit 0 = refract`, `bit 1 = force`, `bit 2 = unchanged pixel hint`).
    pub refract: i32,
    /// 32x4 shader lens constant registers.
    pub lens: [[f32; 4]; 32],
}
const _: () = assert!(size_of::<VnGpuFrame>() == 536);
const _: () = assert!(align_of::<VnGpuFrame>() == 4);

impl Default for VnGpuFrame {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            blur: 0.0,
            refract: 0,
            lens: [[0.0; 4]; 32],
        }
    }
}

/// GPU pipeline capture diagnostics snapshot (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGpuDiagnostics {
    /// Capture backend (`0 = waiting`, `1 = DXGI`, `2 = WGC`).
    pub capture_backend: i32,
    /// Last capture `HRESULT`.
    pub capture_hresult: i32,
    /// Borderless capture capability `HRESULT`.
    pub borderless_hresult: i32,
    /// `ID3D11Fence` initialization `HRESULT`.
    pub fence_hresult: i32,
    /// Consumer stall count.
    pub consumer_stalls: u64,
    /// Captured frame delta since previous query.
    pub capture_frames_delta: u64,
}
const _: () = assert!(size_of::<VnGpuDiagnostics>() == 32);
const _: () = assert!(align_of::<VnGpuDiagnostics>() == 8);

/// Request struct for `vn_glass_presenter_create` (`32` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnGlassPresenterCreateRequest {
    /// Host window handle (`HWND`).
    pub hwnd: isize,
    /// Caller buffer receiving the render adapter UTF-8 name.
    pub adapter_name_utf8: *mut u8,
    /// Target surface width in pixels.
    pub surface_width: i32,
    /// Target surface height in pixels.
    pub surface_height: i32,
    /// Byte capacity of `adapter_name_utf8`.
    pub name_cap: u32,
    /// Creation flags (`bit 0 = ultimate_gpu`, `bit 1 = is_webcam`).
    pub flags: u32,
}
const _: () = assert!(size_of::<VnGlassPresenterCreateRequest>() == 32);
const _: () = assert!(align_of::<VnGlassPresenterCreateRequest>() == 8);

/// Request struct for `vn_glass_presenter_recreate` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnGlassPresenterRecreateRequest {
    /// Host window handle (`HWND`).
    pub hwnd: isize,
    /// Caller buffer receiving the new render adapter UTF-8 name.
    pub adapter_name_utf8: *mut u8,
    /// Byte capacity of `adapter_name_utf8`.
    pub name_cap: u32,
    /// Reserved alignment field (must be `0`).
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnGlassPresenterRecreateRequest>() == 24);
const _: () = assert!(align_of::<VnGlassPresenterRecreateRequest>() == 8);

/// Result struct populated by `vn_glass_presenter_create` / `recreate` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassPresenterOpenResult {
    /// Opaque presenter handle (`0` when invalid).
    pub handle: i64,
    /// Borrowed `IDirect3DSurface9*` persistent render target (zero extra `AddRef`).
    pub surface9_ptr: isize,
    /// Written UTF-8 adapter name byte count.
    pub out_name_len: u32,
    /// Reserved alignment field.
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnGlassPresenterOpenResult>() == 24);
const _: () = assert!(align_of::<VnGlassPresenterOpenResult>() == 8);

/// Upload slice descriptor for `vn_glass_gpu_render_pixels_v2` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnPixelUploadSlice {
    /// Pointer to top-left BGRA pixel byte buffer.
    pub pixels: *const u8,
    /// Total accessible byte length of `pixels`.
    pub length: i32,
    /// Row stride in bytes.
    pub stride: i32,
}
const _: () = assert!(size_of::<VnPixelUploadSlice>() == 16);
const _: () = assert!(align_of::<VnPixelUploadSlice>() == 8);

/// Frozen ABI 2.1 packed refraction map parameter struct (`152` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
#[allow(missing_docs, reason = "Frozen ABI 2.1 packed legacy struct")]
pub struct VnGlassMapParams {
    pub out_w: i32,
    pub out_h: i32,
    pub src_w: i32,
    pub src_h: i32,
    pub margin: i32,
    pub notch_w: i32,
    pub notch_h: i32,
    pub notch_off_x: i32,
    pub notch_off_y: i32,
    pub capture_shift_x: i32,
    pub capture_shift_y: i32,
    pub out_scale: f64,
    pub top_corner_radius: f64,
    pub bottom_corner_radius: f64,
    pub edge_bend: f64,
    pub chromatic_aberration: f64,
    pub distortion: f64,
    pub f_power: f64,
    pub refraction_a: f64,
    pub refraction_b: f64,
    pub refraction_c: f64,
    pub refraction_d: f64,
    pub refraction: f64,
    pub z_radius: f64,
    pub bevel_mode: i32,
}
const _: () = assert!(size_of::<VnGlassMapParams>() == 152);

/// Frozen ABI 2.1 packed backdrop optics output (`32` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
#[allow(missing_docs, reason = "Frozen ABI 2.1 packed legacy struct")]
pub struct VnGlassBackdropOpticsOut {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub reserved: u8,
    pub light_x: f64,
    pub light_y: f64,
    pub contrast: f64,
    pub outside_rgb: i32,
}
const _: () = assert!(size_of::<VnGlassBackdropOpticsOut>() == 32);

/// Frozen ABI 2.1 packed CPU rim opacities output (`72` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
#[allow(missing_docs, reason = "Frozen ABI 2.1 packed legacy struct")]
pub struct VnCpuRimOpacities {
    pub active_fresnel: f64,
    pub rim: f64,
    pub depth_rim: f64,
    pub fresnel_bloom: f64,
    pub fresnel: f64,
    pub inner_fresnel: f64,
    pub specular: f64,
    pub cool_rim: f64,
    pub warm_rim: f64,
}
const _: () = assert!(size_of::<VnCpuRimOpacities>() == 72);

/// Frozen ABI 2.1 packed dynamic Fresnel binder step output (`90` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
#[allow(missing_docs, reason = "Frozen ABI 2.1 packed legacy struct")]
pub struct VnDynamicFresnelStep {
    pub fresnel_x: f64,
    pub fresnel_y: f64,
    pub fresnel_contrast: f64,
    pub tint_r: u8,
    pub tint_g: u8,
    pub tint_b: u8,
    pub bright_r: u8,
    pub bright_g: u8,
    pub bright_b: u8,
    pub mid_r: u8,
    pub mid_g: u8,
    pub mid_b: u8,
    pub inner_shadow_a: u8,
    pub origin_x: f64,
    pub origin_y: f64,
    pub radius_x: f64,
    pub radius_y: f64,
    pub bloom_opacity: f64,
    pub fresnel_opacity: f64,
    pub inner_fresnel_opacity: f64,
}
const _: () = assert!(size_of::<VnDynamicFresnelStep>() == 90);

/// Frozen ABI 2.1 packed spring-damper interaction state (`128` bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
#[allow(missing_docs, reason = "Frozen ABI 2.1 packed legacy struct")]
pub struct VnGlassInteractionState {
    pub target_x: f64,
    pub target_y: f64,
    pub x: f64,
    pub y: f64,
    pub velocity_x: f64,
    pub velocity_y: f64,
    pub active: f64,
    pub active_target: f64,
    pub active_velocity: f64,
    pub press: f64,
    pub press_target: f64,
    pub press_velocity: f64,
    pub light_x: f64,
    pub light_y: f64,
    pub light_velocity_x: f64,
    pub light_velocity_y: f64,
}
const _: () = assert!(size_of::<VnGlassInteractionState>() == 128);

/// Naturally aligned capture rectangle (`16` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMagcapRect {
    /// Left screen coordinate.
    pub x: i32,
    /// Top screen coordinate.
    pub y: i32,
    /// Capture width in pixels.
    pub width: i32,
    /// Capture height in pixels.
    pub height: i32,
}
const _: () = assert!(size_of::<VnMagcapRect>() == 16);
const _: () = assert!(align_of::<VnMagcapRect>() == 4);

/// Naturally aligned magnifier capture request with caller buffer capacity (`24` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMagcapCaptureReq {
    /// Left screen coordinate.
    pub x: i32,
    /// Top screen coordinate.
    pub y: i32,
    /// Capture width in pixels.
    pub width: i32,
    /// Capture height in pixels.
    pub height: i32,
    /// Destination byte capacity (`>= width * height * 4`).
    pub dst_cap: i32,
    /// Explicit trailing padding (`0`).
    pub reserved: i32,
}
const _: () = assert!(size_of::<VnMagcapCaptureReq>() == 24);
const _: () = assert!(align_of::<VnMagcapCaptureReq>() == 4);

/// Naturally aligned magnifier received frame completeness check (`24` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnMagcapCompleteFrameReq {
    /// Requested width in pixels.
    pub requested_width: i32,
    /// Requested height in pixels.
    pub requested_height: i32,
    /// Received frame width in pixels.
    pub received_width: i32,
    /// Received frame height in pixels.
    pub received_height: i32,
    /// Received row stride in bytes.
    pub received_stride: i32,
    /// Total received buffer length in bytes.
    pub buffer_length: i32,
}
const _: () = assert!(size_of::<VnMagcapCompleteFrameReq>() == 24);
const _: () = assert!(align_of::<VnMagcapCompleteFrameReq>() == 4);

/// Naturally aligned synthetic frame injection descriptor (`32` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnMagcapInstallFrameReq {
    /// Pointer to BGRA8 pixel buffer (`width * height * 4` bytes).
    pub pixels: *const u8,
    /// Simulated frame age in milliseconds.
    pub frame_age_ms: i64,
    /// Frame width in pixels.
    pub width: i32,
    /// Frame height in pixels.
    pub height: i32,
    /// Total accessible bytes in `pixels`.
    pub pixel_bytes: i32,
    /// Ready flag (`0`/`1`).
    pub ready: u8,
    /// Running flag (`0`/`1`).
    pub running: u8,
    /// Explicit trailing padding (`[0; 2]`).
    pub reserved: [u8; 2],
}
const _: () = assert!(size_of::<VnMagcapInstallFrameReq>() == 32);
const _: () = assert!(align_of::<VnMagcapInstallFrameReq>() == 8);

/// Naturally aligned backdrop composite request (`40` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnBackdropCompositeReq {
    /// Caller BGRA `u32` destination buffer (`width * height` pixels).
    pub destination: *mut u32,
    /// Optional publication counter pointer.
    pub publication: *mut u64,
    /// Capture X origin.
    pub x: i32,
    /// Capture Y origin.
    pub y: i32,
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
    /// Wait timeout in milliseconds.
    pub wait_ms: i32,
    /// Explicit trailing padding (`0`).
    pub reserved: i32,
}
const _: () = assert!(size_of::<VnBackdropCompositeReq>() == 40);
const _: () = assert!(align_of::<VnBackdropCompositeReq>() == 8);

/// Naturally aligned ABI 2.2 refraction map parameter struct (`152` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassMapParamsV2 {
    /// Output scale factor.
    pub out_scale: f64,
    /// Top corner radius in physical pixels.
    pub top_corner_radius: f64,
    /// Bottom corner radius in physical pixels.
    pub bottom_corner_radius: f64,
    /// Edge bend gain.
    pub edge_bend: f64,
    /// Chromatic aberration factor.
    pub chromatic_aberration: f64,
    /// Fluid distortion factor.
    pub distortion: f64,
    /// Falloff power.
    pub f_power: f64,
    /// Refraction polynomial A.
    pub refraction_a: f64,
    /// Refraction polynomial B.
    pub refraction_b: f64,
    /// Refraction polynomial C.
    pub refraction_c: f64,
    /// Refraction polynomial D.
    pub refraction_d: f64,
    /// Overall refraction strength.
    pub refraction: f64,
    /// Virtual Z radius.
    pub z_radius: f64,
    /// Output frame width.
    pub out_w: i32,
    /// Output frame height.
    pub out_h: i32,
    /// Source capture width.
    pub src_w: i32,
    /// Source capture height.
    pub src_h: i32,
    /// Sampling margin.
    pub margin: i32,
    /// Notch geometry width.
    pub notch_w: i32,
    /// Notch geometry height.
    pub notch_h: i32,
    /// Notch X offset inside output.
    pub notch_off_x: i32,
    /// Notch Y offset inside output.
    pub notch_off_y: i32,
    /// Subpixel/capture X shift.
    pub capture_shift_x: i32,
    /// Subpixel/capture Y shift.
    pub capture_shift_y: i32,
    /// Bevel mode (`0`/`1`).
    pub bevel_mode: i32,
}
const _: () = assert!(size_of::<VnGlassMapParamsV2>() == 152);
const _: () = assert!(align_of::<VnGlassMapParamsV2>() == 8);

/// Naturally aligned full-frame box blur request (`16` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassBoxBlurReq {
    /// Image width in pixels.
    pub width: i32,
    /// Image height in pixels.
    pub height: i32,
    /// Blur radius in pixels.
    pub radius: i32,
    /// Blur axis (`0` = horizontal, `1` = vertical).
    pub direction: i32,
}
const _: () = assert!(size_of::<VnGlassBoxBlurReq>() == 16);
const _: () = assert!(align_of::<VnGlassBoxBlurReq>() == 4);

/// Naturally aligned full-frame refraction render request (`20` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassRefractRenderReq {
    /// Source row stride in bytes.
    pub src_stride: i32,
    /// Total output pixel count (`out_w * out_h`).
    pub pixel_count: i32,
    /// Saturation multiplier.
    pub sat_factor: f32,
    /// Additive brightness offset (`[-128, 128]` scale).
    pub bright_add: f32,
    /// Enable color adjustment (`0`/`1`).
    pub adjust_color: u8,
    /// Explicit trailing padding (`[0; 3]`).
    pub reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnGlassRefractRenderReq>() == 20);
const _: () = assert!(align_of::<VnGlassRefractRenderReq>() == 4);

/// Naturally aligned Gaussian box-blur radii request (`16` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassGaussianRadiiReq {
    /// Gaussian sigma.
    pub sigma: f64,
    /// Number of box blur passes.
    pub passes: i32,
    /// Capacity of caller `out_radii` array.
    pub radii_cap: i32,
}
const _: () = assert!(size_of::<VnGlassGaussianRadiiReq>() == 16);
const _: () = assert!(align_of::<VnGlassGaussianRadiiReq>() == 8);

/// Naturally aligned refraction LUT polynomial parameters (`40` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassRefractionLutReq {
    /// Falloff power.
    pub f_power: f64,
    /// Polynomial term A.
    pub refraction_a: f64,
    /// Polynomial term B.
    pub refraction_b: f64,
    /// Polynomial term C.
    pub refraction_c: f64,
    /// Polynomial term D.
    pub refraction_d: f64,
}
const _: () = assert!(size_of::<VnGlassRefractionLutReq>() == 40);
const _: () = assert!(align_of::<VnGlassRefractionLutReq>() == 8);

/// Naturally aligned 128-bit frame digest (`16` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VnGlassHash128 {
    /// Low 64 bits.
    pub lo: u64,
    /// High 64 bits.
    pub hi: u64,
}
const _: () = assert!(size_of::<VnGlassHash128>() == 16);
const _: () = assert!(align_of::<VnGlassHash128>() == 8);

/// Naturally aligned frame submission pacing query (`40` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassSubmitFrameReq {
    /// Current stopwatch tick count.
    pub now_ticks: i64,
    /// Previous submission tick count.
    pub last_submit_ticks: i64,
    /// Stopwatch frequency in ticks per second.
    pub stopwatch_freq: i64,
    /// Active cadence interval in milliseconds.
    pub active_interval_ms: f64,
    /// Force present flag (`0`/`1`).
    pub force_present: u8,
    /// Explicit trailing padding (`[0; 7]`).
    pub reserved: [u8; 7],
}
const _: () = assert!(size_of::<VnGlassSubmitFrameReq>() == 40);
const _: () = assert!(align_of::<VnGlassSubmitFrameReq>() == 8);

/// Naturally aligned backdrop DIB optics sampling request (`24` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnBackdropSampleOpticsReq {
    /// Source DIB width.
    pub src_w: i32,
    /// Source DIB height.
    pub src_h: i32,
    /// Sample rect X.
    pub sample_x: i32,
    /// Sample rect Y.
    pub sample_y: i32,
    /// Sample rect width.
    pub sample_w: i32,
    /// Sample rect height.
    pub sample_h: i32,
}
const _: () = assert!(size_of::<VnBackdropSampleOpticsReq>() == 24);
const _: () = assert!(align_of::<VnBackdropSampleOpticsReq>() == 4);

/// Naturally aligned backdrop sample analysis request (`16` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnBackdropAnalyzeSamplesReq {
    /// Number of packed `i32` RGB samples.
    pub sample_len: i32,
    /// Grid column count.
    pub columns: i32,
    /// Grid row count.
    pub rows: i32,
    /// Explicit trailing padding (`0`).
    pub reserved: i32,
}
const _: () = assert!(size_of::<VnBackdropAnalyzeSamplesReq>() == 16);
const _: () = assert!(align_of::<VnBackdropAnalyzeSamplesReq>() == 4);

/// Naturally aligned backdrop optics output (`32` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassBackdropOpticsOutV2 {
    /// Dominant light X gradient.
    pub light_x: f64,
    /// Dominant light Y gradient.
    pub light_y: f64,
    /// Computed luminance contrast.
    pub contrast: f64,
    /// Packed outside sample RGB.
    pub outside_rgb: i32,
    /// Dominant red channel.
    pub red: u8,
    /// Dominant green channel.
    pub green: u8,
    /// Dominant blue channel.
    pub blue: u8,
    /// Explicit trailing padding (`0`).
    pub reserved: u8,
}
const _: () = assert!(size_of::<VnGlassBackdropOpticsOutV2>() == 32);
const _: () = assert!(align_of::<VnGlassBackdropOpticsOutV2>() == 8);

/// Naturally aligned CPU rim opacity inputs (`32` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCpuRimOpacitiesReq {
    /// Edge highlight intensity.
    pub edge_highlight: f64,
    /// Specular intensity.
    pub specular: f64,
    /// Fresnel intensity.
    pub fresnel: f64,
    /// Chromatic aberration intensity.
    pub chroma: f64,
}
const _: () = assert!(size_of::<VnCpuRimOpacitiesReq>() == 32);
const _: () = assert!(align_of::<VnCpuRimOpacitiesReq>() == 8);

/// Naturally aligned CPU rim opacities output (`72` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnCpuRimOpacitiesV2 {
    /// Active Fresnel opacity.
    pub active_fresnel: f64,
    /// Rim highlight opacity.
    pub rim: f64,
    /// Depth rim opacity.
    pub depth_rim: f64,
    /// Fresnel bloom opacity.
    pub fresnel_bloom: f64,
    /// Fresnel base opacity.
    pub fresnel: f64,
    /// Inner Fresnel opacity.
    pub inner_fresnel: f64,
    /// Specular highlight opacity.
    pub specular: f64,
    /// Cool rim tint opacity.
    pub cool_rim: f64,
    /// Warm rim tint opacity.
    pub warm_rim: f64,
}
const _: () = assert!(size_of::<VnCpuRimOpacitiesV2>() == 72);
const _: () = assert!(align_of::<VnCpuRimOpacitiesV2>() == 8);

/// Naturally aligned dynamic Fresnel step input (`80` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDynamicFresnelStepReq {
    /// Current tick count.
    pub now_ticks: i64,
    /// Previous tick count.
    pub last_ticks: i64,
    /// Active Fresnel intensity.
    pub active_fresnel_level: f64,
    /// Target light X.
    pub light_x: f64,
    /// Target light Y.
    pub light_y: f64,
    /// Target backdrop contrast.
    pub contrast: f64,
    /// Current interpolated light X.
    pub cur_x: f64,
    /// Current interpolated light Y.
    pub cur_y: f64,
    /// Current interpolated contrast.
    pub cur_contrast: f64,
    /// Backdrop red channel.
    pub optic_r: u8,
    /// Backdrop green channel.
    pub optic_g: u8,
    /// Backdrop blue channel.
    pub optic_b: u8,
    /// Current tint red.
    pub cur_tint_r: u8,
    /// Current tint green.
    pub cur_tint_g: u8,
    /// Current tint blue.
    pub cur_tint_b: u8,
    /// Explicit trailing padding (`[0; 2]`).
    pub reserved: [u8; 2],
}
const _: () = assert!(size_of::<VnDynamicFresnelStepReq>() == 80);
const _: () = assert!(align_of::<VnDynamicFresnelStepReq>() == 8);

/// Naturally aligned dynamic Fresnel step output (`96` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnDynamicFresnelStepV2 {
    /// Updated light X.
    pub fresnel_x: f64,
    /// Updated light Y.
    pub fresnel_y: f64,
    /// Updated contrast.
    pub fresnel_contrast: f64,
    /// Highlight brush origin X.
    pub origin_x: f64,
    /// Highlight brush origin Y.
    pub origin_y: f64,
    /// Highlight brush radius X.
    pub radius_x: f64,
    /// Highlight brush radius Y.
    pub radius_y: f64,
    /// Bloom opacity.
    pub bloom_opacity: f64,
    /// Outer Fresnel opacity.
    pub fresnel_opacity: f64,
    /// Inner Fresnel opacity.
    pub inner_fresnel_opacity: f64,
    /// Tint RGB.
    pub tint_r: u8,
    /// Tint G.
    pub tint_g: u8,
    /// Tint B.
    pub tint_b: u8,
    /// Bright rim R.
    pub bright_r: u8,
    /// Bright rim G.
    pub bright_g: u8,
    /// Bright rim B.
    pub bright_b: u8,
    /// Mid rim R.
    pub mid_r: u8,
    /// Mid rim G.
    pub mid_g: u8,
    /// Mid rim B.
    pub mid_b: u8,
    /// Inner shadow alpha.
    pub inner_shadow_a: u8,
    /// Explicit trailing padding (`[0; 6]`).
    pub reserved: [u8; 6],
}
const _: () = assert!(size_of::<VnDynamicFresnelStepV2>() == 96);
const _: () = assert!(align_of::<VnDynamicFresnelStepV2>() == 8);

/// Naturally aligned spring-damper interaction state (`128` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassInteractionStateV2 {
    /// Target pointer X.
    pub target_x: f64,
    /// Target pointer Y.
    pub target_y: f64,
    /// Spring pointer X.
    pub x: f64,
    /// Spring pointer Y.
    pub y: f64,
    /// Spring X velocity.
    pub velocity_x: f64,
    /// Spring Y velocity.
    pub velocity_y: f64,
    /// Active level.
    pub active: f64,
    /// Target active level.
    pub active_target: f64,
    /// Active velocity.
    pub active_velocity: f64,
    /// Press level.
    pub press: f64,
    /// Target press level.
    pub press_target: f64,
    /// Press velocity.
    pub press_velocity: f64,
    /// Light X coordinate.
    pub light_x: f64,
    /// Light Y coordinate.
    pub light_y: f64,
    /// Light X velocity.
    pub light_velocity_x: f64,
    /// Light Y velocity.
    pub light_velocity_y: f64,
}
const _: () = assert!(size_of::<VnGlassInteractionStateV2>() == 128);
const _: () = assert!(align_of::<VnGlassInteractionStateV2>() == 8);

/// Naturally aligned frame history state (`56` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassFrameHistoryState {
    /// Committed hash low 64 bits.
    pub committed_lo: u64,
    /// Committed hash high 64 bits.
    pub committed_hi: u64,
    /// Last checked hash low 64 bits.
    pub checked_lo: u64,
    /// Last checked hash high 64 bits.
    pub checked_hi: u64,
    /// Committed width.
    pub width: i32,
    /// Committed height.
    pub height: i32,
    /// Last checked width.
    pub checked_width: i32,
    /// Last checked height.
    pub checked_height: i32,
    /// Has committed frame (`0`/`1`).
    pub has_frame: u8,
    /// Has pending checked frame (`0`/`1`).
    pub has_checked_frame: u8,
    /// Explicit trailing padding (`[0; 6]`).
    pub reserved: [u8; 6],
}
const _: () = assert!(size_of::<VnGlassFrameHistoryState>() == 56);
const _: () = assert!(align_of::<VnGlassFrameHistoryState>() == 8);

/// Naturally aligned frame history check descriptor (`16` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnGlassFrameCheckReq {
    /// Pointer to BGRA8 pixels (`width * height * 4` bytes).
    pub pixels: *const u8,
    /// Frame width in pixels.
    pub width: i32,
    /// Frame height in pixels.
    pub height: i32,
}
const _: () = assert!(size_of::<VnGlassFrameCheckReq>() == 16);
const _: () = assert!(align_of::<VnGlassFrameCheckReq>() == 8);

/// Naturally aligned capture origin clamp request (`16` bytes, `align = 4`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassClampOriginReq {
    /// Requested coordinate.
    pub requested: i32,
    /// Capture extent in pixels.
    pub capture_length: i32,
    /// Virtual desktop origin coordinate.
    pub desktop_origin: i32,
    /// Virtual desktop extent in pixels.
    pub desktop_length: i32,
}
const _: () = assert!(size_of::<VnGlassClampOriginReq>() == 16);
const _: () = assert!(align_of::<VnGlassClampOriginReq>() == 4);

/// Naturally aligned refraction amplitude request (`32` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassRefractionAmpReq {
    /// Rim width in pixels.
    pub rim_width: f64,
    /// Refraction strength.
    pub refraction: f64,
    /// Edge bend gain.
    pub edge_bend: f64,
    /// Bevel mode (`0`/`1`).
    pub bevel_mode: i32,
    /// Explicit trailing padding (`0`).
    pub reserved: i32,
}
const _: () = assert!(size_of::<VnGlassRefractionAmpReq>() == 32);
const _: () = assert!(align_of::<VnGlassRefractionAmpReq>() == 8);

/// Naturally aligned sampling margin request (`48` bytes, `align = 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnGlassSamplingMarginReq {
    /// Rim width in pixels.
    pub rim_width: f64,
    /// Refraction strength.
    pub refraction: f64,
    /// Chromatic aberration factor.
    pub chroma: f64,
    /// Distortion factor.
    pub distortion: f64,
    /// Edge bend gain.
    pub edge_bend: f64,
    /// Bevel mode (`0`/`1`).
    pub bevel_mode: i32,
    /// Explicit trailing padding (`0`).
    pub reserved: i32,
}
const _: () = assert!(size_of::<VnGlassSamplingMarginReq>() == 48);
const _: () = assert!(align_of::<VnGlassSamplingMarginReq>() == 8);
