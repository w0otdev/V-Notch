//! Allocation-free media identity comparison across the WPF boundary.
use super::pods::{read_req, write_out};
use crate::abi::{VnStatus, ffi_guard};
/// Borrowed naturally aligned UTF-16 slice.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnIdentityText {
    /// Caller-retained UTF-16 data.
    pub ptr: *const u16,
    /// UTF-16 code unit count.
    pub len: u32,
    /// Reserved zero padding.
    pub reserved: u32,
}
/// Four text fields: track, artist, source and session.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VnMediaIdentity {
    /// Identity fields in the documented order.
    pub fields: [VnIdentityText; 4],
}
const _: () = assert!(
    std::mem::size_of::<VnIdentityText>() == 16 && std::mem::size_of::<VnMediaIdentity>() == 64
);
fn borrow(value: &VnIdentityText) -> Result<&[u16], VnStatus> {
    if value.len == 0 {
        return Ok(&[]);
    }
    if value.ptr.is_null() || !value.ptr.is_aligned() || value.len > 65_536 {
        return Err(VnStatus::InvalidArg);
    }
    // SAFETY: The caller retains these buffers throughout the synchronous call; no borrowed data is stored.
    Ok(unsafe { std::slice::from_raw_parts(value.ptr, value.len as usize) })
}
fn fields(value: &VnMediaIdentity) -> Result<[&[u16]; 4], VnStatus> {
    Ok([
        borrow(&value.fields[0])?,
        borrow(&value.fields[1])?,
        borrow(&value.fields[2])?,
        borrow(&value.fields[3])?,
    ])
}
/// Compares track identity without copying text or serializing JSON.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Aligned POD and slice validation occur inside ffi_guard"
)]
pub extern "system" fn vn_media_same_track(
    left: *const VnMediaIdentity,
    right: *const VnMediaIdentity,
    out: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_out(out, 0)?;
        let left = read_req(left)?;
        let right = read_req(right)?;
        write_out(
            out,
            u8::from(vnotch_core::media::identity::same_track(
                fields(&left)?,
                fields(&right)?,
            )),
        )
    })
}
