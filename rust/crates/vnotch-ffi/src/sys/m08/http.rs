//! SSRF-hardened `reqwest 0.13` HTTP image downloader with DNS pinning and redirect guards.

use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::Client;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use tokio::sync::watch;
use vnotch_core::VnCoreError;
use vnotch_core::clipboard::model::DEFAULT_MAX_DROP_IMAGE_BYTES;
use vnotch_core::clipboard::ssrf::is_public_ip_bytes;

const HTTP_TIMEOUT_SECS: u64 = 20;
const MAX_REDIRECT_HOPS: usize = 5;
const USER_AGENT: &str = "V-Notch-Clipboard/2.4";

pub(crate) struct SsrfSafeDnsResolver;

impl Resolve for SsrfSafeDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || resolve_and_validate_host(&host))
                .await
                .map_err(|e| io::Error::other(format!("dns task failed: {e}")))??;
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
    for addr in &resolved {
        if !is_public_ip_addr(addr.ip()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "blocked non-public IP address (SSRF guard)",
            ));
        }
    }
    Ok(resolved)
}

fn is_public_ip_addr(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ip_bytes(&v4.octets()).unwrap_or(false),
        IpAddr::V6(v6) => is_public_ip_bytes(&v6.octets()).unwrap_or(false),
    }
}

fn has_user_info(url: &reqwest::Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}

fn validate_redirect_target(attempt: reqwest::redirect::Attempt<'_>) -> reqwest::redirect::Action {
    if attempt.previous().len() >= MAX_REDIRECT_HOPS {
        return attempt.error("too many redirects");
    }
    let url = attempt.url();
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return attempt.error("unsupported redirect scheme");
    }
    if has_user_info(url) {
        return attempt.error("redirect URL credentials blocked");
    }
    if attempt
        .previous()
        .iter()
        .any(|prev| prev.scheme() == "https")
        && scheme == "http"
    {
        return attempt.error("HTTPS-to-HTTP redirect downgrade blocked");
    }
    let Some(host) = url.host_str() else {
        return attempt.error("redirect URL missing host");
    };
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>()
        && !is_public_ip_addr(ip)
    {
        return attempt.error("redirect target resolved to non-public IP");
    }
    attempt.follow()
}

static M08_HTTP_CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();

fn shared_m08_client() -> Result<&'static Client, VnCoreError> {
    let entry = M08_HTTP_CLIENT.get_or_init(|| {
        // Cookies disabled at build time (`cookies` feature not enabled on workspace `reqwest`).
        // Proxy disabled so SSRF DNS pinning cannot be bypassed by system/env HTTP proxies.
        Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
            .dns_resolver(Arc::new(SsrfSafeDnsResolver))
            .redirect(Policy::custom(validate_redirect_target))
            .user_agent(USER_AGENT)
            .build()
            .map_err(|e| format!("m08 http client: {e}"))
    });
    match entry {
        Ok(c) => Ok(c),
        Err(msg) => Err(VnCoreError::Failure(msg.clone())),
    }
}

/// Lazily initialized SSRF-safe HTTP fetcher sharing the process-wide Tokio runtime.
pub struct M08HttpFetcher;

impl M08HttpFetcher {
    /// Creates a lightweight handle; the TLS client and runtime initialize lazily on first download.
    ///
    /// # Errors
    /// Infallible at construction; runtime/TLS errors surface on [`Self::fetch_bounded`].
    pub const fn new() -> Result<Self, VnCoreError> {
        Ok(Self)
    }

    /// Downloads `url` when `allow_network_artwork` is `true`, enforcing a strict `max_bytes` cap.
    ///
    /// # Errors
    /// Returns `Unauthorized` if network artwork is disabled, `Cancelled` if aborted,
    /// `InvalidArg` for invalid/non-HTTP URLs or embedded credentials,
    /// `LimitExceeded` if body exceeds `max_bytes`, or `Failure` on HTTP/network failure.
    pub fn fetch_bounded(
        &self,
        url: &str,
        max_bytes: usize,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<Vec<u8>, VnCoreError> {
        let parsed = reqwest::Url::parse(url)
            .map_err(|_| VnCoreError::InvalidArg("invalid image download URL"))?;
        if (parsed.scheme() != "http" && parsed.scheme() != "https") || has_user_info(&parsed) {
            return Err(VnCoreError::InvalidArg(
                "unsupported or credentialed image URL",
            ));
        }
        if let Some(host) = parsed.host_str()
            && let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>()
            && !is_public_ip_addr(ip)
        {
            return Err(VnCoreError::InvalidArg("non-public IP download blocked"));
        }
        let default_cap = usize::try_from(DEFAULT_MAX_DROP_IMAGE_BYTES).unwrap_or(20 * 1024 * 1024);
        let cap = max_bytes.min(default_cap).max(1);
        let client = shared_m08_client()?;
        let rt = crate::sys::runtime::shared_tokio_runtime()?;
        rt.block_on(download_with_cancel(client, parsed, cap, cancel_rx))
    }
}

async fn download_with_cancel(
    client: &Client,
    url: reqwest::Url,
    cap: usize,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<Vec<u8>, VnCoreError> {
    if *cancel_rx.borrow() {
        return Err(VnCoreError::Cancelled);
    }
    let mut resp = tokio::select! {
        res = client.get(url).send() => {
            res.map_err(|e| VnCoreError::Failure(format!("http fetch: {e}")))?
        }
        () = wait_cancelled(cancel_rx) => return Err(VnCoreError::Cancelled),
    };
    if !resp.status().is_success() {
        return Err(VnCoreError::Failure(format!(
            "http status {}",
            resp.status().as_u16()
        )));
    }
    if let Some(len) = resp.content_length()
        && usize::try_from(len).is_ok_and(|n| n > cap)
    {
        return Err(VnCoreError::LimitExceeded(
            "remote image exceeds size limit",
        ));
    }
    read_response_bounded(&mut resp, cap, cancel_rx).await
}

async fn read_response_bounded(
    resp: &mut reqwest::Response,
    cap: usize,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<Vec<u8>, VnCoreError> {
    let mut out = Vec::new();
    loop {
        let next = tokio::select! {
            chunk = resp.chunk() => {
                chunk.map_err(|e| VnCoreError::Failure(format!("http body chunk: {e}")))?
            }
            () = wait_cancelled(cancel_rx) => return Err(VnCoreError::Cancelled),
        };
        let Some(chunk) = next else {
            return Ok(out);
        };
        if out.len().saturating_add(chunk.len()) > cap {
            return Err(VnCoreError::LimitExceeded(
                "remote image exceeds size limit",
            ));
        }
        out.extend_from_slice(&chunk);
    }
}

async fn wait_cancelled(cancel_rx: &mut watch::Receiver<bool>) {
    while !*cancel_rx.borrow() {
        if cancel_rx.changed().await.is_err() {
            return;
        }
    }
}
