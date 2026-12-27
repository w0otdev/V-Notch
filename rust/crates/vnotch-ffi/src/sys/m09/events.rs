//! Bounded `512`-slot event queue for Spotlight search results, AI SSE streaming, and encrypted chat persistence notifications.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use vnotch_core::VnCoreError;
use vnotch_core::spotlight::{AiUsageSnapshot, SpotlightSearchItem};

use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::handles::HandleRegistry;

/// Capacity of each M09 Spotlight event queue (sized for UI wake bursts without multi-MiB ring overhead).
pub const SPOTLIGHT_EVENT_QUEUE_CAP: usize = 512;

/// Event emitted to the WPF UI host via the coalesced [`EventQueue`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SpotlightEvent {
    /// Ranked Spotlight search batch for `generation`.
    SpotlightUpdate {
        /// Monotonic search generation ID.
        generation: u64,
        /// `true` once all immediate, deferred, and fallback providers finish.
        is_final: bool,
        /// Ranked search items (up to `limit`).
        items: Vec<SpotlightSearchItem>,
    },
    /// Streamed AI text delta chunk for `request_id`.
    AiStreamDelta {
        /// Monotonic AI stream request ID.
        request_id: u64,
        /// Decoded UTF-8 text delta.
        delta: String,
    },
    /// Streamed Gemini raw `parts` array (e.g. thought signatures) for `request_id`.
    AiStreamGeminiParts {
        /// Monotonic AI stream request ID.
        request_id: u64,
        /// Raw Gemini `parts` JSON objects matching `SpotlightAiMessage.gemini_parts`.
        parts: Vec<serde_json::Value>,
    },
    /// Streamed AI response completed cleanly with token usage metadata.
    AiStreamCompleted {
        /// Monotonic AI stream request ID.
        request_id: u64,
        /// Aggregated token usage snapshot.
        usage: AiUsageSnapshot,
    },
    /// Streamed AI request failed or was rejected by the provider.
    AiStreamError {
        /// Monotonic AI stream request ID.
        request_id: u64,
        /// Localized i18n error key.
        message_key: String,
        /// Diagnostic failure detail.
        diagnostic: String,
    },
    /// Asynchronous chat save finished (or failed) on the serial chat actor.
    ChatSaved {
        /// Conversation GUID (`N` format).
        chat_id: String,
        /// `true` when persisted successfully.
        ok: bool,
        /// Optional failure message when `ok == false`.
        error: Option<String>,
    },
}

static SPOTLIGHT_SESSIONS: HandleRegistry<EventQueue<SpotlightEvent>> = HandleRegistry::new();

/// Creates a bounded `4096`-slot [`SpotlightEvent`] session bound to `target_hwnd` (`0` = no `PostMessageW`).
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if the handle registry is full.
pub fn create_spotlight_event_session(target_hwnd: isize) -> Result<i64, VnCoreError> {
    SPOTLIGHT_SESSIONS.insert(EventQueue::new(
        SPOTLIGHT_EVENT_QUEUE_CAP,
        target_hwnd,
        WM_VNOTCH_WAKE,
    ))
}

/// Resolves an existing [`SpotlightEvent`] queue for `session` (`0` or unknown creates a detached local queue).
#[must_use]
pub fn resolve_spotlight_event_queue(session: i64) -> Arc<EventQueue<SpotlightEvent>> {
    if session > 0
        && let Some(lease) = SPOTLIGHT_SESSIONS.acquire(session)
    {
        return lease;
    }
    Arc::new(EventQueue::new(
        SPOTLIGHT_EVENT_QUEUE_CAP,
        0,
        WM_VNOTCH_WAKE,
    ))
}

/// Acquires an existing [`SpotlightEvent`] session queue without detached fallback.
#[must_use]
pub fn acquire_spotlight_event_session(session: i64) -> Option<Arc<EventQueue<SpotlightEvent>>> {
    SPOTLIGHT_SESSIONS.acquire(session)
}

/// Destroys a [`SpotlightEvent`] session handle.
#[must_use]
pub fn destroy_spotlight_event_session(session: i64) -> bool {
    SPOTLIGHT_SESSIONS.remove(session)
}
