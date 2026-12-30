use super::pods::{read_utf8, write_out};
use crate::abi::{VnOwnedBytes, VnStatus, ffi_guard};
use crate::sys::desktop_maintenance;

#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_desktop_maintenance(
    json: *const u8,
    len: u32,
    out: *mut VnOwnedBytes,
) -> i32 {
    ffi_guard(|| {
        write_out(out, VnOwnedBytes::empty())?;
        if len > 65536 {
            return Err(VnStatus::LimitExceeded);
        }
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let req = serde_json::from_str(unsafe { read_utf8(json, len) }?)
            .map_err(|_| VnStatus::InvalidArg)?;
        let value = desktop_maintenance::execute(req)?;
        write_out(
            out,
            VnOwnedBytes::from_string(value.to_string()).map_err(|_| VnStatus::Fail)?,
        )
    })
}

#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setting_notices_create(path: *const u8, len: u32, out: *mut i64) -> i32 {
    ffi_guard(|| {
        write_out(out, 0)?;
        write_out(
            out,
            // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
            desktop_maintenance::create_notices(unsafe { read_utf8(path, len) }?)?,
        )
    })
}

#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_setting_notices_action(
    handle: i64,
    json: *const u8,
    len: u32,
    out: *mut u8,
) -> i32 {
    #[derive(serde::Deserialize)]
    struct Request {
        op: u32,
        #[serde(default)]
        key: String,
    }
    ffi_guard(|| {
        write_out(out, 0)?;
        if len > 4096 {
            return Err(VnStatus::LimitExceeded);
        }
        // SAFETY: The FFI caller supplies readable bytes for the declared length, borrowed only during this call.
        let req: Request = serde_json::from_str(unsafe { read_utf8(json, len) }?)
            .map_err(|_| VnStatus::InvalidArg)?;
        write_out(
            out,
            u8::from(desktop_maintenance::notice_action(
                handle, req.op, &req.key,
            )?),
        )
    })
}
