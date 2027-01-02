use super::{
    vn_desktop_maintenance, vn_setting_notices_action, vn_setting_notices_create,
    vn_setup_execute_uninstall_steps, vn_setup_utility,
};
use crate::abi::VnOwnedBytes;

struct OwnedOutput<'a> {
    buffer: VnOwnedBytes,
    release_status: &'a mut i32,
}

impl Drop for OwnedOutput<'_> {
    fn drop(&mut self) {
        *self.release_status = crate::abi::vn_free_bytes(self.buffer.ptr, self.buffer.len);
    }
}

enum SetupCall {
    Utility,
    Maintenance,
    Uninstall,
}

impl SetupCall {
    fn with_output<T>(
        self,
        input: &[u8],
        read: impl FnOnce(i32, bool, Option<&[u8]>) -> T,
    ) -> Result<(T, i32), std::num::TryFromIntError> {
        let len = u32::try_from(input.len())?;
        let mut output = VnOwnedBytes::empty();
        let mut has_warnings = 0_u8;
        let status = match self {
            Self::Utility => vn_setup_utility(input.as_ptr(), len, &raw mut output),
            Self::Maintenance => vn_desktop_maintenance(input.as_ptr(), len, &raw mut output),
            Self::Uninstall => vn_setup_execute_uninstall_steps(
                input.as_ptr(),
                len,
                &raw mut has_warnings,
                &raw mut output,
            ),
        };
        if output.ptr.is_null() {
            return Ok((read(status, has_warnings != 0, None), 0));
        }
        let mut released = 0;
        let guard = OwnedOutput {
            buffer: output,
            release_status: &mut released,
        };
        // SAFETY: The ABI returned a non-null allocation of output.len bytes. The guard frees it after read returns.
        let bytes = unsafe { std::slice::from_raw_parts(output.ptr, output.len as usize) };
        let result = read(status, has_warnings != 0, Some(bytes));
        drop(guard);
        Ok((result, released))
    }

    fn json<T: serde::de::DeserializeOwned>(
        self,
        request: &serde_json::Value,
        failure: impl FnOnce(i32) -> String,
        release_error: &'static str,
    ) -> Result<T, Box<dyn std::error::Error>> {
        let input = serde_json::to_vec(request)?;
        let (parsed, released) = self.with_output(&input, |status, _, bytes| match bytes {
            Some(data) if status == 0 => Ok(serde_json::from_slice(data)),
            _ => Err(failure(status)),
        })?;
        if released != 0 {
            return Err(release_error.into());
        }
        Ok(parsed??)
    }
}

/// Runs uninstall cleanup, forwards each decoded warning to the callback, and reports whether cleanup succeeded.
pub fn run_uninstall_steps(dir: &str, mut report: impl FnMut(&str)) -> bool {
    let result = SetupCall::Uninstall.with_output(dir.as_bytes(), |status, has_warnings, bytes| {
        if has_warnings
            && let Some(data) = bytes
            && let Ok(warnings) = serde_json::from_slice::<Vec<String>>(data)
        {
            for warning in warnings {
                report(&warning);
            }
        }
        status == 0
    });
    matches!(result, Ok((true, _)))
}

#[doc = "# Errors\nReturns an error if encoding, execution, decoding, or output release fails."]
pub fn setup_utility(
    request: &serde_json::Value,
) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    SetupCall::Utility.json(
        request,
        |status| format!("Setup utility {} failed ({status})", request["operation"]),
        "Could not release setup utility output",
    )
}

#[doc = "# Errors\nReturns an error if either cache cleanup operation or its result handling fails."]
pub fn clear_cache(profile: &std::path::Path) -> Result<u32, Box<dyn std::error::Error>> {
    Ok(clear_cache_part(profile, "clearCacheDirectories")?
        + clear_cache_part(profile, "clearCacheFiles")?)
}

fn clear_cache_part(
    profile: &std::path::Path,
    operation: &str,
) -> Result<u32, Box<dyn std::error::Error>> {
    SetupCall::Maintenance.json(
        &serde_json::json!({
            "operation": operation, "path": profile, "base": profile
        }),
        |status| format!("{operation} failed ({status})"),
        "Failed to release maintenance result",
    )
}

#[doc = "# Errors\nReturns an error if the request cannot be encoded or the notice operation fails."]
pub fn notice_op(handle: i64, key: &str, op: u8) -> Result<bool, Box<dyn std::error::Error>> {
    let request = serde_json::to_vec(&serde_json::json!({ "op": op, "key": key }))?;
    let mut result = 0;
    let status = vn_setting_notices_action(
        handle,
        request.as_ptr(),
        u32::try_from(request.len())?,
        &raw mut result,
    );
    if status != 0 {
        return Err(format!("Setting notice operation {op} failed ({status})").into());
    }
    Ok(result != 0)
}

#[doc = "# Errors\nReturns an error if the path length exceeds the ABI limit or the notice store cannot be opened."]
pub fn open_notices(path: &str) -> Result<i64, Box<dyn std::error::Error>> {
    let mut handle = 0;
    let status =
        vn_setting_notices_create(path.as_ptr(), u32::try_from(path.len())?, &raw mut handle);
    if status != 0 {
        return Err(format!("Opening setting notices failed ({status})").into());
    }
    Ok(handle)
}
