//! Install path syntax, segment, drive-root, elevation, and reparse validation.

use std::fs;
use std::path::Path;

use crate::error::VnCoreError;
use crate::seam::FileReparseInspector;
use crate::security::paths::{has_blocked_reparse_point, is_fully_qualified_windows_path};

use super::APP_EXE_NAME;
use super::manifest::{is_u16_ascii_alpha, is_u16_whitespace};

/// Validates raw install directory syntax matching `InstallDirectoryCleanup.cpp::HasValidInputSyntax`.
#[must_use]
pub fn has_valid_input_syntax(dir: &str) -> bool {
    if dir.trim().is_empty() {
        return false;
    }
    if dir
        .chars()
        .any(|ch| ch <= '\u{001F}' || ('\u{007F}'..='\u{009F}').contains(&ch))
    {
        return false;
    }
    let bytes = dir.as_bytes();
    if bytes.len() >= 2 && matches!((bytes[0], bytes[1]), (b'\\', b'\\') | (b'/', b'/')) {
        return false;
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Validates UTF-16 input syntax matching `InstallDirectoryCleanup.cpp::HasValidInputSyntax`.
#[must_use]
pub fn has_valid_input_syntax_utf16(dir: &[u16]) -> bool {
    if dir.is_empty() || dir.iter().copied().all(is_u16_whitespace) {
        return false;
    }
    if dir
        .iter()
        .copied()
        .any(|ch| ch <= 0x001F || (0x007F..=0x009F).contains(&ch))
    {
        return false;
    }
    if dir.len() >= 2 && matches!((dir[0], dir[1]), (0x5C, 0x5C) | (0x2F, 0x2F)) {
        return false;
    }
    dir.len() >= 3
        && is_u16_ascii_alpha(dir[0])
        && dir[1] == u16::from(b':')
        && matches!(dir[2], 0x5C | 0x2F)
}

/// Validates normalized full-path segments against a 3-char drive root (`[A-Za-z]:\`).
#[must_use]
pub fn has_valid_full_path_segments(full_path: &str, root: &str) -> bool {
    let root_bytes = root.as_bytes();
    if root_bytes.len() != 3 || !root_bytes[0].is_ascii_alphabetic() || root_bytes[1] != b':' {
        return false;
    }
    let root_trimmed = root.trim_end_matches(['\\', '/']);
    let Some(start_byte) = skip_utf16_units_offset(full_path, 3) else {
        return false;
    };
    if full_path.eq_ignore_ascii_case(root_trimmed) {
        return false;
    }
    full_path[start_byte..]
        .chars()
        .all(|ch| ch == '\\' || ch == '/' || !is_invalid_filename_char(ch))
}

fn skip_utf16_units_offset(s: &str, target_units: usize) -> Option<usize> {
    let mut units = 0usize;
    for (idx, ch) in s.char_indices() {
        if units >= target_units {
            return Some(idx);
        }
        let next_units = units + ch.len_utf16();
        if next_units > target_units {
            // A supplementary char straddles the 3-unit prefix; its low surrogate is never invalid.
            return Some(idx + ch.len_utf8());
        }
        units = next_units;
    }
    None
}

/// Validates UTF-16 full-path segments matching `InstallDirectoryCleanup.cpp::HasValidFullPathSegments`.
#[must_use]
pub fn has_valid_full_path_segments_utf16(full_path: &[u16], root: &[u16]) -> bool {
    if root.len() != 3 || !is_u16_ascii_alpha(root[0]) || root[1] != u16::from(b':') {
        return false;
    }
    let mut root_end = root.len();
    while root_end > 0 && matches!(root[root_end - 1], 0x5C | 0x2F) {
        root_end -= 1;
    }
    let root_trimmed = &root[..root_end];
    if full_path.len() <= 3 || eq_u16_ascii_ignore_case(full_path, root_trimmed) {
        return false;
    }
    full_path[3..]
        .iter()
        .copied()
        .all(|ch| ch == 0x5C || ch == 0x2F || !is_invalid_filename_u16(ch))
}

const fn is_invalid_filename_char(ch: char) -> bool {
    (ch as u32) < 32 || matches!(ch, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '\\' | '/')
}

const fn is_invalid_filename_u16(ch: u16) -> bool {
    ch < 32
        || matches!(
            ch,
            0x22 | 0x3C | 0x3E | 0x7C | 0x3A | 0x2A | 0x3F | 0x5C | 0x2F
        )
}

fn eq_u16_ascii_ignore_case(lhs: &[u16], rhs: &[u16]) -> bool {
    lhs.len() == rhs.len()
        && lhs
            .iter()
            .zip(rhs)
            .all(|(&a, &b)| to_ascii_lower_u16(a) == to_ascii_lower_u16(b))
}

const fn to_ascii_lower_u16(ch: u16) -> u16 {
    if ch >= b'A' as u16 && ch <= b'Z' as u16 {
        ch + 32
    } else {
        ch
    }
}

/// Normalizes a drive-rooted Windows path (`X:\...`), resolving `.` and `..` and trimming trailing separators.
#[must_use]
pub fn normalize_windows_drive_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return raw.replace('/', "\\").trim_end_matches('\\').to_owned();
    }
    let drive_prefix = format!("{}:\\", char::from(bytes[0]));
    let rest = &raw[2..];
    let mut segments: Vec<&str> = Vec::new();
    for seg in rest.split(['\\', '/']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let _ = segments.pop();
            continue;
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        return drive_prefix;
    }
    let mut out = String::with_capacity(raw.len());
    out.push_str(&drive_prefix);
    for (idx, seg) in segments.iter().enumerate() {
        if idx > 0 {
            out.push('\\');
        }
        out.push_str(seg);
    }
    out
}

/// Validates and normalizes an installation/cleanup directory without touching disk contents.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if syntax, segments, drive type, or reparse checks fail.
pub fn validate_directory(
    dir: &str,
    inspector: &dyn FileReparseInspector,
    is_network_drive: &dyn Fn(&str) -> bool,
) -> Result<String, VnCoreError> {
    if !has_valid_input_syntax(dir) || !is_fully_qualified_windows_path(dir) {
        return Err(VnCoreError::InvalidArg(
            "Cleanup requires a fully qualified local installation directory.",
        ));
    }
    let full_path = normalize_windows_drive_path(dir);
    let trimmed = full_path.trim_end_matches(['\\', '/']).to_owned();
    let Some(root_end) = trimmed.char_indices().nth(2).map(|(i, _)| i) else {
        return Err(VnCoreError::InvalidArg(
            "Invalid installation directory for cleanup.",
        ));
    };
    let root = format!("{}\\", &trimmed[..root_end]);
    if !has_valid_full_path_segments(&trimmed, &root) || is_network_drive(&root) {
        return Err(VnCoreError::InvalidArg(
            "Invalid installation directory for cleanup.",
        ));
    }
    if has_blocked_reparse_point(Path::new(&trimmed), inspector)? {
        return Err(VnCoreError::InvalidArg(
            "Cleanup cannot traverse directory links.",
        ));
    }
    Ok(trimmed)
}

/// Validates an installation destination: must be non-existent, empty, or contain `V-Notch.exe`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] if the directory is invalid or non-empty without `V-Notch.exe`.
pub fn validate_install_directory(
    dir: &str,
    inspector: &dyn FileReparseInspector,
    is_network_drive: &dyn Fn(&str) -> bool,
) -> Result<String, VnCoreError> {
    let normalized = validate_directory(dir, inspector, is_network_drive)?;
    let path = Path::new(&normalized);
    if path.is_dir() {
        let mut entries = fs::read_dir(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
        if entries.next().is_some() && !path.join(APP_EXE_NAME).is_file() {
            return Err(VnCoreError::InvalidArg(
                "Choose an empty folder or an existing V-Notch installation.",
            ));
        }
    }
    Ok(normalized)
}

/// Selects the first valid existing installation directory from `candidates`, or `fallback`.
#[must_use]
pub fn select_install_directory(
    candidates: &[Option<&str>],
    fallback: &str,
    inspector: &dyn FileReparseInspector,
    is_network_drive: &dyn Fn(&str) -> bool,
) -> String {
    for candidate in candidates.iter().flatten() {
        if candidate.trim().is_empty() {
            continue;
        }
        if let Ok(dir) = validate_directory(candidate, inspector, is_network_drive)
            && Path::new(&dir).join(APP_EXE_NAME).is_file()
        {
            return dir;
        }
    }
    fallback.to_owned()
}

/// Returns `true` when `install_path` targets a drive root or a protected Windows system folder.
#[must_use]
pub fn requires_admin_for_install_path(install_path: &str, protected_roots: &[&str]) -> bool {
    let normalized = normalize_windows_drive_path(install_path);
    let trimmed = normalized.trim_end_matches(['\\', '/']);
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    for root in protected_roots {
        if root.trim().is_empty() {
            continue;
        }
        let norm_root = normalize_windows_drive_path(root);
        let root_trimmed = norm_root.trim_end_matches(['\\', '/']);
        if trimmed.eq_ignore_ascii_case(root_trimmed) || is_descendant_ci(trimmed, root_trimmed) {
            return true;
        }
    }
    false
}

fn is_descendant_ci(path: &str, root: &str) -> bool {
    path.len() > root.len()
        && path.is_char_boundary(root.len())
        && path[..root.len()].eq_ignore_ascii_case(root)
        && path.as_bytes().get(root.len()) == Some(&b'\\')
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::seam::FileEntryMeta;

    struct NoReparse;
    impl FileReparseInspector for NoReparse {
        fn inspect_entry(&self, _path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
            Ok(None)
        }
    }

    #[test]
    fn requires_admin_checks_drive_roots_and_protected_trees() {
        let protected = [
            r"C:\Windows",
            r"C:\Program Files",
            r"C:\Program Files (x86)",
            r"C:\ProgramData",
        ];
        assert!(requires_admin_for_install_path(r"C:\", &protected));
        assert!(requires_admin_for_install_path(r"D:\", &protected));
        assert!(requires_admin_for_install_path(
            r"C:\Program Files\V-Notch",
            &protected
        ));
        assert!(!requires_admin_for_install_path(
            r"C:\Program Files2\V-Notch",
            &protected
        ));
        assert!(!requires_admin_for_install_path(
            r"C:\Users\alice\AppData\Local\Programs\V-Notch",
            &protected
        ));
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn select_install_directory_picks_first_valid_existing_install() {
        let dir = std::env::temp_dir().join(format!("vnotch-sel-{}", std::process::id()));
        let valid = dir.join("valid");
        let empty = dir.join("empty");
        fs::create_dir_all(&valid).unwrap();
        fs::create_dir_all(&empty).unwrap();
        fs::write(valid.join(APP_EXE_NAME), b"exe").unwrap();

        let valid_with_slash = format!("{}\\", valid.to_string_lossy());
        let empty_s = empty.to_string_lossy().into_owned();
        let fallback = dir.join("fallback").to_string_lossy().into_owned();
        let picked = select_install_directory(
            &[
                None,
                Some("  "),
                Some("relative\\path"),
                Some(r"\\server\share\V-Notch"),
                Some(&empty_s),
                Some(&valid_with_slash),
            ],
            &fallback,
            &NoReparse,
            &|_| false,
        );
        assert_eq!(picked, valid.to_string_lossy());
        let _ = fs::remove_dir_all(&dir);
    }

    proptest! {
        #![proptest_config(crate::setup::miri_safe_proptest_config())]

        #[test]
        fn proptest_utf8_and_utf16_path_checks_agree(
            input in "\\PC{0,64}",
            root in "[a-zA-Z0-9]:[/\\\\]?",
        ) {
            let u8_syn = has_valid_input_syntax(&input);
            let u16_in: Vec<u16> = input.encode_utf16().collect();
            let u16_syn = has_valid_input_syntax_utf16(&u16_in);
            prop_assert_eq!(u8_syn, u16_syn);

            let u8_seg = has_valid_full_path_segments(&input, &root);
            let u16_root: Vec<u16> = root.encode_utf16().collect();
            let u16_seg = has_valid_full_path_segments_utf16(&u16_in, &u16_root);
            prop_assert_eq!(u8_seg, u16_seg);
        }
    }
}
