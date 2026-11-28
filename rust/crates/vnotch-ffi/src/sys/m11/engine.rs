//! `TranslationEngine` background ML + async I/O actor and bounded event pipeline.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use serde::{Deserialize, Serialize};
use vnotch_core::translation::{
    BUILTIN_GGUF_CATALOG, CacheEligibilityInput, CacheInsertValue, ContextShape, PromptBuildParams,
    PromptKind, TranslationCacheKey, TranslationLruCache, TranslationOptions,
    build_specialist_prompt, detect_language, prepare_input, protect_literals, protect_weekdays,
    requires_new_context, should_cache_result,
};
use vnotch_core::{TranslationError, VnCoreError};

use crate::abi::VnStatus;
use crate::events::{EventQueue, WM_VNOTCH_WAKE};
use crate::handles::ImmortalRegistry;
use crate::ml::ct2_lite::LiteSession;
use crate::ml::llama_qwen::{LlamaGenerateReq, LlamaLoadConfig, LlamaSession};
use crate::sys::m11::runtime_dl::{
    BuiltinModelDownloadReq, CustomModelProfile, PriceConvertInput, convert_selected_price_async,
    download_builtin_model_with_progress, import_custom_gguf,
};

const EVENT_QUEUE_CAP: usize = 256;
const JOB_CHANNEL_CAP: usize = 32;

/// Global loader-lock-safe registry of live M11 `TranslationEngine` actors.
pub static TRANSLATION_ENGINES: ImmortalRegistry<TranslationEngine> = ImmortalRegistry::new();

/// Events emitted by [`TranslationEngine`] onto its bounded [`EventQueue`].
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TranslationEvent {
    /// Background job started execution.
    Started {
        /// Monotonic job identifier.
        job_id: u64,
    },
    /// Incremental streaming preview text.
    Preview {
        /// Monotonic job identifier.
        job_id: u64,
        /// Partial output text.
        text: String,
    },
    /// Job completed successfully with JSON payload.
    Completed {
        /// Monotonic job identifier.
        job_id: u64,
        /// JSON-encoded output payload.
        output_json: String,
    },
    /// Job failed with a stable [`VnStatus`] code and diagnostic strings.
    Failed {
        /// Monotonic job identifier.
        job_id: u64,
        /// Stable ABI status code.
        status: i32,
        /// Machine-readable error code.
        code: String,
        /// Diagnostic detail.
        detail: String,
    },
    /// Job observed cancellation before or during execution.
    Cancelled {
        /// Monotonic job identifier.
        job_id: u64,
    },
    /// Model or runtime download byte progress.
    Progress {
        /// Monotonic job identifier.
        job_id: u64,
        /// Current download stage.
        stage: String,
        /// Bytes received so far.
        downloaded_bytes: u64,
        /// Expected total bytes (`0` when unknown).
        total_bytes: u64,
    },
    /// Engine lifecycle state transition.
    StateChanged {
        /// Current engine state label.
        status: String,
    },
}

/// Optional JSON configuration passed to `vn_translation_engine_create`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfigDto {
    /// Directory storing downloaded and custom GGUF models.
    pub models_root: Option<String>,
    /// Directory storing optional native runtime DLLs (`llama.dll`, `VNotch.Translation.dll`).
    pub runtime_dir: Option<String>,
    /// Directory storing disk currency exchange rate cache files.
    pub cache_dir: Option<String>,
    /// Active model identifier (`"translategemma-4b"`, `"ct2-lite"`, etc.).
    pub model_id: Option<String>,
    /// Target Win32 HWND (`isize`) for coalesced `PostMessageW` notifications.
    pub target_hwnd: Option<isize>,
}

/// Translation options DTO accepted by `vn_translation_configure`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineConfigureDto {
    /// Active model identifier override.
    pub model_id: Option<String>,
    /// Context token window size (`>= 512`).
    pub context_size: Option<i32>,
    /// Prompt decode batch size.
    pub batch_size: Option<i32>,
    /// Decode CPU threads (`0 = auto`).
    pub threads: Option<i32>,
    /// Prompt batch CPU threads (`0 = auto`).
    pub batch_threads: Option<i32>,
    /// GPU layer offload count.
    pub gpu_layers: Option<i32>,
    /// Whether natural phrasing humanizer is enabled.
    pub enable_humanizer: Option<bool>,
}

/// Translation request DTO accepted by `vn_translation_translate`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateRequestDto {
    /// Input text to translate.
    pub text: String,
    /// Source BCP-47/short language code or `"auto"`.
    #[serde(default = "default_auto")]
    pub source_lang: String,
    /// Target language code (`"en"`, `"vi"`, etc.).
    pub target_lang: String,
    /// Optional model override for this call.
    pub model_id: Option<String>,
    /// Optional source language hint from UI/previous selection.
    pub source_hint: Option<String>,
    /// Skip LRU cache lookup/insert when `true`.
    #[serde(default)]
    pub bypass_cache: bool,
}

/// Currency conversion request DTO accepted by `vn_translation_convert_currency`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrencyConvertRequestDto {
    /// Selected price text.
    pub text: String,
    /// Source language code.
    #[serde(default = "default_auto")]
    pub source_lang: String,
    /// Target ISO 4217 currency code.
    pub target_currency: String,
    /// Optional override source ISO currency code.
    #[serde(default)]
    pub override_currency: String,
}

/// Result of submitting a translation call (`vn_translation_translate`).
pub struct TranslateSubmitOutcome {
    /// Queued job identifier (`0` on synchronous cache hit).
    pub job_id: u64,
    /// Serialized JSON response when satisfied synchronously from LRU cache.
    pub cached_json: Option<String>,
}

fn default_auto() -> String {
    "auto".to_owned()
}

fn now_utc_ticks() -> i64 {
    const DOTNET_UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
    let ms = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
    )
    .unwrap_or(0);
    DOTNET_UNIX_EPOCH_TICKS.saturating_add(ms.saturating_mul(10_000))
}

#[derive(Clone)]
struct SharedRuntimeConfig {
    models_root: PathBuf,
    runtime_dir: Option<PathBuf>,
    cache_dir: PathBuf,
    model_id: String,
    options: TranslationOptions,
}

impl SharedRuntimeConfig {
    fn from_dto(dto: &EngineConfigDto) -> Self {
        let base = std::env::temp_dir().join("vnotch-translation");
        let models_root = dto
            .models_root
            .as_deref()
            .map_or_else(|| base.join("models"), PathBuf::from);
        let cache_dir = dto
            .cache_dir
            .as_deref()
            .map_or_else(|| base.join("rates"), PathBuf::from);
        let runtime_dir = dto.runtime_dir.as_deref().map(PathBuf::from);
        let model_id = dto
            .model_id
            .clone()
            .unwrap_or_else(|| "translategemma-4b".to_owned());
        Self {
            models_root,
            runtime_dir,
            cache_dir,
            model_id,
            options: TranslationOptions {
                gpu_layers: 0,
                threads: 4,
                batch_threads: 4,
                enable_humanizer: false,
                ..TranslationOptions::default()
            },
        }
    }
}

struct TextJob {
    job_id: u64,
    req: TranslateRequestDto,
    prepared_text: String,
    cancel: Arc<AtomicBool>,
}

enum MlCommand {
    Prepare {
        job_id: u64,
        model_id: String,
        cancel: Arc<AtomicBool>,
    },
    RunText(TextJob),
    ReleaseIdle {
        done_tx: Sender<bool>,
    },
    Shutdown,
}

enum IoCommand {
    ConvertCurrency {
        job_id: u64,
        req: CurrencyConvertRequestDto,
        cancel: Arc<AtomicBool>,
    },
    DownloadModel {
        job_id: u64,
        model_id: String,
        cancel: Arc<AtomicBool>,
    },
    Shutdown,
}

struct EngineShared {
    config: Mutex<SharedRuntimeConfig>,
    cache: Mutex<TranslationLruCache>,
    cancellations: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    events: Arc<EventQueue<TranslationEvent>>,
}

impl EngineShared {
    fn publish(&self, event: TranslationEvent) {
        let _ = self.events.push(event);
    }

    fn finish_job(&self, job_id: u64) {
        self.cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&job_id);
    }

    fn fail_job(&self, job_id: u64, err: &VnCoreError) {
        if matches!(err, VnCoreError::Translation(TranslationError::Cancelled)) {
            self.publish(TranslationEvent::Cancelled { job_id });
            return;
        }
        let status = VnStatus::from(err) as i32;
        let code = match err {
            VnCoreError::Translation(TranslationError::RuntimeMissing(_)) => {
                "translation.runtimeMissing"
            }
            VnCoreError::Translation(TranslationError::ModelInvalid(_)) => {
                "translation.modelInvalid"
            }
            VnCoreError::Translation(TranslationError::UnsupportedLanguage(_)) => {
                "translation.unsupportedLanguage"
            }
            VnCoreError::Translation(TranslationError::TextTooLong { .. }) => {
                "translation.textTooLong"
            }
            _ => "translation.failed",
        };
        self.publish(TranslationEvent::Failed {
            job_id,
            status,
            code: code.to_owned(),
            detail: err.to_string(),
        });
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CachedOut<'a> {
    translated_text: &'a str,
    from_cache: bool,
}

type MlWorkers = (Sender<MlCommand>, Sender<IoCommand>);
type JoinPair = (JoinHandle<()>, JoinHandle<()>);

/// Long-lived translation engine owning background ML and async HTTP workers.
pub struct TranslationEngine {
    shared: Arc<EngineShared>,
    next_job_id: AtomicU64,
    ml_tx: Sender<MlCommand>,
    io_tx: Sender<IoCommand>,
    ml_thread: Mutex<Option<JoinHandle<()>>>,
    io_thread: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for TranslationEngine {
    fn drop(&mut self) {
        let _ = self.ml_tx.try_send(MlCommand::Shutdown);
        let _ = self.io_tx.try_send(IoCommand::Shutdown);
        if let Some(handle) = self
            .ml_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
        if let Some(handle) = self
            .io_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
    }
}

impl TranslationEngine {
    fn spawn_workers(shared: &Arc<EngineShared>) -> Result<(MlWorkers, JoinPair), VnCoreError> {
        let (ml_tx, ml_rx) = bounded(JOB_CHANNEL_CAP);
        let (io_tx, io_rx) = bounded(JOB_CHANNEL_CAP);
        let ml_shared = Arc::clone(shared);
        let ml_thread = thread::Builder::new()
            .name("vnotch-m11-ml".to_owned())
            .spawn(move || run_ml_worker(&ml_shared, &ml_rx))
            .map_err(|e| VnCoreError::Failure(format!("spawn ml worker failed: {e}")))?;
        let io_shared = Arc::clone(shared);
        let io_thread = thread::Builder::new()
            .name("vnotch-m11-io".to_owned())
            .spawn(move || run_io_worker(&io_shared, &io_rx))
            .map_err(|e| VnCoreError::Failure(format!("spawn io worker failed: {e}")))?;
        Ok(((ml_tx, io_tx), (ml_thread, io_thread)))
    }

    /// Creates and starts a [`TranslationEngine`] with optional JSON configuration.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on invalid JSON or [`VnCoreError::Failure`] if worker creation fails.
    pub fn create(cfg_json: &str) -> Result<Self, VnCoreError> {
        let dto = if cfg_json.trim().is_empty() {
            EngineConfigDto::default()
        } else {
            serde_json::from_str::<EngineConfigDto>(cfg_json)
                .map_err(|_| VnCoreError::InvalidArg("invalid engine config JSON"))?
        };
        let target_hwnd = dto.target_hwnd.unwrap_or(0);
        let shared = Arc::new(EngineShared {
            config: Mutex::new(SharedRuntimeConfig::from_dto(&dto)),
            cache: Mutex::new(TranslationLruCache::new(128, 30)),
            cancellations: Mutex::new(HashMap::new()),
            events: Arc::new(EventQueue::new(
                EVENT_QUEUE_CAP,
                target_hwnd,
                WM_VNOTCH_WAKE,
            )),
        });
        let ((ml_tx, io_tx), (ml_thread, io_thread)) = Self::spawn_workers(&shared)?;
        Ok(Self {
            shared,
            next_job_id: AtomicU64::new(1),
            ml_tx,
            io_tx,
            ml_thread: Mutex::new(Some(ml_thread)),
            io_thread: Mutex::new(Some(io_thread)),
        })
    }

    fn alloc_job(&self) -> (u64, Arc<AtomicBool>) {
        let job_id = self.next_job_id.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.shared
            .cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(job_id, Arc::clone(&cancel));
        (job_id, cancel)
    }

    /// Updates engine runtime options (`vn_translation_configure`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on malformed JSON.
    pub fn configure(&self, options_json: &str) -> Result<(), VnCoreError> {
        let dto: EngineConfigureDto = serde_json::from_str(options_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid configure JSON"))?;
        let mut cfg = self
            .shared
            .config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = dto.model_id {
            cfg.model_id = id;
        }
        if let Some(v) = dto.context_size {
            cfg.options.context_size = v.max(512);
        }
        if let Some(v) = dto.batch_size {
            cfg.options.batch_size = v.clamp(32, 2048);
        }
        if let Some(v) = dto.threads {
            cfg.options.threads = v.max(1);
        }
        if let Some(v) = dto.batch_threads {
            cfg.options.batch_threads = v.max(1);
        }
        if let Some(v) = dto.gpu_layers {
            cfg.options.gpu_layers = v.max(0);
        }
        if let Some(v) = dto.enable_humanizer {
            cfg.options.enable_humanizer = v;
        }
        Ok(())
    }

    /// Enqueues async model preparation (`vn_translation_prepare`).
    ///
    /// # Errors
    /// Returns `LimitExceeded` if queue is full or `Failure` if worker stopped.
    pub fn prepare(&self, model_id: &str) -> Result<u64, VnCoreError> {
        let (job_id, cancel) = self.alloc_job();
        let resolved_id = if model_id.is_empty() {
            self.shared
                .config
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .model_id
                .clone()
        } else {
            model_id.to_owned()
        };
        self.enqueue_ml(
            job_id,
            MlCommand::Prepare {
                job_id,
                model_id: resolved_id,
                cancel,
            },
        )?;
        Ok(job_id)
    }

    /// Evaluates LRU cache synchronously and queues background inference on cache miss.
    ///
    /// # Errors
    /// Returns `InvalidArg` on invalid request JSON or empty/too-long input.
    pub fn translate(&self, req_json: &str) -> Result<TranslateSubmitOutcome, VnCoreError> {
        let req: TranslateRequestDto = serde_json::from_str(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid translate JSON"))?;
        let prepared = prepare_input(&req.text).map_err(VnCoreError::Translation)?;
        if !req.bypass_cache
            && let Some(hit_json) = self.try_cache_lookup(&req, &prepared)
        {
            return Ok(TranslateSubmitOutcome {
                job_id: 0,
                cached_json: Some(hit_json),
            });
        }
        let (job_id, cancel) = self.alloc_job();
        self.enqueue_ml(
            job_id,
            MlCommand::RunText(TextJob {
                job_id,
                req,
                prepared_text: prepared,
                cancel,
            }),
        )?;
        Ok(TranslateSubmitOutcome {
            job_id,
            cached_json: None,
        })
    }

    /// Queues summarization inference (`vn_translation_summarize`).
    ///
    /// # Errors
    /// Returns `InvalidArg` on malformed JSON or `LimitExceeded`/`Failure` on queue errors.
    pub fn summarize(&self, req_json: &str) -> Result<u64, VnCoreError> {
        let req: TranslateRequestDto = serde_json::from_str(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid summarize JSON"))?;
        let (job_id, cancel) = self.alloc_job();
        let prepared_text = req.text.clone();
        self.enqueue_ml(
            job_id,
            MlCommand::RunText(TextJob {
                job_id,
                req,
                prepared_text,
                cancel,
            }),
        )?;
        Ok(job_id)
    }

    /// Queues currency conversion (`vn_translation_convert_currency`).
    ///
    /// # Errors
    /// Returns `InvalidArg` on malformed JSON or `LimitExceeded`/`Failure` on queue errors.
    pub fn convert_currency(&self, req_json: &str) -> Result<u64, VnCoreError> {
        let req: CurrencyConvertRequestDto = serde_json::from_str(req_json)
            .map_err(|_| VnCoreError::InvalidArg("invalid currency request JSON"))?;
        let (job_id, cancel) = self.alloc_job();
        self.enqueue_io(
            job_id,
            IoCommand::ConvertCurrency {
                job_id,
                req,
                cancel,
            },
        )?;
        Ok(job_id)
    }

    /// Queues built-in model download and SHA-256 verification (`vn_translation_model_download`).
    ///
    /// # Errors
    /// Returns `InvalidArg` when `model_id` is empty or `LimitExceeded`/`Failure` on queue errors.
    pub fn download_model(&self, model_id: &str) -> Result<u64, VnCoreError> {
        if model_id.is_empty() {
            return Err(VnCoreError::InvalidArg("model_id required"));
        }
        let (job_id, cancel) = self.alloc_job();
        self.enqueue_io(
            job_id,
            IoCommand::DownloadModel {
                job_id,
                model_id: model_id.to_owned(),
                cancel,
            },
        )?;
        Ok(job_id)
    }

    /// Imports and verifies a user-selected GGUF model on disk (`vn_translation_model_import_custom`).
    ///
    /// # Errors
    /// Returns `ModelInvalid` or `Failure` when GGUF validation or file copy fails.
    pub fn import_custom_model(
        &self,
        path: &str,
        prompt_kind: PromptKind,
    ) -> Result<CustomModelProfile, VnCoreError> {
        let models_root = self
            .shared
            .config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .models_root
            .clone();
        import_custom_gguf(std::path::Path::new(path), &models_root, prompt_kind)
    }

    /// Requests cancellation of `job_id` (`0` cancels all active jobs).
    pub fn cancel(&self, job_id: u64) {
        let guard = self
            .shared
            .cancellations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if job_id == 0 {
            for flag in guard.values() {
                flag.store(true, Ordering::Release);
            }
        } else if let Some(flag) = guard.get(&job_id) {
            flag.store(true, Ordering::Release);
        }
    }

    /// Requests the ML worker to release idle model weights (`vn_translation_release_idle`).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the ML worker has stopped.
    pub fn release_idle(&self) -> Result<bool, VnCoreError> {
        let (tx, rx) = bounded(1);
        match self.ml_tx.try_send(MlCommand::ReleaseIdle { done_tx: tx }) {
            Ok(()) => Ok(rx.recv().unwrap_or(false)),
            Err(TrySendError::Full(_)) => Ok(false),
            Err(TrySendError::Disconnected(_)) => {
                Err(VnCoreError::Failure("ml worker disconnected".to_owned()))
            }
        }
    }

    /// Drains queued [`TranslationEvent`] items as a JSON array.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if event JSON serialization fails.
    pub fn drain_events_json(&self, max_events: usize) -> Result<Vec<u8>, VnCoreError> {
        let cap = max_events.clamp(1, 256);
        let mut events = Vec::with_capacity(cap.min(64));
        let _ = self.shared.events.drain_into(&mut events, cap);
        serde_json::to_vec(&events)
            .map_err(|e| VnCoreError::Failure(format!("event serialize failed: {e}")))
    }

    /// Inserts a pre-warmed entry into the translation cache (primarily for benchmarks & tests).
    pub fn insert_cache_for_test(&self, req: &TranslateRequestDto, translated_text: &str) {
        let cfg = self
            .shared
            .config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Ok(prepared) = prepare_input(&req.text) else {
            return;
        };
        let key = TranslationCacheKey {
            model_id: req.model_id.clone().unwrap_or_else(|| cfg.model_id.clone()),
            source_language: req.source_lang.clone(),
            target_language: req.target_lang.clone(),
            text: prepared,
        };
        let mut cache = self
            .shared
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cache.insert(
            key,
            CacheInsertValue {
                translated_text: translated_text.to_owned(),
                detected_language: None,
            },
            now_utc_ticks(),
        );
    }

    fn try_cache_lookup(&self, req: &TranslateRequestDto, prepared: &str) -> Option<String> {
        let cfg = self
            .shared
            .config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let key = TranslationCacheKey {
            model_id: req.model_id.clone().unwrap_or(cfg.model_id),
            source_language: req.source_lang.clone(),
            target_language: req.target_lang.clone(),
            text: prepared.to_owned(),
        };
        let mut cache = self
            .shared
            .cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = cache.get(&key, now_utc_ticks())?;
        serde_json::to_string(&CachedOut {
            translated_text: &entry.translated_text,
            from_cache: true,
        })
        .ok()
    }

    fn enqueue_ml(&self, job_id: u64, cmd: MlCommand) -> Result<(), VnCoreError> {
        self.ml_tx.try_send(cmd).map_err(|e| {
            self.shared.finish_job(job_id);
            match e {
                TrySendError::Full(_) => VnCoreError::LimitExceeded("ml job queue full"),
                TrySendError::Disconnected(_) => {
                    VnCoreError::Failure("ml worker stopped".to_owned())
                }
            }
        })
    }

    fn enqueue_io(&self, job_id: u64, cmd: IoCommand) -> Result<(), VnCoreError> {
        self.io_tx.try_send(cmd).map_err(|e| {
            self.shared.finish_job(job_id);
            match e {
                TrySendError::Full(_) => VnCoreError::LimitExceeded("io job queue full"),
                TrySendError::Disconnected(_) => {
                    VnCoreError::Failure("io worker stopped".to_owned())
                }
            }
        })
    }
}

struct MlWorkerState {
    llama: Option<(String, ContextShape, LlamaSession)>,
    lite: Option<(String, LiteSession)>,
}

impl MlWorkerState {
    fn ensure_llama(
        &mut self,
        cfg: &SharedRuntimeConfig,
        model_id: &str,
        cancel: &AtomicBool,
    ) -> Result<&LlamaSession, VnCoreError> {
        let shape = ContextShape {
            threads: cfg.options.threads,
            batch_threads: cfg.options.batch_threads,
            context_size: cfg.options.context_size,
            batch_size: cfg.options.batch_size,
        };
        let needs_reload = match &self.llama {
            Some((id, prev_shape, _)) => id != model_id || requires_new_context(*prev_shape, shape),
            None => true,
        };
        if needs_reload {
            self.llama = None;
            let asset_name = BUILTIN_GGUF_CATALOG
                .iter()
                .find(|p| p.id == model_id)
                .and_then(|p| p.assets.first())
                .map_or("model.gguf", |a| a.name);
            let model_path = cfg.models_root.join(model_id).join(asset_name);
            let load_cfg = LlamaLoadConfig {
                context_size: cfg.options.context_size,
                batch_size: cfg.options.batch_size,
                threads: cfg.options.threads,
                batch_threads: cfg.options.batch_threads,
                gpu_layers: cfg.options.gpu_layers,
            };
            let session =
                LlamaSession::open(&model_path, cfg.runtime_dir.as_deref(), load_cfg, cancel)?;
            self.llama = Some((model_id.to_owned(), shape, session));
        }
        self.llama
            .as_ref()
            .map(|(_, _, s)| s)
            .ok_or_else(|| VnCoreError::Failure("llama session unavailable".to_owned()))
    }
}

struct TranslateExecArgs<'a> {
    shared: &'a EngineShared,
    job_id: u64,
    req: &'a TranslateRequestDto,
    prepared: &'a str,
    cancel: &'a AtomicBool,
}

fn build_prompt_for_model(
    cfg: &SharedRuntimeConfig,
    prompt_kind: PromptKind,
    req: &TranslateRequestDto,
    prepared: &str,
) -> Result<String, VnCoreError> {
    let hint = req
        .source_hint
        .as_deref()
        .or_else(|| detect_language(prepared));
    if prompt_kind == PromptKind::General {
        let protected = protect_literals(prepared, false);
        let _days = protect_weekdays(&protected.text, &req.source_lang, &req.target_lang);
        return Ok(prepared.to_owned());
    }
    build_specialist_prompt(&PromptBuildParams {
        prompt_kind,
        text: prepared,
        source: &req.source_lang,
        target: &req.target_lang,
        enable_humanizer: cfg.options.enable_humanizer,
        source_hint: hint,
    })
    .map_err(VnCoreError::Translation)
}

impl MlWorkerState {
    fn ensure_lite(
        &mut self,
        cfg: &SharedRuntimeConfig,
        model_id: &str,
    ) -> Result<&LiteSession, VnCoreError> {
        if self.lite.as_ref().is_none_or(|(id, _)| id != model_id) {
            let root = cfg
                .models_root
                .join(model_id)
                .to_string_lossy()
                .into_owned();
            let sess = LiteSession::open(&root, cfg.options.threads)?;
            let _ = sess.set_natural(cfg.options.enable_humanizer);
            self.lite = Some((model_id.to_owned(), sess));
        }
        self.lite
            .as_ref()
            .map(|(_, s)| s)
            .ok_or_else(|| VnCoreError::Failure("ct2 session unavailable".to_owned()))
    }

    fn execute_translate(&mut self, args: &TranslateExecArgs<'_>) -> Result<String, VnCoreError> {
        let cfg = args
            .shared
            .config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let model_id = args.req.model_id.as_deref().unwrap_or(&cfg.model_id);
        if model_id == "ct2-lite" {
            return self.ensure_lite(&cfg, model_id)?.translate(
                args.prepared,
                &args.req.target_lang,
                args.cancel,
            );
        }
        let session = self.ensure_llama(&cfg, model_id, args.cancel)?;
        let prompt_kind = BUILTIN_GGUF_CATALOG
            .iter()
            .find(|p| p.id == model_id)
            .map_or(PromptKind::General, |p| p.prompt_kind);
        let prompt = build_prompt_for_model(&cfg, prompt_kind, args.req, args.prepared)?;
        let gen_req = LlamaGenerateReq {
            prompt: &prompt,
            prompt_kind,
            input_tokens: 64,
        };
        session.generate_translation(&gen_req, args.cancel, |preview| {
            args.shared.publish(TranslationEvent::Preview {
                job_id: args.job_id,
                text: preview.to_owned(),
            });
        })
    }
}

struct PrepareArgs<'a> {
    shared: &'a EngineShared,
    job_id: u64,
    model_id: &'a str,
    cancel: &'a AtomicBool,
}

fn run_prepare_cmd(state: &mut MlWorkerState, args: &PrepareArgs<'_>) {
    args.shared.publish(TranslationEvent::Started {
        job_id: args.job_id,
    });
    let cfg = args
        .shared
        .config
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    match state.ensure_llama(&cfg, args.model_id, args.cancel) {
        Ok(_) => args.shared.publish(TranslationEvent::Completed {
            job_id: args.job_id,
            output_json: serde_json::json!({ "ready": true, "modelId": args.model_id }).to_string(),
        }),
        Err(err) => args.shared.fail_job(args.job_id, &err),
    }
    args.shared.finish_job(args.job_id);
}

fn dispatch_ml_cmd(state: &mut MlWorkerState, shared: &EngineShared, cmd: MlCommand) -> bool {
    match cmd {
        MlCommand::Shutdown => return false,
        MlCommand::ReleaseIdle { done_tx } => {
            let had_loaded = state.llama.is_some() || state.lite.is_some();
            state.llama = None;
            state.lite = None;
            let _ = done_tx.send(had_loaded);
        }
        MlCommand::Prepare {
            job_id,
            model_id,
            cancel,
        } => {
            let args = PrepareArgs {
                shared,
                job_id,
                model_id: &model_id,
                cancel: &cancel,
            };
            run_prepare_cmd(state, &args);
        }
        MlCommand::RunText(job) => {
            let args = TranslateExecArgs {
                shared,
                job_id: job.job_id,
                req: &job.req,
                prepared: &job.prepared_text,
                cancel: &job.cancel,
            };
            handle_ml_translate(state, &args);
        }
    }
    true
}

fn run_ml_worker(shared: &EngineShared, rx: &Receiver<MlCommand>) {
    let mut state = MlWorkerState {
        llama: None,
        lite: None,
    };
    while let Ok(cmd) = rx.recv() {
        if !dispatch_ml_cmd(&mut state, shared, cmd) {
            break;
        }
    }
}

fn cache_completed_translation(args: &TranslateExecArgs<'_>, translated: &str) {
    let cfg = args
        .shared
        .config
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let cache_ok = should_cache_result(CacheEligibilityInput {
        literals_preserved: true,
        weekdays_preserved: true,
        cache_entries: cfg.options.cache_entries,
    });
    if !cache_ok || args.req.bypass_cache {
        return;
    }
    let key = TranslationCacheKey {
        model_id: args.req.model_id.clone().unwrap_or(cfg.model_id),
        source_language: args.req.source_lang.clone(),
        target_language: args.req.target_lang.clone(),
        text: args.prepared.to_owned(),
    };
    args.shared
        .cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(
            key,
            CacheInsertValue {
                translated_text: translated.to_owned(),
                detected_language: detect_language(args.prepared).map(str::to_owned),
            },
            now_utc_ticks(),
        );
}

fn handle_ml_translate(state: &mut MlWorkerState, args: &TranslateExecArgs<'_>) {
    args.shared.publish(TranslationEvent::Started {
        job_id: args.job_id,
    });
    if args.cancel.load(Ordering::Acquire) {
        args.shared.publish(TranslationEvent::Cancelled {
            job_id: args.job_id,
        });
        args.shared.finish_job(args.job_id);
        return;
    }
    match state.execute_translate(args) {
        Ok(translated) => {
            cache_completed_translation(args, &translated);
            args.shared.publish(TranslationEvent::Completed {
                job_id: args.job_id,
                output_json:
                    serde_json::json!({ "translatedText": translated, "fromCache": false })
                        .to_string(),
            });
        }
        Err(err) => args.shared.fail_job(args.job_id, &err),
    }
    args.shared.finish_job(args.job_id);
}

struct IoRuntime<'a> {
    shared: &'a EngineShared,
    rt: &'a tokio::runtime::Runtime,
    client: &'a reqwest::Client,
}

fn run_io_worker(shared: &EngineShared, rx: &Receiver<IoCommand>) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let Ok(client) = reqwest::Client::builder().build() else {
        return;
    };
    let io_rt = IoRuntime {
        shared,
        rt: &rt,
        client: &client,
    };
    while let Ok(cmd) = rx.recv() {
        match cmd {
            IoCommand::Shutdown => break,
            IoCommand::ConvertCurrency {
                job_id,
                req,
                cancel,
            } => {
                handle_currency_cmd(&io_rt, job_id, &req, &cancel);
            }
            IoCommand::DownloadModel {
                job_id,
                model_id,
                cancel,
            } => {
                handle_download_cmd(&io_rt, job_id, &model_id, &cancel);
            }
        }
    }
}

fn handle_currency_cmd(
    io_rt: &IoRuntime<'_>,
    job_id: u64,
    req: &CurrencyConvertRequestDto,
    cancel: &AtomicBool,
) {
    io_rt.shared.publish(TranslationEvent::Started { job_id });
    if cancel.load(Ordering::Acquire) {
        io_rt.shared.publish(TranslationEvent::Cancelled { job_id });
        io_rt.shared.finish_job(job_id);
        return;
    }
    let cache_dir = io_rt
        .shared
        .config
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .cache_dir
        .clone();
    let res = io_rt.rt.block_on(convert_selected_price_async(
        io_rt.client,
        &cache_dir,
        PriceConvertInput {
            text: &req.text,
            source_lang: &req.source_lang,
            target_currency: &req.target_currency,
            override_currency: &req.override_currency,
        },
    ));
    match res {
        Ok(conv) => io_rt.shared.publish(TranslationEvent::Completed {
            job_id,
            output_json: serde_json::to_string(&conv).unwrap_or_default(),
        }),
        Err(err) => io_rt.shared.fail_job(job_id, &err),
    }
    io_rt.shared.finish_job(job_id);
}

fn handle_download_cmd(io_rt: &IoRuntime<'_>, job_id: u64, model_id: &str, cancel: &AtomicBool) {
    io_rt.shared.publish(TranslationEvent::Started { job_id });
    let models_root = io_rt
        .shared
        .config
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .models_root
        .clone();
    let res = io_rt.rt.block_on(download_builtin_model_with_progress(
        io_rt.client,
        BuiltinModelDownloadReq {
            models_root: &models_root,
            model_id,
            cancel,
        },
        |downloaded, total| {
            io_rt.shared.publish(TranslationEvent::Progress {
                job_id,
                stage: "downloading".to_owned(),
                downloaded_bytes: downloaded,
                total_bytes: total,
            });
        },
    ));
    match res {
        Ok(dest) => io_rt.shared.publish(TranslationEvent::Completed {
            job_id,
            output_json: serde_json::json!({ "path": dest.to_string_lossy() }).to_string(),
        }),
        Err(err) => io_rt.shared.fail_job(job_id, &err),
    }
    io_rt.shared.finish_job(job_id);
}
