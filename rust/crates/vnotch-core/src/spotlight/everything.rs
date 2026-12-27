//! Everything IPC query packing, binary reply parsing, and item classification/scoring.

use crate::error::VnCoreError;

use super::catalog::SpotlightResultKind;
use super::ranker::is_executable_extension;

/// Maximum items parsed from an Everything `WM_COPYDATA` reply.
pub const EVERYTHING_MAX_PARSED_ITEMS: usize = 512;
/// `EVERYTHING_IPC_MATCHPATH` search flag.
pub const EVERYTHING_IPC_MATCHPATH: u32 = 0x0000_0004;
/// Byte size of `EVERYTHING_IPC_LIST2` header.
pub const EVERYTHING_LIST_HEADER_BYTES: usize = 28;
/// Byte offset of `numitems` in `EVERYTHING_IPC_LIST2`.
pub const EVERYTHING_LIST_NUM_ITEMS_OFFSET: usize = 20;
/// Byte size of `EVERYTHING_IPC_ITEM2`.
pub const EVERYTHING_ITEM_BYTES: usize = 12;
/// Folder flag in `EVERYTHING_IPC_ITEM2::flags`.
pub const EVERYTHING_ITEM_FOLDER_FLAG: i32 = 0x0000_0001;
/// Byte size of `EVERYTHING_IPC_QUERY2` header.
pub const EVERYTHING_QUERY_HEADER_BYTES: usize = 20;

/// Single parsed item from an Everything binary IPC reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EverythingReplyRow {
    /// File or directory name.
    pub name: String,
    /// Parent directory path.
    pub parent: String,
    /// Whether the entry is a directory.
    pub is_folder: bool,
}

/// Extracted byte/UTF-16 offsets for one item in a raw Everything reply buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EverythingReplyItemOffsets {
    /// Byte offset of UTF-16LE name.
    pub name_offset: i32,
    /// UTF-16 code unit count of name (excluding NUL).
    pub name_len: i32,
    /// Byte offset of UTF-16LE parent path.
    pub path_offset: i32,
    /// UTF-16 code unit count of parent path (excluding NUL).
    pub path_len: i32,
    /// Non-zero when item is a folder.
    pub is_folder: u8,
}

/// Computes `(max_results, search_flags)` for an Everything query.
#[must_use]
pub fn compute_everything_search_params(query: &str, limit: i32) -> (i32, u32) {
    let max_results = limit.saturating_mul(8).clamp(100, 512);
    let flags = if query.contains(['\\', '/']) {
        EVERYTHING_IPC_MATCHPATH
    } else {
        0
    };
    (max_results, flags)
}

/// Classifies an Everything entry into `Folder`, `Application`, or `File`.
#[must_use]
pub fn classify_everything_item_kind(is_folder: bool, ext: &str) -> SpotlightResultKind {
    if is_folder {
        SpotlightResultKind::Folder
    } else if is_executable_extension(ext) {
        SpotlightResultKind::Application
    } else {
        SpotlightResultKind::File
    }
}

/// Computes the final Everything item score, applying the length-based floor when `ranker_score <= 0`.
#[must_use]
pub fn compute_everything_final_score(ranker_score: f64, title_len: i32) -> f64 {
    if ranker_score > 0.0 {
        return ranker_score;
    }
    f64::from(260i32.saturating_sub(title_len).max(120))
}

/// Header parameters for [`pack_everything_ipc_query_u16`] and [`pack_everything_ipc_query_vec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EverythingIpcQueryHeader {
    /// Reply `HWND` receiving `WM_COPYDATA`.
    pub reply_hwnd: i64,
    /// Per-query correlation nonce.
    pub query_id: u32,
    /// Everything search flags (`EVERYTHING_IPC_MATCHPATH`, etc.).
    pub search_flags: u32,
    /// Maximum result count requested.
    pub max_results: i32,
}

/// Packs an `EVERYTHING_IPC_QUERY2` header + NUL-terminated UTF-16LE query into `out_buf`.
///
/// # Errors
/// Returns `VnCoreError::BufferTooSmall` if `out_buf` is smaller than required.
pub fn pack_everything_ipc_query_u16(
    header: EverythingIpcQueryHeader,
    query_utf16: &[u16],
    out_buf: &mut [u8],
) -> Result<usize, VnCoreError> {
    let string_bytes = query_utf16
        .len()
        .checked_add(1)
        .and_then(|u| u.checked_mul(2))
        .ok_or(VnCoreError::InvalidArg("query length overflow"))?;
    let total_bytes = EVERYTHING_QUERY_HEADER_BYTES
        .checked_add(string_bytes)
        .ok_or(VnCoreError::InvalidArg("packet length overflow"))?;
    let required =
        u32::try_from(total_bytes).map_err(|_| VnCoreError::InvalidArg("packet exceeds u32"))?;
    if out_buf.len() < total_bytes {
        return Err(VnCoreError::BufferTooSmall { required });
    }

    let hwnd_low = u32::try_from(header.reply_hwnd.cast_unsigned() & 0xFFFF_FFFF).unwrap_or(0);
    out_buf[0..4].copy_from_slice(&hwnd_low.to_le_bytes());
    out_buf[4..8].copy_from_slice(&header.query_id.to_le_bytes());
    out_buf[8..12].copy_from_slice(&header.search_flags.to_le_bytes());
    out_buf[12..16].copy_from_slice(&0i32.to_le_bytes());
    out_buf[16..20].copy_from_slice(&header.max_results.to_le_bytes());

    let mut pos = EVERYTHING_QUERY_HEADER_BYTES;
    for &unit in query_utf16 {
        out_buf[pos..pos + 2].copy_from_slice(&unit.to_le_bytes());
        pos += 2;
    }
    out_buf[pos..pos + 2].copy_from_slice(&0u16.to_le_bytes());
    Ok(total_bytes)
}

/// Packs a UTF-8 query string into an `EVERYTHING_IPC_QUERY2` packet.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` on overflow.
pub fn pack_everything_ipc_query_vec(
    header: EverythingIpcQueryHeader,
    query: &str,
) -> Result<Vec<u8>, VnCoreError> {
    let units: Vec<u16> = query.encode_utf16().collect();
    let total = EVERYTHING_QUERY_HEADER_BYTES + (units.len() + 1) * 2;
    let mut buf = vec![0u8; total];
    let _ = pack_everything_ipc_query_u16(header, &units, &mut buf)?;
    Ok(buf)
}

/// Reads and bounds-clamps the item count from a raw `EVERYTHING_IPC_LIST2` buffer.
#[must_use]
pub fn read_reply_item_count(bytes: &[u8]) -> usize {
    if bytes.len() < EVERYTHING_LIST_HEADER_BYTES {
        return 0;
    }
    let raw = i32::from_le_bytes([
        bytes[EVERYTHING_LIST_NUM_ITEMS_OFFSET],
        bytes[EVERYTHING_LIST_NUM_ITEMS_OFFSET + 1],
        bytes[EVERYTHING_LIST_NUM_ITEMS_OFFSET + 2],
        bytes[EVERYTHING_LIST_NUM_ITEMS_OFFSET + 3],
    ]);
    let clamped = usize::try_from(raw.max(0))
        .unwrap_or(0)
        .min(EVERYTHING_MAX_PARSED_ITEMS);
    let max_by_bytes = (bytes.len() - EVERYTHING_LIST_HEADER_BYTES) / EVERYTHING_ITEM_BYTES;
    clamped.min(max_by_bytes)
}

/// Extracts bounded UTF-16 offsets for item `index` inside a raw `EVERYTHING_IPC_LIST2` buffer.
#[must_use]
pub fn extract_reply_item_offsets(bytes: &[u8], index: usize) -> EverythingReplyItemOffsets {
    let Some((flags, name_offset, path_offset)) = parse_item_record(bytes, index) else {
        return EverythingReplyItemOffsets::default();
    };
    let Ok(name_off_usize) = usize::try_from(name_offset) else {
        return EverythingReplyItemOffsets::default();
    };
    let Ok(path_off_usize) = usize::try_from(path_offset) else {
        return EverythingReplyItemOffsets::default();
    };
    if name_off_usize >= bytes.len() || path_off_usize >= bytes.len() {
        return EverythingReplyItemOffsets::default();
    }
    let name_len = parse_bounded_utf16_len(bytes, name_off_usize);
    if name_len <= 0 {
        return EverythingReplyItemOffsets::default();
    }
    let path_len = parse_bounded_utf16_len(bytes, path_off_usize);
    EverythingReplyItemOffsets {
        name_offset,
        name_len,
        path_offset,
        path_len,
        is_folder: u8::from((flags & EVERYTHING_ITEM_FOLDER_FLAG) != 0),
    }
}

fn parse_item_record(bytes: &[u8], index: usize) -> Option<(i32, i32, i32)> {
    if index >= EVERYTHING_MAX_PARSED_ITEMS {
        return None;
    }
    let item_offset = index
        .checked_mul(EVERYTHING_ITEM_BYTES)
        .and_then(|o| EVERYTHING_LIST_HEADER_BYTES.checked_add(o))?;
    let item = bytes.get(item_offset..item_offset + EVERYTHING_ITEM_BYTES)?;
    Some((
        i32::from_le_bytes([item[0], item[1], item[2], item[3]]),
        i32::from_le_bytes([item[4], item[5], item[6], item[7]]),
        i32::from_le_bytes([item[8], item[9], item[10], item[11]]),
    ))
}

/// Single-pass bounds-checked parser decoding an entire `EVERYTHING_IPC_LIST2` buffer.
#[must_use]
pub fn parse_everything_reply_bytes(bytes: &[u8]) -> Vec<EverythingReplyRow> {
    let count = read_reply_item_count(bytes);
    if count == 0 {
        return Vec::new();
    }
    let mut rows = Vec::with_capacity(count);
    let mut scratch = Vec::<u16>::with_capacity(128);
    for idx in 0..count {
        let Some((flags, name_offset, path_offset)) = parse_item_record(bytes, idx) else {
            continue;
        };
        let Ok(name_off) = usize::try_from(name_offset) else {
            continue;
        };
        let Ok(path_off) = usize::try_from(path_offset) else {
            continue;
        };
        if name_off >= bytes.len() || path_off >= bytes.len() {
            continue;
        }
        let Some(name) = decode_nul_utf16_single_pass(bytes, name_off, &mut scratch) else {
            continue;
        };
        let parent =
            decode_nul_utf16_single_pass(bytes, path_off, &mut scratch).unwrap_or_default();
        rows.push(EverythingReplyRow {
            name,
            parent,
            is_folder: (flags & EVERYTHING_ITEM_FOLDER_FLAG) != 0,
        });
    }
    rows
}

fn decode_nul_utf16_slow_tail(
    ascii_prefix: &[u8],
    rem_pairs: &[[u8; 2]],
    scratch: &mut Vec<u16>,
) -> Option<String> {
    let mut out = String::with_capacity(ascii_prefix.len() + 64);
    if let Ok(prefix) = std::str::from_utf8(ascii_prefix) {
        out.push_str(prefix);
    }
    scratch.clear();
    for &rem in rem_pairs {
        if rem == [0, 0] {
            break;
        }
        scratch.push(u16::from_le_bytes(rem));
    }
    for ch in char::decode_utf16(scratch.iter().copied()) {
        out.push(ch.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    (!out.is_empty()).then_some(out)
}

fn decode_nul_utf16_single_pass(
    bytes: &[u8],
    offset: usize,
    scratch: &mut Vec<u16>,
) -> Option<String> {
    let max_units = (bytes.len().saturating_sub(offset)) / 2;
    let (pairs, _) = bytes[offset..offset + max_units * 2].as_chunks::<2>();
    let mut ascii_buf = [0u8; 256];
    let mut ascii_len = 0usize;

    for (idx, &pair) in pairs.iter().enumerate() {
        if pair == [0, 0] {
            return (idx > 0)
                .then(|| {
                    std::str::from_utf8(&ascii_buf[..ascii_len])
                        .ok()
                        .map(str::to_owned)
                })
                .flatten();
        }
        if pair[1] == 0 && pair[0] < 0x80 && ascii_len < ascii_buf.len() {
            ascii_buf[ascii_len] = pair[0];
            ascii_len += 1;
        } else {
            return decode_nul_utf16_slow_tail(&ascii_buf[..ascii_len], &pairs[idx..], scratch);
        }
    }
    (ascii_len > 0)
        .then(|| {
            std::str::from_utf8(&ascii_buf[..ascii_len])
                .ok()
                .map(str::to_owned)
        })
        .flatten()
}

fn parse_bounded_utf16_len(bytes: &[u8], offset: usize) -> i32 {
    if offset >= bytes.len() {
        return 0;
    }
    let max_chars = (bytes.len() - offset) / 2;
    let mut count = 0usize;
    let (chunks, _) = bytes[offset..offset + max_chars * 2].as_chunks::<2>();
    for chunk in chunks {
        if *chunk == [0, 0] {
            break;
        }
        count += 1;
    }
    i32::try_from(count).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn everything_pack_and_parse_roundtrip() {
        let pkt = pack_everything_ipc_query_vec(
            EverythingIpcQueryHeader {
                reply_hwnd: 1234,
                query_id: 99,
                search_flags: 4,
                max_results: 100,
            },
            "budget",
        )
        .unwrap();
        assert_eq!(i32::from_le_bytes(pkt[0..4].try_into().unwrap()), 1234);
        assert_eq!(i32::from_le_bytes(pkt[4..8].try_into().unwrap()), 99);
        assert_eq!(i32::from_le_bytes(pkt[8..12].try_into().unwrap()), 4);
        assert_eq!(i32::from_le_bytes(pkt[16..20].try_into().unwrap()), 100);
        assert_eq!(pkt.len(), 20 + 7 * 2);

        assert!((compute_everything_final_score(0.0, 10) - 250.0).abs() < 1e-9);
        assert!((compute_everything_final_score(950.0, 10) - 950.0).abs() < 1e-9);
    }

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]
        #[test]
        fn parse_reply_never_panics_on_arbitrary_bytes(data in proptest::collection::vec(any::<u8>(), 0..512)) {
            let rows = parse_everything_reply_bytes(&data);
            prop_assert!(rows.len() <= EVERYTHING_MAX_PARSED_ITEMS);
        }
    }
}
