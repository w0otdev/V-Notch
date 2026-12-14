//! Application and release version parsing, formatting, and comparison.

/// Parsed 4-part version plus optional `SemVer` prerelease slice bounds inside the original string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedReleaseVersion {
    /// Major version component.
    pub major: i32,
    /// Minor version component.
    pub minor: i32,
    /// Build version component (`0` when omitted).
    pub build: i32,
    /// Revision component (`0` when omitted).
    pub revision: i32,
    /// Prerelease identifiers split by `.` when present.
    pub prerelease: Vec<String>,
}

/// Numeric assembly version components for [`format_assembly_version`] and [`resolve_app_version`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssemblyVersionInput {
    /// Whether assembly version metadata was present.
    pub has_version: bool,
    /// Major component.
    pub major: i32,
    /// Minor component.
    pub minor: i32,
    /// Build component.
    pub build: i32,
    /// Revision component.
    pub revision: i32,
}

/// Strips `+build-metadata` and leading `v`/`V` prefixes from an informational version string.
#[must_use]
pub fn strip_informational(info_version: &str) -> &str {
    let core = info_version
        .split_once('+')
        .map_or(info_version, |(head, _)| head);
    core.trim_start_matches(['v', 'V'])
}

/// Formats a numeric assembly version (`major.minor.build[.revision]`), or `"0.0.0"` when absent.
#[must_use]
pub fn format_assembly_version(input: &AssemblyVersionInput) -> String {
    if !input.has_version {
        return "0.0.0".to_owned();
    }
    let clamped_build = input.build.max(0);
    if input.revision > 0 {
        format!(
            "{}.{}.{}.{}",
            input.major, input.minor, clamped_build, input.revision
        )
    } else {
        format!("{}.{}.{}", input.major, input.minor, clamped_build)
    }
}

/// Resolves the canonical application version string from assembly metadata and informational version.
#[must_use]
pub fn resolve_app_version(assembly: &AssemblyVersionInput, informational: Option<&str>) -> String {
    if let Some(info) = informational
        && try_parse_release_version(info).is_some()
    {
        return strip_informational(info).to_owned();
    }
    format_assembly_version(assembly)
}

/// Parses a release version (`[v|V]major.minor[.build[.rev]][-pre][+meta]`).
#[must_use]
pub fn try_parse_release_version(raw: &str) -> Option<ParsedReleaseVersion> {
    crate::updater::version::try_parse_release_version(raw).map(|parsed| ParsedReleaseVersion {
        major: parsed.version.major,
        minor: parsed.version.minor,
        build: parsed.version.build,
        revision: parsed.version.revision,
        prerelease: parsed.version.prerelease,
    })
}

/// Compares two release version strings (`-1`, `0`, `1`), returning `0` if either is invalid.
#[must_use]
pub fn compare_versions(left: &str, right: &str) -> i32 {
    crate::updater::version::compare_versions(left, right)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn strip_informational_never_leaves_plus_or_leading_v(s in "\\PC{0,64}") {
            let out = strip_informational(&s);
            prop_assert!(!out.contains('+'));
            prop_assert!(!out.starts_with(['v', 'V']));
        }

        #[test]
        fn compare_versions_is_antisymmetric(
            a_maj in 0..10i32,
            a_min in 0..10i32,
            b_maj in 0..10i32,
            b_min in 0..10i32,
        ) {
            let lhs = format!("{a_maj}.{a_min}.0");
            let rhs = format!("{b_maj}.{b_min}.0");
            prop_assert_eq!(compare_versions(&lhs, &rhs), -compare_versions(&rhs, &lhs));
        }
    }
}
