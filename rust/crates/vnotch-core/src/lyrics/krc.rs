//! Kugou KRC XOR obfuscation decoder and bounded zlib decompression.

use std::io::Read;

use flate2::read::ZlibDecoder;

use crate::VnCoreError;

const KRC_MAGIC: &[u8; 4] = b"krc1";
const KRC_XOR_KEY: [u8; 16] = [
    64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105,
];

/// Decodes raw `"krc1"` bytes into the underlying zlib byte stream (`vn_lyrics_decode_krc_payload`).
///
/// # Errors
/// Returns `VnCoreError::Failure` if the `"krc1"` magic header is missing or payload is empty.
pub fn decode_krc_payload(raw_bytes: &[u8]) -> Result<Vec<u8>, VnCoreError> {
    if raw_bytes.len() <= KRC_MAGIC.len() || !raw_bytes.starts_with(KRC_MAGIC) {
        return Err(VnCoreError::Failure("invalid KRC payload magic".to_owned()));
    }
    let payload = &raw_bytes[KRC_MAGIC.len()..];
    let mut out = Vec::with_capacity(payload.len());
    for (idx, &b) in payload.iter().enumerate() {
        out.push(b ^ KRC_XOR_KEY[idx & 15]);
    }
    Ok(out)
}

/// Decodes `"krc1"` bytes, inflates the zlib stream with `max_output_bytes` cap, and validates UTF-8.
///
/// # Errors
/// Returns `VnCoreError::Failure` or `VnCoreError::LimitExceeded` on invalid header, zlib corruption,
/// non-UTF-8 output, or decompressed payload exceeding `max_output_bytes`.
pub fn decode_krc_to_utf8(
    raw_bytes: &[u8],
    max_output_bytes: usize,
) -> Result<String, VnCoreError> {
    let zlib_bytes = decode_krc_payload(raw_bytes)?;
    let decoder = ZlibDecoder::new(zlib_bytes.as_slice());
    let cap = u64::try_from(max_output_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    let mut limited = decoder.take(cap);
    let mut inflated = Vec::new();
    limited
        .read_to_end(&mut inflated)
        .map_err(|e| VnCoreError::Failure(format!("KRC zlib inflate failed: {e}")))?;
    if inflated.len() > max_output_bytes {
        return Err(VnCoreError::LimitExceeded(
            "decompressed KRC payload exceeds max size",
        ));
    }
    String::from_utf8(inflated)
        .map_err(|e| VnCoreError::Failure(format!("KRC payload is not valid UTF-8: {e}")))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use proptest::prelude::*;

    use super::*;

    fn encode_krc(text: &str) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(text.as_bytes()).unwrap();
        let compressed = enc.finish().unwrap();
        let mut raw = Vec::with_capacity(4 + compressed.len());
        raw.extend_from_slice(b"krc1");
        for (i, b) in compressed.iter().enumerate() {
            raw.push(b ^ KRC_XOR_KEY[i & 15]);
        }
        raw
    }

    #[test]
    fn krc_roundtrip_and_invalid_magic_rejected() {
        let raw = encode_krc("[1000,1500]<0,500,0>Hel<500,1000,0>lo");
        let text = decode_krc_to_utf8(&raw, 1024 * 1024).unwrap();
        assert_eq!(text, "[1000,1500]<0,500,0>Hel<500,1000,0>lo");

        assert!(decode_krc_payload(b"bad012345").is_err());
        assert!(decode_krc_payload(b"krc1").is_err());
        assert!(decode_krc_to_utf8(&raw, 4).is_err());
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
        fn decode_krc_never_panics_on_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
            let _ = decode_krc_payload(&bytes);
            let _ = decode_krc_to_utf8(&bytes, 4096);
        }
    }
}
