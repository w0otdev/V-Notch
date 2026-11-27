//! Frozen ABI 2.1 compatibility shims matching `[LibraryImport]` signatures until Gate C.

pub mod perf;
pub mod settings;
pub mod updater;

use std::ptr;

use crate::abi::VnStatus;
use crate::exports::m03::pods::read_utf16_slice;

pub use perf::*;
pub use settings::*;
pub use updater::*;

/// Decodes a raw UTF-16 `(ptr, len)` caller buffer into an owned UTF-8 `String`.
///
/// # Safety
/// Caller must ensure `ptr` points to `len` readable `u16` code units when `len > 0`.
pub(super) unsafe fn decode_utf16_lossy(ptr: *const u16, len: i32) -> Result<String, VnStatus> {
    // SAFETY: Propagated caller precondition on `(ptr, len)`.
    let slice = unsafe { read_utf16_slice(ptr, len)? };
    Ok(String::from_utf16_lossy(slice))
}

/// Writes `text` encoded as UTF-16 into caller buffer `out_buf[..out_cap]`, publishing `*out_len`.
///
/// # Safety
/// `out_len` must be writable; `out_buf` must be writable for `out_cap` `u16` elements if `out_cap > 0`.
pub(super) unsafe fn write_utf16_out(
    text: &str,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> Result<(), VnStatus> {
    if out_len.is_null() || out_cap < 0 || (out_cap > 0 && out_buf.is_null()) {
        return Err(VnStatus::InvalidArg);
    }
    let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
    let units: Vec<u16> = text.encode_utf16().collect();
    let needed = i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` verified non-null and caller guarantees writeability.
    unsafe {
        ptr::write(out_len, needed);
    }
    if units.len() > cap || (!units.is_empty() && out_buf.is_null()) {
        return Err(VnStatus::BufferTooSmall);
    }
    if !units.is_empty() {
        // SAFETY: `out_buf` is non-null with capacity `>= units.len()`.
        unsafe {
            ptr::copy_nonoverlapping(units.as_ptr(), out_buf, units.len());
        }
    }
    Ok(())
}

/// Writes `bytes` into caller buffer `out_buf[..out_cap]`, publishing `*out_len`.
///
/// # Safety
/// `out_len` must be writable; `out_buf` must be writable for `out_cap` bytes if `out_cap > 0`.
pub(super) unsafe fn write_bytes_out(
    bytes: &[u8],
    out_buf: *mut u8,
    out_cap: i32,
    out_len: *mut i32,
) -> Result<(), VnStatus> {
    if out_len.is_null() || out_cap < 0 || (out_cap > 0 && out_buf.is_null()) {
        return Err(VnStatus::InvalidArg);
    }
    let cap = usize::try_from(out_cap).map_err(|_| VnStatus::InvalidArg)?;
    let needed = i32::try_from(bytes.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` verified non-null and caller guarantees writeability.
    unsafe {
        ptr::write(out_len, needed);
    }
    if bytes.len() > cap || (!bytes.is_empty() && out_buf.is_null()) {
        return Err(VnStatus::BufferTooSmall);
    }
    if !bytes.is_empty() {
        // SAFETY: `out_buf` is non-null with capacity `>= bytes.len()`.
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), out_buf, bytes.len());
        }
    }
    Ok(())
}
