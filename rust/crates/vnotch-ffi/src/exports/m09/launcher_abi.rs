//! Validated launcher operations and capabilities for the WPF shell.

use super::pods::{read_utf8_slice, to_status, write_out};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m09::shell_launcher::{
    shell_execute_elevate, shell_execute_open, target_capabilities,
};
use vnotch_core::security::launcher::{UrlPrefixClass, validate_url};
use vnotch_core::spotlight::SpotlightResultKind;

/// Returns valid/reveal/elevate/copy/confirmation capability bits for an item.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_launcher_capabilities(
    target: *const u8,
    len: u32,
    kind: i32,
    out_flags: *mut u32,
) -> i32 {
    ffi_guard(|| {
        write_out(out_flags, 0)?;
        let target = read_utf8_slice(target, len, true)?;
        let kind = SpotlightResultKind::from_i32(kind).ok_or(VnStatus::InvalidArg)?;
        write_out(out_flags, target_capabilities(kind, target))
    })
}

/// Elevates a validated file-backed item; cancellation is reported separately.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_launcher_elevate(
    target: *const u8,
    len: u32,
    kind: i32,
    out_cancelled: *mut u8,
) -> i32 {
    ffi_guard(|| {
        write_out(out_cancelled, 0)?;
        let target = read_utf8_slice(target, len, false)?;
        let kind = SpotlightResultKind::from_i32(kind).ok_or(VnStatus::InvalidArg)?;
        if target_capabilities(kind, target) & 4 == 0 {
            return Err(VnStatus::InvalidArg);
        }
        let cancelled = shell_execute_elevate(target).map_err(to_status)?;
        write_out(out_cancelled, u8::from(cancelled))
    })
}

/// Opens an allowlisted URL, respecting external-link consent except for local settings.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_launcher_open_url(
    target: *const u8,
    len: u32,
    allow_external: u8,
) -> i32 {
    ffi_guard(|| {
        let target = read_utf8_slice(target, len, false)?;
        let (valid, class) = validate_url(target);
        if !valid {
            return Err(VnStatus::InvalidArg);
        }
        if class != UrlPrefixClass::AllowedMsSettings && allow_external == 0 {
            return Err(VnStatus::Unauthorized);
        }
        shell_execute_open(target).map_err(to_status)
    })
}

/// Returns the native allowlisted catalog for localized UI presentation.
#[cfg_attr(feature = "cdylib-exports", unsafe(no_mangle))]
pub extern "system" fn vn_launcher_catalog(out: *mut crate::abi::VnOwnedBytes) -> i32 {
    use crate::abi::VnOwnedBytes;
    ffi_guard(|| {
        write_out(out, VnOwnedBytes::empty())?;
        let folders = crate::sys::setup_fs::query_known_setup_folders();
        let system = std::path::Path::new(&folders.windows).join("System32");
        let entries: Vec<_> = vnotch_core::spotlight::SYSTEM_CATALOG_ENTRIES.iter().map(|entry| serde_json::json!({
            "key": entry.key, "kind": entry.kind as i32, "target": entry.resolve_target(&folders.windows, &system.to_string_lossy()),
            "glyph": entry.glyph, "keywords": entry.keywords, "confirm": entry.confirm,
        })).collect();
        let payload = serde_json::to_vec(&entries).map_err(|_| VnStatus::Fail)?;
        write_out(out, VnOwnedBytes::from_vec(payload).map_err(to_status)?)
    })
}
