//! Cancellable bounded HTTP downloads shared by thin managed consumers.

use super::m10::http_shared::{http_client, read_limited_bytes};
use super::runtime::shared_tokio_runtime;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use vnotch_core::VnCoreError;

/// Validated request settings; responses never exceed the supplied byte budget.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadConfig {
    /// HTTP(S) URL to fetch without redirects or cookies.
    pub url: String,
    /// Total network deadline in milliseconds.
    pub timeout_ms: u64,
    /// Maximum body size in bytes.
    pub max_bytes: usize,
}

/// Single-use request whose cancellation signal outlives the FFI call.
pub struct DownloadRequest {
    config: DownloadConfig,
    cancel: watch::Sender<bool>,
    started: AtomicBool,
}

impl DownloadRequest {
    fn validate_common(url: &reqwest::Url, config: &DownloadConfig) -> Result<(), VnCoreError> {
        if !url.username().is_empty()
            || url.password().is_some()
            || !(1..=16 * 1024 * 1024).contains(&config.max_bytes)
            || !(1..=60_000).contains(&config.timeout_ms)
        {
            return Err(VnCoreError::InvalidArg("invalid download limits or URL"));
        }
        Ok(())
    }

    /// Creates a bounded HTTPS download.
    ///
    /// # Errors
    /// Rejects non-HTTPS URLs, credentials, zero budgets and excessive limits.
    pub fn new(config: DownloadConfig) -> Result<Self, VnCoreError> {
        let url = reqwest::Url::parse(&config.url)
            .map_err(|_| VnCoreError::InvalidArg("invalid download URL"))?;
        if url.scheme() != "https" {
            return Err(VnCoreError::InvalidArg("download URL must use https"));
        }
        Self::validate_common(&url, &config)?;
        let (cancel, _) = watch::channel(false);
        Ok(Self {
            config,
            cancel,
            started: AtomicBool::new(false),
        })
    }

    /// Creates a bounded loopback HTTP download for in-process test fixtures only.
    ///
    /// # Errors
    /// Rejects non-loopback hosts, non-HTTP schemes, credentials, and invalid limits.
    #[doc(hidden)]
    pub fn new_http_loopback_for_test(config: DownloadConfig) -> Result<Self, VnCoreError> {
        let url = reqwest::Url::parse(&config.url)
            .map_err(|_| VnCoreError::InvalidArg("invalid download URL"))?;
        if url.scheme() != "http" || url.host_str() != Some("127.0.0.1") {
            return Err(VnCoreError::InvalidArg(
                "test loopback download requires http://127.0.0.1",
            ));
        }
        Self::validate_common(&url, &config)?;
        let (cancel, _) = watch::channel(false);
        Ok(Self {
            config,
            cancel,
            started: AtomicBool::new(false),
        })
    }

    /// Cancels pending headers or body reads.
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }

    /// Fetches on the native Tokio runtime; call from a managed worker, never the UI thread.
    ///
    /// # Errors
    /// Returns cancellation, timeout, HTTP failure or byte-limit failure.
    pub fn send(&self) -> Result<Vec<u8>, VnCoreError> {
        if self.started.swap(true, Ordering::AcqRel) {
            return Err(VnCoreError::InvalidArg("download already started"));
        }
        let mut cancel = self.cancel.subscribe();
        if *cancel.borrow() {
            return Err(VnCoreError::Cancelled);
        }
        shared_tokio_runtime()?.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.changed() => Err(VnCoreError::Cancelled),
                result = tokio::time::timeout(Duration::from_millis(self.config.timeout_ms), self.fetch()) =>
                    result.map_err(|_| VnCoreError::TimedOut("download deadline"))?,
            }
        })
    }

    async fn fetch(&self) -> Result<Vec<u8>, VnCoreError> {
        let response = http_client()?
            .get(&self.config.url)
            .timeout(Duration::from_millis(self.config.timeout_ms))
            .send()
            .await
            .map_err(|e| VnCoreError::Failure(e.to_string()))?
            .error_for_status()
            .map_err(|e| VnCoreError::Failure(e.to_string()))?;
        if response.status().is_redirection() {
            return Err(VnCoreError::Failure(
                "download redirect rejected".to_owned(),
            ));
        }
        read_limited_bytes(response, self.config.max_bytes)
            .await
            .ok_or(VnCoreError::LimitExceeded(
                "download body exceeds limit or cannot be read",
            ))
    }
}
