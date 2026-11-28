//! Frozen ABI 2.1 compatibility shims for M08 Clipboard C# callers and `M08_ClipboardBaselineTests.cs`.

pub mod classifier_drop;
pub mod handles_and_io;
pub mod store_helpers;

pub use classifier_drop::*;
pub use handles_and_io::*;
pub use store_helpers::*;

use std::ptr;
use std::slice;

use crate::abi::VnStatus;

pub(super) fn borrow_u16_slice<'a>(ptr: *const u16, len: i32) -> Result<&'a [u16], VnStatus> {
    if len < 0 {
        return Err(VnStatus::InvalidArg);
    }
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() || !ptr.is_aligned() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller guarantees `ptr` is non-null, 2-byte aligned, and valid for `len` `u16` elements.
    Ok(unsafe { slice::from_raw_parts(ptr, len.cast_unsigned() as usize) })
}

pub(super) fn borrow_utf16_as_string(ptr: *const u16, len: i32) -> Result<String, VnStatus> {
    let u16s = borrow_u16_slice(ptr, len)?;
    Ok(String::from_utf16_lossy(u16s))
}

pub(super) fn write_u16_out(
    src: &str,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> Result<(), VnStatus> {
    if out_len.is_null() || out_cap < 0 {
        return Err(VnStatus::InvalidArg);
    }
    let units: Vec<u16> = src.encode_utf16().collect();
    let req = i32::try_from(units.len()).map_err(|_| VnStatus::LimitExceeded)?;
    // SAFETY: `out_len` was verified non-null.
    unsafe { ptr::write(out_len, req) };
    if out_cap < req {
        return Err(VnStatus::BufferTooSmall);
    }
    if !units.is_empty() {
        if out_buf.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_buf` is valid for at least `out_cap >= units.len()` `u16` writes.
        unsafe { ptr::copy_nonoverlapping(units.as_ptr(), out_buf, units.len()) };
    }
    Ok(())
}

pub(super) fn write_val<T>(out: *mut T, value: T) -> Result<(), VnStatus> {
    if out.is_null() {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: Caller provided non-null writable storage for `T`.
    unsafe { ptr::write_unaligned(out, value) };
    Ok(())
}
