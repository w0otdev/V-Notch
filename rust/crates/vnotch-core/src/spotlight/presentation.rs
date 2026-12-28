//! Spotlight result presentation rules (display title, subtitle, section key, and glyph).

use super::catalog::{SpotlightResultKind, find_system_entry_by_target};
use super::visibility::{equals_icase, get_extension, is_path_fully_qualified};

/// Presentation fields derived purely from a Spotlight search item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotlightPresentation {
    /// Display title (with matching file/app extension stripped or catalog title resolved).
    pub display_title: String,
    /// Display subtitle (parent folder, `"spotlight.kind.application"`, or catalog group).
    pub display_subtitle: String,
    /// Localization key for the result section header.
    pub section_key: &'static str,
    /// Segoe Fluent Icon glyph codepoint.
    pub glyph: &'static str,
}

/// Input fields for [`resolve_presentation`].
#[derive(Debug, Clone, Copy)]
pub struct PresentationInput<'a> {
    /// Result kind.
    pub kind: SpotlightResultKind,
    /// Raw item title.
    pub title: &'a str,
    /// Raw item subtitle.
    pub subtitle: &'a str,
    /// Item target path or URI.
    pub target: &'a str,
}

/// Resolves presentation metadata matching `SpotlightResultPresentation.cs`.
#[must_use]
pub fn resolve_presentation(
    input: PresentationInput<'_>,
    flags: PresentationFlags,
) -> SpotlightPresentation {
    let sys = find_system_entry_by_target(input.target).filter(|e| e.kind == input.kind);
    let display_title = resolve_display_title(sys, input.kind, input.title, input.target);
    let display_subtitle = resolve_display_subtitle(sys, input.kind, input.subtitle, input.target);
    let section_key = resolve_section_key(input.kind, flags);
    let glyph = sys.map_or_else(|| default_glyph(input.kind), |e| e.glyph);
    SpotlightPresentation {
        display_title,
        display_subtitle,
        section_key,
        glyph,
    }
}

/// Flags controlling Spotlight section grouping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PresentationFlags {
    /// Item is pinned by user preferences.
    pub is_pinned: bool,
    /// Item came from recent launch history.
    pub is_recent: bool,
}

fn resolve_display_title(
    sys: Option<&super::catalog::SystemCatalogEntry>,
    kind: SpotlightResultKind,
    title: &str,
    target: &str,
) -> String {
    if let Some(entry) = sys {
        let key = format!("spotlight.system.{}", entry.key);
        if !super::catalog::should_use_fallback(title, &key) {
            return title.to_owned();
        }
        return entry.fallback_title().to_owned();
    }
    if !matches!(
        kind,
        SpotlightResultKind::Application | SpotlightResultKind::File
    ) {
        return title.to_owned();
    }
    let ext = get_extension(target);
    if !ext.is_empty()
        && title.len() > ext.len()
        && title
            .get(title.len() - ext.len()..)
            .is_some_and(|tail| equals_icase(tail, ext))
    {
        return title[..title.len() - ext.len()].to_owned();
    }
    title.to_owned()
}

fn resolve_display_subtitle(
    sys: Option<&super::catalog::SystemCatalogEntry>,
    kind: SpotlightResultKind,
    subtitle: &str,
    target: &str,
) -> String {
    if let Some(entry) = sys {
        return match entry.kind {
            SpotlightResultKind::Settings => "spotlight.system.settings".to_owned(),
            SpotlightResultKind::SystemAction => "spotlight.system.actions".to_owned(),
            _ => "spotlight.system.tools".to_owned(),
        };
    }
    if !is_path_fully_qualified(subtitle) {
        return subtitle.to_owned();
    }
    if kind == SpotlightResultKind::Application {
        return "spotlight.kind.application".to_owned();
    }
    parent_directory(target).unwrap_or(subtitle).to_owned()
}

fn parent_directory(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let idx = trimmed.rfind(['\\', '/'])?;
    if idx == 2 && trimmed.as_bytes().get(1) == Some(&b':') {
        return Some(&trimmed[..=idx]);
    }
    Some(&trimmed[..idx])
}

const fn resolve_section_key(kind: SpotlightResultKind, flags: PresentationFlags) -> &'static str {
    if flags.is_pinned {
        return "spotlight.section.pinned";
    }
    if flags.is_recent {
        return "spotlight.section.recents";
    }
    match kind {
        SpotlightResultKind::Application => "spotlight.section.apps",
        SpotlightResultKind::Calculation => "spotlight.section.calculator",
        SpotlightResultKind::Settings => "spotlight.system.settings",
        SpotlightResultKind::SystemAction => "spotlight.system.actions",
        SpotlightResultKind::File | SpotlightResultKind::Folder => "spotlight.section.files",
    }
}

const fn default_glyph(kind: SpotlightResultKind) -> &'static str {
    match kind {
        SpotlightResultKind::Application => "\u{E71D}",
        SpotlightResultKind::Folder => "\u{E8B7}",
        SpotlightResultKind::Calculation => "\u{E8EF}",
        SpotlightResultKind::File
        | SpotlightResultKind::Settings
        | SpotlightResultKind::SystemAction => "\u{E8A5}",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_file_extension_and_resolves_parent_dir() {
        let pres = resolve_presentation(
            PresentationInput {
                kind: SpotlightResultKind::File,
                title: "readme.txt",
                subtitle: r"C:\Docs\readme.txt",
                target: r"C:\Docs\readme.txt",
            },
            PresentationFlags::default(),
        );
        assert_eq!(pres.display_title, "readme");
        assert_eq!(pres.display_subtitle, r"C:\Docs");
        assert_eq!(pres.glyph, "\u{E8A5}");
    }

    #[test]
    fn system_presentation_preserves_localized_title_and_falls_back_on_raw_key() {
        let localized = resolve_presentation(
            PresentationInput {
                kind: SpotlightResultKind::SystemAction,
                title: "Khởi động lại",
                subtitle: "spotlight.system.tools",
                target: "vnotch-action:restart",
            },
            PresentationFlags::default(),
        );
        assert_eq!(localized.display_title, "Khởi động lại");

        let raw_key = resolve_presentation(
            PresentationInput {
                kind: SpotlightResultKind::SystemAction,
                title: "spotlight.system.restart",
                subtitle: "spotlight.system.tools",
                target: "vnotch-action:restart",
            },
            PresentationFlags::default(),
        );
        assert_eq!(raw_key.display_title, "Restart computer");

        let empty = resolve_presentation(
            PresentationInput {
                kind: SpotlightResultKind::SystemAction,
                title: "",
                subtitle: "spotlight.system.tools",
                target: "vnotch-action:restart",
            },
            PresentationFlags::default(),
        );
        assert_eq!(empty.display_title, "Restart computer");
    }
}
