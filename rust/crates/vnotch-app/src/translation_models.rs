//! Built-in model management for the isolated native profile. M11 owns file
//! verification, staged imports, partial downloads and the installation marker.
use crate::Result;
use vnotch_core::translation::custom_manifest::CustomManifest;
use vnotch_rust::sys::m11::custom_registry::Registry;

#[path = "translation_backend.rs"]
pub mod backend;
#[path = "translation_rates.rs"]
mod rates;
#[path = "translation_view.rs"]
pub mod view;
use crossbeam_channel::{Receiver, bounded};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use vnotch_core::seam::CrossProcessLock;
use vnotch_core::settings::NotchSettings;
use vnotch_core::translation::policy::{
    BUILTIN_GGUF_CATALOG, BuiltinModelProfile, ModelAsset, PromptKind,
};
use vnotch_rust::sys::m03::Win32CrossProcessLock;
use vnotch_rust::sys::m11::runtime_dl::{
    BuiltinModelDownloadReq, ModelStoreAssetSpec, ModelStoreFsRequest, build_m11_http_client,
    download_builtin_model_with_progress, run_model_store_fs_op,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_locks_share_case_variants_but_isolate_different_models() -> Result<()> {
        assert_eq!(model_lock("Models/Foo")?, model_lock("Models/foo")?);
        assert_ne!(model_lock("Models/Foo")?, model_lock("Models/bar")?);
        Ok(())
    }

    #[test]
    fn local_only_and_unknown_ids_cannot_start_a_download() {
        let mut data = NotchSettings {
            enable_local_only_mode: true,
            ..Default::default()
        };
        assert!(Job::start(&data, Operation::Download, None, None).is_err());
        data.enable_local_only_mode = false;
        data.translation_model_id = "../other".into();
        assert!(Job::start(&data, Operation::Download, None, None).is_err());
        assert!(Job::start(&data, Operation::Remove, None, None).is_err());
    }

    #[test]
    fn local_import_verifies_bytes_and_preserves_previous_install_on_bad_input() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("VNotch-Models-{}", std::process::id()));
        let src = dir.join("source");
        std::fs::create_dir_all(&src)?;
        let original = b"local model fixture";
        let file = src.join("example.bin");
        std::fs::write(&file, original)?;
        let mut req = manifest(&dir, &LITE)?;
        req.source_folder = Some(src.to_str().unwrap().to_owned());
        req.assets = vec![ModelStoreAssetSpec {
            name: "example.bin".into(),
            remote_path: "example.bin".into(),
            size: u64::try_from(original.len())?,
            sha256: vnotch_core::translation::policy::sha256_hex(original),
        }];
        let signal = Signal::default();
        assert!(execute(Operation::Import, &req, &signal)?);
        assert!(execute(Operation::Check, &req, &signal)?);
        std::fs::write(&file, vec![0; original.len()])?;
        assert!(execute(Operation::Import, &req, &signal).is_err());
        assert_eq!(
            std::fs::read(Path::new(&req.root).join("example.bin"))?,
            original
        );
        assert!(!execute(Operation::Remove, &req, &signal)?);
        assert!(file.exists());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn staged_custom_import_keeps_the_original_on_duplicates_or_invalid_gguf() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("VNotch-Custom-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let source = dir.join("Synthetic.gguf");
        let mut fixture = [0_u8; 32];
        fixture[..4].copy_from_slice(b"GGUF");
        fixture[4] = 3;
        fixture[8] = 1;
        std::fs::write(&source, fixture)?;
        let root = dir.join("Models");
        let profiles = update_custom(&root, Custom::Import(source.clone(), PromptKind::Hunyuan))?;
        let (id, entry) = profiles
            .first_key_value()
            .ok_or("custom import lost manifest")?;
        assert_eq!(entry.prompt_kind, 2);
        assert!(update_custom(&root, Custom::Import(source.clone(), PromptKind::General)).is_err());
        std::fs::write(&source, b"invalid")?;
        assert!(update_custom(&root, Custom::Import(source.clone(), PromptKind::General)).is_err());
        assert_eq!(std::fs::read(root.join(id).join("model.gguf"))?, fixture);
        assert_eq!(std::fs::read_dir(&root)?.count(), 1);
        let spec = custom_spec(&root, id)?;
        assert!(execute(Operation::Check, &spec, &Signal::default())?);
        std::fs::remove_file(root.join(id).join("model.gguf"))?;
        assert!(!execute(Operation::Check, &spec, &Signal::default())?);
        assert!(update_custom(&root, Custom::Remove(id.clone()))?.is_empty());
        assert!(source.exists());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn locked_model_asset_fails_removal_without_deleting_verified_marker() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("VNotch-LockedRem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let source = dir.join("Locked.gguf");
        let mut fixture = [0_u8; 32];
        fixture[..4].copy_from_slice(b"GGUF");
        fixture[4] = 3;
        fixture[8] = 1;
        std::fs::write(&source, fixture)?;
        let root = dir.join("Models");
        let profiles = update_custom(&root, Custom::Import(source, PromptKind::General))?;
        let (id, _) = profiles
            .first_key_value()
            .ok_or("missing custom model after import")?;
        let model_dir = root.join(id);
        let asset_path = model_dir.join("model.gguf");
        let marker_path = model_dir.join("verified.txt");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&asset_path)?;
        assert!(update_custom(&root, Custom::Remove(id.clone())).is_err());
        assert!(asset_path.exists());
        assert!(marker_path.exists());
        drop(lock);
        assert!(update_custom(&root, Custom::Remove(id.clone()))?.is_empty());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn wpf_qwen_profile_keeps_its_index_revision_and_download_manifest() -> Result<()> {
        let data = NotchSettings {
            translation_model_id: "qwen3-4b-instruct-2507-q4km-v1".into(),
            ..Default::default()
        };
        let profile = selected(&data).ok_or("missing WPF Qwen model")?;
        assert_eq!(catalog().count(), 10);
        assert_eq!(catalog().position(|p| p.id == profile.id), Some(1));
        let spec = manifest(Path::new("models"), profile)?;
        assert_eq!(spec.repository, "unsloth/Qwen3-4B-Instruct-2507-GGUF");
        assert_eq!(spec.revision, "a06e946bb6b655725eafa393f4a9745d460374c9");
        assert_eq!(spec.assets.len(), 1);
        assert_eq!(spec.assets[0].name, "Qwen3-4B-Instruct-2507-Q4_K_M.gguf");
        assert_eq!(spec.assets[0].size, 2_497_281_120);
        Ok(())
    }

    #[test]
    fn every_profile_has_a_pinned_manifest_and_private_directory() -> Result<()> {
        let root = std::env::temp_dir().join("VNotch-Preview");
        for profile in catalog() {
            let spec = manifest(&root, profile)?;
            assert_eq!(Path::new(&spec.root).parent(), Some(root.as_path()));
            assert_eq!(spec.revision.len(), 40);
            assert!(!spec.assets.is_empty());
            for asset in spec.assets {
                assert!(
                    asset.size > 0
                        && vnotch_core::translation::policy::is_valid_sha256_hex(&asset.sha256)
                );
            }
        }
        Ok(())
    }
}

// The GGUF catalog excludes the CTranslate2 bundle. Its manifest follows
// Models/TranslationModelProfile.Small100, including its license and notice.
pub const LITE: BuiltinModelProfile = BuiltinModelProfile {
    id: "small100-int8-v1",
    display_name: "SMaLL-100 INT8",
    repo_id: "solavr/small100-ctranslate2-int8",
    revision: "3c5af8e17d5c4f35bda849b7ffceaa1dfc62eb84",
    minimum_ram_gib: 4,
    gpu_gib: 0,
    translation_rating: 2,
    tier: "light",
    license: "MIT",
    prompt_kind: PromptKind::General,
    assets: &[
        ModelAsset {
            name: "model.bin",
            repo_path: "model.bin",
            size_bytes: 338_727_246,
            sha256_hex: "24e8b51720b7267cfd8faacedce50128bf11c4327f039632a494deb5e1c421f6",
        },
        ModelAsset {
            name: "config.json",
            repo_path: "config.json",
            size_bytes: 233,
            sha256_hex: "72901fbd8abd89fb5cf4a388f26fc681f5c4c58a1e1a88b30b879f107270e7ee",
        },
        ModelAsset {
            name: "shared_vocabulary.json",
            repo_path: "shared_vocabulary.json",
            size_bytes: 2_924_622,
            sha256_hex: "18916ac68f9ac8fbd5250ca603dcb3861aac8672924d93a8dadc82eb3147f941",
        },
        ModelAsset {
            name: "sentencepiece.bpe.model",
            repo_path: "sentencepiece.bpe.model",
            size_bytes: 2_423_393,
            sha256_hex: "d8f7c76ed2a5e0822be39f0a4f95a55eb19c78f4593ce609e2edbc2aea4d380a",
        },
        ModelAsset {
            name: "LICENSE",
            repo_path: "LICENSE",
            size_bytes: 1_078,
            sha256_hex: "84a84b62f07e8905c054b5c2f319a5a806a3c7441b6186944d9c5ab433a934b1",
        },
        ModelAsset {
            name: "NOTICE",
            repo_path: "NOTICE",
            size_bytes: 663,
            sha256_hex: "6377aadb590c5e0f8c0bb32f92f8aa6ca4c8b86e7aced0a86bd85ed0fb8193c7",
        },
    ],
};

pub fn catalog() -> impl Iterator<Item = &'static BuiltinModelProfile> {
    std::iter::once(&LITE).chain(BUILTIN_GGUF_CATALOG.iter())
}

pub fn selected(data: &NotchSettings) -> Option<&'static BuiltinModelProfile> {
    catalog().find(|p| p.id == data.translation_model_id)
}

fn manifest(root: &Path, model: &BuiltinModelProfile) -> Result<ModelStoreFsRequest> {
    let assets = model
        .assets
        .iter()
        .map(|asset| ModelStoreAssetSpec {
            name: asset.name.into(),
            remote_path: asset.repo_path.into(),
            size: asset.size_bytes,
            sha256: asset.sha256_hex.into(),
        })
        .collect();
    Ok(ModelStoreFsRequest {
        root: root
            .join(model.id)
            .to_str()
            .ok_or("Invalid model path")?
            .to_string(),
        repository: model.repo_id.to_string(),
        revision: model.revision.to_string(),
        is_custom: false,
        source_folder: None,
        assets,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Check,
    Import,
    Remove,
    Download,
}

#[derive(Default)]
struct Signal {
    stop: AtomicBool,
    runtime_percent: AtomicU8,
    progress: AtomicU8,
}

pub struct Job {
    pub id: String,
    pub operation: Operation,
    pub reply: Receiver<std::result::Result<bool, &'static str>>,
    signal: Arc<Signal>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Job {
    pub fn start(
        data: &NotchSettings,
        operation: Operation,
        source: Option<String>,
        unload: Option<backend::Unload>,
    ) -> Result<Self> {
        if operation == Operation::Download && data.enable_local_only_mode {
            return Err("translation.downloadBlocked".into());
        }
        let model = selected(data);
        if model.is_none() && operation != Operation::Check {
            return Err("translation.modelInvalid".into());
        }
        let id = data.translation_model_id.clone();
        let worker_id = id.clone();
        let root = crate::settings::profile_path()?.join("Models");
        let prepare = move || -> Result<ModelStoreFsRequest> {
            let mut spec = match model {
                Some(profile) => manifest(&root, profile)?,
                None => custom_spec(&root, &worker_id)?,
            };
            spec.source_folder = source;
            Ok(spec)
        };
        Self::spawn(id, operation, prepare, unload)
    }

    fn spawn(
        id: String,
        operation: Operation,
        prepare: impl FnOnce() -> Result<ModelStoreFsRequest> + Send + 'static,
        unload: Option<backend::Unload>,
    ) -> Result<Self> {
        let signal = Arc::new(Signal::default());
        let worker = signal.clone();
        let (tx, reply) = bounded(1);
        std::thread::Builder::new()
            .name("translation-model".into())
            .spawn(move || {
                let run = || -> Result<bool> {
                    if let Some(ticket) = &unload {
                        ticket.wait(std::time::Duration::from_secs(5))?;
                    }
                    execute(operation, &prepare()?, &worker)
                };
                let result = run().map_err(|error| {
                    if worker.stop.load(Ordering::Acquire) {
                        return "translation.downloadCancelled";
                    }
                    let code = error_key(&*error, operation);
                    crate::media::report(format_args!("Translation model {operation:?}: {code}"));
                    code
                });
                let _ = tx.send(result);
            })?;
        Ok(Self {
            id,
            operation,
            reply,
            signal,
        })
    }

    pub fn cancel(&self) {
        self.signal.stop.store(true, Ordering::Release);
    }
    pub fn progress(&self) -> (u8, bool) {
        let runtime = self.signal.runtime_percent.load(Ordering::Relaxed);
        if runtime > 0 {
            return (runtime, true);
        }
        (self.signal.progress.load(Ordering::Relaxed), false)
    }
}

fn error_key(error: &(dyn std::error::Error + 'static), operation: Operation) -> &'static str {
    use vnotch_core::VnCoreError;
    match error.downcast_ref::<VnCoreError>() {
        Some(VnCoreError::Unauthorized(_)) => "translation.modelAccessDenied",
        Some(VnCoreError::Translation(_)) => "translation.modelInvalid",
        Some(VnCoreError::TimedOut(_)) if operation == Operation::Download => {
            "translation.downloadTimeout"
        }
        Some(VnCoreError::TimedOut(_)) => "translation.modelBusy",
        _ if operation == Operation::Download => "translation.downloadFailed",
        _ => "translation.modelIoFailed",
    }
}

const CUSTOM_CATALOG_LOCK: &str = r"Local\VNotchNativePreviewTranslationModels";

fn model_lock(root: &str) -> Result<String> {
    let id = Path::new(root)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("translation.modelInvalid")?;
    Ok(format!(
        r"Local\VNotchNativePreviewTranslationModels-{}",
        id.to_ascii_lowercase()
    ))
}

fn execute(operation: Operation, spec: &ModelStoreFsRequest, signal: &Signal) -> Result<bool> {
    let _guard = Win32CrossProcessLock.acquire(&model_lock(&spec.root)?, 5000)?;
    if signal.stop.load(Ordering::Acquire) {
        return Err("Cancelled".into());
    }
    match operation {
        Operation::Check => {
            let installed = run_model_store_fs_op(0, spec)?;
            return Ok(installed && run_model_store_fs_op(1, spec)?);
        }
        Operation::Import => {
            run_model_store_fs_op(2, spec)?;
        }
        Operation::Remove => {
            let _catalog = spec
                .is_custom
                .then(|| Win32CrossProcessLock.acquire(CUSTOM_CATALOG_LOCK, 5000))
                .transpose()?;
            run_model_store_fs_op(3, spec)?;
        }
        Operation::Download => download(spec, signal)?,
    }
    let installed = run_model_store_fs_op(0, spec)?;
    if installed != (operation != Operation::Remove) {
        return Err("Unexpected translation installation state".into());
    }
    if operation == Operation::Remove
        && spec
            .assets
            .iter()
            .any(|a| Path::new(&spec.root).join(&a.name).exists())
    {
        return Err("Model files are still in use".into());
    }
    Ok(installed)
}

fn custom_spec(root: &Path, id: &str) -> Result<ModelStoreFsRequest> {
    let model = Registry::installed(root)
        .remove(id)
        .ok_or("translation.modelInvalid")?;
    Ok(ModelStoreFsRequest {
        root: root
            .join(id)
            .to_str()
            .ok_or("translation.modelIoFailed")?
            .into(),
        revision: model.hash.clone(),
        repository: String::new(),
        is_custom: true,
        source_folder: None,
        assets: vec![ModelStoreAssetSpec {
            name: "model.gguf".into(),
            remote_path: String::new(),
            size: model.size,
            sha256: model.hash,
        }],
    })
}

pub enum Custom {
    List,
    Import(std::path::PathBuf, PromptKind),
    Remove(String),
}

pub type CustomList = std::collections::BTreeMap<String, CustomManifest>;

pub fn custom_models(
    operation: Custom,
    unload: Option<backend::Unload>,
) -> Result<Receiver<std::result::Result<CustomList, &'static str>>> {
    let root = crate::settings::profile_path()?.join("Models");
    let (tx, rx) = bounded(1);
    std::thread::Builder::new()
        .name("translation-custom".into())
        .spawn(move || {
            let is_remove = matches!(operation, Custom::Remove(_));
            let ready = unload.as_ref().map_or(Ok(()), |ticket| {
                ticket.wait(std::time::Duration::from_secs(5))
            });
            let result = ready
                .and_then(|()| update_custom(&root, operation))
                .map_err(|err| {
                    if is_remove {
                        error_key(&*err, Operation::Remove)
                    } else {
                        "translation.customInvalid"
                    }
                });
            let _ = tx.send(result);
        })?;
    Ok(rx)
}

fn update_custom(root: &Path, operation: Custom) -> Result<CustomList> {
    match operation {
        Custom::List => {}
        Custom::Remove(id) => {
            let spec = custom_spec(root, &id)?;
            execute(Operation::Remove, &spec, &Signal::default())?;
        }
        Custom::Import(path, kind) => {
            stage_custom(root, &path, kind)?;
        }
    }
    let _catalog = Win32CrossProcessLock.acquire(CUSTOM_CATALOG_LOCK, 5000)?;
    Ok(Registry::installed(root))
}

fn import_verified(root: &Path, staging: &Path, path: &Path, kind: PromptKind) -> Result<()> {
    let profile = vnotch_rust::sys::m11::runtime_dl::import_custom_gguf(path, staging, kind)?;
    let destination = root.join(&profile.model_id);
    if destination.try_exists()? {
        return Err("translation.customInvalid".into());
    }
    let metadata = CustomManifest {
        name: profile.display_name,
        size: profile.size_bytes,
        hash: profile.sha256,
        prompt_kind: match kind {
            PromptKind::General => 0,
            PromptKind::TranslateGemma => 1,
            PromptKind::Hunyuan => 2,
        },
        model_path: None,
    };
    Registry::install(staging, profile.model_id.clone(), metadata)
        .map_err(|_| "translation.modelIoFailed")?;
    run_model_store_fs_op(1, &custom_spec(staging, &profile.model_id)?)?;
    let lock = model_lock(destination.to_str().ok_or("translation.modelInvalid")?)?;
    let _guard = Win32CrossProcessLock.acquire(&lock, 5000)?;
    if destination.try_exists()? {
        return Err("translation.customInvalid".into());
    }
    let _catalog = Win32CrossProcessLock.acquire(CUSTOM_CATALOG_LOCK, 5000)?;
    std::fs::rename(staging.join(profile.model_id), destination)?;
    Ok(())
}

fn stage_custom(root: &Path, path: &Path, kind: PromptKind) -> Result<()> {
    use vnotch_core::security::paths::{SafeDeleteMode, safe_delete_path, validate_delete_path};
    use vnotch_rust::sys::fs::Win32ReparseInspector;
    validate_delete_path(root, &[], &Win32ReparseInspector)?;
    std::fs::create_dir_all(root)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let staging = root.join(format!(".import-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&staging)?;
    // Keep both markers invisible to readers until the copied bytes have passed verification.
    let imported = import_verified(root, &staging, path, kind);
    if safe_delete_path(
        &staging,
        SafeDeleteMode::Directory,
        &[],
        &Win32ReparseInspector,
    )
    .is_err()
    {
        crate::media::report(format_args!(
            "Translation: failed to clean import staging directory"
        ));
    }
    imported
}

fn download(spec: &ModelStoreFsRequest, signal: &Signal) -> Result<()> {
    let root = Path::new(&spec.root)
        .parent()
        .ok_or("Missing models root")?;
    if spec.repository != LITE.repo_id {
        let profile = root.parent().ok_or("Missing translation profile")?;
        vnotch_rust::sys::m11::runtime_dl::ensure_cpu_runtime(
            &backend::vulkan_runtime_dir(profile),
            true,
            || !signal.stop.load(Ordering::Acquire),
            |done, total| {
                let percent = done
                    .saturating_mul(100)
                    .checked_div(total)
                    .unwrap_or_default()
                    .clamp(1, 99);
                signal
                    .runtime_percent
                    .store(u8::try_from(percent).unwrap_or(1), Ordering::Relaxed);
            },
        )?;
        signal.runtime_percent.store(0, Ordering::Relaxed);
    }
    let json = serde_json::to_string(spec)?;
    let request = BuiltinModelDownloadReq {
        models_root: root,
        model_id: &json,
        cancel: &signal.stop,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let client = build_m11_http_client()?;
        let task = download_builtin_model_with_progress(&client, request, |done, total| {
            let percent = done
                .saturating_mul(100)
                .checked_div(total)
                .unwrap_or_default()
                .min(100);
            signal
                .progress
                .store(u8::try_from(percent).unwrap_or_default(), Ordering::Relaxed);
        });
        tokio::pin!(task);
        loop {
            if signal.stop.load(Ordering::Acquire) {
                return Err("Cancelled".into());
            }
            tokio::select! {
                result=&mut task=>{result?;return Ok(());}
                ()=tokio::time::sleep(std::time::Duration::from_millis(100))=>{}
            }
        }
    })
}
