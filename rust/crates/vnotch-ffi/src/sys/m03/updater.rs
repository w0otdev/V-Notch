//! Tokio + `reqwest 0.13` updater HTTP runtime, cancelable chunked download, and TOCTOU installer lock.

use std::collections::HashMap;
#[cfg(any(test, feature = "test-hooks"))]
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
#[cfg(any(test, feature = "test-hooks"))]
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use reqwest::Client;
use reqwest::header::{
    ACCEPT, ETAG, HeaderName, HeaderValue, IF_NONE_MATCH, LOCATION, RETRY_AFTER,
};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};
use vnotch_core::VnCoreError;
use vnotch_core::seam::FileReplacer;
#[cfg(any(test, feature = "test-hooks"))]
use vnotch_core::settings::{decode_base64, encode_base64};
use vnotch_core::updater::{
    ChangelogMergeRequest, ChangelogMergeState, ChangelogSnapshot, MANIFEST_SUFFIX,
    MAXIMUM_INSTALLER_BYTES, MAXIMUM_MANIFEST_BYTES, ManifestVerifyContext, ManifestVerifyInput,
    ReleaseInfo, SELF_CONTAINED_SETUP_NAME, SETUP_NAME, SIGNATURE_SUFFIX,
    UPDATE_CACHE_SCHEMA_VERSION, UpdateCheckCache, UpdateSecurityPolicy, clamp_retry_after_seconds,
    compare_versions, encode_upper_hex, hashes_match_constant_time, is_official_release_url,
    is_trusted_release_redirect, parse_atom_releases, parse_github_releases_json,
    try_parse_release_version, verify_signed_manifest,
};

#[cfg(any(test, feature = "test-hooks"))]
use super::hook_slot::{HookGuard, HookSlot};
use super::win32::{Win32AuthenticodeVerifier, Win32FileReplacer};
#[cfg(any(test, feature = "test-hooks"))]
use crate::abi::VnOwnedBytes;
use crate::events::{EventQueue, WM_VNOTCH_WAKE};
#[cfg(any(test, feature = "test-hooks"))]
use crate::exports::m03::pods::{
    VnUpdaterHttpFetchFn, VnUpdaterHttpFreeFn, VnUpdaterSignatureVerifyFn,
};

const GITHUB_ATOM_URL: &str = "https://github.com/w0otdev/V-Notch/releases.atom";
const GITHUB_RECENT_API_URL: &str =
    "https://api.github.com/repos/w0otdev/V-Notch/releases?per_page=10";
const USER_AGENT: &str = "V-Notch-Updater";
const MAX_REDIRECT_HOPS: usize = 5;
const MAX_RELEASE_PROBES: usize = 5;
const FEED_CACHE_TTL_SECS: i64 = 3600;
const CHECK_TIMEOUT_SECS: u64 = 30;
const FILE_SHARE_READ: u32 = 1;

/// Configuration for [`UpdaterHost::with_config`].
#[derive(Debug, Clone, Default)]
pub struct UpdaterHostConfig {
    /// Target Win32 HWND notified via `PostMessageW`.
    pub target_hwnd: isize,
    /// Running application version string used to tag `is_newer_version`.
    pub current_version: String,
    /// Optional feed URL override.
    pub feed_url: Option<String>,
    /// Optional path to `update-cache.json` (`UpdateCheckCache` schema v3).
    pub cache_path: Option<String>,
    /// Optional `SubjectPublicKeyInfo` PEM public key used to probe signed release manifests.
    pub public_key_pem: Option<String>,
}

const fn default_true() -> bool {
    true
}

/// Request payload for `vn_updater_check_async`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckRequest {
    /// Currently installed version string.
    pub current_version: String,
    /// Include prereleases when evaluating candidates.
    pub include_prereleases: bool,
    /// Optional cached `ETag` sent in `If-None-Match`.
    pub cached_etag: Option<String>,
    /// Optional Atom feed URL override (defaults to official GitHub releases Atom).
    pub feed_url: Option<String>,
    /// Bypass local TTL / retry-after cache and cached `ETag`.
    #[serde(default)]
    pub force_refresh: bool,
    /// Use and update `UpdateCheckCache` (`false` for changelog pagination).
    #[serde(default = "default_true")]
    pub use_feed_cache: bool,
}

/// Request payload for `vn_updater_download_and_verify_async`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadVerifyRequest {
    /// Expected installer download URL (`https://github.com/...`).
    pub download_url: String,
    /// Manifest URL (`V-Notch-update-manifest.json`).
    pub manifest_url: String,
    /// Signature URL (`V-Notch-update-manifest.json.sig`).
    pub manifest_signature_url: String,
    /// Trusted `SubjectPublicKeyInfo` PEM public key.
    pub public_key_pem: String,
    /// Expected release version string.
    pub expected_version: String,
    /// Expected installer filename.
    pub expected_installer: String,
    /// Currently installed version string.
    pub current_version: String,
    /// Destination path for locked installer `.part`/`.exe`.
    pub destination_path: String,
    /// Optional Authenticode publisher/thumbprint policy.
    #[serde(default)]
    pub security_policy: UpdateSecurityPolicy,
    /// Optional expected 64-hex SHA-256 override (bypasses manifest fetch when set).
    #[serde(default)]
    pub expected_sha256: Option<String>,
}

/// Request payload for `vn_updater_download_raw_async`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRawRequest {
    /// Expected installer download URL (`https://github.com/...`).
    pub download_url: String,
    /// Destination path for downloaded installer bytes.
    pub destination_path: String,
}

/// Request payload for `vn_updater_send_https_probe_utf8`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(any(test, feature = "test-hooks"))]
pub struct HttpsProbeRequest {
    /// Target HTTPS URL.
    pub url: String,
    /// Require official release download origin (`github.com/{w0otdev,rainaku}/V-Notch/releases/download/...`).
    #[serde(default)]
    pub require_release_origin: bool,
    /// Custom request headers (`[name, value]`).
    #[serde(default)]
    pub headers: Vec<[String; 2]>,
}

/// Response payload returned by `vn_updater_send_https_probe_utf8`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg(any(test, feature = "test-hooks"))]
pub struct HttpsProbeResponse {
    /// Final HTTP status code.
    pub status_code: u16,
    /// Final resolved URL after trusted redirects.
    pub final_url: String,
    /// `ETag` response header if present.
    pub etag: Option<String>,
    /// Base64-encoded response body bytes.
    pub body_base64: String,
    /// Per-hop request headers actually transmitted (`[[[name, value], ...], ...]`).
    pub sent_headers_log: Vec<Vec<[String; 2]>>,
}

/// Snapshot of the cached latest release state returned by `vn_updater_get_latest_cached`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedCheckSnapshot {
    /// Cached release candidate (if any).
    pub release: Option<ReleaseInfo>,
    /// Cached HTTP `ETag` validator.
    pub etag: Option<String>,
    /// Last successful check Unix timestamp in seconds (`0` if none).
    pub last_check_unix_s: i64,
    /// Active rate-limit retry-after Unix timestamp in seconds (`0` if none).
    pub retry_after_unix_s: i64,
    /// Whether the cached check included prereleases.
    pub includes_prereleases: bool,
}

/// Event emitted to WPF via [`EventQueue`] during async update checks and downloads.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UpdaterEvent {
    /// Feed check finished (`not_modified` / `rate_limited_seconds` / `releases`).
    CheckCompleted {
        /// Correlated job ID.
        job_id: u64,
        /// `true` on HTTP 304 Not Modified.
        not_modified: bool,
        /// `true` when HTTP `Link: rel="next"` indicates more changelog pages exist.
        has_more: bool,
        /// New `ETag` header if provided.
        etag: Option<String>,
        /// Rate-limit retry delay in seconds if throttled (`0` otherwise).
        retry_after_seconds: i64,
        /// Parsed releases (empty on 304 or failure).
        releases: Vec<ReleaseInfo>,
        /// `true` when the job stopped due to cancellation.
        cancelled: bool,
        /// Machine-readable error code (`CANCELLED`, `TIMEOUT`, `RATE_LIMITED`, `HTTP_ERROR`, ...).
        error_code: Option<&'static str>,
        /// Optional error description.
        error: Option<String>,
    },
    /// Download progress notification.
    DownloadProgress {
        /// Correlated job ID.
        job_id: u64,
        /// Bytes written so far.
        downloaded_bytes: u64,
        /// Total bytes from `Content-Length` if known.
        total_bytes: Option<u64>,
    },
    /// Download, SHA-256, ECDSA P-256 manifest, and Authenticode verification finished.
    DownloadFinished {
        /// Correlated job ID.
        job_id: u64,
        /// `true` when verified and locked ready for launch.
        verified: bool,
        /// Path to the verified installer file (locked until `release_installer`).
        path: Option<String>,
        /// `true` when the download stopped due to cancellation.
        cancelled: bool,
        /// Machine-readable error code (`CANCELLED`, `HASH_MISMATCH`, `AUTH_FAILED`, ...).
        error_code: Option<&'static str>,
        /// Optional error description.
        error: Option<String>,
    },
}

struct HeldInstaller {
    file: File,
    released: bool,
}

impl Drop for HeldInstaller {
    fn drop(&mut self) {
        if !self.released {
            let _ = self.file.sync_all();
        }
    }
}

struct FeedCacheState {
    cache: UpdateCheckCache,
    last_check_unix_s: i64,
    retry_after_unix_s: i64,
    cache_path: Option<PathBuf>,
}

/// Caller-supplied synchronous HTTP test transport hook registered via `vn_updater_set_http_hook`.
#[derive(Clone, Copy)]
#[cfg(any(test, feature = "test-hooks"))]
pub struct HttpTestHook {
    /// Callback invoked on a blocking Tokio worker thread to execute one HTTP GET hop.
    pub fetch_fn: VnUpdaterHttpFetchFn,
    /// Callback invoked once on completion/error to release the response buffer allocated by `fetch_fn`.
    pub free_fn: VnUpdaterHttpFreeFn,
    /// Opaque user context pointer passed to `fetch_fn` and `free_fn`.
    pub ctx_addr: usize,
}

#[cfg(any(test, feature = "test-hooks"))]
impl HttpTestHook {
    /// Wraps validated test HTTP hook callbacks and caller context pointer.
    #[must_use]
    pub fn new(
        fetch_fn: VnUpdaterHttpFetchFn,
        free_fn: VnUpdaterHttpFreeFn,
        ctx: *mut c_void,
    ) -> Self {
        Self {
            fetch_fn,
            free_fn,
            ctx_addr: ctx as usize,
        }
    }
}

/// Caller-supplied synchronous installer signature hook registered via `vn_updater_set_signature_hook`.
#[derive(Clone, Copy)]
#[cfg(any(test, feature = "test-hooks"))]
pub struct SignatureTestHook {
    /// Callback invoked on a blocking Tokio thread while the installer file lock is held (`!= 0` = trusted).
    pub verify_fn: VnUpdaterSignatureVerifyFn,
    /// Opaque user context pointer passed to `verify_fn`.
    pub ctx_addr: usize,
}

#[cfg(any(test, feature = "test-hooks"))]
impl SignatureTestHook {
    /// Wraps a validated signature callback and caller context pointer.
    #[must_use]
    pub fn new(verify_fn: VnUpdaterSignatureVerifyFn, ctx: *mut c_void) -> Self {
        Self {
            verify_fn,
            ctx_addr: ctx as usize,
        }
    }
}

struct CachedChangelogPage {
    releases: Vec<ReleaseInfo>,
    has_more: bool,
    cached_at_unix_s: i64,
}

#[derive(Clone)]
struct HttpTransport {
    client: Client,
    #[cfg(any(test, feature = "test-hooks"))]
    hook: Arc<HookSlot<HttpTestHook>>,
    timeout_secs: u64,
}

/// Stateful host for `UpdaterHandle`, encapsulating `tokio` runtime, `reqwest 0.13`, and [`ChangelogMergeState`].
pub struct UpdaterHost {
    runtime: Option<Runtime>,
    probe_client: Client,
    download_client: Client,
    #[cfg(any(test, feature = "test-hooks"))]
    http_hook: Arc<HookSlot<HttpTestHook>>,
    #[cfg(any(test, feature = "test-hooks"))]
    signature_hook: Arc<HookSlot<SignatureTestHook>>,
    current_version: String,
    default_feed_url: Option<String>,
    public_key_pem: Option<String>,
    feed_cache: Arc<Mutex<FeedCacheState>>,
    changelog_pages: Arc<Mutex<HashMap<u32, CachedChangelogPage>>>,
    changelog: Mutex<ChangelogMergeState>,
    events: Arc<EventQueue<UpdaterEvent>>,
    next_job_id: AtomicU64,
    cancels: Arc<Mutex<HashMap<u64, watch::Sender<bool>>>>,
    held_installers: Arc<Mutex<HashMap<u64, HeldInstaller>>>,
}

impl Drop for UpdaterHost {
    fn drop(&mut self) {
        let senders: Vec<watch::Sender<bool>> = self.cancels.lock().values().cloned().collect();
        for tx in senders {
            let _ = tx.send(true);
        }
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_millis(500));
        }
        #[cfg(any(test, feature = "test-hooks"))]
        self.http_hook.swap_and_drain(None);
        #[cfg(any(test, feature = "test-hooks"))]
        self.signature_hook.swap_and_drain(None);
    }
}

impl UpdaterHost {
    /// Creates a new [`UpdaterHost`] with default version/cache settings.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if runtime or TLS client initialization fails.
    pub fn new(target_hwnd: isize) -> Result<Self, VnCoreError> {
        Self::with_config(UpdaterHostConfig {
            target_hwnd,
            ..UpdaterHostConfig::default()
        })
    }

    /// Creates a new [`UpdaterHost`] with a 2-thread `tokio` runtime, `reqwest 0.13` clients, and [`UpdateCheckCache`].
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if runtime or TLS client initialization fails.
    pub fn with_config(cfg: UpdaterHostConfig) -> Result<Self, VnCoreError> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("vnotch-updater-tokio")
            .enable_all()
            .build()
            .map_err(|e| VnCoreError::Failure(format!("tokio runtime init failed: {e}")))?;
        let probe_client = build_http_client(CHECK_TIMEOUT_SECS)?;
        let download_client = build_http_client(600)?;
        let cache_state = load_feed_cache_state(cfg.cache_path.as_deref());
        Ok(Self {
            runtime: Some(runtime),
            probe_client,
            download_client,
            #[cfg(any(test, feature = "test-hooks"))]
            http_hook: Arc::new(HookSlot::empty()),
            #[cfg(any(test, feature = "test-hooks"))]
            signature_hook: Arc::new(HookSlot::empty()),
            current_version: cfg.current_version,
            default_feed_url: cfg.feed_url,
            public_key_pem: cfg.public_key_pem,
            feed_cache: Arc::new(Mutex::new(cache_state)),
            changelog_pages: Arc::new(Mutex::new(HashMap::new())),
            changelog: Mutex::new(ChangelogMergeState::new()),
            events: Arc::new(EventQueue::new(128, cfg.target_hwnd, WM_VNOTCH_WAKE)),
            next_job_id: AtomicU64::new(1),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            held_installers: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Registers or clears (`None`) an in-process HTTP test transport hook, waiting for any in-flight hook calls to finish.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_http_hook(&self, hook: Option<HttpTestHook>) {
        self.http_hook.swap_and_drain(hook);
    }

    /// Registers or clears (`None`) an in-process installer signature verification test hook, waiting for any in-flight calls.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn set_signature_hook(&self, hook: Option<SignatureTestHook>) {
        self.signature_hook.swap_and_drain(hook);
    }

    /// Blocks up to `timeout_ms` waiting for queued events (`true` when ready).
    #[must_use]
    pub fn wait_events(&self, timeout_ms: u32) -> bool {
        self.events
            .wait_non_empty(Duration::from_millis(u64::from(timeout_ms)))
    }

    /// Returns a Win32 auto-reset `HANDLE` signalled whenever updater events are pushed.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if `CreateEventW` fails.
    pub fn ensure_wake_handle(&self) -> Result<isize, VnCoreError> {
        self.events.ensure_wake_handle()
    }

    /// Returns the configured current application version string.
    #[must_use]
    pub fn current_version(&self) -> &str {
        &self.current_version
    }

    /// Returns a snapshot of the persisted feed cache state.
    #[must_use]
    pub fn get_latest_cached_snapshot(&self) -> CachedCheckSnapshot {
        let st = self.feed_cache.lock();
        let mut release = st.cache.release.clone();
        if let Some(rel) = release.as_mut()
            && !self.current_version.is_empty()
        {
            rel.is_newer_version = compare_versions(&rel.version, &self.current_version) > 0
                && is_approved_release_info(rel);
        }
        CachedCheckSnapshot {
            release,
            etag: st.cache.etag.clone(),
            last_check_unix_s: st.last_check_unix_s,
            retry_after_unix_s: st.retry_after_unix_s,
            includes_prereleases: st.cache.includes_prereleases,
        }
    }

    /// Merges one page of releases into [`ChangelogMergeState`] and returns the snapshot.
    #[must_use]
    pub fn merge_changelog(&self, req: &ChangelogMergeRequest) -> ChangelogSnapshot {
        self.changelog.lock().merge_page(req)
    }

    /// Resets cached changelog pages and merge state.
    pub fn reset_changelog(&self) {
        self.changelog.lock().reset();
        self.changelog_pages.lock().clear();
    }

    /// Updates the target HWND notified via `PostMessageW` when updater events arrive.
    pub fn set_target_hwnd(&self, hwnd: isize) {
        self.events.set_target_hwnd(hwnd);
    }

    /// Drains up to `max_events` queued [`UpdaterEvent`] notifications.
    #[must_use]
    pub fn drain_events(&self, max_events: usize) -> Vec<UpdaterEvent> {
        let mut out = Vec::new();
        let _ = self.events.drain_into(&mut out, max_events);
        out
    }

    fn probe_transport(&self) -> HttpTransport {
        HttpTransport {
            client: self.probe_client.clone(),
            #[cfg(any(test, feature = "test-hooks"))]
            hook: Arc::clone(&self.http_hook),
            timeout_secs: CHECK_TIMEOUT_SECS,
        }
    }

    fn download_transport(&self) -> HttpTransport {
        HttpTransport {
            client: self.download_client.clone(),
            #[cfg(any(test, feature = "test-hooks"))]
            hook: Arc::clone(&self.http_hook),
            timeout_secs: 600,
        }
    }

    /// Starts an asynchronous release probe job, returning its `job_id`.
    #[must_use]
    pub fn start_check_async(&self, mut req: UpdateCheckRequest) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        if req.current_version.is_empty() {
            req.current_version.clone_from(&self.current_version);
        }
        if req.feed_url.is_none() {
            req.feed_url.clone_from(&self.default_feed_url);
        }
        if req.use_feed_cache
            && let Some(cached_ev) = try_satisfy_from_feed_cache(&self.feed_cache, job_id, &mut req)
        {
            self.publish_cached_event(cached_ev);
            return job_id;
        }
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let ctx = CheckSpawnCtx {
            job_id,
            transport: self.probe_transport(),
            public_key_pem: self.public_key_pem.clone(),
            events: Arc::clone(&self.events),
            cancels: Arc::clone(&self.cancels),
            feed_cache: Arc::clone(&self.feed_cache),
        };
        if let Some(rt) = self.runtime.as_ref() {
            rt.spawn(async move {
                run_and_publish_check(ctx, req, rx).await;
            });
        }
        job_id
    }

    /// Starts an asynchronous changelog page fetch with page-1 cache and Atom fallback on page 1.
    #[must_use]
    pub fn start_changelog_page_async(&self, page: u32, page_url: String) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        if page == 1
            && let Some(ev) = try_hit_changelog_page_cache(&self.changelog_pages, job_id, page)
        {
            self.publish_cached_event(ev);
            return job_id;
        }
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let transport = self.probe_transport();
        let pages = Arc::clone(&self.changelog_pages);
        let events = Arc::clone(&self.events);
        let cancels = Arc::clone(&self.cancels);
        let current_version = self.current_version.clone();
        if let Some(rt) = self.runtime.as_ref() {
            rt.spawn(async move {
                let ev = run_changelog_page_task(
                    job_id,
                    &transport,
                    (page, &page_url, &current_version),
                    rx,
                )
                .await;
                if page == 1 {
                    record_changelog_page_cache(&pages, page, &ev);
                }
                events.push_when_available(ev).await;
                cancels.lock().remove(&job_id);
            });
        }
        job_id
    }

    /// Starts an asynchronous multi-page release history fetch (`page 1..=5`), deduplicating and ordering across all pages.
    #[must_use]
    pub fn start_all_releases_async(&self, include_prereleases: bool) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let transport = self.probe_transport();
        let pages = Arc::clone(&self.changelog_pages);
        let events = Arc::clone(&self.events);
        let cancels = Arc::clone(&self.cancels);
        let current_version = self.current_version.clone();
        if let Some(rt) = self.runtime.as_ref() {
            rt.spawn(async move {
                let ctx = AllReleasesCtx {
                    job_id,
                    transport: &transport,
                    pages: &pages,
                    cancel: rx,
                };
                let ev = run_all_releases_task(&ctx, &current_version, include_prereleases).await;
                events.push_when_available(ev).await;
                cancels.lock().remove(&job_id);
            });
        }
        job_id
    }

    /// Starts an asynchronous download + ECDSA P-256 + SHA-256 + Authenticode/hook job.
    #[must_use]
    pub fn start_download_and_verify_async(&self, req: DownloadVerifyRequest) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let (probe, dl) = (self.probe_transport(), self.download_transport());
        let events = Arc::clone(&self.events);
        let cancels = Arc::clone(&self.cancels);
        let held = Arc::clone(&self.held_installers);
        #[cfg(any(test, feature = "test-hooks"))]
        let signature_hook = Arc::clone(&self.signature_hook);
        if let Some(rt) = self.runtime.as_ref() {
            rt.spawn(async move {
                let ctx = DownloadTaskCtx {
                    job_id,
                    probe: &probe,
                    dl: &dl,
                    events: &events,
                    held: &held,
                    #[cfg(any(test, feature = "test-hooks"))]
                    signature_hook: &signature_hook,
                    cancel_rx: rx,
                };
                let ev = run_download_task(ctx, req).await;
                events.push_when_available(ev).await;
                cancels.lock().remove(&job_id);
            });
        }
        job_id
    }

    /// Starts a raw installer download without manifest/Authenticode verification (`vn_updater_download_raw_async`).
    #[must_use]
    pub fn start_download_raw_async(&self, req: DownloadRawRequest) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let (probe, dl) = (self.probe_transport(), self.download_transport());
        let events = Arc::clone(&self.events);
        let cancels = Arc::clone(&self.cancels);
        let held = Arc::clone(&self.held_installers);
        #[cfg(any(test, feature = "test-hooks"))]
        let signature_hook = Arc::clone(&self.signature_hook);
        if let Some(rt) = self.runtime.as_ref() {
            rt.spawn(async move {
                let ctx = DownloadTaskCtx {
                    job_id,
                    probe: &probe,
                    dl: &dl,
                    events: &events,
                    held: &held,
                    #[cfg(any(test, feature = "test-hooks"))]
                    signature_hook: &signature_hook,
                    cancel_rx: rx,
                };
                let ev = run_download_raw_task(ctx, req).await;
                events.push_when_available(ev).await;
                cancels.lock().remove(&job_id);
            });
        }
        job_id
    }

    fn publish_cached_event(&self, event: UpdaterEvent) {
        if let Some(runtime) = &self.runtime {
            let events = Arc::clone(&self.events);
            runtime.spawn(async move { events.push_when_available(event).await });
        }
    }

    /// Executes an HTTPS GET probe with trusted redirect & credential-stripping parity.
    ///
    /// # Errors
    /// Returns `VnCoreError::Unauthorized` for untrusted URLs/redirects or `VnCoreError::Failure` on HTTP errors.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn send_https_probe(
        &self,
        req: HttpsProbeRequest,
    ) -> Result<HttpsProbeResponse, VnCoreError> {
        let Some(rt) = self.runtime.as_ref() else {
            return Err(VnCoreError::Failure(
                "updater runtime unavailable".to_owned(),
            ));
        };
        let transport = self.probe_transport();
        let (_tx, cancel) = watch::channel(false);
        rt.block_on(execute_https_probe(&transport, req, &cancel))
    }

    /// Releases the exclusive `FILE_SHARE_READ` lock on a verified installer handle.
    pub fn release_installer(&self, job_id: u64) -> bool {
        if let Some(mut entry) = self.held_installers.lock().remove(&job_id) {
            entry.released = true;
            let _ = entry.file.sync_all();
            true
        } else {
            false
        }
    }

    /// Signals cancellation for an in-flight `job_id`.
    pub fn cancel_job(&self, job_id: u64) -> bool {
        if let Some(tx) = self.cancels.lock().get(&job_id) {
            let _ = tx.send(true);
            true
        } else {
            false
        }
    }
}

struct DownloadTaskCtx<'a> {
    job_id: u64,
    probe: &'a HttpTransport,
    dl: &'a HttpTransport,
    events: &'a EventQueue<UpdaterEvent>,
    held: &'a Mutex<HashMap<u64, HeldInstaller>>,
    #[cfg(any(test, feature = "test-hooks"))]
    signature_hook: &'a HookSlot<SignatureTestHook>,
    cancel_rx: watch::Receiver<bool>,
}

struct CheckSpawnCtx {
    job_id: u64,
    transport: HttpTransport,
    public_key_pem: Option<String>,
    events: Arc<EventQueue<UpdaterEvent>>,
    cancels: Arc<Mutex<HashMap<u64, watch::Sender<bool>>>>,
    feed_cache: Arc<Mutex<FeedCacheState>>,
}

struct FinalizeVerifiedArgs<'a> {
    ctx: &'a DownloadTaskCtx<'a>,
    req: &'a DownloadVerifyRequest,
    file: File,
    dst: &'a Path,
    written: u64,
    expected_size: i64,
    actual_sha: &'a str,
    expected_sha: &'a str,
}

fn build_http_client(timeout_secs: u64) -> Result<Client, VnCoreError> {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| VnCoreError::Failure(format!("reqwest client init failed: {e}")))
}

async fn run_and_publish_check(
    ctx: CheckSpawnCtx,
    req: UpdateCheckRequest,
    cancel: watch::Receiver<bool>,
) {
    let mut ev = run_check_task_with_fallback(&ctx, &req, cancel.clone()).await;
    if req.use_feed_cache {
        if let Some(pem) = ctx.public_key_pem.as_deref().filter(|s| !s.is_empty()) {
            let probe = ManifestProbeCtx {
                transport: &ctx.transport,
                current_version: &req.current_version,
                public_key_pem: pem,
                cancel: &cancel,
            };
            ev = enrich_with_verified_candidate(&probe, ev).await;
        }
        record_feed_cache_outcome(&ctx.feed_cache, &req, &ev);
    }
    let final_ev = enrich_not_modified_event(&ctx.feed_cache, &req, ev);
    ctx.events.push_when_available(final_ev).await;
    ctx.cancels.lock().remove(&ctx.job_id);
}

const MAX_ALL_RELEASES_PAGES: u32 = 5;

/// Formats the official GitHub Releases REST API page URL (`per_page=12`).
#[must_use]
pub fn build_changelog_page_url(page: u32) -> String {
    format!("https://api.github.com/repos/w0otdev/V-Notch/releases?per_page=12&page={page}")
}

async fn run_check_task_with_fallback(
    ctx: &CheckSpawnCtx,
    req: &UpdateCheckRequest,
    cancel: watch::Receiver<bool>,
) -> UpdaterEvent {
    let url = req.feed_url.as_deref().unwrap_or(GITHUB_ATOM_URL);
    let etag = req.cached_etag.as_deref().filter(|s| !s.is_empty());
    let ev = run_check_task_url(&ctx.transport, url, (ctx.job_id, etag, req), &cancel).await;
    if req.use_feed_cache
        && url.eq_ignore_ascii_case(GITHUB_ATOM_URL)
        && should_fallback_to_api(&ev)
    {
        return run_check_task_url(
            &ctx.transport,
            GITHUB_RECENT_API_URL,
            (ctx.job_id, None, req),
            &cancel,
        )
        .await;
    }
    ev
}

fn should_fallback_to_api(ev: &UpdaterEvent) -> bool {
    let UpdaterEvent::CheckCompleted {
        cancelled: false,
        error_code: Some(code),
        error,
        ..
    } = ev
    else {
        return false;
    };
    matches!(*code, "PARSE_ERROR" | "HTTP_ERROR")
        || (*code == "HTTP_STATUS"
            && error
                .as_deref()
                .is_some_and(|m| m.contains("404") || m.contains("50")))
}

fn try_hit_changelog_page_cache(
    pages: &Arc<Mutex<HashMap<u32, CachedChangelogPage>>>,
    job_id: u64,
    page: u32,
) -> Option<UpdaterEvent> {
    let now_s = unix_secs_now();
    let guard = pages.lock();
    let entry = guard.get(&page)?;
    if now_s.saturating_sub(entry.cached_at_unix_s) >= FEED_CACHE_TTL_SECS {
        return None;
    }
    Some(UpdaterEvent::CheckCompleted {
        job_id,
        not_modified: false,
        has_more: entry.has_more,
        etag: None,
        retry_after_seconds: 0,
        releases: entry.releases.clone(),
        cancelled: false,
        error_code: None,
        error: None,
    })
}

fn record_changelog_page_cache(
    pages: &Arc<Mutex<HashMap<u32, CachedChangelogPage>>>,
    page: u32,
    ev: &UpdaterEvent,
) {
    if let UpdaterEvent::CheckCompleted {
        cancelled: false,
        error: None,
        releases,
        has_more,
        ..
    } = ev
    {
        pages.lock().insert(
            page,
            CachedChangelogPage {
                releases: releases.clone(),
                has_more: *has_more,
                cached_at_unix_s: unix_secs_now(),
            },
        );
    }
}

struct AllReleasesCtx<'a> {
    job_id: u64,
    transport: &'a HttpTransport,
    pages: &'a Arc<Mutex<HashMap<u32, CachedChangelogPage>>>,
    cancel: watch::Receiver<bool>,
}

async fn run_all_releases_task(
    ctx: &AllReleasesCtx<'_>,
    current_version: &str,
    include_prereleases: bool,
) -> UpdaterEvent {
    let accumulated = match accumulate_all_pages(ctx, current_version).await {
        Ok(items) => items,
        Err(early_ev) => return early_ev,
    };
    let mut releases = order_and_deduplicate_releases(accumulated);
    if !include_prereleases {
        releases.retain(|r| !r.is_prerelease);
    }
    UpdaterEvent::CheckCompleted {
        job_id: ctx.job_id,
        not_modified: false,
        has_more: false,
        etag: None,
        retry_after_seconds: 0,
        releases,
        cancelled: false,
        error_code: None,
        error: None,
    }
}

async fn accumulate_all_pages(
    ctx: &AllReleasesCtx<'_>,
    current_version: &str,
) -> Result<Vec<ReleaseInfo>, UpdaterEvent> {
    let mut accumulated = Vec::new();
    for page in 1..=MAX_ALL_RELEASES_PAGES {
        let ev = fetch_or_cached_page(ctx, page, current_version).await;
        match ev {
            UpdaterEvent::CheckCompleted {
                cancelled: true, ..
            } => return Err(check_cancelled(ctx.job_id)),
            UpdaterEvent::CheckCompleted { error: Some(_), .. } if page == 1 => return Err(ev),
            UpdaterEvent::CheckCompleted { error: Some(_), .. } => break,
            UpdaterEvent::CheckCompleted {
                mut releases,
                has_more,
                ..
            } => {
                accumulated.append(&mut releases);
                if !has_more {
                    break;
                }
            }
            _ => break,
        }
    }
    Ok(accumulated)
}

async fn fetch_or_cached_page(
    ctx: &AllReleasesCtx<'_>,
    page: u32,
    current_version: &str,
) -> UpdaterEvent {
    if page == 1
        && let Some(cached) = try_hit_changelog_page_cache(ctx.pages, ctx.job_id, 1)
    {
        return cached;
    }
    let url = build_changelog_page_url(page);
    let ev = run_changelog_page_task(
        ctx.job_id,
        ctx.transport,
        (page, &url, current_version),
        ctx.cancel.clone(),
    )
    .await;
    if page == 1 {
        record_changelog_page_cache(ctx.pages, 1, &ev);
    }
    ev
}

async fn run_changelog_page_task(
    job_id: u64,
    transport: &HttpTransport,
    ctx: (u32, &str, &str),
    cancel: watch::Receiver<bool>,
) -> UpdaterEvent {
    let (page, page_url, current_version) = ctx;
    let req = UpdateCheckRequest {
        current_version: current_version.to_owned(),
        include_prereleases: true,
        cached_etag: None,
        feed_url: Some(page_url.to_owned()),
        force_refresh: true,
        use_feed_cache: false,
    };
    let mut ev = run_check_task_url(transport, page_url, (job_id, None, &req), &cancel).await;
    if matches!(
        ev,
        UpdaterEvent::CheckCompleted {
            cancelled: false,
            error: Some(_),
            ..
        }
    ) && page == 1
    {
        ev = run_check_task_url(transport, GITHUB_ATOM_URL, (job_id, None, &req), &cancel).await;
    }
    if let UpdaterEvent::CheckCompleted {
        cancelled: false,
        error: None,
        releases,
        ..
    } = &mut ev
    {
        *releases = order_and_deduplicate_releases(std::mem::take(releases));
    }
    ev
}

fn order_and_deduplicate_releases(raw: Vec<ReleaseInfo>) -> Vec<ReleaseInfo> {
    let mut dedup: Vec<(usize, ReleaseInfo)> = Vec::with_capacity(raw.len());
    let mut seen = std::collections::HashSet::with_capacity(raw.len());
    for item in raw {
        let key = if item.release_tag.is_empty() {
            item.version.to_ascii_lowercase()
        } else {
            item.release_tag.to_ascii_lowercase()
        };
        if seen.insert(key) {
            let idx = dedup.len();
            dedup.push((idx, item));
        }
    }
    dedup.sort_by(|a, b| {
        let a_ok = try_parse_release_version(&a.1.version).is_some();
        let b_ok = try_parse_release_version(&b.1.version).is_some();
        match (a_ok, b_ok) {
            (true, true) => compare_versions(&b.1.version, &a.1.version)
                .cmp(&0)
                .then_with(|| a.0.cmp(&b.0)),
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (false, false) => a.0.cmp(&b.0),
        }
    });
    dedup.into_iter().map(|(_, item)| item).collect()
}

#[cfg(test)]
async fn run_check_task(
    job_id: u64,
    client: &Client,
    req: &UpdateCheckRequest,
    cancel: watch::Receiver<bool>,
) -> UpdaterEvent {
    let transport = HttpTransport {
        client: client.clone(),
        hook: Arc::new(HookSlot::empty()),
        timeout_secs: CHECK_TIMEOUT_SECS,
    };
    let url = req.feed_url.as_deref().unwrap_or(GITHUB_ATOM_URL);
    let etag = (!req.force_refresh)
        .then(|| req.cached_etag.as_deref().filter(|s| !s.is_empty()))
        .flatten();
    run_check_task_url(&transport, url, (job_id, etag, req), &cancel).await
}

async fn run_check_task_url(
    transport: &HttpTransport,
    initial_url: &str,
    req_ctx: (u64, Option<&str>, &UpdateCheckRequest),
    cancel: &watch::Receiver<bool>,
) -> UpdaterEvent {
    let (job_id, etag, req) = req_ctx;
    if !is_official_or_api_feed_url(initial_url) {
        return check_err(job_id, "UNTRUSTED_URL", "untrusted release feed URL");
    }
    let deadline = Instant::now() + Duration::from_secs(CHECK_TIMEOUT_SECS);
    let mut url = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECT_HOPS {
        let get_req = HttpGetReq {
            url: &url,
            if_none_match: etag,
            accept_json: is_github_api_url(&url),
            custom_headers: &[],
        };
        let resp = match transport.send_get(get_req, cancel, deadline).await {
            Ok(r) => r,
            Err(e) => return map_check_fetch_err(job_id, e),
        };
        if resp.is_redirection() {
            match resolve_trusted_redirect(&url, &resp, is_trusted_feed_redirect) {
                Ok(Some(next_url)) => {
                    url = next_url;
                    continue;
                }
                Ok(None) => {}
                Err(msg) => return check_err(job_id, "UNTRUSTED_URL", &msg),
            }
        }
        let is_json = is_json_feed_url(&url);
        return handle_check_http_response(job_id, resp, (is_json, req), (cancel, deadline)).await;
    }
    check_err(job_id, "HTTP_ERROR", "exceeded maximum feed redirect hops")
}

fn map_check_fetch_err(job_id: u64, err: HttpFetchErr) -> UpdaterEvent {
    match err {
        HttpFetchErr::Cancelled => check_cancelled(job_id),
        HttpFetchErr::Timeout(m) => check_err(job_id, "TIMEOUT", m),
        HttpFetchErr::SizeLimit(m) => check_err(job_id, "SIZE_LIMIT_EXCEEDED", &m),
        HttpFetchErr::Transport(e) => {
            check_err(job_id, "HTTP_ERROR", &format!("feed HTTP error: {e}"))
        }
    }
}

async fn handle_check_http_response(
    job_id: u64,
    resp: HttpResponse,
    meta: (bool, &UpdateCheckRequest),
    ctrl: (&watch::Receiver<bool>, Instant),
) -> UpdaterEvent {
    let (is_json, req) = meta;
    let status = resp.status_code();
    if status == 304 {
        return UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: true,
            has_more: false,
            etag: resp.etag(),
            retry_after_seconds: 0,
            releases: Vec::new(),
            cancelled: false,
            error_code: None,
            error: None,
        };
    }
    if status == 429 || status == 403 {
        return UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: false,
            has_more: false,
            etag: None,
            retry_after_seconds: resp.retry_after_seconds(),
            releases: Vec::new(),
            cancelled: false,
            error_code: Some("RATE_LIMITED"),
            error: Some(format!("HTTP {status}")),
        };
    }
    parse_check_http_body(job_id, resp, (is_json, req), ctrl).await
}

async fn parse_check_http_body(
    job_id: u64,
    resp: HttpResponse,
    meta: (bool, &UpdateCheckRequest),
    ctrl: (&watch::Receiver<bool>, Instant),
) -> UpdaterEvent {
    let (is_json, req) = meta;
    let (cancel, deadline) = ctrl;
    let status = resp.status_code();
    let has_more = resp.has_more();
    let etag = resp.etag();
    if !(200..300).contains(&status) {
        return check_err(job_id, "HTTP_STATUS", &format!("HTTP {status}"));
    }
    let bytes = match resp
        .read_limited_bytes(
            vnotch_core::updater::MAX_RELEASE_RESPONSE_BYTES,
            cancel,
            deadline,
        )
        .await
    {
        Ok(b) => b,
        Err(HttpFetchErr::Cancelled) => return check_cancelled(job_id),
        Err(HttpFetchErr::Timeout(m)) => return check_err(job_id, "TIMEOUT", m),
        Err(HttpFetchErr::SizeLimit(m)) => return check_err(job_id, "SIZE_LIMIT_EXCEEDED", &m),
        Err(HttpFetchErr::Transport(_)) => {
            return check_err(job_id, "READ_ERROR", "failed reading response body");
        }
    };
    parse_check_payload(job_id, &bytes, (is_json, req), (etag, has_more))
}

fn parse_check_payload(
    job_id: u64,
    bytes: &[u8],
    meta: (bool, &UpdateCheckRequest),
    hdrs: (Option<String>, bool),
) -> UpdaterEvent {
    let (is_json, req) = meta;
    let (etag, has_more) = hdrs;
    let parsed = if is_json {
        parse_github_releases_json(bytes)
    } else {
        parse_atom_releases(bytes)
    };
    match parsed {
        Ok(mut releases) => {
            let mode = if req.use_feed_cache {
                ReleaseNewerMode::MarkNewer
            } else {
                ReleaseNewerMode::ForceNotNewer
            };
            tag_and_filter_releases(
                &mut releases,
                &req.current_version,
                req.include_prereleases,
                mode,
            );
            UpdaterEvent::CheckCompleted {
                job_id,
                not_modified: false,
                has_more,
                etag,
                retry_after_seconds: 0,
                releases,
                cancelled: false,
                error_code: None,
                error: None,
            }
        }
        Err(e) => check_err(job_id, "PARSE_ERROR", &e.to_string()),
    }
}

struct ManifestProbeCtx<'a> {
    transport: &'a HttpTransport,
    current_version: &'a str,
    public_key_pem: &'a str,
    cancel: &'a watch::Receiver<bool>,
}

fn sort_ranked_releases(releases: &[ReleaseInfo]) -> Vec<(usize, ReleaseInfo)> {
    let mut ranked: Vec<(usize, ReleaseInfo)> = releases
        .iter()
        .enumerate()
        .filter(|(_, r)| try_parse_release_version(&r.version).is_some())
        .map(|(i, r)| (i, r.clone()))
        .collect();
    ranked.sort_by(|a, b| {
        compare_versions(&b.1.version, &a.1.version)
            .cmp(&0)
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked
}

async fn enrich_with_verified_candidate(
    probe: &ManifestProbeCtx<'_>,
    mut ev: UpdaterEvent,
) -> UpdaterEvent {
    let UpdaterEvent::CheckCompleted {
        not_modified: false,
        cancelled: false,
        error: None,
        etag,
        releases,
        ..
    } = &mut ev
    else {
        return ev;
    };
    let ranked = sort_ranked_releases(releases);
    let top_version = ranked.first().map(|(_, r)| r.version.clone());
    if let Some(verified) = probe_candidates_manifest(probe, &ranked).await {
        if top_version.as_deref() != Some(verified.version.as_str()) {
            *etag = None;
        }
        *releases = vec![verified];
    } else if let Some((_, mut top_valid)) = ranked.into_iter().next() {
        let is_newer = !probe.current_version.is_empty()
            && compare_versions(&top_valid.version, probe.current_version) > 0;
        if is_newer {
            *etag = None;
            releases.clear();
        } else {
            top_valid.is_newer_version = false;
            *releases = vec![top_valid];
        }
    } else {
        *etag = None;
        releases.clear();
    }
    ev
}

async fn probe_candidates_manifest(
    probe: &ManifestProbeCtx<'_>,
    ranked: &[(usize, ReleaseInfo)],
) -> Option<ReleaseInfo> {
    for (_, rel) in ranked.iter().take(MAX_RELEASE_PROBES) {
        if compare_versions(&rel.version, probe.current_version) <= 0 {
            break;
        }
        let root = format!(
            "https://github.com/w0otdev/V-Notch/releases/download/v{}/",
            rel.version
        );
        for installer in [SELF_CONTAINED_SETUP_NAME, SETUP_NAME] {
            let mut candidate = rel.clone();
            candidate.installer_name = installer.to_owned();
            candidate.download_url = format!("{root}{installer}");
            candidate.manifest_url = format!("{}{MANIFEST_SUFFIX}", candidate.download_url);
            candidate.manifest_signature_url =
                format!("{}{SIGNATURE_SUFFIX}", candidate.download_url);
            if probe_single_manifest(probe, &candidate).await {
                candidate.is_newer_version = true;
                return Some(candidate);
            }
        }
    }
    None
}

async fn probe_single_manifest(probe: &ManifestProbeCtx<'_>, cand: &ReleaseInfo) -> bool {
    let Ok(payload) = fetch_trusted_small_bytes(
        probe.transport,
        &cand.manifest_url,
        MAXIMUM_MANIFEST_BYTES,
        probe.cancel,
    )
    .await
    else {
        return false;
    };
    let Ok(sig) = fetch_trusted_small_bytes(
        probe.transport,
        &cand.manifest_signature_url,
        MAXIMUM_MANIFEST_BYTES,
        probe.cancel,
    )
    .await
    else {
        return false;
    };
    verify_signed_manifest(
        ManifestVerifyInput {
            payload: &payload,
            signature: &sig,
            public_key_pem: probe.public_key_pem,
        },
        ManifestVerifyContext {
            expected_version: &cand.version,
            expected_installer: &cand.installer_name,
            current_version: probe.current_version,
        },
    )
    .is_ok()
}

#[derive(Clone, Copy)]
enum ReleaseNewerMode {
    MarkNewer,
    ForceNotNewer,
}

fn tag_and_filter_releases(
    releases: &mut Vec<ReleaseInfo>,
    current_version: &str,
    include_prereleases: bool,
    mode: ReleaseNewerMode,
) {
    if !include_prereleases {
        releases.retain(|r| !r.is_prerelease);
    }
    let set_newer_flag = matches!(mode, ReleaseNewerMode::MarkNewer) && !current_version.is_empty();
    for r in releases.iter_mut() {
        r.is_newer_version = set_newer_flag && compare_versions(&r.version, current_version) > 0;
    }
}

fn parse_reqwest_retry_after(resp: &reqwest::Response) -> i64 {
    if let Some(reset_epoch) = resp
        .headers()
        .get("X-RateLimit-Reset")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        && reset_epoch > 0
        && reset_epoch < 253_402_300_800
    {
        return clamp_retry_after_seconds(reset_epoch.saturating_sub(unix_secs_now()));
    }
    let raw = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(3600);
    clamp_retry_after_seconds(raw)
}

fn check_cancelled(job_id: u64) -> UpdaterEvent {
    UpdaterEvent::CheckCompleted {
        job_id,
        not_modified: false,
        has_more: false,
        etag: None,
        retry_after_seconds: 0,
        releases: Vec::new(),
        cancelled: true,
        error_code: Some("CANCELLED"),
        error: Some("cancelled".to_owned()),
    }
}

fn check_err(job_id: u64, code: &'static str, msg: &str) -> UpdaterEvent {
    UpdaterEvent::CheckCompleted {
        job_id,
        not_modified: false,
        has_more: false,
        etag: None,
        retry_after_seconds: 0,
        releases: Vec::new(),
        cancelled: false,
        error_code: Some(code),
        error: Some(msg.to_owned()),
    }
}

enum SmallFetchError {
    Cancelled,
    Untrusted(String),
    SizeLimit(String),
    Message(String),
}

enum HttpFetchErr {
    Cancelled,
    Timeout(&'static str),
    SizeLimit(String),
    Transport(String),
}

impl From<HttpFetchErr> for SmallFetchError {
    fn from(err: HttpFetchErr) -> Self {
        match err {
            HttpFetchErr::Cancelled => Self::Cancelled,
            HttpFetchErr::Timeout(m) => Self::Message(m.to_owned()),
            HttpFetchErr::SizeLimit(m) => Self::SizeLimit(m),
            HttpFetchErr::Transport(m) => Self::Message(m),
        }
    }
}

#[cfg(any(test, feature = "test-hooks"))]
struct BufferedHttpResponse {
    status_code: u16,
    etag: Option<String>,
    location: Option<String>,
    has_more: bool,
    retry_after_seconds: i64,
    content_length: Option<u64>,
    body: Vec<u8>,
}

enum HttpResponse {
    Reqwest(reqwest::Response),
    #[cfg(any(test, feature = "test-hooks"))]
    Buffered(BufferedHttpResponse),
}

impl HttpResponse {
    fn status_code(&self) -> u16 {
        match self {
            Self::Reqwest(r) => r.status().as_u16(),
            #[cfg(any(test, feature = "test-hooks"))]
            Self::Buffered(b) => b.status_code,
        }
    }

    fn is_redirection(&self) -> bool {
        matches!(self.status_code(), 301 | 302 | 303 | 307 | 308)
    }

    fn redirect_location(&self) -> Option<String> {
        if !matches!(self.status_code(), 301 | 302 | 303 | 307 | 308) {
            return None;
        }
        match self {
            Self::Reqwest(r) => r
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned),
            #[cfg(any(test, feature = "test-hooks"))]
            Self::Buffered(b) => b.location.clone(),
        }
    }

    fn etag(&self) -> Option<String> {
        match self {
            Self::Reqwest(r) => r
                .headers()
                .get(ETAG)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned),
            #[cfg(any(test, feature = "test-hooks"))]
            Self::Buffered(b) => b.etag.clone(),
        }
    }

    fn has_more(&self) -> bool {
        match self {
            Self::Reqwest(r) => r
                .headers()
                .get_all("Link")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .any(|s| s.to_ascii_lowercase().contains("rel=\"next\"")),
            #[cfg(any(test, feature = "test-hooks"))]
            Self::Buffered(b) => b.has_more,
        }
    }

    fn retry_after_seconds(&self) -> i64 {
        match self {
            Self::Reqwest(r) => parse_reqwest_retry_after(r),
            #[cfg(any(test, feature = "test-hooks"))]
            Self::Buffered(b) => b.retry_after_seconds,
        }
    }

    fn content_length(&self) -> Option<u64> {
        match self {
            Self::Reqwest(r) => r.content_length(),
            #[cfg(any(test, feature = "test-hooks"))]
            Self::Buffered(b) => b
                .content_length
                .or_else(|| u64::try_from(b.body.len()).ok()),
        }
    }

    async fn read_limited_bytes(
        self,
        max_bytes: usize,
        cancel: &watch::Receiver<bool>,
        deadline: Instant,
    ) -> Result<Vec<u8>, HttpFetchErr> {
        let limit_u64 = u64::try_from(max_bytes).unwrap_or(u64::MAX);
        if self.content_length().is_some_and(|len| len > limit_u64) {
            return Err(HttpFetchErr::SizeLimit(
                "response exceeds maximum permitted size".to_owned(),
            ));
        }
        match self {
            Self::Reqwest(resp) => read_reqwest_limited(resp, max_bytes, cancel, deadline).await,
            #[cfg(any(test, feature = "test-hooks"))]
            Self::Buffered(b) => {
                if b.body.len() > max_bytes {
                    return Err(HttpFetchErr::SizeLimit(
                        "response exceeds maximum permitted size".to_owned(),
                    ));
                }
                Ok(b.body)
            }
        }
    }
}

async fn read_reqwest_limited(
    mut resp: reqwest::Response,
    max_bytes: usize,
    cancel: &watch::Receiver<bool>,
    deadline: Instant,
) -> Result<Vec<u8>, HttpFetchErr> {
    let mut out = Vec::new();
    loop {
        let next = tokio::select! {
            c = resp.chunk() => c.map_err(|e| HttpFetchErr::Transport(format!("read failed: {e}")))?,
            () = wait_cancelled(cancel.clone()) => return Err(HttpFetchErr::Cancelled),
            () = sleep_until(deadline) => return Err(HttpFetchErr::Timeout("response body timed out")),
        };
        let Some(chunk) = next else {
            return Ok(out);
        };
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(HttpFetchErr::SizeLimit(
                "response exceeds maximum permitted size".to_owned(),
            ));
        }
        out.extend_from_slice(&chunk);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg(any(test, feature = "test-hooks"))]
struct HookHttpRequest<'a> {
    url: &'a str,
    if_none_match: Option<&'a str>,
    headers: Vec<[&'a str; 2]>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
#[cfg(any(test, feature = "test-hooks"))]
struct HookHttpResponse {
    status_code: u16,
    etag: Option<String>,
    location: Option<String>,
    link: Option<String>,
    has_more: Option<bool>,
    retry_after_seconds: Option<i64>,
    rate_limit_reset_epoch: Option<i64>,
    retry_after_header: Option<String>,
    content_length: Option<u64>,
    body_base64: Option<String>,
    error: Option<String>,
}

#[cfg(any(test, feature = "test-hooks"))]
struct HookOwnedGuard {
    free_fn: VnUpdaterHttpFreeFn,
    ctx_addr: usize,
    buf: VnOwnedBytes,
}

#[cfg(any(test, feature = "test-hooks"))]
impl Drop for HookOwnedGuard {
    fn drop(&mut self) {
        if !self.buf.ptr.is_null() {
            // SAFETY: `free_fn` and `ctx_addr` were validated in `vn_updater_set_http_hook`;
            // `buf` was allocated by the paired `fetch_fn` call and is released at most once.
            unsafe {
                (self.free_fn)(self.ctx_addr as *mut c_void, self.buf.ptr, self.buf.len);
            }
            self.buf.ptr = ptr::null_mut();
            self.buf.len = 0;
        }
    }
}

#[derive(Clone, Copy)]
struct HttpGetReq<'a> {
    url: &'a str,
    if_none_match: Option<&'a str>,
    accept_json: bool,
    custom_headers: &'a [[String; 2]],
}

impl HttpTransport {
    async fn send_get(
        &self,
        req: HttpGetReq<'_>,
        cancel: &watch::Receiver<bool>,
        deadline: Instant,
    ) -> Result<HttpResponse, HttpFetchErr> {
        if *cancel.borrow() {
            return Err(HttpFetchErr::Cancelled);
        }
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(guard) = self.hook.acquire() {
            return send_via_hook(guard, req, cancel, deadline).await;
        }
        let mut builder = self.client.get(req.url);
        if let Some(etag) = req.if_none_match.filter(|s| !s.is_empty()) {
            builder = builder.header(IF_NONE_MATCH, etag);
        }
        if req.accept_json {
            builder = builder.header(ACCEPT, "application/vnd.github+json");
        }
        for [name, value] in req.custom_headers {
            let hdr_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|e| HttpFetchErr::Transport(format!("invalid header name: {e}")))?;
            let hdr_val = HeaderValue::from_str(value)
                .map_err(|e| HttpFetchErr::Transport(format!("invalid header value: {e}")))?;
            builder = builder.header(hdr_name, hdr_val);
        }
        tokio::select! {
            r = builder.send() => r.map(HttpResponse::Reqwest).map_err(|e| HttpFetchErr::Transport(e.to_string())),
            () = wait_cancelled(cancel.clone()) => Err(HttpFetchErr::Cancelled),
            () = sleep_until(deadline) => Err(HttpFetchErr::Timeout("HTTP request timed out")),
        }
    }
}

#[cfg(any(test, feature = "test-hooks"))]
async fn send_via_hook(
    guard: HookGuard<HttpTestHook>,
    req: HttpGetReq<'_>,
    cancel: &watch::Receiver<bool>,
    deadline: Instant,
) -> Result<HttpResponse, HttpFetchErr> {
    let mut headers = Vec::with_capacity(2 + req.custom_headers.len());
    if req.accept_json {
        headers.push(["Accept", "application/vnd.github+json"]);
    }
    if let Some(etag) = req.if_none_match.filter(|s| !s.is_empty()) {
        headers.push(["If-None-Match", etag]);
    }
    for [name, value] in req.custom_headers {
        headers.push([name.as_str(), value.as_str()]);
    }
    let req_bytes = serde_json::to_vec(&HookHttpRequest {
        url: req.url,
        if_none_match: req.if_none_match.filter(|s| !s.is_empty()),
        headers,
    })
    .map_err(|e| HttpFetchErr::Transport(e.to_string()))?;
    let task = tokio::task::spawn_blocking(move || invoke_hook(&guard, &req_bytes));
    tokio::select! {
        res = task => res.map_err(|e| HttpFetchErr::Transport(format!("hook join error: {e}")))?,
        () = wait_cancelled(cancel.clone()) => Err(HttpFetchErr::Cancelled),
        () = sleep_until(deadline) => Err(HttpFetchErr::Timeout("HTTP request timed out")),
    }
}

#[cfg(any(test, feature = "test-hooks"))]
fn invoke_hook(
    guard: &HookGuard<HttpTestHook>,
    req_bytes: &[u8],
) -> Result<HttpResponse, HttpFetchErr> {
    let hook = guard.hook();
    let mut out = VnOwnedBytes::empty();
    let req_len = u32::try_from(req_bytes.len())
        .map_err(|_| HttpFetchErr::Transport("hook request exceeds u32".to_owned()))?;
    // SAFETY: `hook.fetch_fn` and `hook.ctx_addr` were validated non-null in
    // `vn_updater_set_http_hook`; `req_bytes` is readable for `req_len` bytes during the call.
    let rc = unsafe {
        (hook.fetch_fn)(
            hook.ctx_addr as *mut c_void,
            req_bytes.as_ptr(),
            req_len,
            &raw mut out,
        )
    };
    let guard = HookOwnedGuard {
        free_fn: hook.free_fn,
        ctx_addr: hook.ctx_addr,
        buf: out,
    };
    if rc != 0 {
        return Err(HttpFetchErr::Transport(format!(
            "HTTP hook returned status {rc}"
        )));
    }
    if guard.buf.len == 0 || guard.buf.ptr.is_null() {
        return Err(HttpFetchErr::Transport(
            "HTTP hook returned empty response buffer".to_owned(),
        ));
    }
    // SAFETY: `guard.buf.ptr` points to `guard.buf.len` readable bytes owned until `guard` drops.
    let slice = unsafe { std::slice::from_raw_parts(guard.buf.ptr, guard.buf.len as usize) };
    parse_hook_response_slice(slice)
}

#[cfg(any(test, feature = "test-hooks"))]
fn parse_hook_response_slice(slice: &[u8]) -> Result<HttpResponse, HttpFetchErr> {
    let raw: HookHttpResponse = serde_json::from_slice(slice)
        .map_err(|e| HttpFetchErr::Transport(format!("invalid hook response JSON: {e}")))?;
    if let Some(err) = raw.error.as_deref().filter(|s| !s.is_empty()) {
        return Err(HttpFetchErr::Transport(err.to_owned()));
    }
    let body = match raw.body_base64.as_deref() {
        Some(b64) if !b64.is_empty() => decode_base64(b64)
            .map_err(|e| HttpFetchErr::Transport(format!("hook bodyBase64 error: {e}")))?,
        _ => Vec::new(),
    };
    let has_more = raw.has_more.unwrap_or(false)
        || raw
            .link
            .as_deref()
            .is_some_and(|l| l.to_ascii_lowercase().contains("rel=\"next\""));
    let retry_after_seconds = compute_hook_retry_after(&raw);
    Ok(HttpResponse::Buffered(BufferedHttpResponse {
        status_code: raw.status_code,
        etag: raw.etag,
        location: raw.location,
        has_more,
        retry_after_seconds,
        content_length: raw.content_length,
        body,
    }))
}

#[cfg(any(test, feature = "test-hooks"))]
fn compute_hook_retry_after(raw: &HookHttpResponse) -> i64 {
    if let Some(epoch) = raw.rate_limit_reset_epoch
        && epoch > 0
        && epoch < 253_402_300_800
    {
        return clamp_retry_after_seconds(epoch.saturating_sub(unix_secs_now()));
    }
    if let Some(secs) = raw.retry_after_seconds {
        return clamp_retry_after_seconds(secs);
    }
    if let Some(hdr) = raw.retry_after_header.as_deref()
        && let Ok(secs) = hdr.trim().parse::<i64>()
    {
        return clamp_retry_after_seconds(secs);
    }
    clamp_retry_after_seconds(3600)
}

async fn run_download_task(ctx: DownloadTaskCtx<'_>, req: DownloadVerifyRequest) -> UpdaterEvent {
    if !is_official_release_url(&req.download_url)
        || !is_official_release_url(&req.manifest_url)
        || !is_official_release_url(&req.manifest_signature_url)
    {
        return dl_err(ctx.job_id, "UNTRUSTED_URL", "untrusted release asset URL");
    }
    if let Some(sha_override) = req.expected_sha256.as_deref().filter(|s| !s.is_empty()) {
        if !cfg!(any(test, feature = "test-hooks")) {
            return dl_err(
                ctx.job_id,
                "MANIFEST_REQUIRED",
                "signed update manifest is required for production downloads",
            );
        }
        return stream_and_verify_installer(ctx, &req, sha_override, -1).await;
    }
    let manifest = match fetch_and_verify_manifest(&ctx, &req).await {
        Ok(m) => m,
        Err(err) => return map_small_fetch_dl_err(ctx.job_id, "MANIFEST_FAILED", err),
    };
    stream_and_verify_installer(ctx, &req, &manifest.sha256, manifest.size).await
}

async fn run_download_raw_task(ctx: DownloadTaskCtx<'_>, req: DownloadRawRequest) -> UpdaterEvent {
    if !cfg!(any(test, feature = "test-hooks")) {
        return dl_err(
            ctx.job_id,
            "RAW_DOWNLOAD_DISABLED",
            "raw installer downloads are available only to test hooks",
        );
    }
    if !is_official_release_url(&req.download_url) {
        return dl_err(ctx.job_id, "UNTRUSTED_URL", "untrusted release asset URL");
    }
    let dst = Path::new(&req.destination_path);
    match download_to_locked_file(&ctx, &req.download_url, dst).await {
        Ok((file, _written, _sha)) => {
            drop(file);
            UpdaterEvent::DownloadFinished {
                job_id: ctx.job_id,
                verified: false,
                path: Some(req.destination_path),
                cancelled: false,
                error_code: None,
                error: None,
            }
        }
        Err(ev) => ev,
    }
}

async fn download_to_locked_file(
    ctx: &DownloadTaskCtx<'_>,
    download_url: &str,
    dst: &Path,
) -> Result<(File, u64, String), UpdaterEvent> {
    let resp = send_with_trusted_redirects(ctx.dl, download_url, &ctx.cancel_rx)
        .await
        .map_err(|err| map_small_fetch_dl_err(ctx.job_id, "HTTP_ERROR", err))?;
    let total_bytes = resp.content_length();
    let max_bytes = u64::try_from(MAXIMUM_INSTALLER_BYTES).unwrap_or(512 * 1024 * 1024);
    if total_bytes.is_some_and(|len| len > max_bytes) {
        return Err(dl_err(
            ctx.job_id,
            "SIZE_LIMIT_EXCEEDED",
            "installer exceeds maximum permitted size",
        ));
    }
    let mut file =
        open_locked_installer(dst).map_err(|e| dl_err(ctx.job_id, "FILE_OPEN_FAILED", &e))?;
    match write_installer_body(ctx, resp, &mut file, (total_bytes, max_bytes)).await {
        Ok((written, sha)) => Ok((file, written, sha)),
        Err(err) => Err(cleanup_download_failure(ctx.job_id, file, dst, err)),
    }
}

fn map_small_fetch_dl_err(
    job_id: u64,
    fallback_code: &'static str,
    err: SmallFetchError,
) -> UpdaterEvent {
    match err {
        SmallFetchError::Cancelled => dl_cancelled(job_id),
        SmallFetchError::Untrusted(e) => dl_err(job_id, "UNTRUSTED_URL", &e),
        SmallFetchError::SizeLimit(e) => dl_err(job_id, "SIZE_LIMIT_EXCEEDED", &e),
        SmallFetchError::Message(e) => dl_err(job_id, fallback_code, &e),
    }
}

async fn fetch_and_verify_manifest(
    ctx: &DownloadTaskCtx<'_>,
    req: &DownloadVerifyRequest,
) -> Result<vnotch_core::updater::SignedUpdateManifest, SmallFetchError> {
    let manifest_bytes = fetch_trusted_small_bytes(
        ctx.probe,
        &req.manifest_url,
        MAXIMUM_MANIFEST_BYTES,
        &ctx.cancel_rx,
    )
    .await?;
    let sig_bytes = fetch_trusted_small_bytes(
        ctx.probe,
        &req.manifest_signature_url,
        MAXIMUM_MANIFEST_BYTES,
        &ctx.cancel_rx,
    )
    .await?;
    let input = ManifestVerifyInput {
        payload: &manifest_bytes,
        signature: &sig_bytes,
        public_key_pem: &req.public_key_pem,
    };
    let verify_ctx = ManifestVerifyContext {
        expected_version: &req.expected_version,
        expected_installer: &req.expected_installer,
        current_version: &req.current_version,
    };
    verify_signed_manifest(input, verify_ctx).map_err(|e| SmallFetchError::Message(e.to_string()))
}

async fn stream_and_verify_installer(
    ctx: DownloadTaskCtx<'_>,
    req: &DownloadVerifyRequest,
    expected_sha256: &str,
    expected_size: i64,
) -> UpdaterEvent {
    let dst = Path::new(&req.destination_path);
    match download_to_locked_file(&ctx, &req.download_url, dst).await {
        Ok((file, written, digest_hex)) => {
            finalize_verified_file(FinalizeVerifiedArgs {
                ctx: &ctx,
                req,
                file,
                dst,
                written,
                expected_size,
                actual_sha: &digest_hex,
                expected_sha: expected_sha256,
            })
            .await
        }
        Err(ev) => ev,
    }
}

fn cleanup_download_failure(
    job_id: u64,
    file: File,
    dst: &Path,
    err: SmallFetchError,
) -> UpdaterEvent {
    drop(file);
    let _ = std::fs::remove_file(dst);
    map_small_fetch_dl_err(job_id, "DOWNLOAD_FAILED", err)
}

async fn write_installer_body(
    ctx: &DownloadTaskCtx<'_>,
    resp: HttpResponse,
    file: &mut File,
    limits: (Option<u64>, u64),
) -> Result<(u64, String), SmallFetchError> {
    match resp {
        HttpResponse::Reqwest(mut r) => stream_chunks_and_hash(ctx, &mut r, file, limits).await,
        #[cfg(any(test, feature = "test-hooks"))]
        HttpResponse::Buffered(b) => write_buffered_and_hash(ctx, &b.body, file, limits),
    }
}

#[cfg(any(test, feature = "test-hooks"))]
fn write_buffered_and_hash(
    ctx: &DownloadTaskCtx<'_>,
    bytes: &[u8],
    file: &mut File,
    limits: (Option<u64>, u64),
) -> Result<(u64, String), SmallFetchError> {
    let (total_bytes, max_bytes) = limits;
    let written = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if written > max_bytes {
        return Err(SmallFetchError::SizeLimit(
            "installer exceeds maximum permitted size".to_owned(),
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    file.write_all(bytes)
        .map_err(|e| SmallFetchError::Message(format!("installer write failed: {e}")))?;
    file.sync_all()
        .map_err(|e| SmallFetchError::Message(format!("sync failed: {e}")))?;
    emit_download_progress(ctx, written, total_bytes);
    if *ctx.cancel_rx.borrow() {
        return Err(SmallFetchError::Cancelled);
    }
    Ok((written, encode_upper_hex(&hasher.finalize())))
}

fn open_locked_installer(dst: &Path) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(FILE_SHARE_READ)
        .open(dst)
        .map_err(|e| format!("open installer file failed: {e}"))
}

async fn stream_chunks_and_hash(
    ctx: &DownloadTaskCtx<'_>,
    resp: &mut reqwest::Response,
    file: &mut File,
    limits: (Option<u64>, u64),
) -> Result<(u64, String), SmallFetchError> {
    let (total_bytes, max_bytes) = limits;
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let mut next_progress = Instant::now();
    let mut rx = ctx.cancel_rx.clone();
    loop {
        let next_chunk = tokio::select! {
            c = resp.chunk() => c.map_err(|e| SmallFetchError::Message(format!("download chunk failed: {e}")))?,
            () = wait_cancelled(rx.clone()) => return Err(SmallFetchError::Cancelled),
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        written = written.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        if written > max_bytes {
            return Err(SmallFetchError::SizeLimit(
                "installer exceeds maximum permitted size".to_owned(),
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(|e| SmallFetchError::Message(format!("installer write failed: {e}")))?;
        if Instant::now() >= next_progress {
            emit_download_progress(ctx, written, total_bytes);
            next_progress = Instant::now() + Duration::from_millis(100);
        }
        if *rx.borrow_and_update() {
            return Err(SmallFetchError::Cancelled);
        }
    }
    file.sync_all()
        .map_err(|e| SmallFetchError::Message(format!("sync failed: {e}")))?;
    Ok((written, encode_upper_hex(&hasher.finalize())))
}

fn emit_download_progress(ctx: &DownloadTaskCtx<'_>, written: u64, total_bytes: Option<u64>) {
    let _ = ctx.events.push(UpdaterEvent::DownloadProgress {
        job_id: ctx.job_id,
        downloaded_bytes: written,
        total_bytes,
    });
}

fn open_readonly_locked_installer(dst: &Path) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(dst)
        .map_err(|e| format!("reopen installer read-only failed: {e}"))
}

fn transition_to_verified_readonly(
    write_file: File,
    dst: &Path,
    expected_len: u64,
    expected_sha: &str,
) -> Result<File, String> {
    drop(write_file);
    let mut ro_file = open_readonly_locked_installer(dst)?;
    let actual_len = ro_file
        .metadata()
        .map(|m| m.len())
        .map_err(|e| format!("installer metadata failed: {e}"))?;
    let actual_sha = vnotch_core::updater::compute_sha256_hex(&mut ro_file)
        .map_err(|e| format!("installer rehash failed: {e}"))?;
    if actual_len != expected_len || !hashes_match_constant_time(&actual_sha, expected_sha) {
        return Err("installer modified during read-only lock transition".to_owned());
    }
    Ok(ro_file)
}

fn verify_hash_and_lock_ro(args: FinalizeVerifiedArgs<'_>) -> Result<File, UpdaterEvent> {
    let size_ok =
        args.expected_size < 0 || i64::try_from(args.written).ok() == Some(args.expected_size);
    if !size_ok || !hashes_match_constant_time(args.actual_sha, args.expected_sha) {
        drop(args.file);
        let _ = std::fs::remove_file(args.dst);
        return Err(dl_err(
            args.ctx.job_id,
            "HASH_MISMATCH",
            "downloaded installer SHA-256 or size mismatch",
        ));
    }
    transition_to_verified_readonly(args.file, args.dst, args.written, args.expected_sha).map_err(
        |_| {
            let _ = std::fs::remove_file(args.dst);
            dl_err(
                args.ctx.job_id,
                "HASH_MISMATCH",
                "downloaded installer SHA-256 or size mismatch",
            )
        },
    )
}

async fn finalize_verified_file(args: FinalizeVerifiedArgs<'_>) -> UpdaterEvent {
    let job_id = args.ctx.job_id;
    let held = args.ctx.held;
    #[cfg(any(test, feature = "test-hooks"))]
    let sig_hook = args.ctx.signature_hook;
    let req = args.req;
    let dst = args.dst;
    let ro_file = match verify_hash_and_lock_ro(args) {
        Ok(f) => f,
        Err(ev) => return ev,
    };
    if let Err(e) = verify_installer_sig_async(
        #[cfg(any(test, feature = "test-hooks"))]
        sig_hook,
        req,
    )
    .await
    {
        drop(ro_file);
        let _ = std::fs::remove_file(dst);
        return dl_err(job_id, "AUTH_FAILED", &e);
    }
    held.lock().insert(
        job_id,
        HeldInstaller {
            file: ro_file,
            released: false,
        },
    );
    dl_verified(job_id, req.destination_path.clone())
}

async fn verify_installer_sig_async(
    #[cfg(any(test, feature = "test-hooks"))] signature_hook: &HookSlot<SignatureTestHook>,
    req: &DownloadVerifyRequest,
) -> Result<(), String> {
    let path = req.destination_path.clone();
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(guard) = signature_hook.acquire() {
        let trusted = tokio::task::spawn_blocking(move || invoke_signature_hook(&guard, &path))
            .await
            .map_err(|e| format!("signature hook task failed: {e}"))?;
        if trusted {
            return Ok(());
        }
        return Err("authenticode signature check rejected installer".to_owned());
    }
    let policy = req.security_policy.clone();
    tokio::task::spawn_blocking(move || {
        policy
            .verify_installer_signature(&path, &Win32AuthenticodeVerifier)
            .map(|_| ())
    })
    .await
    .map_err(|e| format!("authenticode verification task failed: {e}"))?
}

#[cfg(any(test, feature = "test-hooks"))]
fn invoke_signature_hook(guard: &HookGuard<SignatureTestHook>, path: &str) -> bool {
    let hook = guard.hook();
    let Ok(len) = u32::try_from(path.len()) else {
        return false;
    };
    // SAFETY: `hook.verify_fn` and `hook.ctx_addr` were validated in `vn_updater_set_signature_hook`;
    // `path.as_ptr()` is readable for `len` UTF-8 bytes for the synchronous duration of the call.
    let rc = unsafe { (hook.verify_fn)(hook.ctx_addr as *mut c_void, path.as_ptr(), len) };
    rc != 0
}

#[cfg(any(test, feature = "test-hooks"))]
fn is_https_probe_url(url: &str) -> bool {
    if url.bytes().any(|b| b < 0x20 || b == 0x7f) || url.contains('\\') {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if !parsed.scheme().eq_ignore_ascii_case("https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<std::net::IpAddr>() {
        let octets: &[u8] = match &ip {
            std::net::IpAddr::V4(v4) => &v4.octets(),
            std::net::IpAddr::V6(v6) => &v6.octets(),
        };
        return vnotch_core::clipboard::ssrf::is_public_ip_bytes(octets).unwrap_or(false);
    }
    let lower = bare.to_ascii_lowercase();
    let blocked_tld = lower
        .rsplit('.')
        .next()
        .is_some_and(|tld| tld == "local" || tld == "internal");
    !lower.is_empty() && lower != "localhost" && !blocked_tld
}

#[cfg(any(test, feature = "test-hooks"))]
async fn execute_https_probe(
    transport: &HttpTransport,
    req: HttpsProbeRequest,
    cancel: &watch::Receiver<bool>,
) -> Result<HttpsProbeResponse, VnCoreError> {
    let origin_ok = if req.require_release_origin {
        is_official_release_url(&req.url)
    } else {
        is_https_probe_url(&req.url)
    };
    if !origin_ok {
        return Err(VnCoreError::Unauthorized("untrusted HTTPS probe origin"));
    }
    let validator: fn(&str) -> bool = if req.require_release_origin {
        is_trusted_release_redirect
    } else {
        is_https_probe_url
    };
    execute_https_probe_loop(transport, req, validator, cancel).await
}

#[cfg(any(test, feature = "test-hooks"))]
async fn execute_https_probe_loop(
    transport: &HttpTransport,
    req: HttpsProbeRequest,
    validator: fn(&str) -> bool,
    cancel: &watch::Receiver<bool>,
) -> Result<HttpsProbeResponse, VnCoreError> {
    let mut url = req.url;
    let mut sent_headers_log = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(transport.timeout_secs);
    for hop in 0..=MAX_REDIRECT_HOPS {
        let hop_headers = probe_hop_headers(&req.headers, hop);
        sent_headers_log.push(hop_headers.clone());
        let get_req = HttpGetReq {
            url: &url,
            if_none_match: None,
            accept_json: false,
            custom_headers: &hop_headers,
        };
        let resp = transport
            .send_get(get_req, cancel, deadline)
            .await
            .map_err(|e| VnCoreError::Failure(format_fetch_err(&e)))?;
        if resp.is_redirection() {
            url = resolve_trusted_redirect(&url, &resp, validator)
                .map_err(|_| VnCoreError::Unauthorized("untrusted HTTPS redirect target"))?
                .ok_or_else(|| {
                    VnCoreError::Failure("redirect missing Location header".to_owned())
                })?;
            continue;
        }
        return finish_probe_response(resp, url, sent_headers_log, (cancel, deadline)).await;
    }
    Err(VnCoreError::Failure(
        "exceeded maximum redirect hops".to_owned(),
    ))
}

#[cfg(any(test, feature = "test-hooks"))]
async fn finish_probe_response(
    resp: HttpResponse,
    final_url: String,
    sent_headers_log: Vec<Vec<[String; 2]>>,
    ctrl: (&watch::Receiver<bool>, Instant),
) -> Result<HttpsProbeResponse, VnCoreError> {
    let status_code = resp.status_code();
    let etag = resp.etag();
    let bytes = resp
        .read_limited_bytes(
            vnotch_core::updater::MAX_RELEASE_RESPONSE_BYTES,
            ctrl.0,
            ctrl.1,
        )
        .await
        .map_err(|e| VnCoreError::Failure(format_fetch_err(&e)))?;
    Ok(HttpsProbeResponse {
        status_code,
        final_url,
        etag,
        body_base64: encode_base64(&bytes),
        sent_headers_log,
    })
}

#[cfg(any(test, feature = "test-hooks"))]
fn probe_hop_headers(base: &[[String; 2]], hop: usize) -> Vec<[String; 2]> {
    if hop == 0 {
        return base.to_vec();
    }
    base.iter()
        .filter(|[name, _]| {
            !name.eq_ignore_ascii_case("authorization")
                && !name.eq_ignore_ascii_case("cookie")
                && !name.eq_ignore_ascii_case("proxy-authorization")
                && !name.eq_ignore_ascii_case("host")
        })
        .cloned()
        .collect()
}

#[cfg(any(test, feature = "test-hooks"))]
fn format_fetch_err(err: &HttpFetchErr) -> String {
    match err {
        HttpFetchErr::Cancelled => "cancelled".to_owned(),
        HttpFetchErr::Timeout(m) => (*m).to_owned(),
        HttpFetchErr::SizeLimit(m) | HttpFetchErr::Transport(m) => m.clone(),
    }
}

async fn fetch_trusted_small_bytes(
    transport: &HttpTransport,
    url: &str,
    max_bytes: usize,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<u8>, SmallFetchError> {
    let resp = send_with_trusted_redirects(transport, url, cancel).await?;
    let deadline = Instant::now() + Duration::from_secs(transport.timeout_secs);
    resp.read_limited_bytes(max_bytes, cancel, deadline)
        .await
        .map_err(SmallFetchError::from)
}

async fn send_with_trusted_redirects(
    transport: &HttpTransport,
    initial_url: &str,
    cancel: &watch::Receiver<bool>,
) -> Result<HttpResponse, SmallFetchError> {
    let mut url = initial_url.to_owned();
    let deadline = Instant::now() + Duration::from_secs(transport.timeout_secs);
    for _ in 0..=MAX_REDIRECT_HOPS {
        let get_req = HttpGetReq {
            url: &url,
            if_none_match: None,
            accept_json: false,
            custom_headers: &[],
        };
        let resp = transport
            .send_get(get_req, cancel, deadline)
            .await
            .map_err(SmallFetchError::from)?;
        if resp.is_redirection() {
            let next_url = resolve_trusted_redirect(&url, &resp, is_trusted_release_redirect)
                .map_err(SmallFetchError::Untrusted)?
                .ok_or_else(|| {
                    SmallFetchError::Message("redirect missing Location header".to_owned())
                })?;
            url = next_url;
            continue;
        }
        let status = resp.status_code();
        if !(200..300).contains(&status) {
            return Err(SmallFetchError::Message(format!("HTTP error {status}")));
        }
        return Ok(resp);
    }
    Err(SmallFetchError::Message(
        "exceeded maximum release redirect hops".to_owned(),
    ))
}

fn resolve_trusted_redirect(
    base: &str,
    resp: &HttpResponse,
    validator: fn(&str) -> bool,
) -> Result<Option<String>, String> {
    let Some(loc) = resp.redirect_location() else {
        return Err("redirect missing Location header".to_owned());
    };
    let resolved = resolve_redirect_url(base, &loc)
        .ok_or_else(|| format!("invalid redirect target: {loc}"))?;
    if !validator(&resolved) {
        return Err(format!("untrusted redirect target: {resolved}"));
    }
    Ok(Some(resolved))
}

fn resolve_redirect_url(base: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.is_empty() {
        return None;
    }
    if has_uri_scheme(loc) {
        return Some(loc.to_owned());
    }
    let (scheme, rest) = base.split_once("://")?;
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() {
        return None;
    }
    if loc.starts_with("//") {
        return Some(format!("{scheme}:{loc}"));
    }
    if loc.starts_with('/') {
        return Some(format!("{scheme}://{authority}{loc}"));
    }
    let base_path_raw = &rest[auth_end..];
    let base_path = base_path_raw.split(['?', '#']).next().unwrap_or("/");
    let dir = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    let joined = format!("{dir}{loc}");
    Some(format!(
        "{scheme}://{authority}{}",
        normalize_uri_path(&joined)
    ))
}

fn has_uri_scheme(loc: &str) -> bool {
    let Some((scheme, _)) = loc.split_once(':') else {
        return false;
    };
    !scheme.is_empty()
        && !scheme.contains(['/', '?', '#'])
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn normalize_uri_path(path: &str) -> String {
    let (clean_path, suffix) = match path.find(['?', '#']) {
        Some(idx) => (&path[..idx], &path[idx..]),
        None => (path, ""),
    };
    let mut stack: Vec<&str> = Vec::new();
    for seg in clean_path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                let _ = stack.pop();
            }
            s => stack.push(s),
        }
    }
    let mut out = format!("/{}", stack.join("/"));
    if clean_path.ends_with('/') && out != "/" {
        out.push('/');
    }
    out.push_str(suffix);
    out
}

async fn wait_cancelled(mut rx: watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

fn dl_verified(job_id: u64, path: String) -> UpdaterEvent {
    UpdaterEvent::DownloadFinished {
        job_id,
        verified: true,
        path: Some(path),
        cancelled: false,
        error_code: None,
        error: None,
    }
}

fn dl_cancelled(job_id: u64) -> UpdaterEvent {
    UpdaterEvent::DownloadFinished {
        job_id,
        verified: false,
        path: None,
        cancelled: true,
        error_code: Some("CANCELLED"),
        error: Some("cancelled".to_owned()),
    }
}

fn dl_err(job_id: u64, code: &'static str, msg: &str) -> UpdaterEvent {
    UpdaterEvent::DownloadFinished {
        job_id,
        verified: false,
        path: None,
        cancelled: false,
        error_code: Some(code),
        error: Some(msg.to_owned()),
    }
}

fn is_official_or_api_feed_url(url: &str) -> bool {
    url.eq_ignore_ascii_case(GITHUB_ATOM_URL)
        || url.starts_with("https://api.github.com/repos/w0otdev/V-Notch/releases")
        || url.starts_with("https://api.github.com/repos/rainaku/V-Notch/releases")
}

fn is_github_api_url(url: &str) -> bool {
    url.starts_with("https://api.github.com/")
}

fn is_json_feed_url(url: &str) -> bool {
    is_github_api_url(url)
        || Path::new(url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

fn is_trusted_feed_redirect(url: &str) -> bool {
    is_official_or_api_feed_url(url)
        || is_trusted_release_redirect(url)
        || url.starts_with("https://api.github.com/repositories/")
}

fn unix_secs_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

fn is_approved_release_info(rel: &ReleaseInfo) -> bool {
    (rel.installer_name.eq_ignore_ascii_case(SETUP_NAME)
        || rel
            .installer_name
            .eq_ignore_ascii_case(SELF_CONTAINED_SETUP_NAME))
        && is_official_release_url(&rel.download_url)
        && is_official_release_url(&rel.manifest_url)
        && is_official_release_url(&rel.manifest_signature_url)
}

fn load_feed_cache_state(path: Option<&str>) -> FeedCacheState {
    let cache_path = path.filter(|p| !p.trim().is_empty()).map(PathBuf::from);
    if let Some(p) = &cache_path
        && let Some(loaded) = try_parse_valid_cache_file(p, unix_secs_now())
    {
        return FeedCacheState {
            cache_path,
            ..loaded
        };
    }
    FeedCacheState {
        cache: UpdateCheckCache {
            last_check_utc: String::new(),
            retry_after_utc: String::new(),
            etag: None,
            includes_prereleases: false,
            release: None,
            schema_version: UPDATE_CACHE_SCHEMA_VERSION,
        },
        last_check_unix_s: 0,
        retry_after_unix_s: 0,
        cache_path,
    }
}

fn try_parse_valid_cache_file(p: &Path, now_s: i64) -> Option<FeedCacheState> {
    if !p.metadata().is_ok_and(|m| m.len() <= 2 * 1024 * 1024) {
        return None;
    }
    let raw = std::fs::read_to_string(p).ok()?;
    let mut cache = serde_json::from_str::<UpdateCheckCache>(&raw).ok()?;
    if cache.schema_version != UPDATE_CACHE_SCHEMA_VERSION {
        return None;
    }
    let lc = parse_iso_utc(&cache.last_check_utc).unwrap_or(0);
    let ra = parse_iso_utc(&cache.retry_after_utc).unwrap_or(0);
    if lc > now_s || ra > now_s.saturating_add(86_400) {
        return None;
    }
    if cache
        .release
        .as_ref()
        .is_some_and(|r| try_parse_release_version(&r.version).is_none())
    {
        cache.release = None;
        cache.etag = None;
    }
    Some(FeedCacheState {
        cache,
        last_check_unix_s: lc,
        retry_after_unix_s: ra,
        cache_path: None,
    })
}

fn try_satisfy_from_feed_cache(
    feed_cache: &Arc<Mutex<FeedCacheState>>,
    job_id: u64,
    req: &mut UpdateCheckRequest,
) -> Option<UpdaterEvent> {
    try_satisfy_from_feed_cache_at(feed_cache, job_id, req, unix_secs_now())
}

fn try_satisfy_from_feed_cache_at(
    feed_cache: &Arc<Mutex<FeedCacheState>>,
    job_id: u64,
    req: &mut UpdateCheckRequest,
    now_s: i64,
) -> Option<UpdaterEvent> {
    let mut st = feed_cache.lock();
    if st.cache.includes_prereleases != req.include_prereleases {
        st.cache.includes_prereleases = req.include_prereleases;
        st.cache.release = None;
        st.cache.etag = None;
        st.last_check_unix_s = 0;
        st.cache.last_check_utc.clear();
    }
    if !req.force_refresh && st.retry_after_unix_s > now_s {
        return Some(cached_check_event(
            job_id,
            &st.cache,
            req,
            (st.retry_after_unix_s - now_s, Some("RATE_LIMITED")),
        ));
    }
    if !req.force_refresh
        && st.last_check_unix_s > 0
        && now_s.saturating_sub(st.last_check_unix_s) < FEED_CACHE_TTL_SECS
        && st.cache.release.is_some()
    {
        return Some(cached_check_event(job_id, &st.cache, req, (0, None)));
    }
    if req.cached_etag.is_none() {
        req.cached_etag.clone_from(&st.cache.etag);
    }
    None
}

fn cached_check_event(
    job_id: u64,
    cache: &UpdateCheckCache,
    req: &UpdateCheckRequest,
    rate: (i64, Option<&'static str>),
) -> UpdaterEvent {
    let (retry_after_seconds, error_code) = rate;
    UpdaterEvent::CheckCompleted {
        job_id,
        not_modified: false,
        has_more: false,
        etag: cache.etag.clone(),
        retry_after_seconds,
        releases: cached_release_list(cache, req),
        cancelled: false,
        error_code,
        error: error_code.map(|_| "cached retry-after active".to_owned()),
    }
}

fn cached_release_list(cache: &UpdateCheckCache, req: &UpdateCheckRequest) -> Vec<ReleaseInfo> {
    let Some(mut rel) = cache.release.clone() else {
        return Vec::new();
    };
    if !req.include_prereleases && rel.is_prerelease {
        return Vec::new();
    }
    if !req.current_version.is_empty() {
        rel.is_newer_version = compare_versions(&rel.version, &req.current_version) > 0
            && is_approved_release_info(&rel);
    } else if !is_approved_release_info(&rel) {
        rel.is_newer_version = false;
    }
    vec![rel]
}

fn enrich_not_modified_event(
    feed_cache: &Arc<Mutex<FeedCacheState>>,
    req: &UpdateCheckRequest,
    mut ev: UpdaterEvent,
) -> UpdaterEvent {
    if let UpdaterEvent::CheckCompleted {
        not_modified: true,
        releases,
        etag,
        ..
    } = &mut ev
    {
        let st = feed_cache.lock();
        *releases = cached_release_list(&st.cache, req);
        if etag.is_none() {
            etag.clone_from(&st.cache.etag);
        }
    }
    ev
}

struct FeedCacheOutcome<'a> {
    not_modified: bool,
    has_error: bool,
    retry_after_seconds: i64,
    etag: Option<&'a str>,
    releases: &'a [ReleaseInfo],
}

fn record_feed_cache_outcome(
    feed_cache: &Arc<Mutex<FeedCacheState>>,
    req: &UpdateCheckRequest,
    ev: &UpdaterEvent,
) {
    let UpdaterEvent::CheckCompleted {
        not_modified,
        etag,
        retry_after_seconds,
        releases,
        cancelled,
        error,
        ..
    } = ev
    else {
        return;
    };
    if *cancelled {
        return;
    }
    let outcome = FeedCacheOutcome {
        not_modified: *not_modified,
        has_error: error.is_some(),
        retry_after_seconds: *retry_after_seconds,
        etag: etag.as_deref(),
        releases,
    };
    let (snapshot, path) = {
        let mut st = feed_cache.lock();
        apply_cache_update(&mut st, req, &outcome);
        (st.cache.clone(), st.cache_path.clone())
    };
    if let Some(dst) = path {
        persist_feed_cache_atomic(&dst, &snapshot);
    }
}

fn clear_cached_feed_entry(st: &mut FeedCacheState) {
    st.cache.release = None;
    st.cache.etag = None;
    st.last_check_unix_s = 0;
    st.cache.last_check_utc.clear();
}

fn apply_cache_update(
    st: &mut FeedCacheState,
    req: &UpdateCheckRequest,
    out: &FeedCacheOutcome<'_>,
) {
    let now_s = unix_secs_now();
    if out.has_error {
        clear_cached_feed_entry(st);
        if out.retry_after_seconds > 0 {
            st.retry_after_unix_s = now_s + out.retry_after_seconds;
            st.cache.retry_after_utc = format_iso_utc(st.retry_after_unix_s);
        }
    } else if out.retry_after_seconds > 0 {
        st.retry_after_unix_s = now_s + out.retry_after_seconds;
        st.cache.retry_after_utc = format_iso_utc(st.retry_after_unix_s);
    } else {
        apply_cache_success(st, req, out, now_s);
    }
    st.cache.schema_version = UPDATE_CACHE_SCHEMA_VERSION;
}

fn apply_cache_success(
    st: &mut FeedCacheState,
    req: &UpdateCheckRequest,
    out: &FeedCacheOutcome<'_>,
    now_s: i64,
) {
    st.last_check_unix_s = now_s;
    st.retry_after_unix_s = 0;
    st.cache.last_check_utc = format_iso_utc(now_s);
    st.cache.retry_after_utc.clear();
    st.cache.includes_prereleases = req.include_prereleases;
    if out.not_modified {
        if let Some(new_etag) = out.etag {
            st.cache.etag = Some(new_etag.to_owned());
        }
        return;
    }
    st.cache.release = out.releases.first().cloned();
    if st.cache.release.is_none() {
        clear_cached_feed_entry(st);
    } else {
        st.cache.etag = out.etag.map(ToOwned::to_owned);
    }
}

fn persist_feed_cache_atomic(dst: &Path, cache: &UpdateCheckCache) {
    let Some(json) = serde_json::to_string_pretty(cache).ok() else {
        return;
    };
    if let Some(parent) = dst.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = dst.with_extension("json.tmp");
    if std::fs::write(&tmp, json.as_bytes()).is_ok() {
        let _ = Win32FileReplacer.replace_file(&tmp.to_string_lossy(), &dst.to_string_lossy());
    }
    let _ = std::fs::remove_file(&tmp);
}

fn format_iso_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m, d)
}

fn parse_iso_utc(iso: &str) -> Option<i64> {
    let s = iso.trim();
    if s.len() < 19 || !s.is_ascii() {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    let hh: i64 = s[11..13].parse().ok()?;
    let mm: i64 = s[14..16].parse().ok()?;
    let ss: i64 = s[17..19].parse().ok()?;
    let days = days_from_civil(y, m, d);
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_event_waits_for_space_without_losing_completion() {
        use std::future::Future;
        use std::task::{Context, Waker};

        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let events = EventQueue::new(1, 0, WM_VNOTCH_WAKE);
            events
                .push(UpdaterEvent::DownloadProgress {
                    job_id: 1,
                    downloaded_bytes: 1,
                    total_bytes: None,
                })
                .unwrap();
            let mut publish =
                std::pin::pin!(events.push_when_available(dl_err(1, "CANCELLED", "cancelled")));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(publish.as_mut().poll(&mut cx).is_pending());
            let mut drained = Vec::new();
            events.drain_into(&mut drained, 1);
            tokio::time::timeout(Duration::from_secs(1), publish)
                .await
                .unwrap();
            drained.clear();
            assert_eq!(events.drain_into(&mut drained, 1), 1);
            assert!(matches!(
                drained[0],
                UpdaterEvent::DownloadFinished { job_id: 1, .. }
            ));
        });
    }

    #[test]
    fn iso_utc_roundtrip_is_exact() {
        let ts = 1_795_748_160_i64;
        assert_eq!(parse_iso_utc(&format_iso_utc(ts)), Some(ts));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn updater_host_drop_cancels_active_watches() {
        let Ok(host) = UpdaterHost::new(0) else {
            return;
        };
        let (tx, rx) = watch::channel(false);
        host.cancels.lock().insert(777, tx);
        drop(host);
        assert!(*rx.borrow());
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn cancelled_check_emits_structured_fields() {
        let Ok(host) = UpdaterHost::new(0) else {
            return;
        };
        let (tx, rx) = watch::channel(true);
        let _keep = tx;
        let ev = host.runtime.as_ref().map(|rt| {
            let req = UpdateCheckRequest {
                current_version: "2.4.0".to_owned(),
                include_prereleases: false,
                cached_etag: None,
                feed_url: None,
                force_refresh: false,
                use_feed_cache: false,
            };
            rt.block_on(run_check_task(55, &host.probe_client, &req, rx))
        });
        assert!(matches!(
            ev,
            Some(UpdaterEvent::CheckCompleted {
                job_id: 55,
                cancelled: true,
                error_code: Some("CANCELLED"),
                ..
            })
        ));
    }

    fn sample_cached_release(version: &str) -> ReleaseInfo {
        let base =
            format!("https://github.com/w0otdev/V-Notch/releases/download/v{version}/{SETUP_NAME}");
        ReleaseInfo {
            version: version.to_owned(),
            release_tag: format!("v{version}"),
            download_url: base.clone(),
            manifest_url: format!("{base}{MANIFEST_SUFFIX}"),
            manifest_signature_url: format!("{base}{SIGNATURE_SUFFIX}"),
            installer_name: SETUP_NAME.to_owned(),
            release_notes: String::new(),
            published_at: String::new(),
            is_newer_version: false,
            is_prerelease: false,
        }
    }

    fn write_sample_feed_cache(cache_file: &Path, version: &str) {
        let cache = UpdateCheckCache {
            last_check_utc: format_iso_utc(unix_secs_now() - 30),
            retry_after_utc: String::new(),
            etag: Some("\"v9\"".to_owned()),
            includes_prereleases: false,
            release: Some(sample_cached_release(version)),
            schema_version: UPDATE_CACHE_SCHEMA_VERSION,
        };
        persist_feed_cache_atomic(cache_file, &cache);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn feed_cache_hits_ttl_and_tags_current_version() {
        let dir = std::env::temp_dir().join(format!("vn-upd-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache_file = dir.join("update-cache.json");
        write_sample_feed_cache(&cache_file, "9.9.9");
        let Ok(host) = UpdaterHost::with_config(UpdaterHostConfig {
            current_version: "2.4.0".to_owned(),
            cache_path: Some(cache_file.to_string_lossy().into_owned()),
            ..UpdaterHostConfig::default()
        }) else {
            return;
        };
        let mut req = UpdateCheckRequest {
            current_version: String::new(),
            include_prereleases: false,
            cached_etag: None,
            feed_url: None,
            force_refresh: false,
            use_feed_cache: true,
        };
        let j1 = host.start_check_async(req.clone());
        assert!(host.wait_events(2_000));
        let evs = host.drain_events(4);
        assert!(matches!(
            evs.as_slice(),
            [UpdaterEvent::CheckCompleted { job_id, releases, cancelled: false, .. }]
                if *job_id == j1 && releases.len() == 1 && releases[0].is_newer_version
        ));
        req.force_refresh = true;
        assert!(try_satisfy_from_feed_cache(&host.feed_cache, 2, &mut req).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redirect_resolution_handles_relative_and_rejects_untrusted() {
        let dl_base =
            "https://github.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup.exe";
        assert_eq!(
            resolve_redirect_url(
                dl_base,
                "/w0otdev/V-Notch/releases/download/v99.4.1/V-Notch-Setup.exe"
            )
            .as_deref(),
            Some("https://github.com/w0otdev/V-Notch/releases/download/v99.4.1/V-Notch-Setup.exe")
        );
        assert_eq!(
            resolve_redirect_url(dl_base, "V-Notch-Setup-SelfContained.exe").as_deref(),
            Some(
                "https://github.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup-SelfContained.exe"
            )
        );
        let http_evil = resolve_redirect_url(dl_base, "http://evil.test/setup").unwrap();
        assert!(!is_trusted_release_redirect(&http_evil));
        let rel_api = resolve_redirect_url(
            GITHUB_RECENT_API_URL,
            "/repos/w0otdev/V-Notch/releases?page=2",
        )
        .unwrap();
        assert!(is_trusted_feed_redirect(&rel_api));
    }

    #[test]
    fn prerelease_channel_switch_clears_etag_and_cache() {
        const NOW_S: i64 = 1_795_748_160;
        let state = Arc::new(Mutex::new(FeedCacheState {
            cache: UpdateCheckCache {
                last_check_utc: format_iso_utc(NOW_S - 30),
                retry_after_utc: String::new(),
                etag: Some("\"stable-etag\"".to_owned()),
                includes_prereleases: false,
                release: Some(sample_cached_release("99.1.0")),
                schema_version: UPDATE_CACHE_SCHEMA_VERSION,
            },
            last_check_unix_s: NOW_S - 30,
            retry_after_unix_s: 0,
            cache_path: None,
        }));
        let mut req = UpdateCheckRequest {
            current_version: "2.4.0".to_owned(),
            include_prereleases: true,
            cached_etag: None,
            feed_url: None,
            force_refresh: false,
            use_feed_cache: true,
        };
        assert!(try_satisfy_from_feed_cache_at(&state, 1, &mut req, NOW_S).is_none());
        assert!(req.cached_etag.is_none());
        let st = state.lock();
        assert!(st.cache.etag.is_none());
        assert!(st.cache.release.is_none());
        assert!(st.cache.includes_prereleases);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn failed_manifest_verification_clears_newer_candidate() {
        let Ok(host) = UpdaterHost::new(0) else {
            return;
        };
        let (_tx, rx) = watch::channel(false);
        let transport = HttpTransport {
            client: host.probe_client.clone(),
            hook: Arc::new(HookSlot::new(Some(HttpTestHook::new(
                test_404_hook_fetch,
                test_hook_free,
                ptr::null_mut(),
            )))),
            timeout_secs: 5,
        };
        let rt = host.runtime.as_ref().unwrap();
        let probe = ManifestProbeCtx {
            transport: &transport,
            current_version: "2.4.0",
            public_key_pem: "invalid-pem",
            cancel: &rx,
        };
        let ev_newer = rt.block_on(enrich_with_verified_candidate(
            &probe,
            sample_check_completed_event("99.1.0", true),
        ));
        assert!(matches!(
            &ev_newer,
            UpdaterEvent::CheckCompleted { releases, etag: None, .. } if releases.is_empty()
        ));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn non_newer_release_preserves_candidate_and_etag() {
        let Ok(host) = UpdaterHost::new(0) else {
            return;
        };
        let (_tx, rx) = watch::channel(false);
        let transport = HttpTransport {
            client: host.probe_client.clone(),
            hook: Arc::new(HookSlot::empty()),
            timeout_secs: 5,
        };
        let rt = host.runtime.as_ref().unwrap();
        let probe = ManifestProbeCtx {
            transport: &transport,
            current_version: "2.4.0",
            public_key_pem: "invalid-pem",
            cancel: &rx,
        };
        let ev_older = rt.block_on(enrich_with_verified_candidate(
            &probe,
            sample_check_completed_event("2.4.0", false),
        ));
        assert!(matches!(
            &ev_older,
            UpdaterEvent::CheckCompleted { releases, etag: Some(_), .. }
                if releases.len() == 1 && !releases[0].is_newer_version
        ));
    }

    fn sample_check_completed_event(version: &str, newer: bool) -> UpdaterEvent {
        let mut rel = sample_cached_release(version);
        rel.is_newer_version = newer;
        UpdaterEvent::CheckCompleted {
            job_id: 1,
            not_modified: false,
            has_more: false,
            etag: Some("\"e1\"".to_owned()),
            retry_after_seconds: 0,
            releases: vec![rel],
            cancelled: false,
            error_code: None,
            error: None,
        }
    }

    unsafe extern "system" fn test_404_hook_fetch(
        _ctx: *mut c_void,
        _req: *const u8,
        _len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        let body = br#"{"statusCode":404}"#;
        let boxed = body.to_vec().into_boxed_slice();
        let len = u32::try_from(boxed.len()).unwrap_or(0);
        let raw = Box::into_raw(boxed).cast::<u8>();
        // SAFETY: `out` is non-null caller output slot in `invoke_hook`.
        unsafe {
            ptr::write(
                out,
                VnOwnedBytes {
                    ptr: raw,
                    len,
                    _reserved: 0,
                },
            );
        }
        0
    }

    unsafe extern "system" fn test_hook_free(_ctx: *mut c_void, ptr: *mut u8, len: u32) -> i32 {
        if !ptr.is_null() {
            // SAFETY: Matches `Box<[u8]>` allocated in test hook fetch callbacks.
            unsafe {
                drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
                    ptr,
                    len as usize,
                )));
            }
        }
        0
    }

    fn alloc_hook_json(out: *mut VnOwnedBytes, body: &serde_json::Value) -> i32 {
        let boxed = body.to_string().into_bytes().into_boxed_slice();
        let len = u32::try_from(boxed.len()).unwrap_or(0);
        let raw = Box::into_raw(boxed).cast::<u8>();
        // SAFETY: `out` is a non-null caller output slot in `invoke_hook`.
        unsafe {
            ptr::write(
                out,
                VnOwnedBytes {
                    ptr: raw,
                    len,
                    _reserved: 0,
                },
            );
        }
        0
    }

    fn drain_until_event(host: &UpdaterHost) -> Option<UpdaterEvent> {
        for _ in 0..200 {
            let mut batch = host.drain_events(8);
            if let Some(ev) = batch
                .drain(..)
                .find(|e| !matches!(e, UpdaterEvent::DownloadProgress { .. }))
            {
                return Some(ev);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    fn probe_test_headers() -> Vec<[String; 2]> {
        vec![
            [
                "Accept".to_owned(),
                "application/vnd.github+json".to_owned(),
            ],
            ["If-None-Match".to_owned(), "\"e1\"".to_owned()],
            ["Authorization".to_owned(), "Bearer secret".to_owned()],
            ["Cookie".to_owned(), "sid=abc".to_owned()],
            ["Host".to_owned(), "api.github.com".to_owned()],
        ]
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn https_probe_strips_credentials_on_redirects() {
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_redirect_probe_fetch,
            test_hook_free,
            ptr::null_mut(),
        )));
        let resp = host
            .send_https_probe(HttpsProbeRequest {
                url: "https://api.github.com/releases".to_owned(),
                require_release_origin: false,
                headers: probe_test_headers(),
            })
            .unwrap();
        assert_eq!(resp.status_code, 200);
        assert_eq!(
            resp.final_url,
            "https://release-assets.githubusercontent.com/asset"
        );
        assert_eq!(resp.sent_headers_log.len(), 3);
        assert!(
            resp.sent_headers_log[0]
                .iter()
                .any(|[k, _]| k == "Authorization")
        );
        for hop in &resp.sent_headers_log[1..] {
            assert!(
                !hop.iter()
                    .any(|[k, _]| k == "Authorization" || k == "Cookie" || k == "Host")
            );
            assert!(
                hop.iter().any(|[k, _]| k == "Accept")
                    && hop.iter().any(|[k, _]| k == "If-None-Match")
            );
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn https_probe_rejects_untrusted_origin() {
        let host = UpdaterHost::new(0).unwrap();
        let err = host.send_https_probe(HttpsProbeRequest {
            url: "https://evil.example/setup.exe".to_owned(),
            require_release_origin: true,
            headers: Vec::new(),
        });
        assert!(matches!(err, Err(VnCoreError::Unauthorized(_))));
        let http_err = host.send_https_probe(HttpsProbeRequest {
            url: "http://api.github.com/releases".to_owned(),
            require_release_origin: false,
            headers: Vec::new(),
        });
        assert!(matches!(http_err, Err(VnCoreError::Unauthorized(_))));
    }

    unsafe extern "system" fn test_redirect_probe_fetch(
        _ctx: *mut c_void,
        req_ptr: *const u8,
        req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `req_ptr` points to `req_len` readable JSON bytes.
        let req_slice = unsafe { std::slice::from_raw_parts(req_ptr, req_len as usize) };
        let req: serde_json::Value = serde_json::from_slice(req_slice).unwrap_or_default();
        let url = req["url"].as_str().unwrap_or("");
        let body = if url.ends_with("/releases") {
            serde_json::json!({ "statusCode": 302, "location": "/moved" })
        } else if url.ends_with("/moved") {
            serde_json::json!({ "statusCode": 302, "location": "https://release-assets.githubusercontent.com/asset" })
        } else {
            serde_json::json!({ "statusCode": 200, "bodyBase64": encode_base64(b"ok") })
        };
        alloc_hook_json(out, &body)
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn changelog_page_1_caches_and_falls_back_to_atom_on_429() {
        let mut calls = std::sync::atomic::AtomicUsize::new(0);
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_changelog_fallback_fetch,
            test_hook_free,
            (&raw mut calls).cast::<c_void>(),
        )));
        let _j1 = host.start_changelog_page_async(
            1,
            "https://api.github.com/repos/w0otdev/V-Notch/releases?per_page=12&page=1".to_owned(),
        );
        let ev1 = drain_until_event(&host).unwrap();
        assert!(matches!(
            &ev1,
            UpdaterEvent::CheckCompleted { has_more: false, releases, error_code: None, .. }
                if releases.len() == 1 && !releases[0].is_newer_version
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        let _j2 = host.start_changelog_page_async(
            1,
            "https://api.github.com/repos/w0otdev/V-Notch/releases?per_page=12&page=1".to_owned(),
        );
        let ev2 = drain_until_event(&host).unwrap();
        assert!(
            matches!(ev2, UpdaterEvent::CheckCompleted { releases, .. } if releases.len() == 1)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    unsafe extern "system" fn test_changelog_fallback_fetch(
        ctx: *mut c_void,
        req_ptr: *const u8,
        req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `ctx` points to test `AtomicUsize` valid for test duration.
        let calls = unsafe { &*ctx.cast::<std::sync::atomic::AtomicUsize>() };
        calls.fetch_add(1, Ordering::Relaxed);
        // SAFETY: `req_ptr` points to `req_len` readable JSON bytes.
        let req_slice = unsafe { std::slice::from_raw_parts(req_ptr, req_len as usize) };
        let req: serde_json::Value = serde_json::from_slice(req_slice).unwrap_or_default();
        let url = req["url"].as_str().unwrap_or("");
        let body = if url.contains("api.github.com") {
            serde_json::json!({ "statusCode": 429, "retryAfterSeconds": 60 })
        } else {
            let atom = br#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>tag:github.com,2008:Repository/1/v99.2.0</id><updated>2026-10-31T00:00:00Z</updated><content>Atom notes</content></entry></feed>"#;
            serde_json::json!({ "statusCode": 200, "bodyBase64": encode_base64(atom) })
        };
        alloc_hook_json(out, &body)
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn raw_download_rejects_untrusted_and_oversize() {
        let dir = std::env::temp_dir().join(format!("vnotch-raw-err-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let dst = dir.join("setup.exe");
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_raw_dl_fetch,
            test_hook_free,
            ptr::null_mut(),
        )));
        let _j1 = host.start_download_raw_async(DownloadRawRequest {
            download_url: "https://evil.test/setup.exe".to_owned(),
            destination_path: dst.display().to_string(),
        });
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::DownloadFinished {
                error_code: Some("UNTRUSTED_URL"),
                ..
            })
        ));
        let _j2 = host.start_download_raw_async(DownloadRawRequest {
            download_url: "https://github.com/w0otdev/V-Notch/releases/download/v2.0.0/over.exe"
                .to_owned(),
            destination_path: dst.display().to_string(),
        });
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::DownloadFinished {
                error_code: Some("SIZE_LIMIT_EXCEEDED"),
                ..
            })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn raw_download_succeeds_without_holding_lock() {
        let dir = std::env::temp_dir().join(format!("vnotch-raw-ok-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let dst = dir.join("setup.exe");
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_raw_dl_fetch,
            test_hook_free,
            ptr::null_mut(),
        )));
        let _j = host.start_download_raw_async(DownloadRawRequest {
            download_url:
                "https://github.com/w0otdev/V-Notch/releases/download/v2.0.0/V-Notch-Setup.exe"
                    .to_owned(),
            destination_path: dst.display().to_string(),
        });
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::DownloadFinished {
                verified: false,
                ..
            })
        ));
        assert!(std::fs::remove_file(&dst).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "system" fn test_raw_dl_fetch(
        _ctx: *mut c_void,
        req_ptr: *const u8,
        req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `req_ptr` points to `req_len` readable JSON bytes.
        let req_slice = unsafe { std::slice::from_raw_parts(req_ptr, req_len as usize) };
        let req: serde_json::Value = serde_json::from_slice(req_slice).unwrap_or_default();
        let url = req["url"].as_str().unwrap_or("");
        let body = if url.ends_with("/over.exe") {
            serde_json::json!({ "statusCode": 200, "contentLength": (MAXIMUM_INSTALLER_BYTES + 1) })
        } else {
            serde_json::json!({ "statusCode": 200, "bodyBase64": encode_base64(b"MZ-ok") })
        };
        alloc_hook_json(out, &body)
    }

    fn sample_sig_verify_req(dst: &Path) -> DownloadVerifyRequest {
        DownloadVerifyRequest {
            download_url:
                "https://github.com/w0otdev/V-Notch/releases/download/v2.0.0/V-Notch-Setup.exe"
                    .to_owned(),
            manifest_url: "https://github.com/w0otdev/V-Notch/releases/download/v2.0.0/m.json"
                .to_owned(),
            manifest_signature_url:
                "https://github.com/w0otdev/V-Notch/releases/download/v2.0.0/m.sig".to_owned(),
            public_key_pem: "k".to_owned(),
            expected_version: "2.0.0".to_owned(),
            expected_installer: SETUP_NAME.to_owned(),
            current_version: "1.0.0".to_owned(),
            destination_path: dst.display().to_string(),
            security_policy: UpdateSecurityPolicy::default(),
            expected_sha256: Some(
                vnotch_core::updater::compute_sha256_hex(&mut std::io::Cursor::new(b"MZ-ok"))
                    .unwrap(),
            ),
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn signature_hook_runs_while_locked_and_reject_deletes_file() {
        let dir = std::env::temp_dir().join(format!("vnotch-sig-hook-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let dst = dir.join("setup.exe");
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_raw_dl_fetch,
            test_hook_free,
            ptr::null_mut(),
        )));
        let mut deny = std::sync::atomic::AtomicBool::new(false);
        host.set_signature_hook(Some(SignatureTestHook::new(
            test_sig_verify_hook,
            (&raw mut deny).cast::<c_void>(),
        )));
        let req = sample_sig_verify_req(&dst);
        let j1 = host.start_download_and_verify_async(req.clone());
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::DownloadFinished { verified: true, .. })
        ));
        assert!(host.release_installer(j1));
        deny.store(true, Ordering::Relaxed);
        let _j2 = host.start_download_and_verify_async(req);
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::DownloadFinished {
                error_code: Some("AUTH_FAILED"),
                ..
            })
        ));
        assert!(!dst.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "system" fn test_sig_verify_hook(
        ctx: *mut c_void,
        path_ptr: *const u8,
        path_len: u32,
    ) -> i32 {
        // SAFETY: `ctx` points to test `AtomicBool` and `path_ptr` is `path_len` UTF-8 bytes.
        let deny = unsafe { &*ctx.cast::<std::sync::atomic::AtomicBool>() };
        // SAFETY: `path_ptr` is valid UTF-8 for `path_len` bytes.
        let path = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(path_ptr, path_len as usize))
                .unwrap_or("")
        };
        assert!(
            OpenOptions::new().write(true).open(path).is_err(),
            "lock must be held during signature check"
        );
        i32::from(!deny.load(Ordering::Relaxed))
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn oversized_manifest_is_rejected_before_installer_fetch() {
        let dir = std::env::temp_dir().join(format!("vnotch-over-man-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut installer_fetched = std::sync::atomic::AtomicBool::new(false);
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_oversized_manifest_fetch,
            test_hook_free,
            (&raw mut installer_fetched).cast::<c_void>(),
        )));
        let mut req = sample_sig_verify_req(&dir.join("setup.exe"));
        req.expected_sha256 = None;
        let _j = host.start_download_and_verify_async(req);
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::DownloadFinished {
                error_code: Some("SIZE_LIMIT_EXCEEDED"),
                ..
            })
        ));
        assert!(!installer_fetched.load(Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "system" fn test_oversized_manifest_fetch(
        ctx: *mut c_void,
        req_ptr: *const u8,
        req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `ctx` points to test `AtomicBool`, `req_ptr` to `req_len` JSON bytes.
        let (flag, s) = unsafe {
            (
                &*ctx.cast::<std::sync::atomic::AtomicBool>(),
                std::slice::from_raw_parts(req_ptr, req_len as usize),
            )
        };
        let url = serde_json::from_slice::<serde_json::Value>(s).unwrap_or_default()["url"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        if Path::new(&url)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            flag.store(true, Ordering::Relaxed);
        }
        let body = if Path::new(&url)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        {
            serde_json::json!({ "statusCode": 200, "bodyBase64": encode_base64(&vec![b'x'; MAXIMUM_MANIFEST_BYTES + 1]) })
        } else {
            serde_json::json!({ "statusCode": 404 })
        };
        alloc_hook_json(out, &body)
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn verified_installer_allows_external_read_while_blocking_write() {
        let dir = std::env::temp_dir().join(format!("vnotch-ro-lock-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let dst = dir.join("setup.exe");
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_raw_dl_fetch,
            test_hook_free,
            ptr::null_mut(),
        )));
        let mut deny = std::sync::atomic::AtomicBool::new(false);
        host.set_signature_hook(Some(SignatureTestHook::new(
            test_sig_verify_hook,
            (&raw mut deny).cast::<c_void>(),
        )));
        let job = host.start_download_and_verify_async(sample_sig_verify_req(&dst));
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::DownloadFinished { verified: true, .. })
        ));
        let mut ro = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&dst)
            .unwrap();
        let mut buf = Vec::new();
        assert!(std::io::Read::read_to_end(&mut ro, &mut buf).is_ok());
        assert_eq!(buf, b"MZ-ok");
        drop(ro);
        assert!(OpenOptions::new().write(true).open(&dst).is_err());
        assert!(host.release_installer(job));
        assert!(std::fs::remove_file(&dst).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn force_refresh_sends_cached_etag_if_none_match() {
        let mut calls = std::sync::atomic::AtomicUsize::new(0);
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_force_refresh_etag_fetch,
            test_hook_free,
            (&raw mut calls).cast::<c_void>(),
        )));
        let req1 = UpdateCheckRequest {
            current_version: "1.0.0".to_owned(),
            include_prereleases: true,
            cached_etag: None,
            feed_url: None,
            force_refresh: false,
            use_feed_cache: true,
        };
        let _j1 = host.start_check_async(req1.clone());
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::CheckCompleted {
                error_code: None,
                ..
            })
        ));
        let mut req2 = req1;
        req2.force_refresh = true;
        let _j2 = host.start_check_async(req2);
        let ev2 = drain_until_event(&host).unwrap();
        assert!(
            matches!(&ev2, UpdaterEvent::CheckCompleted { releases, .. } if releases[0].version == "99.1.0-beta.298")
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    unsafe extern "system" fn test_force_refresh_etag_fetch(
        ctx: *mut c_void,
        req_ptr: *const u8,
        req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `ctx` points to test `AtomicUsize`, `req_ptr` to `req_len` JSON bytes.
        let (calls, s) = unsafe {
            (
                &*ctx.cast::<std::sync::atomic::AtomicUsize>(),
                std::slice::from_raw_parts(req_ptr, req_len as usize),
            )
        };
        let n = calls.fetch_add(1, Ordering::Relaxed) + 1;
        let req: serde_json::Value = serde_json::from_slice(s).unwrap_or_default();
        let ver = if n > 1 && req["ifNoneMatch"].as_str() == Some("\"beta-288\"") {
            "v99.1.0-beta.298"
        } else {
            "v99.1.0-beta.288"
        };
        let atom = format!(
            r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>tag:github.com,2008:Repo/1/{ver}</id><updated>2026-10-31T00:00:00Z</updated><content>n</content></entry></feed>"#
        );
        let body = serde_json::json!({ "statusCode": 200, "etag": "\"beta-288\"", "bodyBase64": encode_base64(atom.as_bytes()) });
        alloc_hook_json(out, &body)
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn failed_fresh_check_with_403_retry_after_clears_stale_release() {
        let mut fail = std::sync::atomic::AtomicBool::new(false);
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_403_clear_cache_fetch,
            test_hook_free,
            (&raw mut fail).cast::<c_void>(),
        )));
        let req = UpdateCheckRequest {
            current_version: "1.0.0".to_owned(),
            include_prereleases: false,
            cached_etag: None,
            feed_url: None,
            force_refresh: true,
            use_feed_cache: true,
        };
        let _j1 = host.start_check_async(req.clone());
        let ev1 = drain_until_event(&host).unwrap();
        assert!(
            matches!(&ev1, UpdaterEvent::CheckCompleted { releases, .. } if releases.len() == 1)
        );
        assert!(host.get_latest_cached_snapshot().release.is_some());
        fail.store(true, Ordering::Relaxed);
        let _j2 = host.start_check_async(req);
        assert!(matches!(
            drain_until_event(&host),
            Some(UpdaterEvent::CheckCompleted {
                error_code: Some("RATE_LIMITED"),
                ..
            })
        ));
        assert!(host.get_latest_cached_snapshot().release.is_none());
    }

    unsafe extern "system" fn test_403_clear_cache_fetch(
        ctx: *mut c_void,
        req_ptr: *const u8,
        req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `ctx` points to test `AtomicBool`, `req_ptr` to `req_len` JSON bytes.
        let (fail, s) = unsafe {
            (
                &*ctx.cast::<std::sync::atomic::AtomicBool>(),
                std::slice::from_raw_parts(req_ptr, req_len as usize),
            )
        };
        let url = serde_json::from_slice::<serde_json::Value>(s).unwrap_or_default()["url"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let body = if !fail.load(Ordering::Relaxed) {
            let atom = br#"<feed xmlns="http://www.w3.org/2005/Atom"><entry><id>tag:github.com,2008:Repo/1/v1.0.0</id><updated>2026-10-31T00:00:00Z</updated><content>n</content></entry></feed>"#;
            serde_json::json!({ "statusCode": 200, "bodyBase64": encode_base64(atom) })
        } else if url.contains("api.github.com") {
            serde_json::json!({ "statusCode": 403, "retryAfterSeconds": 3600 })
        } else {
            serde_json::json!({ "statusCode": 503 })
        };
        alloc_hook_json(out, &body)
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn all_releases_deduplicates_across_pages_and_orders_semver() {
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_multipage_dedup_fetch,
            test_hook_free,
            ptr::null_mut(),
        )));
        let _j = host.start_all_releases_async(true);
        let ev = drain_until_event(&host).unwrap();
        assert!(matches!(
            &ev,
            UpdaterEvent::CheckCompleted { releases, has_more: false, error_code: None, .. }
                if releases.iter().map(|r| r.release_tag.as_str()).collect::<Vec<_>>() == vec!["v2.4", "nightly"]
        ));
    }

    unsafe extern "system" fn test_multipage_dedup_fetch(
        _ctx: *mut c_void,
        req_ptr: *const u8,
        req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `req_ptr` points to `req_len` JSON bytes.
        let s = unsafe { std::slice::from_raw_parts(req_ptr, req_len as usize) };
        let url = serde_json::from_slice::<serde_json::Value>(s).unwrap_or_default()["url"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let p1 = r#"[{"tag_name":"v2.4","body":"Latest","draft":false,"published_at":"2026-11-16T00:00:00Z"}]"#;
        let p2 = r#"[{"tag_name":"v2.4","body":"Dup","draft":false,"published_at":"2026-11-16T00:00:00Z"},{"tag_name":"nightly","body":"Nightly","prerelease":true,"draft":false,"published_at":"2026-10-01T00:00:00Z"}]"#;
        let body = if url.ends_with("page=1") {
            serde_json::json!({ "statusCode": 200, "hasMore": true, "bodyBase64": encode_base64(p1.as_bytes()) })
        } else {
            serde_json::json!({ "statusCode": 200, "hasMore": false, "bodyBase64": encode_base64(p2.as_bytes()) })
        };
        alloc_hook_json(out, &body)
    }

    struct SlowHookCtx {
        entered: std::sync::atomic::AtomicBool,
        exited: std::sync::atomic::AtomicBool,
    }

    unsafe extern "system" fn test_slow_hook_fetch(
        ctx: *mut c_void,
        _req: *const u8,
        _len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        // SAFETY: `ctx` points to `SlowHookCtx` kept alive until `set_http_hook(None)` / `drop(host)` drains.
        let st = unsafe { &*ctx.cast::<SlowHookCtx>() };
        st.entered.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(120));
        st.exited.store(true, Ordering::Release);
        alloc_hook_json(out, &serde_json::json!({ "statusCode": 404 }))
    }

    fn sample_uncached_check_req() -> UpdateCheckRequest {
        UpdateCheckRequest {
            current_version: "1.0.0".to_owned(),
            include_prereleases: false,
            cached_etag: None,
            feed_url: None,
            force_refresh: true,
            use_feed_cache: false,
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn hook_swap_waits_for_in_flight_callback() {
        let mut ctx = Box::new(SlowHookCtx {
            entered: std::sync::atomic::AtomicBool::new(false),
            exited: std::sync::atomic::AtomicBool::new(false),
        });
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_slow_hook_fetch,
            test_hook_free,
            (&raw mut *ctx).cast::<c_void>(),
        )));
        let _j = host.start_check_async(sample_uncached_check_req());
        while !ctx.entered.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(2));
        }
        host.set_http_hook(None);
        assert!(ctx.exited.load(Ordering::Acquire));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn host_drop_waits_for_in_flight_callback() {
        let mut ctx = Box::new(SlowHookCtx {
            entered: std::sync::atomic::AtomicBool::new(false),
            exited: std::sync::atomic::AtomicBool::new(false),
        });
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_slow_hook_fetch,
            test_hook_free,
            (&raw mut *ctx).cast::<c_void>(),
        )));
        let _j = host.start_check_async(sample_uncached_check_req());
        while !ctx.entered.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(host);
        assert!(ctx.exited.load(Ordering::Acquire));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn check_async_handles_304_not_modified_without_redirect_error() {
        let host = UpdaterHost::new(0).unwrap();
        host.set_http_hook(Some(HttpTestHook::new(
            test_304_not_modified_fetch,
            test_hook_free,
            ptr::null_mut(),
        )));
        let req = UpdateCheckRequest {
            current_version: "1.0.0".to_owned(),
            include_prereleases: false,
            cached_etag: Some("\"etag-v1\"".to_owned()),
            feed_url: None,
            force_refresh: false,
            use_feed_cache: true,
        };
        let _j = host.start_check_async(req);
        let ev = drain_until_event(&host).unwrap();
        assert!(matches!(
            ev,
            UpdaterEvent::CheckCompleted {
                not_modified: true,
                error_code: None,
                etag: Some(ref tag),
                ..
            } if tag == "\"etag-v1\""
        ));
    }

    unsafe extern "system" fn test_304_not_modified_fetch(
        _ctx: *mut c_void,
        _req_ptr: *const u8,
        _req_len: u32,
        out: *mut VnOwnedBytes,
    ) -> i32 {
        let body = serde_json::json!({ "statusCode": 304, "etag": "\"etag-v1\"" });
        alloc_hook_json(out, &body)
    }
}
