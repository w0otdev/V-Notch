//! DPAPI `"enc:<base64>"` string framing and zeroizing secret helpers over [`SecretProtector`].

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use zeroize::Zeroizing;

use crate::error::VnCoreError;
use crate::seam::SecretProtector;

/// Prefix marking DPAPI-encrypted UTF-8 strings.
pub const DPAPI_PREFIX: &str = "enc:";

/// Returns `true` when `stored` carries the `"enc:"` DPAPI prefix.
#[must_use]
pub fn is_encrypted(stored: &str) -> bool {
    stored.starts_with(DPAPI_PREFIX)
}

/// Encrypts a UTF-8 plaintext secret via `protector` and formats it as `"enc:<base64>"`.
///
/// # Errors
/// Propagates [`SecretProtector::protect`] errors.
pub fn protect_utf8(
    protector: &dyn SecretProtector,
    plaintext: &str,
) -> Result<String, VnCoreError> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    let mut plain_copy = Zeroizing::new(plaintext.as_bytes().to_vec());
    let encrypted = protector.protect(plain_copy.as_slice())?;
    plain_copy.clear();
    let mut out = String::with_capacity(DPAPI_PREFIX.len() + encrypted.len().div_ceil(3) * 4);
    out.push_str(DPAPI_PREFIX);
    BASE64_STANDARD.encode_string(&encrypted, &mut out);
    Ok(out)
}

/// Validates `"enc:<base64>"`, decrypts via `protector`, and returns zeroizing UTF-8 plaintext.
///
/// # Errors
/// Returns `VnCoreError::Unauthorized` on missing prefix, invalid Base64, bad UTF-8, or DPAPI failure.
pub fn unprotect_utf8(
    protector: &dyn SecretProtector,
    stored: &str,
) -> Result<Zeroizing<String>, VnCoreError> {
    if stored.is_empty() {
        return Ok(Zeroizing::new(String::new()));
    }
    let Some(b64) = stored.strip_prefix(DPAPI_PREFIX) else {
        return Err(VnCoreError::Unauthorized("missing enc: prefix"));
    };
    if b64.is_empty() {
        return Err(VnCoreError::Unauthorized("empty DPAPI ciphertext"));
    }
    let cipher = BASE64_STANDARD
        .decode(b64)
        .map_err(|_| VnCoreError::Unauthorized("invalid base64 in DPAPI payload"))?;
    let plain_bytes = Zeroizing::new(protector.unprotect(&cipher)?);
    let plain_str = std::str::from_utf8(plain_bytes.as_slice())
        .map_err(|_| VnCoreError::Unauthorized("DPAPI plaintext is not valid UTF-8"))?;
    Ok(Zeroizing::new(plain_str.to_owned()))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    struct XorProtector;
    impl SecretProtector for XorProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0xA5).collect())
        }

        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            if ciphertext.is_empty() {
                return Err(VnCoreError::Unauthorized("empty ciphertext"));
            }
            Ok(ciphertext.iter().map(|b| b ^ 0xA5).collect())
        }
    }

    #[test]
    fn dpapi_framing_roundtrips_and_rejects_plaintext() {
        let p = XorProtector;
        assert_eq!(protect_utf8(&p, "").unwrap(), "");
        assert_eq!(unprotect_utf8(&p, "").unwrap().as_str(), "");
        let enc = protect_utf8(&p, "UTF-8 🔐 日本語").unwrap();
        assert!(is_encrypted(&enc));
        assert_eq!(
            unprotect_utf8(&p, &enc).unwrap().as_str(),
            "UTF-8 🔐 日本語"
        );

        assert!(unprotect_utf8(&p, "plaintext").is_err());
        assert!(unprotect_utf8(&p, "enc:").is_err());
        assert!(unprotect_utf8(&p, "enc:!!!bad!!!").is_err());
    }

    fn miri_safe_proptest_config() -> ProptestConfig {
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
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn dpapi_utf8_roundtrips_arbitrary_strings(s in "\\PC{0,256}") {
            let p = XorProtector;
            let enc = protect_utf8(&p, &s).unwrap();
            let dec = unprotect_utf8(&p, &enc).unwrap();
            prop_assert_eq!(dec.as_str(), s.as_str());
        }
    }
}
