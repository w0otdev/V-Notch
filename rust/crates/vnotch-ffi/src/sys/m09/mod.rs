//! Windows OS integration seams for M09 Spotlight (`HWND_MESSAGE` Everything IPC, OLE DB Search, Shell launcher, directory watch/walk, search engine, AI HTTP/SSE client, and encrypted chat actor).

pub mod ai_client;
pub mod chat_repo;
pub mod dir_walk;
pub mod engine;
pub mod events;
pub mod everything_ipc;
pub mod shell_launcher;
pub mod wsearch_oledb;

use tokio::runtime::Runtime;
use vnotch_core::VnCoreError;

/// Returns the shared multi-threaded Tokio runtime used by M09 search/AI/chat actors.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if runtime initialization fails.
pub fn shared_tokio_runtime() -> Result<&'static Runtime, VnCoreError> {
    crate::sys::runtime::shared_tokio_runtime()
}
