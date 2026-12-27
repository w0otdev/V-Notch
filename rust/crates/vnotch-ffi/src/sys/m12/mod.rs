//! Win32, Direct3D, DXGI, WGC, and Magnification OS seams for M12 Glass GPU.

pub mod backdrop_composite;
pub mod backdrop_layers;
pub mod cadence_registry;
pub mod d3d9_presenter;
pub mod gpu_glass;
pub mod gpu_ui_batch;
pub mod magcap;
pub mod window_backdrop;

pub use gpu_ui_batch::{GpuDriverKind, GpuUiBatchError, GpuUiBatchRenderer, GpuUiDrawReport};
