//! Changelog release merging, deduplication, `SemVer` sorting, and `IsCurrent`/`IsLatest` badges.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::feed::ReleaseInfo;
use super::version::{compare_versions, try_parse_release_version};

/// Single row in the merged changelog version list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "JSON DTO matching C# ChangelogEntry UI binding booleans"
)]
pub struct ChangelogEntry {
    /// Normalized release version string.
    pub version: String,
    /// Display tag label (`v99.4.0`).
    pub label: String,
    /// Markdown release notes body.
    pub content: String,
    /// ISO-8601 publication timestamp (or `None` for synthesized local entry).
    pub date: Option<String>,
    /// `true` when `version` parses as `SemVer` / 4-part version.
    pub numbered: bool,
    /// `true` when marked prerelease or carrying a `SemVer` prerelease suffix.
    pub prerelease: bool,
    /// `true` when this entry matches the running application version.
    pub is_current: bool,
    /// `true` when this entry is the newest non-prerelease published release.
    pub is_latest: bool,
    /// `true` when synthesized as fallback for an unpublished installed version.
    pub is_installed_only: bool,
}

/// Complete sorted changelog snapshot returned to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangelogSnapshot {
    /// Sorted list of merged releases (plus installed-only fallback if needed).
    pub entries: Vec<ChangelogEntry>,
    /// Next page number to fetch (`0` when no older pages remain).
    pub next_page: u32,
    /// Whether `current` transitioned from synthesized fallback to a published entry.
    pub select_published_current: bool,
}

/// Request payload for `vn_updater_changelog_snapshot`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangelogMergeRequest {
    /// Releases returned by the fetched page.
    pub releases: Vec<ReleaseInfo>,
    /// Whether more pages exist (`Link: rel="next"`).
    pub has_more: bool,
    /// 1-based page number just fetched.
    pub page_number: u32,
    /// Currently installed application version.
    pub current_version: String,
    /// Localized placeholder text for an unpublished installed version.
    pub current_installed_text: String,
}

/// Stateful changelog merger preserving loaded pages across incremental fetches.
#[derive(Debug, Default)]
pub struct ChangelogMergeState {
    releases: HashMap<String, ChangelogEntry>,
    installed_only: Option<ChangelogEntry>,
}

impl ChangelogMergeState {
    /// Creates an empty changelog merge state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Resets accumulated pages (e.g., on full reload).
    pub fn reset(&mut self) {
        self.releases.clear();
        self.installed_only = None;
    }

    /// Merges one page of releases, deduplicates by tag, sorts, and computes status flags.
    pub fn merge_page(&mut self, req: &ChangelogMergeRequest) -> ChangelogSnapshot {
        for release in &req.releases {
            let tag = if release.release_tag.is_empty() {
                release.version.clone()
            } else {
                release.release_tag.clone()
            };
            if self.releases.contains_key(&tag) {
                continue;
            }
            let parsed = try_parse_release_version(&release.version);
            let numbered = parsed.is_some();
            let has_pre = parsed.is_some_and(|p| !p.version.prerelease.is_empty());
            self.releases.insert(
                tag.clone(),
                ChangelogEntry {
                    version: release.version.clone(),
                    label: tag,
                    content: release.release_notes.clone(),
                    date: (!release.published_at.is_empty()).then(|| release.published_at.clone()),
                    numbered,
                    prerelease: release.is_prerelease || has_pre,
                    is_current: false,
                    is_latest: false,
                    is_installed_only: false,
                },
            );
        }

        self.build_snapshot(req)
    }

    fn build_snapshot(&mut self, req: &ChangelogMergeRequest) -> ChangelogSnapshot {
        let mut entries: Vec<ChangelogEntry> = self.releases.values().cloned().collect();
        let (current_label, select_published_current) =
            self.resolve_current_entry(req, &mut entries);
        sort_changelog_entries(&mut entries);
        let latest_label = entries
            .iter()
            .find(|e| !e.is_installed_only && e.numbered && !e.prerelease)
            .map(|e| e.label.clone());
        let has_installed_only = self.installed_only.is_some();

        for entry in &mut entries {
            entry.is_current = entry.label == current_label
                && (entry.is_installed_only
                    == (has_installed_only && entry.label == req.current_version));
            entry.is_latest =
                latest_label.as_deref() == Some(entry.label.as_str()) && !entry.is_installed_only;
        }

        ChangelogSnapshot {
            entries,
            next_page: if req.has_more { req.page_number + 1 } else { 0 },
            select_published_current,
        }
    }

    fn resolve_current_entry(
        &mut self,
        req: &ChangelogMergeRequest,
        entries: &mut Vec<ChangelogEntry>,
    ) -> (String, bool) {
        let current_parsed = try_parse_release_version(&req.current_version);
        let numbered_current = current_parsed.is_some();
        let current_has_pre = current_parsed.is_some_and(|p| !p.version.prerelease.is_empty());
        if let Some(lbl) =
            find_matching_current_label(entries, &req.current_version, numbered_current)
        {
            return (lbl, self.installed_only.take().is_some());
        }
        let fallback = self.installed_only.get_or_insert_with(|| ChangelogEntry {
            version: req.current_version.clone(),
            label: req.current_version.clone(),
            content: req.current_installed_text.clone(),
            date: None,
            numbered: numbered_current,
            prerelease: numbered_current && current_has_pre,
            is_current: true,
            is_latest: false,
            is_installed_only: true,
        });
        entries.push(fallback.clone());
        (fallback.label.clone(), false)
    }
}

fn find_matching_current_label(
    entries: &[ChangelogEntry],
    current_version: &str,
    numbered_current: bool,
) -> Option<String> {
    if let Some(exact) = entries.iter().find(|e| e.version == current_version) {
        return Some(exact.label.clone());
    }
    if numbered_current {
        return entries
            .iter()
            .find(|e| e.numbered && compare_versions(&e.version, current_version) == 0)
            .map(|e| e.label.clone());
    }
    None
}

fn sort_changelog_entries(entries: &mut [ChangelogEntry]) {
    entries.sort_by(|a, b| {
        if a.numbered != b.numbered {
            return b.numbered.cmp(&a.numbered);
        }
        let mut order = if a.numbered {
            match compare_versions(&b.version, &a.version) {
                x if x < 0 => std::cmp::Ordering::Less,
                x if x > 0 => std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            }
        } else {
            std::cmp::Ordering::Equal
        };
        if order == std::cmp::Ordering::Equal {
            order = b.date.cmp(&a.date);
        }
        if order == std::cmp::Ordering::Equal {
            order = a.label.cmp(&b.label);
        }
        order
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_release(version: &str, tag: &str, flags: (bool, &str, &str)) -> ReleaseInfo {
        ReleaseInfo {
            version: version.to_owned(),
            release_tag: tag.to_owned(),
            download_url: String::new(),
            manifest_url: String::new(),
            manifest_signature_url: String::new(),
            installer_name: String::new(),
            release_notes: flags.2.to_owned(),
            published_at: flags.1.to_owned(),
            is_newer_version: false,
            is_prerelease: flags.0,
        }
    }

    fn sample_page_one_request() -> ChangelogMergeRequest {
        ChangelogMergeRequest {
            releases: vec![
                mk_release("1.0.0", "v1.0.0", (false, "2026-01-01T00:00:00Z", "")),
                mk_release(
                    "2.1.0-beta.1",
                    "v2.1.0-beta.1",
                    (true, "2026-02-01T00:00:00Z", "- Beta"),
                ),
                mk_release(
                    "legacy-tag",
                    "legacy-tag",
                    (false, "2025-01-01T00:00:00Z", "Legacy"),
                ),
            ],
            has_more: true,
            page_number: 1,
            current_version: "0.9.0".to_owned(),
            current_installed_text: "Installed".to_owned(),
        }
    }

    #[test]
    fn merge_pages_synthesizes_current_sorts_and_computes_latest() {
        let mut state = ChangelogMergeState::new();
        let req1 = sample_page_one_request();
        let snap1 = state.merge_page(&req1);
        assert_eq!((snap1.entries.len(), snap1.next_page), (4, 2));
        assert_eq!(snap1.entries[0].version, "2.1.0-beta.1");
        assert!(snap1.entries[2].is_current && snap1.entries[2].version == "0.9.0");
        assert_eq!(snap1.entries[3].version, "legacy-tag");
        let req2 = ChangelogMergeRequest {
            releases: vec![mk_release(
                "2.0.0",
                "v2.0.0",
                (false, "2026-01-15T00:00:00Z", "## Highlights"),
            )],
            has_more: false,
            page_number: 2,
            ..req1
        };
        let snap2 = state.merge_page(&req2);
        assert_eq!((snap2.entries.len(), snap2.next_page), (5, 0));
        assert!(snap2.entries[1].is_latest && snap2.entries[1].version == "2.0.0");
    }
}
