//! Dynamic loader and safe RAII wrapper for `translation\VNotch.Translation.dll` (`ct2_lite`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use vnotch_core::{TranslationError, VnCoreError};

use crate::abi::VnStatus;
use crate::ml::{
    OwnedModule, current_module_dir, load_library_restricted, resolve_proc, runtime_missing,
    to_wide_null,
};

/// ABI signature of `VnTranslationCancelled` in `LiteTranslationAbi.h`.
pub type LiteCancelCallback = extern "system" fn(isize) -> u8;

type FnLiteOpen = extern "system" fn(*const u16, i32, i32, *mut i64) -> i32;
type FnLiteTranslate = extern "system" fn(
    i64,
    *const u16,
    i32,
    *const u16,
    i32,
    Option<LiteCancelCallback>,
    isize,
    *mut u16,
    i32,
    *mut i32,
) -> i32;
type FnLiteClose = extern "system" fn(i64) -> i32;
type FnLiteReleaseIdle = extern "system" fn(i64, i64, *mut u8) -> i32;
type FnLiteSetNatural = extern "system" fn(i64, u8) -> i32;

const VN_TRANSLATION_RUNTIME_CODE: i32 = VnStatus::TranslationRuntime as i32;
const VN_ERR_BUFFER_TOO_SMALL_CODE: i32 = VnStatus::BufferTooSmall as i32;

struct Ct2Api {
    _module: OwnedModule,
    open: FnLiteOpen,
    translate: FnLiteTranslate,
    close: FnLiteClose,
    release_idle: FnLiteReleaseIdle,
    set_natural: FnLiteSetNatural,
}

impl Ct2Api {
    fn load_from_path(dll_path: &Path) -> Result<Self, VnCoreError> {
        let wide = to_wide_null(&dll_path.to_string_lossy());
        let module = load_library_restricted(&wide)?;
        // SAFETY: Symbol signatures strictly match `Native/Services/Translation/LiteTranslationAbi.h`.
        unsafe {
            Ok(Self {
                open: resolve_proc(module.0, c"vn_lite_open")?,
                translate: resolve_proc(module.0, c"vn_lite_translate")?,
                close: resolve_proc(module.0, c"vn_lite_close")?,
                release_idle: resolve_proc(module.0, c"vn_lite_release_idle")?,
                set_natural: resolve_proc(module.0, c"vn_lite_set_natural")?,
                _module: module,
            })
        }
    }
}

static CT2_RUNTIME: Mutex<Option<Arc<Ct2Api>>> = Mutex::new(None);

fn default_dll_path() -> Result<std::path::PathBuf, VnCoreError> {
    let dir = current_module_dir().ok_or_else(|| runtime_missing("module folder unknown"))?;
    Ok(dir.join("translation").join("VNotch.Translation.dll"))
}

fn acquire_runtime() -> Result<Arc<Ct2Api>, VnCoreError> {
    let mut guard = CT2_RUNTIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(api) = guard.as_ref() {
        return Ok(Arc::clone(api));
    }
    let path = default_dll_path()?;
    let loaded = Arc::new(Ct2Api::load_from_path(&path)?);
    *guard = Some(Arc::clone(&loaded));
    Ok(loaded)
}

/// Safe `AtomicBool` trampoline passed as `VnTranslationCancelled` to C++ `ct2_lite`.
pub(crate) extern "system" fn atomic_cancel_trampoline(state: isize) -> u8 {
    if state == 0 {
        return 0;
    }
    // SAFETY: Caller passes `&AtomicBool as *const AtomicBool as isize` valid for the duration of the call.
    let flag = unsafe { &*(state as *const AtomicBool) };
    u8::from(flag.load(Ordering::Acquire))
}

/// Invokes raw `vn_lite_open` through the lazily loaded sibling runtime DLL.
///
/// # Safety
/// `root` and `handle` must adhere to the C ABI contract in `LiteTranslationAbi.h`.
#[must_use]
pub unsafe fn raw_open(root: *const u16, len: i32, threads: i32, handle: *mut i64) -> i32 {
    let Ok(api) = acquire_runtime() else {
        return VN_TRANSLATION_RUNTIME_CODE;
    };
    (api.open)(root, len, threads, handle)
}

/// Invokes raw `vn_lite_translate` through the lazily loaded sibling runtime DLL.
///
/// # Safety
/// Pointers and buffer capacities must adhere to `LiteTranslationAbi.h`.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "Direct wrapper forwarding frozen LiteTranslationAbi.h 10-parameter export"
)]
pub unsafe fn raw_translate(
    handle: i64,
    text: *const u16,
    len: i32,
    target: *const u16,
    target_len: i32,
    cancel: Option<LiteCancelCallback>,
    state: isize,
    output: *mut u16,
    capacity: i32,
    written: *mut i32,
) -> i32 {
    let Ok(api) = acquire_runtime() else {
        return VN_TRANSLATION_RUNTIME_CODE;
    };
    (api.translate)(
        handle, text, len, target, target_len, cancel, state, output, capacity, written,
    )
}

/// Invokes raw `vn_lite_close` through the lazily loaded sibling runtime DLL.
#[must_use]
pub fn raw_close(handle: i64) -> i32 {
    let Ok(api) = acquire_runtime() else {
        return VN_TRANSLATION_RUNTIME_CODE;
    };
    (api.close)(handle)
}

/// Invokes raw `vn_lite_set_natural` through the lazily loaded sibling runtime DLL.
#[must_use]
pub fn raw_set_natural(handle: i64, enabled: u8) -> i32 {
    let Ok(api) = acquire_runtime() else {
        return VN_TRANSLATION_RUNTIME_CODE;
    };
    (api.set_natural)(handle, enabled)
}

/// Invokes raw `vn_lite_release_idle` through the lazily loaded sibling runtime DLL.
///
/// # Safety
/// `released` must be a valid writable non-null pointer.
#[must_use]
pub unsafe fn raw_release_idle(handle: i64, idle_ms: i64, released: *mut u8) -> i32 {
    let Ok(api) = acquire_runtime() else {
        return VN_TRANSLATION_RUNTIME_CODE;
    };
    (api.release_idle)(handle, idle_ms, released)
}

fn map_lite_code(code: i32) -> VnCoreError {
    match code {
        c if c == VnStatus::TranslationCancelled as i32 => {
            VnCoreError::Translation(TranslationError::Cancelled)
        }
        c if c == VnStatus::TranslationLanguage as i32 => {
            VnCoreError::Translation(TranslationError::UnsupportedLanguage(String::new()))
        }
        c if c == VnStatus::TranslationModel as i32 => VnCoreError::Translation(
            TranslationError::ModelInvalid("ct2 model invalid".to_owned()),
        ),
        c if c == VnStatus::TranslationLength as i32 => {
            VnCoreError::Translation(TranslationError::TextTooLong { len: 0, max: 512 })
        }
        c if c == VN_TRANSLATION_RUNTIME_CODE => runtime_missing("ct2 runtime unavailable"),
        c => VnCoreError::Failure(format!("ct2 runtime error {c}")),
    }
}

/// RAII handle owning an opened `VNotch.Translation.dll` CTranslate2 model session.
pub struct LiteSession {
    api: Arc<Ct2Api>,
    handle: i64,
}

impl Drop for LiteSession {
    fn drop(&mut self) {
        if self.handle != 0 {
            let _ = (self.api.close)(self.handle);
            self.handle = 0;
        }
    }
}

impl LiteSession {
    /// Opens a `ct2_lite` model directory using `threads` worker threads.
    pub fn open(model_root: &str, threads: i32) -> Result<Self, VnCoreError> {
        let api = acquire_runtime()?;
        Self::open_with_api(api, model_root, threads)
    }

    fn open_with_api(
        api: Arc<Ct2Api>,
        model_root: &str,
        threads: i32,
    ) -> Result<Self, VnCoreError> {
        let wide: Vec<u16> = model_root.encode_utf16().collect();
        let len = i32::try_from(wide.len())
            .map_err(|_| VnCoreError::InvalidArg("model root too long"))?;
        let mut handle = 0_i64;
        let rc = (api.open)(wide.as_ptr(), len, threads, &raw mut handle);
        if rc != 0 || handle == 0 {
            return Err(map_lite_code(rc));
        }
        Ok(Self { api, handle })
    }

    fn invoke_translate(
        &self,
        pair: (&[u16], &[u16]),
        cancel: &AtomicBool,
        out: &mut [u16],
    ) -> (i32, i32) {
        let (text_u16, target_u16) = pair;
        let mut written = 0_i32;
        let text_len = i32::try_from(text_u16.len()).unwrap_or(i32::MAX);
        let target_len = i32::try_from(target_u16.len()).unwrap_or(i32::MAX);
        let out_cap = i32::try_from(out.len()).unwrap_or(i32::MAX);
        let state = std::ptr::from_ref(cancel) as isize;
        let rc = (self.api.translate)(
            self.handle,
            text_u16.as_ptr(),
            text_len,
            target_u16.as_ptr(),
            target_len,
            Some(atomic_cancel_trampoline),
            state,
            out.as_mut_ptr(),
            out_cap,
            &raw mut written,
        );
        (rc, written)
    }

    /// Translates `text` into `target` language, observing `cancel`.
    pub fn translate(
        &self,
        text: &str,
        target: &str,
        cancel: &AtomicBool,
    ) -> Result<String, VnCoreError> {
        if cancel.load(Ordering::Acquire) {
            return Err(VnCoreError::Translation(TranslationError::Cancelled));
        }
        let text_u16: Vec<u16> = text.encode_utf16().collect();
        let target_u16: Vec<u16> = target.encode_utf16().collect();
        if text_u16.len() > 65_536 || target_u16.len() > 128 {
            return Err(VnCoreError::InvalidArg(
                "input or target exceeds UTF-16 limit",
            ));
        }
        let mut cap = text_u16.len().saturating_mul(3).clamp(256, 32_768);
        let mut out = vec![0_u16; cap];
        let (mut rc, mut written) =
            self.invoke_translate((&text_u16, &target_u16), cancel, &mut out);
        if rc == VN_ERR_BUFFER_TOO_SMALL_CODE && written > 0 {
            cap = usize::try_from(written).unwrap_or(cap).min(131_072);
            out.resize(cap, 0);
            (rc, written) = self.invoke_translate((&text_u16, &target_u16), cancel, &mut out);
        }
        if rc != 0 {
            return Err(map_lite_code(rc));
        }
        let used = usize::try_from(written.max(0)).unwrap_or(0).min(out.len());
        Ok(String::from_utf16_lossy(&out[..used]))
    }

    /// Toggles the CT2 natural-phrasing humanizer flag.
    pub fn set_natural(&self, enabled: bool) -> Result<(), VnCoreError> {
        let rc = (self.api.set_natural)(self.handle, u8::from(enabled));
        if rc == 0 {
            Ok(())
        } else {
            Err(map_lite_code(rc))
        }
    }

    /// Releases idle weights if unused for `idle_minutes`.
    pub fn release_idle(&self, idle_minutes: i32) -> Result<bool, VnCoreError> {
        if idle_minutes < 0 {
            return Err(VnCoreError::InvalidArg("idle_minutes must be non-negative"));
        }
        let mut released = 0_u8;
        let idle_ms = i64::from(idle_minutes) * 60_000;
        let rc = (self.api.release_idle)(self.handle, idle_ms, &raw mut released);
        if rc == 0 {
            Ok(released != 0)
        } else {
            Err(map_lite_code(rc))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_ct2_dll_returns_runtime_missing() {
        let err = Ct2Api::load_from_path(Path::new(r"C:\nonexistent\VNotch.Translation.dll"))
            .err()
            .map(|e| {
                matches!(
                    e,
                    VnCoreError::Translation(TranslationError::RuntimeMissing(_))
                )
            });
        assert_eq!(err, Some(true));
        assert_eq!(raw_close(123), VN_TRANSLATION_RUNTIME_CODE);
    }

    #[test]
    fn atomic_cancel_trampoline_observes_flag() {
        let flag = AtomicBool::new(false);
        let state = std::ptr::from_ref(&flag) as isize;
        assert_eq!(atomic_cancel_trampoline(0), 0);
        assert_eq!(atomic_cancel_trampoline(state), 0);
        flag.store(true, Ordering::Release);
        assert_eq!(atomic_cancel_trampoline(state), 1);
    }
}
