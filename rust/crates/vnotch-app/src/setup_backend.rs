//! The setup utilities already validate staging paths, shortcuts and launch modes.
use crate::Result;
use serde_json::Value;
use vnotch_rust::abi::{VnOwnedBytes, vn_free_bytes};
use vnotch_rust::exports::m14::vn_setup_utility;

pub(crate) fn utility(request: &Value) -> Result<Value> {
    let input = serde_json::to_vec(request)?;
    let mut output = VnOwnedBytes::empty();
    let status = vn_setup_utility(input.as_ptr(), u32::try_from(input.len())?, &raw mut output);
    if status != 0 || output.ptr.is_null() {
        return Err(format!("Setup utility {} failed ({status})", request["operation"]).into());
    }
    // SAFETY: vn_setup_utility returns a uniquely owned byte slice. Decode to
    // an owned value and free the allocation on both parse outcomes.
    let bytes = unsafe { std::slice::from_raw_parts(output.ptr, output.len as usize) };
    let parsed = serde_json::from_slice(bytes);
    if vn_free_bytes(output.ptr, output.len) != 0 {
        return Err("Could not release setup utility output".into());
    }
    Ok(parsed?)
}
