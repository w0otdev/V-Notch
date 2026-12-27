//! Desktop persistence and filesystem operations used by the WPF presentation shell.
use crate::abi::VnStatus;
use crate::handles::HandleRegistry;
use crate::sys::fs::Win32ReparseInspector;
use parking_lot::Mutex;
use serde::Deserialize;
use std::collections::HashSet;
use std::io::Read as _;
use std::path::Path;
use vnotch_core::seam::FileReparseInspector as _;
use vnotch_core::security::paths::{
    SafeDeleteMode, is_directory_attr, is_reparse_point_attr, safe_delete_path,
    validate_delete_path,
};

struct Notices {
    path: String,
    seen: HashSet<String>,
}
static NOTICES: HandleRegistry<Mutex<Notices>> = HandleRegistry::new();

pub(crate) fn create_notices(path: &str) -> Result<i64, VnStatus> {
    let mut bytes = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        let _ = file.take(65537).read_to_end(&mut bytes);
    }
    let seen = if bytes.len() <= 65536 {
        String::from_utf8_lossy(&bytes)
            .trim_start_matches('﻿')
            .lines()
            .map(str::to_owned)
            .collect()
    } else {
        HashSet::new()
    };
    NOTICES
        .insert(Mutex::new(Notices {
            path: path.to_owned(),
            seen,
        }))
        .map_err(|_| VnStatus::Fail)
}

pub(crate) fn notice_action(handle: i64, op: u32, key: &str) -> Result<bool, VnStatus> {
    if op == 2 {
        return Ok(NOTICES.remove(handle));
    }
    if op > 1 || key.len() > 256 || key.contains(['\r', '\n']) {
        return Err(VnStatus::InvalidArg);
    }
    let state = NOTICES.acquire(handle).ok_or(VnStatus::InvalidArg)?;
    let mut state = state.lock();
    if op == 0 {
        return Ok(state.seen.contains(key));
    }
    if state.seen.len() >= 1024 {
        return Err(VnStatus::LimitExceeded);
    }
    if !state.seen.insert(key.to_owned()) {
        return Ok(false);
    }
    let mut keys: Vec<_> = state.seen.iter().map(String::as_str).collect();
    keys.sort_unstable();
    let _ = super::m03::settings_transfer::write(&state.path, &keys.join("\n"));
    Ok(true)
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
pub(crate) enum Request {
    FileExists { path: String },
    DirectoryExists { path: String },
    EnsureDirectory { path: String },
    DeleteFile { path: String },
    ClearCacheDirectories { path: String },
    ClearCacheFiles { path: String, base: String },
    GpuPreference { path: String, preference: u32 },
}

pub(crate) fn execute(request: Request) -> Result<serde_json::Value, VnStatus> {
    use serde_json::json;
    match request {
        Request::FileExists { path } => Ok(json!(Path::new(&path).is_file())),
        Request::DirectoryExists { path } => Ok(json!(Path::new(&path).is_dir())),
        Request::EnsureDirectory { path } => {
            validate_delete_path(Path::new(&path), &[], &Win32ReparseInspector)
                .map_err(|e| VnStatus::from(&e))?;
            std::fs::create_dir_all(path).map_err(|_| VnStatus::Fail)?;
            Ok(json!(true))
        }
        Request::DeleteFile { path } => Ok(json!(delete_file(Path::new(&path)))),
        Request::ClearCacheDirectories { path } => Ok(json!(clear_directories(Path::new(&path)))),
        Request::ClearCacheFiles { path, base } => Ok(json!(
            u32::from(delete_file(&Path::new(&path).join("source_cache.json")))
                + u32::from(delete_file(&Path::new(&base).join("vnotch-debug.log.old")))
        )),
        Request::GpuPreference { path, preference } => {
            super::setup_reg::set_gpu_preference(&path, preference)
                .map_err(|e| VnStatus::from(&e))?;
            Ok(json!(true))
        }
    }
}

fn delete_file(path: &Path) -> bool {
    let Ok(Some(meta)) = Win32ReparseInspector.inspect_entry(path) else {
        return false;
    };
    !is_reparse_point_attr(meta.attributes)
        && !is_directory_attr(meta.attributes)
        && safe_delete_path(path, SafeDeleteMode::File, &[], &Win32ReparseInspector).is_ok()
}

fn clear_directories(root: &Path) -> u32 {
    [
        "cache",
        "canvas_cache",
        "lyrics_cache",
        "thumbnails",
        "temp",
    ]
    .iter()
    .map(|name| clear_tree(&root.join(name)))
    .sum()
}

fn is_safe_non_reparse_dir(path: &Path) -> bool {
    let Ok(Some(meta)) = Win32ReparseInspector.inspect_entry(path) else {
        return false;
    };
    !is_reparse_point_attr(meta.attributes) && is_directory_attr(meta.attributes)
}

fn clear_tree_entry(path: &Path) -> u32 {
    use std::os::windows::fs::MetadataExt;
    let Ok(Some(win_meta)) = Win32ReparseInspector.inspect_entry(path) else {
        return 0;
    };
    if is_reparse_point_attr(win_meta.attributes) {
        return 0;
    }
    let Ok(meta) = path.symlink_metadata() else {
        return 0;
    };
    if meta.file_type().is_symlink() || (meta.file_attributes() & 0x400) != 0 {
        return 0;
    }
    if is_directory_attr(win_meta.attributes) || meta.is_dir() {
        clear_tree(path)
    } else {
        u32::from(delete_file(path))
    }
}

fn clear_tree(root: &Path) -> u32 {
    if validate_delete_path(root, &[], &Win32ReparseInspector).is_err()
        || !is_safe_non_reparse_dir(root)
    {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| clear_tree_entry(&entry.path()))
        .sum()
}
