//! Windows OS integration seams for M09 Spotlight (`HWND_MESSAGE` Everything IPC, OLE DB Search, Shell launcher, directory watch/walk, search engine, AI HTTP/SSE client, and encrypted chat actor).

pub mod ai_client;
pub mod chat_repo;
pub mod dir_walk;
pub mod engine;
pub mod events;
pub mod everything_ipc;
pub mod shell_launcher;
pub mod wsearch_oledb;

use std::sync::OnceLock;

use tokio::runtime::Runtime;
use vnotch_core::VnCoreError;

static M09_TOKIO_RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();

/// Returns the shared multi-threaded Tokio runtime used by M09 search/AI/chat actors.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if runtime initialization fails.
pub fn shared_tokio_runtime() -> Result<&'static Runtime, VnCoreError> {
    let entry = M09_TOKIO_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(4)
            .thread_name("vn-m09-rt")
            .build()
            .map_err(|e| format!("tokio runtime init failed: {e}"))
    });
    match entry {
        Ok(rt) => Ok(rt),
        Err(msg) => Err(VnCoreError::Failure(msg.clone())),
    }
}
