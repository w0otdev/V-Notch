//! Current-executable discovery, CLI parsing, and single-instance mutex seam.

use std::path::PathBuf;

use vnotch_core::VnCoreError;
use vnotch_core::setup::cli::{CliParsedArgs, parse_cli_full};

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

/// Parses the current process command line via [`parse_cli_full`].
#[must_use]
pub fn parse_current_process_cli() -> CliParsedArgs {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let proc_path = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    parse_cli_full(&args, proc_path.as_deref())
}
