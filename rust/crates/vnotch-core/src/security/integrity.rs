//! Download origin (`Zone.Identifier` ADS), official URL policy, and streaming SHA-256 verification.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{self, BufRead, BufReader, ErrorKind, Read};
use std::path::Path;

use parking_lot::Mutex;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::VnCoreError;

const SHA256_BUFFER_LEN: usize = 64 * 1024;
const FILE_READER_CAP: usize = 256 * 1024;

/// Parsed URI components matching the ABI 2.1 `AppIntegrityService` validation contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UriParts<'a> {
    /// Whether the URI is absolute.
    pub is_absolute: bool,
    /// URI scheme (e.g. `"https"`).
    pub scheme: &'a str,
    /// Resolved port (`443` for default HTTPS).
    pub port: i32,
    /// User-info component (`""` when absent).
    pub user_info: &'a str,
    /// Host name.
    pub host: &'a str,
    /// Absolute path starting with `/`.
    pub abs_path: &'a str,
}

/// Checks whether a repository path targets official V-Notch repositories without path traversal.
#[must_use]
pub fn is_official_repository_path(path: &str) -> bool {
    if path.contains(['\0', '\\'])
        || path.contains("..")
        || contains_ascii_icase(path.as_bytes(), b"%2e")
        || contains_ascii_icase(path.as_bytes(), b"%5c")
        || contains_ascii_icase(path.as_bytes(), b"%2f")
    {
        return false;
    }
    let clean_path = path.split(['?', '#']).next().unwrap_or(path);
    if clean_path.eq_ignore_ascii_case("/w0otdev/V-Notch")
        || clean_path.eq_ignore_ascii_case("/rainaku/V-Notch")
    {
        return true;
    }
    let Some(rest) = strip_prefix_icase(clean_path, "/w0otdev/V-Notch/")
        .or_else(|| strip_prefix_icase(clean_path, "/rainaku/V-Notch/"))
    else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let tail = rest.strip_suffix('/').unwrap_or(rest);
    !tail
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
}

/// Checks whether `host` is a trusted GitHub release asset CDN host.
#[must_use]
pub fn is_release_asset_host(host: &str) -> bool {
    if host.contains('\0') {
        return false;
    }
    host.eq_ignore_ascii_case("objects.githubusercontent.com")
        || host.eq_ignore_ascii_case("release-assets.githubusercontent.com")
}

/// Checks whether URI components represent an official V-Notch GitHub release asset download.
#[must_use]
pub fn is_official_release_url(parts: &UriParts<'_>) -> bool {
    if !parts.is_absolute
        || parts.port != 443
        || !parts.user_info.is_empty()
        || has_embedded_null(parts)
        || !parts.scheme.eq_ignore_ascii_case("https")
        || !parts.host.eq_ignore_ascii_case("github.com")
        || parts.abs_path.contains('\\')
        || parts.abs_path.contains("..")
        || parts
            .abs_path
            .as_bytes()
            .windows(3)
            .any(|w| w.eq_ignore_ascii_case(b"%2e"))
    {
        return false;
    }
    starts_with_icase(parts.abs_path, "/w0otdev/V-Notch/releases/download/")
        || starts_with_icase(parts.abs_path, "/rainaku/V-Notch/releases/download/")
}

/// Checks whether URI components represent a trusted GitHub release redirect target.
#[must_use]
pub fn is_trusted_release_redirect(parts: &UriParts<'_>) -> bool {
    if has_embedded_null(parts) {
        return false;
    }
    is_official_release_url(parts)
        || (parts.is_absolute
            && parts.port == 443
            && parts.user_info.is_empty()
            && parts.scheme.eq_ignore_ascii_case("https")
            && is_release_asset_host(parts.host))
}

/// Checks whether URI components target an official V-Notch GitHub domain and repository path.
#[must_use]
pub fn is_trusted_download_uri(parts: &UriParts<'_>) -> bool {
    if !parts.is_absolute
        || parts.port != 443
        || !parts.user_info.is_empty()
        || has_embedded_null(parts)
        || !parts.scheme.eq_ignore_ascii_case("https")
    {
        return false;
    }
    let trusted_host = parts.host.eq_ignore_ascii_case("github.com")
        || parts.host.eq_ignore_ascii_case("www.github.com")
        || parts.host.eq_ignore_ascii_case("raw.githubusercontent.com")
        || parts
            .host
            .eq_ignore_ascii_case("media.githubusercontent.com");
    trusted_host && is_official_repository_path(parts.abs_path)
}

/// Parsed `Zone.Identifier` ADS metadata (`zoneId`, `hostUrl`, `referrerUrl`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoneIdentifierDetails {
    /// Parsed `ZoneId` value (`-1` when absent or invalid).
    pub zone_id: i32,
    /// Optional `HostUrl` entry.
    pub host_url: Option<String>,
    /// Optional `ReferrerUrl` entry.
    pub referrer_url: Option<String>,
}

/// Parses `Zone.Identifier` stream content into `ZoneId`, `HostUrl`, and `ReferrerUrl`.
#[must_use]
pub fn parse_zone_identifier_details(content: &str) -> ZoneIdentifierDetails {
    let mut zone_id = -1;
    let mut host_url = None;
    let mut referrer_url = None;
    for raw_line in content.split(['\r', '\n']) {
        let trimmed = raw_line.trim();
        if starts_with_icase(trimmed, "ZoneId=") {
            if let Ok(parsed) = trimmed[7..].trim().parse::<i32>() {
                zone_id = parsed;
            }
        } else if starts_with_icase(trimmed, "HostUrl=") {
            let val = trimmed[8..].trim();
            host_url = (!val.contains('\0')).then(|| val.to_owned());
        } else if starts_with_icase(trimmed, "ReferrerUrl=") {
            let val = trimmed[12..].trim();
            referrer_url = (!val.contains('\0')).then(|| val.to_owned());
        }
    }
    ZoneIdentifierDetails {
        zone_id,
        host_url,
        referrer_url,
    }
}

/// Evaluates an integrity URL or host policy (`0=TrustedDownloadUri`, `1=OfficialRelease`, `2=AssetHost`, `3=TrustedRedirect`).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `mode > 3`.
pub fn eval_url_policy(url: &str, mode: u32) -> Result<bool, VnCoreError> {
    match mode {
        0 => Ok(is_trusted_download_domain(url)),
        1 => Ok(parse_https_url_parts(url).is_some_and(|p| is_official_release_url(&p))),
        2 => {
            let trimmed = url.trim();
            if trimmed.contains("://") {
                Ok(parse_https_url_parts(trimmed).is_some_and(|p| {
                    p.port == 443 && p.user_info.is_empty() && is_release_asset_host(p.host)
                }))
            } else {
                Ok(is_release_asset_host(trimmed))
            }
        }
        3 => Ok(parse_https_url_parts(url).is_some_and(|p| is_trusted_release_redirect(&p))),
        _ => Err(VnCoreError::InvalidArg(
            "unknown integrity URL evaluation mode",
        )),
    }
}

/// Thread-safe incremental SHA-256 stream hasher backed by `HandleRegistry`.
pub struct StreamingSha256 {
    hasher: Mutex<Option<Sha256>>,
}

impl Default for StreamingSha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingSha256 {
    /// Creates an initialized incremental SHA-256 hasher.
    #[must_use]
    pub fn new() -> Self {
        Self {
            hasher: Mutex::new(Some(Sha256::new())),
        }
    }

    /// Feeds arbitrary bytes into the incremental SHA-256 digest.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if the hasher was already finalized.
    pub fn update(&self, data: &[u8]) -> Result<(), VnCoreError> {
        let mut guard = self.hasher.lock();
        let hasher = guard
            .as_mut()
            .ok_or(VnCoreError::InvalidArg("sha256 hasher already finalized"))?;
        hasher.update(data);
        Ok(())
    }

    /// Finalizes the digest and returns the 64-character lowercase hex string.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if already finalized.
    pub fn finish_hex(&self) -> Result<String, VnCoreError> {
        let hasher = self
            .hasher
            .lock()
            .take()
            .ok_or(VnCoreError::InvalidArg("sha256 hasher already finalized"))?;
        Ok(finalize_sha256_hex(hasher))
    }
}

/// Parses `Zone.Identifier` stream content, returning `(HostUrl, ReferrerUrl)` slices.
#[must_use]
pub fn parse_zone_identifier(content: &str) -> (Option<&str>, Option<&str>) {
    if content.trim().is_empty() {
        return (None, None);
    }
    let mut host_url = None;
    let mut referrer_url = None;
    for raw_line in content.split(['\r', '\n']) {
        let trimmed = raw_line.trim();
        if starts_with_icase(trimmed, "HostUrl=") {
            let val = trimmed[8..].trim();
            host_url = (!val.contains('\0')).then_some(val);
        } else if starts_with_icase(trimmed, "ReferrerUrl=") {
            let val = trimmed[12..].trim();
            referrer_url = (!val.contains('\0')).then_some(val);
        }
    }
    (host_url, referrer_url)
}

/// Validates whether a URL string belongs to an official GitHub V-Notch domain or `"about:internet"`.
#[must_use]
pub fn is_trusted_download_domain(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:internet") {
        return true;
    }
    parse_https_url_parts(trimmed).is_some_and(|parts| is_trusted_download_uri(&parts))
}

fn is_trusted_https_repo_url(url: &str) -> bool {
    parse_https_url_parts(url).is_some_and(|p| is_trusted_download_uri(&p))
}

fn is_root_github_url(url: &str) -> bool {
    !url.contains(['?', '#'])
        && parse_https_url_parts(url).is_some_and(|p| {
            p.port == 443
                && p.user_info.is_empty()
                && p.host.eq_ignore_ascii_case("github.com")
                && p.abs_path == "/"
        })
}

/// Evaluates `Zone.Identifier` content and returns `(is_trusted, untrusted_url)`.
#[must_use]
pub fn evaluate_zone_origin(zone_content: &str) -> (bool, Option<String>) {
    let (host_url, referrer_url) = parse_zone_identifier(zone_content);
    let repo_referrer = referrer_url.is_some_and(is_trusted_https_repo_url);
    let known_host = host_url.is_some_and(is_trusted_https_repo_url);

    if let Some(host) = host_url
        && !host.trim().is_empty()
        && !is_trusted_download_domain(host)
    {
        let allowed_redirect = repo_referrer
            && parse_https_url_parts(host).is_some_and(|p| is_trusted_release_redirect(&p));
        if !allowed_redirect {
            return (false, Some(host.to_owned()));
        }
    }

    if let Some(referrer) = referrer_url
        && !referrer.trim().is_empty()
        && !is_trusted_download_domain(referrer)
        && !(known_host && is_root_github_url(referrer))
    {
        return (false, Some(referrer.to_owned()));
    }

    (true, None)
}

/// Reads `<file_path>:Zone.Identifier` ADS on Windows and validates download origin.
#[must_use]
pub fn check_download_origin(file_path: &Path) -> (bool, Option<String>) {
    let Some(path_str) = file_path.to_str() else {
        return (false, None);
    };
    if path_str.trim().is_empty() {
        return (false, None);
    }
    let zone_path = format!("{path_str}:Zone.Identifier");
    match std::fs::read_to_string(zone_path) {
        Ok(content) => evaluate_zone_origin(&content),
        Err(err) if err.kind() == ErrorKind::NotFound => (true, None),
        Err(_) => (false, None),
    }
}

/// Computes the lowercase hex SHA-256 digest of a file using a 256 KiB streaming buffer.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `path` is empty, or `VnCoreError::Failure` on I/O failure.
pub fn compute_file_sha256_hex(path: &Path) -> Result<String, VnCoreError> {
    if path.as_os_str().is_empty() {
        return Err(VnCoreError::InvalidArg("file path cannot be empty"));
    }
    let file = File::open(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    compute_bufread_sha256_hex(BufReader::with_capacity(FILE_READER_CAP, file))
        .map_err(|e| VnCoreError::Failure(e.to_string()))
}

/// Computes the lowercase hex SHA-256 digest from any `BufRead` source without extra copies.
///
/// # Errors
/// Propagates underlying `std::io::Error` from `reader`.
pub fn compute_bufread_sha256_hex<R: BufRead>(mut reader: R) -> io::Result<String> {
    let mut hasher = Sha256::new();
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        let len = chunk.len();
        hasher.update(chunk);
        reader.consume(len);
    }
    Ok(finalize_sha256_hex(hasher))
}

/// Computes the lowercase hex SHA-256 digest from any `Read` source.
///
/// # Errors
/// Propagates underlying `std::io::Error` from `reader`.
pub fn compute_reader_sha256_hex<R: Read>(reader: R) -> io::Result<String> {
    compute_bufread_sha256_hex(BufReader::with_capacity(SHA256_BUFFER_LEN, reader))
}

fn finalize_sha256_hex(hasher: Sha256) -> String {
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

#[inline]
fn starts_with_icase(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

#[inline]
fn strip_prefix_icase<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    starts_with_icase(s, prefix).then(|| &s[prefix.len()..])
}

#[inline]
fn contains_ascii_icase(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

#[inline]
fn has_embedded_null(parts: &UriParts<'_>) -> bool {
    parts.scheme.contains('\0')
        || parts.user_info.contains('\0')
        || parts.host.contains('\0')
        || parts.abs_path.contains('\0')
}

fn parse_https_url_parts(url: &str) -> Option<UriParts<'_>> {
    let trimmed = url.trim();
    if trimmed.contains('\0') || trimmed.len() < 8 || !starts_with_icase(trimmed, "https://") {
        return None;
    }
    let scheme = &trimmed[..5];
    let rest = &trimmed[8..];
    let (authority, abs_path) = match rest.find(['/', '?', '#']) {
        Some(idx) => {
            let path = if rest.as_bytes()[idx] == b'/' {
                &rest[idx..]
            } else {
                "/"
            };
            (&rest[..idx], path.split(['?', '#']).next().unwrap_or("/"))
        }
        None => (rest, "/"),
    };
    let (user_info, host, port) = split_authority(authority)?;
    Some(UriParts {
        is_absolute: true,
        scheme,
        port,
        user_info,
        host,
        abs_path,
    })
}

fn split_authority(authority: &str) -> Option<(&str, &str, i32)> {
    if authority.is_empty() {
        return None;
    }
    let (user_info, host_port) = authority.rsplit_once('@').unwrap_or(("", authority));
    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        if h.contains(':') && !h.starts_with('[') {
            return None;
        }
        (h, p.parse::<i32>().ok()?)
    } else {
        (host_port, 443)
    };
    (!host.is_empty()).then_some((user_info, host, port))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn zone_identifier_and_origin_rules_match_baseline() {
        assert_eq!(parse_zone_identifier(""), (None, None));
        let (host, referrer) = parse_zone_identifier(
            "HostUrl=https://evil\0.com\r\nReferrerUrl=https://github.com/w0otdev/V-Notch",
        );
        assert_eq!(host, None);
        assert_eq!(referrer, Some("https://github.com/w0otdev/V-Notch"));

        assert!(is_trusted_download_domain(""));
        assert!(is_trusted_download_domain("   "));
        assert!(is_trusted_download_domain("about:internet"));
        assert!(!is_trusted_download_domain(
            "https://github.com/w0otdev/V-Notch/../../evil/repo/releases"
        ));
        assert!(!is_trusted_download_domain(
            "https://github.com/w0otdev/V-Notch/%2e%2e/evil/repo/releases"
        ));
        assert!(!is_trusted_download_domain(
            "https://github.com/w0otdev/V-Notch\\..\\evil"
        ));
        assert!(is_trusted_download_domain(
            "https://github.com/w0otdev/V-Notch/releases"
        ));
        assert!(!is_trusted_download_domain(
            "http://github.com/w0otdev/V-Notch/releases"
        ));
        assert!(!is_trusted_download_domain(
            "https://github.com:8443/w0otdev/V-Notch/releases"
        ));
        assert!(!is_trusted_download_domain(
            "https://user@github.com/w0otdev/V-Notch/releases"
        ));

        let cdn = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://objects.githubusercontent.com/asset/1\r\nReferrerUrl=https://github.com/w0otdev/V-Notch/releases\r\n";
        assert_eq!(evaluate_zone_origin(cdn), (true, None));
    }

    #[test]
    fn evaluate_zone_origin_requires_https_repo_referrer_and_root_github() {
        let cdn_about = "[ZoneTransfer]\r\nHostUrl=https://objects.githubusercontent.com/asset/1\r\nReferrerUrl=about:internet\r\n";
        assert_eq!(
            evaluate_zone_origin(cdn_about),
            (
                false,
                Some("https://objects.githubusercontent.com/asset/1".to_owned())
            )
        );
        let cdn_empty_ref = "[ZoneTransfer]\r\nHostUrl=https://objects.githubusercontent.com/asset/1\r\nReferrerUrl=\r\n";
        assert_eq!(
            evaluate_zone_origin(cdn_empty_ref),
            (
                false,
                Some("https://objects.githubusercontent.com/asset/1".to_owned())
            )
        );
        let gh_root_no_slash = "[ZoneTransfer]\r\nHostUrl=https://github.com/w0otdev/V-Notch/releases/download/v1/app.zip\r\nReferrerUrl=https://github.com\r\n";
        assert_eq!(evaluate_zone_origin(gh_root_no_slash), (true, None));
        let about_host =
            "[ZoneTransfer]\r\nHostUrl=about:internet\r\nReferrerUrl=https://github.com\r\n";
        assert_eq!(
            evaluate_zone_origin(about_host),
            (false, Some("https://github.com".to_owned()))
        );
    }

    #[test]
    fn sha256_empty_and_known_vector() {
        let empty = compute_reader_sha256_hex(Cursor::new(b"")).unwrap();
        assert_eq!(
            empty,
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let msg = compute_reader_sha256_hex(Cursor::new(b"vnotch-sha256-determinism")).unwrap();
        assert_eq!(msg.len(), 64);
        assert!(msg.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    }

    #[test]
    fn zone_details_url_policy_and_streaming_sha256_match_contract() {
        let details = parse_zone_identifier_details(
            "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://github.com/w0otdev/V-Notch\r\n",
        );
        assert_eq!(details.zone_id, 3);
        assert_eq!(
            details.host_url.as_deref(),
            Some("https://github.com/w0otdev/V-Notch")
        );
        assert_eq!(details.referrer_url, None);

        assert!(eval_url_policy("https://github.com/w0otdev/V-Notch/releases", 0).unwrap());
        assert!(
            eval_url_policy(
                "https://github.com/w0otdev/V-Notch/releases/download/v1/V-Notch.exe",
                1
            )
            .unwrap()
        );
        assert!(eval_url_policy("objects.githubusercontent.com", 2).unwrap());
        assert!(eval_url_policy("https://release-assets.githubusercontent.com/a/b", 3).unwrap());
        assert!(eval_url_policy("https://example.com", 4).is_err());

        let hasher = StreamingSha256::new();
        hasher.update(b"vnotch-").unwrap();
        hasher.update(b"stream").unwrap();
        let hex = hasher.finish_hex().unwrap();
        assert_eq!(
            hex,
            compute_reader_sha256_hex(Cursor::new(b"vnotch-stream")).unwrap()
        );
        assert!(hasher.update(b"late").is_err());
        assert!(hasher.finish_hex().is_err());
    }

    #[test]
    fn download_origin_fails_closed_on_empty_path_or_traversal_repo_uri() {
        assert_eq!(check_download_origin(Path::new("")), (false, None));
        assert_eq!(check_download_origin(Path::new("   ")), (false, None));
        assert_eq!(
            check_download_origin(Path::new(r"C:\NonExistent\VNotch\Missing.exe")),
            (true, None)
        );
        #[cfg(windows)]
        {
            use std::ffi::OsString;
            use std::os::windows::ffi::OsStringExt;
            let invalid_utf8 = OsString::from_wide(&[0xD800, u16::from(b'a')]);
            assert_eq!(
                check_download_origin(Path::new(&invalid_utf8)),
                (false, None)
            );
        }
        let parts = UriParts {
            is_absolute: true,
            scheme: "https",
            port: 443,
            user_info: "",
            host: "github.com",
            abs_path: "/w0otdev/V-Notch/../../evil/repo",
        };
        assert!(!is_trusted_download_uri(&parts));
    }
}
