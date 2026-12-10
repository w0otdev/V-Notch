//! Bounded settings imports and atomic exports.
use super::Win32FileReplacer;
use crate::abi::VnStatus;
use std::io::{Read, Write};
use std::path::Path;
use vnotch_core::seam::FileReplacer;
use vnotch_core::settings::MAX_IMPORT_PAYLOAD_BYTES;

/// Reads at most the settings import limit, preserving `StreamReader` BOM support.
///
/// # Errors
/// Reports invalid encoding, excessive input or an I/O failure. Missing files return `None`.
pub fn read(path: &str) -> Result<Option<String>, VnStatus> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(VnStatus::Fail),
    };
    let mut bytes = Vec::new();
    file.take(MAX_IMPORT_PAYLOAD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| VnStatus::Fail)?;
    if bytes.len() > MAX_IMPORT_PAYLOAD_BYTES {
        return Err(VnStatus::LimitExceeded);
    }
    decode(&bytes).map(Some)
}

fn decode(bytes: &[u8]) -> Result<String, VnStatus> {
    if bytes.starts_with(&[0xff, 0xfe, 0, 0]) || bytes.starts_with(&[0, 0, 0xfe, 0xff]) {
        return decode_utf32(bytes);
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        if !bytes.len().is_multiple_of(2) {
            return Err(VnStatus::InvalidArg);
        }
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| {
                if little {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            })
            .collect();
        return String::from_utf16(&units).map_err(|_| VnStatus::InvalidArg);
    }
    String::from_utf8(
        bytes
            .strip_prefix(&[0xef, 0xbb, 0xbf])
            .unwrap_or(bytes)
            .to_vec(),
    )
    .map_err(|_| VnStatus::InvalidArg)
}

fn decode_utf32(bytes: &[u8]) -> Result<String, VnStatus> {
    let little = bytes[0] == 0xff;
    if !(bytes.len() - 4).is_multiple_of(4) {
        return Err(VnStatus::InvalidArg);
    }
    bytes[4..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| {
            char::from_u32(if little {
                u32::from_le_bytes(*b)
            } else {
                u32::from_be_bytes(*b)
            })
            .ok_or(VnStatus::InvalidArg)
        })
        .collect()
}

/// Writes an export beside a unique temporary file and atomically replaces the destination.
///
/// # Errors
/// Returns I/O failure without truncating an existing destination.
pub fn write(path: &str, json: &str) -> Result<(), VnStatus> {
    if path.trim().is_empty() || path.contains('\0') {
        return Err(VnStatus::InvalidArg);
    }
    let target = Path::new(path);
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|_| VnStatus::Fail)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = target.with_extension(format!("{}.{stamp}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|_| VnStatus::Fail)?;
        file.write_all(json.as_bytes())
            .map_err(|_| VnStatus::Fail)?;
        file.sync_all().map_err(|_| VnStatus::Fail)?;
        drop(file);
        Win32FileReplacer
            .replace_file(&temp.to_string_lossy(), path)
            .map_err(|_| VnStatus::Fail)
    })();
    let _ = std::fs::remove_file(temp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_bom_formats_and_rejects_partial_units() {
        assert_eq!(decode(b"\xef\xbb\xbf{}").unwrap(), "{}");
        assert_eq!(decode(&[0xff, 0xfe, 123, 0, 125, 0]).unwrap(), "{}");
        assert_eq!(decode(&[0, 0, 0xfe, 0xff, 0, 0, 0, 123]).unwrap(), "{");
        assert!(decode(&[0xff, 0xfe, 1]).is_err());
    }
}
