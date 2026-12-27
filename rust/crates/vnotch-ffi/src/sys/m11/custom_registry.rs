//! Native custom-model manifest registry and atomic persistence.
use crate::abi::VnStatus;
use crate::sys::fs::Win32ReparseInspector;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use vnotch_core::security::paths::{SafeDeleteMode, safe_delete_path, validate_delete_path};
use vnotch_core::translation::{custom_manifest::CustomManifest, policy::is_valid_custom_model_id};

/// Verified metadata owned by a single translation profile.
pub struct Registry {
    root: PathBuf,
    profiles: BTreeMap<String, CustomManifest>,
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
pub(crate) enum Command {
    List,
    Forget {
        id: String,
    },
    Commit {
        id: String,
        manifest: CustomManifest,
    },
    Rollback {
        id: String,
    },
}
impl Registry {
    /// Load validated metadata, excluding legacy references to external files.
    #[must_use]
    pub fn installed(root: &Path) -> BTreeMap<String, CustomManifest> {
        let Ok(mut registry) = Self::new(&root.to_string_lossy()) else {
            return BTreeMap::new();
        };
        registry
            .profiles
            .retain(|_, model| model.model_path.is_none());
        registry.profiles
    }

    /// Commit the same two markers as the managed importer.
    ///
    /// # Errors
    /// Returns an error when validation or atomic persistence fails.
    pub fn install(root: &Path, id: String, manifest: CustomManifest) -> Result<(), VnStatus> {
        let mut registry = Self::new(&root.to_string_lossy())?;
        registry
            .command(Command::Commit { id, manifest })
            .map(|_| ())
    }
    pub(crate) fn new(path: &str) -> Result<Self, VnStatus> {
        let root = std::path::absolute(path).map_err(|_| VnStatus::InvalidArg)?;
        let mut profiles = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let id = entry.file_name().to_string_lossy().into_owned();
                if !is_valid_custom_model_id(&id) {
                    continue;
                }
                if let Some(manifest) = read_manifest(&entry.path()).filter(|m| m.valid(&id)) {
                    profiles.insert(id, manifest);
                }
            }
        }
        Ok(Self { root, profiles })
    }
    pub(crate) fn command(&mut self, command: Command) -> Result<Value, VnStatus> {
        match command {
            Command::List => Ok(json!(
                self.profiles
                    .iter()
                    .map(|(id, manifest)| json!({"id": id, "manifest": manifest}))
                    .collect::<Vec<_>>()
            )),
            Command::Forget { id } => {
                if !is_valid_custom_model_id(&id) {
                    return Err(VnStatus::InvalidArg);
                }
                self.profiles.remove(&id);
                Ok(json!(true))
            }
            Command::Commit { id, manifest } => {
                if !manifest.valid(&id) {
                    return Err(VnStatus::InvalidArg);
                }
                self.persist(&id, &manifest)?;
                self.profiles.insert(id, manifest);
                Ok(json!(true))
            }
            Command::Rollback { id } => {
                self.rollback(&id);
                Ok(json!(true))
            }
        }
    }
    fn persist(&self, id: &str, manifest: &CustomManifest) -> Result<(), VnStatus> {
        let dir = self.root.join(id);
        validate_delete_path(&dir, &[], &Win32ReparseInspector).map_err(|e| VnStatus::from(&e))?;
        let _lease = crate::sys::app_file_cleanup::CleanupLease::acquire(&dir)
            .map_err(|e| VnStatus::from(&e))?;
        let json = serde_json::to_string(manifest).map_err(|_| VnStatus::Fail)?;
        super::super::m03::settings_transfer::write(
            &dir.join("verified.txt").to_string_lossy(),
            &manifest.hash,
        )?;
        super::super::m03::settings_transfer::write(
            &dir.join("custom.json").to_string_lossy(),
            &json,
        )
    }
    fn rollback(&self, id: &str) {
        if !is_valid_custom_model_id(id) || self.profiles.contains_key(id) {
            return;
        }
        let dir = self.root.join(id);
        let _ = safe_delete_path(&dir, SafeDeleteMode::Directory, &[], &Win32ReparseInspector);
    }
}
fn read_manifest(dir: &Path) -> Option<CustomManifest> {
    let file = std::fs::File::open(dir.join("custom.json")).ok()?;
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 8192 {
        return None;
    }
    serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forget_rejects_invalid_id_and_rollback_safely_deletes_dir() {
        let root = std::env::temp_dir().join(format!("vnotch-creg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let id = "custom-0123456789abcdef0123456789abcdef";
        let staged = root.join(id);
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("custom.json.part"), b"{}").unwrap();

        let mut reg = Registry::new(&root.to_string_lossy()).unwrap();
        assert_eq!(
            reg.command(Command::Forget {
                id: "../evil".to_owned(),
            }),
            Err(VnStatus::InvalidArg)
        );
        assert!(reg.command(Command::Rollback { id: id.to_owned() }).is_ok());
        assert!(!staged.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
