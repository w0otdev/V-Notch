//! Dynamic `LoadLibraryExW` + `GetProcAddress` loader and RAII wrappers for `onnxruntime.dll` (`OrtApi` v24).

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::transmute;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

fn ort_fail(msg: &str) -> VnCoreError {
    VnCoreError::Failure(msg.to_owned())
}

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
#[cfg(windows)]
use vnotch_core::seam::{AuthenticodeVerifier, FileReparseInspector};
#[cfg(windows)]
use vnotch_core::translation::policy::{ORT_DIRECTML_ASSETS, find_asset_sha256};

#[cfg(windows)]
use crate::ml::{
    open_locked_non_reparse_dll, validate_allowed_runtime_dir, verify_locked_dll_sha256,
};
#[cfg(windows)]
use crate::sys::fs::Win32ReparseInspector;
#[cfg(windows)]
use crate::sys::m03::Win32AuthenticodeVerifier;

#[cfg(windows)]
use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
#[cfg(windows)]
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW, GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

pub(crate) const ORT_API_VERSION: u32 = 24;
pub(crate) const ORT_LOGGING_LEVEL_WARNING: c_int = 2;
pub(crate) const ORT_SEQUENTIAL: c_int = 0;
pub(crate) const ORT_ENABLE_ALL: c_int = 99;
pub(crate) const ORT_ARENA_ALLOCATOR: c_int = 1;
pub(crate) const ORT_MEM_TYPE_DEFAULT: c_int = 0;
pub(crate) const ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT: c_int = 1;

// Exact slot indices verified against Microsoft.ML.OnnxRuntime.DirectML 1.24.4 `onnxruntime_c_api.h`.
const SLOT_CREATE_ENV: usize = 3;
const SLOT_CREATE_SESSION: usize = 7;
const SLOT_RUN: usize = 9;
const SLOT_CREATE_SESSION_OPTIONS: usize = 10;
const SLOT_SET_EXECUTION_MODE: usize = 13;
const SLOT_DISABLE_MEM_PATTERN: usize = 17;
const SLOT_DISABLE_CPU_MEM_ARENA: usize = 19;
const SLOT_SET_GRAPH_OPT_LEVEL: usize = 23;
const SLOT_SET_INTRA_OP_THREADS: usize = 24;
const SLOT_SET_INTER_OP_THREADS: usize = 25;
const SLOT_SESSION_INPUT_COUNT: usize = 30;
const SLOT_SESSION_OUTPUT_COUNT: usize = 31;
const SLOT_SESSION_INPUT_TYPE_INFO: usize = 33;
const SLOT_SESSION_OUTPUT_TYPE_INFO: usize = 34;
const SLOT_SESSION_INPUT_NAME: usize = 36;
const SLOT_SESSION_OUTPUT_NAME: usize = 37;
const SLOT_CREATE_RUN_OPTIONS: usize = 39;
const SLOT_RUN_OPTIONS_SET_TERMINATE: usize = 46;
const SLOT_RUN_OPTIONS_UNSET_TERMINATE: usize = 47;
const SLOT_CREATE_TENSOR_WITH_DATA: usize = 49;
const SLOT_CAST_TYPE_INFO_TO_TENSOR_INFO: usize = 55;
const SLOT_GET_TENSOR_ELEMENT_TYPE: usize = 60;
const SLOT_GET_DIMENSIONS_COUNT: usize = 61;
const SLOT_GET_DIMENSIONS: usize = 62;
const SLOT_CREATE_CPU_MEMORY_INFO: usize = 69;
const SLOT_ALLOCATOR_FREE: usize = 76;
const SLOT_GET_ALLOCATOR_DEFAULT: usize = 78;
const SLOT_RELEASE_ENV: usize = 92;
const SLOT_RELEASE_STATUS: usize = 93;
const SLOT_RELEASE_MEMORY_INFO: usize = 94;
const SLOT_RELEASE_SESSION: usize = 95;
const SLOT_RELEASE_VALUE: usize = 96;
const SLOT_RELEASE_RUN_OPTIONS: usize = 97;
const SLOT_RELEASE_TYPE_INFO: usize = 98;
const SLOT_RELEASE_SESSION_OPTIONS: usize = 100;
const ORT_API_MIN_SLOTS: usize = 101;

#[repr(C)]
pub(crate) struct OrtEnv {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtSession {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtSessionOptions {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtMemoryInfo {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtRunOptions {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtValue {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtStatus {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtTypeInfo {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtTensorTypeAndShapeInfo {
    _opaque: [u8; 0],
}
#[repr(C)]
pub(crate) struct OrtAllocator {
    _opaque: [u8; 0],
}

#[repr(C)]
struct OrtApiRaw {
    slots: [*const c_void; ORT_API_MIN_SLOTS],
}

#[repr(C)]
struct OrtApiBaseRaw {
    get_api: Option<unsafe extern "system" fn(u32) -> *const OrtApiRaw>,
    _get_version_string: *const c_void,
}

pub(crate) type AppendDmlFn =
    unsafe extern "system" fn(*mut OrtSessionOptions, c_int) -> *mut OrtStatus;

#[derive(Clone, Copy)]
pub(crate) struct OrtVtable {
    api: NonNull<OrtApiRaw>,
    append_dml: Option<AppendDmlFn>,
}

// SAFETY: `OrtApi` is an immutable global vtable inside `onnxruntime.dll`, whose lifetime is
// kept alive by `OrtRuntimeInner` (`leases > 0` or `dml_pinned`) for as long as `OrtVtable` exists.
unsafe impl Send for OrtVtable {}
// SAFETY: All fields are immutable pointers valid across threads while `onnxruntime.dll` is pinned/leased.
unsafe impl Sync for OrtVtable {}

impl OrtVtable {
    #[inline]
    unsafe fn slot(&self, idx: usize) -> Result<*const c_void, VnCoreError> {
        // SAFETY: `self.api` points to a valid `OrtApiRaw` table obtained from `OrtApiBase::GetApi(24)`.
        let ptr = unsafe { self.api.as_ref().slots[idx] };
        if ptr.is_null() {
            return Err(ort_fail("onnxruntime vtable slot is null"));
        }
        Ok(ptr)
    }

    #[inline]
    unsafe fn release_status(&self, status: *mut OrtStatus) {
        if status.is_null() {
            return;
        }
        // SAFETY: `SLOT_RELEASE_STATUS` matches `void (ORT_API_CALL*)(OrtStatus*)` in OrtApi v24.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_STATUS) } {
            // SAFETY: Validated non-null `OrtApi` function pointer for `ReleaseStatus`.
            let f: unsafe extern "system" fn(*mut OrtStatus) = unsafe { transmute(raw) };
            // SAFETY: `status` is non-null and owned by the caller from a prior ORT call.
            unsafe { f(status) };
        }
    }

    pub(crate) unsafe fn check(&self, status: *mut OrtStatus) -> Result<(), VnCoreError> {
        if status.is_null() {
            return Ok(());
        }
        // SAFETY: Caller transferred ownership of non-null `OrtStatus` from an OrtApi call.
        unsafe { self.release_status(status) };
        Err(ort_fail("onnxruntime operation failed"))
    }

    pub(crate) fn supports_dml(&self) -> bool {
        self.append_dml.is_some()
    }

    pub(crate) unsafe fn append_dml_ep(
        &self,
        opts: *mut OrtSessionOptions,
        device_id: c_int,
    ) -> Result<(), VnCoreError> {
        let Some(f) = self.append_dml else {
            return Err(ort_fail("DirectML provider export unavailable"));
        };
        // SAFETY: `f` is `OrtSessionOptionsAppendExecutionProvider_DML`; `opts` is valid `OrtSessionOptions`.
        let status = unsafe { f(opts, device_id) };
        // SAFETY: `status` is returned directly from ORT DML EP registration.
        unsafe { self.check(status) }
    }

    pub(crate) unsafe fn create_env(&self) -> Result<NonNull<OrtEnv>, VnCoreError> {
        // SAFETY: `SLOT_CREATE_ENV` matches `OrtStatus* (*)(OrtLoggingLevel, const char*, OrtEnv**)`.
        let f: unsafe extern "system" fn(c_int, *const c_char, *mut *mut OrtEnv) -> *mut OrtStatus =
            unsafe { transmute(self.slot(SLOT_CREATE_ENV)?) };
        let mut out: *mut OrtEnv = ptr::null_mut();
        // SAFETY: Static NUL-terminated ASCII tag and non-null output pointer.
        unsafe {
            self.check(f(
                ORT_LOGGING_LEVEL_WARNING,
                c"VNotchSmartCrop".as_ptr(),
                &raw mut out,
            ))?;
        }
        NonNull::new(out).ok_or_else(|| ort_fail("OrtCreateEnv returned null"))
    }

    pub(crate) unsafe fn release_env(&self, env: NonNull<OrtEnv>) {
        // SAFETY: `SLOT_RELEASE_ENV` matches `void (*)(OrtEnv*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_ENV) } {
            // SAFETY: Function signature verified against OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtEnv) = unsafe { transmute(raw) };
            // SAFETY: `env` is uniquely owned by `OrtEnvPtr` during Drop.
            unsafe { f(env.as_ptr()) };
        }
    }

    pub(crate) unsafe fn create_session_options(
        &self,
    ) -> Result<NonNull<OrtSessionOptions>, VnCoreError> {
        // SAFETY: `SLOT_CREATE_SESSION_OPTIONS` matches `OrtStatus* (*)(OrtSessionOptions**)`.
        let f: unsafe extern "system" fn(*mut *mut OrtSessionOptions) -> *mut OrtStatus =
            unsafe { transmute(self.slot(SLOT_CREATE_SESSION_OPTIONS)?) };
        let mut out: *mut OrtSessionOptions = ptr::null_mut();
        // SAFETY: `out` is stack-allocated and valid for writing.
        unsafe { self.check(f(&raw mut out))? };
        NonNull::new(out).ok_or_else(|| ort_fail("CreateSessionOptions returned null"))
    }

    pub(crate) unsafe fn release_session_options(&self, opts: NonNull<OrtSessionOptions>) {
        // SAFETY: `SLOT_RELEASE_SESSION_OPTIONS` matches `void (*)(OrtSessionOptions*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_SESSION_OPTIONS) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtSessionOptions) = unsafe { transmute(raw) };
            // SAFETY: Owned exclusively by `OrtSessionOptsPtr` during Drop.
            unsafe { f(opts.as_ptr()) };
        }
    }

    pub(crate) unsafe fn configure_session_options(
        &self,
        opts: *mut OrtSessionOptions,
    ) -> Result<(), VnCoreError> {
        // SAFETY: Slot signatures match `OrtApi` v24 options setters.
        unsafe {
            let set_opt: unsafe extern "system" fn(
                *mut OrtSessionOptions,
                c_int,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_SET_GRAPH_OPT_LEVEL)?);
            let set_mode: unsafe extern "system" fn(
                *mut OrtSessionOptions,
                c_int,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_SET_EXECUTION_MODE)?);
            let dis_pat: unsafe extern "system" fn(*mut OrtSessionOptions) -> *mut OrtStatus =
                transmute(self.slot(SLOT_DISABLE_MEM_PATTERN)?);
            let dis_arena: unsafe extern "system" fn(*mut OrtSessionOptions) -> *mut OrtStatus =
                transmute(self.slot(SLOT_DISABLE_CPU_MEM_ARENA)?);
            let set_intra: unsafe extern "system" fn(
                *mut OrtSessionOptions,
                c_int,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_SET_INTRA_OP_THREADS)?);
            let set_inter: unsafe extern "system" fn(
                *mut OrtSessionOptions,
                c_int,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_SET_INTER_OP_THREADS)?);
            self.check(set_opt(opts, ORT_ENABLE_ALL))?;
            self.check(set_mode(opts, ORT_SEQUENTIAL))?;
            self.check(dis_pat(opts))?;
            self.check(dis_arena(opts))?;
            self.check(set_intra(opts, 1))?;
            self.check(set_inter(opts, 1))
        }
    }

    pub(crate) unsafe fn create_session(
        &self,
        env: *const OrtEnv,
        model_wide: *const u16,
        opts: *const OrtSessionOptions,
    ) -> Result<NonNull<OrtSession>, VnCoreError> {
        // SAFETY: `SLOT_CREATE_SESSION` matches `OrtStatus* (*)(const OrtEnv*, const ORTCHAR_T*, const OrtSessionOptions*, OrtSession**)`.
        let f: unsafe extern "system" fn(
            *const OrtEnv,
            *const u16,
            *const OrtSessionOptions,
            *mut *mut OrtSession,
        ) -> *mut OrtStatus = unsafe { transmute(self.slot(SLOT_CREATE_SESSION)?) };
        let mut out: *mut OrtSession = ptr::null_mut();
        // SAFETY: Caller supplies valid `env`, NUL-terminated UTF-16 `model_wide`, and `opts`.
        unsafe { self.check(f(env, model_wide, opts, &raw mut out))? };
        NonNull::new(out).ok_or_else(|| ort_fail("CreateSession returned null"))
    }

    pub(crate) unsafe fn release_session(&self, session: NonNull<OrtSession>) {
        // SAFETY: `SLOT_RELEASE_SESSION` matches `void (*)(OrtSession*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_SESSION) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtSession) = unsafe { transmute(raw) };
            // SAFETY: Owned exclusively by `OrtSessionPtr` during Drop.
            unsafe { f(session.as_ptr()) };
        }
    }

    pub(crate) unsafe fn create_cpu_memory_info(
        &self,
    ) -> Result<NonNull<OrtMemoryInfo>, VnCoreError> {
        // SAFETY: `SLOT_CREATE_CPU_MEMORY_INFO` matches `OrtStatus* (*)(OrtAllocatorType, OrtMemType, OrtMemoryInfo**)`.
        let f: unsafe extern "system" fn(c_int, c_int, *mut *mut OrtMemoryInfo) -> *mut OrtStatus =
            unsafe { transmute(self.slot(SLOT_CREATE_CPU_MEMORY_INFO)?) };
        let mut out: *mut OrtMemoryInfo = ptr::null_mut();
        // SAFETY: Stack pointer `out` is valid for writing.
        unsafe { self.check(f(ORT_ARENA_ALLOCATOR, ORT_MEM_TYPE_DEFAULT, &raw mut out))? };
        NonNull::new(out).ok_or_else(|| ort_fail("CreateCpuMemoryInfo returned null"))
    }

    pub(crate) unsafe fn release_memory_info(&self, info: NonNull<OrtMemoryInfo>) {
        // SAFETY: `SLOT_RELEASE_MEMORY_INFO` matches `void (*)(OrtMemoryInfo*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_MEMORY_INFO) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtMemoryInfo) = unsafe { transmute(raw) };
            // SAFETY: Owned exclusively by `OrtMemPtr` during Drop.
            unsafe { f(info.as_ptr()) };
        }
    }

    pub(crate) unsafe fn create_run_options(&self) -> Result<NonNull<OrtRunOptions>, VnCoreError> {
        // SAFETY: `SLOT_CREATE_RUN_OPTIONS` matches `OrtStatus* (*)(OrtRunOptions**)`.
        let f: unsafe extern "system" fn(*mut *mut OrtRunOptions) -> *mut OrtStatus =
            unsafe { transmute(self.slot(SLOT_CREATE_RUN_OPTIONS)?) };
        let mut out: *mut OrtRunOptions = ptr::null_mut();
        // SAFETY: Stack pointer `out` is valid for writing.
        unsafe { self.check(f(&raw mut out))? };
        NonNull::new(out).ok_or_else(|| ort_fail("CreateRunOptions returned null"))
    }

    pub(crate) unsafe fn release_run_options(&self, opts: NonNull<OrtRunOptions>) {
        // SAFETY: `SLOT_RELEASE_RUN_OPTIONS` matches `void (*)(OrtRunOptions*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_RUN_OPTIONS) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtRunOptions) = unsafe { transmute(raw) };
            // SAFETY: Owned exclusively by `OrtRunOptPtr` during Drop.
            unsafe { f(opts.as_ptr()) };
        }
    }

    pub(crate) unsafe fn run_options_set_terminate(&self, opts: *mut OrtRunOptions) {
        // SAFETY: `SLOT_RUN_OPTIONS_SET_TERMINATE` matches `OrtStatus* (*)(OrtRunOptions*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RUN_OPTIONS_SET_TERMINATE) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtRunOptions) -> *mut OrtStatus =
                unsafe { transmute(raw) };
            // SAFETY: Caller holds valid `OrtRunOptions` under `cancel_gate`.
            let status = unsafe { f(opts) };
            // SAFETY: Release status if ORT returned one.
            unsafe { self.release_status(status) };
        }
    }

    pub(crate) unsafe fn run_options_unset_terminate(&self, opts: *mut OrtRunOptions) {
        // SAFETY: `SLOT_RUN_OPTIONS_UNSET_TERMINATE` matches `OrtStatus* (*)(OrtRunOptions*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RUN_OPTIONS_UNSET_TERMINATE) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtRunOptions) -> *mut OrtStatus =
                unsafe { transmute(raw) };
            // SAFETY: Caller holds valid `OrtRunOptions` under `cancel_gate`.
            let status = unsafe { f(opts) };
            // SAFETY: Release status if ORT returned one.
            unsafe { self.release_status(status) };
        }
    }

    pub(crate) unsafe fn create_f32_tensor(
        &self,
        mem_info: *const OrtMemoryInfo,
        data: *mut f32,
        shape: &[i64],
    ) -> Result<NonNull<OrtValue>, VnCoreError> {
        let len_bytes = usize::try_from(
            shape
                .iter()
                .try_fold(1i64, |acc, &d| acc.checked_mul(d))
                .ok_or(VnCoreError::InvalidArg("tensor shape overflow"))?,
        )
        .map_err(|_| VnCoreError::InvalidArg("negative tensor dim"))?
        .checked_mul(size_of::<f32>())
        .ok_or(VnCoreError::InvalidArg("tensor byte size overflow"))?;
        // SAFETY: `SLOT_CREATE_TENSOR_WITH_DATA` matches `OrtApi` v24 tensor wrapper signature.
        let f: unsafe extern "system" fn(
            *const OrtMemoryInfo,
            *mut c_void,
            usize,
            *const i64,
            usize,
            c_int,
            *mut *mut OrtValue,
        ) -> *mut OrtStatus = unsafe { transmute(self.slot(SLOT_CREATE_TENSOR_WITH_DATA)?) };
        let mut out: *mut OrtValue = ptr::null_mut();
        // SAFETY: Caller guarantees `data` stays pinned and outlives the returned `OrtValuePtr`.
        unsafe {
            self.check(f(
                mem_info,
                data.cast::<c_void>(),
                len_bytes,
                shape.as_ptr(),
                shape.len(),
                ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT,
                &raw mut out,
            ))?;
        }
        NonNull::new(out).ok_or_else(|| ort_fail("CreateTensorWithDataAsOrtValue returned null"))
    }

    pub(crate) unsafe fn release_value(&self, val: NonNull<OrtValue>) {
        // SAFETY: `SLOT_RELEASE_VALUE` matches `void (*)(OrtValue*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_VALUE) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtValue) = unsafe { transmute(raw) };
            // SAFETY: Owned exclusively by `OrtValuePtr` during Drop.
            unsafe { f(val.as_ptr()) };
        }
    }

    pub(crate) unsafe fn release_type_info(&self, info: NonNull<OrtTypeInfo>) {
        // SAFETY: `SLOT_RELEASE_TYPE_INFO` matches `void (*)(OrtTypeInfo*)`.
        if let Ok(raw) = unsafe { self.slot(SLOT_RELEASE_TYPE_INFO) } {
            // SAFETY: Signature matches OrtApi v24.
            let f: unsafe extern "system" fn(*mut OrtTypeInfo) = unsafe { transmute(raw) };
            // SAFETY: Owned exclusively by `OrtTypeInfoPtr` during Drop.
            unsafe { f(info.as_ptr()) };
        }
    }

    pub(crate) unsafe fn query_io_metadata(
        &self,
        session: *const OrtSession,
        expected_in_shape: &[i64],
        expected_out_shape: &[i64],
    ) -> Result<(CString, CString), VnCoreError> {
        // SAFETY: `session` is an initialized `OrtSession`; verify counts, shapes, and query names.
        unsafe {
            self.verify_io_count(session, true, 1)?;
            self.verify_io_count(session, false, 1)?;
            self.verify_tensor_shape(session, true, expected_in_shape)?;
            self.verify_tensor_shape(session, false, expected_out_shape)?;
            let in_name = self.copy_io_name(session, true)?;
            let out_name = self.copy_io_name(session, false)?;
            Ok((in_name, out_name))
        }
    }

    unsafe fn verify_io_count(
        &self,
        session: *const OrtSession,
        is_input: bool,
        expected: usize,
    ) -> Result<(), VnCoreError> {
        let slot = if is_input {
            SLOT_SESSION_INPUT_COUNT
        } else {
            SLOT_SESSION_OUTPUT_COUNT
        };
        // SAFETY: `SLOT_SESSION_{INPUT,OUTPUT}_COUNT` match `OrtStatus* (*)(const OrtSession*, size_t*)`.
        let f: unsafe extern "system" fn(*const OrtSession, *mut usize) -> *mut OrtStatus =
            unsafe { transmute(self.slot(slot)?) };
        let mut count = 0usize;
        // SAFETY: `session` is valid and `count` is a stack pointer.
        unsafe { self.check(f(session, &raw mut count))? };
        if count != expected {
            return Err(ort_fail("unexpected ONNX model I/O count"));
        }
        Ok(())
    }

    unsafe fn verify_tensor_shape(
        &self,
        session: *const OrtSession,
        is_input: bool,
        expected: &[i64],
    ) -> Result<(), VnCoreError> {
        let slot = if is_input {
            SLOT_SESSION_INPUT_TYPE_INFO
        } else {
            SLOT_SESSION_OUTPUT_TYPE_INFO
        };
        // SAFETY: `SLOT_SESSION_{INPUT,OUTPUT}_TYPE_INFO` match `OrtStatus* (*)(const OrtSession*, size_t, OrtTypeInfo**)`.
        let get_info: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut *mut OrtTypeInfo,
        ) -> *mut OrtStatus = unsafe { transmute(self.slot(slot)?) };
        let mut raw_info: *mut OrtTypeInfo = ptr::null_mut();
        // SAFETY: `session` is valid and `raw_info` receives an owned `OrtTypeInfo`.
        unsafe { self.check(get_info(session, 0, &raw mut raw_info))? };
        let info_guard = OrtTypeInfoPtr::new(
            *self,
            NonNull::new(raw_info).ok_or_else(|| ort_fail("null OrtTypeInfo"))?,
        );
        // SAFETY: Casts owned `OrtTypeInfo` to borrowed `OrtTensorTypeAndShapeInfo` and checks dims.
        unsafe { self.check_tensor_info(info_guard.as_ptr(), expected) }
    }

    unsafe fn check_tensor_info(
        &self,
        type_info: *const OrtTypeInfo,
        expected: &[i64],
    ) -> Result<(), VnCoreError> {
        // SAFETY: Function pointers verified against `OrtApi` v24 tensor introspection slots.
        unsafe {
            let cast_fn: unsafe extern "system" fn(
                *const OrtTypeInfo,
                *mut *const OrtTensorTypeAndShapeInfo,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_CAST_TYPE_INFO_TO_TENSOR_INFO)?);
            let mut tensor_info: *const OrtTensorTypeAndShapeInfo = ptr::null();
            self.check(cast_fn(type_info, &raw mut tensor_info))?;
            if tensor_info.is_null() {
                return Err(ort_fail("model I/O is not a tensor"));
            }
            self.check_tensor_elem_and_dims(tensor_info, expected)
        }
    }

    unsafe fn check_tensor_elem_and_dims(
        &self,
        tensor_info: *const OrtTensorTypeAndShapeInfo,
        expected: &[i64],
    ) -> Result<(), VnCoreError> {
        // SAFETY: `tensor_info` is a valid borrowed `OrtTensorTypeAndShapeInfo`.
        unsafe {
            let elem_fn: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut c_int,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_GET_TENSOR_ELEMENT_TYPE)?);
            let count_fn: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut usize,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_GET_DIMENSIONS_COUNT)?);
            let dims_fn: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut i64,
                usize,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_GET_DIMENSIONS)?);
            let mut elem_type = 0 as c_int;
            self.check(elem_fn(tensor_info, &raw mut elem_type))?;
            if elem_type != ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT {
                return Err(ort_fail("model tensor element type is not float32"));
            }
            let mut rank = 0usize;
            self.check(count_fn(tensor_info, &raw mut rank))?;
            if rank != expected.len() {
                return Err(ort_fail("unexpected model tensor rank"));
            }
            let mut actual = [0i64; 8];
            self.check(dims_fn(tensor_info, actual.as_mut_ptr(), rank))?;
            if actual[..rank] != *expected {
                return Err(ort_fail("unexpected model tensor dimensions"));
            }
            Ok(())
        }
    }

    unsafe fn copy_io_name(
        &self,
        session: *const OrtSession,
        is_input: bool,
    ) -> Result<CString, VnCoreError> {
        let slot = if is_input {
            SLOT_SESSION_INPUT_NAME
        } else {
            SLOT_SESSION_OUTPUT_NAME
        };
        // SAFETY: Queries default ORT allocator, retrieves name pointer, copies bytes, frees via `AllocatorFree`.
        unsafe {
            let get_alloc: unsafe extern "system" fn(*mut *mut OrtAllocator) -> *mut OrtStatus =
                transmute(self.slot(SLOT_GET_ALLOCATOR_DEFAULT)?);
            let free_fn: unsafe extern "system" fn(
                *mut OrtAllocator,
                *mut c_void,
            ) -> *mut OrtStatus = transmute(self.slot(SLOT_ALLOCATOR_FREE)?);
            let name_fn: unsafe extern "system" fn(
                *const OrtSession,
                usize,
                *mut OrtAllocator,
                *mut *mut c_char,
            ) -> *mut OrtStatus = transmute(self.slot(slot)?);
            let mut allocator: *mut OrtAllocator = ptr::null_mut();
            self.check(get_alloc(&raw mut allocator))?;
            let mut raw_name: *mut c_char = ptr::null_mut();
            self.check(name_fn(session, 0, allocator, &raw mut raw_name))?;
            if raw_name.is_null() {
                return Err(ort_fail("null ONNX tensor name"));
            }
            let copied = CStr::from_ptr(raw_name).to_owned();
            self.release_status(free_fn(allocator, raw_name.cast::<c_void>()));
            Ok(copied)
        }
    }

    pub(crate) unsafe fn run_session(
        &self,
        ctx: (*mut OrtSession, *const OrtRunOptions),
        io_names: [*const c_char; 2],
        io_vals: (*const OrtValue, *mut OrtValue),
    ) -> Result<(), VnCoreError> {
        let (session, run_opts) = ctx;
        let (input_val, output_val) = io_vals;
        // SAFETY: `SLOT_RUN` matches `OrtApi` v24 `Run` signature.
        let run_fn: unsafe extern "system" fn(
            *mut OrtSession,
            *const OrtRunOptions,
            *const *const c_char,
            *const *const OrtValue,
            usize,
            *const *const c_char,
            usize,
            *mut *mut OrtValue,
        ) -> *mut OrtStatus = unsafe { transmute(self.slot(SLOT_RUN)?) };
        let src_names = [io_names[0]];
        let dst_names = [io_names[1]];
        let inputs = [input_val];
        let mut outputs = [output_val];
        // SAFETY: Caller holds valid session, non-null preallocated input/output `OrtValue`s, and run_opts.
        unsafe {
            self.check(run_fn(
                session,
                run_opts,
                src_names.as_ptr(),
                inputs.as_ptr(),
                1,
                dst_names.as_ptr(),
                1,
                outputs.as_mut_ptr(),
            ))
        }
    }
}

pub(crate) struct OrtRuntimeState {
    module_handle: usize,
    vtable: OrtVtable,
    leases: usize,
    dml_pinned: bool,
}

static ORT_RUNTIME: Mutex<Option<OrtRuntimeState>> = Mutex::new(None);
static SELF_MODULE_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Reference-counted lease keeping `onnxruntime.dll` loaded while sessions exist.
pub(crate) struct OrtRuntimeArc {
    vtable: OrtVtable,
}

impl OrtRuntimeArc {
    pub(crate) fn acquire(dir_hint: Option<&Path>) -> Result<Self, VnCoreError> {
        let mut guard = ORT_RUNTIME.lock();
        if let Some(state) = guard.as_mut() {
            state.leases = state.leases.saturating_add(1);
            return Ok(Self {
                vtable: state.vtable,
            });
        }
        let (module_handle, vtable) = load_onnxruntime_from_dirs(dir_hint)?;
        *guard = Some(OrtRuntimeState {
            module_handle,
            vtable,
            leases: 1,
            dml_pinned: false,
        });
        Ok(Self { vtable })
    }

    pub(crate) const fn api(&self) -> &OrtVtable {
        &self.vtable
    }

    pub(crate) fn mark_dml_invoked() {
        let mut guard = ORT_RUNTIME.lock();
        if let Some(state) = guard.as_mut() {
            state.dml_pinned = true;
        }
    }
}

impl Clone for OrtRuntimeArc {
    fn clone(&self) -> Self {
        let mut guard = ORT_RUNTIME.lock();
        if let Some(state) = guard.as_mut() {
            state.leases = state.leases.saturating_add(1);
        }
        Self {
            vtable: self.vtable,
        }
    }
}

impl Drop for OrtRuntimeArc {
    fn drop(&mut self) {
        let handle_to_free = {
            let mut guard = ORT_RUNTIME.lock();
            if let Some(state) = guard.as_mut() {
                state.leases = state.leases.saturating_sub(1);
                if state.leases == 0 && !state.dml_pinned {
                    let h = state.module_handle;
                    *guard = None;
                    Some(h)
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(h) = handle_to_free {
            free_library_handle(h);
        }
    }
}

#[cfg(windows)]
fn self_module_dir() -> Option<&'static Path> {
    SELF_MODULE_DIR
        .get_or_init(|| {
            let mut hmod: HMODULE = ptr::null_mut();
            let addr = (self_module_dir as *const ()).cast::<u16>();
            // SAFETY: Passing address inside this DLL with `UNCHANGED_REFCOUNT` resolves current module handle without incrementing refcount.
            let ok = unsafe {
                GetModuleHandleExW(
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                        | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                    addr,
                    &raw mut hmod,
                )
            };
            if ok == 0 || hmod.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            // SAFETY: `hmod` is valid and `buf` is uniquely owned with capacity `1024`.
            let len = unsafe { GetModuleFileNameW(hmod, buf.as_mut_ptr(), 1024) };
            if len == 0 || len as usize >= buf.len() {
                return None;
            }
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
            path.parent().map(Path::to_path_buf)
        })
        .as_deref()
}

#[cfg(not(windows))]
fn self_module_dir() -> Option<&'static Path> {
    None
}

#[cfg(windows)]
fn load_onnxruntime_from_dirs(dir_hint: Option<&Path>) -> Result<(usize, OrtVtable), VnCoreError> {
    let mut candidates = Vec::with_capacity(4);
    if let Some(dir) = dir_hint {
        validate_allowed_runtime_dir(dir, false)
            .map_err(|_| ort_fail("onnxruntime directory hint disallowed"))?;
        push_candidate_paths(dir, &mut candidates);
    }
    if let Some(self_dir) = self_module_dir()
        && dir_hint != Some(self_dir)
        && validate_allowed_runtime_dir(self_dir, false).is_ok()
    {
        push_candidate_paths(self_dir, &mut candidates);
    }
    for dll_path in candidates {
        if !dll_path.is_file() {
            continue;
        }
        if let Some(loaded) = try_load_ort_dll(&dll_path) {
            return Ok(loaded);
        }
    }
    Err(ort_fail("onnxruntime.dll could not be loaded"))
}

#[cfg(not(windows))]
fn load_onnxruntime_from_dirs(_dir_hint: Option<&Path>) -> Result<(usize, OrtVtable), VnCoreError> {
    Err(ort_fail(
        "onnxruntime.dll loading is only supported on Windows",
    ))
}

#[cfg(windows)]
fn push_candidate_paths(base_dir: &Path, out: &mut Vec<PathBuf>) {
    if !base_dir.is_absolute() {
        return;
    }
    out.push(base_dir.join("onnxruntime.dll"));
    out.push(
        base_dir
            .join("runtimes")
            .join("win-x64")
            .join("native")
            .join("onnxruntime.dll"),
    );
}

#[cfg(windows)]
fn verify_ort_or_microsoft_signature(
    file: &mut std::fs::File,
    path: &Path,
    asset_name: &str,
) -> bool {
    if let Some(expected_sha) = find_asset_sha256(&ORT_DIRECTML_ASSETS, asset_name)
        && verify_locked_dll_sha256(file, expected_sha).is_ok()
    {
        return true;
    }
    let Some(path_str) = path.to_str() else {
        return false;
    };
    let Ok(sig) = Win32AuthenticodeVerifier.inspect_signature(path_str) else {
        return false;
    };
    sig.is_valid_signature
        && sig.is_chain_valid
        && sig.publisher.to_ascii_lowercase().contains("microsoft")
}

#[cfg(windows)]
enum SiblingDml {
    Missing,
    Locked { _file: std::fs::File },
}

#[cfg(windows)]
fn lock_sibling_directml(dll_path: &Path) -> Option<SiblingDml> {
    let Some(parent) = dll_path.parent() else {
        return Some(SiblingDml::Missing);
    };
    let dml_path = parent.join("DirectML.dll");
    match Win32ReparseInspector.inspect_entry(&dml_path) {
        Ok(Some(_)) => {
            let mut f = open_locked_non_reparse_dll(&dml_path).ok()?;
            verify_ort_or_microsoft_signature(&mut f, &dml_path, "DirectML.dll")
                .then_some(SiblingDml::Locked { _file: f })
        }
        Ok(None) => Some(SiblingDml::Missing),
        Err(_) => None,
    }
}

#[cfg(windows)]
pub(crate) fn check_staged_onnx(path: &Path) -> Result<(), VnCoreError> {
    let (handle, _) = try_load_ort_dll(path)
        .ok_or_else(|| ort_fail("staged ONNX Runtime could not be loaded"))?;
    free_library_handle(handle);
    Ok(())
}

#[cfg(windows)]
fn try_load_ort_dll(dll_path: &Path) -> Option<(usize, OrtVtable)> {
    let mut ort_lock = open_locked_non_reparse_dll(dll_path).ok()?;
    if !verify_ort_or_microsoft_signature(&mut ort_lock, dll_path, "onnxruntime.dll") {
        return None;
    }
    let dml_lock = lock_sibling_directml(dll_path)?;
    let mut wide: Vec<u16> = dll_path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .collect();
    if wide.contains(&0) {
        return None;
    }
    wide.push(0);
    // SAFETY: `wide` is NUL-terminated UTF-16 pointing to an existing DLL file; restricted search flags prevent DLL planting.
    let hmod = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    drop(dml_lock);
    drop(ort_lock);
    if hmod.is_null() {
        return None;
    }
    if let Some(vtable) = resolve_ort_vtable(hmod) {
        Some((hmod as usize, vtable))
    } else {
        // SAFETY: Failed validation; releasing freshly loaded handle before returning `None`.
        unsafe {
            let _ = FreeLibrary(hmod);
        }
        None
    }
}

#[cfg(windows)]
fn resolve_ort_vtable(hmod: HMODULE) -> Option<OrtVtable> {
    // SAFETY: `hmod` is a valid loaded module handle for `onnxruntime.dll`.
    let proc_base = unsafe { GetProcAddress(hmod, c"OrtGetApiBase".as_ptr().cast::<u8>()) }?;
    // SAFETY: `OrtGetApiBase` signature matches `const OrtApiBase* (ORT_API_CALL*)(void)`.
    let get_api_base: unsafe extern "system" fn() -> *const OrtApiBaseRaw =
        unsafe { transmute(proc_base) };
    // SAFETY: `OrtGetApiBase` takes no arguments and returns static `OrtApiBase` table.
    let base = unsafe { get_api_base() };
    if base.is_null() {
        return None;
    }
    // SAFETY: `base` was verified non-null and points to static `OrtApiBase`.
    let get_api = unsafe { (*base).get_api }?;
    // SAFETY: Requests `ORT_API_VERSION` (`24`) matching ORT `1.24.4`.
    let raw_api = unsafe { get_api(ORT_API_VERSION) };
    let api = NonNull::new(raw_api.cast_mut())?;
    // SAFETY: Optional DirectML registration symbol on `onnxruntime.dll`.
    let append_dml = unsafe {
        GetProcAddress(
            hmod,
            c"OrtSessionOptionsAppendExecutionProvider_DML".as_ptr().cast::<u8>(),
        )
        // SAFETY: `OrtSessionOptionsAppendExecutionProvider_DML` matches `AppendDmlFn`.
        .map(|p| transmute::<_, AppendDmlFn>(p))
    };
    Some(OrtVtable { api, append_dml })
}

#[cfg(windows)]
fn free_library_handle(raw: usize) {
    if raw != 0 {
        // SAFETY: `raw` is a valid `HMODULE` obtained from `LoadLibraryExW` with CPU-only `leases == 0`.
        unsafe {
            let _ = FreeLibrary(raw as HMODULE);
        }
    }
}

#[cfg(not(windows))]
fn free_library_handle(_raw: usize) {}

pub(crate) struct OrtEnvPtr {
    api: OrtVtable,
    ptr: NonNull<OrtEnv>,
}

impl OrtEnvPtr {
    pub(crate) fn new(api: OrtVtable) -> Result<Self, VnCoreError> {
        // SAFETY: `api` is a live `OrtVtable`.
        let ptr = unsafe { api.create_env()? };
        Ok(Self { api, ptr })
    }

    pub(crate) const fn as_ptr(&self) -> *mut OrtEnv {
        self.ptr.as_ptr()
    }
}

impl Drop for OrtEnvPtr {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is uniquely owned and released via `OrtApi::ReleaseEnv`.
        unsafe { self.api.release_env(self.ptr) };
    }
}

pub(crate) struct OrtMemPtr {
    api: OrtVtable,
    ptr: NonNull<OrtMemoryInfo>,
}

impl OrtMemPtr {
    pub(crate) fn new(api: OrtVtable) -> Result<Self, VnCoreError> {
        // SAFETY: `api` is a live `OrtVtable`.
        let ptr = unsafe { api.create_cpu_memory_info()? };
        Ok(Self { api, ptr })
    }

    pub(crate) const fn as_ptr(&self) -> *mut OrtMemoryInfo {
        self.ptr.as_ptr()
    }
}

impl Drop for OrtMemPtr {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is uniquely owned and released via `OrtApi::ReleaseMemoryInfo`.
        unsafe { self.api.release_memory_info(self.ptr) };
    }
}

pub(crate) struct OrtSessionOptsPtr {
    api: OrtVtable,
    ptr: NonNull<OrtSessionOptions>,
}

impl OrtSessionOptsPtr {
    pub(crate) fn new(api: OrtVtable) -> Result<Self, VnCoreError> {
        // SAFETY: `api` is a live `OrtVtable`.
        let ptr = unsafe { api.create_session_options()? };
        Ok(Self { api, ptr })
    }

    pub(crate) const fn as_ptr(&self) -> *mut OrtSessionOptions {
        self.ptr.as_ptr()
    }
}

impl Drop for OrtSessionOptsPtr {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is uniquely owned and released via `OrtApi::ReleaseSessionOptions`.
        unsafe { self.api.release_session_options(self.ptr) };
    }
}

pub(crate) struct OrtSessionPtr {
    api: OrtVtable,
    ptr: NonNull<OrtSession>,
}

impl OrtSessionPtr {
    pub(crate) const fn from_raw(api: OrtVtable, ptr: NonNull<OrtSession>) -> Self {
        Self { api, ptr }
    }

    pub(crate) const fn as_ptr(&self) -> *mut OrtSession {
        self.ptr.as_ptr()
    }
}

impl Drop for OrtSessionPtr {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is uniquely owned and released via `OrtApi::ReleaseSession`.
        unsafe { self.api.release_session(self.ptr) };
    }
}

pub(crate) struct OrtRunOptPtr {
    api: OrtVtable,
    ptr: NonNull<OrtRunOptions>,
}

impl OrtRunOptPtr {
    pub(crate) fn new(api: OrtVtable) -> Result<Self, VnCoreError> {
        // SAFETY: `api` is a live `OrtVtable`.
        let ptr = unsafe { api.create_run_options()? };
        Ok(Self { api, ptr })
    }

    pub(crate) const fn as_ptr(&self) -> *mut OrtRunOptions {
        self.ptr.as_ptr()
    }
}

impl Drop for OrtRunOptPtr {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is uniquely owned and released via `OrtApi::ReleaseRunOptions`.
        unsafe { self.api.release_run_options(self.ptr) };
    }
}

pub(crate) struct OrtValuePtr {
    api: OrtVtable,
    ptr: NonNull<OrtValue>,
}

impl OrtValuePtr {
    pub(crate) const fn from_raw(api: OrtVtable, ptr: NonNull<OrtValue>) -> Self {
        Self { api, ptr }
    }

    pub(crate) const fn as_ptr(&self) -> *mut OrtValue {
        self.ptr.as_ptr()
    }
}

impl Drop for OrtValuePtr {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is uniquely owned and released via `OrtApi::ReleaseValue`.
        unsafe { self.api.release_value(self.ptr) };
    }
}

struct OrtTypeInfoPtr {
    api: OrtVtable,
    ptr: NonNull<OrtTypeInfo>,
}

impl OrtTypeInfoPtr {
    const fn new(api: OrtVtable, ptr: NonNull<OrtTypeInfo>) -> Self {
        Self { api, ptr }
    }

    const fn as_ptr(&self) -> *const OrtTypeInfo {
        self.ptr.as_ptr()
    }
}

impl Drop for OrtTypeInfoPtr {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` is uniquely owned and released via `OrtApi::ReleaseTypeInfo`.
        unsafe { self.api.release_type_info(self.ptr) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ort_api_constants_match_v24_contract() {
        assert_eq!(ORT_API_VERSION, 24);
        assert_eq!(SLOT_RELEASE_ENV, 92);
        assert_eq!(SLOT_RELEASE_RUN_OPTIONS, 97);
        assert_eq!(SLOT_RELEASE_SESSION_OPTIONS, 100);
        assert_eq!(ORT_API_MIN_SLOTS, 101);
    }

    #[test]
    fn missing_directory_returns_failure() {
        let missing = Path::new(r"Z:\__vnotch_nonexistent_ort_dir__");
        let err = OrtRuntimeArc::acquire(Some(missing));
        assert!(matches!(err, Err(VnCoreError::Failure(_))));
    }
}
