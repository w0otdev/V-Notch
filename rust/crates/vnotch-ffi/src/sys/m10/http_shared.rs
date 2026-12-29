//! Shared Tokio runtime, hardened `reqwest` HTTP client, bounded body reader, and M10 event queue.

use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Client, Response, redirect};
use serde::Serialize;
use tokio::runtime::Runtime;
use vnotch_core::VnCoreError;
use vnotch_core::clipboard::ssrf::is_public_ip_bytes;
use vnotch_core::lyrics::ParsedLyrics;
use vnotch_core::media::spotify::MediaProtocolConfiguration;

use super::http_pipelines::MediaSnapshot;
use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::handles::HandleRegistry;

/// Maximum response payload for lyrics, subtitles, and catalog JSON (`2 MiB`).
pub const MAX_TEXT_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Default connect timeout (`1500 ms`).
const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const MEDIA_EVENT_QUEUE_CAP: usize = 256;

static MEDIA_HTTP_CLIENT: OnceLock<Client> = OnceLock::new();
static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);
static MEDIA_EVENT_QUEUES: HandleRegistry<EventQueue<MediaEvent>> = HandleRegistry::new();
static MEDIA_FETCH_GATE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

const MAX_CONCURRENT_MEDIA_FETCHES: usize = 8;

struct SsrfSafeDnsResolver;

impl Resolve for SsrfSafeDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || resolve_and_validate_host(&host))
                .await
                .map_err(|e| io::Error::other(format!("DNS task failed: {e}")))??;
            let iter: Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

fn resolve_and_validate_host(host: &str) -> Result<Vec<SocketAddr>, io::Error> {
    let resolved: Vec<SocketAddr> = (host, 0)
        .to_socket_addrs()
        .map_err(|e| io::Error::other(format!("DNS resolve failed for {host}: {e}")))?
        .collect();
    if resolved.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "DNS returned no addresses",
        ));
    }
    if resolved.iter().any(|addr| !is_public_ip_addr(addr.ip())) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "blocked non-public IP address",
        ));
    }
    Ok(resolved)
}

pub(crate) fn is_public_ip_addr(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ip_bytes(&v4.octets()).unwrap_or(false),
        IpAddr::V6(v6) => is_public_ip_bytes(&v6.octets()).unwrap_or(false),
    }
}

/// Reserves one M10 network-fetch slot without queueing another background task.
pub(crate) fn try_acquire_media_fetch_slot() -> Option<tokio::sync::OwnedSemaphorePermit> {
    MEDIA_FETCH_GATE
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_MEDIA_FETCHES)))
        .clone()
        .try_acquire_owned()
        .ok()
}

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
        /// Validated HTTPS `.mp4` Canvas URL for direct playback if found.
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
    crate::sys::runtime::shared_tokio_runtime()
}

/// Returns the shared hardened `reqwest::Client` (no redirects, DNS SSRF guard, and 1500 ms connect timeout).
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
        .no_proxy()
        .dns_resolver(Arc::new(SsrfSafeDnsResolver))
        .redirect(redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(Duration::from_millis(cfg.metadata_timeout_ms))
        .build()
        .map_err(|e| VnCoreError::Failure(format!("failed to build reqwest client: {e}")))?;
    Ok(MEDIA_HTTP_CLIENT.get_or_init(|| client))
}

/// Send duration filters only when the full track length is known.
pub(super) fn track_lookup_url(
    endpoint: &str,
    params: &[(&str, &str)],
    duration: i64,
    duration_keys: &[&str],
) -> Option<reqwest::Url> {
    let mut url = reqwest::Url::parse_with_params(endpoint, params).ok()?;
    if duration > 0 {
        let value = duration.to_string();
        let mut query = url.query_pairs_mut();
        for key in duration_keys {
            query.append_pair(key, &value);
        }
    }
    Some(url)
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

#[cfg(test)]
mod tests {
    use super::track_lookup_url;

    #[test]
    fn track_lookup_omits_duration_filters_for_preview_clips() {
        let lookup = |seconds| {
            track_lookup_url(
                "https://example.com/",
                &[("q_track", "Song"), ("q_artist", "Artist")],
                seconds,
                &["q_duration", "f_subtitle_length"],
            )
        };
        assert_eq!(
            lookup(0).as_ref().and_then(reqwest::Url::query),
            Some("q_track=Song&q_artist=Artist")
        );
        assert_eq!(
            lookup(192).as_ref().and_then(reqwest::Url::query),
            Some("q_track=Song&q_artist=Artist&q_duration=192&f_subtitle_length=192")
        );
    }
}
