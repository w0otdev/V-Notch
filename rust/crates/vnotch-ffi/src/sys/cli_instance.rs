//! Current-executable discovery, CLI parsing, and single-instance mutex seam.

use std::path::PathBuf;

use vnotch_core::VnCoreError;

#[cfg(feature = "ffi-exports")]
pub use crate::sys::m04::single_instance::{
    SingleInstanceMutex, current_user_single_instance_mutex_name,
};

/// Returns the current executable path and its parent directory.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if `std::env::current_exe` or parent lookup fails.
pub fn current_exe_and_dir() -> Result<(PathBuf, PathBuf), VnCoreError> {
    let exe = std::env::current_exe().map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let dir = exe
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| VnCoreError::Failure("missing executable parent directory".to_owned()))?;
    Ok((exe, dir))
}
