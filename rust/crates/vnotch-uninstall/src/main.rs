//! Standalone V-Notch uninstaller executable (links `vnotch-ffi` as `rlib` without `cdylib` exports).

#![forbid(unsafe_code)]

use std::process::ExitCode;

use vnotch_core::VnCoreError;
use vnotch_rust::abi::VnStatus;
use vnotch_rust::handles::HandleRegistry;

fn main() -> ExitCode {
    let registry = HandleRegistry::new();
    let Ok(handle) = registry.insert("vnotch-uninstall-bootstrap") else {
        return ExitCode::FAILURE;
    };
    let status = match registry.acquire(handle) {
        Some(_) => VnStatus::Ok,
        None => VnStatus::from(&VnCoreError::Failure("missing handle".to_owned())),
    };
    let _removed = registry.remove(handle);
    if status == VnStatus::Ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
