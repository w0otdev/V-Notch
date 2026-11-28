//! Dynamic `LoadLibraryExW` loader for optional `llama.dll` (Qwen / `TranslateGemma` / Hunyuan GGUF).

use std::ffi::{CString, c_char, c_void};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use vnotch_core::translation::{
    JsonBoundaryState, OutputBudgetInput, PromptKind, compute_output_budget,
    compute_trim_stop_sequence_end, qwen_try_read_output, validate_gguf_header,
};
use vnotch_core::{TranslationError, VnCoreError};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

use crate::ml::{
    OwnedModule, current_module_dir, load_library_restricted, resolve_proc, runtime_missing,
    to_wide_null,
};

/// Opaque llama.cpp model pointer (`struct llama_model*`).
type LlamaModelPtr = *mut c_void;
/// Opaque llama.cpp context pointer (`struct llama_context*`).
type LlamaContextPtr = *mut c_void;
/// Opaque llama.cpp vocab pointer (`struct llama_vocab*`).
type LlamaVocabPtr = *const c_void;
/// Opaque llama.cpp sampler pointer (`struct llama_sampler*`).
type LlamaSamplerPtr = *mut c_void;

type LlamaToken = i32;
type LlamaPos = i32;
type LlamaSeqId = i32;

/// Progress callback expected by `llama_model_params::progress_callback`.
pub type LlamaProgressCallback = extern "C" fn(progress: f32, user_data: *mut c_void) -> bool;

/// ABI mirror of `struct llama_model_params` used by `llama.dll`.
#[repr(C)]
#[derive(Clone, Copy)]
struct LlamaModelParams {
    devices: *mut c_void,
    tensor_buft_overrides: *const c_void,
    n_gpu_layers: i32,
    split_mode: i32,
    main_gpu: i32,
    tensor_split: *const f32,
    progress_callback: Option<LlamaProgressCallback>,
    progress_callback_user_data: *mut c_void,
    kv_overrides: *const c_void,
    vocab_only: u8,
    use_mmap: u8,
    use_mlock: u8,
    check_tensors: u8,
}

/// ABI mirror of `struct llama_context_params` used by `llama.dll`.
#[repr(C)]
#[derive(Clone, Copy)]
struct LlamaContextParams {
    n_ctx: u32,
    n_batch: u32,
    n_ubatch: u32,
    n_seq_max: u32,
    n_threads: i32,
    n_threads_batch: i32,
    rope_scaling_type: i32,
    pooling_type: i32,
    attention_type: i32,
    rope_freq_base: f32,
    rope_freq_scale: f32,
    yarn_ext_factor: f32,
    yarn_attn_factor: f32,
    yarn_beta_fast: f32,
    yarn_beta_slow: f32,
    yarn_orig_ctx: u32,
    defrag_thold: f32,
    cb_eval: *mut c_void,
    cb_eval_user_data: *mut c_void,
    type_k: i32,
    type_v: i32,
    abort_callback: *mut c_void,
    abort_callback_data: *mut c_void,
    embeddings: u8,
    offload_kqv: u8,
    flash_attn: u8,
    no_perf: u8,
}

/// ABI mirror of `struct llama_batch`.
#[repr(C)]
struct LlamaBatch {
    n_tokens: i32,
    token: *mut LlamaToken,
    embd: *mut f32,
    pos: *mut LlamaPos,
    n_seq_id: *mut i32,
    seq_id: *mut *mut LlamaSeqId,
    logits: *mut i8,
}

/// ABI mirror of `struct llama_sampler_chain_params`.
#[repr(C)]
#[derive(Clone, Copy)]
struct LlamaSamplerChainParams {
    no_perf: u8,
}

type FnBackendInit = extern "C" fn();
type FnSupportsGpuOffload = extern "C" fn() -> bool;
type FnModelDefaultParams = extern "C" fn() -> LlamaModelParams;
type FnContextDefaultParams = extern "C" fn() -> LlamaContextParams;
type FnSamplerChainDefaultParams = extern "C" fn() -> LlamaSamplerChainParams;
type FnModelLoadFromFile = extern "C" fn(*const c_char, LlamaModelParams) -> LlamaModelPtr;
type FnModelFree = extern "C" fn(LlamaModelPtr);
type FnInitFromModel = extern "C" fn(LlamaModelPtr, LlamaContextParams) -> LlamaContextPtr;
type FnContextFree = extern "C" fn(LlamaContextPtr);
type FnModelGetVocab = extern "C" fn(LlamaModelPtr) -> LlamaVocabPtr;
type FnVocabIsEog = extern "C" fn(LlamaVocabPtr, LlamaToken) -> bool;
type FnTokenize =
    extern "C" fn(LlamaVocabPtr, *const c_char, i32, *mut LlamaToken, i32, bool, bool) -> i32;
type FnTokenToPiece = extern "C" fn(LlamaVocabPtr, LlamaToken, *mut c_char, i32, i32, bool) -> i32;
type FnBatchGetOne = extern "C" fn(*mut LlamaToken, i32) -> LlamaBatch;
type FnDecode = extern "C" fn(LlamaContextPtr, LlamaBatch) -> i32;
type FnSamplerChainInit = extern "C" fn(LlamaSamplerChainParams) -> LlamaSamplerPtr;
type FnSamplerChainAdd = extern "C" fn(LlamaSamplerPtr, LlamaSamplerPtr);
type FnSamplerInitGreedy = extern "C" fn() -> LlamaSamplerPtr;
type FnSamplerSample = extern "C" fn(LlamaSamplerPtr, LlamaContextPtr, i32) -> LlamaToken;
type FnSamplerFree = extern "C" fn(LlamaSamplerPtr);

struct LlamaApi {
    _deps: Vec<OwnedModule>,
    _llama: OwnedModule,
    backend_init: FnBackendInit,
    supports_gpu_offload: FnSupportsGpuOffload,
    model_default_params: FnModelDefaultParams,
    context_default_params: FnContextDefaultParams,
    sampler_chain_default_params: FnSamplerChainDefaultParams,
    model_load_from_file: FnModelLoadFromFile,
    model_free: FnModelFree,
    init_from_model: FnInitFromModel,
    context_free: FnContextFree,
    model_get_vocab: FnModelGetVocab,
    vocab_is_eog: FnVocabIsEog,
    tokenize: FnTokenize,
    token_to_piece: FnTokenToPiece,
    batch_get_one: FnBatchGetOne,
    decode: FnDecode,
    sampler_chain_init: FnSamplerChainInit,
    sampler_chain_add: FnSamplerChainAdd,
    sampler_init_greedy: FnSamplerInitGreedy,
    sampler_sample: FnSamplerSample,
    sampler_free: FnSamplerFree,
}

// SAFETY: Resolved llama.cpp function pointers refer to immutable process code segments while `_llama` is live.
unsafe impl Send for LlamaApi {}
// SAFETY: Concurrent callers synchronize model/context access in `LlamaEngine`.
unsafe impl Sync for LlamaApi {}

fn verify_system_vc_runtime(dll_name: &str) -> bool {
    let wide = to_wide_null(dll_name);
    // SAFETY: `LOAD_LIBRARY_SEARCH_SYSTEM32` avoids current/app directory DLL planting (`QwenTranslationEngine.cs:307`).
    let handle = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if handle.is_null() {
        return false;
    }
    // SAFETY: `handle` was returned by `LoadLibraryExW`.
    unsafe {
        let _ = FreeLibrary(handle);
    }
    true
}

impl LlamaApi {
    unsafe fn from_modules(
        deps: Vec<OwnedModule>,
        llama: OwnedModule,
    ) -> Result<Self, VnCoreError> {
        let mod_h = llama.0;
        // SAFETY: Caller ensures `llama` is loaded and symbols match llama.cpp C ABI.
        unsafe {
            Ok(Self {
                backend_init: resolve_proc(mod_h, c"llama_backend_init")?,
                supports_gpu_offload: resolve_proc(mod_h, c"llama_supports_gpu_offload")?,
                model_default_params: resolve_proc(mod_h, c"llama_model_default_params")?,
                context_default_params: resolve_proc(mod_h, c"llama_context_default_params")?,
                sampler_chain_default_params: resolve_proc(
                    mod_h,
                    c"llama_sampler_chain_default_params",
                )?,
                model_load_from_file: resolve_proc(mod_h, c"llama_model_load_from_file")?,
                model_free: resolve_proc(mod_h, c"llama_model_free")?,
                init_from_model: resolve_proc(mod_h, c"llama_init_from_model")?,
                context_free: resolve_proc(mod_h, c"llama_free")?,
                model_get_vocab: resolve_proc(mod_h, c"llama_model_get_vocab")?,
                vocab_is_eog: resolve_proc(mod_h, c"llama_vocab_is_eog")?,
                tokenize: resolve_proc(mod_h, c"llama_tokenize")?,
                token_to_piece: resolve_proc(mod_h, c"llama_token_to_piece")?,
                batch_get_one: resolve_proc(mod_h, c"llama_batch_get_one")?,
                decode: resolve_proc(mod_h, c"llama_decode")?,
                sampler_chain_init: resolve_proc(mod_h, c"llama_sampler_chain_init")?,
                sampler_chain_add: resolve_proc(mod_h, c"llama_sampler_chain_add")?,
                sampler_init_greedy: resolve_proc(mod_h, c"llama_sampler_init_greedy")?,
                sampler_sample: resolve_proc(mod_h, c"llama_sampler_sample")?,
                sampler_free: resolve_proc(mod_h, c"llama_sampler_free")?,
                _deps: deps,
                _llama: llama,
            })
        }
    }

    fn load_from_dir(runtime_dir: &Path) -> Result<Self, VnCoreError> {
        if !verify_system_vc_runtime("vcruntime140.dll")
            || !verify_system_vc_runtime("msvcp140.dll")
        {
            return Err(runtime_missing(
                "Visual C++ runtime unavailable in System32",
            ));
        }
        let mut deps = Vec::new();
        for dep in ["ggml-base.dll", "ggml-cpu.dll"] {
            let dep_path = runtime_dir.join(dep);
            if !dep_path.is_file() {
                return Err(runtime_missing(format!("missing runtime DLL {dep}")));
            }
            deps.push(load_library_restricted(&to_wide_null(
                &dep_path.to_string_lossy(),
            ))?);
        }
        let llama_path = runtime_dir.join("llama.dll");
        if !llama_path.is_file() {
            return Err(runtime_missing("llama.dll not found"));
        }
        let llama = load_library_restricted(&to_wide_null(&llama_path.to_string_lossy()))?;
        // SAFETY: `llama` was successfully loaded with restricted directory search.
        let api = unsafe { Self::from_modules(deps, llama) }?;
        (api.backend_init)();
        Ok(api)
    }
}

static LLAMA_API: Mutex<Option<(PathBuf, Arc<LlamaApi>)>> = Mutex::new(None);

fn acquire_llama_api(runtime_dir: Option<&Path>) -> Result<Arc<LlamaApi>, VnCoreError> {
    let dir = match runtime_dir {
        Some(p) => p.to_path_buf(),
        None => current_module_dir()
            .ok_or_else(|| runtime_missing("module dir unknown"))?
            .join("translation"),
    };
    let mut guard = LLAMA_API
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached_dir, api)) = guard.as_ref()
        && *cached_dir == dir
    {
        return Ok(Arc::clone(api));
    }
    let loaded = Arc::new(LlamaApi::load_from_dir(&dir)?);
    *guard = Some((dir, Arc::clone(&loaded)));
    Ok(loaded)
}

/// Progress callback invoked by llama.cpp during GGUF weight loading.
pub(crate) extern "C" fn llama_progress_cancel_cb(_progress: f32, user_data: *mut c_void) -> bool {
    if user_data.is_null() {
        return true;
    }
    // SAFETY: `user_data` points to caller's `&AtomicBool` while `llama_model_load_from_file` runs.
    let cancel = unsafe { &*user_data.cast::<AtomicBool>() };
    !cancel.load(Ordering::Acquire)
}

/// Validates a GGUF file header cleanly before passing the path into C++ `llama.dll`.
pub(crate) fn verify_gguf_file(path: &Path) -> Result<(), VnCoreError> {
    let mut file = File::open(path).map_err(|e| {
        VnCoreError::Translation(TranslationError::ModelInvalid(format!(
            "cannot open GGUF model {}: {e}",
            path.display()
        )))
    })?;
    let mut header = [0_u8; 24];
    let n = file.read(&mut header).map_err(|e| {
        VnCoreError::Translation(TranslationError::ModelInvalid(format!(
            "cannot read GGUF header: {e}"
        )))
    })?;
    if !validate_gguf_header(&header[..n]) {
        return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
            "invalid GGUF header".to_owned(),
        )));
    }
    Ok(())
}

/// Loaded `llama.cpp` model and reusable inference context.
pub struct LlamaSession {
    api: Arc<LlamaApi>,
    model: LlamaModelPtr,
    context: LlamaContextPtr,
    vocab: LlamaVocabPtr,
    ctx_size: i32,
}

// SAFETY: `LlamaSession` is owned exclusively by the single M11 ML worker thread.
unsafe impl Send for LlamaSession {}

impl Drop for LlamaSession {
    fn drop(&mut self) {
        if !self.context.is_null() {
            (self.api.context_free)(self.context);
            self.context = std::ptr::null_mut();
        }
        if !self.model.is_null() {
            (self.api.model_free)(self.model);
            self.model = std::ptr::null_mut();
        }
    }
}

/// Parameters controlling GGUF load and context allocation.
#[derive(Debug, Clone, Copy)]
pub struct LlamaLoadConfig {
    /// Context window size in tokens.
    pub context_size: i32,
    /// Batch size in tokens.
    pub batch_size: i32,
    /// Worker thread count.
    pub threads: i32,
    /// Batch thread count.
    pub batch_threads: i32,
    /// Requested GPU layers (`0` = CPU only).
    pub gpu_layers: i32,
}

/// Request parameters for [`LlamaSession::generate_translation`].
pub struct LlamaGenerateReq<'a> {
    /// Rendered model prompt text.
    pub prompt: &'a str,
    /// Prompt format family (`General`, `TranslateGemma`, `Hunyuan`).
    pub prompt_kind: PromptKind,
    /// Input token count for output budget computation.
    pub input_tokens: i32,
}

fn create_context(
    api: &LlamaApi,
    model: LlamaModelPtr,
    cfg: LlamaLoadConfig,
    gpu_layers: i32,
) -> Result<LlamaContextPtr, VnCoreError> {
    let mut cparams = (api.context_default_params)();
    cparams.n_ctx = u32::try_from(cfg.context_size.max(256)).unwrap_or(2048);
    cparams.n_batch = u32::try_from(cfg.batch_size.clamp(32, 2048)).unwrap_or(512);
    cparams.n_threads = cfg.threads.max(1);
    cparams.n_threads_batch = cfg.batch_threads.max(1);
    cparams.flash_attn = 1;
    // Type K/V: 8 = Q8_0 on GPU, 1 = F16 on CPU fallback (`QwenTranslationEngine.cs:333`).
    let kv_type = if gpu_layers > 0 { 8 } else { 1 };
    cparams.type_k = kv_type;
    cparams.type_v = kv_type;
    let context = (api.init_from_model)(model, cparams);
    if context.is_null() {
        (api.model_free)(model);
        return Err(VnCoreError::Failure(
            "llama_init_from_model failed".to_owned(),
        ));
    }
    Ok(context)
}

fn load_model_handle(
    api: &LlamaApi,
    model_path: &Path,
    gpu_layers: i32,
    cancel: &AtomicBool,
) -> Result<LlamaModelPtr, VnCoreError> {
    let path_cstr = CString::new(model_path.to_string_lossy().as_bytes())
        .map_err(|_| VnCoreError::InvalidArg("model path contains NUL"))?;
    let mut mparams = (api.model_default_params)();
    mparams.n_gpu_layers = gpu_layers;
    mparams.use_mmap = 1;
    mparams.use_mlock = 0;
    mparams.progress_callback = Some(llama_progress_cancel_cb);
    mparams.progress_callback_user_data = std::ptr::from_ref(cancel).cast::<c_void>().cast_mut();
    let model = (api.model_load_from_file)(path_cstr.as_ptr(), mparams);
    if cancel.load(Ordering::Acquire) {
        if !model.is_null() {
            (api.model_free)(model);
        }
        return Err(VnCoreError::Translation(TranslationError::Cancelled));
    }
    if model.is_null() {
        return Err(VnCoreError::Translation(TranslationError::ModelInvalid(
            "llama_model_load_from_file failed".to_owned(),
        )));
    }
    Ok(model)
}

impl LlamaSession {
    /// Loads a validated GGUF model from `model_path` using `llama.dll` in `runtime_dir`.
    pub fn open(
        model_path: &Path,
        runtime_dir: Option<&Path>,
        cfg: LlamaLoadConfig,
        cancel: &AtomicBool,
    ) -> Result<Self, VnCoreError> {
        verify_gguf_file(model_path)?;
        let api = acquire_llama_api(runtime_dir)?;
        if cancel.load(Ordering::Acquire) {
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        let gpu_layers = if (api.supports_gpu_offload)() {
            cfg.gpu_layers.max(0)
        } else {
            0
        };
        let model = load_model_handle(&api, model_path, gpu_layers, cancel)?;
        let context = create_context(&api, model, cfg, gpu_layers)?;
        let vocab = (api.model_get_vocab)(model);
        Ok(Self {
            api,
            model,
            context,
            vocab,
            ctx_size: cfg.context_size,
        })
    }

    /// Tokenizes UTF-8 text into `llama` token IDs.
    pub fn tokenize(&self, text: &str, add_special: bool) -> Result<Vec<LlamaToken>, VnCoreError> {
        let len =
            i32::try_from(text.len()).map_err(|_| VnCoreError::InvalidArg("prompt too long"))?;
        let mut tokens = vec![0_i32; text.len().saturating_add(16)];
        let cap = i32::try_from(tokens.len()).unwrap_or(i32::MAX);
        let n = (self.api.tokenize)(
            self.vocab,
            text.as_ptr().cast::<c_char>(),
            len,
            tokens.as_mut_ptr(),
            cap,
            add_special,
            false,
        );
        if n < 0 {
            let needed = usize::try_from(-n).unwrap_or(1024);
            tokens.resize(needed, 0);
            let n2 = (self.api.tokenize)(
                self.vocab,
                text.as_ptr().cast::<c_char>(),
                len,
                tokens.as_mut_ptr(),
                -n,
                add_special,
                false,
            );
            if n2 < 0 {
                return Err(VnCoreError::Failure("llama_tokenize failed".to_owned()));
            }
            tokens.truncate(usize::try_from(n2).unwrap_or(0));
        } else {
            tokens.truncate(usize::try_from(n).unwrap_or(0));
        }
        Ok(tokens)
    }

    /// Runs greedy bounded decoding over `req.prompt`, returning the post-processed translation.
    pub fn generate_translation(
        &self,
        req: &LlamaGenerateReq<'_>,
        cancel: &AtomicBool,
        mut on_preview: impl FnMut(&str),
    ) -> Result<String, VnCoreError> {
        let mut tokens = self.tokenize(req.prompt, true)?;
        let prompt_len = i32::try_from(tokens.len()).unwrap_or(i32::MAX);
        let max_out = compute_output_budget(OutputBudgetInput {
            context_size: self.ctx_size,
            used_tokens: prompt_len,
            reserve_tokens: 128,
            input_tokens: req.input_tokens,
            max_output_tokens: 1024,
        })
        .ok_or(VnCoreError::Translation(TranslationError::TextTooLong {
            len: usize::try_from(prompt_len).unwrap_or(0),
            max: usize::try_from(self.ctx_size).unwrap_or(0),
        }))?;
        let batch = (self.api.batch_get_one)(tokens.as_mut_ptr(), prompt_len);
        if (self.api.decode)(self.context, batch) != 0 {
            return Err(VnCoreError::Failure(
                "llama_decode prompt failed".to_owned(),
            ));
        }
        let sampler = (self.api.sampler_chain_init)((self.api.sampler_chain_default_params)());
        (self.api.sampler_chain_add)(sampler, (self.api.sampler_init_greedy)());
        let ctx = DecodeLoopCtx {
            sampler,
            max_out,
            prompt_kind: req.prompt_kind,
            cancel,
        };
        let res = self.run_decode_steps(&ctx, &mut on_preview);
        (self.api.sampler_free)(sampler);
        res
    }

    fn run_decode_steps(
        &self,
        ctx: &DecodeLoopCtx<'_>,
        on_preview: &mut impl FnMut(&str),
    ) -> Result<String, VnCoreError> {
        let mut out = DecodeOutputState {
            raw: String::new(),
            boundary: JsonBoundaryState::default(),
        };
        for _ in 0..ctx.max_out {
            if ctx.cancel.load(Ordering::Acquire) {
                return Err(VnCoreError::Translation(TranslationError::Cancelled));
            }
            let next_tok = (self.api.sampler_sample)(ctx.sampler, self.context, -1);
            if (self.api.vocab_is_eog)(self.vocab, next_tok) {
                break;
            }
            if self.append_piece(next_tok, ctx.prompt_kind, &mut out) {
                break;
            }
            on_preview(&out.raw);
            let mut single = [next_tok];
            if (self.api.decode)(
                self.context,
                (self.api.batch_get_one)(single.as_mut_ptr(), 1),
            ) != 0
            {
                return Err(VnCoreError::Failure("llama_decode step failed".to_owned()));
            }
        }
        let trimmed = out.raw[..compute_trim_stop_sequence_end(&out.raw)].trim();
        if ctx.prompt_kind == PromptKind::General
            && let Some(parsed) = qwen_try_read_output(trimmed)
        {
            return Ok(parsed);
        }
        Ok(trimmed.to_owned())
    }

    fn append_piece(
        &self,
        token: LlamaToken,
        kind: PromptKind,
        out: &mut DecodeOutputState,
    ) -> bool {
        let mut buf = [0_u8; 256];
        let n_bytes = (self.api.token_to_piece)(
            self.vocab,
            token,
            buf.as_mut_ptr().cast::<c_char>(),
            256,
            0,
            false,
        );
        if n_bytes <= 0 {
            return false;
        }
        let len = usize::try_from(n_bytes).unwrap_or(0).min(buf.len());
        let chunk = String::from_utf8_lossy(&buf[..len]);
        out.raw.push_str(&chunk);
        kind == PromptKind::General && out.boundary.append(&chunk)
    }
}

struct DecodeOutputState {
    raw: String,
    boundary: JsonBoundaryState,
}

struct DecodeLoopCtx<'a> {
    sampler: LlamaSamplerPtr,
    max_out: i32,
    prompt_kind: PromptKind,
    cancel: &'a AtomicBool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_llama_dll_returns_runtime_missing() {
        let err = LlamaApi::load_from_dir(Path::new(r"C:\nonexistent\llama_dir"))
            .err()
            .map(|e| {
                matches!(
                    e,
                    VnCoreError::Translation(TranslationError::RuntimeMissing(_))
                )
            });
        assert_eq!(err, Some(true));
    }

    #[test]
    fn gguf_verification_rejects_bad_or_missing_files() {
        let cancel = AtomicBool::new(false);
        let err = LlamaSession::open(
            Path::new(r"C:\nonexistent\missing.gguf"),
            None,
            LlamaLoadConfig {
                context_size: 2048,
                batch_size: 256,
                threads: 4,
                batch_threads: 4,
                gpu_layers: 0,
            },
            &cancel,
        )
        .err()
        .map(|e| {
            matches!(
                e,
                VnCoreError::Translation(TranslationError::ModelInvalid(_))
            )
        });
        assert_eq!(err, Some(true));
    }

    #[test]
    fn llama_progress_callback_observes_atomic_cancel() {
        let cancel = AtomicBool::new(false);
        let ptr = std::ptr::from_ref(&cancel).cast::<c_void>().cast_mut();
        assert!(llama_progress_cancel_cb(0.5, std::ptr::null_mut()));
        assert!(llama_progress_cancel_cb(0.5, ptr));
        cancel.store(true, Ordering::Release);
        assert!(!llama_progress_cancel_cb(0.5, ptr));
    }
}
