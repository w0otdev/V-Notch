//! Core domain models, serialization formats, and identifiers for clipboard history.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::VnCoreError;

/// Default maximum unpinned entries retained in history.
pub const DEFAULT_MAX_UNPINNED_ENTRIES: i32 = 500;
/// Default maximum unpinned bytes retained in history (2 GiB).
pub const DEFAULT_MAX_UNPINNED_BYTES: i64 = 2 * 1024 * 1024 * 1024;
/// Default retention window in days.
pub const DEFAULT_RETENTION_DAYS: i32 = 30;
/// Default TTL in seconds for auto-deleted sensitive entries.
pub const DEFAULT_SENSITIVE_TTL_SECONDS: i32 = 60;
/// Default threshold above which imports require user approval (50 MiB).
pub const DEFAULT_APPROVAL_THRESHOLD_BYTES: i64 = 50 * 1024 * 1024;
/// Default maximum items in a single file drop.
pub const DEFAULT_MAX_IMPORT_ITEMS: i32 = 512;
/// Default maximum total entries/files walked during directory import.
pub const DEFAULT_MAX_IMPORT_CONTENTS: i32 = 100_000;
/// Default maximum total uncompressed bytes extracted from a ZIP directory attachment (512 MiB).
pub const DEFAULT_MAX_ARCHIVE_EXTRACT_BYTES: i64 = 512 * 1024 * 1024;
/// Default maximum image payload bytes for drop fetch/encode (20 MiB).
pub const DEFAULT_MAX_DROP_IMAGE_BYTES: i64 = 20 * 1024 * 1024;

const TICKS_PER_SECOND: i64 = 10_000_000;
const TICKS_PER_DAY: i64 = 86_400 * TICKS_PER_SECOND;
const DAYS_TO_UNIX_EPOCH: i64 = 719_162;

/// 16-byte entry identifier using .NET `Guid` mixed-endian binary layout (`TryWriteBytes`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct EntryId(pub [u8; 16]);

impl EntryId {
    /// Creates an [`EntryId`] from raw .NET `Guid` bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Returns the underlying 16-byte .NET `Guid` representation.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Returns the two little-endian `u64` halves matching `Guid.TryWriteBytes` + `MemoryMarshal.Cast`.
    #[must_use]
    pub const fn to_u64_pair(&self) -> (u64, u64) {
        let a = u64::from_le_bytes([
            self.0[0], self.0[1], self.0[2], self.0[3], self.0[4], self.0[5], self.0[6], self.0[7],
        ]);
        let b = u64::from_le_bytes([
            self.0[8], self.0[9], self.0[10], self.0[11], self.0[12], self.0[13], self.0[14],
            self.0[15],
        ]);
        (a, b)
    }

    /// Constructs an [`EntryId`] from the two `u64` halves used by `vn_clipboard_index_*`.
    #[must_use]
    pub const fn from_u64_pair(a: u64, b: u64) -> Self {
        let lo = a.to_le_bytes();
        let hi = b.to_le_bytes();
        Self([
            lo[0], lo[1], lo[2], lo[3], lo[4], lo[5], lo[6], lo[7], hi[0], hi[1], hi[2], hi[3],
            hi[4], hi[5], hi[6], hi[7],
        ])
    }

    /// Generates a cryptographically random UUID v4 identifier in .NET `Guid` byte order.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if OS CSPRNG generation fails.
    pub fn new_random() -> Result<Self, VnCoreError> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes)
            .map_err(|err| VnCoreError::Failure(format!("CSPRNG failed: {err}")))?;
        bytes[7] = (bytes[7] & 0x0F) | 0x40;
        bytes[8] = (bytes[8] & 0x3F) | 0x80;
        Ok(Self(bytes))
    }

    /// Parses a 32-char `"N"` or 36-char `"D"` GUID string (with optional `{}`/`()`).
    #[must_use]
    pub fn parse_str(input: &str) -> Option<Self> {
        let s = strip_guid_braces(input.trim());
        let mut hex = [0u8; 32];
        if !extract_guid_hex(s, &mut hex) {
            return None;
        }
        let mut raw = [0u8; 16];
        for (idx, dst) in raw.iter_mut().enumerate() {
            *dst = parse_hex_byte(hex[idx * 2], hex[idx * 2 + 1])?;
        }
        // Convert big-endian string octets into .NET mixed-endian Data1/Data2/Data3/Data4.
        raw[0..4].reverse();
        raw[4..6].reverse();
        raw[6..8].reverse();
        Some(Self(raw))
    }

    /// Formats as lowercase 32-character hex (`Guid.ToString("N")`).
    #[must_use]
    pub fn to_n_string(&self) -> String {
        let buf = format_n_bytes(&self.0);
        std::str::from_utf8(&buf).unwrap_or_default().to_owned()
    }

    /// Formats as lowercase hyphenated UUID (`Guid.ToString("D")`).
    #[must_use]
    pub fn to_d_string(&self) -> String {
        let buf = format_d_bytes(&self.0);
        std::str::from_utf8(&buf).unwrap_or_default().to_owned()
    }
}

fn strip_guid_braces(s: &str) -> &str {
    let b = s.as_bytes();
    if b.len() == 38 && ((b[0] == b'{' && b[37] == b'}') || (b[0] == b'(' && b[37] == b')')) {
        &s[1..37]
    } else {
        s
    }
}

fn extract_guid_hex(s: &str, out: &mut [u8; 32]) -> bool {
    let b = s.as_bytes();
    if b.len() == 32 {
        out.copy_from_slice(b);
        return true;
    }
    if b.len() != 36 || b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
        return false;
    }
    out[0..8].copy_from_slice(&b[0..8]);
    out[8..12].copy_from_slice(&b[9..13]);
    out[12..16].copy_from_slice(&b[14..18]);
    out[16..20].copy_from_slice(&b[19..23]);
    out[20..32].copy_from_slice(&b[24..36]);
    true
}

fn parse_hex_byte(hi: u8, lo: u8) -> Option<u8> {
    let h = hex_val(hi)?;
    let l = hex_val(lo)?;
    Some((h << 4) | l)
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const GUID_HEX: &[u8; 16] = b"0123456789abcdef";
const GUID_ORDER: [usize; 16] = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];

#[inline]
const fn format_n_bytes(bytes: &[u8; 16]) -> [u8; 32] {
    let mut buf = [0u8; 32];
    let mut i = 0usize;
    while i < 16 {
        let val = bytes[GUID_ORDER[i]];
        buf[i * 2] = GUID_HEX[(val >> 4) as usize];
        buf[i * 2 + 1] = GUID_HEX[(val & 0x0F) as usize];
        i += 1;
    }
    buf
}

#[inline]
const fn format_d_bytes(bytes: &[u8; 16]) -> [u8; 36] {
    let mut buf = [0u8; 36];
    let mut out_pos = 0usize;
    let mut i = 0usize;
    while i < 16 {
        if i == 4 || i == 6 || i == 8 || i == 10 {
            buf[out_pos] = b'-';
            out_pos += 1;
        }
        let val = bytes[GUID_ORDER[i]];
        buf[out_pos] = GUID_HEX[(val >> 4) as usize];
        buf[out_pos + 1] = GUID_HEX[(val & 0x0F) as usize];
        out_pos += 2;
        i += 1;
    }
    buf
}

impl fmt::Debug for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let buf = format_d_bytes(&self.0);
        f.write_str(std::str::from_utf8(&buf).unwrap_or_default())
    }
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let buf = format_d_bytes(&self.0);
        f.write_str(std::str::from_utf8(&buf).unwrap_or_default())
    }
}

impl FromStr for EntryId {
    type Err = VnCoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_str(s).ok_or(VnCoreError::InvalidArg("invalid GUID string"))
    }
}

impl Serialize for EntryId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            let buf = format_d_bytes(&self.0);
            serializer.serialize_str(std::str::from_utf8(&buf).unwrap_or_default())
        } else {
            self.0.serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for EntryId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryIdVisitor;
        impl serde::de::Visitor<'_> for EntryIdVisitor {
            type Value = EntryId;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a GUID string")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<EntryId, E> {
                EntryId::parse_str(v).ok_or_else(|| E::custom("invalid GUID"))
            }
        }
        if deserializer.is_human_readable() {
            deserializer.deserialize_str(EntryIdVisitor)
        } else {
            <[u8; 16]>::deserialize(deserializer).map(Self)
        }
    }
}

/// UTC timestamp in .NET `DateTime.Ticks` (100-nanosecond intervals since `0001-01-01T00:00:00Z`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct UtcTicks(pub i64);

#[inline]
#[allow(
    clippy::cast_possible_truncation,
    reason = "val <= 99 fits in two ASCII digits"
)]
fn write_2d(buf: &mut [u8], pos: usize, val: u32) {
    buf[pos] = b'0' + (val / 10) as u8;
    buf[pos + 1] = b'0' + (val % 10) as u8;
}

impl UtcTicks {
    #[inline]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "All date/time fields are validated non-negative and bounded"
    )]
    fn format_iso_stack(self) -> Option<([u8; 28], usize)> {
        let clamped = self.0.max(0);
        let (days, rem_ticks) = (clamped / TICKS_PER_DAY, clamped % TICKS_PER_DAY);
        let (year, month, day) = civil_from_days(days - DAYS_TO_UNIX_EPOCH);
        if !(0..=9999).contains(&year) {
            return None;
        }
        let (secs, sub_ticks) = (rem_ticks / TICKS_PER_SECOND, rem_ticks % TICKS_PER_SECOND);
        let mut buf = *b"0000-00-00T00:00:00Z0000000Z";
        let y = year as u32;
        write_2d(&mut buf, 0, y / 100);
        write_2d(&mut buf, 2, y % 100);
        write_2d(&mut buf, 5, month as u32);
        write_2d(&mut buf, 8, day as u32);
        write_2d(&mut buf, 11, (secs / 3600) as u32);
        write_2d(&mut buf, 14, ((secs % 3600) / 60) as u32);
        write_2d(&mut buf, 17, (secs % 60) as u32);
        if sub_ticks == 0 {
            return Some((buf, 20));
        }
        buf[19] = b'.';
        let mut rem = sub_ticks as u32;
        for idx in (20..27).rev() {
            buf[idx] = b'0' + (rem % 10) as u8;
            rem /= 10;
        }
        Some((buf, 28))
    }

    /// Converts `UtcTicks` to an ISO-8601 UTC string compatible with `System.Text.Json`.
    #[must_use]
    pub fn to_iso_string(self) -> String {
        if let Some((buf, len)) = self.format_iso_stack() {
            return std::str::from_utf8(&buf[..len])
                .unwrap_or_default()
                .to_owned();
        }
        let clamped = self.0.max(0);
        let days = clamped / TICKS_PER_DAY;
        let rem_ticks = clamped % TICKS_PER_DAY;
        let (year, month, day) = civil_from_days(days - DAYS_TO_UNIX_EPOCH);
        let secs = rem_ticks / TICKS_PER_SECOND;
        let sub_ticks = rem_ticks % TICKS_PER_SECOND;
        let hour = secs / 3600;
        let minute = (secs % 3600) / 60;
        let second = secs % 60;
        if sub_ticks == 0 {
            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
        } else {
            format!(
                "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{sub_ticks:07}Z"
            )
        }
    }

    /// Parses an ISO-8601 UTC/offset string into `UtcTicks`.
    #[must_use]
    pub fn parse_iso(input: &str) -> Option<Self> {
        let s = input.trim();
        let (date_part, rest) = s.split_once(['T', 't'])?;
        let mut d_iter = date_part.split('-');
        let year: i64 = d_iter.next()?.parse().ok()?;
        let month: i64 = d_iter.next()?.parse().ok()?;
        let day: i64 = d_iter.next()?.parse().ok()?;
        if d_iter.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let (time_body, tz_offset_ticks) = split_iso_tz(rest)?;
        let (hms, frac_ticks) = parse_hms_and_frac(time_body)?;
        let days = days_from_civil(year, month, day) + DAYS_TO_UNIX_EPOCH;
        let total = days
            .checked_mul(TICKS_PER_DAY)?
            .checked_add(hms * TICKS_PER_SECOND)?
            .checked_add(frac_ticks)?
            .checked_sub(tz_offset_ticks)?;
        Some(Self(total))
    }
}

fn split_iso_tz(rest: &str) -> Option<(&str, i64)> {
    if let Some(stripped) = rest.strip_suffix(['Z', 'z']) {
        return Some((stripped, 0));
    }
    if let Some(pos) = rest.rfind(['+', '-']) {
        let body = &rest[..pos];
        let tz = &rest[pos..];
        let sign: i64 = if tz.starts_with('-') { -1 } else { 1 };
        let (hh, mm) = tz[1..].split_once(':')?;
        let h: i64 = hh.parse().ok()?;
        let m: i64 = mm.parse().ok()?;
        if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
            return None;
        }
        return Some((body, sign * (h * 3600 + m * 60) * TICKS_PER_SECOND));
    }
    Some((rest, 0))
}

fn parse_hms_and_frac(time_body: &str) -> Option<(i64, i64)> {
    let (hms_part, frac_part) = match time_body.split_once('.') {
        Some((l, r)) => (l, Some(r)),
        None => (time_body, None),
    };
    let mut t_iter = hms_part.split(':');
    let hour: i64 = t_iter.next()?.parse().ok()?;
    let min: i64 = t_iter.next()?.parse().ok()?;
    let sec: i64 = t_iter.next()?.parse().ok()?;
    if t_iter.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=59).contains(&sec)
    {
        return None;
    }
    let frac_ticks = match frac_part {
        None => 0,
        Some(f) => parse_frac_ticks(f)?,
    };
    Some((hour * 3600 + min * 60 + sec, frac_ticks))
}

fn parse_frac_ticks(f: &str) -> Option<i64> {
    if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut acc: i64 = 0;
    let mut weight = 1_000_000_i64;
    for b in f.bytes().take(7) {
        acc += i64::from(b - b'0') * weight;
        weight /= 10;
    }
    Some(acc)
}

const fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m, d)
}

const fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

impl Serialize for UtcTicks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            if let Some((buf, len)) = self.format_iso_stack() {
                serializer.serialize_str(std::str::from_utf8(&buf[..len]).unwrap_or_default())
            } else {
                serializer.serialize_str(&self.to_iso_string())
            }
        } else {
            self.0.serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for UtcTicks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct UtcTicksVisitor;
        impl serde::de::Visitor<'_> for UtcTicksVisitor {
            type Value = UtcTicks;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an ISO-8601 UTC timestamp string or i64 ticks")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<UtcTicks, E> {
                UtcTicks::parse_iso(v).ok_or_else(|| E::custom("invalid ISO UTC timestamp"))
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<UtcTicks, E> {
                Ok(UtcTicks(v))
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<UtcTicks, E> {
                i64::try_from(v)
                    .map(UtcTicks)
                    .map_err(|_| E::custom("UTC ticks overflow"))
            }
        }
        if deserializer.is_human_readable() {
            deserializer.deserialize_any(UtcTicksVisitor)
        } else {
            i64::deserialize(deserializer).map(Self)
        }
    }
}

/// Content classification matching `VNotch.Models.ClipboardKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(i32)]
pub enum ClipboardKind {
    /// Plain text.
    #[default]
    Text = 0,
    /// Source code snippet.
    Code = 1,
    /// HTTP/HTTPS/mailto link.
    Link = 2,
    /// Bitmap/image capture or image file drop.
    Image = 3,
    /// Color hex/rgb/hsl token.
    Color = 4,
    /// Local file or folder drop.
    File = 5,
}

impl TryFrom<i32> for ClipboardKind {
    type Error = VnCoreError;

    fn try_from(value: i32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Text),
            1 => Ok(Self::Code),
            2 => Ok(Self::Link),
            3 => Ok(Self::Image),
            4 => Ok(Self::Color),
            5 => Ok(Self::File),
            _ => Err(VnCoreError::InvalidArg("unknown ClipboardKind")),
        }
    }
}

impl Serialize for ClipboardKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i32(*self as i32)
    }
}

impl<'de> Deserialize<'de> for ClipboardKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = i32::deserialize(deserializer)?;
        Self::try_from(raw).map_err(serde::de::Error::custom)
    }
}

/// Persisted clipboard entry metadata (`entry.json`), `PascalCase` for C# parity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Matches persisted entry.json PascalCase schema (IsSensitive, IsPinned, IsPersonal, IsArchived)"
)]
pub struct ClipboardEntry {
    /// Entry GUID.
    pub id: EntryId,
    /// Classified clipboard kind.
    pub kind: ClipboardKind,
    /// Display title (masked when sensitive).
    pub title: String,
    /// Preview text (masked when sensitive).
    pub preview: String,
    /// Layout-only masked preview string.
    pub masked_preview: String,
    /// Attached file count.
    pub file_count: i32,
    /// Lowercase primary extension for single-file drops.
    pub primary_extension: String,
    /// Deduplication fingerprint.
    pub fingerprint: String,
    /// Originating app display name.
    pub source_app: String,
    /// Originating executable path or filename.
    pub source_executable: String,
    /// Assigned auto-group and custom label IDs.
    pub groups: Vec<String>,
    /// Capture timestamp in UTC ticks.
    pub copied_utc: UtcTicks,
    /// Total byte size of content/attachments.
    pub byte_size: i64,
    /// Whether sensitive-data detection flagged this entry.
    pub is_sensitive: bool,
    /// Sensitive detector version used when scanned.
    pub sensitivity_version: i32,
    /// Whether pinned by user.
    pub is_pinned: bool,
    /// Whether stored in Personal encrypted vault.
    pub is_personal: bool,
    /// Whether archived by user.
    pub is_archived: bool,
}

/// Stored file or zipped folder descriptor inside `content.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct ClipboardFile {
    /// Original display filename.
    pub name: String,
    /// Relative attachment filename inside entry directory (e.g. `0.bin` / `0.zip`).
    pub stored_name: String,
    /// True when the original source was a directory archived as a ZIP.
    pub is_directory: bool,
}

/// Full clipboard item content (`content.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct ClipboardContent {
    /// Entry metadata snapshot.
    pub entry: ClipboardEntry,
    /// Plain text payload.
    pub text: String,
    /// HTML payload.
    pub html: String,
    /// RTF payload.
    pub rtf: String,
    /// Attached file descriptors.
    pub files: Vec<ClipboardFile>,
}

/// Capture input passed to `ClipboardStore::import` and `classifier::detect_kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClipboardCapture {
    /// Optional target category (e.g. `"Personal"`).
    pub target_category: Option<String>,
    /// Capture UTC ticks.
    pub copied_utc: UtcTicks,
    /// Plain text payload.
    pub text: String,
    /// HTML payload.
    pub html: String,
    /// RTF payload.
    pub rtf: String,
    /// Source application name.
    pub source_app: String,
    /// Source executable name or path.
    pub source_executable: String,
    /// Local file/directory drop paths.
    pub file_paths: Vec<String>,
    /// Split multi-file drops into individual history entries.
    pub separate_files: bool,
    /// Optional PNG-encoded image bytes.
    pub image_png: Option<Vec<u8>>,
    /// Optional precomputed `image-v2:` pixel fingerprint.
    pub image_pixel_fingerprint: Option<String>,
}

/// Import outcome returned by `ClipboardStore::import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClipboardImportResult {
    /// Primary imported or deduplicated entry, if any.
    pub entry: Option<ClipboardEntry>,
    /// True when payload exceeded `approval_threshold_bytes` and `approved == false`.
    pub needs_approval: bool,
    /// Measured payload byte size.
    pub byte_size: i64,
    /// Number of imported files.
    pub imported_count: i32,
    /// Number of files that failed to copy.
    pub failed_count: i32,
    /// All created/updated entries when `separate_files` was requested.
    pub entries: Vec<ClipboardEntry>,
}

/// Personal vault unlock outcome status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[repr(i32)]
pub enum ClipboardUnlockStatus {
    /// PIN invalid or vault unconfigured with `create == false`.
    #[default]
    InvalidPin = 0,
    /// Vault unlocked.
    Success = 1,
    /// Exponential backoff window active.
    RateLimited = 2,
}

/// Personal vault unlock result with retry-after timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClipboardUnlockResult {
    /// Unlock status code.
    pub status: ClipboardUnlockStatus,
    /// UTC ticks after which the next attempt is permitted (`0` when unlocked).
    pub retry_after_utc: UtcTicks,
}

impl ClipboardUnlockResult {
    /// Returns `true` if unlock succeeded.
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        matches!(self.status, ClipboardUnlockStatus::Success)
    }
}

/// Category or custom user label (`labels.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct ClipboardLabel {
    /// Label ID (`Work`, ..., or `label:<32-hex>`).
    pub id: String,
    /// User-visible display name.
    pub name: String,
}

/// Card presentation unit for byte size formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum SizeUnit {
    /// Raw bytes (`< 1024`).
    #[default]
    Bytes = 0,
    /// Kilobytes (`1024..1 MiB`).
    Kb = 1,
    /// Megabytes (`>= 1 MiB`).
    Mb = 2,
}

/// Semantic file visual style category (`ClipboardCardViewModel.cs:244-299`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum FileVisualStyle {
    /// Default neutral style.
    #[default]
    Default = 0,
    /// Code source file.
    Code = 1,
    /// Compressed archive.
    Archive = 2,
    /// PDF document.
    Pdf = 3,
    /// Text/office document.
    Document = 4,
    /// Spreadsheet file.
    Spreadsheet = 5,
    /// Presentation deck.
    Presentation = 6,
    /// Audio media file.
    Audio = 7,
    /// Video media file.
    Video = 8,
}

/// Tray icon category (`TrayIconKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum TrayIconKind {
    /// Plain text icon.
    #[default]
    Text = 0,
    /// Image icon.
    Images = 1,
    /// Link icon.
    Links = 2,
    /// File/folder icon.
    Files = 3,
    /// Color swatch icon.
    Colors = 4,
    /// Code icon.
    Code = 5,
}

/// Precomputed UI presentation metadata embedded in search snapshot cards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CardPresentation {
    /// Age bucket (`0=justNow, 1=minutes, 2=hours, 3=days`).
    pub age_bucket: i32,
    /// Numeric value for the age bucket.
    pub age_value: i32,
    /// Size formatting unit (`Bytes`/`Kb`/`Mb`).
    pub size_unit: SizeUnit,
    /// Semantic file visual style.
    pub file_visual_style: FileVisualStyle,
    /// Tray icon category.
    pub icon_kind: TrayIconKind,
    /// Accent ARGB color.
    pub accent_argb: u32,
    /// Badge background ARGB color.
    pub badge_argb: u32,
    /// Segoe Fluent icon UTF-16 codepoint.
    pub glyph_utf16: u16,
    /// Normalized lowercase file extension (or empty).
    pub file_extension: String,
    /// Uppercase file type tag (max 5 chars, or empty when `file_count > 1`).
    pub file_type_tag: String,
}

/// Search snapshot card pairing [`ClipboardEntry`] with computed [`CardPresentation`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClipboardSearchCard {
    /// Entry metadata.
    pub entry: ClipboardEntry,
    /// Precomputed presentation metadata.
    pub presentation: CardPresentation,
}

/// Paginated search response + category counts (`postcard` FFI snapshot).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ClipboardSearchPage {
    /// Matching cards in the requested page.
    pub cards: Vec<ClipboardSearchCard>,
    /// True when more matches exist beyond this page.
    pub has_more: bool,
    /// Next pagination offset.
    pub next_offset: i32,
    /// Category counts keyed by canonical category/label ID.
    pub category_counts: Vec<(String, i32)>,
}

/// Store policy knobs matching `VnClipboardPolicyPod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardPolicy {
    /// Max unpinned, unarchived public entries (`500`).
    pub max_unpinned_entries: i32,
    /// Max unpinned age in days (`30`).
    pub retention_days: i32,
    /// Auto-delete sensitive item TTL in seconds (`60`).
    pub sensitive_ttl_seconds: i32,
    /// Max top-level paths in one file drop (`512`).
    pub max_import_items: i32,
    /// Max recursive entries in one directory import (`100_000`).
    pub max_import_contents: i32,
    /// Auto-delete non-pinned, non-archived public sensitive entries after TTL.
    pub auto_delete_sensitive: bool,
    /// `NetworkPrivacy` `Artwork` permission gate for HTTP image drop fetches.
    pub allow_network_artwork: bool,
    /// Max unpinned public bytes (`2 GiB`).
    pub max_unpinned_bytes: i64,
    /// Threshold requiring explicit user approval (`50 MiB`).
    pub approval_threshold_bytes: i64,
    /// Max uncompressed archive extraction bytes (`512 MiB`).
    pub max_archive_extract_bytes: i64,
    /// Max HTTP/data-URI/PNG drop image bytes (`20 MiB`).
    pub max_drop_image_bytes: i64,
}

impl Default for ClipboardPolicy {
    fn default() -> Self {
        Self {
            max_unpinned_entries: DEFAULT_MAX_UNPINNED_ENTRIES,
            retention_days: DEFAULT_RETENTION_DAYS,
            sensitive_ttl_seconds: DEFAULT_SENSITIVE_TTL_SECONDS,
            max_import_items: DEFAULT_MAX_IMPORT_ITEMS,
            max_import_contents: DEFAULT_MAX_IMPORT_CONTENTS,
            auto_delete_sensitive: false,
            allow_network_artwork: true,
            max_unpinned_bytes: DEFAULT_MAX_UNPINNED_BYTES,
            approval_threshold_bytes: DEFAULT_APPROVAL_THRESHOLD_BYTES,
            max_archive_extract_bytes: DEFAULT_MAX_ARCHIVE_EXTRACT_BYTES,
            max_drop_image_bytes: DEFAULT_MAX_DROP_IMAGE_BYTES,
        }
    }
}

/// Truncates `text` so its UTF-16 code-unit length does not exceed `limit`, without splitting chars.
#[must_use]
pub fn prefix_utf16_chars(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut u16_count = 0usize;
    let mut end_byte = 0usize;
    for (idx, ch) in text.char_indices() {
        let needed = ch.len_utf16();
        if u16_count + needed > limit {
            break;
        }
        u16_count += needed;
        end_byte = idx + ch.len_utf8();
    }
    &text[..end_byte]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_id_roundtrips_dotnet_guid_layout() {
        let id = EntryId::parse_str("01020304-0506-0708-090a-0b0c0d0e0f10").unwrap();
        assert_eq!(
            id.as_bytes(),
            &[
                0x04, 0x03, 0x02, 0x01, 0x06, 0x05, 0x08, 0x07, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E,
                0x0F, 0x10
            ]
        );
        assert_eq!(id.to_d_string(), "01020304-0506-0708-090a-0b0c0d0e0f10");
        assert_eq!(id.to_n_string(), "0102030405060708090a0b0c0d0e0f10");
        let (a, b) = id.to_u64_pair();
        assert_eq!(EntryId::from_u64_pair(a, b), id);
    }

    #[test]
    fn utc_ticks_roundtrips_iso_strings() {
        // 2026-06-01T12:00:00Z -> verified against .NET DateTime
        let iso = "2026-06-01T12:00:00Z";
        let ticks = UtcTicks::parse_iso(iso).unwrap();
        assert_eq!(ticks.to_iso_string(), iso);

        let with_frac = "2026-06-01T12:34:56.1234567Z";
        let ticks2 = UtcTicks::parse_iso(with_frac).unwrap();
        assert_eq!(ticks2.to_iso_string(), with_frac);

        let epoch = UtcTicks::parse_iso("1970-01-01T00:00:00Z").unwrap();
        assert_eq!(epoch.0, 621_355_968_000_000_000);
    }

    #[test]
    fn json_serialization_matches_csharp_pascal_case() {
        let entry = ClipboardEntry {
            id: EntryId::parse_str("00000000-0000-0000-0000-000000000001").unwrap(),
            kind: ClipboardKind::Code,
            title: "fn main()".to_owned(),
            copied_utc: UtcTicks::parse_iso("2026-06-01T12:00:00Z").unwrap(),
            is_pinned: true,
            ..ClipboardEntry::default()
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"Kind\":1"));
        assert!(json.contains("\"IsPinned\":true"));
        assert!(json.contains("\"CopiedUtc\":\"2026-06-01T12:00:00Z\""));
        let decoded: ClipboardEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, entry);
    }
}
