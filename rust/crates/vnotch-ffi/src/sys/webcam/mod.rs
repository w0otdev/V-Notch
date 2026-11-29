//! Windows OS seams for M13 webcam enumeration, capture, surface writing, and GPU interop.

pub mod capture;
pub mod devices;
pub mod gpu;
pub mod presenter_seam;
pub mod surface;

pub use capture::{
    AcquiredFrame, CaptureStartConfig, WebcamCaptureEngine, WebcamEventSink, WebcamSessionEvent,
    capture_acquire, capture_create, capture_destroy,
};
pub use devices::{enumerate_color_devices, enumerate_devices_json};
pub use gpu::{SurfaceCopy, gpu_create, gpu_destroy, gpu_present, gpu_submit};
pub use presenter_seam::{
    D3D9UploadTarget, PresenterResolverFn, WebcamPresenterSeam, register_presenter_resolver,
    resolve_presenter, stretch_upload_to_render_target, upload_cpu_bgra8_to_d3d9,
};
pub use surface::{SurfaceWriteTarget, write_surface};
