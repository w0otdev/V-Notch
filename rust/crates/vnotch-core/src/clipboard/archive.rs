//! Pure-Rust bounded ZIP directory packing (`zip 9.9` + `flate2`) and Zip-slip safe extraction.

use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime as ZipDateTime, ZipArchive, ZipWriter};

use crate::error::VnCoreError;
use crate::seam::FileReparseInspector;
use crate::security::paths::has_blocked_reparse_point;

use super::blob::copy_stream_bounded;
use super::model::{DEFAULT_MAX_ARCHIVE_EXTRACT_BYTES, DEFAULT_MAX_IMPORT_CONTENTS};
use super::ssrf::is_blocked_device_path;

/// `Write` adapter that feeds every written byte into a `Sha256` digest while counting bytes.
pub struct HashingWriter<'a, W: Write> {
    inner: &'a mut W,
    hasher: Sha256,
    bytes_written: u64,
}

impl<'a, W: Write> HashingWriter<'a, W> {
    /// Wraps `inner` to hash and count all bytes written.
    #[must_use]
    pub fn new(inner: &'a mut W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            bytes_written: 0,
        }
    }

    /// Returns total bytes written so far.
    #[must_use]
    pub const fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Consumes the writer and returns the SHA-256 digest.
    #[must_use]
    pub fn finalize_hash(self) -> [u8; 32] {
        self.hasher.finalize().into()
    }
}

impl<W: Write> Write for HashingWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        self.bytes_written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Input parameters for [`validate_archive_extract_step`].
#[derive(Debug, Clone, Copy)]
pub struct ArchiveStepInput<'a> {
    /// Zero-based entry index inside archive.
    pub entry_index: i32,
    /// Maximum allowed entries.
    pub max_entries: i32,
    /// Uncompressed entry byte length declared in header.
    pub declared_length: i64,
    /// Total bytes already extracted.
    pub accumulated_bytes: i64,
    /// Maximum total extracted byte budget.
    pub max_total_bytes: i64,
    /// Normalized root destination directory prefix.
    pub root_prefix: &'a str,
    /// Candidate resolved output path.
    pub resolved_path: &'a str,
}

/// Validates a single ZIP extraction step against entry quota, byte quota, Zip-slip, and DOS names.
#[must_use]
pub fn validate_archive_extract_step(input: ArchiveStepInput<'_>) -> bool {
    if input.entry_index < 0
        || input.max_entries <= 0
        || input.entry_index >= input.max_entries
        || input.declared_length < 0
        || input.accumulated_bytes < 0
        || input.max_total_bytes <= 0
        || input.accumulated_bytes > input.max_total_bytes
        || input.declared_length > input.max_total_bytes - input.accumulated_bytes
    {
        return false;
    }
    if !validate_root_and_resolved_bounds(input.root_prefix, input.resolved_path) {
        return false;
    }
    let rel = extract_relative_slice(input.root_prefix, input.resolved_path);
    validate_relative_archive_path(rel)
}

fn validate_root_and_resolved_bounds(root_prefix: &str, resolved_path: &str) -> bool {
    if root_prefix.is_empty()
        || resolved_path.len() <= root_prefix.len()
        || root_prefix.contains('\0')
        || resolved_path.contains('\0')
    {
        return false;
    }
    if root_prefix.contains(':') {
        let b = root_prefix.as_bytes();
        let valid_drive = b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/')
            && !root_prefix[2..].contains(':');
        if !valid_drive {
            return false;
        }
    }
    if !resolved_path.is_char_boundary(root_prefix.len())
        || !resolved_path[..root_prefix.len()].eq_ignore_ascii_case(root_prefix)
    {
        return false;
    }
    root_prefix.ends_with(['\\', '/'])
        || resolved_path[root_prefix.len()..].starts_with(['\\', '/'])
}

fn extract_relative_slice<'a>(root_prefix: &str, resolved_path: &'a str) -> &'a str {
    let mut rel = &resolved_path[root_prefix.len()..];
    if !root_prefix.ends_with(['\\', '/']) && rel.starts_with(['\\', '/']) {
        rel = &rel[1..];
    }
    rel.trim_end_matches(['\\', '/'])
}

fn validate_relative_archive_path(rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with(['\\', '/']) || rel.ends_with(['\\', '/']) {
        return false;
    }
    if rel
        .chars()
        .any(|c| (c as u32) < 32 || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }
    for seg in rel.split(['\\', '/']) {
        if !is_valid_relative_segment(seg) {
            return false;
        }
    }
    true
}

fn is_valid_relative_segment(seg: &str) -> bool {
    if seg.is_empty() || seg.ends_with([' ', '.']) {
        return false;
    }
    !is_blocked_device_path(seg)
}

/// Deterministic directory child metadata returned by directory walks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedEntry {
    /// Absolute path on disk.
    pub path: PathBuf,
    /// Relative path using `/` separators.
    pub relative_name: String,
    /// True if directory.
    pub is_dir: bool,
    /// File byte size (`0` for directories).
    pub size: u64,
    /// Modified UNIX timestamp seconds.
    pub modified_unix_secs: i64,
}

/// Packs `entries` (from a validated directory walk) into an uncompressed `Stored` ZIP stream.
///
/// # Errors
/// Returns [`VnCoreError`] on quota overflow, ZIP write error, or file read failure.
pub fn pack_directory_entries<W: Write + ?Sized>(
    entries: &[ScannedEntry],
    output: &mut W,
    max_allowed_bytes: u64,
) -> Result<u64, VnCoreError> {
    let mut writer = ZipWriter::new_stream(output);
    let mut total_file_bytes = 0u64;
    for item in entries {
        total_file_bytes =
            pack_single_entry(&mut writer, item, total_file_bytes, max_allowed_bytes)?;
    }
    writer
        .finish()
        .map_err(|e| VnCoreError::Failure(format!("zip finish: {e}")))?;
    Ok(total_file_bytes)
}

fn pack_single_entry<W: Write + Seek>(
    writer: &mut ZipWriter<W>,
    item: &ScannedEntry,
    total_file_bytes: u64,
    max_allowed_bytes: u64,
) -> Result<u64, VnCoreError> {
    let opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(unix_secs_to_zip_datetime(item.modified_unix_secs));
    if item.is_dir {
        let dir_name = if item.relative_name.ends_with('/') {
            item.relative_name.clone()
        } else {
            format!("{}/", item.relative_name)
        };
        writer
            .add_directory(&dir_name, opts)
            .map_err(|e| VnCoreError::Failure(format!("zip add dir: {e}")))?;
        return Ok(total_file_bytes);
    }
    let remaining = max_allowed_bytes.saturating_sub(total_file_bytes);
    if item.size > remaining {
        return Err(VnCoreError::LimitExceeded(
            "directory import exceeds size limit",
        ));
    }
    writer
        .start_file(&item.relative_name, opts)
        .map_err(|e| VnCoreError::Failure(format!("zip start file: {e}")))?;
    let mut src =
        File::open(&item.path).map_err(|e| VnCoreError::Failure(format!("open zip src: {e}")))?;
    let copied = copy_stream_bounded(&mut src, writer, remaining)?;
    total_file_bytes
        .checked_add(copied)
        .ok_or(VnCoreError::LimitExceeded("archive size overflow"))
}

/// Extracts a ZIP archive into `destination` enforcing Zip-slip, DOS names, entry count, and byte limits.
///
/// # Errors
/// Returns [`VnCoreError`] on unsafe path, quota exceeded, or I/O error.
pub fn extract_archive_directory<R: Read + Seek>(
    input: R,
    destination: &Path,
    max_total_bytes: i64,
    max_entries: i32,
) -> Result<i64, VnCoreError> {
    extract_archive_directory_with_reparse(input, destination, (max_total_bytes, max_entries), None)
}

/// Extracts a ZIP archive while rejecting blocked reparse points in the destination tree.
///
/// # Errors
/// Returns [`VnCoreError`] on unsafe path, reparse point, quota exceeded, or I/O error.
pub fn extract_archive_directory_with_reparse<R: Read + Seek>(
    input: R,
    destination: &Path,
    (max_total_bytes, max_entries): (i64, i32),
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<i64, VnCoreError> {
    reject_blocked_reparse_points(destination, reparse)?;
    fs::create_dir_all(destination)
        .map_err(|e| VnCoreError::Failure(format!("create extract dir: {e}")))?;
    let abs_dest = normalize_dest_prefix(destination)?;
    let root_prefix = format!(
        "{}\\",
        abs_dest.to_string_lossy().trim_end_matches(['\\', '/'])
    );
    let mut archive =
        ZipArchive::new(input).map_err(|e| VnCoreError::Failure(format!("open zip: {e}")))?;
    let mut total_bytes = 0i64;
    let ctx = ExtractContext {
        abs_dest: &abs_dest,
        root_prefix: &root_prefix,
        max_total_bytes,
        max_entries,
        reparse,
    };
    for idx in 0..archive.len() {
        total_bytes = extract_archive_entry(&mut archive, idx, &ctx, total_bytes)?;
    }
    Ok(total_bytes)
}

struct ExtractContext<'a> {
    abs_dest: &'a Path,
    root_prefix: &'a str,
    max_total_bytes: i64,
    max_entries: i32,
    reparse: Option<&'a dyn FileReparseInspector>,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Internal ZipArchive extraction loop; indices and limits fit in i32/i64"
)]
fn extract_archive_entry<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    idx: usize,
    ctx: &ExtractContext<'_>,
    total_bytes: i64,
) -> Result<i64, VnCoreError> {
    let mut entry = archive
        .by_index(idx)
        .map_err(|e| VnCoreError::Failure(format!("read zip entry: {e}")))?;
    let raw_name = entry
        .name()
        .map_err(|_| VnCoreError::InvalidArg("archive contains invalid UTF-8 entry name"))?
        .into_owned();
    let resolved = resolve_and_validate_entry(ctx, idx, &raw_name, (entry.size(), total_bytes))?;
    reject_blocked_reparse_points(&resolved, ctx.reparse)?;
    let mtime = entry.last_modified().and_then(zip_datetime_to_system_time);
    if entry.is_dir() || raw_name.ends_with(['/', '\\']) {
        fs::create_dir_all(&resolved)
            .map_err(|e| VnCoreError::Failure(format!("mkdir extract: {e}")))?;
        return Ok(total_bytes);
    }
    copy_archive_file_entry(
        &mut entry,
        &resolved,
        mtime,
        (ctx.max_total_bytes, total_bytes),
    )
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Internal ZipArchive extraction validation; indices and sizes fit in i32/i64"
)]
fn resolve_and_validate_entry(
    ctx: &ExtractContext<'_>,
    idx: usize,
    raw_name: &str,
    size_and_total: (u64, i64),
) -> Result<PathBuf, VnCoreError> {
    let (entry_size, total_bytes) = size_and_total;
    let trimmed = raw_name.trim_end_matches(['/', '\\']);
    if raw_name.contains(':')
        || raw_name.contains('\0')
        || trimmed.is_empty()
        || trimmed.ends_with(['.', ' '])
    {
        return Err(VnCoreError::InvalidArg("archive contains unsafe path"));
    }
    let resolved = resolve_zip_target(ctx.abs_dest, raw_name)?;
    let resolved_str = resolved.to_string_lossy();
    if !validate_archive_extract_step(ArchiveStepInput {
        entry_index: idx as i32,
        max_entries: ctx.max_entries,
        declared_length: i64::try_from(entry_size).unwrap_or(i64::MAX),
        accumulated_bytes: total_bytes,
        max_total_bytes: ctx.max_total_bytes,
        root_prefix: ctx.root_prefix,
        resolved_path: &resolved_str,
    }) {
        return Err(VnCoreError::LimitExceeded(
            "invalid archive path or extraction quota exceeded",
        ));
    }
    Ok(resolved)
}

fn copy_archive_file_entry<R: Read>(
    entry: &mut R,
    resolved: &Path,
    mtime: Option<std::time::SystemTime>,
    bounds: (i64, i64),
) -> Result<i64, VnCoreError> {
    let (max_total_bytes, total_bytes) = bounds;
    if let Some(parent) = resolved.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| VnCoreError::Failure(format!("mkdir extract parent: {e}")))?;
    }
    let mut out = File::create(resolved)
        .map_err(|e| VnCoreError::Failure(format!("create extract file: {e}")))?;
    let remaining = u64::try_from((max_total_bytes - total_bytes).max(0)).unwrap_or(0);
    let written = copy_stream_bounded(entry, &mut out, remaining)?;
    let _ = out.flush();
    if let Some(ts) = mtime {
        let _ = out.set_modified(ts);
    }
    Ok(total_bytes + i64::try_from(written).unwrap_or(i64::MAX))
}

fn reject_blocked_reparse_points(
    path: &Path,
    reparse: Option<&dyn FileReparseInspector>,
) -> Result<(), VnCoreError> {
    if let Some(inspector) = reparse
        && has_blocked_reparse_point(path, inspector)?
    {
        return Err(VnCoreError::InvalidArg(
            "archive destination contains a blocked reparse point",
        ));
    }
    Ok(())
}

fn zip_datetime_to_system_time(dt: ZipDateTime) -> Option<std::time::SystemTime> {
    let y = i64::from(dt.year()) - i64::from(dt.month() <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(dt.month());
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(dt.day()) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400
        + i64::from(dt.hour()) * 3600
        + i64::from(dt.minute()) * 60
        + i64::from(dt.second());
    u64::try_from(secs)
        .ok()
        .map(|s| UNIX_EPOCH + std::time::Duration::from_secs(s))
}

/// Default extraction limits wrapper.
///
/// # Errors
/// Returns [`VnCoreError`] on unsafe path, quota exceeded, or I/O error.
pub fn extract_archive_directory_default<R: Read + Seek>(
    input: R,
    destination: &Path,
) -> Result<i64, VnCoreError> {
    extract_archive_directory(
        input,
        destination,
        DEFAULT_MAX_ARCHIVE_EXTRACT_BYTES,
        DEFAULT_MAX_IMPORT_CONTENTS,
    )
}

/// Computes `(modified_unix_secs)` from [`std::fs::Metadata`].
#[must_use]
#[allow(clippy::cast_possible_wrap, reason = "Unix timestamps fit in i64")]
pub fn metadata_modified_unix_secs(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn unix_secs_to_zip_datetime(unix_secs: i64) -> ZipDateTime {
    let ticks = unix_secs.saturating_mul(10_000_000) + 621_355_968_000_000_000;
    let iso = super::model::UtcTicks(ticks).to_iso_string();
    let y: u16 = iso[0..4].parse().unwrap_or(1980);
    let m: u8 = iso[5..7].parse().unwrap_or(1);
    let d: u8 = iso[8..10].parse().unwrap_or(1);
    let hh: u8 = iso[11..13].parse().unwrap_or(0);
    let mm: u8 = iso[14..16].parse().unwrap_or(0);
    let ss: u8 = iso[17..19].parse().unwrap_or(0);
    if !(1980..=2107).contains(&y) {
        return ZipDateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).unwrap_or_default();
    }
    ZipDateTime::from_date_and_time(y, m, d, hh, mm, ss).unwrap_or_default()
}

fn normalize_dest_prefix(dest: &Path) -> Result<PathBuf, VnCoreError> {
    let abs = if dest.is_absolute() {
        dest.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| VnCoreError::Failure(format!("cwd failed: {e}")))?
            .join(dest)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(VnCoreError::InvalidArg("destination escapes root"));
                }
            }
            _ => out.push(comp.as_os_str()),
        }
    }
    Ok(out)
}

fn resolve_zip_target(abs_dest: &Path, entry_name: &str) -> Result<PathBuf, VnCoreError> {
    let mut out = abs_dest.to_path_buf();
    for part in entry_name.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(VnCoreError::InvalidArg("archive path contains '..'"));
        }
        out.push(part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn archive_step_validation() {
        let step = |resolved_path| {
            validate_archive_extract_step(ArchiveStepInput {
                entry_index: 0,
                max_entries: 10,
                declared_length: 100,
                accumulated_bytes: 0,
                max_total_bytes: 1000,
                root_prefix: r"C:\safe\out\",
                resolved_path,
            })
        };
        assert!(step(r"C:\safe\out\ok.txt"));
        assert!(!step(r"C:\safe\out\CON"));
        assert!(!step(r"C:\other\evil.txt"));

        // Sibling prefix sharing string prefix without path separator must be rejected.
        let sibling = |root_prefix, resolved_path| {
            validate_archive_extract_step(ArchiveStepInput {
                entry_index: 0,
                max_entries: 10,
                declared_length: 100,
                accumulated_bytes: 0,
                max_total_bytes: 1000,
                root_prefix,
                resolved_path,
            })
        };
        assert!(!sibling(r"C:\Temp\dir", r"C:\Temp\dir2\file.txt"));
        assert!(!sibling(r"C:\Temp\dir", r"C:\Temp\dir2"));
        assert!(!sibling(r"C:\Temp\dir", r"C:\Temp\dir"));
        assert!(!sibling(r"C:\Temp\dir", r"C:\Temp\dir\"));
        assert!(sibling(r"C:\Temp\dir", r"C:\Temp\dir\file.txt"));
        assert!(sibling(r"C:\Temp\dir", r"C:\Temp\dir/file.txt"));
    }

    fn temp_zip_test_root() -> PathBuf {
        let mut nonce = [0u8; 8];
        super::super::blob::fill_random(&mut nonce).unwrap();
        std::env::temp_dir().join(format!(
            "vnotch-zip-test-{}",
            super::super::blob::hex_8(nonce)
        ))
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn archive_pack_unpack_roundtrip() {
        let root = temp_zip_test_root();
        let (src, dst) = (root.join("src"), root.join("dst"));
        fs::create_dir_all(&src).unwrap();
        let f1 = src.join("hello.txt");
        fs::write(&f1, b"archive body").unwrap();
        let mut zip_bytes = Vec::new();
        let mut hashing = HashingWriter::new(&mut zip_bytes);
        let entries = vec![ScannedEntry {
            path: f1,
            relative_name: "hello.txt".to_owned(),
            is_dir: false,
            size: 12,
            modified_unix_secs: 1_780_000_000,
        }];
        assert_eq!(
            pack_directory_entries(&entries, &mut hashing, 1024).unwrap(),
            12
        );
        assert_ne!(hashing.finalize_hash(), [0u8; 32]);
        assert_eq!(
            extract_archive_directory_default(Cursor::new(&zip_bytes), &dst).unwrap(),
            12
        );
        assert_eq!(fs::read(dst.join("hello.txt")).unwrap(), b"archive body");
        let mtime = fs::metadata(dst.join("hello.txt"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            mtime.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            1_780_000_000
        );
        let _ = fs::remove_dir_all(&root);
    }
}
