//! C ABI 2.2 aligned PODs and frozen ABI 2.1 packed structs for M12 Glass GPU.

use core::mem::size_of;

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
