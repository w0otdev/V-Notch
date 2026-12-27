//! Caller-supplied OS seams use the production Rust uninstall sequence.
use super::pods::{read_utf8, write_out};
use crate::abi::{VnStatus, ffi_guard};
use vnotch_core::VnCoreError;
use vnotch_core::setup::uninstall::{UninstallStepHost, execute_uninstall_cleanup_steps};

/// Retained by the caller for this synchronous call; must not unwind.
pub type UninstallCallback = unsafe extern "system" fn(u32) -> i32;
struct Host(UninstallCallback);
impl Host {
    fn call(&self, operation: u32) -> Result<(), VnCoreError> {
        // SAFETY: The caller retains the function pointer and catches exceptions.
        if unsafe { (self.0)(operation) } == 0 {
            Ok(())
        } else {
            Err(VnCoreError::Failure(format!(
                "Uninstall step {operation} failed"
            )))
        }
    }
}
impl UninstallStepHost for Host {
    fn validate_cleanup_preflight(&mut self, _: &str) -> Result<(), VnCoreError> {
        self.call(0)
    }
    fn stop_running_instances(&mut self) -> Result<(), VnCoreError> {
        self.call(1)
    }
    fn remove_startup(&mut self) -> Result<(), VnCoreError> {
        self.call(2)
    }
    fn remove_uninstall_registry(&mut self) -> Result<(), VnCoreError> {
        self.call(3)
    }
    fn remove_shortcuts(&mut self) -> Result<(), VnCoreError> {
        self.call(4)
    }
    fn remove_app_data(&mut self, _: &str) -> Result<(), VnCoreError> {
        self.call(5)
    }
    fn schedule_directory_cleanup(&mut self, _: &str) -> Result<(), VnCoreError> {
        self.call(6)
    }
}
/// Executes the native fatal/best-effort step policy with supplied OS callbacks.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setup_uninstall_with_callbacks(
    directory: *const u8,
    len: u32,
    callback: Option<UninstallCallback>,
    out: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_out(out, 0)?;
        let callback = callback.ok_or(VnStatus::InvalidArg)?;
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let directory = unsafe { read_utf8(directory, len) }?;
        let outcome = execute_uninstall_cleanup_steps(directory, &mut Host(callback));
        write_out(out, u8::from(outcome.succeeded))
    })
}
