//! Tokio + `reqwest 0.13` updater HTTP runtime, cancelable chunked download, and TOCTOU installer lock.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use reqwest::Client;
use reqwest::header::{ETAG, IF_NONE_MATCH, LOCATION, RETRY_AFTER};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::updater::{
    ChangelogMergeRequest, ChangelogMergeState, ChangelogSnapshot, MAXIMUM_INSTALLER_BYTES,
    ManifestVerifyContext, ManifestVerifyInput, ReleaseInfo, UpdateSecurityPolicy,
    clamp_retry_after_seconds, encode_upper_hex, hashes_match_constant_time,
    is_official_release_url, is_trusted_release_redirect, parse_atom_releases,
    parse_github_releases_json, verify_signed_manifest,
};

use super::win32::Win32AuthenticodeVerifier;
use crate::events::{EventQueue, WM_VNOTCH_WAKE};

const GITHUB_ATOM_URL: &str = "https://github.com/w0otdev/V-Notch/releases.atom";
const USER_AGENT: &str = "V-Notch-Updater";
const MAX_REDIRECT_HOPS: usize = 5;
const FILE_SHARE_READ: u32 = 1;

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

/// Stateful host for `UpdaterHandle`, encapsulating `tokio` runtime, `reqwest 0.13`, and [`ChangelogMergeState`].
pub struct UpdaterHost {
    runtime: Runtime,
    probe_client: Client,
    download_client: Client,
    changelog: Mutex<ChangelogMergeState>,
    events: Arc<EventQueue<UpdaterEvent>>,
    next_job_id: AtomicU64,
    cancels: Arc<Mutex<HashMap<u64, watch::Sender<bool>>>>,
    held_installers: Arc<Mutex<HashMap<u64, HeldInstaller>>>,
}

impl UpdaterHost {
    /// Creates a new [`UpdaterHost`] with a 2-thread `tokio` runtime and `reqwest 0.13` clients.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if runtime or TLS client initialization fails.
    pub fn new(target_hwnd: isize) -> Result<Self, VnCoreError> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("vnotch-updater-tokio")
            .enable_all()
            .build()
            .map_err(|e| VnCoreError::Failure(format!("tokio runtime init failed: {e}")))?;
        let probe_client = Client::builder()
            .redirect(Policy::none())
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| VnCoreError::Failure(format!("reqwest probe client init failed: {e}")))?;
        let download_client = Client::builder()
            .redirect(Policy::none())
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| {
                VnCoreError::Failure(format!("reqwest download client init failed: {e}"))
            })?;
        Ok(Self {
            runtime,
            probe_client,
            download_client,
            changelog: Mutex::new(ChangelogMergeState::new()),
            events: Arc::new(EventQueue::new(128, target_hwnd, WM_VNOTCH_WAKE)),
            next_job_id: AtomicU64::new(1),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            held_installers: Arc::new(Mutex::new(HashMap::new())),
        })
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
    pub fn start_check_async(&self, req: UpdateCheckRequest) -> u64 {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = watch::channel(false);
        self.cancels.lock().insert(job_id, tx);
        let client = self.probe_client.clone();
        let events = Arc::clone(&self.events);
        let cancels = Arc::clone(&self.cancels);
        self.runtime.spawn(async move {
            let ev = run_check_task(job_id, &client, req, rx).await;
            let _ = events.push(ev);
            cancels.lock().remove(&job_id);
        });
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
        self.runtime.spawn(async move {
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

async fn run_check_task(
    job_id: u64,
    client: &Client,
    req: UpdateCheckRequest,
    cancel: watch::Receiver<bool>,
) -> UpdaterEvent {
    let url = req.feed_url.as_deref().unwrap_or(GITHUB_ATOM_URL);
    if !is_official_or_api_feed_url(url) {
        return check_err(job_id, "untrusted release feed URL");
    }
    let mut builder = client.get(url);
    if let Some(etag) = req.cached_etag.as_deref().filter(|s| !s.is_empty()) {
        builder = builder.header(IF_NONE_MATCH, etag);
    }
    let resp = tokio::select! {
        r = builder.send() => match r {
            Ok(resp) => resp,
            Err(e) => return check_err(job_id, &format!("feed HTTP error: {e}")),
        },
        () = wait_cancelled(cancel.clone()) => return check_err(job_id, "cancelled"),
    };
    let is_json = Path::new(url)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    handle_check_response(job_id, resp, is_json).await
}

async fn handle_check_response(
    job_id: u64,
    resp: reqwest::Response,
    is_json: bool,
) -> UpdaterEvent {
    let status = resp.status();
    if status.as_u16() == 304 {
        return UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: true,
            etag: None,
            retry_after_seconds: 0,
            releases: Vec::new(),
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
            error: Some(format!("HTTP {status}")),
        };
    }
    parse_check_body(job_id, resp, is_json).await
}

async fn parse_check_body(job_id: u64, resp: reqwest::Response, is_json: bool) -> UpdaterEvent {
    let status = resp.status();
    let etag = resp
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    if !status.is_success() {
        return check_err(job_id, &format!("HTTP {status}"));
    }
    let Ok(bytes) = resp.bytes().await else {
        return check_err(job_id, "failed reading response body");
    };
    let parsed = if is_json {
        parse_github_releases_json(&bytes)
    } else {
        parse_atom_releases(&bytes)
    };
    match parsed {
        Ok(releases) => UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: false,
            etag,
            retry_after_seconds: 0,
            releases,
            error: None,
        },
        Err(e) => check_err(job_id, &e.to_string()),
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

fn check_err(job_id: u64, msg: &str) -> UpdaterEvent {
    UpdaterEvent::CheckCompleted {
        job_id,
        not_modified: false,
        etag: None,
        retry_after_seconds: 0,
        releases: Vec::new(),
        error: Some(msg.to_owned()),
    }
}

async fn run_download_task(ctx: DownloadTaskCtx<'_>, req: DownloadVerifyRequest) -> UpdaterEvent {
    if !is_official_release_url(&req.download_url)
        || !is_official_release_url(&req.manifest_url)
        || !is_official_release_url(&req.manifest_signature_url)
    {
        return dl_err(ctx.job_id, "untrusted release asset URL");
    }
    let manifest = match fetch_and_verify_manifest(&ctx, &req).await {
        Ok(m) => m,
        Err(e) => return dl_err(ctx.job_id, &e),
    };
    stream_and_verify_installer(ctx, &req, &manifest.sha256, manifest.size).await
}

async fn fetch_and_verify_manifest(
    ctx: &DownloadTaskCtx<'_>,
    req: &DownloadVerifyRequest,
) -> Result<vnotch_core::updater::SignedUpdateManifest, String> {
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
    verify_signed_manifest(input, verify_ctx).map_err(|e| e.to_string())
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
            Err(e) => return dl_err(ctx.job_id, &e),
        };
    let total_bytes = resp.content_length();
    let dst = Path::new(&req.destination_path);
    let mut file = match open_locked_installer(dst) {
        Ok(f) => f,
        Err(e) => return dl_err(ctx.job_id, &e),
    };
    match stream_chunks_and_hash(&ctx, &mut resp, &mut file, total_bytes).await {
        Ok((written, digest_hex)) => finalize_verified_file(
            &ctx,
            req,
            file,
            dst,
            written,
            expected_size,
            &digest_hex,
            expected_sha256,
        ),
        Err(e) => {
            drop(file);
            let _ = std::fs::remove_file(dst);
            dl_err(ctx.job_id, &e)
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
) -> Result<(u64, String), String> {
    let max_bytes = u64::try_from(MAXIMUM_INSTALLER_BYTES).unwrap_or(512 * 1024 * 1024);
    let mut hasher = Sha256::new();
    let mut written = 0u64;
    let mut rx = ctx.cancel_rx.clone();
    loop {
        let next_chunk = tokio::select! {
            c = resp.chunk() => c.map_err(|e| format!("download chunk failed: {e}"))?,
            () = wait_cancelled(rx.clone()) => return Err("cancelled".to_owned()),
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        written = written.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        if written > max_bytes {
            return Err("installer exceeds maximum permitted size".to_owned());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .map_err(|e| format!("installer write failed: {e}"))?;
        let _ = ctx.events.push(UpdaterEvent::DownloadProgress {
            job_id: ctx.job_id,
            downloaded_bytes: written,
            total_bytes,
        });
        if *rx.borrow_and_update() {
            return Err("cancelled".to_owned());
        }
    }
    file.sync_all().map_err(|e| format!("sync failed: {e}"))?;
    Ok((written, encode_upper_hex(&hasher.finalize())))
}

#[allow(
    clippy::too_many_arguments,
    reason = "Internal download verification finalizer keeps stream loop decoupled"
)]
fn finalize_verified_file(
    ctx: &DownloadTaskCtx<'_>,
    req: &DownloadVerifyRequest,
    file: File,
    dst: &Path,
    written: u64,
    expected_size: i64,
    actual_sha: &str,
    expected_sha: &str,
) -> UpdaterEvent {
    let size_ok = i64::try_from(written).ok() == Some(expected_size);
    if !size_ok || !hashes_match_constant_time(actual_sha, expected_sha) {
        drop(file);
        let _ = std::fs::remove_file(dst);
        return dl_err(ctx.job_id, "downloaded installer SHA-256 or size mismatch");
    }
    if let Err(e) = req
        .security_policy
        .verify_installer_signature(&req.destination_path, &Win32AuthenticodeVerifier)
    {
        drop(file);
        let _ = std::fs::remove_file(dst);
        return dl_err(ctx.job_id, &e.clone());
    }
    ctx.held.lock().insert(
        ctx.job_id,
        HeldInstaller {
            file,
            released: false,
        },
    );
    UpdaterEvent::DownloadFinished {
        job_id: ctx.job_id,
        verified: true,
        path: Some(req.destination_path.clone()),
        error: None,
    }
}

async fn fetch_trusted_small_bytes(
    client: &Client,
    url: &str,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<u8>, String> {
    let resp = send_with_trusted_redirects(client, url, cancel).await?;
    let bytes = tokio::select! {
        b = resp.bytes() => b.map_err(|e| format!("read small asset failed: {e}"))?,
        () = wait_cancelled(cancel.clone()) => return Err("cancelled".to_owned()),
    };
    Ok(bytes.to_vec())
}

async fn send_with_trusted_redirects(
    client: &Client,
    initial_url: &str,
    cancel: &watch::Receiver<bool>,
) -> Result<reqwest::Response, String> {
    let mut url = initial_url.to_owned();
    for _ in 0..=MAX_REDIRECT_HOPS {
        let resp = tokio::select! {
            r = client.get(&url).send() => r.map_err(|e| format!("HTTP request failed: {e}"))?,
            () = wait_cancelled(cancel.clone()) => return Err("cancelled".to_owned()),
        };
        if resp.status().is_redirection() {
            let loc = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| "redirect missing Location header".to_owned())?;
            if !is_trusted_release_redirect(loc) {
                return Err(format!("untrusted release redirect target: {loc}"));
            }
            loc.clone_into(&mut url);
            continue;
        }
        if !resp.status().is_success() {
            return Err(format!("HTTP error {}", resp.status()));
        }
        return Ok(resp);
    }
    Err("exceeded maximum release redirect hops".to_owned())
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

fn dl_err(job_id: u64, msg: &str) -> UpdaterEvent {
    UpdaterEvent::DownloadFinished {
        job_id,
        verified: false,
        path: None,
        error: Some(msg.to_owned()),
    }
}

fn is_official_or_api_feed_url(url: &str) -> bool {
    url.eq_ignore_ascii_case(GITHUB_ATOM_URL)
        || url.starts_with("https://api.github.com/repos/w0otdev/V-Notch/releases")
        || url.starts_with("https://api.github.com/repos/rainaku/V-Notch/releases")
}
