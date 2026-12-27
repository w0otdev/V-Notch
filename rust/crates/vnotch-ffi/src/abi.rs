//! ABI version handshake, unified `VnStatus` error mapping, `ffi_guard`, and `VnOwnedBytes`.

use std::fmt;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{self, slice_from_raw_parts_mut};

use vnotch_core::{TranslationError, VnCoreError};

/// Unified C ABI status codes returned by every `extern "system"` export.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VnStatus {
    /// Operation succeeded.
    Ok = 0,
    /// Invalid argument, null pointer, misaligned output, or malformed UTF-8.
    InvalidArg = -1,
    /// Caller buffer capacity is smaller than required.
    BufferTooSmall = -2,
    /// General OS, COM, I/O, or subsystem failure.
    Fail = -3,
    /// Queue, payload size, or handle limit exceeded.
    LimitExceeded = -4,
    /// Rust panic caught at the FFI boundary.
    Panic = -5,
    /// Operation was cancelled before completion.
    Cancelled = -6,
    /// Authentication, DPAPI, passcode, or signature verification failed.
    Unauthorized = -7,
    /// Operation timed out waiting on a synchronization primitive or I/O.
    TimedOut = -8,
    /// Translation request was cancelled.
    TranslationCancelled = -20,
    /// Translation language pair is unsupported.
    TranslationLanguage = -21,
    /// External translation runtime DLL is unavailable.
    TranslationRuntime = -22,
    /// Translation model file is invalid or missing.
    TranslationModel = -23,
    /// Input text exceeds maximum translation length.
    TranslationLength = -24,
}

impl From<&VnCoreError> for VnStatus {
    fn from(err: &VnCoreError) -> Self {
        match err {
            VnCoreError::InvalidArg(_) => Self::InvalidArg,
            VnCoreError::BufferTooSmall { .. } => Self::BufferTooSmall,
            VnCoreError::Failure(_) => Self::Fail,
            VnCoreError::LimitExceeded(_) => Self::LimitExceeded,
            VnCoreError::Cancelled => Self::Cancelled,
            VnCoreError::TimedOut(_) => Self::TimedOut,
            VnCoreError::Unauthorized(_) => Self::Unauthorized,
            VnCoreError::Translation(t_err) => match t_err {
                TranslationError::Cancelled => Self::TranslationCancelled,
                TranslationError::UnsupportedLanguage(_) => Self::TranslationLanguage,
                TranslationError::RuntimeMissing(_) => Self::TranslationRuntime,
                TranslationError::ModelInvalid(_) => Self::TranslationModel,
                TranslationError::TextTooLong { .. } => Self::TranslationLength,
            },
        }
    }
}

/// Handshake struct matching `VnAbiInfo` (24 bytes, 6 x `u32`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnAbiInfo {
    /// Struct byte size (`24`).
    pub size: u32,
    /// Major ABI version (`2`).
    pub major: u32,
    /// Minor ABI version (currently `5`, including glass request structs).
    pub minor: u32,
    /// Target pointer size in bytes (`8` on x64).
    pub pointer_size: u32,
    /// Handle registry layout version (`1`).
    pub registry_handle_version: u32,
    /// Status code table version (`1`).
    pub status_version: u32,
}

const _: () = assert!(size_of::<VnAbiInfo>() == 24);

impl PartialEq for VnAbiInfo {
    fn eq(&self, other: &Self) -> bool {
        let lhs = (
            { self.size },
            { self.major },
            { self.minor },
            { self.pointer_size },
            { self.registry_handle_version },
            { self.status_version },
        );
        let rhs = (
            { other.size },
            { other.major },
            { other.minor },
            { other.pointer_size },
            { other.registry_handle_version },
            { other.status_version },
        );
        lhs == rhs
    }
}

impl Eq for VnAbiInfo {}

impl fmt::Debug for VnAbiInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VnAbiInfo")
            .field("size", &{ self.size })
            .field("major", &{ self.major })
            .field("minor", &{ self.minor })
            .field("pointer_size", &{ self.pointer_size })
            .field("registry_handle_version", &{ self.registry_handle_version })
            .field("status_version", &{ self.status_version })
            .finish()
    }
}

/// Naturally aligned ABI 2.2 capability descriptor reported by `vn_abi_capabilities`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnAbiCapabilities {
    /// Struct byte size (`24`).
    pub size: u32,
    /// Backend identifier (`1 = Cpp`, `2 = Rust`).
    pub backend_id: u32,
    /// Additive ABI minor version (`2`).
    pub abi_minor: u32,
    /// Non-zero when the host CPU supports AVX2.
    pub avx2_supported: u8,
    /// Explicit alignment padding bytes (always `0`).
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C# StructLayout"
    )]
    pub _pad0: [u8; 3],
    /// Optional build commit hash (or `0` when omitted).
    pub git_sha_u64: u64,
}

const _: () = assert!(size_of::<VnAbiCapabilities>() == 24);

/// Rust-allocated byte buffer transferred to C# and freed via `vn_free_bytes`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnOwnedBytes {
    /// Heap pointer allocated via `Box<[u8]>`, or null when `len == 0`.
    pub ptr: *mut u8,
    /// Exact byte length of the allocation (`0` implies `ptr == null`).
    pub len: u32,
    /// Explicit zero tail-padding to keep 16-byte natural alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit ABI tail-padding field specified in 02-architecture.md"
    )]
    pub _reserved: u32,
}

const _: () = assert!(size_of::<VnOwnedBytes>() == 16);

impl VnOwnedBytes {
    /// Returns an empty buffer (`ptr = null, len = 0`).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            ptr: ptr::null_mut(),
            len: 0,
            _reserved: 0,
        }
    }

    /// Converts a `Vec<u8>` into an exact-capacity `Box<[u8]>` FFI buffer.
    ///
    /// # Errors
    /// Returns `VnCoreError::LimitExceeded` if `bytes.len()` exceeds `u32::MAX`.
    pub fn from_vec(bytes: Vec<u8>) -> Result<Self, VnCoreError> {
        if bytes.is_empty() {
            return Ok(Self::empty());
        }
        let len = u32::try_from(bytes.len())
            .map_err(|_| VnCoreError::LimitExceeded("owned byte buffer exceeds u32::MAX"))?;
        let boxed = bytes.into_boxed_slice();
        let ptr = Box::into_raw(boxed).cast::<u8>();
        Ok(Self {
            ptr,
            len,
            _reserved: 0,
        })
    }

    /// Converts a UTF-8 `String` into an exact-capacity `Box<[u8]>` FFI buffer.
    ///
    /// # Errors
    /// Returns `VnCoreError::LimitExceeded` if `s.len()` exceeds `u32::MAX`.
    pub fn from_string(s: String) -> Result<Self, VnCoreError> {
        if s.is_empty() {
            return Ok(Self::empty());
        }
        let len = u32::try_from(s.len())
            .map_err(|_| VnCoreError::LimitExceeded("owned string buffer exceeds u32::MAX"))?;
        let boxed = s.into_boxed_str().into_boxed_bytes();
        let ptr = Box::into_raw(boxed).cast::<u8>();
        Ok(Self {
            ptr,
            len,
            _reserved: 0,
        })
    }
}

/// Frees a [`VnOwnedBytes`] allocation created by `from_vec` or `from_string`.
///
/// # Safety
/// If `ptr` is non-null, `(ptr, len)` must originate from [`VnOwnedBytes::from_vec`] or
/// [`VnOwnedBytes::from_string`] and must not have been freed previously.
pub unsafe fn free_owned_bytes(ptr: *mut u8, len: u32) -> VnStatus {
    if ptr.is_null() {
        return if len == 0 {
            VnStatus::Ok
        } else {
            VnStatus::InvalidArg
        };
    }
    if len == 0 {
        return VnStatus::InvalidArg;
    }
    // SAFETY: Caller guarantees `(ptr, len)` came from `Box<[u8]>::into_raw` with exact length `len`
    // and has not been freed previously.
    unsafe {
        drop(Box::from_raw(slice_from_raw_parts_mut(ptr, len as usize)));
    }
    VnStatus::Ok
}

/// Validates that `ptr` is non-null and naturally aligned for `T`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned for `T`.
pub fn ensure_aligned_out<T>(ptr: *mut T) -> Result<(), VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    Ok(())
}

/// Reads an aligned `Copy` struct from `ptr`, rejecting null or misaligned pointers.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned for `T`.
///
/// # Safety
/// Caller must ensure a non-null, aligned `ptr` points to a readable, initialized `T`.
pub unsafe fn read_aligned<T: Copy>(ptr: *const T) -> Result<T, VnStatus> {
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `ptr` was verified non-null and aligned for `T`; caller ensures readable storage.
    Ok(unsafe { ptr.read() })
}

/// Writes `value` into `ptr`, rejecting null or misaligned pointers.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null or misaligned for `T`.
///
/// # Safety
/// Caller must ensure a non-null, aligned `ptr` points to writable memory for `T`.
pub unsafe fn write_aligned<T>(ptr: *mut T, value: T) -> Result<(), VnStatus> {
    ensure_aligned_out(ptr)?;
    // SAFETY: `ptr` was verified non-null and aligned for `T`; caller ensures writable storage.
    unsafe { ptr::write(ptr, value) };
    Ok(())
}

/// Converts `(ptr, len)` to a shared slice, returning `&[]` when `len == 0`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len > 0` and `ptr` is null or misaligned for `T`.
///
/// # Safety
/// Caller must ensure `[ptr, ptr + len)` is valid for reads of `T` for `'a` when `len > 0`.
pub unsafe fn read_slice_aligned<'a, T>(ptr: *const T, len: usize) -> Result<&'a [T], VnStatus> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `ptr` is non-null and aligned for `T`; caller guarantees `len` readable elements.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Converts `(ptr, len)` to a mutable slice, returning `&mut []` when `len == 0`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len > 0` and `ptr` is null or misaligned for `T`.
///
/// # Safety
/// Caller must ensure `[ptr, ptr + len)` is exclusively writable for `T` for `'a` when `len > 0`.
pub unsafe fn write_slice_aligned_mut<'a, T>(
    ptr: *mut T,
    len: usize,
) -> Result<&'a mut [T], VnStatus> {
    if len == 0 {
        return Ok(&mut []);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: `ptr` is non-null and aligned for `T`; caller guarantees `len` writable elements.
    Ok(unsafe { std::slice::from_raw_parts_mut(ptr, len) })
}

/// Converts a raw `(ptr, len)` byte span into `&[u8]` (`len == 0` -> `&[]`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len > 0` and `ptr` is null.
///
/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable bytes for `'a`.
pub unsafe fn read_bytes_slice<'a>(ptr: *const u8, len: u32) -> Result<&'a [u8], VnStatus> {
    // SAFETY: `u8` has alignment 1; caller guarantees `len` readable bytes when `len > 0`.
    unsafe { read_slice_aligned(ptr, len as usize) }
}

/// Converts a raw `(ptr, len)` UTF-8 span into `&str` (`len == 0` -> `""`).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `ptr` is null (with `len > 0`) or bytes are invalid UTF-8.
///
/// # Safety
/// Caller must ensure `ptr` (when `len > 0`) points to `len` readable bytes for `'a`.
pub unsafe fn read_utf8_slice<'a>(ptr: *const u8, len: u32) -> Result<&'a str, VnStatus> {
    // SAFETY: Propagated caller precondition on `(ptr, len)`.
    let bytes = unsafe { read_bytes_slice(ptr, len) }?;
    std::str::from_utf8(bytes).map_err(|_| VnStatus::InvalidArg)
}

/// Converts `bytes` into [`VnOwnedBytes`] and writes it to aligned `out`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out` is null/unaligned or [`VnStatus::LimitExceeded`] if oversized.
///
/// # Safety
/// `out` must be writable for [`VnOwnedBytes`] when non-null and aligned.
pub unsafe fn write_owned_bytes_out(
    out: *mut VnOwnedBytes,
    bytes: Vec<u8>,
) -> Result<(), VnStatus> {
    ensure_aligned_out(out)?;
    let owned = VnOwnedBytes::from_vec(bytes).map_err(|e| VnStatus::from(&e))?;
    // SAFETY: `out` was verified non-null and aligned for `VnOwnedBytes`.
    unsafe { write_aligned(out, owned) }
}

/// Executes an FFI handler inside `catch_unwind`, converting panics into `VN_ERR_PANIC (-5)`.
pub fn ffi_guard<F>(f: F) -> i32
where
    F: FnOnce() -> Result<(), VnStatus>,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => VnStatus::Ok as i32,
        Ok(Err(status)) => status as i32,
        Err(_) => VnStatus::Panic as i32,
    }
}

const ABI_POINTER_SIZE: u32 = 8;
const _: () = assert!(size_of::<usize>() == ABI_POINTER_SIZE as usize);
#[cfg(feature = "ffi-exports")]
const ABI_INFO_SIZE: u32 = 24;
#[cfg(feature = "ffi-exports")]
const ABI_CAPABILITIES_SIZE: u32 = 24;
#[cfg(feature = "ffi-exports")]
const ABI_MAJOR: u32 = 2;
#[cfg(feature = "ffi-exports")]
const ABI_MINOR: u32 = 5;
#[cfg(feature = "ffi-exports")]
const REGISTRY_HANDLE_VERSION: u32 = 1;
#[cfg(feature = "ffi-exports")]
const STATUS_VERSION: u32 = 1;
#[cfg(feature = "ffi-exports")]
const BACKEND_ID_RUST: u32 = 2;

/// Queries the ABI version descriptor (`vn_abi_query`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry point validates pointer nullness and capacity before unaligned write inside ffi_guard"
)]
pub extern "system" fn vn_abi_query(capacity: u32, info: *mut VnAbiInfo) -> i32 {
    ffi_guard(|| {
        if info.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        if capacity < ABI_INFO_SIZE {
            return Err(VnStatus::BufferTooSmall);
        }
        let payload = VnAbiInfo {
            size: ABI_INFO_SIZE,
            major: ABI_MAJOR,
            minor: ABI_MINOR,
            pointer_size: ABI_POINTER_SIZE,
            registry_handle_version: REGISTRY_HANDLE_VERSION,
            status_version: STATUS_VERSION,
        };
        // SAFETY: `info` is non-null and `capacity >= size_of::<VnAbiInfo>()`; `write_unaligned`
        // satisfies the `#[repr(C)]` ABI contract without requiring caller alignment.
        unsafe {
            ptr::write_unaligned(info, payload);
        }
        Ok(())
    })
}

/// Queries ABI 2.2 runtime capabilities (`vn_abi_capabilities`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "FFI entry point validates pointer nullness and alignment before write inside ffi_guard"
)]
pub extern "system" fn vn_abi_capabilities(out_caps: *mut VnAbiCapabilities) -> i32 {
    ffi_guard(|| {
        if out_caps.is_null() || !out_caps.is_aligned() {
            return Err(VnStatus::InvalidArg);
        }
        let avx2 = u8::from(std::arch::is_x86_feature_detected!("avx2"));
        let caps = VnAbiCapabilities {
            size: ABI_CAPABILITIES_SIZE,
            backend_id: BACKEND_ID_RUST,
            abi_minor: ABI_MINOR,
            avx2_supported: avx2,
            _pad0: [0; 3],
            git_sha_u64: 0,
        };
        // SAFETY: `out_caps` was verified non-null and aligned, pointing to caller-allocated `VnAbiCapabilities`.
        unsafe {
            ptr::write(out_caps, caps);
        }
        Ok(())
    })
}

/// Frees a Rust-allocated byte buffer (`vn_free_bytes`).
#[cfg(feature = "ffi-exports")]
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Delegates validated `(ptr, len)` contract to `free_owned_bytes` inside ffi_guard"
)]
pub extern "system" fn vn_free_bytes(ptr: *mut u8, len: u32) -> i32 {
    ffi_guard(|| {
        // SAFETY: C# callers must pass `(ptr, len)` obtained from `VnOwnedBytes` at most once.
        match unsafe { free_owned_bytes(ptr, len) } {
            VnStatus::Ok => Ok(()),
            err => Err(err),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mapping_matches_abi_contract() {
        assert_eq!(
            VnStatus::from(&VnCoreError::InvalidArg("bad")),
            VnStatus::InvalidArg
        );
        assert_eq!(
            VnStatus::from(&VnCoreError::BufferTooSmall { required: 12 }),
            VnStatus::BufferTooSmall
        );
        assert_eq!(
            VnStatus::from(&VnCoreError::LimitExceeded("full")),
            VnStatus::LimitExceeded
        );
        assert_eq!(VnStatus::from(&VnCoreError::Cancelled), VnStatus::Cancelled);
        assert_eq!(
            VnStatus::from(&VnCoreError::Unauthorized("sig")),
            VnStatus::Unauthorized
        );
        assert_eq!(
            VnStatus::from(&VnCoreError::Translation(TranslationError::RuntimeMissing(
                "x".into()
            ))),
            VnStatus::TranslationRuntime
        );
    }

    #[test]
    fn owned_bytes_roundtrip_and_invalid_arg_guards() {
        let empty = VnOwnedBytes::from_vec(Vec::new()).unwrap();
        assert!(empty.ptr.is_null());
        assert_eq!(empty.len, 0);
        // SAFETY: Empty `(null, 0)` is explicitly valid for `free_owned_bytes`.
        let empty_status = unsafe { free_owned_bytes(empty.ptr, empty.len) };
        assert_eq!(empty_status, VnStatus::Ok);

        let non_empty = VnOwnedBytes::from_vec(vec![1, 2, 3, 4]).unwrap();
        assert!(!non_empty.ptr.is_null());
        assert_eq!(non_empty.len, 4);
        // SAFETY: `non_empty` was allocated via `VnOwnedBytes::from_vec` and not yet freed.
        let vec_status = unsafe { free_owned_bytes(non_empty.ptr, non_empty.len) };
        assert_eq!(vec_status, VnStatus::Ok);

        let s = VnOwnedBytes::from_string("v-notch".to_owned()).unwrap();
        assert_eq!(s.len, 7);
        // SAFETY: `s` was allocated via `VnOwnedBytes::from_string` and not yet freed.
        let str_status = unsafe { free_owned_bytes(s.ptr, s.len) };
        assert_eq!(str_status, VnStatus::Ok);

        // SAFETY: Testing invalid `(null, >0)` argument handling; no dereference occurs.
        let null_status = unsafe { free_owned_bytes(ptr::null_mut(), 5) };
        assert_eq!(null_status, VnStatus::InvalidArg);

        let mut dummy = 0u8;
        // SAFETY: Testing invalid `(non-null, 0)` argument handling; no dereference occurs.
        let non_null_zero_status = unsafe { free_owned_bytes(&raw mut dummy, 0) };
        assert_eq!(non_null_zero_status, VnStatus::InvalidArg);
    }

    #[test]
    #[allow(
        clippy::panic,
        reason = "Intentional panic inside test closure to verify ffi_guard catch_unwind"
    )]
    fn ffi_guard_catches_panics() {
        let code = ffi_guard(|| panic!("simulated panic across FFI"));
        assert_eq!(code, VnStatus::Panic as i32);
    }

    #[cfg(feature = "ffi-exports")]
    #[test]
    fn abi_query_roundtrip() {
        assert_eq!(
            vn_abi_query(24, ptr::null_mut()),
            VnStatus::InvalidArg as i32
        );

        let mut info = VnAbiInfo {
            size: 0,
            major: 0,
            minor: 0,
            pointer_size: 0,
            registry_handle_version: 0,
            status_version: 0,
        };
        assert_eq!(
            vn_abi_query(16, &raw mut info),
            VnStatus::BufferTooSmall as i32
        );
        assert_eq!(vn_abi_query(24, &raw mut info), VnStatus::Ok as i32);
        assert_eq!({ info.size }, 24);
        assert_eq!({ info.major }, 2);
        assert_eq!({ info.minor }, ABI_MINOR);
        assert_eq!({ info.pointer_size }, ABI_POINTER_SIZE);
        assert_eq!({ info.registry_handle_version }, 1);
        assert_eq!({ info.status_version }, 1);
    }

    #[cfg(feature = "ffi-exports")]
    #[test]
    fn abi_capabilities_and_free_string_roundtrip() {
        assert_eq!(
            vn_abi_capabilities(ptr::null_mut()),
            VnStatus::InvalidArg as i32
        );
        let mut caps = VnAbiCapabilities {
            size: 0,
            backend_id: 0,
            abi_minor: 0,
            avx2_supported: 0,
            _pad0: [0; 3],
            git_sha_u64: 0,
        };
        assert_eq!(vn_abi_capabilities(&raw mut caps), VnStatus::Ok as i32);
        assert_eq!(caps.size, 24);
        assert_eq!(caps.backend_id, 2);
        assert_eq!(caps.abi_minor, ABI_MINOR);

        let buf = VnOwnedBytes::from_string("hello".to_owned()).unwrap();
        assert_eq!(vn_free_bytes(buf.ptr, buf.len), VnStatus::Ok as i32);
    }

    #[cfg(feature = "ffi-exports")]
    #[test]
    #[allow(
        clippy::cast_ptr_alignment,
        reason = "intentionally creating a misaligned pointer to test alignment guard"
    )]
    fn abi_capabilities_rejects_misaligned_pointer() {
        #[repr(C, align(8))]
        struct Scratch([u8; size_of::<VnAbiCapabilities>() + 8]);
        let mut scratch = Scratch([0u8; size_of::<VnAbiCapabilities>() + 8]);
        // SAFETY: Advancing by 1 byte inside `scratch.0` yields an in-bounds misaligned pointer.
        let bad_ptr = unsafe { scratch.0.as_mut_ptr().add(1).cast::<VnAbiCapabilities>() };
        assert_eq!(vn_abi_capabilities(bad_ptr), VnStatus::InvalidArg as i32);
    }

    #[test]
    #[allow(
        clippy::cast_ptr_alignment,
        reason = "Intentionally builds misaligned pointers to verify alignment guards"
    )]
    fn aligned_pointer_helpers_reject_null_and_misaligned() {
        #[repr(C, align(8))]
        struct Scratch([u8; 32]);
        let mut scratch = Scratch([0u8; 32]);
        // SAFETY: Offset +1 inside 32-byte aligned buffer produces a misaligned `*mut u64`.
        let bad_u64 = unsafe { scratch.0.as_mut_ptr().add(1).cast::<u64>() };
        assert_eq!(
            ensure_aligned_out::<u64>(ptr::null_mut()),
            Err(VnStatus::InvalidArg)
        );
        assert_eq!(ensure_aligned_out(bad_u64), Err(VnStatus::InvalidArg));
        // SAFETY: Invalid pointers are rejected prior to dereference.
        unsafe {
            assert_eq!(read_aligned::<u64>(bad_u64), Err(VnStatus::InvalidArg));
            assert_eq!(write_aligned(bad_u64, 7), Err(VnStatus::InvalidArg));
            assert_eq!(
                read_slice_aligned::<u64>(bad_u64, 1),
                Err(VnStatus::InvalidArg)
            );
            assert_eq!(read_slice_aligned::<u64>(bad_u64, 0), Ok(&[][..]));
            assert_eq!(
                write_slice_aligned_mut::<u64>(bad_u64, 1),
                Err(VnStatus::InvalidArg)
            );
            assert_eq!(read_utf8_slice(ptr::null(), 1), Err(VnStatus::InvalidArg));
            assert_eq!(
                read_utf8_slice(b"\xff".as_ptr(), 1),
                Err(VnStatus::InvalidArg)
            );
            assert_eq!(read_utf8_slice(ptr::null(), 0), Ok(""));
        }
    }

    #[test]
    fn aligned_pointer_helpers_roundtrip_valid_targets() {
        let mut val = 0u64;
        // SAFETY: Valid aligned `u64` stack variable.
        unsafe {
            assert_eq!(write_aligned(&raw mut val, 42), Ok(()));
            assert_eq!(read_aligned(&raw const val), Ok(42));
        }
    }
}
