//! ECDSA P-256 signed manifest verification, SHA-256 hashing, URL trust, and Authenticode policy.

use std::collections::HashSet;
use std::io::Read;

use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use p256::pkcs8::DecodePublicKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::feed::{ReleaseInfo, SELF_CONTAINED_SETUP_NAME, SETUP_NAME};
use super::version::{compare_parsed_versions, try_parse_release_version};
use crate::error::VnCoreError;
use crate::seam::AuthenticodeVerifier;
use crate::settings::base64::decode_base64;

/// Maximum manifest JSON payload size (`16 KiB`).
pub const MAXIMUM_MANIFEST_BYTES: usize = 16 * 1024;
/// Exact IEEE-P1363 ECDSA P-256 signature size (`64` bytes).
pub const MANIFEST_SIGNATURE_BYTES: usize = 64;
/// Maximum allowed installer binary size (`500 MiB`).
pub const MAXIMUM_INSTALLER_BYTES: i64 = 500 * 1024 * 1024;
/// Signed update manifest filename suffix (`V-Notch-Setup.exe.manifest.json`).
pub const MANIFEST_SUFFIX: &str = ".manifest.json";
/// Signed update manifest ECDSA signature suffix (`V-Notch-Setup.exe.manifest.sig`).
pub const SIGNATURE_SUFFIX: &str = ".manifest.sig";
/// Updater disk cache schema version (`UpdateService.CacheSchemaVersion`).
pub const UPDATE_CACHE_SCHEMA_VERSION: i32 = 3;

/// Verified update manifest JSON payload (`SignedUpdateManifest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SignedUpdateManifest {
    /// Schema version (`1`).
    pub schema_version: i32,
    /// Target release version (`99.4.0`).
    pub version: String,
    /// Expected installer filename.
    pub installer_name: String,
    /// Installer file byte size.
    pub size: i64,
    /// Expected 64-char hex SHA-256 digest.
    pub sha256: String,
}

/// Validates manifest payload (`1..=16 KiB`) and signature (`64` bytes) sizes.
#[must_use]
pub const fn validate_manifest_sizes(payload_len: i32, signature_len: i32) -> bool {
    payload_len > 0 && payload_len <= 16_384 && signature_len == 64
}

/// Validates manifest SHA-256 hex format (exact 64 ASCII hex characters).
#[must_use]
pub fn is_valid_sha256_hex(sha256: &str) -> bool {
    sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Validates manifest `SchemaVersion == 1`, `0 < size <= max_installer_bytes`, and 64-hex `sha256`.
#[must_use]
pub fn validate_manifest_metadata(
    schema_version: i32,
    size: i64,
    max_installer_bytes: i64,
    sha256: &str,
) -> bool {
    schema_version == 1 && size > 0 && size <= max_installer_bytes && is_valid_sha256_hex(sha256)
}

/// Raw payload, signature, and verifying key inputs to [`verify_signed_manifest`].
#[derive(Debug, Clone, Copy)]
pub struct ManifestVerifyInput<'a> {
    /// UTF-8 JSON payload bytes of `V-Notch-update-manifest.json`.
    pub payload: &'a [u8],
    /// Raw 64-byte IEEE-P1363 ECDSA P-256 signature bytes.
    pub signature: &'a [u8],
    /// `SubjectPublicKeyInfo` PEM public key text.
    pub public_key_pem: &'a str,
}

/// Expected release identity passed to [`verify_signed_manifest`].
#[derive(Debug, Clone, Copy)]
pub struct ManifestVerifyContext<'a> {
    /// Expected release version from the feed.
    pub expected_version: &'a str,
    /// Expected installer filename (`V-Notch-Setup.exe` or `V-Notch-Setup-SelfContained.exe`).
    pub expected_installer: &'a str,
    /// Running application version (must be strictly older than manifest version).
    pub current_version: &'a str,
}

/// Verifies an ECDSA P-256 / SHA-256 IEEE-P1363 signed manifest against expected release context.
///
/// # Errors
/// Returns `VnCoreError::Unauthorized` on invalid signature/key or `VnCoreError::InvalidArg` on mismatch.
pub fn verify_signed_manifest(
    input: ManifestVerifyInput<'_>,
    context: ManifestVerifyContext<'_>,
) -> Result<SignedUpdateManifest, VnCoreError> {
    let p_len = i32::try_from(input.payload.len()).unwrap_or(i32::MAX);
    let s_len = i32::try_from(input.signature.len()).unwrap_or(i32::MAX);
    if !validate_manifest_sizes(p_len, s_len) {
        return Err(VnCoreError::InvalidArg(
            "invalid update manifest or signature size",
        ));
    }

    let verifying_key = parse_p256_spki_pem(input.public_key_pem)?;
    let sig = Signature::from_slice(input.signature)
        .map_err(|_| VnCoreError::Unauthorized("invalid ECDSA signature format"))?;
    verifying_key
        .verify(input.payload, &sig)
        .map_err(|_| VnCoreError::Unauthorized("update manifest signature is invalid"))?;

    let manifest: SignedUpdateManifest = serde_json::from_slice(input.payload)
        .map_err(|_| VnCoreError::InvalidArg("update manifest JSON is malformed"))?;
    if !validate_manifest_metadata(
        manifest.schema_version,
        manifest.size,
        MAXIMUM_INSTALLER_BYTES,
        &manifest.sha256,
    ) || !is_manifest_matching_context(&manifest, context)
    {
        return Err(VnCoreError::InvalidArg(
            "update manifest does not match requested newer release",
        ));
    }
    Ok(manifest)
}

fn parse_p256_spki_pem(pem: &str) -> Result<VerifyingKey, VnCoreError> {
    const P256_SPKI_PREFIX: [u8; 26] = [
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08,
        0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ];
    if let Some(body) = pem
        .trim()
        .strip_prefix("-----BEGIN PUBLIC KEY-----")
        .and_then(|s| s.strip_suffix("-----END PUBLIC KEY-----"))
    {
        let mut b64 = [0u8; 160];
        let mut len = 0usize;
        for &b in body.as_bytes().iter().filter(|b| !b.is_ascii_whitespace()) {
            let Some(slot) = b64.get_mut(len) else {
                len = usize::MAX;
                break;
            };
            *slot = b;
            len += 1;
        }
        if let Some(slice) = b64.get(..len)
            && let Ok(b64_str) = std::str::from_utf8(slice)
            && let Ok(der) = decode_base64(b64_str)
            && der.len() == 91
            && der[..26] == P256_SPKI_PREFIX
            && let Ok(vk) = VerifyingKey::from_sec1_bytes(&der[26..91])
        {
            return Ok(vk);
        }
    }
    VerifyingKey::from_public_key_pem(pem)
        .map_err(|_| VnCoreError::Unauthorized("invalid update public key PEM"))
}

fn is_manifest_matching_context(
    manifest: &SignedUpdateManifest,
    ctx: ManifestVerifyContext<'_>,
) -> bool {
    if manifest.installer_name != ctx.expected_installer {
        return false;
    }
    if manifest.installer_name != SETUP_NAME && manifest.installer_name != SELF_CONTAINED_SETUP_NAME
    {
        return false;
    }
    let (Some(m_ver), Some(e_ver), Some(c_ver)) = (
        try_parse_release_version(&manifest.version),
        try_parse_release_version(ctx.expected_version),
        try_parse_release_version(ctx.current_version),
    ) else {
        return false;
    };
    compare_parsed_versions(&m_ver.version, &e_ver.version) == 0
        && compare_parsed_versions(&m_ver.version, &c_ver.version) > 0
}

/// Allowlist evaluation state (`0` = none, `1` = incomplete, `2` = requires verification).
#[must_use]
pub const fn evaluate_allowlist(publisher_count: i32, thumbprint_count: i32) -> i32 {
    if publisher_count <= 0 && thumbprint_count <= 0 {
        return 0;
    }
    if publisher_count <= 0 || thumbprint_count <= 0 {
        return 1;
    }
    2
}

/// Strips spaces and uppercases ASCII characters in an X.509 certificate thumbprint.
#[must_use]
pub fn normalize_thumbprint(value: &str) -> String {
    value
        .chars()
        .filter(|&c| c != ' ')
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Authenticode publisher + thumbprint allowlist policy (`UpdateSecurityPolicy`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateSecurityPolicy {
    /// Require a valid Authenticode signature and certificate chain even when allowlists are empty.
    #[serde(default)]
    pub require_authenticode: bool,
    /// Allowed certificate simple subject names (case-insensitive).
    pub allowed_publisher_names: Vec<String>,
    /// Allowed certificate SHA-1 thumbprints (space-stripped uppercase).
    pub allowed_certificate_thumbprints: Vec<String>,
}

impl UpdateSecurityPolicy {
    /// Verifies `installer_path` against this policy using `verifier`.
    ///
    /// # Errors
    /// Returns a human-readable rejection reason if verification fails or allowlist is incomplete.
    pub fn verify_installer_signature(
        &self,
        installer_path: &str,
        verifier: &dyn AuthenticodeVerifier,
    ) -> Result<String, String> {
        let (publishers, thumbprints) = self.normalized_allowlists();
        if !self.require_authenticode {
            let pub_count = i32::try_from(publishers.len()).unwrap_or(i32::MAX);
            let thumb_count = i32::try_from(thumbprints.len()).unwrap_or(i32::MAX);
            match evaluate_allowlist(pub_count, thumb_count) {
                0 => return Ok("No additional Authenticode policy configured; signed manifest verification is still required.".to_owned()),
                1 => return Err("Authenticode allowlist is incomplete (needs both publisher and thumbprint).".to_owned()),
                _ => {}
            }
        }
        let details = verifier
            .inspect_signature(installer_path)
            .map_err(|e| format!("Installer has no valid Authenticode signature: {e}"))?;
        validate_authenticode_details(&details, &publishers, &thumbprints)?;
        Ok(String::new())
    }

    fn normalized_allowlists(&self) -> (HashSet<String>, HashSet<String>) {
        let publishers = self
            .allowed_publisher_names
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let thumbprints = self
            .allowed_certificate_thumbprints
            .iter()
            .map(|s| normalize_thumbprint(s))
            .filter(|s| !s.is_empty())
            .collect();
        (publishers, thumbprints)
    }
}

fn validate_authenticode_details(
    details: &crate::seam::AuthenticodeDetails,
    publishers: &HashSet<String>,
    thumbprints: &HashSet<String>,
) -> Result<(), String> {
    if !details.is_valid_signature {
        return Err("Installer Authenticode signature is invalid.".to_owned());
    }
    if !details.is_chain_valid {
        return Err("Installer Authenticode certificate chain is invalid.".to_owned());
    }
    if !thumbprints.is_empty() && !thumbprints.contains(&normalize_thumbprint(&details.thumbprint))
    {
        return Err("Installer certificate thumbprint is not allowlisted.".to_owned());
    }
    if !publishers.is_empty()
        && !publishers.contains(&details.publisher.trim().to_ascii_lowercase())
    {
        return Err("Installer certificate publisher is not allowlisted.".to_owned());
    }
    Ok(())
}

/// Returns `true` when `url` is an HTTPS official V-Notch GitHub release download URL.
#[must_use]
pub fn is_official_release_url(url: &str) -> bool {
    let Some((host, path)) = parse_https_host_and_path(url) else {
        return false;
    };
    if !host.eq_ignore_ascii_case("github.com") || has_unsafe_url_path(path) {
        return false;
    }
    starts_with_ascii_icase(path, "/w0otdev/V-Notch/releases/download/")
        || starts_with_ascii_icase(path, "/rainaku/V-Notch/releases/download/")
}

fn has_unsafe_url_path(path: &str) -> bool {
    path.contains('\\')
        || path.contains("..")
        || path
            .as_bytes()
            .windows(3)
            .any(|w| w.eq_ignore_ascii_case(b"%2e"))
}

/// Returns `true` when `url` is an official release URL or trusted GitHub release CDN redirect.
#[must_use]
pub fn is_trusted_release_redirect(url: &str) -> bool {
    if is_official_release_url(url) {
        return true;
    }
    let Some((host, _)) = parse_https_host_and_path(url) else {
        return false;
    };
    host.eq_ignore_ascii_case("objects.githubusercontent.com")
        || host.eq_ignore_ascii_case("release-assets.githubusercontent.com")
}

/// Validates that `update` names a supported installer and official GitHub URLs.
#[must_use]
pub fn is_approved_update(update: &ReleaseInfo) -> bool {
    let valid_name = update.installer_name.eq_ignore_ascii_case(SETUP_NAME)
        || update
            .installer_name
            .eq_ignore_ascii_case(SELF_CONTAINED_SETUP_NAME);
    valid_name
        && is_official_release_url(&update.download_url)
        && is_official_release_url(&update.manifest_url)
        && is_official_release_url(&update.manifest_signature_url)
}

fn parse_https_host_and_path(url: &str) -> Option<(&str, &str)> {
    if url.contains('\0') {
        return None;
    }
    let rest = strip_ascii_icase_prefix(url, "https://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port != "443" {
                return None;
            }
            h
        }
        None => authority,
    };
    if host.is_empty() {
        return None;
    }
    Some((host, path))
}

fn strip_ascii_icase_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let sb = s.as_bytes();
    let pb = prefix.as_bytes();
    if sb.len() >= pb.len() && sb[..pb.len()].eq_ignore_ascii_case(pb) {
        s.get(pb.len()..)
    } else {
        None
    }
}

fn starts_with_ascii_icase(s: &str, prefix: &str) -> bool {
    let sb = s.as_bytes();
    let pb = prefix.as_bytes();
    sb.len() >= pb.len() && sb[..pb.len()].eq_ignore_ascii_case(pb)
}

/// Constant-time comparison of two 64-character SHA-256 hex digests.
#[must_use]
pub fn hashes_match_constant_time(expected_hex: &str, actual_hex: &str) -> bool {
    let (Some(a), Some(b)) = (
        decode_sha256_hex(expected_hex),
        decode_sha256_hex(actual_hex),
    ) else {
        return false;
    };
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn decode_sha256_hex(hex: &str) -> Option<[u8; 32]> {
    let b = hex.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let (chunks, _) = b.as_chunks::<2>();
    let mut out = [0u8; 32];
    for (idx, chunk) in chunks.iter().enumerate() {
        let hi = hex_val(chunk[0])?;
        let lo = hex_val(chunk[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Some(out)
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Streams `reader` in 80 KiB chunks and returns the uppercase hex SHA-256 digest.
///
/// # Errors
/// Returns `VnCoreError::Failure` on I/O read errors.
pub fn compute_sha256_hex(reader: &mut dyn Read) -> Result<String, VnCoreError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 81_920];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| VnCoreError::Failure(format!("sha256 read failed: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(encode_upper_hex(&hasher.finalize()))
}

/// Formats raw bytes as uppercase ASCII hex.
#[must_use]
pub fn encode_upper_hex(bytes: &[u8]) -> String {
    crate::encode_hex_upper(bytes)
}

/// Persisted update check cache matching `UpdateService.CheckCache` (`SchemaVersion = 3`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UpdateCheckCache {
    /// UTC timestamp (ISO-8601) of last check.
    pub last_check_utc: String,
    /// UTC timestamp (ISO-8601) until next allowed network probe.
    pub retry_after_utc: String,
    /// Cached `ETag` from `releases.atom`.
    pub etag: Option<String>,
    /// Whether prereleases were included.
    pub includes_prereleases: bool,
    /// Cached latest release info.
    pub release: Option<ReleaseInfo>,
    /// Cache schema version (`3`).
    pub schema_version: i32,
}

/// Computes bounded rate-limit retry delay in `[60, 86400]` seconds.
#[must_use]
pub fn clamp_retry_after_seconds(delta_seconds: i64) -> i64 {
    delta_seconds.clamp(60, 86_400)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::seam::AuthenticodeDetails;

    struct FakeAuth(AuthenticodeDetails);
    impl AuthenticodeVerifier for FakeAuth {
        fn inspect_signature(&self, _file_path: &str) -> Result<AuthenticodeDetails, VnCoreError> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn allowlist_and_thumbprint_normalization_match_baseline() {
        assert_eq!((evaluate_allowlist(0, 0), evaluate_allowlist(1, 0)), (0, 1));
        assert_eq!((evaluate_allowlist(0, 1), evaluate_allowlist(1, 1)), (1, 2));
        assert_eq!(normalize_thumbprint(" aa bb cc dd "), "AABBCCDD");

        let empty = UpdateSecurityPolicy::default();
        let invalid = AuthenticodeDetails {
            is_valid_signature: false,
            thumbprint: String::new(),
            publisher: String::new(),
            is_chain_valid: false,
        };
        assert!(
            empty
                .verify_installer_signature("x.exe", &FakeAuth(invalid))
                .is_ok()
        );

        let incomplete = UpdateSecurityPolicy {
            require_authenticode: false,
            allowed_publisher_names: vec!["V-Notch".to_owned()],
            allowed_certificate_thumbprints: Vec::new(),
        };
        let valid = AuthenticodeDetails {
            is_valid_signature: true,
            thumbprint: String::new(),
            publisher: String::new(),
            is_chain_valid: true,
        };
        assert!(
            incomplete
                .verify_installer_signature("x.exe", &FakeAuth(valid))
                .is_err()
        );
    }

    fn fake_details((valid, chain): (bool, bool), pub_name: &str, thumb: &str) -> FakeAuth {
        FakeAuth(AuthenticodeDetails {
            is_valid_signature: valid,
            thumbprint: thumb.to_owned(),
            publisher: pub_name.to_owned(),
            is_chain_valid: chain,
        })
    }

    #[test]
    fn require_authenticode_enforces_signature_and_chain() {
        let required_empty = UpdateSecurityPolicy {
            require_authenticode: true,
            ..Default::default()
        };
        assert!(
            required_empty
                .verify_installer_signature("x.exe", &fake_details((false, true), "", ""))
                .is_err()
        );
        assert!(
            required_empty
                .verify_installer_signature("x.exe", &fake_details((true, false), "", ""))
                .is_err()
        );
        assert!(
            required_empty
                .verify_installer_signature("x.exe", &fake_details((true, true), "Any", "AA BB"))
                .is_ok()
        );
    }

    #[test]
    fn require_authenticode_enforces_partial_publisher_allowlist() {
        let publisher_only = UpdateSecurityPolicy {
            require_authenticode: true,
            allowed_publisher_names: vec!["SignPath Foundation".to_owned()],
            allowed_certificate_thumbprints: Vec::new(),
        };
        let wrong_pub = AuthenticodeDetails {
            is_valid_signature: true,
            thumbprint: "AABB".to_owned(),
            publisher: "Untrusted Corp".to_owned(),
            is_chain_valid: true,
        };
        assert!(
            publisher_only
                .verify_installer_signature("x.exe", &FakeAuth(wrong_pub))
                .is_err()
        );
        let right_pub = AuthenticodeDetails {
            is_valid_signature: true,
            thumbprint: "AABB".to_owned(),
            publisher: "  signpath foundation ".to_owned(),
            is_chain_valid: true,
        };
        assert!(
            publisher_only
                .verify_installer_signature("x.exe", &FakeAuth(right_pub))
                .is_ok()
        );
    }

    #[test]
    fn official_release_and_redirect_urls_enforce_https_and_hosts() {
        assert!(is_official_release_url(
            "https://github.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup.exe"
        ));
        assert!(!is_official_release_url(
            "http://github.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup.exe"
        ));
        assert!(!is_official_release_url(
            "https://evil.com/w0otdev/V-Notch/releases/download/v99.4.0/V-Notch-Setup.exe"
        ));
        assert!(is_trusted_release_redirect(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        ));
        assert!(!is_trusted_release_redirect(
            "https://example.com/setup.exe"
        ));
    }

    fn miri_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_config())]

        #[test]
        fn sha256_streaming_and_constant_time_match(bytes in prop::collection::vec(any::<u8>(), 0..4096)) {
            let mut cursor = std::io::Cursor::new(&bytes);
            let hex = compute_sha256_hex(&mut cursor).unwrap();
            prop_assert!(is_valid_sha256_hex(&hex));
            prop_assert!(hashes_match_constant_time(&hex, &hex.to_ascii_lowercase()));
        }
    }
}
