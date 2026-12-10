//! Legacy custom-GGUF manifest validation shared by storage and import.
use super::policy::{is_valid_custom_model_id, is_valid_sha256_hex};
use serde::{Deserialize, Serialize};

/// UI metadata persisted alongside an imported model.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CustomManifest {
    /// User-facing model title.
    pub name: String,
    /// GGUF file length.
    pub size: u64,
    /// SHA-256 revision.
    pub hash: String,
    /// General, `TranslateGemma` or Hunyuan (0..=2).
    pub prompt_kind: u32,
    /// Optional legacy external model path.
    #[serde(default)]
    pub model_path: Option<String>,
}
impl CustomManifest {
    /// Validates the persisted metadata without requiring the model to be currently mounted.
    #[must_use]
    pub fn valid(&self, id: &str) -> bool {
        is_valid_custom_model_id(id)
            && !self.name.trim().is_empty()
            && self.name.encode_utf16().count() <= 128
            && self.size > 24
            && is_valid_sha256_hex(&self.hash)
            && self.prompt_kind <= 2
    }
}

/// Fits a model title into the persisted UTF-16 limit without splitting a Unicode scalar.
#[must_use]
pub fn display_name(stem: &str) -> String {
    let mut units = 0;
    stem.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 128
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_keeps_unicode_scalar_boundaries() {
        assert_eq!(
            display_name(&format!("{}😀", "a".repeat(127))),
            "a".repeat(127)
        );
        assert_eq!(display_name("Tiếng Việt"), "Tiếng Việt");
    }
}
