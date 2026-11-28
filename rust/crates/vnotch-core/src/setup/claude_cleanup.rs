//! Modular Claude Code usage bridge cleanup seam for `vnotch-uninstall`.
//!
//! M05 (`ai_usage::claude_bridge`) has not merged onto `development` yet; once M05 lands,
//! `vnotch-uninstall` can delegate directly to `crate::ai_usage::claude_bridge::remove`.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::error::VnCoreError;
use crate::seam::FileReparseInspector;
use crate::security::paths::{is_reparse_point_attr, validate_delete_path};

const MAX_CLAUDE_SETTINGS_BYTES: usize = 1024 * 1024;
static CLAUDE_TMP_NONCE: AtomicU64 = AtomicU64::new(1);

/// Builds the PowerShell status-line bridge command matching `ClaudeUsageBridge.Command`.
#[must_use]
pub fn build_claude_bridge_command(script_path: &str) -> String {
    let escaped = script_path.replace('\'', "''");
    format!("powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File '{escaped}'")
}

struct ClaudePathPolicy<'a> {
    allowed_unc_roots: &'a [String],
    inspector: &'a dyn FileReparseInspector,
}

/// Removes V-Notch's `statusLine` entry from Claude's `settings.json` and deletes `claude.json`.
///
/// Preserves custom user `statusLine` commands untouched and skips reparse points.
///
/// # Errors
/// Returns [`VnCoreError`] if settings exceed 1 MiB, contain invalid JSON, or point to links.
pub fn remove_claude_usage_bridge(
    data_dir: &Path,
    settings_path: &Path,
    allowed_unc_roots: &[String],
    inspector: &dyn FileReparseInspector,
) -> Result<bool, VnCoreError> {
    if !settings_path.exists() {
        return Ok(false);
    }
    let policy = ClaudePathPolicy {
        allowed_unc_roots,
        inspector,
    };
    ensure_no_reparse_ancestors(settings_path, &policy)?;
    let original = read_bounded_utf8(settings_path, MAX_CLAUDE_SETTINGS_BYTES)?;
    let mut root: Value = serde_json::from_str(&original)
        .map_err(|_| VnCoreError::InvalidArg("Invalid Claude settings."))?;
    let Some(obj) = root.as_object_mut() else {
        return Err(VnCoreError::InvalidArg("Invalid Claude settings."));
    };
    let expected_cmd =
        build_claude_bridge_command(&data_dir.join("claude-statusline.ps1").to_string_lossy());
    let matches_bridge = obj
        .get("statusLine")
        .and_then(Value::as_object)
        .and_then(|line| line.get("command"))
        .and_then(Value::as_str)
        .is_some_and(|cmd| cmd == expected_cmd);
    if !matches_bridge {
        return Ok(false);
    }
    let _ = obj.remove("statusLine");
    write_settings_atomic(settings_path, &root, &original, &policy)?;

    let claude_json = data_dir.join("claude.json");
    ensure_no_reparse_ancestors(&claude_json, &policy)?;
    if claude_json.exists() {
        fs::remove_file(&claude_json).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    }
    Ok(true)
}

fn ensure_no_reparse_ancestors(
    path: &Path,
    policy: &ClaudePathPolicy<'_>,
) -> Result<(), VnCoreError> {
    validate_delete_path(path, policy.allowed_unc_roots, policy.inspector)?;
    let mut current = Some(path);
    while let Some(node) = current {
        if let Some(meta) = policy.inspector.inspect_entry(node)?
            && is_reparse_point_attr(meta.attributes)
        {
            return Err(VnCoreError::Failure(
                "Usage files cannot follow symbolic links or junctions.".to_owned(),
            ));
        }
        current = node.parent();
    }
    Ok(())
}

fn read_bounded_utf8(path: &Path, max_bytes: usize) -> Result<String, VnCoreError> {
    let meta = fs::metadata(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if meta.len() > max_bytes as u64 {
        return Err(VnCoreError::LimitExceeded("Usage file too large."));
    }
    let bytes = fs::read(path).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    if bytes.len() > max_bytes {
        return Err(VnCoreError::LimitExceeded("Usage file too large."));
    }
    String::from_utf8(bytes).map_err(|_| VnCoreError::InvalidArg("Invalid Claude settings."))
}

fn next_claude_temp_file_name() -> String {
    let nonce = CLAUDE_TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    format!(".vnotch-claude-{}-{nonce}.tmp", std::process::id())
}

fn write_settings_atomic(
    path: &Path,
    root: &Value,
    original: &str,
    policy: &ClaudePathPolicy<'_>,
) -> Result<(), VnCoreError> {
    ensure_no_reparse_ancestors(path, policy)?;
    let current = read_bounded_utf8(path, MAX_CLAUDE_SETTINGS_BYTES)?;
    if current != original {
        return Err(VnCoreError::Failure(
            "Claude settings changed during setup. Retry.".to_owned(),
        ));
    }
    let mut formatted =
        serde_json::to_string_pretty(root).map_err(|e| VnCoreError::Failure(e.to_string()))?;
    formatted.push('\n');
    let parent = path
        .parent()
        .ok_or_else(|| VnCoreError::Failure("missing parent dir".to_owned()))?;
    let temp = parent.join(next_claude_temp_file_name());
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    f.write_all(formatted.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
    drop(f);
    if let Err(err) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(VnCoreError::Failure(err.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam::FileEntryMeta;

    struct StdInspector;
    impl FileReparseInspector for StdInspector {
        fn inspect_entry(&self, path: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
            match fs::symlink_metadata(path) {
                Ok(m) => Ok(Some(FileEntryMeta {
                    attributes: if m.is_dir() { 0x10 } else { 0x80 },
                    reparse_tag: 0,
                })),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(VnCoreError::Failure(e.to_string())),
            }
        }
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn removes_matching_status_line_and_preserves_custom_command() {
        let root = std::env::temp_dir().join(format!("vnotch-claude-{}", std::process::id()));
        let (data_dir, claude_dir) = (root.join("ai-usage"), root.join(".claude"));
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&claude_dir).unwrap();
        let settings_path = claude_dir.join("settings.json");
        let cmd =
            build_claude_bridge_command(&data_dir.join("claude-statusline.ps1").to_string_lossy());
        let initial = serde_json::json!({
            "theme": "dark",
            "statusLine": { "type": "command", "command": cmd }
        });
        fs::write(&settings_path, initial.to_string()).unwrap();
        fs::write(data_dir.join("claude.json"), "{}").unwrap();

        assert!(remove_claude_usage_bridge(&data_dir, &settings_path, &[], &StdInspector).unwrap());
        assert!(!data_dir.join("claude.json").exists());
        let updated: Value =
            serde_json::from_str(&fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert!(updated.get("statusLine").is_none());

        let custom = serde_json::json!({ "statusLine": { "command": "custom-tool" } });
        fs::write(&settings_path, custom.to_string()).unwrap();
        assert!(
            !remove_claude_usage_bridge(&data_dir, &settings_path, &[], &StdInspector).unwrap()
        );
        assert!(
            serde_json::from_str::<Value>(&fs::read_to_string(&settings_path).unwrap())
                .unwrap()
                .get("statusLine")
                .is_some()
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn allows_redirected_unc_root_and_uses_monotonic_temp_names() {
        struct MockNormalInspector;
        impl FileReparseInspector for MockNormalInspector {
            fn inspect_entry(&self, _: &Path) -> Result<Option<FileEntryMeta>, VnCoreError> {
                Ok(Some(FileEntryMeta {
                    attributes: 0x80,
                    reparse_tag: 0,
                }))
            }
        }
        let unc_settings = Path::new(r"\\fileserver\profiles\alice\.claude\settings.json");
        let allowed = [r"\\fileserver\profiles\alice".to_owned()];
        let allowed_policy = ClaudePathPolicy {
            allowed_unc_roots: &allowed,
            inspector: &MockNormalInspector,
        };
        let empty_policy = ClaudePathPolicy {
            allowed_unc_roots: &[],
            inspector: &MockNormalInspector,
        };
        assert!(ensure_no_reparse_ancestors(unc_settings, &allowed_policy).is_ok());
        assert!(ensure_no_reparse_ancestors(unc_settings, &empty_policy).is_err());
        assert_ne!(next_claude_temp_file_name(), next_claude_temp_file_name());
    }
}
