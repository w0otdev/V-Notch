//! HTTPS fetcher and atomic local cache for pinned GitHub Discussions announcements.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use reqwest::header::{ACCEPT, ETAG, IF_NONE_MATCH};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use vnotch_core::VnCoreError;
use vnotch_core::seam::FileReplacer;
use vnotch_core::updater::{
    ANNOUNCEMENTS_CACHE_SCHEMA_VERSION, ANNOUNCEMENTS_CACHE_TTL_SECS, AnnouncementsCache,
    MAX_ANNOUNCEMENTS_HTML_BYTES, MAX_SEEN_ANNOUNCEMENT_IDS, OFFICIAL_DISCUSSIONS_URL,
    PinnedAnnouncement, is_official_discussions_page_url, merge_seen_announcement_ids,
    parse_pinned_discussions_html, select_unseen_announcements,
};

use super::win32::Win32FileReplacer;

const ANNOUNCEMENTS_USER_AGENT: &str = concat!("V-Notch/", env!("CARGO_PKG_VERSION"));
const FETCH_TIMEOUT_SECS: u64 = 15;
const MAX_REDIRECT_HOPS: usize = 3;
static CACHE_LOCK: Mutex<()> = Mutex::new(());

/// Request payload for [`fetch_unseen_announcements`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FetchAnnouncementsRequest {
    /// Path to `announcements-cache.json`.
    pub cache_path: Option<String>,
    /// Optional discussions URL override (must pass official URL policy).
    pub url: Option<String>,
    /// When `true`, bypasses local TTL freshness check (still sends `ETag`).
    pub force_refresh: bool,
}

/// Response payload returned by [`fetch_unseen_announcements`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchAnnouncementsResponse {
    /// Unseen pinned announcements ready to display in the Notch banner.
    pub announcements: Vec<PinnedAnnouncement>,
    /// Total pinned announcements currently known (seen + unseen).
    pub total_pinned: usize,
    /// `true` when served from the local TTL cache or HTTP `304 Not Modified`.
    pub from_cache: bool,
}

/// Request payload for [`mark_announcements_seen`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MarkAnnouncementsSeenRequest {
    /// Path to `announcements-cache.json`.
    pub cache_path: String,
    /// Stable announcement IDs (`"discussion:<number>"`) to record as seen.
    pub ids: Vec<String>,
}

/// Fetches pinned GitHub Discussions announcements and returns only unseen items.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if the target URL fails the official origin check, or
/// [`VnCoreError::Failure`] on network/runtime errors.
pub fn fetch_unseen_announcements(
    req: &FetchAnnouncementsRequest,
) -> Result<FetchAnnouncementsResponse, VnCoreError> {
    let url = req
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(OFFICIAL_DISCUSSIONS_URL);
    if !is_official_discussions_page_url(url) {
        return Err(VnCoreError::InvalidArg("untrusted announcements URL"));
    }
    let cache_path = req
        .cache_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cache = {
        let _guard = CACHE_LOCK.lock();
        cache_path.map_or_default(load_cache)
    };
    let now_s = current_unix_seconds();
    if !req.force_refresh && cache.is_fresh(now_s, ANNOUNCEMENTS_CACHE_TTL_SECS) {
        return Ok(build_response(&cache, true));
    }
    let outcome = fetch_discussions_html(url, cache.etag.as_deref())?;
    finish_fetch(cache_path, cache, outcome, now_s)
}

fn finish_fetch(
    cache_path: Option<&str>,
    mut cache: AnnouncementsCache,
    outcome: FetchOutcome,
    now_s: i64,
) -> Result<FetchAnnouncementsResponse, VnCoreError> {
    let _guard = CACHE_LOCK.lock();
    // A dismissal may finish while the network request is in flight.
    if let Some(path) = cache_path {
        cache = load_cache(path);
    }
    let from_cache = apply_fetch_outcome(&mut cache, outcome, now_s);
    if let Some(path) = cache_path {
        save_cache(path, &cache)?;
    }
    Ok(build_response(&cache, from_cache))
}

/// Records `req.ids` as seen in `req.cache_path` and returns the total tracked seen count.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if `cache_path` is empty, or [`VnCoreError::Failure`] on I/O failure.
pub fn mark_announcements_seen(req: &MarkAnnouncementsSeenRequest) -> Result<u32, VnCoreError> {
    let path = req.cache_path.trim();
    if path.is_empty() {
        return Err(VnCoreError::InvalidArg("cachePath must not be empty"));
    }
    let _guard = CACHE_LOCK.lock();
    let mut cache = load_cache(path);
    cache.seen_ids =
        merge_seen_announcement_ids(&cache.seen_ids, &req.ids, MAX_SEEN_ANNOUNCEMENT_IDS);
    cache.schema_version = ANNOUNCEMENTS_CACHE_SCHEMA_VERSION;
    save_cache(path, &cache)?;
    Ok(u32::try_from(cache.seen_ids.len()).unwrap_or(u32::MAX))
}

enum FetchOutcome {
    NotModified,
    Updated { html: String, etag: Option<String> },
}

fn build_response(cache: &AnnouncementsCache, from_cache: bool) -> FetchAnnouncementsResponse {
    let announcements = select_unseen_announcements(&cache.pinned, &cache.seen_ids);
    FetchAnnouncementsResponse {
        announcements,
        total_pinned: cache.pinned.len(),
        from_cache,
    }
}

fn apply_fetch_outcome(cache: &mut AnnouncementsCache, outcome: FetchOutcome, now_s: i64) -> bool {
    cache.schema_version = ANNOUNCEMENTS_CACHE_SCHEMA_VERSION;
    cache.last_check_unix_s = now_s;
    match outcome {
        FetchOutcome::NotModified => true,
        FetchOutcome::Updated { html, etag } => {
            cache.pinned = parse_pinned_discussions_html(&html);
            if etag.is_some() {
                cache.etag = etag;
            }
            false
        }
    }
}

fn fetch_discussions_html(
    url: &str,
    cached_etag: Option<&str>,
) -> Result<FetchOutcome, VnCoreError> {
    let rt = crate::sys::runtime::shared_tokio_runtime()?;
    rt.block_on(fetch_discussions_html_async(url, cached_etag))
}

async fn fetch_discussions_html_async(
    url: &str,
    cached_etag: Option<&str>,
) -> Result<FetchOutcome, VnCoreError> {
    let client = shared_http_client()?;
    let mut builder = client
        .get(url)
        .header(ACCEPT, "text/html,application/xhtml+xml");
    if let Some(etag) = cached_etag.map(str::trim).filter(|s| !s.is_empty()) {
        builder = builder.header(IF_NONE_MATCH, etag);
    }
    let mut resp = builder
        .send()
        .await
        .map_err(|e| VnCoreError::Failure(format!("failed fetching GitHub Discussions: {e}")))?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(FetchOutcome::NotModified);
    }
    if !status.is_success() {
        return Err(VnCoreError::Failure(format!(
            "GitHub Discussions returned HTTP {}",
            status.as_u16()
        )));
    }
    let etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let html = read_bounded_utf8(&mut resp).await?;
    Ok(FetchOutcome::Updated { html, etag })
}

fn shared_http_client() -> Result<&'static reqwest::Client, VnCoreError> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    match CLIENT.get_or_init(|| build_http_client().map_err(|e| e.to_string())) {
        Ok(c) => Ok(c),
        Err(msg) => Err(VnCoreError::Failure(msg.clone())),
    }
}

fn build_http_client() -> Result<reqwest::Client, VnCoreError> {
    let policy = Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects");
        }
        if is_official_discussions_page_url(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.error("untrusted redirect target")
        }
    });
    reqwest::Client::builder()
        .no_proxy()
        .https_only(true)
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .user_agent(ANNOUNCEMENTS_USER_AGENT)
        .redirect(policy)
        .build()
        .map_err(|e| VnCoreError::Failure(format!("announcements HTTP client failed: {e}")))
}

async fn read_bounded_utf8(resp: &mut reqwest::Response) -> Result<String, VnCoreError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| VnCoreError::Failure(format!("failed reading GitHub Discussions body: {e}")))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_ANNOUNCEMENTS_HTML_BYTES {
            let remaining = MAX_ANNOUNCEMENTS_HTML_BYTES.saturating_sub(bytes.len());
            if let Some(head) = chunk.get(..remaining) {
                bytes.extend_from_slice(head);
            }
            break;
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn load_cache(path: &str) -> AnnouncementsCache {
    let Ok(raw) = fs::read_to_string(path) else {
        return AnnouncementsCache::default();
    };
    let Ok(parsed) = serde_json::from_str::<AnnouncementsCache>(&raw) else {
        return AnnouncementsCache::default();
    };
    if parsed.schema_version != ANNOUNCEMENTS_CACHE_SCHEMA_VERSION {
        return AnnouncementsCache {
            seen_ids: parsed.seen_ids,
            ..AnnouncementsCache::default()
        };
    }
    parsed
}

fn save_cache(path: &str, cache: &AnnouncementsCache) -> Result<(), VnCoreError> {
    let target = Path::new(path);
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| VnCoreError::Failure(format!("failed creating cache dir: {e}")))?;
    }
    let json = serde_json::to_vec_pretty(cache)
        .map_err(|e| VnCoreError::Failure(format!("failed serializing cache: {e}")))?;
    let tmp_path = format!("{path}.tmp");
    fs::write(&tmp_path, &json)
        .map_err(|e| VnCoreError::Failure(format!("failed writing temp cache: {e}")))?;
    let replacer = Win32FileReplacer;
    replacer.replace_file(&tmp_path, path)
}

fn current_unix_seconds() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    i64::try_from(secs).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn concurrent_dismissals_and_fetch_commit_preserve_seen_ids() {
        let dir = std::env::temp_dir().join(format!(
            "vnotch-announcements-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir
            .join("announcements-cache.json")
            .to_string_lossy()
            .into_owned();
        dismiss_announcements_concurrently(&path);
        // The fetch began before these dismissals and must reload the cache before committing.
        finish_fetch(
            Some(&path),
            AnnouncementsCache::default(),
            FetchOutcome::NotModified,
            current_unix_seconds(),
        )
        .unwrap();
        let cache = load_cache(&path);
        assert_eq!(cache.seen_ids.len(), 8);
        for id in 0..8 {
            assert!(cache.seen_ids.contains(&format!("discussion:{id}")));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    fn dismiss_announcements_concurrently(path: &str) {
        let barrier = Arc::new(Barrier::new(8));
        std::thread::scope(|scope| {
            for id in 0..8 {
                let barrier = Arc::clone(&barrier);
                scope.spawn(move || {
                    barrier.wait();
                    mark_announcements_seen(&MarkAnnouncementsSeenRequest {
                        cache_path: path.to_owned(),
                        ids: vec![format!("discussion:{id}")],
                    })
                    .unwrap();
                });
            }
        });
    }
}
