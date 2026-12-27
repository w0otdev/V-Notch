//! Path policy, UNC detection, safe tree deletion, and legacy `AppData` migration.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::VnCoreError;
use crate::seam::{FileEntryMeta, FileReparseInspector};

/// Canonical V-Notch directory name under `AppData`.
pub const DIRECTORY_NAME: &str = "V-Notch";
/// Legacy V-Notch directory name migrated on startup.
pub const LEGACY_DIRECTORY_NAME: &str = "VNotch";
/// Conflict archive folder created during legacy migration.
pub const MIGRATION_CONFLICTS_DIR: &str = "legacy-migration-conflicts";

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const REPARSE_TAG_NAME_SURROGATE_BIT: u32 = 0x2000_0000;

static CONFLICT_NONCE: AtomicU64 = AtomicU64::new(1);

/// Deletion mode for [`safe_delete_path`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SafeDeleteMode {
    /// Delete a single file after ancestor validation.
    File = 0,
    /// Validate entire subtree first, then delete files and directories bottom-up.
    Directory = 1,
    /// Delete `V-Notch.lnk` inside the directory and remove the folder if empty.
    ShortcutDirectory = 2,
}

impl TryFrom<u32> for SafeDeleteMode {
    type Error = VnCoreError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::File),
            1 => Ok(Self::Directory),
            2 => Ok(Self::ShortcutDirectory),
            _ => Err(VnCoreError::InvalidArg("unknown safe delete mode")),
        }
    }
}

/// Checks whether a Win32 file attribute bitmask represents a reparse point.
#[must_use]
pub const fn is_reparse_point_attr(attributes: u32) -> bool {
    (attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

/// Checks whether a Win32 file attribute bitmask represents a directory.
#[must_use]
pub const fn is_directory_attr(attributes: u32) -> bool {
    (attributes & FILE_ATTRIBUTE_DIRECTORY) != 0
}

/// Returns `true` for blocked surrogate reparse tags (symlinks/junctions) while allowing cloud placeholders.
#[must_use]
pub const fn is_blocked_reparse_tag(reparse_tag: u32) -> bool {
    reparse_tag <= 1 || (reparse_tag & REPARSE_TAG_NAME_SURROGATE_BIT) != 0
}

/// Coarse UNC detection matching .NET `Uri.IsUnc` + Windows UNC rules (including `file://localhost/...`).
#[must_use]
pub fn local_path_is_unc(path: &str) -> bool {
    is_unc_impl(path, true)
}

/// Legacy C++ ABI 2.1 UNC detection (`LocalPathPolicy.cpp`, excluding `file://localhost/...`).
#[must_use]
pub fn local_path_is_unc_cpp_compat(path: &str) -> bool {
    is_unc_impl(path, false)
}

fn is_unc_impl(path: &str, treat_file_localhost_as_unc: bool) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return true;
    }
    if trimmed.len() >= 7 && trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"file://") {
        let rest = &trimmed[7..];
        if rest.starts_with("//") || rest.starts_with(r"\\") {
            return true;
        }
        if !rest.is_empty() && !rest.starts_with(['/', '\\']) {
            let bytes = rest.as_bytes();
            let is_drive = bytes.len() >= 2
                && bytes[0].is_ascii_alphabetic()
                && matches!(bytes[1], b':' | b'|');
            let is_localhost = !treat_file_localhost_as_unc
                && bytes.len() >= 10
                && bytes[..10].eq_ignore_ascii_case(b"localhost/");
            return !is_drive && !is_localhost;
        }
    }
    false
}

/// Returns `true` if two Windows paths refer to the same path or one is an ancestor of the other.
#[must_use]
pub fn paths_overlap(first: &str, second: &str) -> bool {
    let a = norm_win_slice(first).as_bytes();
    let b = norm_win_slice(second).as_bytes();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    win_bytes_eq(a, b) || is_win_ancestor(a, b) || is_win_ancestor(b, a)
}

#[inline]
fn norm_win_slice(raw: &str) -> &str {
    let mut s = raw.trim();
    while s.len() > 3 && matches!(s.as_bytes().last(), Some(b'\\' | b'/')) {
        s = &s[..s.len() - 1];
    }
    s
}

#[inline]
const fn win_byte_eq(a: u8, b: u8) -> bool {
    let na = if a == b'/' {
        b'\\'
    } else {
        a.to_ascii_lowercase()
    };
    let nb = if b == b'/' {
        b'\\'
    } else {
        b.to_ascii_lowercase()
    };
    na == nb
}

#[inline]
fn win_bytes_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| win_byte_eq(x, y))
}

#[inline]
fn is_win_ancestor(parent: &[u8], child: &[u8]) -> bool {
    if child.len() <= parent.len() || !win_bytes_eq(parent, &child[..parent.len()]) {
        return false;
    }
    matches!(parent.last(), Some(b'\\' | b'/'))
        || matches!(child.get(parent.len()), Some(b'\\' | b'/'))
}

fn normalize_win_path_key(raw: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = norm_win_slice(raw);
    if trimmed.contains('/') {
        std::borrow::Cow::Owned(trimmed.replace('/', r"\"))
    } else {
        std::borrow::Cow::Borrowed(trimmed)
    }
}

/// Checks whether a Windows path string is fully qualified (drive root or UNC).
#[must_use]
pub fn is_fully_qualified_windows_path(path: &str) -> bool {
    let b = path.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
        return true;
    }
    b.len() >= 2 && matches!((b[0], b[1]), (b'\\', b'\\') | (b'/', b'/'))
}

fn trim_ending_separators(path: &str) -> &str {
    let mut s = path;
    while s.len() > 3 && matches!(s.as_bytes().last(), Some(b'\\' | b'/')) {
        s = &s[..s.len() - 1];
    }
    s
}

fn windows_path_root(path: &str) -> Option<&str> {
    let b = path.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        let end = if b.len() >= 3 && matches!(b[2], b'\\' | b'/') {
            3
        } else {
            2
        };
        return Some(&path[..end]);
    }
    if b.len() >= 2 && matches!((b[0], b[1]), (b'\\', b'\\') | (b'/', b'/')) {
        let rest = &path[2..];
        let server_end = rest.find(['\\', '/'])?;
        let after_server = &rest[server_end + 1..];
        let share_end = after_server.find(['\\', '/']).unwrap_or(after_server.len());
        return Some(&path[..2 + server_end + 1 + share_end]);
    }
    None
}

fn is_redirected_app_data(path: &str, allowed_unc_roots: &[String]) -> bool {
    let normalized_path = norm_win_slice(path).as_bytes();
    allowed_unc_roots.iter().any(|root| {
        let r = norm_win_slice(root).as_bytes();
        let starts_unc =
            r.len() >= 2 && matches!(r[0], b'\\' | b'/') && matches!(r[1], b'\\' | b'/');
        let is_device_prefix =
            r.len() >= 4 && matches!(r[2], b'?' | b'.') && matches!(r[3], b'\\' | b'/');
        starts_unc
            && !is_device_prefix
            && (win_bytes_eq(normalized_path, r) || is_win_ancestor(r, normalized_path))
    })
}

fn has_relative_traversal(raw: &str) -> bool {
    raw.split(['\\', '/']).any(|seg| seg == "." || seg == "..")
}

/// Returns `true` when `path` denotes a Windows filesystem drive root (`C:\`) or UNC share root (`\\server\share`).
#[must_use]
pub fn is_drive_root(path: &str) -> bool {
    if path.contains('\0') {
        return false;
    }
    let trimmed = norm_win_slice(path);
    if trimmed.is_empty() {
        return false;
    }
    let Some(root) = windows_path_root(trimmed) else {
        return false;
    };
    win_bytes_eq(trimmed.as_bytes(), trim_ending_separators(root).as_bytes())
}

/// Returns `true` if `path` or any non-root ancestor has a blocked reparse point (junction/symlink).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` / `VnCoreError::Failure` on OS inspection failure.
pub fn has_blocked_reparse_point(
    path: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<bool, VnCoreError> {
    let raw = path
        .to_str()
        .ok_or(VnCoreError::InvalidArg("path must be valid UTF-8"))?;
    let normalized = normalize_win_path_key(raw);
    let trimmed = normalized.as_ref();
    let trimmed_root = windows_path_root(trimmed).map_or("", trim_ending_separators);
    let mut current = Some(Path::new(trimmed));
    while let Some(node) = current {
        let Some(node_str) = node.to_str() else {
            break;
        };
        if !trimmed_root.is_empty() && node_str.eq_ignore_ascii_case(trimmed_root) {
            break;
        }
        if let Some(meta) = inspector.inspect_entry(node)?
            && is_reparse_point_attr(meta.attributes)
            && is_blocked_reparse_tag(meta.reparse_tag)
        {
            return Ok(true);
        }
        current = node.parent();
    }
    Ok(false)
}

/// Evaluates delete-path safety and target attributes into bitflags without probing the filesystem by writing.
/// Bits: `1` = valid path, `2` = blocked reparse point present, `4` = entry exists, `8` = is directory.
///
/// # Errors
/// Returns `VnCoreError` on non-UTF-8 paths or OS inspection failures.
pub fn inspect_delete_path_safety(
    path: &Path,
    allowed_unc_roots: &[String],
    inspector: &dyn FileReparseInspector,
) -> Result<u32, VnCoreError> {
    let mut flags = 0u32;
    if validate_delete_path(path, allowed_unc_roots, inspector).is_ok() {
        flags |= 1;
    }
    if has_blocked_reparse_point(path, inspector)? {
        flags |= 2;
    }
    if let Some(meta) = inspector.inspect_entry(path)? {
        flags |= 4;
        if is_directory_attr(meta.attributes) {
            flags |= 8;
        }
    }
    Ok(flags)
}

/// Validates that `path` is a qualified, non-root, non-disallowed-UNC path with no blocked ancestor reparse points.
///
/// # Errors
/// Returns `VnCoreError::Failure` or `VnCoreError::InvalidArg` if any safety check fails.
pub fn validate_delete_path(
    path: &Path,
    allowed_unc_roots: &[String],
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let raw = path
        .to_str()
        .ok_or(VnCoreError::InvalidArg("path must be valid UTF-8"))?;
    if !is_fully_qualified_windows_path(raw) {
        return Err(VnCoreError::Failure(
            "refusing deletion at non-qualified path".to_owned(),
        ));
    }
    if has_relative_traversal(raw) {
        return Err(VnCoreError::Failure(
            "refusing deletion with relative traversal component".to_owned(),
        ));
    }
    let normalized = normalize_win_path_key(raw);
    let trimmed = normalized.as_ref();
    let root = windows_path_root(trimmed)
        .ok_or_else(|| VnCoreError::Failure("refusing deletion without path root".to_owned()))?;
    if trimmed.eq_ignore_ascii_case(trim_ending_separators(root)) {
        return Err(VnCoreError::Failure(
            "refusing deletion at filesystem root".to_owned(),
        ));
    }
    if (raw.starts_with(r"\\") || raw.starts_with("//") || trimmed.starts_with(r"\\"))
        && !is_redirected_app_data(trimmed, allowed_unc_roots)
    {
        return Err(VnCoreError::Failure(
            "refusing deletion at untrusted UNC path".to_owned(),
        ));
    }
    validate_ancestors(trimmed, trim_ending_separators(root), inspector)
}

fn validate_ancestors(
    trimmed: &str,
    trimmed_root: &str,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let mut current = Some(Path::new(trimmed));
    while let Some(ancestor) = current {
        let Some(anc_str) = ancestor.to_str() else {
            break;
        };
        if anc_str.eq_ignore_ascii_case(trimmed_root) {
            break;
        }
        if let Some(meta) = inspector.inspect_entry(ancestor)?
            && is_reparse_point_attr(meta.attributes)
            && is_blocked_reparse_tag(meta.reparse_tag)
        {
            return Err(VnCoreError::Failure(
                "deletion cannot traverse blocked reparse point".to_owned(),
            ));
        }
        current = ancestor.parent();
    }
    Ok(())
}

/// Safely deletes a file, directory tree, or shortcut directory using validation and
/// OS-safe entry removal.
///
/// # Errors
/// Returns `VnCoreError::Failure` if any ancestor or child is a blocked reparse point or I/O fails.
pub fn safe_delete_path(
    path: &Path,
    mode: SafeDeleteMode,
    allowed_unc_roots: &[String],
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    validate_delete_path(path, allowed_unc_roots, inspector)?;
    match mode {
        SafeDeleteMode::File => remove_entry_if_present(path, false, inspector),
        SafeDeleteMode::Directory => delete_directory_tree(path, inspector),
        SafeDeleteMode::ShortcutDirectory => delete_shortcut_dir(path, inspector),
    }
}

fn remove_entry_if_present(
    path: &Path,
    is_directory: bool,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let Some(meta) = inspector.inspect_entry(path)? else {
        return Ok(());
    };
    if is_reparse_point_attr(meta.attributes) && is_blocked_reparse_tag(meta.reparse_tag) {
        return Err(VnCoreError::Failure(
            "deletion blocked by reparse point".to_owned(),
        ));
    }
    if is_directory != is_directory_attr(meta.attributes) {
        return Err(VnCoreError::Failure(
            "deletion target changed type during validation".to_owned(),
        ));
    }
    inspector.remove_entry(path, is_directory)
}

fn enqueue_or_remove_child_for_delete(
    child: PathBuf,
    inspector: &dyn FileReparseInspector,
    stack: &mut Vec<(PathBuf, bool)>,
) -> Result<(), VnCoreError> {
    let Some(child_meta) = inspector.inspect_entry(&child)? else {
        return Ok(());
    };
    if is_reparse_point_attr(child_meta.attributes)
        && is_blocked_reparse_tag(child_meta.reparse_tag)
    {
        return Err(VnCoreError::Failure(
            "deletion blocked by child reparse point".to_owned(),
        ));
    }
    let child_is_dir = is_directory_attr(child_meta.attributes);
    if child_is_dir && !is_reparse_point_attr(child_meta.attributes) {
        stack.push((child, false));
    } else {
        remove_entry_if_present(&child, child_is_dir, inspector)?;
    }
    Ok(())
}

fn expand_dir_for_delete(
    dir: &Path,
    inspector: &dyn FileReparseInspector,
    stack: &mut Vec<(PathBuf, bool)>,
) -> Result<(), VnCoreError> {
    let Some(meta) = inspector.inspect_entry(dir)? else {
        return Ok(());
    };
    if is_reparse_point_attr(meta.attributes) && is_blocked_reparse_tag(meta.reparse_tag) {
        return Err(VnCoreError::Failure(
            "deletion blocked by child reparse point".to_owned(),
        ));
    }
    if !is_directory_attr(meta.attributes) || is_reparse_point_attr(meta.attributes) {
        return remove_entry_if_present(dir, is_directory_attr(meta.attributes), inspector);
    }
    let entries = match fs::read_dir(dir) {
        Ok(iter) => iter,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(VnCoreError::Failure(err.to_string())),
    };
    stack.push((dir.to_path_buf(), true));
    for entry in entries {
        let entry = entry.map_err(|e| VnCoreError::Failure(e.to_string()))?;
        enqueue_or_remove_child_for_delete(entry.path(), inspector, stack)?;
    }
    Ok(())
}

fn scan_dir_reparse_children(
    dir: &Path,
    inspector: &dyn FileReparseInspector,
    stack: &mut Vec<PathBuf>,
) -> Result<(), VnCoreError> {
    let entries = match fs::read_dir(dir) {
        Ok(iter) => iter,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(VnCoreError::Failure(err.to_string())),
    };
    for entry in entries {
        let child = entry
            .map_err(|e| VnCoreError::Failure(e.to_string()))?
            .path();
        let Some(meta) = inspector.inspect_entry(&child)? else {
            continue;
        };
        if is_reparse_point_attr(meta.attributes) && is_blocked_reparse_tag(meta.reparse_tag) {
            return Err(VnCoreError::Failure(
                "deletion blocked by child reparse point".to_owned(),
            ));
        }
        if is_directory_attr(meta.attributes) && !is_reparse_point_attr(meta.attributes) {
            stack.push(child);
        }
    }
    Ok(())
}

fn ensure_no_blocked_reparse_in_tree(
    root: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        scan_dir_reparse_children(&dir, inspector, &mut stack)?;
    }
    Ok(())
}

fn delete_directory_tree(
    path: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let Some(root_meta) = inspector.inspect_entry(path)? else {
        return Ok(());
    };
    if is_reparse_point_attr(root_meta.attributes) && is_blocked_reparse_tag(root_meta.reparse_tag)
    {
        return Err(VnCoreError::Failure(
            "blocked reparse point at target directory".to_owned(),
        ));
    }
    if !is_directory_attr(root_meta.attributes) || is_reparse_point_attr(root_meta.attributes) {
        return remove_entry_if_present(path, is_directory_attr(root_meta.attributes), inspector);
    }
    ensure_no_blocked_reparse_in_tree(path, inspector)?;
    let mut stack = vec![(path.to_path_buf(), false)];
    while let Some((dir, expanded)) = stack.pop() {
        if expanded {
            remove_entry_if_present(&dir, true, inspector)?;
        } else {
            expand_dir_for_delete(&dir, inspector, &mut stack)?;
        }
    }
    Ok(())
}

fn delete_shortcut_dir(
    path: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let Some(meta) = inspector.inspect_entry(path)? else {
        return Ok(());
    };
    if !is_directory_attr(meta.attributes) {
        return Ok(());
    }
    let shortcut = path.join("V-Notch.lnk");
    if let Some(lnk_meta) = inspector.inspect_entry(&shortcut)?
        && is_reparse_point_attr(lnk_meta.attributes)
        && is_blocked_reparse_tag(lnk_meta.reparse_tag)
    {
        return Err(VnCoreError::Failure(
            "shortcut is a blocked reparse point".to_owned(),
        ));
    }
    remove_entry_if_present(&shortcut, false, inspector)?;
    let mut remaining = fs::read_dir(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if remaining.next().is_none() {
        remove_entry_if_present(path, true, inspector)?;
    }
    Ok(())
}

/// Migrates legacy `%LOCALAPPDATA%\VNotch` into `%LOCALAPPDATA%\V-Notch`, preserving conflicts.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `local_app_data` is empty, or `VnCoreError::Failure`
/// when the source tree cannot be inspected, moved, or removed safely.
pub fn migrate_legacy_local_data(
    local_app_data: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    if local_app_data.as_os_str().is_empty() {
        return Err(VnCoreError::InvalidArg("local_app_data cannot be empty"));
    }
    let source = local_app_data.join(LEGACY_DIRECTORY_NAME);
    if inspector.inspect_entry(&source)?.is_none() {
        return Ok(());
    }
    let destination = local_app_data.join(DIRECTORY_NAME);
    ensure_ordinary_ancestors(&source, inspector)?;
    ensure_ordinary_ancestors(&destination, inspector)?;
    let ctx = MigrationContext {
        canonical_root: &destination,
        inspector,
    };
    move_directory_tree(&source, &destination, Path::new(""), &ctx).map(|_| ())
}

struct MigrationContext<'a> {
    canonical_root: &'a Path,
    inspector: &'a dyn FileReparseInspector,
}

fn ensure_ordinary_ancestors(
    path: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    let mut current = Some(path);
    while let Some(node) = current {
        if let Some(FileEntryMeta { attributes, .. }) = inspector.inspect_entry(node)?
            && is_reparse_point_attr(attributes)
        {
            return Err(VnCoreError::Failure(
                "reparse point in migration path".to_owned(),
            ));
        }
        current = node.parent();
    }
    Ok(())
}

fn ensure_safe_dir_all(
    dir: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    ensure_ordinary_ancestors(dir, inspector)?;
    let mut missing = Vec::new();
    let mut cur = dir;
    while !cur.as_os_str().is_empty() && inspector.inspect_entry(cur)?.is_none() {
        missing.push(cur.to_path_buf());
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    for component in missing.into_iter().rev() {
        match fs::create_dir(&component) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(VnCoreError::Failure(err.to_string())),
        }
        let Some(meta) = inspector.inspect_entry(&component)? else {
            return Err(VnCoreError::Failure(
                "created migration directory disappeared".to_owned(),
            ));
        };
        if is_reparse_point_attr(meta.attributes) || !is_directory_attr(meta.attributes) {
            return Err(VnCoreError::Failure(
                "legacy migration directory became a reparse point".to_owned(),
            ));
        }
    }
    Ok(())
}

fn validate_migration_dir_target(
    source: &Path,
    destination: &Path,
    relative: &Path,
    ctx: &MigrationContext<'_>,
) -> Result<PathBuf, VnCoreError> {
    ensure_ordinary_ancestors(source, ctx.inspector)?;
    ensure_ordinary_ancestors(destination, ctx.inspector)?;
    let source_meta = ctx
        .inspector
        .inspect_entry(source)?
        .ok_or(VnCoreError::Failure(
            "legacy migration source disappeared".to_owned(),
        ))?;
    if is_reparse_point_attr(source_meta.attributes) || !is_directory_attr(source_meta.attributes) {
        return Err(VnCoreError::Failure(
            "legacy migration source is not an ordinary directory".to_owned(),
        ));
    }
    let destination_meta = ctx.inspector.inspect_entry(destination)?;
    if destination_meta.is_some_and(|meta| is_reparse_point_attr(meta.attributes)) {
        return Err(VnCoreError::Failure(
            "legacy migration destination is a reparse point".to_owned(),
        ));
    }
    let dest_dir = if destination_meta.is_some_and(|meta| !is_directory_attr(meta.attributes)) {
        conflict_destination(ctx.canonical_root, relative, ctx.inspector)?
    } else {
        destination.to_path_buf()
    };
    ensure_safe_dir_all(&dest_dir, ctx.inspector)?;
    Ok(dest_dir)
}

fn migrate_dir_entry(
    entry: std::io::Result<fs::DirEntry>,
    dest_dir: &Path,
    relative: &Path,
    ctx: &MigrationContext<'_>,
) -> Result<bool, VnCoreError> {
    let child = entry
        .map_err(|e| VnCoreError::Failure(e.to_string()))?
        .path();
    let Some(meta) = ctx.inspector.inspect_entry(&child)? else {
        return Err(VnCoreError::Failure(
            "legacy migration entry disappeared during scan".to_owned(),
        ));
    };
    if is_reparse_point_attr(meta.attributes) {
        return Err(VnCoreError::Failure(
            "legacy migration encountered a reparse point".to_owned(),
        ));
    }
    let Some(name) = child.file_name() else {
        return Err(VnCoreError::Failure(
            "legacy migration encountered an unnamed entry".to_owned(),
        ));
    };
    let (next_rel, next_dst) = (relative.join(name), dest_dir.join(name));
    if is_directory_attr(meta.attributes) {
        move_directory_tree(&child, &next_dst, &next_rel, ctx)
    } else {
        move_single_file(&child, &next_dst, &next_rel, ctx)
    }
}

fn move_directory_tree(
    source: &Path,
    destination: &Path,
    relative: &Path,
    ctx: &MigrationContext<'_>,
) -> Result<bool, VnCoreError> {
    let dest_dir = validate_migration_dir_target(source, destination, relative, ctx)?;
    let entries = fs::read_dir(source).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    let mut has_locked = false;
    for entry in entries {
        has_locked |= migrate_dir_entry(entry, &dest_dir, relative, ctx)?;
    }
    remove_empty_migration_source(source, ctx.inspector, has_locked)?;
    Ok(has_locked)
}

fn remove_empty_migration_source(
    source: &Path,
    inspector: &dyn FileReparseInspector,
    has_locked: bool,
) -> Result<(), VnCoreError> {
    let mut remaining = fs::read_dir(source).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if remaining.next().is_some() {
        if has_locked {
            return Ok(());
        }
        return Err(VnCoreError::Failure(
            "legacy migration left entries in the source directory".to_owned(),
        ));
    }
    let meta = inspector
        .inspect_entry(source)?
        .ok_or(VnCoreError::Failure(
            "legacy migration source disappeared before removal".to_owned(),
        ))?;
    if is_reparse_point_attr(meta.attributes) || !is_directory_attr(meta.attributes) {
        return Err(VnCoreError::Failure(
            "legacy migration source became a reparse point".to_owned(),
        ));
    }
    inspector.remove_entry(source, true)
}

fn validate_ordinary_file_src(
    src: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<(), VnCoreError> {
    ensure_ordinary_ancestors(src, inspector)?;
    let meta = inspector.inspect_entry(src)?.ok_or(VnCoreError::Failure(
        "legacy migration source file disappeared".to_owned(),
    ))?;
    if is_reparse_point_attr(meta.attributes) || is_directory_attr(meta.attributes) {
        return Err(VnCoreError::Failure(
            "legacy migration source entry is not an ordinary file".to_owned(),
        ));
    }
    Ok(())
}

fn is_windows_sharing_or_lock_error(err: &std::io::Error) -> bool {
    matches!(err.raw_os_error(), Some(32 | 33))
}

fn move_single_file(
    src: &Path,
    dst: &Path,
    relative: &Path,
    ctx: &MigrationContext<'_>,
) -> Result<bool, VnCoreError> {
    validate_ordinary_file_src(src, ctx.inspector)?;
    ensure_ordinary_ancestors(dst, ctx.inspector)?;
    let dst_meta = ctx.inspector.inspect_entry(dst)?;
    if dst_meta.is_some_and(|meta| is_reparse_point_attr(meta.attributes)) {
        return Err(VnCoreError::Failure(
            "legacy migration destination entry is a reparse point".to_owned(),
        ));
    }
    let target = if dst_meta.is_some() {
        conflict_destination(ctx.canonical_root, relative, ctx.inspector)?
    } else {
        dst.to_path_buf()
    };
    if let Some(parent) = target.parent() {
        ensure_safe_dir_all(parent, ctx.inspector)?;
    }
    if ctx.inspector.inspect_entry(&target)?.is_some() {
        return Err(VnCoreError::Failure(
            "legacy migration destination is invalid or appeared concurrently".to_owned(),
        ));
    }
    match fs::rename(src, &target) {
        Ok(()) => Ok(false),
        Err(err) if is_windows_sharing_or_lock_error(&err) => Ok(true),
        Err(err) => Err(VnCoreError::Failure(err.to_string())),
    }
}

fn conflict_destination(
    canonical_root: &Path,
    relative: &Path,
    inspector: &dyn FileReparseInspector,
) -> Result<PathBuf, VnCoreError> {
    let base = canonical_root.join(MIGRATION_CONFLICTS_DIR).join(relative);
    ensure_ordinary_ancestors(&base, inspector)?;
    if let Some(meta) = inspector.inspect_entry(&base)? {
        if is_reparse_point_attr(meta.attributes) {
            return Err(VnCoreError::Failure(
                "legacy migration conflict path is a reparse point".to_owned(),
            ));
        }
    } else {
        return Ok(base);
    }
    for _ in 0..64 {
        let nonce = CONFLICT_NONCE.fetch_add(1, Ordering::Relaxed);
        let mut os = base.as_os_str().to_os_string();
        os.push(format!(".{nonce:016x}"));
        let candidate = PathBuf::from(os);
        match inspector.inspect_entry(&candidate)? {
            Some(meta) if is_reparse_point_attr(meta.attributes) => {
                return Err(VnCoreError::Failure(
                    "legacy migration conflict path is a reparse point".to_owned(),
                ));
            }
            Some(_) => {}
            None => return Ok(candidate),
        }
    }
    Err(VnCoreError::Failure(
        "failed to allocate unique legacy migration conflict path".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    struct FakeInspector(HashMap<String, FileEntryMeta>);

    impl FileReparseInspector for FakeInspector {
        fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
            let key = path.to_string_lossy().to_ascii_lowercase();
            Ok(self.0.get(&key).copied())
        }
    }

    #[test]
    fn reparse_tag_and_overlap_rules_match_policy() {
        assert!(is_blocked_reparse_tag(0x0000_0000));
        assert!(is_blocked_reparse_tag(0xA000_000C));
        assert!(!is_blocked_reparse_tag(0x9000_001A));
        assert!(!is_blocked_reparse_tag(0x8000_0017));

        assert!(paths_overlap(r"C:\Temp\VNotch\", r"c:\temp\vnotch"));
        assert!(paths_overlap(
            r"C:\Temp\VNotch",
            r"C:\Temp\VNotch\sub\a.txt"
        ));
        assert!(!paths_overlap(r"C:\Temp\VNotch", r"C:\Temp\VNotch2"));
    }

    #[test]
    fn validate_delete_path_rejects_blocked_ancestor_reparse_point() {
        let mut map = HashMap::new();
        map.insert(
            r"c:\safe\junction".to_owned(),
            FileEntryMeta {
                attributes: FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT,
                reparse_tag: 0xA000_0003,
            },
        );
        let inspector = FakeInspector(map);
        assert!(
            validate_delete_path(Path::new(r"C:\safe\junction\file.txt"), &[], &inspector).is_err()
        );
        assert!(validate_delete_path(Path::new(r"relative\file.txt"), &[], &inspector).is_err());
        assert!(validate_delete_path(Path::new(r"C:\"), &[], &inspector).is_err());
        assert!(
            validate_delete_path(Path::new(r"\\server\share\file.txt"), &[], &inspector).is_err()
        );
    }

    #[test]
    fn validate_delete_path_rejects_slash_unc_and_dot_traversal() {
        let inspector = FakeInspector(HashMap::new());
        assert!(
            validate_delete_path(Path::new("//server/share/file.txt"), &[], &inspector).is_err()
        );
        let allowed = vec![r"\\server\share\V-Notch".to_owned()];
        assert!(
            validate_delete_path(
                Path::new("//server/share/V-Notch/cache.bin"),
                &allowed,
                &inspector
            )
            .is_ok()
        );
        assert!(
            validate_delete_path(
                Path::new("//server/share/other/file.txt"),
                &allowed,
                &inspector
            )
            .is_err()
        );
        assert!(
            validate_delete_path(Path::new(r"C:\safe\junction\..\file.txt"), &[], &inspector)
                .is_err()
        );
        assert!(validate_delete_path(Path::new(r"C:\safe\.\file.txt"), &[], &inspector).is_err());
    }

    // Windows Miri rejects `CreateFileW` access mode `0x1` inside `std::fs::remove_dir_all`.
    #[cfg(not(miri))]
    struct TestTempDir(PathBuf);
    #[cfg(not(miri))]
    impl TestTempDir {
        fn new(name: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("vnotch-core-{name}-{id}"));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    #[cfg(not(miri))]
    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(not(miri))]
    struct StdMetaInspector;
    #[cfg(not(miri))]
    impl FileReparseInspector for StdMetaInspector {
        fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
            match fs::symlink_metadata(path) {
                Ok(meta) => Ok(Some(FileEntryMeta {
                    attributes: if meta.is_dir() {
                        FILE_ATTRIBUTE_DIRECTORY
                    } else {
                        0
                    },
                    reparse_tag: 0,
                })),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(VnCoreError::Failure(e.to_string())),
            }
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn migrate_legacy_local_data_preserves_repeated_conflicts() {
        let temp = TestTempDir::new("migrate");
        let legacy = temp.path().join(LEGACY_DIRECTORY_NAME);
        let canonical = temp.path().join(DIRECTORY_NAME);
        fs::create_dir_all(legacy.join("nested")).unwrap();
        fs::create_dir_all(&canonical).unwrap();
        fs::write(legacy.join("settings.json"), "legacy-v1").unwrap();
        fs::write(legacy.join("nested").join("weights.bin"), "weights").unwrap();
        fs::write(canonical.join("settings.json"), "canonical-current").unwrap();

        migrate_legacy_local_data(temp.path(), &StdMetaInspector).unwrap();
        assert!(!legacy.exists());
        let conflicts = canonical.join(MIGRATION_CONFLICTS_DIR);
        assert_eq!(
            fs::read_to_string(canonical.join("settings.json")).unwrap(),
            "canonical-current"
        );
        assert_eq!(
            fs::read_to_string(conflicts.join("settings.json")).unwrap(),
            "legacy-v1"
        );
        assert_eq!(
            fs::read_to_string(canonical.join("nested/weights.bin")).unwrap(),
            "weights"
        );

        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("settings.json"), "legacy-v2").unwrap();
        migrate_legacy_local_data(temp.path(), &StdMetaInspector).unwrap();
        assert_eq!(fs::read_dir(conflicts).unwrap().count(), 2);
    }

    #[cfg(not(miri))]
    #[test]
    fn migrate_legacy_local_data_reports_destination_failures() {
        let temp = TestTempDir::new("migrate-error");
        let legacy = temp.path().join(LEGACY_DIRECTORY_NAME);
        let destination = temp.path().join(DIRECTORY_NAME);
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("settings.json"), "legacy").unwrap();
        fs::write(&destination, "destination-file").unwrap();

        assert!(migrate_legacy_local_data(temp.path(), &StdMetaInspector).is_err());
        assert!(legacy.join("settings.json").exists());
    }

    #[test]
    fn drive_root_and_delete_safety_flags_match_policy() {
        assert!(is_drive_root(r"C:\"));
        assert!(is_drive_root(r"\\server\share\"));
        assert!(!is_drive_root(r"C:\VNotch"));
        assert!(!is_drive_root(""));

        let mut entries = HashMap::new();
        entries.insert(
            r"c:\safe\dir".to_owned(),
            FileEntryMeta {
                attributes: FILE_ATTRIBUTE_DIRECTORY,
                reparse_tag: 0,
            },
        );
        entries.insert(
            r"c:\bad\link".to_owned(),
            FileEntryMeta {
                attributes: FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY,
                reparse_tag: 0xA000_0003,
            },
        );
        let inspector = FakeInspector(entries);
        assert_eq!(
            inspect_delete_path_safety(Path::new(r"C:\safe\dir"), &[], &inspector).unwrap(),
            1 | 4 | 8
        );
        assert_eq!(
            inspect_delete_path_safety(Path::new(r"C:\bad\link"), &[], &inspector).unwrap(),
            2 | 4 | 8
        );
        assert!(!has_blocked_reparse_point(Path::new(r"C:\safe\dir"), &inspector).unwrap());
        assert!(has_blocked_reparse_point(Path::new(r"C:\bad\link"), &inspector).unwrap());
    }

    #[cfg(not(miri))]
    #[test]
    fn safe_delete_directory_removes_bottom_up_via_inspector() {
        use parking_lot::Mutex;

        struct RecordingInspector {
            removed: Mutex<Vec<(String, bool)>>,
        }
        impl FileReparseInspector for RecordingInspector {
            fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
                StdMetaInspector.inspect_entry(path)
            }
            fn remove_entry(&self, path: &Path, is_directory: bool) -> Result<(), VnCoreError> {
                self.removed
                    .lock()
                    .push((path.to_string_lossy().into_owned(), is_directory));
                if is_directory {
                    fs::remove_dir(path).map_err(|e| VnCoreError::Failure(e.to_string()))
                } else {
                    fs::remove_file(path).map_err(|e| VnCoreError::Failure(e.to_string()))
                }
            }
        }

        let temp = TestTempDir::new("safe-delete-bottom-up");
        let target = temp.path().join("tree");
        fs::create_dir_all(target.join("nested")).unwrap();
        fs::write(target.join("top.txt"), "top").unwrap();
        fs::write(target.join("nested").join("leaf.txt"), "leaf").unwrap();

        let inspector = RecordingInspector {
            removed: Mutex::new(Vec::new()),
        };
        safe_delete_path(&target, SafeDeleteMode::Directory, &[], &inspector).unwrap();
        assert!(!target.exists());
        let ops = inspector.removed.lock();
        assert_eq!(ops.len(), 4);
        assert!(ops.last().unwrap().1);
    }

    #[cfg(not(miri))]
    struct BlockedChildInspector {
        blocked: PathBuf,
        removed: parking_lot::Mutex<Vec<PathBuf>>,
    }
    #[cfg(not(miri))]
    impl FileReparseInspector for BlockedChildInspector {
        fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
            if path == self.blocked {
                return Ok(Some(FileEntryMeta {
                    attributes: FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT,
                    reparse_tag: 0xA000_0003,
                }));
            }
            StdMetaInspector.inspect_entry(path)
        }
        fn remove_entry(&self, path: &Path, is_directory: bool) -> Result<(), VnCoreError> {
            self.removed.lock().push(path.to_path_buf());
            if is_directory {
                fs::remove_dir(path).map_err(|e| VnCoreError::Failure(e.to_string()))
            } else {
                fs::remove_file(path).map_err(|e| VnCoreError::Failure(e.to_string()))
            }
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn safe_delete_directory_preserves_siblings_when_blocked_reparse_child_exists() {
        let temp = TestTempDir::new("safe-delete-blocked-child");
        let target = temp.path().join("owned");
        let sibling = target.join("first.txt");
        let blocked = target.join("link");
        fs::create_dir_all(&blocked).unwrap();
        fs::write(&sibling, "original data").unwrap();

        let inspector = BlockedChildInspector {
            blocked,
            removed: parking_lot::Mutex::new(Vec::new()),
        };
        assert!(safe_delete_path(&target, SafeDeleteMode::Directory, &[], &inspector).is_err());
        assert!(sibling.exists());
        assert!(inspector.removed.lock().is_empty());
    }
}
