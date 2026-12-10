//! Canonical clipboard labels and persisted category ordering.
use super::classifier::{GROUP_NAMES, is_custom_label_id};
use super::model::ClipboardLabel;
use std::collections::{HashMap, HashSet};

const DEFAULT_ORDER: [&str; 16] = [
    "All",
    "Pin",
    "Links",
    "Text",
    "Code",
    "Images",
    "Colors",
    "Files",
    "Work",
    "Ideas",
    "Email",
    "Shopping",
    "Receipts",
    "Personal",
    "Important",
    "Archive",
];

/// Keeps valid custom labels after the built-in groups, preserving first occurrence.
#[must_use]
pub fn labels(custom: &[ClipboardLabel]) -> Vec<ClipboardLabel> {
    let mut result: Vec<_> = GROUP_NAMES
        .iter()
        .map(|name| ClipboardLabel {
            id: (*name).to_owned(),
            name: (*name).to_owned(),
        })
        .collect();
    let mut seen: HashSet<_> = result
        .iter()
        .map(|label| label.id.to_ascii_lowercase())
        .collect();
    for label in custom {
        if is_custom_label_id(&label.id)
            && !label.name.trim().is_empty()
            && seen.insert(label.id.to_ascii_lowercase())
        {
            result.push(ClipboardLabel {
                id: label.id.clone(),
                name: label.name.trim().to_owned(),
            });
        }
    }
    result
}

/// Resolves valid persisted IDs and appends missing categories in the default order.
#[must_use]
pub fn order(raw: &[String], labels: &[ClipboardLabel]) -> Vec<String> {
    let valid: HashMap<_, _> = DEFAULT_ORDER
        .iter()
        .copied()
        .chain(labels.iter().map(|l| l.id.as_str()))
        .map(|id| (id.to_ascii_lowercase(), id))
        .collect();
    let mut seen = HashSet::new();
    raw.iter()
        .filter_map(|id| valid.get(&id.to_ascii_lowercase()).copied())
        .chain(DEFAULT_ORDER.iter().copied().filter(|id| *id != "Archive"))
        .chain(labels.iter().map(|label| label.id.as_str()))
        .chain(std::iter::once("Archive"))
        .filter(|id| seen.insert(id.to_ascii_lowercase()))
        .map(str::to_owned)
        .collect()
}

/// Recognizes built-in groups and custom label IDs.
#[must_use]
pub fn is_label(category: &str) -> bool {
    GROUP_NAMES
        .iter()
        .any(|name| name.eq_ignore_ascii_case(category))
        || is_custom_label_id(category)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalizes_duplicate_labels_and_partial_order() {
        let id = "label:0123456789abcdef0123456789abcdef";
        let custom = vec![
            ClipboardLabel {
                id: id.to_owned(),
                name: "  My label  ".to_owned()
            };
            2
        ];
        let normalized = labels(&custom);
        assert_eq!(normalized.len(), GROUP_NAMES.len() + 1);
        assert_eq!(normalized.last().unwrap().name, "My label");
        let ordered = order(
            &["pin".to_owned(), "PIN".to_owned(), "unknown".to_owned()],
            &normalized,
        );
        assert_eq!(ordered.first().unwrap(), "Pin");
        assert_eq!(ordered.last().unwrap(), "Archive");
        assert_eq!(ordered.iter().filter(|value| *value == id).count(), 1);
    }
}
