//! RFC 4648 Base64 codec and `"enc:"` DPAPI credential-field sealing helpers.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use zeroize::Zeroizing;

use crate::error::VnCoreError;
use crate::seam::SecretProtector;

/// Prefix marking DPAPI-encrypted credential strings in `settings.json`.
pub const ENC_PREFIX: &str = "enc:";

/// Returns `true` when `value` carries the `"enc:"` protected-secret prefix.
#[must_use]
pub fn is_encrypted(value: &str) -> bool {
    value.starts_with(ENC_PREFIX)
}

/// Encodes `input` as standard padded Base64.
#[must_use]
pub fn encode_base64(input: &[u8]) -> String {
    BASE64_STANDARD.encode(input)
}

/// Decodes standard padded Base64 bytes, rejecting malformed padding or characters.
///
/// # Errors
/// Returns `VnCoreError::Unauthorized` if `input` is not valid padded Base64.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, VnCoreError> {
    BASE64_STANDARD
        .decode(input)
        .map_err(|_| VnCoreError::Unauthorized("invalid base64 payload"))
}

/// Encrypts a plaintext credential into `"enc:<base64>"` (empty strings remain `""`).
///
/// # Errors
/// Returns `VnCoreError::Unauthorized` or `VnCoreError::Failure` if `protector` fails.
pub fn protect_string(
    plaintext: &str,
    protector: &dyn SecretProtector,
) -> Result<String, VnCoreError> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    let plain_bytes = Zeroizing::new(plaintext.as_bytes().to_vec());
    let cipher = protector.protect(&plain_bytes)?;
    Ok(format!("{ENC_PREFIX}{}", encode_base64(&cipher)))
}

/// Decrypts an `"enc:<base64>"` credential (empty strings return `""`, unprefixed fails).
///
/// # Errors
/// Returns `VnCoreError::Unauthorized` if the prefix, Base64, DPAPI MAC, or UTF-8 is invalid.
pub fn unprotect_string(
    stored: &str,
    protector: &dyn SecretProtector,
) -> Result<String, VnCoreError> {
    if stored.is_empty() {
        return Ok(String::new());
    }
    let Some(b64) = stored.strip_prefix(ENC_PREFIX) else {
        return Err(VnCoreError::Unauthorized(
            "plaintext credential is not allowed in protected storage",
        ));
    };
    let cipher = decode_base64(b64)?;
    if cipher.is_empty() {
        return Err(VnCoreError::Unauthorized(
            "empty encrypted credential payload",
        ));
    }
    let plain = Zeroizing::new(protector.unprotect(&cipher)?);
    String::from_utf8(plain.to_vec())
        .map_err(|_| VnCoreError::Unauthorized("decrypted credential is not valid UTF-8"))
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
            Ok(ciphertext.iter().map(|b| b ^ 0xA5).collect())
        }
    }

    #[test]
    fn base64_and_protect_rejects_invalid_inputs() {
        let p = XorProtector;
        assert_eq!(protect_string("", &p).unwrap(), "");
        assert_eq!(unprotect_string("", &p).unwrap(), "");
        let sealed = protect_string("sk-secret", &p).unwrap();
        assert!(is_encrypted(&sealed));
        assert_eq!(unprotect_string(&sealed, &p).unwrap(), "sk-secret");
        assert!(unprotect_string("plaintext-not-migrated", &p).is_err());
        assert!(unprotect_string("enc:not-valid-base64!!!", &p).is_err());
        assert!(unprotect_string("enc:", &p).is_err());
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
        fn base64_roundtrips_arbitrary_bytes(data in prop::collection::vec(any::<u8>(), 0..256)) {
            let encoded = encode_base64(&data);
            let decoded = decode_base64(&encoded).unwrap();
            prop_assert_eq!(decoded, data);
        }
    }
}
