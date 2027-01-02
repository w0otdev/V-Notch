//! Dynamic `LoadLibraryExW` loader for optional `llama.dll` (Qwen / `TranslateGemma` / Hunyuan GGUF).

use std::ffi::{CString, c_char, c_void};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use vnotch_core::translation::policy::{
    CPU_AVX2_ASSETS, CPU_NOAVX_ASSETS, NupkgAssetSpec, VULKAN_ASSETS, find_asset_sha256,
};
use vnotch_core::translation::{
    JsonBoundaryState, OutputBudgetInput, PromptKind, SPECIALIST_STOP_SEQUENCES,
    compute_output_budget, compute_trim_stop_sequence_end, qwen_try_read_output,
    summary_try_read_output, validate_gguf_header,
};
use vnotch_core::{TranslationError, VnCoreError};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

use crate::ml::{
    OwnedModule, current_module_dir, load_library_restricted, open_locked_non_reparse_dll,
    resolve_proc, resolve_proc_opt, runtime_missing, to_wide_null, validate_allowed_runtime_dir,
    verify_locked_dll_sha256,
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

/// ABI mirror of `struct llama_chat_message`.
#[repr(C)]
#[derive(Clone, Copy)]
struct LlamaChatMessage {
    role: *const c_char,
    content: *const c_char,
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
type FnNBatch = extern "C" fn(LlamaContextPtr) -> u32;
type FnGetMemory = extern "C" fn(LlamaContextPtr) -> *mut c_void;
type FnMemoryClear = extern "C" fn(*mut c_void, bool);
type FnKvCacheClear = extern "C" fn(LlamaContextPtr);
type FnModelGetVocab = extern "C" fn(LlamaModelPtr) -> LlamaVocabPtr;
type FnModelChatTemplate = extern "C" fn(LlamaModelPtr, *const c_char) -> *const c_char;
type FnChatApplyTemplate =
    extern "C" fn(*const c_char, *const LlamaChatMessage, usize, bool, *mut c_char, i32) -> i32;
type FnVocabIsEog = extern "C" fn(LlamaVocabPtr, LlamaToken) -> bool;
type FnTokenize =
    extern "C" fn(LlamaVocabPtr, *const c_char, i32, *mut LlamaToken, i32, bool, bool) -> i32;
type FnTokenToPiece = extern "C" fn(LlamaVocabPtr, LlamaToken, *mut c_char, i32, i32, bool) -> i32;
type FnBatchGetOne = extern "C" fn(*mut LlamaToken, i32) -> LlamaBatch;
type FnDecode = extern "C" fn(LlamaContextPtr, LlamaBatch) -> i32;
type FnSamplerChainInit = extern "C" fn(LlamaSamplerChainParams) -> LlamaSamplerPtr;
type FnSamplerChainAdd = extern "C" fn(LlamaSamplerPtr, LlamaSamplerPtr);
type FnSamplerInitGrammar =
    extern "C" fn(LlamaVocabPtr, *const c_char, *const c_char) -> LlamaSamplerPtr;
type FnSamplerInitTopK = extern "C" fn(i32) -> LlamaSamplerPtr;
type FnSamplerInitTopP = extern "C" fn(f32, usize) -> LlamaSamplerPtr;
type FnSamplerInitTemp = extern "C" fn(f32) -> LlamaSamplerPtr;
type FnSamplerInitDist = extern "C" fn(u32) -> LlamaSamplerPtr;
type FnSamplerInitGreedy = extern "C" fn() -> LlamaSamplerPtr;
type FnSamplerSample = extern "C" fn(LlamaSamplerPtr, LlamaContextPtr, i32) -> LlamaToken;
type FnSamplerFree = extern "C" fn(LlamaSamplerPtr);

struct CoreLlamaProcs {
    backend_init: FnBackendInit,
    supports_gpu_offload: FnSupportsGpuOffload,
    model_default_params: FnModelDefaultParams,
    context_default_params: FnContextDefaultParams,
    sampler_chain_default_params: FnSamplerChainDefaultParams,
    model_load_from_file: FnModelLoadFromFile,
    model_free: FnModelFree,
    init_from_model: FnInitFromModel,
    context_free: FnContextFree,
    n_batch: FnNBatch,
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

impl CoreLlamaProcs {
    unsafe fn load(m: windows_sys::Win32::Foundation::HMODULE) -> Result<Self, VnCoreError> {
        // SAFETY: Caller guarantees `m` is a loaded `llama.dll`.
        unsafe {
            Ok(Self {
                backend_init: resolve_proc(m, c"llama_backend_init")?,
                supports_gpu_offload: resolve_proc(m, c"llama_supports_gpu_offload")?,
                model_default_params: resolve_proc(m, c"llama_model_default_params")?,
                context_default_params: resolve_proc(m, c"llama_context_default_params")?,
                sampler_chain_default_params: resolve_proc(
                    m,
                    c"llama_sampler_chain_default_params",
                )?,
                model_load_from_file: resolve_proc(m, c"llama_model_load_from_file")?,
                model_free: resolve_proc(m, c"llama_model_free")?,
                init_from_model: resolve_proc(m, c"llama_init_from_model")?,
                context_free: resolve_proc(m, c"llama_free")?,
                n_batch: resolve_proc(m, c"llama_n_batch")?,
                model_get_vocab: resolve_proc(m, c"llama_model_get_vocab")?,
                vocab_is_eog: resolve_proc(m, c"llama_vocab_is_eog")?,
                tokenize: resolve_proc(m, c"llama_tokenize")?,
                token_to_piece: resolve_proc(m, c"llama_token_to_piece")?,
                batch_get_one: resolve_proc(m, c"llama_batch_get_one")?,
                decode: resolve_proc(m, c"llama_decode")?,
                sampler_chain_init: resolve_proc(m, c"llama_sampler_chain_init")?,
                sampler_chain_add: resolve_proc(m, c"llama_sampler_chain_add")?,
                sampler_init_greedy: resolve_proc(m, c"llama_sampler_init_greedy")?,
                sampler_sample: resolve_proc(m, c"llama_sampler_sample")?,
                sampler_free: resolve_proc(m, c"llama_sampler_free")?,
            })
        }
    }
}

struct LlamaApi {
    _deps: Vec<OwnedModule>,
    _llama: OwnedModule,
    core: CoreLlamaProcs,
    get_memory: Option<FnGetMemory>,
    memory_clear: Option<FnMemoryClear>,
    kv_cache_clear: Option<FnKvCacheClear>,
    model_chat_template: Option<FnModelChatTemplate>,
    chat_apply_template: Option<FnChatApplyTemplate>,
    sampler_init_grammar: Option<FnSamplerInitGrammar>,
    sampler_init_top_k: Option<FnSamplerInitTopK>,
    sampler_init_top_p: Option<FnSamplerInitTopP>,
    sampler_init_temp: Option<FnSamplerInitTemp>,
    sampler_init_dist: Option<FnSamplerInitDist>,
}

impl std::ops::Deref for LlamaApi {
    type Target = CoreLlamaProcs;

    fn deref(&self) -> &Self::Target {
        &self.core
    }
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

struct OptionalLlamaProcs {
    get_memory: Option<FnGetMemory>,
    memory_clear: Option<FnMemoryClear>,
    kv_cache_clear: Option<FnKvCacheClear>,
    model_chat_template: Option<FnModelChatTemplate>,
    chat_apply_template: Option<FnChatApplyTemplate>,
    sampler_init_grammar: Option<FnSamplerInitGrammar>,
    sampler_init_top_k: Option<FnSamplerInitTopK>,
    sampler_init_top_p: Option<FnSamplerInitTopP>,
    sampler_init_temp: Option<FnSamplerInitTemp>,
    sampler_init_dist: Option<FnSamplerInitDist>,
}

impl OptionalLlamaProcs {
    unsafe fn load(mod_h: windows_sys::Win32::Foundation::HMODULE) -> Self {
        // SAFETY: Caller guarantees `mod_h` is a loaded `llama.dll`.
        unsafe {
            Self {
                get_memory: resolve_proc_opt(mod_h, c"llama_get_memory"),
                memory_clear: resolve_proc_opt(mod_h, c"llama_memory_clear"),
                kv_cache_clear: resolve_proc_opt(mod_h, c"llama_kv_cache_clear"),
                model_chat_template: resolve_proc_opt(mod_h, c"llama_model_chat_template"),
                chat_apply_template: resolve_proc_opt(mod_h, c"llama_chat_apply_template"),
                sampler_init_grammar: resolve_proc_opt(mod_h, c"llama_sampler_init_grammar"),
                sampler_init_top_k: resolve_proc_opt(mod_h, c"llama_sampler_init_top_k"),
                sampler_init_top_p: resolve_proc_opt(mod_h, c"llama_sampler_init_top_p"),
                sampler_init_temp: resolve_proc_opt(mod_h, c"llama_sampler_init_temp"),
                sampler_init_dist: resolve_proc_opt(mod_h, c"llama_sampler_init_dist"),
            }
        }
    }
}

impl LlamaApi {
    unsafe fn from_modules(
        deps: Vec<OwnedModule>,
        llama: OwnedModule,
    ) -> Result<Self, VnCoreError> {
        let m = llama.0;
        // SAFETY: Caller ensures `llama` is loaded and symbols match llama.cpp C ABI.
        unsafe {
            let core = CoreLlamaProcs::load(m)?;
            let opt = OptionalLlamaProcs::load(m);
            Ok(Self {
                core,
                get_memory: opt.get_memory,
                memory_clear: opt.memory_clear,
                kv_cache_clear: opt.kv_cache_clear,
                model_chat_template: opt.model_chat_template,
                chat_apply_template: opt.chat_apply_template,
                sampler_init_grammar: opt.sampler_init_grammar,
                sampler_init_top_k: opt.sampler_init_top_k,
                sampler_init_top_p: opt.sampler_init_top_p,
                sampler_init_temp: opt.sampler_init_temp,
                sampler_init_dist: opt.sampler_init_dist,
                _deps: deps,
                _llama: llama,
            })
        }
    }

    fn clear_kv_cache(&self, ctx: LlamaContextPtr) {
        if let (Some(get_mem), Some(mem_clear)) = (self.get_memory, self.memory_clear) {
            let mem = get_mem(ctx);
            if !mem.is_null() {
                mem_clear(mem, true);
                return;
            }
        }
        if let Some(kv_clear) = self.kv_cache_clear {
            kv_clear(ctx);
        }
    }

    fn lock_and_verify_manifest(
        dir: &Path,
        specs: &[NupkgAssetSpec<'_>],
    ) -> Result<Vec<File>, VnCoreError> {
        let mut locks = Vec::with_capacity(specs.len());
        for spec in specs {
            let mut file = open_locked_non_reparse_dll(&dir.join(spec.name))?;
            verify_locked_dll_sha256(&mut file, spec.sha256_hex)?;
            locks.push(file);
        }
        Ok(locks)
    }

    fn verify_and_lock_cpu_dll(cpu_dir: &Path) -> Result<File, VnCoreError> {
        let cpu_path = cpu_dir.join("ggml-cpu.dll");
        let mut file = open_locked_non_reparse_dll(&cpu_path)?;
        let is_avx2 = cpu_dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("avx2"));
        let is_noavx = cpu_dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("noavx"));
        let avx2_sha = find_asset_sha256(&CPU_AVX2_ASSETS, "ggml-cpu.dll");
        let noavx_sha = find_asset_sha256(&CPU_NOAVX_ASSETS, "ggml-cpu.dll");
        let ok = if is_avx2 {
            avx2_sha.is_some_and(|h| verify_locked_dll_sha256(&mut file, h).is_ok())
        } else if is_noavx {
            noavx_sha.is_some_and(|h| verify_locked_dll_sha256(&mut file, h).is_ok())
        } else {
            avx2_sha.is_some_and(|h| verify_locked_dll_sha256(&mut file, h).is_ok())
                || noavx_sha.is_some_and(|h| verify_locked_dll_sha256(&mut file, h).is_ok())
        };
        if !ok {
            return Err(VnCoreError::Unauthorized(
                "ggml-cpu.dll sha256 digest mismatch",
            ));
        }
        Ok(file)
    }

    fn load_vulkan_cpu_and_llama(
        llama_path: &Path,
        cpu_dirs: &[PathBuf],
        deps: &mut Vec<OwnedModule>,
    ) -> Result<OwnedModule, VnCoreError> {
        let mut last_err = None;
        for cpu_dir in cpu_dirs {
            let Ok(_cpu_lock) = Self::verify_and_lock_cpu_dll(cpu_dir) else {
                continue;
            };
            let cpu_path = cpu_dir.join("ggml-cpu.dll");
            if let Ok(cpu_mod) = load_library_restricted(&to_wide_null(&cpu_path.to_string_lossy()))
                && let Ok(llama) =
                    load_library_restricted(&to_wide_null(&llama_path.to_string_lossy()))
            {
                deps.push(cpu_mod);
                return Ok(llama);
            }
            last_err = Some(runtime_missing("failed loading vulkan ggml-cpu/llama"));
        }
        Err(last_err.unwrap_or_else(|| runtime_missing("missing ggml-cpu.dll for vulkan")))
    }

    fn try_load_vulkan_dir(vulkan_dir: &Path, cpu_dirs: &[PathBuf]) -> Result<Self, VnCoreError> {
        let vk_locks = Self::lock_and_verify_manifest(vulkan_dir, &VULKAN_ASSETS)?;
        let mut deps = Vec::with_capacity(4);
        // Load Vulkan's ggml-base first so CPU DLLs bind against it (`TranslationNativeRuntime.cs:164`).
        for req in ["ggml-base.dll", "ggml.dll", "ggml-vulkan.dll"] {
            deps.push(load_library_restricted(&to_wide_null(
                &vulkan_dir.join(req).to_string_lossy(),
            ))?);
        }
        let llama =
            Self::load_vulkan_cpu_and_llama(&vulkan_dir.join("llama.dll"), cpu_dirs, &mut deps)?;
        drop(vk_locks);
        // SAFETY: `llama` and all Vulkan/CPU deps are loaded via restricted search.
        let api = unsafe { Self::from_modules(deps, llama) }?;
        (api.backend_init)();
        Ok(api)
    }

    fn lock_cpu_dir(dir: &Path) -> Result<Vec<File>, VnCoreError> {
        let is_avx2 = dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("avx2"));
        let is_noavx = dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("noavx"));
        if is_avx2 {
            Self::lock_and_verify_manifest(dir, &CPU_AVX2_ASSETS)
        } else if is_noavx {
            Self::lock_and_verify_manifest(dir, &CPU_NOAVX_ASSETS)
        } else {
            Self::lock_and_verify_manifest(dir, &CPU_AVX2_ASSETS)
                .or_else(|_| Self::lock_and_verify_manifest(dir, &CPU_NOAVX_ASSETS))
        }
    }

    fn try_load_cpu_dir(dir: &Path) -> Result<Self, VnCoreError> {
        let cpu_locks = Self::lock_cpu_dir(dir)?;
        let mut deps = Vec::with_capacity(3);
        for req in ["ggml-base.dll", "ggml-cpu.dll", "ggml.dll"] {
            let p = dir.join(req);
            deps.push(load_library_restricted(&to_wide_null(
                &p.to_string_lossy(),
            ))?);
        }
        let llama_path = dir.join("llama.dll");
        let llama = load_library_restricted(&to_wide_null(&llama_path.to_string_lossy()))?;
        drop(cpu_locks);
        // SAFETY: `llama` was successfully loaded with restricted directory search.
        let api = unsafe { Self::from_modules(deps, llama) }?;
        (api.backend_init)();
        Ok(api)
    }

    fn load_from_dir(runtime_dir: &Path, prefer_gpu: bool) -> Result<Self, VnCoreError> {
        validate_allowed_runtime_dir(runtime_dir, true)?;
        if !verify_system_vc_runtime("vcruntime140.dll")
            || !verify_system_vc_runtime("vcruntime140_1.dll")
            || !verify_system_vc_runtime("msvcp140.dll")
        {
            return Err(runtime_missing(
                "Visual C++ runtime unavailable in System32",
            ));
        }
        let avx2 = std::is_x86_feature_detected!("avx2");
        let (vulkan_dirs, cpu_dirs) = collect_runtime_candidates(runtime_dir, avx2);
        if prefer_gpu {
            for vk_dir in &vulkan_dirs {
                if let Ok(api) = Self::try_load_vulkan_dir(vk_dir, &cpu_dirs) {
                    return Ok(api);
                }
            }
        }
        for cpu_dir in &cpu_dirs {
            if let Ok(api) = Self::try_load_cpu_dir(cpu_dir) {
                return Ok(api);
            }
        }
        Err(runtime_missing("llama.dll not found in runtime candidates"))
    }
}

fn push_unique_path(list: &mut Vec<PathBuf>, path: PathBuf) {
    if !list.iter().any(|existing| existing == &path) {
        list.push(path);
    }
}

fn append_base_candidates(
    base: &Path,
    avx2: bool,
    vulkan: &mut Vec<PathBuf>,
    cpu: &mut Vec<PathBuf>,
) {
    push_unique_path(vulkan, base.join("vulkan"));
    push_unique_path(vulkan, base.to_path_buf());
    if avx2 {
        push_unique_path(cpu, base.join("avx2"));
    }
    push_unique_path(cpu, base.join("noavx"));
    push_unique_path(cpu, base.to_path_buf());
}

fn collect_runtime_candidates_with_bundled(
    runtime_dir: &Path,
    bundled_roots: &[PathBuf],
    avx2: bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut vulkan = Vec::new();
    let mut cpu = Vec::new();
    // Prefer bundled `<exe_dir>/vulkan` and `<exe_dir>/runtimes/win-x64/native/vulkan`
    // before downloaded Vulkan assets in the writable `%LOCALAPPDATA%` runtime directory.
    for root in bundled_roots {
        push_unique_path(&mut vulkan, root.join("vulkan"));
        push_unique_path(
            &mut vulkan,
            root.join("runtimes")
                .join("win-x64")
                .join("native")
                .join("vulkan"),
        );
    }
    let mut bases = vec![runtime_dir.to_path_buf()];
    push_unique_path(
        &mut bases,
        runtime_dir.join("runtimes").join("win-x64").join("native"),
    );
    for root in bundled_roots {
        push_unique_path(&mut bases, root.clone());
        push_unique_path(
            &mut bases,
            root.join("runtimes").join("win-x64").join("native"),
        );
    }
    for base in &bases {
        append_base_candidates(base, avx2, &mut vulkan, &mut cpu);
    }
    (vulkan, cpu)
}

fn collect_runtime_candidates(runtime_dir: &Path, avx2: bool) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut bundled = Vec::new();
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        push_unique_path(&mut bundled, exe_dir);
    }
    if let Some(mod_dir) = current_module_dir() {
        push_unique_path(&mut bundled, mod_dir);
    }
    collect_runtime_candidates_with_bundled(runtime_dir, &bundled, avx2)
}

pub(crate) fn cpu_runtime_available(runtime_dir: &Path, avx2: bool) -> bool {
    let (_, dirs) = collect_runtime_candidates(runtime_dir, avx2);
    dirs.iter().any(|dir| LlamaApi::lock_cpu_dir(dir).is_ok())
}

static LLAMA_API: Mutex<Option<(PathBuf, bool, Arc<LlamaApi>)>> = Mutex::new(None);

fn acquire_llama_api(
    runtime_dir: Option<&Path>,
    prefer_gpu: bool,
) -> Result<Arc<LlamaApi>, VnCoreError> {
    let dir = match runtime_dir {
        Some(p) => p.to_path_buf(),
        None => current_module_dir()
            .ok_or_else(|| runtime_missing("module dir unknown"))?
            .join("translation"),
    };
    validate_allowed_runtime_dir(&dir, true)?;
    let mut guard = LLAMA_API
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached_dir, cached_gpu, api)) = guard.as_ref()
        && *cached_dir == dir
        && *cached_gpu == prefer_gpu
    {
        return Ok(Arc::clone(api));
    }
    let loaded = Arc::new(LlamaApi::load_from_dir(&dir, prefer_gpu)?);
    *guard = Some((dir, prefer_gpu, Arc::clone(&loaded)));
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
    effective_gpu_layers: i32,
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

const OUTPUT_GRAMMAR: &str = concat!(
    "root ::= \"{\" ws \"\\\"translation\\\"\" ws \":\" ws string ws \"}\" ws\n",
    "string ::= \"\\\"\" char* \"\\\"\"\n",
    "char ::= [^\"\\\\\\x00-\\x1F] | \"\\\\\" ([\"\\\\/bfnrt] | \"u\" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F])\n",
    "ws ::= [ \\t\\n\\r]*\n"
);

const SUMMARY_GRAMMAR: &str = concat!(
    "root ::= \"{\" ws \"\\\"summary\\\"\" ws \":\" ws string ws \"}\" ws\n",
    "string ::= \"\\\"\" char* \"\\\"\"\n",
    "char ::= [^\"\\\\\\x00-\\x1F] | \"\\\\\" ([\"\\\\/bfnrt] | \"u\" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F])\n",
    "ws ::= [ \\t\\n\\r]*\n"
);

/// GBNF grammar selection matching `QwenTranslationEngine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlamaGrammarKind {
    /// No GBNF grammar constraint.
    None,
    /// Strict `{"translation":"..."}` JSON grammar (`OutputGrammar`).
    OutputJson,
    /// Strict `{"translation":"<subject> ..."}` declarative statement grammar (`JsonStatementGrammar`).
    JsonStatement {
        /// Required English statement subject prefix (e.g. `"You"`, `"He"`).
        subject: String,
    },
    /// Strict `{"summary":"..."}` JSON grammar (`SummaryGrammar`).
    SummaryJson,
    /// Specialist model declarative statement grammar (`<subject> [^?？؟]*`).
    SpecialistStatement {
        /// Required English statement subject prefix.
        subject: String,
    },
}

impl LlamaGrammarKind {
    fn to_gbnf(&self) -> Option<String> {
        match self {
            Self::None => Option::None,
            Self::OutputJson => Some(OUTPUT_GRAMMAR.to_owned()),
            Self::SummaryJson => Some(SUMMARY_GRAMMAR.to_owned()),
            Self::JsonStatement { subject } => {
                let safe: String = subject
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
                    .collect();
                Some(format!(
                    "root ::= \"{{\" ws \"\\\"translation\\\"\" ws \":\" ws \"\\\"{safe} \" char* \"\\\"\" ws \"}}\" ws\n\
                     char ::= [^\"\\\\?？؟\\x00-\\x1F] | \"\\\\\" ([\"\\\\/bfnrt] | \"u\" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F])\n\
                     ws ::= [ \\t\\n\\r]*\n"
                ))
            }
            Self::SpecialistStatement { subject } => {
                let safe: String = subject
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
                    .collect();
                Some(format!(
                    "root ::= \"{safe} \" body\nbody ::= [^?？؟\\x00-\\x1F]*\n"
                ))
            }
        }
    }
}

/// Request parameters for [`LlamaSession::generate_translation`].
pub struct LlamaGenerateReq<'a> {
    /// Rendered model prompt text.
    pub prompt: &'a str,
    /// Prompt format family (`General`, `TranslateGemma`, `Hunyuan`).
    pub prompt_kind: PromptKind,
    /// Input token count for output budget computation.
    pub input_tokens: i32,
    /// Maximum output tokens configured by options.
    pub max_output_tokens: i32,
    /// Sampling temperature in `[0, 200]` percent (`<= 0` selects greedy).
    pub temperature_percent: i32,
    /// Nucleus top-p in `(0, 100]` percent.
    pub top_p_percent: i32,
    /// Top-k cutoff (`<= 0` disabled).
    pub top_k: i32,
    /// Optional GBNF grammar constraint.
    pub grammar: LlamaGrammarKind,
}

fn resolve_llama_threads(configured: i32) -> i32 {
    if configured > 0 {
        return configured.clamp(1, 64);
    }
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    i32::try_from(cores / 2).unwrap_or(4).clamp(1, 8)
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
    cparams.n_threads = resolve_llama_threads(cfg.threads);
    cparams.n_threads_batch = resolve_llama_threads(cfg.batch_threads);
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
        return Err(if gpu_layers > 0 {
            VnCoreError::Failure("llama_model_load_from_file GPU backend failed".to_owned())
        } else {
            VnCoreError::Translation(TranslationError::ModelInvalid(
                "llama_model_load_from_file failed".to_owned(),
            ))
        });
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
        let api = acquire_llama_api(runtime_dir, cfg.gpu_layers > 0)?;
        if cancel.load(Ordering::Acquire) {
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        let gpu_layers = if cfg.gpu_layers > 0 && (api.supports_gpu_offload)() {
            cfg.gpu_layers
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
            effective_gpu_layers: gpu_layers,
        })
    }

    fn render_chat_messages(
        apply: FnChatApplyTemplate,
        tmpl_ptr: *const c_char,
        msgs: &[LlamaChatMessage; 2],
    ) -> Option<String> {
        let needed = apply(
            tmpl_ptr,
            msgs.as_ptr(),
            msgs.len(),
            true,
            std::ptr::null_mut(),
            0,
        );
        if needed <= 0 {
            return None;
        }
        let mut buf = vec![0_u8; usize::try_from(needed).unwrap_or(0).saturating_add(1)];
        let cap = i32::try_from(buf.len()).unwrap_or(i32::MAX);
        let written = apply(
            tmpl_ptr,
            msgs.as_ptr(),
            msgs.len(),
            true,
            buf.as_mut_ptr().cast(),
            cap,
        );
        (written > 0).then(|| {
            let end = usize::try_from(written).unwrap_or(0).min(buf.len());
            String::from_utf8_lossy(&buf[..end]).into_owned()
        })
    }

    fn try_model_chat_template(
        &self,
        system: &str,
        user: &str,
    ) -> Result<Option<String>, VnCoreError> {
        let Some(apply) = self.api.chat_apply_template else {
            return Ok(None);
        };
        let tmpl_ptr = self
            .api
            .model_chat_template
            .map_or(std::ptr::null(), |f| f(self.model, std::ptr::null()));
        if tmpl_ptr.is_null() {
            return Ok(None);
        }
        let sys_c = CString::new(system.as_bytes())
            .map_err(|_| VnCoreError::InvalidArg("system prompt contains NUL"))?;
        let usr_c = CString::new(user.as_bytes())
            .map_err(|_| VnCoreError::InvalidArg("user prompt contains NUL"))?;
        let msgs = [
            LlamaChatMessage {
                role: c"system".as_ptr(),
                content: sys_c.as_ptr(),
            },
            LlamaChatMessage {
                role: c"user".as_ptr(),
                content: usr_c.as_ptr(),
            },
        ];
        Ok(Self::render_chat_messages(apply, tmpl_ptr, &msgs))
    }

    /// Formats `(system, user)` messages using the GGUF chat template (`ChatML` fallback).
    pub fn format_chat_prompt(&self, system: &str, user: &str) -> Result<String, VnCoreError> {
        if let Some(rendered) = self.try_model_chat_template(system, user)? {
            return Ok(rendered);
        }
        Ok(format!(
            "<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{user}<|im_end|>\n<|im_start|>assistant\n"
        ))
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

    fn add_sampling_stages(&self, chain: LlamaSamplerPtr, req: &LlamaGenerateReq<'_>) {
        if req.top_k > 0
            && let Some(init_top_k) = self.api.sampler_init_top_k
        {
            (self.api.sampler_chain_add)(chain, init_top_k(req.top_k));
        }
        if (1..100).contains(&req.top_p_percent)
            && let Some(init_top_p) = self.api.sampler_init_top_p
        {
            #[allow(
                clippy::cast_precision_loss,
                reason = "top_p_percent is bounded in 1..100"
            )]
            let p = req.top_p_percent as f32 / 100.0;
            (self.api.sampler_chain_add)(chain, init_top_p(p, 1));
        }
        if let Some(init_temp) = self.api.sampler_init_temp {
            #[allow(
                clippy::cast_precision_loss,
                reason = "temperature_percent is bounded option integer"
            )]
            let t = req.temperature_percent as f32 / 100.0;
            (self.api.sampler_chain_add)(chain, init_temp(t));
        }
        let selector = self.api.sampler_init_dist.map_or_else(
            || (self.api.sampler_init_greedy)(),
            |init_dist| init_dist(42),
        );
        (self.api.sampler_chain_add)(chain, selector);
    }

    fn build_sampler_chain(&self, req: &LlamaGenerateReq<'_>) -> LlamaSamplerPtr {
        let chain = (self.api.sampler_chain_init)((self.api.sampler_chain_default_params)());
        if let (Some(init_grammar), Some(gbnf)) =
            (self.api.sampler_init_grammar, req.grammar.to_gbnf())
            && let Ok(g_cstr) = CString::new(gbnf)
        {
            let g_sampler = init_grammar(self.vocab, g_cstr.as_ptr(), c"root".as_ptr());
            if !g_sampler.is_null() {
                (self.api.sampler_chain_add)(chain, g_sampler);
            }
        }
        if req.temperature_percent <= 0 {
            (self.api.sampler_chain_add)(chain, (self.api.sampler_init_greedy)());
        } else {
            self.add_sampling_stages(chain, req);
        }
        chain
    }

    /// Configured KV cache context capacity in tokens.
    #[must_use]
    pub const fn ctx_size(&self) -> i32 {
        self.ctx_size
    }

    /// Actual GPU offload layer count active for this loaded session (`0` on CPU).
    #[must_use]
    pub const fn effective_gpu_layers(&self) -> i32 {
        self.effective_gpu_layers
    }

    fn run_prefill_and_decode(
        &self,
        (req, mut tokens): (&LlamaGenerateReq<'_>, Vec<LlamaToken>),
        cfg: &PrefillDecodeCfg<'_>,
        on_preview: &mut impl FnMut(&str),
    ) -> Result<String, VnCoreError> {
        // Always reset KV memory before decoding a fresh prompt on a reused context.
        self.api.clear_kv_cache(self.context);
        let batch_size = usize::try_from((self.api.n_batch)(self.context)).unwrap_or(0);
        decode_prompt_batches(&mut tokens, batch_size, cfg.cancel, |chunk, start| {
            let len = i32::try_from(chunk.len()).unwrap_or(0);
            let mut batch = (self.api.batch_get_one)(chunk.as_mut_ptr(), len);
            // Continue the same sequence across batches without clearing KV between chunks.
            let mut positions: Vec<i32> = (start..start + len).collect();
            batch.pos = positions.as_mut_ptr();
            (self.api.decode)(self.context, batch)
        })?;
        let sampler = self.build_sampler_chain(req);
        let ctx = DecodeLoopCtx {
            sampler,
            max_out: cfg.max_out,
            mode: cfg.mode,
            cancel: cfg.cancel,
        };
        let res = self.run_decode_steps(&ctx, on_preview);
        (self.api.sampler_free)(sampler);
        res
    }

    /// Runs bounded decoding over `req.prompt`, returning the post-processed translation.
    pub fn generate_translation(
        &self,
        req: &LlamaGenerateReq<'_>,
        cancel: &AtomicBool,
        mut on_preview: impl FnMut(&str),
    ) -> Result<String, VnCoreError> {
        let tokens = self.tokenize(req.prompt, true)?;
        let prompt_len = i32::try_from(tokens.len()).unwrap_or(i32::MAX);
        let max_out = compute_output_budget(OutputBudgetInput {
            context_size: self.ctx_size,
            used_tokens: prompt_len,
            reserve_tokens: 128,
            input_tokens: req.input_tokens,
            max_output_tokens: req.max_output_tokens.max(16),
        })
        .ok_or(VnCoreError::Translation(TranslationError::TextTooLong {
            len: usize::try_from(prompt_len).unwrap_or(0),
            max: usize::try_from(self.ctx_size).unwrap_or(0),
        }))?;
        let mode = if req.prompt_kind == PromptKind::General {
            DecodeMode::GeneralJson
        } else {
            DecodeMode::Specialist
        };
        let cfg = PrefillDecodeCfg {
            max_out,
            mode,
            cancel,
        };
        self.run_prefill_and_decode((req, tokens), &cfg, &mut on_preview)
    }

    /// Runs a single-pass summary decode with `SummaryGrammar` (`QwenTranslationEngine.Summarization`).
    pub fn generate_summary(
        &self,
        prompt: &str,
        output_budget: i32,
        cancel: &AtomicBool,
    ) -> Result<String, VnCoreError> {
        let tokens = self.tokenize(prompt, true)?;
        let req = LlamaGenerateReq {
            prompt,
            prompt_kind: PromptKind::General,
            input_tokens: 0,
            max_output_tokens: output_budget,
            temperature_percent: 20,
            top_p_percent: 80,
            top_k: 20,
            grammar: LlamaGrammarKind::SummaryJson,
        };
        let cfg = PrefillDecodeCfg {
            max_out: output_budget.max(16),
            mode: DecodeMode::SummaryJson,
            cancel,
        };
        self.run_prefill_and_decode((&req, tokens), &cfg, &mut |_| {})
    }

    fn decode_single_token(&self, tok: i32) -> Result<(), VnCoreError> {
        let mut single = [tok];
        if (self.api.decode)(
            self.context,
            (self.api.batch_get_one)(single.as_mut_ptr(), 1),
        ) != 0
        {
            return Err(VnCoreError::Failure("llama_decode step failed".to_owned()));
        }
        Ok(())
    }

    fn run_decode_steps(
        &self,
        ctx: &DecodeLoopCtx<'_>,
        on_preview: &mut impl FnMut(&str),
    ) -> Result<String, VnCoreError> {
        let mut out = DecodeOutputState::new();
        let mut completed = false;
        let mut generated = 0_i32;
        for _ in 0..ctx.max_out {
            if ctx.cancel.load(Ordering::Acquire) {
                return Err(VnCoreError::Translation(TranslationError::Cancelled));
            }
            let next_tok = (self.api.sampler_sample)(ctx.sampler, self.context, -1);
            if (self.api.vocab_is_eog)(self.vocab, next_tok) {
                break;
            }
            generated += 1;
            if self.append_piece(next_tok, ctx.mode, &mut out) {
                completed = true;
                break;
            }
            on_preview(&out.raw);
            self.decode_single_token(next_tok)?;
        }
        if out.utf8.flush(&mut out.raw, &mut out.boundary) && ctx.mode.is_json() {
            completed = true;
        }
        let trimmed = out.raw[..compute_trim_stop_sequence_end(&out.raw)].trim();
        self.finalize_decoded_output(
            ctx,
            &DecodedFinishInfo {
                trimmed,
                completed,
                generated_tokens: generated,
            },
        )
    }

    fn validate_decoded_tokens(
        &self,
        candidate: &str,
        ctx: &DecodeLoopCtx<'_>,
        generated_tokens: i32,
    ) -> Result<(), VnCoreError> {
        let out_tokens = self
            .tokenize(candidate, false)
            .map_or(generated_tokens, |t| {
                i32::try_from(t.len()).unwrap_or(generated_tokens)
            });
        if candidate.is_empty() || out_tokens >= ctx.max_out - 8 {
            return Err(VnCoreError::Translation(TranslationError::TextTooLong {
                len: usize::try_from(out_tokens).unwrap_or(0),
                max: usize::try_from(ctx.max_out).unwrap_or(0),
            }));
        }
        Ok(())
    }

    fn finalize_decoded_output(
        &self,
        ctx: &DecodeLoopCtx<'_>,
        info: &DecodedFinishInfo<'_>,
    ) -> Result<String, VnCoreError> {
        finalize_mode_output(ctx.mode, ctx.max_out, info, |candidate| {
            self.validate_decoded_tokens(candidate, ctx, info.generated_tokens)
        })
    }

    fn append_piece(
        &self,
        token: LlamaToken,
        mode: DecodeMode,
        out: &mut DecodeOutputState,
    ) -> bool {
        let cap = i32::try_from(out.piece_buf.len()).unwrap_or(256);
        let mut n_bytes = (self.api.token_to_piece)(
            self.vocab,
            token,
            out.piece_buf.as_mut_ptr().cast::<c_char>(),
            cap,
            0,
            false,
        );
        if n_bytes < 0 {
            let needed = usize::try_from(-n_bytes).unwrap_or(0).min(65_536);
            if needed == 0 {
                return false;
            }
            out.piece_buf.resize(needed, 0);
            let new_cap = i32::try_from(out.piece_buf.len()).unwrap_or(i32::MAX);
            n_bytes = (self.api.token_to_piece)(
                self.vocab,
                token,
                out.piece_buf.as_mut_ptr().cast::<c_char>(),
                new_cap,
                0,
                false,
            );
        }
        if n_bytes <= 0 {
            return false;
        }
        let len = usize::try_from(n_bytes)
            .unwrap_or(0)
            .min(out.piece_buf.len());
        out.push_buffered_piece(mode, len)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodeMode {
    GeneralJson,
    SummaryJson,
    Specialist,
}

impl DecodeMode {
    const fn is_json(self) -> bool {
        matches!(self, Self::GeneralJson | Self::SummaryJson)
    }
}

fn finalize_mode_output(
    mode: DecodeMode,
    max_out: i32,
    info: &DecodedFinishInfo<'_>,
    check_tokens: impl FnOnce(&str) -> Result<(), VnCoreError>,
) -> Result<String, VnCoreError> {
    match mode {
        DecodeMode::SummaryJson => {
            if !info.completed {
                return Err(VnCoreError::Failure("translation.summaryFailed".to_owned()));
            }
            summary_try_read_output(info.trimmed)
                .ok_or_else(|| VnCoreError::Failure("translation.summaryFailed".to_owned()))
        }
        DecodeMode::GeneralJson => {
            let Some(parsed) = qwen_try_read_output(info.trimmed) else {
                if !info.completed && info.generated_tokens >= max_out - 8 {
                    return Err(VnCoreError::Translation(TranslationError::TextTooLong {
                        len: usize::try_from(info.generated_tokens).unwrap_or(0),
                        max: usize::try_from(max_out).unwrap_or(0),
                    }));
                }
                return Err(VnCoreError::Failure("translation.failed".to_owned()));
            };
            check_tokens(&parsed)?;
            Ok(parsed)
        }
        DecodeMode::Specialist => {
            if info.trimmed.is_empty() {
                return Err(VnCoreError::Failure("translation.failed".to_owned()));
            }
            check_tokens(info.trimmed)?;
            Ok(info.trimmed.to_owned())
        }
    }
}

struct DecodedFinishInfo<'a> {
    trimmed: &'a str,
    completed: bool,
    generated_tokens: i32,
}

#[derive(Default)]
struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    fn emit_valid_prefix(
        &mut self,
        valid_up_to: usize,
        out: &mut String,
        boundary: &mut JsonBoundaryState,
    ) -> bool {
        if valid_up_to > 0
            && let Ok(prefix) = std::str::from_utf8(&self.pending[..valid_up_to])
        {
            out.push_str(prefix);
            return boundary.append(prefix);
        }
        false
    }

    fn push_bytes(
        &mut self,
        bytes: &[u8],
        out: &mut String,
        boundary: &mut JsonBoundaryState,
    ) -> bool {
        self.pending.extend_from_slice(bytes);
        let mut closed = false;
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    out.push_str(valid);
                    closed |= boundary.append(valid);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    closed |= self.emit_valid_prefix(valid_up_to, out, boundary);
                    let Some(err_len) = err.error_len() else {
                        self.pending.drain(..valid_up_to);
                        break;
                    };
                    out.push('\u{FFFD}');
                    let _ = boundary.append("\u{FFFD}");
                    self.pending.drain(..valid_up_to + err_len);
                    if self.pending.is_empty() {
                        break;
                    }
                }
            }
        }
        closed
    }

    fn flush(&mut self, out: &mut String, boundary: &mut JsonBoundaryState) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        let tail = String::from_utf8_lossy(&self.pending);
        out.push_str(&tail);
        let closed = boundary.append(&tail);
        self.pending.clear();
        closed
    }
}

struct DecodeOutputState {
    raw: String,
    piece_buf: Vec<u8>,
    utf8: Utf8StreamDecoder,
    boundary: JsonBoundaryState,
}

impl DecodeOutputState {
    fn new() -> Self {
        Self {
            raw: String::new(),
            piece_buf: vec![0_u8; 256],
            utf8: Utf8StreamDecoder::default(),
            boundary: JsonBoundaryState::default(),
        }
    }

    fn push_buffered_piece(&mut self, mode: DecodeMode, len: usize) -> bool {
        let closed =
            self.utf8
                .push_bytes(&self.piece_buf[..len], &mut self.raw, &mut self.boundary);
        Self::check_stop(mode, closed, &self.raw)
    }

    #[cfg(test)]
    fn push_piece_bytes(&mut self, mode: DecodeMode, bytes: &[u8]) -> bool {
        let closed = self
            .utf8
            .push_bytes(bytes, &mut self.raw, &mut self.boundary);
        Self::check_stop(mode, closed, &self.raw)
    }

    fn check_stop(mode: DecodeMode, closed: bool, raw: &str) -> bool {
        if mode.is_json() {
            closed
        } else {
            SPECIALIST_STOP_SEQUENCES
                .iter()
                .any(|stop| raw.contains(stop))
        }
    }
}

struct PrefillDecodeCfg<'a> {
    max_out: i32,
    mode: DecodeMode,
    cancel: &'a AtomicBool,
}

struct DecodeLoopCtx<'a> {
    sampler: LlamaSamplerPtr,
    max_out: i32,
    mode: DecodeMode,
    cancel: &'a AtomicBool,
}

fn decode_prompt_batches(
    tokens: &mut [LlamaToken],
    batch_size: usize,
    cancel: &AtomicBool,
    mut decode: impl FnMut(&mut [LlamaToken], i32) -> i32,
) -> Result<(), VnCoreError> {
    if batch_size == 0 || tokens.is_empty() || tokens.len() > i32::MAX as usize {
        return Err(VnCoreError::InvalidArg("invalid prompt batch size"));
    }
    let mut position = 0;
    for chunk in tokens.chunks_mut(batch_size) {
        if cancel.load(Ordering::Acquire) {
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        if decode(chunk, position) != 0 {
            return Err(VnCoreError::Failure(
                "llama_decode prompt failed".to_owned(),
            ));
        }
        position += i32::try_from(chunk.len()).unwrap_or(0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_prefill_respects_batch_capacity_and_token_positions() {
        let original: Vec<LlamaToken> = (0..777).collect();
        for batch_size in [32, 256, 512, 1024] {
            let mut tokens = original.clone();
            let mut decoded = Vec::new();
            decode_prompt_batches(
                &mut tokens,
                batch_size,
                &AtomicBool::new(false),
                |chunk, start| {
                    assert!(chunk.len() <= batch_size);
                    assert_eq!(usize::try_from(start).unwrap(), decoded.len());
                    decoded.extend_from_slice(chunk);
                    0
                },
            )
            .unwrap();
            assert_eq!(decoded, original);
        }
    }

    #[test]
    fn prompt_prefill_stops_on_cancellation_or_decode_failure() {
        let cancel = AtomicBool::new(false);
        let mut calls = 0;
        let result = decode_prompt_batches(&mut [0; 100], 32, &cancel, |_, _| {
            calls += 1;
            cancel.store(true, Ordering::Release);
            0
        });
        assert!(matches!(
            result,
            Err(VnCoreError::Translation(TranslationError::Cancelled))
        ));
        assert_eq!(calls, 1);

        cancel.store(false, Ordering::Release);
        calls = 0;
        let result = decode_prompt_batches(&mut [0; 100], 32, &cancel, |_, _| {
            calls += 1;
            if calls == 2 { -1 } else { 0 }
        });
        assert!(result.is_err());
        assert_eq!(calls, 2);
    }

    #[test]
    fn prompt_prefill_rejects_zero_batch_size_without_decoding() {
        let cancel = AtomicBool::new(false);
        let mut calls = 0;
        let result = decode_prompt_batches(&mut [0; 1], 0, &cancel, |_, _| {
            calls += 1;
            0
        });
        assert!(result.is_err());
        assert_eq!(calls, 0);
    }

    #[test]
    fn missing_llama_dll_returns_runtime_missing() {
        let missing = std::env::temp_dir().join("__vnotch_nonexistent_llama_dir__");
        let err = LlamaApi::load_from_dir(&missing, false);
        assert!(matches!(
            err,
            Err(VnCoreError::Translation(TranslationError::RuntimeMissing(
                _
            )))
        ));
        let disallowed = LlamaApi::load_from_dir(Path::new(r"C:\nonexistent\llama_dir"), false);
        assert!(matches!(disallowed, Err(VnCoreError::Unauthorized(_))));
    }

    #[test]
    fn split_multibyte_utf8_pieces_decode_without_replacement_char() {
        // UTF-8 bytes of "Việt" split right across the 3-byte 'ệ' (`E1 BB 87`).
        let bytes = "Việt".as_bytes();
        let mut decoder = Utf8StreamDecoder::default();
        let mut out = String::new();
        let mut boundary = JsonBoundaryState::default();
        assert!(!decoder.push_bytes(&bytes[..3], &mut out, &mut boundary));
        assert_eq!(out, "Vi");
        assert!(!decoder.push_bytes(&bytes[3..4], &mut out, &mut boundary));
        assert_eq!(out, "Vi");
        assert!(!decoder.push_bytes(&bytes[4..], &mut out, &mut boundary));
        assert!(!decoder.flush(&mut out, &mut boundary));
        assert_eq!(out, "Việt");
        assert!(!out.contains('\u{FFFD}'));
    }

    #[test]
    fn grammar_builder_renders_expected_gbnf_rules() {
        let g = LlamaGrammarKind::JsonStatement {
            subject: "You".to_owned(),
        }
        .to_gbnf()
        .unwrap_or_default();
        assert!(g.contains("\\\"You \""));
        assert!(LlamaGrammarKind::OutputJson.to_gbnf().is_some());
        assert!(LlamaGrammarKind::SummaryJson.to_gbnf().is_some());
    }

    #[test]
    fn runtime_candidates_include_vulkan_avx2_and_noavx() {
        let (vk, cpu) = collect_runtime_candidates(Path::new(r"C:\app"), true);
        assert!(vk.iter().any(|p| p.ends_with("vulkan")));
        assert!(cpu.iter().any(|p| p.ends_with("avx2")));
        assert!(cpu.iter().any(|p| p.ends_with("noavx")));
    }

    #[test]
    fn runtime_candidates_prioritize_bundled_vulkan_and_keep_exe_cpu_dirs() {
        let writable = Path::new(r"C:\Users\u\AppData\Local\V-Notch\NativePreview\runtime\vulkan");
        let exe_dir = PathBuf::from(r"C:\Program Files\V-Notch");
        let (vk, cpu) =
            collect_runtime_candidates_with_bundled(writable, std::slice::from_ref(&exe_dir), true);
        assert_eq!(vk[0], exe_dir.join("vulkan"));
        assert_eq!(
            vk[1],
            exe_dir
                .join("runtimes")
                .join("win-x64")
                .join("native")
                .join("vulkan")
        );
        assert!(vk.iter().any(|p| p == writable));
        assert!(cpu.iter().any(|p| p == &exe_dir.join("avx2")));
        assert!(cpu.iter().any(|p| p == &exe_dir.join("noavx")));
        assert!(cpu.iter().any(|p| p == &exe_dir));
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

    #[test]
    fn specialist_stop_sequence_halts_decode_and_mode_finalization_matches() {
        let mut out = DecodeOutputState::new();
        assert!(!out.push_piece_bytes(DecodeMode::Specialist, b"Xin chao"));
        assert!(out.push_piece_bytes(DecodeMode::Specialist, b"<end_of_turn>extra"));
        let trimmed = out.raw[..compute_trim_stop_sequence_end(&out.raw)].trim();
        assert_eq!(trimmed, "Xin chao");

        assert_eq!(
            finalize_mode_output(
                DecodeMode::Specialist,
                64,
                &DecodedFinishInfo {
                    trimmed: "",
                    completed: false,
                    generated_tokens: 1,
                },
                |_| Ok(()),
            ),
            Err(VnCoreError::Failure("translation.failed".to_owned()))
        );
        assert_eq!(
            finalize_mode_output(
                DecodeMode::SummaryJson,
                64,
                &DecodedFinishInfo {
                    trimmed: "{\"summary\":\"partial",
                    completed: false,
                    generated_tokens: 4,
                },
                |_| Ok(()),
            ),
            Err(VnCoreError::Failure("translation.summaryFailed".to_owned()))
        );
    }
}
