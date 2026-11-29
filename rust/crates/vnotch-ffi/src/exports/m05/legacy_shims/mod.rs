//! Frozen ABI 2.1 compatibility shims required by `Tests/MigrationBaseline/M05_PowerPrivacyNotifyBaselineTests.cs` until Gate C.

use std::ptr;

use crate::abi::VnStatus;

pub mod notify_ai_weather;
pub mod power_privacy;

pub use notify_ai_weather::*;
pub use power_privacy::*;

/// Reads a UTF-16 slice from caller `(ptr, len)` (`len == 0` yields empty `String` even if `ptr` is null).
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len < 0` or `ptr` is null when `len > 0`.
///
/// # Safety
/// If `len > 0`, `ptr` must point to `len` readable `u16` values (unaligned reads tolerated).
pub unsafe fn read_utf16_arg(ptr: *const u16, len: i32) -> Result<String, VnStatus> {
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    if count == 0 {
        return Ok(String::new());
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let mut units = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: `i < count` and caller guarantees `ptr` spans `count` `u16` elements.
        units.push(unsafe { ptr::read_unaligned(ptr.add(i)) });
    }
    Ok(String::from_utf16_lossy(&units))
}

/// Reads a raw `Vec<u16>` buffer from `(ptr, len)` without decoding to UTF-8.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `len < 0` or `ptr` is null when `len > 0`.
///
/// # Safety
/// If `len > 0`, `ptr` must point to `len` readable `u16` elements.
pub unsafe fn read_utf16_units(ptr: *const u16, len: i32) -> Result<Vec<u16>, VnStatus> {
    let count = usize::try_from(len).map_err(|_| VnStatus::InvalidArg)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    let mut units = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: `i < count` within caller slice bounds.
        units.push(unsafe { ptr::read_unaligned(ptr.add(i)) });
    }
    Ok(units)
}

/// Writes UTF-16 code units of `text` to `(out_buf, out_cap)` and writes `needed` count into `out_len`.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] on null/negative args, [`VnStatus::BufferTooSmall`] if `out_cap < needed`,
/// or [`VnStatus::LimitExceeded`] if length exceeds `i32::MAX`.
///
/// # Safety
/// `out_len` must be non-null; if `out_cap > 0`, `out_buf` must point to `out_cap` writable `u16`s.
pub unsafe fn write_utf16_out(
    text: &str,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> Result<(), VnStatus> {
    if out_len.is_null() || out_cap < 0 || (out_cap > 0 && out_buf.is_null()) {
        return Err(VnStatus::InvalidArg);
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let needed = i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` is verified non-null.
    unsafe { ptr::write_unaligned(out_len, needed) };
    if out_cap < needed || (needed > 0 && out_buf.is_null()) {
        return Err(VnStatus::BufferTooSmall);
    }
    for (i, unit) in units.into_iter().enumerate() {
        // SAFETY: `i < out_cap` and `out_buf` is non-null.
        unsafe { ptr::write_unaligned(out_buf.add(i), unit) };
    }
    Ok(())
}

/// Writes a fixed UTF-16 field into `dst` (zero-padded) and returns written length.
pub fn fill_fixed_u16<const N: usize>(src: &str, dst: &mut [u16; N]) -> usize {
    dst.fill(0);
    let mut written = 0usize;
    for unit in src.encode_utf16().take(N) {
        dst[written] = unit;
        written += 1;
    }
    written
}

/// Writes a primitive/packed output value using `ptr::write_unaligned` after null check.
///
/// # Errors
/// Returns [`VnStatus::InvalidArg`] if `out` is null.
///
/// # Safety
/// `out` must point to valid writable storage for `T` when non-null.
pub(super) unsafe fn write_unaligned_out<T>(out: *mut T, value: T) -> Result<(), VnStatus> {
    if out.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller verified `out` is valid and non-null.
    unsafe { ptr::write_unaligned(out, value) };
    Ok(())
}
