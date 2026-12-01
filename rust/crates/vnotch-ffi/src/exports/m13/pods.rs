//! Naturally aligned ABI 2.2 POD and request structs for M13 webcam exports.

use std::mem::size_of;

/// Frame acquisition state returned by `vn_webcam_acquire_frame` (`40` bytes, naturally aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VnWebcamFramePod {
    /// Capture generation (`fade_token`) associated with this frame.
    pub generation: u64,
    /// Borrowed persistent `IDirect3DSurface9*` from `D3D9Presenter`, or `0` on CPU-only path.
    pub surface9_ptr: isize,
    /// Frame width in pixels.
    pub width: i32,
    /// Frame height in pixels.
    pub height: i32,
    /// Stride in bytes for CPU path.
    pub stride: i32,
    /// Frame outcome kind (`VnWebcamFrameKind`: `0=None, 1=Pending, 2=GpuReady, 3=CpuReady, 4=Fallback`).
    pub kind: u32,
    /// Diagnostic Win32/DXGI `HRESULT` (`0` on success).
    pub last_hresult: i32,
    /// Explicit tail padding for 8-byte natural alignment.
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnWebcamFramePod>() == 40);

/// Capture lifecycle state snapshot returned by `vn_webcam_capture_get_state` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VnWebcamStatePod {
    /// Monotonic generation / fade token.
    pub generation: u64,
    /// Non-zero when capture is logically active.
    pub is_active: u8,
    /// Non-zero when async initialization is in flight.
    pub is_starting: u8,
    /// Non-zero when graceful stop is in flight.
    pub is_stopping: u8,
    /// Non-zero when a `MediaFrameReader` is attached.
    pub has_reader: u8,
    /// Non-zero when the GPU `SurfaceCopy` fast-path is enabled.
    pub gpu_enabled: u8,
    /// Explicit tail padding bytes (`0`).
    pub reserved: [u8; 3],
}
const _: () = assert!(size_of::<VnWebcamStatePod>() == 16);

/// Plane geometry descriptor matching WinRT `BitmapPlaneDescription` (`20` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VnWebcamPlaneDesc {
    /// Image width in pixels (`> 0`).
    pub width: i32,
    /// Image height in pixels (`> 0`).
    pub height: i32,
    /// Byte offset of row `0` within the locked buffer (`>= 0`).
    pub start_index: i32,
    /// Signed stride in bytes (negative for bottom-up bitmaps).
    pub stride: i32,
    /// Total byte capacity reported by the locked buffer.
    pub buffer_capacity: u32,
}
const _: () = assert!(size_of::<VnWebcamPlaneDesc>() == 20);

/// Request payload for `vn_webcam_capture_start` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnWebcamStartRequest {
    /// UTF-8 camera device ID pointer, or null for default first `Color` source.
    pub device_id_utf8: *const u8,
    /// Byte length of `device_id_utf8` (`0` = default camera).
    pub device_id_len: u32,
    /// Maximum negotiated preview width (`0` -> `640` default).
    pub max_preview_width: u32,
    /// Maximum negotiated preview height (`0` -> `480` default).
    pub max_preview_height: u32,
    /// Target frame-rate cap (`0` -> unthrottled or `30` when default).
    pub target_fps: u32,
}
const _: () = assert!(size_of::<VnWebcamStartRequest>() == 24);

/// Request payload for `vn_webcam_acquire_frame` (`24` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnWebcamAcquireRequest {
    /// M12 `D3D9Presenter` handle (`0` when using caller-allocated `cpu_dst`).
    pub presenter_handle: i64,
    /// Optional caller-allocated `BGRA8` buffer used when `presenter_handle == 0`.
    pub cpu_dst: *mut u8,
    /// Byte capacity of `cpu_dst`.
    pub cpu_dst_cap: u32,
    /// Explicit tail padding (`0`).
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnWebcamAcquireRequest>() == 24);

/// Request payload for `vn_webcam_gpu_create_v2` (`16` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VnWebcamGpuCreateRequest {
    /// Borrowed `IDirect3DDevice9Ex*` interface pointer.
    pub device9_ptr: isize,
    /// Surface width in pixels (`1..=8192`).
    pub width: i32,
    /// Surface height in pixels (`1..=8192`).
    pub height: i32,
}
const _: () = assert!(size_of::<VnWebcamGpuCreateRequest>() == 16);

/// Request payload for `vn_webcam_validate_and_copy_plane` (`56` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnWebcamPlaneCopyRequest {
    /// Source plane byte buffer pointer.
    pub src: *const u8,
    /// Source plane layout descriptor.
    pub desc: VnWebcamPlaneDesc,
    /// Byte length of the readable source buffer (`>= desc.buffer_capacity`).
    pub src_cap: u32,
    /// Pixel format (`VnWebcamPixelFormat`: `0=Bgra8..6=Bgr24`).
    pub format: u32,
    /// Alpha interpretation (`0=Premultiplied, 1=Straight, 2=Ignore`).
    pub alpha_mode: i32,
    /// Destination `BGRA8` byte buffer pointer.
    pub dst: *mut u8,
    /// Destination row pitch in bytes (`>= desc.width * 4`).
    pub dst_pitch: i32,
    /// Explicit tail padding (`0`).
    pub reserved: u32,
}
const _: () = assert!(size_of::<VnWebcamPlaneCopyRequest>() == 56);
