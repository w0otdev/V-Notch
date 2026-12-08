//! Shared Tokio runtime, hardened `reqwest` HTTP client, bounded body reader, and M10 event queue.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::{Client, Response, redirect};
use serde::Serialize;
use tokio::runtime::{Builder, Runtime};
use vnotch_core::VnCoreError;
use vnotch_core::lyrics::ParsedLyrics;
use vnotch_core::media::spotify::MediaProtocolConfiguration;

use super::http_pipelines::MediaSnapshot;
use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::handles::HandleRegistry;

/// Maximum response payload for lyrics, subtitles, and catalog JSON (`2 MiB`).
pub const MAX_TEXT_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Maximum response payload for Canvas `.mp4` videos (`16 MiB`).
pub const MAX_CANVAS_VIDEO_BYTES: usize = 16 * 1024 * 1024;
/// Default connect timeout (`1500 ms`).
const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const MEDIA_EVENT_QUEUE_CAP: usize = 256;

static MEDIA_RUNTIME: OnceLock<Runtime> = OnceLock::new();
static MEDIA_HTTP_CLIENT: OnceLock<Client> = OnceLock::new();
static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);
static MEDIA_EVENT_QUEUES: HandleRegistry<EventQueue<MediaEvent>> = HandleRegistry::new();

/// Asynchronous M10 media / lyrics / canvas event queued for C# UI drain.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MediaEvent {
    /// Active SMTC/media metadata snapshot updated.
    SnapshotChanged {
        /// Serialized [`MediaSnapshot`] payload.
        snapshot: MediaSnapshot,
    },
    /// Early line-synced preview emitted while word-timed providers are still racing.
    LyricsPreview {
        /// Job ID returned by `vn_lyrics_fetch_async`.
        job_id: u64,
        /// Matched preview provider name.
        provider: String,
        /// Serialized parsed line-synced preview payload.
        lyrics: ParsedLyrics,
    },
    /// Async lyrics lookup completed.
    LyricsCompleted {
        /// Job ID returned by `vn_lyrics_fetch_async`.
        job_id: u64,
        /// Matched provider name (empty on miss).
        provider: String,
        /// Serialized parsed lyrics payload when found.
        lyrics: Option<ParsedLyrics>,
    },
    /// Async `YouTube` subtitle lookup completed.
    SubtitlesCompleted {
        /// Job ID returned by `vn_lyrics_fetch_subtitles_async`.
        job_id: u64,
        /// `YouTube` video ID.
        video_id: String,
        /// Language code of matched caption track.
        language: String,
        /// Whether matched track is auto-generated.
        is_auto_generated: bool,
        /// Parsed subtitle cues when available.
        lyrics: Option<ParsedLyrics>,
    },
    /// Async Spotify Canvas lookup completed.
    CanvasCompleted {
        /// Job ID returned by `vn_spotify_canvas_fetch_async`.
        job_id: u64,
        /// Track key or URI.
        track_key: String,
        /// Validated `.mp4` Canvas URL or local cached URI if found.
        canvas_url: Option<String>,
    },
}

/// Allocates the next monotonic async job ID.
#[must_use]
pub fn next_job_id() -> u64 {
    NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed)
}

/// Returns the shared Tokio multi-thread runtime for M10 async operations.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if runtime creation fails.
pub fn runtime() -> Result<&'static Runtime, VnCoreError> {
    if let Some(rt) = MEDIA_RUNTIME.get() {
        return Ok(rt);
    }
    let created = Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .thread_name("vnotch-media-rt")
        .build()
        .map_err(|e| VnCoreError::Failure(format!("failed to create Tokio runtime: {e}")))?;
    Ok(MEDIA_RUNTIME.get_or_init(|| created))
}

/// Returns the shared hardened `reqwest::Client` (no redirects, 1500 ms connect timeout).
///
/// # Errors
/// Returns [`VnCoreError::Failure`] if TLS/client initialization fails.
pub fn http_client() -> Result<&'static Client, VnCoreError> {
    if let Some(c) = MEDIA_HTTP_CLIENT.get() {
        return Ok(c);
    }
    let cfg = MediaProtocolConfiguration::default();
    let client = Client::builder()
        .user_agent(cfg.user_agent)
        .redirect(redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(Duration::from_millis(cfg.metadata_timeout_ms))
        .build()
        .map_err(|e| VnCoreError::Failure(format!("failed to build reqwest client: {e}")))?;
    Ok(MEDIA_HTTP_CLIENT.get_or_init(|| client))
}

/// Reads an HTTP response body incrementally up to `max_bytes`, rejecting oversized payloads.
pub async fn read_limited_bytes(mut resp: Response, max_bytes: usize) -> Option<Vec<u8>> {
    if let Some(len) = resp.content_length()
        && usize::try_from(len).is_ok_and(|n| n > max_bytes)
    {
        return None;
    }
    if let Some(len) = resp.content_length()
        && usize::try_from(len).is_err()
    {
        return None;
    }
    let cap = resp
        .content_length()
        .and_then(|n| usize::try_from(n).ok())
        .map_or(4096, |n| n.min(max_bytes));
    let mut buf = Vec::with_capacity(cap);
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return None;
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => return Some(buf),
            Err(_) => return None,
        }
    }
}

/// Registers an M10 [`EventQueue<MediaEvent>`] session bound to `target_hwnd`.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if registry slots are exhausted.
pub fn create_media_event_session(target_hwnd: isize) -> Result<i64, VnCoreError> {
    MEDIA_EVENT_QUEUES.insert(EventQueue::new(
        MEDIA_EVENT_QUEUE_CAP,
        target_hwnd,
        WM_VNOTCH_WAKE,
    ))
}

/// Destroys a registered M10 event session.
#[must_use]
pub fn destroy_media_event_session(session: i64) -> bool {
    MEDIA_EVENT_QUEUES.remove(session)
}

/// Acquires an existing [`EventQueue<MediaEvent>`] for draining.
#[must_use]
pub fn acquire_media_event_session(session: i64) -> Option<Arc<EventQueue<MediaEvent>>> {
    MEDIA_EVENT_QUEUES.acquire(session)
}

/// Resolves an existing queue by `session_handle` or constructs an unbound local fallback queue.
#[must_use]
pub fn resolve_media_queue(session_handle: i64) -> Arc<EventQueue<MediaEvent>> {
    if session_handle > 0
        && let Some(q) = MEDIA_EVENT_QUEUES.acquire(session_handle)
    {
        return q;
    }
    Arc::new(EventQueue::new(MEDIA_EVENT_QUEUE_CAP, 0, WM_VNOTCH_WAKE))
}

/// Returns current UTC timestamp in `.NET` 100-ns ticks.
#[must_use]
pub fn current_utc_dotnet_ticks() -> i64 {
    #[cfg(all(windows, not(miri)))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        const UNIX_TO_DOTNET_TICKS: i64 = 621_355_968_000_000_000;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let ticks = i64::try_from(nanos / 100).unwrap_or(0);
        UNIX_TO_DOTNET_TICKS.saturating_add(ticks)
    }
    #[cfg(not(all(windows, not(miri))))]
    {
        638_700_000_000_000_000
    }
}

/// Decodes standard Base64 ASCII bytes without extra crate dependencies.
#[must_use]
pub fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for &chunk in bytes.as_chunks::<4>().0 {
        let vals = decode_b64_quad(&chunk)?;
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if chunk[2] != b'=' {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if chunk[3] != b'=' {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Some(out)
}

fn decode_b64_quad(chunk: &[u8]) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    for (i, &b) in chunk.iter().enumerate() {
        out[i] = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' if i >= 2 => 0,
            _ => return None,
        };
    }
    Some(out)
}
