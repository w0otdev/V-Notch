//! Windows OS integration seams for `vnotch-ffi`.

#[cfg(feature = "ffi-exports")]
pub mod app_session;
pub mod cli_instance;
pub mod dpapi;
pub mod fs;
#[cfg(feature = "ffi-exports")]
pub mod m03;
#[cfg(feature = "ffi-exports")]
pub mod m04;
pub mod setup_fs;
pub mod setup_reg;
pub mod setup_shell;
pub mod uninstall_ui;
