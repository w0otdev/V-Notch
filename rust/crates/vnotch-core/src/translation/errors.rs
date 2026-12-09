//! Typed translation failure descriptions for managed exception presentation.
use serde::Serialize;
/// Native classification of an engine failure.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    /// translation, http or cancelled.
    pub kind: &'static str,
    /// Localization key for translation failures.
    pub key: Option<String>,
    /// HTTP status when present in a transport failure.
    pub http_status: Option<i32>,
}
fn translation_key(text: &str) -> Option<String> {
    let start = text.find("translation.")?;
    let key: String = text[start..]
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '.')
        .collect();
    (key.len() > "translation.".len()).then_some(key)
}
/// Keeps explicit localization and HTTP failures ahead of the generic cancellation fallback.
#[must_use]
pub fn classify(cancelled: bool, code: &str, detail: &str) -> Failure {
    if let Some(key) = translation_key(code).or_else(|| translation_key(detail)) {
        return Failure {
            kind: "translation",
            key: Some(key),
            http_status: None,
        };
    }
    let status = detail
        .strip_prefix("download HTTP status ")
        .and_then(|s| s.trim().parse().ok());
    if status.is_some() || detail.contains("download HTTP error") {
        return Failure {
            kind: "http",
            key: None,
            http_status: status,
        };
    }
    Failure {
        kind: if cancelled {
            "cancelled"
        } else {
            "translation"
        },
        key: Some("translation.failed".to_owned()),
        http_status: None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retains_typed_transport_and_localization_failures() {
        assert_eq!(
            classify(false, "", "download HTTP status 429").http_status,
            Some(429)
        );
        assert_eq!(
            classify(true, "translation.modelInvalid", "")
                .key
                .as_deref(),
            Some("translation.modelInvalid")
        );
        assert_eq!(classify(true, "", "").kind, "cancelled");
        assert_eq!(
            classify(false, "", "invalid 'translation.offline' request")
                .key
                .as_deref(),
            Some("translation.offline")
        );
    }
}
