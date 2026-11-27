//! Tokio + `reqwest 0.13` updater HTTP runtime, cancelable chunked download, and TOCTOU installer lock.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use reqwest::Client;
use reqwest::header::{ETAG, IF_NONE_MATCH, LOCATION, RETRY_AFTER};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;
use tokio::time::{Instant, sleep_until};
use vnotch_core::VnCoreError;
use vnotch_core::seam::FileReplacer;
use vnotch_core::updater::{
    ChangelogMergeRequest, ChangelogMergeState, ChangelogSnapshot, MAXIMUM_INSTALLER_BYTES,
    ManifestVerifyContext, ManifestVerifyInput, ReleaseInfo, UPDATE_CACHE_SCHEMA_VERSION,
    UpdateCheckCache, UpdateSecurityPolicy, clamp_retry_after_seconds, compare_versions,
    encode_upper_hex, hashes_match_constant_time, is_official_release_url,
    is_trusted_release_redirect, parse_atom_releases, parse_github_releases_json,
    verify_signed_manifest,
};

use super::win32::{Win32AuthenticodeVerifier, Win32FileReplacer};
use crate::events::{EventQueue, WM_VNOTCH_WAKE};

const GITHUB_ATOM_URL: &str = "https://github.com/w0otdev/V-Notch/releases.atom";
const USER_AGENT: &str = "V-Notch-Updater";
const MAX_REDIRECT_HOPS: usize = 5;
const FILE_SHARE_READ: u32 = 1;
const FEED_CACHE_TTL_SECS: i64 = 600;
const CHECK_TIMEOUT_SECS: u64 = 30;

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

/// Stateful host for `UpdaterHandle`, encapsulating `tokio` runtime, `reqwest 0.13`, and [`ChangelogMergeState`].
pub struct UpdaterHost {
    runtime: Option<Runtime>,
    probe_client: Client,
    download_client: Client,
    current_version: String,
    default_feed_url: Option<String>,
    feed_cache: Arc<Mutex<FeedCacheState>>,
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
            current_version: cfg.current_version,
            default_feed_url: cfg.feed_url,
            feed_cache: Arc::new(Mutex::new(cache_state)),
            changelog: Mutex::new(ChangelogMergeState::new()),
            events: Arc::new(EventQueue::new(128, cfg.target_hwnd, WM_VNOTCH_WAKE)),
            next_job_id: AtomicU64::new(1),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            held_installers: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Returns the configured current application version string.
    #[must_use]
    pub fn current_version(&self) -> &str {
        &self.current_version
    }

    /// Merges one page of releases into [`ChangelogMergeState`] and returns the snapshot.
    #[must_use]
    pub fn merge_changelog(&self, req: &ChangelogMergeRequest) -> ChangelogSnapshot {
        self.changelog.lock().merge_page(req)
    }

    /// Resets cached changelog pages.
    pub fn reset_changelog(&self) {
        self.changelog.lock().reset();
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
            let _ = self.events.push(cached_ev);
            return job_id;
        }
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let ctx = CheckSpawnCtx {
            job_id,
            client: self.probe_client.clone(),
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

    /// Starts an asynchronous download + ECDSA P-256 + SHA-256 + Authenticode job, returning `job_id`.
    #[must_use]
    pub fn start_download_and_verify_async(&self, req: DownloadVerifyRequest) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let probe = self.probe_client.clone();
        let dl = self.download_client.clone();
        let events = Arc::clone(&self.events);
        let cancels = Arc::clone(&self.cancels);
        let held = Arc::clone(&self.held_installers);
        if let Some(rt) = self.runtime.as_ref() {
            rt.spawn(async move {
                let ctx = DownloadTaskCtx {
                    job_id,
                    probe: &probe,
                    dl: &dl,
                    events: &events,
                    held: &held,
                    cancel_rx: rx,
                };
                let ev = run_download_task(ctx, req).await;
                let _ = events.push(ev);
                cancels.lock().remove(&job_id);
            });
        }
        job_id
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
    probe: &'a Client,
    dl: &'a Client,
    events: &'a EventQueue<UpdaterEvent>,
    held: &'a Mutex<HashMap<u64, HeldInstaller>>,
    cancel_rx: watch::Receiver<bool>,
}

struct CheckSpawnCtx {
    job_id: u64,
    client: Client,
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
    let ev = run_check_task(ctx.job_id, &ctx.client, &req, cancel).await;
    if req.use_feed_cache {
        record_feed_cache_outcome(&ctx.feed_cache, &req, &ev);
    }
    let final_ev = enrich_not_modified_event(&ctx.feed_cache, &req, ev);
    let _ = ctx.events.push(final_ev);
    ctx.cancels.lock().remove(&ctx.job_id);
}

async fn run_check_task(
    job_id: u64,
    client: &Client,
    req: &UpdateCheckRequest,
    cancel: watch::Receiver<bool>,
) -> UpdaterEvent {
    let url = req.feed_url.as_deref().unwrap_or(GITHUB_ATOM_URL);
    if !is_official_or_api_feed_url(url) {
        return check_err(job_id, "UNTRUSTED_URL", "untrusted release feed URL");
    }
    let mut builder = client.get(url);
    if !req.force_refresh
        && let Some(etag) = req.cached_etag.as_deref().filter(|s| !s.is_empty())
    {
        builder = builder.header(IF_NONE_MATCH, etag);
    }
    let deadline = Instant::now() + Duration::from_secs(CHECK_TIMEOUT_SECS);
    let resp = tokio::select! {
        r = builder.send() => match r {
            Ok(resp) => resp,
            Err(e) => return check_err(job_id, "HTTP_ERROR", &format!("feed HTTP error: {e}")),
        },
        () = wait_cancelled(cancel.clone()) => return check_cancelled(job_id),
        () = sleep_until(deadline) => return check_err(job_id, "TIMEOUT", "feed request timed out"),
    };
    let is_json = url.starts_with("https://api.github.com/")
        || Path::new(url)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    handle_check_response(job_id, resp, (is_json, req), (cancel, deadline)).await
}

async fn handle_check_response(
    job_id: u64,
    resp: reqwest::Response,
    meta: (bool, &UpdateCheckRequest),
    ctrl: (watch::Receiver<bool>, Instant),
) -> UpdaterEvent {
    let (is_json, req) = meta;
    let status = resp.status();
    if status.as_u16() == 304 {
        return UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: true,
            etag: None,
            retry_after_seconds: 0,
            releases: Vec::new(),
            cancelled: false,
            error_code: None,
            error: None,
        };
    }
    if status.as_u16() == 429 || status.as_u16() == 403 {
        return UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: false,
            etag: None,
            retry_after_seconds: parse_retry_after(&resp),
            releases: Vec::new(),
            cancelled: false,
            error_code: Some("RATE_LIMITED"),
            error: Some(format!("HTTP {status}")),
        };
    }
    parse_check_body(job_id, resp, (is_json, req), ctrl).await
}

async fn parse_check_body(
    job_id: u64,
    resp: reqwest::Response,
    meta: (bool, &UpdateCheckRequest),
    ctrl: (watch::Receiver<bool>, Instant),
) -> UpdaterEvent {
    let (is_json, req) = meta;
    let (cancel, deadline) = ctrl;
    let status = resp.status();
    let etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    if !status.is_success() {
        return check_err(job_id, "HTTP_STATUS", &format!("HTTP {status}"));
    }
    let bytes = tokio::select! {
        b = resp.bytes() => match b {
            Ok(bytes) => bytes,
            Err(_) => return check_err(job_id, "READ_ERROR", "failed reading response body"),
        },
        () = wait_cancelled(cancel) => return check_cancelled(job_id),
        () = sleep_until(deadline) => return check_err(job_id, "TIMEOUT", "feed body timed out"),
    };
    parse_check_payload(job_id, &bytes, (is_json, req), etag)
}

fn parse_check_payload(
    job_id: u64,
    bytes: &[u8],
    meta: (bool, &UpdateCheckRequest),
    etag: Option<String>,
) -> UpdaterEvent {
    let (is_json, req) = meta;
    let parsed = if is_json {
        parse_github_releases_json(bytes)
    } else {
        parse_atom_releases(bytes)
    };
    match parsed {
        Ok(mut releases) => {
            tag_and_filter_releases(&mut releases, &req.current_version, req.include_prereleases);
            UpdaterEvent::CheckCompleted {
                job_id,
                not_modified: false,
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

fn tag_and_filter_releases(
    releases: &mut Vec<ReleaseInfo>,
    current_version: &str,
    include_prereleases: bool,
) {
    if !include_prereleases {
        releases.retain(|r| !r.is_prerelease);
    }
    if !current_version.is_empty() {
        for r in releases.iter_mut() {
            r.is_newer_version = compare_versions(&r.version, current_version) > 0;
        }
    }
}

fn parse_retry_after(resp: &reqwest::Response) -> i64 {
    let raw = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(60);
    clamp_retry_after_seconds(raw)
}

fn check_cancelled(job_id: u64) -> UpdaterEvent {
    UpdaterEvent::CheckCompleted {
        job_id,
        not_modified: false,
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
    Message(String),
}

async fn run_download_task(ctx: DownloadTaskCtx<'_>, req: DownloadVerifyRequest) -> UpdaterEvent {
    if !is_official_release_url(&req.download_url)
        || !is_official_release_url(&req.manifest_url)
        || !is_official_release_url(&req.manifest_signature_url)
    {
        return dl_err(ctx.job_id, "UNTRUSTED_URL", "untrusted release asset URL");
    }
    let manifest = match fetch_and_verify_manifest(&ctx, &req).await {
        Ok(m) => m,
        Err(SmallFetchError::Cancelled) => return dl_cancelled(ctx.job_id),
        Err(SmallFetchError::Message(e)) => return dl_err(ctx.job_id, "MANIFEST_FAILED", &e),
    };
    stream_and_verify_installer(ctx, &req, &manifest.sha256, manifest.size).await
}

async fn fetch_and_verify_manifest(
    ctx: &DownloadTaskCtx<'_>,
    req: &DownloadVerifyRequest,
) -> Result<vnotch_core::updater::SignedUpdateManifest, SmallFetchError> {
    let manifest_bytes =
        fetch_trusted_small_bytes(ctx.probe, &req.manifest_url, &ctx.cancel_rx).await?;
    let sig_bytes =
        fetch_trusted_small_bytes(ctx.probe, &req.manifest_signature_url, &ctx.cancel_rx).await?;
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
    let mut resp =
        match send_with_trusted_redirects(ctx.dl, &req.download_url, &ctx.cancel_rx).await {
            Ok(r) => r,
            Err(SmallFetchError::Cancelled) => return dl_cancelled(ctx.job_id),
            Err(SmallFetchError::Message(e)) => return dl_err(ctx.job_id, "HTTP_ERROR", &e),
        };
    let total_bytes = resp.content_length();
    let dst = Path::new(&req.destination_path);
    let mut file = match open_locked_installer(dst) {
        Ok(f) => f,
        Err(e) => return dl_err(ctx.job_id, "FILE_OPEN_FAILED", &e),
    };
    match stream_chunks_and_hash(&ctx, &mut resp, &mut file, total_bytes).await {
        Ok((written, digest_hex)) => finalize_verified_file(FinalizeVerifiedArgs {
            ctx: &ctx,
            req,
            file,
            dst,
            written,
            expected_size,
            actual_sha: &digest_hex,
            expected_sha: expected_sha256,
        }),
        Err(err) => {
            drop(file);
            let _ = std::fs::remove_file(dst);
            match err {
                SmallFetchError::Cancelled => dl_cancelled(ctx.job_id),
                SmallFetchError::Message(e) => dl_err(ctx.job_id, "DOWNLOAD_FAILED", &e),
            }
        }
    }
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
    total_bytes: Option<u64>,
) -> Result<(u64, String), SmallFetchError> {
    let max_bytes = u64::try_from(MAXIMUM_INSTALLER_BYTES).unwrap_or(512 * 1024 * 1024);
    let mut hasher = Sha256::new();
    let mut written = 0u64;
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
            return Err(SmallFetchError::Message(
                "installer exceeds maximum permitted size".to_owned(),
            ));
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(|e| SmallFetchError::Message(format!("installer write failed: {e}")))?;
        let _ = ctx.events.push(UpdaterEvent::DownloadProgress {
            job_id: ctx.job_id,
            downloaded_bytes: written,
            total_bytes,
        });
        if *rx.borrow_and_update() {
            return Err(SmallFetchError::Cancelled);
        }
    }
    file.sync_all()
        .map_err(|e| SmallFetchError::Message(format!("sync failed: {e}")))?;
    Ok((written, encode_upper_hex(&hasher.finalize())))
}

fn finalize_verified_file(args: FinalizeVerifiedArgs<'_>) -> UpdaterEvent {
    let size_ok = i64::try_from(args.written).ok() == Some(args.expected_size);
    if !size_ok || !hashes_match_constant_time(args.actual_sha, args.expected_sha) {
        drop(args.file);
        let _ = std::fs::remove_file(args.dst);
        return dl_err(
            args.ctx.job_id,
            "HASH_MISMATCH",
            "downloaded installer SHA-256 or size mismatch",
        );
    }
    if let Err(e) = args
        .req
        .security_policy
        .verify_installer_signature(&args.req.destination_path, &Win32AuthenticodeVerifier)
    {
        drop(args.file);
        let _ = std::fs::remove_file(args.dst);
        return dl_err(args.ctx.job_id, "AUTH_FAILED", &e);
    }
    args.ctx.held.lock().insert(
        args.ctx.job_id,
        HeldInstaller {
            file: args.file,
            released: false,
        },
    );
    UpdaterEvent::DownloadFinished {
        job_id: args.ctx.job_id,
        verified: true,
        path: Some(args.req.destination_path.clone()),
        cancelled: false,
        error_code: None,
        error: None,
    }
}

async fn fetch_trusted_small_bytes(
    client: &Client,
    url: &str,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<u8>, SmallFetchError> {
    let resp = send_with_trusted_redirects(client, url, cancel).await?;
    let bytes = tokio::select! {
        b = resp.bytes() => b.map_err(|e| SmallFetchError::Message(format!("read small asset failed: {e}")))?,
        () = wait_cancelled(cancel.clone()) => return Err(SmallFetchError::Cancelled),
    };
    Ok(bytes.to_vec())
}

async fn send_with_trusted_redirects(
    client: &Client,
    initial_url: &str,
    cancel: &watch::Receiver<bool>,
) -> Result<reqwest::Response, SmallFetchError> {
    let mut url = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECT_HOPS {
        let resp = tokio::select! {
            r = client.get(&url).send() => r.map_err(|e| SmallFetchError::Message(format!("HTTP request failed: {e}")))?,
            () = wait_cancelled(cancel.clone()) => return Err(SmallFetchError::Cancelled),
        };
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    SmallFetchError::Message("redirect missing Location header".to_owned())
                })?;
            if !is_trusted_release_redirect(loc) {
                return Err(SmallFetchError::Message(format!(
                    "untrusted release redirect target: {loc}"
                )));
            }
            loc.clone_into(&mut url);
            continue;
        }
        if !resp.status().is_success() {
            return Err(SmallFetchError::Message(format!(
                "HTTP error {}",
                resp.status()
            )));
        }
        return Ok(resp);
    }
    Err(SmallFetchError::Message(
        "exceeded maximum release redirect hops".to_owned(),
    ))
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

fn unix_secs_now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    )
    .unwrap_or(0)
}

fn load_feed_cache_state(path: Option<&str>) -> FeedCacheState {
    let cache_path = path.filter(|p| !p.trim().is_empty()).map(PathBuf::from);
    let mut cache = UpdateCheckCache {
        last_check_utc: String::new(),
        retry_after_utc: String::new(),
        etag: None,
        includes_prereleases: false,
        release: None,
        schema_version: UPDATE_CACHE_SCHEMA_VERSION,
    };
    if let Some(p) = &cache_path
        && let Ok(raw) = std::fs::read_to_string(p)
        && let Ok(parsed) = serde_json::from_str::<UpdateCheckCache>(&raw)
        && parsed.schema_version == UPDATE_CACHE_SCHEMA_VERSION
    {
        cache = parsed;
    }
    let last_check_unix_s = parse_iso_utc(&cache.last_check_utc).unwrap_or(0);
    let retry_after_unix_s = parse_iso_utc(&cache.retry_after_utc).unwrap_or(0);
    FeedCacheState {
        cache,
        last_check_unix_s,
        retry_after_unix_s,
        cache_path,
    }
}

fn try_satisfy_from_feed_cache(
    feed_cache: &Arc<Mutex<FeedCacheState>>,
    job_id: u64,
    req: &mut UpdateCheckRequest,
) -> Option<UpdaterEvent> {
    let now_s = unix_secs_now();
    let st = feed_cache.lock();
    if !req.force_refresh && st.retry_after_unix_s > now_s {
        return Some(UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: false,
            etag: st.cache.etag.clone(),
            retry_after_seconds: st.retry_after_unix_s - now_s,
            releases: cached_release_list(&st.cache, req),
            cancelled: false,
            error_code: Some("RATE_LIMITED"),
            error: Some("cached retry-after active".to_owned()),
        });
    }
    if !req.force_refresh
        && st.last_check_unix_s > 0
        && now_s.saturating_sub(st.last_check_unix_s) < FEED_CACHE_TTL_SECS
        && st.cache.includes_prereleases == req.include_prereleases
        && st.cache.release.is_some()
    {
        return Some(UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: false,
            etag: st.cache.etag.clone(),
            retry_after_seconds: 0,
            releases: cached_release_list(&st.cache, req),
            cancelled: false,
            error_code: None,
            error: None,
        });
    }
    if !req.force_refresh && req.cached_etag.is_none() {
        req.cached_etag.clone_from(&st.cache.etag);
    }
    None
}

fn cached_release_list(cache: &UpdateCheckCache, req: &UpdateCheckRequest) -> Vec<ReleaseInfo> {
    let Some(mut rel) = cache.release.clone() else {
        return Vec::new();
    };
    if !req.include_prereleases && rel.is_prerelease {
        return Vec::new();
    }
    if !req.current_version.is_empty() {
        rel.is_newer_version = compare_versions(&rel.version, &req.current_version) > 0;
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
    if *cancelled || (error.is_some() && *retry_after_seconds <= 0) {
        return;
    }
    let (snapshot, path) = {
        let mut st = feed_cache.lock();
        apply_cache_update(
            &mut st,
            req,
            (
                *not_modified,
                *retry_after_seconds,
                etag.as_deref(),
                releases,
            ),
        );
        (st.cache.clone(), st.cache_path.clone())
    };
    if let Some(dst) = path {
        persist_feed_cache_atomic(&dst, &snapshot);
    }
}

fn apply_cache_update(
    st: &mut FeedCacheState,
    req: &UpdateCheckRequest,
    data: (bool, i64, Option<&str>, &[ReleaseInfo]),
) {
    let (not_modified, retry_after_seconds, etag, releases) = data;
    let now_s = unix_secs_now();
    if retry_after_seconds > 0 {
        st.retry_after_unix_s = now_s + retry_after_seconds;
        st.cache.retry_after_utc = format_iso_utc(st.retry_after_unix_s);
    } else {
        st.last_check_unix_s = now_s;
        st.retry_after_unix_s = 0;
        st.cache.last_check_utc = format_iso_utc(now_s);
        st.cache.retry_after_utc.clear();
        st.cache.includes_prereleases = req.include_prereleases;
        if let Some(new_etag) = etag {
            st.cache.etag = Some(new_etag.to_owned());
        }
        if !not_modified {
            st.cache.release = releases.first().cloned();
        }
    }
    st.cache.schema_version = UPDATE_CACHE_SCHEMA_VERSION;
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
        ReleaseInfo {
            version: version.to_owned(),
            release_tag: format!("v{version}"),
            download_url: String::new(),
            manifest_url: String::new(),
            manifest_signature_url: String::new(),
            installer_name: String::new(),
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
}
