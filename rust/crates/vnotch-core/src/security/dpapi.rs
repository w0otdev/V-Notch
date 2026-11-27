//! DPAPI `"enc:<base64>"` string framing and zeroizing secret helpers over [`SecretProtector`].

use zeroize::Zeroizing;

use crate::error::VnCoreError;
use crate::seam::SecretProtector;

/// Prefix marking DPAPI-encrypted UTF-8 strings.
pub const DPAPI_PREFIX: &str = "enc:";

const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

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
    encode_base64_into(&encrypted, &mut out);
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
    let cipher =
        decode_base64(b64).ok_or(VnCoreError::Unauthorized("invalid base64 in DPAPI payload"))?;
    let plain_bytes = Zeroizing::new(protector.unprotect(&cipher)?);
    let plain_str = std::str::from_utf8(plain_bytes.as_slice())
        .map_err(|_| VnCoreError::Unauthorized("DPAPI plaintext is not valid UTF-8"))?;
    Ok(Zeroizing::new(plain_str.to_owned()))
}

fn encode_base64_into(input: &[u8], out: &mut String) {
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
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let pad = if bytes.ends_with(b"==") {
        2
    } else {
        usize::from(bytes.ends_with(b"="))
    };
    let (chunks, _) = bytes.as_chunks::<4>();
    let mut out = Vec::with_capacity(chunks.len() * 3 - pad);
    for (idx, &chunk) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        decode_b64_chunk(chunk, is_last, &mut out)?;
    }
    Some(out)
}

fn decode_b64_chunk(chunk: [u8; 4], is_last: bool, out: &mut Vec<u8>) -> Option<()> {
    let v0 = b64_val(chunk[0])?;
    let v1 = b64_val(chunk[1])?;
    let v2 = if is_last && chunk[2] == b'=' && chunk[3] == b'=' {
        0
    } else {
        b64_val(chunk[2])?
    };
    let v3 = if is_last && chunk[3] == b'=' {
        0
    } else {
        b64_val(chunk[3])?
    };
    let triple =
        (u32::from(v0) << 18) | (u32::from(v1) << 12) | (u32::from(v2) << 6) | u32::from(v3);
    let [_, b1, b2, b3] = triple.to_be_bytes();
    out.push(b1);
    if !(is_last && chunk[2] == b'=') {
        out.push(b2);
    }
    if !(is_last && chunk[3] == b'=') {
        out.push(b3);
    }
    Some(())
}

#[inline]
const fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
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
