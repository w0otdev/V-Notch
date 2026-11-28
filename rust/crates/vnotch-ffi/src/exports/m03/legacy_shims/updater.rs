//! Legacy ABI 2.1 Atom XML parser, version parser/comparator, manifest metadata, and Authenticode shims.

use std::ptr;

use vnotch_core::updater::{
    compare_versions, evaluate_allowlist, normalize_thumbprint, parse_atom_feed_to_json,
    try_parse_release_version, validate_manifest_metadata, validate_manifest_sizes,
};

use super::{decode_utf16_lossy, write_utf16_out};
use crate::abi::{VnStatus, ffi_guard};
use crate::sys::m03::win_verify_trust_file;

/// Legacy ABI 2.1 Atom XML parser outputting UTF-16 JSON (`vn_update_parse_atom`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 5 arguments"
)]
pub extern "system" fn vn_update_parse_atom(
    data: *const u8,
    size: i32,
    output: *mut u16,
    capacity: i32,
    written: *mut i32,
) -> i32 {
    ffi_guard(|| {
        const MAX_ATOM_BYTES: i32 = 2 * 1024 * 1024;
        if written.is_null() || size <= 0 || size > MAX_ATOM_BYTES || data.is_null() || capacity < 0
        {
            return Err(VnStatus::InvalidArg);
        }
        let count = usize::try_from(size).map_err(|_| VnStatus::InvalidArg)?;
        // SAFETY: `data` checked non-null for `count` bytes (`1..=2 MiB`).
        let xml_bytes = unsafe { std::slice::from_raw_parts(data, count) };
        let json = parse_atom_feed_to_json(xml_bytes).map_err(|_| VnStatus::Fail)?;
        // SAFETY: `write_utf16_out` validates `output`/`capacity`/`written`.
        unsafe { write_utf16_out(&json, output, capacity, written) }
    })
}

/// Legacy ABI 2.1 release version parser (`vn_update_service_try_parse_release_version`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 9 arguments"
)]
pub extern "system" fn vn_update_service_try_parse_release_version(
    value_ptr: *const u16,
    value_len: i32,
    out_major: *mut i32,
    out_minor: *mut i32,
    out_build: *mut i32,
    out_revision: *mut i32,
    out_pre_start: *mut i32,
    out_pre_len: *mut i32,
    out_ok: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if [
            out_major.is_null(),
            out_minor.is_null(),
            out_build.is_null(),
            out_revision.is_null(),
            out_pre_start.is_null(),
            out_pre_len.is_null(),
            out_ok.is_null(),
        ]
        .into_iter()
        .any(|b| b)
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees valid UTF-16 slice.
        let s = unsafe { decode_utf16_lossy(value_ptr, value_len)? };
        let v = parse_release_version_array(&s);
        // SAFETY: All 7 output pointers verified non-null above.
        unsafe {
            ptr::write(out_major, v[0]);
            ptr::write(out_minor, v[1]);
            ptr::write(out_build, v[2]);
            ptr::write(out_revision, v[3]);
            ptr::write(out_pre_start, v[4]);
            ptr::write(out_pre_len, v[5]);
            ptr::write(out_ok, u8::try_from(v[6]).unwrap_or(0));
        }
        Ok(())
    })
}

fn parse_release_version_array(s: &str) -> [i32; 7] {
    if let Some(p) = try_parse_release_version(s) {
        let (ps, pl) = utf16_prerelease_span(s, p.pre_byte_start, p.pre_byte_len);
        [
            p.version.major,
            p.version.minor,
            p.version.build,
            p.version.revision,
            ps,
            pl,
            1,
        ]
    } else {
        [0, 0, 0, 0, -1, 0, 0]
    }
}

fn utf16_prerelease_span(s: &str, byte_start: Option<usize>, byte_len: usize) -> (i32, i32) {
    let Some(bs) = byte_start else {
        return (-1, 0);
    };
    let Some(end) = bs.checked_add(byte_len) else {
        return (-1, 0);
    };
    let Some(prefix) = s.get(..bs) else {
        return (-1, 0);
    };
    let Some(pre) = s.get(bs..end) else {
        return (-1, 0);
    };
    let u16_start = i32::try_from(prefix.encode_utf16().count()).unwrap_or(-1);
    let u16_len = i32::try_from(pre.encode_utf16().count()).unwrap_or(0);
    (u16_start, u16_len)
}

/// Legacy ABI 2.1 release version comparator (`vn_update_service_compare_versions`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 5 arguments"
)]
pub extern "system" fn vn_update_service_compare_versions(
    left_ptr: *const u16,
    left_len: i32,
    right_ptr: *const u16,
    right_len: i32,
    out_cmp: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_cmp.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees valid UTF-16 slices.
        let left = unsafe { decode_utf16_lossy(left_ptr, left_len)? };
        // SAFETY: Caller guarantees valid UTF-16 slices.
        let right = unsafe { decode_utf16_lossy(right_ptr, right_len)? };
        let cmp = compare_versions(&left, &right);
        // SAFETY: `out_cmp` checked non-null.
        unsafe { ptr::write(out_cmp, cmp) };
        Ok(())
    })
}

/// Legacy ABI 2.1 security allowlist state evaluator (`vn_update_security_policy_evaluate_allowlist`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates `out_state` inside ffi_guard"
)]
pub extern "system" fn vn_update_security_policy_evaluate_allowlist(
    publisher_count: i32,
    thumbprint_count: i32,
    out_state: *mut i32,
) -> i32 {
    ffi_guard(|| {
        if out_state.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let state = evaluate_allowlist(publisher_count, thumbprint_count);
        // SAFETY: `out_state` checked non-null.
        unsafe { ptr::write(out_state, state) };
        Ok(())
    })
}

/// Legacy ABI 2.1 thumbprint normalizer (`vn_update_security_policy_normalize_thumbprint`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 5 arguments"
)]
pub extern "system" fn vn_update_security_policy_normalize_thumbprint(
    value: *const u16,
    value_len: i32,
    out_buf: *mut u16,
    out_cap: i32,
    out_len: *mut i32,
) -> i32 {
    ffi_guard(|| {
        // SAFETY: Caller guarantees valid UTF-16 slice.
        let raw = unsafe { decode_utf16_lossy(value, value_len)? };
        let norm = normalize_thumbprint(&raw);
        // SAFETY: `write_utf16_out` validates buffer arguments.
        unsafe { write_utf16_out(&norm, out_buf, out_cap, out_len) }
    })
}

/// Legacy ABI 2.1 manifest payload/signature length check (`vn_signed_update_manifest_validate_sizes`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates `out_valid` inside ffi_guard"
)]
pub extern "system" fn vn_signed_update_manifest_validate_sizes(
    payload_length: i32,
    signature_length: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        let valid = validate_manifest_sizes(payload_length, signature_length);
        // SAFETY: `out_valid` checked non-null.
        unsafe { ptr::write(out_valid, u8::from(valid)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 manifest metadata check (`vn_signed_update_manifest_validate_metadata`).
#[unsafe(no_mangle)]
#[allow(
    clippy::too_many_arguments,
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim with 6 arguments"
)]
pub extern "system" fn vn_signed_update_manifest_validate_metadata(
    schema_version: i32,
    size: i64,
    max_installer_bytes: i64,
    sha256_ptr: *const u16,
    sha256_len: i32,
    out_valid: *mut u8,
) -> i32 {
    ffi_guard(|| {
        if out_valid.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: Caller guarantees valid UTF-16 slice.
        let sha256 = unsafe { decode_utf16_lossy(sha256_ptr, sha256_len)? };
        let valid = validate_manifest_metadata(schema_version, size, max_installer_bytes, &sha256);
        // SAFETY: `out_valid` checked non-null.
        unsafe { ptr::write(out_valid, u8::from(valid)) };
        Ok(())
    })
}

/// Legacy ABI 2.1 Authenticode trust verifier (`vn_update_verify_authenticode`).
#[unsafe(no_mangle)]
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "Frozen C++ ABI 2.1 legacy shim validates pointers inside ffi_guard"
)]
pub extern "system" fn vn_update_verify_authenticode(
    path: *const u16,
    path_length: i32,
    out_trusted: *mut u8,
) -> i32 {
    ffi_guard(|| {
        const MAX_PATH_CHARS: i32 = 32_768;
        if out_trusted.is_null() {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `out_trusted` checked non-null (`*mut u8` has alignment 1).
        unsafe { ptr::write(out_trusted, 0) };
        if path.is_null() || !path.is_aligned() || path_length <= 0 || path_length >= MAX_PATH_CHARS
        {
            return Err(VnStatus::InvalidArg);
        }
        // SAFETY: `path` verified non-null, aligned, and `1 <= path_length < 32768`.
        let raw = unsafe { crate::exports::m03::pods::read_utf16_slice(path, path_length)? };
        if raw.contains(&0) {
            return Err(VnStatus::InvalidArg);
        }
        let mut wide = Vec::with_capacity(raw.len() + 1);
        wide.extend_from_slice(raw);
        wide.push(0);
        let trusted = win_verify_trust_file(&wide);
        // SAFETY: `out_trusted` checked non-null.
        unsafe { ptr::write(out_trusted, u8::from(trusted)) };
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::ptr::{null, null_mut};

    use crate::abi::VnStatus;

    use super::vn_update_verify_authenticode;

    fn assert_invalid_authenticode(path: *const u16, len: i32) {
        let mut trusted = 99u8;
        assert_eq!(
            vn_update_verify_authenticode(path, len, &raw mut trusted),
            VnStatus::InvalidArg as i32
        );
        assert_eq!(trusted, 0);
    }

    #[test]
    fn verify_authenticode_rejects_null_empty_oversized_and_embedded_null() {
        assert_eq!(
            vn_update_verify_authenticode(null(), 0, null_mut()),
            VnStatus::InvalidArg as i32
        );
        assert_invalid_authenticode(null(), 0);
        let valid_chars = [u16::from(b'C'), u16::from(b':')];
        assert_invalid_authenticode(valid_chars.as_ptr(), 0);
        assert_invalid_authenticode(valid_chars.as_ptr(), -1);
        assert_invalid_authenticode(valid_chars.as_ptr(), 32_768);
        let embedded_nul = [u16::from(b'a'), 0u16, u16::from(b'b')];
        assert_invalid_authenticode(embedded_nul.as_ptr(), 3);
    }
}
