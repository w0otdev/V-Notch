//! Frozen ABI 2.1 legacy `HRESULT`/`void` compatibility shims for `M13_WebcamBaselineTests.cs` until Gate C.

#![allow(
    clippy::not_unsafe_ptr_arg_deref,
    clippy::too_many_arguments,
    reason = "Frozen legacy C++ ABI 2.1 shim signatures preserved verbatim until Gate C"
)]

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::exports::m04::ensure_out_ptr;
use crate::sys::webcam::{
    SurfaceWriteTarget, gpu_create, gpu_destroy, gpu_present, gpu_submit, write_surface,
};

const E_FAIL_HR: i32 = -2_147_467_259;
const E_INVALIDARG_HR: i32 = -2_147_024_809;

/// Legacy ABI 2.1 `vn_webcam_write_surface` returning raw `HRESULT`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_write_surface(
    source: isize,
    target: *mut u8,
    pitch: i32,
    width: i32,
    height: i32,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let out = SurfaceWriteTarget {
            dst: target,
            pitch,
            width,
            height,
        };
        // SAFETY: Pointer, dimension, and COM validation are enforced inside `write_surface`.
        unsafe { write_surface(source, out) }
    }))
    .unwrap_or(E_FAIL_HR)
}

/// Legacy ABI 2.1 `vn_webcam_gpu_create` returning raw `HRESULT`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_create(
    device: isize,
    w: i32,
    h: i32,
    handle: *mut i64,
) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if ensure_out_ptr(handle).is_err() {
            return E_INVALIDARG_HR;
        }
        // SAFETY: `device` and `w`/`h` are validated in `gpu_create`.
        let (created, hr) = unsafe { gpu_create(device, w, h) };
        if hr < 0 {
            return hr;
        }
        // SAFETY: `handle` was checked non-null and aligned above.
        unsafe { handle.write(created) };
        hr
    }))
    .unwrap_or(E_FAIL_HR)
}

/// Legacy ABI 2.1 `vn_webcam_gpu_submit` returning raw `HRESULT`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_submit(handle: i64, surface: isize, owner: isize) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle`, `surface`, and `owner` are validated in `gpu_submit`.
        unsafe { gpu_submit(handle, surface, owner) }
    }))
    .unwrap_or(E_FAIL_HR)
}

/// Legacy ABI 2.1 `vn_webcam_gpu_present` returning raw `HRESULT`.
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_present(handle: i64, destination: isize) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `handle` and `destination` are validated in `gpu_present`.
        unsafe { gpu_present(handle, destination) }
    }))
    .unwrap_or(E_FAIL_HR)
}

/// Legacy ABI 2.1 `vn_webcam_gpu_destroy` (`void` return; safe no-op on invalid/zero handles).
#[unsafe(no_mangle)]
pub extern "system" fn vn_webcam_gpu_destroy(handle: i64) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _ = gpu_destroy(handle);
    }));
}
