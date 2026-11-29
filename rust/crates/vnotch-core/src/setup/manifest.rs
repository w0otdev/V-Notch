//! Installation manifest (`installed-files.json` v2) validation, parsing, and SHA-256 hashing.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use serde::de::{self, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use crate::error::VnCoreError;
use crate::seam::FileReparseInspector;
use crate::security::paths::{is_reparse_point_attr, validate_delete_path};

use super::{MANIFEST_FILE_NAME, MAX_MANIFEST_BYTES, MAX_MANIFEST_ENTRIES};

const HASH_BUFFER_BYTES: usize = 16 * 1024;
const SHA256_HEX_LEN: usize = 64;

/// Single owned file record inside `installed-files.json` v2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct InstalledFile {
    /// Relative path from the installation root.
    pub path: String,
    /// 64-character hex-encoded SHA-256 digest.
    pub sha256: String,
}

/// Top-level `installed-files.json` v2 manifest document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct InstallManifest {
    /// Schema version (must be `2`).
    pub version: i32,
    /// Owned payload files.
    pub files: Vec<InstalledFile>,
}

/// Validates a UTF-8 relative path and 64-hex SHA-256 manifest entry without heap allocation.
#[must_use]
pub fn validate_manifest_entry_utf8(rel_path: &str, sha256: &str) -> bool {
    let sha_bytes = sha256.as_bytes();
    if rel_path.is_empty()
        || sha_bytes.len() != SHA256_HEX_LEN
        || !sha_bytes.iter().all(u8::is_ascii_hexdigit)
    {
        return false;
    }
    if !scan_manifest_path_utf8(rel_path) {
        return false;
    }
    !(rel_path.len() == MANIFEST_FILE_NAME.len()
        && rel_path.eq_ignore_ascii_case(MANIFEST_FILE_NAME))
}

#[inline]
fn scan_manifest_path_utf8(rel_path: &str) -> bool {
    let bytes = rel_path.as_bytes();
    let (mut i, mut seg_len, mut seg_all_dots, mut has_non_ws) = (0usize, 0usize, true, false);
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            match b {
                0 | b':' => return false,
                b'/' | b'\\' if seg_len == 0 || (seg_all_dots && seg_len <= 2) => return false,
                b'/' | b'\\' => {
                    (seg_len, seg_all_dots, has_non_ws) = (0, true, true);
                }
                _ => {
                    seg_len += 1;
                    seg_all_dots &= b == b'.';
                    has_non_ws |= !matches!(b, b' ' | b'\t'..=b'\r');
                }
            }
            i += 1;
        } else {
            let Some(ch) = rel_path[i..].chars().next() else {
                return false;
            };
            (seg_len, seg_all_dots) = (seg_len + 1, false);
            has_non_ws |= !ch.is_whitespace();
            i += ch.len_utf8();
        }
    }
    has_non_ws && seg_len > 0 && !(seg_all_dots && seg_len <= 2)
}

/// Validates a UTF-16 code-unit manifest entry matching `InstallerManifestValidation.cpp`.
#[must_use]
pub fn validate_manifest_entry_utf16(rel_path: &[u16], sha256: &[u16]) -> bool {
    if rel_path.is_empty()
        || sha256.len() != SHA256_HEX_LEN
        || !sha256.iter().copied().all(is_u16_ascii_hex)
    {
        return false;
    }

    let mut has_non_ws = false;
    for &ch in rel_path {
        if ch == 0 {
            return false;
        }
        if !is_u16_whitespace(ch) {
            has_non_ws = true;
        }
    }
    if !has_non_ws {
        return false;
    }

    if matches!(rel_path[0], 0x2F | 0x5C)
        || (rel_path.len() >= 2
            && is_u16_ascii_alpha(rel_path[0])
            && rel_path[1] == u16::from(b':'))
        || eq_u16_ascii_ignore_case(rel_path, MANIFEST_FILE_NAME.as_bytes())
    {
        return false;
    }

    validate_manifest_segments_utf16(rel_path)
}

fn validate_manifest_segments_utf16(rel_path: &[u16]) -> bool {
    let mut seg_start = 0usize;
    for i in 0..=rel_path.len() {
        let at_sep = i == rel_path.len() || rel_path[i] == 0x2F || rel_path[i] == 0x5C;
        if !at_sep {
            if rel_path[i] == u16::from(b':') {
                return false;
            }
            continue;
        }
        let seg = &rel_path[seg_start..i];
        if seg.is_empty() || seg == [u16::from(b'.')] || seg == [u16::from(b'.'), u16::from(b'.')] {
            return false;
        }
        seg_start = i + 1;
    }
    true
}

pub(crate) const fn is_u16_whitespace(ch: u16) -> bool {
    (ch >= 0x0009 && ch <= 0x000D)
        || ch == 0x0020
        || ch == 0x0085
        || ch == 0x00A0
        || ch == 0x1680
        || (ch >= 0x2000 && ch <= 0x200A)
        || ch == 0x2028
        || ch == 0x2029
        || ch == 0x202F
        || ch == 0x205F
        || ch == 0x3000
}

const fn is_u16_ascii_hex(ch: u16) -> bool {
    (ch >= b'0' as u16 && ch <= b'9' as u16)
        || (ch >= b'a' as u16 && ch <= b'f' as u16)
        || (ch >= b'A' as u16 && ch <= b'F' as u16)
}

pub(crate) const fn is_u16_ascii_alpha(ch: u16) -> bool {
    (ch >= b'a' as u16 && ch <= b'z' as u16) || (ch >= b'A' as u16 && ch <= b'Z' as u16)
}

fn eq_u16_ascii_ignore_case(lhs: &[u16], rhs_ascii: &[u8]) -> bool {
    if lhs.len() != rhs_ascii.len() {
        return false;
    }
    lhs.iter()
        .zip(rhs_ascii)
        .all(|(&a, &b)| u8::try_from(a).is_ok_and(|byte| byte.eq_ignore_ascii_case(&b)))
}

/// Parses and validates an `installed-files.json` document in a single streaming pass.
///
/// Legacy JSON arrays (`[...]`) return an empty `Vec` to preserve unverified legacy files.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if `json.len() > MAX_MANIFEST_BYTES`, or
/// [`VnCoreError::InvalidArg`] on malformed JSON, wrong version, or invalid entries.
pub fn parse_manifest_str(json: &str) -> Result<Vec<InstalledFile>, VnCoreError> {
    if json.len() > MAX_MANIFEST_BYTES {
        return Err(VnCoreError::LimitExceeded(
            "Installation manifest is too large.",
        ));
    }
    let mut deserializer = serde_json::Deserializer::from_str(json);
    let parsed = deserializer
        .deserialize_any(ManifestDocVisitor)
        .map_err(|err| VnCoreError::InvalidArg(classify_manifest_de_error(&err.to_string())))?;
    deserializer
        .end()
        .map_err(|_| VnCoreError::InvalidArg("Invalid installation manifest."))?;
    Ok(parsed)
}

fn classify_manifest_de_error(msg: &str) -> &'static str {
    if msg.contains("Invalid installation manifest entry.") {
        "Invalid installation manifest entry."
    } else {
        "Invalid installation manifest."
    }
}

struct ManifestDocVisitor;

impl<'de> Visitor<'de> for ManifestDocVisitor {
    type Value = Vec<InstalledFile>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("v2 install manifest object or legacy array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        // Legacy paths-only array manifests cannot prove ownership; retain files until upgraded.
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Vec::new())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut version: Option<i32> = None;
        let mut files: Option<Vec<InstalledFile>> = None;

        while let Some(key) = map.next_key::<&str>()? {
            match key {
                "Version" => {
                    let parsed: i64 = map.next_value()?;
                    if parsed != 2 {
                        return Err(de::Error::custom("Invalid installation manifest."));
                    }
                    version = Some(2);
                }
                "Files" => {
                    files = Some(map.next_value_seed(FilesArraySeed)?);
                }
                _ => {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
            }
        }

        match (version, files) {
            (Some(2), Some(list)) => Ok(list),
            _ => Err(de::Error::custom("Invalid installation manifest.")),
        }
    }
}

struct FilesArraySeed;

impl<'de> de::DeserializeSeed<'de> for FilesArraySeed {
    type Value = Vec<InstalledFile>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_seq(FilesArrayVisitor)
    }
}

struct FilesArrayVisitor;

impl<'de> Visitor<'de> for FilesArrayVisitor {
    type Value = Vec<InstalledFile>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("array of installed file entries")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let cap = seq.size_hint().unwrap_or(0).min(MAX_MANIFEST_ENTRIES);
        let mut entries = Vec::with_capacity(cap);
        while let Some(entry) = seq.next_element_seed(EntrySeed)? {
            if entries.len() >= MAX_MANIFEST_ENTRIES {
                return Err(de::Error::custom("Invalid installation manifest."));
            }
            entries.push(entry);
        }
        Ok(entries)
    }
}

struct EntrySeed;

impl<'de> de::DeserializeSeed<'de> for EntrySeed {
    type Value = InstalledFile;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(EntryVisitor)
    }
}

struct EntryVisitor;

impl<'de> Visitor<'de> for EntryVisitor {
    type Value = InstalledFile;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("installed file entry object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut path: Option<String> = None;
        let mut sha256: Option<String> = None;
        while let Some(key) = map.next_key::<&str>()? {
            match key {
                "Path" => path = Some(map.next_value()?),
                "Sha256" => sha256 = Some(map.next_value()?),
                _ => {
                    let _ = map.next_value::<IgnoredAny>()?;
                }
            }
        }
        let (Some(p), Some(s)) = (path, sha256) else {
            return Err(de::Error::custom("Invalid installation manifest entry."));
        };
        if !validate_manifest_entry_utf8(&p, &s) {
            return Err(de::Error::custom("Invalid installation manifest entry."));
        }
        Ok(InstalledFile { path: p, sha256: s })
    }
}

/// Reads and validates `installed-files.json` inside `dir` (missing manifest returns `Ok(Vec::new())`).
///
/// # Errors
/// Returns [`VnCoreError`] if path safety, file size, JSON schema, or entry path safety fails.
pub fn read_manifest_from_dir(
    dir: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<Vec<InstalledFile>, VnCoreError> {
    let manifest_path = dir.join(MANIFEST_FILE_NAME);
    validate_delete_path(&manifest_path, &[], inspector)?;
    let meta = match fs::metadata(&manifest_path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(VnCoreError::Failure(err.to_string())),
    };
    if meta.len() > MAX_MANIFEST_BYTES as u64 {
        return Err(VnCoreError::LimitExceeded(
            "Installation manifest is too large.",
        ));
    }
    let raw =
        fs::read_to_string(&manifest_path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let entries = parse_manifest_str(&raw)?;
    let mut checked_dirs: HashSet<&str> = HashSet::new();
    for entry in &entries {
        validate_relative_ancestors_cached(dir, &entry.path, &mut checked_dirs, inspector)?;
        if let Some(meta) = inspector.inspect_entry(&dir.join(&entry.path))?
            && is_reparse_point_attr(meta.attributes)
        {
            return Err(VnCoreError::Failure(
                "refusing deletion through reparse point or symlink".to_owned(),
            ));
        }
    }
    Ok(entries)
}

fn validate_relative_ancestors_cached<'a>(
    root: &Path,
    rel_path: &'a str,
    checked_dirs: &mut HashSet<&'a str>,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    for (idx, b) in rel_path.bytes().enumerate() {
        if matches!(b, b'/' | b'\\') {
            let prefix = &rel_path[..idx];
            if checked_dirs.insert(prefix)
                && let Some(meta) = inspector.inspect_entry(&root.join(prefix))?
                && is_reparse_point_attr(meta.attributes)
            {
                return Err(VnCoreError::Failure(
                    "refusing deletion through reparse point or symlink".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

/// Computes the uppercase 64-hex SHA-256 digest of `path` after validating path safety.
///
/// # Errors
/// Returns [`VnCoreError`] if path validation or file I/O fails.
pub fn hash_file_sha256_upper(
    path: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<String, VnCoreError> {
    validate_delete_path(path, &[], inspector)?;
    let mut file = File::open(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    hash_reader_sha256_upper(&mut file)
}

/// Computes an uppercase 64-hex SHA-256 digest from an arbitrary reader.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on read failure.
pub fn hash_reader_sha256_upper<R: Read>(reader: &mut R) -> Result<String, VnCoreError> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; HASH_BUFFER_BYTES];
    loop {
        let read = reader
            .read(&mut buf)
            .map_err(|e| VnCoreError::Failure(e.to_string()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(encode_upper_hex(&hasher.finalize()))
}

/// Encodes a 32-byte digest into a 64-character uppercase hex `String`.
#[must_use]
pub fn encode_upper_hex(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(digest.len() * 2);
    for &byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0F)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const VALID_SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn validates_utf8_and_utf16_manifest_entries_identically() {
        let cases = [
            ("V-Notch.exe", VALID_SHA, true),
            ("sub/app.dll", VALID_SHA, true),
            (".hidden", VALID_SHA, true),
            ("../escape.dll", VALID_SHA, false),
            ("installed-files.json", VALID_SHA, false),
            ("sub/file:stream", VALID_SHA, false),
            ("sub/", VALID_SHA, false),
            ("V-Notch.exe", "bad", false),
        ];
        for (path, sha, expected) in cases {
            assert_eq!(validate_manifest_entry_utf8(path, sha), expected, "{path}");
            let u16_path: Vec<u16> = path.encode_utf16().collect();
            let u16_sha: Vec<u16> = sha.encode_utf16().collect();
            assert_eq!(
                validate_manifest_entry_utf16(&u16_path, &u16_sha),
                expected,
                "{path}"
            );
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn enforces_manifest_100k_entry_and_16mib_caps() {
        let mut s = String::from("{\"Version\":2,\"Files\":[");
        for i in 0..=MAX_MANIFEST_ENTRIES {
            if i > 0 {
                s.push(',');
            }
            s.push_str("{}");
        }
        s.push_str("]}");
        assert!(parse_manifest_str(&s).is_err());

        let big = " ".repeat(MAX_MANIFEST_BYTES + 1);
        assert!(matches!(
            parse_manifest_str(&big),
            Err(VnCoreError::LimitExceeded(_))
        ));
    }

    proptest! {
        #![proptest_config(crate::setup::miri_safe_proptest_config())]

        #[test]
        fn proptest_utf8_and_utf16_validation_agree_and_never_panic(
            rel in "\\PC{0,96}",
            sha in "[0-9a-fA-FgG]{0,70}",
        ) {
            let u8_ok = validate_manifest_entry_utf8(&rel, &sha);
            let u16_rel: Vec<u16> = rel.encode_utf16().collect();
            let u16_sha: Vec<u16> = sha.encode_utf16().collect();
            let u16_ok = validate_manifest_entry_utf16(&u16_rel, &u16_sha);
            prop_assert_eq!(u8_ok, u16_ok);
        }
    }
}
