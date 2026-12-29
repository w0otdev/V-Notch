//! Shared process-wide Tokio I/O runtime and bounded Rayon compute pool.
//!
//! Consolidates background async tasks and CPU glass stripes onto compact-stack,
//! bounded worker pools wrapped in [`ManuallyDrop`] to remain loader-lock safe.

use std::mem::ManuallyDrop;
use std::sync::OnceLock;
#[cfg(feature = "ffi-exports")]
use std::time::Duration;

#[cfg(feature = "ffi-exports")]
use tokio::runtime::{Builder, Runtime};
#[cfg(feature = "ffi-exports")]
use vnotch_core::VnCoreError;

#[cfg(feature = "ffi-exports")]
const IO_WORKER_THREADS: usize = 1;
#[cfg(feature = "ffi-exports")]
const IO_MAX_BLOCKING_THREADS: usize = 4;
#[cfg(feature = "ffi-exports")]
const IO_KEEP_ALIVE_SECS: u64 = 3;
#[cfg(feature = "ffi-exports")]
const IO_STACK_BYTES: usize = 384 * 1024;
const GLASS_STACK_BYTES: usize = 256 * 1024;

#[cfg(feature = "ffi-exports")]
static SHARED_IO_RUNTIME: OnceLock<Result<ManuallyDrop<Runtime>, String>> = OnceLock::new();
#[cfg(not(miri))]
static SHARED_GLASS_POOL: OnceLock<Option<ManuallyDrop<rayon::ThreadPool>>> = OnceLock::new();

/// Returns the shared process-wide multi-thread Tokio runtime (`1` worker, `4` max blocking threads, `384 KiB` stacks).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if runtime initialization fails.
#[cfg(feature = "ffi-exports")]
pub fn shared_tokio_runtime() -> Result<&'static Runtime, VnCoreError> {
    let entry = SHARED_IO_RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .worker_threads(IO_WORKER_THREADS)
            .max_blocking_threads(IO_MAX_BLOCKING_THREADS)
            .thread_keep_alive(Duration::from_secs(IO_KEEP_ALIVE_SECS))
            .thread_stack_size(IO_STACK_BYTES)
            .thread_name("vnotch-io-rt")
            .enable_all()
            .build()
            .map(ManuallyDrop::new)
            .map_err(|e| format!("shared tokio runtime init failed: {e}"))
    });
    match entry {
        Ok(rt) => Ok(rt),
        Err(msg) => Err(VnCoreError::Failure(msg.clone())),
    }
}

/// Runs `op` inside a bounded (`2..=3` threads, `256 KiB` stacks) Rayon pool instead of the unbounded global pool.
pub fn with_glass_pool<R: Send>(op: impl FnOnce() -> R + Send) -> R {
    #[cfg(miri)]
    {
        op()
    }
    #[cfg(not(miri))]
    {
        let pool = SHARED_GLASS_POOL.get_or_init(|| {
            let threads =
                std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 3));
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .stack_size(GLASS_STACK_BYTES)
                .thread_name(|i| format!("vnotch-glass-{i}"))
                .build()
                .ok()
                .map(ManuallyDrop::new)
        });
        match pool.as_deref() {
            Some(p) => p.install(op),
            None => op(),
        }
    }
}
