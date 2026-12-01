//! RFC 4648 Base64 codec and `"enc:"` DPAPI credential-field sealing helpers.

use zeroize::Zeroizing;

use crate::error::VnCoreError;
use crate::seam::SecretProtector;

/// Prefix marking DPAPI-encrypted credential strings in `settings.json`.
pub const ENC_PREFIX: &str = "enc:";

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Returns `true` when `value` carries the `"enc:"` protected-secret prefix.
#[must_use]
pub fn is_encrypted(value: &str) -> bool {
    value.starts_with(ENC_PREFIX)
}

/// Encodes `input` as standard padded Base64.
#[must_use]
pub fn encode_base64(input: &[u8]) -> String {
    if input.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_ALPHABET[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_ALPHABET[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_ALPHABET[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_ALPHABET[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn decode_b64_char(b: u8) -> Result<u8, VnCoreError> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(VnCoreError::Unauthorized("invalid base64 character")),
    }
}

/// Decodes standard padded Base64 bytes, rejecting malformed padding or characters.
///
/// # Errors
/// Returns `VnCoreError::Unauthorized` if `input` is not valid padded Base64.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, VnCoreError> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return Err(VnCoreError::Unauthorized("invalid base64 length"));
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let (chunks, _) = bytes.as_chunks::<4>();
    let last_chunk_idx = chunks.len() - 1;
    for (idx, chunk) in chunks.iter().enumerate() {
        decode_b64_quad(chunk, idx == last_chunk_idx, &mut out)?;
    }
    Ok(out)
}

fn decode_b64_quad(chunk: &[u8], is_last: bool, out: &mut Vec<u8>) -> Result<(), VnCoreError> {
    let c0 = decode_b64_char(chunk[0])?;
    let c1 = decode_b64_char(chunk[1])?;
    let pad2 = chunk[2] == b'=';
    let pad3 = chunk[3] == b'=';
    if (pad2 || pad3) && !is_last {
        return Err(VnCoreError::Unauthorized("unexpected base64 padding"));
    }
    if pad2 && !pad3 {
        return Err(VnCoreError::Unauthorized("malformed base64 padding"));
    }
    let c2 = if pad2 { 0 } else { decode_b64_char(chunk[2])? };
    let c3 = if pad3 { 0 } else { decode_b64_char(chunk[3])? };
    out.push((c0 << 2) | (c1 >> 4));
    if !pad2 {
        out.push((c1 << 4) | (c2 >> 2));
    }
    if !pad3 {
        out.push((c2 << 6) | c3);
    }
    Ok(())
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
