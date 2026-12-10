//! Windows OS integration seams for `vnotch-ffi`.

#[cfg(feature = "ffi-exports")]
pub mod app_file_cleanup;
#[cfg(feature = "ffi-exports")]
pub mod app_session;
pub mod cli_instance;
#[cfg(feature = "ffi-exports")]
pub mod download;
pub mod dpapi;
pub mod fs;
#[cfg(feature = "ffi-exports")]
pub mod m03;
#[cfg(feature = "ffi-exports")]
pub mod m04;
#[cfg(feature = "ffi-exports")]
pub mod m05;
#[cfg(feature = "ffi-exports")]
pub mod m07;
#[cfg(feature = "ffi-exports")]
pub mod m08;
#[cfg(feature = "ffi-exports")]
pub mod m09;
#[cfg(feature = "ffi-exports")]
pub mod m10;
#[cfg(feature = "ffi-exports")]
pub mod m11;
#[cfg(feature = "ffi-exports")]
pub mod m12;
#[cfg(feature = "ffi-exports")]
pub mod memory;
pub mod runtime;
pub mod setup_fs;
pub mod setup_reg;
pub mod setup_shell;
pub mod uninstall_ui;
#[cfg(feature = "ffi-exports")]
pub mod webcam;

#[cfg(feature = "ffi-exports")]
pub(crate) mod desktop_maintenance;

pub(crate) mod setup_launch;

#[cfg(feature = "ffi-exports")]
pub(crate) mod setup_cleanup_worker;
